//! Shared question-answering pipeline for CLI and Signal.
//! Message routing and user-facing fallback replies stay with callers.

use crate::{knowledge, llm, smart_rag};
use std::error::Error;
use std::fmt;
use std::io;
use std::time::{Duration, Instant};

pub struct Answer {
    pub text: String,
    pub generation_time: Duration,
}

#[derive(Debug)]
pub enum AnswerError {
    Retrieval(io::Error),
    Generation(io::Error),
}

impl fmt::Display for AnswerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Retrieval(error) => write!(formatter, "Retrieval failed: {error}"),
            Self::Generation(error) => write!(formatter, "Answer generation failed: {error}"),
        }
    }
}

impl Error for AnswerError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Retrieval(error) | Self::Generation(error) => Some(error),
        }
    }
}

pub fn answer(
    index: &knowledge::SqliteIndex,
    model: &dyn llm::LanguageModel,
    question: &str,
    instructions: &str,
) -> Result<Answer, AnswerError> {
    let deadline = Instant::now()
        .checked_add(llm::answer_timeout().map_err(AnswerError::Generation)?)
        .ok_or_else(|| {
            AnswerError::Generation(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Answer timeout is too large",
            ))
        })?;
    let model = llm::InteractiveModel::new(model, deadline);
    let results = index
        .search(question, knowledge::MAX_PAGES, knowledge::MAX_CONTEXT_CHARS)
        .map_err(|error| AnswerError::Retrieval(io::Error::other(error)))?;

    eprintln!(
        "Retrieved {} pages, {} context characters.",
        results.pages.len(),
        results.context.chars().count()
    );

    llm::remaining(deadline).map_err(AnswerError::Generation)?;
    let started = Instant::now();
    let text = if smart_rag::enabled() {
        smart_rag::answer(
            index,
            &model,
            question,
            instructions,
            results
                .pages
                .into_iter()
                .map(|page| smart_rag::Page {
                    document: page.source,
                    number: page.page_number,
                    text: page.text,
                })
                .collect(),
        )
    } else {
        llm::answer_question(
            &model,
            question,
            results.pages.iter().map(|page| llm::Source {
                document: &page.source,
                page: page.page_number,
                text: &page.text,
            }),
            instructions,
        )
    }
    .map_err(AnswerError::Generation)?;

    llm::remaining(deadline).map_err(AnswerError::Generation)?;

    Ok(Answer {
        text,
        generation_time: started.elapsed(),
    })
}
