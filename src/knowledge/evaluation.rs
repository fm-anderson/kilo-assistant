use super::retrieval::RetrievedDocumentPage;
use super::{
    MAX_CONTEXT_CHARS, MAX_PAGES, SqliteIndex, Terminology, build_bounded_page_context,
    load_pdf_directory, search_documents,
};
pub(super) use crate::evaluation_common::ExpectedPage;
use crate::evaluation_common::{EvaluationTotals, load_suite, validate_case};
use std::collections::HashSet;
use std::error::Error;
use std::io;
use std::path::Path;

pub(super) fn count_hits(
    expected: &[ExpectedPage],
    selected: &[RetrievedDocumentPage<'_>],
) -> usize {
    let selected_pages: HashSet<(&str, usize)> = selected
        .iter()
        .filter_map(|result| {
            result
                .document
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| (name, result.page.number))
        })
        .collect();

    expected
        .iter()
        .filter(|page| selected_pages.contains(&(page.document.as_str(), page.page)))
        .count()
}

pub fn run_evaluation(directory: &Path, cases_path: &Path) -> Result<(), Box<dyn Error>> {
    let suite = load_suite(cases_path)?;

    let documents = load_pdf_directory(directory)?;
    let terminology = Terminology::load_optional(directory)?;

    // validate reference pages before calculating metrics.
    for case in &suite.cases {
        validate_case(case)?;

        for expected in &case.expected_pages {
            let exists = documents.iter().any(|document| {
                document.path.file_name().and_then(|name| name.to_str())
                    == Some(expected.document.as_str())
                    && document
                        .pages
                        .iter()
                        .any(|page| page.number == expected.page)
            });

            if !exists {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Unknown reference: {} page {}",
                        expected.document, expected.page
                    ),
                )
                .into());
            }
        }
    }

    let mut totals = EvaluationTotals::default();

    for (index, case) in suite.cases.iter().enumerate() {
        let expanded = terminology.expand(&case.question);
        let ranked = search_documents(&documents, &expanded, MAX_PAGES);
        let context = build_bounded_page_context(&ranked, MAX_CONTEXT_CHARS);

        let hits = count_hits(&case.expected_pages, &context.pages);

        totals.record(hits, case.expected_pages.len());

        println!("\n{}. {}", index + 1, case.question);
        println!(
            "   Expected pages included: {hits}/{}",
            case.expected_pages.len()
        );
        println!(
            "   Delivered: {} pages, {} characters",
            context.pages.len(),
            context.text.chars().count()
        );

        for result in &context.pages {
            println!(
                "   Retrieved: {} page {} (score {})",
                result.document.path.display(),
                result.page.number,
                result.score
            );
        }
    }

    totals.print(
        "Retrieval evaluation summary",
        suite.cases.len(),
        MAX_PAGES,
        MAX_CONTEXT_CHARS,
    );

    Ok(())
}

pub fn run_index_evaluation(database_path: &Path, cases_path: &Path) -> Result<(), Box<dyn Error>> {
    let suite = load_suite(cases_path)?;

    let index = SqliteIndex::open(database_path)?;

    let mut totals = EvaluationTotals::default();

    for (number, case) in suite.cases.iter().enumerate() {
        validate_case(case)?;

        let results = index.search(&case.question, MAX_PAGES, MAX_CONTEXT_CHARS)?;

        let selected: HashSet<(String, usize)> = results
            .pages
            .iter()
            .filter_map(|page| {
                Path::new(&page.source)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| (name.to_string(), page.page_number))
            })
            .collect();

        let hits = case
            .expected_pages
            .iter()
            .filter(|expected| selected.contains(&(expected.document.clone(), expected.page)))
            .count();

        totals.record(hits, case.expected_pages.len());

        println!("\n{}. {}", number + 1, case.question);
        println!(
            "   Expected pages included: {hits}/{}",
            case.expected_pages.len()
        );
        println!(
            "   Delivered: {} pages, {} characters",
            results.pages.len(),
            results.context.chars().count()
        );

        if hits < case.expected_pages.len() {
            // Diagnostic only: inspect deeper rankings without
            // the normal page limit or context-budget restriction.
            let deeper = index.search(&case.question, 25, usize::MAX)?;

            for expected in &case.expected_pages {
                if selected.contains(&(expected.document.clone(), expected.page)) {
                    continue;
                }

                let position = deeper.pages.iter().position(|page| {
                    Path::new(&page.source)
                        .file_name()
                        .and_then(|name| name.to_str())
                        == Some(expected.document.as_str())
                        && page.page_number == expected.page
                });

                match position {
                    Some(position) => println!(
                        "   Missing: {} page {} | candidate position #{}",
                        expected.document,
                        expected.page,
                        position + 1
                    ),
                    None => println!(
                        "   Missing: {} page {} | not in top 25",
                        expected.document, expected.page
                    ),
                }
            }
        }

        for page in &results.pages {
            println!(
                "   Retrieved: {} page {} (rank {:.3})",
                page.source, page.page_number, page.rank
            );
        }
    }

    totals.print(
        "SQLite retrieval evaluation",
        suite.cases.len(),
        MAX_PAGES,
        MAX_CONTEXT_CHARS,
    );

    Ok(())
}
