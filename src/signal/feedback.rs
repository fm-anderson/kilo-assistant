//! Feedback for document questions and outgoing attachments.
use super::{protocol::validate_send_response, socket::Session};
use crate::bot::IncomingMessage;
use serde_json::{Value, json};
use std::{io::Write, sync::mpsc, thread, time::Duration};

const REFRESH: Duration = Duration::from_secs(10);
const SEARCHING: &str = "\u{1f50d}";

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

    pub(super) fn typing(&mut self, message: &IncomingMessage, stop: bool) -> bool {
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
        answer: impl FnOnce() -> T,
    ) -> T {
        self.with_feedback_interval(message, REFRESH, answer)
    }

    pub(super) fn with_feedback_interval<T>(
        &mut self,
        message: &IncomingMessage,
        refresh: Duration,
        answer: impl FnOnce() -> T,
    ) -> T {
        let (result, reacted) = thread::scope(|scope| {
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
            let result = answer();
            drop(done);
            let reacted = worker.join().unwrap_or(false);
            (result, reacted)
        });
        self.search_reacted = reacted;
        result
    }

    pub(super) fn finish_feedback(&mut self, message: &IncomingMessage) {
        if std::mem::take(&mut self.search_reacted) && !self.is_broken() {
            self.reaction(message, SEARCHING, true);
        }
    }
}
