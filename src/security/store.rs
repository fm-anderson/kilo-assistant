//! Persistent authorization grants and state database validation.
use super::invalid;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs::OpenOptions,
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) const PAGE_SIZE: u64 = 25;
pub(super) const STATE_APPLICATION_ID: i64 = 0x534b4231;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Grant {
    Created,
    Updated,
    Conflict,
}

type GrantRow = (Option<String>, Option<String>, String);

pub(super) struct Store {
    db: Connection,
}

impl Store {
    pub(super) fn open(path: &Path, index: &Path) -> io::Result<Self> {
        // Open/create privately without truncating existing data. Reject the active index even via hard links.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        let state = file.metadata()?;
        let knowledge = std::fs::metadata(index)?;
        if state.dev() == knowledge.dev() && state.ino() == knowledge.ino() {
            return Err(invalid(
                "BOT_STATE_DB must be separate from the knowledge index",
            ));
        }
        if state.mode() & 0o077 != 0 {
            return Err(invalid(
                "BOT_STATE_DB permissions must exclude group and other users (chmod 600)",
            ));
        }
        drop(file);
        let db = Connection::open(path).map_err(io::Error::other)?;
        Self::new(db)
    }

    pub(super) fn new(mut db: Connection) -> io::Result<Self> {
        let application_id: i64 = db
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .map_err(io::Error::other)?;
        let version: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(io::Error::other)?;
        const SCHEMA: &str = "CREATE TABLE authorized_users (
            uuid TEXT UNIQUE, phone TEXT UNIQUE, label TEXT NOT NULL DEFAULT '',
            CHECK(uuid IS NOT NULL OR phone IS NOT NULL))";
        if application_id == 0 && version == 0 {
            let objects: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'",
                    [],
                    |row| row.get(0),
                )
                .map_err(io::Error::other)?;
            if objects != 0 {
                return Err(invalid(
                    "BOT_STATE_DB is not an empty or recognized bot state database",
                ));
            }
            let tx = db.transaction().map_err(io::Error::other)?;
            tx.execute_batch(SCHEMA).map_err(io::Error::other)?;
            tx.pragma_update(None, "application_id", STATE_APPLICATION_ID)
                .map_err(io::Error::other)?;
            tx.pragma_update(None, "user_version", 2)
                .map_err(io::Error::other)?;
            tx.commit().map_err(io::Error::other)?;
        } else if application_id == STATE_APPLICATION_ID && version == 1 {
            let tx = db.transaction().map_err(io::Error::other)?;
            tx.execute_batch("ALTER TABLE authorized_users RENAME TO legacy_authorized_users")
                .map_err(io::Error::other)?;
            tx.execute_batch(SCHEMA).map_err(io::Error::other)?;
            tx.execute_batch("INSERT INTO authorized_users(uuid, phone, label)
                SELECT CASE WHEN identity NOT LIKE '+%' THEN identity END,
                       CASE WHEN identity LIKE '+%' THEN identity END, label FROM legacy_authorized_users;
                DROP TABLE legacy_authorized_users;").map_err(io::Error::other)?;
            tx.pragma_update(None, "user_version", 2)
                .map_err(io::Error::other)?;
            tx.commit().map_err(io::Error::other)?;
        } else if application_id != STATE_APPLICATION_ID || version != 2 {
            return Err(invalid("Unrecognized or unsupported bot state database"));
        }
        drop(
            db.prepare("SELECT uuid, phone, label FROM authorized_users LIMIT 0")
                .map_err(io::Error::other)?,
        );
        Ok(Self { db })
    }

    pub(super) fn contains(&self, uuid: &str) -> rusqlite::Result<bool> {
        self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM authorized_users WHERE uuid = ?1)",
            [uuid],
            |row| row.get(0),
        )
    }

    pub(super) fn revoke(&self, id: &str) -> rusqlite::Result<usize> {
        self.db.execute(
            "DELETE FROM authorized_users WHERE uuid = ?1 OR phone = ?1",
            [id],
        )
    }

    pub(super) fn grant(
        &mut self,
        uuid: &str,
        phone: Option<&str>,
        label: &str,
    ) -> rusqlite::Result<Grant> {
        let tx = self.db.transaction()?;
        let existing: Option<(Option<String>, String)> = tx
            .query_row(
                "SELECT phone, label FROM authorized_users WHERE uuid = ?1",
                [uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let mut pending_label = None;
        if let Some(phone) = phone {
            let by_phone: Option<(Option<String>, String)> = tx
                .query_row(
                    "SELECT uuid, label FROM authorized_users WHERE phone = ?1",
                    [phone],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if existing
                .as_ref()
                .and_then(|(old, _)| old.as_deref())
                .is_some_and(|old| old != phone)
                || by_phone
                    .as_ref()
                    .and_then(|(old, _)| old.as_deref())
                    .is_some_and(|old| old != uuid)
            {
                return Ok(Grant::Conflict);
            }
            if let Some((None, old_label)) = by_phone {
                pending_label = Some(old_label);
                tx.execute(
                    "DELETE FROM authorized_users WHERE phone = ?1 AND uuid IS NULL",
                    [phone],
                )?;
            }
        }
        let final_label = if label.is_empty() {
            existing
                .as_ref()
                .map(|(_, old)| old.as_str())
                .filter(|old| !old.is_empty())
                .or(pending_label.as_deref())
                .unwrap_or("")
        } else {
            label
        };
        tx.execute("INSERT INTO authorized_users(uuid, phone, label) VALUES (?1, ?2, ?3)
            ON CONFLICT(uuid) DO UPDATE SET phone=COALESCE(excluded.phone, authorized_users.phone), label=excluded.label", params![uuid, phone, final_label])?;
        tx.commit()?;
        Ok(if existing.is_some() {
            Grant::Updated
        } else {
            Grant::Created
        })
    }

    pub(super) fn page(&self, page: u64) -> rusqlite::Result<Vec<GrantRow>> {
        let mut stmt = self.db.prepare("SELECT uuid, phone, label FROM authorized_users ORDER BY COALESCE(phone, uuid) LIMIT ?1 OFFSET ?2")?;
        let rows = stmt
            .query_map(
                params![
                    i64::try_from(PAGE_SIZE + 1).unwrap_or(i64::MAX),
                    i64::try_from((page - 1).saturating_mul(PAGE_SIZE)).unwrap_or(i64::MAX)
                ],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
