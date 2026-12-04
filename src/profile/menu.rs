//! Configured menus and access requirements. Sessions managed by security.
use super::{Kind, Profile, Scope, invalid, normalize, validate_label};
use serde::Deserialize;
use std::{collections::HashSet, io};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Access {
    #[default]
    Public,
    Authorized,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OptionConfig {
    label: String,
    command: String,
}

pub(crate) enum LocalAction {
    Reply(String),
    Multipart(Vec<crate::bot::ReplyPart>),
    Menu(usize, String),
}

impl Profile {
    pub(super) fn validate_menus(&self) -> io::Result<()> {
        for command in &self.commands {
            let config = &command.config;
            if config.kind != Kind::Menu {
                if !config.options.is_empty() {
                    return Err(invalid("Only menus can define options"));
                }
                continue;
            }
            if !command.active {
                continue;
            }
            if !(1..=20).contains(&config.options.len()) {
                return Err(invalid("Menus require 1 to 20 options"));
            }
            let mut labels = HashSet::new();
            for option in &config.options {
                validate_label("menu option label", &option.label)?;
                let label = normalize(&option.label);
                if label.is_empty()
                    || label == "cancel"
                    || label == "auth"
                    || label.starts_with("auth ")
                    || option.label.trim_start().starts_with('/')
                    || label.bytes().all(|b| b.is_ascii_digit())
                    || !labels.insert(label.clone())
                {
                    return Err(invalid("Invalid or duplicate menu option label"));
                }
                let target = self
                    .commands
                    .iter()
                    .find(|target| target.config.command == option.command);
                if !target.is_some_and(|target| {
                    target.active && target.config.kind == Kind::QuickReference
                }) {
                    return Err(invalid(
                        "Menu options must reference enabled quick references by command name",
                    ));
                }
                if super::CoreCommand::find(&label).is_some()
                    || self
                        .aliases
                        .get(&label)
                        .is_some_and(|index| self.commands[*index].config.command != option.command)
                {
                    return Err(invalid("Menu option label conflicts with a command"));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn configured_index(&self, text: &str) -> Option<usize> {
        self.aliases.get(&normalize(text)).copied()
    }

    pub(crate) fn is_local_command(&self, text: &str) -> bool {
        let key = normalize(text);
        super::CoreCommand::find(&key).is_some()
            || self.aliases.contains_key(&key)
            || text.trim_start().starts_with('/')
    }

    pub(crate) fn requires_authorization(&self, index: usize) -> bool {
        self.commands[index].config.access == Access::Authorized
    }

    pub(crate) fn configured_action(
        &self,
        index: usize,
        group: bool,
        authorized: bool,
    ) -> LocalAction {
        let command = &self.commands[index];
        if !command.active {
            return LocalAction::Reply("This command is disabled.".into());
        }
        if group && command.config.scope == Scope::Direct {
            return LocalAction::Reply("Please message me directly to use this command.".into());
        }
        if command.config.access == Access::Authorized && !authorized {
            return LocalAction::Reply("This command requires authorized access.".into());
        }
        if command.config.kind == Kind::Menu {
            let mut lines = vec![command.config.description.clone(), String::new()];
            for (i, option) in command.config.options.iter().enumerate() {
                lines.push(format!("{}. {}", i + 1, option.label));
            }
            lines.push("\nReply with a number or option name, or /cancel.".into());
            return LocalAction::Menu(index, lines.join("\n"));
        }
        if !command.parts.is_empty() {
            return LocalAction::Multipart(command.parts.clone());
        }
        LocalAction::Reply(command.response.clone())
    }

    pub(crate) fn menu_selection(&self, index: usize, text: &str) -> Option<usize> {
        let key = normalize(text);
        let options = &self.commands[index].config.options;
        let option = if let Ok(number) = text.trim().parse::<usize>() {
            options.get(number.checked_sub(1)?)
        } else {
            options
                .iter()
                .find(|option| normalize(&option.label) == key)
        }?;
        self.configured_index(&option.command)
    }
}
