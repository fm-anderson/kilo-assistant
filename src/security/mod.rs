//! Persistent authorization and bounded, process-local question cooldowns.
mod authorization;
mod cooldown;
mod sessions;
mod store;
#[cfg(test)]
mod tests;

use crate::bot::{Destination, IncomingMessage, OutgoingMessage};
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

impl Security {
    pub(crate) fn load(index: &Path) -> io::Result<Self> {
        let values = crate::llm::read_dotenv()?;
        let admins = admin_set(crate::llm::setting(&values, "SIGNAL_ADMIN_NUMBERS")?.as_deref())?;
        let seconds = cooldown_seconds(
            crate::llm::setting(&values, "SIGNAL_QUESTION_COOLDOWN_SECS")?.as_deref(),
        )?;
        let path =
            crate::llm::setting(&values, "BOT_STATE_DB")?.unwrap_or_else(|| "bot.db".to_string());
        let store = Store::open(Path::new(&path), index)?;
        let security = Self::new(store, admins, Duration::from_secs(seconds));
        eprintln!(
            "Authorization administrators configured: {} | Question cooldown: {seconds}s",
            security.admins.len()
        );
        Ok(security)
    }

    fn new(store: Store, admins: HashSet<String>, duration: Duration) -> Self {
        Self {
            store,
            admins,
            resolved_admins: HashMap::new(),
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
        let key = sessions::Sessions::key(message);
        let local = if let Some(text) = self.command(message, profile.name(), transport) {
            if let Some(key) = &key {
                self.sessions.close(key);
            }
            Some(text)
        } else {
            self.menu_reply(message, profile, key)
        };
        if let Some(text) = local {
            return OutgoingMessage {
                destination: match &message.group_id {
                    Some(id) => Destination::Group(id.clone()),
                    None => Destination::Direct(message.sender.clone()),
                },
                text,
            };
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
        if message.group_id.is_none() && profile.is_help(&message.text) {
            reply
                .text
                .push_str("\n\nAuthorization:\n• /auth check — Your access level");
            if admin {
                reply.text.push_str("\n• /auth — Manage authorization");
            }
        }
        reply
    }
}
