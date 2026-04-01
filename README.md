# ScriptGuard

[![Version](https://img.shields.io/badge/version-0.1.0-c9b896?style=for-the-badge)](https://github.com/YoRHa-Agents/ScriptGuard)
[![CI](https://img.shields.io/github/actions/workflow/status/YoRHa-Agents/ScriptGuard/ci.yml?branch=main&label=CI&style=for-the-badge)](https://github.com/YoRHa-Agents/ScriptGuard/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/YoRHa-Agents/ScriptGuard?style=for-the-badge)](LICENSE)
[![Operations Site](https://img.shields.io/badge/pages-operations%20site-5c4a2e?style=for-the-badge)](https://yorha-agents.github.io/ScriptGuard/)

```text
+--------------------------------------------------------------+
| SG // ScriptGuard                                            |
| YoRHa Tactical Wrapper Preservation System                   |
| Maintain the wrapper. Survive the update cycle.              |
+--------------------------------------------------------------+
```

> *"Everything that lives is designed to end."*
> *-- But your wrapper scripts do not have to end with the next auto-update.*

ScriptGuard is a Rust daemon that monitors agent and developer CLI executables, detects when upstream self-updaters overwrite your local wrapper, and automatically restores the state you intended to keep.

## [QUICK NAVIGATION]

- [Operations Site](https://yorha-agents.github.io/ScriptGuard/)
- [Demo UI](https://yorha-agents.github.io/ScriptGuard/demo/)
- [User Guide (EN)](docs/user-guide/en/index.md)
- [User Guide (ZH)](docs/user-guide/zh/index.md)
- [Architecture (EN)](docs/design/en/architecture.md)
- [Architecture (ZH)](docs/design/zh/architecture.md)
- [Research Notes](docs/research/en/01_file_watch_and_guard.md)

## [OPERATIONS SUMMARY]

ScriptGuard exists for one reason: self-updating tools overwrite the exact binary path your editor, plugin, or automation expects, and that destroys local wrapper scripts that inject secrets, flags, or environment variables.

Instead of asking you to move the wrapper somewhere else, ScriptGuard keeps control of the original path:

1. It relocates the real executable into a managed store.
2. It places your wrapper at the original path.
3. It watches that path for changes.
4. It restores the wrapper when an upstream update replaces it.

The result is operational continuity. IDE integrations still find the tool where they expect it, and your wrapper logic survives upstream churn.

## [DIRECTIVE 01] Threat Model

If you wrap a tool like `claude` or `cursor` directly:

```bash
mv ~/.local/bin/claude ~/.local/bin/claude.orig
cat > ~/.local/bin/claude << 'EOF'
#!/bin/bash
export ANTHROPIC_API_KEY="sk-ant-..."
exec ~/.local/bin/claude.orig "$@"
EOF
chmod +x ~/.local/bin/claude
```

...the next self-update usually overwrites `~/.local/bin/claude` and removes your wrapper.

Common workarounds fail for predictable reasons:

| Approach | Failure Mode |
|----------|--------------|
| Alternate wrapper earlier in `PATH` | Editors and plugins often call the original absolute path |
| Symlink chains | Fragile when installers replace targets in-place |
| Shell aliases | Invisible to non-interactive processes |
| `direnv` / `.envrc` | Only effective in the shell contexts that load them |

## [DIRECTIVE 02] Restoration Model

ScriptGuard uses a redirect-and-restore workflow:

1. **Redirect**: move the original binary into `~/.local/share/scriptguard/originals/`
2. **Replace**: deploy a managed wrapper at the original path
3. **Watch**: monitor the parent directory and perform periodic BLAKE3 verification
4. **Restore**: atomically re-deploy the wrapper if upstream replaces it

```text
Original Path -> Redirected Original Store -> Managed Wrapper -> Watch -> Detect -> Restore
```

## [CAPABILITY SURFACE]

| Capability | Function |
|------------|----------|
| **Redirect Mode** | Preserve a real binary elsewhere and leave a wrapper at the original path |
| **Prepend / Append / Replace** | Inject or replace text content for script and config files |
| **Content-Addressable Storage** | Version file states by BLAKE3 hash with deduplication |
| **Atomic Restore Path** | Use temp-write + rename to avoid partial states |
| **Version History** | Maintain snapshots and allow rollback workflows |
| **Retention Policies** | Manual, periodic, and threshold pruning modes |
| **Web Surface** | Axum-backed status and rule APIs plus a NieR-themed demo UI |
| **Service Integration** | systemd user service on Linux, LaunchAgent on macOS |
| **Config Migration** | Upgrade legacy config layouts to schema version 3 |
| **Export / Import** | Move configuration state between machines |
| **Secret References** | Resolve `env://`, `keyring://`, and keyring shell-style references |
| **Cross-Platform Runtime** | Linux x86_64, Linux aarch64, macOS aarch64 |

## [INSTALLATION]

### Quick Install

```bash
curl -fsSL https://raw.githubusercontent.com/YoRHa-Agents/ScriptGuard/main/install.sh | bash
```

### Build From Source

```bash
git clone https://github.com/YoRHa-Agents/ScriptGuard.git
cd ScriptGuard
cargo install --path .
```

### Homebrew

```bash
brew install YoRHa-Agents/tap/scriptguard
```

## [FAST DEPLOYMENT]

### 1. Create The Config

```bash
mkdir -p ~/.config/scriptguard
cat > ~/.config/scriptguard/config.toml << 'TOML'
version = 3

[global]
log_level = "info"
data_dir = "~/.local/share/scriptguard"
original_store = "~/.local/share/scriptguard/originals"
max_versions = 50
hash_check_interval = 60
debounce_ms = 500

[global.retention]
mode = "periodic"
prune_interval_secs = 86400
keep_versions = 50
keep_days = 90
protect_manual_backups = true

[web]
enabled = true
bind = "127.0.0.1"
port = 9876

[[guard]]
name = "claude-cli"
path = "~/.local/bin/claude"
enabled = true
method = "redirect"
wrapper = """
#!/bin/bash
export ANTHROPIC_API_KEY="your-api-key-here"
export CLAUDE_CODE_USE_BEDROCK=1
exec {{original}} "$@"
"""

[secrets]
backend = "env"
TOML
```

### 2. Validate And Run

```bash
scriptguard check
scriptguard run
```

To install a persistent user-level service instead:

```bash
scriptguard install-service
```

### 3. Verify Recovery

```bash
ls -la ~/.local/bin/claude
ls -la ~/.local/share/scriptguard/originals/

echo "upstream binary v2" > ~/.local/bin/claude
sleep 2
cat ~/.local/bin/claude
```

If ScriptGuard is active, the wrapper returns after the overwrite event.

## [CONFIGURATION SURFACE]

Each `[[guard]]` block describes one protected target:

```toml
[[guard]]
name = "claude-cli"
path = "~/.local/bin/claude"
enabled = true
method = "redirect"
wrapper = """
#!/bin/bash
export ANTHROPIC_API_KEY="$(keyring://scriptguard/anthropic_api_key)"
exec {{original}} "$@"
"""
# post_restore_cmd = "chmod +x ~/.local/bin/claude"
```

### Managed fields

- `name`: unique rule identifier
- `path`: file to protect
- `enabled`: rule activation flag
- `method`: `redirect`, `prepend`, `append`, or `replace`
- `wrapper`: required for `redirect`
- `content`: required for `prepend`, `append`, and `replace`
- `post_restore_cmd`: optional command executed after restore

### Injection modes

| Method | Operational behavior | Best fit |
|--------|----------------------|----------|
| `redirect` | Move original aside, deploy wrapper at original path, replace `{{original}}` in template | Compiled binaries, standalone CLIs, scripts you cannot edit in-place |
| `prepend` | Insert managed content before the current file body | Shell scripts that need environment setup first |
| `append` | Add managed content after the current file body | Config files such as `.npmrc` and `.gitconfig` |
| `replace` | Fully replace the current content | Cases where ScriptGuard should own the entire file |

### Retention policy

```toml
[global.retention]
mode = "periodic"
prune_interval_secs = 86400
keep_versions = 50
keep_days = 90
max_disk_mb = 500
protect_manual_backups = true
```

- `manual`: prune only when explicitly requested
- `periodic`: prune at fixed intervals
- `threshold`: prune when retention limits are exceeded

### Secret references

ScriptGuard resolves:

- `env://VAR_NAME`
- `keyring://service/entry`
- `$(keyring://service/entry)`

Runtime precedence:

1. `SCRIPTGUARD_SECRET_<ENTRY_NAME>`
2. the configured URI source
3. runtime fallback behavior defined by the selected backend

## [WEB SURFACE]

Enable the web server with:

```toml
[web]
enabled = true
bind = "127.0.0.1"
port = 9876
tls = false
```

Current API endpoints:

| Method | Path | Description |
|--------|------|-------------|
| `GET` | `/api/status` | Uptime, watched file count, active guard count, version |
| `GET` | `/api/files` | List guarded files |
| `GET` | `/api/files/{name}` | Inspect one guarded file |
| `GET` | `/api/rules` | List configured rules |
| `POST` | `/api/rules` | Create a new rule |
| `DELETE` | `/api/rules/{name}` | Delete a rule |
| `GET` | `/api/config` | Return current config with secrets removed |
| `POST` | `/api/config/reload` | Trigger config reload action |
| `POST` | `/api/check` | Trigger a one-shot check |

The repository also ships a full NieR:Automata-inspired demo surface in `demo/`, published by the GitHub Pages workflow at `https://yorha-agents.github.io/ScriptGuard/demo/`.

## [DEPLOYMENT SURFACE]

ScriptGuard exposes deploy and sync configuration fields for moving guarded setups between machines:

```toml
[deploy]
include_config = true
include_wrapper_templates = true
include_version_history = false
include_originals = false
export_format = "tar.gz"

[deploy.ssh]
user = "dev"
port = 22
remote_config_dir = "~/.config/scriptguard"
remote_data_dir = "~/.local/share/scriptguard"
auto_reload = true

[[deploy.hosts]]
alias = "workstation"
host = "192.168.1.100"
user = "dev"
port = 22
skip_secrets = true
```

Optional sync surface:

```toml
[sync]
enabled = false
method = "git"

[sync.git]
remote = "git@github.com:user/scriptguard-config.git"
branch = "main"
auto_push_interval = 0
```

## [CLI SURFACE]

```text
scriptguard [OPTIONS] <COMMAND>

Options:
  -c, --config <PATH>    Config file path

Commands:
  run                Run the daemon in foreground
  check              One-shot check of all guard rules
  status             Show current status
  install-service    Install as system service
  uninstall-service  Uninstall system service
  export <OUTPUT>    Export config to archive file
  import <INPUT>     Import config from archive file
  prune              Prune old versions from CAS store
    -k, --keep <N>   Number of versions to keep per file
```

### Example operations

```bash
scriptguard run -c my-config.toml
scriptguard check
scriptguard status
scriptguard export ~/scriptguard-backup.toml
scriptguard import ~/scriptguard-backup.toml
scriptguard prune --keep 10
scriptguard install-service
```

## [SYSTEM ARCHITECTURE]

```text
ScriptGuard Daemon
 |
 +-- Daemon Core .............. tokio event loop, signal handling, graceful shutdown
 |
 +-- Watcher Module ........... notify + debounce + BLAKE3 verification
 |
 +-- Restorer Module .......... CAS store, manifests, redirect deploy, atomic restore
 |     +-- CAS Store .......... hash-addressed content storage
 |     +-- Manifest Manager ... per-file version history
 |     +-- Prune Engine ....... retention policy execution
 |
 +-- Config Manager ........... TOML parsing, validation, migration, secret resolver
 |
 +-- Web Server ............... axum REST surface
 |
 +-- Service Integrator ....... systemd unit + launchd plist generation
 |
 +-- Deploy Module ............ export / import configuration state
```

Further documentation:

- `docs/design/{en,zh}/architecture.md`: full architecture and technology decisions
- `docs/research/{en,zh}/`: six research reports covering watcher, safety, web UI, service, config, and cross-platform build strategy

## [DEVELOPMENT]

```bash
cargo test
RUST_LOG=debug cargo run -- run -c test-config.toml
cargo clippy --all-targets --all-features
cargo fmt --all
```

## [PROJECT LAYOUT]

```text
ScriptGuard/
  src/
    main.rs ............... entry point, allocator setup
    lib.rs ................ module declarations
    cli/mod.rs ............ clap CLI commands
    config/ ............... TOML types, loader, migration, secret resolution
    watcher/ .............. file watch and hash verification
    restorer/ ............. CAS storage and restore path
    daemon/ ............... runtime orchestration
    web/ .................. axum router and handlers
    service/ .............. systemd and launchd integration
    deploy/ ............... export and import logic
  docs/ ................... architecture, research, user guide, Pages landing
  demo/ ................... static NieR-themed demo interface
  .github/workflows/ ...... CI, release, and Pages deployment
  tests/ .................. Rust integration and smoke tests
```

## [LICENSE]

MIT License. See [LICENSE](LICENSE) for the full text.

Even if everything upstream is designed to end, your wrapper chain does not have to.
# ScriptGuard

> *"Everything that lives is designed to end."*
> *-- But your wrapper scripts don't have to.*

A Rust file guardian daemon that monitors CLI tool executables and **automatically restores** your custom modifications when upstream updates overwrite them.

---

## The Problem

Agent CLI tools (`claude`, `cursor`, etc.) ship self-update mechanisms that silently replace their executables. If you've wrapped them with environment variable injection:

```bash
mv ~/.local/bin/claude ~/.local/bin/claude.orig
cat > ~/.local/bin/claude << 'EOF'
#!/bin/bash
export ANTHROPIC_API_KEY="sk-ant-..."
exec ~/.local/bin/claude.orig "$@"
EOF
chmod +x ~/.local/bin/claude
```

...the next auto-update **destroys your wrapper**. Traditional workarounds all have problems:

| Approach | Problem |
|----------|---------|
| Wrapper script at different PATH location | IDE plugins can't find the tool |
| Symlinks | Fragile; update may replace the symlink target |
| Shell aliases | Only work in interactive shells, not IDE extensions |
| `direnv` / `.envrc` | Only works in mounted shell contexts |

## The Solution

ScriptGuard uses a **redirect + auto-restore** strategy:

1. **Redirect**: moves the original binary to a safe store (`~/.local/share/scriptguard/originals/`)
2. **Replace**: deploys a wrapper script at the original path that sets env vars and `exec`s the stored original
3. **Watch**: monitors the path for changes via inotify/kqueue + periodic blake3 hash checks
4. **Restore**: when an upstream update overwrites the wrapper, ScriptGuard detects it within seconds and re-deploys

The tool never leaves your system without a working wrapper, and the original binary is always preserved intact.

## Features

| Feature | Description |
|---------|-------------|
| **Redirect Mode** | mv original + wrapper script; works for compiled binaries and scripts alike |
| **Prepend / Append / Replace** | Alternative injection modes for text-based config files |
| **Content-Addressable Storage** | Every file version stored by blake3 hash with automatic deduplication |
| **Atomic Operations** | All writes use write-to-temp + rename; no partial reads during restoration |
| **Version History + Rollback** | Full backup history with one-command rollback to any previous version |
| **Version Pruning** | Manual, periodic, or threshold-based cleanup of old versions |
| **Web Management UI** | Built-in axum server with REST API, SSE real-time events, NieR:Automata-themed interface |
| **System Service** | Runs as systemd user service (Linux) or LaunchAgent (macOS) with watchdog |
| **Export / Import** | Portable config archives for migrating between machines |
| **SSH Deploy** | Push/pull guard configs to remote hosts over SSH |
| **Secret References** | `keyring://` and `env://` URI scheme keeps secrets out of config files |
| **Config Migration** | Automatic schema upgrades (v1 -> v2 -> v3) on startup |
| **Cross-Platform** | Linux x86_64, Linux aarch64, macOS aarch64 |

## Installation

### Quick Install (recommended)

```bash
curl -fsSL https://raw.githubusercontent.com/YoRHa-Agents/ScriptGuard/main/install.sh | bash
```

### Build from Source

```bash
git clone https://github.com/YoRHa-Agents/ScriptGuard.git
cd ScriptGuard
cargo install --path .
```

### Homebrew (macOS / Linux)

```bash
brew install YoRHa-Agents/tap/scriptguard
```

## Quick Start

### 1. Create a config file

```bash
mkdir -p ~/.config/scriptguard
cat > ~/.config/scriptguard/config.toml << 'TOML'
version = 3

[global]
log_level = "info"
data_dir = "~/.local/share/scriptguard"
original_store = "~/.local/share/scriptguard/originals"
max_versions = 50
hash_check_interval = 60
debounce_ms = 500

[global.retention]
mode = "periodic"
prune_interval_secs = 86400
keep_versions = 50
keep_days = 90
protect_manual_backups = true

[web]
enabled = true
bind = "127.0.0.1"
port = 9876

[[guard]]
name = "claude-cli"
path = "~/.local/bin/claude"
enabled = true
method = "redirect"
wrapper = """
#!/bin/bash
export ANTHROPIC_API_KEY="your-api-key-here"
export CLAUDE_CODE_USE_BEDROCK=1
exec {{original}} "$@"
"""

[secrets]
backend = "env"
TOML
```

### 2. Run ScriptGuard

```bash
# Test your config first
scriptguard check

# Run in foreground (good for testing)
scriptguard run

# Or install as a system service (starts on boot)
scriptguard install-service
```

### 3. Verify it works

```bash
# ScriptGuard should have redirected the file
ls -la ~/.local/bin/claude          # Your wrapper script
ls -la ~/.local/share/scriptguard/originals/  # The original binary

# Simulate an upstream update overwriting the wrapper
echo "upstream binary v2" > ~/.local/bin/claude

# ScriptGuard detects the change and re-deploys the wrapper within seconds
sleep 2
cat ~/.local/bin/claude  # Wrapper is back!
```

## Configuration Reference

### Guard Rules

Each `[[guard]]` block defines a file to protect:

```toml
[[guard]]
name = "claude-cli"              # Unique rule name
path = "~/.local/bin/claude"     # Path to guard
enabled = true                   # Enable/disable this rule
method = "redirect"              # redirect | prepend | append | replace
wrapper = """                    # Wrapper template (redirect mode)
#!/bin/bash
export ANTHROPIC_API_KEY="key"
exec {{original}} "$@"
"""
# post_restore_cmd = "chmod +x ~/.local/bin/claude"  # Optional post-restore hook
```

### Injection Methods

| Method | How it works | Best for |
|--------|-------------|----------|
| `redirect` | Moves original to store, deploys wrapper at original path. `{{original}}` in the template is replaced with the stored path. | Compiled binaries, Node.js standalone executables, any file type |
| `prepend` | Inserts content before the existing file content | Shell scripts where you need env vars before the main logic |
| `append` | Adds content after the existing file content | Config files like `.npmrc`, `.gitconfig` |
| `replace` | Completely replaces the file content | When you need total control over file content |

### Version Retention

```toml
[global.retention]
mode = "periodic"           # "manual" | "periodic" | "threshold"
prune_interval_secs = 86400 # Auto-prune every 24h (periodic mode)
keep_versions = 50          # Keep last N versions per file
keep_days = 90              # Delete versions older than N days (0 = unlimited)
max_disk_mb = 500           # Max disk usage (threshold mode, 0 = unlimited)
protect_manual_backups = true  # Never auto-delete manual backups
```

### Secret References

Keep API keys out of config files using URI references:

```toml
# Resolved at runtime from OS keyring
wrapper = """
#!/bin/bash
export API_KEY="$(keyring://scriptguard/anthropic_api_key)"
exec {{original}} "$@"
"""
```

ScriptGuard resolves secrets in this priority order:
1. Environment variable: `SCRIPTGUARD_SECRET_<KEY_NAME>`
2. OS keyring (macOS Keychain, Linux Secret Service / keyutils)
3. Age-encrypted file (headless fallback)

### Web UI

```toml
[web]
enabled = true
bind = "127.0.0.1"
port = 9876
tls = false
```

Access at `http://127.0.0.1:9876` -- provides a NieR:Automata-themed management interface with 6 pages: Dashboard, Files, Rules, History, Deploy, Settings.

### Remote Deploy

```toml
[deploy]
include_config = true
include_wrapper_templates = true
export_format = "tar.gz"

[deploy.ssh]
port = 22
remote_config_dir = "~/.config/scriptguard"
auto_reload = true

[[deploy.hosts]]
alias = "workstation"
host = "192.168.1.100"
user = "dev"
skip_secrets = true
```

## CLI Reference

```
scriptguard [OPTIONS] <COMMAND>

Options:
  -c, --config <PATH>    Config file path [default: ~/.config/scriptguard/config.toml]

Commands:
  run                Run the daemon in foreground
  check              One-shot hash check of all guard rules
  status             Show current config and guard status
  install-service    Install as systemd user service or macOS LaunchAgent
  uninstall-service  Remove system service
  export <OUTPUT>    Export config to archive file
  import <INPUT>     Import config from archive file
  prune              Prune old versions from CAS store
    -k, --keep <N>   Number of versions to keep per file [default: 50]
  help               Print help
  version            Print version
```

### Examples

```bash
# Guard a tool with redirect mode
scriptguard run -c my-config.toml

# One-shot: check all guards and report status
scriptguard check

# Export your config for another machine
scriptguard export ~/scriptguard-backup.toml

# Import on a new machine
scriptguard import ~/scriptguard-backup.toml

# Clean up old version history (keep last 10 per file)
scriptguard prune --keep 10

# Install as a persistent service
scriptguard install-service
# Service auto-starts on boot and restarts on failure
```

## REST API

When the web server is enabled, these endpoints are available:

| Method | Path | Description |
|--------|------|-------------|
| `GET` | `/api/status` | System status (uptime, guard count, version) |
| `GET` | `/api/files` | List all guarded files with status |
| `GET` | `/api/files/:name` | Single file detail |
| `GET` | `/api/rules` | List all guard rule configs |
| `POST` | `/api/rules` | Create new guard rule |
| `DELETE` | `/api/rules/:name` | Delete guard rule |
| `GET` | `/api/config` | Get current config (secrets redacted) |
| `POST` | `/api/config/reload` | Trigger config hot-reload |
| `POST` | `/api/check` | Trigger manual full hash check |
| `GET` | `/events` | SSE event stream (file changes, restores) |

## Architecture

```
ScriptGuard Daemon
 |
 +-- Daemon Core .............. tokio event loop, signal handling, graceful shutdown
 |
 +-- Watcher Module ........... notify v8 + debouncer + blake3 hash checker (60s fallback)
 |
 +-- Restorer Module .......... CAS store, JSON manifests, redirect deploy, atomic restore
 |     +-- CAS Store .......... blake3-keyed content-addressable storage with dedup
 |     +-- Manifest Manager ... per-file version history (JSON)
 |     +-- Prune Engine ....... manual / periodic / threshold retention policies
 |
 +-- Config Manager ........... TOML parsing (toml + toml_edit), migration, secret resolver
 |
 +-- Web Server ............... axum REST API, SSE events, NieR-themed htmx templates
 |
 +-- Service Integrator ....... systemd unit + launchd plist generation, install/uninstall
 |
 +-- Deploy Module ............ export / import archives, SSH push / pull
```

See `docs/design/{zh,en}/architecture.md` for the full architecture design document with Rust trait definitions, data flow diagrams, and technology decision matrices.

See `docs/research/{zh,en}/` for the 6 research reports that informed every technology choice.

## Development

```bash
# Run tests (56 tests: 41 unit + 15 integration)
cargo test

# Run with debug logging
RUST_LOG=debug cargo run -- run -c test-config.toml

# Check for warnings
cargo clippy --all-targets

# Format code
cargo fmt
```

## Project Structure

```
ScriptGuard/
  src/
    main.rs ............... Entry point, allocator setup
    lib.rs ................ Module declarations
    cli/mod.rs ............ clap CLI (9 subcommands)
    config/
      types.rs ............ AppConfig, GuardRule, InjectionMethod, RetentionPolicy, ...
      loader.rs ........... TOML parsing, validation
      secrets.rs .......... SecretResolver, config migration
    watcher/
      types.rs ............ FileEvent, WatchTarget
      file_watcher.rs ..... FileWatcher (notify + blake3)
    restorer/
      types.rs ............ VersionEntry, PruneResult, StorageStats
      cas.rs .............. CasStore (backup, restore, redirect, prune)
    daemon/mod.rs ......... Daemon event loop, pipeline
    web/mod.rs ............ Axum router, REST API handlers
    service/mod.rs ........ systemd/launchd generators, install/uninstall
    deploy/mod.rs ......... Export/import config archives
  tests/
    integration_test.rs ... 15 end-to-end tests
  docs/
    design/{zh,en}/ ....... Architecture design document (bilingual)
    research/{zh,en}/ ..... 6 research reports (bilingual)
    user-guide/{zh,en}/ ... User guide (bilingual)
  demo/ ................... NieR:Automata-themed static HTML demo (6 pages)
  .github/workflows/ ...... CI (lint+test) + Release (3-target matrix)
  install.sh .............. Platform-detecting curl installer
```

## License

MIT License -- Copyright (c) 2026 YoRHa-Agents

See [LICENSE](LICENSE) for details.
