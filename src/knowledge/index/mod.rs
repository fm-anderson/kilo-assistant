mod context;
mod documents;

pub(super) use documents::write_database;

use super::retrieval::fts_query;
use super::{ConceptRules, Terminology, load_pdf_directory};

use rusqlite::{Connection, OpenFlags};
use std::collections::HashSet;
use std::error::Error;
use std::io;
use std::path::Path;

const SCHEMA_VERSION: i64 = 2;
const LEGACY_SCHEMA_VERSION: i64 = 1;
#[derive(Debug, Clone)]
pub struct ContextCandidate {
    pub page_id: i64,
    pub document: String,
    pub page_number: usize,
}

pub struct SqliteIndex {
    connection: Connection,
    terminology: Terminology,
    concepts: ConceptRules,
}

pub struct IndexedPage {
    pub source: String,
    pub page_number: usize,
    pub rank: f64,
    pub text: String,
}

pub struct SearchResult {
    pub expanded_question: String,
    pub pages: Vec<IndexedPage>,
    pub context: String,
}

impl SqliteIndex {
    pub(crate) fn navigation_connection(&self) -> &Connection {
        &self.connection
    }

    pub(crate) fn indexed_documents(&self) -> rusqlite::Result<Vec<String>> {
        let mut statement = self
            .connection
            .prepare("SELECT path FROM documents ORDER BY path")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect()
    }

    // The same terminology and concept expansion must apply to both FTS5 indexes.
    fn expand_question(&self, question: &str) -> String {
        let mut expanded = self.terminology.expand(question);
        for expansion in self.concepts.expansions_for(question) {
            expanded.push(' ');
            expanded.push_str(&expansion);
        }
        expanded
    }

    pub fn build(directory: &Path, database_path: &Path) -> Result<(usize, usize), Box<dyn Error>> {
        let documents = load_pdf_directory(directory)?;
        let terminology = Terminology::load_optional(directory)?;
        let concepts = ConceptRules::load_optional(directory)?;

        let mut connection = Connection::open(database_path)?;
        let chunks = write_database(&mut connection, &documents, &terminology, &concepts)?;

        Ok((documents.len(), chunks))
    }

    pub fn open(path: &Path) -> Result<Self, Box<dyn Error>> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;

        if version != LEGACY_SCHEMA_VERSION && version != SCHEMA_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unsupported index version. Rebuild the index.",
            )
            .into());
        }

        let terminology_json: String = connection.query_row(
            "SELECT value FROM settings WHERE key = 'terminology'",
            [],
            |row| row.get(0),
        )?;
        let terminology = serde_json::from_str(&terminology_json)?;

        let concepts_json: String = connection.query_row(
            "SELECT value FROM settings WHERE key = 'concept_rules'",
            [],
            |row| row.get(0),
        )?;
        let concepts: ConceptRules = serde_json::from_str(&concepts_json)?;

        Ok(Self {
            connection,
            terminology,
            concepts,
        })
    }

    pub fn search_context(
        &self,
        question: &str,
        limit: usize,
        max_chars: usize,
    ) -> rusqlite::Result<SearchResult> {
        let expanded_question = self.expand_question(question);

        let mut result = SearchResult {
            expanded_question: expanded_question.clone(),
            pages: Vec::new(),
            context: String::new(),
        };
        if limit == 0 || max_chars == 0 {
            return Ok(result);
        }
        let Some(query) = fts_query(&expanded_question) else {
            return Ok(result);
        };
        let version: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version == LEGACY_SCHEMA_VERSION {
            return Ok(result);
        }

        let mut statement = self.connection.prepare(
            "SELECT chunks.page_id, context_fts.rank
             FROM context_fts
             JOIN chunks ON chunks.id = context_fts.rowid
             WHERE context_fts MATCH ?1
             ORDER BY context_fts.rank, chunks.page_id",
        )?;
        let mut rows = statement.query([query])?;
        let mut seen_pages = HashSet::new();
        let mut used_chars = 0usize;

        while let Some(row) = rows.next()? {
            let page_id: i64 = row.get(0)?;
            let rank: f64 = row.get(1)?;
            if !seen_pages.insert(page_id) {
                continue;
            }
            let mut page = self.read_page_id(page_id)?;
            page.rank = rank;
            let entry = format!(
                "[Document: {} | PDF page {}]\n{}\n\n",
                page.source, page.page_number, page.text
            );
            let size = entry.chars().count();
            if size > max_chars.saturating_sub(used_chars) {
                continue;
            }
            used_chars += size;
            result.context.push_str(&entry);
            result.pages.push(page);
            if result.pages.len() >= limit {
                break;
            }
        }
        Ok(result)
    }

    pub fn search_context_candidates(
        &self,
        question: &str,
        limit: usize,
    ) -> rusqlite::Result<Vec<ContextCandidate>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let expanded = self.expand_question(question);
        let Some(query) = fts_query(&expanded) else {
            return Ok(Vec::new());
        };
        let version: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version == LEGACY_SCHEMA_VERSION {
            return Ok(Vec::new());
        }
        let mut statement = self.connection.prepare(
            "SELECT p.id, d.path, p.page_number
             FROM context_fts
             JOIN chunks c ON c.id = context_fts.rowid
             JOIN pages p ON p.id = c.page_id
             JOIN documents d ON d.id = p.document_id
             WHERE context_fts MATCH ?1
             ORDER BY context_fts.rank, p.id",
        )?;
        let mut rows = statement.query([query])?;
        let mut seen = HashSet::new();
        let mut hits = Vec::new();
        while let Some(row) = rows.next()? {
            let page_id: i64 = row.get(0)?;
            if !seen.insert(page_id) {
                continue;
            }
            hits.push(ContextCandidate {
                page_id,
                document: row.get(1)?,
                page_number: row.get::<_, i64>(2)? as usize,
            });
            if hits.len() == limit {
                break;
            }
        }
        Ok(hits)
    }

    pub fn read_page_id(&self, page_id: i64) -> rusqlite::Result<IndexedPage> {
        self.connection.query_row(
            "SELECT documents.path, pages.page_number, pages.text
             FROM pages JOIN documents ON documents.id = pages.document_id
             WHERE pages.id = ?1",
            [page_id],
            |row| {
                Ok(IndexedPage {
                    source: row.get(0)?,
                    page_number: row.get::<_, i64>(1)? as usize,
                    rank: 0.0,
                    text: row.get(2)?,
                })
            },
        )
    }

    // Search indexed chunks, return complete pages.
    pub fn search(
        &self,
        question: &str,
        limit: usize,
        max_chars: usize,
    ) -> rusqlite::Result<SearchResult> {
        let expanded_question = self.expand_question(question);

        let mut result = SearchResult {
            expanded_question: expanded_question.clone(),
            pages: Vec::new(),
            context: String::new(),
        };

        if limit == 0 || max_chars == 0 {
            return Ok(result);
        }

        let Some(query) = fts_query(&expanded_question) else {
            return Ok(result);
        };

        let mut statement = self.connection.prepare(
            "SELECT chunks.page_id, chunks_fts.rank
             FROM chunks_fts
             JOIN chunks ON chunks.id = chunks_fts.rowid
             WHERE chunks_fts MATCH ?1
             ORDER BY chunks_fts.rank",
        )?;

        let mut rows = statement.query([query])?;
        let mut seen_pages = HashSet::new();
        let mut used_chars = 0;

        while let Some(row) = rows.next()? {
            let page_id: i64 = row.get(0)?;
            let rank: f64 = row.get(1)?;

            if !seen_pages.insert(page_id) {
                continue;
            }

            let mut page = self.read_page_id(page_id)?;

            page.rank = rank;

            let entry = format!(
                "[Document: {} | PDF page {}]\n{}\n\n",
                page.source, page.page_number, page.text
            );

            let entry_chars = entry.chars().count();

            if entry_chars > max_chars.saturating_sub(used_chars) {
                continue;
            }

            result.context.push_str(&entry);
            used_chars += entry_chars;
            result.pages.push(page);

            if result.pages.len() == limit {
                break;
            }
        }

        Ok(result)
    }
}
