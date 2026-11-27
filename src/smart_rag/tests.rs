use super::assessment::invalid_response;
use super::navigation_step::navigate;
use super::*;
use crate::llm;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;

struct FakeModel {
    responses: RefCell<Vec<String>>,
    calls: RefCell<usize>,
}
impl FakeModel {
    fn new(responses: &[&str]) -> Self {
        Self {
            responses: RefCell::new(responses.iter().rev().map(|s| s.to_string()).collect()),
            calls: RefCell::new(0),
        }
    }
}
impl LanguageModel for FakeModel {
    fn generate(&self, _instructions: &str, _input: &str) -> io::Result<String> {
        *self.calls.borrow_mut() += 1;
        self.responses
            .borrow_mut()
            .pop()
            .ok_or_else(|| invalid_response("Unexpected model call"))
    }
}
struct FakeIndex {
    calls: RefCell<Vec<String>>,
}
impl DocumentSearch for FakeIndex {
    fn search_pages(&self, query: &str, _: usize, _: usize) -> io::Result<Vec<Page>> {
        self.calls.borrow_mut().push(format!("primary:{query}"));
        Ok(vec![page(42)])
    }
    fn search_context(&self, query: &str, _: usize) -> io::Result<Vec<Candidate>> {
        self.calls.borrow_mut().push(format!("context:{query}"));
        Ok(vec![Candidate {
            page_id: 42,
            document: "manual.pdf".into(),
            number: 42,
        }])
    }
    fn read_original_page(&self, id: i64) -> io::Result<Page> {
        assert_eq!(id, 42);
        Ok(page(42))
    }
}
fn page(number: usize) -> Page {
    Page {
        document: "manual.pdf".to_string(),
        number,
        text: "Original regulation text".to_string(),
    }
}
fn initial() -> Vec<Page> {
    vec![page(1)]
}
#[test]
fn fast_answer_never_researches() {
    let model = FakeModel::new(&[r#"{"status":"answered","answer":"Supported [S1]."}"#]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    let result = answer(&index, &model, "Question", "Shop scope", initial()).unwrap();
    assert_eq!(result, "Supported.\n\nSources:\n• manual.pdf, Page 1");
    assert!(index.calls.borrow().is_empty());
}
#[test]
fn fallback_searches_and_cites_only_original_pages() {
    let model = FakeModel::new(&[
        r#"{"status":"needs_research"}"#,
        r#"{"query":"vehicle safety regulation"}"#,
        r#"{"status":"answered","answer":"Found evidence [S2]."}"#,
    ]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    let result = answer(&index, &model, "Question", "Shop scope", initial()).unwrap();
    assert_eq!(result, "Found evidence.\n\nSources:\n• manual.pdf, Page 42");
    assert_eq!(
        &*index.calls.borrow(),
        &["context:vehicle safety regulation"]
    );
}
#[test]
fn out_of_scope_does_not_research() {
    let model = FakeModel::new(&[r#"{"status":"out_of_scope"}"#]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    assert_eq!(
        answer(&index, &model, "Question", "Shop scope", initial()).unwrap(),
        OUT_OF_SCOPE
    );
    assert!(index.calls.borrow().is_empty());
}
#[test]
fn rejects_fabricated_citations() {
    let model = FakeModel::new(&[r#"{"status":"answered","answer":"False [S99]."}"#]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    assert!(answer(&index, &model, "Question", "Shop scope", initial()).is_err());
}
#[test]
fn stops_after_research_budget() {
    let model = FakeModel::new(&[
        r#"{"status":"needs_research"}"#,
        r#"{"query":"first"}"#,
        r#"{"status":"needs_research"}"#,
        r#"{"query":"second"}"#,
    ]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    assert_eq!(
        answer(&index, &model, "Question", "Shop scope", initial()).unwrap(),
        llm::NO_EVIDENCE
    );
    assert_eq!(
        &*index.calls.borrow(),
        &["context:first", "context:second", "primary:second",]
    );
}
#[test]
fn full_primary_context_still_allows_contextual_research() {
    let model = FakeModel::new(&[
        r#"{"status":"needs_research"}"#,
        r#"{"query":"licensing policy"}"#,
        r#"{"status":"answered","answer":"Answer [S6]."}"#,
    ]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    let initial = (1..=10).map(page).collect();
    let answer = answer(&index, &model, "Question", "Scope", initial).unwrap();
    assert_eq!(answer, "Answer.\n\nSources:\n• manual.pdf, Page 42");
    assert_eq!(&*index.calls.borrow(), &["context:licensing policy"]);
}
struct NavigationIndex;
impl DocumentSearch for NavigationIndex {
    fn search_pages(&self, _: &str, _: usize, _: usize) -> io::Result<Vec<Page>> {
        panic!("unexpected lexical search")
    }
    fn search_context(&self, _: &str, _: usize) -> io::Result<Vec<Candidate>> {
        panic!("unexpected contextual search")
    }
    fn read_original_page(&self, _: i64) -> io::Result<Page> {
        panic!("unexpected contextual read")
    }
    fn navigation_documents(&self) -> io::Result<Vec<NavDocument>> {
        Ok(vec![NavDocument {
            path: "manual.pdf".into(),
            summary: "Generated document hint".into(),
        }])
    }
    fn navigation_sections(&self, document: &str) -> io::Result<Vec<NavSection>> {
        assert_eq!(document, "manual.pdf");
        Ok(vec![NavSection {
            chapter: 2,
            number: 27,
            title: "Vehicle accidents".into(),
            start_page: 42,
            end_page: 43,
            summary: "Generated section hint".into(),
            excerpt_truncated: Some(false),
        }])
    }
    fn navigation_page(&self, document: &str, number: usize) -> io::Result<Option<Page>> {
        assert_eq!(document, "manual.pdf");
        Ok(Some(page(number)))
    }
}

#[test]
fn navigation_reads_only_selected_original_pages() {
    let model = FakeModel::new(&[
        r#"{"document":"manual.pdf"}"#,
        r#"{"chapter":2,"section":27}"#,
    ]);
    let mut pages = initial();
    let mut known = HashSet::from([("manual.pdf".to_string(), 1)]);
    let mut used = pages[0].text.chars().count();
    let count = navigate(
        &NavigationIndex,
        &model,
        "accident",
        "Shop scope",
        &mut pages,
        &mut known,
        &mut used,
    )
    .unwrap();
    assert_eq!(count, 2);
    assert_eq!(
        pages.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![1, 42, 43]
    );
    assert!(pages.iter().all(|p| !p.text.contains("Generated")));
}

#[test]
fn navigation_rejects_unknown_section_without_reading_pages() {
    let model = FakeModel::new(&[
        r#"{"document":"manual.pdf"}"#,
        r#"{"chapter":2,"section":999}"#,
    ]);
    let mut pages = initial();
    let mut known = HashSet::new();
    let mut used = 0;
    assert!(
        navigate(
            &NavigationIndex,
            &model,
            "accident",
            "Shop scope",
            &mut pages,
            &mut known,
            &mut used
        )
        .is_err()
    );
    assert_eq!(pages.len(), 1);
}

#[test]
fn completeness_review_routes_partial_answer_to_navigation() {
    let index = SafetyNavigationIndex {
        read_pages: RefCell::new(Vec::new()),
    };
    let model = FakeModel::new(&[
        r#"{"status":"answered","answer":"Maintenance duties are described [S1]. Safety duties are not specified."}"#,
        r#"{"complete":false}"#,
        r#"{"document":"manuals/dafi24-302.pdf"}"#,
        r#"{"chapter":1,"section":13}"#,
        r#"{"status":"answered","answer":"Ensure two people are present during vehicle repairs [S3]."}"#,
    ]);
    let initial = vec![Page {
        document: "manuals/dafi24-302.pdf".into(),
        number: 24,
        text: "VFM/VMS responsibilities for vehicle maintenance".into(),
    }];
    let answer = answer_with_checks(
        &index,
        &model,
        "What are the VFM/VMS responsibilities for maintenance and safety?",
        "Shop scope",
        initial,
        true,
        true,
    )
    .unwrap();
    assert!(answer.contains("DAFI 24-302, Page 26"));
    assert_eq!(*index.read_pages.borrow(), vec![25, 26, 27]);
    assert_eq!(*model.calls.borrow(), 5);
}

#[test]
fn completeness_review_keeps_complete_fast_answer() {
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    let model = FakeModel::new(&[
        r#"{"status":"answered","answer":"Both duties are addressed [S1]."}"#,
        r#"{"complete":true}"#,
    ]);
    let answer = answer_with_checks(
        &index,
        &model,
        "What are maintenance and safety duties?",
        "Shop scope",
        initial(),
        false,
        true,
    )
    .unwrap();
    assert_eq!(
        answer,
        "Both duties are addressed.\n\nSources:\n• manual.pdf, Page 1"
    );
    assert_eq!(*model.calls.borrow(), 2);
    assert!(index.calls.borrow().is_empty());
}

#[test]
fn completeness_review_skips_simple_questions() {
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    let model = FakeModel::new(&[r#"{"status":"answered","answer":"Supported [S1]."}"#]);
    let answer = answer_with_checks(
        &index,
        &model,
        "What is a vehicle?",
        "Shop scope",
        initial(),
        false,
        true,
    )
    .unwrap();
    assert_eq!(answer, "Supported.\n\nSources:\n• manual.pdf, Page 1");
    assert_eq!(*model.calls.borrow(), 1);
}

struct SafetyModel {
    step: RefCell<usize>,
}

impl LanguageModel for SafetyModel {
    fn generate(&self, _instructions: &str, input: &str) -> io::Result<String> {
        let mut step = self.step.borrow_mut();

        let response = match *step {
            0 => {
                assert!(!input.contains("two people are in the work center"));

                r#"{"status":"needs_research"}"#
            }

            1 => {
                assert!(input.contains("Generated document hint"));

                r#"{"document":"manuals/dafi24-302.pdf"}"#
            }

            2 => {
                assert!(input.contains("VFM/VMS safety responsibilities"));

                r#"{"chapter":1,"section":13}"#
            }

            3 => {
                let evidence: Value = serde_json::from_str(input).unwrap();

                let sources = evidence["sources"].as_array().unwrap();

                assert_eq!(sources.len(), 4);

                assert_eq!(sources[2]["pdf_page"], 26);

                assert!(
                    sources[2]["text"]
                        .as_str()
                        .unwrap()
                        .contains("two people are in the work center")
                );

                assert!(!input.contains("Generated section hint"));

                r#"{
                "status":"answered",
                "answer":"VFM/VMS must ensure two people are in the work center during vehicle repairs [S3]."
            }"#
            }

            _ => panic!("Unexpected model call"),
        };

        *step += 1;

        Ok(response.to_string())
    }
}

struct SafetyNavigationIndex {
    read_pages: RefCell<Vec<usize>>,
}

impl DocumentSearch for SafetyNavigationIndex {
    fn search_pages(&self, _: &str, _: usize, _: usize) -> io::Result<Vec<Page>> {
        panic!("Navigation should answer before lexical fallback")
    }

    fn search_context(&self, _: &str, _: usize) -> io::Result<Vec<Candidate>> {
        panic!("Navigation should answer before contextual fallback")
    }

    fn read_original_page(&self, _: i64) -> io::Result<Page> {
        panic!("Navigation should use document and page number")
    }

    fn navigation_documents(&self) -> io::Result<Vec<NavDocument>> {
        Ok(vec![NavDocument {
            path: "manuals/dafi24-302.pdf".into(),
            summary: "Generated document hint".into(),
        }])
    }

    fn navigation_sections(&self, document: &str) -> io::Result<Vec<NavSection>> {
        assert_eq!(document, "manuals/dafi24-302.pdf");

        Ok(vec![NavSection {
            chapter: 1,
            number: 13,
            title: "Vehicle Fleet Manager / Vehicle Management Superintendent".into(),
            start_page: 24,
            end_page: 28,
            summary: "VFM/VMS safety responsibilities. Generated section hint".into(),
            excerpt_truncated: Some(false),
        }])
    }

    fn navigation_page(&self, document: &str, number: usize) -> io::Result<Option<Page>> {
        assert_eq!(document, "manuals/dafi24-302.pdf");

        self.read_pages.borrow_mut().push(number);

        Ok(Some(Page {
            document: document.into(),
            number,
            text: if number == 26 {
                "1.13.23.2. Ensure at least two people are in the work center when repairing vehicles."
                .into()
            } else {
                format!("Original PDF page {number} content")
            },
        }))
    }
}

#[test]
fn safety_question_navigation_reaches_page_26_and_cites_original_evidence() {
    let index = SafetyNavigationIndex {
        read_pages: RefCell::new(Vec::new()),
    };

    let model = SafetyModel {
        step: RefCell::new(0),
    };

    let initial = vec![Page {
        document: "manuals/dafi24-302.pdf".into(),
        number: 24,
        text: "Original section 1.13 opening paragraph".into(),
    }];

    let response = answer_with_navigation(
        &index,
        &model,
        "What safety responsibilities are assigned to VFM/VMS?",
        "Air Force vehicle management manuals",
        initial,
        true,
    )
    .unwrap();

    assert!(response.contains("DAFI 24-302, Page 26"));

    assert_eq!(*model.step.borrow(), 4);

    assert_eq!(*index.read_pages.borrow(), vec![25, 26, 27]);
}
#[test]
fn malformed_model_json_retries_once_and_recovers() {
    let model = FakeModel::new(&[
        "not JSON",
        r#"{"status":"answered","answer":"Supported [S1]."}"#,
    ]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    let answer =
        answer_with_checks(&index, &model, "Question", "Scope", initial(), false, false).unwrap();
    assert_eq!(answer, "Supported.\n\nSources:\n• manual.pdf, Page 1");
    assert_eq!(*model.calls.borrow(), 2);
    assert!(index.calls.borrow().is_empty());
}

#[test]
fn persistently_invalid_json_fails_after_one_retry() {
    let model = FakeModel::new(&["", "still not JSON"]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    let error = answer_with_checks(&index, &model, "Question", "Scope", initial(), false, false)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(*model.calls.borrow(), 2);
    assert!(index.calls.borrow().is_empty());
}

#[test]
fn valid_but_unknown_status_does_not_retry() {
    let model = FakeModel::new(&[r#"{"status":"unexpected"}"#]);
    let index = FakeIndex {
        calls: RefCell::new(vec![]),
    };
    assert!(
        answer_with_checks(&index, &model, "Question", "Scope", initial(), false, false).is_err()
    );
    assert_eq!(*model.calls.borrow(), 1);
}

struct UnstructuredIndex;
impl DocumentSearch for UnstructuredIndex {
    fn search_pages(&self, _: &str, _: usize, _: usize) -> io::Result<Vec<Page>> {
        panic!("Unexpected lexical search")
    }
    fn search_context(&self, _: &str, _: usize) -> io::Result<Vec<Candidate>> {
        panic!("Unexpected contextual search")
    }
    fn read_original_page(&self, _: i64) -> io::Result<Page> {
        panic!("Unexpected contextual read")
    }
    fn navigation_documents(&self) -> io::Result<Vec<NavDocument>> {
        Ok(vec![NavDocument {
            path: "manuals/unstructured.pdf".into(),
            summary: "Airfield rules".into(),
        }])
    }
    fn navigation_search_document(
        &self,
        document: &str,
        query: &str,
        _: usize,
    ) -> io::Result<Vec<Page>> {
        assert_eq!(document, "manuals/unstructured.pdf");
        assert_eq!(query, "airfield controlled movement area");
        Ok(vec![Page {
            document: document.into(),
            number: 7,
            text: "Original airfield entry rules".into(),
        }])
    }
}
#[test]
fn unstructured_navigation_uses_scoped_original_pages() {
    let model = FakeModel::new(&[r#"{"document":"manuals/unstructured.pdf"}"#]);
    let mut pages = initial();
    let mut known = HashSet::from([("manual.pdf".to_string(), 1)]);
    let mut chars = pages[0].text.len();
    let count = navigate(
        &UnstructuredIndex,
        &model,
        "airfield controlled movement area",
        "Scope",
        &mut pages,
        &mut known,
        &mut chars,
    )
    .unwrap();
    assert_eq!(count, 1);
    assert_eq!(pages[1].document, "manuals/unstructured.pdf");
    assert_eq!(pages[1].number, 7);
    assert_eq!(pages[1].text, "Original airfield entry rules");
}
