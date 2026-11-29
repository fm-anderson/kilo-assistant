use super::{load_answering_instructions, load_language_model, load_profile, load_rag_config};
use crate::{answering, knowledge};
use std::path::Path;
use std::time::Instant;

pub(crate) fn search_pdf(args: &[String]) {
    if args.len() < 3 {
        eprintln!("Usage: signal-knowledge-bot --search-pdf <file.pdf> <question>");
        std::process::exit(1);
    }

    let path = Path::new(&args[1]);
    let question = args[2..].join(" ");

    match knowledge::load_pdf(path) {
        Ok(document) => {
            let results = knowledge::search_pages(&document, &question, 3);

            if results.is_empty() {
                println!("No matching pages found.");
                return;
            }

            println!("Question: {question}");
            println!("Relevant pages:");

            for result in &results {
                println!(
                    "  PDF page {} (score: {})",
                    result.page.number, result.score
                );
            }

            let context = knowledge::build_page_context(&document, &results);

            println!(
                "LLM context prepared: {} complete pages, {} characters",
                results.len(),
                context.chars().count()
            );
        }
        Err(error) => {
            eprintln!("PDF search failed: {error}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn search_dir(args: &[String]) {
    if args.len() < 3 {
        eprintln!("Usage: signal-knowledge-bot --search-dir <directory> <question>");
        std::process::exit(1);
    }

    let directory = Path::new(&args[1]);
    let question = args[2..].join(" ");

    let terminology = match knowledge::Terminology::load_optional(directory) {
        Ok(terminology) => terminology,
        Err(error) => {
            eprintln!("Failed to load terminology: {error}");
            std::process::exit(1);
        }
    };

    let expanded_question = terminology.expand(&question);

    use crate::knowledge::{MAX_CONTEXT_CHARS, MAX_PAGES};

    match knowledge::load_pdf_directory(directory) {
        Ok(documents) => {
            println!("Loaded {} PDF documents", documents.len());

            let ranked = knowledge::search_documents(&documents, &expanded_question, MAX_PAGES);

            let context = knowledge::build_bounded_page_context(&ranked, MAX_CONTEXT_CHARS);

            if context.pages.is_empty() {
                println!("No matching pages fit the context budget.");
                return;
            }

            println!("Question: {question}");

            if expanded_question != question {
                println!("Expanded query: {expanded_question}");
            }

            for result in &context.pages {
                println!(
                    "  {} | PDF page {} | Score {}",
                    result.document.path.display(),
                    result.page.number,
                    result.score
                );
            }

            println!(
                "LLM context: {} complete pages, {} characters",
                context.pages.len(),
                context.text.chars().count()
            );

            if context.pages.len() < ranked.len() {
                println!("Some matching pages were excluded by the context budget.");
            }
        }
        Err(error) => {
            eprintln!("Document loading failed: {error}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn ask(args: &[String]) {
    if args.len() < 3 {
        eprintln!("Usage: signal-knowledge-bot --ask <database.db> <question>");
        std::process::exit(1);
    }

    let model = load_language_model();
    let rag_config = load_rag_config();
    let question = args[2..].join(" ");

    if question.trim().is_empty() {
        eprintln!("The question cannot be empty.");
        std::process::exit(1);
    }

    let profile = load_profile();
    let instructions = load_answering_instructions(&profile);

    let index = match knowledge::SqliteIndex::open(Path::new(&args[1])) {
        Ok(index) => index,
        Err(error) => {
            eprintln!("Failed to open index: {error}");
            std::process::exit(1);
        }
    };

    match answering::answer(&index, &model, &question, &instructions, rag_config) {
        Ok(answer) => {
            println!("{}", answer.text);
            eprintln!("Answer stage: {:.2}s", answer.generation_time.as_secs_f64());
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn search_index(args: &[String]) {
    if args.len() < 3 {
        eprintln!("Usage: signal-knowledge-bot --search-index <database.db> <question>");
        std::process::exit(1);
    }

    let load_start = Instant::now();

    let index = match knowledge::SqliteIndex::open(Path::new(&args[1])) {
        Ok(index) => index,
        Err(error) => {
            eprintln!("Failed to open index: {error}");
            std::process::exit(1);
        }
    };

    let load_time = load_start.elapsed();
    let search_start = Instant::now();

    match index.search(
        &args[2..].join(" "),
        knowledge::MAX_PAGES,
        knowledge::MAX_CONTEXT_CHARS,
    ) {
        Ok(results) => {
            println!("Expanded query: {}", results.expanded_question);

            for page in &results.pages {
                println!(
                    "  {} | PDF page {} | BM25 rank {:.5}",
                    page.source, page.page_number, page.rank
                );
            }

            println!(
                "LLM context: {} complete pages, {} characters",
                results.pages.len(),
                results.context.chars().count()
            );
        }
        Err(error) => {
            eprintln!("Index search failed: {error}");
            std::process::exit(1);
        }
    }

    println!("Index load time: {load_time:?}");
    println!("Search and context time: {:?}", search_start.elapsed());
}

pub(crate) fn build_index(args: &[String]) {
    if args.len() != 3 {
        eprintln!("Usage: signal-knowledge-bot --build-index <manuals-dir> <database.db>");
        std::process::exit(1);
    }

    let started = Instant::now();

    match knowledge::SqliteIndex::build(Path::new(&args[1]), Path::new(&args[2])) {
        Ok((documents, chunks)) => {
            println!("SQLite index saved: {}", args[2]);
            println!("Documents: {documents}");
            println!("Searchable chunks: {chunks}");
            println!("Indexing time: {:?}", started.elapsed());
        }
        Err(error) => {
            eprintln!("Indexing failed: {error}");
            std::process::exit(1);
        }
    }
}
