//! Signal identities, access checks and authorization commands.
use super::store::{Grant, PAGE_SIZE};
use super::{Role, Security, invalid};
use crate::bot::IncomingMessage;
use std::{collections::HashSet, io};

// Accept only explicit E.164 numbers or canonical Signal UUIDs; never guess a country code.
pub(super) fn identity(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(digits) = value.strip_prefix('+') {
        if (7..=15).contains(&digits.len())
            && !digits.starts_with('0')
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(value.to_owned());
        }
    } else if value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Some(value.to_ascii_lowercase());
    }
    None
}

pub(crate) fn canonical_uuid(value: &str) -> Option<String> {
    identity(value)
        .filter(|id| !id.starts_with('+') && id != "00000000-0000-0000-0000-000000000000")
}

pub(crate) trait AuthorizationTransport {
    fn resolve_phone(&mut self, phone: &str) -> io::Result<Option<String>>;
    fn welcome(&mut self, uuid: &str, text: &str) -> io::Result<()>;
}

pub(super) fn identities(message: &IncomingMessage) -> impl Iterator<Item = String> + '_ {
    message
        .sender_uuid
        .as_deref()
        .and_then(canonical_uuid)
        .into_iter()
        .chain(
            message
                .sender_phone
                .as_deref()
                .and_then(identity)
                .filter(|id| id.starts_with('+')),
        )
}

pub(super) fn admin_set(value: Option<&str>) -> io::Result<HashSet<String>> {
    value.map_or_else(|| Ok(HashSet::new()), |value| {
        value.split(',').map(|part| {
            identity(part).ok_or_else(|| invalid("SIGNAL_ADMIN_NUMBERS must contain comma-separated E.164 numbers or UUIDs"))
        }).collect()
    })
}

impl Security {
    pub(crate) fn resolve_admins(
        &mut self,
        transport: &mut impl AuthorizationTransport,
    ) -> io::Result<()> {
        self.resolved_admins.clear();
        for phone in self.admins.iter().filter(|id| id.starts_with('+')) {
            match transport
                .resolve_phone(phone)?
                .and_then(|uuid| canonical_uuid(&uuid))
            {
                Some(uuid) => {
                    self.resolved_admins.insert(phone.clone(), uuid);
                }
                None => eprintln!(
                    "Configured administrator phone could not be resolved; use UUID if necessary"
                ),
            }
        }
        Ok(())
    }

    fn is_admin_id(&self, id: &str) -> bool {
        self.admins.contains(id) || self.resolved_admins.values().any(|uuid| uuid == id)
    }

    pub(super) fn is_admin(&self, message: &IncomingMessage) -> bool {
        message
            .sender_uuid
            .as_deref()
            .and_then(canonical_uuid)
            .is_some_and(|id| self.is_admin_id(&id))
    }

    pub(crate) fn role(&self, message: &IncomingMessage) -> rusqlite::Result<Role> {
        if self.is_admin(message) {
            return Ok(Role::Administrator);
        }
        let Some(uuid) = message.sender_uuid.as_deref().and_then(canonical_uuid) else {
            return Ok(Role::Public);
        };
        let exists: bool = self.store.contains(&uuid)?;
        Ok(if exists {
            Role::Authorized
        } else {
            Role::Public
        })
    }

    // Called only after group activation. Administrative arguments are not punctuation-normalized.
    pub(crate) fn command(
        &mut self,
        message: &IncomingMessage,
        profile_name: &str,
        transport: &mut impl AuthorizationTransport,
    ) -> Option<String> {
        let mut words = message.text.split_whitespace();
        let command = words.next()?;
        if !command
            .strip_prefix('/')
            .unwrap_or(command)
            .eq_ignore_ascii_case("auth")
        {
            return None;
        }
        if message.group_id.is_some() {
            return Some("Please message me directly to use this command.".into());
        }
        let action = words.next().unwrap_or("help").to_ascii_lowercase();
        if action == "check" {
            if words.next().is_some() {
                return Some("Usage: /auth check".into());
            }
            return Some(match self.role(message) {
                Ok(Role::Public) => "Access level: Public".into(),
                Ok(Role::Authorized) => "Access level: Authorized".into(),
                Ok(Role::Administrator) => "Access level: Administrator".into(),
                Err(_) => "Authorization is unavailable. Please try again later.".into(),
            });
        }
        if !self.is_admin(message) {
            return Some("This command requires administrator access.".into());
        }
        let result = match action.as_str() {
            "add" => {
                let Some(id) = words.next().and_then(identity) else {
                    return Some("Usage: /auth add <Signal UUID or +phone> [name]".into());
                };
                let label = words.collect::<Vec<_>>().join(" ");
                if label.chars().count() > 80 || label.chars().any(char::is_control) {
                    return Some("Name must contain at most 80 characters and no control characters.".into());
                }
                if self.is_admin_id(&id) { return Some("That identity is already configured as an administrator.".into()); }
                let (uuid, phone) = if id.starts_with('+') {
                    let uuid = match transport.resolve_phone(&id) {
                        Ok(Some(uuid)) => canonical_uuid(&uuid),
                        _ => None,
                    };
                    let Some(uuid) = uuid else { return Some("Could not resolve this phone number. Use /auth add with the user's Signal UUID from /whoami.".into()); };
                    (uuid, Some(id))
                } else {
                    let Some(uuid) = canonical_uuid(&id) else { return Some("Invalid Signal UUID.".into()); };
                    (uuid, None)
                };
                if self.is_admin_id(&uuid) { return Some("That identity is already configured as an administrator.".into()); }
                match self.store.grant(&uuid, phone.as_deref(), &label) {
                    Ok(Grant::Conflict) => Ok("Phone or UUID is already linked to another identity. Review /auth list and revoke the old grant before adding again.".into()),
                    Ok(Grant::Updated) => Ok("Authorization updated. No new welcome message sent.".into()),
                    Ok(Grant::Created) => {
                        let welcome = format!("Welcome to {profile_name}!\n\nYou have been granted access to all authorized user features.\n\nType /help to view available commands.");
                        let status = if transport.welcome(&uuid, &welcome).is_ok() { "Welcome message accepted by Signal." } else { "Welcome message not confirmed. Authorization remains active." };
                        Ok(format!("Authorization granted.\n{status}"))
                    }
                    Err(error) => Err(error),
                }
            }
            "remove" => {
                let Some(id) = words.next().and_then(identity) else {
                    return Some("Usage: /auth remove <Signal UUID or +phone>".into());
                };
                if words.next().is_some() {
                    return Some("Usage: /auth remove <Signal UUID or +phone>".into());
                }
                if self.is_admin_id(&id) {
                    return Some("Administrators must be removed from SIGNAL_ADMIN_NUMBERS and the bot restarted.".into());
                }
                self.store.revoke(&id).map(|count| if count == 0 { "No matching authorization found.".into() } else { "Authorization removed.".into() })
            }
            "list" => {
                let page = match words.next() {
                    None => Some(1),
                    Some(value) => value.parse::<u64>().ok().filter(|n| (1..=1_000_000).contains(n)),
                };
                let Some(page) = page.filter(|_| words.next().is_none()) else {
                    return Some("Usage: /auth list [page]".into());
                };
                self.list(page)
            }
            _ => Ok("Authorization commands:\n• /auth check\n• /auth list [page]\n• /auth add <Signal UUID or +phone> [name]\n• /auth remove <Signal UUID or +phone>".into()),
        };
        Some(result.unwrap_or_else(|_| {
            eprintln!("Authorization database operation failed");
            "Authorization is unavailable. Please try again later.".into()
        }))
    }

    fn list(&self, page: u64) -> rusqlite::Result<String> {
        let rows = self.store.page(page)?;
        let mut lines = vec![if page == 1 {
            "Authorized users".to_owned()
        } else {
            format!("Authorized users — page {page}")
        }];
        if page == 1 {
            let mut admins: Vec<_> = self.admins.iter().collect();
            admins.sort();
            for id in admins {
                if id.starts_with('+') {
                    let status = if self.resolved_admins.contains_key(id) {
                        "Admin"
                    } else {
                        "Admin (pending resolution — no access)"
                    };
                    lines.push(format!("• {id} — {status}"));
                } else if !self.resolved_admins.values().any(|uuid| uuid == id) {
                    lines.push("• Phone not available — Admin".into());
                }
            }
        }
        for (uuid, phone, label) in rows.iter().take(PAGE_SIZE as usize) {
            if uuid.as_deref().is_some_and(|id| self.is_admin_id(id)) {
                continue;
            }
            let name = if label.is_empty() {
                "Unnamed user"
            } else {
                label
            };
            let phone = phone.as_deref().unwrap_or("Phone not available");
            let status = if uuid.is_none() {
                " (Pending resolution — no access)"
            } else {
                ""
            };
            lines.push(format!("• {phone} — {name}{status}"));
        }
        if rows.is_empty() {
            lines.push("No entries on this page.".into());
        }
        if rows.len() > PAGE_SIZE as usize {
            lines.push(format!("\nNext: /auth list {}", page + 1));
        }
        Ok(lines.join("\n"))
    }
}
