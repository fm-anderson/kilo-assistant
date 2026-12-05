use super::LanguageModel;
use reqwest::blocking::Client;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER};
use serde_json::Value;
use std::io;
use std::time::Duration;

const ENDPOINT: &str = "https://api.openai.com/v1/responses";

pub struct OpenAi {
    client: Client,
    model: String,
}

impl OpenAi {
    pub fn new(key: &str, model: String) -> io::Result<Self> {
        let mut authorization = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "OPENAI_KEY contains invalid header characters",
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

impl LanguageModel for OpenAi {
    fn generate(&self, instructions: &str, input: &str) -> io::Result<String> {
        self.generate_with_timeout(instructions, input, Duration::from_secs(60))
    }

    fn generate_with_timeout(
        &self,
        instructions: &str,
        input: &str,
        timeout: Duration,
    ) -> io::Result<String> {
        super::log_generation("openai", &self.model, || {
            let response = self
                .client
                .post(ENDPOINT)
                .timeout(timeout)
                .json(&build_request(&self.model, instructions, input))
                .send()
                .map_err(request_error)?;
            let status = response.status();
            if !status.is_success() {
                let retry_after = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|value| value.to_str().ok());
                return Err(http_error(status.as_u16(), retry_after));
            }
            let bytes = response.bytes().map_err(request_error)?;
            parse_response(&bytes)
        })
    }
}

pub(super) fn build_request(model: &str, instructions: &str, input: &str) -> Value {
    serde_json::json!({
        "model": model,
        "instructions": instructions,
        "input": input,
        "store": false,
        "stream": false,
        "max_output_tokens": 8192
    })
}

// Avoid logging provider bodies, which may echo credentials or source text.
pub(super) fn http_error(status: u16, retry_after: Option<&str>) -> io::Error {
    let explanation = match status {
        400 | 422 => "request rejected; check model and parameter support",
        401 => "authentication failed; check OPENAI_KEY",
        402 => "account credit or spending limit prevents this request",
        403 => "access denied; check project and model permissions",
        404 => "model or endpoint unavailable; check OPENAI_MODEL",
        408 => "request timed out",
        429 => "rate limit or quota exceeded",
        500..=599 => "service unavailable or server error",
        _ => "request failed",
    };
    super::retry::http_failure(
        status,
        retry_after,
        format!("OpenAI HTTP {status}: {explanation}"),
    )
}

fn request_error(error: reqwest::Error) -> io::Error {
    if error.is_timeout() {
        io::Error::new(io::ErrorKind::TimedOut, "OpenAI request timed out")
    } else {
        io::Error::other("OpenAI transport request failed")
    }
}

pub(super) fn parse_response(bytes: &[u8]) -> io::Result<String> {
    let result: Value = serde_json::from_slice(bytes)
        .map_err(|_| invalid_response("OpenAI returned invalid JSON"))?;
    if let Some(usage) = result.get("usage")
        && let (Some(input), Some(output), Some(total)) = (
            usage["input_tokens"].as_u64(),
            usage["output_tokens"].as_u64(),
            usage["total_tokens"].as_u64(),
        )
    {
        let reasoning = usage["output_tokens_details"]["reasoning_tokens"].as_u64();
        eprintln!("OpenAI tokens: {input} input, {output} output, {total} total");
        if let Some(reasoning) = reasoning {
            eprintln!("OpenAI reasoning tokens: {reasoning} (included in output)");
        }
    }
    match result["status"].as_str() {
        Some("completed") => {}
        Some("incomplete") => {
            return Err(invalid_response(
                "OpenAI response incomplete; token limit or content filter",
            ));
        }
        _ => return Err(invalid_response("OpenAI response did not complete")),
    }
    let items = result["output"]
        .as_array()
        .ok_or_else(|| invalid_response("OpenAI response missing output"))?;
    let mut answer = String::new();
    for item in items {
        match item["type"].as_str() {
            Some("reasoning") => continue,
            Some("message")
                if item["role"].as_str() == Some("assistant")
                    && item["status"].as_str() == Some("completed") => {}
            _ => return Err(invalid_response("OpenAI returned unexpected output item")),
        }
        let content = item["content"]
            .as_array()
            .ok_or_else(|| invalid_response("OpenAI message missing content"))?;
        for part in content {
            match part["type"].as_str() {
                Some("output_text") => answer.push_str(
                    part["text"]
                        .as_str()
                        .ok_or_else(|| invalid_response("OpenAI output text missing"))?,
                ),
                Some("refusal") => return Err(invalid_response("OpenAI refused the request")),
                _ => {
                    return Err(invalid_response(
                        "OpenAI returned unexpected message content",
                    ));
                }
            }
        }
    }
    if answer.trim().is_empty() {
        return Err(invalid_response("OpenAI returned an empty answer"));
    }
    Ok(answer.trim().to_string())
}

fn invalid_response(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
