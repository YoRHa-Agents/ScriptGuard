# ScriptGuard 用户指南

> 作战手册 // 中文版

ScriptGuard 是一个面向特定失效场景的文件守护守护进程：当上游工具自更新并覆盖你放置包装脚本、环境注入逻辑或本地策略逻辑的原始路径时，ScriptGuard 会把你想保留的状态重新部署回来。

本指南说明如何安装、配置、运行、开启 Web 界面，以及在上游二进制频繁变更的情况下持续保住守护规则。

## [SECTION 01] 概览

ScriptGuard 的工作方式，是先定义目标文件的期望状态，然后在实时文件偏离该状态时进行恢复。

核心流程如下：

1. 为要保护的文件定义一条规则。
2. 选择注入方式。
3. 启动守护进程，或执行一次性检查。
4. 当上游覆盖文件时，由 ScriptGuard 自动检测并恢复。

最关键的方式是 `redirect`：

1. 原始可执行文件被移动到 `original_store`。
2. 包装脚本重新写回原路径。
3. 包装脚本中的 `{{original}}` 在运行时替换为真实原始文件路径。

这样一来，编辑器和插件仍然调用它们熟悉的原始路径，而你的包装逻辑可以跨越后续更新持续存在。

## [SECTION 02] 安装

### 快速安装

```bash
curl -fsSL https://raw.githubusercontent.com/YoRHa-Agents/ScriptGuard/main/install.sh | bash
```

### 从源码构建

```bash
git clone https://github.com/YoRHa-Agents/ScriptGuard.git
cd ScriptGuard
cargo install --path .
```

### Homebrew

```bash
brew install YoRHa-Agents/tap/scriptguard
```

### 默认配置路径

默认情况下，ScriptGuard 会查找：

```text
~/.config/scriptguard/config.toml
```

也可以在命令行显式指定：

```bash
scriptguard -c /path/to/config.toml run
```

## [SECTION 03] 配置

ScriptGuard 读取 TOML 并解析为 `AppConfig`。主要配置段包括：

- `version`
- `[global]`
- `[web]`
- `[[guard]]`
- `[secrets]`
- `[sync]`
- `[deploy]`

示例配置：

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

### 校验规则

当前加载器会校验：

- 每条 guard 都必须有非空 `name`
- 每条 guard 都必须有非空 `path`
- `redirect` 必须提供 `wrapper`
- `prepend`、`append`、`replace` 必须提供 `content`
- 未知 `method` 会被拒绝

## [SECTION 04] Guard 规则

每个 `[[guard]]` 都代表一个受保护目标。

### Redirect

最适合编译型二进制、独立 CLI，以及必须保留原始调用路径的文件。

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

要点：

- `{{original}}` 会被替换成真实原始文件路径
- `wrapper` 是必填项
- 这是面对自更新二进制最稳妥的模式

### Prepend

适合需要在原始脚本内容之前加入头部逻辑的文件。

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

适合在配置文件末尾追加受控内容。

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

适合整个文件都由 ScriptGuard 完整接管的场景。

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

### 可选的恢复后命令

`post_restore_cmd` 可用于修正权限或触发额外动作：

```toml
post_restore_cmd = "chmod +x ~/.local/bin/claude"
```

## [SECTION 05] CLI 参考

当前命令面如下：

```text
scriptguard [OPTIONS] <COMMAND>
```

全局参数：

- `-c, --config <PATH>`：指定自定义配置路径

命令：

| 命令 | 作用 |
|------|------|
| `run` | 前台运行守护进程 |
| `check` | 对所有规则执行一次性检查 |
| `status` | 输出配置、guard、web、service 状态 |
| `install-service` | 安装用户级服务 |
| `uninstall-service` | 删除已安装服务文件 |
| `export <OUTPUT>` | 导出配置到文件 |
| `import <INPUT>` | 从文件导入配置 |
| `prune --keep <N>` | 清理旧的 CAS 版本 |

示例：

```bash
scriptguard run
scriptguard -c ~/.config/scriptguard/config.toml check
scriptguard status
scriptguard export ~/scriptguard-backup.toml
scriptguard import ~/scriptguard-backup.toml
scriptguard prune --keep 10
```

## [SECTION 06] Web UI

### 启用 Web 服务

```toml
[web]
enabled = true
bind = "127.0.0.1"
port = 9876
tls = false
```

当前 Rust Web 模块暴露的接口为：

| 方法 | 路径 | 作用 |
|------|------|------|
| `GET` | `/api/status` | 返回运行时长、监听文件数量、启用规则数量、版本 |
| `GET` | `/api/files` | 返回 guard 文件列表 |
| `GET` | `/api/files/{name}` | 返回单个受保护文件详情 |
| `GET` | `/api/rules` | 返回规则列表 |
| `POST` | `/api/rules` | 创建规则 |
| `DELETE` | `/api/rules/{name}` | 删除规则 |
| `GET` | `/api/config` | 返回已去除 secrets 的当前配置 |
| `POST` | `/api/config/reload` | 触发配置重载动作 |
| `POST` | `/api/check` | 触发一次性检查 |

### Demo 界面

仓库中还包含 `demo/` 下的静态 NieR 风格管理界面，页面包括：

- Dashboard
- Files
- Rules
- History
- Deploy
- Settings

这个 demo 用来展示更完整的产品操作体验，包括事件流和操作员视角下的管理流程；而当前 Rust Web 模块对应的是上面列出的 REST 接口。

## [SECTION 07] Secrets

### 支持的引用格式

- `env://VAR_NAME`
- `keyring://service/entry`
- `$(keyring://service/entry)`

### Backend 字段

在 `[secrets]` 中，当前配置面包括：

- `backend`
- `age_identity`
- `age_recipients`

当前运行时解析器支持：

- `env`
- `keyring`

重要行为：

1. `keyring://scriptguard/api_key` 可回退到 `SCRIPTGUARD_SECRET_API_KEY`
2. `env://OPENAI_API_KEY` 会直接从环境变量读取
3. 普通字符串保持原样透传

示例：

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

## [SECTION 08] 版本历史与回滚

ScriptGuard 以 BLAKE3 哈希为键，把版本存进内容寻址存储。这样可以得到：

- 去重后的快照
- 按文件组织的版本历史
- 面向回滚的恢复流程
- 基于策略的清理

保留策略位于 `[global.retention]`：

```toml
[global.retention]
mode = "periodic"
prune_interval_secs = 86400
keep_versions = 50
keep_days = 90
max_disk_mb = 500
protect_manual_backups = true
```

手动清理：

```bash
scriptguard prune --keep 10
```

操作建议：

- 对频繁更新的工具，适当提高 `keep_versions`
- 如果你依赖人工挑选的回滚点，请保持 `protect_manual_backups = true`
- 如果磁盘压力比时间维度更重要，可考虑 `threshold` 模式

## [SECTION 09] Deploy 与 Sync

### 导出与导入

当前 CLI 命令：

```bash
scriptguard export ~/scriptguard-export.toml
scriptguard import ~/scriptguard-export.toml
```

当前实现会把配置内容复制到目标文件，再从该文件导回。与此同时，配置结构和 demo 也为更完整的远程部署与同步流程预留了接口面。

### Deploy 配置面

`[deploy]` 与 `[deploy.ssh]` 用于描述如何准备并推送配置包。

相关字段包括：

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

### Sync 配置面

可选的 `[sync]` 支持：

- `method = "git"`
- `method = "s3"`

Git 字段：

- `remote`
- `branch`
- `auto_push_interval`

S3 字段：

- `endpoint`
- `bucket`
- `prefix`
- `access_key_ref`
- `secret_key_ref`

## [SECTION 10] Service 管理

ScriptGuard 会安装一个用户级服务定义。

### Linux

生成的服务路径为：

```text
~/.config/systemd/user/scriptguard.service
```

安装：

```bash
scriptguard install-service
systemctl --user start scriptguard
```

卸载：

```bash
scriptguard uninstall-service
```

生成的 unit 包含：

- `Type=notify`
- `Restart=on-failure`
- `WatchdogSec=30s`
- `ProtectSystem=strict` 等安全加固选项

### macOS

生成的 LaunchAgent 路径为：

```text
~/Library/LaunchAgents/com.scriptguard.plist
```

包含行为：

- `RunAtLoad`
- `KeepAlive`
- 标准输出与错误日志路径

## [SECTION 11] 故障排查

### 守护进程启动了，但没有发生恢复

先检查规则定义：

```bash
scriptguard check
scriptguard status
```

常见原因：

- `path` 填错
- `method` 填错
- `redirect` 缺少 `wrapper`
- 文本注入模式缺少 `content`

### Web 服务无法访问

确认：

- `[web].enabled = true`
- `bind` 和 `port` 正确
- 端口未被其他进程占用

### Secret 无法解析

确认引用格式是否正确：

- `env://OPENAI_API_KEY`
- `keyring://scriptguard/api_key`
- `$(keyring://scriptguard/api_key)`

对于 keyring 风格引用，检查回退环境变量：

```bash
echo "$SCRIPTGUARD_SECRET_API_KEY"
```

### 服务无法持续运行

检查服务状态：

```bash
scriptguard status
systemctl --user status scriptguard
```

在 macOS 上：

```bash
launchctl list | rg scriptguard
```

### 需要更多日志

使用 debug 日志运行：

```bash
RUST_LOG=debug scriptguard run
```

### 配置迁移

旧版本配置会在迁移流程中向 schema `3` 靠拢。如果你正在升级历史配置文件，建议首次运行后检查迁移后的结果是否符合预期。

## [交叉索引]

- 架构说明：`docs/design/zh/architecture.md`
- 研究报告：`docs/research/zh/`
- Demo 界面：`demo/`
- 项目总览：`README.md`
