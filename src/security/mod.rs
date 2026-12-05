//! Persistent authorization and bounded, process-local question cooldowns.
mod authorization;
mod cooldown;
mod sessions;
mod store;
#[cfg(test)]
mod tests;

use crate::bot::{ATTACHMENT_UNSUPPORTED, IncomingMessage, OutgoingMessage};
use authorization::admin_set;
pub(crate) use authorization::{AuthorizationTransport, canonical_uuid};
use cooldown::Cooldown;
use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
    time::Duration,
};
use store::Store;

const DEFAULT_COOLDOWN_SECS: u64 = 10;
const MAX_COOLDOWN_SECS: u64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Public,
    Authorized,
    Administrator,
}

pub(crate) struct Security {
    store: Store,
    admins: HashSet<String>,
    resolved_admins: HashMap<String, String>,
    authorized_groups: HashSet<String>,
    cooldown: Cooldown,
    sessions: sessions::Sessions,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn cooldown_seconds(value: Option<&str>) -> io::Result<u64> {
    match value {
        None => Ok(DEFAULT_COOLDOWN_SECS),
        Some(value) => value
            .parse::<u64>()
            .ok()
            .filter(|n| *n <= MAX_COOLDOWN_SECS)
            .ok_or_else(|| {
                invalid("SIGNAL_QUESTION_COOLDOWN_SECS must be an integer from 0 to 3600")
            }),
    }
}

// Signal group identifiers are opaque, case-sensitive standard Base64 strings.
fn group_set(value: Option<&str>) -> io::Result<HashSet<String>> {
    let Some(value) = value else {
        return Ok(HashSet::new());
    };
    if value.trim().is_empty() {
        return Ok(HashSet::new());
    }
    value
        .split(',')
        .map(|part| {
            let id = part.trim();
            // Signal v2 IDs are 32 bytes; legacy IDs are 16 bytes.
            let body = if id.len() == 44 {
                id.strip_suffix('=')
            } else if id.len() == 24 {
                id.strip_suffix("==")
            } else {
                None
            };
            if body.is_some_and(|s| {
                s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
            }) {
                Ok(id.to_owned())
            } else {
                Err(invalid(
                    "SIGNAL_AUTHORIZED_GROUPS contains an invalid Signal group ID",
                ))
            }
        })
        .collect()
}

impl Security {
    fn trusted_group(&self, message: &IncomingMessage) -> bool {
        message
            .group_id
            .as_ref()
            .is_some_and(|id| self.authorized_groups.contains(id))
    }

    fn has_authorized_access(&self, message: &IncomingMessage) -> bool {
        if message.group_id.is_some() {
            self.trusted_group(message)
        } else {
            matches!(
                self.role(message),
                Ok(Role::Authorized | Role::Administrator)
            )
        }
    }

    pub(crate) fn load(index: &Path) -> io::Result<Self> {
        let values = crate::llm::read_dotenv()?;
        let admins = admin_set(crate::llm::setting(&values, "SIGNAL_ADMIN_NUMBERS")?.as_deref())?;
        let seconds = cooldown_seconds(
            crate::llm::setting(&values, "SIGNAL_QUESTION_COOLDOWN_SECS")?.as_deref(),
        )?;
        let path =
            crate::llm::setting(&values, "BOT_STATE_DB")?.unwrap_or_else(|| "bot.db".to_string());
        let groups_value = match std::env::var("SIGNAL_AUTHORIZED_GROUPS") {
            Ok(value) => Some(value),
            Err(std::env::VarError::NotPresent) => values.get("SIGNAL_AUTHORIZED_GROUPS").cloned(),
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(invalid("SIGNAL_AUTHORIZED_GROUPS is not valid Unicode"));
            }
        };

        let groups = group_set(groups_value.as_deref())?;
        let store = Store::open(Path::new(&path), index)?;
        let mut security = Self::new(store, admins, Duration::from_secs(seconds));
        security.authorized_groups = groups;
        eprintln!(
            "Authorization administrators configured: {} | Trusted groups: {} | Question cooldown: {seconds}s",
            security.admins.len(),
            security.authorized_groups.len()
        );
        Ok(security)
    }

    fn new(store: Store, admins: HashSet<String>, duration: Duration) -> Self {
        Self {
            store,
            admins,
            resolved_admins: HashMap::new(),
            authorized_groups: HashSet::new(),
            cooldown: Cooldown::new(duration),
            sessions: sessions::Sessions::default(),
        }
    }

    pub(crate) fn handle<T: AuthorizationTransport>(
        &mut self,
        message: &IncomingMessage,
        profile: &crate::profile::Profile,
        runtime: Option<&crate::profile::Runtime<'_>>,
        transport: &mut T,
        answer: impl FnOnce(&str, &mut T) -> io::Result<String>,
    ) -> OutgoingMessage {
        if message.has_attachments {
            return OutgoingMessage::new(message, ATTACHMENT_UNSUPPORTED.into());
        }
        let key = sessions::Sessions::key(message);
        let local = if let Some(text) = self.command(message, profile.name(), transport) {
            if let Some(key) = &key {
                self.sessions.close(key);
            }
            Some(OutgoingMessage::new(message, text))
        } else {
            self.configured_reply(message, profile, key)
        };
        if let Some(reply) = local {
            return reply;
        }
        let admin = self.is_admin(message);
        let mut reply = crate::bot::handle_profile_message_with_runtime(
            message,
            profile,
            runtime,
            |question| {
                self.cooldown.answer(message, admin, question, |question| {
                    answer(question, transport)
                })
            },
        );
        if profile.is_help(&message.text) {
            let group = message.group_id.is_some();
            reply.text = profile.help_with_access(group, self.has_authorized_access(message));
            if !group {
                reply
                    .text
                    .push_str("\n\n**Authorization**\n• **/auth check** — Your access level");
                if admin {
                    reply.text.push_str("\n• **/auth** — Manage authorization");
                }
            }
            reply
                .text
                .push_str("\n\n**Selections**\n• **/cancel** — Cancel an active selection");
        }
        reply
    }
}
