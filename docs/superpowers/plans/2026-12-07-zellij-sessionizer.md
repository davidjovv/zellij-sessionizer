# Zellij Sessionizer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a single-binary Zellij `0.46.1` WASM plugin (`zellij-sessionizer.wasm`) that opens the user's real `fzf` binary in a floating pane to fuzzy-switch between active/resurrectable sessions and discovered project repos, creating blank sessions for unopened repos.

**Architecture:** All domain logic (config parsing, session naming/disambiguation, session+repo merging, `fd`/`find` and chunked `fzf` command generation, and the plugin state machine) lives in pure Rust library modules (`src/lib.rs`) testable natively via `cargo test`. A thin `ZellijPlugin` adapter (`src/main.rs`) translates `zellij-tile 0.46.1` events/pipes into state-machine events and executes emitted side-effect actions via Zellij shims.

**Tech Stack:** Rust (edition 2021), `zellij-tile = "0.46.1"`, target `wasm32-wasip1`, POSIX `sh`, `fd` (with `find` fallback), `fzf`, `zellij pipe`.

**Spec:** `docs/superpowers/specs/2026-12-07-zellij-sessionizer-design.md`

## Global Constraints

- Target runtime: Zellij `0.46.1` (`zellij-tile = "0.46.1"`), compiled to `wasm32-wasip1` producing `target/wasm32-wasip1/release/zellij-sessionizer.wasm`.
- Host dependencies: `fzf`, `sh`, `zellij` CLI on `PATH`; `fd` preferred with automatic POSIX `find` fallback.
- Permissions requested: `ReadApplicationState`, `ChangeApplicationState`, `RunCommands`.
- Single-binary install: no external shell scripts on disk; no host `/tmp` writes from WASM.
- Zero shell injection: paths and session names never interpolated into shell code — passed strictly as positional parameters or pipe payload.
- Unopened repos open blank via `switch_session_with_cwd(Some(name), Some(cwd))` (no custom layout injected); existing/resurrectable sessions switch via `switch_session(Some(name))`.
- Pipe protocol: selection returns on pipe name `"zellij-sessionizer:select"` with arg `"token"` matching the active invocation nonce.

## Review Focus

- **Paths containing spaces, quotes, `$`, or tabs** — Must survive discovery output, `fzf` formatting, positional-arg chunking, and selection parsing without shell expansion or broken ID extraction (pinned in Tasks 2 & 3).
- **Multi-byte UTF-8 payloads crossing the 60 KiB chunk limit** — Chunking candidate lines into positional arguments must split cleanly on line/UTF-8 boundaries and never panic or corrupt UTF-8 (pinned in Task 3).
- **Cold start (`MessagePlugin` arriving before permissions or initial `SessionUpdate`)** — Plugin must queue the `open` trigger until permissions are granted AND both initial `SessionUpdate` and `fd` scan finish (pinned in Task 4).
- **Non-existent roots, trailing slashes, and duplicate roots in `search_paths`** — Missing roots must be skipped silently without failing valid roots; trailing slashes (`~/Projects/backend/`) must normalize before naming and deduplication (pinned in Tasks 1, 2, & 3).
- **Cancelled `fzf` (`Esc`/`Ctrl+c`), missing `fzf` (exit `127`), and duplicate `open` triggers** — `CommandPaneExited` must close the floating pane and return state to `Idle`; a second `open` while scanning or while `fzf` is open must not spawn duplicate panes (pinned in Task 4).

---

## File Structure

| File | Responsibility |
|------|----------------|
| `Cargo.toml` | Package manifest (`zellij-sessionizer`), `zellij-tile = "0.46.1"`, `[lib]` + `[[bin]]`. |
| `.gitignore` | Ignores `/target`. |
| `src/lib.rs` | Re-exports pure modules (`config`, `naming`, `entries`, `commands`, `state`). |
| `src/config.rs` | Parses plugin config map, defaults, `search_paths`, `fzf_args` shell-word splitting, and floating dimensions. |
| `src/naming.rs` | Normalizes paths, sanitizes basenames into Zellij-safe session names, disambiguates multi-root collisions. |
| `src/entries.rs` | Merges active/resurrectable sessions with discovered paths, orders & deduplicates entries, formats `fzf` lines, parses selection payloads. |
| `src/commands.rs` | Builds the `fd`/`find` discovery command and the UTF-8-safe chunked `sh -c` floating `fzf` + `zellij pipe` command. |
| `src/state.rs` | Pure event-driven state machine emitting `Action` values for all Zellij side effects. |
| `src/main.rs` | Thin `ZellijPlugin` implementation wiring `zellij-tile 0.46.1` to `state.rs`. |
| `README.md` | Build, install, and `config.kdl` documentation. |

---

### Task 1: Project Scaffolding & Config Parsing

**Files:**
- Create: `.gitignore`
- Create: `Cargo.toml`
- Create: `src/lib.rs`
- Create: `src/config.rs`

**Interfaces:**
- Consumes: none (first task).
- Produces:
  - `pub enum Dimension { Percent(usize), Fixed(usize) }`
  - `pub struct Config { pub search_paths: Vec<String>, pub max_depth: usize, pub only_git_repos: bool, pub exclude: Vec<String>, pub include_roots: bool, pub fzf_args: Vec<String>, pub floating_width: Dimension, pub floating_height: Dimension }`
  - `impl Config { pub fn from_map(map: &BTreeMap<String, String>, fallback_cwd: Option<&Path>) -> Self }`
  - `pub fn parse_shell_words(input: &str) -> Vec<String>`

- [ ] **Step 1: Initialize repository and scaffold Cargo manifest**

Initialize git in `/home/david/projects/zellij-sessionizer` if not already initialized, create `.gitignore` (ignoring `/target`), `Cargo.toml` (`name = "zellij-sessionizer"`, `version = "0.1.0"`, `edition = "2021"`, `[dependencies] zellij-tile = "0.46.1"`), and `src/lib.rs` declaring `pub mod config;`.

- [ ] **Step 2: Write failing unit tests in `src/config.rs`**

```rust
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
        assert_eq!(cfg.exclude, vec![".git", "node_modules", "target", "dist", "build"]);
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
        let args = parse_shell_words(r#"--border=rounded --preview 'ls -la {}' --header "pick repo""#);
        assert_eq!(
            args,
            vec!["--border=rounded", "--preview", "ls -la {}", "--header", "pick repo"]
        );
    }
}
```

- [ ] **Step 3: Run test to verify it fails**

Run: `cargo test --lib config`
Expected: FAIL (types/functions not yet implemented).

- [ ] **Step 4: Implement `Config`, `Dimension`, and `parse_shell_words` in `src/config.rs`**

Implement the structs and functions matching the Interfaces block:
- `search_paths`: split on `:` or `,`, trim whitespace, strip trailing `/` (preserving literal `"/"`), drop empty strings, deduplicate preserving order; if empty and `fallback_cwd` is `Some`, use `[fallback_cwd.to_string_lossy()]`.
- `max_depth`: parse `usize`, require `>= 1`, default `1`.
- `only_git_repos` / `include_roots`: `"true"` (case-insensitive) -> `true`, else `false`.
- `exclude`: split on `,`, trim, drop empties; default `[".git", "node_modules", "target", "dist", "build"]` when key absent.
- `floating_width` / `floating_height`: `"<n>%"` -> `Dimension::Percent(n.clamp(10, 100))`, `"<n>"` (n > 0) -> `Dimension::Fixed(n)`, else default (`Percent(80)` / `Percent(70)`).
- `parse_shell_words`: handle single quotes, double quotes, backslash escapes outside single quotes, whitespace separation; treat unclosed quote cleanly by flushing current token.

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test --lib config`
Expected: PASS (4 passed, 0 failed).

- [ ] **Step 6: Commit**

```bash
git add .gitignore Cargo.toml Cargo.lock src/lib.rs src/config.rs docs/superpowers/specs/2026-12-07-zellij-sessionizer-design.md docs/superpowers/plans/2026-12-07-zellij-sessionizer.md
git commit -m "feat: scaffold crate and add plugin config parsing"
```

---

### Task 2: Session Naming & Candidate Merging

**Files:**
- Create: `src/naming.rs`
- Create: `src/entries.rs`
- Modify: `src/lib.rs` (export `pub mod naming; pub mod entries;`)

**Interfaces:**
- Consumes: none from earlier tasks.
- Produces:
  - `src/naming.rs`:
    - `pub fn normalize_path(raw: &str) -> String`
    - `pub fn sanitize_session_name(raw: &str) -> String`
    - `pub fn assign_session_names(paths: &[String]) -> Vec<(String, String)>` (returns `(session_name, normalized_path)` pairs in input order, disambiguating collisions with `<parent>-<base>` and `-2`/`-3` fallback)
  - `src/entries.rs`:
    - `pub struct ActiveSession { pub name: String, pub tab_count: usize, pub is_current: bool }`
    - `pub enum EntryKind { Active { tab_count: usize, is_current: bool }, Exited, Repo { path: String } }`
    - `pub struct CandidateEntry { pub id: usize, pub session_name: String, pub kind: EntryKind }`
    - `pub fn build_entries(active: &[ActiveSession], exited: &[String], discovered_paths: &[String]) -> Vec<CandidateEntry>`
    - `pub fn format_fzf_lines(entries: &[CandidateEntry]) -> String`
    - `pub fn parse_selection_id(payload: &str) -> Option<usize>`

- [ ] **Step 1: Write failing tests in `src/naming.rs` and `src/entries.rs`**

In `src/naming.rs`:
```rust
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
```

In `src/entries.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_deduplicates_and_orders_entries() {
        let active = vec![
            ActiveSession { name: "backend".into(), tab_count: 3, is_current: true },
            ActiveSession { name: "Projects".into(), tab_count: 1, is_current: false },
            ActiveSession { name: "client".into(), tab_count: 2, is_current: false },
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
                    EntryKind::Active { is_current: true, .. } => "current",
                    EntryKind::Active { is_current: false, .. } => "active",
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
        assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn formats_tab_delimited_fzf_lines_and_parses_selection_with_special_chars() {
        let entries = vec![
            CandidateEntry {
                id: 0,
                session_name: "Projects".into(),
                kind: EntryKind::Active { tab_count: 1, is_current: false },
            },
            CandidateEntry {
                id: 7,
                session_name: "my-weird-repo".into(),
                kind: EntryKind::Repo { path: "/tmp/my\t'weird' $repo".into() },
            },
        ];
        let rendered = format_fzf_lines(&entries);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("0\t"));
        assert!(lines[0].contains("Projects"));
        assert!(lines[0].contains("1 tab)"));
        assert!(lines[1].starts_with("7\t"));
        // Embedded tab in display path must be sanitized so field 1 stays purely the ID
        assert_eq!(parse_selection_id(lines[1]), Some(7));
        assert_eq!(parse_selection_id("notanumber\tfoo"), None);
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib naming && cargo test --lib entries`
Expected: FAIL (modules/functions not defined).

- [ ] **Step 3: Implement `src/naming.rs` and `src/entries.rs`, export in `src/lib.rs`**

- `naming.rs`:
  - `normalize_path`: trim trailing `/` unless path is `"/"`.
  - `sanitize_session_name`: map chars not in `[A-Za-z0-9_-]` to `-`, collapse consecutive `-`, trim leading/trailing `-`, fallback `"session"` if empty.
  - `assign_session_names`: normalize and deduplicate exact normalized paths; count sanitized basenames; for basenames occurring >1 time, prefix with sanitized parent directory name (`<parent>-<base>`); track final used names in a `HashSet` and append `-2`, `-3`, ... on remaining collisions.
- `entries.rs`:
  - `build_entries`: collect active sessions (case-sensitive exact match for Zellij session names), filter `exited` to exclude names already in `active`, assign names to `discovered_paths` via `assign_session_names` and drop any whose name already exists in `active` or `exited`. Order: non-current active (alpha) → current active (alpha) → exited (alpha) → repos (alpha). Assign sequential `id = 0..`.
  - `format_fzf_lines`: emit `<id>\t<ansi_badge> <name> <detail>` with ANSI colors (`[active]` green, `[current]` cyan, `[exited]` yellow, `[repo]` dim), pluralizing `(1 tab)` vs `(N tabs)`, and replacing `\t`/`\n`/`\r` inside display strings with spaces.
  - `parse_selection_id`: trim trailing newline, split on first `\t`, parse prefix as `usize`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --lib naming && cargo test --lib entries`
Expected: PASS (5 passed, 0 failed).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/naming.rs src/entries.rs
git commit -m "feat: add session naming, deduplication, and fzf wire format"
```

---

### Task 3: Discovery & Floating `fzf` Command Builders

**Files:**
- Create: `src/commands.rs`
- Modify: `src/lib.rs` (export `pub mod commands;`)

**Interfaces:**
- Consumes: `crate::config::Config`.
- Produces:
  - `pub const MAX_CHUNK_BYTES: usize = 60 * 1024;`
  - `pub const PIPE_SELECT_NAME: &str = "zellij-sessionizer:select";`
  - `pub struct ShellCommand { pub program: String, pub args: Vec<String> }`
  - `pub fn chunk_lines_utf8(payload: &str, max_bytes: usize) -> Vec<String>`
  - `pub fn build_scan_command(config: &Config) -> ShellCommand`
  - `pub fn build_fzf_command(config: &Config, payload: &str, token: &str) -> ShellCommand`

- [ ] **Step 1: Write failing tests in `src/commands.rs`**

```rust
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
        // Inline script must not contain the raw payload string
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
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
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

        // Verify only_git_repos=true filters to backend only
        map.insert("only_git_repos".into(), "true".into());
        let git_cfg = Config::from_map(&map, None);
        let git_cmd = build_scan_command(&git_cfg);
        let git_out = Command::new(&git_cmd.program).args(&git_cmd.args).output().unwrap();
        assert!(git_out.status.success());
        let git_lines: Vec<String> = String::from_utf8_lossy(&git_out.stdout)
            .lines()
            .map(|s| s.trim_end_matches('/').to_string())
            .collect();
        assert_eq!(git_lines, vec![expected_backend]);

        let _ = fs::remove_dir_all(&tmp);
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib commands`
Expected: FAIL (module not defined).

- [ ] **Step 3: Implement `src/commands.rs` and export in `src/lib.rs`**

- `chunk_lines_utf8(payload, max_bytes)`: accumulate complete lines into a chunk while `chunk.len() + line.len() <= max_bytes`; if a single line exceeds `max_bytes`, split on valid UTF-8 char boundaries (`floor_char_boundary` / char iteration). Return `vec![String::new()]` if `payload` is empty.
- `build_scan_command(config)`: returns `ShellCommand { program: "sh", args: ["-c", SCRIPT, "_", max_depth, only_git, include_roots, exclude_count, excludes..., roots...] }`.
  - Inline POSIX script expands leading `~` or `~/` on each root against `$HOME`, skips roots where `[ ! -d "$root" ]`, optionally prints `"$root"` when `include_roots=1`.
  - When `only_git=1`: uses `fd --hidden --no-ignore --max-depth $((max_depth + 1)) --glob .git "$root"` (with `--exclude` for non-`.git` excludes) and strips trailing `/.git` (or POSIX `find` fallback searching `-name .git -maxdepth $((max_depth + 1))` and stripping `/.git`).
  - When `only_git=0`: uses `fd --type d --max-depth "$max_depth" --absolute-path` with `--exclude` args (or POSIX `find "$root" -mindepth 1 -maxdepth "$max_depth" -type d` pruning excluded names and hidden dirs).
  - Never uses `eval`; quotes every variable expansion (`"$var"`).
- `build_fzf_command(config, payload, token)`: returns `ShellCommand { program: "sh", args: ["-c", SCRIPT, "_", token, extra_count, extra_args..., chunks...] }`.
  - Inline POSIX script reads `token` and `extra_count`, builds extra args cleanly (avoiding `eval` — e.g. passing chunks via `for` loop into a subshell pipe to `fzf`), runs:
    `fzf --ansi --delimiter="$(printf '\t')" --with-nth=2.. --prompt="sessionizer> " "$@"`
  - On non-empty stdout + exit 0, runs:
    `zellij pipe --name "zellij-sessionizer:select" --args "token=$token" -- "$sel"`
  - Preserves `fzf`'s exit status (so exit `130` on `Esc` or `127` on missing `fzf` propagates to `CommandPaneExited`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --lib commands`
Expected: PASS (3 passed, 0 failed).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/commands.rs
git commit -m "feat: add fd/find discovery and chunked fzf command builders"
```

---

### Task 4: Plugin State Machine

**Files:**
- Create: `src/state.rs`
- Modify: `src/lib.rs` (export `pub mod state;`)

**Interfaces:**
- Consumes: `crate::config::Config`, `crate::entries::{ActiveSession, CandidateEntry, EntryKind, build_entries, format_fzf_lines, parse_selection_id}`, `crate::commands::{ShellCommand, PIPE_SELECT_NAME, build_fzf_command, build_scan_command}`.
- Produces:
  - `pub const SCAN_ROLE: &str = "scan";`
  - `pub const PICKER_ROLE: &str = "fzf-picker";`
  - `pub enum AppEvent { PermissionsResult { granted: bool }, SessionUpdate { active: Vec<ActiveSession>, exited: Vec<String> }, OpenRequested, DirectLaunch, ScanFinished { request_id: u64, stdout: String }, SelectionReceived { token: String, payload: String }, PickerPaneOpened { pane_id: u32 }, CommandPaneExited { pane_id: u32, exit_code: Option<i32>, role: Option<String>, token: Option<String> } }`
  - `pub enum Action { HideSelf, RunScan { command: ShellCommand, request_id: u64 }, OpenFzfPane { command: ShellCommand, token: String }, ClosePane { pane_id: u32 }, SwitchSession { name: String }, SwitchSessionWithCwd { name: String, cwd: String }, LogError { message: String } }`
  - `pub struct SessionizerState`
  - `impl SessionizerState { pub fn new(config: Config) -> Self; pub fn handle(&mut self, event: AppEvent) -> Vec<Action> }`

- [ ] **Step 1: Write failing unit tests in `src/state.rs`**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn test_config() -> Config {
        let mut map = BTreeMap::new();
        map.insert("search_paths".into(), "/home/u/Projects".into());
        Config::from_map(&map, None)
    }

    fn sample_sessions() -> AppEvent {
        AppEvent::SessionUpdate {
            active: vec![
                ActiveSession { name: "Projects".into(), tab_count: 1, is_current: true },
                ActiveSession { name: "backend".into(), tab_count: 2, is_current: false },
            ],
            exited: vec!["old".into()],
        }
    }

    #[test]
    fn cold_start_buffers_open_until_permissions_sessions_and_scan_ready() {
        let mut st = SessionizerState::new(test_config());
        // Open before permissions granted -> buffered, no action yet
        assert!(st.handle(AppEvent::OpenRequested).is_empty());

        // Permissions granted -> immediately kicks off scan
        let actions = st.handle(AppEvent::PermissionsResult { granted: true });
        assert!(matches!(actions.as_slice(), [Action::RunScan { request_id: 1, .. }]));

        // Scan returns BEFORE first SessionUpdate -> still waits for SessionUpdate
        assert!(st
            .handle(AppEvent::ScanFinished {
                request_id: 1,
                stdout: "/home/u/Projects/client\n".into(),
            })
            .is_empty());

        // First SessionUpdate arrives -> now opens fzf pane
        let actions = st.handle(sample_sessions());
        assert!(matches!(actions.as_slice(), [Action::OpenFzfPane { token, .. }] if token == "1"));
    }

    #[test]
    fn direct_launch_hides_self_on_permission_grant_and_when_already_idle() {
        let mut st = SessionizerState::new(test_config());
        assert!(st.handle(AppEvent::DirectLaunch).is_empty());
        let actions = st.handle(AppEvent::PermissionsResult { granted: true });
        assert!(matches!(
            actions.as_slice(),
            [Action::HideSelf, Action::RunScan { request_id: 1, .. }]
        ));

        // Return to Idle via scan + Esc, then DirectLaunch again while permissions already granted
        st.handle(sample_sessions());
        st.handle(AppEvent::ScanFinished { request_id: 1, stdout: String::new() });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 7 });
        st.handle(AppEvent::CommandPaneExited {
            pane_id: 7,
            exit_code: Some(130),
            role: Some(PICKER_ROLE.into()),
            token: Some("1".into()),
        });
        let again = st.handle(AppEvent::DirectLaunch);
        assert!(matches!(
            again.as_slice(),
            [Action::HideSelf, Action::RunScan { request_id: 2, .. }]
        ));
    }

    #[test]
    fn selecting_repo_switches_with_cwd_and_closes_pane() {
        let mut st = SessionizerState::new(test_config());
        st.handle(AppEvent::PermissionsResult { granted: true });
        st.handle(sample_sessions());
        let _ = st.handle(AppEvent::OpenRequested);
        let open_actions = st.handle(AppEvent::ScanFinished {
            request_id: 1,
            stdout: "/home/u/Projects/client\n".into(),
        });
        let token = match &open_actions[0] {
            Action::OpenFzfPane { token, .. } => token.clone(),
            other => panic!("expected OpenFzfPane, got {other:?}"),
        };
        st.handle(AppEvent::PickerPaneOpened { pane_id: 99 });

        // Duplicate open while picker is open is ignored
        assert!(st.handle(AppEvent::OpenRequested).is_empty());

        // Wrong token is ignored
        assert!(st
            .handle(AppEvent::SelectionReceived {
                token: "wrong".into(),
                payload: "3\t[repo] client".into(),
            })
            .is_empty());

        // Entries order: 0=backend (active), 1=Projects (current), 2=old (exited), 3=client (repo)
        let actions = st.handle(AppEvent::SelectionReceived {
            token,
            payload: "3\t[repo] client".into(),
        });
        assert!(matches!(
            actions.as_slice(),
            [
                Action::ClosePane { pane_id: 99 },
                Action::SwitchSessionWithCwd { name, cwd }
            ] if name == "client" && cwd == "/home/u/Projects/client"
        ));
    }

    #[test]
    fn selecting_active_or_current_session_switches_or_noops() {
        let mut st = SessionizerState::new(test_config());
        st.handle(AppEvent::PermissionsResult { granted: true });
        st.handle(sample_sessions());

        // Pick active session (id 0 = backend)
        st.handle(AppEvent::OpenRequested);
        st.handle(AppEvent::ScanFinished { request_id: 1, stdout: String::new() });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 10 });
        let actions = st.handle(AppEvent::SelectionReceived {
            token: "1".into(),
            payload: "0\t[active] backend".into(),
        });
        assert!(matches!(
            actions.as_slice(),
            [Action::ClosePane { pane_id: 10 }, Action::SwitchSession { name }] if name == "backend"
        ));

        // Pick current session (id 1 = Projects) -> closes pane, no SwitchSession
        st.handle(AppEvent::OpenRequested);
        st.handle(AppEvent::ScanFinished { request_id: 2, stdout: String::new() });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 11 });
        let actions = st.handle(AppEvent::SelectionReceived {
            token: "2".into(),
            payload: "1\t[current] Projects".into(),
        });
        assert!(matches!(actions.as_slice(), [Action::ClosePane { pane_id: 11 }]));
    }

    #[test]
    fn esc_cancel_and_missing_fzf_close_pane_and_return_to_idle() {
        let mut st = SessionizerState::new(test_config());
        st.handle(AppEvent::PermissionsResult { granted: true });
        st.handle(sample_sessions());
        st.handle(AppEvent::OpenRequested);
        st.handle(AppEvent::ScanFinished { request_id: 1, stdout: String::new() });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 55 });

        // Esc in fzf exits with 130
        let actions = st.handle(AppEvent::CommandPaneExited {
            pane_id: 55,
            exit_code: Some(130),
            role: Some(PICKER_ROLE.into()),
            token: Some("1".into()),
        });
        assert!(matches!(actions.as_slice(), [Action::ClosePane { pane_id: 55 }]));

        // Returned to Idle -> can open again
        let next = st.handle(AppEvent::OpenRequested);
        assert!(matches!(next.as_slice(), [Action::RunScan { request_id: 2, .. }]));

        // Simulate exit 127 (fzf missing) -> logs error and closes pane
        st.handle(AppEvent::ScanFinished { request_id: 2, stdout: String::new() });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 56 });
        let actions = st.handle(AppEvent::CommandPaneExited {
            pane_id: 56,
            exit_code: Some(127),
            role: Some(PICKER_ROLE.into()),
            token: Some("2".into()),
        });
        assert!(matches!(
            actions.as_slice(),
            [Action::LogError { .. }, Action::ClosePane { pane_id: 56 }]
        ));
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib state`
Expected: FAIL (module not defined).

- [ ] **Step 3: Implement `SessionizerState` in `src/state.rs` and export in `src/lib.rs`**

Track internal phase (`AwaitingPermissions`, `Idle`, `Scanning { request_id, scan_paths: Option<Vec<String>> }`, `PickerOpen { pane_id: Option<u32>, token: String, entries: Vec<CandidateEntry> }`), `has_session_update: bool`, `pending_open: bool`, `direct_launch: bool`, `next_request_id: u64`, `next_token: u64`, plus latest `active_sessions` and `exited_sessions`.
- Ignore `ScanFinished` whose `request_id` does not match the active `Scanning` phase.
- In `Scanning`, only transition to `PickerOpen` once BOTH `scan_paths.is_some()` AND `has_session_update`.
- In `PickerOpen`:
  - `SelectionReceived` with matching `token`: parse entry ID via `parse_selection_id`, emit `ClosePane` (if `pane_id` known), emit `SwitchSession` (active non-current or exited) or `SwitchSessionWithCwd` (repo), transition to `Idle`.
  - `CommandPaneExited` matching active `pane_id` or (`role == PICKER_ROLE` and `token == active_token`): if `exit_code == Some(127)` emit `LogError`, emit `ClosePane { pane_id }`, transition to `Idle`.
  - Also close any late `CommandPaneExited` whose `role == PICKER_ROLE` even if already transitioned to `Idle` (for safety if `SelectionReceived` ran before pane exit notification — avoid double-closing by tracking `last_closed_pane_id: Option<u32>`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --lib state`
Expected: PASS (5 passed, 0 failed).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/state.rs
git commit -m "feat: add pure plugin state machine with cold-start and pane lifecycle handling"
```

---

### Task 5: `zellij-tile` WASM Adapter, Build & Documentation

**Files:**
- Create: `src/main.rs`
- Create: `README.md`

**Interfaces:**
- Consumes: `zellij_sessionizer::config::{Config, Dimension}`, `zellij_sessionizer::entries::ActiveSession`, `zellij_sessionizer::commands::PIPE_SELECT_NAME`, `zellij_sessionizer::state::{Action, AppEvent, PICKER_ROLE, SCAN_ROLE, SessionizerState}`.
- Produces: compiled WASM plugin at `target/wasm32-wasip1/release/zellij-sessionizer.wasm` and user-facing `README.md`.

- [ ] **Step 1: Ensure `wasm32-wasip1` Rust target is installed**

Run: `rustup target add wasm32-wasip1`
Expected: target installed (or already up to date).

- [ ] **Step 2: Implement `src/main.rs` (`ZellijPlugin` adapter)**

Implement `#[derive(Default)] struct Plugin { state: Option<SessionizerState>, config: Option<Config> }` with `register_plugin!(Plugin);`:
- `load(&mut self, configuration: BTreeMap<String, String>)`:
  - Read `initial_cwd` via `get_plugin_ids().initial_cwd`.
  - Build `Config::from_map(&configuration, Some(&initial_cwd))` and `SessionizerState::new(config.clone())`.
  - Request permissions: `PermissionType::ReadApplicationState`, `PermissionType::ChangeApplicationState`, `PermissionType::RunCommands`.
  - Subscribe to: `EventType::PermissionRequestResult`, `EventType::SessionUpdate`, `EventType::RunCommandResult`, `EventType::CommandPaneExited`.
- `pipe(&mut self, pipe_message: PipeMessage) -> bool`:
  - If `pipe_message.name == "open"`, dispatch `AppEvent::OpenRequested`.
  - If `pipe_message.name == PIPE_SELECT_NAME`, extract `token` from `pipe_message.args` and `payload` from `pipe_message.payload`, dispatch `AppEvent::SelectionReceived`.
  - Execute returned `Action`s; return `false`.
- `update(&mut self, event: Event) -> bool`:
  - `Event::PermissionRequestResult(status)`: dispatch `AppEvent::PermissionsResult { granted: status == PermissionStatus::Granted }`.
  - In `render(&mut self, rows: usize, cols: usize)`: if `rows > 0 && cols > 0`, dispatch `AppEvent::DirectLaunch` and execute resulting actions (handles both initial and repeated `LaunchOrFocusPlugin` invocations without firing under hidden `load_plugins` background loading, and is a no-op during `Scanning`/`PickerOpen`).
  - `Event::SessionUpdate(sessions, resurrectable)`: map `sessions` to `Vec<ActiveSession>` (`name`, `tabs.len()`, `is_current_session`) and `resurrectable` to `Vec<String>` (first tuple element), dispatch `AppEvent::SessionUpdate`.
  - `Event::RunCommandResult(_exit_code, stdout, _stderr, context)`: if `context.get("role") == Some(&SCAN_ROLE.to_string())`, parse `request_id` and dispatch `AppEvent::ScanFinished`.
  - `Event::CommandPaneExited(pane_id, exit_code, context)`: extract `pane_id` (`u32`) and `role`/`token` from `context`, dispatch `AppEvent::CommandPaneExited`.
  - Execute returned `Action`s; return `false`.
- Action executor `execute_actions(&mut self, actions: Vec<Action>)`:
  - `Action::HideSelf` -> `hide_self()`
  - `Action::RunScan { command, request_id }` -> build `cmd_refs: Vec<&str>` with `[command.program, command.args...]`, context `{ "role": SCAN_ROLE, "request_id": request_id.to_string() }`, call `run_command(&cmd_refs, context)`.
  - `Action::OpenFzfPane { command, token }` -> build `CommandToRun` (`path: PathBuf::from(command.program)`, `args: command.args`, `cwd: None`, `..Default::default()`), build centered `FloatingPaneCoordinates` from `config.floating_width` / `config.floating_height`, context `{ "role": PICKER_ROLE, "token": token }`, call `open_command_pane_floating(...)`; if `Some(PaneId::Terminal(id))` is returned, immediately dispatch `AppEvent::PickerPaneOpened { pane_id: id }`.
  - `Action::ClosePane { pane_id }` -> `close_terminal_pane(pane_id)`.
  - `Action::SwitchSession { name }` -> `switch_session(Some(&name))`.
  - `Action::SwitchSessionWithCwd { name, cwd }` -> `switch_session_with_cwd(Some(&name), Some(PathBuf::from(cwd)))`.
  - `Action::LogError { message }` -> `eprintln!("[zellij-sessionizer] {message}")`.
- Verify exact `zellij-tile 0.46.1` field names (`FloatingPaneCoordinates`, `CommandToRun`, `CommandPaneExited`, `switch_session`) against compiler errors during `cargo check --target wasm32-wasip1`.

- [ ] **Step 3: Write `README.md`**

Document:
- Prerequisites (`zellij >= 0.46`, `fzf`, optional `fd`, Rust `wasm32-wasip1` target).
- Build & install commands (`cargo build --target wasm32-wasip1 --release`, copying `target/wasm32-wasip1/release/zellij-sessionizer.wasm` to `~/.config/zellij/plugins/zellij-sessionizer.wasm`).
- Exact `config.kdl` snippet (`plugins`, `load_plugins`, `keybinds` with `MessagePlugin`, plus `LaunchOrFocusPlugin` alternative).
- Configuration options table matching the spec (`search_paths`, `max_depth`, `only_git_repos`, `exclude`, `include_roots`, `fzf_args`, `floating_width`, `floating_height`).

- [ ] **Step 4: Verify full test suite and WASM release build**

Run: `cargo test && cargo build --target wasm32-wasip1 --release && ls -lh target/wasm32-wasip1/release/zellij-sessionizer.wasm`
Expected: All unit & integration tests PASS, zero warnings, `zellij-sessionizer.wasm` artifact produced.

- [ ] **Step 5: Commit**

```bash
git add src/main.rs README.md
git commit -m "feat: wire zellij-tile WASM plugin adapter and add setup documentation"
```
