use super::assessment::{Assessment, assess, generate_json_with_retry, invalid_response};
use super::navigation_step::navigate;
use super::{DocumentSearch, Page};
use crate::llm::{self, LanguageModel};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io;

const MAX_RESEARCH_ROUNDS: usize = 2;
pub(super) const MAX_RESEARCH_PAGES: usize = 10;
pub(super) const MAX_RESEARCH_CHARS: usize = 35_000;
const PAGES_PER_SEARCH: usize = 5;
const SEARCH_CHARS: usize = 20_000;
const INITIAL_RESEARCH_PAGES: usize = 5;
const INITIAL_RESEARCH_CHARS: usize = 18_000;
const CONTEXT_CANDIDATES: usize = 12;

// This stage runs if the assessment needs additional evidence.
pub(super) fn run(
    index: &impl DocumentSearch,
    model: &(impl LanguageModel + ?Sized),
    question: &str,
    instructions: &str,
    initial: Vec<Page>,
    use_navigation: bool,
) -> io::Result<String> {
    let mut pages = Vec::new();
    let mut used_chars = 0usize;
    for page in initial {
        let size = page.text.chars().count();
        if pages.len() >= INITIAL_RESEARCH_PAGES
            || size > INITIAL_RESEARCH_CHARS.saturating_sub(used_chars)
        {
            continue;
        }
        used_chars += size;
        pages.push(page);
    }
    let mut known: HashSet<(String, usize)> = pages
        .iter()
        .map(|page| (page.document.clone(), page.number))
        .collect();
    let mut previous_queries = Vec::new();

    if use_navigation {
        eprintln!("Smart RAG navigation: enabled");

        let added = navigate(
            index,
            model,
            question,
            instructions,
            &mut pages,
            &mut known,
            &mut used_chars,
        )?;

        if added > 0 {
            eprintln!("Smart RAG: navigation added {added} original PDF pages");

            if let Assessment::Answered(answer) = assess(model, question, instructions, &pages)? {
                return Ok(answer);
            }
        }
    }

    for round in 0..MAX_RESEARCH_ROUNDS {
        if pages.len() >= MAX_RESEARCH_PAGES || used_chars >= MAX_RESEARCH_CHARS {
            eprintln!("Smart RAG: research page/character budget reached");
            break;
        }

        let query = plan_search(model, question, instructions, &pages, &previous_queries)?;
        if previous_queries.contains(&query) {
            eprintln!("Smart RAG: repeated search, stopping");
            break;
        }
        previous_queries.push(query.clone());

        let candidates = index.search_context(&query, CONTEXT_CANDIDATES)?;
        eprintln!(
            "Smart RAG: round {} contextual candidates={}",
            round + 1,
            candidates.len()
        );
        let mut added = 0usize;
        for candidate in candidates {
            if added == PAGES_PER_SEARCH || pages.len() == MAX_RESEARCH_PAGES {
                break;
            }
            if known.contains(&(candidate.document.clone(), candidate.number)) {
                continue;
            }
            let page = index.read_original_page(candidate.page_id)?;
            // Never put generated descriptions in the evidence context.
            if page.document != candidate.document || page.number != candidate.number {
                return Err(invalid_response(
                    "Context candidate and source page do not match",
                ));
            }
            let size = page.text.chars().count();
            if size > MAX_RESEARCH_CHARS.saturating_sub(used_chars) {
                continue;
            }
            known.insert((page.document.clone(), page.number));
            used_chars += size;
            pages.push(page);
            added += 1;
        }

        if added == 0 {
            let ordinary = index.search_pages(&query, PAGES_PER_SEARCH, SEARCH_CHARS)?;
            eprintln!("Smart RAG: contextual search added no pages; ordinary FTS5 fallback");
            for page in ordinary {
                if added == PAGES_PER_SEARCH || pages.len() == MAX_RESEARCH_PAGES {
                    break;
                }
                if known.contains(&(page.document.clone(), page.number)) {
                    continue;
                }
                let size = page.text.chars().count();
                if size > MAX_RESEARCH_CHARS.saturating_sub(used_chars) {
                    continue;
                }
                known.insert((page.document.clone(), page.number));
                used_chars += size;
                pages.push(page);
                added += 1;
            }
        }
        eprintln!(
            "Smart RAG: round {} added {} original pages ({} total)",
            round + 1,
            added,
            pages.len()
        );
        if added == 0 {
            continue;
        }
        match assess(model, question, instructions, &pages)? {
            Assessment::Answered(answer) => {
                eprintln!("Smart RAG: answered after research round {}", round + 1);
                return Ok(answer);
            }
            Assessment::OutOfScope | Assessment::NeedsResearch => {}
        }
    }
    eprintln!("Smart RAG: research exhausted without supported answer");

    Ok(llm::NO_EVIDENCE.to_string())
}

fn plan_search(
    model: &(impl LanguageModel + ?Sized),
    question: &str,
    instructions: &str,
    pages: &[Page],
    previous_queries: &[String],
) -> io::Result<String> {
    let input = json!({
        "question": question,
        "previous_searches": previous_queries,
        "already_read_pages": pages.iter().map(|p| json!({
            "document": p.document,
            "pdf_page": p.number,
        })).collect::<Vec<_>>()
    });
    let system = format!(
        "{instructions}\n\nYou are planning ONE additional search in approved PDF documents.\n\
         Use the user's question and previous searches to choose an alternative, focused query.\n\
         Prefer official terms and section concepts. Do not answer the question.\n\
         No tools, network access, scripts, or commands are available to you.\n\
         Respond ONLY as JSON: {{\"query\":\"search terms\"}}."
    );
    let raw = generate_json_with_retry(model, &system, &input.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(invalid_response)?;
    let query = value
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| invalid_response("Missing search query"))?;
    if query.is_empty() || query.len() > 200 {
        return Err(invalid_response("Search query must be 1-200 bytes"));
    }
    Ok(query.to_string())
}
