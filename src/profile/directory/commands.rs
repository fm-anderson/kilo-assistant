//! Directory command recognition and help.
use super::super::{CoreCommand, Profile, invalid, normalize, validate_label};
use super::{Directory, config::Config};
use std::{collections::HashSet, io};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Operation {
    Lookup,
    Group,
    Groups,
    Grouped,
    Reverse,
    List,
}

pub(super) struct Pattern {
    operation: Operation,
    prefix: String,
    suffix: String,
    argument: bool,
    numeric: bool,
}

pub(crate) struct DirectoryRequest {
    pub(super) operation: Operation,
    pub(super) argument: String,
}

pub(super) fn key(s: &str) -> String {
    s.trim()
        .trim_start_matches('/')
        .trim_end_matches(['?', '!', '.'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Pattern {
    fn new(operation: Operation, raw: &str, numeric: bool) -> io::Result<Self> {
        validate_label("directory command pattern", raw)?;
        let normalized = key(raw);
        let argument = matches!(
            operation,
            Operation::Lookup | Operation::Group | Operation::Reverse
        );
        let (prefix, suffix) = if argument {
            let (p, s) = normalized
                .split_once("{value}")
                .ok_or_else(|| invalid("Directory lookup patterns require {value}"))?;
            (p.to_owned(), s.to_owned())
        } else {
            (normalized, String::new())
        };
        if prefix.is_empty() || prefix.contains(['{', '}']) || suffix.contains(['{', '}']) {
            return Err(invalid("Invalid directory command pattern"));
        }
        Ok(Self {
            operation,
            prefix,
            suffix,
            argument,
            numeric,
        })
    }

    fn matches(&self, text: &str) -> Option<String> {
        if !self.argument {
            return (text == self.prefix).then(String::new);
        }
        let value = text
            .strip_prefix(self.prefix.as_str())?
            .strip_suffix(self.suffix.as_str())?
            .trim()
            .trim_start_matches('#')
            .trim();
        if value.is_empty() || (self.numeric && !value.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        Some(value.to_owned())
    }
}

pub(super) fn build_patterns(config: &Config, profile: &Profile) -> io::Result<Vec<Pattern>> {
    let mut patterns = Vec::new();
    let mut seen = HashSet::new();
    for (op, items, numeric) in [
        (
            Operation::Lookup,
            &config.commands.lookup,
            config.numeric_ids,
        ),
        (
            Operation::Group,
            &config.commands.group,
            config.numeric_groups,
        ),
        (Operation::Groups, &config.commands.groups, false),
        (Operation::Grouped, &config.commands.grouped, false),
        (
            Operation::Reverse,
            &config.commands.reverse,
            config.numeric_ids,
        ),
        (Operation::List, &config.commands.list, false),
    ] {
        for raw in items {
            let pattern = Pattern::new(op, raw, numeric)?;
            let prefix = normalize(&pattern.prefix);
            if prefix.is_empty()
                || CoreCommand::find(&prefix).is_some()
                || prefix == "cancel"
                || prefix == "auth"
                || prefix.starts_with("auth ")
                || profile.aliases.contains_key(&prefix)
                || !seen.insert((
                    pattern.prefix.clone(),
                    pattern.suffix.clone(),
                    pattern.argument,
                ))
            {
                return Err(invalid("Conflicting or reserved directory command"));
            }
            if profile
                .aliases
                .keys()
                .any(|alias| pattern.matches(alias).is_some())
                || CoreCommand::ALL.iter().any(|c| {
                    c.aliases()
                        .iter()
                        .any(|alias| pattern.matches(alias).is_some())
                })
            {
                return Err(invalid(
                    "Directory pattern conflicts with an existing command",
                ));
            }
            patterns.push(pattern);
        }
    }
    // Preserve configured canonical command order for help.
    Ok(patterns)
}

impl Directory {
    pub(crate) fn request(&self, text: &str) -> Option<DirectoryRequest> {
        let text = key(text);
        self.patterns
            .iter()
            .filter_map(|p| p.matches(&text).map(|argument| (p, argument)))
            .max_by_key(|(p, _)| (p.prefix.len() + p.suffix.len(), !p.argument))
            .map(|(p, argument)| DirectoryRequest {
                operation: p.operation,
                argument,
            })
            .or_else(|| {
                // The canonical lookup command with a missing or invalid argument is local.
                let prefix = self
                    .patterns
                    .iter()
                    .find(|p| p.operation == Operation::Lookup)?
                    .prefix
                    .trim();
                (text == prefix
                    || text
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with(' ')))
                .then_some(DirectoryRequest {
                    operation: Operation::Lookup,
                    argument: String::new(),
                })
            })
    }

    pub(crate) fn bare_request(&self, text: &str) -> Option<DirectoryRequest> {
        let value = key(text);
        let value = value.trim_start_matches('#').trim();
        (self.config.bare_numeric_lookup
            && !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| DirectoryRequest {
            operation: Operation::Lookup,
            argument: value.to_owned(),
        })
    }

    pub(crate) fn help_lines(&self) -> Vec<String> {
        if !self.config.show_in_help {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        self.patterns
            .iter()
            .filter(|p| seen.insert(p.operation))
            .map(|p| {
                format!(
                    "• **/{}{}{}** — Authorized directory",
                    p.prefix,
                    if p.argument { "<value>" } else { "" },
                    p.suffix
                )
            })
            .collect()
    }
}
