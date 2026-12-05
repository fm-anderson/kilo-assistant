//! Profile-owned message parts and attachments, validated at startup.
use super::{CommandConfig, Kind, confined_path, invalid};
use crate::bot::ReplyPart;
use serde::Deserialize;
use std::{fs, io, path::Path};

const MAX_PARTS: usize = 10;
const MAX_ATTACHMENTS: usize = 4;
const MAX_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PartConfig {
    #[serde(default)]
    response_file: Option<String>,
    #[serde(default)]
    attachments: Vec<String>,
}

pub(super) fn load_parts(
    root: &Path,
    command: &CommandConfig,
    active: bool,
) -> io::Result<Vec<ReplyPart>> {
    if command.parts.is_empty() {
        return Ok(Vec::new());
    }
    if command.kind != Kind::QuickReference || command.response_file.is_some() {
        return Err(invalid(
            "Parts are only for quick references without response_file",
        ));
    }
    if command.parts.len() > MAX_PARTS {
        return Err(invalid("Too many reply parts"));
    }
    if !active {
        return Ok(Vec::new());
    }
    command
        .parts
        .iter()
        .map(|part| {
            let text = match &part.response_file {
                Some(file) => {
                    let text = fs::read_to_string(confined_path(root, file)?)?;
                    if text.trim().is_empty() {
                        return Err(invalid("Reply part text cannot be empty"));
                    }
                    text.trim().to_owned()
                }
                None => String::new(),
            };
            if part.attachments.len() > MAX_ATTACHMENTS {
                return Err(invalid("Too many attachments in reply part"));
            }
            if text.is_empty() && part.attachments.is_empty() {
                return Err(invalid("Reply part requires text or attachments"));
            }
            let attachments = part
                .attachments
                .iter()
                .map(|file| attachment_path(root, file))
                .collect::<io::Result<Vec<_>>>()?;
            Ok(ReplyPart { text, attachments })
        })
        .collect()
}

/// Shared profile attachment validation; also used by directory records.
pub(super) fn attachment_path(root: &Path, file: &str) -> io::Result<String> {
    let path = confined_path(root, file)?;
    let metadata = fs::metadata(&path)?;
    if metadata.len() == 0 || metadata.len() > MAX_ATTACHMENT_BYTES {
        return Err(invalid("Attachment must be nonempty and at most 10 MiB"));
    }
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("Attachment path must be UTF-8"))
}
