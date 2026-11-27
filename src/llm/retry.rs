//! Bounded retry policy for transient hosted generation failures during ingestion.
//! Answering requests are not retried by this layer.
use std::error::Error;
use std::fmt;
use std::io;
use std::thread;
use std::time::Duration;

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
    let failure = error.get_ref()?.downcast_ref::<HttpFailure>()?;
    if failure.status != 408 && failure.status != 429 && !(500..=599).contains(&failure.status) {
        return None;
    }
    if let Some(raw) = &failure.retry_after {
        let seconds = raw.trim().parse::<u64>().ok()?;
        let requested = Duration::from_secs(seconds);
        return (requested <= MAX_RETRY_AFTER).then_some(requested);
    }
    Some(Duration::from_secs(1_u64 << attempt))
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
}
