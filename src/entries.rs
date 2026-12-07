use std::collections::HashSet;

use crate::naming::assign_session_names;

const ANSI_GREEN: &str = "\x1b[32m";
const ANSI_CYAN: &str = "\x1b[36m";
const ANSI_YELLOW: &str = "\x1b[33m";
const ANSI_DIM: &str = "\x1b[2m";
const ANSI_RESET: &str = "\x1b[0m";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSession {
    pub name: String,
    pub tab_count: usize,
    pub is_current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Active { tab_count: usize, is_current: bool },
    Exited,
    Repo { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateEntry {
    pub id: usize,
    pub session_name: String,
    pub kind: EntryKind,
}

pub fn build_entries(
    active: &[ActiveSession],
    exited: &[String],
    discovered_paths: &[String],
) -> Vec<CandidateEntry> {
    let mut known_names = HashSet::new();

    let mut other_active: Vec<&ActiveSession> = active
        .iter()
        .filter(|s| !s.is_current)
        .collect();
    other_active.sort_by(|a, b| a.name.cmp(&b.name));

    let mut current_active: Vec<&ActiveSession> = active
        .iter()
        .filter(|s| s.is_current)
        .collect();
    current_active.sort_by(|a, b| a.name.cmp(&b.name));

    let mut entries = Vec::new();

    for s in other_active.into_iter().chain(current_active.into_iter()) {
        if known_names.insert(s.name.clone()) {
            entries.push(CandidateEntry {
                id: 0,
                session_name: s.name.clone(),
                kind: EntryKind::Active {
                    tab_count: s.tab_count,
                    is_current: s.is_current,
                },
            });
        }
    }

    let mut exited_names: Vec<String> = exited
        .iter()
        .filter(|name| !known_names.contains(name.as_str()))
        .cloned()
        .collect();
    exited_names.sort();
    exited_names.dedup();
    for name in exited_names {
        if known_names.insert(name.clone()) {
            entries.push(CandidateEntry {
                id: 0,
                session_name: name,
                kind: EntryKind::Exited,
            });
        }
    }

    let mut repos: Vec<(String, String)> = assign_session_names(discovered_paths)
        .into_iter()
        .filter(|(name, _)| !known_names.contains(name.as_str()))
        .collect();
    repos.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in repos {
        if known_names.insert(name.clone()) {
            entries.push(CandidateEntry {
                id: 0,
                session_name: name,
                kind: EntryKind::Repo { path },
            });
        }
    }

    for (idx, entry) in entries.iter_mut().enumerate() {
        entry.id = idx;
    }

    entries
}

fn clean_display(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\t' | '\n' | '\r' => ' ',
            _ => c,
        })
        .collect()
}

pub fn format_fzf_lines(entries: &[CandidateEntry]) -> String {
    let mut out = String::new();
    for entry in entries {
        let name = clean_display(&entry.session_name);
        let line = match &entry.kind {
            EntryKind::Active {
                tab_count,
                is_current: false,
            } => {
                let unit = if *tab_count == 1 { "tab" } else { "tabs" };
                format!(
                    "{}\t{ANSI_GREEN}[active] {ANSI_RESET} {name:<20} {ANSI_DIM}({tab_count} {unit}){ANSI_RESET}\n",
                    entry.id
                )
            }
            EntryKind::Active {
                tab_count,
                is_current: true,
            } => {
                let unit = if *tab_count == 1 { "tab" } else { "tabs" };
                format!(
                    "{}\t{ANSI_CYAN}[current]{ANSI_RESET} {name:<20} {ANSI_DIM}({tab_count} {unit}){ANSI_RESET}\n",
                    entry.id
                )
            }
            EntryKind::Exited => {
                format!(
                    "{}\t{ANSI_YELLOW}[exited] {ANSI_RESET} {name}\n",
                    entry.id
                )
            }
            EntryKind::Repo { path } => {
                let display_path = clean_display(path);
                format!(
                    "{}\t{ANSI_DIM}[repo]   {ANSI_RESET} {name:<20} {ANSI_DIM}{display_path}{ANSI_RESET}\n",
                    entry.id
                )
            }
        };
        out.push_str(&line);
    }
    out
}

pub fn parse_selection_id(payload: &str) -> Option<usize> {
    let line = payload.trim_end_matches(['\r', '\n']);
    let (id_part, _) = line.split_once('\t')?;
    id_part.trim().parse::<usize>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_deduplicates_and_orders_entries() {
        let active = vec![
            ActiveSession {
                name: "backend".into(),
                tab_count: 3,
                is_current: true,
            },
            ActiveSession {
                name: "Projects".into(),
                tab_count: 1,
                is_current: false,
            },
            ActiveSession {
                name: "client".into(),
                tab_count: 2,
                is_current: false,
            },
        ];
        let exited = vec!["billing".into(), "backend".into()];
        let paths = vec![
            "/home/u/Projects/backend".into(),
            "/home/u/Projects/billing/".into(),
            "/home/u/Projects/gateway".into(),
            "/home/u/Projects/my 'weird' $repo".into(),
        ];

        let entries = build_entries(&active, &exited, &paths);
        let summary: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| {
                let tag = match &e.kind {
                    EntryKind::Active {
                        is_current: true, ..
                    } => "current",
                    EntryKind::Active {
                        is_current: false, ..
                    } => "active",
                    EntryKind::Exited => "exited",
                    EntryKind::Repo { .. } => "repo",
                };
                (e.session_name.as_str(), tag)
            })
            .collect();

        assert_eq!(
            summary,
            vec![
                ("Projects", "active"),
                ("client", "active"),
                ("backend", "current"),
                ("billing", "exited"),
                ("gateway", "repo"),
                ("my-weird-repo", "repo"),
            ]
        );
        assert_eq!(
            entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 4, 5]
        );
    }

    #[test]
    fn formats_tab_delimited_fzf_lines_and_parses_selection_with_special_chars() {
        let entries = vec![
            CandidateEntry {
                id: 0,
                session_name: "Projects".into(),
                kind: EntryKind::Active {
                    tab_count: 1,
                    is_current: false,
                },
            },
            CandidateEntry {
                id: 7,
                session_name: "my-weird-repo".into(),
                kind: EntryKind::Repo {
                    path: "/tmp/my\t'weird' $repo".into(),
                },
            },
        ];
        let rendered = format_fzf_lines(&entries);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("0\t"));
        assert!(lines[0].contains("Projects"));
        assert!(lines[0].contains("1 tab)"));
        assert!(lines[1].starts_with("7\t"));
        assert_eq!(parse_selection_id(lines[1]), Some(7));
        assert_eq!(parse_selection_id("notanumber\tfoo"), None);
    }
}
