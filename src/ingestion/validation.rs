//! Readiness checks for contextual metadata and publication.
use super::sources::Manifest;
use crate::document_summary;
use rusqlite::{Connection, OpenFlags};
use std::error::Error;
use std::path::Path;

pub(super) fn context_remaining(db: &Path) -> Result<i64, Box<dyn Error>> {
    let connection = Connection::open(db)?;
    Ok(connection.query_row(
        "SELECT COUNT(*) FROM pages p WHERE EXISTS (
           SELECT 1 FROM chunks c LEFT JOIN context_chunks cc ON cc.chunk_id = c.id
           WHERE c.page_id = p.id AND cc.chunk_id IS NULL)",
        [],
        |r| r.get(0),
    )?)
}

pub(super) fn validate(db: &Path, expected: &Manifest) -> Result<(), Box<dyn Error>> {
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

pub(super) fn validate_active_for_stage_reset(
    db: &Path,
    baseline: &Manifest,
) -> Result<(), Box<dyn Error>> {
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
