//! Complete contextual descriptions and document/section summaries in staging.
//! Both loops remain resumable: already-committed metadata is not regenerated.
use super::validation::context_remaining;
use crate::{document_summary, knowledge, llm::ConfiguredGenerator};
use std::error::Error;
use std::path::Path;

const CONTEXT_BATCH: usize = 10;
const SUMMARY_BATCH: usize = 20;

pub(super) fn complete(stage: &Path, provider: &str, model: &str) -> Result<(), Box<dyn Error>> {
    let generator = ConfiguredGenerator::new(provider, model)?;
    println!("Generation provider: {provider} | Model: {model}");
    println!("Stage 2/3: generating missing contextual descriptions");
    while context_remaining(stage)? > 0 {
        let before = context_remaining(stage)?;
        let (pages, chunks) =
            knowledge::SqliteIndex::contextualize(stage, &generator, CONTEXT_BATCH)?;
        println!(
            "Context batch: {pages} pages, {chunks} chunks; {before} pages pending before batch"
        );
        if pages == 0 || context_remaining(stage)? >= before {
            return Err(
                "Contextualization made no progress; rerun ingestion after fixing the model error"
                    .into(),
            );
        }
    }
    println!("Stage 3/3: generating missing document and section summaries");
    loop {
        let before = document_summary::pending_count(stage)?;
        if before == 0 {
            break;
        }
        document_summary::generate(stage, &generator, SUMMARY_BATCH, None)?;
        let after = document_summary::pending_count(stage)?;
        if after >= before {
            return Err(format!("Navigation summaries remain incomplete ({after} items); rerun after correcting model errors").into());
        }
        println!("Navigation summaries remaining: {after}");
    }
    Ok(())
}
