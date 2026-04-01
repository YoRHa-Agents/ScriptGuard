# System Service & Daemon Research Report

> **Project**: ScriptGuard — Rust file-watching daemon  
> **Research Date**: 2026-03-31  
> **Target Platforms**: Linux (systemd), macOS (launchd)  
> **Update Log**: 2026-03-31 — Full rewrite: added security hardening, signal handling, SMAppService, daemonix, testing strategies

---

## Table of Contents

1. [Executive Summary](#1-executive-summary)
2. [systemd Integration (Linux)](#2-systemd-integration-linux)
3. [macOS launchd Integration](#3-macos-launchd-integration)
4. [Rust Daemonize Approaches](#4-rust-daemonize-approaches)
5. [Auto-Registration CLI Pattern](#5-auto-registration-cli-pattern)
6. [Recommendations for ScriptGuard](#6-recommendations-for-scriptguard)
7. [References](#7-references)

---

## 1. Executive Summary

ScriptGuard is a Rust file-guarding daemon that monitors and protects user tool scripts (e.g., `~/.local/bin/claude`) from being overwritten by automatic updates. To function reliably, it must integrate with the host OS's service management infrastructure to run as a background service that auto-starts on boot, restarts on failure, and provides status feedback.

**Key findings from this research**:

| Decision | Recommendation | Rationale |
|----------|---------------|-----------|
| **Process lifecycle** | Foreground execution, managed by systemd/launchd | Modern best practice; simplest, most reliable; deep integration with service manager features (Source: [freedesktop.org — systemd.service(5)](https://www.freedesktop.org/software/systemd/man/systemd.service.html)) |
| **systemd service type** | `Type=notify` with `WatchdogSec=30s` | Precise readiness signaling ensures dependent services start only after ScriptGuard finishes initialization; watchdog detects hung states (Source: [sd_notify(3)](https://www.freedesktop.org/software/systemd/man/sd_notify.html)) |
| **macOS service model** | LaunchAgent with `KeepAlive.SuccessfulExit=false` | User-level service; auto-restart on crash while allowing clean shutdown via `exit(0)` (Source: [Apple Developer — Creating Launch Daemons and Agents](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html)) |
| **Rust notification crate** | `sd-notify` v0.5.0 (released 2026-03-09) | Pure Rust, 9.9M+ downloads, minimal dependencies, graceful degradation on non-systemd platforms (Source: [crates.io/crates/sd-notify](https://crates.io/crates/sd-notify)) |
| **Service registration** | `service-manager` crate v0.11.0 | Cross-platform unified API supporting systemd, launchd, OpenRC, and Windows (Source: [docs.rs/service-manager](https://docs.rs/service-manager/latest/service_manager/)) |
| **Default install level** | User-level (systemd `--user` / LaunchAgent) | ScriptGuard guards user tools; no root privileges needed |
| **Daemonize fallback** | `daemonix` v0.1.0 via `--background` flag | For environments without a service manager; fixes UB present in original `daemonize` crate (Source: [crates.io/crates/daemonix](https://crates.io/crates/daemonix)) |

The recommended architecture: ScriptGuard runs as a foreground process (`scriptguard daemon`), communicating readiness and health to the service manager via sd_notify. A companion CLI command (`scriptguard install-service`) generates platform-specific service configuration files (systemd unit / launchd plist) with security hardening, resource limits, and watchdog integration, then registers them with the appropriate service manager.

---

## 2. systemd Integration (Linux)

### 2.1 Service Type Comparison

systemd provides multiple service types to accommodate different daemon behaviors. Choosing the correct type affects dependency resolution and readiness signaling.

| Type | Readiness Detection | Use Case | Complexity | ScriptGuard Fit |
|------|-------------------|----------|------------|-----------------|
| `Type=simple` (default) | Assumed ready when main process starts | Daemons that need no init time | Low | Viable as baseline |
| `Type=notify` | Service explicitly sends `READY=1` | Daemons needing init before readiness (load config, set up watchers) | Medium | **Recommended** — fits ScriptGuard's init flow |
| `Type=forking` | Parent exits, child continues | Traditional Unix double-fork daemons | High | Not recommended — modern daemons don't self-fork |
| `Type=oneshot` | Done when ExecStart exits | One-shot tasks (not persistent daemons) | Low | Not applicable |
| `Type=dbus` | Ready when D-Bus name acquired | D-Bus services | Medium | Not applicable |
| `Type=exec` | Ready after `execve()` succeeds | Slightly stricter than `simple` (ensures binary exists) | Low | Viable as fallback |

> **Source**: [systemd.service(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.service.html)

**ScriptGuard Recommendation**: `Type=notify`. ScriptGuard needs to load config, establish file watches (inotify/kqueue), and verify backup integrity at startup. The `notify` type ensures dependent services start only after ScriptGuard is truly ready. If notify features aren't needed, `Type=exec` is a safer choice than `simple` (can detect binary launch failures).

### 2.2 sd_notify Protocol

`Type=notify` services communicate status to systemd via structured messages over a Unix socket (path provided in the `NOTIFY_SOCKET` environment variable):

| Message | Meaning | ScriptGuard Usage |
|---------|---------|------------------|
| `READY=1` | Service initialization complete, ready to serve | Send after config loaded and watchers established |
| `STOPPING=1` | Graceful shutdown beginning | Send on SIGTERM, before cleanup |
| `RELOADING=1` | Configuration reload in progress | Send on SIGHUP, before reloading config |
| `STATUS=<text>` | Human-readable status (shown in `systemctl status`) | `STATUS=Watching 5 files, last restore: 2m ago` |
| `WATCHDOG=1` | Watchdog keepalive ping | Periodic proof-of-liveness |
| `MAINPID=<pid>` | Update tracked main PID | Used if PID changes (rarely needed) |
| `ERRNO=<num>` | Report errno value | Communicate error reason to systemd |
| `WATCHDOG=trigger` | Proactively trigger watchdog restart | Trigger restart on detected internal inconsistency |

> **Source**: [sd_notify(3) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/sd_notify.html); [Baeldung — How to Use systemd-notify](https://www.baeldung.com/linux/systemd-notify)

**Key Implementation Details**:
- `NOTIFY_SOCKET` can be an abstract socket (starting with `@`) or a file path (starting with `/`)
- Notifications are sent via `AF_UNIX` + `SOCK_DGRAM`
- The `sd_notify` first parameter `unset_environment`, if `true`, clears the `NOTIFY_SOCKET` env var to prevent child processes from sending spurious notifications

### 2.3 Watchdog Integration

The systemd watchdog detects services that are running but unresponsive by requiring periodic heartbeat notifications:

```ini
[Service]
Type=notify
WatchdogSec=30s
Restart=on-failure
RestartSec=5s
```

**How It Works**:
- systemd passes `WATCHDOG_USEC` environment variable to the service (microseconds of `WatchdogSec`)
- The service should send `WATCHDOG=1` at intervals of `WatchdogSec / 2` (recommended `WatchdogSec * 2/3`)
- If no heartbeat arrives within the deadline, systemd considers the service hung and applies the `Restart` policy
- `Restart=on-watchdog` can be configured to restart only on watchdog timeout (distinct from other on-failure scenarios)

**Watchdog Timeout Chain**:
```
WatchdogSec=30s
  → WATCHDOG_USEC=30000000 (passed to service)
  → Service sends WATCHDOG=1 every 20s (30s * 2/3)
  → No heartbeat within 30s → systemd sends SIGABRT
  → Restart=on-failure → restart after 5s
```

> **Source**: [sd_watchdog_enabled(3) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/latest/sd_watchdog_enabled.html); [oneuptime.com — systemd Watchdog Health Check Configuration (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-configure-systemd-watchdog-for-service-health-checks-on-ubuntu/view)

**ScriptGuard Implementation**: Set up a timer in the main event loop to send heartbeats every `WatchdogSec * 2/3`. Also leverage `STATUS=` to report the current watched file count and last restore timestamp. If internal state inconsistency is detected (e.g., inotify fd becomes invalid), proactively send `WATCHDOG=trigger` to trigger a restart.

### 2.4 Socket Activation

Socket activation allows systemd to listen on ports and start services on-demand when the first connection arrives, enabling zero-downtime restarts:

**Socket unit (`scriptguard-web.socket`)**:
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

**Service unit addition**:
```ini
[Unit]
Requires=scriptguard-web.socket

[Service]
Type=notify
ExecStart=/usr/local/bin/scriptguard daemon --systemd-socket
NonBlocking=true
```

**Workflow**:
1. systemd creates the socket and listens on the port
2. First connection arrives; systemd starts the service
3. Service receives pre-established file descriptors via `sd_listen_fds()` / `LISTEN_FDS` env var
4. Service processes the connection

**Rust Socket Activation Crate Comparison**:

| Crate | Version | Downloads | MSRV | Features |
|-------|---------|-----------|------|----------|
| `listenfd` | 1.0.2 | 4.5M+ | Stable | Mature, supports systemfd for development mode |
| `listen-fds` | 0.1.0 | New | 1.88 | Modern Rust API, supports `LISTEN_PIDFDID`, named fd, ownership transfer |

> **Source**: [oneuptime.com — systemd Socket Activation Service Creation (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-create-a-systemd-socket-activated-service-on-ubuntu/view); [crates.io/crates/listenfd](https://crates.io/crates/listenfd); [crates.io/crates/listen-fds](https://crates.io/crates/listen-fds)

**ScriptGuard Assessment**: Socket activation is valuable for the Web UI component (on-demand management interface start), but the file-watching core must run continuously. Recommended architecture:
- File-watching core: `Type=notify`, always running
- Web UI: On-demand via socket activation, or as an optional internal module of the core daemon

### 2.5 Resource Limits & Restart Policies

```ini
[Service]
# Restart policy
Restart=on-failure
RestartSec=5s
StartLimitIntervalSec=300
StartLimitBurst=5

# Memory and CPU
MemoryMax=256M
MemoryHigh=200M
CPUQuota=25%
TasksMax=64

# File descriptor limit (file watching needs many fds)
LimitNOFILE=65536
```

| Directive | Meaning | Recommended Value | Notes |
|-----------|---------|-------------------|-------|
| `Restart=on-failure` | Auto-restart on abnormal exit | **on-failure** | Covers watchdog timeout, crashes, non-zero exit |
| `RestartSec=5s` | Delay between restarts | 5 seconds | Prevents rapid restart loops (crash loop) |
| `StartLimitBurst=5` | Max restarts within time window | 5 within 300 seconds | Prevents infinite restart resource drain |
| `MemoryMax=256M` | Hard memory ceiling | 256M | OOM kill if exceeded |
| `MemoryHigh=200M` | Soft memory ceiling | 200M | Triggers memory reclaim pressure when exceeded |
| `LimitNOFILE=65536` | File descriptor ceiling | Scale with watched files | Each inotify watch consumes one fd |
| `TasksMax=64` | Max threads/processes | 64 | Prevents fork bombs |

> **Source**: [systemd.exec(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.exec.html); [systemd.resource-control(5)](https://www.freedesktop.org/software/systemd/man/systemd.resource-control.html)

### 2.6 Security Sandbox Hardening

systemd provides comprehensive sandboxing mechanisms that can significantly reduce a service's attack surface. Use `systemd-analyze security <service>` to evaluate the security score (0–10 scale; lower is more hardened).

**Recommended Security Hardening Configuration for ScriptGuard**:

```ini
[Service]
# === Filesystem Isolation ===
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=%h/.config/scriptguard %h/.local/share/scriptguard
PrivateTmp=yes
PrivateDevices=yes

# === Privilege Control ===
NoNewPrivileges=yes
RestrictSUIDSGID=yes
CapabilityBoundingSet=
AmbientCapabilities=

# === Network Restrictions ===
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6

# === System Call Filtering ===
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
SystemCallErrorNumber=EPERM

# === Namespace Isolation ===
PrivateUsers=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
RestrictNamespaces=yes
LockPersonality=yes
ProtectHostname=yes

# === IPC Isolation ===
PrivateIPC=yes
RestrictRealtime=yes
MemoryDenyWriteExecute=yes
```

**Directive Details**:

| Directive | Function | Impact on ScriptGuard |
|-----------|----------|----------------------|
| `ProtectSystem=strict` | Mount entire filesystem read-only; only `ReadWritePaths` writable | Must explicitly declare config/data directories |
| `ProtectHome=read-only` | User home directories read-only | ScriptGuard needs to read `~/.local/bin/` etc. |
| `PrivateDevices=yes` | Minimal `/dev` (no `/dev/sda`, `/dev/mem`, etc.) | Safe — ScriptGuard doesn't need device access |
| `NoNewPrivileges=yes` | Prevent privilege escalation via setuid/setgid | Safe — ScriptGuard doesn't need escalation |
| `SystemCallFilter=@system-service` | Allowlist mode; only syscalls typical for services | Covers file ops, networking, signals, basic syscalls |
| `PrivateUsers=yes` | Create isolated user namespace | Recommended for user-level services |
| `MemoryDenyWriteExecute=yes` | Forbid W+X memory mappings (prevent JIT/shellcode) | Rust programs typically don't need W+X |
| `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6` | Allow only Unix sockets and IPv4/IPv6 | Web UI needs networking; sd_notify needs Unix socket |

**Security Analysis Workflow**:
```bash
# Analyze current security score
systemd-analyze security scriptguard.service

# View all services sorted by security score
systemd-analyze security | sort -k 2 -n

# Create drop-in override (don't modify original unit file)
sudo systemctl edit scriptguard.service
# Content saved to /etc/systemd/system/scriptguard.service.d/override.conf

# Re-analyze after applying hardening
systemctl daemon-reload
systemd-analyze security scriptguard.service
```

> **Source**: [dev.to — Harden Linux Services with systemd-analyze security](https://dev.to/lyraalishaikh/harden-linux-services-with-systemd-analyze-security-from-score-to-enforceable-policy-3045); [oneuptime.com — systemd Service Hardening Configuration (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-configure-systemd-service-hardening-on-ubuntu/view); [oneuptime.com — systemd ProtectSystem and ProtectHome Directives (2026)](https://oneuptime.com/blog/post/2026-03-02-use-systemd-protectsystem-protecthome-directives-ubuntu/view)

### 2.7 User-Level vs System-Level Services

| Dimension | System-Level Service | User-Level Service (`--user`) |
|-----------|---------------------|-------------------------------|
| **Privileges** | Requires root / sudo | User self-managed |
| **Lifecycle** | Boot start → shutdown stop | Login start → logout stop (unless `loginctl enable-linger`) |
| **Unit Location** | `/etc/systemd/system/` | `~/.config/systemd/user/` |
| **Control Commands** | `sudo systemctl start/stop` | `systemctl --user start/stop` |
| **Environment** | System environment | User session (`XDG_RUNTIME_DIR=/run/user/<UID>`) |
| **Resource Limits** | Can set cgroup limits | Constrained by user slice |
| **Security Sandbox** | Full support | Some directives may be restricted (e.g., `PrivateUsers`) |
| **Best For** | System-wide daemons, multi-user shared | Per-user tools (developer CLI watchers) |

**Linger Mode**:

User-level services stop by default when the user logs out. For ScriptGuard which needs continuous operation, linger must be enabled:

```bash
# Enable linger (service continues after logout)
loginctl enable-linger $USER

# Verify
loginctl show-user $USER | grep Linger
# Linger=yes
```

> **Source**: [superuser.com — systemd user vs system services](https://superuser.com/questions/853717/what-is-the-difference-between-systemds-user-and-system-services); [oneuptime.com — systemd User Services Setup (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-set-up-systemd-user-services-on-ubuntu/view)

**ScriptGuard Recommendation**: Default to **user-level service** (`--user` mode), since ScriptGuard guards user-level tool scripts (e.g., `~/.local/bin/claude`) and doesn't need root privileges. Provide a `--system` flag for advanced use cases. Automatically execute `loginctl enable-linger` during installation to ensure the service continues running after logout.

### 2.8 Signal Handling & Graceful Reload

systemd communicates with services via signals. ScriptGuard must handle the following signals correctly:

| Signal | Trigger | Expected Behavior |
|--------|---------|-------------------|
| `SIGTERM` | `systemctl stop` | Graceful shutdown: send `STOPPING=1`, save state, close file watchers, exit |
| `SIGHUP` | `systemctl reload` / `ExecReload` | Reload config: send `RELOADING=1`, re-read config file, update watch list, send `READY=1` |
| `SIGINT` | Terminal interrupt (debug mode) | Same as SIGTERM |
| `SIGUSR1` | Custom | Usable for triggering manual backup or status report |

**Signal configuration in unit file**:
```ini
[Service]
ExecReload=/bin/kill -HUP $MAINPID
TimeoutStopSec=30s
KillMode=mixed
KillSignal=SIGTERM
FinalKillSignal=SIGKILL
```

- `TimeoutStopSec=30s`: Send SIGKILL after graceful shutdown timeout
- `KillMode=mixed`: SIGTERM to main process, SIGKILL to all processes in cgroup
- `ExecReload`: Defines behavior for `systemctl reload`

> **Source**: [systemd.kill(5) — freedesktop.org](https://www.freedesktop.org/software/systemd/man/systemd.kill.html)

### 2.9 Complete systemd Unit File Example for ScriptGuard

```ini
# ~/.config/systemd/user/scriptguard.service (user-level)
# or /etc/systemd/system/scriptguard.service (system-level)
[Unit]
Description=ScriptGuard - File Watch & Auto-Restore Daemon
Documentation=https://github.com/user/scriptguard
After=network.target
ConditionPathExists=%h/.config/scriptguard/config.toml

[Service]
Type=notify
ExecStart=/usr/local/bin/scriptguard daemon
ExecReload=/bin/kill -HUP $MAINPID

# Watchdog: must send heartbeat within 30s
WatchdogSec=30s

# Restart policy
Restart=on-failure
RestartSec=5s
StartLimitIntervalSec=300
StartLimitBurst=5

# Graceful shutdown
TimeoutStopSec=30s
KillMode=mixed

# Resource limits
LimitNOFILE=65536
MemoryMax=256M
MemoryHigh=200M
CPUQuota=25%
TasksMax=64

# === Security Sandbox ===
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

# Environment
Environment=SCRIPTGUARD_LOG=info
Environment=RUST_BACKTRACE=1

# Logging
StandardOutput=journal
StandardError=journal
SyslogIdentifier=scriptguard

[Install]
WantedBy=default.target
```

**Optional companion socket unit** (for on-demand Web UI startup):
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

## 3. macOS launchd Integration

### 3.1 LaunchAgents vs LaunchDaemons

| Dimension | LaunchDaemons | LaunchAgents |
|-----------|--------------|-------------|
| **When** | System boot (before login) | After user login |
| **Runs As** | root or specified user | Current logged-in user |
| **GUI Access** | No | Yes |
| **Install Path** | `/Library/LaunchDaemons/` | `~/Library/LaunchAgents/` (per-user) or `/Library/LaunchAgents/` (global) |
| **Management** | `sudo launchctl bootstrap system /path` | `launchctl bootstrap gui/$UID /path` |
| **File Permissions** | Must be root:wheel owned, 644 | Owned by current user |
| **Network** | May start before network is ready | Network usually available |
| **Best For** | System-level services (web servers, security software) | Per-user tools (sync clients, menu bar utilities) |

**Modern launchctl Commands** (macOS 10.10+):

| Legacy Command | Modern Command | Description |
|---------------|----------------|-------------|
| `launchctl load <plist>` | `launchctl bootstrap gui/$UID <plist>` | Load service |
| `launchctl unload <plist>` | `launchctl bootout gui/$UID/<label>` | Unload service |
| `launchctl start <label>` | `launchctl kickstart gui/$UID/<label>` | Manual start |
| `launchctl list` | `launchctl print gui/$UID` | List services |

> **Source**: [Apple Developer — Creating Launch Daemons and Agents](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html); [opschronicle.com — macOS LaunchAgents vs LaunchDaemons](https://opschronicle.com/macos-launchagents-vs-launchdaemons/); [keith.github.io — launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)

**ScriptGuard Recommendation**: Install as a **LaunchAgent** (`~/Library/LaunchAgents/`), since it guards user-level tool scripts and doesn't require root privileges.

### 3.2 KeepAlive Configuration Options

`KeepAlive` can be a simple boolean or a dictionary of conditions:

**Simple mode** — unconditional keep-alive:
```xml
<key>KeepAlive</key>
<true/>
```

**Conditional dictionary mode** — keep alive based on specific criteria:

| Key | Type | Meaning | ScriptGuard Fit |
|-----|------|---------|-----------------|
| `SuccessfulExit` | Boolean | `false` = restart only on abnormal exit (non-zero) | **Recommended** — allows clean `scriptguard stop` |
| `PathState` | Dict{path: bool} | Keep alive when specified path exists/doesn't exist | Useful for config-file presence check |
| `NetworkState` | Boolean | Keep alive when network is available | Not applicable (ScriptGuard doesn't need network for core function) |
| `Crashed` | Boolean | Restart only on crash | Alternative, less flexible than `SuccessfulExit` |
| `OtherJobEnabled` | Dict{label: bool} | Depends on another job's state | Not applicable |

> **Source**: [launchd.info — launchd Tutorial](https://launchd.info/); [Apple Developer — launchd plist Reference](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html)

**Recommended configuration**:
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
Meaning: (1) Restart whenever the process exits with a non-zero exit code; (2) Only stay alive while the config file exists. A clean `scriptguard stop` using `exit(0)` will not trigger a restart.

### 3.3 WatchPaths — Native File Watch Trigger

launchd's `WatchPaths` automatically launches a job when specified paths change — a natural synergy with ScriptGuard's file-watching mission:

```xml
<key>WatchPaths</key>
<array>
    <string>/usr/local/bin/claude</string>
    <string>/Users/dev/.local/bin/</string>
</array>
```

| Feature | Details |
|---------|---------|
| **Trigger Mechanism** | Job starts when path is created, modified, or deleted |
| **Granularity** | Directory-level (any change inside triggers) or file-level |
| **Limitation** | Path must exist at job load time; otherwise monitoring silently fails |
| **Coalescing** | Rapid successive changes may be coalesced into a single trigger |
| **Implementation** | Uses kqueue (`NOTE_WRITE`) under the hood |
| **ScriptGuard Synergy** | Can serve as wake-up trigger: idle normally, start on file change, fix, then exit |

> **Source**: [superuser.com — launchd WatchPaths Mechanism](https://superuser.com/questions/318700/launchd-watchpaths-directive-stopped-triggering-job); [launchd.info](https://launchd.info/); [keith.github.io — launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)

**ScriptGuard Architecture Consideration**: Two possible operating modes:
1. **Persistent daemon mode**: `KeepAlive=true`, ScriptGuard internally uses kqueue for continuous monitoring
2. **On-demand trigger mode**: `WatchPaths` triggers launch, ScriptGuard starts → checks → fixes → exits. Lightweight but slower response

Recommend **mode 1 (persistent daemon)** since ScriptGuard needs to maintain backup state and serve the Web UI. `WatchPaths` can serve as a supplementary wake-up mechanism.

### 3.4 ProcessType & Resource Management

launchd provides a `ProcessType` key to declare a process's resource priority, allowing the system to apply appropriate QoS (Quality of Service) policies:

| ProcessType Value | Use Case | CPU Priority | I/O Priority | ScriptGuard Fit |
|-------------------|----------|-------------|-------------|-----------------|
| `Standard` | User-facing interactive processes | Normal | Normal | When Web UI interaction is active |
| `Background` | Background work not directly requested by user | Low | Low | **Recommended** — file watching is background work |
| `Adaptive` | Dynamically adjusts based on load (macOS 12+) | Dynamic | Dynamic | Viable alternative |
| (unspecified) | Default | Lightly throttled | Lightly throttled | Acceptable |

**Supplementary Resource Management Keys**:

| Key | Description | Recommended Value |
|-----|-------------|-------------------|
| `LowPriorityBackgroundIO` | Lower file I/O priority | `true` — ScriptGuard's file reads/writes don't need high priority |
| `Nice` | Process priority adjustment (−20 to 20) | `5` — slightly lower than normal priority |
| `ExitTimeOut` | Graceful shutdown timeout in seconds (SIGTERM→SIGKILL) | `30` |
| `ThrottleInterval` | Minimum restart interval (seconds) | `5` — prevents crash loops |
| `StartInterval` | Periodic start interval (seconds) | Not applicable (ScriptGuard is a persistent daemon) |

> **Source**: [Apple Developer — LAUNCH_JOBKEY_LOWPRIORITYBACKGROUNDIO](https://developer.apple.com/documentation/xpc/launch_jobkey_lowprioritybackgroundio); [apple.stackexchange.com — launchd low-priority background processes](https://apple.stackexchange.com/questions/149086/what-is-the-best-practice-for-creating-a-daemon-with-launchd-that-runs-at-lower)

### 3.5 Logging Configuration

```xml
<key>StandardOutPath</key>
<string>/Users/dev/.local/share/scriptguard/stdout.log</string>
<key>StandardErrorPath</key>
<string>/Users/dev/.local/share/scriptguard/stderr.log</string>
```

**Log Management Considerations**:
- launchd **does not provide** log rotation
- Option A: Configure rotation via `newsyslog` (`/etc/newsyslog.d/scriptguard.conf`)
- Option B (recommended): Use `tracing-appender` crate's `RollingFileAppender` inside ScriptGuard
- macOS Unified Logging (`os_log`) can supplement, viewable via the `log` command

**newsyslog Configuration Example**:
```
# /etc/newsyslog.d/scriptguard.conf
# logfilename                                     [owner:group] mode count size when flags
/Users/dev/.local/share/scriptguard/stdout.log     644  5     1024 *     J
/Users/dev/.local/share/scriptguard/stderr.log     644  5     1024 *     J
```

> **Source**: [mranv.pages.dev — Production-Grade macOS Launch Agents](https://mranv.pages.dev/posts/macos-production-grade-launch-agents)

### 3.6 SMAppService — Modern macOS Service Registration API

Starting with macOS 13 (Ventura), Apple introduced `SMAppService` as the modern way to manage LaunchDaemons/LaunchAgents:

| Feature | Traditional plist Installation | SMAppService |
|---------|-------------------------------|-------------|
| **Registration** | Manually copy plist to ~/Library/LaunchAgents/ | Via Swift/ObjC API calling `register()` |
| **Permissions** | User/root permissions | Requires App Bundle containing daemon |
| **User Control** | No GUI management | System Settings → Login Items |
| **Updates** | Manual plist replacement | Automatically follows app updates |
| **Best For** | CLI tools, third-party development | App Store apps, formally distributed macOS apps |

> **Source**: [Apple Developer — SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice)

**ScriptGuard Assessment**: SMAppService requires the daemon to be embedded in an App Bundle, making it **unsuitable** for ScriptGuard which is a standalone CLI tool. Traditional plist installation is the better fit for ScriptGuard's use case. However, if a macOS GUI version is released in the future, migrating to SMAppService should be considered.

### 3.7 Complete launchd plist Example for ScriptGuard

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <!-- Service identifier -->
    <key>Label</key>
    <string>com.scriptguard.agent</string>

    <!-- Executable path and arguments -->
    <key>ProgramArguments</key>
    <array>
        <string>/usr/local/bin/scriptguard</string>
        <string>daemon</string>
    </array>

    <!-- Working directory -->
    <key>WorkingDirectory</key>
    <string>/Users/dev</string>

    <!-- Environment variables -->
    <key>EnvironmentVariables</key>
    <dict>
        <key>SCRIPTGUARD_LOG</key>
        <string>info</string>
        <key>RUST_BACKTRACE</key>
        <string>1</string>
    </dict>

    <!-- Auto-start at login -->
    <key>RunAtLoad</key>
    <true/>

    <!-- Restart on crash + keep alive while config exists -->
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>

    <!-- Restart throttling -->
    <key>ThrottleInterval</key>
    <integer>5</integer>

    <!-- Graceful shutdown timeout -->
    <key>ExitTimeOut</key>
    <integer>30</integer>

    <!-- Background process priority -->
    <key>ProcessType</key>
    <string>Background</string>
    <key>LowPriorityBackgroundIO</key>
    <true/>
    <key>Nice</key>
    <integer>5</integer>

    <!-- Log output -->
    <key>StandardOutPath</key>
    <string>/Users/dev/.local/share/scriptguard/stdout.log</string>
    <key>StandardErrorPath</key>
    <string>/Users/dev/.local/share/scriptguard/stderr.log</string>

    <!-- Resource limits -->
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

## 4. Rust Daemonize Approaches

### 4.1 Approach Comparison Overview

| Approach | Crate | Mechanism | systemd Support | macOS Support | Complexity | Reliability | Rating |
|----------|-------|-----------|----------------|---------------|------------|-------------|--------|
| **Let systemd/launchd manage** | `sd-notify` | Run foreground; service manager handles lifecycle | Native `Type=notify` | launchd natively supports foreground processes | Low | **High** | ⭐⭐⭐⭐⭐ |
| `daemonize` / `daemonix` | `daemonix` | fork + setsid + PID file | Compatible with `Type=forking` | POSIX fork only | Medium | Medium | ⭐⭐⭐ |
| Manual fork via `nix` | `nix` | Manual fork/setsid/umask calls | Compatible but manual signal handling | Needs conditional compilation | High | Low | ⭐⭐ |
| Socket Activation | `listenfd` / `listen-fds` | systemd pre-allocates fd, on-demand start | Native support | Not applicable | Medium | High | ⭐⭐⭐⭐ (Web UI only) |

### 4.2 Approach 1: Modern — Let the Service Manager Own the Process (Recommended)

**Core idea**: The program runs in the foreground, relying on systemd/launchd to manage process lifecycle (start, restart, logging).

**sd-notify Crate Info**:
- Latest version: **0.5.0** (released 2026-03-09)
- MSRV: 1.82
- Total downloads: 9.9M+
- Dependencies: Pure Rust, optional `libc` and `sendfd` features
- 34 reverse dependencies

```rust
// Cargo.toml: sd-notify = "0.5"
use sd_notify::NotifyState;

fn main() -> anyhow::Result<()> {
    // 1. Initialization phase
    let config = load_config()?;
    let watcher = setup_file_watchers(&config)?;
    let web_server = start_web_ui(&config)?;

    // 2. Notify systemd that service is ready
    let _ = sd_notify::notify(true, &[
        NotifyState::Ready,
        NotifyState::Status("ScriptGuard initialized, watching files"),
    ]);

    // 3. Start watchdog heartbeat (read interval from env var)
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

    // 4. Register signal handlers
    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || {
        let _ = sd_notify::notify(false, &[NotifyState::Stopping]);
        r.store(false, Ordering::SeqCst);
    })?;

    // 5. Register SIGHUP handler (config reload)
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

    // 6. Main event loop (runs in foreground)
    run_event_loop(watcher, web_server, &running)?;

    // 7. Graceful shutdown
    let _ = sd_notify::notify(true, &[NotifyState::Stopping]);
    Ok(())
}
```

**Pros**:
- Simplest approach — no fork/setsid/PID file handling
- Deep systemd integration with watchdog/journal/status
- macOS launchd natively supports foreground processes
- Easy to debug (`scriptguard daemon` runs directly in terminal)
- `sd-notify` degrades gracefully on non-systemd environments (macOS, Docker) — notify calls silently no-op

**Cons**:
- Cannot self-background without a service manager (needs fallback for dev/debug scenarios)

> **Source**: [docs.rs/sd-notify — sd-notify crate docs](https://docs.rs/sd-notify/latest/sd_notify/); [crates.io/crates/sd-notify v0.5.0](https://crates.io/crates/sd-notify)

### 3.3 Approach 2: `daemonize` / `daemonix` — Traditional Fork

`daemonix` is a maintained fork of the `daemonize` crate that fixes an undefined behavior (UB) issue in the original:

| Dimension | `daemonize` | `daemonix` |
|-----------|------------|-----------|
| Version | 0.5.0 | 0.1.0 |
| Last Updated | 2023-02 | 2025-11 |
| Total Downloads | 9.9M | 135k |
| UB Fix | No | **Yes** |
| API | Identical | Fully compatible with `daemonize` 0.5.0 |
| Future Plans | Unmaintained | Will reduce unsafe code |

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

**Pros**:
- Can run as background process without external service manager
- Built-in PID file management
- Suitable for traditional init systems and Docker containers

**Cons**:
- Incompatible with systemd `Type=notify` (must use `Type=forking` instead)
- No watchdog support
- Manual log rotation required
- Unix-only (no Windows support)
- Only the calling thread survives fork — **multi-threaded programs must fork before spawning threads**

> **Source**: [crates.io/crates/daemonix](https://crates.io/crates/daemonix); [crates.io/crates/daemonize](https://crates.io/crates/daemonize); [github.com/nix-rust/nix — Issue #2663: daemon will kill all other threads](https://github.com/nix-rust/nix/issues/2663)

### 3.4 Approach 3: Manual Fork via `nix` Crate

```rust
use nix::unistd::{fork, setsid, ForkResult};
use nix::sys::stat::umask;
use nix::sys::stat::Mode;

fn daemonize_manual() -> nix::Result<()> {
    // First fork: detach from terminal
    match unsafe { fork()? } {
        ForkResult::Parent { .. } => std::process::exit(0),
        ForkResult::Child => {}
    }

    // Create new session
    setsid()?;
    umask(Mode::from_bits_truncate(0o027));

    // Second fork: prevent acquiring a controlling terminal
    match unsafe { fork()? } {
        ForkResult::Parent { .. } => std::process::exit(0),
        ForkResult::Child => {}
    }

    // Redirect standard fds to /dev/null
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

**Pros**:
- Full control over the daemonization process
- No extra dependency (`nix` is commonly already used in Rust projects)

**Cons**:
- Must manually handle every POSIX detail (PID files, signals, error handling)
- Extensive `unsafe` code
- **Multi-threaded + fork is a known unsafe combination** — only the calling thread survives; mutexes may deadlock
- Error-prone (file descriptor leaks, signal mask inheritance, etc.)
- Extensive platform-specific code

> **Source**: [docs.rs/nix — nix crate docs](https://docs.rs/nix/latest/nix/); [github.com/nix-rust/nix — Issue #2663](https://github.com/nix-rust/nix/issues/2663)

### 3.5 Approach 4: Socket Activation (Web UI Only)

```rust
// Cargo.toml: listenfd = "1.0"  or  listen-fds = "0.1"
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
            // Non-socket-activation mode — bind port ourselves
            tokio::net::TcpListener::bind("127.0.0.1:9876").await?
        }
    };

    tracing::info!("Web UI listening on {}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}
```

Suitable for on-demand Web UI startup, but not for the file-watching core (which must run continuously).

**Development mode**: Use the `systemfd` tool to simulate socket activation locally:
```bash
cargo install systemfd
systemfd --no-pid -s http::9876 -- cargo watch -x run
```

> **Source**: [crates.io/crates/listenfd v1.0.2](https://crates.io/crates/listenfd); [crates.io/crates/listen-fds v0.1.0](https://crates.io/crates/listen-fds)

### 3.6 Rust Daemonization Decision Matrix

| Criterion (Weight) | Modern (sd-notify) | daemonix crate | nix manual fork | Socket Activation |
|--------------------|---------------------|----------------|-----------------|-------------------|
| **Implementation Complexity** (20%) | 5/5 — Minimal | 3/5 — Moderate | 1/5 — Complex and unsafe | 3/5 — Moderate |
| **Reliability** (25%) | 5/5 — Service manager guaranteed | 3/5 — Self-managed | 2/5 — Multi-thread+fork risk | 5/5 — systemd guaranteed |
| **Cross-Platform** (20%) | 4/5 — Degrades gracefully on non-systemd | 3/5 — POSIX only | 2/5 — POSIX only | 2/5 — systemd only |
| **Observability** (15%) | 5/5 — journal + status + watchdog | 2/5 — Manual logging | 2/5 — Manual logging | 4/5 — journal integration |
| **Debug Friendliness** (10%) | 5/5 — Runs foreground | 2/5 — Must disable daemonization | 2/5 — Same | 4/5 — Can fallback to bind |
| **Maintenance Cost** (10%) | 5/5 — Minimal | 3/5 — Moderate | 1/5 — High (unsafe audit) | 3/5 — Moderate |
| **Weighted Total** | **4.7/5** | **2.8/5** | **1.8/5** | **3.5/5** |

**Conclusion**: Adopt the **modern approach** (foreground execution + `sd-notify` v0.5), while retaining a `--background` flag using the `daemonix` crate as a fallback for dev/debug scenarios and environments without a service manager.

### 3.7 Rust Signal Handling

ScriptGuard needs correct Unix signal handling for graceful shutdown and configuration reload:

**Recommended crate**: `signal-hook` (async-safe) or `ctrlc` (SIGINT/SIGTERM only)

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

> **Source**: [docs.rs/signal-hook — signal-hook crate](https://docs.rs/signal-hook/latest/signal_hook/); [docs.rs/ctrlc — ctrlc crate](https://docs.rs/ctrlc/latest/ctrlc/)

---

## 4. Auto-Registration CLI Pattern

### 4.1 Rust Service Management Crate Comparison

| Crate | Version | Last Updated | Downloads | systemd | launchd | Windows | OpenRC/rc.d | API Style | Rating |
|-------|---------|-------------|-----------|---------|---------|---------|------------|-----------|--------|
| `service-manager` | 0.11.0 | 2026-02-18 | 390k+ | ✅ | ✅ | ✅ (sc.exe, WinSW) | ✅ (OpenRC, rc.d) | Trait-based, `native()` auto-detect | ⭐⭐⭐⭐⭐ |
| `svc-mgr` | 0.1.1 | 2026-02-25 | Newer | ✅ | ✅ | ✅ (sc.exe, WinSW) | ✅ (OpenRC, rc.d) | Builder pattern, command preview | ⭐⭐⭐⭐ |
| `uni_service_manager` | 0.1.11 | 2026-01-09 | Newer | ✅ | ✅ | ✅ | — | Platform-aware capability detection | ⭐⭐⭐ |

> **Source**: [docs.rs/service-manager](https://docs.rs/service-manager/latest/service_manager/); [crates.io/crates/svc-mgr](https://crates.io/crates/svc-mgr); [crates.io/crates/uni_service_manager](https://crates.io/crates/uni_service_manager)

**Recommendation**: `service-manager` — most mature, highest download count, clean API design, broadest platform support. `svc-mgr` as a backup option (more modern builder API and built-in restart policy support).

### 4.2 CLI UX Design

```
scriptguard install-service [OPTIONS]
    --user              Install as user-level service (default)
    --system            Install as system-level service (requires sudo)
    --autostart         Auto-start at boot/login (default: true)
    --no-autostart      Do not auto-start
    --force             Force reinstall (overwrites existing installation)

scriptguard uninstall-service [OPTIONS]
    --user              Uninstall user-level service (default)
    --system            Uninstall system-level service

scriptguard service-status
    Show current service installation status, running state, PID, uptime, etc.

scriptguard service-logs [OPTIONS]
    --follow, -f        Continuously stream logs
    --lines, -n <N>     Show last N lines (default: 50)
    --since <TIME>      Show logs since specified time
```

**UX Design Principles**:
1. Default to user-level install — no sudo required, lower barrier to entry
2. Auto-detect existing installation — if installed, prompt to use `--force` for reinstall
3. Start service immediately after install — unless `--no-autostart` is specified
4. Idempotent install/uninstall operations — repeated install doesn't error
5. Clear status feedback — show service status and useful commands after installation

**Output Example**:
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
    systemctl --user status scriptguard    # Check status
    systemctl --user restart scriptguard   # Restart
    journalctl --user -u scriptguard -f    # View logs
    scriptguard uninstall-service          # Uninstall
```

### 4.3 Auto-Registration Implementation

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

### 4.4 Platform & Service Manager Auto-Detection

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

> **Source**: The `service-manager` crate internally uses similar detection logic. See [docs.rs/service-manager](https://docs.rs/service-manager/latest/service_manager/)

### 4.5 Upgrade Handling

When the binary is updated, the service may reference an old path or need a refreshed unit file:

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

**Upgrade Flow**:
1. Detect whether the service is already installed
2. Compare current binary path with the path in the service configuration
3. Same path: restart service only
4. Different path: stop → uninstall → reinstall → start
5. Print upgrade result

Recommend that `scriptguard install-service` auto-detects whether the service is installed and prompts for `--force` confirmation if so.

### 4.6 Custom Unit File Generation

While `service-manager` can auto-generate unit files, ScriptGuard-specific configuration (watchdog, security sandbox, resource limits) benefits from custom templates. See the `generate_systemd_unit()` and `generate_launchd_plist()` functions in the ServiceInstaller struct (Section 4.3) for the full implementation. Key points:

- systemd units include `Type=notify`, `WatchdogSec=30s`, comprehensive security sandbox directives, and resource limits
- launchd plists include `ProcessType=Background`, `LowPriorityBackgroundIO`, `ExitTimeOut`, and `KeepAlive` with `SuccessfulExit` condition
- Both templates use the actual binary path from `std::env::current_exe()` to avoid hardcoded paths

### 4.7 Service Integration Testing Strategy

| Test Level | What to Test | Tools/Methods |
|-----------|-------------|---------------|
| **Unit Tests** | Unit/plist template generation correctness | `assert_eq!` against expected output |
| **Unit Tests** | Platform detection logic | `cfg` conditional compilation + mocks |
| **Integration Tests** | sd_notify message delivery | Create `NOTIFY_SOCKET`, verify message contents |
| **Integration Tests** | Signal handling | `nix::sys::signal::kill` to send signals, verify behavior |
| **System Tests** | Full install/uninstall/start/stop flow | CI using systemd containers (`systemd/systemd:latest`) |
| **System Tests** | Watchdog heartbeat | Set short `WatchdogSec`, verify service isn't killed |
| **System Tests** | Crash restart | `kill -9` then verify automatic restart |
| **Security Tests** | systemd-analyze security | Verify security score ≤ 3.0 |

**Test Example — sd_notify Message Verification**:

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

> **Source**: [systemd.exec(5) — NOTIFY_SOCKET environment variable](https://www.freedesktop.org/software/systemd/man/systemd.exec.html)

---

## 5. Consolidated Recommendations

### 5.1 ScriptGuard Service Integration Architecture

```
┌───────────────────────────────────────────────────────────────┐
│  scriptguard install-service                                   │
│  ┌──────────────────────┐     ┌──────────────────────────────┐│
│  │ Platform Detection    │     │ Generate unit/plist file      ││
│  │ ServicePlatform::     │────▶│ generate_systemd_unit()      ││
│  │   detect()            │     │ generate_launchd_plist()     ││
│  └──────────────────────┘     └──────────────┬───────────────┘│
│                                              │               │
│  ┌──────────────────────┐     ┌──────────────▼───────────────┐│
│  │ Register Service      │◀────│ Install & Start              ││
│  │ service-manager API  │     │ manager.install()            ││
│  │                      │     │ manager.start()              ││
│  │                      │     │ enable_linger() [Linux]      ││
│  └──────────────────────┘     └──────────────────────────────┘│
└───────────────────────────────────────────────────────────────┘

┌───────────────────────────────────────────────────────────────┐
│  scriptguard daemon (foreground execution mode)                │
│                                                               │
│  ┌────────────┐  ┌──────────────┐  ┌───────────────────────┐ │
│  │ 1. Load    │─▶│ 2. Set up    │─▶│ 3. sd_notify(READY=1)│ │
│  │    config  │  │    file      │  │    STATUS=Watching N  │ │
│  │            │  │    watchers  │  │                       │ │
│  └────────────┘  └──────────────┘  └───────────┬───────────┘ │
│                                                │             │
│  ┌─────────────────────────┐  ┌────────────────▼────────────┐│
│  │ 4. Watchdog heartbeat   │  │ 5. Main event loop          ││
│  │    Every 20s: WATCHDOG=1│  │    File change → verify →   ││
│  │    STATUS=Watching N    │  │    restore                  ││
│  └─────────────────────────┘  └─────────────────────────────┘│
│                                                               │
│  ┌─────────────────────────┐  ┌─────────────────────────────┐│
│  │ 6. Signal handler thread│  │ 7. Web UI (optional)        ││
│  │    SIGTERM → shutdown   │  │    Socket Activation or     ││
│  │    SIGHUP  → reload     │  │    embedded HTTP server     ││
│  └─────────────────────────┘  └─────────────────────────────┘│
└───────────────────────────────────────────────────────────────┘
```

### 5.2 Final Technology Selection

| Decision Point | Selection | Rationale |
|---------------|-----------|-----------|
| **Process Management** | Foreground + service manager | Simplest, most reliable; deep systemd/launchd integration |
| **systemd Notification** | `sd-notify` crate (v0.5.0) | Lightweight, pure Rust, 9.9M downloads, watchdog support, actively maintained in 2026 |
| **Service Type** | `Type=notify` + `WatchdogSec=30s` | Precise readiness signaling + liveness monitoring |
| **Service Registration** | `service-manager` crate (v0.11.0) | Most mature, cross-platform unified API, supports systemd/launchd/OpenRC/Windows |
| **Default Install Level** | User-level (systemd `--user` / LaunchAgent) | ScriptGuard guards user tools; no root needed |
| **Custom unit/plist** | Built-in template generation | Supports watchdog, security sandbox, resource limits, advanced config |
| **Security Hardening** | Full systemd sandbox | `ProtectSystem=strict` + `SystemCallFilter` + `PrivateDevices` etc. |
| **Signal Handling** | `signal-hook` crate | Async-safe, supports SIGHUP config reload |
| **Fallback** | `daemonix` crate via `--background` flag | For environments without service manager (e.g., Docker); preferred over `daemonize` (UB fix) |
| **Socket Activation** | `listenfd` crate (v1.0.2) | Web UI on-demand startup only (optional feature) |

### 5.3 systemd vs launchd Feature Comparison

| Feature | systemd (Linux) | launchd (macOS) |
|---------|----------------|----------------|
| **Readiness Signal** | `Type=notify` + `sd_notify(READY=1)` | Not supported (process start = ready) |
| **Watchdog** | `WatchdogSec` + `WATCHDOG=1` heartbeat | Not supported (relies on `KeepAlive` restart) |
| **Config Reload** | `ExecReload` + SIGHUP | Manual signal required |
| **Crash Restart** | `Restart=on-failure` | `KeepAlive.SuccessfulExit=false` |
| **On-demand Start** | Socket Activation | `WatchPaths` / `LaunchEvents` |
| **Logging** | systemd journal (centralized) | `StandardOutPath` (manual rotation needed) |
| **Security Sandbox** | Rich sandboxing directives (40+) | App Sandbox (requires entitlement, not for CLI tools) |
| **Resource Limits** | cgroup v2 (MemoryMax, CPUQuota) | `SoftResourceLimits`/`HardResourceLimits` |
| **User-level Services** | `systemctl --user` + `enable-linger` | `~/Library/LaunchAgents/` (auto-runs after login) |
| **Service Management** | `systemctl` commands | `launchctl` commands |

### 5.4 Implementation Priority

| Priority | Feature | Depends On |
|----------|---------|------------|
| **P0** | Basic foreground daemon + `sd-notify` readiness signaling | — |
| **P0** | `install-service` / `uninstall-service` CLI commands | — |
| **P0** | Custom systemd unit / launchd plist templates | P0 CLI |
| **P1** | systemd watchdog heartbeat integration | P0 daemon |
| **P1** | SIGHUP config reload | P0 daemon |
| **P1** | Security sandbox hardening (systemd directives) | P0 unit templates |
| **P1** | `service-status` / `service-logs` CLI commands | P0 CLI |
| **P2** | Socket activation (Web UI component only) | Web UI implementation |
| **P2** | `--background` fallback (`daemonix` crate) | — |
| **P2** | systemd-analyze security integration tests | P1 security sandbox |

---

## References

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
11. [launchd.info — launchd Tutorial](https://launchd.info/)
12. [opschronicle.com — macOS LaunchAgents vs LaunchDaemons](https://opschronicle.com/macos-launchagents-vs-launchdaemons/)
13. [mranv.pages.dev — Production-Grade macOS Launch Agents](https://mranv.pages.dev/posts/macos-production-grade-launch-agents)
14. [crates.io/crates/sd-notify v0.5.0](https://crates.io/crates/sd-notify) — sd-notify crate (9.9M total downloads)
15. [crates.io/crates/daemonize v0.5.0](https://crates.io/crates/daemonize) — daemonize crate (9.9M total downloads)
16. [crates.io/crates/daemonix v0.1.0](https://crates.io/crates/daemonix) — daemonix crate (maintained daemonize fork, UB fix)
17. [crates.io/crates/listenfd v1.0.2](https://crates.io/crates/listenfd) — listenfd crate (4.5M total downloads)
18. [crates.io/crates/listen-fds v0.1.0](https://crates.io/crates/listen-fds) — listen-fds crate (modern fd passing)
19. [docs.rs/service-manager v0.11.0](https://docs.rs/service-manager/latest/service_manager/) — service-manager crate
20. [crates.io/crates/svc-mgr v0.1.1](https://crates.io/crates/svc-mgr) — svc-mgr crate
21. [crates.io/crates/uni_service_manager v0.1.11](https://crates.io/crates/uni_service_manager) — uni_service_manager crate
22. [docs.rs/nix — nix crate](https://docs.rs/nix/latest/nix/)
23. [docs.rs/signal-hook — signal-hook crate](https://docs.rs/signal-hook/latest/signal_hook/)
24. [github.com/nix-rust/nix — Issue #2663: daemon will kill all other threads](https://github.com/nix-rust/nix/issues/2663)
25. [Baeldung — How to Use systemd-notify](https://www.baeldung.com/linux/systemd-notify)
26. [dev.to — Harden Linux Services with systemd-analyze security](https://dev.to/lyraalishaikh/harden-linux-services-with-systemd-analyze-security-from-score-to-enforceable-policy-3045)
27. [oneuptime.com — systemd Service Hardening Configuration (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-configure-systemd-service-hardening-on-ubuntu/view)
28. [oneuptime.com — systemd Type=notify Ready Signaling Guide (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-use-systemd-type-notify-for-ready-signaling-on-ubuntu/view)
29. [oneuptime.com — systemd Watchdog Health Check Configuration (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-configure-systemd-watchdog-for-service-health-checks-on-ubuntu/view)
30. [oneuptime.com — systemd Socket Activation Service Creation (2026)](https://oneuptime.com/blog/post/2026-03-02-how-to-create-a-systemd-socket-activated-service-on-ubuntu/view)
31. [superuser.com — systemd user vs system services](https://superuser.com/questions/853717/what-is-the-difference-between-systemds-user-and-system-services)
32. [Apple Developer — LAUNCH_JOBKEY_LOWPRIORITYBACKGROUNDIO](https://developer.apple.com/documentation/xpc/launch_jobkey_lowprioritybackgroundio)
33. [apple.stackexchange.com — launchd low-priority background process best practices](https://apple.stackexchange.com/questions/149086/what-is-the-best-practice-for-creating-a-daemon-with-launchd-that-runs-at-lower)
34. [tuttlem.github.io — Building a Daemon using Rust (2024)](https://tuttlem.github.io/2024/11/16/building-a-daemon-using-rust.html)
