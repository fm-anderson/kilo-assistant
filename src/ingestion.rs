//! Resumable, document-scoped ingestion. Work happens in a separate SQLite
//! database; publication is a single rename after complete validation.
use crate::{document_summary, knowledge};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

const LEGACY_KEY: &str = "ingestion_source_manifest_v1";
const ACTIVE_KEY: &str = "ingestion_source_manifest_v2";
const STAGING_KEY: &str = "ingestion_target_manifest_v2";
const BASE_KEY: &str = "ingestion_base_manifest_v2";
const INDEXED_KEY: &str = "ingestion_stage_indexed_v2";
const CONTEXT_BATCH: usize = 10;
const SUMMARY_BATCH: usize = 20;

#[derive(Debug, PartialEq, Eq)]
struct Options {
    source: PathBuf,
    database: PathBuf,
    model: String,
    rebuild: bool,
    prune: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Manifest {
    /// Filename => SHA-256; filenames uniquely identify PDFs in one directory.
    pdfs: BTreeMap<String, String>,
    /// An edit to shared terminology affects every document; require rebuild.
    configuration: BTreeMap<String, String>,
}

pub fn usage() -> &'static str {
    "Usage: signal-knowledge-bot ingest <pdf-directory> <database.db> [--model MODEL] [--rebuild] [--prune]"
}

fn parse(args: &[String]) -> Result<Options, Box<dyn Error>> {
    if args.len() < 3 {
        return Err(usage().into());
    }
    let mut opts = Options {
        source: PathBuf::from(&args[1]),
        database: PathBuf::from(&args[2]),
        model: "gemini-3.8-flash-low".to_owned(),
        rebuild: false,
        prune: false,
    };
    let mut pos = 3;
    while pos < args.len() {
        match args[pos].as_str() {
            "--rebuild" => opts.rebuild = true,
            "--prune" => opts.prune = true,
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
    if opts.source == opts.database {
        return Err("PDF directory and database cannot be the same path".into());
    }
    Ok(opts)
}

fn digest(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn snapshot(dir: &Path) -> Result<Manifest, Box<dyn Error>> {
    if !dir.is_dir() {
        return Err(format!(
            "PDF source directory does not exist or is not a directory: {}",
            dir.display()
        )
        .into());
    }
    let mut manifest = Manifest {
        pdfs: BTreeMap::new(),
        configuration: BTreeMap::new(),
    };
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "PDF file names must be valid UTF-8")?;
        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
        {
            // Avoid hidden double-counting on case-insensitive file systems.
            if manifest.pdfs.insert(name, digest(&path)?).is_some() {
                return Err("Duplicate PDF filename".into());
            }
        } else if matches!(name.as_str(), "terminology.json" | "concepts.json") {
            manifest.configuration.insert(name, digest(&path)?);
        }
    }
    if manifest.pdfs.is_empty() {
        return Err("No PDF files in source directory".into());
    }
    Ok(manifest)
}

// Legacy v1 recorded canonical path, file size, and modification time for
// each source file. Compare only the files recorded at that time: newly added
// PDFs must not invalidate a verified older database.
fn verified_legacy_baseline(
    db: &Path,
    source: &Path,
    legacy: &str,
) -> Result<Manifest, Box<dyn Error>> {
    let source = source.canonicalize()?;
    let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut statement = connection.prepare("SELECT path FROM documents")?;
    let indexed_paths = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut indexed = BTreeMap::new();
    for path in indexed_paths {
        let path = PathBuf::from(path);
        let canonical = path.canonicalize().map_err(|_| {
            format!(
                "Previously indexed PDF is missing: {}. Use --rebuild",
                path.display()
            )
        })?;
        if canonical.parent() != Some(source.as_path()) {
            return Err(format!(
                "Indexed PDF is outside the source directory: {}",
                canonical.display()
            )
            .into());
        }
        let name = canonical
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("Indexed PDF has an invalid filename")?
            .to_owned();
        if !name.to_ascii_lowercase().ends_with(".pdf") || indexed.insert(canonical, name).is_some()
        {
            return Err("Invalid or duplicate document in legacy database".into());
        }
    }
    if indexed.is_empty() {
        return Err("Legacy database contains no indexed documents".into());
    }

    let mut baseline = Manifest {
        pdfs: BTreeMap::new(),
        configuration: BTreeMap::new(),
    };
    let mut seen = std::collections::BTreeSet::new();
    for line in legacy.lines() {
        let mut fields = line.split('\t');
        let raw_path = fields.next().ok_or("Invalid legacy manifest")?;
        let saved_size = fields.next().ok_or("Invalid legacy manifest")?;
        let saved_time = fields.next().ok_or("Invalid legacy manifest")?;
        if fields.next().is_some() {
            return Err("Invalid legacy manifest".into());
        }
        let path = PathBuf::from(raw_path);
        let canonical = path.canonicalize().map_err(|_| {
            format!(
                "Previously indexed source is missing: {}. Use --rebuild",
                path.display()
            )
        })?;
        if canonical != path
            || canonical.parent() != Some(source.as_path())
            || !seen.insert(canonical.clone())
        {
            return Err("Invalid or duplicate path in legacy manifest".into());
        }
        let meta = fs::metadata(&canonical)?;
        let size: u64 = saved_size.parse()?;
        let timestamp: u128 = saved_time.parse()?;
        if meta.len() != size
            || meta.modified()?.duration_since(UNIX_EPOCH)?.as_nanos() != timestamp
        {
            return Err(format!(
                "Previously indexed source changed since its legacy manifest: {}. Use --rebuild",
                canonical.display()
            )
            .into());
        }
        let filename = canonical
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("Invalid legacy manifest filename")?;
        if let Some(name) = indexed.get(&canonical) {
            baseline.pdfs.insert(name.clone(), digest(&canonical)?);
        } else if matches!(filename, "terminology.json" | "concepts.json") {
            baseline
                .configuration
                .insert(filename.to_owned(), digest(&canonical)?);
        } else {
            return Err(format!("Unrecognized file in legacy manifest: {filename}").into());
        }
    }
    if baseline.pdfs.len() != indexed.len() {
        return Err("Legacy manifest does not cover every indexed PDF; use --rebuild".into());
    }
    Ok(baseline)
}

fn setting(db: &Path, key: &str) -> Result<Option<String>, Box<dyn Error>> {
    let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

fn set_setting(db: &Path, key: &str, value: &str) -> Result<(), Box<dyn Error>> {
    let connection = Connection::open(db)?;
    connection.execute("INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
    Ok(())
}

fn active_manifest(db: &Path, source: &Path) -> Result<Manifest, Box<dyn Error>> {
    if let Some(saved) = setting(db, ACTIVE_KEY)? {
        return Ok(serde_json::from_str(&saved)?);
    }
    let legacy = setting(db, LEGACY_KEY)?
        .ok_or("Existing database has no ingestion manifest. Use a new database or --rebuild")?;
    verified_legacy_baseline(db, source, &legacy)
}

fn stage_path(db: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let name = db
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Database path has no valid filename")?;
    Ok(db.with_file_name(format!("{name}.ingest-staging")))
}

fn clone_database(active: &Path, staging: &Path) -> Result<(), Box<dyn Error>> {
    let db = Connection::open_with_flags(active, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute("VACUUM INTO ?1", [staging.to_string_lossy().as_ref()])?;
    Ok(())
}

// Before abandoning obsolete staging, verify that the published database is
// structurally sound and contains the complete metadata for its own manifest.
// Open read-only: recovery must never modify the active database.
fn validate_active_for_stage_reset(db: &Path, baseline: &Manifest) -> Result<(), Box<dyn Error>> {
    let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let integrity: String = connection.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        return Err(format!("Active database failed integrity check: {integrity}").into());
    }
    let foreign_key_errors: i64 =
        connection.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })?;
    if foreign_key_errors != 0 {
        return Err(
            format!("Active database has {foreign_key_errors} foreign key violations").into(),
        );
    }
    let counts: (i64, i64, i64, i64, i64, i64, i64) = connection.query_row(
        "SELECT (SELECT COUNT(*) FROM documents),
                (SELECT COUNT(*) FROM pages),
                (SELECT COUNT(*) FROM chunks),
                (SELECT COUNT(*) FROM context_chunks),
                (SELECT COUNT(*) FROM navigation_document_summaries),
                (SELECT COUNT(*) FROM chunks_fts),
                (SELECT COUNT(*) FROM context_fts)",
        [],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        },
    )?;
    let (documents, pages, chunks, contexts, summaries, fts_chunks, fts_contexts) = counts;
    if documents != baseline.pdfs.len() as i64
        || pages == 0
        || chunks == 0
        || chunks != contexts
        || chunks != fts_chunks
        || contexts != fts_contexts
        || summaries != documents
    {
        return Err("Active database is incomplete; refusing to discard staging".into());
    }
    let missing_context: i64 = connection.query_row(
        "SELECT COUNT(*) FROM chunks c LEFT JOIN context_chunks cc
            ON cc.chunk_id = c.id WHERE cc.chunk_id IS NULL",
        [],
        |r| r.get(0),
    )?;
    let orphaned: i64 = connection.query_row(
        "SELECT (SELECT COUNT(*) FROM chunks_fts f LEFT JOIN chunks c ON c.id = f.rowid WHERE c.id IS NULL)
           + (SELECT COUNT(*) FROM context_fts f LEFT JOIN chunks c ON c.id = f.rowid WHERE c.id IS NULL)
           + (SELECT COUNT(*) FROM context_chunks cc LEFT JOIN chunks c ON c.id = cc.chunk_id WHERE c.id IS NULL)",
        [], |r| r.get(0),
    )?;
    if missing_context != 0 || orphaned != 0 {
        return Err("Active database has missing contexts or orphaned index rows".into());
    }
    Ok(())
}

// The stage is only disposable if it cannot be resumed for the current source
// and active database. Matching stages are intentionally left untouched.
fn discard_obsolete_stage(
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
    // Do not remove staging with an open SQLite journal/WAL; the writer could
    // still be using it. An operator must resolve this case explicitly.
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

fn context_remaining(db: &Path) -> Result<i64, Box<dyn Error>> {
    let connection = Connection::open(db)?;
    Ok(connection.query_row(
        "SELECT COUNT(*) FROM pages p WHERE EXISTS (
           SELECT 1 FROM chunks c LEFT JOIN context_chunks cc ON cc.chunk_id = c.id
           WHERE c.page_id = p.id AND cc.chunk_id IS NULL)",
        [],
        |r| r.get(0),
    )?)
}

fn validate(db: &Path, expected: &Manifest) -> Result<(), Box<dyn Error>> {
    let connection = Connection::open(db)?;
    let integrity: String = connection.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        return Err(format!("SQLite integrity failure: {integrity}").into());
    }
    for table in ["chunks_fts", "context_fts"] {
        connection.execute(
            &format!("INSERT INTO {table}({table}) VALUES ('integrity-check')"),
            [],
        )?;
    }
    let documents: i64 =
        connection.query_row("SELECT COUNT(*) FROM documents", [], |r| r.get(0))?;
    let pages: i64 = connection.query_row("SELECT COUNT(*) FROM pages", [], |r| r.get(0))?;
    let chunks: i64 = connection.query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))?;
    let contexts: i64 =
        connection.query_row("SELECT COUNT(*) FROM context_chunks", [], |r| r.get(0))?;
    let summaries: i64 = connection.query_row(
        "SELECT COUNT(*) FROM navigation_document_summaries",
        [],
        |r| r.get(0),
    )?;
    let fts_chunks: i64 =
        connection.query_row("SELECT COUNT(*) FROM chunks_fts", [], |r| r.get(0))?;
    let fts_contexts: i64 =
        connection.query_row("SELECT COUNT(*) FROM context_fts", [], |r| r.get(0))?;
    if documents != expected.pdfs.len() as i64
        || pages == 0
        || chunks == 0
        || contexts != chunks
        || summaries != documents
        || fts_chunks != chunks
        || fts_contexts != contexts
    {
        return Err(format!("Incomplete database: documents={documents}, pages={pages}, chunks={chunks}, contexts={contexts}, summaries={summaries}, chunk_fts={fts_chunks}, context_fts={fts_contexts}").into());
    }
    if context_remaining(db)? != 0 || document_summary::pending_count(db)? != 0 {
        return Err("Database has incomplete contextual or navigation metadata".into());
    }
    // Guard against orphaned context/FTS entries whose row counts happen to match.
    let orphaned: i64 = connection.query_row(
        "SELECT (SELECT COUNT(*) FROM chunks_fts f LEFT JOIN chunks c ON c.id = f.rowid WHERE c.id IS NULL)
           + (SELECT COUNT(*) FROM context_fts f LEFT JOIN chunks c ON c.id = f.rowid WHERE c.id IS NULL)
           + (SELECT COUNT(*) FROM context_chunks cc LEFT JOIN chunks c ON c.id = cc.chunk_id WHERE c.id IS NULL)",
        [], |r| r.get(0),
    )?;
    if orphaned > 0 {
        return Err(format!("Orphaned index rows: {orphaned}").into());
    }
    Ok(())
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
    let added: Vec<_> = target
        .pdfs
        .iter()
        .filter(|(name, hash)| baseline.pdfs.get(*name) != Some(*hash))
        .map(|(name, _)| name.clone())
        .collect();
    let removed: Vec<_> = baseline
        .pdfs
        .keys()
        .filter(|name| !target.pdfs.contains_key(*name))
        .cloned()
        .collect();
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

    // A crash during the *indexing* transaction/loop may leave a partial stage.
    // That part is cheap: discard only the staging copy and reconstruct it.
    // Completed LLM metadata is preserved once indexing has finished.
    if stage.exists() && setting(&stage, INDEXED_KEY).ok().flatten().as_deref() != Some("yes") {
        eprintln!("Discarding interrupted indexing stage: {}", stage.display());
        fs::remove_file(&stage)?;
    }
    discard_obsolete_stage(&stage, &options.database, baseline, &target_json)?;
    // If cleanup returned us to the current published version, don't make an
    // unnecessary staging copy or regenerate metadata.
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
    if stage.exists() {
        println!("Resuming staged ingestion: {}", stage.display());
    } else if !active_exists || options.rebuild {
        println!("Stage 1/3: indexing all PDF sources into staging database");
        let (documents, chunks) = knowledge::SqliteIndex::build(&options.source, &stage)?;
        set_setting(&stage, STAGING_KEY, &target_json)?;
        set_setting(&stage, BASE_KEY, &serde_json::to_string(baseline)?)?;
        set_setting(&stage, INDEXED_KEY, "yes")?;
        println!("Indexed {documents} documents and {chunks} chunks");
    } else {
        println!("Stage 1/3: applying document-level changes to staging database");
        clone_database(&options.database, &stage)?;
        // Record the intended target before modifying the staging copy, so
        // interrupted indexing cannot be mistaken for a complete stage.
        set_setting(&stage, STAGING_KEY, &target_json)?;
        set_setting(&stage, BASE_KEY, &serde_json::to_string(baseline)?)?;
        for name in &added {
            let pdf = knowledge::load_pdf(&options.source.join(name))?;
            let chunks = knowledge::SqliteIndex::replace_document(&stage, &pdf)?;
            println!("Reindexed {name}: {chunks} chunks");
        }
        for name in &removed {
            knowledge::SqliteIndex::remove_document(&stage, std::ffi::OsStr::new(name.as_str()))?;
            println!("Pruned {name}");
        }
        set_setting(&stage, INDEXED_KEY, "yes")?;
    }

    println!("Stage 2/3: generating missing contextual descriptions");
    while context_remaining(&stage)? > 0 {
        let before = context_remaining(&stage)?;
        let (pages, chunks) =
            knowledge::SqliteIndex::contextualize_with_agy(&stage, &options.model, CONTEXT_BATCH)?;
        println!(
            "Context batch: {pages} pages, {chunks} chunks; {before} pages pending before batch"
        );
        if pages == 0 || context_remaining(&stage)? >= before {
            return Err(
                "Contextualization made no progress; rerun ingestion after fixing the model error"
                    .into(),
            );
        }
    }
    println!("Stage 3/3: generating missing document and section summaries");
    loop {
        let before = document_summary::pending_count(&stage)?;
        if before == 0 {
            break;
        }
        document_summary::generate(&stage, &options.model, SUMMARY_BATCH, None)?;
        let after = document_summary::pending_count(&stage)?;
        if after >= before {
            return Err(format!("Navigation summaries remain incomplete ({after} items); rerun after correcting model errors").into());
        }
        println!("Navigation summaries remaining: {after}");
    }

    validate(&stage, &target)?;
    if snapshot(&options.source)? != target {
        return Err("PDF or configuration files changed while ingestion was running; staged data not published".into());
    }
    // Reject source publication while an active SQLite writer has WAL or
    // rollback journals that might belong to the current active file.
    if active_exists {
        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = format!("{}{}", options.database.display(), suffix);
            if Path::new(&sidecar).exists() {
                return Err(format!(
                    "Active database has SQLite sidecar {sidecar}; close writers before publishing"
                )
                .into());
            }
        }
    }
    set_setting(&stage, ACTIVE_KEY, &target_json)?;
    {
        let db = Connection::open(&stage)?;
        db.execute(
            "DELETE FROM settings WHERE key IN (?1, ?2, ?3)",
            params![STAGING_KEY, BASE_KEY, INDEXED_KEY],
        )?;
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    }
    // Both files reside in the same directory; POSIX rename is atomic.
    // Existing readers may finish on their prior snapshot.
    fs::rename(&stage, &options.database)?;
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
            "ingest", "manuals", "data.db", "--prune", "--model", "testing",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let parsed = parse(&args).unwrap();
        assert!(parsed.prune);
        assert!(!parsed.rebuild);
        assert_eq!(parsed.model, "testing");
        assert!(parse(&["ingest".into()]).is_err());
        assert!(parse(&["ingest".into(), "src".into(), "db".into(), "--model".into()]).is_err());
    }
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
                params![LEGACY_KEY, legacy],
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

    // Minimal complete published database; staging recovery reads this only.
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

    #[test]
    fn sha256_detects_content_changes() {
        let path = std::env::temp_dir().join(format!("rhino-hash-test-{}", std::process::id()));
        fs::write(&path, b"abc").unwrap();
        assert_eq!(
            digest(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        fs::write(&path, b"abd").unwrap();
        assert_ne!(
            digest(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        fs::remove_file(path).unwrap();
    }
}
