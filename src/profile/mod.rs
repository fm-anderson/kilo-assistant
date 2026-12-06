//! Shop-specific identity and deterministic replies, loaded at startup.
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path};

#[cfg(test)]
mod tests;

mod core;
mod directory;
pub(crate) use directory::DirectoryAction;
mod menu;
mod multipart;
use self::core::CoreCommand;
pub(crate) use self::core::Runtime;
use menu::Access;
pub(crate) use menu::LocalAction;
const EMPTY_REPLY: &str = "Please send a question or use /help.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u32,
    name: String,
    specialty: String,
    #[serde(default)]
    about_file: Option<String>,
    #[serde(default)]
    features: Features,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Features {
    quick_references: bool,
    conversational_responses: bool,
    interactive_menus: bool,
    organizational_directory: bool,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    QuickReference,
    Conversation,
    Menu,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Scope {
    #[default]
    Any,
    Direct,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandConfig {
    command: String,
    description: String,
    #[serde(default)]
    aliases: Vec<String>,
    kind: Kind,
    #[serde(default)]
    scope: Scope,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    #[serde(default)]
    show_in_help: Option<bool>,
    #[serde(default)]
    help_category: Option<String>,
    #[serde(default)]
    response_file: Option<String>,
    #[serde(default)]
    access: Access,
    #[serde(default)]
    options: Vec<menu::OptionConfig>,
    #[serde(default)]
    parts: Vec<multipart::PartConfig>,
}

fn enabled_by_default() -> bool {
    true
}

struct Command {
    config: CommandConfig,
    response: String,
    parts: Vec<crate::bot::ReplyPart>,
    active: bool,
}

pub(crate) struct Profile {
    name: String,
    specialty: String,
    about_response: Option<String>,
    commands: Vec<Command>,
    aliases: HashMap<String, usize>,
    pub(crate) directory: Option<directory::Directory>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "KILO Assistant".to_string(),
            specialty: "general document support".to_string(),
            about_response: None,
            commands: Vec::new(),
            aliases: HashMap::new(),
            directory: None,
        }
    }
}

impl Profile {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn load() -> io::Result<Self> {
        let values = crate::llm::read_dotenv()?;
        match crate::llm::setting(&values, "BOT_PROFILE")? {
            Some(path) => Self::from_directory(Path::new(&path)),
            None => Ok(Self::default()),
        }
    }

    pub(super) fn from_directory(directory: &Path) -> io::Result<Self> {
        let root = directory.canonicalize()?;
        let config: Config = read_json(&root, "profile.json")?;
        if config.version != 1 {
            return Err(invalid("Unsupported profile version; expected 1"));
        }
        validate_label("profile name", &config.name)?;
        validate_label("profile specialty", &config.specialty)?;
        let about_response = if let Some(file) = config.about_file.as_deref() {
            let text = fs::read_to_string(confined_path(&root, file)?)?;
            if text.trim().is_empty() {
                return Err(invalid("About response cannot be empty"));
            }
            Some(text.trim().to_owned())
        } else {
            None
        };
        let definitions: Vec<CommandConfig> = if config.features.quick_references
            || config.features.interactive_menus
            || config.features.conversational_responses
            || root.join("commands.json").try_exists()?
        {
            read_json(&root, "commands.json")?
        } else {
            Vec::new()
        };
        let mut profile = Self {
            name: config.name,
            specialty: config.specialty,
            about_response,
            commands: Vec::new(),
            aliases: HashMap::new(),
            directory: None,
        };
        for definition in definitions {
            validate_label("command description", &definition.description)?;
            if let Some(category) = &definition.help_category {
                validate_label("help category", category)?;
            }
            if definition.command.is_empty()
                || !definition
                    .command
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
            {
                return Err(invalid(
                    "Command names must be lowercase ASCII letters, digits, hyphens or underscores",
                ));
            }
            let feature_enabled = match definition.kind {
                Kind::QuickReference => config.features.quick_references,
                Kind::Conversation => config.features.conversational_responses,
                Kind::Menu => config.features.interactive_menus,
            };
            let active = definition.enabled && feature_enabled;
            let mut keys = std::collections::HashSet::new();
            for alias in std::iter::once(&definition.command).chain(&definition.aliases) {
                let key = normalize(alias);
                if key.is_empty()
                    || CoreCommand::find(&key).is_some()
                    || key == "cancel"
                    || key == "auth"
                    || key.starts_with("auth ")
                {
                    return Err(invalid(&format!(
                        "Invalid or reserved command alias: {alias}"
                    )));
                }
                if keys.insert(key.clone())
                    && profile
                        .aliases
                        .insert(key.clone(), profile.commands.len())
                        .is_some()
                {
                    return Err(invalid(&format!("Conflicting command alias: {key}")));
                }
            }
            let parts = multipart::load_parts(&root, &definition, active)?;
            if definition.kind != Kind::Menu
                && definition.response_file.is_none()
                && definition.parts.is_empty()
            {
                return Err(invalid("Missing response_file or parts"));
            }
            // Disabled commands do not require their content files to exist.
            let response = if definition.kind == Kind::Menu {
                if definition.response_file.is_some() {
                    return Err(invalid("Menus use options instead of response_file"));
                }
                String::new()
            } else if active && definition.parts.is_empty() {
                let file = definition
                    .response_file
                    .as_deref()
                    .ok_or_else(|| invalid("Missing response_file"))?;
                let path = confined_path(&root, file)?;
                let text = fs::read_to_string(path)?;
                if text.trim().is_empty() {
                    return Err(invalid("Command response cannot be empty"));
                }
                text.trim().to_owned()
            } else {
                String::new()
            };
            profile.commands.push(Command {
                config: definition,
                response,
                parts,
                active,
            });
        }
        profile.validate_menus()?;
        if config.features.organizational_directory {
            profile.directory = Some(directory::Directory::load(&root, &profile)?);
        }
        Ok(profile)
    }

    fn about(&self) -> String {
        self.about_response.clone().unwrap_or_else(|| {
            format!(
                "**{}** — {}\n\nI answer questions using authorized indexed documents and provide source citations for my answers.\n\nType **/help** for available commands.",
                self.name, self.specialty
            )
        })
    }

    pub(crate) fn render_instructions(&self, template: &str) -> String {
        template.replace("{{specialty}}", &self.specialty)
    }

    pub(crate) fn log(&self) {
        eprintln!(
            "Profile: {} | Specialty: {} | Enabled replies: {}",
            self.name,
            self.specialty,
            self.commands
                .iter()
                .filter(|command| command.active)
                .count()
        );
        if let Some(directory) = &self.directory {
            eprintln!(
                "Organizational directory: enabled | Records: {}",
                directory.record_count()
            );
        }
    }

    pub(crate) fn is_help(&self, text: &str) -> bool {
        matches!(CoreCommand::find(&normalize(text)), Some(CoreCommand::Help))
    }

    fn help(&self, group: bool) -> String {
        self.help_with_access(group, false)
    }

    pub(crate) fn help_with_access(&self, group: bool, authorized: bool) -> String {
        let mut sections: Vec<(&str, Vec<String>)> = Vec::new();
        for command in &self.commands {
            let config = &command.config;
            if !command.active
                || !config
                    .show_in_help
                    .unwrap_or(config.kind != Kind::Conversation)
                || (group && config.scope != Scope::Any)
                || (!authorized && config.access != Access::Public)
            {
                continue;
            }
            let category = config.help_category.as_deref().unwrap_or("Commands").trim();
            let line = format!("• **/{}** — {}", config.command, config.description);
            if let Some(index) = sections.iter().position(|(name, _)| *name == category) {
                sections[index].1.push(line);
            } else {
                sections.push((category, vec![line]));
            }
        }
        let mut lines = vec![
            format!("**{}** — {}", self.name, self.specialty),
            String::new(),
            "**Ask a Question**".to_string(),
            if group {
                "Ask a document question using the same group activation as this command."
            } else {
                "Ask a document question in plain English."
            }
            .to_string(),
        ];
        for (category, entries) in sections {
            lines.push(format!("\n**{category}**"));
            lines.extend(entries);
        }
        if authorized && let Some(directory) = &self.directory {
            let entries = directory.help_lines();
            if !entries.is_empty() {
                lines.push("\n**Directory**".to_string());
                lines.extend(entries);
            }
        }
        lines.push("\n**General**".to_string());
        lines.extend(CoreCommand::help_lines());
        lines.join("\n")
    }

    /// Return None only when the original message should be handled as a document question.
    pub(crate) fn route(&self, text: &str, group: bool) -> Option<String> {
        self.route_with_runtime(text, group, None, None)
    }

    pub(crate) fn route_with_runtime(
        &self,
        text: &str,
        group: bool,
        sender: Option<&crate::bot::IncomingMessage>,
        runtime: Option<&Runtime<'_>>,
    ) -> Option<String> {
        let key = normalize(text);
        if key.is_empty() {
            return Some(EMPTY_REPLY.to_string());
        }
        if let Some(command) = CoreCommand::find(&key) {
            return Some(command.reply(self, group, sender, runtime));
        }
        if let Some(index) = self.aliases.get(&key) {
            return Some(match self.configured_action(*index, group, false) {
                LocalAction::Reply(text) => text,
                LocalAction::Multipart(_) => {
                    "Multipart replies are available in live Signal mode.".into()
                }
                LocalAction::Menu(_, _) => {
                    "Interactive menus are available in live Signal mode.".into()
                }
            });
        }
        if self
            .directory
            .as_ref()
            .is_some_and(|d| d.request(text).is_some() || d.bare_request(text).is_some())
        {
            return Some(
                "Directory lookup requires authorized access in live Signal messages.".into(),
            );
        }
        if text.trim_start().starts_with('/') {
            return Some("Unknown command. Use /help for available commands.".to_string());
        }
        None
    }
}

// Normalize only for command. RAG receives the original trimmed text.
fn normalize(text: &str) -> String {
    let cleaned: String = text
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|ch| match ch {
            '\'' | '’' => None,
            ch if ch.is_alphanumeric() => Some(ch),
            _ => Some(' '),
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn validate_label(label: &str, value: &str) -> io::Result<()> {
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(invalid(&format!("Invalid {label}")));
    }
    Ok(())
}

fn confined_path(root: &Path, relative: &str) -> io::Result<std::path::PathBuf> {
    let path = Path::new(relative);
    if relative.is_empty()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(invalid(
            "Profile file paths must be relative and cannot traverse directories",
        ));
    }
    let resolved = root.join(path).canonicalize()?;
    if !resolved.starts_with(root) || !resolved.is_file() {
        return Err(invalid(
            "Profile file must be a regular file inside the profile directory",
        ));
    }
    Ok(resolved)
}

fn read_json<T: serde::de::DeserializeOwned>(root: &Path, name: &str) -> io::Result<T> {
    let path = confined_path(root, name)?;
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|error| invalid(&format!("Invalid {name}: {error}")))
}
