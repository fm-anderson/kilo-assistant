//! Short-lived, per-user and per-conversation menu selections.
use super::{Role, Security, authorization::identities};
use crate::{
    bot::{IncomingMessage, OutgoingMessage},
    profile::{LocalAction, Profile},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const SESSION_TTL: Duration = Duration::from_secs(300);
const MAX_SESSIONS: usize = 4096;

pub(super) type Key = (String, Option<String>);

#[derive(Default)]
pub(super) struct Sessions {
    active: HashMap<Key, (usize, Instant)>,
}

impl Sessions {
    pub(super) fn key(message: &IncomingMessage) -> Option<Key> {
        identities(message)
            .next()
            .map(|id| (id, message.group_id.clone()))
    }

    fn prune(&mut self, now: Instant) {
        self.active
            .retain(|_, (_, started)| now.saturating_duration_since(*started) < SESSION_TTL);
    }

    pub(super) fn get(&mut self, key: &Key, now: Instant) -> Option<usize> {
        self.prune(now);
        self.active.get(key).map(|(index, _)| *index)
    }

    pub(super) fn open(&mut self, key: Key, index: usize, now: Instant) -> bool {
        self.prune(now);
        if self.active.len() >= MAX_SESSIONS && !self.active.contains_key(&key) {
            return false;
        }
        self.active.insert(key, (index, now));
        true
    }

    pub(super) fn close(&mut self, key: &Key) -> bool {
        self.active.remove(key).is_some()
    }
}

impl Security {
    pub(super) fn menu_reply(
        &mut self,
        message: &IncomingMessage,
        profile: &Profile,
        key: Option<Key>,
    ) -> Option<OutgoingMessage> {
        let reply = |text: String| OutgoingMessage::new(message, text);
        let text = message.text.trim();
        let group = message.group_id.is_some();
        let now = Instant::now();
        let current = key.as_ref().and_then(|key| self.sessions.get(key, now));
        if text
            .strip_prefix('/')
            .unwrap_or(text)
            .eq_ignore_ascii_case("cancel")
        {
            let closed = key.as_ref().is_some_and(|key| self.sessions.close(key));
            return Some(reply(
                if closed {
                    "Menu cancelled."
                } else {
                    "No active menu."
                }
                .into(),
            ));
        }

        // Explicit commands take precedence over menu selections.
        let (index, parent) = if profile.is_local_command(text) {
            if let Some(key) = &key {
                self.sessions.close(key);
            }
            (profile.configured_index(text)?, None)
        } else {
            let menu = current?;
            if let Some(index) = profile.menu_selection(menu, text) {
                if let Some(key) = &key {
                    self.sessions.close(key);
                }
                (index, Some(menu))
            } else if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
                return Some(reply(
                    "Invalid option. Reply with a listed number or option name, or /cancel.".into(),
                ));
            } else {
                return None;
            }
        };

        let authorized = (profile.requires_authorization(index)
            || parent.is_some_and(|menu| profile.requires_authorization(menu)))
            && matches!(
                self.role(message),
                Ok(Role::Authorized | Role::Administrator)
            );
        // Recheck menu and target permissions at the time of selection.
        if let Some(menu) = parent
            && let LocalAction::Reply(reason) = profile.configured_action(menu, group, authorized)
        {
            return Some(reply(reason));
        }
        match profile.configured_action(index, group, authorized) {
            LocalAction::Reply(text) => Some(reply(text)),
            LocalAction::Multipart(parts) => Some(OutgoingMessage::from_parts(message, parts)),
            LocalAction::Menu(index, text) => {
                let Some(key) = key else {
                    return Some(reply(
                        "Your Signal identity is unavailable. Please try again later.".into(),
                    ));
                };
                if self.sessions.open(key, index, now) {
                    Some(reply(text))
                } else {
                    Some(reply(
                        "The assistant is busy. Please try again later.".into(),
                    ))
                }
            }
        }
    }
}
