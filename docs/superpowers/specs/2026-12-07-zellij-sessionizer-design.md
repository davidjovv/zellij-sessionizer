# Zellij Sessionizer Design

## Intent & Why

Working across multiple repositories in a single workspace (for example, a `Projects` directory containing ~5 microservice repos plus a long-running services layout) leads to tab overload when every repo shares one Zellij session. Switching between repos turns into hunting across tabs that all bleed into each other.

`zellij-sessionizer` solves this by treating each project/repository as its own Zellij session ("group") while keeping existing sessions (such as the `Projects` services layout running microservices as panes) alive and untouched in the background. A single global hotkey opens the user's real `fzf` binary in a floating pane listing active sessions, resurrectable sessions, and discovered project folders. Picking an existing session switches directly to it; picking a repo without an active session opens a blank Zellij session rooted in that repo's directory. Each repo gets its own isolated tab bar, and jumping between `Projects` (services), `backend`, `client`, and other repos takes one fuzzy search.

## Goals, Non-Goals, and Anti-Goals

### Goals
- **One session per project:** Map each repo to an isolated Zellij session so tabs in `client` never interfere with tabs in `backend`, and the `Projects` services session stays running undisturbed.
- **Real `fzf` UX:** Launch the user's installed `fzf` binary inside a floating Zellij pane, preserving their `FZF_DEFAULT_OPTS`, colors, keybindings, and optional preview flags.
- **Unified candidate list:** Present active sessions, resurrectable (exited) sessions, and discovered project directories in a single deduplicated `fzf` list.
- **Blank sessions for new repos:** Creating a session for a repo with no existing session starts a clean, blank Zellij session rooted in that repo's directory (no custom project layout injected).
- **Single-binary install:** Ship as one self-contained `.wasm` plugin configured in `config.kdl` — no separate external shell scripts to install or keep in sync.
- **Clean pane lifecycle:** Closing `fzf` via selection (`Enter`) or cancellation (`Esc` / `Ctrl+c`) always closes the floating pane cleanly with no leftover panes.

### Non-Goals
- Custom tab-bar replacement or fake tab groups inside a single Zellij session.
- Per-repo layout automation, layout pickers, or automatic command execution inside newly created repo sessions.
- Built-in in-WASM fuzzy matcher UI (explicitly replaced by launching real `fzf`).
- Cross-platform Windows support (targets Linux/macOS POSIX shell + Zellij environment).

### Anti-Goals
- Never disturb or overwrite the user's existing running sessions or layouts (especially the `Projects` services layout).
- Never spawn nested Zellij sessions inside panes (always switch via Zellij's native session-switching plugin API).
- Never trap directory discovery inside the current session's working directory (switching from `Projects` into `Projects/backend` must still discover sibling `Projects/client`).
- Never pass raw user paths through unescaped shell interpolation (must be immune to spaces, quotes, and special characters in directory or session names).

## Constraints

- **Target runtime:** Zellij `0.46.1` (`zellij-tile = "0.46.1"`), compiled to `wasm32-wasip1`.
- **Host dependencies:** Requires `fzf` on `PATH` (verified at `/usr/bin/fzf`) and `sh` + `zellij` CLI in the session environment. Uses `fd` if available (verified at `/usr/bin/fd`) with POSIX `find` fallback.
- **WASI sandbox limits:** WASM plugins cannot host an interactive TTY inside their own tile, cannot write to host `/tmp`, and have `/host` scoped to the session's initial CWD. Directory scanning therefore runs via `run_command`, interactive fuzzy picking runs via `open_command_pane_floating`, and selection returns via `zellij pipe`.
- **Permissions:** Requires `ReadApplicationState`, `ChangeApplicationState`, and `RunCommands` (granted once by the user and cached by Zellij).

## Approaches

We evaluated three architectural options (after dropping pure WASI `/host` filesystem scanning, which breaks as soon as the user switches into `Projects/backend` because `/host` scopes to `backend` and hides sibling repos like `client`):

1. **Pure in-WASM floating plugin (`nucleo-matcher`):** Single `.wasm` binary rendering its own fuzzy UI inside a plugin pane. Instant startup and zero `fzf` dependency, but cannot use the literal `fzf` binary or user's `fzf` config/keybindings/previews.
2. **Hybrid plugin + external shell script:** A floating command pane runs a standalone shell script (`zellij list-sessions` + `fd` -> `fzf`) and pipes the result to a minimal `.wasm` plugin. Uses real `fzf`, but requires installing and maintaining two separate artifacts and duplicates session discovery in shell.
3. **Single `.wasm` plugin spawning real `fzf` in a floating pane (Selected — A2):** One `.wasm` binary tracks live/resurrectable sessions via `SessionUpdate`, scans configured project roots via `run_command` (`fd`/`find`), launches real `fzf` via `open_command_pane_floating`, receives the chosen entry over `zellij pipe`, and calls `switch_session_with_cwd`.

**Why A2 was chosen:** The user explicitly requested literal `fzf` while keeping the simplicity of a single Zellij plugin. A2 preserves full `fzf` fidelity (`FZF_DEFAULT_OPTS`, keybindings, previews) while keeping live Zellij session metadata, deduplication, and installation consolidated in one `.wasm` artifact.

## Design

### 1. Triggering & Zellij Configuration

The plugin is designed primarily as a background plugin pre-loaded in every session via `load_plugins` and triggered by a global keybind via `MessagePlugin`:

```kdl
plugins {
    sessionizer location="file:~/.config/zellij/plugins/zellij-sessionizer.wasm" {
        search_paths "~/Projects"
        max_depth "1"
    }
}

load_plugins {
    sessionizer
}

keybinds {
    shared_except "locked" {
        bind "Ctrl f" {
            MessagePlugin "sessionizer" {
                name "open"
            }
        }
    }
}
```

**Fallback trigger (`LaunchOrFocusPlugin`):** *(Designer's call)* If the user invokes the plugin via `LaunchOrFocusPlugin` instead of `load_plugins` + `MessagePlugin`, the plugin detects direct launch without a pipe message, waits for permission grant + initial state, calls `hide_self()`, and opens the floating `fzf` pane so both binding styles work seamlessly.

### 2. Configuration Options

All options are read from Zellij's plugin `configuration: BTreeMap<String, String>` in `load()`:

| Key | Default | Description |
|-----|---------|-------------|
| `search_paths` | *(current session initial CWD)* | Colon-separated (`:`) or comma-separated list of root directories to scan. Supports leading `~` (expanded via `$HOME` in the host scan command). |
| `max_depth` | `"1"` | Maximum directory depth under each search root. Depth `1` matches direct children (e.g., `~/Projects/backend`, `~/Projects/client`). |
| `only_git_repos` | `"false"` | When `"true"`, only include directories containing a `.git` entry (file or directory, supporting worktrees). |
| `exclude` | `".git,node_modules,target,dist,build"` | Comma-separated directory names excluded from discovery. |
| `include_roots` | `"false"` | When `"true"`, also include the `search_paths` root folders themselves as repo candidates. |
| `fzf_args` | `""` | Optional extra flags appended to the `fzf` invocation (split with shell-style word parsing or passed safely; user's `FZF_DEFAULT_OPTS` always applies). |
| `floating_width` | `"80%"` | Floating `fzf` pane width (percentage or cell count). |
| `floating_height` | `"70%"` | Floating `fzf` pane height (percentage or cell count). |

*(Designer's call: default `max_depth = "1"` and `only_git_repos = "false"` match the `Projects/` layout with sibling repo folders out of the box without hiding non-git folders, while supporting deeper hierarchies and git-only filtering via config.)*

### 3. Discovery & Session Merging

#### Data Sources
1. **Sessions (`Event::SessionUpdate`):**
   - Active sessions (`Vec<SessionInfo>`): captures session `name`, `is_current_session`, and tab count (`tabs.len()`).
   - Resurrectable (exited) sessions (`Vec<(String, Duration)>`): captures session `name`.
2. **Project Directories (`run_command`):**
   - Triggered on each `open` request so newly created or cloned repos appear immediately without restarting Zellij.
   - Runs a POSIX `sh -c` command that expands `~` against `$HOME` for each configured root, runs `fd` if present on `PATH` (falling back to `find`), filters hidden/excluded directories (or `.git` markers when `only_git_repos` is enabled), and prints one absolute canonical directory path per line to stdout.
   - Context map carries `role = "scan"` and `request_id = "<n>"` so stale scan responses are ignored.

#### Session Naming & Collision Handling
*(Designer's call)*
- Each discovered directory path derives a session name from its basename, sanitized to characters safe for Zellij session names (alphanumeric, `-`, `_`; replacing `.`, spaces, and other punctuation with `-`, trimming leading/trailing `-`).
- If two discovered directories from different roots produce the same sanitized basename (e.g. `~/work/api` and `~/personal/api`), both are disambiguated by prefixing their parent directory name (`work-api`, `personal-api`). If still colliding, append a numeric suffix (`-2`, `-3`).

#### Deduplication & Ordering
- If a discovered directory's derived session name matches an existing active or resurrectable session, they merge into **one entry** preserving the existing session's status and name (no duplicate rows).
- Entries are ordered in `fzf` as:
  1. Active sessions (non-current sessions first, sorted alphabetically; current session last among active sessions so switching away is one `Enter` away).
  2. Resurrectable (exited) sessions (sorted alphabetically).
  3. Unopened discovered repo directories (sorted alphabetically).
- Each entry is assigned a stable per-invocation integer ID (`0`, `1`, `2`, ...) stored in the plugin's `pending_entries` table for the active picker invocation.

### 4. Floating `fzf` Invocation & Pipe Protocol

#### Wire Format to `fzf`
Each candidate line fed to `fzf` uses a tab-delimited format:
```text
<entry_id>\t<ansi_badge> <name> <optional_detail>
```
Examples:
- `0\t[active]  Projects         (1 tab)` *(colored green)*
- `1\t[active]  client           (2 tabs)` *(colored green)*
- `2\t[current] backend          (3 tabs)` *(colored cyan)*
- `3\t[exited]  billing` *(colored yellow)*
- `4\t[repo]    gateway          ~/Projects/gateway` *(dim/default)*

`fzf` runs with:
- `--ansi` (renders status badges cleanly)
- `--delimiter=\t`
- `--with-nth=2..` (hides `<entry_id>` from display and fuzzy matching while preserving it in `fzf`'s stdout)
- `--prompt=sessionizer> `
- Any configured `fzf_args`

#### Safe Payload Delivery (No Temp Files, No Shell Injection)
Because WASI cannot write to host `/tmp`, the plugin passes the candidate list via positional arguments to `sh -c`:
- Arguments: `sh -c '<inline_script>' _ <token> <fzf_extra_args_count> [fzf_extra_args...] <payload_chunk_1> [payload_chunk_2 ...]`
- Candidate lines are joined with `\n` and chunked into ≤60 KiB UTF-8 chunks so large workspaces stay well below Linux's per-argument `MAX_ARG_STRLEN` (128 KiB).
- Inline POSIX shell script:
  1. Shifts out `token` and optional extra `fzf` arguments cleanly into a positional array or loops over chunks without `eval`.
  2. Pipes the concatenated chunks into `fzf`.
  3. If `fzf` exits 0 and selection is non-empty, executes:
     `zellij pipe --name "zellij-sessionizer:select" --args "token=$token" -- "$sel"`
  4. Exits with `fzf`'s status (0 on select, 130 on Esc/Ctrl+c).
- **Zero shell injection:** Paths and session names are never interpolated into shell code; they only travel as literal positional parameters and pipe payload.

#### Floating Pane Coordinates
Centered floating pane via `open_command_pane_floating(cmd, Some(coords), context)` where `context` sets `role = "fzf-picker"` and `token = "<nonce>"`. Default placement: `x = 10%`, `y = 15%`, `width = floating_width`, `height = floating_height`.

### 5. Selection Handling & Session Switching

When `pipe(&mut self, pipe_message: PipeMessage)` receives `name == "zellij-sessionizer:select"`:
1. Validate `pipe_message.args.get("token")` matches the currently active picker `nonce` (prevents stale/duplicate messages).
2. Extract `<entry_id>` from before the first `\t` in `pipe_message.payload`.
3. Look up the entry in `pending_entries`.
4. Close the active floating `fzf` pane (`close_terminal_pane(pane_id)` if still open) and clear picker state.
5. Perform the session switch:
   - **Active or resurrectable session:** Call `switch_session(Some(&entry.session_name))`. If `entry.is_current`, do nothing (simply close the picker).
   - **Unopened repo directory:** Call `switch_session_with_cwd(Some(&entry.session_name), Some(entry.path.clone()))`. This creates a brand-new blank Zellij session rooted in that repo's directory using the user's normal Zellij bars and no custom project layout.

*(Designer's call: Using `switch_session_with_cwd` rather than forcing `LayoutInfo::BuiltIn("default")` opens a blank single-pane session while preserving the user's preferred Zellij bar setup such as `compact` or custom status bars. If the user's `config.kdl` sets a non-blank global `default_layout`, they should not set the services layout as `default_layout` — it's launched explicitly with `-l` as they described.)*

### 6. State Machine & Edge Cases

Plugin state transitions:
- **`AwaitingPermissions`:** On `load()`, call `request_permission(&[ReadApplicationState, ChangeApplicationState, RunCommands])` and subscribe to `[PermissionRequestResult, SessionUpdate, RunCommandResult, CommandPaneExited]`. Buffer any `open` pipe message received before permissions are granted.
- **`Idle`:** Permissions granted; keeps `active_sessions` and `resurrectable_sessions` continuously updated from `SessionUpdate`.
- **`Scanning { request_id }`:** `open` received; `run_command` scan in flight. Another `open` while scanning is a no-op. If `SessionUpdate` has not yet arrived (cold start without `load_plugins`), wait until both the scan and first `SessionUpdate` have arrived before opening `fzf`.
- **`PickerOpen { pane_id, nonce, entries }`:** Floating `fzf` pane is visible.
  - On `zellij-sessionizer:select` with matching `nonce`: close pane, switch session, return to `Idle`.
  - On `Event::CommandPaneExited(pane_id, exit_code, context)` matching active picker: call `close_terminal_pane(pane_id)` (so `Esc` / `Ctrl+c` leaves zero lingering exited panes), clear state, return to `Idle`.
  - On `open` while `PickerOpen`: ignore (do not spawn duplicate `fzf` panes).

#### Error Handling
- **`fzf` missing or scan command fails:** If `fd` is missing, automatically fall back to `find`. If `search_paths` has a non-existent folder, skip it gracefully without failing other valid roots. If the floating `fzf` command exits with `127` (command not found), clear state and log an error to stderr (`eprintln!`).
- **Empty candidate list:** Still open `fzf` if at least one session exists (which is always true inside Zellij because the current session exists); never panic on empty discovery output.

### 7. Code Architecture & Testing

Structure the crate so all non-WASM logic is pure Rust and unit-tested natively with `cargo test`:
- `src/config.rs`: KDL plugin configuration parsing, defaults, `search_paths` parsing, `fzf_args` tokenization.
- `src/naming.rs`: Session name sanitization and multi-root collision disambiguation.
- `src/entries.rs`: Merging `SessionUpdate` data with discovered paths, deduplication, ordering, and `fzf` wire-format rendering/parsing.
- `src/commands.rs`: Building the `fd`/`find` discovery command and the chunked `sh -c` `fzf` floating-pane command.
- `src/state.rs`: Pure state machine transitions (`Action` enum emitted for Zellij side effects like `RunScan`, `OpenFzfPane`, `ClosePane`, `SwitchSession`, `HideSelf`).
- `src/main.rs`: Thin `ZellijPlugin` adapter translating Zellij events into `state.rs` and executing emitted `Action`s via `zellij-tile` shims.

Verification requires:
- `cargo test` (native host target) covering config parsing, naming/disambiguation, deduplication/ordering, chunked command building, selection parsing, and state machine transitions (cold start, Esc cancel, select active, select repo, duplicate open, stale token).
- `cargo build --target wasm32-wasip1 --release` producing `target/wasm32-wasip1/release/zellij-sessionizer.wasm`.
- Smoke check / manual setup instructions in `README.md` showing exact `config.kdl` snippet and installation command.

## What's Left to the Builder

- Exact ANSI color palette and column alignment formatting for the `fzf` display rows.
- Exact `fd` / `find` flag composition for `max_depth`, `exclude`, and `only_git_repos` (including symlink handling and trailing-slash normalization).
- Exact shell-word parser implementation for `fzf_args` (lightweight custom parser vs small pure-Rust crate like `shell-words`).
- Exact `zellij-tile 0.46.1` struct field/constructor names (e.g., `FloatingPaneCoordinates`, `CommandToRun`, `PaneId` unpacking in `CommandPaneExited` / `close_terminal_pane`) verified directly against `zellij-tile = "0.46.1"` docs/compiler during implementation.
- Exact `README.md` layout and optional `Makefile`/install helper script.
