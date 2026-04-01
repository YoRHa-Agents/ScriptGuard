# 文件安全与完整性调研报告 (File Safety & Integrity Research)

> **项目**: ScriptGuard — Rust 守护进程，监控托管脚本文件并在上游更新覆盖时自动恢复自定义修改  
> **核心约束**: 所有文件操作必须是原子的 — 恢复过程中任何外部读取都不能看到不完整/损坏的文件  
> **调研日期**: 2026-03-31

---

## 目录

0. [摘要](#0-摘要)
1. [原子文件替换策略](#1-原子文件替换策略)
2. [文件锁定策略](#2-文件锁定策略)
3. [完整性哈希](#3-完整性哈希)
4. [版本管理策略](#4-版本管理策略)
5. [ScriptGuard 推荐方案](#5-scriptguard-推荐方案)
6. [参考文献](#6-参考文献)

---

## 0. 摘要

ScriptGuard 作为文件守护 daemon，其核心操作 — 文件恢复 — 必须满足**原子性** (atomicity)、**完整性** (integrity) 和**可回滚性** (rollback capability) 三项要求。本调研对四个关键技术领域进行了深入分析：

| 领域 | 选型结论 | 核心依据 |
|------|---------|---------|
| 原子文件替换 (Atomic File Replacement) | `tempfile` crate 的 `NamedTempFile::persist()` | 社区标准（4.99 亿+下载，16,797 反向依赖），write-to-temp + `fsync()` + `rename(2)` 模式提供跨平台原子性保证<sup>[4]</sup> |
| 文件锁定 (File Locking) | `std::fs::File::lock()` (Rust 1.89+) | 零依赖的标准库方案，基于 `flock(2)` 后端；原子 rename 提供主要安全保证，建议锁作为补充协调机制<sup>[10]</sup> |
| 完整性校验 (Integrity Hashing) | BLAKE3（`blake3` crate v1.8.3） | 单线程吞吐比 SHA-256 快 3–10 倍，支持多线程并行；256 位安全强度满足文件完整性检测需求<sup>[12][13]</sup> |
| 版本管理 (Version Management) | 混合方案：内容寻址存储 (CAS) + 带时间戳的版本清单 (manifest) | 兼具 CAS 的去重/完整性优势和时间戳快照的人类可读性；不可变对象天然崩溃安全<sup>[17][18]</sup> |

**关键发现**：

1. **原子 rename 是充分的主要保护机制**：POSIX `rename(2)` 在同一文件系统上保证原子性<sup>[1]</sup>。对于 ScriptGuard 的场景（单文件恢复），atomic rename 已经消除了"读到不完整文件"的风险 — 文件锁定是对多工具协作场景的额外保护层，而非必需品。
2. **`fsync()` 不可省略**：ext4 和 XFS 不保证 rename 的崩溃一致性 (crash consistency)，必须在 `rename()` 前调用 `fsync()`<sup>[15][19]</sup>。btrfs 和 APFS 的 COW 语义可豁免此要求，但为跨平台一致性仍建议统一执行。
3. **BLAKE3 全面优于 SHA-256**：在 ScriptGuard 的非合规 (non-compliance) 场景下，BLAKE3 在所有指标上均优于 SHA-256 — 更快（3–10x）、可并行、支持可扩展输出 (XOF)<sup>[12]</sup>。仅 FIPS 合规环境需回退到 SHA-256。

---

## 1. 原子文件替换策略

### 1.1 write-to-temp + rename 模式

这是实现原子文件更新的经典 UNIX 模式，分为三个阶段：

1. 将新内容写入与目标文件位于**同一文件系统**上的临时文件
2. 调用 `fsync()` 将数据从内核页缓存刷入持久化存储
3. 使用 `rename()` 原子替换目标文件

**POSIX rename 原子性保证**：POSIX.1-2017 标准明确要求 `rename()` 操作是原子的。标准原文指出：*"This specification requires that the action of the function be atomic."*<sup>[1]</sup> 这提供了三项保证：

- 如果 `newpath` 已存在，它会被**原子替换** — 任何并发进程都不会观察到目标路径缺失<sup>[2]</sup>
- 操作不会被其他文件系统操作交错执行（假设不发生系统崩溃）
- 可观察到的结果要么是旧版本，要么是新版本 — 绝不会出现部分/中间状态

**重要注意事项**：在操作过程中可能存在一个瞬态窗口，`oldpath` 和 `newpath` 同时指向被重命名的文件<sup>[2]</sup>。原子性保证确保 `newpath` 在此过渡期间不会消失，但通过旧名称打开文件的程序可能仍会短暂成功。

#### 为何临时文件必须在同一文件系统上

Linux 上的 `rename(2)` 系统调用通过 `do_renameat2()` 实现，该函数会检查源路径和目标路径是否位于同一挂载点<sup>[3]</sup>。如果不一致，则返回 `EXDEV`（无效的跨设备链接，errno 18）并失败 — 内核层面不会自动回退到复制+删除<sup>[3]</sup>。用户空间的 `mv` 命令会先尝试 `rename()`，在收到 `EXDEV` 后回退到复制+删除，但该回退操作**不是原子的**<sup>[3]</sup>。

### 1.2 平台特定行为

| 文件系统 | rename 原子性 | 跨设备 rename | 崩溃一致性 | RENAME_NOREPLACE 支持 | 备注 |
|----------|--------------|--------------|-----------|----------------------|------|
| Linux ext4 | ✅ 同一文件系统 | ❌ 返回 `EXDEV` | ⚠️ 需要 `fsync()` | Linux 3.15+<sup>[3]</sup> | `auto_da_alloc` 挂载选项可缓解但不能完全消除零长度文件风险<sup>[15]</sup> |
| Linux btrfs | ✅ 同一子卷 | ❌ 跨子卷 → `EXDEV` | ✅ COW 提供完整原子性 | Linux 3.17+<sup>[3]</sup> | 跨子卷视为跨设备 |
| Linux XFS | ✅ 同一文件系统 | ❌ 返回 `EXDEV` | ❌ 必须 `fsync()` | Linux 3.15+<sup>[3]</sup> | 元数据可先于数据落盘；崩溃后目标文件可能含垃圾数据<sup>[19]</sup> |
| Linux tmpfs | ✅ 同一挂载点 | ❌ 返回 `EXDEV` | 不适用（内存文件系统） | Linux 3.17+<sup>[3]</sup> | 适用于测试环境 |
| macOS APFS | ✅ 同一卷 | ❌ 跨卷失败 | ✅ 原生 COW 语义 | `renameatx_np` 的 `RENAME_EXCL`<sup>[14]</sup> | `RENAME_SWAP` 支持原子文件交换 |
| macOS HFS+ | ✅ 同一卷 | ❌ 跨卷失败 | ⚠️ 日志提供部分保护 | 有限支持 | 传统文件系统，macOS 10.13+ 后逐步被 APFS 取代 |
| Windows NTFS | ⚠️ 需要 `MoveFileEx` | ❌ 跨卷失败 | ⚠️ TxF 已弃用 | `MOVEFILE_REPLACE_EXISTING` 标志 | 打开的文件句柄会阻止替换 |

#### 崩溃一致性 (Crash Consistency) 深入分析

rename 原子性保证的是并发进程访问的一致性，但**不**天然保证崩溃安全性（掉电/内核崩溃）。需要额外措施<sup>[15]</sup>：

**ext4（`data=ordered` 模式，默认配置）**：
- jbd2 日志仅记录元数据，不记录文件数据块。
- `auto_da_alloc` 挂载选项（Linux 2.6.30 起默认启用）会在 `rename()` 时强制将待分配的数据块写出到磁盘，降低崩溃后出现零长度文件的风险 — 但不能完全消除部分数据丢失<sup>[15]</sup>。
- **解决方案**：在 `rename()` 前对临时文件调用 `fsync()`。这会将数据和元数据都强制刷入稳定存储，在 ext4 上实现完整的崩溃安全性。

**XFS**：
- XFS 明确拒绝为 rename 操作添加类似 ext4 `auto_da_alloc` 的崩溃安全保护<sup>[19]</sup>。
- XFS 可能先将元数据（rename 操作）提交到磁盘，而文件数据尚未写出。若此时发生崩溃，renamed 文件可能包含垃圾数据（之前位于那些磁盘块上的旧数据）<sup>[19]</sup>。
- **这使得 `fsync()` 对 XFS 而言是绝对必须的** — 不调用 `fsync()` 意味着即使 rename 成功，崩溃后文件内容也可能损坏。

**btrfs**：
- 写时复制 (COW) 语义保证通过 rename 替换文件是完全原子的，即使不显式调用 `fsync()` 也是如此<sup>[15]</sup>。旧数据块在新元数据事务提交前不会被释放。
- 这是**唯一**一个无需 `fsync()` 即可提供此保证的主流 Linux 文件系统。

**APFS**：
- 原生 COW 语义与 btrfs 类似。Apple 的 `NSFileManager replaceItemAtURL` API 在 APFS 可用时自动使用原子操作<sup>[14]</sup>。
- `renameatx_np` 系统调用配合 `RENAME_SWAP` 标志可以原子地交换两个文件，适用于原子目录替换<sup>[14]</sup>。`RENAME_EXCL` 标志在目标已存在时返回 `EEXIST`，两者不可同时使用<sup>[14]</sup>。
- 最佳实践：为了跨平台代码一致性，即使 APFS 本身不严格要求，仍建议调用 `fsync()`。

**对 ScriptGuard 的影响**：始终在 `persist()` 前对临时文件调用 `file.sync_all()`（Rust 的 `fsync()` 封装），以保证在所有目标文件系统上的崩溃安全性。`tempfile` crate **不会**自动调用 `fsync()`。**XFS 上不调用 `fsync()` 将导致崩溃后文件损坏**<sup>[19]</sup>。

### 1.3 Rust 生态工具

#### tempfile crate（v3.27.0，发布于 2026-03-11）

Rust 生态中事实上的标准临时文件库，crates.io 累计下载量超过 4.99 亿次，有 16,797 个反向依赖<sup>[4]</sup>。

```rust
use tempfile::NamedTempFile;
use std::io::Write;
use std::path::Path;

fn atomic_write(target: &Path, content: &[u8]) -> std::io::Result<()> {
    let dir = target.parent().expect("目标路径必须有父目录");
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;  // rename 前执行 fsync
    tmp.persist(target)?;        // Unix 上执行 rename(2) 原子操作
    Ok(())
}
```

**核心 API 细节**：
- `NamedTempFile::new_in(dir)` — 在指定目录创建临时文件，确保与目标同一文件系统<sup>[4]</sup>
- `persist(target)` — Unix 上调用 `rename(2)` 实现原子覆盖；Windows 上使用 `MoveFileEx` 配合 `MOVEFILE_REPLACE_EXISTING` 标志<sup>[4]</sup>
- 失败时，`PersistError` 同时包含 I/O 错误和原始 `NamedTempFile`，允许在不丢失数据的情况下恢复<sup>[4]</sup>
- `TempPath::try_from_path`（v3.27.0 新增）取代了已弃用的 `TempPath::from_path`，改进了相对→绝对路径转换，防止意外删除错误文件<sup>[4]</sup>
- **最低 Rust 版本 (MSRV)**：1.63

**平台注意事项（Windows）**：Windows 上打开的文件句柄会阻止覆盖。如果目标文件被其他进程占用，`persist()` 会失败。目标文件必须先被关闭<sup>[4]</sup>。

**平台注意事项（Linux tmpfiles.d）**：systemd 的 `tmpfiles.d` 守护进程可能会删除超过 10 天未修改的临时文件，即使文件仍处于打开状态。对于长期存在的临时文件，应确保及时调用 `persist()`<sup>[4]</sup>。

#### atomicwrites crate（v0.4.4，最后更新 2024-09-19）

一个专注的替代方案，被 Pop!_OS/COSMIC 桌面环境使用<sup>[5]</sup>：

```rust
use atomicwrites::{AtomicFile, AllowOverwrite};
use std::io::Write;

let af = AtomicFile::new("/path/to/target", AllowOverwrite);
af.write(|f| f.write_all(b"new content"))?;
```

- `OverwriteBehavior` 枚举：`AllowOverwrite` 或 `DisallowOverwrite`<sup>[5]</sup>
- 基于回调的 API 确保出错时自动清理临时文件
- 内部使用相同的 write-to-temp + rename 模式

#### atomic-write-file crate（v0.3.0，发布于 2025-09-11）

较新的替代方案，提供与 `std::fs::File` 兼容的 API，配备完善的崩溃模拟测试<sup>[16]</sup>：

```rust
use atomic_write_file::AtomicWriteFile;
use std::io::Write;

let mut file = AtomicWriteFile::open("/path/to/target")?;
file.write_all(b"new content")?;
file.commit()?;  // 显式两阶段提交
```

- 支持 Unix、Windows 和 WASI（WebAssembly 系统接口）
- 崩溃模拟测试套件验证内核崩溃场景下的文件完整性<sup>[16]</sup>
- MSRV：Rust 1.85

#### Crate 对比表

| 特性 | tempfile (v3.27.0) | atomicwrites (v0.4.4) | atomic-write-file (v0.3.0) |
|------|-------------------|----------------------|---------------------------|
| 总下载量 | 4.99 亿+ | ~200 万 | ~440 万 |
| 最后更新 | 2026-03-11 | 2024-09-19 | 2025-09-11 |
| 维护状态 | ✅ 活跃维护 | ⚠️ 低频更新 | ✅ 活跃维护 |
| fsync 支持 | 手动调用 (`sync_all()`) | 可配置 | 内建于 `commit()` |
| 错误恢复 | `PersistError` 保留临时文件引用 | 出错时自动清理 | 未 commit 时 Drop 自动清理 |
| Windows 支持 | ✅ 完整 | ✅ 完整 | ✅ 完整 |
| WASI 支持 | ❌ | ❌ | ✅ |
| 崩溃模拟测试 | ❌ | ❌ | ✅<sup>[16]</sup> |
| 反向依赖数 | 16,797 | ~120 | ~80 |
| API 风格 | 构建器 (NamedTempFile) | 回调 (write 闭包) | 类文件 (open/write/commit) |

**对 ScriptGuard 的推荐**：使用 `tempfile` — 社区标准，拥有最广泛的采用度、最灵活的错误处理和丰富的生态集成。显式的 `sync_all()` + `persist()` 模式直接对应 ScriptGuard 的原子写入需求。仅在崩溃模拟测试覆盖率是关键验证标准时，才考虑 `atomic-write-file`。

### 1.4 边缘情况与安全上下文

#### 权限保留 (Permission Preservation)

`rename()` 保留的是源文件（临时文件）的权限位 (mode)，而非目标文件的。在原子替换文件时，必须在 persist 前将临时文件的权限设置为与原始文件一致：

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

对 ScriptGuard 而言这一点至关重要，因为被管理的脚本通常具有执行位（`0o755`），恢复后必须保留。

#### 所有权 (uid/gid)

`rename()` 不会改变文件所有权。如果守护进程以 root 运行但目标文件属于非 root 用户，必须在 `persist()` 前对临时文件调用 `chown()`：

```rust
use std::os::unix::fs::fchown;

let metadata = std::fs::metadata(target)?;
let uid = std::os::unix::fs::MetadataExt::uid(&metadata);
let gid = std::os::unix::fs::MetadataExt::gid(&metadata);
fchown(tmp.as_file(), Some(uid), Some(gid))?;
```

#### 符号链接处理 (Symlink Handling)

`rename(2)` 不解引用 (dereference) 符号链接 — 它操作的是符号链接本身，而非它所指向的目标<sup>[2]</sup>。如果 ScriptGuard 管理的文件是符号链接，`persist()` 会替换符号链接本身为一个普通文件。ScriptGuard 应在操作前检测符号链接并决策：
- **跟随链接**：解析符号链接到真实路径后对真实文件执行原子替换
- **替换链接**：直接替换符号链接为普通文件（可能导致指向原始链接目标的其他引用断裂）

推荐行为：默认跟随符号链接（使用 `std::fs::canonicalize()` 解析后操作），可在配置中覆盖。

#### SELinux 上下文保留

使用 `rename(2)`（即 `mv` 命令底层的系统调用）时，文件的 SELinux 安全上下文会**自动保留** — 文件在移动后仍保留原有的安全标签<sup>[6]</sup>。这对 ScriptGuard 是有利的：原子替换后安全上下文保持一致。

相比之下，`cp` 创建的新文件会**继承目标目录的默认上下文**，除非使用 `cp --preserve=context`<sup>[6]</sup>。由于 ScriptGuard 使用 rename（而非 copy），因此不存在此问题。

#### AppArmor 基于路径的策略

AppArmor 使用基于路径的策略匹配。由于 ScriptGuard 执行的是同目录内的 rename（同目录临时文件 → 目标文件），最终路径不变，AppArmor 策略不受影响。如果 ScriptGuard 需要跨目录 rename，则需要审查 AppArmor 策略配置。

---

## 2. 文件锁定策略

### 2.1 flock() — BSD 建议锁 (Advisory Lock)

`flock(2)` 提供整文件级别的建议锁定<sup>[7]</sup>：

- **共享锁 (`LOCK_SH`)**：多个进程可以同时持有；用于并发读取
- **排他锁 (`LOCK_EX`)**：同一时刻只有一个进程可以持有；用于独占写入
- **非阻塞 (`LOCK_NB`)**：与 `LOCK_SH` 或 `LOCK_EX` 组合使用；无法获取时立即返回 `EWOULDBLOCK`

**语义特性**<sup>[7][8]</sup>：
- 锁关联到**打开文件描述 (open file description)**（内核内部结构），不是 inode
- `fork()`：子进程继承锁 — 父子进程通过共享的文件描述共用同一把锁<sup>[8]</sup>
- `dup()`/`dup2()`：复制的文件描述符共享同一把锁（同一文件描述）<sup>[8]</sup>
- 关闭引用同一文件描述的**最后一个**文件描述符时释放锁
- NFS：Linux 内核 2.6.12+ 支持（通过 NLM 模拟），但行为可能不一致<sup>[8]</sup>

**锁升级竞态条件**：将 `flock()` 的共享锁升级为排他锁，需要先释放共享锁再获取排他锁。在这个间隙中，其他进程可能抢占锁。在 macOS 上，这个竞态窗口被记录为比 Linux 更宽<sup>[8]</sup>。

### 2.2 POSIX fcntl 建议锁

`fcntl()` 配合 `F_SETLK` / `F_SETLKW` / `F_GETLK` 提供字节范围建议锁定<sup>[9]</sup>：

- 可以锁定文件内任意字节范围（包括超出当前 EOF 的范围）
- 锁关联到**进程 ID + inode**，不是文件描述符
- **关键危险**：关闭指向同一 inode 的**任何一个**文件描述符都会释放该进程在该 inode 上持有的**所有** `fcntl` 锁 — 即使是不相关的代码路径或库调用<sup>[9]</sup>
- 支持从共享锁到排他锁的原子升级（无需释放/重新获取的竞态窗口）<sup>[9]</sup>
- POSIX 标准化，所有 POSIX 系统保证可用
- 通过 NLM (Network Lock Manager) 协议在 NFS 上工作<sup>[9]</sup>

### 2.3 强制锁 (Mandatory Locks)（Linux）

Linux 历史上通过 `mount -o mand` 加设置文件 setgid 位（无 group-execute）来支持强制锁。强制锁在 VFS 层强制执行，会阻塞非锁持有者的 `read()`/`write()`<sup>[7]</sup>。

**强制锁不适用的原因**：
- **性能损耗**：每次 `read()` 和 `write()` 系统调用都需要检查锁表<sup>[7]</sup>
- **可被绕过**：可通过 `truncate()` 或内存映射 I/O 规避<sup>[7]</sup>
- **已弃用**：Linux 内核 5.15+ 默认禁用强制锁；该功能计划在未来版本移除<sup>[7]</sup>
- **不可移植**：macOS/BSD 不支持 Linux 意义上的强制锁

**结论**：ScriptGuard **不得使用**强制锁。

### 2.4 flock vs fcntl — 详细对比

| 特性 | flock() | fcntl() F_SETLK |
|------|---------|-----------------|
| 锁粒度 | 仅整文件 | 任意字节范围 |
| 锁标识 | 打开文件描述 (open file description) | 进程 + inode<sup>[9]</sup> |
| POSIX 标准化 | ❌（BSD 起源） | ✅（POSIX.1） |
| fork() 行为 | 子进程共享锁（同一文件描述） | 子进程**不**继承<sup>[9]</sup> |
| close() 行为 | 关闭文件描述的最后一个 fd 时释放 | 关闭该 inode 的**任意一个** fd 时释放<sup>[9]</sup> |
| 共享→排他升级 | ⚠️ 需释放后重新获取（存在竞态窗口）<sup>[8]</sup> | ✅ 原子升级<sup>[9]</sup> |
| NFS 支持 | Linux 2.6.12+（模拟） | 通过 NLM 协议 |
| macOS 交互 | 与 `fcntl`/`lockf` 锁互相交互<sup>[8]</sup> | 与 `flock` 锁互相交互<sup>[8]</sup> |
| Linux 交互 | 与 `fcntl` 锁完全独立<sup>[8]</sup> | 与 `flock` 锁完全独立<sup>[8]</sup> |
| 适用场景 | 简单的整文件互斥 | 数据库式记录级锁定 |

**关键跨平台差异**：在 **Linux** 上，`flock()` 和 `fcntl()` 运行在完全独立的锁表上 — 一个进程可以持有排他 `flock()` 锁的同时，另一个进程持有同一文件的排他 `fcntl()` 锁<sup>[8]</sup>。在 **macOS 和 FreeBSD** 上，三种机制（`flock`、`lockf`、`fcntl`）共享单一锁表并相互交互<sup>[8]</sup>。此外，Linux 的 `lockf()` 仅是 `fcntl()` 的封装，而在 BSD 系统上是独立实现<sup>[8]</sup>。

**对 ScriptGuard 的影响**：统一使用基于 `flock()` 的锁定。由于 ScriptGuard 仅需整文件锁定且目标平台为 Linux + macOS，`flock()` 语义完全满足需求。代码中**绝不**能混用 `flock` 和 `fcntl` 调用，因为跨平台的交互语义不同。

### 2.5 ScriptGuard 是否需要文件锁？

**核心问题**：原子 rename 是否已经足够，还是仍需要文件锁？

**分析**：

| 场景 | 仅原子 rename | 原子 rename + 建议锁 |
|------|-------------|-------------------|
| 外部工具在恢复期间读取脚本 | ✅ 安全 — 要么读到旧版本，要么读到新版本 | ✅ 安全 — 等锁释放后读到新版本 |
| 两个 ScriptGuard 实例同时恢复同一文件 | ⚠️ 最后一个 rename 胜出（可能丢失版本） | ✅ 安全 — 排他锁串行化操作 |
| ScriptGuard 恢复期间外部工具也在修改同一文件 | ⚠️ 竞态条件 — ScriptGuard 的 rename 可能覆盖外部修改 | ⚠️ 仅协作工具受保护（建议锁是协作式的） |
| 哈希计算期间文件被修改 | ⚠️ 读到不一致状态 → 错误哈希 | ✅ 共享锁阻止并发写入 |

**结论**：对于 ScriptGuard 的主要场景（单实例守护进程恢复被上游覆盖的脚本），原子 rename **已经足够**保证外部读取者不会看到不完整文件。建议锁作为**防御性补充**用于以下场景：
1. 多实例运行（如用户误启动两个守护进程）
2. 哈希计算期间的一致性读取
3. 与其他同样使用建议锁的协作工具协调

### 2.6 Rust 生态工具

#### Rust 标准库 (Rust 1.89+) — 首选推荐

`File::lock()` 系列方法在 Rust 1.89 中稳定化，基于跟踪 issue rust-lang/rust#130994<sup>[10]</sup>：

```rust
use std::fs::File;
use std::io;

let file = File::open("target.sh")?;

file.lock()?;            // 阻塞式排他锁 (flock LOCK_EX)
file.lock_shared()?;     // 阻塞式共享锁 (flock LOCK_SH)
file.try_lock()?;        // 非阻塞式排他锁
file.try_lock_shared()?; // 非阻塞式共享锁
file.unlock()?;          // 显式释放
```

`try_lock()` 和 `try_lock_shared()` 返回 `Result<(), TryLockError>`，其中 `TryLockError` 是枚举类型，区分"锁被其他进程持有"和实际 I/O 错误<sup>[10]</sup>：

```rust
use std::fs::File;
use std::io::TryLockError;

match file.try_lock() {
    Ok(()) => { /* 成功获取锁 */ }
    Err(TryLockError::WouldBlock) => { /* 锁被其他进程持有 */ }
    Err(TryLockError::Error(e)) => { /* 实际 I/O 错误 */ }
}
```

**平台后端**：Unix/macOS 上使用 `flock(2)`，Windows 上使用 `LockFileEx`<sup>[10]</sup>。

#### 第三方 crate 对比

| Crate | 版本 | 维护状态 | 底层实现 | 下载量 | 特色 |
|-------|------|---------|---------|--------|------|
| **std::fs::File** | Rust 1.89+ | Rust 官方 | `flock(2)` / `LockFileEx` | N/A | 零依赖，面向未来 |
| **fs2** | 0.4.3 | ⚠️ 停止维护（最后更新 2018） | `flock(2)` / `LockFileEx` | 5500 万+ | 历史上流行；额外提供 `allocate()`、`duplicate()` |
| **fd-lock** | 4.0.4 (2025-03-10) | ✅ 活跃维护 | `flock(2)` / `LockFileEx` | 3400 万+<sup>[11]</sup> | RwLock 风格 API，提供 `read()` 和 `write()` 守卫 |
| **advisory-lock** | 最新 | ✅ 活跃维护 | 平台原生 | — | `AdvisoryFileLock`，支持 `Exclusive`/`Shared` 模式 |
| **file-lock** | 2.1.11 | 低频更新 | `fcntl(2)` / `windows-sys` | — | 支持通过 `fcntl` 的字节范围锁 |

**推荐**：使用 `std::fs::File::lock()`（Rust 1.89+）作为主要锁定机制。这与 ScriptGuard 的最小依赖原则一致。如果需要兼容 Rust < 1.89，`fd-lock`（v4.0.4，3400 万+下载量，活跃维护<sup>[11]</sup>）提供近乎相同的 API。

### 2.7 ScriptGuard 锁定策略

#### 何时加锁

| 操作 | 锁类型 | 理由 |
|------|--------|------|
| 读取脚本计算哈希 | 共享锁 | 允许监控线程和外部进程并发读取 |
| 恢复/写入脚本 | 排他锁 | 防止任何读取者看到不完整的文件 |
| 读写备份对象存储 | 排他锁 | 备份存储的变更操作必须串行化 |
| 读取备份对象用于恢复 | 共享锁 | 多个并发恢复读取是安全的 |

#### 锁定目标

对**目标脚本文件**本身加锁，而非使用独立的旁路锁文件。优点：
- 语义直接：锁保护的正是它所引用的资源
- 生命周期耦合：如果文件被删除，锁自然消失
- 可协作：同样使用建议锁的第三方工具能够正确协调

对于备份对象存储，锁定一个专用的 `store.lock` 哨兵文件，而非单个对象（对象一旦写入即不可变，无需逐对象锁定）。

#### 死锁预防

ScriptGuard 的锁定设计通过以下机制防止死锁：

1. **固定锁定顺序**：当需要锁定多个文件时（如批量恢复），按规范路径的字典序排列并依次获取<sup>[7]</sup>
2. **指数退避超时**：使用 `try_lock()` 配合有限重试次数，而非无限期阻塞
3. **单文件粒度**：默认每次只处理一个文件的恢复，消除常规场景下的多锁需求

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
        format!("在 {} 次重试后仍无法获取锁", max_retries),
    ))
}
```

最大退避时间：50ms × 2^6 = 3.2 秒。设 `max_retries = 10`，最坏情况下总等待时间约 6.35 秒 — 对于可以在下一个监控周期重试的守护进程来说是合理的。

---

## 3. 完整性哈希

### 3.1 SHA-256

**安全属性**<sup>[12]</sup>：
- 输出长度：256 位（32 字节）
- 抗碰撞性 (Collision Resistance)：128 位安全强度（生日攻击界限）
- 抗原像攻击 (Preimage Resistance)：256 位安全强度
- 抗第二原像攻击 (Second Preimage Resistance)：256 位安全强度
- 经过广泛审计；NIST FIPS 180-4 认证；被多个合规框架要求（FIPS 140-2/3、PCI-DSS、HIPAA）

**性能特征**<sup>[12]</sup>：
- 纯软件（无硬件加速）：~500–800 MB/s
- 有 SHA-NI 指令（Intel Goldmont+、AMD Zen）：2.1–3.2 GB/s
  - AMD Ryzen 9 7950X：~2.8–3.2 GB/s<sup>[12]</sup>
  - Apple M3 Pro：~2.1 GB/s<sup>[12]</sup>
  - AWS Graviton3 (ARM Neoverse)：~1.8 GB/s<sup>[12]</sup>
- ARM/RISC-V 无 SHA 扩展：~300–500 MB/s<sup>[12]</sup>
- 固有的 Merkle-Damgård 串行结构；无法利用多核并行
- 延迟：64 字节输入块约需 ~200 个 CPU 周期<sup>[12]</sup>

**Rust crate**：`sha2`（RustCrypto 项目的一部分）。成熟、经过充分审计、广泛使用。

### 3.2 BLAKE3

**安全属性**<sup>[13]</sup>：
- 输出长度：默认 256 位（可扩展输出函数 / XOF：可产生任意长度输出）
- 基于 BLAKE2s（SHA-3 决赛候选者之一）改进，Bao 树结构提供额外安全裕度
- 可用作 PRF（伪随机函数）、MAC（消息认证码）、KDF（密钥派生函数）和 XOF
- 安全性分析持续进行中；尚未获得 NIST/FIPS 认证

**性能特征**<sup>[12][13]</sup>：
- 单线程 AVX2 (x86-64)：~8.4 GB/s<sup>[12]</sup>
- 多线程 rayon（16 核，AVX2）：~92 GB/s<sup>[12]</sup> — 得益于树形哈希结构，几乎线性扩展
- 小数据延迟：64 字节输入约 ~50 个 CPU 周期（比 SHA-256 快约 4 倍）<sup>[12]</sup>
- ARM/RISC-V 无专用指令：3–4 GB/s（对比 SHA-256 的 300–500 MB/s：约 8–10 倍优势）<sup>[12]</sup>
- SIMD 利用率：BLAKE3 在 256 位寄存器中同时处理四个独立的压缩状态；SHA-256 的 32 位字导致现代 SIMD 寄存器大部分空闲<sup>[12]</sup>

**SIMD 平台支持**（`blake3` crate v1.8.3）<sup>[13]</sup>：
- x86/x86-64：SSE2、SSE4.1、AVX2、AVX-512 — 运行时特性检测（无需编译时标志）
- ARM：NEON（通过 `neon` feature flag）
- WebAssembly：WASM SIMD（通过 `wasm32_simd` feature flag）

**Cargo feature flag 一览**<sup>[13]</sup>：
| Feature | 描述 | 默认启用 |
|---------|------|---------|
| `std` | 标准库支持 | ✅ 是 |
| `rayon` | 通过 `update_rayon()` 进行并行哈希 | ❌ 否 |
| `mmap` | 通过 `update_mmap()` / `update_mmap_rayon()` 使用内存映射 I/O | ❌ 否 |
| `zeroize` | 安全内存清除（drop 时归零） | ❌ 否 |
| `serde` | 序列化/反序列化 `Hash` 类型 | ❌ 否 |
| `traits-preview` | RustCrypto `digest` trait 兼容 | ❌ 否 |
| `neon` | ARM NEON SIMD 加速 | ❌ 否 |

### 3.3 性能对比

| 指标 | SHA-256 | BLAKE3 | BLAKE3 优势 |
|------|---------|--------|-------------|
| 单线程吞吐量 (x86, AVX2/SHA-NI) | 2.8–3.2 GB/s | 8.4 GB/s | ~3x<sup>[12]</sup> |
| 多线程吞吐量 (16 核) | 3.2 GB/s（无法并行化） | 92 GB/s | ~29x<sup>[12]</sup> |
| 小数据延迟 (64 字节) | ~200 周期 | ~50 周期 | ~4x<sup>[12]</sup> |
| ARM 吞吐量（无硬件加速） | ~300–500 MB/s | 3–4 GB/s | ~8–10x<sup>[12]</sup> |
| Rust crate 成熟度 | `sha2`（RustCrypto，广泛使用） | `blake3` v1.8.3（官方，1.07 亿+下载） | 均已生产就绪 |
| FIPS/合规认证 | ✅ NIST FIPS 180-4 | ❌ 未认证 | 合规场景需 SHA-256 |
| 可并行化（多核） | ❌ 串行 | ✅ 树结构 | 仅 BLAKE3 |
| XOF（可扩展输出） | ❌ 固定 256 位 | ✅ 任意长度 | 仅 BLAKE3 |

#### ScriptGuard 典型文件大小的预估哈希耗时

| 文件大小 | SHA-256 (3 GB/s) | BLAKE3 单线程 (8.4 GB/s) | BLAKE3 多线程 (92 GB/s) |
|----------|------------------|-------------------------|------------------------|
| 1 KB | ~0.3 µs | ~0.1 µs | 不适用（开销大于收益） |
| 10 KB | ~3.3 µs | ~1.2 µs | 不适用 |
| 100 KB | ~33 µs | ~12 µs | ~1.1 µs |
| 1 MB | ~333 µs | ~119 µs | ~11 µs |
| 10 MB | ~3.3 ms | ~1.2 ms | ~109 µs |

对于 ScriptGuard 管理的典型脚本文件（1 KB – 100 KB），两种算法的绝对耗时都在微秒级别，差异不会成为瓶颈。BLAKE3 的优势在高频监控循环中累积显现。

### 3.4 ScriptGuard 中的应用场景

| 使用场景 | 推荐算法 | 理由 |
|----------|---------|------|
| 文件变更检测（监控循环） | BLAKE3 | 每次文件事件都需计算；3–10x 的速度优势至关重要 |
| 备份完整性验证 | BLAKE3 | 可能涉及大量文件；多线程 `update_rayon()` 线性扩展 |
| 检测未授权修改 | BLAKE3 | 256 位安全强度对文件完整性而言绰绰有余 |
| 内容寻址存储对象键 | BLAKE3 | 每次存取都需计算哈希；速度直接影响延迟 |
| 合规要求的环境 | SHA-256 | FIPS 140-2/3 要求使用 NIST 批准的算法 |

**ScriptGuard 推荐的 BLAKE3 使用模式**：

```rust
use blake3;
use std::path::Path;
use std::io;

/// 小文件哈希（< ~64 KB）：全量读入内存
fn hash_file_small(path: &Path) -> io::Result<blake3::Hash> {
    let content = std::fs::read(path)?;
    Ok(blake3::hash(&content))
}

/// 大文件流式哈希（内存占用有限）
fn hash_file_streaming(path: &Path) -> io::Result<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    let mut file = std::fs::File::open(path)?;
    let mut buf = [0u8; 65536]; // 64 KB 缓冲区
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

/// 大文件并行哈希（需启用 `rayon` feature）
fn hash_file_parallel(path: &Path) -> io::Result<blake3::Hash> {
    let file = std::fs::File::open(path)?;
    let mmap = unsafe { memmap2::Mmap::map(&file)? };
    let mut hasher = blake3::Hasher::new();
    hasher.update_rayon(&mmap);
    Ok(hasher.finalize())
}
```

**推荐**：ScriptGuard 应**默认使用 BLAKE3**（`blake3` crate 配合 `rayon` 和 `mmap` feature），用于所有哈希操作。唯一例外是有 FIPS 合规要求的环境，应使用 SHA-256 作为后备选项。配置文件应暴露 `hash_algorithm` 设置项，默认值为 `blake3`。

---

## 4. 版本管理策略

### 4.1 基于时间戳的快照 (Timestamp-Based Snapshots)

每次备份创建以时间戳命名的文件副本：

```
backups/
  usr_local_bin_script_a.sh/
    2026-03-31T10:00:00Z.bak
    2026-03-31T11:30:00Z.bak
  usr_local_bin_script_b.sh/
    2026-03-31T10:00:00Z.bak
```

| 优点 | 缺点 |
|------|------|
| 实现极简（约 20 行代码） | 未变更的内容重复存储 |
| 人类可读的命名约定 | 存储成本随备份数量线性增长 |
| 无需索引/数据库 | 无内建完整性验证机制 |
| 便于按时间查找版本 | 部分文件系统有文件名长度限制（255 字节） |
| 清理策略简单（按时间/数量删除） | 无法检测存储备份的比特腐蚀 (bit-rot) |

### 4.2 内容寻址存储 (Content-Addressable Store, CAS)

类似 Git 的对象模型：文件内容通过其加密哈希存储，相同内容仅存一份<sup>[17]</sup>。

```
store/
  objects/
    ab/cd1234...  (blob: 原始文件内容)
    ef/gh5678...  (blob: 另一个版本)
  refs/
    script_a.sh → [hash1, hash2, ...]  (有序版本列表)
```

**来自 Git 和现代备份工具（Kopia、Cloudstic）的关键设计洞察**<sup>[17][18]</sup>：
- **不可变对象 (Immutable Objects)**：一旦写入，对象 blob 永远不会被修改 — 只会添加新对象。这提供了天然的崩溃安全性：中断的写入不会损坏已有数据<sup>[18]</sup>。
- **天然去重 (Natural Deduplication)**：相同内容产生相同哈希，因此存储同一脚本版本的两份副本不消耗额外空间。
- **完整性即验证**：读取对象并重新计算哈希可立即检测到损坏（哈希不匹配 = 比特腐蚀或篡改）。
- **Merkle 树结构**：对象可以通过哈希引用其他对象，形成有向无环图 (DAG)，实现快照之间的高效结构共享<sup>[17]</sup>。

| 优点 | 缺点 |
|------|------|
| 天然去重节省存储 | 实现复杂度更高 |
| 内建完整性验证（哈希 = 地址） | 需要在对象存储旁维护元数据索引 |
| 不可变对象 ⇒ 崩溃安全的写入 | 孤立对象需要垃圾回收 (GC) |
| 适合管理大量文件的大量版本 | 无工具辅助时不便人工浏览 |
| 损坏可自动检测 | 存取时的哈希计算增加延迟 |

### 4.3 混合方案（ScriptGuard 推荐）

将内容寻址存储（用于去重和完整性）与带时间戳的清单（用于人类可读性）相结合。

**设计方案**：

```
$SCRIPTGUARD_DATA/
  store/
    objects/
      ab/
        abcd1234ef567890...    # 以 BLAKE3 哈希命名的内容 blob
      cd/
        cdef9876ab543210...
  manifests/
    <path-hash>.json           # 每个被管理文件的版本清单
    index.json                 # path-hash → 实际文件系统路径的映射
  config.toml                  # ScriptGuard 运行时配置
```

**版本清单 (manifest) 格式**（每个被管理文件一个）：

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

**清单字段说明**：
- `type`：`"custom"`（用户修改的版本）或 `"upstream"`（来自包管理器/安装器的原始版本）
- `event`：触发此版本条目的事件（`"detected_change"`、`"restore"`、`"manual_backup"`）
- `permissions`、`uid`、`gid`：保留用于忠实恢复
- `max_versions`：按文件可配置的保留限制；超出时最旧条目优先清除

### 4.4 策略对比

| 维度 | 时间戳快照 | 内容寻址 (CAS) | 混合方案 (CAS + 清单) |
|------|-----------|---------------|----------------------|
| 实现复杂度 | ★☆☆ 低（~50 行代码） | ★★★ 高（~500 行代码） | ★★☆ 中（~300 行代码） |
| 存储效率 | ★☆☆ 差（完整副本） | ★★★ 优（去重） | ★★★ 优（去重） |
| 完整性验证 | ★☆☆ 无内建 | ★★★ 哈希即验证 | ★★★ 哈希即验证 |
| 人类可读性 | ★★★ 可直接浏览 | ★☆☆ 无工具不可读 | ★★☆ 通过清单可读 |
| 损坏检测 | ★☆☆ 无 | ★★★ 读取时自动检测 | ★★★ 读取时自动检测 |
| 清理/保留策略 | ★★★ 简单（按时间/数量） | ★☆☆ 需要 GC 阶段 | ★★☆ 清单驱动清理 + 可选 GC |
| 存储本身的崩溃安全性 | ★★☆ 部分 | ★★★ 不可变对象 | ★★★ 不可变对象 |
| 元数据丰富度 | ★☆☆ 仅时间戳 | ★☆☆ 仅哈希 | ★★★ 每版本完整元数据 |

### 4.5 ScriptGuard 存储布局设计

```
~/.local/share/scriptguard/              # 符合 XDG Base Directory 规范
├── store/
│   └── objects/                          # 内容寻址 blob 存储
│       ├── ab/                           # BLAKE3 哈希前 2 个十六进制字符（分桶）
│       │   └── abcd1234ef567890...       # 完整 64 字符十六进制哈希作为文件名
│       └── cd/
│           └── cdef987654321abc...
├── manifests/                            # 版本清单（每个被管理文件一个）
│   ├── a1b2c3d4.json                     # BLAKE3(规范路径) 截取前 8 个十六进制字符
│   └── index.json                        # path-hash → 绝对文件系统路径的映射
├── locks/
│   └── store.lock                        # 用于存储级变更的建议锁
├── config.toml                           # 守护进程配置
└── scriptguard.log                       # 结构化操作日志
```

**设计要点**：

1. **对象分桶**（2 字符前缀）：借鉴 Git `.git/objects/` 的布局。将每个桶内的目录条目限制在总对象数的 ~1/256，避免 ext4 上的文件系统性能退化（ext4 使用 HTree 索引，但在单目录超过 ~10K 条目时仍会变慢）<sup>[17]</sup>。

2. **路径哈希清单命名**：使用 `BLAKE3(规范路径)` 截取前 8 个十六进制字符，避免文件名中出现特殊字符（`/`、空格）。`index.json` 提供反向映射。

3. **不可变对象**：对象 blob 一旦写入即不再修改。这意味着：
   - 读取对象无需加锁
   - 中断的写入不会留下损坏的对象（部分文件 + 未 rename = 不可见）
   - 完整性验证只需简单地重新计算哈希

4. **清单驱动的保留策略**：每个清单中的 `max_versions` 字段控制保留的版本数量。超出时移除最旧条目，定期 GC 扫描可清除孤立对象（不被任何清单引用的对象）。

5. **XDG 合规**：`~/.local/share/scriptguard/` 遵循 XDG Base Directory 规范。如设置了 `$XDG_DATA_HOME` 环境变量则予以尊重。

#### 对象存储写入流程（原子）

```rust
fn store_object(store_dir: &Path, content: &[u8]) -> io::Result<blake3::Hash> {
    let hash = blake3::hash(content);
    let hex = hash.to_hex();
    let bucket = &hex.as_str()[..2];
    let object_path = store_dir.join("objects").join(bucket).join(hex.as_str());

    if object_path.exists() {
        return Ok(hash); // 去重：内容已存储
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

## 5. ScriptGuard 推荐方案

### 5.1 综合恢复流程

```
检测到文件变更（inotify/kqueue 事件）
    │
    ▼
[1] 计算当前文件内容的 BLAKE3 哈希
    │
    ▼
[2] 与已知哈希对比 → 如未变更则忽略（去抖）
    │
    ▼
[3] 获取目标文件排他锁（try_lock + 指数退避）
    │
    ▼
[4] 读取上游新文件内容，存入 CAS（原子写入）
    │
    ▼
[5] 在清单中记录上游版本（type: "upstream"）
    │
    ▼
[6] 通过 current_custom_hash 从 CAS 读取自定义版本内容
    │
    ▼
[7] 在目标文件同目录创建 NamedTempFile
    │
    ▼
[8] 写入自定义内容 → 设置权限/所有权 → fsync()
    │
    ▼
[9] persist() → 原子 rename 替换
    │
    ▼
[10] 更新清单（记录恢复事件）
    │
    ▼
[11] 释放锁
    │
    ▼
[12] 发出通知（日志 + 可选 WebSocket/SSE 事件）
```

### 5.2 技术选型总结

| 组件 | 选型 | 版本 | 理由 |
|------|------|------|------|
| 原子文件写入 | `tempfile` | v3.27.0 | 社区标准（4.99 亿+下载），健壮的 `PersistError` 恢复机制<sup>[4]</sup> |
| 文件锁定 | `std::fs::File::lock()` | Rust 1.89+ | 零依赖，官方标准库，`flock(2)` 后端<sup>[10]</sup> |
| 完整性哈希 | `blake3` | v1.8.3 | 比 SHA-256 快 3–10 倍，Rust 原生，支持并行<sup>[12][13]</sup> |
| 版本存储 | 混合 CAS + 清单 | — | 去重 + 完整性 + 人类可读元数据 |
| 清单格式 | JSON (`serde_json`) | — | 人类可读，Rust serde 生态支持优秀 |
| 内存映射 I/O | `memmap2` | 最新 | 用于 `blake3::update_mmap()` 高效大文件哈希 |

### 5.3 建议的 Cargo.toml 依赖

```toml
[dependencies]
tempfile = "3"
blake3 = { version = "1.8", features = ["rayon", "mmap"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
memmap2 = "0.9"
# 注意：文件锁定使用 std::fs::File::lock() — 无需外部 crate（Rust 1.89+）

[dev-dependencies]
proptest = "1"     # 原子写入边缘情况的属性测试
assert_fs = "1"    # 测试用文件系统断言辅助工具
```

### 5.4 验证代码片段

以下是一个最小化集成测试，用于在当前平台上验证原子写入 + 哈希完整性：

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

        // 原子写入
        let mut tmp = NamedTempFile::new_in(dir.path()).unwrap();
        tmp.write_all(content).unwrap();
        tmp.as_file().sync_all().unwrap();
        tmp.persist(&target).unwrap();

        // 通过 BLAKE3 验证内容完整性
        let stored = std::fs::read(&target).unwrap();
        assert_eq!(stored, content);
        let expected_hash = blake3::hash(content);
        let actual_hash = blake3::hash(&stored);
        assert_eq!(expected_hash, actual_hash);
    }
}
```

---

## 6. 参考文献

| 编号 | 来源 | URL / 引用 | 描述 |
|------|------|-----------|------|
| [1] | POSIX.1-2017, `rename()` 规范 | IEEE Std 1003.1-2017 | *"This specification requires that the action of the function be atomic."* |
| [2] | `rename(2)` Linux man page | https://man7.org/linux/man-pages/man2/rename.2.html | rename 系统调用行为、原子性保证、EXDEV 错误 |
| [3] | `rename(2)` Arch Linux man page；Unix StackExchange | https://man.archlinux.org/man/rename.2 | 跨设备 EXDEV 行为、RENAME_NOREPLACE 文件系统支持时间线 |
| [4] | crates.io: `tempfile` v3.27.0 | https://crates.io/crates/tempfile | Rust 临时文件库；`NamedTempFile::persist()` 实现原子替换 |
| [5] | crates.io: `atomicwrites` v0.4.4 | https://crates.io/crates/atomicwrites | 带回调 API 的原子文件写入；被 Pop!_OS COSMIC 使用 |
| [6] | Red Hat SELinux User's and Administrator's Guide §4.10 | https://docs.redhat.com/en/documentation/red_hat_enterprise_linux/7/html/selinux_users_and_administrators_guide/sect-security-enhanced_linux-working_with_selinux-maintaining_selinux_labels_ | SELinux 上下文保留：`mv` 保留、`cp` 继承目标目录上下文 |
| [7] | `flock(2)` Linux man page | https://man7.org/linux/man-pages/man2/flock.2.html | 建议锁语义、强制锁弃用 |
| [8] | allenap.me: "`flock(2)` behaviour on macOS and Linux"；nerdondon: "flock vs fcntl" | https://allenap.me/posts/flock-behaviour ；https://www.nerdondon.com/posts/2021-10-17-flock-vs-fcntl/ | flock vs fcntl 语义差异、跨平台交互行为 |
| [9] | `fcntl(2)` Linux man page；StackOverflow: "flock vs lockf" | https://man7.org/linux/man-pages/man2/fcntl.2.html | POSIX 建议锁语义、字节范围锁定、关闭任意 fd 释放所有锁的风险 |
| [10] | rust-lang/rust#130994: "Tracking Issue for File lock API" | https://github.com/rust-lang/rust/issues/130994 | `File::lock()`、`try_lock()`、`TryLockError` 稳定化 (Rust 1.89) |
| [11] | crates.io: `fd-lock` v4.0.4 | https://crates.io/crates/fd-lock | 跨平台建议文件锁定；RwLock 风格 API；3400 万+下载量 |
| [12] | DevToolsPro: "SHA-256 Alternatives 2025: BLAKE3 vs SHA-3 vs xxHash3"；SSOJet: "SHA-256 vs BLAKE3" | https://devtoolspro.org/articles/sha256-alternatives-faster-hash-functions-2025/ ；https://ssojet.com/compare-hashing-algorithms/sha-256-vs-blake3 | 性能基准数据：吞吐量、延迟、多核扩展性 |
| [13] | crates.io: `blake3` v1.8.3；BLAKE3-team/BLAKE3 仓库 | https://docs.rs/blake3/latest/blake3 ；https://github.com/BLAKE3-team/BLAKE3 | BLAKE3 Rust 官方实现（1.07 亿+下载）、feature flag、SIMD 支持 |
| [14] | Apple Developer: `renameatx_np`；Sparkle 项目 issue #1416 | https://keith.github.io/xcode-man-pages/rename.2.html ；https://github.com/sparkle-project/Sparkle/issues/1416 | APFS 原子文件交换、`RENAME_SWAP`/`RENAME_EXCL` 标志 |
| [15] | LWN.net: "Ensuring data reaches disk"；ext4 wiki: delayed allocation | https://lwn.net/Articles/457667/ | ext4 崩溃一致性、`auto_da_alloc`、rename 安全性的 fsync 要求 |
| [16] | crates.io: `atomic-write-file` v0.3.0 | https://crates.io/crates/atomic-write-file | 带崩溃模拟测试的原子文件写入；支持 Unix/Windows/WASI |
| [17] | Medium (Loïc Hureaux): "The Anatomy of Modern Incremental Backups"；Leonardo Benicio: "Merkle Trees and CAS" | https://medium.com/@loichrn/the-anatomy-of-modern-incremental-backups-f76bd3e155e5 ；https://blog.lbenicio.dev/blog/merkle-trees-and-contentaddressable-storage/ | 内容寻址存储设计、分块策略、Merkle 树结构 |
| [18] | Kopia 架构文档；Cloudstic CLI 存储模型 | https://kopia.io/docs/advanced/architecture ；https://mintlify.com/Cloudstic/cli/advanced/storage-model | CAS 备份系统架构、不可变对象、崩溃安全性特性 |
| [19] | Ubuntu Launchpad Bug #37435；Unix StackExchange: "Which filesystems require fsync()?" | https://bugs.launchpad.net/ubuntu/+source/linux-source-2.6.15/+bug/37435 ；https://unix.stackexchange.com/questions/464382/ | XFS rename 崩溃一致性缺失、元数据先于数据落盘风险 |

---

*最后更新: 2026-03-31T18:00:00+08:00*
