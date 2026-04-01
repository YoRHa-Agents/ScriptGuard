# 配置管理与迁移调研报告 (Config Management & Migration Research)

> **项目**: ScriptGuard — Rust 守护进程，监控托管脚本文件并在上游更新覆盖时自动恢复自定义修改  
> **前置依赖**: WP-2 文件安全调研结论（通过 `tempfile::NamedTempFile::persist()` 实现原子写入、blake3 完整性哈希、`fd-lock` 咨询锁、内容寻址存储模式）  
> **调研日期**: 2026-03-31

---

## 目录

1. [概述](#1-概述)
2. [配置格式选型](#2-配置格式选型)
3. [Schema 版本管理与迁移策略](#3-schema-版本管理与迁移策略)
4. [密钥存储](#4-密钥存储)
5. [云端同步与冲突解决](#5-云端同步与冲突解决)
6. [ScriptGuard 推荐方案](#6-scriptguard-推荐方案)
7. [参考文献](#7-参考文献)

---

## 1. 概述

ScriptGuard 需要一个配置系统，涵盖守护规则 (guard rules)（监控哪些文件、应用什么修改）、全局守护设置 (global settings)（轮询间隔、日志级别、备份保留数）、Web 服务器参数（绑定地址、端口、认证）以及系统服务集成选项。配置必须支持人工编辑、跨机器移植，并具备抗损坏能力。

**本报告核心结论：**

| 领域 | 推荐方案 | 理由 |
|------|---------|------|
| **格式** | TOML（使用 `toml` v1.1.0 + `toml_edit` v0.23.7） | Rust 生态标准，原生注释支持，显式类型避免 YAML 隐式转换陷阱 |
| **Schema 版本管理** | 显式 `schema_version` 字段 + `version-migrate` crate | 类型安全的迁移链，支持多格式 serde |
| **密钥存储** | OS 密钥环 (keyring)（`keyring` v3.6.3）+ `secret_ref` URI 模式 | 跨平台，配置文件中零明文密钥 |
| **云端同步** | 基于 Git 的同步（主要）+ 可选 S3 备份 | 复用已有 VCS 基础设施；三方合并解决冲突 |

所有配置文件写入必须使用 WP-2 中确立的原子写入模式：`tempfile::NamedTempFile` → `file.sync_all()` → `persist()`。配置完整性必须通过与配置文件一同存储的 blake3 校验和来验证。并发配置访问必须通过 `fd-lock` 咨询锁保护<sup>[WP-2]</sup>。

---

## 2. 配置格式选型

### 2.1 候选方案概述

ScriptGuard 的配置必须支持用户手动编辑，支持内联注释 (inline comments) 以提供文档说明，并与 Rust serde 生态良好集成。评估三种格式：TOML、YAML 和 JSON5。

### 2.2 对比表

| 评估维度 | TOML | YAML | JSON5 |
|---------|------|------|-------|
| **主要 Crate** | `toml` v1.1.0<sup>[1]</sup> | `yaml_serde`（社区分支）<sup>[3]</sup> | `serde_json5` v0.2.1<sup>[5]</sup> |
| **Crate 下载量（累计）** | 5.48 亿+<sup>[1]</sup> | 新兴（已弃用 crate 的分支） | 196 万<sup>[5]</sup> |
| **Crate 健康度** | ✅ 活跃维护，MSRV 1.85<sup>[1]</sup> | ⚠️ `serde_yaml` 已弃用；`serde_yml` 存在 RustSec 安全公告 RUSTSEC-2025-0068<sup>[3]</sup>；`yaml_serde` 为推荐分支<sup>[3]</sup> | ⚠️ 原 `json5` crate 已停止维护（RUSTSEC-2025-0120）<sup>[5]</sup>；`serde_json5` 为维护中的替代品 |
| **内联注释** | ✅ `#` 注释，`toml_edit` 完整保留<sup>[8]</sup> | ✅ `#` 注释 | ✅ `//` 和 `/* */` 注释 |
| **人类可读性** | ✅ 显式 key=value，清晰的 section 头<sup>[9]</sup> | ✅ 缩进式，简洁<sup>[9]</sup> | ⚠️ JSON 式冗余（花括号、引号）<sup>[9]</sup> |
| **隐式类型转换** | ✅ 无 — 显式类型<sup>[9]</sup> | ❌ `no` → false, `1.0` → float, 挪威问题 (Norway problem)<sup>[9]</sup> | ✅ 无 |
| **嵌套结构** | ✅ `[section.subsection]` + 表数组 `[[array]]`<sup>[1]</sup> | ✅ 通过缩进实现深层嵌套 | ✅ 原生 JSON 嵌套 |
| **错误消息** | ✅ 行号/列号 + 上下文<sup>[1]</sup> | ⚠️ 因实现而异；缩进错误提示可能晦涩 | ⚠️ 因实现而异 |
| **格式保留编辑** | ✅ `toml_edit` v0.23.7（3.54 亿+下载量）<sup>[8]</sup> | ❌ 无成熟 crate | ❌ 无成熟 crate |
| **Rust 生态先例** | ✅ `Cargo.toml`, `rustfmt.toml`, `clippy.toml`, `rust-analyzer`<sup>[10]</sup> | ⚠️ 主要用于 DevOps 工具（k8s, docker-compose） | ❌ Rust 生态中极少采用 |

### 2.3 格式保留编辑 (Format-Preserving Editing)

ScriptGuard 的关键需求是通过 CLI 或 Web UI 进行程序化配置更新（如添加新守护规则），同时保留用户注释和格式。`toml_edit` crate (v0.23.7) 提供了这一能力：

```rust
use toml_edit::DocumentMut;

let toml_str = std::fs::read_to_string("config.toml")?;
let mut doc = toml_str.parse::<DocumentMut>()?;

doc["guard"]["rules"]["new_rule"]["path"] = toml_edit::value("/usr/local/bin/target");
doc["guard"]["rules"]["new_rule"]["action"] = toml_edit::value("restore");

// 输出中注释和空白格式被完整保留
let output = doc.to_string();
```

Cargo 本身也使用此 crate（Cargo PR #13402 修复了 `toml_edit` 中的注释重复 bug<sup>[8]</sup>），验证了其生产就绪性。

YAML 和 JSON5 在 Rust 中均无同等水平的格式保留编辑库。

### 2.4 YAML 生态风险评估

截至 2026 年，Rust 中的 YAML 生态处于动荡状态：

1. **`serde_yaml`**（David Tolnay 维护）：自 2024 年起已弃用并归档，版本锁定在 0.9.34+deprecated<sup>[3]</sup>
2. **`serde_yml`**：被标记为不安全 (unsound)，RustSec 公告 RUSTSEC-2025-0068 — 可导致段错误<sup>[3]</sup>
3. **`yaml_serde`**：YAML 官方组织的维护分支，推荐作为直接替代品<sup>[3]</sup>

即使使用 `yaml_serde`，采用 YAML 也会引入来自碎片化生态的供应链风险。TOML 的单一、维护良好的 crate（`toml`，由 Rust 项目贡献者维护）提供了更优的稳定性。

### 2.5 建议的 TOML 配置结构

```toml
# ScriptGuard 配置文件
# 文档: https://github.com/user/scriptguard/wiki/configuration
schema_version = 2

[global]
poll_interval_secs = 300     # 回退轮询间隔（主要使用文件系统事件）
log_level = "info"           # trace | debug | info | warn | error
backup_retention_count = 10  # 每个守护文件保留的备份数量

[web]
enabled = true
bind = "127.0.0.1"
port = 9876
# 认证令牌存储在 OS 密钥环中 — 此处仅为引用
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

### 2.6 结论

**TOML 是 ScriptGuard 配置格式的明确首选**：
- Rust 生态主导先例（Cargo, rustfmt, clippy）<sup>[10]</sup>
- 成熟、无单一维护者风险的 crate，累计 5.48 亿+下载量<sup>[1]</sup>
- `toml_edit` 实现程序化更新而不破坏用户注释<sup>[8]</sup>
- 无隐式类型转换陷阱<sup>[9]</sup>
- YAML 碎片化的 crate 生态是潜在负债<sup>[3]</sup>

---

## 3. Schema 版本管理与迁移策略

### 3.1 问题描述

ScriptGuard 的配置 Schema 会随版本演进。用户升级时不应手动重写配置文件。迁移系统须满足：

- 检测当前 schema 版本
- 应用顺序迁移（v1→v2→v3→...→vN）
- 尽可能保留用户注释和格式
- 为缺失字段提供合理默认值
- 绝不损坏或丢失配置数据

### 3.2 先例分析

| 工具 | 版本管理方式 | 迁移机制 | 参考 |
|------|------------|---------|------|
| **Cargo** | 无显式版本字段；使用 `edition` 处理语言级破坏性变更 | 向后兼容添加；废弃字段被静默忽略 | [Cargo 更新日志](https://doc.rust-lang.org/cargo/CHANGELOG.html)<sup>[10]</sup> |
| **rustfmt** | 无版本字段 | 新选项的默认值与旧行为匹配 | rustfmt 仓库 |
| **docker-compose** | 显式 `version: "3.8"` 字段（在 Compose V2 中已弃用） | 解析器识别多个 schema 版本 | [Compose 规范](https://docs.docker.com/compose/compose-file/04-version-and-name/) |
| **chezmoi** | 无显式 schema 版本；使用模板系统处理跨机器差异 | 三方合并 (three-way merge) 解决冲突 | [chezmoi 文档](https://chezmoi.io/user-guide/tools/merge)<sup>[16]</sup> |
| **Vector** | 内部标记枚举 (internally tagged enums) + `serde(untagged)` 回退兼容旧 schema | 自定义 `configurable` 宏实现版本感知反序列化 | [Vector PR #23575](https://github.com/vectordotdev/vector/pull/23575)<sup>[11]</sup> |

### 3.3 Rust Crate 迁移方案对比

| Crate | 版本 | 方式 | 优势 | 不足 |
|-------|------|------|------|------|
| **version-migrate** | 0.18.2<sup>[12]</sup> | `MigratesTo` trait + `#[derive(Versioned)]` | 类型安全；支持多格式（JSON/TOML/YAML）；异步支持；旧数据回退 | 较新；社区规模较小 |
| **serde-evolve** | latest<sup>[13]</sup> | 派生宏 + `From`/`TryFrom` traits | 分离传输格式与领域类型；使用标准 Rust trait | 文档较少 |
| **pro_serde_versioned** | latest<sup>[14]</sup> | `VersionedSerialize`/`VersionedDeserialize` | 适合枚举变体递增的场景 | 主要面向枚举，非结构体迁移 |
| **手动**（基于枚举） | N/A | `#[serde(tag = "schema_version")]` 枚举分发 | 完全控制；无额外依赖 | 样板代码多；容易出错 |

### 3.4 推荐迁移架构

`version-migrate` crate 最适合 ScriptGuard 的需求。推荐模式如下：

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
    backup_retention_count: u32,  // 新增字段
    guard_rules: Vec<GuardRuleV2>,
    web: Option<WebConfig>,       // 新增 section
}

impl MigratesTo<ConfigV2> for ConfigV1 {
    fn migrate(self) -> ConfigV2 {
        ConfigV2 {
            poll_interval_secs: self.poll_interval_secs,
            log_level: self.log_level,
            backup_retention_count: 10,  // 合理默认值
            guard_rules: self.guard_rules.into_iter()
                .map(|r| r.into())
                .collect(),
            web: None,  // 升级时默认禁用
        }
    }
}

fn load_config(path: &str) -> Result<ConfigV2, Error> {
    let raw = std::fs::read_to_string(path)?;
    // 自动检测版本并按迁移链执行迁移
    let config: ConfigV2 = Migrator::from_toml(&raw)?;
    Ok(config)
}
```

### 3.5 迁移工作流

集成 WP-2 安全模式的完整迁移工作流：

1. **读取**: 加载配置文件，根据存储的哈希验证 blake3 校验和
2. **解析版本**: 从原始 TOML 中提取 `schema_version` 字段
3. **迁移**: 通过 `version-migrate` 应用顺序迁移函数
4. **原子写入**: 使用 `tempfile::NamedTempFile` → `sync_all()` → `persist()`（WP-2 模式<sup>[WP-2]</sup>）
5. **更新校验和**: 计算并存储新的 blake3 哈希
6. **加锁**: 将整个 读取-迁移-写入 周期包裹在 `fd-lock` 咨询锁中<sup>[WP-2]</sup>

### 3.6 向后兼容策略

- **始终增量添加**: 新字段使用 `Option<T>` 配合 `#[serde(default)]`，旧配置可无错解析
- **弃用周期**: 废弃字段在至少 2 个主版本内仍被接受，但以日志警告提示
- **启动时自动迁移**: ScriptGuard 检测到旧 schema 版本时自动运行迁移，并通过日志和 Web UI 通知用户
- **迁移前备份**: 始终将迁移前的配置存入内容寻址存储 (content-addressable store)（WP-2 模式<sup>[WP-2]</sup>）

---

## 4. 密钥存储

### 4.1 问题描述

ScriptGuard 管理敏感值：注入到被守护脚本中的 API 密钥、Web UI 认证令牌以及云端同步凭据。这些数据绝不能以明文形式出现在配置文件中，以防被意外提交到版本控制或通过云同步泄露。

### 4.2 对比表

| 评估维度 | OS 密钥环 (keyring) (`keyring` crate) | 加密配置文件 (`age` / `chacha20poly1305`) | 环境变量 | 密钥引用模式 (Secret Reference) |
|---------|--------------------------------------|------------------------------------------|---------|-------------------------------|
| **Crate** | `keyring` v3.6.3（稳定版），v4.0.0-rc.3<sup>[6]</sup> | `age` crate (age-encryption.org/v1)<sup>[17]</sup> / `chacha20poly1305` v0.11.0-rc.3<sup>[18]</sup> | N/A（标准库） | 以 keyring/env 为后端的模式 |
| **安全级别** | ✅ macOS 硬件支持（Secure Enclave）；Linux 内核保护（keyutils） | ✅ 强加密（age 中 X25519 + ChaCha20-Poly1305；chacha20poly1305 直接 AEAD） | ⚠️ 在 `/proc/<pid>/environ` 中可见，子进程继承 | 取决于后端 |
| **跨平台** | ✅ Linux（Secret Service / keyutils）、macOS（Keychain）、Windows（Credential Store）<sup>[6]</sup> | ✅ 纯 Rust，全平台运行 | ✅ 通用 | ✅ 抽象层 |
| **用户体验** | ✅ 透明 — 设置一次，自动访问 | ⚠️ 每次守护进程启动需输入密码（或管理密钥文件） | ⚠️ 需在 shell 配置 / systemd unit 中设置 | ✅ 两全其美 — 通过 URI 透明访问 |
| **无头服务器** | ⚠️ Linux 需要 D-Bus 来使用 Secret Service；`keyutils` 后端无此依赖<sup>[6]</sup> | ✅ 无系统服务依赖 | ✅ 无系统服务依赖 | 取决于后端 |
| **云同步** | ❌ OS 专属，不可移植 | ✅ 加密文件可安全同步 | ❌ 不可移植 | ✅ 可移植引用，后端特定密钥 |
| **配置分离** | ✅ 密钥存储在配置文件之外 | ⚠️ 密钥与配置一同嵌入加密文件 | ✅ 完全分离 | ✅ 配置中只含引用 |

### 4.3 推荐方案：密钥引用模式 (Secret Reference Pattern)

最清晰的架构是将配置中的密钥*引用*与密钥*存储*分离：

```toml
# 配置文件只包含引用 — 可安全同步/提交
[guard.inject]
variables = { API_KEY = { source = "keyring", key = "scriptguard/api_key" } }

[web]
auth = { type = "keyring", key = "scriptguard/web_token" }

[sync]
credentials = { type = "env", var = "SCRIPTGUARD_SYNC_TOKEN" }
```

运行时，ScriptGuard 通过 `SecretResolver` trait 解析引用：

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

**解析优先级**：
1. 环境变量（最高优先级 — 允许 CI/CD 覆盖）
2. OS 密钥环（交互式使用的默认选项）
3. Age 加密文件（无密钥环的无头环境的回退方案）

### 4.4 密钥环集成详情

`keyring` crate v3.6.3<sup>[6]</sup> 提供跨平台统一 API：

| 平台 | 后端 | 备注 |
|------|------|------|
| macOS | Keychain（通过 Security 框架） | 可选 iCloud 同步（通过 `apple-native-keyring-store`<sup>[7]</sup>） |
| Linux（桌面） | Secret Service API（D-Bus） | 兼容 GNOME Keyring、KDE Wallet |
| Linux（无头） | `keyutils`（内核密钥环） | 无需 D-Bus；密钥随会话过期 |
| Windows | Windows Credential Store | 可通过控制面板访问 |

对于无头 Linux 服务器（ScriptGuard 守护进程的常见部署场景），推荐使用 `keyutils` 后端，因为它不需要 D-Bus 会话。`keyring` crate 通过 feature flags 支持此后端<sup>[6]</sup>。

### 4.5 回退方案：Age 加密

对于 OS 密钥环不可用的环境（容器、最小化服务器），`age` crate 提供基于文件的加密：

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

加密后的密钥文件可安全纳入云同步，因为其内容在无密码短语或密钥的情况下不可读。

---

## 5. 云端同步与冲突解决

### 5.1 问题描述

ScriptGuard 用户可能在多台机器上使用相同或类似的配置。同步系统须处理：
- 从一台机器推送配置到远程存储
- 将配置拉取到新机器或已有机器
- 检测并解决双方均已修改的冲突

### 5.2 同步后端对比

| 评估维度 | Git 远程仓库 | S3 兼容存储（MinIO/AWS） | WebDAV（Nextcloud 等） |
|---------|------------|------------------------|---------------------|
| **Rust Crate** | `git2`（libgit2 绑定） | `aws-sdk-s3` v1.127.0<sup>[19]</sup> / `s3` v0.1.22<sup>[19]</sup> | `fast-dav-rs` v0.4.2<sup>[20]</sup> |
| **冲突检测** | ✅ 原生 — 合并冲突自动检测 | ⚠️ 手动 — 需比较 ETag/版本号 | ⚠️ 手动 — 基于 ETag 的条件 PUT |
| **冲突解决** | ✅ 三方合并 (three-way merge)（chezmoi 模式<sup>[16]</sup>） | ❌ 仅最后写入者获胜 (last-write-wins)（无自定义逻辑时） | ❌ 仅最后写入者获胜 |
| **版本历史** | ✅ 完整 git log | ⚠️ S3 版本控制（如已启用） | ❌ 无（除非 WebDAV 服务器支持） |
| **认证** | SSH 密钥 / HTTPS 令牌 | AWS 凭据（IAM / 访问密钥） | HTTP Basic / OAuth |
| **配置复杂度** | 低（用户通常已有 git） | 中（需配置 S3 端点） | 中（需 WebDAV 服务器） |
| **离线支持** | ✅ 完整 — 本地仓库可离线工作 | ❌ 需要网络连接 | ❌ 需要网络连接 |
| **二进制体积影响** | ⚠️ `git2` 引入 libgit2（约 2MB） | ⚠️ `aws-sdk-s3` 引入 tokio + AWS 协议栈 | 低 — 仅 HTTP 客户端 |
| **静态加密** | ⚠️ 非默认（使用 age 加密文件） | ✅ 可使用服务端加密 | ⚠️ 取决于服务器配置 |
| **CLI 先例** | ✅ chezmoi, mackup, yadm 均使用 git<sup>[16]</sup> | ❌ CLI 配置同步中罕见 | ❌ CLI 配置同步中罕见 |

### 5.3 冲突解决策略

| 策略 | 描述 | 优势 | 不足 | 最适场景 |
|------|------|------|------|---------|
| **最后写入者获胜 (LWW)** | 基于时间戳；最新写入覆盖<sup>[21]</sup> | 实现简单；确定性 | 并发编辑时静默丢失数据 | 单用户多机器（极少并发） |
| **三方合并** | 比较基线、本地、远程；合并无冲突变更<sup>[16]</sup> | 保留并发修改；人类可理解 | 实现复杂；可能产生需手动解决的合并冲突 | 具有独立 section 的配置文件 |
| **版本向量 (Version Vectors)** | 每个节点维护向量时钟；检测并发变更<sup>[22]</sup> | 精确冲突检测；无误报 | 复杂；对 CLI 工具配置来说过度设计 | 分布式数据库，非 CLI 工具 |
| **手动** | 用户审查并选择版本 | 无数据丢失；完全控制 | 用户体验差；阻塞自动化工作流 | 合并失败时的回退方案 |

### 5.4 推荐同步架构

对于 ScriptGuard 这样的 CLI 守护工具，**基于 Git 的同步**是务实的选择：

1. **配置存储在本地 git 仓库** `~/.config/scriptguard/`
2. **用户配置远程仓库**（GitHub 私有仓库、Gitea 等）
3. **按需推送/拉取**：通过 `scriptguard config push` / `scriptguard config pull`
4. **冲突解决**: 对 TOML section 使用三方合并；回退到手动合并工具（参照 chezmoi 方式<sup>[16]</sup>）
5. **密钥排除**: 仅同步 `secret_ref` URI；实际密钥保存在 OS 密钥环中

```
~/.config/scriptguard/
├── config.toml          # 通过 git 同步
├── config.toml.blake3   # 完整性哈希（同步）
├── .git/                # 同步历史
└── secrets.age          # 可选加密密钥（已同步，安全）
```

**版本向量替代方案**: 对于希望使用更简单同步方式（无需 git）的用户，可使用轻量级的 LWW 方式配合 blake3 内容哈希来检测变更：

```rust
struct SyncMetadata {
    content_hash: String,      // 配置内容的 blake3 哈希
    modified_at: DateTime<Utc>,
    machine_id: String,
    sequence: u64,             // 每台机器的单调递增计数器
}
```

拉取时，若 `content_hash` 不同且远程的 `sequence` 不严格大于本地，则标记冲突。

### 5.5 S3 作为辅助备份

对于偏好对象存储的用户，S3 可作为辅助备份（非主要同步），使用 WP-2 中的内容寻址存储模式<sup>[WP-2]</sup>：

```
s3://bucket/scriptguard/
├── configs/
│   ├── latest.toml           # 当前配置
│   └── history/
│       ├── abc123.toml       # blake3 寻址的历史版本
│       └── def456.toml
└── metadata.json             # 含版本信息的同步元数据
```

`s3` crate (v0.1.22) 提供轻量客户端，内置 MinIO/RustFS 预设<sup>[19]</sup>，避免了对这个简单用例过重的 `aws-sdk-s3` 依赖。

---

## 6. ScriptGuard 推荐方案

### 6.1 技术选型决策矩阵

| 决策项 | 选择 | 信心度 | 关键因素 |
|--------|------|--------|---------|
| 配置格式 | TOML | ★★★★★ | Rust 生态标准；`toml_edit` 实现格式保留更新 |
| 解析 crate | `toml` v1.1.0 + `toml_edit` v0.23.7 | ★★★★★ | 5.48 亿+下载量；Cargo 本身使用 |
| Schema 版本管理 | `version-migrate` v0.18.2 | ★★★★☆ | 类型安全迁移；TOML 支持；较新但设计良好 |
| 密钥存储 | `keyring` v3.6.3 + secret_ref 模式 | ★★★★★ | 跨平台；配置文件中无密钥明文 |
| 密钥回退方案 | `age` crate（无头环境） | ★★★★☆ | 标准加密格式；可移植加密文件 |
| 主要同步 | Git 远程仓库 | ★★★★★ | chezmoi/yadm 验证；完整版本历史；三方合并 |
| 辅助同步 | S3 via `s3` crate | ★★★☆☆ | 可选备份；内容寻址存储模式 |
| 配置写入 | 通过 `tempfile` + blake3 校验和的原子写入 | ★★★★★ | WP-2 中已确立；崩溃安全；完整性验证 |
| 并发访问 | `fd-lock` 咨询锁 | ★★★★★ | WP-2 中已确立；防止并发损坏 |

### 6.2 实现优先级

1. **阶段 1 — 核心配置**: 使用 `toml` crate 的 TOML 解析，`schema_version` 字段，基础守护规则和全局设置
2. **阶段 2 — 密钥存储**: `keyring` 集成，`SecretResolver` trait，secret_ref URI 方案
3. **阶段 3 — 迁移系统**: `version-migrate` 集成，启动时自动迁移，迁移前备份
4. **阶段 4 — 云端同步**: 基于 Git 的推送/拉取，三方合并冲突解决
5. **阶段 5 — 辅助同步**: 可选 S3 备份，内容寻址配置历史

### 6.3 Crate 依赖汇总

```toml
[dependencies]
toml = "1.1.0"                 # TOML 解析 (serde 集成)
toml_edit = "0.23.7"           # 格式保留 TOML 编辑
version-migrate = "0.18.2"     # Schema 迁移
keyring = "3.6.3"              # OS 密钥环密钥存储
age = "0.11"                   # 文件加密回退方案
blake3 = "1.6"                 # 配置完整性哈希（来自 WP-2）
tempfile = "3.27"              # 原子文件写入（来自 WP-2）
fd-lock = "4.0"                # 咨询文件锁（来自 WP-2）
serde = { version = "1.0", features = ["derive"] }

[dependencies.git2]            # 可选：基于 git 的配置同步
version = "0.19"
optional = true

[dependencies.s3]              # 可选：S3 备份
version = "0.1.22"
optional = true
```

### 6.4 配置文件生命周期

```
                    ┌──────────────────────┐
                    │  用户编辑配置        │
                    │ （文本编辑器 / CLI）  │
                    └──────────┬───────────┘
                               │
                    ┌──────────▼───────────┐
                    │  获取 fd-lock        │
                    │  咨询锁             │
                    └──────────┬───────────┘
                               │
                    ┌──────────▼───────────┐
                    │  解析 TOML + 检查    │
                    │  schema_version      │
                    └──────────┬───────────┘
                               │
                    ┌──────────▼───────────┐
            ┌──────│  版本是否为最新？     │──────┐
            │ 否   └───────────────────────┘  是  │
            │                                     │
   ┌────────▼─────────┐               ┌──────────▼──────────┐
   │ 备份到 CAS       │               │ 通过 SecretResolver │
   │ （blake3 寻址）   │               │ 解析 secret_ref    │
   └────────┬─────────┘               └──────────┬──────────┘
            │                                     │
   ┌────────▼─────────┐               ┌──────────▼──────────┐
   │ 运行迁移链       │               │ 验证并应用配置      │
   │ v(n)→v(N)        │               │ 到守护进程          │
   └────────┬─────────┘               └──────────┬──────────┘
            │                                     │
   ┌────────▼─────────┐               ┌──────────▼──────────┐
   │ 原子写入         │               │  释放 fd-lock       │
   │ (tempfile+persist)│              └─────────────────────┘
   └────────┬─────────┘
            │
   ┌────────▼─────────┐
   │ 更新 blake3      │
   │ 校验和文件       │
   └────────┬─────────┘
            │
   ┌────────▼─────────┐
   │  释放 fd-lock    │
   └──────────────────┘
```

---

## 7. 参考文献

| # | 来源 | URL / 引用 |
|---|------|-----------|
| [1] | toml crate v1.1.0 | https://crates.io/crates/toml |
| [2] | toml crate 文档 | https://docs.rs/toml/latest/toml/ |
| [3] | serde_yaml 弃用 & RUSTSEC-2025-0068 | https://rustsec.org/advisories/RUSTSEC-2025-0068.html |
| [4] | yaml_serde（YAML 官方分支） | https://github.com/yaml/yaml-serde |
| [5] | serde_json5 v0.2.1 & RUSTSEC-2025-0120 | https://crates.io/crates/serde_json5 ; https://rustsec.org/advisories/RUSTSEC-2025-0120.html |
| [6] | keyring crate v3.6.3 | https://docs.rs/keyring/latest/keyring/ |
| [7] | apple-native-keyring-store | https://crates.io/crates/apple-native-keyring-store |
| [8] | toml_edit v0.23.7 + Cargo PR #13402 | https://docs.rs/toml_edit/latest/toml_edit/ ; https://github.com/rust-lang/cargo/pull/13402 |
| [9] | TOML vs YAML vs JSON 格式对比 | https://datafmt.com/en/blog/en-yaml-json-toml-comparison/ ; https://devtoolbox.dedyn.io/blog/json-vs-yaml-vs-toml |
| [10] | Cargo.toml 格式 & config include (v1.94) | https://doc.rust-lang.org/cargo/CHANGELOG.html |
| [11] | Vector serde(untagged) 配置处理 | https://github.com/vectordotdev/vector/pull/23575 |
| [12] | version-migrate v0.18.2 | https://docs.rs/version-migrate/latest/version_migrate/ |
| [13] | serde-evolve | https://docs.rs/serde-evolve/latest/serde_evolve/ |
| [14] | pro_serde_versioned | https://docs.rs/pro-serde-versioned/latest/pro_serde_versioned/ |
| [16] | chezmoi 合并与冲突解决 | https://chezmoi.io/user-guide/tools/merge |
| [17] | age 加密 crate | https://docs.rs/age/latest/age/ |
| [18] | chacha20poly1305 crate (AEAD) | https://crates.io/crates/chacha20poly1305 |
| [19] | aws-sdk-s3 v1.127.0 / s3 v0.1.22 | https://crates.io/crates/aws-sdk-s3 ; https://crates.io/crates/s3 |
| [20] | fast-dav-rs v0.4.2 | https://crates.io/crates/fast-dav-rs |
| [21] | 分布式系统冲突解决策略 | https://medium.com/@sohail_saifii/conflict-resolution-strategies-for-distributed-systems |
| [22] | 版本向量（维基百科） | https://en.wikipedia.org/wiki/Version_vector |
| [WP-2] | ScriptGuard 文件安全调研 | `docs/research/zh/02_file_safety.md` |

---

*最后更新: 2026-03-31T18:45:00+08:00*
