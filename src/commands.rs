use crate::config::Config;

pub const MAX_CHUNK_BYTES: usize = 60 * 1024;
pub const PIPE_SELECT_NAME: &str = "zellij-sessionizer:select";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCommand {
    pub program: String,
    pub args: Vec<String>,
}

const SCAN_SCRIPT: &str = r#"
max_depth="$1"; shift
only_git="$1"; shift
include_roots="$1"; shift
root_count="$1"; shift

scan_one() {
    root="$1"; shift
    case "$root" in
        "~") root="$HOME" ;;
        "~/"*) root="$HOME/${root#\~/}" ;;
    esac
    [ -d "$root" ] || return 0
    case "$root" in
        "/") ;;
        *) root="${root%/}" ;;
    esac
    if [ "$include_roots" = "1" ]; then
        printf '%s\n' "$root"
    fi
    if command -v fd >/dev/null 2>&1; then
        if [ "$only_git" = "1" ]; then
            n=$#
            i=0
            while [ "$i" -lt "$n" ]; do
                ex="$1"; shift
                if [ "$ex" != ".git" ]; then
                    set -- "$@" --exclude "$ex"
                fi
                i=$((i + 1))
            done
            fd --hidden --no-ignore --min-depth 2 --max-depth "$((max_depth + 1))" --absolute-path --glob .git "$@" "$root" 2>/dev/null | sed 's|/.git/*$||'
        else
            n=$#
            i=0
            while [ "$i" -lt "$n" ]; do
                ex="$1"; shift
                set -- "$@" --exclude "$ex"
                i=$((i + 1))
            done
            fd --type d --max-depth "$max_depth" --absolute-path "$@" . "$root" 2>/dev/null
        fi
    else
        if [ "$only_git" = "1" ]; then
            n=$#
            i=0
            has_ex=0
            while [ "$i" -lt "$n" ]; do
                ex="$1"; shift
                if [ "$ex" != ".git" ]; then
                    if [ "$has_ex" -eq 1 ]; then
                        set -- "$@" -o
                    fi
                    set -- "$@" -name "$ex"
                    has_ex=1
                fi
                i=$((i + 1))
            done
            if [ "$has_ex" -eq 1 ]; then
                find -H "$root" -mindepth 2 -maxdepth "$((max_depth + 1))" \( "$@" \) -prune -o -name .git -print 2>/dev/null | sed 's|/.git/*$||'
            else
                find -H "$root" -mindepth 2 -maxdepth "$((max_depth + 1))" -name .git -print 2>/dev/null | sed 's|/.git/*$||'
            fi
        else
            n=$#
            i=0
            has_ex=0
            while [ "$i" -lt "$n" ]; do
                ex="$1"; shift
                if [ "$has_ex" -eq 1 ]; then
                    set -- "$@" -o
                fi
                set -- "$@" -name "$ex"
                has_ex=1
                i=$((i + 1))
            done
            if [ "$has_ex" -eq 1 ]; then
                set -- "$@" -o -name '.*'
            else
                set -- -name '.*'
            fi
            find -H "$root" -mindepth 1 -maxdepth "$max_depth" \( "$@" \) -prune -o -type d -print 2>/dev/null
        fi
    fi
}

rem="$root_count"
while [ "$rem" -gt 0 ]; do
    root="$1"; shift
    rem=$((rem - 1))
    (
        shift "$rem"
        scan_one "$root" "$@"
    )
done
"#;

const FZF_SCRIPT: &str = r#"
token="$1"; shift
pipe_name="$1"; shift
chunk_count="$1"; shift
tab=$(printf '\t')

sel=$(
    {
        i=0
        while [ "$i" -lt "$chunk_count" ]; do
            printf '%s' "$1"
            shift
            i=$((i + 1))
        done
    } | {
        shift "$chunk_count"
        fzf --ansi --delimiter="$tab" --with-nth=2.. --prompt="sessionizer> " "$@"
    }
)
rc=$?

if [ "$rc" -eq 0 ] && [ -n "$sel" ]; then
    zellij pipe --name "$pipe_name" --args "token=$token" -- "$sel"
fi

exit "$rc"
"#;

pub fn chunk_lines_utf8(payload: &str, max_bytes: usize) -> Vec<String> {
    if payload.is_empty() {
        return vec![String::new()];
    }
    let limit = max_bytes.max(4);
    let mut chunks = Vec::new();
    let mut current = String::new();

    for line in payload.split_inclusive('\n') {
        if line.len() > limit {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
            }
            let mut piece = String::new();
            for ch in line.chars() {
                let ch_len = ch.len_utf8();
                if piece.len() + ch_len > limit && !piece.is_empty() {
                    chunks.push(std::mem::take(&mut piece));
                }
                piece.push(ch);
            }
            if !piece.is_empty() {
                chunks.push(piece);
            }
            continue;
        }

        if current.len() + line.len() > limit && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        current.push_str(line);
    }

    if !current.is_empty() {
        chunks.push(current);
    }

    chunks
}

pub fn build_scan_command(config: &Config) -> ShellCommand {
    let mut args = Vec::with_capacity(7 + config.search_paths.len() + config.exclude.len());
    args.push("-c".to_string());
    args.push(SCAN_SCRIPT.to_string());
    args.push("_".to_string());
    args.push(config.max_depth.to_string());
    args.push(if config.only_git_repos { "1" } else { "0" }.to_string());
    args.push(if config.include_roots { "1" } else { "0" }.to_string());
    args.push(config.search_paths.len().to_string());
    args.extend(config.search_paths.iter().cloned());
    args.extend(config.exclude.iter().cloned());

    ShellCommand {
        program: "sh".to_string(),
        args,
    }
}

pub fn build_fzf_command(config: &Config, payload: &str, token: &str) -> ShellCommand {
    let chunks = chunk_lines_utf8(payload, MAX_CHUNK_BYTES);
    let mut args = Vec::with_capacity(6 + chunks.len() + config.fzf_args.len());
    args.push("-c".to_string());
    args.push(FZF_SCRIPT.to_string());
    args.push("_".to_string());
    args.push(token.to_string());
    args.push(PIPE_SELECT_NAME.to_string());
    args.push(chunks.len().to_string());
    args.extend(chunks);
    args.extend(config.fzf_args.iter().cloned());

    ShellCommand {
        program: "sh".to_string(),
        args,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::collections::BTreeMap;
    use std::fs;
    use std::process::Command;

    #[test]
    fn chunk_lines_utf8_preserves_multibyte_boundaries_and_content() {
        let line = format!("0\t{}\n", "🦀".repeat(20)); // 83 bytes per line
        let payload = line.repeat(5); // 415 bytes
        let chunks = chunk_lines_utf8(&payload, 100);
        assert!(chunks.len() >= 4);
        for c in &chunks {
            assert!(c.len() <= 100);
            assert!(std::str::from_utf8(c.as_bytes()).is_ok());
        }
        assert_eq!(chunks.concat(), payload);
    }

    #[test]
    fn fzf_command_passes_payload_and_extra_args_as_positional_params() {
        let mut map = BTreeMap::new();
        map.insert("fzf_args".into(), "--border 'rounded' --reverse".into());
        let cfg = Config::from_map(&map, None);
        let payload = "0\t[repo] $(rm -rf /) 'quoted'\n";
        let cmd = build_fzf_command(&cfg, payload, "42");
        assert_eq!(cmd.program, "sh");
        assert_eq!(cmd.args[0], "-c");
        assert!(!cmd.args[1].contains("$(rm -rf /)"));
        assert!(cmd.args.iter().any(|a| a == payload));
        assert!(cmd.args.iter().any(|a| a == "42"));
        assert!(cmd.args.iter().any(|a| a == "--reverse"));
    }

    #[test]
    fn scan_command_discovers_repos_handles_special_chars_and_skips_missing_roots() {
        let tmp = std::env::temp_dir().join(format!(
            "zellij-sessionizer-scan-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("backend/.git")).unwrap();
        fs::create_dir_all(tmp.join("client")).unwrap();
        fs::create_dir_all(tmp.join("my 'weird' $dir")).unwrap();
        fs::create_dir_all(tmp.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(tmp.join("nested/deep_repo")).unwrap();

        let missing = tmp.join("does-not-exist");
        let mut map = BTreeMap::new();
        map.insert(
            "search_paths".into(),
            format!("{}:{}", tmp.display(), missing.display()),
        );
        map.insert("max_depth".into(), "1".into());
        let cfg = Config::from_map(&map, None);

        let cmd = build_scan_command(&cfg);
        let out = Command::new(&cmd.program).args(&cmd.args).output().unwrap();
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|s| s.trim_end_matches('/').to_string())
            .collect();
        lines.sort();

        let expected_backend = tmp.join("backend").to_string_lossy().to_string();
        let expected_client = tmp.join("client").to_string_lossy().to_string();
        let expected_weird = tmp.join("my 'weird' $dir").to_string_lossy().to_string();
        let expected_nested = tmp.join("nested").to_string_lossy().to_string();
        assert!(lines.contains(&expected_backend));
        assert!(lines.contains(&expected_client));
        assert!(lines.contains(&expected_weird));
        assert!(lines.contains(&expected_nested));
        assert!(!lines.iter().any(|l| l.contains("node_modules")));
        assert!(!lines.iter().any(|l| l.contains("deep_repo")));

        map.insert("only_git_repos".into(), "true".into());
        let git_cfg = Config::from_map(&map, None);
        let git_cmd = build_scan_command(&git_cfg);
        let git_out = Command::new(&git_cmd.program)
            .args(&git_cmd.args)
            .output()
            .unwrap();
        assert!(git_out.status.success());
        let git_lines: Vec<String> = String::from_utf8_lossy(&git_out.stdout)
            .lines()
            .map(|s| s.trim_end_matches('/').to_string())
            .collect();
        assert_eq!(git_lines, vec![expected_backend]);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn find_fallback_traverses_symlinked_search_root() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!(
            "zellij-sessionizer-symlink-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let real_root = base.join("real");
        let link_root = base.join("link_projects");
        let bin_dir = base.join("bin");
        fs::create_dir_all(real_root.join("backend/.git")).unwrap();
        fs::create_dir_all(real_root.join("client")).unwrap();
        fs::create_dir_all(&bin_dir).unwrap();
        symlink(&real_root, &link_root).unwrap();
        for tool in ["find", "sed", "sh"] {
            symlink(format!("/usr/bin/{tool}"), bin_dir.join(tool)).unwrap();
        }

        let mut map = BTreeMap::new();
        map.insert("search_paths".into(), link_root.to_string_lossy().into());
        map.insert("max_depth".into(), "1".into());
        let cfg = Config::from_map(&map, None);

        let cmd = build_scan_command(&cfg);
        let out = Command::new(&cmd.program)
            .args(&cmd.args)
            .env("PATH", &bin_dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|s| s.trim_end_matches('/').to_string())
            .collect();
        lines.sort();
        assert_eq!(
            lines,
            vec![
                link_root.join("backend").to_string_lossy().to_string(),
                link_root.join("client").to_string_lossy().to_string(),
            ]
        );

        map.insert("only_git_repos".into(), "true".into());
        let git_cfg = Config::from_map(&map, None);
        let git_cmd = build_scan_command(&git_cfg);
        let git_out = Command::new(&git_cmd.program)
            .args(&git_cmd.args)
            .env("PATH", &bin_dir)
            .output()
            .unwrap();
        assert!(git_out.status.success());
        let git_lines: Vec<String> = String::from_utf8_lossy(&git_out.stdout)
            .lines()
            .map(|s| s.trim_end_matches('/').to_string())
            .collect();
        assert_eq!(
            git_lines,
            vec![link_root.join("backend").to_string_lossy().to_string()]
        );

        let _ = fs::remove_dir_all(&base);
    }
}
