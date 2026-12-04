use crate::knowledge::SqliteIndex;
use crate::llm::{LanguageModel, OUT_OF_SCOPE};
use crate::navigation::{self, Document as NavDocument, Section as NavSection};
use std::io;

mod assessment;
mod navigation_step;
mod research;
use assessment::{Assessment, assess, multi_part_question, review_completeness};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Config {
    pub enabled: bool,
    pub navigation: bool,
    pub completeness: bool,
}

impl Config {
    pub(crate) fn load() -> io::Result<Self> {
        let values = crate::llm::read_dotenv()?;
        let flag = |name| parse_flag(name, crate::llm::setting(&values, name)?.as_deref());
        Ok(Self {
            enabled: flag("SMART_RAG_ENABLED")?,
            navigation: flag("SMART_RAG_NAVIGATION_ENABLED")?,
            completeness: flag("SMART_RAG_COMPLETENESS_ENABLED")?,
        })
    }

    pub(crate) fn log(self) {
        let label = |enabled| if enabled { "enabled" } else { "disabled" };
        eprintln!(
            "Smart RAG: {} | Navigation: {} | Completeness: {}",
            label(self.enabled),
            label(self.enabled && self.navigation),
            label(self.enabled && self.completeness),
        );
    }
}

fn parse_flag(name: &str, value: Option<&str>) -> io::Result<bool> {
    match value {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name} must be 0 or 1"),
        )),
    }
}

pub struct Page {
    pub document: String,
    pub number: usize,
    pub text: String,
}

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

#[derive(Clone, Copy)]
pub(crate) struct Models<'a> {
    pub primary: &'a dyn LanguageModel,
    pub fallback: Option<&'a dyn LanguageModel>,
    pub research: Option<&'a dyn LanguageModel>,
}

pub(crate) fn answer(
    index: &impl DocumentSearch,
    models: Models<'_>,
    question: &str,
    instructions: &str,
    initial: Vec<Page>,
    config: Config,
) -> io::Result<String> {
    answer_with_models(
        index,
        models,
        question,
        instructions,
        initial,
        config.navigation,
        config.completeness,
    )
}

fn answer_with_models(
    index: &impl DocumentSearch,
    models: Models<'_>,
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

    let partial_answer =
        match crate::llm::with_fallback(models.primary, models.fallback, |model| {
            assess(model, question, instructions, &initial, None)
        })? {
            Assessment::Answered(answer) => {
                if use_completeness && multi_part_question(question) {
                    if crate::llm::with_fallback(models.primary, models.fallback, |model| {
                        review_completeness(model, question, &answer)
                    })? {
                        eprintln!("Smart RAG: primary answer passed completeness review");
                        return Ok(answer);
                    }
                    eprintln!("Smart RAG: primary answer incomplete; research needed");
                    Some(answer)
                } else {
                    eprintln!("Smart RAG: answered on primary index");
                    return Ok(answer);
                }
            }
            Assessment::OutOfScope => {
                eprintln!("Smart RAG: out of scope");
                return Ok(OUT_OF_SCOPE.to_string());
            }
            Assessment::NeedsResearch { partial_answer } => {
                eprintln!("Smart RAG: research needed");
                partial_answer
            }
        };

    let research_model = models.research.unwrap_or(models.primary);
    let mut partial_answer = partial_answer;
    if models.research.is_some() {
        eprintln!("Smart RAG: handing off to research model");
        // Reassess the original pages before narrowing the context for navigation.
        match assess(
            research_model,
            question,
            instructions,
            &initial,
            partial_answer.as_deref(),
        ) {
            Ok(Assessment::Answered(answer)) => return Ok(answer),
            Ok(Assessment::NeedsResearch {
                partial_answer: Some(answer),
            }) => partial_answer = Some(answer),
            Ok(Assessment::OutOfScope) => return Ok(OUT_OF_SCOPE.to_string()),
            Ok(Assessment::NeedsResearch {
                partial_answer: None,
            }) => {}
            Err(error) => return research::recover_partial(partial_answer, error),
        }
    }
    research::run(
        index,
        research_model,
        question,
        instructions,
        initial,
        use_navigation,
        partial_answer,
    )
}

#[cfg(test)]
mod tests;
