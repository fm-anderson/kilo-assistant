use crate::{document_map, document_summary, knowledge};
use std::path::Path;

pub(crate) fn inspect_pdf(args: &[String]) {
    let Some(path) = args.get(1) else {
        eprintln!("Usage: signal-knowledge-bot --inspect-pdf <file.pdf>");
        std::process::exit(1);
    };

    match knowledge::load_pdf(Path::new(path)) {
        Ok(document) => {
            println!("Document: {}", document.path.display());
            println!("Total pages: {}", document.pages.len());

            let text_pages = document
                .pages
                .iter()
                .filter(|page| !page.text.trim().is_empty())
                .count();

            println!("Pages containing text: {text_pages}");

            for page in document
                .pages
                .iter()
                .filter(|page| !page.text.trim().is_empty())
                .take(3)
            {
                let preview = page
                    .text
                    .split_whitespace()
                    .take(30)
                    .collect::<Vec<_>>()
                    .join(" ");

                println!("Page {}: {preview}...", page.number);
            }

            if text_pages == 0 {
                eprintln!("No extractable text found. The PDF may require OCR.");
            }
        }
        Err(error) => {
            eprintln!("PDF extraction failed: {error}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn catalog(args: &[String]) {
    if args.len() != 2 {
        eprintln!("Usage: signal-knowledge-bot --document-catalog <database.db>");
        std::process::exit(1);
    }
    if let Err(error) = document_map::catalog(Path::new(&args[1])) {
        eprintln!("Document catalog failed: {error}");
        std::process::exit(1);
    }
}

pub(crate) fn outline(args: &[String]) {
    if args.len() != 3 {
        eprintln!(
            "Usage: signal-knowledge-bot --document-outline <database.db> <document-filename>"
        );
        std::process::exit(1);
    }
    if let Err(error) = document_map::outline(Path::new(&args[1]), &args[2]) {
        eprintln!("Document outline failed: {error}");
        std::process::exit(1);
    }
}

pub(crate) fn inspect_section_excerpt(args: &[String]) {
    if args.len() != 4 {
        eprintln!(
            "Usage: signal-knowledge-bot --inspect-section-excerpt <database.db> <document-filename> <chapter.section>"
        );
        std::process::exit(1);
    }
    if let Err(error) = document_summary::inspect_excerpt(Path::new(&args[1]), &args[2], &args[3]) {
        eprintln!("Section inspection failed: {error}");
        std::process::exit(1);
    }
}

pub(crate) fn document_summaries(args: &[String]) {
    if args.len() != 2 {
        eprintln!("Usage: signal-knowledge-bot --document-summaries <database.db>");
        std::process::exit(1);
    }
    if let Err(error) = document_summary::show(Path::new(&args[1])) {
        eprintln!("Document summaries failed: {error}");
        std::process::exit(1);
    }
}
