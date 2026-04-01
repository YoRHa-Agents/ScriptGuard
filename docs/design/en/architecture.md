# ScriptGuard Architecture Design Document

> **Version:** 0.1.0-draft
> **Date:** 2026-03-31
> **Based on:** WP-1 through WP-6 Research Report Synthesis

---

## Table of Contents

1. [Overview](#1-overview)
2. [Technology Selection Decision Matrix](#2-technology-selection-decision-matrix)
3. [System Architecture](#3-system-architecture)
4. [Core Module Interfaces](#4-core-module-interfaces)
5. [Data Flow](#5-data-flow)
6. [TOML Config Schema](#6-toml-config-schema)
7. [API Design](#7-api-design)
8. [Cargo.toml Dependencies](#8-cargotoml-dependencies)
9. [Build & Distribution](#9-build--distribution)
10. [Implementation Roadmap](#10-implementation-roadmap)

---

## 1. Overview

### 1.1 Project Purpose

ScriptGuard is a file guardian daemon written in Rust that monitors Agent CLI tool executables (such as `claude`, `cursor`, etc.) and **automatically detects upstream update overwrites to restore user-customized modifications** — such as injected environment variables or wrapper logic.

### 1.2 Problem Statement

Agent CLI tools self-update mechanisms overwrite user-injected wrapper scripts. Traditional wrapper-based approaches suffer from inherent limitations:

- **PATH priority conflicts** — Wrapper scripts must reside at a higher PATH priority, conflicting with IDE plugin path discovery mechanisms
- **Tool self-update overwrites** — Upstream updates directly replace the original file, destroying user-injected content
- **IDE integration breakage** — IDE plugins typically hardcode tool lookup paths and cannot traverse through wrapper indirection layers

ScriptGuard adopts an **in-place modification + auto-restore** strategy that guards the original file directly, completely bypassing wrapper approach limitations.

### 1.3 Design Goals

| Goal | Description |
|------|-------------|
| **Atomicity** | All file modifications use write-to-temp + rename atomic operations, preventing tools from reading incomplete files |
| **Safety** | Automatic backup to content-addressable store (CAS) before every modification, supporting arbitrary version rollback |
| **Cross-platform** | Supports Linux (x86_64/aarch64) and macOS (aarch64), single binary distribution |
| **Observability** | Embedded web management UI, real-time event push via SSE, full operation history audit trail |
| **Minimal Dependencies** | Statically linked, no runtime dependencies, single-file binary |
| **Desired-state Convergence** | Chezmoi-inspired declarative model ensuring files converge to user-defined desired state (per WP-1) |

---

## 2. Technology Selection Decision Matrix

Scoring criteria: 1-5, where 5 is best.

### 2.1 File Watching — per WP-1

| Candidate | Cross-platform | API Stability | Event Granularity | Ecosystem Maturity | Score | Decision |
|-----------|:--------------:|:-------------:|:-----------------:|:------------------:|:-----:|:--------:|
| **`notify` v8.1.0** | 5 | 4 | 4 | 5 | **4.5** | **✅ Selected** |
| `watchexec-events` | 4 | 3 | 5 | 3 | 3.75 | Alternative |
| `hotwatch` | 4 | 3 | 3 | 2 | 3.0 | Rejected |

**Rationale:** `notify` is the de facto standard for file watching in the Rust ecosystem with the most mature cross-platform support. Combined with `notify-debouncer-mini` (500ms-1s debounce window) and a blake3 hash check fallback (60s interval), it covers edge cases where atomic replace causes inode changes. Watch the parent directory and filter by target filename to capture all change events. Upgrade to v9.0 when stable.

### 2.2 File Safety — per WP-2

| Candidate | Atomicity Guarantee | API Ergonomics | Cross-platform | Performance | Score | Decision |
|-----------|:-------------------:|:--------------:|:--------------:|:-----------:|:-----:|:--------:|
| **`tempfile` v3.27.0** | 5 | 5 | 5 | 5 | **5.0** | **✅ Atomic writes** |
| Manual `std::fs` | 4 | 2 | 4 | 5 | 3.75 | Rejected |

| Candidate | Performance | Security | Library Size | Score | Decision |
|-----------|:-----------:|:--------:|:------------:|:-----:|:--------:|
| **`blake3` v1.8.3** | 5 | 5 | 3 | **4.3** | **✅ Integrity hashing** |
| SHA-256 (`ring`) | 3 | 5 | 4 | 4.0 | Alternative |
| xxHash | 5 | 2 | 5 | 4.0 | Rejected |

| Candidate | Cross-platform | Reliability | Dep Weight | Score | Decision |
|-----------|:--------------:|:-----------:|:----------:|:-----:|:--------:|
| **`fd-lock` v4.0** | 5 | 4 | 5 | **4.7** | **✅ File locking** |
| `fs2` | 4 | 4 | 4 | 4.0 | Alternative |
| `std::fs::File::lock()` (Rust 1.89+) | 5 | 5 | 5 | 5.0 | Future upgrade |

**Rationale:** `tempfile`'s `NamedTempFile::persist()` maps directly to POSIX `rename(2)` semantics, providing atomic file replacement guarantees. `blake3` is 3-10x faster than SHA-256 (per WP-2), suitable for high-frequency hash verification scenarios. `fd-lock` provides lightweight cross-platform advisory locks; migrate to standard library `File::lock()` once Rust 1.89 stabilizes it.

### 2.3 Version Storage — per WP-2

| Candidate | Space Efficiency | Query Performance | Implementation Complexity | Score | Decision |
|-----------|:----------------:|:-----------------:|:-------------------------:|:-----:|:--------:|
| **Hybrid CAS + Manifests** | 5 | 4 | 3 | **4.0** | **✅ Selected** |
| Timestamped snapshots | 2 | 5 | 5 | 4.0 | Rejected |
| Git object store | 5 | 3 | 2 | 3.3 | Rejected |

**Rationale:** The hybrid CAS + JSON manifest pattern balances space efficiency with query performance. Identical content is stored only once (content-addressable), while manifest files record version history, timestamps, and metadata for fast rollback queries.

### 2.4 Web Framework — per WP-3

| Candidate | tokio Integration | Ecosystem Activity | Binary Size | API Ergonomics | Score | Decision |
|-----------|:-----------------:|:------------------:|:-----------:|:--------------:|:-----:|:--------:|
| **`axum`** | 5 | 5 | 4 | 5 | **4.75** | **✅ Selected** |
| `actix-web` | 3 | 4 | 3 | 4 | 3.5 | Rejected |
| `warp` | 4 | 2 | 4 | 3 | 3.25 | Rejected |

**Rationale:** `axum` is tokio-native, sharing the runtime with the daemon core event loop, and is the leading Rust web ecosystem framework (per WP-3). Its type-safe extractor pattern provides excellent developer experience.

### 2.5 Frontend Approach — per WP-3

| Candidate | Learning Curve | Binary Size Impact | Interactivity | Score | Decision |
|-----------|:--------------:|:------------------:|:-------------:|:-----:|:--------:|
| **`askama` + `htmx`** | 5 | 5 | 4 | **4.7** | **✅ Selected** |
| Leptos (full-stack WASM) | 2 | 2 | 5 | 3.0 | Rejected |
| React SPA + API | 3 | 1 | 5 | 3.0 | Rejected |

**Rationale:** `askama` compile-time templates incur zero runtime overhead; `htmx` enables rich interactivity with minimal JavaScript. `rust-embed` bundles static assets into the binary. Total binary size impact is approximately 3.5-5.5 MB (per WP-3), perfectly aligned with the single-binary distribution goal.

### 2.6 Real-time Push — per WP-3

| Candidate | Implementation Complexity | Browser Compatibility | Resource Consumption | Score | Decision |
|-----------|:-------------------------:|:---------------------:|:--------------------:|:-----:|:--------:|
| **SSE (Server-Sent Events)** | 5 | 4 | 5 | **4.7** | **✅ Selected** |
| WebSocket | 3 | 5 | 3 | 3.7 | Alternative |
| Long polling | 4 | 5 | 2 | 3.7 | Rejected |

**Rationale:** SSE is the simplest solution for unidirectional server push, integrating natively with `axum`. File change event push is inherently a server-to-client unidirectional stream (per WP-3), requiring no complex bidirectional protocol stack.

### 2.7 Config Format — per WP-5

| Candidate | Human Readability | Comment Support | Rust Ecosystem | Format-preserving Edit | Score | Decision |
|-----------|:-----------------:|:---------------:|:--------------:|:---------------------:|:-----:|:--------:|
| **TOML** (`toml` + `toml_edit`) | 5 | 5 | 5 | 5 | **5.0** | **✅ Selected** |
| YAML (`serde_yaml`) | 4 | 4 | 4 | 2 | 3.5 | Rejected |
| JSON5 | 3 | 3 | 3 | 2 | 2.75 | Rejected |

**Rationale:** TOML is the configuration standard in the Rust ecosystem (Cargo.toml itself is TOML). `toml_edit` v0.23.7 provides format-preserving editing — user comments and formatting are not destroyed by programmatic modifications (per WP-5). Combined with `version-migrate` v0.18.2 for schema migration chains.

### 2.8 Secret Storage — per WP-5

| Candidate | Security | Cross-platform | Headless Compatibility | Score | Decision |
|-----------|:--------:|:--------------:|:---------------------:|:-----:|:--------:|
| **`keyring` v3.6.3** (primary) + **`age`** (fallback) | 5 | 4 | 5 | **4.7** | **✅ Selected** |
| `keyring` only | 5 | 4 | 2 | 3.7 | Insufficient |
| File encryption only | 3 | 5 | 5 | 4.3 | Alternative |

**Rationale:** `keyring` references OS-native keychains via the `secret_ref` URI pattern (e.g., `keyring://service/key`). Automatically falls back to `age`-encrypted files in headless server environments (per WP-5).

### 2.9 Service Management — per WP-4

| Candidate | Cross-platform | systemd Integration | Reliability | Score | Decision |
|-----------|:--------------:|:-------------------:|:-----------:|:-----:|:--------:|
| **`service-manager` v0.11.0** + **`sd-notify` v0.5.0** | 5 | 5 | 4 | **4.7** | **✅ Selected** |
| `sd-notify` only | 2 | 5 | 4 | 3.7 | Insufficient |
| `daemonize` crate | 4 | 2 | 3 | 3.0 | Rejected |

**Rationale:** `service-manager` provides cross-platform service registration (systemd/launchd). `sd-notify` implements the `Type=notify` + `WatchdogSec=30s` protocol, providing readiness notification and watchdog health checks (per WP-4). Foreground process + service manager pattern — no self-daemonization. `daemonix` serves as fallback for environments without a service manager. `signal-hook` handles async-safe signals (SIGHUP triggers config hot-reload).

### 2.10 Cross-compilation — per WP-6

| Candidate | Static Linking | macOS Support | CI Integration | Score | Decision |
|-----------|:--------------:|:-------------:|:--------------:|:-----:|:--------:|
| **musl static linking** (Linux) + **native macOS CI** | 5 | 5 | 4 | **4.7** | **✅ Selected** |
| `cross-rs` all platforms | 4 | 2 | 5 | 3.7 | Partial use |
| `cargo-zigbuild` | 4 | 3 | 3 | 3.3 | Rejected |

**Rationale:** Linux targets use musl static linking (x86_64-unknown-linux-musl + aarch64-unknown-linux-musl); macOS uses a native CI runner for aarch64-apple-darwin (per WP-6). This avoids macOS cross-compilation signing and SDK issues.

### 2.11 Allocator — per WP-6

| Candidate | musl Perf Fix | Memory Efficiency | Complexity | Score | Decision |
|-----------|:------------:|:-----------------:|:----------:|:-----:|:--------:|
| **`mimalloc`** | 5 | 5 | 4 | **4.7** | **✅ Selected** |
| `jemalloc` | 5 | 4 | 3 | 4.0 | Alternative |
| musl default malloc | 1 | 3 | 5 | 3.0 | Rejected |

**Rationale:** musl's default malloc suffers severe performance degradation under multi-threaded workloads. `mimalloc` directly addresses this and integrates simply with Rust (per WP-6).

### 2.12 TLS Implementation — per WP-6

| Candidate | Static Build Compat | Security | Maintenance Activity | Score | Decision |
|-----------|:-------------------:|:--------:|:--------------------:|:-----:|:--------:|
| **`rustls`** | 5 | 5 | 5 | **5.0** | **✅ Selected** |
| OpenSSL (`openssl-sys`) | 2 | 5 | 4 | 3.7 | Rejected |

**Rationale:** `rustls` is a pure-Rust TLS implementation, perfectly compatible with musl static linking with no system-level OpenSSL dependency (per WP-6).

---

## 3. System Architecture

```mermaid
graph TB
    subgraph "ScriptGuard Daemon"
        direction TB

        subgraph "Daemon Core"
            EL[Event Loop<br/>tokio runtime]
            SH[Signal Handler<br/>signal-hook]
            WD[Watchdog<br/>sd-notify]
        end

        subgraph "Watcher Module"
            NW[Notify Watcher<br/>notify v8.1]
            DB[Debouncer<br/>notify-debouncer-mini]
            HC[Hash Checker<br/>blake3 60s fallback]
        end

        subgraph "Restorer Module"
            BK[Backup Engine<br/>CAS store]
            MF[Manifest Manager<br/>JSON manifests]
            AR[Atomic Restorer<br/>tempfile + fd-lock]
        end

        subgraph "Web Server"
            AX[Axum Router<br/>axum]
            API[REST API<br/>/api/*]
            SSE[SSE Broadcaster<br/>/events]
            TPL[Templates<br/>askama + htmx]
            SA[Static Assets<br/>rust-embed]
        end

        subgraph "Config Manager"
            TP[TOML Parser<br/>toml + toml_edit]
            VM[Version Migrator<br/>version-migrate]
            SR[Secret Resolver<br/>keyring + age]
        end

        subgraph "Service Integrator"
            SM[Service Manager<br/>service-manager]
            SD[systemd Notifier<br/>sd-notify]
            LA[launchd Adapter<br/>plist]
        end
    end

    EL --> NW
    EL --> AX
    EL --> WD
    SH -->|SIGHUP| TP
    SH -->|SIGTERM| EL

    NW --> DB --> HC
    HC -->|change detected| BK
    BK --> MF
    BK --> AR

    AR -->|restore complete| SSE
    API --> MF
    API --> AR
    API --> TP

    SM --> SD
    SM --> LA

    style EL fill:#2d5a3d,stroke:#4a9,color:#fff
    style NW fill:#2d3a5a,stroke:#49a,color:#fff
    style BK fill:#5a2d3a,stroke:#a49,color:#fff
    style AX fill:#5a4a2d,stroke:#a94,color:#fff
    style TP fill:#3a5a2d,stroke:#9a4,color:#fff
    style SM fill:#4a2d5a,stroke:#94a,color:#fff
```

### Module Responsibilities

| Module | Responsibility | Key Dependencies |
|--------|---------------|-----------------|
| **Daemon Core** | tokio async runtime management, signal dispatch, watchdog heartbeat | `tokio`, `signal-hook`, `sd-notify` |
| **Watcher Module** | Filesystem event listening, debounce filtering, hash check fallback | `notify`, `notify-debouncer-mini`, `blake3` |
| **Restorer Module** | CAS backup storage, version manifest management, atomic file restore | `tempfile`, `fd-lock`, `blake3` |
| **Web Server** | HTTP routing, REST API, SSE push, management UI rendering | `axum`, `askama`, `rust-embed`, `tower` |
| **Config Manager** | TOML parsing/writing, schema migration, secret resolution | `toml`, `toml_edit`, `version-migrate`, `keyring` |
| **Service Integrator** | Cross-platform service registration/unregistration, status query | `service-manager`, `sd-notify` |

---

## 4. Core Module Interfaces

### 4.1 Watcher Trait

```rust
use std::path::PathBuf;
use tokio::sync::broadcast;

#[derive(Debug, Clone)]
pub enum FileEvent {
    Modified(PathBuf),
    Created(PathBuf),
    Deleted(PathBuf),
    Renamed { from: PathBuf, to: PathBuf },
}

#[derive(Debug, Clone)]
pub struct WatchTarget {
    pub path: PathBuf,
    pub expected_hash: Option<String>,
}

/// File watcher interface
/// Built on notify v8.1, watches parent directory and filters by filename (per WP-1)
#[async_trait::async_trait]
pub trait Watcher: Send + Sync {
    /// Start watching specified targets
    async fn start(&mut self, targets: Vec<WatchTarget>) -> Result<(), WatchError>;

    /// Stop all watches
    async fn stop(&mut self) -> Result<(), WatchError>;

    /// Add a watch target at runtime
    async fn add_target(&mut self, target: WatchTarget) -> Result<(), WatchError>;

    /// Remove a watch target at runtime
    async fn remove_target(&mut self, path: &PathBuf) -> Result<(), WatchError>;

    /// Get event subscription channel
    fn subscribe(&self) -> broadcast::Receiver<FileEvent>;

    /// Trigger a manual full hash check
    async fn force_check(&self) -> Result<Vec<FileEvent>, WatchError>;
}

#[derive(Debug, thiserror::Error)]
pub enum WatchError {
    #[error("failed to initialize watcher: {0}")]
    InitFailed(String),
    #[error("target path does not exist: {0}")]
    PathNotFound(PathBuf),
    #[error("watcher I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("notify error: {0}")]
    Notify(#[from] notify::Error),
}
```

### 4.2 Restorer Trait

```rust
use std::path::PathBuf;
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VersionEntry {
    pub hash: String,
    pub timestamp: DateTime<Utc>,
    pub source: VersionSource,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum VersionSource {
    /// Automatic backup triggered by upstream update
    UpstreamUpdate,
    /// Manual backup by user
    ManualBackup,
    /// Snapshot taken before a restore operation
    PreRestoreSnapshot,
    /// Redirect mode: snapshot when original file is moved to original_store
    RedirectOriginal,
}

/// Injection method enum
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum InjectionMethod {
    /// Move original to store, replace with wrapper script — works for binaries
    Redirect { wrapper_template: String },
    /// Prepend custom content before original
    Prepend { content: String },
    /// Append custom content after original
    Append { content: String },
    /// Replace entire file content
    Replace { content: String },
}

/// Version retention policy
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RetentionPolicy {
    pub mode: RetentionMode,
    pub keep_versions: usize,
    pub keep_days: u32,
    pub max_disk_mb: u64,
    pub protect_manual_backups: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum RetentionMode {
    Manual,
    Periodic { interval_secs: u64 },
    Threshold,
}

/// Backup and restore interface
/// Uses hybrid CAS + JSON manifest storage (per WP-2)
#[async_trait::async_trait]
pub trait Restorer: Send + Sync {
    /// Backup file to CAS store
    async fn backup(&self, path: &PathBuf, source: VersionSource) -> Result<VersionEntry, RestoreError>;

    /// Restore file to a specific version
    /// Flow: acquire lock → backup current → write-to-temp → atomic rename → release lock
    async fn restore(&self, path: &PathBuf, hash: &str) -> Result<(), RestoreError>;

    /// Rollback to previous version
    async fn rollback(&self, path: &PathBuf) -> Result<VersionEntry, RestoreError>;

    /// List all versions for a file
    async fn list_versions(&self, path: &PathBuf) -> Result<Vec<VersionEntry>, RestoreError>;

    /// Get content by hash from CAS
    async fn get_content(&self, hash: &str) -> Result<Vec<u8>, RestoreError>;

    /// Prune expired versions according to retention policy
    async fn prune(&self, path: &PathBuf, policy: &RetentionPolicy) -> Result<PruneResult, RestoreError>;

    /// Prune all files according to retention policy
    async fn prune_all(&self, policy: &RetentionPolicy) -> Result<PruneResult, RestoreError>;

    /// Redirect mode: move original to store and deploy wrapper script
    async fn redirect_deploy(
        &self,
        target_path: &PathBuf,
        wrapper_template: &str,
    ) -> Result<VersionEntry, RestoreError>;

    /// Redirect mode: get the path to the original file in the store
    async fn get_original_path(&self, target_path: &PathBuf) -> Result<PathBuf, RestoreError>;

    /// Get storage statistics
    async fn storage_stats(&self) -> Result<StorageStats, RestoreError>;
}

/// Prune result
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PruneResult {
    pub versions_removed: usize,
    pub bytes_freed: u64,
    pub files_affected: usize,
}

/// Storage statistics
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StorageStats {
    pub total_versions: usize,
    pub total_bytes: u64,
    pub originals_count: usize,
    pub originals_bytes: u64,
    pub oldest_version: Option<DateTime<Utc>>,
}

#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error("version not found: {0}")]
    VersionNotFound(String),
    #[error("file lock acquisition failed: {0}")]
    LockFailed(String),
    #[error("atomic rename failed: {0}")]
    AtomicRenameFailed(String),
    #[error("integrity check failed: expected {expected}, got {actual}")]
    IntegrityError { expected: String, actual: String },
    #[error("original file not found in store for: {0}")]
    OriginalNotFound(PathBuf),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
```

### 4.3 ConfigProvider Trait

```rust
use std::path::PathBuf;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppConfig {
    pub version: u32,
    pub global: GlobalConfig,
    pub web: WebConfig,
    pub guards: Vec<GuardRule>,
    pub retention: RetentionPolicy,
    pub sync: Option<SyncConfig>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GuardRule {
    pub name: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub method: InjectionMethod,
    pub post_restore_cmd: Option<String>,
}

/// Configuration management interface
/// Lifecycle: lock → parse → check version → migrate → resolve secrets → apply → unlock (per WP-5)
#[async_trait::async_trait]
pub trait ConfigProvider: Send + Sync {
    /// Load config from file
    async fn load(&self, path: &PathBuf) -> Result<AppConfig, ConfigError>;

    /// Save config to file (format-preserving via toml_edit)
    async fn save(&self, path: &PathBuf, config: &AppConfig) -> Result<(), ConfigError>;

    /// Run schema version migration chain
    async fn migrate(&self, config: &mut AppConfig) -> Result<bool, ConfigError>;

    /// Resolve secret references (e.g., keyring://service/key)
    async fn resolve_secret(&self, secret_ref: &str) -> Result<String, ConfigError>;

    /// Validate configuration
    fn validate(&self, config: &AppConfig) -> Result<(), ConfigError>;

    /// Hot-reload config (triggered by SIGHUP)
    async fn reload(&self) -> Result<AppConfig, ConfigError>;
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config file not found: {0}")]
    NotFound(PathBuf),
    #[error("TOML parse error: {0}")]
    ParseError(String),
    #[error("schema migration failed from v{from} to v{to}: {reason}")]
    MigrationFailed { from: u32, to: u32, reason: String },
    #[error("secret resolution failed for {uri}: {reason}")]
    SecretError { uri: String, reason: String },
    #[error("validation error: {0}")]
    ValidationError(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
```

### 4.4 ServiceManager Trait

```rust
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub enum ServiceStatus {
    Running,
    Stopped,
    NotInstalled,
    Failed(String),
    Unknown,
}

#[derive(Debug, Clone)]
pub struct ServiceConfig {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub user_level: bool,
    pub watchdog_sec: Option<u32>,
}

/// Service management interface
/// User-level services by default (systemd --user / LaunchAgent) (per WP-4)
#[async_trait::async_trait]
pub trait ServiceManager: Send + Sync {
    /// Install as system service
    async fn install(&self, config: &ServiceConfig) -> Result<(), ServiceError>;

    /// Uninstall system service
    async fn uninstall(&self, name: &str) -> Result<(), ServiceError>;

    /// Query service status
    async fn status(&self, name: &str) -> Result<ServiceStatus, ServiceError>;

    /// Start service
    async fn start(&self, name: &str) -> Result<(), ServiceError>;

    /// Stop service
    async fn stop(&self, name: &str) -> Result<(), ServiceError>;

    /// Restart service
    async fn restart(&self, name: &str) -> Result<(), ServiceError>;

    /// Get service log path
    fn log_path(&self, name: &str) -> Option<PathBuf>;
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("service already installed: {0}")]
    AlreadyInstalled(String),
    #[error("service not found: {0}")]
    NotFound(String),
    #[error("insufficient permissions: {0}")]
    PermissionDenied(String),
    #[error("platform not supported for service management")]
    UnsupportedPlatform,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
```

### 4.5 EventNotifier Trait

```rust
use tokio::sync::broadcast;

#[derive(Debug, Clone, serde::Serialize)]
pub struct SystemEvent {
    pub id: u64,
    pub timestamp: chrono::DateTime<chrono::Utc>,
    pub kind: EventKind,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub enum EventKind {
    FileChanged,
    RestoreStarted,
    RestoreCompleted,
    RestoreFailed,
    RedirectRestored,
    PruneCompleted,
    DeployCompleted,
    SyncFromCompleted,
    ExportCompleted,
    ImportCompleted,
    ConfigReloaded,
    ServiceStatusChanged,
    WatcherError,
}

/// Event notification interface
/// SSE broadcasting + structured log events (per WP-3)
pub trait EventNotifier: Send + Sync {
    /// Broadcast event to all subscribers
    fn notify(&self, event: SystemEvent);

    /// Get SSE subscription channel
    fn subscribe(&self) -> broadcast::Receiver<SystemEvent>;

    /// Query recent event history
    fn recent_events(&self, limit: usize) -> Vec<SystemEvent>;

    /// Get active SSE connection count
    fn active_connections(&self) -> usize;
}
```

---

### 4.6 Deployer Trait — Remote Deployment Interface

```rust
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExportBundle {
    pub created_at: DateTime<Utc>,
    pub hostname: String,
    pub scriptguard_version: String,
    pub config: Option<AppConfig>,
    pub guard_count: usize,
    pub includes_history: bool,
    pub includes_originals: bool,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct SshTarget {
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    pub identity_file: Option<PathBuf>,
    pub remote_config_dir: PathBuf,
    pub remote_data_dir: PathBuf,
    pub auto_reload: bool,
    pub skip_secrets: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeployResult {
    pub files_transferred: usize,
    pub bytes_transferred: u64,
    pub guards_deployed: usize,
    pub remote_reloaded: bool,
    pub warnings: Vec<String>,
}

/// Remote deployment interface
/// Supports export/import for local files and SSH deploy/sync-from for remote devices
#[async_trait::async_trait]
pub trait Deployer: Send + Sync {
    /// Export config to archive file
    async fn export(&self, output: &Path, include_history: bool, include_originals: bool) -> Result<ExportBundle, DeployError>;

    /// Import config from archive file
    async fn import(&self, archive: &Path, strategy: ImportStrategy) -> Result<DeployResult, DeployError>;

    /// Deploy local config to remote host via SSH
    async fn deploy(&self, target: &SshTarget) -> Result<DeployResult, DeployError>;

    /// Sync config from remote host to local via SSH
    async fn sync_from(&self, target: &SshTarget, strategy: ImportStrategy) -> Result<DeployResult, DeployError>;

    /// List known remote hosts
    fn list_hosts(&self) -> Vec<(String, SshTarget)>;

    /// Check remote host connectivity and ScriptGuard version
    async fn check_host(&self, target: &SshTarget) -> Result<RemoteStatus, DeployError>;
}

#[derive(Debug, Clone)]
pub enum ImportStrategy {
    Merge,
    Overwrite,
    Interactive,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RemoteStatus {
    pub reachable: bool,
    pub scriptguard_installed: bool,
    pub scriptguard_version: Option<String>,
    pub daemon_running: bool,
    pub guard_count: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum DeployError {
    #[error("SSH connection failed to {host}: {reason}")]
    SshFailed { host: String, reason: String },
    #[error("remote ScriptGuard not installed on {0}")]
    RemoteNotInstalled(String),
    #[error("version mismatch: local {local} vs remote {remote}")]
    VersionMismatch { local: String, remote: String },
    #[error("archive format error: {0}")]
    ArchiveError(String),
    #[error("import conflict: rule '{name}' exists locally with different config")]
    ImportConflict { name: String },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
```

---

## 5. Data Flow

### 5.1 File Change Detection & Restore Flow

```mermaid
sequenceDiagram
    participant FS as File System
    participant NW as Notify Watcher
    participant DB as Debouncer<br/>(500ms-1s)
    participant HC as Hash Checker<br/>(blake3)
    participant LK as File Lock<br/>(fd-lock)
    participant BK as Backup Engine<br/>(CAS)
    participant AR as Atomic Restorer<br/>(tempfile)
    participant SSE as SSE Broadcaster
    participant UI as Web UI

    Note over FS,UI: Upstream tool self-update overwrites user file

    FS->>NW: inotify/kqueue event
    NW->>DB: raw event
    DB->>DB: accumulate & debounce 500ms-1s
    DB->>HC: debounced event

    HC->>HC: compute blake3 hash
    HC->>HC: compare with expected hash

    alt hash mismatch — file was changed
        HC->>LK: acquire advisory lock
        LK-->>HC: lock acquired

        HC->>BK: backup current file to CAS
        BK->>BK: hash, store content, update manifest
        BK-->>HC: backup complete, return VersionEntry

        HC->>AR: perform restore
        AR->>AR: write custom content to temp file
        AR->>FS: atomic rename
        FS-->>AR: rename success

        AR->>HC: post-restore hash verification

        HC->>LK: release lock
        LK-->>HC: lock released

        HC->>SSE: emit RestoreCompleted event
        SSE->>UI: SSE event stream
    else hash matches — no action needed
        HC->>HC: skip, file matches desired state
    end

    Note over FS,UI: Periodic fallback: full blake3 hash check every 60s
```

### 5.2 Redirect Mode Restore Flow

When `method = "redirect"`, upstream updates overwrite the wrapper script. The restore flow:

```mermaid
sequenceDiagram
    participant FS as File System
    participant HC as Hash Checker
    participant LK as File Lock
    participant BK as Backup Engine
    participant OS as Original Store
    participant AR as Atomic Restorer
    participant SSE as SSE Broadcaster

    Note over FS,SSE: Upstream update overwrites wrapper script

    FS->>HC: file change event
    HC->>HC: blake3 hash check: wrapper was overwritten

    HC->>LK: acquire lock

    HC->>BK: backup overwritten wrapper to CAS
    BK-->>HC: VersionEntry (source: UpstreamUpdate)

    HC->>OS: mv new upstream file to original_store
    Note over OS: originals/claude.orig updated<br/>old version backed up to CAS

    HC->>AR: re-deploy wrapper script
    Note over AR: template: render {{original}} to actual path
    AR->>FS: atomic rename

    HC->>LK: release lock
    HC->>SSE: emit RedirectRestored event

    Note over FS,SSE: Wrapper restored, exec points to updated original
```

### 5.3 Version Prune Flow

Version pruning supports three trigger modes: manual, periodic, and threshold.

```mermaid
sequenceDiagram
    participant TRG as Trigger Source<br/>(CLI / Timer / Threshold)
    participant REST as Restorer
    participant CAS as CAS Store
    participant OS as Original Store
    participant MF as Manifest Manager
    participant SSE as SSE Broadcaster

    TRG->>REST: prune_all(policy)

    REST->>MF: iterate all file manifests

    loop for each guarded file
        MF-->>REST: version list
        REST->>REST: filter by policy
        Note over REST: 1. Keep latest keep_versions<br/>2. Remove older than keep_days<br/>3. protect_manual_backups: skip manual

        loop for each expired version
            REST->>CAS: delete CAS object
            REST->>MF: remove manifest entry
        end

        alt redirect mode with expired originals
            REST->>OS: prune old original versions
            Note over OS: always keep the latest original
        end
    end

    REST->>REST: calculate freed space
    REST-->>TRG: PruneResult { versions_removed, bytes_freed }
    REST->>SSE: emit PruneCompleted event
```

### 5.4 Config Hot-Reload Flow

```mermaid
sequenceDiagram
    participant SIG as Signal Handler
    participant CM as Config Manager
    participant LK as File Lock
    participant VM as Version Migrator
    participant SR as Secret Resolver
    participant DC as Daemon Core

    SIG->>CM: SIGHUP signal
    CM->>LK: acquire config file lock
    CM->>CM: parse TOML
    CM->>VM: check schema version

    alt migration needed
        VM->>VM: run migration chain
        VM-->>CM: migration complete
    end

    CM->>SR: resolve secret_ref URIs
    SR-->>CM: secrets resolved
    CM->>CM: validate config
    CM->>DC: apply new config
    CM->>LK: release lock
    DC->>DC: reinitialize watch targets
```

---

## 6. TOML Config Schema

```toml
# ScriptGuard Configuration File
# Path: ~/.config/scriptguard/config.toml

# Schema version for auto-migration
version = 3

[global]
# Log level: trace, debug, info, warn, error
log_level = "info"
# CAS store directory
data_dir = "~/.local/share/scriptguard"
# Original file store for redirect method
original_store = "~/.local/share/scriptguard/originals"
# Max versions to keep per file
max_versions = 50
# Hash check fallback interval in seconds (per WP-1)
hash_check_interval = 60
# Debounce window in milliseconds (per WP-1)
debounce_ms = 500

# ============================================================
# Version Retention Policy
# Controls lifecycle management for CAS store and original_store
# ============================================================
[global.retention]
# Retention mode:
#   "manual"    — only prune via CLI or Web UI
#   "periodic"  — auto-prune at fixed interval
#   "threshold" — auto-prune when version count or disk usage exceeds limits
mode = "periodic"
# Auto-prune interval in seconds (only for mode = "periodic")
prune_interval_secs = 86400
# Max versions per file (used by periodic and threshold modes)
keep_versions = 50
# Max age in days, 0 = no limit
keep_days = 90
# Disk usage limit in MB, 0 = no limit (only for mode = "threshold")
max_disk_mb = 500
# Protect manual backups from auto-prune
protect_manual_backups = true

[web]
# Enable web management UI
enabled = true
# Listen address
bind = "127.0.0.1"
# Listen port
port = 9876
# Enable TLS (per WP-6: rustls)
tls = false
# TLS certificate path
# tls_cert = "/path/to/cert.pem"
# TLS key path
# tls_key = "/path/to/key.pem"

# ============================================================
# Guard Rules
# Each [[guard]] defines one guarded file
# ============================================================

[[guard]]
# Rule name
name = "claude-cli"
# Guarded file path
path = "~/.local/bin/claude"
# Enable this rule
enabled = true
# Injection method:
#   "redirect" — mv original to original_store, replace with wrapper script (recommended, works for binaries)
#   "prepend"  — insert custom content before original file content (text scripts only)
#   "append"   — append custom content after original file content
#   "replace"  — replace entire file content
#   "patch"    — diff-based patching (Phase 5 feature)
method = "redirect"
# Wrapper script template
# {{original}} is replaced with the actual path of the original file in original_store
wrapper = """
#!/bin/bash
export ANTHROPIC_API_KEY="$(keyring://scriptguard/anthropic_api_key)"
export CLAUDE_CODE_USE_BEDROCK=1
exec {{original}} "$@"
"""
# Command to run after restore (optional)
# post_restore_cmd = "chmod +x ~/.local/bin/claude"

[[guard]]
name = "cursor-cli"
path = "~/.local/bin/cursor"
enabled = true
method = "redirect"
wrapper = """
#!/bin/bash
export OPENAI_API_KEY="$(keyring://scriptguard/openai_api_key)"
exec {{original}} "$@"
"""

[[guard]]
name = "npmrc"
path = "~/.npmrc"
enabled = false
method = "append"
content = """
registry=https://registry.corp.example.com/
"""

# ============================================================
# Secret References (per WP-5)
# ============================================================

[secrets]
# Secret backend: "keyring" | "age" | "env"
backend = "keyring"
# age encrypted file path (used when backend = "age")
# age_identity = "~/.config/scriptguard/age-identity.txt"
# age_recipients = "~/.config/scriptguard/age-recipients.txt"

# ============================================================
# Sync Settings (per WP-5)
# ============================================================

[sync]
# Enable cloud sync
enabled = false
# Primary sync method: "git" | "s3"
method = "git"

[sync.git]
# Remote repository URL
remote = "git@github.com:user/scriptguard-config.git"
# Sync branch
branch = "main"
# Auto-push interval in seconds (0 = manual only)
auto_push_interval = 0

[sync.s3]
# S3-compatible endpoint
# endpoint = "https://s3.amazonaws.com"
# bucket = "my-scriptguard-backup"
# prefix = "configs/"
# access_key_ref = "keyring://scriptguard/s3_access_key"
# secret_key_ref = "keyring://scriptguard/s3_secret_key"

# ============================================================
# Remote Deploy Settings
# Export, import, and deploy guard configs to remote devices via SSH
# ============================================================

[deploy]
# What to include in export bundle
include_config = true
include_wrapper_templates = true
include_version_history = false
include_originals = false

# Export format: "tar.gz" | "zip"
export_format = "tar.gz"

# SSH defaults for deploy/sync-from
[deploy.ssh]
user = ""
port = 22
identity_file = ""
remote_config_dir = "~/.config/scriptguard"
remote_data_dir = "~/.local/share/scriptguard"
auto_reload = true

# Known remote hosts
[[deploy.hosts]]
alias = "workstation"
host = "192.168.1.100"
user = "dev"
skip_secrets = true

[[deploy.hosts]]
alias = "server"
host = "prod.example.com"
user = "ops"
port = 2222
identity_file = "~/.ssh/id_ed25519_prod"
skip_secrets = true
```

---

## 7. API Design

### 7.1 REST API Endpoint Table

| Method | Path | Description | Request Body | Response |
|:------:|------|-------------|-------------|----------|
| `GET` | `/` | Dashboard HTML page | — | HTML (askama template) |
| `GET` | `/api/status` | System status summary | — | `{ "uptime_secs", "watched_files", "active_guards", "last_event" }` |
| `GET` | `/api/files` | List guarded files | — | `[{ "name", "path", "enabled", "status", "last_check" }]` |
| `GET` | `/api/files/:name` | Guard rule details | — | `{ "name", "path", "method", "content", "current_hash", "versions_count" }` |
| `PUT` | `/api/files/:name` | Update guard rule | `{ "enabled?", "method?", "content?" }` | `{ "ok": true }` |
| `GET` | `/api/rules` | All guard rules config | — | `[GuardRule]` |
| `POST` | `/api/rules` | Create new guard rule | `GuardRule` | `{ "ok": true, "name": "..." }` |
| `DELETE` | `/api/rules/:name` | Delete guard rule | — | `{ "ok": true }` |
| `GET` | `/api/history/:name` | File version history | Query: `?limit=20` | `[VersionEntry]` |
| `GET` | `/api/history/:name/:hash` | Get specific version content | — | `{ "hash", "content_base64", "timestamp" }` |
| `POST` | `/api/rollback/:name` | Rollback to previous version | — | `{ "ok": true, "restored_to": "hash" }` |
| `POST` | `/api/rollback/:name/:hash` | Rollback to specific version | — | `{ "ok": true, "restored_to": "hash" }` |
| `POST` | `/api/check` | Trigger manual full check | — | `{ "checked": N, "restored": N }` |
| `GET` | `/api/config` | Get current config | — | `AppConfig` (secrets redacted) |
| `PUT` | `/api/config` | Update config | `Partial<AppConfig>` | `{ "ok": true }` |
| `POST` | `/api/config/reload` | Trigger config hot-reload | — | `{ "ok": true }` |
| `POST` | `/api/prune` | Trigger manual prune for all files | `{ "keep_versions?", "keep_days?" }` | `PruneResult` |
| `POST` | `/api/prune/:name` | Trigger manual prune for one file | `{ "keep_versions?", "keep_days?" }` | `PruneResult` |
| `GET` | `/api/storage` | Storage statistics | — | `StorageStats` |
| `GET` | `/api/retention` | Get retention policy | — | `RetentionPolicy` |
| `PUT` | `/api/retention` | Update retention policy | `RetentionPolicy` | `{ "ok": true }` |
| `POST` | `/api/deploy/export` | Export config bundle | `{ "include_history?", "include_originals?" }` | Binary (tar.gz/zip download) |
| `POST` | `/api/deploy/import` | Import config bundle | Multipart file + `{ "strategy": "merge\|overwrite" }` | `DeployResult` |
| `POST` | `/api/deploy/push/:alias` | Deploy to remote host via SSH | — | `DeployResult` |
| `POST` | `/api/deploy/pull/:alias` | Sync from remote host via SSH | `{ "strategy": "merge\|overwrite" }` | `DeployResult` |
| `GET` | `/api/deploy/hosts` | List known remote hosts | — | `[{ "alias", "host", "status" }]` |
| `POST` | `/api/deploy/hosts/:alias/check` | Check remote host connectivity | — | `RemoteStatus` |
| `GET` | `/events` | SSE event stream (per WP-3) | — | `text/event-stream` |

### 7.2 SSE Event Format

```
event: file_changed
data: {"id":42,"timestamp":"2026-03-31T12:00:00Z","kind":"FileChanged","file":"claude-cli","path":"~/.local/bin/claude"}

event: restore_completed
data: {"id":43,"timestamp":"2026-03-31T12:00:01Z","kind":"RestoreCompleted","file":"claude-cli","hash":"a1b2c3...","duration_ms":15}

event: redirect_restored
data: {"id":44,"timestamp":"2026-03-31T12:00:02Z","kind":"RedirectRestored","file":"claude-cli","original_hash":"d4e5f6...","wrapper_hash":"a1b2c3..."}

event: prune_completed
data: {"id":45,"timestamp":"2026-03-31T12:05:00Z","kind":"PruneCompleted","versions_removed":12,"bytes_freed":24576}

event: deploy_completed
data: {"id":46,"timestamp":"2026-03-31T12:10:00Z","kind":"DeployCompleted","target":"workstation","guards_deployed":3}

event: sync_from_completed
data: {"id":47,"timestamp":"2026-03-31T12:15:00Z","kind":"SyncFromCompleted","source":"server","guards_imported":2,"strategy":"merge"}

event: heartbeat
data: {"timestamp":"2026-03-31T12:00:30Z","uptime_secs":86400}
```

### 7.3 Error Response Format

```json
{
  "error": {
    "code": "RULE_NOT_FOUND",
    "message": "Guard rule 'cursor-cli' not found",
    "details": null
  }
}
```

HTTP Status Code Conventions:

| Status Code | Meaning |
|-------------|---------|
| `200` | OK |
| `201` | Created |
| `400` | Bad Request |
| `404` | Not Found |
| `409` | Conflict (e.g., file lock contention) |
| `500` | Internal Server Error |

---

## 8. Cargo.toml Dependencies

```toml
[package]
name = "scriptguard"
version = "0.1.0"
edition = "2021"
rust-version = "1.80"
description = "File guardian daemon that monitors and auto-restores custom modifications"
license = "MIT"
repository = "https://github.com/user/scriptguard"

[dependencies]
# === Async Runtime ===
tokio = { version = "1.43", features = ["full"] }
async-trait = "0.1"

# === File Watching (per WP-1) ===
notify = "8.1"
notify-debouncer-mini = "0.5"

# === File Safety (per WP-2) ===
blake3 = "1.8"
tempfile = "3.27"
fd-lock = "4.0"

# === Web Server (per WP-3) ===
axum = { version = "0.8", features = ["macros"] }
tower = { version = "0.5", features = ["timeout", "limit"] }
tower-http = { version = "0.6", features = ["cors", "trace", "fs"] }
askama = { version = "0.13", features = ["with-axum"] }
askama_axum = "0.5"
rust-embed = { version = "8.6", features = ["axum"] }
hyper = { version = "1.6", features = ["full"] }

# === Config Management (per WP-5) ===
toml = "1.1"
toml_edit = "0.23"
version-migrate = "0.18"
keyring = { version = "3.6", features = ["linux-native", "apple-native"] }
age = "0.11"

# === Service Management (per WP-4) ===
sd-notify = "0.5"
service-manager = "0.11"
signal-hook = "0.3"
signal-hook-tokio = "0.3"
daemonix = "0.2"

# === Serialization ===
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"

# === Utilities ===
chrono = { version = "0.4", features = ["serde"] }
thiserror = "2.0"
anyhow = "1.0"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "json"] }
directories = "6.0"
shellexpand = "3.1"
base64 = "0.22"
uuid = { version = "1.0", features = ["v4"] }

# === TLS (per WP-6) ===
rustls = "0.23"
axum-server = { version = "0.7", features = ["tls-rustls"] }

# === Allocator (per WP-6, Linux musl only) ===
[target.'cfg(target_env = "musl")'.dependencies]
mimalloc = { version = "0.1", default-features = false }

[dev-dependencies]
tokio-test = "0.4"
assert_fs = "1.1"
predicates = "3.1"
reqwest = { version = "0.12", features = ["json"] }
wiremock = "0.6"

[profile.release]
# per WP-6 release profile
opt-level = 3
lto = true
codegen-units = 1
panic = "abort"
strip = true
```

---

## 9. Build & Distribution

### 9.1 CI Build Matrix — per WP-6

| Target | Runner | Toolchain | Linking | Artifact Name |
|--------|--------|-----------|---------|---------------|
| `x86_64-unknown-linux-musl` | `ubuntu-latest` | `stable` + musl-tools | Static | `scriptguard-linux-x86_64` |
| `aarch64-unknown-linux-musl` | `ubuntu-latest` | `stable` + cross | Static | `scriptguard-linux-aarch64` |
| `aarch64-apple-darwin` | `macos-14` (M1 native) | `stable` | Dynamic | `scriptguard-macos-aarch64` |

### 9.2 Release Profile Optimization

```
opt-level=3      → Maximum optimization level
lto=true         → Link-time optimization for smaller binary
codegen-units=1  → Single codegen unit maximizes LTO effectiveness
panic=abort      → Remove unwinding tables, reduce binary size
strip=true       → Strip debug symbols
```

Estimated binary size:

| Target | Estimated Size |
|--------|---------------|
| Linux musl (no Web UI) | ~5-7 MB |
| Linux musl (with Web UI) | ~8.5-12.5 MB |
| macOS (with Web UI) | ~7-10 MB |

### 9.3 CI Acceleration — per WP-6

- **`sccache`** compilation cache, reuses compilation artifacts across builds
- **Cargo registry cache** avoids redundant dependency downloads
- **Parallel matrix builds** — all three targets build concurrently

### 9.4 Distribution Channels — per WP-6

| Channel | Method | Use Case |
|---------|--------|----------|
| **GitHub Releases** | Pre-compiled binaries + install script (`install.sh`) | Primary distribution |
| **Homebrew Tap** | `brew install user/tap/scriptguard` | macOS users |
| **cargo-binstall** | `cargo binstall scriptguard` | Rust developers |
| **cargo install** | `cargo install scriptguard` | Source compilation |

Install script example:

```bash
curl -fsSL https://raw.githubusercontent.com/user/scriptguard/main/install.sh | bash
```

---

## 10. Implementation Roadmap

### Phase 1: Core Guardian — Priority: P0

> Goal: Implement minimum viable file monitoring and auto-restore functionality

- [ ] Project scaffolding: Cargo workspace initialization, CI infrastructure
- [ ] Watcher module: `notify` integration + debouncer + blake3 hash checker
- [ ] Restorer module: CAS storage + JSON manifests + atomic restore
- [ ] Redirect injection mode: mv original + wrapper script deployment + auto-restore
- [ ] Config loading: TOML parsing + guard rule definitions
- [ ] CLI entry point: `scriptguard run` foreground execution
- [ ] Unit tests + integration test coverage

**Deliverable:** CLI tool that runs in foreground and guards files

### Phase 2: Service & Config Management — Priority: P1

> Goal: Support running as a system service, complete config management

- [ ] Service Integrator: systemd / launchd service registration
- [ ] `scriptguard install-service` / `uninstall-service` commands
- [ ] `scriptguard export` / `scriptguard import` commands
- [ ] `scriptguard deploy <alias>` / `scriptguard sync-from <alias>` SSH remote deploy commands
- [ ] Signal handling: SIGHUP config hot-reload, SIGTERM graceful shutdown
- [ ] sd-notify watchdog integration
- [ ] Config migration chains (version-migrate)
- [ ] Secret resolver (keyring + age fallback)

**Deliverable:** `scriptguard install-service && scriptguard start` full service lifecycle

### Phase 3: Web Management UI — Priority: P1

> Goal: Provide observability and management capabilities through a web interface

- [ ] Axum routing framework setup
- [ ] REST API implementation (files, rules, history, rollback)
- [ ] SSE event broadcasting
- [ ] Askama HTML templates + htmx frontend
- [ ] rust-embed static asset embedding
- [ ] API integration tests

**Deliverable:** Functional management UI at `http://127.0.0.1:9876`

### Phase 4: Cross-Platform Build & Distribution — Priority: P2

> Goal: Complete three-platform build pipeline and distribution channels

- [ ] GitHub Actions CI matrix (3 targets)
- [ ] musl static linking + mimalloc
- [ ] Release profile optimization
- [ ] sccache integration
- [ ] GitHub Releases automated publishing
- [ ] Homebrew tap + cargo-binstall metadata
- [ ] Install script (`install.sh`)

**Deliverable:** Pre-compiled binaries for all three platforms + one-click install

### Phase 5: Advanced Features — Priority: P3

> Goal: Config sync, enhanced security, ecosystem extensions

- [ ] Git-based config sync
- [ ] S3 backup (optional)
- [ ] SSH deploy/sync-from Web UI panel
- [ ] Remote host management (hosts list, connectivity check, batch deploy)
- [ ] Version retention policy (manual / periodic / threshold modes)
- [ ] `scriptguard prune` CLI command + Web UI prune entry
- [ ] Storage statistics dashboard
- [ ] Permission controls and security audit logging
- [ ] `patch` injection method support (diff-based)
- [ ] Plugin/Hook system (enhanced post_restore_cmd)
- [ ] Shell completions (bash/zsh/fish)

**Deliverable:** Feature-complete v1.0 release

---

> **Document generated:** 2026-03-31
> **Based on research reports:** WP-1 (File Watch), WP-2 (File Safety), WP-3 (Web UI), WP-4 (System Service), WP-5 (Config Management), WP-6 (Cross-Platform Build)
