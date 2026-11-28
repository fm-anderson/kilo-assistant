use crate::{cli_options, document_summary, knowledge, llm};
use std::path::Path;
use std::time::Instant;

pub(crate) fn contextualize_index(args: &[String]) {
    if args.len() < 2 {
        eprintln!(
            "Usage: signal-knowledge-bot --contextualize-index <database.db> [--provider agy|groq|openrouter|openai] [--model MODEL] [--max-pages N]"
        );
        std::process::exit(1);
    }
    let path = Path::new(&args[1]);
    let options =
        cli_options::parse(&args[2..], cli_options::Kind::Contextualize).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(1);
        });
    let started = Instant::now();
    eprintln!(
        "Contextualizing {} using {} (up to {} pages)",
        path.display(),
        options.model,
        options.limit
    );
    let generator = match llm::ConfiguredGenerator::new(options.provider, options.model) {
        Ok(generator) => generator,
        Err(error) => {
            eprintln!("Invalid generation provider: {error}");
            std::process::exit(1);
        }
    };
    match knowledge::SqliteIndex::contextualize(path, &generator, options.limit) {
        Ok((pages, chunks)) => {
            println!("Complete: {pages} PDF pages, {chunks} chunks contextualized");
            println!("Elapsed: {:.2}s", started.elapsed().as_secs_f64());
        }
        Err(error) => {
            eprintln!("Contextualization failed: {error}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn summarize_documents(args: &[String]) {
    if args.len() < 2 {
        eprintln!(
            "Usage: signal-knowledge-bot --summarize-documents <database.db> [--provider agy|groq|openrouter|openai] [--model MODEL] [--max-items N] [--document DOCUMENT]"
        );
        std::process::exit(1);
    }
    let options =
        cli_options::parse(&args[2..], cli_options::Kind::Summarize).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(1);
        });
    let generator = match llm::ConfiguredGenerator::new(options.provider, options.model) {
        Ok(generator) => generator,
        Err(error) => {
            eprintln!("Invalid generation provider: {error}");
            std::process::exit(1);
        }
    };
    if let Err(error) = document_summary::generate(
        Path::new(&args[1]),
        &generator,
        options.limit,
        options.document,
    ) {
        eprintln!("Summary generation failed: {error}");
        std::process::exit(1);
    }
}
