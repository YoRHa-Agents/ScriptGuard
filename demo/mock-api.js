// ScriptGuard demo data and shared presentation helpers.

const MockData = {
  project: {
    version: "0.1.0",
    tagline: {
      en: "Keep the wrapper. Replace the binary.",
      zh: "保住包装脚本，让上游二进制随时替换。",
    },
    pages_url: "https://yorha-agents.github.io/ScriptGuard/",
    repo_url: "https://github.com/YoRHa-Agents/ScriptGuard",
    guide_en_url:
      "https://github.com/YoRHa-Agents/ScriptGuard/blob/main/docs/user-guide/en/index.md",
    guide_zh_url:
      "https://github.com/YoRHa-Agents/ScriptGuard/blob/main/docs/user-guide/zh/index.md",
    architecture_en_url:
      "https://github.com/YoRHa-Agents/ScriptGuard/blob/main/docs/design/en/architecture.md",
    architecture_zh_url:
      "https://github.com/YoRHa-Agents/ScriptGuard/blob/main/docs/design/zh/architecture.md",
  },
  status: {
    uptime_secs: 172834,
    watched_files: 3,
    active_guards: 2,
    version: "0.1.0",
    last_event: {
      id: 47,
      timestamp: new Date(Date.now() - 120_000).toISOString(),
      kind: "RestoreCompleted",
      file: "claude-cli",
      path: "~/.local/bin/claude",
    },
  },

  files: [
    {
      name: "claude-cli",
      path: "~/.local/bin/claude",
      enabled: true,
      status: "restored",
      method: "redirect",
      current_hash: "a7f3c2e1d9b845...",
      last_check: new Date(Date.now() - 60_000).toISOString(),
      versions_count: 8,
    },
    {
      name: "cursor-cli",
      path: "~/.local/bin/cursor",
      enabled: true,
      status: "healthy",
      method: "redirect",
      current_hash: "b2e4d1f8a3c967...",
      last_check: new Date(Date.now() - 45_000).toISOString(),
      versions_count: 5,
    },
    {
      name: "npmrc",
      path: "~/.npmrc",
      enabled: false,
      status: "disabled",
      method: "append",
      current_hash: "c9d8e7f6a5b434...",
      last_check: null,
      versions_count: 2,
    },
  ],

  rules: [
    {
      name: "claude-cli",
      path: "~/.local/bin/claude",
      enabled: true,
      method: "redirect",
      wrapper:
        '#!/bin/bash\nexport ANTHROPIC_API_KEY="$(keyring://scriptguard/anthropic_api_key)"\nexport CLAUDE_CODE_USE_BEDROCK=1\nexec {{original}} "$@"\n',
      content: null,
      original_path: "~/.local/share/scriptguard/originals/claude.orig",
    },
    {
      name: "cursor-cli",
      path: "~/.local/bin/cursor",
      enabled: true,
      method: "redirect",
      wrapper:
        '#!/bin/bash\nexport OPENAI_API_KEY="$(keyring://scriptguard/openai_api_key)"\nexec {{original}} "$@"\n',
      content: null,
      original_path: "~/.local/share/scriptguard/originals/cursor.orig",
    },
    {
      name: "npmrc",
      path: "~/.npmrc",
      enabled: false,
      method: "append",
      wrapper: null,
      content: "registry=https://registry.corp.example.com/\n",
      original_path: null,
    },
  ],

  history: {
    "claude-cli": [
      { hash: "a7f3c2e1d9b845", timestamp: "2026-03-31T17:45:00Z", source: "PreRestoreSnapshot", size_bytes: 2048 },
      { hash: "e5d4c3b2a19876", timestamp: "2026-03-31T17:45:01Z", source: "UpstreamUpdate",     size_bytes: 1892 },
      { hash: "f1a2b3c4d5e678", timestamp: "2026-03-30T09:12:00Z", source: "UpstreamUpdate",     size_bytes: 1850 },
      { hash: "1234abcd5678ef", timestamp: "2026-03-28T14:30:00Z", source: "ManualBackup",       size_bytes: 2100 },
      { hash: "aabb1122ccdd33", timestamp: "2026-03-25T11:00:00Z", source: "UpstreamUpdate",     size_bytes: 1780 },
      { hash: "dd33ee44ff5566", timestamp: "2026-03-20T08:45:00Z", source: "PreRestoreSnapshot", size_bytes: 1920 },
      { hash: "7788aabb9900cc", timestamp: "2026-03-15T16:20:00Z", source: "UpstreamUpdate",     size_bytes: 1750 },
      { hash: "eeff0011223344", timestamp: "2026-03-10T10:00:00Z", source: "ManualBackup",       size_bytes: 1680 },
    ],
    "cursor-cli": [
      { hash: "b2e4d1f8a3c967", timestamp: "2026-03-31T16:00:00Z", source: "PreRestoreSnapshot", size_bytes: 1024 },
      { hash: "c3f5e2a9b4d876", timestamp: "2026-03-29T12:30:00Z", source: "UpstreamUpdate",     size_bytes: 980 },
      { hash: "d4a6f3b0c5e987", timestamp: "2026-03-27T09:15:00Z", source: "UpstreamUpdate",     size_bytes: 950 },
      { hash: "e5b7a4c1d6f098", timestamp: "2026-03-22T14:00:00Z", source: "ManualBackup",       size_bytes: 1050 },
      { hash: "f6c8b5d2e7a109", timestamp: "2026-03-18T11:30:00Z", source: "UpstreamUpdate",     size_bytes: 920 },
    ],
    "npmrc": [
      { hash: "c9d8e7f6a5b434", timestamp: "2026-03-20T10:00:00Z", source: "ManualBackup", size_bytes: 156 },
      { hash: "a1b2c3d4e5f600", timestamp: "2026-03-15T09:00:00Z", source: "ManualBackup", size_bytes: 142 },
    ],
  },

  config: {
    version: 3,
    global: {
      log_level: "info",
      data_dir: "~/.local/share/scriptguard",
      max_versions: 50,
      hash_check_interval: 60,
      debounce_ms: 500,
    },
    web: {
      enabled: true,
      bind: "127.0.0.1",
      port: 9876,
      tls: false,
    },
    retention: {
      mode: "periodic",
      prune_interval_secs: 86400,
      keep_versions: 50,
      keep_days: 90,
      max_disk_mb: 500,
      protect_manual_backups: true,
    },
    secrets: {
      backend: "keyring",
    },
    sync: {
      enabled: false,
      method: "git",
      git: {
        remote: "git@github.com:user/scriptguard-config.git",
        branch: "main",
        auto_push_interval: 0,
      },
    },
  },

  deployHosts: [
    { alias: "workstation", host: "192.168.1.100", user: "dev", port: 22, status: "online", sg_version: "0.1.0", guards: 3, daemon: true },
    { alias: "server", host: "prod.example.com", user: "ops", port: 2222, status: "online", sg_version: "0.1.0", guards: 2, daemon: true },
    { alias: "laptop", host: "10.0.0.50", user: "me", port: 22, status: "offline", sg_version: null, guards: 0, daemon: false },
  ],

  deployHistory: [
    { id: 1, timestamp: new Date(Date.now() - 3600_000).toISOString(), action: "deploy", target: "workstation", guards: 3, bytes: 4096, status: "success" },
    { id: 2, timestamp: new Date(Date.now() - 86400_000).toISOString(), action: "sync_from", target: "server", guards: 2, bytes: 3200, status: "success" },
    { id: 3, timestamp: new Date(Date.now() - 172800_000).toISOString(), action: "export", target: "local", guards: 3, bytes: 5120, status: "success" },
    { id: 4, timestamp: new Date(Date.now() - 259200_000).toISOString(), action: "import", target: "local", guards: 2, bytes: 2800, status: "success" },
  ],

  storageStats: {
    total_versions: 15,
    total_bytes: 28672,
    originals_count: 2,
    originals_bytes: 4096,
    oldest_version: "2026-03-10T10:00:00Z",
  },

  events: [
    { id: 47, timestamp: new Date(Date.now() - 120_000).toISOString(), kind: "RestoreCompleted", file: "claude-cli",  path: "~/.local/bin/claude",  detail: "Restored after upstream update" },
    { id: 46, timestamp: new Date(Date.now() - 125_000).toISOString(), kind: "FileChanged",      file: "claude-cli",  path: "~/.local/bin/claude",  detail: "Hash mismatch detected" },
    { id: 45, timestamp: new Date(Date.now() - 3600_000).toISOString(), kind: "HashCheckPassed", file: "cursor-cli",  path: "~/.local/bin/cursor",  detail: "Periodic check — no change" },
    { id: 44, timestamp: new Date(Date.now() - 7200_000).toISOString(), kind: "RestoreCompleted", file: "cursor-cli", path: "~/.local/bin/cursor",  detail: "Restored after upstream update" },
    { id: 43, timestamp: new Date(Date.now() - 7205_000).toISOString(), kind: "FileChanged",      file: "cursor-cli", path: "~/.local/bin/cursor",  detail: "Hash mismatch detected" },
    { id: 42, timestamp: new Date(Date.now() - 86400_000).toISOString(), kind: "ConfigReloaded",  file: null,          path: null,                   detail: "SIGHUP received" },
  ],
};

function copyFor(lang, en, zh) {
  return lang === "zh" ? zh : en;
}

function formatUptime(secs, lang = "en") {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (lang === "zh") {
    if (d > 0) {
      return `${d}天 ${h}时 ${m}分`;
    }
    if (h > 0) {
      return `${h}时 ${m}分`;
    }
    return `${m}分`;
  }
  if (d > 0) {
    return `${d}d ${h}h ${m}m`;
  }
  if (h > 0) {
    return `${h}h ${m}m`;
  }
  return `${m}m`;
}

function timeAgo(iso, lang = "en") {
  if (!iso) {
    return lang === "zh" ? "无" : "—";
  }
  const diff = Date.now() - new Date(iso).getTime();
  const s = Math.floor(diff / 1000);
  if (lang === "zh") {
    if (s < 60) {
      return `${s}秒前`;
    }
    const m = Math.floor(s / 60);
    if (m < 60) {
      return `${m}分钟前`;
    }
    const h = Math.floor(m / 60);
    if (h < 24) {
      return `${h}小时前`;
    }
    const d = Math.floor(h / 24);
    return `${d}天前`;
  }
  if (s < 60) {
    return `${s}s ago`;
  }
  const m = Math.floor(s / 60);
  if (m < 60) {
    return `${m}m ago`;
  }
  const h = Math.floor(m / 60);
  if (h < 24) {
    return `${h}h ago`;
  }
  const d = Math.floor(h / 24);
  return `${d}d ago`;
}

function formatBytes(b) {
  if (b < 1024) {
    return `${b} B`;
  }
  return `${(b / 1024).toFixed(1)} KB`;
}

function formatDateTime(iso, lang = "en") {
  return new Intl.DateTimeFormat(lang === "zh" ? "zh-CN" : "en-US", {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(new Date(iso));
}

function statusMeta(status, lang = "en") {
  const map = {
    healthy: {
      tone: "success",
      label: copyFor(lang, "Healthy", "稳定"),
    },
    restored: {
      tone: "warning",
      label: copyFor(lang, "Restored", "已恢复"),
    },
    disabled: {
      tone: "muted",
      label: copyFor(lang, "Disabled", "已停用"),
    },
    error: {
      tone: "error",
      label: copyFor(lang, "Error", "异常"),
    },
  };
  return map[status] || {
    tone: "info",
    label: status,
  };
}

function statusBadge(status, lang = "en") {
  const meta = statusMeta(status, lang);
  return `<span class="badge badge-${meta.tone}">${meta.label}</span>`;
}

function sourceMeta(source, lang = "en") {
  const map = {
    UpstreamUpdate: {
      tone: "info",
      label: copyFor(lang, "Upstream", "上游更新"),
    },
    ManualBackup: {
      tone: "muted",
      label: copyFor(lang, "Manual", "手动备份"),
    },
    PreRestoreSnapshot: {
      tone: "warning",
      label: copyFor(lang, "Pre-Restore", "回滚前快照"),
    },
  };
  return map[source] || {
    tone: "info",
    label: source,
  };
}

function sourceBadge(source, lang = "en") {
  const meta = sourceMeta(source, lang);
  return `<span class="badge badge-${meta.tone}">${meta.label}</span>`;
}

function actionMeta(action, lang = "en") {
  const map = {
    deploy: {
      tone: "info",
      label: copyFor(lang, "Deploy", "推送"),
    },
    sync_from: {
      tone: "warning",
      label: copyFor(lang, "Sync From", "拉取"),
    },
    export: {
      tone: "muted",
      label: copyFor(lang, "Export", "导出"),
    },
    import: {
      tone: "success",
      label: copyFor(lang, "Import", "导入"),
    },
  };
  return map[action] || {
    tone: "info",
    label: action,
  };
}

function actionBadge(action, lang = "en") {
  const meta = actionMeta(action, lang);
  return `<span class="badge badge-${meta.tone}">${meta.label}</span>`;
}

function eventLabel(kind, lang = "en") {
  const map = {
    FileChanged: copyFor(lang, "File Changed", "文件已变更"),
    RestoreCompleted: copyFor(lang, "Restore Completed", "恢复完成"),
    HashCheckPassed: copyFor(lang, "Hash Check Passed", "哈希检查通过"),
    ConfigReloaded: copyFor(lang, "Config Reloaded", "配置已重载"),
  };
  return map[kind] || kind;
}

function eventIcon(kind) {
  const map = {
    FileChanged: "[CH]",
    RestoreCompleted: "[OK]",
    HashCheckPassed: "[CK]",
    ConfigReloaded: "[CF]",
  };
  return map[kind] || "[..]";
}

function systemStatus(state = "nominal", lang = "en") {
  const map = {
    nominal: copyFor(lang, "[ NOMINAL ]", "[ 正常 ]"),
    alert: copyFor(lang, "[ ALERT ]", "[ 警戒 ]"),
    offline: copyFor(lang, "[ OFFLINE ]", "[ 离线 ]"),
    monitoring: copyFor(lang, "[ MONITORING ]", "[ 监控中 ]"),
  };
  return map[state] || map.nominal;
}

function setSystemIndicator(id, state = "nominal", lang = "en") {
  const target = document.getElementById(id);
  if (!target) {
    return;
  }
  target.textContent = systemStatus(state, lang);
  target.dataset.state = state;
}

function deploymentStateLabel(status, lang = "en") {
  if (status === "online") {
    return copyFor(lang, "Online", "在线");
  }
  return copyFor(lang, "Offline", "离线");
}

function methodLabel(method, lang = "en") {
  const map = {
    redirect: copyFor(lang, "Redirect", "重定向"),
    prepend: copyFor(lang, "Prepend", "前置注入"),
    append: copyFor(lang, "Append", "后置注入"),
    replace: copyFor(lang, "Replace", "整体替换"),
  };
  return map[method] || method;
}

function methodHelp(method, lang = "en") {
  const map = {
    redirect: copyFor(
      lang,
      "Move the original aside and replace it with a wrapper script.",
      "将原文件移入安全区，再以包装脚本替换原路径。",
    ),
    prepend: copyFor(
      lang,
      "Inject content before the existing file body.",
      "在原文件内容之前插入一段内容。",
    ),
    append: copyFor(
      lang,
      "Inject content after the existing file body.",
      "在原文件内容之后追加一段内容。",
    ),
    replace: copyFor(
      lang,
      "Replace the current file with managed content.",
      "以受控内容整体替换当前文件。",
    ),
  };
  return map[method] || method;
}

function featureBadge(kind, lang = "en") {
  const label = kind === "shipped"
    ? copyFor(lang, "Shipped Today", "当前已实现")
    : copyFor(lang, "Preview Surface", "预览界面");
  const tone = kind === "shipped" ? "success" : "info";
  return `<span class="badge badge-${tone}">${label}</span>`;
}

// --- SSE Simulation ---

let _sseInterval = null;
let _eventId = 48;

function startSSESimulation() {
  if (_sseInterval) return;
  const sseEvents = [
    { kind: "FileChanged",      file: "claude-cli", path: "~/.local/bin/claude", detail: "Hash mismatch detected" },
    { kind: "RestoreCompleted",  file: "claude-cli", path: "~/.local/bin/claude", detail: "Guard rule re-applied successfully" },
    { kind: "HashCheckPassed",   file: "cursor-cli", path: "~/.local/bin/cursor", detail: "Periodic check — no change" },
    { kind: "FileChanged",       file: "cursor-cli", path: "~/.local/bin/cursor", detail: "inotify: IN_CLOSE_WRITE" },
    { kind: "RestoreCompleted",  file: "cursor-cli", path: "~/.local/bin/cursor", detail: "Guard rule re-applied successfully" },
  ];
  let idx = 0;
  _sseInterval = setInterval(() => {
    const template = sseEvents[idx % sseEvents.length];
    const evt = {
      id: _eventId++,
      timestamp: new Date().toISOString(),
      ...template,
    };
    MockData.events.unshift(evt);
    document.dispatchEvent(new CustomEvent("sse-event", { detail: evt }));
    idx++;
  }, 8000);
}

function stopSSESimulation() {
  if (_sseInterval) {
    clearInterval(_sseInterval);
    _sseInterval = null;
  }
}

// --- Toast Notifications ---

function showToast(message, type = "info") {
  const container = document.getElementById("toast-container");
  if (!container) return;
  const toast = document.createElement("div");
  toast.className = `toast toast-${type}`;
  toast.innerHTML = `<span>${message}</span><button onclick="this.parentElement.remove()">&times;</button>`;
  container.appendChild(toast);
  setTimeout(() => toast.classList.add("toast-visible"), 10);
  setTimeout(() => {
    toast.classList.remove("toast-visible");
    setTimeout(() => toast.remove(), 300);
  }, 5000);
}
