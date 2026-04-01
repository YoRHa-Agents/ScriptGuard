# Config Management & Migration Research Report

> **Project**: ScriptGuard — a Rust daemon that monitors managed script files and auto-restores custom modifications when upstream updates overwrite them  
> **Prerequisite**: WP-2 File Safety Research conclusions (atomic writes via `tempfile::NamedTempFile::persist()`, blake3 integrity hashing, `fd-lock` advisory locks, content-addressable store pattern)  
> **Research Date**: 2026-03-31

---

## Table of Contents

1. [Executive Summary](#1-executive-summary)
2. [Config Format Selection](#2-config-format-selection)
3. [Schema Versioning & Migration Strategy](#3-schema-versioning--migration-strategy)
4. [Secret Storage](#4-secret-storage)
5. [Cloud Sync & Conflict Resolution](#5-cloud-sync--conflict-resolution)
6. [Recommendations for ScriptGuard](#6-recommendations-for-scriptguard)
7. [References](#7-references)

---

## 1. Executive Summary

ScriptGuard requires a configuration system that covers guard rules (watched files, modification specs), global daemon settings (polling intervals, log levels, backup retention), web server parameters (bind address, port, authentication), and service integration options. The config must be human-editable, machine-portable, and resilient against corruption.

**Key decisions reached in this report:**

| Area | Recommendation | Rationale |
|------|---------------|-----------|
| **Format** | TOML (via `toml` v1.1.0 + `toml_edit` v0.23.7) | Rust ecosystem standard, native comment support, explicit typing avoids YAML's coercion pitfalls |
| **Schema versioning** | Explicit `schema_version` field + `version-migrate` crate | Type-safe migration chains with multi-format serde support |
| **Secret storage** | OS keyring (`keyring` v3.6.3) + `secret_ref` URI pattern | Cross-platform, zero secrets in plaintext config files |
| **Cloud sync** | Git-based sync (primary) + optional S3 backup | Leverages existing VCS infrastructure; three-way merge for conflicts |

All file writes to config files MUST use the atomic write pattern established in WP-2: `tempfile::NamedTempFile` → `file.sync_all()` → `persist()`. Config integrity MUST be verified with blake3 checksums stored alongside the config. Concurrent config access MUST be protected by advisory file locks via `fd-lock`<sup>[WP-2]</sup>.

---

## 2. Config Format Selection

### 2.1 Candidate Overview

ScriptGuard's config must be hand-edited by users, support inline comments for documentation, and integrate cleanly with Rust's serde ecosystem. Three formats are evaluated: TOML, YAML, and JSON5.

### 2.2 Comparison Table

| Criterion | TOML | YAML | JSON5 |
|-----------|------|------|-------|
| **Primary Crate** | `toml` v1.1.0<sup>[1]</sup> | `yaml_serde` (community fork)<sup>[3]</sup> | `serde_json5` v0.2.1<sup>[5]</sup> |
| **Crate Downloads (total)** | 548M+<sup>[1]</sup> | Emerging (fork of deprecated crate) | 1.96M<sup>[5]</sup> |
| **Crate Health** | ✅ Actively maintained, MSRV 1.85<sup>[1]</sup> | ⚠️ `serde_yaml` deprecated; `serde_yml` has RustSec advisory RUSTSEC-2025-0068<sup>[3]</sup>; `yaml_serde` is the recommended fork<sup>[3]</sup> | ⚠️ Original `json5` crate unmaintained (RUSTSEC-2025-0120)<sup>[5]</sup>; `serde_json5` is maintained alternative |
| **Inline Comments** | ✅ `#` comments, fully preserved by `toml_edit`<sup>[8]</sup> | ✅ `#` comments | ✅ `//` and `/* */` comments |
| **Human Readability** | ✅ Explicit key=value, clear section headers<sup>[9]</sup> | ✅ Indentation-based, concise<sup>[9]</sup> | ⚠️ JSON-like verbosity (braces, quotes)<sup>[9]</sup> |
| **Implicit Type Coercion** | ✅ None — explicit typing<sup>[9]</sup> | ❌ `no` → false, `1.0` → float, Norway problem<sup>[9]</sup> | ✅ None |
| **Nested Structures** | ✅ `[section.subsection]` + array-of-tables `[[array]]`<sup>[1]</sup> | ✅ Native deep nesting via indentation | ✅ Native JSON nesting |
| **Error Messages** | ✅ Line/column + context<sup>[1]</sup> | ⚠️ Varies by implementation; indentation errors can be cryptic | ⚠️ Varies by implementation |
| **Format-preserving Edit** | ✅ `toml_edit` v0.23.7 (354M+ downloads)<sup>[8]</sup> | ❌ No established crate | ❌ No established crate |
| **Rust Ecosystem Precedent** | ✅ `Cargo.toml`, `rustfmt.toml`, `clippy.toml`, `rust-analyzer`<sup>[10]</sup> | ⚠️ Primarily in DevOps tools (k8s, docker-compose) | ❌ Minimal Rust adoption |

### 2.3 Format-Preserving Editing

A critical requirement for ScriptGuard is programmatic config updates (e.g., adding a new guard rule via CLI or web UI) that preserve user comments and formatting. The `toml_edit` crate (v0.23.7) provides this:

```rust
use toml_edit::DocumentMut;

let toml_str = std::fs::read_to_string("config.toml")?;
let mut doc = toml_str.parse::<DocumentMut>()?;

doc["guard"]["rules"]["new_rule"]["path"] = toml_edit::value("/usr/local/bin/target");
doc["guard"]["rules"]["new_rule"]["action"] = toml_edit::value("restore");

// Comments and whitespace are preserved in output
let output = doc.to_string();
```

This is used by Cargo itself (confirmed by Cargo PR #13402 fixing a comment duplication bug in `toml_edit`<sup>[8]</sup>), validating its production-readiness.

Neither YAML nor JSON5 have equivalent format-preserving editing libraries in Rust.

### 2.4 YAML Ecosystem Risk Assessment

The YAML ecosystem in Rust is in a turbulent state as of 2026:

1. **`serde_yaml`** (by David Tolnay): Deprecated and archived since 2024, version pinned at 0.9.34+deprecated<sup>[3]</sup>
2. **`serde_yml`**: Marked unsound with RUSTSEC-2025-0068 — can cause segmentation faults<sup>[3]</sup>
3. **`yaml_serde`**: Official YAML organization's maintained fork, recommended as drop-in replacement<sup>[3]</sup>

Even with `yaml_serde`, adopting YAML introduces supply-chain risk from a fragmented ecosystem. TOML's single, well-maintained crate (`toml` by the Rust project contributors) provides superior stability.

### 2.5 Proposed TOML Config Structure

```toml
# ScriptGuard Configuration
# Docs: https://github.com/user/scriptguard/wiki/configuration
schema_version = 2

[global]
poll_interval_secs = 300     # Fallback polling interval (primary is fs events)
log_level = "info"           # trace | debug | info | warn | error
backup_retention_count = 10  # Number of backups to keep per guarded file

[web]
enabled = true
bind = "127.0.0.1"
port = 9876
# Auth token stored in OS keyring — reference only
auth = { type = "keyring", key = "scriptguard/web_auth_token" }

[[guard]]
name = "claude-cli"
path = "/usr/local/bin/claude"
hash_algorithm = "blake3"
action = "restore"           # restore | notify | backup_only

[guard.inject]
type = "env_wrapper"
variables = { ANTHROPIC_API_KEY = { source = "keyring", key = "scriptguard/anthropic_key" } }

[[guard]]
name = "cursor-cli"
path = "/usr/local/bin/cursor"
action = "restore"

[guard.inject]
type = "patch"
patch_file = "~/.config/scriptguard/patches/cursor.patch"
```

### 2.6 Decision

**TOML is the clear winner** for ScriptGuard's config format:
- Dominant Rust ecosystem precedent (Cargo, rustfmt, clippy)<sup>[10]</sup>
- Mature, single-maintainer-risk-free crate with 548M+ downloads<sup>[1]</sup>
- `toml_edit` enables programmatic updates without destroying user comments<sup>[8]</sup>
- No implicit type coercion pitfalls<sup>[9]</sup>
- YAML's fragmented crate ecosystem is a liability<sup>[3]</sup>

---

## 3. Schema Versioning & Migration Strategy

### 3.1 Problem Statement

ScriptGuard's config schema will evolve across releases. Users must be able to upgrade without manually rewriting config files. The migration system must:

- Detect the current schema version
- Apply sequential migrations (v1→v2→v3→...→vN)
- Preserve user comments and formatting where possible
- Handle missing fields with sensible defaults
- Never corrupt or lose config data

### 3.2 Prior Art

| Tool | Versioning Approach | Migration Mechanism | Reference |
|------|-------------------|-------------------|-----------|
| **Cargo** | No explicit version field; uses `edition` for breaking language changes | Backward-compatible additions; deprecated fields are silently ignored | [Cargo changelog](https://doc.rust-lang.org/cargo/CHANGELOG.html)<sup>[10]</sup> |
| **rustfmt** | No version field | New options get defaults matching old behavior | rustfmt repo |
| **docker-compose** | Explicit `version: "3.8"` field (now deprecated in Compose V2) | Parser recognizes multiple schema versions | [Compose spec](https://docs.docker.com/compose/compose-file/04-version-and-name/) |
| **chezmoi** | No explicit schema version; uses template system for cross-machine differences | Three-way merge for conflict resolution | [chezmoi docs](https://chezmoi.io/user-guide/tools/merge)<sup>[16]</sup> |
| **Vector** | Internally tagged enums with `serde(untagged)` fallback for legacy schemas | Custom `configurable` macro with version-aware deserialization | [Vector PR #23575](https://github.com/vectordotdev/vector/pull/23575)<sup>[11]</sup> |

### 3.3 Rust Crate Options for Migration

| Crate | Version | Approach | Strengths | Weaknesses |
|-------|---------|----------|-----------|------------|
| **version-migrate** | 0.18.2<sup>[12]</sup> | `MigratesTo` trait + `#[derive(Versioned)]` | Type-safe; multi-format (JSON/TOML/YAML); async support; legacy data fallback | Relatively new; smaller community |
| **serde-evolve** | latest<sup>[13]</sup> | Derive macros + `From`/`TryFrom` traits | Separates wire format from domain types; standard Rust trait usage | Less documentation |
| **pro_serde_versioned** | latest<sup>[14_crate]</sup> | `VersionedSerialize`/`VersionedDeserialize` | Good for enums with growing variants | Primarily enum-focused, not struct migration |
| **Manual** (enum-based) | N/A | `#[serde(tag = "schema_version")]` enum dispatch | Full control; no extra dependencies | Boilerplate; error-prone |

### 3.4 Recommended Migration Architecture

The `version-migrate` crate provides the best fit for ScriptGuard's needs. Here is the recommended pattern:

```rust
use version_migrate::{Versioned, MigratesTo, Migrator};
use serde::{Serialize, Deserialize};

#[derive(Serialize, Deserialize, Versioned)]
#[versioned(version = "1.0.0")]
struct ConfigV1 {
    poll_interval_secs: u64,
    log_level: String,
    guard_rules: Vec<GuardRuleV1>,
}

#[derive(Serialize, Deserialize, Versioned)]
#[versioned(version = "2.0.0")]
struct ConfigV2 {
    poll_interval_secs: u64,
    log_level: String,
    backup_retention_count: u32,  // new field
    guard_rules: Vec<GuardRuleV2>,
    web: Option<WebConfig>,       // new section
}

impl MigratesTo<ConfigV2> for ConfigV1 {
    fn migrate(self) -> ConfigV2 {
        ConfigV2 {
            poll_interval_secs: self.poll_interval_secs,
            log_level: self.log_level,
            backup_retention_count: 10,  // sensible default
            guard_rules: self.guard_rules.into_iter()
                .map(|r| r.into())
                .collect(),
            web: None,  // disabled by default on upgrade
        }
    }
}

fn load_config(path: &str) -> Result<ConfigV2, Error> {
    let raw = std::fs::read_to_string(path)?;
    // Automatically detects version and migrates through chain
    let config: ConfigV2 = Migrator::from_toml(&raw)?;
    Ok(config)
}
```

### 3.5 Migration Workflow

The full migration workflow integrating WP-2 safety patterns:

1. **Read**: Load config file, verify blake3 checksum against stored hash
2. **Parse version**: Extract `schema_version` field from raw TOML
3. **Migrate**: Apply sequential migration functions via `version-migrate`
4. **Write atomically**: Use `tempfile::NamedTempFile` → `sync_all()` → `persist()` (WP-2 pattern<sup>[WP-2]</sup>)
5. **Update checksum**: Compute and store new blake3 hash
6. **Lock**: Wrap the entire read-migrate-write cycle in an `fd-lock` advisory lock<sup>[WP-2]</sup>

### 3.6 Backward Compatibility Strategy

- **Always additive**: New fields use `Option<T>` with `#[serde(default)]` so old configs parse without error
- **Deprecation cycle**: Deprecated fields are accepted but logged as warnings for at least 2 major versions
- **Auto-migration on startup**: When ScriptGuard detects an older schema version, it runs migration automatically and writes the updated config (with user notification via log + web UI)
- **Backup before migration**: Always create a backup of the pre-migration config in the content-addressable store (WP-2 pattern<sup>[WP-2]</sup>)

---

## 4. Secret Storage

### 4.1 Problem Statement

ScriptGuard manages sensitive values: API keys injected into guarded scripts, web UI auth tokens, and cloud sync credentials. These must never appear in plaintext config files that could be accidentally committed to version control or exposed via cloud sync.

### 4.2 Comparison Table

| Criterion | OS Keyring (`keyring` crate) | Encrypted Config File (`age` / `chacha20poly1305`) | Environment Variables | Secret Reference Pattern |
|-----------|------------------------------|---------------------------------------------------|----------------------|------------------------|
| **Crate** | `keyring` v3.6.3 (stable), v4.0.0-rc.3<sup>[6]</sup> | `age` crate (age-encryption.org/v1)<sup>[17]</sup> / `chacha20poly1305` v0.11.0-rc.3<sup>[18]</sup> | N/A (stdlib) | Pattern using keyring/env as backend |
| **Security Level** | ✅ Hardware-backed on macOS (Secure Enclave); kernel-protected on Linux (keyutils) | ✅ Strong encryption (X25519 + ChaCha20-Poly1305 in age; direct AEAD in chacha20poly1305) | ⚠️ Visible in `/proc/<pid>/environ`, inherited by child processes | Depends on backend |
| **Cross-Platform** | ✅ Linux (Secret Service / keyutils), macOS (Keychain), Windows (Credential Store)<sup>[6]</sup> | ✅ Pure Rust, runs everywhere | ✅ Universal | ✅ Abstraction layer |
| **UX** | ✅ Transparent — set once, accessed automatically | ⚠️ Requires passphrase on each daemon start (or key file management) | ⚠️ Must be set in shell profile / systemd unit | ✅ Best of both worlds — transparent access via URI |
| **Headless Server** | ⚠️ Linux requires D-Bus for Secret Service; `keyutils` backend works without<sup>[6]</sup> | ✅ No system services needed | ✅ No system services needed | Depends on backend |
| **Cloud Sync** | ❌ OS-specific, not portable | ✅ Encrypted file can be synced safely | ❌ Not portable | ✅ Portable references, backend-specific secrets |
| **Config Separation** | ✅ Secrets stored outside config file | ⚠️ Secrets embedded in encrypted file alongside config | ✅ Fully separated | ✅ Config contains only references |
| **Audit Trail** | ⚠️ OS-dependent | ✅ File-based, can be versioned | ❌ No audit trail | Depends on backend |

### 4.3 Recommended: Secret Reference Pattern

The cleanest architecture separates secret *references* in the config from secret *storage*:

```toml
# Config file contains only references — safe to sync/commit
[guard.inject]
variables = { API_KEY = { source = "keyring", key = "scriptguard/api_key" } }

[web]
auth = { type = "keyring", key = "scriptguard/web_token" }

[sync]
credentials = { type = "env", var = "SCRIPTGUARD_SYNC_TOKEN" }
```

At runtime, ScriptGuard resolves references using a `SecretResolver` trait:

```rust
pub enum SecretRef {
    Keyring { key: String },
    Env { var: String },
    Age { file: PathBuf, key_source: KeySource },
}

pub trait SecretResolver {
    fn resolve(&self, reference: &SecretRef) -> Result<SecretString, SecretError>;
}
```

**Resolution order**:
1. Environment variable (highest priority — allows CI/CD override)
2. OS keyring (default for interactive use)
3. Age-encrypted file (fallback for headless environments without keyring)

### 4.4 Keyring Integration Details

The `keyring` crate v3.6.3<sup>[6]</sup> provides a unified API across platforms:

| Platform | Backend | Notes |
|----------|---------|-------|
| macOS | Keychain (via Security framework) | iCloud sync optional via `apple-native-keyring-store`<sup>[6]</sup> |
| Linux (desktop) | Secret Service API (D-Bus) | Works with GNOME Keyring, KDE Wallet |
| Linux (headless) | `keyutils` (kernel keyring) | No D-Bus required; keys expire with session |
| Windows | Windows Credential Store | Accessible via Control Panel |

For headless Linux servers (common for ScriptGuard daemon deployment), the `keyutils` backend is preferred since it doesn't require a D-Bus session. The `keyring` crate supports this via feature flags<sup>[6]</sup>.

### 4.5 Fallback: Age Encryption

For environments where OS keyring is unavailable (containers, minimal servers), the `age` crate provides file-based encryption:

```rust
use age::secrecy::ExposeSecret;

fn encrypt_secrets(secrets: &HashMap<String, String>, passphrase: &str) -> Vec<u8> {
    let encryptor = age::Encryptor::with_user_passphrase(
        age::secrecy::Secret::new(passphrase.to_string())
    );
    let mut output = vec![];
    let mut writer = encryptor.wrap_output(&mut output)?;
    serde_json::to_writer(&mut writer, secrets)?;
    writer.finish()?;
    output
}
```

The encrypted secrets file can be safely included in cloud sync since its contents are opaque without the passphrase or key.

---

## 5. Cloud Sync & Conflict Resolution

### 5.1 Problem Statement

ScriptGuard users may operate across multiple machines with identical or similar configurations. The sync system must handle:
- Pushing config from one machine to a remote store
- Pulling config to a new or existing machine
- Detecting and resolving conflicts when both sides have diverged

### 5.2 Sync Backend Comparison

| Criterion | Git Remote | S3-Compatible (MinIO/AWS) | WebDAV (Nextcloud) |
|-----------|-----------|--------------------------|-------------------|
| **Rust Crate** | `git2` (libgit2 bindings) | `aws-sdk-s3` v1.127.0<sup>[19]</sup> / `s3` v0.1.22<sup>[19]</sup> | `fast-dav-rs` v0.4.2<sup>[20]</sup> |
| **Conflict Detection** | ✅ Native — merge conflicts detected automatically | ⚠️ Manual — must compare ETags/versions | ⚠️ Manual — ETag-based conditional PUT |
| **Conflict Resolution** | ✅ Three-way merge (chezmoi pattern<sup>[16]</sup>) | ❌ Last-write-wins only (without custom logic) | ❌ Last-write-wins only |
| **Version History** | ✅ Full git log | ⚠️ S3 versioning (if enabled) | ❌ None (unless WebDAV server supports it) |
| **Auth** | SSH keys / HTTPS tokens | AWS credentials (IAM / access key) | HTTP Basic / OAuth |
| **Setup Complexity** | Low (user likely has git) | Medium (requires S3 endpoint config) | Medium (requires WebDAV server) |
| **Offline Support** | ✅ Full — local repo works offline | ❌ Requires connectivity | ❌ Requires connectivity |
| **Binary Size Impact** | ⚠️ `git2` brings libgit2 (~2MB) | ⚠️ `aws-sdk-s3` brings tokio + AWS stack | Low — HTTP client only |
| **Encryption at Rest** | ⚠️ Not default (use age-encrypted files) | ✅ Server-side encryption available | ⚠️ Depends on server config |
| **CLI Precedent** | ✅ chezmoi, mackup, yadm all use git<sup>[16]</sup> | ❌ Uncommon for CLI config sync | ❌ Uncommon for CLI config sync |

### 5.3 Conflict Resolution Strategies

| Strategy | Description | Pros | Cons | Best For |
|----------|-------------|------|------|----------|
| **Last-Write-Wins (LWW)** | Timestamp-based; latest write overwrites<sup>[21]</sup> | Simple to implement; deterministic | Silent data loss on concurrent edits | Single-user, multiple machines (rarely concurrent) |
| **Three-Way Merge** | Compare base, local, remote; merge non-conflicting changes<sup>[16]</sup> | Preserves concurrent changes; human-understandable | Complex implementation; may produce merge conflicts requiring manual resolution | Config files with independent sections |
| **Version Vectors** | Each node maintains a vector clock; concurrent changes detected<sup>[22]</sup> | Precise conflict detection; no false conflicts | Complex; overkill for a CLI tool's config | Distributed databases, not CLI tools |
| **Manual** | User reviews and selects version | No data loss; full control | Poor UX; blocks automated workflows | Fallback when merge fails |

### 5.4 Recommended Sync Architecture

For a CLI daemon tool like ScriptGuard, **Git-based sync** is the pragmatic choice:

1. **Config stored in a local git repo** at `~/.config/scriptguard/`
2. **User configures a remote** (GitHub private repo, Gitea, etc.)
3. **Push/pull on demand** via `scriptguard config push` / `scriptguard config pull`
4. **Conflict resolution**: Three-way merge for TOML sections; falls back to manual merge tool (following chezmoi's approach<sup>[16]</sup>)
5. **Secrets excluded**: Only `secret_ref` URIs are synced; actual secrets stay in OS keyring

```
~/.config/scriptguard/
├── config.toml          # Synced via git
├── config.toml.blake3   # Integrity hash (synced)
├── .git/                # Sync history
└── secrets.age          # Optional encrypted secrets (synced, safe)
```

**Version vector alternative**: For users who want a simpler sync without git, a lightweight LWW approach with blake3 content hashing can detect changes:

```rust
struct SyncMetadata {
    content_hash: String,      // blake3 hash of config content
    modified_at: DateTime<Utc>,
    machine_id: String,
    sequence: u64,             // monotonic counter per machine
}
```

When pulling, if `content_hash` differs and `sequence` on remote is not strictly greater than local, a conflict is flagged.

### 5.5 S3 as Secondary Backup

For users who prefer object storage, S3 can serve as a secondary backup (not primary sync) using the content-addressable store pattern from WP-2<sup>[WP-2]</sup>:

```
s3://bucket/scriptguard/
├── configs/
│   ├── latest.toml           # Current config
│   └── history/
│       ├── abc123.toml       # blake3-addressed historical versions
│       └── def456.toml
└── metadata.json             # Sync metadata with version info
```

The `s3` crate (v0.1.22) provides a lean client with MinIO/RustFS presets<sup>[19]</sup>, avoiding the heavy `aws-sdk-s3` dependency for this simple use case.

---

## 6. Recommendations for ScriptGuard

### 6.1 Decision Matrix

| Decision | Choice | Confidence | Key Factor |
|----------|--------|------------|------------|
| Config format | TOML | ★★★★★ | Rust ecosystem standard; `toml_edit` for format-preserving updates |
| Parsing crate | `toml` v1.1.0 + `toml_edit` v0.23.7 | ★★★★★ | 548M+ downloads; used by Cargo itself |
| Schema versioning | `version-migrate` v0.18.2 | ★★★★☆ | Type-safe migrations; TOML support; relatively new but well-designed |
| Secret storage | `keyring` v3.6.3 + secret_ref pattern | ★★★★★ | Cross-platform; secrets never in config files |
| Secret fallback | `age` crate for headless envs | ★★★★☆ | Standard encryption format; portable encrypted files |
| Primary sync | Git remote | ★★★★★ | Proven by chezmoi/yadm; full version history; three-way merge |
| Secondary sync | S3 via `s3` crate | ★★★☆☆ | Optional backup; content-addressable store pattern |
| Config writes | Atomic via `tempfile` + blake3 checksum | ★★★★★ | Established in WP-2; crash-safe; integrity-verified |
| Concurrent access | `fd-lock` advisory locks | ★★★★★ | Established in WP-2; prevents concurrent corruption |

### 6.2 Implementation Priority

1. **Phase 1 — Core Config**: TOML parsing with `toml` crate, `schema_version` field, basic guard rules and global settings
2. **Phase 2 — Secret Storage**: `keyring` integration, `SecretResolver` trait, secret_ref URI scheme
3. **Phase 3 — Migration System**: `version-migrate` integration, auto-migration on startup, pre-migration backup
4. **Phase 4 — Cloud Sync**: Git-based push/pull, three-way merge conflict resolution
5. **Phase 5 — Secondary Sync**: Optional S3 backup, content-addressable config history

### 6.3 Crate Dependencies Summary

```toml
[dependencies]
toml = "1.1.0"                 # TOML parsing with serde
toml_edit = "0.23.7"           # Format-preserving TOML editing
version-migrate = "0.18.2"     # Schema migration
keyring = "3.6.3"              # OS keyring secret storage
age = "0.11"                   # File encryption fallback
blake3 = "1.6"                 # Config integrity hashing (from WP-2)
tempfile = "3.27"              # Atomic file writes (from WP-2)
fd-lock = "4.0"                # Advisory file locks (from WP-2)
serde = { version = "1.0", features = ["derive"] }

[dependencies.git2]            # Optional: git-based config sync
version = "0.19"
optional = true

[dependencies.s3]              # Optional: S3 backup
version = "0.1.22"
optional = true
```

### 6.4 Config File Lifecycle

```
                    ┌──────────────────────┐
                    │  User edits config   │
                    │  (text editor / CLI) │
                    └──────────┬───────────┘
                               │
                    ┌──────────▼───────────┐
                    │  fd-lock advisory    │
                    │  lock acquired       │
                    └──────────┬───────────┘
                               │
                    ┌──────────▼───────────┐
                    │  Parse TOML + check  │
                    │  schema_version      │
                    └──────────┬───────────┘
                               │
                    ┌──────────▼───────────┐
            ┌──────│  Version current?     │──────┐
            │ No   └───────────────────────┘  Yes │
            │                                     │
   ┌────────▼─────────┐               ┌──────────▼──────────┐
   │ Backup to CAS    │               │ Resolve secret_refs │
   │ (blake3-keyed)   │               │ via SecretResolver  │
   └────────┬─────────┘               └──────────┬──────────┘
            │                                     │
   ┌────────▼─────────┐               ┌──────────▼──────────┐
   │ Run migration    │               │ Validate & apply    │
   │ chain v(n)→v(N)  │               │ config to daemon    │
   └────────┬─────────┘               └──────────┬──────────┘
            │                                     │
   ┌────────▼─────────┐               ┌──────────▼──────────┐
   │ Atomic write     │               │  Release fd-lock    │
   │ (tempfile+persist)│              └─────────────────────┘
   └────────┬─────────┘
            │
   ┌────────▼─────────┐
   │ Update blake3    │
   │ checksum file    │
   └────────┬─────────┘
            │
   ┌────────▼─────────┐
   │  Release fd-lock │
   └──────────────────┘
```

---

## 7. References

| # | Source | URL / Citation |
|---|--------|---------------|
| [1] | toml crate v1.1.0 | https://crates.io/crates/toml |
| [2] | toml crate documentation | https://docs.rs/toml/latest/toml/ |
| [3] | serde_yaml deprecation & RUSTSEC-2025-0068 | https://rustsec.org/advisories/RUSTSEC-2025-0068.html |
| [4] | yaml_serde (official YAML fork) | https://github.com/yaml/yaml-serde |
| [5] | serde_json5 v0.2.1 & RUSTSEC-2025-0120 | https://crates.io/crates/serde_json5 ; https://rustsec.org/advisories/RUSTSEC-2025-0120.html |
| [6] | keyring crate v3.6.3 | https://docs.rs/keyring/latest/keyring/ |
| [7] | apple-native-keyring-store | https://crates.io/crates/apple-native-keyring-store |
| [8] | toml_edit v0.23.7 + Cargo PR #13402 | https://docs.rs/toml_edit/latest/toml_edit/ ; https://github.com/rust-lang/cargo/pull/13402 |
| [9] | TOML vs YAML vs JSON format comparison | https://datafmt.com/en/blog/en-yaml-json-toml-comparison/ ; https://devtoolbox.dedyn.io/blog/json-vs-yaml-vs-toml |
| [10] | Cargo.toml format & config include (v1.94) | https://doc.rust-lang.org/cargo/CHANGELOG.html |
| [11] | Vector serde(untagged) config handling | https://github.com/vectordotdev/vector/pull/23575 |
| [12] | version-migrate v0.18.2 | https://docs.rs/version-migrate/latest/version_migrate/ |
| [13] | serde-evolve | https://docs.rs/serde-evolve/latest/serde_evolve/ |
| [14_crate] | pro_serde_versioned | https://docs.rs/pro-serde-versioned/latest/pro_serde_versioned/ |
| [15] | chacha20poly1305 v0.11.0-rc.3 | https://crates.io/crates/chacha20poly1305 |
| [16] | chezmoi merge & conflict resolution | https://chezmoi.io/user-guide/tools/merge |
| [17] | age encryption crate | https://docs.rs/age/latest/age/ |
| [18] | chacha20poly1305 crate (AEAD) | https://crates.io/crates/chacha20poly1305 |
| [19] | aws-sdk-s3 v1.127.0 / s3 v0.1.22 | https://crates.io/crates/aws-sdk-s3 ; https://crates.io/crates/s3 |
| [20] | fast-dav-rs v0.4.2 | https://crates.io/crates/fast-dav-rs |
| [21] | Conflict resolution strategies (LWW, version vectors) | https://medium.com/@sohail_saifii/conflict-resolution-strategies-for-distributed-systems |
| [22] | Version vectors (Wikipedia) | https://en.wikipedia.org/wiki/Version_vector |
| [23] | Couchbase conflict resolution (HLV) | https://docs.couchbase.com/sync-gateway/current/conflict-resolution.html |
| [WP-2] | ScriptGuard File Safety Research | `docs/research/en/02_file_safety.md` |
