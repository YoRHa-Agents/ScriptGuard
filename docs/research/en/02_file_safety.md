# File Safety & Integrity Research Report

> **Project**: ScriptGuard — a Rust daemon that monitors managed script files and auto-restores custom modifications when upstream updates overwrite them  
> **Core Constraint**: All file operations MUST be atomic — any external read during a restore operation must never observe an incomplete/corrupt file  
> **Research Date**: 2026-03-31

---

## Table of Contents

0. [Executive Summary](#0-executive-summary)
1. [Atomic File Replacement Strategies](#1-atomic-file-replacement-strategies)
2. [File Locking Strategies](#2-file-locking-strategies)
3. [Integrity Hashing](#3-integrity-hashing)
4. [Version Management Strategies](#4-version-management-strategies)
5. [ScriptGuard Recommended Architecture](#5-scriptguard-recommended-architecture)
6. [References](#6-references)

---

## 0. Executive Summary

ScriptGuard's core operation — file restoration — must satisfy three requirements: **atomicity**, **integrity**, and **rollback capability**. This report provides an in-depth analysis of four key technical areas:

| Area | Selection | Key Rationale |
|------|-----------|---------------|
| Atomic File Replacement | `tempfile` crate's `NamedTempFile::persist()` | Community standard (499M+ downloads, 16,797 reverse deps); write-to-temp + `fsync()` + `rename(2)` pattern provides cross-platform atomicity guarantees<sup>[4]</sup> |
| File Locking | `std::fs::File::lock()` (Rust 1.89+) | Zero-dependency stdlib solution backed by `flock(2)`; atomic rename provides the primary safety guarantee, advisory locks serve as supplementary coordination<sup>[10]</sup> |
| Integrity Hashing | BLAKE3 (`blake3` crate v1.8.3) | 3–10x faster than SHA-256 single-threaded, with multi-core parallelism support; 256-bit security strength is sufficient for file integrity detection<sup>[12][13]</sup> |
| Version Management | Hybrid: Content-Addressable Store (CAS) + timestamped manifests | Combines CAS deduplication/integrity with human-readable timestamp metadata; immutable objects are inherently crash-safe<sup>[17][18]</sup> |

**Key Findings**:

1. **Atomic rename is a sufficient primary protection mechanism**: POSIX `rename(2)` guarantees atomicity on the same filesystem<sup>[1]</sup>. For ScriptGuard's scenario (single-file restoration), atomic rename already eliminates the risk of reading an incomplete file — file locking is an additional defense layer for multi-tool coordination, not a necessity.
2. **`fsync()` must not be omitted**: ext4 and XFS do not guarantee crash consistency for rename operations; `fsync()` must be called before `rename()`<sup>[15][19]</sup>. btrfs and APFS COW semantics exempt this requirement, but for cross-platform consistency, uniform `fsync()` is recommended.
3. **BLAKE3 comprehensively outperforms SHA-256**: In ScriptGuard's non-compliance scenario, BLAKE3 surpasses SHA-256 on all metrics — faster (3–10x), parallelizable, and supports extensible output (XOF)<sup>[12]</sup>. Only FIPS compliance environments require falling back to SHA-256.

---

## 1. Atomic File Replacement Strategies

### 1.1 Write-to-Temp + Rename Pattern

The canonical UNIX pattern for atomic file updates consists of three phases:

1. Write new content to a temporary file on the **same filesystem** as the target
2. Call `fsync()` to flush data from kernel page cache to persistent storage
3. Use `rename()` to atomically replace the target file

**POSIX rename atomicity guarantee**: The POSIX.1-2017 standard explicitly mandates that `rename()` is atomic. The standard rationale states: *"This specification requires that the action of the function be atomic."*<sup>[1]</sup> This provides three guarantees:

- If `newpath` already exists, it will be **atomically replaced** — no concurrent process will ever observe the target path as missing<sup>[2]</sup>
- The operation cannot be interleaved with other filesystem operations (absent a system crash)
- The observable result is either the old version or the new version — never a partial/intermediate state

**Important caveat**: There may exist a transient window during which both `oldpath` and `newpath` refer to the file being renamed<sup>[2]</sup>. The atomicity guarantee ensures `newpath` never disappears during this transition, but a program opening by the old name may still succeed briefly.

#### Why the Temp File Must Be on the Same Filesystem

The `rename(2)` syscall on Linux is implemented via `do_renameat2()`, which checks that both source and destination share the same mount point<sup>[3]</sup>. If they differ, `EXDEV` (Invalid cross-device link, errno 18) is returned and the operation fails — there is no fallback to copy+delete at the kernel level<sup>[3]</sup>. The userspace `mv` command handles this by attempting `rename()` first and falling back to copy+unlink on `EXDEV`, but that fallback is **not atomic**<sup>[3]</sup>.

### 1.2 Platform-Specific Behavior

| Filesystem | rename Atomicity | Cross-Device rename | Crash Consistency | RENAME_NOREPLACE Support | Notes |
|------------|-----------------|--------------------|--------------------|--------------------------|-------|
| Linux ext4 | ✅ Same FS | ❌ `EXDEV` | ⚠️ Requires `fsync()` | Linux 3.15+<sup>[3]</sup> | `auto_da_alloc` mount option mitigates but does not eliminate zero-length risk<sup>[15]</sup> |
| Linux btrfs | ✅ Same subvolume | ❌ Cross-subvolume → `EXDEV` | ✅ COW provides full atomicity | Linux 3.17+<sup>[3]</sup> | Cross-subvolume treated as cross-device |
| Linux XFS | ✅ Same FS | ❌ `EXDEV` | ❌ Must `fsync()` | Linux 3.15+<sup>[3]</sup> | Metadata may commit before data; crash can leave garbage in file<sup>[19]</sup> |
| Linux tmpfs | ✅ Same mount | ❌ `EXDEV` | N/A (RAM-backed) | Linux 3.17+<sup>[3]</sup> | Useful for test environments |
| macOS APFS | ✅ Same volume | ❌ Cross-volume fails | ✅ Native COW semantics | `renameatx_np` with `RENAME_EXCL`<sup>[14]</sup> | `RENAME_SWAP` supports atomic file exchange |
| macOS HFS+ | ✅ Same volume | ❌ Cross-volume fails | ⚠️ Journal provides partial protection | Limited | Legacy; superseded by APFS on macOS 10.13+ |
| Windows NTFS | ⚠️ Requires `MoveFileEx` | ❌ Cross-volume fails | ⚠️ TxF deprecated | `MOVEFILE_REPLACE_EXISTING` flag | Open file handles prevent replacement |

#### Crash Consistency Deep Dive

The rename atomicity guarantee protects against concurrent process access but does **not** inherently guarantee crash safety (power failure / kernel panic). Additional measures are required<sup>[15]</sup>:

**ext4 (`data=ordered` mode, the default)**:
- The jbd2 journal records only metadata, not file data blocks.
- The `auto_da_alloc` mount option (enabled by default since Linux 2.6.30) forces pending data allocation out to disk upon `rename()`, which reduces the risk of zero-length files after crash — but does not fully eliminate partial data loss<sup>[15]</sup>.
- **Solution**: Call `fsync()` on the temporary file before `rename()`. This forces both data and metadata to stable storage, providing full crash safety on ext4.

**XFS**:
- XFS explicitly rejected adding crash-safety workarounds for rename to match ext4's `auto_da_alloc` behavior<sup>[19]</sup>.
- XFS may commit metadata (the rename operation) to disk before file data is written. If a crash occurs at an inopportune time, the renamed file may contain garbage data — whatever was previously on those disk blocks<sup>[19]</sup>.
- **This makes `fsync()` absolutely mandatory on XFS** — not calling `fsync()` means that even though rename succeeds, file contents may be corrupted after a crash.

**btrfs**:
- Copy-on-write (COW) semantics guarantee that a replace-via-rename is fully atomic even without explicit `fsync()`<sup>[15]</sup>. The old data blocks are not freed until the new metadata transaction commits.
- This is the **only mainstream Linux filesystem** that provides this guarantee without `fsync()`.

**APFS**:
- Native COW semantics similar to btrfs. Apple's `NSFileManager replaceItemAtURL` API automatically uses APFS atomic operations when available<sup>[14]</sup>.
- The `renameatx_np` syscall with `RENAME_SWAP` flag can atomically exchange two files, useful for atomic directory replacement<sup>[14]</sup>. The `RENAME_EXCL` flag returns `EEXIST` when the target exists; the two flags cannot be combined<sup>[14]</sup>.
- Best practice: still call `fsync()` for cross-platform code, even though APFS itself doesn't strictly require it.

**ScriptGuard implication**: Always call `file.sync_all()` (Rust's `fsync()` wrapper) on the temp file before `persist()` to guarantee crash safety across all target filesystems. The `tempfile` crate does **not** call `fsync()` automatically. **Omitting `fsync()` on XFS will lead to file corruption after crash**<sup>[19]</sup>.

### 1.3 Rust Ecosystem Tools

#### tempfile crate (v3.27.0, released 2026-03-11)

The de facto standard temporary file library in the Rust ecosystem, with 499M+ total downloads and 16,797 reverse dependencies on crates.io<sup>[4]</sup>.

```rust
use tempfile::NamedTempFile;
use std::io::Write;
use std::path::Path;

fn atomic_write(target: &Path, content: &[u8]) -> std::io::Result<()> {
    let dir = target.parent().expect("target must have a parent directory");
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;  // fsync before rename
    tmp.persist(target)?;        // atomic rename(2) on Unix
    Ok(())
}
```

**Key API details**:
- `NamedTempFile::new_in(dir)` — creates the temp file in the specified directory, ensuring same-filesystem placement<sup>[4]</sup>
- `persist(target)` — on Unix, calls `rename(2)` for atomic overwrite; on Windows, uses `MoveFileEx` with `MOVEFILE_REPLACE_EXISTING`<sup>[4]</sup>
- On failure, `PersistError` contains both the I/O error and the original `NamedTempFile`, allowing recovery without data loss<sup>[4]</sup>
- `TempPath::try_from_path` (added in v3.27.0) replaced the deprecated `TempPath::from_path`, improving relative→absolute path resolution to prevent accidental wrong-file deletion<sup>[4]</sup>
- **MSRV**: Rust 1.63

**Platform caveat (Windows)**: Open file handles prevent overwriting on Windows. If the target file is held open by another process, `persist()` will fail. The target must be closed first<sup>[4]</sup>.

**Platform caveat (Linux tmpfiles.d)**: systemd's `tmpfiles.d` daemon may delete temporary files that haven't been modified within 10 days, even if they are still open. For long-lived temp files, ensure timely `persist()` calls<sup>[4]</sup>.

#### atomicwrites crate (v0.4.4, last updated 2024-09-19)

A focused alternative used by Pop!_OS/COSMIC desktop<sup>[5]</sup>:

```rust
use atomicwrites::{AtomicFile, AllowOverwrite};
use std::io::Write;

let af = AtomicFile::new("/path/to/target", AllowOverwrite);
af.write(|f| f.write_all(b"new content"))?;
```

- `OverwriteBehavior` enum: `AllowOverwrite` or `DisallowOverwrite`<sup>[5]</sup>
- Callback-based API ensures temp file cleanup on error
- Internally uses the same write-to-temp+rename pattern

#### atomic-write-file crate (v0.3.0, released 2025-09-11)

A newer alternative with a `std::fs::File`-compatible API and extensive crash simulation testing<sup>[16]</sup>:

```rust
use atomic_write_file::AtomicWriteFile;
use std::io::Write;

let mut file = AtomicWriteFile::open("/path/to/target")?;
file.write_all(b"new content")?;
file.commit()?;  // explicit two-phase commit
```

- Supports Unix, Windows, and WASI (WebAssembly System Interface)
- Crash simulation test suite validates file integrity under kernel panic scenarios<sup>[16]</sup>
- MSRV: Rust 1.85

#### Crate Comparison Table

| Feature | tempfile (v3.27.0) | atomicwrites (v0.4.4) | atomic-write-file (v0.3.0) |
|---------|-------------------|----------------------|---------------------------|
| Total downloads | 499M+ | ~2M | ~4.4M |
| Last update | 2026-03-11 | 2024-09-19 | 2025-09-11 |
| Maintenance status | ✅ Actively maintained | ⚠️ Low-frequency | ✅ Actively maintained |
| fsync support | Manual (`sync_all()`) | Configurable | Built-in with `commit()` |
| Error recovery | `PersistError` preserves temp file | Auto-cleanup on error | Drop cleans up if not committed |
| Windows support | ✅ Full | ✅ Full | ✅ Full |
| WASI support | ❌ | ❌ | ✅ |
| Crash simulation tests | ❌ | ❌ | ✅<sup>[16]</sup> |
| Reverse dependencies | 16,797 | ~120 | ~80 |
| API style | Builder (NamedTempFile) | Callback (write closure) | File-like (open/write/commit) |

**Recommendation for ScriptGuard**: Use `tempfile` — the community standard with the broadest adoption, most flexible error handling, and extensive ecosystem integration. The explicit `sync_all()` + `persist()` pattern maps directly to ScriptGuard's atomic write requirements. Consider `atomic-write-file` only if crash simulation test coverage is a key validation criterion.

### 1.4 Edge Cases and Security Context

#### Permission Preservation

`rename()` preserves the source file's permission bits (mode), not the target's. When atomically replacing a file, the temp file must be set to match the original permissions before persisting:

```rust
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn atomic_write_preserve_perms(target: &Path, content: &[u8]) -> std::io::Result<()> {
    let original_perms = std::fs::metadata(target)?.permissions();
    let dir = target.parent().unwrap();
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut tmp, content)?;
    tmp.as_file().set_permissions(original_perms)?;
    tmp.as_file().sync_all()?;
    tmp.persist(target)?;
    Ok(())
}
```

For ScriptGuard, this is critical since managed scripts typically have the execute bit (`0o755`) and must retain it after restoration.

#### Ownership (uid/gid)

`rename()` does not alter file ownership. If the daemon runs as root but the target file belongs to a non-root user, `chown()` must be called on the temp file before `persist()`:

```rust
use std::os::unix::fs::fchown;

let metadata = std::fs::metadata(target)?;
let uid = std::os::unix::fs::MetadataExt::uid(&metadata);
let gid = std::os::unix::fs::MetadataExt::gid(&metadata);
fchown(tmp.as_file(), Some(uid), Some(gid))?;
```

#### Symlink Handling

`rename(2)` does not dereference symlinks — it operates on the symlink itself, not its target<sup>[2]</sup>. If a ScriptGuard-managed file is a symlink, `persist()` will replace the symlink itself with a regular file. ScriptGuard should detect symlinks before operating and decide:
- **Follow the link**: Resolve the symlink to the real path via `std::fs::canonicalize()` and atomically replace the real file
- **Replace the link**: Replace the symlink with a regular file (may break other references pointing to the original link target)

Recommended behavior: follow symlinks by default (resolve via `canonicalize()` before operating), configurable override.

#### SELinux Context Preservation

When using `rename(2)` (the syscall underlying `mv`), the file's SELinux security context is **automatically preserved** — the file retains the security label it had before the move<sup>[6]</sup>. This is favorable for ScriptGuard: after atomic replacement, the security context remains consistent.

By contrast, `cp` creates a new file that **inherits the destination directory's default context** unless `cp --preserve=context` is used<sup>[6]</sup>. Since ScriptGuard uses rename (not copy), this is not a concern.

#### AppArmor Path-Based Policies

AppArmor uses path-based policy matching. Since ScriptGuard performs same-directory rename (temp file in same dir → target file), the final path remains unchanged and AppArmor policies are unaffected. If ScriptGuard were to rename across directories, AppArmor policy review would be needed.

---

## 2. File Locking Strategies

### 2.1 flock() — BSD Advisory Locks

`flock(2)` provides whole-file advisory locking<sup>[7]</sup>:

- **Shared lock (`LOCK_SH`)**: Multiple processes may hold simultaneously; used for concurrent reads
- **Exclusive lock (`LOCK_EX`)**: Only one process may hold; used for exclusive writes
- **Non-blocking (`LOCK_NB`)**: Combined with `LOCK_SH` or `LOCK_EX`; returns `EWOULDBLOCK` immediately if lock unavailable

**Semantic characteristics**<sup>[7][8]</sup>:
- Lock is associated with the **open file description** (kernel-internal struct), not the inode
- `fork()`: child inherits lock — parent and child share the same lock via shared file description<sup>[8]</sup>
- `dup()`/`dup2()`: duplicated file descriptors share the same lock (same file description)<sup>[8]</sup>
- Closing the **last** file descriptor referencing a file description releases the lock
- NFS: works on Linux kernel 2.6.12+ (emulated via NLM), but behavior can be inconsistent<sup>[8]</sup>

**Lock upgrade race condition**: Upgrading a `flock()` shared lock to exclusive requires releasing the shared lock first, then acquiring exclusive. During this gap, another process may acquire the lock. On macOS, this race window is documented to be wider than on Linux<sup>[8]</sup>.

### 2.2 POSIX fcntl Advisory Locks

`fcntl()` with `F_SETLK` / `F_SETLKW` / `F_GETLK` provides byte-range advisory locking<sup>[9]</sup>:

- Can lock arbitrary byte ranges within a file (including ranges beyond current EOF)
- Lock is associated with **process ID + inode**, not file descriptor
- **Critical hazard**: Closing **any** file descriptor pointing to the same inode releases **all** `fcntl` locks held by that process on that inode — even from unrelated code paths or library calls<sup>[9]</sup>
- Supports atomic upgrade from shared to exclusive (without release/re-acquire race)<sup>[9]</sup>
- POSIX-standardized, guaranteed available on all POSIX systems
- Works on NFS via NLM (Network Lock Manager) protocol<sup>[9]</sup>

### 2.3 Mandatory Locks (Linux)

Linux historically supported mandatory locking via `mount -o mand` plus setting the file's setgid bit without group-execute. These locks enforce locking at the VFS layer, blocking `read()`/`write()` for non-lock-holders<sup>[7]</sup>.

**Why mandatory locks are unsuitable**:
- **Performance penalty**: Every `read()` and `write()` syscall must check the lock table<sup>[7]</sup>
- **Bypassable**: Can be circumvented via `truncate()` or memory-mapped I/O<sup>[7]</sup>
- **Deprecated**: Linux kernel 5.15+ disables mandatory locking by default; the feature is slated for removal<sup>[7]</sup>
- **Not portable**: macOS/BSD do not support mandatory locks in the Linux sense

**Conclusion**: ScriptGuard **must not use** mandatory locks.

### 2.4 flock vs fcntl — Detailed Comparison

| Characteristic | flock() | fcntl() F_SETLK |
|----------------|---------|-----------------|
| Lock granularity | Whole file only | Arbitrary byte ranges |
| Lock identity | Open file description | Process + inode<sup>[9]</sup> |
| POSIX standardized | ❌ (BSD origin) | ✅ (POSIX.1) |
| fork() behavior | Child shares lock (same file description) | Child does **not** inherit<sup>[9]</sup> |
| close() behavior | Released when last fd of file description is closed | Released when **any** fd to that inode is closed<sup>[9]</sup> |
| Upgrade shared→exclusive | ⚠️ Must release then re-acquire (race window)<sup>[8]</sup> | ✅ Atomic upgrade<sup>[9]</sup> |
| NFS support | Linux 2.6.12+ (emulated) | Via NLM protocol |
| macOS interaction | Interacts with `fcntl`/`lockf` locks<sup>[8]</sup> | Interacts with `flock` locks<sup>[8]</sup> |
| Linux interaction | Independent of `fcntl` locks<sup>[8]</sup> | Independent of `flock` locks<sup>[8]</sup> |
| Best suited for | Simple whole-file mutex | Database-style record locking |

**Critical cross-platform difference**: On **Linux**, `flock()` and `fcntl()` operate on completely independent lock tables — a process can hold an exclusive `flock()` lock while another holds an exclusive `fcntl()` lock on the same file<sup>[8]</sup>. On **macOS and FreeBSD**, all three mechanisms (`flock`, `lockf`, `fcntl`) share a single lock table and interact with each other<sup>[8]</sup>. Additionally, Linux's `lockf()` is simply a wrapper around `fcntl()`, while on BSD systems it is an independent implementation<sup>[8]</sup>.

**ScriptGuard implication**: Use `flock()`-based locking exclusively. Since ScriptGuard only needs whole-file locking and targets Linux + macOS, `flock()` semantics are sufficient. The codebase must **never** mix `flock` and `fcntl` calls, as the cross-platform interaction semantics differ.

### 2.5 Does ScriptGuard Need File Locking?

**Core question**: Is atomic rename sufficient, or are file locks still needed?

**Analysis**:

| Scenario | Atomic rename only | Atomic rename + advisory lock |
|----------|--------------------|-------------------------------|
| External tool reads script during restore | ✅ Safe — sees old or new version | ✅ Safe — waits for lock, then sees new version |
| Two ScriptGuard instances restore same file | ⚠️ Last rename wins (may lose a version) | ✅ Safe — exclusive lock serializes operations |
| External tool modifies same file during restore | ⚠️ Race condition — ScriptGuard's rename may overwrite external edit | ⚠️ Only cooperative tools protected (advisory locks are cooperative) |
| File modified during hash computation | ⚠️ Inconsistent read → wrong hash | ✅ Shared lock prevents concurrent writes |

**Conclusion**: For ScriptGuard's primary scenario (single-instance daemon restoring scripts overwritten by upstream), atomic rename **is sufficient** to guarantee external readers never see an incomplete file. Advisory locks serve as a **defensive supplement** for:
1. Multi-instance protection (e.g., user accidentally starts two daemons)
2. Consistent reads during hash computation
3. Coordination with other cooperative tools that also use advisory locks

### 2.6 Rust Ecosystem Tools

#### Rust Standard Library (Rust 1.89+) — Primary Recommendation

The `File::lock()` family of methods was stabilized in Rust 1.89, based on tracking issue rust-lang/rust#130994<sup>[10]</sup>:

```rust
use std::fs::File;
use std::io;

let file = File::open("target.sh")?;

file.lock()?;            // blocking exclusive lock (flock LOCK_EX)
file.lock_shared()?;     // blocking shared lock (flock LOCK_SH)
file.try_lock()?;        // non-blocking exclusive lock
file.try_lock_shared()?; // non-blocking shared lock
file.unlock()?;          // explicit release
```

The `try_lock()` and `try_lock_shared()` methods return `Result<(), TryLockError>`, where `TryLockError` is an enum distinguishing "lock is held by another process" from actual I/O errors<sup>[10]</sup>:

```rust
use std::fs::File;
use std::io::TryLockError;

match file.try_lock() {
    Ok(()) => { /* lock acquired */ }
    Err(TryLockError::WouldBlock) => { /* lock held by another process */ }
    Err(TryLockError::Error(e)) => { /* actual I/O error */ }
}
```

**Platform backends**: `flock(2)` on Unix/macOS, `LockFileEx` on Windows<sup>[10]</sup>.

#### Third-Party Crate Comparison

| Crate | Version | Status | Backend | Downloads | Highlights |
|-------|---------|--------|---------|-----------|------------|
| **std::fs::File** | Rust 1.89+ | Official | `flock(2)` / `LockFileEx` | N/A | Zero dependencies, future-proof |
| **fs2** | 0.4.3 | ⚠️ Unmaintained (last update 2018) | `flock(2)` / `LockFileEx` | 55M+ | Historically popular; `allocate()`, `duplicate()` extras |
| **fd-lock** | 4.0.4 (2025-03-10) | ✅ Active | `flock(2)` / `LockFileEx` | 34M+<sup>[11]</sup> | RwLock-style API with `read()` and `write()` guards |
| **advisory-lock** | latest | ✅ Active | platform-native | — | `AdvisoryFileLock` with `Exclusive`/`Shared` modes |
| **file-lock** | 2.1.11 | Low-frequency | `fcntl(2)` / `windows-sys` | — | Supports byte-range locks via `fcntl` |

**Recommendation**: Use `std::fs::File::lock()` (Rust 1.89+) as the primary locking mechanism. This aligns with ScriptGuard's minimum-dependency philosophy. If backward compatibility with Rust < 1.89 is ever needed, `fd-lock` (v4.0.4, 34M+ downloads, actively maintained<sup>[11]</sup>) provides a near-identical API.

### 2.7 ScriptGuard Locking Strategy

#### When to Lock

| Operation | Lock Type | Rationale |
|-----------|-----------|-----------|
| Reading script to compute hash | Shared lock | Allow concurrent reads by monitoring threads and external processes |
| Restoring/writing script | Exclusive lock | Prevent any reader from observing an incomplete file |
| Reading/writing backup object store | Exclusive lock | Backup store mutations must be serialized |
| Reading backup object for restore | Shared lock | Multiple concurrent restore reads are safe |

#### What to Lock

Lock the **target script file** itself, not a separate sidecar lock file. Advantages:
- Semantically direct: the lock protects exactly the resource it refers to
- Lifecycle-coupled: if the file is deleted, the lock naturally disappears
- Cooperative: third-party tools that also use advisory locking will correctly coordinate

For the backup object store, lock a dedicated `store.lock` sentinel file rather than individual objects (objects are immutable once written, so no per-object locking is needed).

#### Deadlock Prevention

ScriptGuard's locking design must prevent deadlocks through these mechanisms:

1. **Fixed lock ordering**: When multiple files must be locked (e.g., during batch restore), sort by canonical path lexicographically and acquire in order<sup>[7]</sup>
2. **Timeout with exponential backoff**: Use `try_lock()` with bounded retries instead of indefinite blocking
3. **Single-file granularity**: Process restores one file at a time by default, eliminating multi-lock scenarios in the common case

```rust
use std::fs::File;
use std::io;
use std::time::Duration;
use std::thread;

fn acquire_lock_with_retry(file: &File, max_retries: u32) -> io::Result<()> {
    for attempt in 0..max_retries {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(ref e) if matches!(e.kind(), io::ErrorKind::WouldBlock) => {
                let backoff = Duration::from_millis(50 * 2u64.pow(attempt.min(6)));
                thread::sleep(backoff);
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!("failed to acquire lock after {} retries", max_retries),
    ))
}
```

Maximum backoff: 50ms × 2^6 = 3.2 seconds per attempt. With `max_retries = 10`, total worst-case wait is approximately 6.35 seconds — reasonable for a daemon that can retry on the next monitoring cycle.

---

## 3. Integrity Hashing

### 3.1 SHA-256

**Security properties**<sup>[12]</sup>:
- Output size: 256 bits (32 bytes)
- Collision resistance: 128-bit security level (birthday bound)
- Preimage resistance: 256-bit security level
- Second preimage resistance: 256-bit security level
- Extensively audited; NIST FIPS 180-4 certified; required by many compliance frameworks (FIPS 140-2/3, PCI-DSS, HIPAA)

**Performance characteristics**<sup>[12]</sup>:
- Software-only (no hardware acceleration): ~500–800 MB/s
- With SHA-NI instructions (Intel Goldmont+, AMD Zen): 2.1–3.2 GB/s
  - AMD Ryzen 9 7950X: ~2.8–3.2 GB/s<sup>[12]</sup>
  - Apple M3 Pro: ~2.1 GB/s<sup>[12]</sup>
  - AWS Graviton3 (ARM Neoverse): ~1.8 GB/s<sup>[12]</sup>
- ARM/RISC-V without SHA extensions: ~300–500 MB/s<sup>[12]</sup>
- Inherently sequential Merkle-Damgård structure; cannot leverage multi-core parallelism
- Latency: ~200 CPU cycles for a 64-byte input block<sup>[12]</sup>

**Rust crate**: `sha2` (part of the RustCrypto project). Mature, well-audited, widely used.

### 3.2 BLAKE3

**Security properties**<sup>[13]</sup>:
- Output size: 256 bits by default (extensible-output function / XOF: can produce arbitrary-length output)
- Based on BLAKE2s (which was a SHA-3 finalist), with additional security margin from the Bao tree structure
- Can serve as PRF (pseudorandom function), MAC (message authentication code), KDF (key derivation function), and XOF
- Ongoing security analysis; not yet NIST/FIPS certified

**Performance characteristics**<sup>[12][13]</sup>:
- Single-threaded with AVX2 (x86-64): ~8.4 GB/s<sup>[12]</sup>
- Multi-threaded with rayon (16 cores, AVX2): ~92 GB/s<sup>[12]</sup> — nearly linear scaling due to tree hash structure
- Small data latency: ~50 CPU cycles for 64-byte input (~4x faster than SHA-256)<sup>[12]</sup>
- ARM/RISC-V without specialized instructions: 3–4 GB/s (vs SHA-256's 300–500 MB/s: ~8–10x advantage)<sup>[12]</sup>
- SIMD utilization: BLAKE3 processes four independent compression states in 256-bit registers simultaneously; SHA-256's 32-bit words leave modern SIMD registers mostly idle<sup>[12]</sup>

**SIMD platform support** (`blake3` crate v1.8.3)<sup>[13]</sup>:
- x86/x86-64: SSE2, SSE4.1, AVX2, AVX-512 — runtime feature detection (no compile-time flags needed)
- ARM: NEON (via `neon` feature flag)
- WebAssembly: WASM SIMD (via `wasm32_simd` feature flag)

**Cargo feature flags**<sup>[13]</sup>:
| Feature | Description | Default |
|---------|-------------|---------|
| `std` | Standard library support | ✅ Yes |
| `rayon` | Parallel hashing via `update_rayon()` | ❌ No |
| `mmap` | Memory-mapped I/O via `update_mmap()` / `update_mmap_rayon()` | ❌ No |
| `zeroize` | Secure memory clearing (zeroize on drop) | ❌ No |
| `serde` | Serialize/deserialize `Hash` type | ❌ No |
| `traits-preview` | RustCrypto `digest` trait compatibility | ❌ No |
| `neon` | ARM NEON SIMD acceleration | ❌ No |

### 3.3 Performance Comparison

| Metric | SHA-256 | BLAKE3 | BLAKE3 Advantage |
|--------|---------|--------|------------------|
| Single-threaded throughput (x86, AVX2/SHA-NI) | 2.8–3.2 GB/s | 8.4 GB/s | ~3x<sup>[12]</sup> |
| Multi-threaded throughput (16 cores) | 3.2 GB/s (cannot parallelize) | 92 GB/s | ~29x<sup>[12]</sup> |
| Small data latency (64 bytes) | ~200 cycles | ~50 cycles | ~4x<sup>[12]</sup> |
| ARM throughput (no HW acceleration) | ~300–500 MB/s | 3–4 GB/s | ~8–10x<sup>[12]</sup> |
| Rust crate maturity | `sha2` (RustCrypto, widely used) | `blake3` v1.8.3 (official, 107M+ downloads) | Both production-ready |
| FIPS/compliance certification | ✅ NIST FIPS 180-4 | ❌ Not certified | SHA-256 required for compliance |
| Parallelizable (multi-core) | ❌ Sequential | ✅ Tree structure | BLAKE3 only |
| XOF (extensible output) | ❌ Fixed 256-bit | ✅ Arbitrary length | BLAKE3 only |

#### Estimated Hash Time for ScriptGuard's Typical File Sizes

| File Size | SHA-256 (3 GB/s) | BLAKE3 single-thread (8.4 GB/s) | BLAKE3 multi-thread (92 GB/s) |
|-----------|-------------------|--------------------------------|-------------------------------|
| 1 KB | ~0.3 µs | ~0.1 µs | N/A (overhead exceeds benefit) |
| 10 KB | ~3.3 µs | ~1.2 µs | N/A |
| 100 KB | ~33 µs | ~12 µs | ~1.1 µs |
| 1 MB | ~333 µs | ~119 µs | ~11 µs |
| 10 MB | ~3.3 ms | ~1.2 ms | ~109 µs |

For the typical script files managed by ScriptGuard (1 KB – 100 KB), both algorithms have absolute times in the microsecond range, so the difference will not be a bottleneck. BLAKE3's advantage accumulates in high-frequency monitoring loops.

### 3.4 Use Cases in ScriptGuard

| Use Case | Recommended Algorithm | Rationale |
|----------|----------------------|-----------|
| File change detection (monitoring loop) | BLAKE3 | Computed frequently on every file event; 3–10x speed advantage matters |
| Backup integrity verification | BLAKE3 | May involve many files; multi-threaded `update_rayon()` scales linearly |
| Detecting unauthorized modifications | BLAKE3 | 256-bit security strength is more than sufficient for file integrity |
| Content-addressable storage object keys | BLAKE3 | Hash is computed on every store/retrieve; speed directly impacts latency |
| Compliance-mandated environments | SHA-256 | FIPS 140-2/3 requires NIST-approved algorithms |

**Recommended BLAKE3 usage patterns for ScriptGuard**:

```rust
use blake3;
use std::path::Path;
use std::io;

/// Hash a small file (< ~64 KB) by reading entirely into memory
fn hash_file_small(path: &Path) -> io::Result<blake3::Hash> {
    let content = std::fs::read(path)?;
    Ok(blake3::hash(&content))
}

/// Hash a large file with streaming I/O (bounded memory)
fn hash_file_streaming(path: &Path) -> io::Result<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    let mut file = std::fs::File::open(path)?;
    let mut buf = [0u8; 65536]; // 64 KB buffer
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

/// Hash a large file with rayon parallelism (requires `rayon` feature)
fn hash_file_parallel(path: &Path) -> io::Result<blake3::Hash> {
    let file = std::fs::File::open(path)?;
    let mmap = unsafe { memmap2::Mmap::map(&file)? };
    let mut hasher = blake3::Hasher::new();
    hasher.update_rayon(&mmap);
    Ok(hasher.finalize())
}
```

**Recommendation**: ScriptGuard should **default to BLAKE3** (`blake3` crate with `rayon` and `mmap` features) for all hashing operations. The only exception is environments with FIPS compliance requirements, where SHA-256 should be used as a fallback. The configuration should expose a `hash_algorithm` setting with `blake3` as default.

---

## 4. Version Management Strategies

### 4.1 Timestamp-Based Snapshots

Each backup creates a timestamped copy of the file:

```
backups/
  usr_local_bin_script_a.sh/
    2026-03-31T10:00:00Z.bak
    2026-03-31T11:30:00Z.bak
  usr_local_bin_script_b.sh/
    2026-03-31T10:00:00Z.bak
```

| Advantages | Disadvantages |
|-----------|---------------|
| Trivial to implement (~20 lines of code) | Duplicate storage for unchanged content |
| Human-readable naming convention | Storage cost grows linearly with backup count |
| No index/database required | No built-in integrity verification mechanism |
| Easy to find versions by time | Filename length limits on some filesystems (255 bytes) |
| Straightforward cleanup (delete by age/count) | No way to detect bit-rot in stored backups |

### 4.2 Content-Addressable Store (CAS)

A Git-like object model where file content is stored by its cryptographic hash. Identical content is stored exactly once<sup>[17]</sup>.

```
store/
  objects/
    ab/cd1234...  (blob: raw file content)
    ef/gh5678...  (blob: another version)
  refs/
    script_a.sh → [hash1, hash2, ...]  (ordered version list)
```

**Key design insights from Git and modern backup tools** (Kopia, Cloudstic)<sup>[17][18]</sup>:
- **Immutable objects**: Once written, an object blob is never modified — only new objects are added. This provides natural crash safety: an interrupted write cannot corrupt existing data<sup>[18]</sup>.
- **Natural deduplication**: Identical content produces the same hash, so storing two copies of the same script version costs zero additional space.
- **Integrity is verification**: Reading an object and re-hashing it immediately detects corruption (hash mismatch = bit-rot or tampering).
- **Merkle tree structure**: Objects can reference other objects by hash, forming a directed acyclic graph (DAG) for efficient structural sharing between snapshots<sup>[17]</sup>.

| Advantages | Disadvantages |
|-----------|---------------|
| Natural deduplication saves storage | Higher implementation complexity |
| Built-in integrity verification (hash = address) | Requires metadata index alongside object store |
| Immutable objects ⇒ crash-safe writes | Garbage collection needed for orphaned objects |
| Scales well to many versions of many files | Not human-browsable without tooling |
| Corruption self-detectable | Hash computation adds latency on store/retrieve |

### 4.3 Hybrid Approach (Recommended for ScriptGuard)

Combines content-addressable storage for deduplication and integrity with timestamp-enriched manifests for human navigability.

**Design**:

```
$SCRIPTGUARD_DATA/
  store/
    objects/
      ab/
        abcd1234ef567890...    # Content blob, named by BLAKE3 hash
      cd/
        cdef9876ab543210...
  manifests/
    <path-hash>.json           # Version manifest per managed file
    index.json                 # path-hash → actual filesystem path mapping
  config.toml                  # ScriptGuard runtime configuration
```

**Version manifest format** (per managed file):

```json
{
  "path": "/usr/local/bin/script_a.sh",
  "current_custom_hash": "abcd1234ef567890abcd1234ef567890abcd1234ef567890abcd1234ef567890",
  "versions": [
    {
      "hash": "abcd1234ef567890abcd1234ef567890abcd1234ef567890abcd1234ef567890",
      "timestamp": "2026-03-31T10:00:00Z",
      "type": "custom",
      "event": "restore",
      "size_bytes": 4096,
      "permissions": "0755",
      "uid": 1000,
      "gid": 1000
    },
    {
      "hash": "efgh5678efgh5678efgh5678efgh5678efgh5678efgh5678efgh5678efgh5678",
      "timestamp": "2026-03-31T08:00:00Z",
      "type": "upstream",
      "event": "detected_change",
      "size_bytes": 3800,
      "permissions": "0755",
      "uid": 0,
      "gid": 0
    }
  ],
  "max_versions": 50
}
```

**Manifest fields explained**:
- `type`: `"custom"` (user's modified version) or `"upstream"` (original from package manager/installer)
- `event`: What triggered this version entry (`"detected_change"`, `"restore"`, `"manual_backup"`)
- `permissions`, `uid`, `gid`: Preserved for faithful restoration
- `max_versions`: Per-file configurable retention limit; oldest entries pruned first

### 4.4 Strategy Comparison

| Dimension | Timestamp Snapshots | Content-Addressable (CAS) | Hybrid (CAS + Manifests) |
|-----------|--------------------|-----------------------------|--------------------------|
| Implementation complexity | ★☆☆ Low (~50 LoC) | ★★★ High (~500 LoC) | ★★☆ Medium (~300 LoC) |
| Storage efficiency | ★☆☆ Poor (full copies) | ★★★ Excellent (dedup) | ★★★ Excellent (dedup) |
| Integrity verification | ★☆☆ None built-in | ★★★ Hash is verification | ★★★ Hash is verification |
| Human readability | ★★★ Direct browsing | ★☆☆ Opaque without tools | ★★☆ Readable via manifests |
| Corruption detection | ★☆☆ None | ★★★ Automatic on read | ★★★ Automatic on read |
| Cleanup/retention policy | ★★★ Simple (by age/count) | ★☆☆ Requires GC phase | ★★☆ Manifest-driven pruning + optional GC |
| Crash safety of store itself | ★★☆ Partial | ★★★ Immutable objects | ★★★ Immutable objects |
| Metadata richness | ★☆☆ Timestamp only | ★☆☆ Hash only | ★★★ Full metadata per version |

### 4.5 Storage Layout Design for ScriptGuard

```
~/.local/share/scriptguard/              # XDG Base Directory compliant
├── store/
│   └── objects/                          # Content-addressable blob storage
│       ├── ab/                           # First 2 hex chars of BLAKE3 hash (bucket)
│       │   └── abcd1234ef567890...       # Full 64-char hex hash as filename
│       └── cd/
│           └── cdef987654321abc...
├── manifests/                            # Version manifests (one per managed file)
│   ├── a1b2c3d4.json                     # BLAKE3(canonical_path) truncated to 8 hex chars
│   └── index.json                        # Maps path-hash → absolute filesystem path
├── locks/
│   └── store.lock                        # Advisory lock for store-wide mutations
├── config.toml                           # Daemon configuration
└── scriptguard.log                       # Structured operation log
```

**Design rationale**:

1. **Object bucketing** (2-char prefix): Mirrors Git's `.git/objects/` layout. Limits directory entries per bucket to ~1/256 of total objects, avoiding filesystem performance degradation on ext4 (which uses HTree indexing but still slows beyond ~10K entries per directory)<sup>[17]</sup>.

2. **Path-hash manifest naming**: Using `BLAKE3(canonical_path)` truncated to 8 hex chars avoids special characters (`/`, spaces) in filenames while maintaining deterministic lookup. The `index.json` provides the reverse mapping.

3. **Immutable objects**: Once an object blob is written, it is never modified. This means:
   - No locking needed for object reads
   - Interrupted writes leave no corrupt objects (partial file + no rename = invisible)
   - Integrity verification is a simple re-hash check

4. **Manifest-driven retention**: The `max_versions` field in each manifest controls how many versions are retained. When exceeded, the oldest entry is removed from the manifest, and a periodic GC pass can remove orphaned objects (objects not referenced by any manifest).

5. **XDG compliance**: `~/.local/share/scriptguard/` follows the XDG Base Directory Specification. Respecting `$XDG_DATA_HOME` if set.

#### Object Store Write Procedure (Atomic)

```rust
fn store_object(store_dir: &Path, content: &[u8]) -> io::Result<blake3::Hash> {
    let hash = blake3::hash(content);
    let hex = hash.to_hex();
    let bucket = &hex.as_str()[..2];
    let object_path = store_dir.join("objects").join(bucket).join(hex.as_str());

    if object_path.exists() {
        return Ok(hash); // dedup: content already stored
    }

    std::fs::create_dir_all(object_path.parent().unwrap())?;
    let mut tmp = tempfile::NamedTempFile::new_in(object_path.parent().unwrap())?;
    std::io::Write::write_all(&mut tmp, content)?;
    tmp.as_file().sync_all()?;
    tmp.persist(&object_path)?;
    Ok(hash)
}
```

---

## 5. ScriptGuard Recommended Architecture

### 5.1 Integrated Restore Workflow

```
File Change Detected (inotify/kqueue event)
    │
    ▼
[1] Compute BLAKE3 hash of current file content
    │
    ▼
[2] Compare with known hash → if unchanged, ignore (debounce)
    │
    ▼
[3] Acquire EXCLUSIVE lock on target file (try_lock + backoff)
    │
    ▼
[4] Read upstream new file content, store in CAS (atomic write)
    │
    ▼
[5] Record upstream version in manifest (type: "upstream")
    │
    ▼
[6] Read custom version content from CAS by current_custom_hash
    │
    ▼
[7] Create NamedTempFile in same directory as target
    │
    ▼
[8] Write custom content → set permissions/ownership → fsync()
    │
    ▼
[9] persist() → atomic rename replacement
    │
    ▼
[10] Update manifest (record restore event)
    │
    ▼
[11] Release lock
    │
    ▼
[12] Emit notification (log + optional WebSocket/SSE event)
```

### 5.2 Technology Selection Summary

| Component | Selection | Version | Rationale |
|-----------|-----------|---------|-----------|
| Atomic file writes | `tempfile` | v3.27.0 | Community standard (499M+ downloads), robust `PersistError` recovery<sup>[4]</sup> |
| File locking | `std::fs::File::lock()` | Rust 1.89+ | Zero-dependency, official stdlib, `flock(2)` backend<sup>[10]</sup> |
| Integrity hashing | `blake3` | v1.8.3 | 3–10x faster than SHA-256, native Rust, parallel support<sup>[12][13]</sup> |
| Version storage | Hybrid CAS + manifests | — | Deduplication + integrity + human-readable metadata |
| Manifest format | JSON (`serde_json`) | — | Human-readable, excellent Rust serde ecosystem |
| Memory-mapped I/O | `memmap2` | latest | For efficient large-file hashing with `blake3::update_mmap()` |

### 5.3 Suggested Cargo.toml Dependencies

```toml
[dependencies]
tempfile = "3"
blake3 = { version = "1.8", features = ["rayon", "mmap"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
memmap2 = "0.9"
# Note: File locking uses std::fs::File::lock() — no external crate needed (Rust 1.89+)

[dev-dependencies]
proptest = "1"     # Property-based testing for atomic write edge cases
assert_fs = "1"    # Filesystem assertion helpers for testing
```

### 5.4 Verification Code Snippet

The following is a minimal integration test verifying atomic write + hash integrity on the current platform:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn atomic_write_preserves_integrity() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("test_script.sh");

        let content = b"#!/bin/bash\necho 'hello world'\n";
        std::fs::write(&target, b"original content").unwrap();

        // Atomic write
        let mut tmp = NamedTempFile::new_in(dir.path()).unwrap();
        tmp.write_all(content).unwrap();
        tmp.as_file().sync_all().unwrap();
        tmp.persist(&target).unwrap();

        // Verify content integrity via BLAKE3
        let stored = std::fs::read(&target).unwrap();
        assert_eq!(stored, content);
        let expected_hash = blake3::hash(content);
        let actual_hash = blake3::hash(&stored);
        assert_eq!(expected_hash, actual_hash);
    }
}
```

---

## 6. References

| # | Source | URL / Citation | Description |
|---|--------|----------------|-------------|
| [1] | POSIX.1-2017, `rename()` specification | IEEE Std 1003.1-2017 | *"This specification requires that the action of the function be atomic."* |
| [2] | `rename(2)` Linux man page | https://man7.org/linux/man-pages/man2/rename.2.html | rename syscall behavior, atomicity guarantees, EXDEV error |
| [3] | `rename(2)` Arch Linux man page; Unix StackExchange | https://man.archlinux.org/man/rename.2 | Cross-device EXDEV behavior, RENAME_NOREPLACE filesystem support timeline |
| [4] | crates.io: `tempfile` v3.27.0 | https://crates.io/crates/tempfile | Rust temporary file library; `NamedTempFile::persist()` for atomic replacement |
| [5] | crates.io: `atomicwrites` v0.4.4 | https://crates.io/crates/atomicwrites | Atomic file writing with callback API; used by Pop!_OS COSMIC |
| [6] | Red Hat SELinux User's and Administrator's Guide §4.10 | https://docs.redhat.com/en/documentation/red_hat_enterprise_linux/7/html/selinux_users_and_administrators_guide/sect-security-enhanced_linux-working_with_selinux-maintaining_selinux_labels_ | SELinux context preservation: `mv` preserves, `cp` inherits destination context |
| [7] | `flock(2)` Linux man page | https://man7.org/linux/man-pages/man2/flock.2.html | Advisory lock semantics, mandatory lock deprecation |
| [8] | allenap.me: "`flock(2)` behaviour on macOS and Linux"; nerdondon: "flock vs fcntl" | https://allenap.me/posts/flock-behaviour ; https://www.nerdondon.com/posts/2021-10-17-flock-vs-fcntl/ | flock vs fcntl semantic differences, cross-platform interaction behavior |
| [9] | `fcntl(2)` Linux man page; StackOverflow: "flock vs lockf" | https://man7.org/linux/man-pages/man2/fcntl.2.html | POSIX advisory lock semantics, byte-range locking, close-any-fd hazard |
| [10] | rust-lang/rust#130994: "Tracking Issue for File lock API" | https://github.com/rust-lang/rust/issues/130994 | `File::lock()`, `try_lock()`, `TryLockError` stabilization (Rust 1.89) |
| [11] | crates.io: `fd-lock` v4.0.4 | https://crates.io/crates/fd-lock | Cross-platform advisory file locking; RwLock-style API; 34M+ downloads |
| [12] | DevToolsPro: "SHA-256 Alternatives 2025: BLAKE3 vs SHA-3 vs xxHash3"; SSOJet: "SHA-256 vs BLAKE3" | https://devtoolspro.org/articles/sha256-alternatives-faster-hash-functions-2025/ ; https://ssojet.com/compare-hashing-algorithms/sha-256-vs-blake3 | Performance benchmark data: throughput, latency, multi-core scaling |
| [13] | crates.io: `blake3` v1.8.3; BLAKE3-team/BLAKE3 repository | https://docs.rs/blake3/latest/blake3 ; https://github.com/BLAKE3-team/BLAKE3 | Official BLAKE3 Rust implementation (107M+ downloads), feature flags, SIMD support |
| [14] | Apple Developer: `renameatx_np`; Sparkle project issue #1416 | https://keith.github.io/xcode-man-pages/rename.2.html ; https://github.com/sparkle-project/Sparkle/issues/1416 | APFS atomic file exchange, `RENAME_SWAP`/`RENAME_EXCL` flags |
| [15] | LWN.net: "Ensuring data reaches disk"; ext4 wiki: delayed allocation | https://lwn.net/Articles/457667/ | ext4 crash consistency, `auto_da_alloc`, fsync requirements for rename safety |
| [16] | crates.io: `atomic-write-file` v0.3.0 | https://crates.io/crates/atomic-write-file | Atomic file writes with crash simulation tests; supports Unix/Windows/WASI |
| [17] | Medium (Loïc Hureaux): "The Anatomy of Modern Incremental Backups"; Leonardo Benicio: "Merkle Trees and CAS" | https://medium.com/@loichrn/the-anatomy-of-modern-incremental-backups-f76bd3e155e5 ; https://blog.lbenicio.dev/blog/merkle-trees-and-contentaddressable-storage/ | Content-addressable storage design, chunking strategies, Merkle tree structure |
| [18] | Kopia Architecture Documentation; Cloudstic CLI Storage Model | https://kopia.io/docs/advanced/architecture ; https://mintlify.com/Cloudstic/cli/advanced/storage-model | CAS backup system architecture, immutable objects, crash safety properties |
| [19] | Ubuntu Launchpad Bug #37435; Unix StackExchange: "Which filesystems require fsync()?" | https://bugs.launchpad.net/ubuntu/+source/linux-source-2.6.15/+bug/37435 ; https://unix.stackexchange.com/questions/464382/ | XFS rename crash consistency gap, metadata committed before data risk |

---

*Last updated: 2026-03-31T18:00:00+08:00*
