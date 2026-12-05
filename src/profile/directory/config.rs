//! Directory configuration and message templates.
use super::super::{invalid, read_json, validate_label};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Component, Path},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Field {
    pub(super) field: String,
    #[serde(default)]
    pub(super) aliases: Vec<String>,
    #[serde(default)]
    pub(super) label: String,
    #[serde(default)]
    pub(super) phone: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub(super) data_file: String,
    #[serde(default = "super::super::enabled_by_default")]
    pub(super) show_in_help: bool,
    pub(super) id_field: String,
    #[serde(default)]
    pub(super) numeric_ids: bool,
    #[serde(default)]
    pub(super) bare_numeric_lookup: bool,
    pub(super) record_label: String,
    #[serde(default)]
    pub(super) name_field: Option<String>,
    #[serde(default)]
    pub(super) description_field: Option<String>,
    #[serde(default)]
    pub(super) group_field: Option<String>,
    #[serde(default)]
    pub(super) group_label: Option<String>,
    #[serde(default)]
    pub(super) numeric_groups: bool,
    #[serde(default)]
    pub(super) coordinates_field: Option<String>,
    #[serde(default)]
    pub(super) map_providers: Vec<MapProvider>,
    #[serde(default)]
    messages: HashMap<String, String>,
    #[serde(default)]
    pub(super) display_fields: Vec<Field>,
    #[serde(default)]
    pub(super) attachments_dir: Option<String>,
    #[serde(default)]
    pub(super) attachment_fields: Vec<String>,
    pub(super) commands: Commands,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub(super) enum MapProvider {
    Apple,
    Google,
    Waze,
}

// Each message supports the common labels plus only the documented local values.
const MESSAGES: &[(&str, &str, &[&str])] = &[
    (
        "missing_identifier",
        "Please provide a valid directory record identifier.",
        &["query"],
    ),
    (
        "record_not_found",
        "No {record_label_lower} found.",
        &["query"],
    ),
    (
        "too_many_matches",
        "Too many matching records. Contact the directory administrator.",
        &["query", "count"],
    ),
    (
        "multiple_matches",
        "**Multiple entries found for {record_label} {id}.**\n\nWhich one do you need?",
        &["id", "query", "count"],
    ),
    (
        "selection_instructions",
        "Reply with a number or option name, or **/cancel**.",
        &[],
    ),
    (
        "invalid_selection",
        "Invalid option. Reply with a listed number or option name, or **/cancel**.",
        &[],
    ),
    (
        "reverse_not_found",
        "No matching directory record found.",
        &["query"],
    ),
    (
        "reverse_heading",
        "**{record_label} {id} — {group_label} assignments**\n",
        &["id", "query"],
    ),
    ("not_assigned", "Not assigned", &[]),
    ("groups_heading", "**{group_label} Directory**\n", &[]),
    ("group_heading", "**{group_label} {group}**", &["group"]),
    (
        "group_count",
        "• **{group_label} {group}** — {count} records",
        &["group", "count", "entries"],
    ),
    (
        "group_entry_count",
        "• **{group_label} {group}** — {count} records, {entries} entries",
        &["group", "count", "entries"],
    ),
    (
        "groups_not_found",
        "No matching groups configured.",
        &["query"],
    ),
    ("list_heading", "**{record_label} Directory**\n", &[]),
    ("empty_directory", "No directory records configured.", &[]),
];

// Inserted values are not interpreted as templates.
fn render_message(template: &str, value: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut output = String::new();
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        output.push_str(&rest[..i]);
        if rest.as_bytes()[i] != b'{' {
            return None;
        }
        rest = &rest[i + 1..];
        let end = rest.find('}')?;
        output.push_str(&value(&rest[..end])?);
        rest = &rest[end + 1..];
    }
    output.push_str(rest);
    Some(output)
}

impl Config {
    fn validate_messages(&self) -> io::Result<()> {
        for (key, template) in &self.messages {
            let (_, _, allowed) = MESSAGES
                .iter()
                .find(|(name, _, _)| *name == key.as_str())
                .ok_or_else(|| invalid("Unknown directory message key"))?;
            if template.trim().is_empty()
                || template.len() > 4096
                || template.chars().any(|c| c.is_control() && c != '\n')
                || render_message(template, |name| {
                    (matches!(name, "record_label" | "record_label_lower" | "group_label")
                        || allowed.contains(&name))
                    .then(String::new)
                })
                .is_none()
            {
                return Err(invalid("Invalid directory message template"));
            }
        }
        Ok(())
    }

    pub(super) fn message(&self, key: &str, values: &[(&str, &str)]) -> String {
        let template = self
            .messages
            .get(key)
            .map(String::as_str)
            .unwrap_or_else(|| {
                MESSAGES
                    .iter()
                    .find(|(name, _, _)| *name == key)
                    .expect("known directory message")
                    .1
            });
        render_message(template, |name| match name {
            "record_label" => Some(self.record_label.clone()),
            "record_label_lower" => Some(self.record_label.to_lowercase()),
            "group_label" => Some(self.group_label.as_deref().unwrap_or("Group").to_owned()),
            _ => values
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned()),
        })
        .expect("validated directory message and values")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Commands {
    pub(super) lookup: Vec<String>,
    #[serde(default)]
    pub(super) group: Vec<String>,
    #[serde(default)]
    pub(super) groups: Vec<String>,
    #[serde(default)]
    pub(super) grouped: Vec<String>,
    #[serde(default)]
    pub(super) reverse: Vec<String>,
    #[serde(default)]
    pub(super) list: Vec<String>,
}

impl Config {
    pub(super) fn load(root: &Path) -> io::Result<Self> {
        let config: Config = read_json(root, "directory.json")?;
        validate_label("directory record label", &config.record_label)?;
        config.validate_messages()?;
        if (!config.map_providers.is_empty() && config.coordinates_field.is_none())
            || config
                .map_providers
                .iter()
                .copied()
                .collect::<HashSet<_>>()
                .len()
                != config.map_providers.len()
        {
            return Err(invalid(
                "Map providers require a coordinates field and must not repeat",
            ));
        }
        validate_label("directory id field", &config.id_field)?;
        for field in &config.display_fields {
            validate_label("directory display field", &field.field)?;
            if !field.label.is_empty() {
                validate_label("directory display label", &field.label)?;
            }
            for alias in &field.aliases {
                validate_label("directory display alias", alias)?;
            }
        }
        for field in [
            config.name_field.as_deref(),
            config.description_field.as_deref(),
            config.group_field.as_deref(),
            config.coordinates_field.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            validate_label("directory field mapping", field)?;
        }
        for field in &config.attachment_fields {
            validate_label("directory attachment field", field)?;
        }
        if config.bare_numeric_lookup && !config.numeric_ids {
            return Err(invalid("Bare directory lookup requires numeric IDs"));
        }
        if config.commands.lookup.is_empty() || config.attachment_fields.len() > 4 {
            return Err(invalid(
                "Directory requires lookup commands and at most four attachment fields",
            ));
        }
        if config.group_field.is_some() != config.group_label.is_some() {
            return Err(invalid(
                "Directory grouping requires both group field and label",
            ));
        }
        if let Some(label) = &config.group_label {
            validate_label("directory group label", label)?;
        }
        if config.group_field.is_none()
            && (!config.commands.group.is_empty()
                || !config.commands.groups.is_empty()
                || !config.commands.grouped.is_empty()
                || !config.commands.reverse.is_empty())
        {
            return Err(invalid("Directory group commands require grouping"));
        }
        if !config.attachment_fields.is_empty() && config.attachments_dir.is_none() {
            return Err(invalid("Directory attachments require attachments_dir"));
        }
        if let Some(dir) = &config.attachments_dir {
            if dir.is_empty()
                || Path::new(dir)
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(invalid("Invalid directory attachment directory"));
            }
            let path = root.join(dir).canonicalize()?;
            if !path.starts_with(root) || !path.is_dir() {
                return Err(invalid("Invalid directory attachment directory"));
            }
        }
        Ok(config)
    }
}
