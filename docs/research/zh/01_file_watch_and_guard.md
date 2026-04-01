# 文件监控与脚本守护调研报告 (File Watch & Script Guard Research)

> **项目**: ScriptGuard — 一个文件守护守护进程 (daemon)，监控目标二进制/脚本文件的上游覆盖行为，并自动重新应用用户自定义修改。
>
> **日期**: 2026-03-31
>
> **范围**: 操作系统级文件监控 API (OS-level file watch APIs)、Rust 文件监控 crate 生态、现有文件/脚本守护工具、以及包装脚本 (wrapper script) 方案的局限性分析。

---

## 1. 概述 (Executive Summary)

ScriptGuard 需要可靠地检测 Agent CLI 工具（如 `claude`）被上游更新覆盖的事件，并自动重新注入用户定义的环境变量修改。这要求跨平台文件监控基础设施具备以下特性：

- **可靠的变更检测 (reliable change detection)**：必须捕获文件替换 (file replacement) 操作，而非仅捕获原地编辑 (in-place edit)。上游更新通常使用原子重命名 (atomic rename，即 write-to-temp + rename) 模式，其产生的事件与直接写入不同。
- **低开销 (low overhead)**：仅监控少量特定文件（非大型目录树），因此单文件监控效率比递归扩展性更重要。
- **跨平台一致性 (cross-platform consistency)**：必须在 Linux (inotify)、macOS (FSEvents/kqueue) 以及 Windows (ReadDirectoryChangesW) 上以统一抽象层工作。
- **监控器失效恢复 (watcher invalidation recovery)**：当被监控文件被删除后重新创建（原子更新的常见模式）时，监控器必须检测到此事件并重新建立对新文件的监控。

**核心结论**：Rust 的 `notify` crate（v8.1.0 稳定版）是最佳基础选择。其 `RecommendedWatcher` 抽象了平台差异，事件模型 (event model) 覆盖了所有相关变更类型。对于 ScriptGuard 监控少量特定文件的场景，`notify` 已足够，无需 `watchexec` 等更高层抽象。主要挑战在于处理原子替换模式 (atomic-replace pattern) —— 原始 inode 被删除后，需要通过监控父目录 (parent directory) 来捕获替换事件。

---

## 2. 操作系统级文件监控 API 对比 (OS-Level File Watch API Comparison)

### 2.1 平台能力矩阵 (Platform Capability Matrix)

| 能力维度 | inotify (Linux) | kqueue (macOS/BSD) | FSEvents (macOS) | ReadDirectoryChangesW (Windows) |
|---|---|---|---|---|
| **监控范围 (Scope)** | 单文件或单目录 | 单文件描述符 (file descriptor) | 目录树 (directory tree) | 单目录（可选递归） |
| **事件粒度 (Event Granularity)** | 细粒度：IN_MODIFY、IN_CLOSE_WRITE、IN_CREATE、IN_DELETE、IN_ATTRIB 等 | 细粒度：NOTE_WRITE、NOTE_DELETE、NOTE_RENAME、NOTE_ATTRIB 等 | 默认目录级；macOS 10.7 起可通过 `kFSEventStreamCreateFlagFileEvents` 启用文件级 | 监控目录内的文件级事件：FILE_ACTION_ADDED、MODIFIED、REMOVED、RENAMED_OLD/NEW_NAME |
| **递归监控 (Recursive Watching)** | 不支持原生递归；每个子目录需独立 watch | 不支持原生递归；每个文件/目录需独立 fd | 原生支持；专为递归层级监控设计 | 原生支持，通过 `bRecursive` 参数 |
| **重命名/移动检测 (Rename Detection)** | 支持 — IN_MOVED_FROM + IN_MOVED_TO 通过唯一 cookie 整数关联 | NOTE_RENAME 标志 | 有限 — `kFileEvents` 标志的重命名事件在批量操作中无法可靠关联 | FILE_ACTION_RENAMED_OLD_NAME + FILE_ACTION_RENAMED_NEW_NAME（配对、顺序发送） |
| **内容 vs 元数据变更 (Content vs Metadata)** | 分离事件：IN_MODIFY（内容）、IN_ATTRIB（元数据） | 分离标志：NOTE_WRITE（内容）、NOTE_ATTRIB（元数据） | 未明确分离；文件级事件包含 kFSEventStreamEventFlagItemModified | 分离通知过滤器：FILE_NOTIFY_CHANGE_LAST_WRITE vs FILE_NOTIFY_CHANGE_ATTRIBUTES |
| **最大监控数限制 (Max Watch Limits)** | 每用户默认 8,192–65,536（可通过 `/proc/sys/fs/inotify/max_user_watches` 配置）；64 位系统每 watch 约 1 KB 内核内存 | 受打开文件描述符限制（每进程 ulimit，通常 256–10,240） | 无已知实际限制（已在 500 GB 文件系统上测试） | 受预分配缓冲区大小限制；缓冲区溢出 (buffer overflow) 时静默丢弃事件 |
| **原子替换检测 (Atomic Replace Detection)** | 监控父目录可捕获 IN_CREATE / IN_MOVED_TO | 文件删除后 fd 失效；需重新监控父目录 | 目录级自然检测到替换 | 在监控目录内检测到替换 |
| **性能特征 (Performance)** | 每事件 O(1) 投递；中小规模高效；每 watch 占用 540 B (32-bit) 或 1,080 B (64-bit) 内核内存 | 单文件监控性能好；大层级扩展性差（每文件一个 fd） | 大层级监控性能优秀；有意合并事件并引入可配置延迟 | 非 100% 可靠；缓冲区溢出或回调处理期间可能丢失事件 |
| **内核 API 引入时间** | Linux 2.6.13 (2005) | FreeBSD 4.1 (2000)；macOS 10.0 | macOS 10.5 (2007)；文件级事件自 10.7 (2011) | Windows 2000 |

*来源：[inotify(7) man page](https://linux.die.net/man/7/inotify)、[Apple kqueue 文档](https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/KernelQueues/KernelQueues.html)、[Apple FSEvents 文档](https://developer.apple.com/documentation/coreservices/file_system_events)、[Microsoft ReadDirectoryChangesW 文档](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesexw)*

### 2.2 对 ScriptGuard 的关键观察

**原子替换 (atomic replace) 是核心模式。** 当包管理器或自更新程序替换二进制文件时，通常先写入临时文件再执行原子重命名。在 Linux/inotify 上，这意味着：
1. 原始 inode 被取消链接 → 被监控文件触发 IN_DELETE_SELF
2. 同名新文件被创建 → 父目录触发 IN_CREATE 或 IN_MOVED_TO
3. 原始 watch 描述符失效

这意味着**监控父目录在所有平台上都是必要的**，仅监控文件本身不够，因为文件被替换时 watch 会被销毁。

**inotify 的 IN_CLOSE_WRITE vs IN_MODIFY**：对于 ScriptGuard 的场景，监控父目录的 IN_CLOSE_WRITE 更优 —— 它在临时文件写入完成关闭时触发一次，而非每次 write() 系统调用都触发。结合 IN_MOVED_TO（用于原子重命名），可同时捕获"写入后关闭"和"写入临时文件后重命名"两种模式。([inotify man page](https://linux.die.net/man/7/inotify))

**kqueue 的 fd 失效问题**：在 macOS/BSD 上，被监控文件删除后，文件描述符仍然有效（指向已取消链接的 inode），会触发 NOTE_DELETE 事件，但该 fd 不再指向新文件。ScriptGuard 必须关闭旧 fd 并打开/监控新文件。([Apple 文档](https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/KernelQueues/KernelQueues.html))

**FSEvents 的事件合并 (coalescing)**：FSEvents 有意延迟和合并事件。对于 ScriptGuard 而言这是可接受的 —— 我们不需要亚毫秒级反应时间。在重新应用修改之前有 1–2 秒延迟完全可以接受。([Apple FSEvents 文档](https://developer.apple.com/documentation/coreservices/file_system_events))

**Windows 缓冲区溢出**：ReadDirectoryChangesW 在文件系统活动密集时可能静默丢失事件。对于 ScriptGuard 的场景（监控一两个特定文件），这不太可能发生，但仍建议使用周期性哈希检查 (periodic hash check) 作为兜底机制。([StackOverflow 讨论](https://stackoverflow.com/questions/77502002/readdirectorychangesw-stops-working-on-large-amount-of-files))

---

## 3. Rust 文件监控 Crate 生态 (Rust File Watch Crate Ecosystem)

### 3.1 Crate 对比表

| 特性 | notify (v8.1.0 / v9.0.0-rc.2) | watchexec (v8.2.0) | hotwatch (v0.5.0) | extended-notify (v0.1.0) |
|---|---|---|---|---|
| **最新稳定版** | 8.1.0 (2026-02) | 8.2.0 (2026-03) | 0.5.0 (2023-06) | 0.1.0 (2025-12) |
| **预发布版** | 9.0.0-rc.2 (2026-02) | — | — | — |
| **90 天下载量** | ~240 万（核心依赖） | 39.4 万 | 1.55 万 | 新发布（极少） |
| **API 层级** | 底层；直接 Watcher trait | 高层；进程管理器 | 中层；回调包装 | 中层；兴趣过滤 (interest-based filtering) |
| **支持平台** | Linux (inotify)、macOS (FSEvents/kqueue)、Windows (ReadDirectoryChangesW)、BSD (kqueue)、全平台 (polling 回退) | 全平台（通过 notify） | 全平台（通过 notify） | 全平台（通过 notify） |
| **事件类型 (Event Types)** | Create、Modify (Data/Metadata/Name)、Remove、Access、Other | 丰富事件模型，含进程集成 | 基于 notify 事件 | 基于兴趣的过滤事件 |
| **去抖动 (Debouncing)** | 独立 crate：`notify-debouncer-mini`、`notify-debouncer-full` | 内置，可配置延迟 | 内置（默认 2 秒，可自定义） | 内置批量异步投递 |
| **异步支持 (Async)** | 基于 Channel（可通过 `tokio::sync` 桥接异步） | 原生 tokio 异步 | 不支持（后台线程 + 回调） | 原生异步 |
| **监控不存在的路径** | 不支持（监控时路径必须存在） | 支持（通过 watchexec 运行时） | 不支持 | 支持（核心差异化特性） |
| **最低支持 Rust 版本 (MSRV)** | 1.85 | 1.85 | 未指定 | 未指定 |
| **维护活跃度** | 活跃；notify-rs 组织（5+ 贡献者） | 活跃；watchexec 组织 | 停滞；最后发布 2023-06 | 极新；单一作者 |
| **二进制体积影响** | 极小（约 50 KB 贡献） | 显著（引入 tokio、进程管理） | 极小（薄包装层） | 极小 |
| **反向依赖数** | 1,400+ | 15 | 27 | 极少 |

*来源：[crates.io/notify](https://crates.io/crates/notify)、[crates.io/watchexec](https://crates.io/crates/watchexec)、[crates.io/hotwatch](https://crates.io/crates/hotwatch)、[crates.io/extended-notify](https://crates.io/crates/extended-notify)、[notify-rs GitHub](https://github.com/notify-rs/notify)*

### 3.2 详细分析

#### notify — 基础选择

`notify` crate 是 Rust 生态中跨平台文件监控的事实标准 (de facto standard)。它为 rust-analyzer、Cargo、Deno 和 Alacritty 等重要项目提供支持。([notify-rs GitHub](https://github.com/notify-rs/notify))

**v8.x 稳定版** 提供：
- `RecommendedWatcher`：平台最优监控器类型别名
- `PollWatcher`：针对不可靠文件系统（NFS、Docker macOS、/proc）的回退方案
- 统一的 `Event` 类型，含 `EventKind` 枚举（Create、Modify、Remove 等）
- 基于 Channel 的事件投递（`std::sync::mpsc` 或 crossbeam）

**v9.0 RC** 新增：
- 去抖动 (debouncing) 作为一等架构的模块化设计
- 各后端平台行为一致性增强
- 自动文件 ID 缓存管理（Windows/macOS 启用，Linux 禁用）
- MSRV 1.85

([Notify 9.0 RC 公告](https://cargo-run.news/p/notify-9-0-rc-enhances-filesystem-watching-with-robust-debouncing)、[docs.rs/notify](https://docs.rs/notify/latest/notify/))

**对 ScriptGuard 的关键意义**：`notify` 无法监控尚不存在的路径。如果目标文件在更新过程中被删除，`notify` 会丢失该 watch。ScriptGuard 必须实现重试/重新监控机制，或改为监控父目录。

#### watchexec — 功能过剩

`watchexec` 设计用于响应文件变更来运行和重启进程，包含进程管理、信号处理、复杂过滤、环境变量设置等功能 —— ScriptGuard 均不需要。其依赖体积（tokio、完整进程管理）会不必要地膨胀二进制文件。([watchexec GitHub](https://github.com/watchexec/watchexec))

#### hotwatch — 已停滞但有参考价值

`hotwatch` 展示了一种简洁的 API 模式：注册路径及回调函数，库内部处理去抖动和线程管理。但它依赖 `notify ^6.0`（落后两个大版本），自 2023 年 6 月后未更新，且不支持异步。不适合新项目。([crates.io/hotwatch](https://crates.io/crates/hotwatch))

#### extended-notify — 有前景但不成熟

`extended-notify` 解决了一个真实痛点：监控尚不存在的路径。这直接关系到 ScriptGuard 在文件删除后重新建立监控的需求。但作为单一作者的 v0.1.0 版本，缺乏经验积累。值得关注，但作为基础选择风险过高。([crates.io/extended-notify](https://crates.io/crates/extended-notify))

### 3.3 推荐方案

**直接使用 `notify` v8.1.0（v9.0 稳定后升级）**，配合自定义父目录监控策略处理原子替换。通过 `notify-debouncer-mini` 实现去抖动以保持简洁性。`PollWatcher` 作为边缘场景的回退方案可用。

---

## 4. 现有工具分析 (Existing Tool Analysis)

### 4.1 工具对比表

| 特性 | etckeeper | chezmoi | GNU stow | mackup |
|---|---|---|---|---|
| **用途** | 版本控制 `/etc` 目录 | 跨机器点文件 (dotfile) 管理 | 软链接农场管理器 (symlink farm manager) | 基于云同步的点文件备份（通过软链接） |
| **变更检测 (Change Detection)** | 包管理器钩子 (pre/post install) + 每日 cron + 可选 inotify（通过 incron） | 基于 diff：比较期望状态 (desired state，模板) 与实际文件系统状态（`chezmoi apply` 时） | 无；一次性创建/删除软链接 | 无；一次性备份/恢复 |
| **状态追踪 (State Tracking)** | 完整 VCS 历史（git/hg/bzr/darcs），含元数据保留（权限、所有权） | 以 `~/.local/share/chezmoi/` 目录为信任源 (source of truth)；追踪期望状态而非文件历史 | 无状态；软链接即状态 | 云存储（Dropbox/iCloud）为同步机制 |
| **恢复策略 (Recovery)** | `git revert` 或 `git checkout` 恢复任意历史版本 | `chezmoi apply` 从模板重新应用期望状态；`chezmoi merge` 处理冲突 | `stow --restow` 重建软链接 | `mackup restore` 从备份重建软链接 |
| **模板/变换 (Template)** | 无（按原样追踪文件） | Go `text/template` + sprig 函数库；支持机器特定变量 (OS、hostname 等) | 无（仅软链接） | 无（仅复制/软链接） |
| **自动化 (Automation)** | 钩入 apt/yum/pacman；每日 cron 自动提交 | 手动 (`chezmoi apply`) 或 `chezmoi apply --watch`（实验性） | 仅手动 | 仅手动 |
| **支持平台** | Linux (Debian、Ubuntu、Fedora、Arch 等) | Linux、macOS、Windows、FreeBSD | Linux、macOS (POSIX) | macOS（自 macOS Sonoma 起已失效；Homebrew 于 2024-08 弃用） |
| **对 ScriptGuard 的参考价值** | 模式：钩入包管理器事件检测变更 | 模式：期望状态模型 + 基于 diff 的协调 (reconciliation) | 反模式：软链接方案因规范路径解析 (canonical path resolution) 而失效 | 反模式：软链接方案因 OS 安全变更而失效 |

*来源：[etckeeper README](https://etckeeper.branchable.com/README/)、[chezmoi 文档](https://www.chezmoi.io/)、[GNU stow 手册](https://www.gnu.org/s/stow/manual/html_node/Invoking-Stow.html)、[mackup GitHub](https://github.com/lra/mackup)、[Homebrew mackup 弃用 PR](https://github.com/Homebrew/homebrew-core/pull/181714)*

### 4.2 可复用模式 (Reusable Patterns)

#### 来自 etckeeper：事件驱动钩子 + 周期性协调

etckeeper 的双重策略可直接借鉴：
1. **实时检测 (real-time detection)**：钩入已知更新事件（包管理器运行、自更新命令）—— 类比 ScriptGuard 通过 inotify/FSEvents 监控文件变更。
2. **周期性安全网 (periodic safety net)**：每日 cron 任务提交任何未提交的变更 —— 类比 ScriptGuard 运行周期性哈希检查以捕获逃逸实时监控的变更。
3. **前后快照 (pre/post snapshot)**：etckeeper 在包操作前后提交状态，支持比较。ScriptGuard 应类似地在检测到变更前后保存文件快照。

([etckeeper 概述](https://oneuptime.com/blog/post/2026-03-02-how-to-version-control-etc-with-etckeeper-on-ubuntu/view))

#### 来自 chezmoi：期望状态模型 + 协调机制

chezmoi 的架构是与 ScriptGuard 概念最接近的匹配：
1. **期望状态定义 (desired state definition)**：用户定义文件应有的样子（模板 + 变量）。ScriptGuard 的等价物：用户定义哪些环境变量注入应存在于目标脚本中。
2. **基于 diff 的检测 (diff-based detection)**：`chezmoi status` 比较实际状态与期望状态。ScriptGuard 应类似地将当前文件与预期的"受守护"状态进行比较。
3. **幂等应用 (idempotent apply)**：`chezmoi apply` 可安全重复运行 —— 仅在实际状态与期望状态不同时才进行修改。ScriptGuard 的重新应用也应具有同样的幂等性。
4. **合并支持 (merge support)**：当上游文件已变更且用户修改也存在时，chezmoi 提供三方合并 (three-way merge)。ScriptGuard 需要更简化的版本：将修改重新注入到新的上游内容中。

([chezmoi 用户指南](https://www.chezmoi.io/user-guide/command-overview/))

#### 来自 GNU stow / mackup：应避免的反模式

两个工具均依赖软链接作为持久化机制，在 ScriptGuard 的场景中会失败：
- **GNU stow** 将软链接目录解析为规范路径 (canonical path)，当版本化目录变更时会失效。([StackExchange](https://unix.stackexchange.com/questions/246983/can-gnu-stow-use-a-stow-directory-that-is-a-symbolic-link))
- **mackup** 因 macOS Sonoma 的沙箱机制 (sandboxing) 破坏了对软链接偏好文件的支持而被弃用。([Homebrew 弃用 PR](https://github.com/Homebrew/homebrew-core/pull/181714))
- 两者在工具自更新替换目标文件时都会失效 —— 软链接将指向已删除的 inode。

**教训**：ScriptGuard 必须在规范路径 (canonical path) 处原地修改实际文件，而非创建指向其他位置的软链接或包装脚本。

---

## 5. 包装脚本 (Wrapper Script) 局限性分析

### 5.1 问题分类 (Problem Taxonomy)

| 问题类别 | 描述 | 影响 | 证据来源 |
|---|---|---|---|
| **PATH 优先级 (PATH Priority)** | IDE 终端从 IDE 进程继承截断的 PATH，而非来自用户 shell 配置（`.bashrc`、`.profile`） | 放置在自定义 PATH 目录中的包装脚本对 IDE 生成的进程不可见 | [VS Code 问题：Claude Code PATH 导出被忽略](https://github.com/anthropics/claude-code/issues/34377) |
| **非登录 Shell (Non-Login Shell)** | VS Code 将集成终端 (integrated terminal) 作为非交互、非登录 shell 启动，不会 source `.bashrc` 或 `.profile` | 在 shell 配置中定义的函数包装器和 PATH 修改不会被加载 | [StackOverflow：VS Code 中 shell 函数不可访问](https://stackoverflow.com/questions/79471800) |
| **工具自更新覆盖 (Self-Update Overwrite)** | Agent CLI 工具（claude 等）通过下载新二进制文件替换现有文件来自更新；更新器不知道包装脚本的存在 | 用户修改在每次更新周期中被静默销毁 | [Claude Code install.sh 软链接 bug](https://github.com/anthropics/claude-code/issues/25165)、[自动更新前缀不匹配](https://github.com/anthropics/claude-code/issues/31772) |
| **软链接目标失效 (Symlink Invalidation)** | 包管理器（npm、pnpm）创建指向版本化目录的软链接；更新改变版本目录名，留下悬空软链接 (dangling symlink) | CLI 工具在更新后不可用，直到手动修复软链接 | [npm 悬空软链接问题](https://github.com/npm/cli/issues/9106)、[pnpm 可执行文件未重新生成](https://github.com/pnpm/pnpm/issues/10517) |
| **扩展环境快照 (Extension Env Snapshot)** | IDE 扩展在启动时捕获 shell 环境快照；后续 PATH 变更不会反映到已捕获的快照中 | 即使包装脚本正确放置在 PATH 中，在 PATH 修改之前启动的扩展也找不到它 | [VS Code PATH 继承讨论](https://github.com/anthropics/claude-code/issues/34377) |
| **启动方式不一致 (Launch Inconsistency)** | 在 Windows 上，IDE 集成终端根据 IDE 启动方式（开始菜单 vs `code.cmd`）获得不同的 PATH 优先级 | 包装脚本在某些启动上下文中有效但在其他上下文中无效，造成间歇性故障 | [VS Code Windows PATH 问题](https://github.com/microsoft/vscode/issues/302026) |

### 5.2 包装脚本根本性失败的原因

核心问题是**优先级倒置 (priority inversion)**：

1. **包装器需要 PATH 优先级**：包装脚本通过拦截工具调用来工作，这要求包装器在 PATH 中出现在原始工具之前。
2. **IDE 工具绕过 PATH**：许多 IDE 扩展在启动时通过搜索已知安装位置（如 `~/.local/bin/`、Homebrew 前缀、npm 全局目录）来解析工具路径，而非在 shell 中运行 `which`。它们会为整个会话硬编码 (hard-code) 解析到的路径。
3. **更新是替换而非追加**：工具自更新器通常在规范安装路径处替换二进制文件，不检查也不保留其他 PATH 位置的包装脚本。
4. **竞态条件 (race condition)**：从更新替换原始工具到用户注意到之间，任何对工具的调用（IDE 调用、cron 调用、其他脚本调用）都会运行未包装的版本。

**ScriptGuard 的方案 —— 在规范位置修改实际文件而非插入包装器 —— 避免了所有这些问题。** IDE 在预期位置找到工具，工具包含必要的环境修改，当更新替换它时，ScriptGuard 在数秒内检测到变更并重新应用修改。

### 5.3 已知变通方案及其局限性

| 变通方案 (Workaround) | 工作方式 | 局限性 |
|---|---|---|
| VS Code `terminal.integrated.env.*` | 向终端会话注入环境变量 | 仅影响终端；不影响扩展生成的进程或任务 |
| 登录 shell 标志 (`-l`) | 强制 VS Code 终端 source `~/.bash_profile` | 不影响非终端的扩展进程；可能导致启动延迟 |
| `/etc/paths.d/` (macOS) | 系统级 PATH 配置，由 `path_helper` 读取 | 需要 sudo；影响所有用户；对 PATH 之外的环境变量无效 |
| `launchctl setenv` (macOS) | 为所有 GUI 启动的进程设置环境变量 | 需要注销/重新登录才生效；在新版 macOS 中已弃用 |
| direnv / `.envrc` | 进入目录时加载环境变量 | 仅在挂载了 direnv 的 shell 上下文中有效；IDE 扩展不触发 direnv |

*来源：[Claude Code issue #34377](https://github.com/anthropics/claude-code/issues/34377)、[StackOverflow：VS Code shell 函数](https://stackoverflow.com/questions/79471800)*

---

## 6. ScriptGuard 建议 (Recommendations for ScriptGuard)

### 6.1 架构决策摘要 (Architecture Decision Summary)

| 决策领域 | 推荐方案 | 理由 |
|---|---|---|
| **文件监控基础 (File Watch Foundation)** | `notify` crate v8.1.0（v9.0 稳定后升级） | 行业标准；1,400+ 反向依赖；活跃维护；干净的跨平台抽象 |
| **监控策略 (Watch Strategy)** | 监控父目录，按目标文件名过滤 | 处理原子替换（delete + create）—— 此操作会销毁针对单文件的 watch |
| **去抖动 (Debouncing)** | `notify-debouncer-mini`，500ms–1s 窗口 | 上游更新可能生成多个事件（写入临时文件 → 重命名 → chmod）；去抖动防止冗余重应用 |
| **兜底机制 (Fallback)** | 周期性哈希检查（每 60 秒），使用 SHA-256 或 BLAKE3 | 捕获基于事件监控遗漏的变更（如 ReadDirectoryChangesW 缓冲区溢出） |
| **状态模型 (State Model)** | 期望状态协调 (desired-state reconciliation)（借鉴 chezmoi） | 定义"应注入的内容"；将实际文件与期望状态对比；不同则重新应用 |
| **文件修改方式 (File Modification)** | 在规范路径原地修改 (in-place modification)（非软链接、非包装器） | 避免所有 IDE 发现问题和软链接脆弱性 |
| **原子性 (Atomicity)** | 所有文件修改使用 write-to-temp + 原子重命名 (atomic rename) | 防止工具在重新应用期间读取到不完整的文件 |
| **备份 (Backup)** | 同时快照修改前（上游原始版本）和修改后（受守护版本） | 支持回滚和复杂变更的三方 diff |

### 6.2 推荐事件处理流水线 (Event Processing Pipeline)

```
文件系统事件 (inotify/FSEvents/ReadDirectoryChangesW/kqueue)
    │
    ▼
notify crate (RecommendedWatcher)
    │
    ▼
去抖动器 (notify-debouncer-mini, 500ms 窗口)
    │
    ▼
事件过滤 (是否为目标文件？是否为有意义的变更？)
    │
    ▼
哈希检查 (计算当前文件 SHA-256；与上次已知哈希比较)
    │
    ├─ 哈希未变 → 忽略（事件仅为元数据变更或瞬态事件）
    │
    ▼ 哈希已变
备份 (将当前文件快照到版本化备份目录)
    │
    ▼
差异分析 (与"受守护"模板比较；确定需要重新注入的内容)
    │
    ▼
应用修改 (write-to-temp + 原子重命名)
    │
    ▼
验证 (重新读取文件，确认修改已存在)
    │
    ▼
更新状态 (存储新哈希、时间戳、备份引用)
    │
    ▼
通知 (记录日志、可选 webhook/桌面通知)
```

### 6.3 平台特定注意事项

| 平台 | 监控后端 (Watch Backend) | 特殊处理 |
|---|---|---|
| **Linux** | 通过 `RecommendedWatcher` 使用 inotify | 监控父目录的 IN_CLOSE_WRITE + IN_MOVED_TO；启动时检查 `max_user_watches`（低于 1024 时警告） |
| **macOS** | 通过 `RecommendedWatcher` 使用 FSEvents | 接受 FSEvents 事件合并带来的 1–2 秒投递延迟；如需单文件精度可回退到 kqueue |
| **Windows** | 通过 `RecommendedWatcher` 使用 ReadDirectoryChangesW | 使用足够大的缓冲区；以更高频率（每 30 秒）实施周期性哈希检查兜底 |
| **全平台** | `PollWatcher` 回退 | 用于网络文件系统、Docker macOS 卷、或原生后端失败时 |

### 6.4 风险与缓解措施 (Risks and Mitigations)

| 风险 | 可能性 | 影响 | 缓解措施 |
|---|---|---|---|
| 原子替换后 watch 丢失 | 高 | 修改不会被重新应用，直到周期检查 | 监控父目录而非直接监控文件 |
| 竞态条件：重新应用期间工具被调用 | 中 | 工具读取部分/损坏的文件 | 使用原子 write-to-temp + rename；永不原地修改 |
| notify crate v9.0 破坏性变更 | 中 | 需要代码重构 | 锁定 v8.1.0；关注 v9.0 变更日志；在内部 trait 后抽象 |
| 目标工具检测到修改并拒绝运行 | 低 | 工具完整性检查失败 | 维护原始文件备份；提供即时回滚；记录各工具行为 |
| 被恶意利用替换任意系统二进制文件 | 低 | 安全漏洞 | 限制守护目标为用户所有的文件；每个目标需显式配置 |

---

## 7. 参考文献 (References)

### 操作系统级文件监控 API
1. inotify(7) man page — https://linux.die.net/man/7/inotify
2. Linux 内核 inotify 文档 — https://www.kernel.org/doc/html/v5.16/filesystems/inotify.html
3. Apple FSEvents 编程指南 — https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/TechnologyOverview/TechnologyOverview.html
4. Apple kqueue 编程指南 — https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/KernelQueues/KernelQueues.html
5. Apple kFSEventStreamCreateFlagFileEvents — https://developer.apple.com/documentation/coreservices/kfseventstreamcreateflagfileevents
6. Microsoft ReadDirectoryChangesW — https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesexw
7. ReadDirectoryChangesW 缓冲区溢出 — https://stackoverflow.com/questions/77502002/readdirectorychangesw-stops-working-on-large-amount-of-files
8. inotify max_user_watches 开销 — https://unix.stackexchange.com/questions/366357/what-are-the-costs-of-increasing-proc-sys-fs-inotify-max-user-watches-value
9. inotify 监控数限制指南 — https://linuxvox.com/blog/what-is-a-reasonable-amount-of-inotify-watches-with-linux/

### Rust Crate 生态
10. notify crate (crates.io) — https://crates.io/crates/notify
11. notify-rs GitHub — https://github.com/notify-rs/notify
12. notify API 文档 — https://docs.rs/notify/latest/notify/
13. Notify 9.0 RC 公告 — https://cargo-run.news/p/notify-9-0-rc-enhances-filesystem-watching-with-robust-debouncing
14. watchexec crate — https://crates.io/crates/watchexec
15. watchexec-events crate — https://crates.io/crates/watchexec-events
16. hotwatch crate — https://crates.io/crates/hotwatch
17. extended-notify crate — https://crates.io/crates/extended-notify

### 现有工具
18. etckeeper README — https://etckeeper.branchable.com/README/
19. etckeeper Ubuntu 指南 — https://oneuptime.com/blog/post/2026-03-02-how-to-version-control-etc-with-etckeeper-on-ubuntu/view
20. chezmoi 文档 — https://www.chezmoi.io/
21. chezmoi 模板系统 — https://www.chezmoi.io/user-guide/templating/
22. GNU stow 手册 — https://www.gnu.org/s/stow/manual/html_node/Invoking-Stow.html
23. GNU stow 软链接解析 — https://unix.stackexchange.com/questions/246983/can-gnu-stow-use-a-stow-directory-that-is-a-symbolic-link
24. mackup GitHub — https://github.com/lra/mackup
25. mackup Homebrew 弃用 — https://github.com/Homebrew/homebrew-core/pull/181714

### 包装脚本问题
26. Claude Code PATH 导出在 VS Code 中被忽略 — https://github.com/anthropics/claude-code/issues/34377
27. Claude Code install.sh 软链接 bug — https://github.com/anthropics/claude-code/issues/25165
28. Claude Code 自动更新前缀不匹配 — https://github.com/anthropics/claude-code/issues/31772
29. VS Code Windows PATH 问题 — https://github.com/microsoft/vscode/issues/302026
30. VS Code shell 函数不可访问 — https://stackoverflow.com/questions/79471800
31. npm 悬空软链接 — https://github.com/npm/cli/issues/9106
32. pnpm 可执行文件未重新生成 — https://github.com/pnpm/pnpm/issues/10517
33. pnpm 全局 bin 目录移除 — https://github.com/pnpm/pnpm/issues/7220
