# ScriptGuard User Guide

> Operations Manual // English Edition

ScriptGuard is a file guardian daemon for one specific failure mode: tools that update themselves and overwrite the exact path where you placed your wrapper, environment bootstrap, or local policy logic.

This guide explains how to install it, configure it, run it, expose the web surface, and keep your guard rules stable across upstream binary churn.

## [SECTION 01] Overview

ScriptGuard protects files by keeping a desired state and restoring it when the live file drifts away from that state.

The main operational loop is:

1. Define a rule for a file you want to protect.
2. Choose an injection method.
3. Start the daemon or run a one-shot check.
4. Let ScriptGuard detect overwrites and restore the managed state.

The most important mode is `redirect`:

1. The original executable is moved into `original_store`.
2. A wrapper script is written back to the original path.
3. The wrapper references `{{original}}`, which is replaced at runtime with the stored executable path.

That means editors and plugins still call the same path they already know, while your wrapper survives future updates.

## [SECTION 02] Installation

### Quick install

```bash
curl -fsSL https://raw.githubusercontent.com/YoRHa-Agents/ScriptGuard/main/install.sh | bash
```

### Build from source

```bash
git clone https://github.com/YoRHa-Agents/ScriptGuard.git
cd ScriptGuard
cargo install --path .
```

### Homebrew

```bash
brew install YoRHa-Agents/tap/scriptguard
```

### Default config path

By default, ScriptGuard looks for:

```text
~/.config/scriptguard/config.toml
```

The CLI also supports:

```bash
scriptguard -c /path/to/config.toml run
```

## [SECTION 03] Configuration

ScriptGuard reads TOML into the `AppConfig` structure. The main sections are:

- `version`
- `[global]`
- `[web]`
- `[[guard]]`
- `[secrets]`
- `[sync]`
- `[deploy]`

Representative config:

```toml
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
max_disk_mb = 500
protect_manual_backups = true

[web]
enabled = true
bind = "127.0.0.1"
port = 9876
tls = false
tls_cert = "/path/to/cert.pem"
tls_key = "/path/to/key.pem"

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
post_restore_cmd = "chmod +x ~/.local/bin/claude"

[[guard]]
name = "npmrc"
path = "~/.npmrc"
enabled = true
method = "append"
content = """
registry=https://registry.corp.example.com/
"""

[secrets]
backend = "keyring"
age_identity = "~/.config/scriptguard/age.txt"
age_recipients = "age1..."

[sync]
enabled = false
method = "git"

[sync.git]
remote = "git@github.com:user/scriptguard-config.git"
branch = "main"
auto_push_interval = 0

[deploy]
include_config = true
include_wrapper_templates = true
include_version_history = false
include_originals = false
export_format = "tar.gz"

[deploy.ssh]
user = "dev"
port = 22
identity_file = "~/.ssh/id_ed25519"
remote_config_dir = "~/.config/scriptguard"
remote_data_dir = "~/.local/share/scriptguard"
auto_reload = true

[[deploy.hosts]]
alias = "workstation"
host = "192.168.1.100"
user = "dev"
port = 22
identity_file = "~/.ssh/id_ed25519"
skip_secrets = true
```

### Validation rules

The current loader enforces:

- every guard needs a non-empty `name`
- every guard needs a non-empty `path`
- `redirect` requires `wrapper`
- `prepend`, `append`, and `replace` require `content`
- unknown methods are rejected

## [SECTION 04] Guard Rules

Every `[[guard]]` entry defines one protected target.

### Redirect

Best for compiled binaries, standalone CLIs, and any file where you want the original path to remain callable.

```toml
[[guard]]
name = "cursor-cli"
path = "~/.local/bin/cursor"
enabled = true
method = "redirect"
wrapper = """
#!/bin/bash
export OPENAI_API_KEY="$(env://OPENAI_API_KEY)"
exec {{original}} "$@"
"""
```

Notes:

- `{{original}}` is replaced with the stored executable path
- `wrapper` is mandatory
- this is the most reliable mode for self-updating binaries

### Prepend

Best for scripts that need a header before the existing body.

```toml
[[guard]]
name = "bootstrap-script"
path = "~/bin/start-agent"
enabled = true
method = "prepend"
content = """
export AGENT_REGION=us-east-1
"""
```

### Append

Best for config files where you want to add managed content at the end.

```toml
[[guard]]
name = "npmrc"
path = "~/.npmrc"
enabled = true
method = "append"
content = """
registry=https://registry.corp.example.com/
"""
```

### Replace

Best when ScriptGuard should own the full file body.

```toml
[[guard]]
name = "managed-env"
path = "~/.config/mytool/env"
enabled = true
method = "replace"
content = """
API_BASE=https://api.example.com
MODE=production
"""
```

### Optional post-restore command

`post_restore_cmd` can be used to fix permissions or trigger a follow-up action:

```toml
post_restore_cmd = "chmod +x ~/.local/bin/claude"
```

## [SECTION 05] CLI Reference

Current command surface:

```text
scriptguard [OPTIONS] <COMMAND>
```

Global option:

- `-c, --config <PATH>`: custom config path

Commands:

| Command | Function |
|---------|----------|
| `run` | Run the daemon in the foreground |
| `check` | Perform a one-shot check of all guard rules |
| `status` | Print config, guard, web, and service status information |
| `install-service` | Install as a user-level service |
| `uninstall-service` | Remove the installed service file |
| `export <OUTPUT>` | Export config to a file |
| `import <INPUT>` | Import config from a file |
| `prune --keep <N>` | Prune old CAS versions |

Examples:

```bash
scriptguard run
scriptguard -c ~/.config/scriptguard/config.toml check
scriptguard status
scriptguard export ~/scriptguard-backup.toml
scriptguard import ~/scriptguard-backup.toml
scriptguard prune --keep 10
```

## [SECTION 06] Web UI

### Enabling the web server

```toml
[web]
enabled = true
bind = "127.0.0.1"
port = 9876
tls = false
```

When enabled, the current Rust web module exposes:

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/api/status` | Uptime, watched files, active guards, version |
| `GET` | `/api/files` | Guarded file list |
| `GET` | `/api/files/{name}` | Single file detail |
| `GET` | `/api/rules` | Rule list |
| `POST` | `/api/rules` | Create rule |
| `DELETE` | `/api/rules/{name}` | Delete rule |
| `GET` | `/api/config` | Current config with secrets removed |
| `POST` | `/api/config/reload` | Trigger config reload action |
| `POST` | `/api/check` | Trigger one-shot check |

### Demo surface

The repository also contains a static NieR-style management demo in `demo/` with these pages:

- Dashboard
- Files
- Rules
- History
- Deploy
- Settings

That demo models the broader product experience, including event feeds and operator workflows, while the current Rust web module exposes the REST surface above.

## [SECTION 07] Secrets

### Supported secret reference formats

- `env://VAR_NAME`
- `keyring://service/entry`
- `$(keyring://service/entry)`

### Backend field

In `[secrets]`, the current config surface includes:

- `backend`
- `age_identity`
- `age_recipients`

The runtime resolver currently handles:

- `env`
- `keyring`

Important behavior:

1. `keyring://scriptguard/api_key` can fall back to `SCRIPTGUARD_SECRET_API_KEY`
2. `env://OPENAI_API_KEY` reads directly from the environment
3. plain strings pass through unchanged

Example:

```toml
[secrets]
backend = "keyring"
```

```bash
export SCRIPTGUARD_SECRET_ANTHROPIC_API_KEY="secret-value"
```

```toml
wrapper = """
#!/bin/bash
export ANTHROPIC_API_KEY="$(keyring://scriptguard/anthropic_api_key)"
exec {{original}} "$@"
"""
```

## [SECTION 08] Version History And Rollback

ScriptGuard stores versions in a content-addressable store keyed by BLAKE3 hash. This allows:

- deduplicated snapshots
- per-file history
- rollback-oriented workflows
- retention-based cleanup

Retention fields live under `[global.retention]`:

```toml
[global.retention]
mode = "periodic"
prune_interval_secs = 86400
keep_versions = 50
keep_days = 90
max_disk_mb = 500
protect_manual_backups = true
```

Prune manually:

```bash
scriptguard prune --keep 10
```

Operational guidance:

- use a larger `keep_versions` value for frequently updated tools
- keep `protect_manual_backups = true` if you rely on curated rollback points
- use `threshold` mode if disk pressure matters more than time-based cleanup

## [SECTION 09] Deploy And Sync

### Export and import

Current CLI commands:

```bash
scriptguard export ~/scriptguard-export.toml
scriptguard import ~/scriptguard-export.toml
```

The current implementation copies configuration content to and from a file. The config surface and demo also model a broader deployment workflow around remote hosts and sync destinations.

### Deploy surface

`[deploy]` and `[deploy.ssh]` describe how configuration packages should be prepared and pushed.

Relevant fields:

- `include_config`
- `include_wrapper_templates`
- `include_version_history`
- `include_originals`
- `export_format`
- `user`
- `port`
- `identity_file`
- `remote_config_dir`
- `remote_data_dir`
- `auto_reload`

### Sync surface

The optional `[sync]` block supports:

- `method = "git"`
- `method = "s3"`

Git fields:

- `remote`
- `branch`
- `auto_push_interval`

S3 fields:

- `endpoint`
- `bucket`
- `prefix`
- `access_key_ref`
- `secret_key_ref`

## [SECTION 10] Service Management

ScriptGuard installs a user-level service definition.

### Linux

The generated service path is:

```text
~/.config/systemd/user/scriptguard.service
```

Install:

```bash
scriptguard install-service
systemctl --user start scriptguard
```

Uninstall:

```bash
scriptguard uninstall-service
```

The generated unit includes:

- `Type=notify`
- `Restart=on-failure`
- `WatchdogSec=30s`
- service hardening flags such as `ProtectSystem=strict`

### macOS

The generated LaunchAgent path is:

```text
~/Library/LaunchAgents/com.scriptguard.plist
```

Behavior includes:

- `RunAtLoad`
- `KeepAlive`
- standard output and error log paths

## [SECTION 11] Troubleshooting

### The daemon starts but nothing is restored

Check the rule definition first:

```bash
scriptguard check
scriptguard status
```

Common causes:

- wrong `path`
- wrong `method`
- missing `wrapper` for `redirect`
- missing `content` for text modes

### The web server is not reachable

Verify:

- `[web].enabled = true`
- `bind` and `port` are correct
- another process is not already using the port

### Secrets are not resolving

Verify the exact reference:

- `env://OPENAI_API_KEY`
- `keyring://scriptguard/api_key`
- `$(keyring://scriptguard/api_key)`

For keyring-style references, check whether the fallback environment variable is present:

```bash
echo "$SCRIPTGUARD_SECRET_API_KEY"
```

### The service does not stay up

Check service state:

```bash
scriptguard status
systemctl --user status scriptguard
```

On macOS:

```bash
launchctl list | rg scriptguard
```

### Need more logging

Run with debug logging:

```bash
RUST_LOG=debug scriptguard run
```

### Migration behavior

Legacy config versions are migrated toward schema version `3` during config migration routines. If you are moving older config files forward, inspect the resulting file carefully after the first run.

## [CROSS-REFERENCE]

- Architecture details: `docs/design/en/architecture.md`
- Research reports: `docs/research/en/`
- Demo UI: `demo/`
- Project overview: `README.md`
