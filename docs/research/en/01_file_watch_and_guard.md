# File Watch & Script Guard Research Report

> **Project**: ScriptGuard — A file guardian daemon that monitors target binaries/scripts for upstream overwrites and automatically re-applies custom modifications.
>
> **Date**: 2026-03-31
>
> **Scope**: OS-level file watch APIs, Rust file watch crate ecosystem, existing file/script guard tools, and wrapper script limitations.

---

## 1. Executive Summary

ScriptGuard must reliably detect when an agent CLI tool (e.g., `claude`) is overwritten by an upstream update and automatically re-apply user-injected environment variable modifications. This requires a cross-platform file monitoring foundation with the following properties:

- **Reliable change detection**: Must catch file replacements, not just in-place edits. Upstream updates typically use atomic rename (write-to-temp + rename), which generates different events than direct writes.
- **Low overhead**: Monitoring a small number of specific files (not large directory trees), so per-file watch efficiency matters more than recursive scalability.
- **Cross-platform consistency**: Must work on Linux (inotify), macOS (FSEvents/kqueue), and ideally Windows (ReadDirectoryChangesW) with a unified abstraction.
- **Recovery from watcher invalidation**: When a watched file is deleted-and-recreated (common in atomic updates), the watcher must detect this and re-establish monitoring on the new file.

**Key finding**: The Rust `notify` crate (v8.1.0 stable) provides the best foundation. Its `RecommendedWatcher` abstracts platform differences, and its event model covers all relevant change types. For ScriptGuard's use case of monitoring a handful of specific files, `notify` is sufficient without needing higher-level abstractions like `watchexec`. The primary challenge is handling atomic-replace patterns where the original inode is removed, requiring directory-level monitoring of the parent directory to catch the replacement.

---

## 2. OS-Level File Watch API Comparison

### 2.1 Platform Capability Matrix

| Capability | inotify (Linux) | kqueue (macOS/BSD) | FSEvents (macOS) | ReadDirectoryChangesW (Windows) |
|---|---|---|---|---|
| **Scope** | Per-file or per-directory | Per-file descriptor | Per-directory tree | Per-directory (optional recursive) |
| **Event Granularity** | Fine-grained (IN_MODIFY, IN_CLOSE_WRITE, IN_CREATE, IN_DELETE, IN_ATTRIB, etc.) | Fine-grained (NOTE_WRITE, NOTE_DELETE, NOTE_RENAME, NOTE_ATTRIB, etc.) | Directory-level by default; file-level with `kFSEventStreamCreateFlagFileEvents` (since macOS 10.7) | File-level within watched directory (FILE_ACTION_ADDED, MODIFIED, REMOVED, RENAMED_OLD/NEW_NAME) |
| **Recursive Watching** | Not native; each subdirectory needs its own watch | Not native; each file/directory needs its own fd | Native; designed for recursive hierarchy monitoring | Native via `bRecursive` parameter |
| **Rename/Move Detection** | Yes — IN_MOVED_FROM + IN_MOVED_TO linked by unique cookie integer | NOTE_RENAME flag on the file descriptor | Limited — rename events from `kFileEvents` flag are not reliably linkable in batch operations | FILE_ACTION_RENAMED_OLD_NAME + FILE_ACTION_RENAMED_NEW_NAME (paired, sequential) |
| **Content vs Metadata** | Separate events: IN_MODIFY (content), IN_ATTRIB (metadata) | Separate flags: NOTE_WRITE (content), NOTE_ATTRIB (metadata) | Not clearly separated; file-level events include kFSEventStreamEventFlagItemModified | Separate change notification filters (FILE_NOTIFY_CHANGE_LAST_WRITE vs FILE_NOTIFY_CHANGE_ATTRIBUTES) |
| **Max Watch Limits** | Default 8,192–65,536 per user (configurable via `/proc/sys/fs/inotify/max_user_watches`); ~1 KB kernel memory per watch on 64-bit | Limited by open file descriptor ulimit (typically 256–10,240 per process) | No known practical limit (tested on 500 GB filesystems) | Limited by pre-allocated buffer size; buffer overflow silently drops events |
| **Atomic Replace Detection** | Watch on parent directory catches IN_CREATE / IN_MOVED_TO for the new file | File fd becomes invalid on delete; must re-watch parent directory | Detects replacement at directory level naturally | Detects replacement within watched directory |
| **Performance** | O(1) per event delivery; efficient for small–medium watch sets; 540 B (32-bit) or 1,080 B (64-bit) per watch in kernel memory | Good for individual files; poor scalability for large hierarchies (one fd per file) | Excellent for large hierarchies; intentionally coalesces events with configurable latency | Not 100% reliable; can miss events during buffer overflow or callback processing gaps |
| **Kernel API Since** | Linux 2.6.13 (2005) | FreeBSD 4.1 (2000); macOS 10.0 | macOS 10.5 (2007); file-level since 10.7 (2011) | Windows 2000 |

*Sources: [inotify(7) man page](https://linux.die.net/man/7/inotify), [Apple kqueue docs](https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/KernelQueues/KernelQueues.html), [Apple FSEvents docs](https://developer.apple.com/documentation/coreservices/file_system_events), [Microsoft ReadDirectoryChangesW docs](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesexw)*

### 2.2 Key Observations for ScriptGuard

**Atomic replace is the critical pattern.** When a package manager or self-updater replaces a binary, it typically writes to a temporary file and then performs an atomic rename. On Linux/inotify, this means:
1. The original inode is unlinked → IN_DELETE_SELF on the watched file
2. A new file is created with the same name → IN_CREATE or IN_MOVED_TO on the parent directory
3. The original watch descriptor becomes invalid

This means **watching the parent directory is essential** on all platforms to catch replacements. Watching only the file itself is insufficient because the watch is destroyed when the file is replaced.

**inotify IN_CLOSE_WRITE vs IN_MODIFY**: For ScriptGuard's use case, monitoring IN_CLOSE_WRITE on the parent directory is preferable — it fires once when the temporary file is closed after writing, rather than on every individual write() call. Combined with IN_MOVED_TO (for atomic renames), this captures both write-then-close and write-to-temp-then-rename patterns. ([inotify man page](https://linux.die.net/man/7/inotify))

**kqueue fd invalidation**: On macOS/BSD, when a watched file is deleted, the file descriptor remains valid (pointing to the now-unlinked inode). A NOTE_DELETE event fires, but the fd no longer refers to the new file. ScriptGuard must close the old fd and open/watch the new file. ([Apple docs](https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/KernelQueues/KernelQueues.html))

**FSEvents coalescing**: FSEvents intentionally delays and merges events. For ScriptGuard, this is acceptable — we don't need sub-millisecond reaction time. A 1–2 second latency before re-applying modifications is perfectly fine. ([Apple FSEvents docs](https://developer.apple.com/documentation/coreservices/file_system_events))

**Windows buffer overflow**: ReadDirectoryChangesW can silently drop events if the buffer overflows during heavy filesystem activity. For ScriptGuard's use case (watching one or two specific files), this is unlikely, but a periodic hash-check fallback is still recommended. ([StackOverflow discussion](https://stackoverflow.com/questions/77502002/readdirectorychangesw-stops-working-on-large-amount-of-files))

---

## 3. Rust File Watch Crate Ecosystem

### 3.1 Crate Comparison Table

| Feature | notify (v8.1.0 / v9.0.0-rc.2) | watchexec (v8.2.0) | hotwatch (v0.5.0) | extended-notify (v0.1.0) |
|---|---|---|---|---|
| **Latest Stable** | 8.1.0 (Feb 2026) | 8.2.0 (Mar 2026) | 0.5.0 (Jun 2023) | 0.1.0 (Dec 2025) |
| **Pre-release** | 9.0.0-rc.2 (Feb 2026) | — | — | — |
| **90-day Downloads** | ~2.4M (core dependency) | 394K | 15.5K | New (minimal) |
| **API Level** | Low-level; direct watcher trait | High-level; process supervisor | Mid-level; callback-based wrapper | Mid-level; interest-based filtering |
| **Platforms** | Linux (inotify), macOS (FSEvents/kqueue), Windows (ReadDirectoryChangesW), BSD (kqueue), all (polling fallback) | All (via notify) | All (via notify) | All (via notify) |
| **Event Types** | Create, Modify (Data/Metadata/Name), Remove, Access, Other | Rich event model with process integration | Based on notify events | Interest-based filtered events |
| **Debouncing** | Separate crates: `notify-debouncer-mini`, `notify-debouncer-full` | Built-in with configurable delay | Built-in (2s default, customizable) | Built-in batched async delivery |
| **Async Support** | Channel-based (compatible with async via `tokio::sync` bridge) | Native tokio async | No (background thread + callbacks) | Native async |
| **Watch Non-Existent Paths** | No (must exist at watch time) | Yes (via `watchexec` runtime) | No | Yes (key differentiator) |
| **MSRV** | 1.85 | 1.85 | Not specified | Not specified |
| **Maintenance** | Active; notify-rs org (5+ contributors) | Active; watchexec org | Stale; last release Jun 2023 | Very new; single author |
| **Binary Size Impact** | Minimal (~50 KB contribution) | Significant (pulls in tokio, process management) | Minimal (thin wrapper) | Minimal |
| **Reverse Dependencies** | 1,400+ | 15 | 27 | Minimal |

*Sources: [crates.io/notify](https://crates.io/crates/notify), [crates.io/watchexec](https://crates.io/crates/watchexec), [crates.io/hotwatch](https://crates.io/crates/hotwatch), [crates.io/extended-notify](https://crates.io/crates/extended-notify), [notify-rs/notify GitHub](https://github.com/notify-rs/notify)*

### 3.2 Detailed Analysis

#### notify — The Foundation

The `notify` crate is the de facto standard for cross-platform file watching in Rust. It powers major projects including rust-analyzer, Cargo, Deno, and Alacritty. ([notify-rs GitHub](https://github.com/notify-rs/notify))

**v8.x stable** provides:
- `RecommendedWatcher`: Platform-optimal watcher type alias
- `PollWatcher`: Fallback for unreliable filesystems (NFS, Docker macOS, /proc)
- Unified `Event` type with `EventKind` enum (Create, Modify, Remove, etc.)
- Channel-based event delivery (`std::sync::mpsc` or crossbeam)

**v9.0 RC** adds:
- Modularized debouncing as first-class architecture
- Enhanced platform consistency in backend behavior
- Automatic file ID cache management per platform (Windows/macOS: enabled; Linux: disabled)
- MSRV 1.85

([Notify 9.0 RC announcement](https://cargo-run.news/p/notify-9-0-rc-enhances-filesystem-watching-with-robust-debouncing), [docs.rs/notify](https://docs.rs/notify/latest/notify/))

**Critical for ScriptGuard**: `notify` does not watch paths that don't yet exist. If the target file is deleted during an update, `notify` loses the watch. ScriptGuard must implement a retry/re-watch mechanism, or watch the parent directory instead.

#### watchexec — Overkill for This Use Case

`watchexec` is designed for running and restarting processes in response to file changes. It includes process management, signal handling, complex filtering, and environment variable setup — none of which ScriptGuard needs. Its dependency footprint (tokio, full process management) would bloat the binary unnecessarily. ([watchexec GitHub](https://github.com/watchexec/watchexec))

#### hotwatch — Stale but Instructive

`hotwatch` demonstrates a clean API pattern: register a path with a callback, and the library handles debouncing and threading internally. However, it depends on `notify ^6.0` (two major versions behind), has not been updated since June 2023, and lacks async support. Not suitable for new projects. ([crates.io/hotwatch](https://crates.io/crates/hotwatch))

#### extended-notify — Promising but Immature

`extended-notify` addresses a real gap: watching paths that don't exist yet. This is directly relevant to ScriptGuard's need to re-establish watches after file deletion. However, it's a v0.1.0 from a single author with no established track record. Worth monitoring, but too risky as a foundation. ([crates.io/extended-notify](https://crates.io/crates/extended-notify))

### 3.3 Recommendation

**Use `notify` v8.1.0 (or v9.0 once stable)** directly, with a custom parent-directory watching strategy to handle atomic replacements. Implement debouncing via `notify-debouncer-mini` for simplicity. The `PollWatcher` fallback is available for edge cases.

---

## 4. Existing Tool Analysis

### 4.1 Tool Comparison Table

| Feature | etckeeper | chezmoi | GNU stow | mackup |
|---|---|---|---|---|
| **Purpose** | Version-control `/etc` directory | Cross-machine dotfile management | Symlink farm manager for package-style dirs | Cloud-synced dotfile backup via symlinks |
| **Change Detection** | Package manager hooks (pre/post install) + daily cron + optional inotify via incron | Diff-based: compares desired state (templates) with actual filesystem state on `chezmoi apply` | None; one-shot symlink creation/removal | None; one-shot backup/restore |
| **State Tracking** | Full VCS history (git/hg/bzr/darcs) with metadata preservation (permissions, ownership) | Source-of-truth in `~/.local/share/chezmoi/` directory; tracks desired state, not file history | No state; symlinks are the state | Cloud storage (Dropbox/iCloud) is the sync mechanism |
| **Recovery Strategy** | `git revert` or `git checkout` to restore any previous version | `chezmoi apply` re-applies desired state from templates; `chezmoi merge` for conflict resolution | `stow --restow` recreates symlinks | `mackup restore` recreates symlinks from backup |
| **Template/Transform** | None (tracks files as-is) | Go `text/template` with sprig functions; machine-specific variables (OS, hostname, etc.) | None (symlinks only) | None (copies/symlinks only) |
| **Automation** | Hooks into apt/yum/pacman; daily cron auto-commits | Manual (`chezmoi apply`) or `chezmoi apply --watch` (experimental) | Manual only | Manual only |
| **Platforms** | Linux (Debian, Ubuntu, Fedora, Arch, etc.) | Linux, macOS, Windows, FreeBSD | Linux, macOS (POSIX) | macOS (deprecated since macOS Sonoma; Homebrew deprecated Aug 2024) |
| **Relevance to ScriptGuard** | Pattern: hook into package manager events to detect changes | Pattern: desired-state model with diff-based reconciliation | Anti-pattern: symlink approach breaks with canonical path resolution | Anti-pattern: symlink approach breaks with OS security changes |

*Sources: [etckeeper README](https://etckeeper.branchable.com/README/), [chezmoi docs](https://www.chezmoi.io/), [GNU stow manual](https://www.gnu.org/s/stow/manual/html_node/Invoking-Stow.html), [mackup GitHub](https://github.com/lra/mackup), [Homebrew mackup deprecation PR](https://github.com/Homebrew/homebrew-core/pull/181714)*

### 4.2 Reusable Patterns for ScriptGuard

#### From etckeeper: Event-Driven Hooks + Periodic Reconciliation

etckeeper's dual strategy is directly applicable:
1. **Real-time detection**: Hook into known update events (package manager runs, self-update commands) — analogous to ScriptGuard monitoring file changes via inotify/FSEvents.
2. **Periodic safety net**: A daily cron job commits any uncommitted changes — analogous to ScriptGuard running periodic hash checks to catch changes that evaded real-time monitoring.
3. **Pre/post snapshot**: etckeeper commits state before and after package operations, enabling comparison. ScriptGuard should similarly snapshot the file before and after detected changes.

([etckeeper overview](https://oneuptime.com/blog/post/2026-03-02-how-to-version-control-etc-with-etckeeper-on-ubuntu/view))

#### From chezmoi: Desired-State Model with Reconciliation

chezmoi's architecture is the closest conceptual match to ScriptGuard:
1. **Desired state definition**: The user defines what the file should look like (template + variables). ScriptGuard's equivalent: the user defines which environment variable injections should be present in the target script.
2. **Diff-based detection**: `chezmoi status` compares actual vs desired state. ScriptGuard should similarly compare the current file against the expected "guarded" state.
3. **Idempotent apply**: `chezmoi apply` is safe to run repeatedly — it only makes changes if the actual state differs from desired state. ScriptGuard's re-application should be similarly idempotent.
4. **Merge support**: When the upstream file has changed AND user modifications exist, chezmoi offers three-way merge. ScriptGuard needs a simpler version: re-inject modifications into the new upstream content.

([chezmoi user guide](https://www.chezmoi.io/user-guide/command-overview/))

#### From GNU stow / mackup: Anti-Patterns to Avoid

Both tools rely on symlinks as the persistence mechanism, which fails in ScriptGuard's scenario:
- **GNU stow** resolves symlink directories to canonical paths, breaking when versioned directories change. ([StackExchange](https://unix.stackexchange.com/questions/246983/can-gnu-stow-use-a-stow-directory-that-is-a-symbolic-link))
- **mackup** was deprecated because macOS Sonoma's sandboxing broke symlinked preference files. ([Homebrew deprecation PR](https://github.com/Homebrew/homebrew-core/pull/181714))
- Both break when the tool's self-updater replaces the target file — the symlink now points to a deleted inode.

**Lesson**: ScriptGuard must modify the actual file in-place, not create symlinks or wrappers pointing elsewhere.

---

## 5. Wrapper Script Limitations Analysis

### 5.1 Problem Taxonomy

| Problem Category | Description | Impact | Evidence |
|---|---|---|---|
| **PATH Priority** | IDE terminals inherit a truncated PATH from the IDE process, not from user shell config (`.bashrc`, `.profile`) | Wrapper scripts placed in custom PATH directories are invisible to IDE-spawned processes | [VS Code issue: Claude Code PATH exports ignored](https://github.com/anthropics/claude-code/issues/34377) |
| **Non-Login Shell** | VS Code spawns integrated terminals as non-interactive, non-login shells that don't source `.bashrc` or `.profile` | Shell function wrappers and PATH modifications defined in shell config are not loaded | [StackOverflow: shell functions inaccessible in VS Code](https://stackoverflow.com/questions/79471800) |
| **Tool Self-Update Overwrites** | Agent CLI tools (claude, etc.) self-update by downloading a new binary and replacing the existing one; the updater is unaware of wrapper scripts | User modifications are silently destroyed on every update cycle | [Claude Code install.sh symlink bug](https://github.com/anthropics/claude-code/issues/25165), [Auto-update prefix mismatch](https://github.com/anthropics/claude-code/issues/31772) |
| **Symlink Target Invalidation** | Package managers (npm, pnpm) create symlinks to versioned directories; updates change the version directory name, leaving dangling symlinks | CLI tools become unusable after update until symlinks are manually repaired | [npm dangling symlinks issue](https://github.com/npm/cli/issues/9106), [pnpm executables not regenerated](https://github.com/pnpm/pnpm/issues/10517) |
| **Extension Environment Snapshot** | IDE extensions capture a snapshot of the shell environment at startup time; subsequent PATH changes are not reflected | Even if the wrapper is correctly placed in PATH, extensions started before the PATH modification won't find it | [VS Code PATH inheritance discussion](https://github.com/anthropics/claude-code/issues/34377) |
| **Launch Method Inconsistency** | On Windows, the IDE's integrated terminal gets different PATH priorities depending on how the IDE was launched (Start menu vs `code.cmd`) | Wrapper scripts work in some launch contexts but not others, creating intermittent failures | [VS Code Windows PATH issue](https://github.com/microsoft/vscode/issues/302026) |

### 5.2 Why Wrapper Scripts Fundamentally Don't Work

The core issue is a **priority inversion problem**:

1. **Wrappers require PATH priority**: A wrapper script works by intercepting the tool invocation, which requires the wrapper to appear earlier in PATH than the original tool.
2. **IDE tools bypass PATH**: Many IDE extensions resolve tool paths at startup by searching known installation locations (e.g., `~/.local/bin/`, Homebrew prefix, npm global), not by running `which` in a shell. They hard-code the resolved path for the session.
3. **Updates replace, not append**: Tool self-updaters typically replace the binary at its canonical installation path. They don't check for or preserve wrapper scripts in other PATH locations.
4. **Race condition**: Between the moment an update replaces the original tool and the moment the user notices, any invocation of the tool (by IDE, by cron, by other scripts) runs the un-wrapped version.

**ScriptGuard's approach — modifying the actual file at its canonical location rather than interposing a wrapper — avoids all of these problems.** The IDE finds the tool at its expected location, the tool contains the necessary environment modifications, and when an update replaces it, ScriptGuard detects the change and re-applies modifications within seconds.

### 5.3 Known Workarounds and Their Limitations

| Workaround | How It Works | Limitation |
|---|---|---|
| VS Code `terminal.integrated.env.*` | Injects environment variables into terminal sessions | Only affects terminal; does not affect extension-spawned processes or tasks |
| Login shell flag (`-l`) | Forces VS Code terminal to source `~/.bash_profile` | Does not affect non-terminal extension processes; may cause startup delays |
| `/etc/paths.d/` (macOS) | System-level PATH configuration read by `path_helper` | Requires sudo; affects all users; doesn't help with environment variables beyond PATH |
| `launchctl setenv` (macOS) | Sets environment variables for all GUI-launched processes | Requires logout/login to take effect; deprecated in newer macOS versions |
| direnv / `.envrc` | Loads environment variables when entering a directory | Only works in shell contexts that have direnv hooked; IDE extensions don't trigger direnv |

*Sources: [Claude Code issue #34377](https://github.com/anthropics/claude-code/issues/34377), [StackOverflow: VS Code shell functions](https://stackoverflow.com/questions/79471800)*

---

## 6. Recommendations for ScriptGuard

### 6.1 Architecture Decision Summary

| Decision Area | Recommendation | Rationale |
|---|---|---|
| **File Watch Foundation** | `notify` crate v8.1.0 (upgrade to v9.0 when stable) | Industry standard; 1,400+ reverse deps; active maintenance; clean cross-platform abstraction |
| **Watch Strategy** | Watch parent directory, filter for target filename | Handles atomic replace (delete + create) which destroys per-file watches |
| **Debouncing** | `notify-debouncer-mini` with 500ms–1s window | Upstream updates may generate multiple events (write tmp → rename → chmod); debounce prevents redundant re-applications |
| **Fallback Mechanism** | Periodic hash check (every 60s) via SHA-256 or BLAKE3 | Catches changes missed by event-based monitoring (e.g., ReadDirectoryChangesW buffer overflow) |
| **State Model** | Desired-state reconciliation (inspired by chezmoi) | Define "what should be injected"; compare actual file against desired state; re-apply if different |
| **File Modification** | In-place modification at canonical path (not symlinks, not wrappers) | Avoids all IDE discovery problems and symlink fragility |
| **Atomicity** | Write-to-temp + atomic rename for all file modifications | Prevents tools from reading partially-written files during re-application |
| **Backup** | Snapshot both pre-modification (upstream original) and post-modification (guarded version) | Enables rollback and three-way diff for complex changes |

### 6.2 Recommended Event Processing Pipeline

```
File System Event (inotify/FSEvents/ReadDirectoryChangesW/kqueue)
    │
    ▼
notify crate (RecommendedWatcher)
    │
    ▼
Debouncer (notify-debouncer-mini, 500ms window)
    │
    ▼
Event Filter (is this our target file? is this a meaningful change?)
    │
    ▼
Hash Check (compute SHA-256 of current file; compare with last known hash)
    │
    ├─ Hash unchanged → ignore (event was metadata-only or transient)
    │
    ▼ Hash changed
Backup (snapshot current file to versioned backup directory)
    │
    ▼
Diff Analysis (compare with "guarded" template; determine what needs re-injection)
    │
    ▼
Apply Modifications (write-to-temp + atomic rename)
    │
    ▼
Verify (re-read file, confirm modifications are present)
    │
    ▼
Update State (store new hash, timestamp, backup reference)
    │
    ▼
Notify (log event, optional webhook/desktop notification)
```

### 6.3 Platform-Specific Considerations

| Platform | Watch Backend | Special Handling |
|---|---|---|
| **Linux** | inotify via `RecommendedWatcher` | Monitor IN_CLOSE_WRITE + IN_MOVED_TO on parent directory; check `max_user_watches` on startup (warn if < 1024) |
| **macOS** | FSEvents via `RecommendedWatcher` | Accept 1–2s event delivery latency from FSEvents coalescing; use kqueue as fallback for single-file precision if needed |
| **Windows** | ReadDirectoryChangesW via `RecommendedWatcher` | Use adequately sized buffer; implement periodic hash-check fallback at higher frequency (every 30s) |
| **All** | `PollWatcher` fallback | Enable for network filesystems, Docker macOS volumes, or when native backend fails |

### 6.4 Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Watch lost after atomic replace | High | Modifications not re-applied until periodic check | Watch parent directory, not file directly |
| Race condition: tool invoked during re-application | Medium | Tool reads partial/corrupted file | Use atomic write-to-temp + rename; never modify in-place |
| notify crate v9.0 breaking changes | Medium | Code refactoring needed | Pin to v8.1.0; monitor v9.0 changelog; abstract behind internal trait |
| Target tool detects modification and refuses to run | Low | Tool integrity check fails | Maintain original file backup; provide instant rollback; document per-tool behavior |
| Malicious use to replace arbitrary system binaries | Low | Security vulnerability | Restrict guard targets to user-owned files; require explicit configuration per target |

---

## 7. References

### OS-Level File Watch APIs
1. inotify(7) man page — https://linux.die.net/man/7/inotify
2. Linux kernel inotify documentation — https://www.kernel.org/doc/html/v5.16/filesystems/inotify.html
3. Apple FSEvents Programming Guide — https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/TechnologyOverview/TechnologyOverview.html
4. Apple kqueue Programming Guide — https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/KernelQueues/KernelQueues.html
5. Apple kFSEventStreamCreateFlagFileEvents — https://developer.apple.com/documentation/coreservices/kfseventstreamcreateflagfileevents
6. Microsoft ReadDirectoryChangesW — https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesexw
7. ReadDirectoryChangesW buffer overflow — https://stackoverflow.com/questions/77502002/readdirectorychangesw-stops-working-on-large-amount-of-files
8. inotify max_user_watches costs — https://unix.stackexchange.com/questions/366357/what-are-the-costs-of-increasing-proc-sys-fs-inotify-max-user-watches-value
9. inotify watch limits guide — https://linuxvox.com/blog/what-is-a-reasonable-amount-of-inotify-watches-with-linux/

### Rust Crate Ecosystem
10. notify crate (crates.io) — https://crates.io/crates/notify
11. notify-rs GitHub — https://github.com/notify-rs/notify
12. notify API docs — https://docs.rs/notify/latest/notify/
13. Notify 9.0 RC announcement — https://cargo-run.news/p/notify-9-0-rc-enhances-filesystem-watching-with-robust-debouncing
14. watchexec crate — https://crates.io/crates/watchexec
15. watchexec-events crate — https://crates.io/crates/watchexec-events
16. hotwatch crate — https://crates.io/crates/hotwatch
17. extended-notify crate — https://crates.io/crates/extended-notify

### Existing Tools
18. etckeeper README — https://etckeeper.branchable.com/README/
19. etckeeper Ubuntu guide — https://oneuptime.com/blog/post/2026-03-02-how-to-version-control-etc-with-etckeeper-on-ubuntu/view
20. chezmoi documentation — https://www.chezmoi.io/
21. chezmoi templating — https://www.chezmoi.io/user-guide/templating/
22. GNU stow manual — https://www.gnu.org/s/stow/manual/html_node/Invoking-Stow.html
23. GNU stow symlink resolution — https://unix.stackexchange.com/questions/246983/can-gnu-stow-use-a-stow-directory-that-is-a-symbolic-link
24. mackup GitHub — https://github.com/lra/mackup
25. mackup Homebrew deprecation — https://github.com/Homebrew/homebrew-core/pull/181714

### Wrapper Script Issues
26. Claude Code PATH exports ignored in VS Code — https://github.com/anthropics/claude-code/issues/34377
27. Claude Code install.sh symlink bug — https://github.com/anthropics/claude-code/issues/25165
28. Claude Code auto-update prefix mismatch — https://github.com/anthropics/claude-code/issues/31772
29. VS Code Windows PATH issue — https://github.com/microsoft/vscode/issues/302026
30. VS Code shell functions inaccessible — https://stackoverflow.com/questions/79471800
31. npm dangling symlinks — https://github.com/npm/cli/issues/9106
32. pnpm executables not regenerated — https://github.com/pnpm/pnpm/issues/10517
33. pnpm global bin removal — https://github.com/pnpm/pnpm/issues/7220
