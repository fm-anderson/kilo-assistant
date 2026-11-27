//! SQLite schema construction and document-scoped indexing, replacement, and pruning.
//! These operations write to an ingestion staging database.

use super::SqliteIndex;
use crate::knowledge::retrieval::chunk_document;
use crate::knowledge::{ConceptRules, PdfDocument, Terminology};
use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::error::Error;
use std::path::Path;

impl SqliteIndex {
    /// Replace one complete document inside a staging database, including all
    /// dependent FTS5 rows and navigation metadata.
    pub(crate) fn replace_document(
        database_path: &Path,
        document: &PdfDocument,
    ) -> Result<usize, Box<dyn Error>> {
        let mut db = Connection::open(database_path)?;
        db.execute_batch("PRAGMA foreign_keys = ON;")?;
        let tx = db.transaction()?;
        let filename = document.path.file_name().ok_or("PDF has no file name")?;
        let existing: Vec<(i64, String)> = {
            let mut stmt = tx.prepare("SELECT id, path FROM documents")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (document_id, old_path) in existing {
            if Path::new(&old_path).file_name() != Some(filename) {
                continue;
            }
            let chunk_ids: Vec<i64> = {
                let mut stmt = tx.prepare(
                    "SELECT c.id FROM chunks c JOIN pages p ON p.id = c.page_id WHERE p.document_id = ?1"
                )?;
                let rows = stmt.query_map([document_id], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for chunk_id in chunk_ids {
                tx.execute("DELETE FROM context_fts WHERE rowid = ?1", [chunk_id])?;
                tx.execute("DELETE FROM chunks_fts WHERE rowid = ?1", [chunk_id])?;
                tx.execute("DELETE FROM context_chunks WHERE chunk_id = ?1", [chunk_id])?;
            }
            tx.execute(
                "DELETE FROM chunks WHERE page_id IN (SELECT id FROM pages WHERE document_id = ?1)",
                [document_id],
            )?;
            tx.execute(
                "DELETE FROM navigation_section_summaries WHERE document_id = ?1",
                [document_id],
            )?;
            tx.execute(
                "DELETE FROM navigation_document_summaries WHERE document_id = ?1",
                [document_id],
            )?;
            tx.execute("DELETE FROM pages WHERE document_id = ?1", [document_id])?;
            tx.execute("DELETE FROM documents WHERE id = ?1", [document_id])?;
        }
        let path = document.path.to_string_lossy();
        tx.execute("INSERT INTO documents (path) VALUES (?1)", [path.as_ref()])?;
        let document_id = tx.last_insert_rowid();
        let mut page_ids = HashMap::new();
        for page in &document.pages {
            tx.execute(
                "INSERT INTO pages (document_id, page_number, text) VALUES (?1, ?2, ?3)",
                params![document_id, page.number as i64, page.text],
            )?;
            page_ids.insert(page.number, tx.last_insert_rowid());
        }
        let chunks = chunk_document(document);
        for chunk in &chunks {
            let page_id = page_ids[&chunk.page_number];
            tx.execute("INSERT INTO chunks (page_id) VALUES (?1)", [page_id])?;
            let chunk_id = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO chunks_fts (rowid, text) VALUES (?1, ?2)",
                params![chunk_id, chunk.text],
            )?;
        }
        tx.commit()?;
        Ok(chunks.len())
    }

    pub(crate) fn remove_document(
        database_path: &Path,
        filename: &std::ffi::OsStr,
    ) -> Result<(), Box<dyn Error>> {
        let path: Option<String> = {
            let db = Connection::open(database_path)?;
            let mut stmt = db.prepare("SELECT path FROM documents")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            let names: Vec<String> = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            names
                .into_iter()
                .find(|path| Path::new(path).file_name() == Some(filename))
        };
        if let Some(path) = path {
            let mut db = Connection::open(database_path)?;
            db.execute_batch("PRAGMA foreign_keys = ON")?;
            let tx = db.transaction()?;
            let id: i64 =
                tx.query_row("SELECT id FROM documents WHERE path = ?1", [&path], |r| {
                    r.get(0)
                })?;
            let ids: Vec<i64> = {
                let mut stmt = tx.prepare("SELECT c.id FROM chunks c JOIN pages p ON p.id = c.page_id WHERE p.document_id = ?1")?;
                let rows = stmt.query_map([id], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for chunk_id in ids {
                tx.execute("DELETE FROM context_fts WHERE rowid = ?1", [chunk_id])?;
                tx.execute("DELETE FROM chunks_fts WHERE rowid = ?1", [chunk_id])?;
                tx.execute("DELETE FROM context_chunks WHERE chunk_id = ?1", [chunk_id])?;
            }
            tx.execute(
                "DELETE FROM chunks WHERE page_id IN (SELECT id FROM pages WHERE document_id = ?1)",
                [id],
            )?;
            tx.execute(
                "DELETE FROM navigation_section_summaries WHERE document_id = ?1",
                [id],
            )?;
            tx.execute(
                "DELETE FROM navigation_document_summaries WHERE document_id = ?1",
                [id],
            )?;
            tx.execute("DELETE FROM pages WHERE document_id = ?1", [id])?;
            tx.execute("DELETE FROM documents WHERE id = ?1", [id])?;
            tx.commit()?;
        }
        Ok(())
    }
}

pub(in crate::knowledge) fn write_database(
    connection: &mut Connection,
    documents: &[PdfDocument],
    terminology: &Terminology,
    concepts: &ConceptRules,
) -> Result<usize, Box<dyn Error>> {
    connection.execute_batch("PRAGMA foreign_keys = ON;")?;

    let transaction = connection.transaction()?;

    transaction.execute_batch(
        "
        DROP TABLE IF EXISTS context_fts;
        DROP TABLE IF EXISTS context_chunks;
        DROP TABLE IF EXISTS chunks_fts;
        DROP TABLE IF EXISTS chunks;
        DROP TABLE IF EXISTS pages;
        DROP TABLE IF EXISTS documents;
        DROP TABLE IF EXISTS settings;

        CREATE TABLE documents (
            id INTEGER PRIMARY KEY,
            path TEXT NOT NULL UNIQUE
        );

        CREATE TABLE pages (
            id INTEGER PRIMARY KEY,
            document_id INTEGER NOT NULL
                REFERENCES documents(id),
            page_number INTEGER NOT NULL,
            text TEXT NOT NULL,
            UNIQUE(document_id, page_number)
        );

        CREATE TABLE chunks (
            id INTEGER PRIMARY KEY,
            page_id INTEGER NOT NULL REFERENCES pages(id)
        );

        CREATE INDEX idx_chunks_page ON chunks(page_id);

        CREATE VIRTUAL TABLE chunks_fts USING fts5(
            text,
            tokenize = 'unicode61'
        );

        CREATE TABLE context_chunks (
            chunk_id INTEGER PRIMARY KEY REFERENCES chunks(id),
            context TEXT NOT NULL CHECK (length(trim(context)) > 0)
        );

        CREATE VIRTUAL TABLE context_fts USING fts5(
            context,
            tokenize = 'unicode61'
        );

        CREATE TABLE settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        PRAGMA user_version = 2;
        ",
    )?;

    let terminology_json = serde_json::to_string(terminology)?;

    transaction.execute(
        "INSERT INTO settings (key, value)
         VALUES ('terminology', ?1)",
        [terminology_json],
    )?;

    let concepts_json = serde_json::to_string(concepts)?;

    transaction.execute(
        "INSERT INTO settings (key, value)
     VALUES ('concept_rules', ?1)",
        [concepts_json],
    )?;

    let mut total_chunks = 0;

    for document in documents {
        let path = document.path.to_string_lossy();

        transaction.execute("INSERT INTO documents (path) VALUES (?1)", [path.as_ref()])?;

        let document_id = transaction.last_insert_rowid();
        let mut page_ids = HashMap::new();

        for page in &document.pages {
            transaction.execute(
                "INSERT INTO pages (document_id, page_number, text)
                 VALUES (?1, ?2, ?3)",
                params![document_id, page.number as i64, page.text],
            )?;

            page_ids.insert(page.number, transaction.last_insert_rowid());
        }

        // Index chunks with link to complete pages.
        for chunk in chunk_document(document) {
            let page_id = page_ids[&chunk.page_number];

            transaction.execute("INSERT INTO chunks (page_id) VALUES (?1)", [page_id])?;

            let chunk_id = transaction.last_insert_rowid();

            transaction.execute(
                "INSERT INTO chunks_fts (rowid, text)
                 VALUES (?1, ?2)",
                params![chunk_id, chunk.text],
            )?;

            total_chunks += 1;
        }
    }

    transaction.commit()?;

    Ok(total_chunks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::PdfPage;

    #[test]
    fn replacing_document_removes_its_old_fts_and_summaries_but_keeps_other_document() {
        let path = std::env::temp_dir().join(format!(
            "rhino-doc-replace-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let original = PdfDocument {
            path: "test/one.pdf".into(),
            pages: vec![PdfPage {
                number: 1,
                text: "obsoletealpha old regulation".into(),
            }],
        };
        let unchanged = PdfDocument {
            path: "test/two.pdf".into(),
            pages: vec![PdfPage {
                number: 1,
                text: "untouchedbeta other regulation".into(),
            }],
        };
        let mut conn = Connection::open(&path).unwrap();
        write_database(
            &mut conn,
            &[original, unchanged],
            &Terminology::default(),
            &ConceptRules::default(),
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TABLE navigation_document_summaries (
                document_id INTEGER PRIMARY KEY, outline_signature TEXT NOT NULL, summary TEXT NOT NULL
             );
             CREATE TABLE navigation_section_summaries (
                document_id INTEGER NOT NULL, chapter INTEGER NOT NULL, section INTEGER NOT NULL,
                title TEXT NOT NULL, start_page INTEGER NOT NULL, end_page INTEGER NOT NULL,
                summary TEXT NOT NULL, excerpt_version INTEGER NOT NULL DEFAULT 0,
                excerpt_truncated INTEGER, PRIMARY KEY (document_id,chapter,section)
             );
             INSERT INTO navigation_document_summaries (document_id,outline_signature,summary)
               SELECT id,'old','old summary' FROM documents;
             INSERT INTO navigation_section_summaries (document_id,chapter,section,title,start_page,end_page,summary)
               SELECT id,1,1,'Old',1,1,'old section' FROM documents;
             INSERT INTO context_chunks (chunk_id,context)
               SELECT id,'old context' FROM chunks;
             INSERT INTO context_fts (rowid,context)
               SELECT id,'old context' FROM chunks;"
        ).unwrap();
        drop(conn);
        let changed = PdfDocument {
            path: "test/one.pdf".into(),
            pages: vec![PdfPage {
                number: 1,
                text: "currentgamma updated regulation".into(),
            }],
        };
        assert_eq!(SqliteIndex::replace_document(&path, &changed).unwrap(), 1);
        let db = Connection::open(&path).unwrap();
        let scalar = |query: &str| -> i64 { db.query_row(query, [], |row| row.get(0)).unwrap() };
        assert_eq!(scalar("SELECT COUNT(*) FROM documents"), 2);
        assert_eq!(scalar("SELECT COUNT(*) FROM chunks"), 2);
        assert_eq!(
            scalar("SELECT COUNT(*) FROM chunks_fts WHERE chunks_fts MATCH 'obsoletealpha'"),
            0
        );
        assert_eq!(
            scalar("SELECT COUNT(*) FROM chunks_fts WHERE chunks_fts MATCH 'currentgamma'"),
            1
        );
        assert_eq!(
            scalar("SELECT COUNT(*) FROM chunks_fts WHERE chunks_fts MATCH 'untouchedbeta'"),
            1
        );
        assert_eq!(scalar("SELECT COUNT(*) FROM context_chunks"), 1);
        assert_eq!(scalar("SELECT COUNT(*) FROM context_fts"), 1);
        assert_eq!(
            scalar("SELECT COUNT(*) FROM navigation_document_summaries"),
            1
        );
        assert_eq!(
            scalar("SELECT COUNT(*) FROM navigation_section_summaries"),
            1
        );
        assert_eq!(
            scalar(
                "SELECT COUNT(*) FROM navigation_document_summaries s JOIN documents d ON d.id=s.document_id WHERE d.path='test/two.pdf'"
            ),
            1
        );
        assert_eq!(
            scalar(
                "SELECT COUNT(*) FROM navigation_document_summaries s JOIN documents d ON d.id=s.document_id WHERE d.path='test/one.pdf'"
            ),
            0
        );
        assert_eq!(
            scalar(
                "SELECT COUNT(*) FROM pages p JOIN documents d ON d.id=p.document_id WHERE d.path='test/two.pdf' AND p.text='untouchedbeta other regulation'"
            ),
            1
        );
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
}
