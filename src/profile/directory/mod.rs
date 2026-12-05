//! Deterministic, profile-owned organizational directory. Never used as RAG context.
mod commands;
mod config;
mod formatting;

use super::{Profile, confined_path, invalid, normalize};
use crate::bot::ReplyPart;
pub(crate) use commands::DirectoryRequest;
use commands::{Operation, Pattern, key};
use config::Config;
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::Path,
};

const MAX_RECORDS: usize = 10_000;
const MAX_OPTIONS: usize = 20;
const MAX_BYTES: u64 = 10 * 1024 * 1024;

struct Record {
    id: String,
    name: String,
    description: String,
    group: String,
    reply: ReplyPart,
}

pub(crate) enum DirectoryAction {
    Reply(ReplyPart),
    Select(Vec<usize>, String),
}

pub(crate) struct Directory {
    config: Config,
    records: Vec<Record>,
    patterns: Vec<Pattern>,
}

fn sort_key(value: &str) -> (u64, String) {
    let n = value.bytes().take_while(u8::is_ascii_digit).count();
    (
        value[..n].parse().unwrap_or(u64::MAX),
        value[n..].to_lowercase(),
    )
}

impl Directory {
    pub(super) fn load(root: &Path, profile: &Profile) -> io::Result<Self> {
        let config = Config::load(root)?;
        let patterns = commands::build_patterns(&config, profile)?;
        let path = confined_path(root, &config.data_file)?;
        if fs::metadata(&path)?.len() > MAX_BYTES {
            return Err(invalid("Directory data exceeds 10 MiB"));
        }
        let data: Vec<Map<String, Value>> = serde_json::from_str(&fs::read_to_string(path)?)
            .map_err(|_| invalid("Invalid directory records JSON"))?;
        if data.len() > MAX_RECORDS {
            return Err(invalid("Too many directory records"));
        }
        let mut records = Vec::with_capacity(data.len());
        for row in data {
            records.push(formatting::format_record(root, &config, row)?);
        }
        records.sort_by_key(|r| (sort_key(&r.id), r.id.to_lowercase()));
        Ok(Self {
            config,
            records,
            patterns,
        })
    }

    pub(super) fn record_count(&self) -> usize {
        self.records.len()
    }

    fn reply(text: String) -> DirectoryAction {
        DirectoryAction::Reply(ReplyPart {
            text,
            attachments: Vec::new(),
        })
    }
    fn label(record: &Record) -> &str {
        if !record.description.is_empty() {
            &record.description
        } else if !record.name.is_empty() {
            &record.name
        } else {
            &record.id
        }
    }
    fn matches(&self, value: &str) -> Vec<usize> {
        self.records
            .iter()
            .enumerate()
            .filter(|(_, r)| key(&r.id) == value)
            .map(|(i, _)| i)
            .collect()
    }
    fn grouped(&self) -> Vec<(String, Vec<usize>)> {
        let mut groups: BTreeMap<String, (String, Vec<usize>)> = BTreeMap::new();
        for (i, r) in self.records.iter().enumerate() {
            if !r.group.is_empty() {
                groups
                    .entry(key(r.group.trim_start_matches('#')))
                    .or_insert_with(|| (r.group.clone(), Vec::new()))
                    .1
                    .push(i);
            }
        }
        let mut result: Vec<_> = groups.into_values().collect();
        result.sort_by_key(|(g, _)| sort_key(g));
        result
    }
    fn record_lines(&self, indexes: &[usize]) -> Vec<String> {
        let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
        for &i in indexes {
            let r = &self.records[i];
            if grouped
                .last()
                .is_none_or(|(id, _)| !id.eq_ignore_ascii_case(&r.id))
            {
                grouped.push((r.id.clone(), Vec::new()));
            }
            let labels = &mut grouped.last_mut().unwrap().1;
            let label = if r.name.is_empty() {
                &r.description
            } else {
                &r.name
            };
            if !label.is_empty() && !labels.iter().any(|s| s.eq_ignore_ascii_case(label)) {
                labels.push(label.clone());
            }
        }
        grouped
            .into_iter()
            .map(|(id, labels)| {
                if labels.is_empty() {
                    format!("• **{id}**")
                } else {
                    format!("• **{id}** — {}", labels.join(" / "))
                }
            })
            .collect()
    }
    pub(crate) fn invalid_selection(&self) -> String {
        self.config.message("invalid_selection", &[])
    }

    pub(crate) fn action(&self, request: DirectoryRequest) -> DirectoryAction {
        let value = request.argument;
        match request.operation {
            Operation::Lookup => {
                if value.is_empty() {
                    return Self::reply(
                        self.config
                            .message("missing_identifier", &[("query", &value)]),
                    );
                }
                let ids = self.matches(&value);
                match ids.len() {
                    0 => Self::reply(
                        self.config
                            .message("record_not_found", &[("query", &value)]),
                    ),
                    1 => DirectoryAction::Reply(self.records[ids[0]].reply.clone()),
                    n if n > MAX_OPTIONS => Self::reply(self.config.message(
                        "too_many_matches",
                        &[("query", &value), ("count", &n.to_string())],
                    )),
                    _ => {
                        let mut lines = vec![self.config.message(
                            "multiple_matches",
                            &[
                                ("id", &self.records[ids[0]].id),
                                ("query", &value),
                                ("count", &ids.len().to_string()),
                            ],
                        )];
                        lines.push(String::new());
                        for (i, &index) in ids.iter().enumerate() {
                            lines.push(format!(
                                "**{}.** {}",
                                i + 1,
                                Self::label(&self.records[index])
                            ));
                        }
                        lines.push(format!(
                            "\n{}",
                            self.config.message("selection_instructions", &[])
                        ));
                        DirectoryAction::Select(ids, lines.join("\n"))
                    }
                }
            }
            Operation::Reverse => {
                let ids = self.matches(&value);
                if ids.is_empty() {
                    return Self::reply(
                        self.config
                            .message("reverse_not_found", &[("query", &value)]),
                    );
                }
                let mut lines = vec![self.config.message(
                    "reverse_heading",
                    &[("id", &self.records[ids[0]].id), ("query", &value)],
                )];
                let unassigned = self.config.message("not_assigned", &[]);
                for i in ids {
                    let r = &self.records[i];
                    lines.push(format!(
                        "• {} — {}",
                        Self::label(r),
                        if r.group.is_empty() {
                            unassigned.clone()
                        } else {
                            format!(
                                "**{} {}**",
                                self.config.group_label.as_deref().unwrap_or("Group"),
                                r.group
                            )
                        }
                    ));
                }
                Self::reply(lines.join("\n"))
            }
            Operation::Group | Operation::Groups | Operation::Grouped => {
                let groups = self.grouped();
                let mut lines = vec![self.config.message("groups_heading", &[])];
                for (g, ids) in groups {
                    if request.operation == Operation::Group
                        && key(g.trim_start_matches('#')) != value
                    {
                        continue;
                    }
                    if request.operation == Operation::Groups {
                        let count = ids
                            .iter()
                            .map(|&i| self.records[i].id.to_lowercase())
                            .collect::<HashSet<_>>()
                            .len();
                        let message = if count == ids.len() {
                            "group_count"
                        } else {
                            "group_entry_count"
                        };
                        lines.push(self.config.message(
                            message,
                            &[
                                ("group", &g),
                                ("count", &count.to_string()),
                                ("entries", &ids.len().to_string()),
                            ],
                        ));
                    } else {
                        lines.push(format!(
                            "\n{}",
                            self.config.message("group_heading", &[("group", &g)])
                        ));
                        lines.extend(self.record_lines(&ids));
                    }
                }
                if lines.len() == 1 {
                    lines.push(
                        self.config
                            .message("groups_not_found", &[("query", &value)]),
                    );
                }
                Self::reply(lines.join("\n"))
            }
            Operation::List => {
                if self.records.is_empty() {
                    return Self::reply(self.config.message("empty_directory", &[]));
                }
                let mut lines = vec![self.config.message("list_heading", &[])];
                lines.extend(self.record_lines(&(0..self.records.len()).collect::<Vec<_>>()));
                Self::reply(lines.join("\n"))
            }
        }
    }
    pub(crate) fn select(&self, indexes: &[usize], text: &str) -> Option<ReplyPart> {
        let text = key(text);
        let number = text
            .strip_prefix("option ")
            .unwrap_or(&text)
            .trim_start_matches('#')
            .trim()
            .parse::<usize>();
        let index = if let Ok(n) = number {
            *indexes.get(n.checked_sub(1)?)?
        } else {
            let query = normalize(&text);
            if query.is_empty() {
                return None;
            }
            let exact: Vec<_> = indexes
                .iter()
                .copied()
                .filter(|&i| {
                    let r = &self.records[i];
                    normalize(&r.name) == query || normalize(&r.description) == query
                })
                .collect();
            if exact.len() == 1 {
                exact[0]
            } else if exact.is_empty() {
                let matches: Vec<_> = indexes
                    .iter()
                    .copied()
                    .filter(|&i| {
                        let r = &self.records[i];
                        let label = normalize(&format!("{} {}", r.name, r.description));
                        query
                            .split_whitespace()
                            .all(|word| label.split_whitespace().any(|token| token == word))
                    })
                    .collect();
                if matches.len() != 1 {
                    return None;
                }
                matches[0]
            } else {
                return None;
            }
        };
        Some(self.records.get(index)?.reply.clone())
    }
}
