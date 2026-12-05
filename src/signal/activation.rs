use crate::bot::{IncomingMessage, Mention};
use std::io;

pub(crate) struct GroupActivation {
    prefix: String,
    account: Option<String>,
}

impl GroupActivation {
    pub(crate) fn load() -> io::Result<Self> {
        let values = crate::llm::read_dotenv()?;
        let name =
            crate::llm::setting(&values, "SIGNAL_BOT_NAME")?.unwrap_or_else(|| "kilo".to_string());
        let account = crate::llm::setting(&values, "SIGNAL_ACCOUNT")?;
        Self::new(&name, account)
    }

    pub(super) fn new(name: &str, account: Option<String>) -> io::Result<Self> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SIGNAL_BOT_NAME must contain only letters, digits, underscores or hyphens",
            ));
        }
        Ok(Self {
            prefix: format!("!{name}"),
            account,
        })
    }

    pub(super) fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    pub(super) fn log(&self) {
        eprintln!(
            "Group activation: {} <message> or native mention",
            self.prefix
        );
    }

    fn matches_mention(&self, mention: &Mention) -> bool {
        self.account
            .as_deref()
            .is_some_and(|account| mention.number.as_deref() == Some(account))
    }

    /// Ignore group traffic before answering.
    pub(crate) fn prepare(&self, message: &mut IncomingMessage) -> bool {
        if message.group_id.is_none() {
            return true;
        }

        let mut spans: Vec<_> = message
            .mentions
            .iter()
            .filter(|mention| self.matches_mention(mention) && mention.length > 0)
            .filter_map(|mention| {
                let start = utf16_byte_offset(&message.text, mention.start)?;
                let end =
                    utf16_byte_offset(&message.text, mention.start.checked_add(mention.length)?)?;
                Some((start, end))
            })
            .collect();
        let mentioned = !spans.is_empty();

        // Remove bot's verified mention spans; keep the rest of the message.
        let mut text = String::new();
        if mentioned {
            spans.sort_unstable();
            let mut cursor = 0;
            for (start, end) in spans {
                if start >= cursor {
                    text.push_str(&message.text[cursor..start]);
                    text.push(' ');
                }
                cursor = cursor.max(end);
            }
            text.push_str(&message.text[cursor..]);
        } else {
            text.push_str(&message.text);
        }

        let trimmed = text.trim();
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        let prefixed = trimmed[..end].eq_ignore_ascii_case(&self.prefix);
        if !mentioned && !prefixed {
            return false;
        }
        message.text = if prefixed {
            trimmed[end..].trim()
        } else {
            trimmed
        }
        .to_owned();
        true
    }
}

fn utf16_byte_offset(text: &str, offset: usize) -> Option<usize> {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        if units == offset {
            return Some(index);
        }
        units += character.len_utf16();
        if units > offset {
            return None;
        }
    }
    (units == offset).then_some(text.len())
}
