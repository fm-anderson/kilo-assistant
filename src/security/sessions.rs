//! Short-lived, per-user and per-conversation menu and directory selections.
use super::{Security, authorization::identities};
use crate::{
    bot::{IncomingMessage, OutgoingMessage},
    profile::{DirectoryAction, LocalAction, Profile},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const SESSION_TTL: Duration = Duration::from_secs(300);
const MAX_SESSIONS: usize = 4096;

pub(super) type Key = (String, Option<String>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Session {
    Menu(usize),
    Directory(Vec<usize>),
}

#[derive(Default)]
pub(super) struct Sessions {
    active: HashMap<Key, (Session, Instant)>,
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

    pub(super) fn get(&mut self, key: &Key, now: Instant) -> Option<Session> {
        self.prune(now);
        self.active.get(key).map(|(session, _)| session.clone())
    }

    pub(super) fn open(&mut self, key: Key, session: Session, now: Instant) -> bool {
        self.prune(now);
        if self.active.len() >= MAX_SESSIONS && !self.active.contains_key(&key) {
            return false;
        }
        self.active.insert(key, (session, now));
        true
    }

    pub(super) fn close(&mut self, key: &Key) -> bool {
        self.active.remove(key).is_some()
    }
}

impl Security {
    pub(super) fn configured_reply(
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

        // Directory requests are recognized before document answering, including denied requests.
        if let Some(directory) = &profile.directory {
            if profile.configured_index(text).is_none()
                && let Some(request) = directory.request(text).or_else(|| {
                    if current.is_none() || text.starts_with('/') {
                        directory.bare_request(text)
                    } else {
                        None
                    }
                })
            {
                if let Some(key) = &key {
                    self.sessions.close(key);
                }
                if group && !self.trusted_group(message) {
                    return Some(reply("Please message me directly or use an authorized group to use this command.".into()));
                }
                if !self.has_authorized_access(message) {
                    return Some(reply("This command requires authorized access.".into()));
                }
                return Some(match directory.action(request) {
                    DirectoryAction::Reply(part) => {
                        OutgoingMessage::from_parts(message, vec![part])
                    }
                    DirectoryAction::Select(indexes, text) => {
                        if key.is_some_and(|key| {
                            self.sessions.open(key, Session::Directory(indexes), now)
                        }) {
                            reply(text)
                        } else {
                            reply(
                                "Unable to open directory selection. Please try again later."
                                    .into(),
                            )
                        }
                    }
                });
            }
            if let Some(Session::Directory(indexes)) = &current
                && !profile.is_local_command(text)
            {
                if !self.has_authorized_access(message) {
                    if let Some(key) = &key {
                        self.sessions.close(key);
                    }
                    return Some(reply("This command requires authorized access.".into()));
                }
                if let Some(part) = directory.select(indexes, text) {
                    if let Some(key) = &key {
                        self.sessions.close(key);
                    }
                    return Some(OutgoingMessage::from_parts(message, vec![part]));
                }
                if !text.is_empty() {
                    return Some(reply(directory.invalid_selection()));
                }
            }
        }

        // Commands take precedence over menu selections.
        let (index, parent) = if profile.is_local_command(text) {
            if let Some(key) = &key {
                self.sessions.close(key);
            }
            (profile.configured_index(text)?, None)
        } else {
            let Session::Menu(menu) = current? else {
                return None;
            };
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
            && self.has_authorized_access(message);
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
                if self.sessions.open(key, Session::Menu(index), now) {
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
