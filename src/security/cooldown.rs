//! Bounded, process-local question cooldowns.
use super::authorization::identities;
use crate::bot::IncomingMessage;
use std::{
    collections::HashMap,
    io,
    time::{Duration, Instant},
};

const MAX_COOLDOWN_USERS: usize = 4096;
pub(super) const MAX_QUESTION_BYTES: usize = 8192;
pub(super) struct Cooldown {
    pub(super) duration: Duration,
    pub(super) recent: HashMap<String, Instant>,
    pub(super) capacity: usize,
}

impl Cooldown {
    pub(super) fn new(duration: Duration) -> Self {
        Self {
            duration,
            recent: HashMap::new(),
            capacity: MAX_COOLDOWN_USERS,
        }
    }

    pub(super) fn answer(
        &mut self,
        message: &IncomingMessage,
        admin: bool,
        question: &str,
        answer: impl FnOnce(&str) -> io::Result<String>,
    ) -> io::Result<String> {
        if question.len() > MAX_QUESTION_BYTES {
            return Ok("Your question is too long. Please send a shorter question.".into());
        }
        if admin || self.duration.is_zero() {
            return answer(question);
        }
        let Some(id) = identities(message).next() else {
            return Ok("Your Signal identity is unavailable. Please try again later.".into());
        };
        if let Some(reason) = self.blocked(&id, Instant::now()) {
            return Ok(reason);
        }
        // Count attempted answers, including failures; start cooldown after processing finishes.
        let result = answer(question);
        self.recent.insert(id, Instant::now());
        result
    }

    pub(super) fn blocked(&mut self, id: &str, now: Instant) -> Option<String> {
        self.recent
            .retain(|_, at| now.saturating_duration_since(*at) < self.duration);
        if let Some(at) = self.recent.get(id) {
            let remaining = self
                .duration
                .saturating_sub(now.saturating_duration_since(*at));
            let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
            return Some(format!(
                "Please wait {seconds}s before asking another document question."
            ));
        }
        if self.recent.len() >= self.capacity {
            return Some("The assistant is busy. Please try again later.".into());
        }
        None
    }
}
