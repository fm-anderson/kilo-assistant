use crate::evaluation_common::{EvaluationTotals, load_suite, validate_case};
use crate::knowledge::SqliteIndex;
use std::collections::HashSet;
use std::error::Error;
use std::path::Path;

const MAX_PAGES: usize = 10;
const MAX_CHARS: usize = 20_000;
const DIAGNOSTIC_LIMIT: usize = 25;

fn basename(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}

pub fn run(database: &Path, evaluation: &Path) -> Result<(), Box<dyn Error>> {
    let suite = load_suite(evaluation)?;
    let index = SqliteIndex::open(database)?;
    let mut totals = EvaluationTotals::default();

    for (number, case) in suite.cases.iter().enumerate() {
        validate_case(case)?;

        let results = index.search_context(&case.question, MAX_PAGES, MAX_CHARS)?;
        let selected: HashSet<(&str, usize)> = results
            .pages
            .iter()
            .map(|page| (basename(&page.source), page.page_number))
            .collect();
        let hits = case
            .expected_pages
            .iter()
            .filter(|item| selected.contains(&(item.document.as_str(), item.page)))
            .count();

        totals.record(hits, case.expected_pages.len());

        println!("\n{}. {}", number + 1, case.question);
        println!(
            "   Expected pages included: {hits}/{} | Delivered: {} pages, {} characters",
            case.expected_pages.len(),
            results.pages.len(),
            results.context.chars().count()
        );

        if hits < case.expected_pages.len() {
            let deeper = index.search_context(&case.question, DIAGNOSTIC_LIMIT, usize::MAX)?;
            for expected in &case.expected_pages {
                if selected.contains(&(expected.document.as_str(), expected.page)) {
                    continue;
                }
                let position = deeper.pages.iter().position(|page| {
                    basename(&page.source) == expected.document && page.page_number == expected.page
                });
                match position {
                    Some(position) => println!(
                        "   Missing: {} page {} | candidate position #{}",
                        expected.document,
                        expected.page,
                        position + 1
                    ),
                    None => println!(
                        "   Missing: {} page {} | not in top {}",
                        expected.document, expected.page, DIAGNOSTIC_LIMIT
                    ),
                }
            }
        }
        for page in &results.pages {
            println!(
                "   Retrieved: {} page {} (context BM25 {:.3})",
                page.source, page.page_number, page.rank
            );
        }
    }

    totals.print(
        "Contextual FTS5 retrieval evaluation",
        suite.cases.len(),
        MAX_PAGES,
        MAX_CHARS,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::basename;

    #[test]
    fn basename_matches_evaluation_document_ids() {
        assert_eq!(basename("manuals/dafi24-301.pdf"), "dafi24-301.pdf");
        assert_eq!(basename("dafi24-301.pdf"), "dafi24-301.pdf");
    }
}
