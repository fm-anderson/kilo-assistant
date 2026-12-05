use super::LanguageModel;
use reqwest::blocking::Client;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER};
use serde::Deserialize;
use std::io;
use std::time::Duration;

const ENDPOINT: &str = "https://openrouter.ai/api/v1/chat/completions";

pub struct OpenRouter {
    client: Client,
    model: String,
}

impl OpenRouter {
    pub fn new(key: &str, model: String) -> io::Result<Self> {
        let mut authorization = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "OPENROUTER_KEY contains invalid header characters",
            )
        })?;

        authorization.set_sensitive(true);

        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, authorization);

        let client = Client::builder()
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(request_error)?;

        Ok(Self { client, model })
    }
}

impl LanguageModel for OpenRouter {
    fn generate(&self, instructions: &str, input: &str) -> io::Result<String> {
        self.generate_with_timeout(instructions, input, Duration::from_secs(60))
    }

    fn generate_with_timeout(
        &self,
        instructions: &str,
        input: &str,
        timeout: Duration,
    ) -> io::Result<String> {
        super::log_generation("openrouter", &self.model, || {
            let body = build_request(&self.model, instructions, input);

            let response = self
                .client
                .post(ENDPOINT)
                .timeout(timeout)
                .json(&body)
                .send()
                .map_err(request_error)?;

            let status = response.status();

            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);

            if !status.is_success() {
                return Err(http_error(status.as_u16(), retry_after.as_deref()));
            }

            let bytes = response.bytes().map_err(request_error)?;
            parse_response(&bytes)
        })
    }
}

pub(super) fn build_request(model: &str, instructions: &str, input: &str) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "messages": [
            {
                "role": "system",
                "content": instructions
            },
            {
                "role": "user",
                "content": input
            }
        ],
        "stream": false,
        "max_tokens": 4096
    })
}

pub(super) fn http_error(status: u16, retry_after: Option<&str>) -> io::Error {
    let explanation = match status {
        400 | 422 => "request rejected",
        401 => "authentication failed; check OPENROUTER_KEY",
        402 => "account credit or spending limit prevents this request",
        403 => "access denied",
        404 => "model or endpoint unavailable; check OPENROUTER_MODEL",
        408 => "request timed out",
        429 => "rate limit or quota exceeded",
        500..=599 => "provider unavailable or service error",
        _ => "request failed",
    };

    super::retry::http_failure(
        status,
        retry_after,
        format!("OpenRouter HTTP {status}: {explanation}"),
    )
}

fn request_error(error: reqwest::Error) -> io::Error {
    if error.is_timeout() {
        io::Error::new(io::ErrorKind::TimedOut, "OpenRouter request timed out")
    } else {
        io::Error::other("OpenRouter transport request failed")
    }
}

#[derive(Deserialize)]
struct Completion {
    #[serde(default)]
    choices: Vec<Choice>,
    error: Option<serde_json::Value>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
}

pub(super) fn parse_response(bytes: &[u8]) -> io::Result<String> {
    let result: Completion = serde_json::from_slice(bytes)
        .map_err(|_| invalid_response("OpenRouter returned an invalid response"))?;

    if result.error.is_some() {
        return Err(io::Error::other(
            "OpenRouter returned a provider error instead of an answer",
        ));
    }

    let choice = result
        .choices
        .first()
        .ok_or_else(|| invalid_response("OpenRouter returned no answer choices"))?;

    match choice.finish_reason.as_deref() {
        Some("stop") => {}
        Some("length") => {
            return Err(invalid_response(
                "OpenRouter answer was truncated by the token limit",
            ));
        }
        _ => {
            return Err(invalid_response(
                "OpenRouter did not finish with a normal text answer",
            ));
        }
    }

    let answer = choice
        .message
        .content
        .as_deref()
        .map(str::trim)
        .filter(|answer| !answer.is_empty())
        .ok_or_else(|| invalid_response("OpenRouter returned an empty answer"))?;

    if let Some(usage) = result.usage {
        eprintln!(
            "OpenRouter tokens: {} input, {} output, {} total",
            usage.prompt_tokens, usage.completion_tokens, usage.total_tokens
        );
    }

    Ok(answer.to_string())
}

fn invalid_response(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
