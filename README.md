# zellij-sessionizer

A single-binary Zellij (`>= 0.46`) WASM plugin inspired by ThePrimeagen's `tmux-sessionizer`.

Press one hotkey to open your real `fzf` binary in a floating Zellij pane combining:
- **Active sessions** (e.g. your running `Projects` services layout session)
- **Resurrectable (exited) sessions**
- **Discovered project directories** under your configured search roots

Selecting an existing session switches straight to it. Selecting a repo without an active session creates a clean, blank Zellij session rooted in that repository's folder so each project gets its own isolated tab bar without interfering with other repos or running service layouts.

## Prerequisites

- `zellij` `>= 0.46.1`
- `fzf` on `PATH`
- `fd` on `PATH` (optional — automatically falls back to POSIX `find`)
- Rust toolchain with the `wasm32-wasip1` target (for building from source)

## Build & Install

```bash
rustup target add wasm32-wasip1
cargo build --target wasm32-wasip1 --release

mkdir -p ~/.config/zellij/plugins
cp target/wasm32-wasip1/release/zellij-sessionizer.wasm ~/.config/zellij/plugins/
```

## Zellij Configuration

Add the following to `~/.config/zellij/config.kdl`:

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

On first load, grant the plugin's requested permissions (`ReadApplicationState`, `ChangeApplicationState`, `RunCommands`). Zellij caches the approval across future sessions.

### Alternative: On-demand loading without `load_plugins`

If you prefer not to pre-load the plugin in the background, you can bind `LaunchOrFocusPlugin` instead:

```kdl
keybinds {
    shared_except "locked" {
        bind "Ctrl f" {
            LaunchOrFocusPlugin "sessionizer" {
                floating true
                move_to_focused_tab true
            }
        }
    }
}
```

## Configuration Options

All options are placed inside the `sessionizer` plugin block in `config.kdl`:

| Option | Default | Description |
|--------|---------|-------------|
| `search_paths` | *(session initial CWD)* | Colon (`:`) or comma (`,`) separated list of root directories to scan. Supports leading `~`. |
| `max_depth` | `"1"` | Maximum directory depth under each root (`"1"` matches direct children such as `~/Projects/backend`). |
| `only_git_repos` | `"false"` | Set `"true"` to only include directories containing `.git` (supports worktrees). |
| `exclude` | `".git,node_modules,target,dist,build"` | Comma-separated directory names excluded from discovery. |
| `include_roots` | `"false"` | Set `"true"` to also include the `search_paths` roots themselves as repo entries. |
| `fzf_args` | `""` | Extra flags appended to `fzf` (e.g. `"--reverse --border=rounded"`). `FZF_DEFAULT_OPTS` always applies. |
| `floating_width` | `"80%"` | Floating `fzf` pane width (percentage `"10%"`–`"100%"` or cell count). |
| `floating_height` | `"70%"` | Floating `fzf` pane height (percentage `"10%"`–`"100%"` or cell count). |

## Testing

```bash
cargo test
```
