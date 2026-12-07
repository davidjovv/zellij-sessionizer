use std::collections::{HashMap, HashSet};
use std::path::Path;

pub fn normalize_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "/" {
        return "/".to_string();
    }
    let stripped = trimmed.trim_end_matches('/');
    if stripped.is_empty() && trimmed.starts_with('/') {
        "/".to_string()
    } else {
        stripped.to_string()
    }
}

pub fn sanitize_session_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "session".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn assign_session_names(paths: &[String]) -> Vec<(String, String)> {
    let mut unique_paths = Vec::new();
    let mut seen_paths = HashSet::new();
    for raw in paths {
        let norm = normalize_path(raw);
        if !norm.is_empty() && seen_paths.insert(norm.clone()) {
            unique_paths.push(norm);
        }
    }

    let base_names: Vec<String> = unique_paths
        .iter()
        .map(|p| {
            let base = Path::new(p)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.clone());
            sanitize_session_name(&base)
        })
        .collect();

    let mut base_counts: HashMap<String, usize> = HashMap::new();
    for base in &base_names {
        *base_counts.entry(base.clone()).or_insert(0) += 1;
    }

    let mut used_names = HashSet::new();
    let mut result = Vec::with_capacity(unique_paths.len());

    for (norm, base) in unique_paths.into_iter().zip(base_names.into_iter()) {
        let candidate = if base_counts.get(&base).copied().unwrap_or(0) > 1 {
            let parent = Path::new(&norm)
                .parent()
                .and_then(Path::file_name)
                .map(|s| sanitize_session_name(&s.to_string_lossy()));
            match parent {
                Some(p) if !p.is_empty() && p != "session" => format!("{p}-{base}"),
                _ => base,
            }
        } else {
            base
        };

        let final_name = if used_names.insert(candidate.clone()) {
            candidate
        } else {
            let mut n = 2usize;
            loop {
                let numbered = format!("{candidate}-{n}");
                if used_names.insert(numbered.clone()) {
                    break numbered;
                }
                n += 1;
            }
        };

        result.push((final_name, norm));
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_dots_spaces_and_punctuation() {
        assert_eq!(sanitize_session_name("my.cool repo!"), "my-cool-repo");
        assert_eq!(sanitize_session_name("  __api_v2__  "), "__api_v2__");
        assert_eq!(sanitize_session_name("..."), "session");
    }

    #[test]
    fn normalizes_trailing_slashes_and_disambiguates_collisions() {
        let paths = vec![
            "/home/u/work/api/".into(),
            "/home/u/personal/api".into(),
            "/home/u/Projects/client".into(),
        ];
        let named = assign_session_names(&paths);
        assert_eq!(
            named,
            vec![
                ("work-api".into(), "/home/u/work/api".into()),
                ("personal-api".into(), "/home/u/personal/api".into()),
                ("client".into(), "/home/u/Projects/client".into()),
            ]
        );
    }

    #[test]
    fn adds_numeric_suffix_when_parent_and_base_both_collide() {
        let paths = vec!["/a/org/api".into(), "/b/org/api".into()];
        let named = assign_session_names(&paths);
        assert_eq!(named[0].0, "org-api");
        assert_eq!(named[1].0, "org-api-2");
    }
}
