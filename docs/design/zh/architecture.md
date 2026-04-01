# ScriptGuard 架构设计文档 (Architecture Design Document)

> **版本 (Version):** 0.1.0-draft
> **日期 (Date):** 2026-03-31
> **基于 (Based on):** WP-1 ~ WP-6 调研报告综合

---

## 目录 (Table of Contents)

1. [概述 (Overview)](#1-概述-overview)
2. [技术选型决策矩阵 (Technology Selection Decision Matrix)](#2-技术选型决策矩阵-technology-selection-decision-matrix)
3. [系统架构 (System Architecture)](#3-系统架构-system-architecture)
4. [核心模块接口 (Core Module Interfaces)](#4-核心模块接口-core-module-interfaces)
5. [数据流 (Data Flow)](#5-数据流-data-flow)
6. [TOML 配置 Schema (TOML Config Schema)](#6-toml-配置-schema-toml-config-schema)
7. [API 设计 (API Design)](#7-api-设计-api-design)
8. [Cargo.toml 依赖 (Cargo.toml Dependencies)](#8-cargotoml-依赖-cargotoml-dependencies)
9. [构建与分发 (Build & Distribution)](#9-构建与分发-build--distribution)
10. [实施路线图 (Implementation Roadmap)](#10-实施路线图-implementation-roadmap)

---

## 1. 概述 (Overview)

### 1.1 项目目标 (Project Purpose)

ScriptGuard 是一个用 Rust 实现的文件守护守护进程 (daemon)，旨在监控 Agent CLI 工具（如 `claude`、`cursor` 等）的可执行文件/脚本，在上游自更新覆盖用户自定义修改（如环境变量注入）后，**自动检测变更并恢复自定义内容**。

### 1.2 问题陈述 (Problem Statement)

Agent CLI 工具的自更新机制会覆盖用户注入环境变量的包装脚本 (wrapper script)。传统的 wrapper 方案存在以下固有缺陷：

- **PATH 优先级冲突** — wrapper 脚本需要位于 PATH 更高优先级位置，易与 IDE 插件路径发现机制冲突
- **工具自更新覆盖** — 上游更新直接替换原始文件，用户注入的内容丢失
- **IDE 集成断裂** — IDE 插件通常硬编码查找特定路径下的工具，无法感知 wrapper 间接层

ScriptGuard 采用 **原地修改+自动恢复** (in-place modification + auto-restore) 策略，直接守护原始文件，彻底绕过 wrapper 方案的局限性。

### 1.3 设计目标 (Design Goals)

| 目标 | 描述 |
|------|------|
| **原子性 (Atomicity)** | 所有文件修改使用 write-to-temp + rename 原子操作，避免工具读到不完整文件 |
| **安全性 (Safety)** | 每次修改前自动备份至内容寻址存储 (CAS)，支持任意版本回滚 |
| **跨平台 (Cross-platform)** | 支持 Linux (x86_64/aarch64) 和 macOS (aarch64)，单二进制分发 |
| **可观测性 (Observability)** | 内嵌 Web 管理界面，实时事件推送 (SSE)，操作历史可追溯 |
| **最小依赖 (Minimal Dependencies)** | 静态链接，无运行时依赖，单文件二进制 |
| **期望状态收敛 (Desired-state Convergence)** | 采用 chezmoi 启发的声明式模型，确保文件最终收敛至用户期望状态 (per WP-1) |

---

## 2. 技术选型决策矩阵 (Technology Selection Decision Matrix)

评分标准 (Scoring criteria)：1-5 分，5 为最优。

### 2.1 文件监控 (File Watching) — per WP-1

| 候选方案 | 跨平台支持 | API 稳定性 | 事件粒度 | 生态成熟度 | 综合评分 | 决策 |
|----------|:----------:|:----------:|:--------:|:----------:|:--------:|:----:|
| **`notify` v8.1.0** | 5 | 4 | 4 | 5 | **4.5** | **✅ 选用** |
| `watchexec-events` | 4 | 3 | 5 | 3 | 3.75 | 备选 |
| `hotwatch` | 4 | 3 | 3 | 2 | 3.0 | 不选 |

**决策理由 (Rationale):** `notify` 是 Rust 生态中文件监控的事实标准 (de facto standard)，跨平台支持最成熟。配合 `notify-debouncer-mini` (500ms-1s 去抖窗口) 和 blake3 哈希校验回退 (60s 周期)，可覆盖原子替换 (atomic replace) 导致 inode 变更的边缘场景。监控父目录 (parent directory) 并按文件名过滤，确保捕获所有变更事件。待 v9.0 稳定后升级。

### 2.2 文件安全 (File Safety) — per WP-2

| 候选方案 | 原子性保障 | API 易用性 | 跨平台支持 | 性能 | 综合评分 | 决策 |
|----------|:----------:|:----------:|:----------:|:----:|:--------:|:----:|
| **`tempfile` v3.27.0** | 5 | 5 | 5 | 5 | **5.0** | **✅ 原子写入** |
| `std::fs` 手动实现 | 4 | 2 | 4 | 5 | 3.75 | 不选 |

| 候选方案 | 性能 | 安全性 | 库体积 | 综合评分 | 决策 |
|----------|:----:|:------:|:------:|:--------:|:----:|
| **`blake3` v1.8.3** | 5 | 5 | 3 | **4.3** | **✅ 哈希校验** |
| SHA-256 (`ring`) | 3 | 5 | 4 | 4.0 | 备选 |
| xxHash | 5 | 2 | 5 | 4.0 | 不选 |

| 候选方案 | 跨平台支持 | 可靠性 | 依赖量 | 综合评分 | 决策 |
|----------|:----------:|:------:|:------:|:--------:|:----:|
| **`fd-lock` v4.0** | 5 | 4 | 5 | **4.7** | **✅ 文件锁** |
| `fs2` | 4 | 4 | 4 | 4.0 | 备选 |
| `std::fs::File::lock()` (Rust 1.89+) | 5 | 5 | 5 | 5.0 | 未来升级 |

**决策理由:** `tempfile` 的 `NamedTempFile::persist()` 直接映射至 POSIX `rename(2)` 语义，提供原子文件替换保障。`blake3` 比 SHA-256 快 3-10 倍 (per WP-2)，适合高频哈希校验场景。`fd-lock` 提供轻量级跨平台咨询锁 (advisory lock)，待 Rust 1.89 稳定 `File::lock()` 后迁移至标准库。

### 2.3 版本存储 (Version Storage) — per WP-2

| 候选方案 | 空间效率 | 查询性能 | 实现复杂度 | 综合评分 | 决策 |
|----------|:--------:|:--------:|:----------:|:--------:|:----:|
| **混合 CAS + 清单 (Hybrid CAS + Manifests)** | 5 | 4 | 3 | **4.0** | **✅ 选用** |
| 时间戳快照 (Timestamped snapshots) | 2 | 5 | 5 | 4.0 | 不选 |
| Git 对象存储 (Git object store) | 5 | 3 | 2 | 3.3 | 不选 |

**决策理由:** 混合 CAS + JSON 清单模式 (manifest) 在空间效率与查询性能间取得平衡。相同内容仅存储一份 (content-addressable)，清单文件 (manifest) 记录版本历史、时间戳和元数据，支持快速回滚查询。

### 2.4 Web 框架 (Web Framework) — per WP-3

| 候选方案 | tokio 集成 | 生态活跃度 | 二进制体积 | API 人体工学 | 综合评分 | 决策 |
|----------|:----------:|:----------:|:----------:|:------------:|:--------:|:----:|
| **`axum`** | 5 | 5 | 4 | 5 | **4.75** | **✅ 选用** |
| `actix-web` | 3 | 4 | 3 | 4 | 3.5 | 不选 |
| `warp` | 4 | 2 | 4 | 3 | 3.25 | 不选 |

**决策理由:** `axum` 原生构建于 tokio 之上 (tokio-native)，与 daemon 核心事件循环共享运行时，是 Rust Web 生态的主导框架 (per WP-3)。类型安全的提取器 (extractor) 模式提供优秀的开发体验。

### 2.5 前端方案 (Frontend) — per WP-3

| 候选方案 | 学习成本 | 二进制体积影响 | 交互性 | 综合评分 | 决策 |
|----------|:--------:|:--------------:|:------:|:--------:|:----:|
| **`askama` + `htmx`** | 5 | 5 | 4 | **4.7** | **✅ 选用** |
| Leptos (全栈 WASM) | 2 | 2 | 5 | 3.0 | 不选 |
| React SPA + API | 3 | 1 | 5 | 3.0 | 不选 |

**决策理由:** `askama` 编译期模板 (compile-time templates) 无运行时开销，`htmx` 以极少 JavaScript 实现丰富交互。`rust-embed` 将静态资源嵌入二进制。整体方案二进制体积增量约 3.5-5.5 MB (per WP-3)，完美契合单二进制分发目标。

### 2.6 实时推送 (Real-time Push) — per WP-3

| 候选方案 | 实现复杂度 | 浏览器兼容性 | 资源消耗 | 综合评分 | 决策 |
|----------|:----------:|:------------:|:--------:|:--------:|:----:|
| **SSE (Server-Sent Events)** | 5 | 4 | 5 | **4.7** | **✅ 选用** |
| WebSocket | 3 | 5 | 3 | 3.7 | 备选 |
| 长轮询 (Long polling) | 4 | 5 | 2 | 3.7 | 不选 |

**决策理由:** SSE 是单向服务器推送的最简方案，与 `axum` 原生集成良好。文件变更事件推送天然是服务器→客户端单向流 (per WP-3)。无需复杂的双向协议栈。

### 2.7 配置格式 (Config Format) — per WP-5

| 候选方案 | 人类可读性 | 注释支持 | Rust 生态支持 | 格式保持编辑 | 综合评分 | 决策 |
|----------|:----------:|:--------:|:------------:|:------------:|:--------:|:----:|
| **TOML** (`toml` + `toml_edit`) | 5 | 5 | 5 | 5 | **5.0** | **✅ 选用** |
| YAML (`serde_yaml`) | 4 | 4 | 4 | 2 | 3.5 | 不选 |
| JSON5 | 3 | 3 | 3 | 2 | 2.75 | 不选 |

**决策理由:** TOML 是 Rust 生态的配置标准 (Cargo.toml 即为 TOML)。`toml_edit` v0.23.7 提供格式保持编辑 (format-preserving editing)，用户注释和排版不会因程序修改而丢失 (per WP-5)。配合 `version-migrate` v0.18.2 实现 schema 版本迁移链 (migration chain)。

### 2.8 密钥存储 (Secret Storage) — per WP-5

| 候选方案 | 安全性 | 跨平台支持 | 无头环境兼容 | 综合评分 | 决策 |
|----------|:------:|:----------:|:------------:|:--------:|:----:|
| **`keyring` v3.6.3** (主) + **`age`** (回退) | 5 | 4 | 5 | **4.7** | **✅ 选用** |
| 纯 `keyring` | 5 | 4 | 2 | 3.7 | 不足 |
| 纯文件加密 | 3 | 5 | 5 | 4.3 | 备选 |

**决策理由:** `keyring` 通过 `secret_ref` URI 模式 (如 `keyring://service/key`) 引用 OS 原生密钥链。在无头服务器 (headless) 环境中自动回退至 `age` 加密文件方案 (per WP-5)。

### 2.9 服务管理 (Service Management) — per WP-4

| 候选方案 | 跨平台支持 | systemd 集成 | 可靠性 | 综合评分 | 决策 |
|----------|:----------:|:------------:|:------:|:--------:|:----:|
| **`service-manager` v0.11.0** + **`sd-notify` v0.5.0** | 5 | 5 | 4 | **4.7** | **✅ 选用** |
| 纯 `sd-notify` | 2 | 5 | 4 | 3.7 | 不足 |
| `daemonize` crate | 4 | 2 | 3 | 3.0 | 不选 |

**决策理由:** `service-manager` 提供跨平台服务注册 (systemd/launchd)。`sd-notify` 实现 `Type=notify` + `WatchdogSec=30s` 协议，提供就绪通知和看门狗健康检查 (per WP-4)。前台进程 (foreground process) + 服务管理器模式，不自行 daemonize。`daemonix` 作为无服务管理器环境的回退方案。`signal-hook` 处理异步安全信号 (SIGHUP 触发配置热重载)。

### 2.10 交叉编译 (Cross-compilation) — per WP-6

| 候选方案 | 静态链接 | macOS 支持 | CI 集成 | 综合评分 | 决策 |
|----------|:--------:|:----------:|:-------:|:--------:|:----:|
| **musl 静态链接** (Linux) + **原生 macOS CI** | 5 | 5 | 4 | **4.7** | **✅ 选用** |
| `cross-rs` 全平台 | 4 | 2 | 5 | 3.7 | 部分使用 |
| `cargo-zigbuild` | 4 | 3 | 3 | 3.3 | 不选 |

**决策理由:** Linux 目标使用 musl 静态链接 (x86_64-unknown-linux-musl + aarch64-unknown-linux-musl)，macOS 使用原生 CI runner 构建 aarch64-apple-darwin (per WP-6)。避免 macOS 交叉编译的签名和 SDK 问题。

### 2.11 内存分配器 (Allocator) — per WP-6

| 候选方案 | musl 性能修复 | 内存效率 | 复杂度 | 综合评分 | 决策 |
|----------|:------------:|:--------:|:------:|:--------:|:----:|
| **`mimalloc`** | 5 | 5 | 4 | **4.7** | **✅ 选用** |
| `jemalloc` | 5 | 4 | 3 | 4.0 | 备选 |
| musl 默认 malloc | 1 | 3 | 5 | 3.0 | 不选 |

**决策理由:** musl 默认 malloc 在多线程场景下性能退化严重。`mimalloc` 直接解决此问题，且与 Rust 集成简单 (per WP-6)。

### 2.12 TLS 实现 (TLS) — per WP-6

| 候选方案 | 静态编译兼容 | 安全性 | 维护活跃度 | 综合评分 | 决策 |
|----------|:------------:|:------:|:----------:|:--------:|:----:|
| **`rustls`** | 5 | 5 | 5 | **5.0** | **✅ 选用** |
| OpenSSL (`openssl-sys`) | 2 | 5 | 4 | 3.7 | 不选 |

**决策理由:** `rustls` 纯 Rust TLS 实现，完美适配 musl 静态链接，无需系统级 OpenSSL 依赖 (per WP-6)。

---

## 3. 系统架构 (System Architecture)

```mermaid
graph TB
    subgraph "ScriptGuard Daemon"
        direction TB

        subgraph "Daemon Core (守护核心)"
            EL[Event Loop<br/>事件循环<br/>tokio runtime]
            SH[Signal Handler<br/>信号处理<br/>signal-hook]
            WD[Watchdog<br/>看门狗<br/>sd-notify]
        end

        subgraph "Watcher Module (监控模块)"
            NW[Notify Watcher<br/>文件监控<br/>notify v8.1]
            DB[Debouncer<br/>去抖器<br/>notify-debouncer-mini]
            HC[Hash Checker<br/>哈希校验<br/>blake3 60s fallback]
        end

        subgraph "Restorer Module (恢复模块)"
            BK[Backup Engine<br/>备份引擎<br/>CAS store]
            MF[Manifest Manager<br/>清单管理<br/>JSON manifests]
            AR[Atomic Restorer<br/>原子恢复<br/>tempfile + fd-lock]
        end

        subgraph "Web Server (Web 服务器)"
            AX[Axum Router<br/>路由<br/>axum]
            API[REST API<br/>接口层<br/>/api/*]
            SSE[SSE Broadcaster<br/>事件推送<br/>/events]
            TPL[Templates<br/>模板引擎<br/>askama + htmx]
            SA[Static Assets<br/>静态资源<br/>rust-embed]
        end

        subgraph "Config Manager (配置管理器)"
            TP[TOML Parser<br/>解析器<br/>toml + toml_edit]
            VM[Version Migrator<br/>版本迁移<br/>version-migrate]
            SR[Secret Resolver<br/>密钥解析<br/>keyring + age]
        end

        subgraph "Service Integrator (服务集成器)"
            SM[Service Manager<br/>服务管理<br/>service-manager]
            SD[systemd Notifier<br/>通知器<br/>sd-notify]
            LA[launchd Adapter<br/>适配器<br/>plist]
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

### 模块职责说明 (Module Responsibilities)

| 模块 | 职责 | 关键依赖 |
|------|------|----------|
| **Daemon Core** | tokio 异步运行时管理、信号分发、看门狗心跳 | `tokio`, `signal-hook`, `sd-notify` |
| **Watcher Module** | 文件系统事件监听、去抖过滤、哈希校验回退 | `notify`, `notify-debouncer-mini`, `blake3` |
| **Restorer Module** | CAS 备份存储、版本清单管理、原子文件恢复 | `tempfile`, `fd-lock`, `blake3` |
| **Web Server** | HTTP 路由、REST API、SSE 推送、管理界面渲染 | `axum`, `askama`, `rust-embed`, `tower` |
| **Config Manager** | TOML 解析/写入、schema 迁移、密钥解析 | `toml`, `toml_edit`, `version-migrate`, `keyring` |
| **Service Integrator** | 跨平台服务注册/注销、状态查询 | `service-manager`, `sd-notify` |

---

## 4. 核心模块接口 (Core Module Interfaces)

### 4.1 Watcher Trait — 文件监控接口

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

/// 文件监控接口 (File watcher interface)
/// 基于 notify v8.1 实现，监控父目录并按文件名过滤 (per WP-1)
#[async_trait::async_trait]
pub trait Watcher: Send + Sync {
    /// 启动监控指定目标 (Start watching specified targets)
    async fn start(&mut self, targets: Vec<WatchTarget>) -> Result<(), WatchError>;

    /// 停止所有监控 (Stop all watches)
    async fn stop(&mut self) -> Result<(), WatchError>;

    /// 动态添加监控目标 (Add a watch target at runtime)
    async fn add_target(&mut self, target: WatchTarget) -> Result<(), WatchError>;

    /// 动态移除监控目标 (Remove a watch target at runtime)
    async fn remove_target(&mut self, path: &PathBuf) -> Result<(), WatchError>;

    /// 获取事件订阅通道 (Get event subscription channel)
    fn subscribe(&self) -> broadcast::Receiver<FileEvent>;

    /// 手动触发一次全量哈希校验 (Trigger a manual full hash check)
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

### 4.2 Restorer Trait — 备份恢复接口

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
    /// 上游更新触发的自动备份 (Automatic backup triggered by upstream update)
    UpstreamUpdate,
    /// 用户手动备份 (Manual backup by user)
    ManualBackup,
    /// 恢复操作前的快照 (Snapshot before restore operation)
    PreRestoreSnapshot,
    /// redirect 模式：原始文件被迁移到 original_store 时的快照
    /// (Redirect mode: snapshot when original file is moved to original_store)
    RedirectOriginal,
}

/// 注入方式枚举 (Injection method enum)
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum InjectionMethod {
    /// 将原始文件 mv 到 original_store，用 wrapper 脚本替代
    /// (Move original to store, replace with wrapper script — works for binaries)
    Redirect { wrapper_template: String },
    /// 在原文件内容前插入自定义内容 (Prepend custom content before original)
    Prepend { content: String },
    /// 在原文件内容后追加自定义内容 (Append custom content after original)
    Append { content: String },
    /// 完全替换原文件内容 (Replace entire file content)
    Replace { content: String },
}

/// 版本清理策略 (Version retention policy)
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

/// 备份恢复接口 (Backup and restore interface)
/// 使用混合 CAS + JSON 清单存储 (per WP-2)
#[async_trait::async_trait]
pub trait Restorer: Send + Sync {
    /// 备份文件至 CAS 存储 (Backup file to CAS store)
    async fn backup(&self, path: &PathBuf, source: VersionSource) -> Result<VersionEntry, RestoreError>;

    /// 恢复文件至指定版本 (Restore file to a specific version)
    /// 流程: acquire lock → backup current → write-to-temp → atomic rename → release lock
    async fn restore(&self, path: &PathBuf, hash: &str) -> Result<(), RestoreError>;

    /// 回滚至上一个版本 (Rollback to previous version)
    async fn rollback(&self, path: &PathBuf) -> Result<VersionEntry, RestoreError>;

    /// 列出文件的所有版本 (List all versions for a file)
    async fn list_versions(&self, path: &PathBuf) -> Result<Vec<VersionEntry>, RestoreError>;

    /// 获取 CAS 存储中指定哈希的内容 (Get content by hash from CAS)
    async fn get_content(&self, hash: &str) -> Result<Vec<u8>, RestoreError>;

    /// 按策略清理过期版本 (Prune expired versions according to retention policy)
    async fn prune(&self, path: &PathBuf, policy: &RetentionPolicy) -> Result<PruneResult, RestoreError>;

    /// 清理所有文件的过期版本 (Prune all files according to retention policy)
    async fn prune_all(&self, policy: &RetentionPolicy) -> Result<PruneResult, RestoreError>;

    /// redirect 模式：将原始文件迁移到 original_store 并部署 wrapper
    /// (Redirect mode: move original to store and deploy wrapper script)
    async fn redirect_deploy(
        &self,
        target_path: &PathBuf,
        wrapper_template: &str,
    ) -> Result<VersionEntry, RestoreError>;

    /// redirect 模式：获取原始文件在 original_store 中的路径
    /// (Redirect mode: get the path to the original file in the store)
    async fn get_original_path(&self, target_path: &PathBuf) -> Result<PathBuf, RestoreError>;

    /// 获取存储统计信息 (Get storage statistics)
    async fn storage_stats(&self) -> Result<StorageStats, RestoreError>;
}

/// 清理结果 (Prune result)
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PruneResult {
    pub versions_removed: usize,
    pub bytes_freed: u64,
    pub files_affected: usize,
}

/// 存储统计信息 (Storage statistics)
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

### 4.3 ConfigProvider Trait — 配置管理接口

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

/// 配置管理接口 (Configuration management interface)
/// 生命周期: lock → parse → check version → migrate → resolve secrets → apply → unlock (per WP-5)
#[async_trait::async_trait]
pub trait ConfigProvider: Send + Sync {
    /// 从文件加载配置 (Load config from file)
    async fn load(&self, path: &PathBuf) -> Result<AppConfig, ConfigError>;

    /// 保存配置至文件 (Save config to file, format-preserving via toml_edit)
    async fn save(&self, path: &PathBuf, config: &AppConfig) -> Result<(), ConfigError>;

    /// 执行 schema 版本迁移 (Run schema version migration chain)
    async fn migrate(&self, config: &mut AppConfig) -> Result<bool, ConfigError>;

    /// 解析密钥引用 (Resolve secret references, e.g. keyring://service/key)
    async fn resolve_secret(&self, secret_ref: &str) -> Result<String, ConfigError>;

    /// 验证配置有效性 (Validate configuration)
    fn validate(&self, config: &AppConfig) -> Result<(), ConfigError>;

    /// 热重载配置 (Hot-reload config, triggered by SIGHUP)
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

### 4.4 ServiceManager Trait — 服务管理接口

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

/// 服务管理接口 (Service management interface)
/// 用户级服务优先 (systemd --user / LaunchAgent) (per WP-4)
#[async_trait::async_trait]
pub trait ServiceManager: Send + Sync {
    /// 安装为系统服务 (Install as system service)
    async fn install(&self, config: &ServiceConfig) -> Result<(), ServiceError>;

    /// 卸载系统服务 (Uninstall system service)
    async fn uninstall(&self, name: &str) -> Result<(), ServiceError>;

    /// 查询服务状态 (Query service status)
    async fn status(&self, name: &str) -> Result<ServiceStatus, ServiceError>;

    /// 启动服务 (Start service)
    async fn start(&self, name: &str) -> Result<(), ServiceError>;

    /// 停止服务 (Stop service)
    async fn stop(&self, name: &str) -> Result<(), ServiceError>;

    /// 重启服务 (Restart service)
    async fn restart(&self, name: &str) -> Result<(), ServiceError>;

    /// 获取服务日志路径 (Get service log path)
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

### 4.5 EventNotifier Trait — 事件通知接口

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

/// 事件通知接口 (Event notification interface)
/// SSE 广播 + 结构化日志 (per WP-3)
pub trait EventNotifier: Send + Sync {
    /// 发布事件至所有订阅者 (Broadcast event to all subscribers)
    fn notify(&self, event: SystemEvent);

    /// SSE 订阅通道 (Get SSE subscription channel)
    fn subscribe(&self) -> broadcast::Receiver<SystemEvent>;

    /// 查询最近事件历史 (Query recent event history)
    fn recent_events(&self, limit: usize) -> Vec<SystemEvent>;

    /// 当前活跃 SSE 连接数 (Get active SSE connection count)
    fn active_connections(&self) -> usize;
}
```

---

### 4.6 Deployer Trait — 远程部署接口

```rust
use std::path::{Path, PathBuf};

/// 导出包的内容描述 (Export bundle manifest)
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

/// SSH 连接目标 (SSH target)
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

/// 部署操作结果 (Deploy operation result)
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeployResult {
    pub files_transferred: usize,
    pub bytes_transferred: u64,
    pub guards_deployed: usize,
    pub remote_reloaded: bool,
    pub warnings: Vec<String>,
}

/// 远程部署接口 (Remote deployment interface)
/// 支持 export/import 本地文件和 SSH deploy/sync-from 远程设备
#[async_trait::async_trait]
pub trait Deployer: Send + Sync {
    /// 导出配置到归档文件 (Export config to archive file)
    /// 包含: config.toml + wrapper 模板 + 可选的版本历史和原始文件
    async fn export(&self, output: &Path, include_history: bool, include_originals: bool) -> Result<ExportBundle, DeployError>;

    /// 从归档文件导入配置 (Import config from archive file)
    /// 策略: 合并 (merge) 或覆盖 (overwrite) 已有配置
    async fn import(&self, archive: &Path, strategy: ImportStrategy) -> Result<DeployResult, DeployError>;

    /// 通过 SSH 将本地配置部署到远程设备 (Deploy local config to remote host via SSH)
    /// 流程: export → scp 传输 → 远程 import → 可选 reload
    async fn deploy(&self, target: &SshTarget) -> Result<DeployResult, DeployError>;

    /// 通过 SSH 从远程设备同步配置到本地 (Sync config from remote host to local)
    /// 流程: SSH 远程 export → scp 下载 → 本地 import
    async fn sync_from(&self, target: &SshTarget, strategy: ImportStrategy) -> Result<DeployResult, DeployError>;

    /// 列出已知远程设备 (List known remote hosts)
    fn list_hosts(&self) -> Vec<(String, SshTarget)>;

    /// 检查远程设备连通性和 ScriptGuard 版本 (Check remote host connectivity)
    async fn check_host(&self, target: &SshTarget) -> Result<RemoteStatus, DeployError>;
}

#[derive(Debug, Clone)]
pub enum ImportStrategy {
    /// 合并: 保留本地已有规则，仅添加新规则 (Keep existing rules, add new ones)
    Merge,
    /// 覆盖: 用导入的配置完全替换本地配置 (Replace local config entirely)
    Overwrite,
    /// 交互: 逐条确认冲突规则的处理方式 (Prompt for each conflicting rule)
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

## 5. 数据流 (Data Flow)

### 5.1 文件变更检测与恢复流程 (File Change Detection & Restore Flow)

```mermaid
sequenceDiagram
    participant FS as 文件系统<br/>File System
    participant NW as Notify Watcher
    participant DB as Debouncer<br/>(500ms-1s)
    participant HC as Hash Checker<br/>(blake3)
    participant LK as File Lock<br/>(fd-lock)
    participant BK as Backup Engine<br/>(CAS)
    participant AR as Atomic Restorer<br/>(tempfile)
    participant SSE as SSE Broadcaster
    participant UI as Web UI

    Note over FS,UI: 上游工具自更新覆盖用户文件 (Upstream tool overwrites user file)

    FS->>NW: inotify/kqueue 事件 (filesystem event)
    NW->>DB: 原始事件 (raw event)
    DB->>DB: 累积去抖 500ms-1s (accumulate & debounce)
    DB->>HC: 去抖后事件 (debounced event)

    HC->>HC: 计算 blake3 哈希 (compute blake3 hash)
    HC->>HC: 比对期望哈希 (compare with expected hash)

    alt 哈希不匹配 (hash mismatch — file was changed)
        HC->>LK: 请求咨询锁 (acquire advisory lock)
        LK-->>HC: 锁已获取 (lock acquired)

        HC->>BK: 备份当前文件至 CAS (backup current to CAS)
        BK->>BK: 计算哈希、存储内容、更新清单 (hash, store, update manifest)
        BK-->>HC: 备份完成，返回 VersionEntry

        HC->>AR: 执行恢复 (perform restore)
        AR->>AR: 将自定义内容写入临时文件 (write custom content to temp file)
        AR->>FS: 原子 rename 替换 (atomic rename)
        FS-->>AR: 替换成功 (rename success)

        AR->>HC: 恢复后验证哈希 (post-restore hash verification)

        HC->>LK: 释放锁 (release lock)
        LK-->>HC: 锁已释放 (lock released)

        HC->>SSE: 推送恢复完成事件 (emit RestoreCompleted event)
        SSE->>UI: SSE 事件流 (SSE event stream)
    else 哈希匹配 (hash matches — no action needed)
        HC->>HC: 忽略 (skip, file matches desired state)
    end

    Note over FS,UI: 周期性回退：每 60s blake3 全量校验 (Periodic fallback: full hash check every 60s)
```

### 5.2 Redirect 模式恢复流程 (Redirect Mode Restore Flow)

当 `method = "redirect"` 时，上游更新会覆盖 wrapper 脚本。恢复流程如下：

```mermaid
sequenceDiagram
    participant FS as 文件系统<br/>File System
    participant HC as Hash Checker
    participant LK as File Lock
    participant BK as Backup Engine
    participant OS as Original Store
    participant AR as Atomic Restorer
    participant SSE as SSE Broadcaster

    Note over FS,SSE: 上游自更新覆盖了 wrapper 脚本 (Upstream update overwrites wrapper script)

    FS->>HC: 文件变更事件 (file change event)
    HC->>HC: blake3 哈希检查 → wrapper 已被替换 (wrapper was overwritten)

    HC->>LK: 获取锁 (acquire lock)

    HC->>BK: 备份被覆盖的 wrapper 到 CAS (backup overwritten wrapper to CAS)
    BK-->>HC: VersionEntry (source: UpstreamUpdate)

    HC->>OS: 将新的上游文件 mv 到 original_store (mv new upstream file to original_store)
    Note over OS: originals/claude.orig ← 新版本<br/>保留旧版本到 CAS (old version backed up to CAS)

    HC->>AR: 重新写入 wrapper 脚本 (re-deploy wrapper script)
    Note over AR: 模板渲染 {{original}} → 实际路径<br/>(template: render {{original}} → actual path)
    AR->>FS: 原子 rename (atomic rename)

    HC->>LK: 释放锁 (release lock)
    HC->>SSE: 推送 RedirectRestored 事件

    Note over FS,SSE: wrapper 恢复，exec 指向新版原始文件 (wrapper restored, exec points to updated original)
```

### 5.3 版本清理流程 (Version Prune Flow)

版本清理支持三种触发模式：手动 (manual)、定期 (periodic)、阈值 (threshold)。

```mermaid
sequenceDiagram
    participant TRG as 触发源<br/>(CLI / Timer / Threshold)
    participant REST as Restorer
    participant CAS as CAS Store
    participant OS as Original Store
    participant MF as Manifest Manager
    participant SSE as SSE Broadcaster

    TRG->>REST: prune_all(policy)

    REST->>MF: 遍历所有文件的版本清单 (iterate all file manifests)

    loop 每个受守护文件 (for each guarded file)
        MF-->>REST: 版本列表 (version list)
        REST->>REST: 按策略筛选待删除版本 (filter by policy)
        Note over REST: 1. 保留最近 keep_versions 个<br/>2. 删除超过 keep_days 天的<br/>3. protect_manual_backups → 跳过手动备份

        loop 每个待删除版本 (for each expired version)
            REST->>CAS: 删除 CAS 对象 (delete CAS object)
            REST->>MF: 从清单移除条目 (remove manifest entry)
        end

        alt redirect 模式且有过期原始文件 (redirect mode with expired originals)
            REST->>OS: 清理旧版本原始文件 (prune old original versions)
            Note over OS: 始终保留最新的原始文件<br/>(always keep the latest original)
        end
    end

    REST->>REST: 统计释放空间 (calculate freed space)
    REST-->>TRG: PruneResult { versions_removed, bytes_freed }
    REST->>SSE: 推送 PruneCompleted 事件
```

### 5.4 配置热重载流程 (Config Hot-Reload Flow)

```mermaid
sequenceDiagram
    participant SIG as Signal Handler
    participant CM as Config Manager
    participant LK as File Lock
    participant VM as Version Migrator
    participant SR as Secret Resolver
    participant DC as Daemon Core

    SIG->>CM: SIGHUP 信号 (SIGHUP signal)
    CM->>LK: 获取配置文件锁 (acquire config file lock)
    CM->>CM: 解析 TOML (parse TOML)
    CM->>VM: 检查 schema 版本 (check schema version)

    alt 需要迁移 (migration needed)
        VM->>VM: 执行迁移链 (run migration chain)
        VM-->>CM: 迁移完成 (migration complete)
    end

    CM->>SR: 解析密钥引用 (resolve secret_ref URIs)
    SR-->>CM: 密钥已解析 (secrets resolved)
    CM->>CM: 验证配置 (validate config)
    CM->>DC: 应用新配置 (apply new config)
    CM->>LK: 释放锁 (release lock)
    DC->>DC: 重新初始化 Watcher 目标列表 (reinitialize watch targets)
```

---

## 6. TOML 配置 Schema (TOML Config Schema)

```toml
# ScriptGuard 配置文件 (Configuration File)
# 路径: ~/.config/scriptguard/config.toml

# Schema 版本，用于自动迁移 (Schema version for auto-migration)
version = 3

[global]
# 日志级别 (Log level): trace, debug, info, warn, error
log_level = "info"
# CAS 存储目录 (CAS store directory)
data_dir = "~/.local/share/scriptguard"
# redirect 模式原始文件存储目录 (Original file store for redirect method)
original_store = "~/.local/share/scriptguard/originals"
# 每个文件保留的最大版本数 (Max versions to keep per file)
max_versions = 50
# 哈希校验回退周期，秒 (Hash check fallback interval in seconds, per WP-1)
hash_check_interval = 60
# 去抖窗口，毫秒 (Debounce window in milliseconds, per WP-1)
debounce_ms = 500

# ============================================================
# 版本清理策略 (Version Retention Policy)
# 控制 CAS 存储和 original_store 的历史版本生命周期管理
# ============================================================
[global.retention]
# 清理模式 (Retention mode):
#   "manual"    — 仅通过 CLI 或 Web UI 手动触发清理
#   "periodic"  — 按固定时间间隔自动清理
#   "threshold" — 当版本数或磁盘占用超过阈值时自动清理
mode = "periodic"
# 自动清理间隔，秒 (Auto-prune interval in seconds, only for mode = "periodic")
prune_interval_secs = 86400
# 每个文件保留的最大版本数 (Max versions per file, used by periodic and threshold modes)
keep_versions = 50
# 版本最长保留天数，0 = 无限 (Max age in days, 0 = no limit)
keep_days = 90
# 磁盘占用上限 MB，0 = 无限 (Disk usage limit MB, 0 = no limit, only for mode = "threshold")
max_disk_mb = 500
# 是否保留手动备份不被自动清理 (Protect manual backups from auto-prune)
protect_manual_backups = true

[web]
# 是否启用 Web 管理界面 (Enable web management UI)
enabled = true
# 监听地址 (Listen address)
bind = "127.0.0.1"
# 监听端口 (Listen port)
port = 9876
# 是否启用 TLS (Enable TLS, per WP-6: rustls)
tls = false
# TLS 证书路径 (TLS certificate path)
# tls_cert = "/path/to/cert.pem"
# TLS 私钥路径 (TLS key path)
# tls_key = "/path/to/key.pem"

# ============================================================
# 守护规则 (Guard Rules)
# 每个 [[guard]] 定义一个受守护的文件
# ============================================================

[[guard]]
# 规则名称 (Rule name)
name = "claude-cli"
# 受守护文件路径 (Guarded file path)
path = "~/.local/bin/claude"
# 是否启用 (Enable this rule)
enabled = true
# 注入方式 (Injection method):
#   "redirect" — 将原始文件 mv 到 original_store，用 wrapper 脚本替代原始路径（推荐，适用于二进制文件和脚本）
#   "prepend"  — 在原文件内容前插入自定义内容（仅适用于文本脚本）
#   "append"   — 在原文件内容后追加自定义内容
#   "replace"  — 完全替换原文件内容
#   "patch"    — 基于 diff 精确修补（P3 阶段实现）
method = "redirect"
# wrapper 脚本模板 (Wrapper script template)
# {{original}} 会被替换为原始文件在 original_store 中的实际路径
wrapper = """
#!/bin/bash
export ANTHROPIC_API_KEY="$(keyring://scriptguard/anthropic_api_key)"
export CLAUDE_CODE_USE_BEDROCK=1
exec {{original}} "$@"
"""
# 恢复后执行的命令 (Command to run after restore, optional)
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
# 密钥引用 (Secret References, per WP-5)
# ============================================================

[secrets]
# 密钥后端 (Secret backend): "keyring" | "age" | "env"
backend = "keyring"
# age 加密文件路径 (age encrypted file path, used when backend = "age")
# age_identity = "~/.config/scriptguard/age-identity.txt"
# age_recipients = "~/.config/scriptguard/age-recipients.txt"

# ============================================================
# 同步设置 (Sync Settings, per WP-5)
# ============================================================

[sync]
# 是否启用云端同步 (Enable cloud sync)
enabled = false
# 主同步方式 (Primary sync method): "git" | "s3"
method = "git"

[sync.git]
# 远程仓库地址 (Remote repository URL)
remote = "git@github.com:user/scriptguard-config.git"
# 同步分支 (Sync branch)
branch = "main"
# 自动推送间隔，秒 (Auto-push interval in seconds, 0 = manual only)
auto_push_interval = 0

[sync.s3]
# S3-compatible 端点 (S3-compatible endpoint)
# endpoint = "https://s3.amazonaws.com"
# bucket = "my-scriptguard-backup"
# prefix = "configs/"
# access_key_ref = "keyring://scriptguard/s3_access_key"
# secret_key_ref = "keyring://scriptguard/s3_secret_key"

# ============================================================
# 远程部署设置 (Remote Deploy Settings)
# 支持将守护配置导出、导入、通过 SSH 部署到远程设备
# ============================================================

[deploy]
# 导出时包含的内容 (What to include in export bundle)
include_config = true         # config.toml
include_wrapper_templates = true  # wrapper 脚本模板
include_version_history = false   # CAS 版本历史（可能很大）
include_originals = false         # 原始二进制文件（通常不需要，远程设备有自己的上游版本）

# 导出格式 (Export format): "tar.gz" | "zip"
export_format = "tar.gz"

# SSH 默认配置 (SSH defaults for deploy/sync-from)
[deploy.ssh]
# 默认用户名 (Default SSH user, 空 = 使用当前系统用户)
user = ""
# SSH 端口 (SSH port)
port = 22
# SSH 密钥路径 (SSH identity file, 空 = 使用 ssh-agent 默认)
identity_file = ""
# 远程 ScriptGuard 配置目录 (Remote config directory)
remote_config_dir = "~/.config/scriptguard"
# 远程 ScriptGuard 数据目录 (Remote data directory)
remote_data_dir = "~/.local/share/scriptguard"
# 部署后自动重载远程服务 (Auto-reload remote daemon after deploy)
auto_reload = true

# 已知远程设备列表 (Known remote hosts)
[[deploy.hosts]]
alias = "workstation"
host = "192.168.1.100"
user = "dev"
# 部署时是否跳过密钥 (Skip secrets on deploy — secrets must be set up separately on each host)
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

## 7. API 设计 (API Design)

### 7.1 REST API 端点表 (REST API Endpoint Table)

| 方法 (Method) | 路径 (Path) | 描述 (Description) | 请求体 (Request) | 响应 (Response) |
|:---:|---|---|---|---|
| `GET` | `/` | 管理界面首页 (Dashboard HTML page) | — | HTML (askama 模板) |
| `GET` | `/api/status` | 系统状态摘要 (System status summary) | — | `{ "uptime_secs", "watched_files", "active_guards", "last_event" }` |
| `GET` | `/api/files` | 受守护文件列表 (List guarded files) | — | `[{ "name", "path", "enabled", "status", "last_check" }]` |
| `GET` | `/api/files/:name` | 单个守护规则详情 (Guard rule details) | — | `{ "name", "path", "method", "content", "current_hash", "versions_count" }` |
| `PUT` | `/api/files/:name` | 更新守护规则 (Update guard rule) | `{ "enabled?", "method?", "content?" }` | `{ "ok": true }` |
| `GET` | `/api/rules` | 所有守护规则配置 (All guard rules config) | — | `[GuardRule]` |
| `POST` | `/api/rules` | 创建新守护规则 (Create new guard rule) | `GuardRule` | `{ "ok": true, "name": "..." }` |
| `DELETE` | `/api/rules/:name` | 删除守护规则 (Delete guard rule) | — | `{ "ok": true }` |
| `GET` | `/api/history/:name` | 文件版本历史 (File version history) | Query: `?limit=20` | `[VersionEntry]` |
| `GET` | `/api/history/:name/:hash` | 获取特定版本内容 (Get specific version content) | — | `{ "hash", "content_base64", "timestamp" }` |
| `POST` | `/api/rollback/:name` | 回滚至上一版本 (Rollback to previous version) | — | `{ "ok": true, "restored_to": "hash" }` |
| `POST` | `/api/rollback/:name/:hash` | 回滚至指定版本 (Rollback to specific version) | — | `{ "ok": true, "restored_to": "hash" }` |
| `POST` | `/api/check` | 手动触发全量校验 (Trigger manual full check) | — | `{ "checked": N, "restored": N }` |
| `GET` | `/api/config` | 获取当前配置 (Get current config) | — | `AppConfig` (已脱敏 secrets) |
| `PUT` | `/api/config` | 更新配置 (Update config) | `Partial<AppConfig>` | `{ "ok": true }` |
| `POST` | `/api/config/reload` | 触发配置热重载 (Trigger config hot-reload) | — | `{ "ok": true }` |
| `POST` | `/api/prune` | 手动触发全量版本清理 (Trigger manual prune for all files) | `{ "keep_versions?", "keep_days?" }` | `PruneResult` |
| `POST` | `/api/prune/:name` | 手动触发单文件版本清理 (Trigger manual prune for one file) | `{ "keep_versions?", "keep_days?" }` | `PruneResult` |
| `GET` | `/api/storage` | 存储统计信息 (Storage statistics) | — | `StorageStats` |
| `GET` | `/api/retention` | 获取版本清理策略 (Get retention policy) | — | `RetentionPolicy` |
| `PUT` | `/api/retention` | 更新版本清理策略 (Update retention policy) | `RetentionPolicy` | `{ "ok": true }` |
| `POST` | `/api/deploy/export` | 导出配置包 (Export config bundle) | `{ "include_history?", "include_originals?" }` | Binary (tar.gz/zip 下载) |
| `POST` | `/api/deploy/import` | 导入配置包 (Import config bundle) | Multipart file + `{ "strategy": "merge\|overwrite" }` | `DeployResult` |
| `POST` | `/api/deploy/push/:alias` | SSH 部署到远程设备 (Deploy to remote host) | — | `DeployResult` |
| `POST` | `/api/deploy/pull/:alias` | 从远程设备同步 (Sync from remote host) | `{ "strategy": "merge\|overwrite" }` | `DeployResult` |
| `GET` | `/api/deploy/hosts` | 列出已知远程设备 (List known hosts) | — | `[{ "alias", "host", "status" }]` |
| `POST` | `/api/deploy/hosts/:alias/check` | 检查远程设备连通性 (Check remote host) | — | `RemoteStatus` |
| `GET` | `/events` | SSE 事件流 (SSE event stream, per WP-3) | — | `text/event-stream` |

### 7.2 SSE 事件格式 (SSE Event Format)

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

### 7.3 错误响应格式 (Error Response Format)

```json
{
  "error": {
    "code": "RULE_NOT_FOUND",
    "message": "Guard rule 'cursor-cli' not found",
    "details": null
  }
}
```

HTTP 状态码约定 (HTTP Status Code Conventions):

| 状态码 | 语义 |
|--------|------|
| `200` | 成功 (OK) |
| `201` | 已创建 (Created) |
| `400` | 请求参数无效 (Bad Request) |
| `404` | 资源不存在 (Not Found) |
| `409` | 冲突，如文件锁竞争 (Conflict) |
| `500` | 内部错误 (Internal Server Error) |

---

## 8. Cargo.toml 依赖 (Cargo.toml Dependencies)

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

## 9. 构建与分发 (Build & Distribution)

### 9.1 CI 构建矩阵 (CI Build Matrix) — per WP-6

| 目标 (Target) | 运行环境 (Runner) | 工具链 (Toolchain) | 链接方式 (Linking) | 产物名 (Artifact) |
|---|---|---|---|---|
| `x86_64-unknown-linux-musl` | `ubuntu-latest` | `stable` + musl-tools | 静态链接 (static) | `scriptguard-linux-x86_64` |
| `aarch64-unknown-linux-musl` | `ubuntu-latest` | `stable` + cross | 静态链接 (static) | `scriptguard-linux-aarch64` |
| `aarch64-apple-darwin` | `macos-14` (M1 native) | `stable` | 动态链接 (dynamic) | `scriptguard-macos-aarch64` |

### 9.2 Release Profile 优化 (Release Profile Optimization)

```
opt-level=3    → 最高优化级别 (Maximum optimization)
lto=true       → 链接时优化，减小体积 (Link-time optimization)
codegen-units=1 → 单代码生成单元，最大化 LTO 效果
panic=abort    → 移除 unwinding 表，减小体积
strip=true     → 移除调试符号 (Strip debug symbols)
```

预估二进制体积 (Estimated binary size)：

| 目标 | 预估体积 |
|------|----------|
| Linux musl (无 Web UI) | ~5-7 MB |
| Linux musl (含 Web UI) | ~8.5-12.5 MB |
| macOS (含 Web UI) | ~7-10 MB |

### 9.3 CI 加速 (CI Acceleration) — per WP-6

- **`sccache`** 编译缓存，跨构建复用编译产物
- **Cargo registry 缓存** 避免重复下载依赖
- **并行矩阵构建** 三个目标同时构建

### 9.4 分发渠道 (Distribution Channels) — per WP-6

| 渠道 | 方式 | 适用场景 |
|------|------|----------|
| **GitHub Releases** | 预编译二进制 + 安装脚本 (`install.sh`) | 主要分发渠道 |
| **Homebrew Tap** | `brew install user/tap/scriptguard` | macOS 用户 |
| **cargo-binstall** | `cargo binstall scriptguard` | Rust 开发者 |
| **cargo install** | `cargo install scriptguard` | 源码编译 |

安装脚本示例 (Install script example):

```bash
curl -fsSL https://raw.githubusercontent.com/user/scriptguard/main/install.sh | bash
```

---

## 10. 实施路线图 (Implementation Roadmap)

### Phase 1: 核心守护能力 (Core Guardian) — 优先级: P0

> 目标：实现最小可行的文件监控与自动恢复功能

- [ ] 项目脚手架：Cargo workspace 初始化、CI 基础设施
- [ ] Watcher 模块：`notify` 集成 + debouncer + blake3 hash checker
- [ ] Restorer 模块：CAS 存储 + JSON 清单 + 原子恢复
- [ ] Redirect 注入模式：mv 原始文件 + wrapper 脚本部署 + 自动恢复
- [ ] 配置加载：TOML 解析 + guard 规则定义（含 redirect/prepend/append/replace）
- [ ] CLI 入口：`scriptguard run` 前台运行
- [ ] 单元测试 + 集成测试覆盖

**交付物 (Deliverable):** 可以前台运行并守护文件的 CLI 工具

### Phase 2: 服务与配置管理 (Service & Config) — 优先级: P1

> 目标：支持作为系统服务运行，完善配置管理

- [ ] Service Integrator：systemd / launchd 服务注册
- [ ] `scriptguard install-service` / `uninstall-service` 命令
- [ ] `scriptguard export` / `scriptguard import` 命令
- [ ] `scriptguard deploy <alias>` / `scriptguard sync-from <alias>` SSH 远程部署命令
- [ ] 信号处理：SIGHUP 配置热重载、SIGTERM 优雅退出
- [ ] sd-notify watchdog 集成
- [ ] Config migration 链 (version-migrate)
- [ ] Secret resolver (keyring + age fallback)

**交付物:** `scriptguard install-service && scriptguard start` 完整服务生命周期

### Phase 3: Web 管理界面 (Web UI) — 优先级: P1

> 目标：提供可观测性与管理能力的 Web 界面

- [ ] Axum 路由框架搭建
- [ ] REST API 实现 (files, rules, history, rollback)
- [ ] SSE 事件广播
- [ ] Askama HTML 模板 + htmx 前端
- [ ] rust-embed 静态资源嵌入
- [ ] API 集成测试

**交付物:** `http://127.0.0.1:9876` 可用管理界面

### Phase 4: 跨平台构建与分发 (Cross-Platform & Distribution) — 优先级: P2

> 目标：完成三平台构建流水线与分发渠道

- [ ] GitHub Actions CI 矩阵 (3 targets)
- [ ] musl 静态链接 + mimalloc
- [ ] Release profile 优化
- [ ] sccache 集成
- [ ] GitHub Releases 自动发布
- [ ] Homebrew tap + cargo-binstall 元数据
- [ ] 安装脚本 (`install.sh`)

**交付物:** 三平台预编译二进制 + 一键安装

### Phase 5: 高级特性 (Advanced Features) — 优先级: P3

> 目标：配置同步、增强安全、生态扩展

- [ ] Git-based 配置同步
- [ ] S3 备份 (可选)
- [ ] SSH deploy/sync-from Web UI 面板
- [ ] 远程设备管理 (hosts 列表、连通性检查、批量部署)
- [ ] 版本清理策略 (retention policy)：manual / periodic / threshold 三种模式
- [ ] `scriptguard prune` CLI 命令 + Web UI 清理入口
- [ ] 存储统计面板 (storage stats dashboard)
- [ ] 权限控制与安全审计日志
- [ ] `patch` 注入方式支持 (diff-based)
- [ ] 插件/Hook 系统 (post_restore_cmd 增强)
- [ ] Shell 补全 (bash/zsh/fish)

**交付物:** 完整功能的 v1.0 发布

---

> **文档生成时间 (Document generated):** 2026-03-31
> **基于调研报告 (Based on):** WP-1 (文件监控), WP-2 (文件安全), WP-3 (Web UI), WP-4 (系统服务), WP-5 (配置管理), WP-6 (跨平台构建)
