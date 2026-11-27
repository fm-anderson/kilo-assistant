//! SQLite persistence for generated navigation metadata.

use crate::document_map::Section;
use rusqlite::{Connection, OptionalExtension, params};
use std::error::Error;

use super::Pages;

pub(super) fn sql_setup(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS navigation_document_summaries (
            document_id INTEGER PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
            outline_signature TEXT NOT NULL,
            summary TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS navigation_section_summaries (
            document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
            chapter INTEGER NOT NULL,
            section INTEGER NOT NULL,
            title TEXT NOT NULL,
            start_page INTEGER NOT NULL,
            end_page INTEGER NOT NULL,
            summary TEXT NOT NULL,
            excerpt_version INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (document_id, chapter, section)
         );",
    )?;

    let mut fields = db.prepare("PRAGMA table_info(navigation_section_summaries)")?;
    let names = fields.query_map([], |row| row.get::<_, String>(1))?;
    let has_version = names
        .collect::<rusqlite::Result<Vec<_>>>()?
        .iter()
        .any(|name| name == "excerpt_version");
    if !has_version {
        db.execute_batch("ALTER TABLE navigation_section_summaries ADD COLUMN excerpt_version INTEGER NOT NULL DEFAULT 0")?;
    }
    let mut fields = db.prepare("PRAGMA table_info(navigation_section_summaries)")?;
    let names = fields.query_map([], |row| row.get::<_, String>(1))?;
    let has_truncated = names
        .collect::<rusqlite::Result<Vec<_>>>()?
        .iter()
        .any(|name| name == "excerpt_truncated");
    if !has_truncated {
        db.execute_batch(
            "ALTER TABLE navigation_section_summaries ADD COLUMN excerpt_truncated INTEGER",
        )?;
    }
    Ok(())
}

pub(super) fn source_documents(db: &Connection) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut statement = db.prepare("SELECT id, path FROM documents ORDER BY path")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

pub(super) fn document_pages(db: &Connection, id: i64) -> rusqlite::Result<Pages> {
    let mut statement = db.prepare(
        "SELECT page_number, text FROM pages WHERE document_id = ?1 ORDER BY page_number",
    )?;
    let rows = statement.query_map(params![id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

pub(super) fn document_summary_is_current(
    db: &Connection,
    document_id: i64,
    signature: &str,
) -> rusqlite::Result<bool> {
    let cached: Option<String> = db
        .query_row(
            "SELECT outline_signature FROM navigation_document_summaries WHERE document_id = ?1",
            params![document_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(cached.as_deref() == Some(signature))
}

pub(super) fn section_summary_is_current(
    db: &Connection,
    document_id: i64,
    section: &Section,
) -> Result<bool, Box<dyn Error>> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM navigation_section_summaries
         WHERE document_id=?1 AND chapter=?2 AND section=?3 AND title=?4
         AND start_page=?5 AND end_page=?6 AND excerpt_version=1)",
        params![
            document_id,
            i64::try_from(section.chapter)?,
            i64::try_from(section.section)?,
            &section.title,
            section.start_page,
            section.end_page,
        ],
        |row| row.get(0),
    )?)
}

pub(super) fn save_document_summary(
    db: &Connection,
    document_id: i64,
    signature: &str,
    summary: &str,
) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO navigation_document_summaries (document_id, outline_signature, summary)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(document_id) DO UPDATE SET outline_signature=excluded.outline_signature,
         summary=excluded.summary",
        params![document_id, signature, summary],
    )?;
    Ok(())
}

pub(super) fn save_section_summary(
    db: &mut Connection,
    document_id: i64,
    section: &Section,
    summary: &str,
    excerpt_truncated: bool,
) -> Result<(), Box<dyn Error>> {
    let transaction = db.transaction()?;
    transaction.execute(
        "INSERT INTO navigation_section_summaries
         (document_id, chapter, section, title, start_page, end_page, summary, excerpt_version, excerpt_truncated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)
         ON CONFLICT(document_id,chapter,section) DO UPDATE SET
         title=excluded.title, start_page=excluded.start_page,
         end_page=excluded.end_page, summary=excluded.summary,
         excerpt_version=excluded.excerpt_version,
         excerpt_truncated=excluded.excerpt_truncated",
        params![
            document_id,
            i64::try_from(section.chapter)?,
            i64::try_from(section.section)?,
            &section.title,
            section.start_page,
            section.end_page,
            summary,
            excerpt_truncated
        ],
    )?;
    transaction.commit()?;
    Ok(())
}

pub(super) fn list_summaries(db: &Connection) -> rusqlite::Result<Vec<(String, String, i64)>> {
    let mut statement = db.prepare(
        "SELECT d.path, s.summary, (SELECT COUNT(*) FROM navigation_section_summaries x
         WHERE x.document_id=d.id) FROM navigation_document_summaries s
         JOIN documents d ON d.id=s.document_id ORDER BY d.path",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_summary_writes_update_cache_and_preserve_section_metadata() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TABLE documents (id INTEGER PRIMARY KEY, path TEXT NOT NULL);
             INSERT INTO documents VALUES (1, 'manuals/example.pdf');",
        )
        .unwrap();
        sql_setup(&db).unwrap();

        save_document_summary(&db, 1, "outline-v1", "initial summary").unwrap();
        save_document_summary(&db, 1, "outline-v2", "updated summary").unwrap();
        assert!(document_summary_is_current(&db, 1, "outline-v2").unwrap());
        assert!(!document_summary_is_current(&db, 1, "outline-v1").unwrap());

        let section = Section {
            chapter: 2,
            section: 4,
            title: "Operations".to_owned(),
            start_page: 10,
            end_page: 12,
        };
        save_section_summary(&mut db, 1, &section, "initial section", false).unwrap();
        save_section_summary(&mut db, 1, &section, "updated section", true).unwrap();
        assert!(section_summary_is_current(&db, 1, &section).unwrap());

        let stored: (String, i64, i64) = db
            .query_row(
                "SELECT summary, excerpt_version, excerpt_truncated
                 FROM navigation_section_summaries WHERE document_id=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(stored, ("updated section".to_owned(), 1, 1));
        assert_eq!(
            list_summaries(&db).unwrap(),
            vec![(
                "manuals/example.pdf".to_owned(),
                "updated summary".to_owned(),
                1
            )]
        );
    }
}
