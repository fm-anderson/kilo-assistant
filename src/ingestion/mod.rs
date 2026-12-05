//! Resumable, document-scoped ingestion. Work happens in a separate SQLite
//! database; publication is a single rename after complete validation.
use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;
use std::time::Instant;

mod generation;
mod indexing;
mod sources;
mod staging;
mod validation;
use sources::{Manifest, classify_changes, snapshot};
use staging::ACTIVE_KEY;
use staging::{active_manifest, publish, recover, setting, stage_path};
use validation::validate;

#[derive(Debug, PartialEq, Eq)]
struct Options {
    source: PathBuf,
    database: PathBuf,
    model: String,
    provider: String,
    rebuild: bool,
    prune: bool,
}

pub fn usage() -> &'static str {
    "Usage: kilo-assistant ingest <pdf-directory> <database.db> --provider groq|openrouter|openai --model MODEL [--rebuild] [--prune]"
}

fn parse(args: &[String]) -> Result<Options, Box<dyn Error>> {
    if args.len() < 3 {
        return Err(usage().into());
    }
    let mut opts = Options {
        source: PathBuf::from(&args[1]),
        database: PathBuf::from(&args[2]),
        model: String::new(),
        provider: String::new(),
        rebuild: false,
        prune: false,
    };
    let mut pos = 3;
    while pos < args.len() {
        match args[pos].as_str() {
            "--rebuild" => opts.rebuild = true,
            "--prune" => opts.prune = true,
            "--provider" => {
                let value = args.get(pos + 1).ok_or("Missing value for --provider")?;
                if !matches!(value.as_str(), "groq" | "openrouter" | "openai") {
                    return Err("--provider must be groq, openrouter, or openai".into());
                }
                opts.provider.clone_from(value);
                pos += 1;
            }
            "--model" => {
                let value = args.get(pos + 1).ok_or("Missing value for --model")?;
                if value.trim().is_empty() || value.starts_with("--") {
                    return Err("Invalid model name".into());
                }
                opts.model.clone_from(value);
                pos += 1;
            }
            other => return Err(format!("Unknown option: {other}. {}", usage()).into()),
        }
        pos += 1;
    }
    if opts.provider.is_empty() {
        return Err("--provider is required for ingestion".into());
    }
    if opts.model.is_empty() {
        return Err("--model is required for ingestion".into());
    }
    if opts.source == opts.database {
        return Err("PDF directory and database cannot be the same path".into());
    }
    Ok(opts)
}

pub fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let options = parse(args)?;
    let target = snapshot(&options.source)?;
    let target_json = serde_json::to_string(&target)?;
    let stage = stage_path(&options.database)?;
    let started = Instant::now();
    if options.source.canonicalize()?
        == options
            .database
            .canonicalize()
            .unwrap_or(options.database.clone())
    {
        return Err("Source directory and database resolve to the same path".into());
    }
    let active_exists = options.database.exists();
    let old = if active_exists && !options.rebuild {
        Some(active_manifest(&options.database, &options.source)?)
    } else {
        None
    };

    let empty = Manifest {
        pdfs: BTreeMap::new(),
        configuration: BTreeMap::new(),
    };
    let baseline = old.as_ref().unwrap_or(&empty);
    let (added, removed) = classify_changes(&target, baseline);
    if !removed.is_empty() && !options.prune && !options.rebuild {
        return Err(format!(
            "Removed PDF(s): {}. Restore them or run with --prune to delete their indexed data",
            removed.join(", ")
        )
        .into());
    }
    if !options.rebuild && active_exists && baseline.configuration != target.configuration {
        return Err("Retrieval configuration changed (terminology.json or concepts.json); use --rebuild to refresh all documents".into());
    }

    recover(&stage, &options.database, baseline, &target_json)?;
    // If cleanup returned us to the current version, don't make a staging copy or regenerate metadata.
    if !options.rebuild
        && active_exists
        && !stage.exists()
        && setting(&options.database, ACTIVE_KEY)?.is_some()
        && baseline == &target
    {
        validate(&options.database, &target)?;
        println!(
            "Source unchanged; database already complete (elapsed {:.1}s)",
            started.elapsed().as_secs_f64()
        );
        return Ok(());
    }
    indexing::prepare(
        &options,
        &stage,
        baseline,
        &target_json,
        &added,
        &removed,
        active_exists,
    )?;
    generation::complete(&stage, &options.provider, &options.model)?;

    validate(&stage, &target)?;
    if snapshot(&options.source)? != target {
        return Err("PDF or configuration files changed while ingestion was running; staged data not published".into());
    }
    publish(&stage, &options.database, active_exists, &target_json)?;
    println!(
        "Published: {} (+{} changed/new, -{} pruned); elapsed {:.1}s",
        options.database.display(),
        added.len(),
        removed.len(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_options() {
        let args: Vec<String> = [
            "ingest",
            "manuals",
            "data.db",
            "--prune",
            "--provider",
            "openai",
            "--model",
            "testing",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let parsed = parse(&args).unwrap();
        assert!(parsed.prune);
        assert!(!parsed.rebuild);
        assert_eq!(parsed.model, "testing");
        assert_eq!(parsed.provider, "openai");
        let with_provider = [
            "ingest",
            "manuals",
            "data.db",
            "--provider",
            "groq",
            "--model",
            "custom",
        ];
        let args: Vec<String> = with_provider.iter().map(|s| s.to_string()).collect();
        assert_eq!(parse(&args).unwrap().provider, "groq");
        let bad: Vec<String> = ["ingest", "manuals", "data.db", "--provider", "unknown"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(parse(&bad).is_err());
        let removed: Vec<String> = [
            "ingest",
            "manuals",
            "data.db",
            "--provider",
            "unsupported-provider",
            "--model",
            "testing",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(parse(&removed).is_err());
        assert!(parse(&["ingest".into(), "src".into(), "db".into()]).is_err());
        let missing_model: Vec<String> = ["ingest", "manuals", "data.db", "--provider", "groq"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(parse(&missing_model).is_err());
        assert!(parse(&["ingest".into()]).is_err());
        assert!(parse(&["ingest".into(), "src".into(), "db".into(), "--model".into()]).is_err());
    }
}
