//! Shared evaluation-suite validation and coverage metrics.
//! Retrieval strategies and diagnostics stay with their respective evaluators.
use serde::Deserialize;
use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Deserialize)]
pub(crate) struct EvaluationSuite {
    pub(crate) cases: Vec<EvaluationCase>,
}

#[derive(Deserialize)]
pub(crate) struct EvaluationCase {
    pub(crate) question: String,
    pub(crate) expected_pages: Vec<ExpectedPage>,
}

#[derive(Deserialize, Eq, PartialEq, Hash)]
pub(crate) struct ExpectedPage {
    pub(crate) document: String,
    pub(crate) page: usize,
}

pub(crate) fn load_suite(path: &Path) -> Result<EvaluationSuite, Box<dyn Error>> {
    let suite: EvaluationSuite = serde_json::from_str(&fs::read_to_string(path)?)?;
    if suite.cases.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Evaluation suite contains no questions",
        )
        .into());
    }
    Ok(suite)
}

pub(crate) fn validate_case(case: &EvaluationCase) -> Result<(), Box<dyn Error>> {
    if case.question.trim().is_empty() || case.expected_pages.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Every evaluation case needs a question and expected pages",
        )
        .into());
    }
    let unique: HashSet<_> = case.expected_pages.iter().collect();
    if unique.len() != case.expected_pages.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Duplicate expected page in evaluation case",
        )
        .into());
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct EvaluationTotals {
    cases_with_hits: usize,
    complete_cases: usize,
    total_expected: usize,
    total_found: usize,
}

impl EvaluationTotals {
    pub(crate) fn record(&mut self, hits: usize, expected: usize) {
        self.cases_with_hits += usize::from(hits > 0);
        self.complete_cases += usize::from(hits == expected);
        self.total_expected += expected;
        self.total_found += hits;
    }

    pub(crate) fn print(&self, title: &str, questions: usize, max_pages: usize, max_chars: usize) {
        println!("\n{title}");
        println!("Limits: up to {max_pages} pages, {max_chars} characters");
        println!("Questions: {questions}");
        println!(
            "Questions with expected evidence: {}/{questions} ({:.1}%)",
            self.cases_with_hits,
            100.0 * self.cases_with_hits as f64 / questions as f64
        );
        println!(
            "Complete cases: {}/{questions} ({:.1}%)",
            self.complete_cases,
            100.0 * self.complete_cases as f64 / questions as f64
        );
        println!(
            "Delivered expected-page recall: {}/{} ({:.1}%)",
            self.total_found,
            self.total_expected,
            100.0 * self.total_found as f64 / self.total_expected as f64
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{EvaluationCase, EvaluationTotals, ExpectedPage, load_suite, validate_case};
    use std::io;

    #[test]
    fn shared_case_validation_rejects_empty_and_duplicate_evidence() {
        let page = ExpectedPage {
            document: "manual.pdf".into(),
            page: 3,
        };
        let mut case = EvaluationCase {
            question: " ".into(),
            expected_pages: vec![page],
        };
        assert!(validate_case(&case).is_err());
        case.question = "Where is the procedure?".into();
        assert!(validate_case(&case).is_ok());
        case.expected_pages.push(ExpectedPage {
            document: "manual.pdf".into(),
            page: 3,
        });
        assert!(validate_case(&case).is_err());
    }

    #[test]
    fn totals_track_partial_and_complete_evidence() {
        let mut totals = EvaluationTotals::default();
        totals.record(1, 2);
        totals.record(2, 2);
        totals.record(0, 1);
        assert_eq!(totals.cases_with_hits, 2);
        assert_eq!(totals.complete_cases, 1);
        assert_eq!(totals.total_found, 3);
        assert_eq!(totals.total_expected, 5);
    }

    #[test]
    fn both_evaluators_reject_empty_suites() {
        let path =
            std::env::temp_dir().join(format!("rhino-eval-empty-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"cases":[]}"#).unwrap();
        let failure = load_suite(&path).err().unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            failure.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
