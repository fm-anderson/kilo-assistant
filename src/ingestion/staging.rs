//! Staging database lifecycle, recovery, and atomic publication.
use super::sources::{Manifest, verified_legacy_baseline};
use super::validation::validate_active_for_stage_reset;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) const LEGACY_KEY: &str = "ingestion_source_manifest_v1";
pub(super) const ACTIVE_KEY: &str = "ingestion_source_manifest_v2";
pub(super) const STAGING_KEY: &str = "ingestion_target_manifest_v2";
pub(super) const BASE_KEY: &str = "ingestion_base_manifest_v2";
pub(super) const INDEXED_KEY: &str = "ingestion_stage_indexed_v2";

pub(super) fn setting(db: &Path, key: &str) -> Result<Option<String>, Box<dyn Error>> {
    let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

pub(super) fn set_setting(db: &Path, key: &str, value: &str) -> Result<(), Box<dyn Error>> {
    let connection = Connection::open(db)?;
    connection.execute("INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
    Ok(())
}

pub(super) fn active_manifest(db: &Path, source: &Path) -> Result<Manifest, Box<dyn Error>> {
    if let Some(saved) = setting(db, ACTIVE_KEY)? {
        return Ok(serde_json::from_str(&saved)?);
    }
    let legacy = setting(db, LEGACY_KEY)?
        .ok_or("Existing database has no ingestion manifest. Use a new database or --rebuild")?;
    verified_legacy_baseline(db, source, &legacy)
}

pub(super) fn stage_path(db: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let name = db
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Database path has no valid filename")?;
    Ok(db.with_file_name(format!("{name}.ingest-staging")))
}

pub(super) fn clone_database(active: &Path, staging: &Path) -> Result<(), Box<dyn Error>> {
    let db = Connection::open_with_flags(active, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute("VACUUM INTO ?1", [staging.to_string_lossy().as_ref()])?;
    Ok(())
}

// Open read-only: recovery must never modify the active database.
// The stage is only disposable if it cannot be resumed for the current source and active database.
pub(super) fn discard_obsolete_stage(
    stage: &Path,
    active: &Path,
    baseline: &Manifest,
    target_json: &str,
) -> Result<bool, Box<dyn Error>> {
    if !stage.exists() {
        return Ok(false);
    }
    let expected_base = serde_json::to_string(baseline)?;
    let matching = setting(stage, STAGING_KEY).ok().flatten().as_deref() == Some(target_json)
        && setting(stage, BASE_KEY).ok().flatten().as_deref() == Some(expected_base.as_str());
    if matching {
        return Ok(false);
    }
    if !active.exists() {
        return Err("Staging does not match current sources, and no active database exists; refusing automatic cleanup".into());
    }
    validate_active_for_stage_reset(active, baseline)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = format!("{}{}", stage.display(), suffix);
        if Path::new(&sidecar).exists() {
            return Err(format!("Stale staging has a SQLite sidecar ({sidecar}); close its connections before retrying").into());
        }
    }
    fs::remove_file(stage)?;
    eprintln!("Discarded obsolete staging database: {}", stage.display());
    Ok(true)
}

pub(super) fn recover(
    stage: &Path,
    active: &Path,
    baseline: &Manifest,
    target_json: &str,
) -> Result<(), Box<dyn Error>> {
    if stage.exists() && setting(stage, INDEXED_KEY).ok().flatten().as_deref() != Some("yes") {
        eprintln!("Discarding interrupted indexing stage: {}", stage.display());
        fs::remove_file(stage)?;
    }
    discard_obsolete_stage(stage, active, baseline, target_json)?;
    Ok(())
}

/// Finalize the validated staging database and replace the active path.
pub(super) fn publish(
    stage: &Path,
    active: &Path,
    active_exists: bool,
    target_json: &str,
) -> Result<(), Box<dyn Error>> {
    if active_exists {
        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = format!("{}{}", active.display(), suffix);
            if Path::new(&sidecar).exists() {
                return Err(format!(
                    "Active database has SQLite sidecar {sidecar}; close writers before publishing"
                )
                .into());
            }
        }
    }
    set_setting(stage, ACTIVE_KEY, target_json)?;
    {
        let db = Connection::open(stage)?;
        db.execute(
            "DELETE FROM settings WHERE key IN (?1, ?2, ?3)",
            params![STAGING_KEY, BASE_KEY, INDEXED_KEY],
        )?;
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    }
    fs::rename(stage, active)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingestion::sources::{digest, snapshot};
    use std::collections::BTreeMap;
    use std::time::UNIX_EPOCH;

    #[test]
    fn legacy_manifest_allows_new_pdf_without_reindexing_old_one() {
        let root = std::env::temp_dir().join(format!(
            "rhino-legacy-migration-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&root).unwrap();
        let old_pdf = root.join("old.pdf");
        fs::write(&old_pdf, b"previously indexed PDF").unwrap();
        let db_path = root.join("test.db");
        let connection = Connection::open(&db_path).unwrap();
        connection.execute_batch("CREATE TABLE documents (id INTEGER PRIMARY KEY, path TEXT NOT NULL); CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);").unwrap();
        connection
            .execute(
                "INSERT INTO documents (path) VALUES (?1)",
                [old_pdf.to_str().unwrap()],
            )
            .unwrap();
        let metadata = fs::metadata(&old_pdf).unwrap();
        let legacy = format!(
            "{}\t{}\t{}",
            old_pdf.canonicalize().unwrap().display(),
            metadata.len(),
            metadata
                .modified()
                .unwrap()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        connection
            .execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)",
                rusqlite::params![LEGACY_KEY, legacy],
            )
            .unwrap();
        drop(connection);
        fs::write(root.join("new.pdf"), b"new PDF").unwrap();
        let target = snapshot(&root).unwrap();
        let old = active_manifest(&db_path, &root).unwrap();
        assert_eq!(old.pdfs.len(), 1);
        assert!(old.pdfs.contains_key("old.pdf"));
        assert!(!old.pdfs.contains_key("new.pdf"));
        assert_eq!(target.pdfs.len(), 2);
        fs::write(&old_pdf, b"changed old PDF contents").unwrap();
        assert!(active_manifest(&db_path, &root).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    fn published_fixture(db: &Path) {
        let connection = Connection::open(db).unwrap();
        connection.execute_batch(
            "CREATE TABLE documents (id INTEGER PRIMARY KEY, path TEXT NOT NULL);
             CREATE TABLE pages (id INTEGER PRIMARY KEY, document_id INTEGER REFERENCES documents(id));
             CREATE TABLE chunks (id INTEGER PRIMARY KEY, page_id INTEGER REFERENCES pages(id));
             CREATE TABLE context_chunks (chunk_id INTEGER PRIMARY KEY REFERENCES chunks(id));
             CREATE TABLE navigation_document_summaries (document_id INTEGER PRIMARY KEY REFERENCES documents(id));
             CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE VIRTUAL TABLE chunks_fts USING fts5(text);
             CREATE VIRTUAL TABLE context_fts USING fts5(context);
             INSERT INTO documents VALUES (1, 'original.pdf');
             INSERT INTO pages VALUES (1, 1);
             INSERT INTO chunks VALUES (1, 1);
             INSERT INTO context_chunks VALUES (1);
             INSERT INTO navigation_document_summaries VALUES (1);
             INSERT INTO chunks_fts(rowid, text) VALUES (1, 'original');
             INSERT INTO context_fts(rowid, context) VALUES (1, 'original context');"
        ).unwrap();
    }

    #[test]
    fn obsolete_stage_is_removed_only_with_a_healthy_active_database() {
        let root = std::env::temp_dir().join(format!(
            "rhino-stale-stage-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&root).unwrap();
        let active = root.join("active.db");
        let stage = stage_path(&active).unwrap();
        let baseline = Manifest {
            pdfs: [("original.pdf".to_owned(), "hash-a".to_owned())].into(),
            configuration: BTreeMap::new(),
        };
        let new_target = Manifest {
            pdfs: [("original.pdf".to_owned(), "hash-b".to_owned())].into(),
            configuration: BTreeMap::new(),
        };
        let target_json = serde_json::to_string(&new_target).unwrap();
        let baseline_json = serde_json::to_string(&baseline).unwrap();
        published_fixture(&active);
        {
            let connection = Connection::open(&stage).unwrap();
            connection
                .execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)")
                .unwrap();
        }
        set_setting(&stage, STAGING_KEY, &target_json).unwrap();
        set_setting(&stage, BASE_KEY, &baseline_json).unwrap();
        let active_before = digest(&active).unwrap();

        // A matching, resumable staging database must survive.
        assert!(!discard_obsolete_stage(&stage, &active, &baseline, &target_json).unwrap());
        assert!(stage.exists());

        // Source changed while a previous attempt was incomplete.
        let changed_again = Manifest {
            pdfs: [("original.pdf".to_owned(), "hash-c".to_owned())].into(),
            configuration: BTreeMap::new(),
        };
        let changed_json = serde_json::to_string(&changed_again).unwrap();
        assert!(discard_obsolete_stage(&stage, &active, &baseline, &changed_json).unwrap());
        assert!(!stage.exists());
        assert_eq!(digest(&active).unwrap(), active_before);

        // If the active DB is incomplete, don't throw away staging.
        {
            let connection = Connection::open(&active).unwrap();
            connection
                .execute("DELETE FROM context_chunks", [])
                .unwrap();
        }
        {
            let connection = Connection::open(&stage).unwrap();
            connection
                .execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)")
                .unwrap();
        }
        set_setting(&stage, STAGING_KEY, &target_json).unwrap();
        set_setting(&stage, BASE_KEY, &baseline_json).unwrap();
        assert!(discard_obsolete_stage(&stage, &active, &baseline, &changed_json).is_err());
        assert!(stage.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
