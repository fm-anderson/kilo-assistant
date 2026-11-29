//! Built-in commands shared by all shop profiles.
use super::Profile;
use crate::{knowledge::SqliteIndex, smart_rag};

pub(crate) struct Runtime<'a> {
    pub index: &'a SqliteIndex,
    pub rag: smart_rag::Config,
}

#[derive(Clone, Copy)]
pub(super) enum CoreCommand {
    Help,
    Ping,
    Status,
    Manuals,
    Whoami,
    Version,
    About,
}

impl CoreCommand {
    pub(crate) const ALL: [Self; 7] = [
        Self::Help,
        Self::Ping,
        Self::Status,
        Self::Manuals,
        Self::Whoami,
        Self::Version,
        Self::About,
    ];

    pub(super) fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::Help => &["help", "menu", "commands", "start"],
            Self::Ping => &["ping"],
            Self::Status => &["status", "info"],
            Self::Manuals => &["manuals", "manual", "docs", "documents"],
            Self::Whoami => &["whoami", "myid", "id"],
            Self::Version => &["version"],
            Self::About => &["about"],
        }
    }

    pub(super) fn find(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|command| command.aliases().contains(&key))
    }

    pub(super) fn help_lines(group: bool) -> impl Iterator<Item = String> {
        Self::ALL
            .into_iter()
            .filter(move |command| !group || !matches!(command, Self::Whoami))
            .map(|command| {
                match command {
                    Self::Help => "• /help — Command list",
                    Self::Ping => "• ping — Connection check",
                    Self::Status => "• /status — System status",
                    Self::Manuals => "• /manuals — Indexed publications",
                    Self::Whoami => "• /whoami — Your Signal ID",
                    Self::Version => "• /version — Application version",
                    Self::About => "• /about — About this assistant",
                }
                .to_string()
            })
    }

    pub(super) fn reply(
        self,
        profile: &Profile,
        group: bool,
        sender: Option<&crate::bot::IncomingMessage>,
        runtime: Option<&Runtime<'_>>,
    ) -> String {
        match self {
            Self::Help => profile.help(group),
            Self::Ping => "pong".to_string(),
            Self::Version => format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
            Self::About => format!(
                "{} — {}\n\nI answer questions using authorized indexed documents and provide source citations for my answers.\n\nType /help for available commands.",
                profile.name, profile.specialty
            ),
            Self::Whoami if group => "Please message me directly to use this command.".to_string(),
            Self::Whoami => {
                let id = sender
                    .and_then(|message| message.sender_uuid.as_deref())
                    .unwrap_or("Not available");
                let phone = sender
                    .and_then(|message| message.sender_phone.as_deref())
                    .unwrap_or("Not available");
                format!("Your Signal Identity\n\n• ID: {id}\n• Phone: {phone}")
            }
            Self::Status => status(profile, runtime),
            Self::Manuals => manuals(runtime),
        }
    }
}

fn status(profile: &Profile, runtime: Option<&Runtime<'_>>) -> String {
    let mut text = format!(
        "{} — System Status\n• Specialty: {}\n• Version: {}",
        profile.name,
        profile.specialty,
        env!("CARGO_PKG_VERSION")
    );
    if let Some(runtime) = runtime {
        let documents = match runtime.index.indexed_documents() {
            Ok(documents) => documents.len().to_string(),
            Err(error) => {
                eprintln!("Could not read indexed document count: {error}");
                "Unavailable".to_string()
            }
        };
        let label = |enabled| if enabled { "Enabled" } else { "Disabled" };
        text.push_str(&format!("\n• Indexed documents: {documents}\n\n• Smart RAG: {}\n• Navigation: {}\n• Completeness: {}", label(runtime.rag.enabled), label(runtime.rag.enabled && runtime.rag.navigation), label(runtime.rag.enabled && runtime.rag.completeness)));
    } else {
        text.push_str("\n• Live runtime: Unavailable in this mode");
    }
    text
}

fn manuals(runtime: Option<&Runtime<'_>>) -> String {
    let Some(runtime) = runtime else {
        return "Indexed publications are unavailable in this mode.".to_string();
    };
    match runtime.index.indexed_documents() {
        Ok(documents) => format_manuals(&documents),
        Err(error) => {
            eprintln!("Could not read indexed publications: {error}");
            "Could not read the indexed publications. Please try again later.".to_string()
        }
    }
}

pub fn format_manuals(documents: &[String]) -> String {
    if documents.is_empty() {
        return "No publications are currently indexed.".to_string();
    }
    let mut titles: Vec<_> = documents
        .iter()
        .map(|path| crate::llm::publication_title(path))
        .collect();
    titles.sort_by_key(|title| title.to_lowercase());
    let mut lines = vec![format!("Indexed publications ({}):", titles.len())];
    lines.extend(titles.into_iter().map(|title| format!("• {title}")));
    lines.join("\n")
}
