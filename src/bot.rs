use std::io;

#[derive(Debug, PartialEq)]
pub enum Destination {
    Direct(String),
    Group(String),
}

pub struct Mention {
    pub number: Option<String>,
    pub start: usize,
    pub length: usize,
}

pub struct IncomingMessage {
    pub sender: String,
    pub timestamp: Option<u64>,
    pub sender_uuid: Option<String>,
    pub sender_phone: Option<String>,
    pub text: String,
    pub group_id: Option<String>,
    pub mentions: Vec<Mention>,
    pub has_attachments: bool,
}

#[derive(Clone, Debug)]
pub struct ReplyPart {
    pub text: String,
    pub attachments: Vec<String>,
}

pub struct OutgoingMessage {
    pub destination: Destination,
    pub text: String,
    pub attachments: Vec<String>,
    pub followups: Vec<ReplyPart>,
}

pub(crate) const ATTACHMENT_UNSUPPORTED: &str =
    "Attachments are not supported. Please type your question or use /help for commands.";

impl OutgoingMessage {
    pub(crate) fn new(message: &IncomingMessage, text: String) -> Self {
        Self {
            destination: match &message.group_id {
                Some(id) => Destination::Group(id.clone()),
                None => Destination::Direct(message.sender.clone()),
            },
            text,
            attachments: Vec::new(),
            followups: Vec::new(),
        }
    }

    pub(crate) fn from_parts(message: &IncomingMessage, parts: Vec<ReplyPart>) -> Self {
        let mut parts = parts.into_iter();
        let first = parts.next().expect("validated nonempty reply");
        let mut reply = Self::new(message, first.text);
        reply.attachments = first.attachments;
        reply.followups = parts.collect();
        reply
    }
}

#[cfg(test)]
pub fn handle_message(message: &IncomingMessage) -> OutgoingMessage {
    handle_message_with_answer(message, |_| {
        Ok("Document questions are not supported yet.".to_string())
    })
}

#[cfg(test)]
pub fn handle_message_with_answer(
    message: &IncomingMessage,
    answer: impl FnOnce(&str) -> io::Result<String>,
) -> OutgoingMessage {
    handle_profile_message_with_answer(message, &crate::profile::Profile::default(), answer)
}

pub(crate) fn handle_profile_message(
    message: &IncomingMessage,
    profile: &crate::profile::Profile,
) -> OutgoingMessage {
    handle_profile_message_with_answer(message, profile, |_| {
        Ok("Document questions are not supported yet.".to_string())
    })
}

pub(crate) fn handle_profile_message_with_answer(
    message: &IncomingMessage,
    profile: &crate::profile::Profile,
    answer: impl FnOnce(&str) -> io::Result<String>,
) -> OutgoingMessage {
    handle_profile_message_with_runtime(message, profile, None, answer)
}

pub(crate) fn handle_profile_message_with_runtime(
    message: &IncomingMessage,
    profile: &crate::profile::Profile,
    runtime: Option<&crate::profile::Runtime<'_>>,
    answer: impl FnOnce(&str) -> io::Result<String>,
) -> OutgoingMessage {
    if message.has_attachments {
        return OutgoingMessage::new(message, ATTACHMENT_UNSUPPORTED.into());
    }
    let question = message.text.trim();

    let text = match profile.route_with_runtime(
        question,
        message.group_id.is_some(),
        Some(message),
        runtime,
    ) {
        Some(response) => response,
        None if question.split_whitespace().count() < 3 => {
            "Please enter a complete question or type /help for available commands.".to_string()
        }
        None => match answer(question) {
            Ok(response) if !response.trim().is_empty() => response,
            Ok(_) => {
                eprintln!("Document answering returned an empty response.");
                "I couldn't answer your question right now. Please try again later.".to_string()
            }
            Err(error) => {
                eprintln!("Document answering failed: {error}");
                "I couldn't answer your question right now. Please try again later.".to_string()
            }
        },
    };

    OutgoingMessage::new(message, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_empty_messages_skip_answering() {
        for (text, expected) in [
            (" PING ", "pong"),
            ("   ", "Please send a question or use /help."),
        ] {
            let incoming = IncomingMessage {
                sender: "test-user".to_string(),
                timestamp: None,
                sender_uuid: None,
                sender_phone: None,
                text: text.to_string(),
                group_id: None,
                mentions: Vec::new(),
                has_attachments: false,
            };

            let reply = handle_message_with_answer(&incoming, |_| {
                panic!("Commands and empty messages must not call the model");
            });

            assert_eq!(reply.text, expected);
            assert_eq!(
                reply.destination,
                Destination::Direct("test-user".to_string())
            );
        }
    }

    #[test]
    fn short_unmatched_messages_skip_answering() {
        for group_id in [None, Some("group-abc".to_string())] {
            for text in ["Inspection", "Vehicle maintenance", "  SF\t91?  "] {
                let incoming = IncomingMessage {
                    sender: "test-user".to_string(),
                    timestamp: None,
                    sender_uuid: None,
                    sender_phone: None,
                    text: text.to_string(),
                    group_id: group_id.clone(),
                    mentions: Vec::new(),
                    has_attachments: false,
                };

                let reply = handle_message_with_answer(&incoming, |_| {
                    panic!("Short unmatched messages must not call the model");
                });

                assert_eq!(
                    reply.text,
                    "Please enter a complete question or type /help for available commands."
                );
                assert_eq!(
                    reply.destination,
                    match &group_id {
                        Some(id) => Destination::Group(id.clone()),
                        None => Destination::Direct("test-user".to_string()),
                    }
                );
            }
        }
    }

    #[test]
    fn three_word_questions_reach_answering() {
        let incoming = IncomingMessage {
            sender: "test-user".to_string(),
            timestamp: None,
            sender_uuid: None,
            sender_phone: None,
            text: "  What is OLVIMS?  ".to_string(),
            group_id: None,
            mentions: Vec::new(),
            has_attachments: false,
        };

        let reply = handle_message_with_answer(&incoming, |question| {
            assert_eq!(question, "What is OLVIMS?");
            Ok("Answer from supplied sources.".to_string())
        });
        assert_eq!(reply.text, "Answer from supplied sources.");
    }

    #[test]
    fn questions_use_answer_callback_and_preserve_destination() {
        for group_id in [None, Some("group-abc".to_string())] {
            let incoming = IncomingMessage {
                sender: "test-user".to_string(),
                timestamp: None,
                sender_uuid: None,
                sender_phone: None,
                text: "  What is SF 91?  ".to_string(),
                group_id,
                mentions: Vec::new(),
                has_attachments: false,
            };

            let reply = handle_message_with_answer(&incoming, |question| {
                assert_eq!(question, "What is SF 91?");
                Ok("Answer from supplied sources.".to_string())
            });

            assert_eq!(reply.text, "Answer from supplied sources.");

            let expected_destination = match &incoming.group_id {
                Some(group_id) => Destination::Group(group_id.clone()),
                None => Destination::Direct("test-user".to_string()),
            };

            assert_eq!(reply.destination, expected_destination);
        }
    }

    #[test]
    fn failed_or_empty_answers_produce_a_fallback() {
        let incoming = IncomingMessage {
            sender: "test-user".to_string(),
            timestamp: None,
            sender_uuid: None,
            sender_phone: None,
            text: "What is SF 91?".to_string(),
            group_id: Some("group-abc".to_string()),
            mentions: Vec::new(),
            has_attachments: false,
        };

        for outcome in [
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Model request timed out",
            )),
            Ok("   ".to_string()),
        ] {
            let reply = handle_message_with_answer(&incoming, |_| outcome);

            assert_eq!(
                reply.text,
                "I couldn't answer your question right now. Please try again later."
            );
            assert_eq!(
                reply.destination,
                Destination::Group("group-abc".to_string())
            );
        }
    }
}
