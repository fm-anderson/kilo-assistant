use crate::{context_eval, knowledge};
use std::path::Path;

pub(crate) fn eval_retrieval(args: &[String]) {
    if args.len() != 3 {
        eprintln!("Usage: signal-knowledge-bot --eval-retrieval <manuals-dir> <evaluation.json>");
        std::process::exit(1);
    }

    let directory = Path::new(&args[1]);
    let cases_path = Path::new(&args[2]);

    if let Err(error) = knowledge::run_evaluation(directory, cases_path) {
        eprintln!("Retrieval evaluation failed: {error}");
        std::process::exit(1);
    }
}

pub(crate) fn eval_context(args: &[String]) {
    if args.len() != 3 {
        eprintln!("Usage: signal-knowledge-bot --eval-context <database.db> <evaluation.json>");
        std::process::exit(1);
    }

    if let Err(error) = context_eval::run(Path::new(&args[1]), Path::new(&args[2])) {
        eprintln!("Contextual evaluation failed: {error}");
        std::process::exit(1);
    }
}

pub(crate) fn eval_index(args: &[String]) {
    if args.len() != 3 {
        eprintln!("Usage: signal-knowledge-bot --eval-index <database.db> <evaluation.json>");
        std::process::exit(1);
    }

    if let Err(error) = knowledge::run_index_evaluation(Path::new(&args[1]), Path::new(&args[2])) {
        eprintln!("SQLite evaluation failed: {error}");
        std::process::exit(1);
    }
}
