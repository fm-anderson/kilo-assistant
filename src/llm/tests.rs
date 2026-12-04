use super::agy::parse_response;
use super::groq::parse_response as parse_groq_response;
use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct MockModel {
    requests: RefCell<Vec<(String, String)>>,
}

impl LanguageModel for MockModel {
    fn generate(&self, instructions: &str, input: &str) -> io::Result<String> {
        self.requests
            .borrow_mut()
            .push((instructions.to_string(), input.to_string()));

        Ok("Supported answer [S1].".to_string())
    }
}

fn sources() -> Vec<Source<'static>> {
    vec![
        Source {
            document: "manuals/policy.pdf",
            page: 3,
            text: "First document's text, including \"quotes\".\nSecond line.",
        },
        Source {
            document: "manuals/guide.pdf",
            page: 8,
            text: "A separate document with different conditions.",
        },
    ]
}

#[test]
fn parses_success_and_rejects_invalid_responses() {
    let answer =
        parse_response(br#"{"status":"SUCCESS","response":"  Supported answer. \n"}"#).unwrap();

    assert_eq!(answer, "Supported answer.");

    for invalid in [
        &b"not json"[..],
        &br#"{"status":"FAILED","response":"An apparent answer"}"#[..],
        &br#"{"status":"SUCCESS","response":"  "}"#[..],
        &br#"{"status":"SUCCESS"}"#[..],
    ] {
        assert!(parse_response(invalid).is_err());
    }
}

#[test]
fn separates_instructions_and_preserves_source_identity_and_text() {
    let model = MockModel::default();
    let question = "What does this document cover?";
    let instructions = "Use only the supplied sources.";

    let answer = answer_question(&model, question, sources(), instructions).unwrap();

    assert_eq!(
        answer,
        "Supported answer.\n\nSources:\n• policy.pdf, Page 3"
    );

    let requests = model.requests.borrow();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].0.starts_with(instructions));
    assert!(requests[0].0.contains(ANSWER_STYLE));

    let input: serde_json::Value = serde_json::from_str(&requests[0].1).unwrap();

    assert_eq!(input["user_request"], question);
    assert_eq!(input["sources"].as_array().unwrap().len(), 2);

    for (index, source) in sources().iter().enumerate() {
        let block = &input["sources"][index];
        assert_eq!(block["id"], format!("S{}", index + 1));
        assert_eq!(block["document"], document_name(source.document));
        assert_eq!(block["pdf_page"], source.page);
        assert_eq!(block["text"], source.text);
    }
}

#[test]
fn skips_empty_sources_and_rejects_invalid_inputs() {
    let model = MockModel::default();
    let instructions = "Use only the supplied sources.";

    let answer =
        answer_question(&model, "A question", Vec::<Source<'_>>::new(), instructions).unwrap();

    assert_eq!(answer, NO_EVIDENCE);
    assert!(answer_question(&model, " ", sources(), instructions).is_err());
    assert!(answer_question(&model, "A question", sources(), " ").is_err());
    assert!(model.requests.borrow().is_empty());
}

#[test]
fn citations_render_in_answer_order_and_invalid_ids_fail() {
    let sources = sources();

    let answer = render_citations(
        "First claim [S2]. Another claim [S1]. Repeated [S2].",
        &sources,
    )
    .unwrap();

    assert_eq!(
        answer,
        "First claim. Another claim. Repeated.\n\nSources:\n• guide.pdf, Page 8\n• policy.pdf, Page 3"
    );

    for invalid in [
        "Claim [S0].",
        "Claim [S3].",
        "Claim [S01].",
        "Claim [S1, S2].",
        "Claim [S1",
        "Claim [S999999999999999999999999999999].",
        "Claim without a citation.",
        "[S1]",
        "",
    ] {
        assert!(render_citations(invalid, &sources).is_err());
    }

    assert_eq!(
        render_citations(NO_EVIDENCE, &sources).unwrap(),
        NO_EVIDENCE
    );

    assert_eq!(
        render_citations("Claim【S1】.", &sources).unwrap(),
        "Claim.\n\nSources:\n• policy.pdf, Page 3"
    );

    assert!(render_citations("Claim【S99】.", &sources).is_err());
}

#[test]
fn propagates_model_failure() {
    struct FailingModel;

    impl LanguageModel for FailingModel {
        fn generate(&self, _: &str, _: &str) -> io::Result<String> {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Model request timed out",
            ))
        }
    }

    let error = answer_question(
        &FailingModel,
        "A question",
        sources(),
        "Use only the supplied sources.",
    )
    .unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}

#[test]
fn groq_accepts_complete_answers_and_rejects_invalid_results() {
    let valid = br#"{
        "choices": [{
            "message": {"content": "  Supported answer.  "},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 100,
            "completion_tokens": 20,
            "total_tokens": 120
        }
    }"#;

    assert_eq!(parse_groq_response(valid).unwrap(), "Supported answer.");

    for invalid in [
        &b"not json"[..],
        &br#"{"choices":[]}"#[..],
        &br#"{
            "choices":[{
                "message":{"content":"Partial answer"},
                "finish_reason":"length"
            }]
        }"#[..],
        &br#"{
            "choices":[{
                "message":{"content":" "},
                "finish_reason":"stop"
            }]
        }"#[..],
        &br#"{
            "choices":[{
                "message":{"content":null},
                "finish_reason":"tool_calls"
            }]
        }"#[..],
    ] {
        assert!(parse_groq_response(invalid).is_err());
    }
}

#[test]
fn openrouter_request_separates_roles_and_preserves_input() {
    let instructions = "Use only the supplied sources.";
    let input = r#"{"user_request":"A question","sources":[]}"#;
    let model = "google/gemma-4-31b-it:free";

    let body = super::openrouter::build_request(model, instructions, input);

    assert_eq!(body["model"], model);
    assert_eq!(body["stream"], false);
    assert_eq!(body["max_tokens"], 4096);
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], instructions);
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(body["messages"][1]["content"], input);
}

#[test]
fn openrouter_http_errors_show_selected_details_and_redact_key() {
    let body = serde_json::json!({
        "error": {
            "code": 429,
            "message": "Capacity exceeded\ncredential=test-secret",
            "metadata": {
                "provider_name": "Example provider",
                "raw": "Raw provider data must not be printed"
            }
        }
    });

    let error = super::openrouter::http_error(
        429,
        Some("30"),
        &serde_json::to_vec(&body).unwrap(),
        "test-secret",
    )
    .to_string();

    assert!(error.contains("OpenRouter HTTP 429"));
    assert!(error.contains("API code: 429"));
    assert!(error.contains("Capacity exceeded"));
    assert!(error.contains("[REDACTED]"));
    assert!(error.contains("Provider: Example provider"));
    assert!(error.contains("Retry-After: 30"));
    assert!(!error.contains("test-secret"));
    assert!(!error.contains("Raw provider data"));
    assert!(!error.contains('\n'));

    let non_json = super::openrouter::http_error(
        503,
        None,
        b"<html>Unstructured provider response</html>",
        "test-secret",
    )
    .to_string();

    assert!(non_json.contains("OpenRouter HTTP 503"));
    assert!(!non_json.contains("<html>"));
}

#[test]
fn openrouter_accepts_complete_answers_and_rejects_invalid_results() {
    use super::openrouter::parse_response as parse_openrouter_response;

    let valid = br#"{
        "model":"example/model",
        "choices":[{
            "message":{"content":"  Supported answer.  "},
            "finish_reason":"stop"
        }],
        "usage":{"prompt_tokens":15,"completion_tokens":5,"total_tokens":20}
    }"#;
    assert_eq!(
        parse_openrouter_response(valid).unwrap(),
        "Supported answer."
    );

    for invalid in [
        &b"not json"[..],
        &br#"{"choices":[]}"#[..],
        &br#"{"choices":[{"message":{"content":"Partial"},"finish_reason":"length"}]}"#[..],
        &br#"{"choices":[{"message":{"content":"   "},"finish_reason":"stop"}]}"#[..],
        &br#"{"choices":[{"message":{"content":null},"finish_reason":"tool_calls"}]}"#[..],
        &br#"{"error":{"message":"Provider failed"},"choices":[{"message":{"content":"Ignore me"},"finish_reason":"stop"}]}"#[..],
    ] {
        assert!(parse_openrouter_response(invalid).is_err());
    }
}

#[test]
fn sources_deduplicate_pages_and_preserve_bullets() {
    let mut pages = sources();
    pages.push(Source {
        document: "manuals/policy.pdf",
        page: 3,
        text: "Same source page",
    });
    let answer = render_citations("• First [S1][S3].\n• Second [S2].", &pages).unwrap();
    assert_eq!(
        answer,
        "• First.\n• Second.\n\nSources:\n• policy.pdf, Page 3\n• guide.pdf, Page 8"
    );
}

#[test]
fn publication_titles_are_formatted_without_changing_source_identity() {
    for (filename, expected) in [
        ("manuals/dafi24-301.pdf", "DAFI 24-301"),
        ("DAFI24-302.PDF", "DAFI 24-302"),
        ("dafi13-213.pdf", "DAFI 13-213"),
        ("dafman91-203.pdf", "DAFMAN 91-203"),
        ("dafpd24-3.pdf", "DAFPD 24-3"),
        ("lukeafbi24-304.pdf", "LukeAFBI 24-304"),
        ("afqtp24-3-100_olvims.pdf", "AFQTP 24-3-100"),
        (
            "afqtp24-3-300_operator-records-and-licensing.pdf",
            "AFQTP 24-3-300",
        ),
        ("dodi-4500.36.pdf", "DoDI 4500.36"),
        ("dodi4500-36.pdf", "DoDI 4500.36"),
        ("dodi4500.36.pdf", "DoDI 4500.36"),
        ("manuals/Local SOP.pdf", "Local SOP.pdf"),
        ("dafi24-301-draft.pdf", "dafi24-301-draft.pdf"),
    ] {
        assert_eq!(publication_title(filename), expected);
    }
    let sources = [Source {
        document: "manuals/dafi24-301.pdf",
        page: 71,
        text: "Original source text.",
    }];
    assert_eq!(
        render_citations("Answer [S1].", &sources).unwrap(),
        "Answer.\n\nSources:\n• DAFI 24-301, Page 71"
    );
}

mod retry_tests {
    use crate::llm::LanguageModel;
    use crate::llm::retry::{
        InteractiveModel, deadline_error, http_failure, interactive_retry, retry_with,
    };
    use std::cell::Cell;
    use std::io;
    use std::time::{Duration, Instant};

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

mod model_routing_tests {
    use crate::llm::LanguageModel;
    use crate::llm::retry::{InteractiveModel, fallback_eligible, http_failure};
    use std::io;
    use std::time::{Duration, Instant};

    struct NeverCalled;
    impl LanguageModel for NeverCalled {
        fn generate(&self, _: &str, _: &str) -> io::Result<String> {
            panic!("unexpected provider call")
        }
    }

    #[test]
    fn model_wrappers_share_wait_budget_and_deadline() {
        let primary = NeverCalled;
        let alternate = NeverCalled;
        let wrapper = InteractiveModel::new(&primary, Instant::now() + Duration::from_secs(45));
        let alternate_wrapper = wrapper.with_model(&alternate);
        wrapper.waited.set(Duration::from_secs(19));
        assert_eq!(alternate_wrapper.waited.get(), Duration::from_secs(19));
        assert_eq!(wrapper.deadline, alternate_wrapper.deadline);
        let expired = InteractiveModel::new(&primary, Instant::now());
        assert_eq!(
            expired
                .with_model(&alternate)
                .generate("x", "y")
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn fallback_eligibility_excludes_permanent_http_errors() {
        for status in [408, 429, 500, 503] {
            assert!(fallback_eligible(&http_failure(
                status,
                None,
                "failure".into()
            )));
        }
        for status in [400, 401, 402, 403, 404, 422] {
            assert!(!fallback_eligible(&http_failure(
                status,
                None,
                "failure".into()
            )));
        }
        assert!(fallback_eligible(&io::Error::new(
            io::ErrorKind::InvalidData,
            "bad JSON"
        )));
    }
}

mod settings_tests {
    use crate::llm::settings::{ModelConfig, invalid};
    use std::io;

    // Inject settings rather than changing process environment in parallel tests.
    fn config(entries: &[(&str, &str)]) -> io::Result<ModelConfig> {
        ModelConfig::load(|name| match entries.iter().find(|(key, _)| *key == name) {
            Some((_, value)) if value.trim().is_empty() => Err(invalid("empty setting")),
            Some((_, value)) => Ok(Some(value.to_string())),
            None => Ok(None),
        })
    }

    #[test]
    fn provider_selection_loads_only_active_model_roles() {
        for (provider, prefix) in [
            ("openrouter", "OPENROUTER"),
            ("openai", "OPENAI"),
            ("groq", "GROQ"),
            ("agy", "AGY"),
        ] {
            let primary = format!("{prefix}_MODEL");
            let fallback = format!("{prefix}_MODEL_FALLBACK");
            let research = format!("{prefix}_MODEL_RESEARCH");
            let key = format!("{prefix}_KEY");
            let settings = config(&[
                ("LLM_PROVIDER", provider),
                (&primary, "primary"),
                (&fallback, "backup"),
                (&research, "research"),
                (&key, "test-key"),
            ])
            .unwrap();
            assert_eq!(settings.provider.prefix(), prefix);
            assert_eq!(settings.primary, "primary");
            assert_eq!(settings.fallback.as_deref(), Some("backup"));
            assert_eq!(settings.research.as_deref(), Some("research"));
            assert_eq!(settings.key.is_some(), provider != "agy");
        }
        let settings = config(&[
            ("LLM_PROVIDER", "groq"),
            ("GROQ_KEY", "test-key"),
            ("OPENROUTER_MODEL", ""),
            ("AGY_MODEL_RESEARCH", ""),
        ])
        .unwrap();
        assert_eq!(settings.primary, "openai/gpt-oss-120b");
    }

    #[test]
    fn optional_roles_reuse_primary_without_duplicate_fallback() {
        let defaults = config(&[]).unwrap();
        assert_eq!(defaults.primary, "gemini-3.8-flash-low");
        assert!(defaults.fallback.is_none());
        assert!(defaults.research.is_none());
        let settings = config(&[
            ("LLM_PROVIDER", "groq"),
            ("GROQ_KEY", "test-key"),
            ("GROQ_MODEL_FALLBACK", "openai/gpt-oss-120b"),
            ("GROQ_MODEL_RESEARCH", "openai/gpt-oss-120b"),
        ])
        .unwrap();
        assert!(settings.fallback.is_none());
        assert!(settings.research.is_none());
    }

    #[test]
    fn rejects_invalid_active_settings_and_missing_hosted_keys() {
        assert!(config(&[("LLM_PROVIDER", "unknown")]).is_err());
        assert!(config(&[("LLM_PROVIDER", "groq")]).is_err());
        assert!(config(&[("LLM_PROVIDER", "openrouter")]).is_err());
        assert!(config(&[("LLM_PROVIDER", "openai")]).is_err());
        let openai = config(&[("LLM_PROVIDER", "openai"), ("OPENAI_KEY", "test-key")]).unwrap();
        assert_eq!(openai.primary, "gpt-6-luna");
        assert!(openai.fallback.is_none());
        assert!(openai.research.is_none());
        assert!(config(&[("AGY_MODEL_FALLBACK", "")]).is_err());
        assert!(config(&[("AGY_MODEL_RESEARCH", "")]).is_err());
    }
}

#[test]
fn openai_request_preserves_roles_and_disables_storage() {
    let input = r#"{"user_request":"Question","sources":[]}"#;
    let body = openai::build_request("gpt-6-luna", "Only sources", input);
    assert_eq!(body["model"], "gpt-6-luna");
    assert_eq!(body["instructions"], "Only sources");
    assert_eq!(body["input"], input);
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], false);
    assert_eq!(body["max_output_tokens"], 8192);
    for field in ["tools", "previous_response_id", "conversation", "reasoning"] {
        assert!(body.get(field).is_none());
    }
}

#[test]
fn openai_extracts_text_not_reasoning_from_responses() {
    let response = serde_json::json!({
        "status": "completed",
        "output": [
            {"type": "reasoning", "summary": [{"type": "summary_text", "text": "not an answer"}]},
            {"type": "message", "role": "assistant", "status": "completed", "content": [
                {"type": "output_text", "text": "Supported answer "},
                {"type": "output_text", "text": "[S1]."}
            ]}
        ],
        "usage": {"input_tokens": 100, "output_tokens": 30, "total_tokens": 130,
                  "output_tokens_details": {"reasoning_tokens": 20}}
    });
    let answer = openai::parse_response(&serde_json::to_vec(&response).unwrap()).unwrap();
    assert_eq!(answer, "Supported answer [S1].");
    assert_eq!(
        render_citations(&answer, &sources()).unwrap(),
        "Supported answer.\n\nSources:\n• policy.pdf, Page 3"
    );
}

#[test]
fn openai_rejects_incomplete_refused_and_unexpected_responses() {
    for response in [
        serde_json::json!({"status":"incomplete", "output": []}),
        serde_json::json!({"status":"failed", "output": []}),
        serde_json::json!({"status":"completed", "output": []}),
        serde_json::json!({"status":"completed", "output": [{"type":"function_call"}]}),
        serde_json::json!({"status":"completed", "output": [{"type":"message", "role":"assistant", "status":"completed", "content":[{"type":"refusal", "refusal":"no"}]}]}),
        serde_json::json!({"status":"completed", "output": [{"type":"message", "role":"assistant", "status":"completed", "content":[{"type":"output_text", "text":" "}]}]}),
    ] {
        let error = openai::parse_response(&serde_json::to_vec(&response).unwrap()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
    assert!(openai::parse_response(b"not JSON").is_err());
}

#[test]
fn openai_http_errors_use_shared_fallback_policy() {
    for status in [408, 429, 500, 503] {
        let error = openai::http_error(status, Some("3"));
        assert!(retry::fallback_eligible(&error));
        assert!(error.to_string().contains(&format!("OpenAI HTTP {status}")));
    }
    for status in [400, 401, 403, 404, 422] {
        assert!(!retry::fallback_eligible(&openai::http_error(status, None)));
    }
    assert!(openai::OpenAi::new("invalid\nkey", "gpt-6-luna".into()).is_err());
}

#[test]
fn ordinary_rag_accepts_exact_scope_refusal_without_citations() {
    struct RefusalModel;
    impl LanguageModel for RefusalModel {
        fn generate(&self, instructions: &str, _: &str) -> io::Result<String> {
            assert!(instructions.contains(OUT_OF_SCOPE));
            Ok(OUT_OF_SCOPE.to_string())
        }
    }
    let result = answer_question(
        &RefusalModel,
        "Write a poem about trucks",
        sources(),
        "Scope",
    )
    .unwrap();
    assert_eq!(result, OUT_OF_SCOPE);
}
