use crate::knowledge::SqliteIndex;
use crate::llm::LanguageModel;
use crate::navigation::{self, Document as NavDocument, Section as NavSection};
use std::io;

mod assessment;
mod navigation_step;
mod research;
use assessment::{Assessment, assess, multi_part_question, review_completeness};

const OUT_OF_SCOPE: &str = "This question is outside the scope of the supported documents.";

pub fn completeness_enabled() -> bool {
    std::env::var("SMART_RAG_COMPLETENESS_ENABLED").as_deref() == Ok("1")
}

pub fn navigation_enabled() -> bool {
    std::env::var("SMART_RAG_NAVIGATION_ENABLED").as_deref() == Ok("1")
}

pub fn enabled() -> bool {
    std::env::var("SMART_RAG_ENABLED").as_deref() == Ok("1")
}

pub struct Page {
    pub document: String,
    pub number: usize,
    pub text: String,
}

/// A contextual match is a pointer to approved evidence, not evidence itself.
#[derive(Clone)]
pub struct Candidate {
    pub page_id: i64,
    pub document: String,
    pub number: usize,
}

pub trait DocumentSearch {
    fn search_pages(&self, query: &str, limit: usize, max_chars: usize) -> io::Result<Vec<Page>>;
    fn search_context(&self, query: &str, limit: usize) -> io::Result<Vec<Candidate>>;
    fn read_original_page(&self, page_id: i64) -> io::Result<Page>;
    fn navigation_documents(&self) -> io::Result<Vec<NavDocument>> {
        Ok(Vec::new())
    }
    fn navigation_sections(&self, _document: &str) -> io::Result<Vec<NavSection>> {
        Ok(Vec::new())
    }
    fn navigation_page(&self, _document: &str, _number: usize) -> io::Result<Option<Page>> {
        Ok(None)
    }
    fn navigation_search_document(
        &self,
        _document: &str,
        _query: &str,
        _limit: usize,
    ) -> io::Result<Vec<Page>> {
        Ok(Vec::new())
    }
}

impl DocumentSearch for SqliteIndex {
    fn search_pages(&self, query: &str, limit: usize, max_chars: usize) -> io::Result<Vec<Page>> {
        Ok(self
            .search(query, limit, max_chars)
            .map_err(io::Error::other)?
            .pages
            .into_iter()
            .map(|page| Page {
                document: page.source,
                number: page.page_number,
                text: page.text,
            })
            .collect())
    }

    fn search_context(&self, query: &str, limit: usize) -> io::Result<Vec<Candidate>> {
        Ok(self
            .search_context_candidates(query, limit)
            .map_err(io::Error::other)?
            .into_iter()
            .map(|hit| Candidate {
                page_id: hit.page_id,
                document: hit.document,
                number: hit.page_number,
            })
            .collect())
    }

    fn read_original_page(&self, page_id: i64) -> io::Result<Page> {
        let page = self.read_page_id(page_id).map_err(io::Error::other)?;
        Ok(Page {
            document: page.source,
            number: page.page_number,
            text: page.text,
        })
    }
    fn navigation_documents(&self) -> io::Result<Vec<NavDocument>> {
        navigation::documents(self.navigation_connection())
    }

    fn navigation_sections(&self, document: &str) -> io::Result<Vec<NavSection>> {
        navigation::sections(self.navigation_connection(), document)
    }

    fn navigation_page(&self, document: &str, number: usize) -> io::Result<Option<Page>> {
        Ok(
            navigation::read_page(self.navigation_connection(), document, number)?.map(|text| {
                Page {
                    document: document.to_owned(),
                    number,
                    text,
                }
            }),
        )
    }
    fn navigation_search_document(
        &self,
        document: &str,
        query: &str,
        limit: usize,
    ) -> io::Result<Vec<Page>> {
        Ok(
            navigation::search_document(self.navigation_connection(), document, query, limit)?
                .into_iter()
                .map(|(number, text)| Page {
                    document: document.to_owned(),
                    number,
                    text,
                })
                .collect(),
        )
    }
}

pub fn answer(
    index: &impl DocumentSearch,
    model: &(impl LanguageModel + ?Sized),
    question: &str,
    instructions: &str,
    initial: Vec<Page>,
) -> io::Result<String> {
    answer_with_navigation(
        index,
        model,
        question,
        instructions,
        initial,
        navigation_enabled(),
    )
}

// Allows tests to enable navigation without changing environment variables.
fn answer_with_navigation(
    index: &impl DocumentSearch,
    model: &(impl LanguageModel + ?Sized),
    question: &str,
    instructions: &str,
    initial: Vec<Page>,
    use_navigation: bool,
) -> io::Result<String> {
    answer_with_checks(
        index,
        model,
        question,
        instructions,
        initial,
        use_navigation,
        completeness_enabled(),
    )
}

// Flags are passed explicitly so tests do not mutate process-wide environment.
fn answer_with_checks(
    index: &impl DocumentSearch,
    model: &(impl LanguageModel + ?Sized),
    question: &str,
    instructions: &str,
    initial: Vec<Page>,
    use_navigation: bool,
    use_completeness: bool,
) -> io::Result<String> {
    if question.trim().is_empty() || instructions.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Question and instructions are required",
        ));
    }

    match assess(model, question, instructions, &initial)? {
        Assessment::Answered(answer) => {
            if use_completeness && multi_part_question(question) {
                if review_completeness(model, question, instructions, &answer)? {
                    eprintln!("Smart RAG: primary answer passed completeness review");
                    return Ok(answer);
                }
                eprintln!("Smart RAG: primary answer incomplete; research needed");
            } else {
                eprintln!("Smart RAG: answered on primary index");
                return Ok(answer);
            }
        }
        Assessment::OutOfScope => {
            eprintln!("Smart RAG: out of scope");
            return Ok(OUT_OF_SCOPE.to_string());
        }
        Assessment::NeedsResearch => eprintln!("Smart RAG: research needed"),
    }

    research::run(
        index,
        model,
        question,
        instructions,
        initial,
        use_navigation,
    )
}

#[cfg(test)]
mod tests;
