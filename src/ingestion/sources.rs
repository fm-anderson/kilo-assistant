//! Inventory and verify approved PDF sources; no database mutation.
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Manifest {
    /// Filename => SHA-256; filenames uniquely identify PDFs in one directory.
    pub(super) pdfs: BTreeMap<String, String>,
    /// An edit to shared terminology affects every document; require rebuild.
    pub(super) configuration: BTreeMap<String, String>,
}

pub(super) fn digest(path: &Path) -> io::Result<String> {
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

pub(super) fn snapshot(dir: &Path) -> Result<Manifest, Box<dyn Error>> {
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

// Newly added PDFs must not invalidate a verified older database.
pub(super) fn verified_legacy_baseline(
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

/// Identify new/modified PDFs and removed PDFs without mutating manifest.
pub(super) fn classify_changes(
    target: &Manifest,
    baseline: &Manifest,
) -> (Vec<String>, Vec<String>) {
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
    (added, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_new_modified_and_removed_pdfs() {
        let baseline = Manifest {
            pdfs: [
                ("unchanged.pdf".to_owned(), "a".to_owned()),
                ("updated.pdf".to_owned(), "before".to_owned()),
                ("removed.pdf".to_owned(), "c".to_owned()),
            ]
            .into(),
            configuration: BTreeMap::new(),
        };
        let target = Manifest {
            pdfs: [
                ("unchanged.pdf".to_owned(), "a".to_owned()),
                ("updated.pdf".to_owned(), "after".to_owned()),
                ("new.pdf".to_owned(), "d".to_owned()),
            ]
            .into(),
            configuration: BTreeMap::new(),
        };
        let (added, removed) = classify_changes(&target, &baseline);
        assert_eq!(added, ["new.pdf", "updated.pdf"]);
        assert_eq!(removed, ["removed.pdf"]);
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
