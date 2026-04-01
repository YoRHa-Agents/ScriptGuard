# 系统服务与后台运行调研 (System Service & Daemon Integration Research)

> **项目**: ScriptGuard — Rust 文件守护 daemon  
> **调研日期**: 2026-03-31  
> **适用平台**: Linux (systemd), macOS (launchd)  
> **更新记录**: 2026-03-31 — 完整重写，新增安全加固、信号处理、SMAppService、daemonix、测试策略等章节

---

## 目录

1. [systemd 单元文件最佳实践 (Linux)](#1-systemd-单元文件最佳实践-linux)
2. [macOS launchd plist 配置](#2-macos-launchd-plist-配置)
3. [Rust 守护进程化方案](#3-rust-守护进程化方案)
4. [自动注册 CLI 模式](#4-自动注册-cli-模式)
5. [综合推荐](#5-综合推荐)

---

## 1. systemd 单元文件最佳实践 (Linux)

### 1.1 服务类型对比 (Service Type Comparison)

systemd 提供多种服务类型以适配不同 daemon 行为模式。选择正确的类型影响依赖关系解析与就绪信号传递。

| 类型 | 就绪判定 | 适用场景 | 复杂度 | ScriptGuard 适用性 |
|------|---------|---------|--------|-------------------|
| `Type=simple` (默认) | 主进程启动即视为就绪 | 不需要初始化时间的简单 daemon | 低 | 基础方案可用 |
| `Type=notify` | 服务主动发送 `READY=1` 信号 | 需要初始化后再宣告就绪（加载配置、建立监控等） | 中 | **推荐** — 适合 ScriptGuard 的初始化流程 |
| `Type=forking` | 父进程退出、子进程继续运行 | 传统 Unix daemon（双 fork 模式） | 高 | 不推荐 — 现代 daemon 不需要自行 fork |
| `Type=oneshot` | ExecStart 进程退出即完成 | 一次性任务（非持久 daemon） | 低 | 不适用 |
| `Type=dbus` | 获取指定 D-Bus 名称后就绪 | D-Bus 服务 | 中 | 不适用 |
| `Type=exec` | `execve()` 调用成功后就绪 | 比 `simple` 稍严格（确保二进制存在） | 低 | 可作为备选 |

> **来源**: [systemd.service(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.service.html)

**ScriptGuard 推荐**: `Type=notify`。ScriptGuard 启动时需要加载配置、建立文件监控 (inotify/kqueue)、校验备份完整性等步骤，使用 `notify` 类型可确保依赖服务在 ScriptGuard 真正就绪后才启动。若不需要 notify 功能，`Type=exec` 是比 `simple` 更安全的选择（可检测二进制启动失败）。

### 1.2 sd_notify 协议 (sd_notify Protocol)

`Type=notify` 服务通过 Unix socket（由 `NOTIFY_SOCKET` 环境变量指定）向 systemd 发送结构化状态消息：

| 消息 | 含义 | ScriptGuard 使用场景 |
|-----|------|---------------------|
| `READY=1` | 服务初始化完成、可接受请求 | 配置加载和文件监控建立完成后发送 |
| `STOPPING=1` | 正在优雅关闭 | 收到 SIGTERM 后、执行清理前发送 |
| `RELOADING=1` | 正在重新加载配置 | 收到 SIGHUP 后、重新加载配置前发送 |
| `STATUS=<text>` | 可读状态文本（显示在 `systemctl status` 中） | `STATUS=Watching 5 files, last restore: 2m ago` |
| `WATCHDOG=1` | 看门狗心跳 | 定期发送以证明服务活跃 |
| `MAINPID=<pid>` | 更新主 PID | 进程 PID 变更时使用（通常不需要） |
| `ERRNO=<num>` | 报告 errno 值 | 用于向 systemd 报告错误原因 |
| `WATCHDOG=trigger` | 主动触发 watchdog 重启 | 检测到自身不一致状态时主动重启 |

> **来源**: [sd_notify(3) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/sd_notify.html); [Baeldung — How to Use systemd-notify](https://www.baeldung.com/linux/systemd-notify)

**关键实现细节**:
- `NOTIFY_SOCKET` 可以是抽象 socket（以 `@` 开头）或文件路径（以 `/` 开头）
- 通知通过 `AF_UNIX` + `SOCK_DGRAM` 发送
- `sd_notify` 第一个参数 `unset_environment` 如果为 `true`，会清除 `NOTIFY_SOCKET` 环境变量，防止子进程误发通知

### 1.3 Watchdog 集成 (Watchdog Integration)

systemd watchdog 机制检测"运行中但无响应"的服务——通过要求服务定期发送心跳来确认其存活：

```ini
[Service]
Type=notify
WatchdogSec=30s
Restart=on-failure
RestartSec=5s
```

**工作机制**:
- systemd 将 `WATCHDOG_USEC` 环境变量传递给服务，值为 `WatchdogSec` 的微秒数
- 服务应以 `WatchdogSec / 2` 的间隔发送 `WATCHDOG=1`（推荐使用 `WatchdogSec * 2/3` 的间隔）
- 超时未收到心跳则 systemd 判定服务挂起，根据 `Restart` 策略处理
- `Restart=on-watchdog` 可以单独配置仅在 watchdog 超时时重启（区分于其他 on-failure 场景）

**Watchdog 超时链路**:
```
WatchdogSec=30s
  → WATCHDOG_USEC=30000000 (传递给服务)
  → 服务每 20s 发送 WATCHDOG=1 (30s * 2/3)
  → 30s 内无心跳 → systemd 发送 SIGABRT
  → Restart=on-failure → 5s 后重启
```

> **来源**: [sd_watchdog_enabled(3) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/latest/sd_watchdog_enabled.html); [oneuptime.com — systemd watchdog 健康检查配置 (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-configure-systemd-watchdog-for-service-health-checks-on-ubuntu/view)

**ScriptGuard 实现建议**: 在主事件循环中设置定时器，每 `WatchdogSec * 2/3` 发送一次心跳。同时利用 `STATUS=` 报告当前监控文件数与最近一次恢复操作时间。如果检测到内部状态不一致（如 inotify fd 失效），可主动发送 `WATCHDOG=trigger` 触发重启。

### 1.4 Socket Activation

Socket activation 允许 systemd 预先监听端口，在首个连接到达时才启动服务，实现按需启动和零停机重启：

**Socket 单元 (`scriptguard-web.socket`)**:
```ini
[Unit]
Description=ScriptGuard Web UI Socket

[Socket]
ListenStream=127.0.0.1:9876
Accept=false
NoDelay=true

[Install]
WantedBy=sockets.target
```

**Service 单元需添加**:
```ini
[Unit]
Requires=scriptguard-web.socket

[Service]
Type=notify
ExecStart=/usr/local/bin/scriptguard daemon --systemd-socket
NonBlocking=true
```

**工作流程**:
1. systemd 创建 socket 并监听端口
2. 首个连接到达时 systemd 启动服务
3. 服务通过 `sd_listen_fds()` / `LISTEN_FDS` 环境变量获取已建立的文件描述符
4. 服务处理连接

**Rust 生态 Socket Activation crate 对比**:

| crate | 版本 | 下载量 | MSRV | 特性 |
|-------|------|--------|------|------|
| `listenfd` | 1.0.2 | 4.5M+ | 稳定 | 成熟，支持 systemfd 开发模式 |
| `listen-fds` | 0.1.0 | 新 | 1.88 | 更现代的 Rust API，支持 `LISTEN_PIDFDID`、命名 fd、所有权转移 |

> **来源**: [oneuptime.com — systemd socket activation 服务创建 (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-create-a-systemd-socket-activated-service-on-ubuntu/view); [crates.io/crates/listenfd](https://crates.io/crates/listenfd); [crates.io/crates/listen-fds](https://crates.io/crates/listen-fds)

**ScriptGuard 评估**: Socket activation 对 Web UI 组件有意义（按需启动管理界面），但文件监控核心必须持续运行。推荐架构：
- 文件监控核心：`Type=notify`，始终运行
- Web UI：通过 socket activation 按需启动，或作为核心 daemon 的内部可选模块

### 1.5 资源限制与重启策略 (Resource Limits & Restart Policies)

```ini
[Service]
# 重启策略
Restart=on-failure
RestartSec=5s
StartLimitIntervalSec=300
StartLimitBurst=5

# 内存与 CPU
MemoryMax=256M
MemoryHigh=200M
CPUQuota=25%
TasksMax=64

# 文件描述符限制（文件监控需要大量 fd）
LimitNOFILE=65536
```

| 指令 | 含义 | 推荐值 | 说明 |
|-----|------|-------|------|
| `Restart=on-failure` | 非正常退出时自动重启 | **on-failure** | 覆盖 watchdog 超时、崩溃、非零退出码 |
| `RestartSec=5s` | 重启间隔 | 5 秒 | 避免快速循环（crash loop） |
| `StartLimitBurst=5` | 时间窗口内最大重启次数 | 5 次 / 300 秒 | 防止无限重启消耗资源 |
| `MemoryMax=256M` | 硬内存上限 | 256M | 超出则 OOM kill |
| `MemoryHigh=200M` | 软内存上限 | 200M | 超出则触发内存回收压力 |
| `LimitNOFILE=65536` | 文件描述符上限 | 按监控文件数调整 | inotify watch 每个消耗一个 fd |
| `TasksMax=64` | 最大线程/进程数 | 64 | 防止 fork bomb |

> **来源**: [systemd.exec(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.exec.html); [systemd.resource-control(5)](https://www.freedesktop.org/software/systemd/man/systemd.resource-control.html)

### 1.6 安全沙盒加固 (Security Sandbox Hardening)

systemd 提供了一套全面的沙盒机制，可以显著降低服务的攻击面。使用 `systemd-analyze security <service>` 可以评估安全得分（0-10 分，越低越安全）。

**ScriptGuard 推荐的安全加固配置**:

```ini
[Service]
# === 文件系统隔离 ===
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=%h/.config/scriptguard %h/.local/share/scriptguard
PrivateTmp=yes
PrivateDevices=yes

# === 权限控制 ===
NoNewPrivileges=yes
RestrictSUIDSGID=yes
CapabilityBoundingSet=
AmbientCapabilities=

# === 网络限制 ===
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6

# === 系统调用过滤 ===
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
SystemCallErrorNumber=EPERM

# === 命名空间隔离 ===
PrivateUsers=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
RestrictNamespaces=yes
LockPersonality=yes
ProtectHostname=yes

# === IPC 隔离 ===
PrivateIPC=yes
RestrictRealtime=yes
MemoryDenyWriteExecute=yes
```

**安全指令详解**:

| 指令 | 功能 | 对 ScriptGuard 的影响 |
|-----|------|---------------------|
| `ProtectSystem=strict` | 将整个文件系统挂载为只读，仅 `ReadWritePaths` 可写 | 需要显式声明配置/数据目录 |
| `ProtectHome=read-only` | 用户主目录只读 | ScriptGuard 需要读取 `~/.local/bin/` 等路径 |
| `PrivateDevices=yes` | 最小 `/dev`（无 `/dev/sda`、`/dev/mem` 等） | 安全，ScriptGuard 不需要设备访问 |
| `NoNewPrivileges=yes` | 禁止通过 setuid/setgid 提权 | 安全，ScriptGuard 不需要提权 |
| `SystemCallFilter=@system-service` | 白名单模式，仅允许常规服务所需的系统调用 | 覆盖文件操作、网络、信号等基本 syscall |
| `PrivateUsers=yes` | 创建独立的 user namespace | 用户级服务推荐启用 |
| `MemoryDenyWriteExecute=yes` | 禁止 W+X 内存映射（防 JIT/shellcode） | Rust 程序通常不需要 W+X |
| `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6` | 仅允许 Unix socket 和 IPv4/IPv6 | Web UI 需要网络，sd_notify 需要 Unix socket |

**安全分析工作流**:
```bash
# 分析当前安全得分
systemd-analyze security scriptguard.service

# 查看所有服务安全得分排序
systemd-analyze security | sort -k 2 -n

# 创建 drop-in override（不修改原始 unit 文件）
sudo systemctl edit scriptguard.service
# 编辑内容保存到 /etc/systemd/system/scriptguard.service.d/override.conf

# 应用后重新分析
systemctl daemon-reload
systemd-analyze security scriptguard.service
```

> **来源**: [dev.to — Harden Linux Services with systemd-analyze security](https://dev.to/lyraalishaikh/harden-linux-services-with-systemd-analyze-security-from-score-to-enforceable-policy-3045); [oneuptime.com — systemd 服务加固配置 (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-configure-systemd-service-hardening-on-ubuntu/view); [oneuptime.com — systemd ProtectSystem 与 ProtectHome 指令 (2026)](https://oneuptime.com/blog/post/2026-03-02-use-systemd-protectsystem-protecthome-directives-ubuntu/view)

### 1.7 用户级 vs 系统级服务 (User-Level vs System-Level Services)

| 维度 | 系统级服务 | 用户级服务 (`--user`) |
|-----|----------|---------------------|
| **管理权限** | 需要 root / sudo | 用户自行管理 |
| **生命周期** | 开机启动、系统关机停止 | 用户登录启动、注销停止（除非 `loginctl enable-linger`） |
| **单元文件位置** | `/etc/systemd/system/` | `~/.config/systemd/user/` |
| **控制命令** | `sudo systemctl start/stop` | `systemctl --user start/stop` |
| **环境变量** | 系统环境 | 用户会话环境 (`XDG_RUNTIME_DIR=/run/user/<UID>`) |
| **资源限制** | 可设置 cgroup 限制 | 受用户 slice 限制 |
| **安全沙盒** | 完整支持 | 部分指令不可用（如 `PrivateUsers` 可能受限） |
| **适合场景** | 系统级守护、多用户共享 | 用户个人工具（如开发者 CLI 守护） |

**Linger 模式**:

用户级服务默认在用户注销后停止。对于需要持续运行的 ScriptGuard，需要启用 linger：

```bash
# 启用 linger（用户注销后服务继续运行）
loginctl enable-linger $USER

# 验证
loginctl show-user $USER | grep Linger
# Linger=yes
```

> **来源**: [superuser.com — systemd user vs system services](https://superuser.com/questions/853717/what-is-the-difference-between-systemds-user-and-system-services); [oneuptime.com — systemd 用户服务设置 (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-set-up-systemd-user-services-on-ubuntu/view)

**ScriptGuard 推荐**: 默认安装为**用户级服务**（`--user` 模式），因为 ScriptGuard 守护的是用户工具链脚本（如 `~/.local/bin/claude`），不需要系统级权限。同时提供 `--system` 选项供高级场景使用。安装时自动执行 `loginctl enable-linger` 确保注销后服务继续运行。

### 1.8 信号处理与优雅重载 (Signal Handling & Graceful Reload)

systemd 通过信号与服务通信，ScriptGuard 需要正确处理以下信号：

| 信号 | 触发方式 | 预期行为 |
|------|---------|---------|
| `SIGTERM` | `systemctl stop` | 优雅关闭：发送 `STOPPING=1`，保存状态，关闭文件监控，退出 |
| `SIGHUP` | `systemctl reload` / `ExecReload` | 重新加载配置：发送 `RELOADING=1`，重新读取配置文件，更新文件监控列表，发送 `READY=1` |
| `SIGINT` | 终端中断（调试模式） | 同 SIGTERM |
| `SIGUSR1` | 自定义 | 可用于触发手动备份或状态报告 |

**unit 文件中的信号配置**:
```ini
[Service]
ExecReload=/bin/kill -HUP $MAINPID
TimeoutStopSec=30s
KillMode=mixed
KillSignal=SIGTERM
FinalKillSignal=SIGKILL
```

- `TimeoutStopSec=30s`：优雅关闭超时后发送 SIGKILL
- `KillMode=mixed`：SIGTERM 发给主进程，SIGKILL 发给 cgroup 中所有进程
- `ExecReload`：定义 `systemctl reload` 的行为

> **来源**: [systemd.kill(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.kill.html)

### 1.9 ScriptGuard systemd 单元文件完整示例

```ini
# ~/.config/systemd/user/scriptguard.service (用户级)
# 或 /etc/systemd/system/scriptguard.service (系统级)
[Unit]
Description=ScriptGuard - File Watch & Auto-Restore Daemon
Documentation=https://github.com/user/scriptguard
After=network.target
ConditionPathExists=%h/.config/scriptguard/config.toml

[Service]
Type=notify
ExecStart=/usr/local/bin/scriptguard daemon
ExecReload=/bin/kill -HUP $MAINPID

# 看门狗：30秒内必须发送心跳
WatchdogSec=30s

# 重启策略
Restart=on-failure
RestartSec=5s
StartLimitIntervalSec=300
StartLimitBurst=5

# 优雅关闭
TimeoutStopSec=30s
KillMode=mixed

# 资源限制
LimitNOFILE=65536
MemoryMax=256M
MemoryHigh=200M
CPUQuota=25%
TasksMax=64

# === 安全沙盒 ===
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=%h/.config/scriptguard %h/.local/share/scriptguard
PrivateTmp=yes
PrivateDevices=yes
NoNewPrivileges=yes
RestrictSUIDSGID=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
RestrictNamespaces=yes
LockPersonality=yes
ProtectHostname=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
SystemCallErrorNumber=EPERM
MemoryDenyWriteExecute=yes
RestrictRealtime=yes

# 环境变量
Environment=SCRIPTGUARD_LOG=info
Environment=RUST_BACKTRACE=1

# 日志
StandardOutput=journal
StandardError=journal
SyslogIdentifier=scriptguard

[Install]
WantedBy=default.target
```

**可选 socket 单元**（用于 Web UI 按需启动）:
```ini
# ~/.config/systemd/user/scriptguard-web.socket
[Unit]
Description=ScriptGuard Web UI Socket

[Socket]
ListenStream=127.0.0.1:9876
Accept=false
NoDelay=true

[Install]
WantedBy=sockets.target
```

---

## 2. macOS launchd plist 配置

### 2.1 LaunchAgents vs LaunchDaemons

| 维度 | LaunchDaemons | LaunchAgents |
|-----|--------------|-------------|
| **运行时机** | 系统启动（登录前） | 用户登录后 |
| **运行身份** | root 或指定用户 | 当前登录用户 |
| **GUI 访问** | 不可 | 可以 |
| **安装路径** | `/Library/LaunchDaemons/` | `~/Library/LaunchAgents/` (用户级) 或 `/Library/LaunchAgents/` (全局) |
| **管理命令** | `sudo launchctl bootstrap system /path` | `launchctl bootstrap gui/$UID /path` |
| **文件权限** | 必须 root:wheel 所有, 644 | 当前用户所有 |
| **网络** | 可在网络就绪前启动 | 网络通常已就绪 |
| **适合场景** | 系统级服务（Web 服务器、安全软件） | 用户级工具（同步客户端、菜单栏工具） |

**launchctl 现代命令** (macOS 10.10+):

| 旧命令 | 新命令 | 说明 |
|-------|-------|------|
| `launchctl load <plist>` | `launchctl bootstrap gui/$UID <plist>` | 加载服务 |
| `launchctl unload <plist>` | `launchctl bootout gui/$UID/<label>` | 卸载服务 |
| `launchctl start <label>` | `launchctl kickstart gui/$UID/<label>` | 手动启动 |
| `launchctl list` | `launchctl print gui/$UID` | 列出服务 |

> **来源**: [Apple Developer — Creating Launch Daemons and Agents](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html); [opschronicle.com — macOS LaunchAgents vs LaunchDaemons](https://opschronicle.com/macos-launchagents-vs-launchdaemons/); [keith.github.io — launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)

**ScriptGuard 推荐**: 安装为 **LaunchAgent**（`~/Library/LaunchAgents/`），因为守护的是用户级工具脚本，不需要 root 权限。

### 2.2 KeepAlive 配置选项 (KeepAlive Configuration Options)

`KeepAlive` 可以是布尔值（简单模式）或字典（条件模式）：

**简单模式** — 无条件保持运行：
```xml
<key>KeepAlive</key>
<true/>
```

**条件字典模式** — 根据条件决定是否保活：

| 键 | 类型 | 含义 | ScriptGuard 适用性 |
|----|-----|------|-------------------|
| `SuccessfulExit` | Boolean | `false` = 仅在异常退出（非 0）时重启 | **推荐** — 允许正常 `scriptguard stop` 退出 |
| `PathState` | Dict{path: bool} | 指定路径存在/不存在时保活 | 可用于配置文件存在时才启动 |
| `NetworkState` | Boolean | 网络可用时保活 | 不适用（ScriptGuard 不依赖网络核心功能） |
| `Crashed` | Boolean | 仅崩溃时重启 | 替代方案，但不如 `SuccessfulExit` 灵活 |
| `OtherJobEnabled` | Dict{label: bool} | 依赖其他 job 状态 | 不适用 |

> **来源**: [launchd.info — launchd 教程](https://launchd.info/); [Apple Developer — launchd plist 参考](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html)

**推荐配置**:
```xml
<key>KeepAlive</key>
<dict>
    <key>SuccessfulExit</key>
    <false/>
    <key>PathState</key>
    <dict>
        <key>/Users/dev/.config/scriptguard/config.toml</key>
        <true/>
    </dict>
</dict>
```
含义：(1) 进程以非 0 退出码退出时重启；(2) 配置文件存在时才保持运行。正常 `scriptguard stop` 使用 `exit(0)` 则不会触发重启。

### 2.3 WatchPaths — 原生文件监控触发 (Native File Watch Trigger)

launchd 的 `WatchPaths` 在指定路径发生变化时自动启动 job，这与 ScriptGuard 的文件监控功能有天然协同：

```xml
<key>WatchPaths</key>
<array>
    <string>/usr/local/bin/claude</string>
    <string>/Users/dev/.local/bin/</string>
</array>
```

| 特性 | 说明 |
|-----|------|
| **触发机制** | 路径被创建、修改或删除时启动 job |
| **粒度** | 目录级（目录内任何变化都触发）或文件级 |
| **限制** | 路径在 job 加载时必须存在，否则监控失效 |
| **合并** | 快速连续变更可能被合并为一次触发 |
| **底层** | 使用 kqueue (`NOTE_WRITE`) 实现 |
| **与 ScriptGuard 协同** | 可作为唤醒触发器：平时不运行，文件变化时启动、修复后退出 |

> **来源**: [superuser.com — launchd WatchPaths 机制](https://superuser.com/questions/318700/launchd-watchpaths-directive-stopped-triggering-job); [launchd.info](https://launchd.info/); [keith.github.io — launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)

**ScriptGuard 架构考量**: 可设计两种运行模式：
1. **持续 daemon 模式**: `KeepAlive=true`，ScriptGuard 内部使用 kqueue 持续监控
2. **按需触发模式**: `WatchPaths` 触发，ScriptGuard 启动→检查→修复→退出。轻量但响应较慢

推荐使用**模式 1（持续 daemon）**，因为 ScriptGuard 需要维护备份状态和 Web UI。`WatchPaths` 可作为辅助唤醒机制。

### 2.4 ProcessType 与资源管理 (ProcessType & Resource Management)

launchd 提供 `ProcessType` 键来声明进程的资源优先级，系统据此应用不同的 QoS (Quality of Service) 策略：

| ProcessType 值 | 适用场景 | CPU 优先级 | I/O 优先级 | ScriptGuard 适用性 |
|---------------|---------|-----------|-----------|-------------------|
| `Standard` | 面向用户的交互式进程 | 正常 | 正常 | Web UI 交互时适用 |
| `Background` | 后台非用户直接请求的工作 | 低 | 低 | **推荐** — 文件监控属后台任务 |
| `Adaptive` | 根据负载动态调整（macOS 12+） | 动态 | 动态 | 可作为替代 |
| (未指定) | 默认 | 轻度限制 | 轻度限制 | 可接受 |

**辅助资源管理键**:

| 键 | 说明 | 推荐值 |
|----|------|-------|
| `LowPriorityBackgroundIO` | 降低文件 I/O 优先级 | `true` — ScriptGuard 的文件读写不需要高优先级 |
| `Nice` | 进程优先级调整 (−20 到 20) | `5` — 稍低于正常优先级 |
| `ExitTimeOut` | 优雅关闭超时秒数 (SIGTERM→SIGKILL) | `30` |
| `ThrottleInterval` | 最小重启间隔（秒） | `5` — 防止崩溃循环 |
| `StartInterval` | 周期性启动间隔（秒） | 不适用（ScriptGuard 是持续运行 daemon） |

> **来源**: [Apple Developer — LAUNCH_JOBKEY_LOWPRIORITYBACKGROUNDIO](https://developer.apple.com/documentation/xpc/launch_jobkey_lowprioritybackgroundio); [apple.stackexchange.com — launchd 低优先级后台进程](https://apple.stackexchange.com/questions/149086/what-is-the-best-practice-for-creating-a-daemon-with-launchd-that-runs-at-lower)

### 2.5 日志配置 (Logging Configuration)

```xml
<key>StandardOutPath</key>
<string>/Users/dev/.local/share/scriptguard/stdout.log</string>
<key>StandardErrorPath</key>
<string>/Users/dev/.local/share/scriptguard/stderr.log</string>
```

**日志管理注意事项**:
- launchd **不提供**日志轮转功能
- 方案 A：使用 `newsyslog` 配置轮转（`/etc/newsyslog.d/scriptguard.conf`）
- 方案 B（推荐）：在 ScriptGuard 内部使用 `tracing-appender` crate 的 `RollingFileAppender`
- macOS 统一日志系统（`os_log`）可作为补充，通过 `log` 命令查看

**newsyslog 配置示例**:
```
# /etc/newsyslog.d/scriptguard.conf
# logfilename                                     [owner:group] mode count size when flags
/Users/dev/.local/share/scriptguard/stdout.log     644  5     1024 *     J
/Users/dev/.local/share/scriptguard/stderr.log     644  5     1024 *     J
```

> **来源**: [mranv.pages.dev — Production-Grade macOS Launch Agents](https://mranv.pages.dev/posts/macos-production-grade-launch-agents)

### 2.6 SMAppService — 现代 macOS 服务注册 API

从 macOS 13 (Ventura) 开始，Apple 引入 `SMAppService` API 作为管理 LaunchDaemons/LaunchAgents 的现代方式：

| 特性 | 传统 plist 安装 | SMAppService |
|-----|---------------|-------------|
| **注册方式** | 手动复制 plist 到 ~/Library/LaunchAgents/ | 通过 Swift/ObjC API 调用 `register()` |
| **权限** | 用户/root 权限 | 需要 App Bundle 包含 daemon |
| **用户控制** | 无 GUI 控制 | 系统设置 → 登录项中管理 |
| **更新** | 手动替换 plist | 自动跟随 app 更新 |
| **适用场景** | CLI 工具、第三方开发 | App Store 应用、正式发布的 macOS app |

> **来源**: [Apple Developer — SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice)

**ScriptGuard 评估**: SMAppService 要求 daemon 嵌入 App Bundle 中，**不适合** ScriptGuard 这类通过 CLI 安装的独立工具。传统 plist 安装方式更适合 ScriptGuard 的使用场景。但如果未来发布 macOS GUI 版本，可考虑迁移到 SMAppService。

### 2.7 ScriptGuard launchd plist 完整示例

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <!-- 服务标识 -->
    <key>Label</key>
    <string>com.scriptguard.agent</string>

    <!-- 可执行文件路径与参数 -->
    <key>ProgramArguments</key>
    <array>
        <string>/usr/local/bin/scriptguard</string>
        <string>daemon</string>
    </array>

    <!-- 工作目录 -->
    <key>WorkingDirectory</key>
    <string>/Users/dev</string>

    <!-- 环境变量 -->
    <key>EnvironmentVariables</key>
    <dict>
        <key>SCRIPTGUARD_LOG</key>
        <string>info</string>
        <key>RUST_BACKTRACE</key>
        <string>1</string>
    </dict>

    <!-- 登录时自动启动 -->
    <key>RunAtLoad</key>
    <true/>

    <!-- 崩溃时重启 + 配置文件存在时保活 -->
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>

    <!-- 重启限流 -->
    <key>ThrottleInterval</key>
    <integer>5</integer>

    <!-- 优雅关闭超时 -->
    <key>ExitTimeOut</key>
    <integer>30</integer>

    <!-- 后台进程优先级 -->
    <key>ProcessType</key>
    <string>Background</string>
    <key>LowPriorityBackgroundIO</key>
    <true/>
    <key>Nice</key>
    <integer>5</integer>

    <!-- 日志输出 -->
    <key>StandardOutPath</key>
    <string>/Users/dev/.local/share/scriptguard/stdout.log</string>
    <key>StandardErrorPath</key>
    <string>/Users/dev/.local/share/scriptguard/stderr.log</string>

    <!-- 资源限制 -->
    <key>SoftResourceLimits</key>
    <dict>
        <key>NumberOfFiles</key>
        <integer>65536</integer>
    </dict>
    <key>HardResourceLimits</key>
    <dict>
        <key>NumberOfFiles</key>
        <integer>65536</integer>
    </dict>
</dict>
</plist>
```

---

## 3. Rust 守护进程化方案

### 3.1 方案对比总览 (Approach Comparison Overview)

| 方案 | crate | 原理 | systemd 支持 | macOS 支持 | 复杂度 | 可靠性 | 推荐等级 |
|------|-------|------|-------------|-----------|--------|--------|---------|
| **让 systemd/launchd 管理** | `sd-notify` | 前台运行，服务管理器负责生命周期 | 原生 `Type=notify` | launchd 天然支持前台进程 | 低 | **高** | ⭐⭐⭐⭐⭐ |
| `daemonize` / `daemonix` | `daemonix` | fork + setsid + PID 文件 | 兼容 `Type=forking` | 仅 POSIX fork 可用 | 中 | 中 | ⭐⭐⭐ |
| `nix` crate 手动 fork | `nix` | 手动调用 fork/setsid/umask | 兼容但需自行处理信号 | 需条件编译 | 高 | 低 | ⭐⭐ |
| Socket Activation | `listenfd` / `listen-fds` | systemd 预分配 fd，按需启动 | 原生支持 | 不适用 | 中 | 高 | ⭐⭐⭐⭐ (仅限 Web UI) |

### 3.2 方案一：现代方案 — 让服务管理器管理进程（推荐）

**核心思路**: 程序以前台模式运行，依赖 systemd/launchd 管理进程生命周期（启动、重启、日志）。

**sd-notify crate 信息**:
- 最新版本：**0.5.0**（2026-03-09 发布）
- MSRV：1.82
- 总下载量：9.9M+
- 依赖：纯 Rust，可选 `libc` 和 `sendfd` feature
- 34 个逆向依赖

```rust
// Cargo.toml: sd-notify = "0.5"
use sd_notify::NotifyState;

fn main() -> anyhow::Result<()> {
    // 1. 初始化阶段
    let config = load_config()?;
    let watcher = setup_file_watchers(&config)?;
    let web_server = start_web_ui(&config)?;

    // 2. 通知 systemd 服务就绪
    let _ = sd_notify::notify(true, &[
        NotifyState::Ready,
        NotifyState::Status("ScriptGuard initialized, watching files"),
    ]);

    // 3. 启动 watchdog 心跳（从环境变量读取间隔）
    if sd_notify::watchdog_enabled(false, &mut None) {
        let wd_usec: u64 = std::env::var("WATCHDOG_USEC")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(30_000_000);
        let interval = std::time::Duration::from_micros(wd_usec * 2 / 3);

        std::thread::spawn(move || loop {
            std::thread::sleep(interval);
            let _ = sd_notify::notify(false, &[NotifyState::Watchdog]);
        });
    }

    // 4. 注册信号处理器
    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || {
        let _ = sd_notify::notify(false, &[NotifyState::Stopping]);
        r.store(false, Ordering::SeqCst);
    })?;

    // 5. 注册 SIGHUP 处理器（配置重载）
    #[cfg(unix)]
    {
        use signal_hook::iterator::Signals;
        let mut signals = Signals::new(&[signal_hook::consts::SIGHUP])?;
        let config_handle = config.clone();
        std::thread::spawn(move || {
            for _ in signals.forever() {
                let _ = sd_notify::notify(false, &[NotifyState::Reloading]);
                if let Err(e) = config_handle.reload() {
                    tracing::error!("Config reload failed: {}", e);
                }
                let _ = sd_notify::notify(false, &[NotifyState::Ready]);
            }
        });
    }

    // 6. 主事件循环（前台运行）
    run_event_loop(watcher, web_server, &running)?;

    // 7. 优雅关闭
    let _ = sd_notify::notify(true, &[NotifyState::Stopping]);
    Ok(())
}
```

**优点**:
- 最简单——不需要处理 fork/setsid/PID 文件
- systemd watchdog/journal/status 深度集成
- macOS launchd 天然支持前台进程
- 便于调试（`scriptguard daemon` 可直接在终端运行）
- `sd-notify` 在非 systemd 环境（macOS、Docker）下优雅降级（notify 调用静默失败）

**缺点**:
- 无服务管理器时不能自行后台化（开发/调试场景需要 fallback）

> **来源**: [docs.rs/sd-notify — sd-notify crate 文档](https://docs.rs/sd-notify/latest/sd_notify/); [crates.io/crates/sd-notify v0.5.0](https://crates.io/crates/sd-notify)

### 3.3 方案二：`daemonize` / `daemonix` — 传统 fork 方式

`daemonix` 是 `daemonize` crate 的维护分支，修复了原始 crate 中的未定义行为 (UB) 问题：

| 维度 | `daemonize` | `daemonix` |
|-----|------------|-----------|
| 版本 | 0.5.0 | 0.1.0 |
| 最后更新 | 2023-02 | 2025-11 |
| 总下载量 | 9.9M | 135k |
| UB 修复 | 否 | **是** |
| API | 相同 | 与 `daemonize` 0.5.0 完全兼容 |
| 未来计划 | 停止维护 | 将减少 unsafe 代码 |

```rust
// Cargo.toml: daemonix = "0.1"
use daemonix::Daemonize;

fn main() -> anyhow::Result<()> {
    let daemonize = Daemonize::new()
        .pid_file("/tmp/scriptguard.pid")
        .chown_pid_file(true)
        .working_directory("/var/lib/scriptguard")
        .umask(0o027)
        .stdout(std::fs::File::create("/var/log/scriptguard.out")?)
        .stderr(std::fs::File::create("/var/log/scriptguard.err")?);

    match daemonize.start() {
        Ok(_) => {
            run_daemon()?;
        }
        Err(e) => {
            eprintln!("Daemonize failed: {}", e);
            std::process::exit(1);
        }
    }
    Ok(())
}
```

**优点**:
- 无需外部服务管理器即可后台运行
- PID 文件管理内置
- 适合传统 init 系统和 Docker 容器

**缺点**:
- 与 systemd `Type=notify` 互斥（使用 `Type=forking` 替代）
- 不支持 watchdog
- 需自行实现日志轮转
- 仅 Unix 平台（无 Windows 支持）
- fork 后仅存活调用线程，**多线程程序必须在 fork 前启动**

> **来源**: [crates.io/crates/daemonix](https://crates.io/crates/daemonix); [crates.io/crates/daemonize](https://crates.io/crates/daemonize); [github.com/nix-rust/nix — Issue #2663: daemon will kill all other threads](https://github.com/nix-rust/nix/issues/2663)

### 3.4 方案三：`nix` crate 手动 fork

```rust
use nix::unistd::{fork, setsid, ForkResult};
use nix::sys::stat::umask;
use nix::sys::stat::Mode;

fn daemonize_manual() -> nix::Result<()> {
    // 第一次 fork：脱离终端
    match unsafe { fork()? } {
        ForkResult::Parent { .. } => std::process::exit(0),
        ForkResult::Child => {}
    }

    // 创建新会话
    setsid()?;
    umask(Mode::from_bits_truncate(0o027));

    // 第二次 fork：防止获取控制终端
    match unsafe { fork()? } {
        ForkResult::Parent { .. } => std::process::exit(0),
        ForkResult::Child => {}
    }

    // 重定向标准 fd 到 /dev/null
    let dev_null = nix::fcntl::open(
        "/dev/null",
        nix::fcntl::OFlag::O_RDWR,
        Mode::empty(),
    )?;
    nix::unistd::dup2(dev_null, 0)?; // stdin
    nix::unistd::dup2(dev_null, 1)?; // stdout
    nix::unistd::dup2(dev_null, 2)?; // stderr
    if dev_null > 2 {
        nix::unistd::close(dev_null)?;
    }

    Ok(())
}
```

**优点**:
- 完全控制 daemon 化过程
- 无额外依赖（`nix` 通常已存在于 Rust 项目中）

**缺点**:
- 需要手动处理所有 POSIX 细节（PID 文件、信号、错误处理）
- 大量 `unsafe` 代码
- **多线程 + fork 是已知的不安全组合** — fork 后仅存活调用线程，mutex 可能处于死锁状态
- 容易出错（文件描述符泄漏、信号掩码继承等）
- 平台特定代码多

> **来源**: [docs.rs/nix — nix crate 文档](https://docs.rs/nix/latest/nix/); [github.com/nix-rust/nix — Issue #2663](https://github.com/nix-rust/nix/issues/2663)

### 3.5 方案四：Socket Activation (仅限 Web UI)

```rust
// Cargo.toml: listenfd = "1.0"  或  listen-fds = "0.1"
use listenfd::ListenFd;
use axum::Router;

async fn start_web_server() -> anyhow::Result<()> {
    let app = Router::new()
        .route("/", axum::routing::get(|| async { "ScriptGuard" }))
        .route("/api/status", axum::routing::get(get_status));

    let mut listenfd = ListenFd::from_env();
    let listener = match listenfd.take_tcp_listener(0)? {
        Some(listener) => {
            listener.set_nonblocking(true)?;
            tokio::net::TcpListener::from_std(listener)?
        }
        None => {
            // 非 socket activation 模式 — 自行绑定端口
            tokio::net::TcpListener::bind("127.0.0.1:9876").await?
        }
    };

    tracing::info!("Web UI listening on {}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}
```

适合 Web UI 组件的按需启动，但文件监控核心不适用（需要持续运行）。

**开发模式**：使用 `systemfd` 工具在本地模拟 socket activation：
```bash
cargo install systemfd
systemfd --no-pid -s http::9876 -- cargo watch -x run
```

> **来源**: [crates.io/crates/listenfd v1.0.2](https://crates.io/crates/listenfd); [crates.io/crates/listen-fds v0.1.0](https://crates.io/crates/listen-fds)

### 3.6 Rust 守护进程化方案决策矩阵 (Decision Matrix)

| 评估维度 (权重) | 现代方案 (sd-notify) | daemonix crate | nix 手动 fork | Socket Activation |
|----------------|---------------------|----------------|--------------|-------------------|
| **实现复杂度** (20%) | 5/5 — 极简 | 3/5 — 中等 | 1/5 — 复杂且 unsafe | 3/5 — 中等 |
| **可靠性** (25%) | 5/5 — 服务管理器保障 | 3/5 — 需自行处理 | 2/5 — 多线程+fork 风险 | 5/5 — systemd 保障 |
| **跨平台** (20%) | 4/5 — 非 systemd 环境优雅降级 | 3/5 — 仅 POSIX | 2/5 — 仅 POSIX | 2/5 — 仅 systemd |
| **可观测性** (15%) | 5/5 — journal + status + watchdog | 2/5 — 手动日志 | 2/5 — 手动日志 | 4/5 — journal 集成 |
| **调试便利性** (10%) | 5/5 — 前台运行 | 2/5 — 需禁用 daemon 化 | 2/5 — 同上 | 4/5 — 可回退到 bind |
| **维护成本** (10%) | 5/5 — 极低 | 3/5 — 中等 | 1/5 — 高 (unsafe 审计) | 3/5 — 中等 |
| **加权总分** | **4.7/5** | **2.8/5** | **1.8/5** | **3.5/5** |

**结论**: 采用**现代方案**（前台运行 + `sd-notify` v0.5），同时为开发/调试场景和无服务管理器环境保留 `--background` 标志（使用 `daemonix` crate 作为 fallback）。

### 3.7 Rust 信号处理 (Signal Handling)

ScriptGuard 需要正确处理 Unix 信号以实现优雅关闭和配置重载：

**推荐 crate**: `signal-hook` (异步安全) 或 `ctrlc` (仅 SIGINT/SIGTERM)

```rust
use signal_hook::consts::{SIGTERM, SIGINT, SIGHUP, SIGUSR1};
use signal_hook::iterator::Signals;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub fn setup_signal_handlers(
    running: Arc<AtomicBool>,
    config: Arc<Config>,
) -> anyhow::Result<()> {
    let mut signals = Signals::new(&[SIGTERM, SIGINT, SIGHUP, SIGUSR1])?;

    std::thread::spawn(move || {
        for sig in signals.forever() {
            match sig {
                SIGTERM | SIGINT => {
                    tracing::info!("Received shutdown signal");
                    let _ = sd_notify::notify(false, &[
                        sd_notify::NotifyState::Stopping,
                    ]);
                    running.store(false, Ordering::SeqCst);
                    break;
                }
                SIGHUP => {
                    tracing::info!("Received SIGHUP, reloading config");
                    let _ = sd_notify::notify(false, &[
                        sd_notify::NotifyState::Reloading,
                    ]);
                    match config.reload() {
                        Ok(_) => {
                            let _ = sd_notify::notify(false, &[
                                sd_notify::NotifyState::Ready,
                                sd_notify::NotifyState::Status(
                                    "Config reloaded successfully"
                                ),
                            ]);
                        }
                        Err(e) => {
                            tracing::error!("Reload failed: {}", e);
                            let _ = sd_notify::notify(false, &[
                                sd_notify::NotifyState::Ready,
                                sd_notify::NotifyState::Status(
                                    "Config reload failed, using previous"
                                ),
                            ]);
                        }
                    }
                }
                SIGUSR1 => {
                    tracing::info!("Received SIGUSR1, dumping status");
                }
                _ => {}
            }
        }
    });

    Ok(())
}
```

> **来源**: [docs.rs/signal-hook — signal-hook crate](https://docs.rs/signal-hook/latest/signal_hook/); [docs.rs/ctrlc — ctrlc crate](https://docs.rs/ctrlc/latest/ctrlc/)

---

## 4. 自动注册 CLI 模式

### 4.1 Rust 服务管理 crate 对比 (Service Management Crate Comparison)

| crate | 版本 | 最后更新 | 下载量 | systemd | launchd | Windows | OpenRC/rc.d | API 风格 | 推荐等级 |
|-------|------|---------|--------|---------|---------|---------|------------|---------|---------|
| `service-manager` | 0.11.0 | 2026-02-18 | 390k+ | ✅ | ✅ | ✅ (sc.exe, WinSW) | ✅ (OpenRC, rc.d) | trait-based, `native()` 自动检测 | ⭐⭐⭐⭐⭐ |
| `svc-mgr` | 0.1.1 | 2026-02-25 | 较新 | ✅ | ✅ | ✅ (sc.exe, WinSW) | ✅ (OpenRC, rc.d) | builder pattern, 命令预览 | ⭐⭐⭐⭐ |
| `uni_service_manager` | 0.1.11 | 2026-01-09 | 较新 | ✅ | ✅ | ✅ | — | 平台感知 capability detection | ⭐⭐⭐ |

> **来源**: [docs.rs/service-manager](https://docs.rs/service-manager/latest/service_manager/); [crates.io/crates/svc-mgr](https://crates.io/crates/svc-mgr); [crates.io/crates/uni_service_manager](https://crates.io/crates/uni_service_manager)

**推荐**: `service-manager` — 最成熟、下载量最大、API 设计清晰、支持最多平台。`svc-mgr` 作为后备选择（更现代的 builder API 和内置重启策略支持）。

### 4.2 CLI UX 设计 (CLI UX Design)

```
scriptguard install-service [OPTIONS]
    --user              安装为用户级服务 (默认)
    --system            安装为系统级服务 (需要 sudo)
    --autostart         开机/登录时自动启动 (默认: true)
    --no-autostart      不自动启动
    --force             强制重新安装（已安装时覆盖）

scriptguard uninstall-service [OPTIONS]
    --user              卸载用户级服务 (默认)
    --system            卸载系统级服务

scriptguard service-status
    显示当前服务安装状态、运行状态、PID、uptime 等

scriptguard service-logs [OPTIONS]
    --follow, -f        持续输出日志
    --lines, -n <N>     显示最后 N 行 (默认: 50)
    --since <TIME>      显示指定时间后的日志
```

**UX 设计原则**:
1. 默认用户级安装 — 无需 sudo 降低使用门槛
2. 安装时自动检测已有安装 — 已安装则提示使用 `--force` 重新安装
3. 安装后立即启动服务 — 除非指定 `--no-autostart`
4. 安装/卸载操作幂等 — 重复安装不报错
5. 清晰的状态反馈 — 安装后显示服务状态和访问命令

**输出示例**:
```
$ scriptguard install-service
✓ Detected service manager: systemd (user mode)
✓ Generated unit file: ~/.config/systemd/user/scriptguard.service
✓ Enabled lingering for user 'dev'
✓ Service installed and started

  Status: active (running) since 2026-03-31 10:00:00
  PID:    12345
  Web UI: http://127.0.0.1:9876

  Useful commands:
    systemctl --user status scriptguard    # 查看状态
    systemctl --user restart scriptguard   # 重启
    journalctl --user -u scriptguard -f    # 查看日志
    scriptguard uninstall-service          # 卸载
```

### 4.3 自动注册实现方案 (Auto-Registration Implementation)

```rust
use service_manager::*;
use std::ffi::OsString;
use std::path::PathBuf;

const SERVICE_LABEL: &str = "com.scriptguard.agent";

pub struct ServiceInstaller {
    exe_path: PathBuf,
    system_level: bool,
    autostart: bool,
}

impl ServiceInstaller {
    pub fn new(system_level: bool, autostart: bool) -> anyhow::Result<Self> {
        let exe_path = std::env::current_exe()?
            .canonicalize()?;
        Ok(Self { exe_path, system_level, autostart })
    }

    pub fn install(&self) -> anyhow::Result<()> {
        let manager = self.get_manager()?;
        let label: ServiceLabel = SERVICE_LABEL.parse()?;

        if self.is_installed(&manager, &label) {
            anyhow::bail!(
                "Service already installed. Use --force to reinstall."
            );
        }

        let custom_content = self.generate_service_config();

        manager.install(ServiceInstallCtx {
            label: label.clone(),
            program: self.exe_path.clone(),
            args: vec![OsString::from("daemon")],
            autostart: self.autostart,
            contents: Some(custom_content),
            username: None,
            working_directory: None,
            environment: Some(vec![
                ("SCRIPTGUARD_LOG".into(), "info".into()),
                ("RUST_BACKTRACE".into(), "1".into()),
            ]),
        })?;

        #[cfg(target_os = "linux")]
        if !self.system_level {
            self.enable_linger()?;
        }

        if self.autostart {
            manager.start(ServiceStartCtx {
                label: label.clone(),
            })?;
        }

        self.print_success_message(&label)?;
        Ok(())
    }

    pub fn uninstall(&self) -> anyhow::Result<()> {
        let manager = self.get_manager()?;
        let label: ServiceLabel = SERVICE_LABEL.parse()?;

        let _ = manager.stop(ServiceStopCtx { label: label.clone() });
        manager.uninstall(ServiceUninstallCtx { label })?;

        println!("ScriptGuard service uninstalled.");
        Ok(())
    }

    pub fn reinstall(&self) -> anyhow::Result<()> {
        let manager = self.get_manager()?;
        let label: ServiceLabel = SERVICE_LABEL.parse()?;

        let _ = manager.stop(ServiceStopCtx { label: label.clone() });
        let _ = manager.uninstall(ServiceUninstallCtx {
            label: label.clone(),
        });

        self.install()
    }

    fn get_manager(&self) -> anyhow::Result<Box<dyn ServiceManager>> {
        let manager = <dyn ServiceManager>::native()?;
        Ok(manager)
    }

    fn is_installed(
        &self,
        manager: &Box<dyn ServiceManager>,
        label: &ServiceLabel,
    ) -> bool {
        manager.status(ServiceStatusCtx {
            label: label.clone(),
        }).is_ok()
    }

    fn generate_service_config(&self) -> String {
        if cfg!(target_os = "macos") {
            self.generate_launchd_plist()
        } else {
            self.generate_systemd_unit()
        }
    }

    #[cfg(target_os = "linux")]
    fn enable_linger(&self) -> anyhow::Result<()> {
        let user = std::env::var("USER")?;
        let status = std::process::Command::new("loginctl")
            .args(["enable-linger", &user])
            .status()?;
        if !status.success() {
            tracing::warn!("Failed to enable linger for user {}", user);
        }
        Ok(())
    }

    fn print_success_message(
        &self,
        _label: &ServiceLabel,
    ) -> anyhow::Result<()> {
        println!("✓ ScriptGuard service installed and started.");
        Ok(())
    }
}
```

### 4.4 平台与服务管理器自动检测 (Platform & Service Manager Auto-Detection)

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ServicePlatform {
    SystemdSystem,
    SystemdUser,
    Launchd,
    Unknown,
}

impl ServicePlatform {
    pub fn detect(system_level: bool) -> Self {
        #[cfg(target_os = "macos")]
        {
            return ServicePlatform::Launchd;
        }

        #[cfg(target_os = "linux")]
        {
            if std::path::Path::new("/run/systemd/system").exists() {
                return if system_level {
                    ServicePlatform::SystemdSystem
                } else {
                    ServicePlatform::SystemdUser
                };
            }
            return ServicePlatform::Unknown;
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            return ServicePlatform::Unknown;
        }
    }

    pub fn unit_file_path(&self, label: &str) -> Option<PathBuf> {
        match self {
            ServicePlatform::SystemdSystem => {
                Some(PathBuf::from(format!(
                    "/etc/systemd/system/{}.service", label
                )))
            }
            ServicePlatform::SystemdUser => {
                let home = std::env::var("HOME").ok()?;
                Some(PathBuf::from(format!(
                    "{}/.config/systemd/user/{}.service", home, label
                )))
            }
            ServicePlatform::Launchd => {
                let home = std::env::var("HOME").ok()?;
                Some(PathBuf::from(format!(
                    "{}/Library/LaunchAgents/{}.plist", home, label
                )))
            }
            ServicePlatform::Unknown => None,
        }
    }
}
```

> **来源**: `service-manager` crate 内部即使用类似检测逻辑。参见 [docs.rs/service-manager](https://docs.rs/service-manager/latest/service_manager/)

### 4.5 升级处理 (Upgrade Handling)

当二进制文件更新后，服务可能引用旧路径或需要刷新 unit 文件：

```rust
pub fn handle_upgrade(force: bool) -> anyhow::Result<()> {
    let installer = ServiceInstaller::new(false, true)?;

    if !installer.is_service_installed() {
        if force {
            return installer.install();
        }
        anyhow::bail!("Service not installed. Use 'install-service' first.");
    }

    let current_exe = std::env::current_exe()?.canonicalize()?;
    let installed_exe = installer.get_installed_exe_path()?;

    if current_exe == installed_exe {
        println!("Service binary path unchanged. Restarting...");
        installer.restart()?;
    } else {
        println!(
            "Binary path changed: {} -> {}",
            installed_exe.display(),
            current_exe.display()
        );
        println!("Reinstalling service...");
        installer.reinstall()?;
    }

    Ok(())
}
```

**升级流程**:
1. 检测是否已安装服务
2. 比较当前二进制路径与服务配置中的路径
3. 路径相同：仅重启服务
4. 路径不同：停止→卸载→重新安装→启动
5. 输出升级结果

建议在 `scriptguard install-service` 中自动检测是否已安装，若已安装且未指定 `--force` 则提示用户确认。

### 4.6 自定义 Unit 文件生成 (Custom Unit File Generation)

虽然 `service-manager` crate 可自动生成 unit 文件，但为了支持 ScriptGuard 特有的配置（watchdog、安全沙盒、资源限制），建议提供自定义模板：

```rust
fn generate_systemd_unit(&self) -> String {
    let exe = self.exe_path.display();
    let security = if self.system_level {
        r#"ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=/var/lib/scriptguard /etc/scriptguard
PrivateUsers=yes"#
    } else {
        r#"ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=%h/.config/scriptguard %h/.local/share/scriptguard"#
    };

    format!(r#"[Unit]
Description=ScriptGuard - File Watch & Auto-Restore Daemon
Documentation=https://github.com/user/scriptguard
After=network.target
ConditionPathExists=%h/.config/scriptguard/config.toml

[Service]
Type=notify
ExecStart={exe} daemon
ExecReload=/bin/kill -HUP $MAINPID
WatchdogSec=30s
Restart=on-failure
RestartSec=5s
StartLimitIntervalSec=300
StartLimitBurst=5
TimeoutStopSec=30s

LimitNOFILE=65536
MemoryMax=256M
MemoryHigh=200M
CPUQuota=25%
TasksMax=64

{security}
PrivateTmp=yes
PrivateDevices=yes
NoNewPrivileges=yes
RestrictSUIDSGID=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
SystemCallErrorNumber=EPERM
MemoryDenyWriteExecute=yes

Environment=SCRIPTGUARD_LOG=info
StandardOutput=journal
StandardError=journal
SyslogIdentifier=scriptguard

[Install]
WantedBy=default.target
"#)
}

fn generate_launchd_plist(&self) -> String {
    let exe = self.exe_path.display();
    let home = std::env::var("HOME").unwrap_or_default();

    format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.scriptguard.agent</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>daemon</string>
    </array>
    <key>WorkingDirectory</key>
    <string>{home}</string>
    <key>EnvironmentVariables</key>
    <dict>
        <key>SCRIPTGUARD_LOG</key>
        <string>info</string>
        <key>RUST_BACKTRACE</key>
        <string>1</string>
    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>5</integer>
    <key>ExitTimeOut</key>
    <integer>30</integer>
    <key>ProcessType</key>
    <string>Background</string>
    <key>LowPriorityBackgroundIO</key>
    <true/>
    <key>Nice</key>
    <integer>5</integer>
    <key>StandardOutPath</key>
    <string>{home}/.local/share/scriptguard/stdout.log</string>
    <key>StandardErrorPath</key>
    <string>{home}/.local/share/scriptguard/stderr.log</string>
    <key>SoftResourceLimits</key>
    <dict>
        <key>NumberOfFiles</key>
        <integer>65536</integer>
    </dict>
    <key>HardResourceLimits</key>
    <dict>
        <key>NumberOfFiles</key>
        <integer>65536</integer>
    </dict>
</dict>
</plist>
"#)
}
```

### 4.7 服务集成测试策略 (Service Integration Testing Strategy)

| 测试层次 | 测试内容 | 工具/方法 |
|---------|---------|----------|
| **单元测试** | unit/plist 模板生成正确性 | `assert_eq!` 比对期望输出 |
| **单元测试** | 平台检测逻辑 | `cfg` 条件编译 + mock |
| **集成测试** | sd_notify 消息发送 | 创建 `NOTIFY_SOCKET`，验证消息内容 |
| **集成测试** | 信号处理 | `nix::sys::signal::kill` 发送信号，验证行为 |
| **系统测试** | 安装/卸载/启动/停止完整流程 | CI 中使用 systemd 容器 (`systemd/systemd:latest`) |
| **系统测试** | watchdog 心跳 | 设置短 `WatchdogSec`，验证不被杀 |
| **系统测试** | 崩溃重启 | `kill -9` 后验证自动重启 |
| **安全测试** | systemd-analyze security | 验证安全得分 ≤ 3.0 |

**测试示例 — sd_notify 消息验证**:

```rust
#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixDatagram;
    use tempfile::tempdir;

    #[test]
    fn test_sd_notify_ready() {
        let dir = tempdir().unwrap();
        let socket_path = dir.path().join("notify.sock");
        let sock = UnixDatagram::bind(&socket_path).unwrap();

        std::env::set_var("NOTIFY_SOCKET", &socket_path);

        let _ = sd_notify::notify(true, &[
            sd_notify::NotifyState::Ready,
        ]);

        let mut buf = [0u8; 1024];
        let n = sock.recv(&mut buf).unwrap();
        let msg = std::str::from_utf8(&buf[..n]).unwrap();
        assert!(msg.contains("READY=1"));
    }
}
```

> **来源**: [systemd.exec(5) — NOTIFY_SOCKET 环境变量](https://www.freedesktop.org/software/systemd/man/systemd.exec.html)

---

## 5. 综合推荐

### 5.1 ScriptGuard 服务集成架构

```
┌───────────────────────────────────────────────────────────────┐
│  scriptguard install-service                                   │
│  ┌──────────────────────┐     ┌──────────────────────────────┐│
│  │ 平台检测              │     │ 生成 unit/plist 文件          ││
│  │ ServicePlatform::     │────▶│ generate_systemd_unit()      ││
│  │   detect()            │     │ generate_launchd_plist()     ││
│  └──────────────────────┘     └──────────────┬───────────────┘│
│                                              │               │
│  ┌──────────────────────┐     ┌──────────────▼───────────────┐│
│  │ 注册服务              │◀────│ 安装 & 启动                   ││
│  │ service-manager API  │     │ manager.install()            ││
│  │                      │     │ manager.start()              ││
│  │                      │     │ enable_linger() [Linux]      ││
│  └──────────────────────┘     └──────────────────────────────┘│
└───────────────────────────────────────────────────────────────┘

┌───────────────────────────────────────────────────────────────┐
│  scriptguard daemon (前台运行模式)                              │
│                                                               │
│  ┌────────────┐  ┌──────────────┐  ┌───────────────────────┐ │
│  │ 1. 加载    │─▶│ 2. 建立文件  │─▶│ 3. sd_notify(READY=1)│ │
│  │    配置    │  │    监控      │  │    STATUS=Watching N  │ │
│  └────────────┘  └──────────────┘  └───────────┬───────────┘ │
│                                                │             │
│  ┌─────────────────────────┐  ┌────────────────▼────────────┐│
│  │ 4. Watchdog 心跳线程    │  │ 5. 主事件循环               ││
│  │    每 20s: WATCHDOG=1   │  │    文件变更 → 校验 → 恢复    ││
│  │    STATUS=Watching N    │  │                             ││
│  └─────────────────────────┘  └─────────────────────────────┘│
│                                                               │
│  ┌─────────────────────────┐  ┌─────────────────────────────┐│
│  │ 6. 信号处理线程          │  │ 7. Web UI (可选)            ││
│  │    SIGTERM → 优雅关闭    │  │    Socket Activation 或     ││
│  │    SIGHUP  → 配置重载    │  │    内嵌 HTTP 服务           ││
│  └─────────────────────────┘  └─────────────────────────────┘│
└───────────────────────────────────────────────────────────────┘
```

### 5.2 最终技术选型 (Final Technology Selection)

| 决策点 | 选型 | 理由 |
|-------|------|------|
| **进程管理策略** | 前台运行 + 服务管理器 | 最简单、最可靠，深度集成 systemd/launchd |
| **systemd 通知** | `sd-notify` crate (v0.5.0) | 轻量、纯 Rust、9.9M 下载、支持 watchdog、2026 年仍活跃维护 |
| **服务类型** | `Type=notify` + `WatchdogSec=30s` | 精确就绪信号 + 活性监控 |
| **服务注册** | `service-manager` crate (v0.11.0) | 最成熟、跨平台统一 API、支持 systemd/launchd/OpenRC/Windows |
| **默认安装级别** | 用户级（systemd `--user` / LaunchAgent） | ScriptGuard 守护用户工具，不需 root |
| **自定义 unit/plist** | 内置模板生成 | 支持 watchdog、安全沙盒、资源限制等高级配置 |
| **安全加固** | 完整 systemd 沙盒 | `ProtectSystem=strict` + `SystemCallFilter` + `PrivateDevices` 等 |
| **信号处理** | `signal-hook` crate | 异步安全、支持 SIGHUP 配置重载 |
| **降级方案** | `daemonix` crate 的 `--background` 模式 | 无服务管理器环境（如 Docker 容器），优于 `daemonize`（修复了 UB） |
| **Socket Activation** | `listenfd` crate (v1.0.2) | 仅用于 Web UI 按需启动（可选功能） |

### 5.3 systemd vs launchd 特性对比 (Feature Comparison)

| 特性 | systemd (Linux) | launchd (macOS) |
|-----|----------------|----------------|
| **就绪信号** | `Type=notify` + `sd_notify(READY=1)` | 不支持（进程启动即视为就绪） |
| **Watchdog** | `WatchdogSec` + `WATCHDOG=1` 心跳 | 不支持（依赖 `KeepAlive` 重启） |
| **配置重载** | `ExecReload` + SIGHUP | 需手动发送信号 |
| **崩溃重启** | `Restart=on-failure` | `KeepAlive.SuccessfulExit=false` |
| **按需启动** | Socket Activation | `WatchPaths` / `LaunchEvents` |
| **日志** | systemd journal（集中管理） | `StandardOutPath`（需自行轮转） |
| **安全沙盒** | 丰富的沙盒指令（40+） | App Sandbox（需 entitlement，CLI 工具不适用） |
| **资源限制** | cgroup v2（MemoryMax、CPUQuota） | `SoftResourceLimits`/`HardResourceLimits` |
| **用户级服务** | `systemctl --user` + `enable-linger` | `~/Library/LaunchAgents/`（登录后自动运行） |
| **服务管理** | `systemctl` 命令 | `launchctl` 命令 |

### 5.4 实现优先级 (Implementation Priority)

| 优先级 | 功能 | 依赖 |
|-------|------|------|
| **P0** | 基础 daemon 前台运行 + `sd-notify` 就绪信号 | — |
| **P0** | `install-service` / `uninstall-service` CLI 命令 | — |
| **P0** | 自定义 systemd unit / launchd plist 模板 | P0 CLI |
| **P1** | systemd watchdog 心跳集成 | P0 daemon |
| **P1** | SIGHUP 配置重载 | P0 daemon |
| **P1** | 安全沙盒加固（systemd 指令） | P0 unit 模板 |
| **P1** | `service-status` / `service-logs` CLI 命令 | P0 CLI |
| **P2** | Socket activation（仅 Web UI 组件） | Web UI 实现 |
| **P2** | `--background` fallback（`daemonix` crate） | — |
| **P2** | systemd-analyze security 集成测试 | P1 安全沙盒 |

---

## 参考文献

1. [systemd.service(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.service.html)
2. [sd_notify(3) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/sd_notify.html)
3. [sd_watchdog_enabled(3) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/latest/sd_watchdog_enabled.html)
4. [systemd.exec(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.exec.html)
5. [systemd.resource-control(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.resource-control.html)
6. [systemd.kill(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.kill.html)
7. [systemd-analyze(1) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/latest/systemd-analyze.html)
8. [Apple Developer — Creating Launch Daemons and Agents](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html)
9. [Apple Developer — SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice)
10. [keith.github.io — launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)
11. [launchd.info — launchd 教程](https://launchd.info/)
12. [opschronicle.com — macOS LaunchAgents vs LaunchDaemons](https://opschronicle.com/macos-launchagents-vs-launchdaemons/)
13. [mranv.pages.dev — Production-Grade macOS Launch Agents](https://mranv.pages.dev/posts/macos-production-grade-launch-agents)
14. [crates.io/crates/sd-notify v0.5.0](https://crates.io/crates/sd-notify) — sd-notify crate (9.9M 总下载)
15. [crates.io/crates/daemonize v0.5.0](https://crates.io/crates/daemonize) — daemonize crate (9.9M 总下载)
16. [crates.io/crates/daemonix v0.1.0](https://crates.io/crates/daemonix) — daemonix crate (daemonize 维护分支，修复 UB)
17. [crates.io/crates/listenfd v1.0.2](https://crates.io/crates/listenfd) — listenfd crate (4.5M 总下载)
18. [crates.io/crates/listen-fds v0.1.0](https://crates.io/crates/listen-fds) — listen-fds crate (现代 fd 传递)
19. [docs.rs/service-manager v0.11.0](https://docs.rs/service-manager/latest/service_manager/) — service-manager crate
20. [crates.io/crates/svc-mgr v0.1.1](https://crates.io/crates/svc-mgr) — svc-mgr crate
21. [crates.io/crates/uni_service_manager v0.1.11](https://crates.io/crates/uni_service_manager) — uni_service_manager crate
22. [docs.rs/nix — nix crate](https://docs.rs/nix/latest/nix/)
23. [docs.rs/signal-hook — signal-hook crate](https://docs.rs/signal-hook/latest/signal_hook/)
24. [github.com/nix-rust/nix — Issue #2663: daemon will kill all other threads](https://github.com/nix-rust/nix/issues/2663)
25. [Baeldung — How to Use systemd-notify](https://www.baeldung.com/linux/systemd-notify)
26. [dev.to — Harden Linux Services with systemd-analyze security](https://dev.to/lyraalishaikh/harden-linux-services-with-systemd-analyze-security-from-score-to-enforceable-policy-3045)
27. [oneuptime.com — systemd 服务加固配置 (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-configure-systemd-service-hardening-on-ubuntu/view)
28. [oneuptime.com — systemd Type=notify 就绪信号指南 (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-use-systemd-type-notify-for-ready-signaling-on-ubuntu/view)
29. [oneuptime.com — systemd watchdog 健康检查配置 (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-configure-systemd-watchdog-for-service-health-checks-on-ubuntu/view)
30. [oneuptime.com — systemd socket activation 服务创建 (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-create-a-systemd-socket-activated-service-on-ubuntu/view)
31. [superuser.com — systemd user vs system services](https://superuser.com/questions/853717/what-is-the-difference-between-systemds-user-and-system-services)
32. [Apple Developer — LAUNCH_JOBKEY_LOWPRIORITYBACKGROUNDIO](https://developer.apple.com/documentation/xpc/launch_jobkey_lowprioritybackgroundio)
33. [apple.stackexchange.com — launchd 低优先级后台进程最佳实践](https://apple.stackexchange.com/questions/149086/what-is-the-best-practice-for-creating-a-daemon-with-launchd-that-runs-at-lower)
34. [tuttlem.github.io — Building a Daemon using Rust (2024)](https://tuttlem.github.io/2024/11/16/building-a-daemon-using-rust.html)
