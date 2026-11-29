//! Feedback for accepted document questions.
use super::{protocol::validate_send_response, socket::Session};
use crate::bot::IncomingMessage;
use serde_json::{Value, json};
use std::{io::Write, sync::mpsc, thread, time::Duration};

const REFRESH: Duration = Duration::from_secs(10);
const SEARCHING: &str = "\u{1f50d}";
const COMPLETE: &str = "\u{2705}";

pub(super) struct Outcome {
    success: bool,
    reacted: bool,
}

fn destination(message: &IncomingMessage) -> Value {
    match &message.group_id {
        Some(group) => json!({"groupId": group}),
        None => json!({"recipient": [message.sender_uuid.as_deref().unwrap_or(&message.sender)]}),
    }
}

pub(super) fn reaction_params(
    message: &IncomingMessage,
    emoji: &str,
    remove: bool,
) -> Option<Value> {
    let timestamp = message.timestamp?;
    let mut params = destination(message);
    params["targetAuthor"] = json!(message.sender_uuid.as_deref().unwrap_or(&message.sender));
    params["targetTimestamp"] = json!(timestamp);
    params["emoji"] = json!(emoji);
    params["remove"] = json!(remove);
    Some(params)
}

impl Session {
    fn feedback_request(&mut self, method: &str, mut params: Value) -> bool {
        let result = self
            .exchange(|writer, account, id| {
                if let Some(account) = account {
                    params["account"] = json!(account);
                }
                writeln!(
                    writer,
                    "{}",
                    json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params})
                )
            })
            .and_then(|response| validate_send_response(&response));
        if result.is_err() {
            // Never log request parameters or remote error payloads.
            eprintln!("Signal feedback request failed: {method}");
        }
        result.is_ok()
    }

    fn typing(&mut self, message: &IncomingMessage, stop: bool) -> bool {
        let mut params = destination(message);
        params["stop"] = json!(stop);
        self.feedback_request("sendTyping", params)
    }

    fn reaction(&mut self, message: &IncomingMessage, emoji: &str, remove: bool) -> bool {
        reaction_params(message, emoji, remove)
            .is_some_and(|params| self.feedback_request("sendReaction", params))
    }

    pub(crate) fn with_feedback<T>(
        &mut self,
        message: &IncomingMessage,
        answer: impl FnOnce() -> (T, bool),
    ) -> T {
        self.with_feedback_interval(message, REFRESH, answer)
    }

    pub(super) fn with_feedback_interval<T>(
        &mut self,
        message: &IncomingMessage,
        refresh: Duration,
        answer: impl FnOnce() -> (T, bool),
    ) -> T {
        let (result, success, reacted) = thread::scope(|scope| {
            let (done, wait) = mpsc::channel::<()>();
            let session = &mut *self;
            let worker = scope.spawn(move || {
                let reacted = session.reaction(message, SEARCHING, false);
                let typing = session.typing(message, false);
                while let Err(mpsc::RecvTimeoutError::Timeout) = wait.recv_timeout(refresh) {
                    if typing {
                        session.typing(message, false);
                    }
                }
                if typing {
                    session.typing(message, true);
                }
                reacted
            });
            let (result, success) = answer();
            drop(done);
            let reacted = worker.join().unwrap_or(false);
            (result, success, reacted)
        });
        self.feedback = Some(Outcome { success, reacted });
        result
    }

    pub(super) fn finish_feedback(&mut self, message: &IncomingMessage, acknowledged: bool) {
        if let Some(outcome) = self.feedback.take() {
            if acknowledged && outcome.success {
                // Signal replaces previous reaction to the same message.
                if !self.reaction(message, COMPLETE, false) && outcome.reacted {
                    self.reaction(message, SEARCHING, true);
                }
            } else if outcome.reacted {
                self.reaction(message, SEARCHING, true);
            }
        }
    }
}
