//! CLI entrypoints grouped by workflow. Domain behavior stays in its owning module.
pub(crate) mod documents;
pub(crate) mod evaluation;
pub(crate) mod generation;
pub(crate) mod search;
pub(crate) mod signal;

use crate::llm;
use std::path::Path;

fn load_answering_instructions() -> String {
    let path = Path::new("config/answering.txt");

    match llm::load_instructions(path) {
        Ok(instructions) => instructions,
        Err(error) => {
            eprintln!("Failed to load {}: {error}", path.display());
            std::process::exit(1);
        }
    }
}

fn load_language_model() -> llm::AnswerModels {
    match llm::load_answer_models() {
        Ok(model) => model,
        Err(error) => {
            eprintln!("Failed to configure language model: {error}");
            std::process::exit(1);
        }
    }
}

fn load_rag_config() -> crate::smart_rag::Config {
    match crate::smart_rag::Config::load() {
        Ok(config) => {
            config.log();
            config
        }
        Err(error) => {
            eprintln!("Failed to configure Smart RAG: {error}");
            std::process::exit(1);
        }
    }
}
