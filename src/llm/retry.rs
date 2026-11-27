//! Bounded transport retries for ingestion and interactive answering.
use super::LanguageModel;
use std::cell::Cell;
use std::error::Error;
use std::fmt;
use std::io;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

const MAX_RETRIES: usize = 2;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub(super) struct HttpFailure {
    status: u16,
    retry_after: Option<String>,
    message: String,
}

impl fmt::Display for HttpFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for HttpFailure {}

pub(super) fn http_failure(status: u16, retry_after: Option<&str>, message: String) -> io::Error {
    io::Error::other(HttpFailure {
        status,
        retry_after: retry_after.map(str::to_owned),
        message,
    })
}

pub(super) fn generate<T>(operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_with(operation, thread::sleep)
}

pub(super) fn retry_with<T>(
    mut operation: impl FnMut() -> io::Result<T>,
    mut sleep: impl FnMut(Duration),
) -> io::Result<T> {
    for attempt in 0..=MAX_RETRIES {
        match operation() {
            Ok(value) => return Ok(value),
            Err(error) => {
                if attempt == MAX_RETRIES {
                    return Err(error);
                }
                let Some(delay) = retry_delay(&error, attempt) else {
                    return Err(error);
                };
                eprintln!(
                    "Transient generation error; retrying request ({}/{}) after {}s: {}",
                    attempt + 1,
                    MAX_RETRIES,
                    delay.as_secs(),
                    error
                );
                sleep(delay);
            }
        }
    }
    unreachable!("retry loop always returns")
}

fn retry_delay(error: &io::Error, attempt: usize) -> Option<Duration> {
    let failure = transient_failure(error)?;
    if let Some(raw) = &failure.retry_after {
        let seconds = raw.trim().parse::<u64>().ok()?;
        let requested = Duration::from_secs(seconds);
        return (requested <= MAX_RETRY_AFTER).then_some(requested);
    }
    Some(Duration::from_secs(1_u64 << attempt))
}

fn transient_failure(error: &io::Error) -> Option<&HttpFailure> {
    let failure = error.get_ref()?.downcast_ref::<HttpFailure>()?;
    (failure.status == 408 || failure.status == 429 || (500..=599).contains(&failure.status))
        .then_some(failure)
}

const INTERACTIVE_WAIT: Duration = Duration::from_secs(20);
const INTERACTIVE_DELAYS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];

pub(crate) struct InteractiveModel<'a> {
    model: &'a dyn LanguageModel,
    pub(super) deadline: Instant,
    pub(super) waited: Rc<Cell<Duration>>,
}

impl<'a> InteractiveModel<'a> {
    pub(crate) fn new(model: &'a dyn LanguageModel, deadline: Instant) -> Self {
        Self {
            model,
            deadline,
            waited: Rc::new(Cell::new(Duration::ZERO)),
        }
    }

    pub(crate) fn with_model(&self, model: &'a dyn LanguageModel) -> Self {
        Self {
            model,
            deadline: self.deadline,
            waited: Rc::clone(&self.waited),
        }
    }
}

// Retry response/citation validation, on an optional alternate model.
pub(crate) fn with_fallback<T>(
    primary: &dyn LanguageModel,
    fallback: Option<&dyn LanguageModel>,
    mut operation: impl FnMut(&dyn LanguageModel) -> io::Result<T>,
) -> io::Result<T> {
    match (operation(primary), fallback) {
        (Err(error), Some(fallback)) if fallback_eligible(&error) => {
            eprintln!("Primary model failed; trying fallback model: {error}");
            operation(fallback)
        }
        (result, _) => result,
    }
}

pub(super) fn fallback_eligible(error: &io::Error) -> bool {
    if error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<HttpFailure>())
        .is_some()
    {
        return transient_failure(error).is_some();
    }
    matches!(
        error.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::TimedOut
    )
}

pub(crate) fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(deadline_error)
}

pub(super) fn deadline_error() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "Answer deadline exceeded")
}

impl LanguageModel for InteractiveModel<'_> {
    fn generate(&self, instructions: &str, input: &str) -> io::Result<String> {
        interactive_retry(
            &self.waited,
            || remaining(self.deadline),
            |timeout| {
                self.model
                    .generate_with_timeout(instructions, input, timeout)
            },
            thread::sleep,
        )
    }
}

pub(super) fn interactive_retry<T>(
    waited: &Cell<Duration>,
    mut remaining: impl FnMut() -> io::Result<Duration>,
    mut operation: impl FnMut(Duration) -> io::Result<T>,
    mut sleep: impl FnMut(Duration),
) -> io::Result<T> {
    for attempt in 0..=INTERACTIVE_DELAYS.len() {
        let timeout = remaining()?;
        let result = operation(timeout);
        let left = remaining()?;
        match result {
            Ok(value) => return Ok(value),
            Err(error) => {
                let Some(default_delay) = INTERACTIVE_DELAYS.get(attempt) else {
                    return Err(error);
                };
                let Some(failure) = transient_failure(&error) else {
                    return Err(error);
                };
                let delay = match &failure.retry_after {
                    Some(raw) => match raw.trim().parse::<u64>() {
                        Ok(seconds) => Duration::from_secs(seconds),
                        Err(_) => return Err(error),
                    },
                    None => *default_delay,
                };
                if delay >= left || delay > INTERACTIVE_WAIT.saturating_sub(waited.get()) {
                    return Err(error);
                }
                eprintln!(
                    "Transient answer error; retrying ({}/{}) after {}s: {}",
                    attempt + 1,
                    INTERACTIVE_DELAYS.len(),
                    delay.as_secs(),
                    error
                );
                waited.set(waited.get() + delay);
                sleep(delay);
            }
        }
    }
    unreachable!("retry loop always returns")
}
