//! Directory record presentation and attachment resolution.
use super::super::{invalid, validate_label};
use super::{
    Record,
    config::{Config, MapProvider},
};
use crate::bot::ReplyPart;
use serde_json::{Map, Value};
use std::{
    fs, io,
    path::{Component, Path},
};

impl MapProvider {
    fn link(self, lat: &str, lon: &str) -> String {
        match self {
            Self::Apple => format!("**Apple Maps:**\nhttps://maps.apple.com/?q={lat},{lon}&t=k"),
            Self::Google => format!("**Google Maps:**\nhttps://maps.google.com/?q={lat},{lon}&t=k"),
            Self::Waze => format!("**Waze:**\nhttps://www.waze.com/ul?ll={lat},{lon}&navigate=yes"),
        }
    }
}

fn clean(value: Option<&Value>) -> String {
    let result = match value {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    if matches!(
        result.to_ascii_uppercase().as_str(),
        "N/A" | "NONE" | "NULL"
    ) {
        String::new()
    } else {
        result
    }
}

fn field(record: &Map<String, Value>, name: Option<&str>) -> String {
    clean(name.and_then(|n| record.get(n)))
}

fn phone(value: &str) -> String {
    let mut digits: String = value.chars().filter(char::is_ascii_alphanumeric).collect();
    if digits.len() == 11 && digits.starts_with('1') {
        digits.remove(0);
    }
    if digits.len() == 10 {
        format!("({}) {}-{}", &digits[..3], &digits[3..6], &digits[6..])
    } else {
        value.to_owned()
    }
}

fn attachment(root: &Path, dir: &str, filename: &str) -> io::Result<Option<String>> {
    if Path::new(filename)
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
        || Path::new(filename).components().count() != 1
    {
        return Err(invalid("Invalid directory attachment filename"));
    }
    let base = root.join(dir).canonicalize()?;
    if !base.starts_with(root) || !base.is_dir() {
        return Err(invalid("Invalid directory attachment directory"));
    }
    let mut names = vec![filename.to_owned()];
    if let Some((stem, ext)) = filename.rsplit_once('.')
        && let Some(i) = stem.rfind(['_', '-'])
        && !stem[i + 1..].is_empty()
        && stem[i + 1..].bytes().all(|b| b.is_ascii_digit())
    {
        let separator = if stem.as_bytes()[i] == b'_' { '-' } else { '_' };
        names.push(format!("{}{separator}{}.{ext}", &stem[..i], &stem[i + 1..]));
    }
    for name in names {
        let candidate = base.join(&name);
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
        return super::super::multipart::attachment_path(&base, &name).map(Some);
    }
    // A missing optional photograph does not disable the directory.
    Ok(None)
}

pub(super) fn format_record(
    root: &Path,
    config: &Config,
    row: Map<String, Value>,
) -> io::Result<Record> {
    let id = field(&row, Some(&config.id_field));
    validate_label("directory record id", &id)?;
    let name = field(&row, config.name_field.as_deref());
    let description = field(&row, config.description_field.as_deref());
    let group = field(&row, config.group_field.as_deref());
    let mut lines = vec![format!(
        "**{} {id}**{}",
        config.record_label,
        if description.is_empty() {
            if name.is_empty() {
                String::new()
            } else {
                format!(" — {name}")
            }
        } else {
            format!(" — {description}")
        }
    )];
    lines.push(String::new());
    if !group.is_empty() {
        lines.push(format!(
            "• **{}:** {group}",
            config.group_label.as_deref().unwrap_or("Group")
        ));
    }
    for f in &config.display_fields {
        let value = std::iter::once(&f.field)
            .chain(&f.aliases)
            .map(|n| field(&row, Some(n)))
            .find(|s| !s.is_empty());
        if let Some(value) = value {
            let value = if f.phone { phone(&value) } else { value };
            lines.push(if f.label.is_empty() {
                format!("• {value}")
            } else {
                format!("• **{}:** {value}", f.label)
            });
        }
    }
    let coords = field(&row, config.coordinates_field.as_deref());
    if let Some((lat, lon)) = coords.split_once(',') {
        let (lat, lon) = (lat.trim(), lon.trim());
        if lat
            .parse::<f64>()
            .is_ok_and(|v| (-90.0..=90.0).contains(&v))
            && lon
                .parse::<f64>()
                .is_ok_and(|v| (-180.0..=180.0).contains(&v))
        {
            for provider in &config.map_providers {
                lines.push(format!("\n{}", provider.link(lat, lon)));
            }
        }
    }
    let mut attachments = Vec::new();
    for f in &config.attachment_fields {
        let filename = field(&row, Some(f));
        if !filename.is_empty()
            && let Some(path) = attachment(
                root,
                config.attachments_dir.as_deref().unwrap_or_default(),
                &filename,
            )?
            && !attachments.contains(&path)
        {
            attachments.push(path);
        }
    }
    Ok(Record {
        id,
        name,
        description,
        group,
        reply: ReplyPart {
            text: lines.join("\n").trim_end().to_owned(),
            attachments,
        },
    })
}
