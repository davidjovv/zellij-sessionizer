use std::collections::{BTreeMap, HashSet};
use std::path::Path;

const DEFAULT_EXCLUDES: &[&str] = &[".git", "node_modules", "target", "dist", "build"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Percent(usize),
    Fixed(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub search_paths: Vec<String>,
    pub max_depth: usize,
    pub only_git_repos: bool,
    pub exclude: Vec<String>,
    pub include_roots: bool,
    pub fzf_args: Vec<String>,
    pub floating_width: Dimension,
    pub floating_height: Dimension,
}

impl Config {
    pub fn from_map(map: &BTreeMap<String, String>, fallback_cwd: Option<&Path>) -> Self {
        let mut search_paths = parse_search_paths(
            map.get("search_paths").map(String::as_str).unwrap_or(""),
        );
        if search_paths.is_empty() {
            if let Some(cwd) = fallback_cwd {
                let raw = cwd.to_string_lossy();
                let normalized = strip_trailing_slashes(raw.trim());
                if !normalized.is_empty() {
                    search_paths.push(normalized);
                }
            }
        }

        let max_depth = map
            .get("max_depth")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(1);

        let only_git_repos = parse_bool(map.get("only_git_repos"));
        let include_roots = parse_bool(map.get("include_roots"));

        let exclude = match map.get("exclude") {
            Some(raw) => raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
            None => DEFAULT_EXCLUDES.iter().map(|s| (*s).to_string()).collect(),
        };

        let fzf_args = map
            .get("fzf_args")
            .map(|s| parse_shell_words(s))
            .unwrap_or_default();

        let floating_width = parse_dimension(map.get("floating_width"), Dimension::Percent(80));
        let floating_height = parse_dimension(map.get("floating_height"), Dimension::Percent(70));

        Self {
            search_paths,
            max_depth,
            only_git_repos,
            exclude,
            include_roots,
            fzf_args,
            floating_width,
            floating_height,
        }
    }
}

fn parse_search_paths(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for part in raw.split([':', ',']) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let normalized = strip_trailing_slashes(trimmed);
        if !normalized.is_empty() && seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    out
}

fn strip_trailing_slashes(path: &str) -> String {
    if path == "/" {
        return "/".to_string();
    }
    let stripped = path.trim_end_matches('/');
    if stripped.is_empty() && path.starts_with('/') {
        "/".to_string()
    } else {
        stripped.to_string()
    }
}

fn parse_bool(val: Option<&String>) -> bool {
    val.map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn parse_dimension(val: Option<&String>, default: Dimension) -> Dimension {
    let Some(raw) = val else {
        return default;
    };
    let trimmed = raw.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        if let Ok(pct) = pct_str.trim().parse::<usize>() {
            return Dimension::Percent(pct.clamp(10, 100));
        }
        return default;
    }
    if let Ok(fixed) = trimmed.parse::<usize>() {
        if fixed > 0 {
            return Dimension::Fixed(fixed);
        }
    }
    default
}

pub fn parse_shell_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                current.push(c);
            }
        } else if in_double {
            match c {
                '"' => in_double = false,
                '\\' => {
                    if let Some(&next) = chars.peek() {
                        if matches!(next, '"' | '\\' | '$' | '`') {
                            current.push(chars.next().unwrap());
                        } else {
                            current.push('\\');
                        }
                    } else {
                        current.push('\\');
                    }
                }
                _ => current.push(c),
            }
        } else {
            match c {
                '\'' => {
                    in_single = true;
                    in_token = true;
                }
                '"' => {
                    in_double = true;
                    in_token = true;
                }
                '\\' => {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        words.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    in_token = true;
                    current.push(c);
                }
            }
        }
    }

    if in_token {
        words.push(current);
    }

    words
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::Path;

    #[test]
    fn defaults_use_fallback_cwd_and_spec_values() {
        let cfg = Config::from_map(&BTreeMap::new(), Some(Path::new("/home/user/Projects")));
        assert_eq!(cfg.search_paths, vec!["/home/user/Projects"]);
        assert_eq!(cfg.max_depth, 1);
        assert!(!cfg.only_git_repos);
        assert_eq!(
            cfg.exclude,
            vec![".git", "node_modules", "target", "dist", "build"]
        );
        assert!(!cfg.include_roots);
        assert!(cfg.fzf_args.is_empty());
        assert_eq!(cfg.floating_width, Dimension::Percent(80));
        assert_eq!(cfg.floating_height, Dimension::Percent(70));
    }

    #[test]
    fn parses_colon_and_comma_search_paths_deduplicated_and_trimmed() {
        let mut map = BTreeMap::new();
        map.insert(
            "search_paths".into(),
            " ~/Projects/ : ~/Work, ~/Projects , ".into(),
        );
        let cfg = Config::from_map(&map, None);
        assert_eq!(cfg.search_paths, vec!["~/Projects", "~/Work"]);
    }

    #[test]
    fn parses_overrides_and_falls_back_on_invalid_numbers() {
        let mut map = BTreeMap::new();
        map.insert("max_depth".into(), "3".into());
        map.insert("only_git_repos".into(), "true".into());
        map.insert("include_roots".into(), "true".into());
        map.insert("exclude".into(), ".git, vendor, ".into());
        map.insert("floating_width".into(), "100".into());
        map.insert("floating_height".into(), "60%".into());
        let cfg = Config::from_map(&map, None);
        assert_eq!(cfg.max_depth, 3);
        assert!(cfg.only_git_repos);
        assert!(cfg.include_roots);
        assert_eq!(cfg.exclude, vec![".git", "vendor"]);
        assert_eq!(cfg.floating_width, Dimension::Fixed(100));
        assert_eq!(cfg.floating_height, Dimension::Percent(60));

        map.insert("max_depth".into(), "0".into());
        map.insert("floating_width".into(), "bogus".into());
        let cfg2 = Config::from_map(&map, None);
        assert_eq!(cfg2.max_depth, 1);
        assert_eq!(cfg2.floating_width, Dimension::Percent(80));
    }

    #[test]
    fn parses_quoted_fzf_args() {
        let args =
            parse_shell_words(r#"--border=rounded --preview 'ls -la {}' --header "pick repo""#);
        assert_eq!(
            args,
            vec![
                "--border=rounded",
                "--preview",
                "ls -la {}",
                "--header",
                "pick repo"
            ]
        );
    }
}
