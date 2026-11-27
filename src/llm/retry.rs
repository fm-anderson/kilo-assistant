//! Bounded transport retries for ingestion and interactive answering.
use super::LanguageModel;
use std::cell::Cell;
use std::error::Error;
use std::fmt;
use std::io;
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

fn retry_with<T>(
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

/// One wrapper per user question, shared by all Smart RAG model calls.
pub(crate) struct InteractiveModel<'a> {
    model: &'a dyn LanguageModel,
    deadline: Instant,
    waited: Cell<Duration>,
}

impl<'a> InteractiveModel<'a> {
    pub(crate) fn new(model: &'a dyn LanguageModel, deadline: Instant) -> Self {
        Self {
            model,
            deadline,
            waited: Cell::new(Duration::ZERO),
        }
    }
}

pub(crate) fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(deadline_error)
}

fn deadline_error() -> io::Error {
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

fn interactive_retry<T>(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_rate_limits_and_server_errors_but_not_other_failures() {
        for status in [429, 503] {
            let mut calls = 0;
            let mut waits = Vec::new();
            let result = retry_with(
                || {
                    calls += 1;
                    if calls == 1 {
                        Err(http_failure(status, None, format!("HTTP {status}")))
                    } else {
                        Ok("success")
                    }
                },
                |delay| waits.push(delay),
            );
            assert_eq!(result.unwrap(), "success");
            assert_eq!(calls, 2);
            assert_eq!(waits, [Duration::from_secs(1)]);
        }
        for status in [400, 401, 402, 403, 404, 422] {
            let mut calls = 0;
            let result: io::Result<()> = retry_with(
                || {
                    calls += 1;
                    Err(http_failure(status, None, format!("HTTP {status}")))
                },
                |_| panic!("non-transient status must not sleep"),
            );
            assert!(result.is_err());
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn retry_after_is_respected_and_long_waits_preserve_failure() {
        let mut waits = Vec::new();
        let mut calls = 0;
        let result = retry_with(
            || {
                calls += 1;
                if calls == 1 {
                    Err(http_failure(429, Some("3"), "429".into()))
                } else {
                    Ok(())
                }
            },
            |delay| waits.push(delay),
        );
        result.unwrap();
        assert_eq!(waits, [Duration::from_secs(3)]);
        assert_eq!(calls, 2);

        for header in ["120", "Wed, 21 Oct 2026 07:28:00 GMT"] {
            let mut calls = 0;
            let result: io::Result<()> = retry_with(
                || {
                    calls += 1;
                    Err(http_failure(429, Some(header), "429".into()))
                },
                |_| panic!("must not override Retry-After"),
            );
            assert!(result.is_err());
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn retry_budget_is_bounded_and_preserves_final_error() {
        let mut calls = 0;
        let mut waits = Vec::new();
        let error = retry_with::<()>(
            || {
                calls += 1;
                Err(http_failure(503, None, "service unavailable".into()))
            },
            |delay| waits.push(delay),
        )
        .unwrap_err();
        assert_eq!(calls, 3);
        assert_eq!(waits, [Duration::from_secs(1), Duration::from_secs(2)]);
        assert_eq!(error.to_string(), "service unavailable");
    }

    // Use virtual time so policy tests do not sleep or depend on wall-clock timing.
    struct VirtualClock {
        left: Cell<Duration>,
        waited: Cell<Duration>,
    }

    impl VirtualClock {
        fn new(seconds: u64) -> Self {
            Self {
                left: Cell::new(Duration::from_secs(seconds)),
                waited: Cell::new(Duration::ZERO),
            }
        }

        fn advance(&self, duration: Duration) {
            self.left.set(self.left.get().saturating_sub(duration));
        }

        fn run<T>(&self, operation: impl FnMut(Duration) -> io::Result<T>) -> io::Result<T> {
            interactive_retry(
                &self.waited,
                || {
                    let left = self.left.get();
                    if left.is_zero() {
                        Err(deadline_error())
                    } else {
                        Ok(left)
                    }
                },
                operation,
                |delay| self.advance(delay),
            )
        }
    }

    #[test]
    fn interactive_recovers_after_rate_limit_and_server_error() {
        let clock = VirtualClock::new(60);
        let mut timeouts = Vec::new();
        let result = clock.run(|timeout| {
            timeouts.push(timeout.as_secs());
            clock.advance(Duration::from_secs(2));
            match timeouts.len() {
                1 => Err(http_failure(429, None, "rate limit".into())),
                2 => Err(http_failure(503, None, "unavailable".into())),
                _ => Ok("answer"),
            }
        });
        assert_eq!(result.unwrap(), "answer");
        assert_eq!(timeouts, [60, 55, 43]);
        assert_eq!(clock.waited.get(), Duration::from_secs(13));
    }

    #[test]
    fn interactive_wait_budget_is_shared_by_multiple_model_calls() {
        let clock = VirtualClock::new(60);
        let mut calls = 0;
        clock
            .run(|_| {
                calls += 1;
                if calls == 1 {
                    Err(http_failure(429, Some("18"), "rate limit".into()))
                } else {
                    Ok(())
                }
            })
            .unwrap();
        assert_eq!(clock.waited.get(), Duration::from_secs(18));
        let mut research_calls = 0;
        let error = clock
            .run::<()>(|_| {
                research_calls += 1;
                Err(http_failure(429, None, "research rate limit".into()))
            })
            .unwrap_err();
        assert_eq!(research_calls, 1);
        assert_eq!(error.to_string(), "research rate limit");
        assert_eq!(clock.waited.get(), Duration::from_secs(18));
    }

    #[test]
    fn interactive_stops_at_attempt_limit_and_preserves_error() {
        let clock = VirtualClock::new(60);
        let mut calls = 0;
        let error = clock
            .run::<()>(|_| {
                calls += 1;
                Err(http_failure(408, None, format!("attempt {calls}")))
            })
            .unwrap_err();
        assert_eq!(calls, 3);
        assert_eq!(clock.waited.get(), Duration::from_secs(13));
        assert_eq!(error.to_string(), "attempt 3");
    }

    #[test]
    fn interactive_does_not_retry_permanent_errors_or_invalid_retry_after() {
        for (status, header) in [
            (401, None),
            (402, None),
            (429, Some("21")),
            (429, Some("invalid")),
        ] {
            let clock = VirtualClock::new(60);
            let mut calls = 0;
            let error = clock
                .run::<()>(|_| {
                    calls += 1;
                    Err(http_failure(status, header, "original error".into()))
                })
                .unwrap_err();
            assert_eq!(calls, 1);
            assert_eq!(clock.waited.get(), Duration::ZERO);
            assert_eq!(error.to_string(), "original error");
        }
        let clock = VirtualClock::new(60);
        let mut calls = 0;
        let error = clock
            .run::<()>(|_| {
                calls += 1;
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid model response",
                ))
            })
            .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn interactive_deadline_prevents_late_retries_and_successes() {
        let clock = VirtualClock::new(60);
        let mut calls = 0;
        let error = clock
            .run::<()>(|_| {
                calls += 1;
                clock.advance(Duration::from_secs(57));
                Err(http_failure(429, None, "rate limit".into()))
            })
            .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(clock.waited.get(), Duration::ZERO);
        assert_eq!(error.to_string(), "rate limit");

        let clock = VirtualClock::new(5);
        let error = clock
            .run(|_| {
                clock.advance(Duration::from_secs(5));
                Ok("late answer")
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            clock
                .run::<()>(|_| panic!("expired deadline must not call model"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn interactive_wrapper_passes_remaining_time_to_transport() {
        struct TimedModel(Cell<usize>);
        impl LanguageModel for TimedModel {
            fn generate(&self, _: &str, _: &str) -> io::Result<String> {
                panic!("interactive answering must use the timed transport")
            }
            fn generate_with_timeout(
                &self,
                _: &str,
                _: &str,
                timeout: Duration,
            ) -> io::Result<String> {
                assert!(timeout > Duration::ZERO && timeout <= Duration::from_secs(60));
                let calls = self.0.get() + 1;
                self.0.set(calls);
                if calls == 1 {
                    Err(http_failure(429, Some("0"), "rate limit".into()))
                } else {
                    Ok("answer".into())
                }
            }
        }
        let transport = TimedModel(Cell::new(0));
        let model = InteractiveModel::new(&transport, Instant::now() + Duration::from_secs(60));
        assert_eq!(model.generate("instructions", "input").unwrap(), "answer");
        assert_eq!(transport.0.get(), 2);
    }
}
