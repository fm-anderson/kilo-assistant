//! Apply document-level indexing changes to a staging database.
//! Coordinator decides if ingestion is needed. This module owns
//! the full-build, incremental-update, and resume paths.
use super::Options;
use super::sources::Manifest;
use super::staging::{BASE_KEY, INDEXED_KEY, STAGING_KEY, clone_database, set_setting};
use crate::knowledge;
use std::error::Error;
use std::path::Path;

pub(super) fn prepare(
    options: &Options,
    stage: &Path,
    baseline: &Manifest,
    target_json: &str,
    added: &[String],
    removed: &[String],
    active_exists: bool,
) -> Result<(), Box<dyn Error>> {
    if stage.exists() {
        println!("Resuming staged ingestion: {}", stage.display());
    } else if !active_exists || options.rebuild {
        println!("Stage 1/3: indexing all PDF sources into staging database");
        let (documents, chunks) = knowledge::SqliteIndex::build(&options.source, stage)?;
        set_setting(stage, STAGING_KEY, target_json)?;
        set_setting(stage, BASE_KEY, &serde_json::to_string(baseline)?)?;
        set_setting(stage, INDEXED_KEY, "yes")?;
        println!("Indexed {documents} documents and {chunks} chunks");
    } else {
        println!("Stage 1/3: applying document-level changes to staging database");
        clone_database(&options.database, stage)?;
        // Record the intended target before modifying the staging copy, so
        // interrupted indexing cannot be mistaken for a complete stage.
        set_setting(stage, STAGING_KEY, target_json)?;
        set_setting(stage, BASE_KEY, &serde_json::to_string(baseline)?)?;
        for name in added {
            let pdf = knowledge::load_pdf(&options.source.join(name))?;
            let chunks = knowledge::SqliteIndex::replace_document(stage, &pdf)?;
            println!("Reindexed {name}: {chunks} chunks");
        }
        for name in removed {
            knowledge::SqliteIndex::remove_document(stage, std::ffi::OsStr::new(name.as_str()))?;
            println!("Pruned {name}");
        }
        set_setting(stage, INDEXED_KEY, "yes")?;
    }
    Ok(())
}
