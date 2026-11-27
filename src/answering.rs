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

impl AnswerError {
    pub fn user_message(&self) -> &'static str {
        match self {
            Self::Generation(error) if error.kind() == io::ErrorKind::TimedOut => {
                "Your question took too long to process. Please try again."
            }

            Self::Generation(error) if error.kind() == io::ErrorKind::InvalidData => {
                "I could not verify an answer using the authorized documents. Please try rephrasing your question."
            }

            _ => "The answering service is temporarily unavailable. Please try again later.",
        }
    }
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
    models: &llm::AnswerModels,
    question: &str,
    instructions: &str,
    rag_config: smart_rag::Config,
) -> Result<Answer, AnswerError> {
    let deadline = Instant::now()
        .checked_add(llm::answer_timeout().map_err(AnswerError::Generation)?)
        .ok_or_else(|| {
            AnswerError::Generation(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Answer timeout is too large",
            ))
        })?;
    let model = llm::InteractiveModel::new(models.primary.as_ref(), deadline);
    let fallback = models
        .fallback
        .as_deref()
        .map(|other| model.with_model(other));
    let research = models
        .research
        .as_deref()
        .map(|other| model.with_model(other));
    let fallback = fallback
        .as_ref()
        .map(|other| other as &dyn llm::LanguageModel);
    let research = research
        .as_ref()
        .map(|other| other as &dyn llm::LanguageModel);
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
    let text = if rag_config.enabled {
        smart_rag::answer(
            index,
            smart_rag::Models {
                primary: &model,
                fallback,
                research,
            },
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
            rag_config,
        )
    } else {
        llm::with_fallback(&model, fallback, |active| {
            llm::answer_question(
                active,
                question,
                results.pages.iter().map(|page| llm::Source {
                    document: &page.source,
                    page: page.page_number,
                    text: &page.text,
                }),
                instructions,
            )
        })
    }
    .map_err(AnswerError::Generation)?;

    // A validated partial answer can be returned if optional research consumed the budget.
    Ok(Answer {
        text,
        generation_time: started.elapsed(),
    })
}
