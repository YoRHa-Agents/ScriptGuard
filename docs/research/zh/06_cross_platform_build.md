# 跨平台构建与分发调研报告 (Cross-Platform Build & Distribution Research)

> **项目**: ScriptGuard — Rust CLI + daemon  
> **目标平台**: linux-x86_64, linux-aarch64, macos-aarch64 (Apple Silicon)  
> **分发形态**: 单一静态二进制文件 (single static binary per platform)  
> **调研日期**: 2026-03-31  
> **最后更新**: 2026-03-31T18:00:00+08:00

---

## 目录

1. [Executive Summary（执行摘要）](#1-executive-summary执行摘要)
2. [cross-rs 分析](#2-cross-rs-分析)
3. [cargo-zigbuild 分析](#3-cargo-zigbuild-分析)
4. [交叉编译工具对比](#4-交叉编译工具对比)
5. [CI 流水线策略](#5-ci-流水线策略)
6. [分发渠道](#6-分发渠道)
7. [ScriptGuard 推荐方案](#7-scriptguard-推荐方案)
8. [参考资料](#8-参考资料)

---

## 1. Executive Summary（执行摘要）

ScriptGuard 需要为三个目标平台（`x86_64-unknown-linux-musl`、`aarch64-unknown-linux-musl`、`aarch64-apple-darwin`）生产单一静态二进制文件。经过对 cross-rs、cargo-zigbuild 两大交叉编译工具，以及 CI 构建策略和分发渠道的系统调研，核心结论如下：

| 决策点 | 推荐方案 | 理由 |
|---|---|---|
| **Linux 目标构建** | cross-rs + musl | 生成完全静态二进制，生态成熟（8K+ stars），musl 支持完善 |
| **macOS 目标构建** | 原生 macOS CI runner (`macos-15`) | cross-rs 无法编译 darwin 目标（Apple SDK 许可证限制），原生编译最可靠 |
| **CI 平台** | GitHub Actions matrix build | 三目标并行构建，tag 触发自动发布，sccache 加速增量构建 |
| **首发分发渠道** | GitHub Releases + install script | 覆盖所有用户，零前置依赖 |
| **后续分发渠道** | Homebrew Tap + cargo binstall | macOS 用户首选 Homebrew；Rust 社区用户用 binstall |
| **TLS 方案** | rustls（非 OpenSSL） | 避免 musl 静态链接时 OpenSSL 的复杂性 |
| **内存分配器** | mimalloc | 解决 musl 默认 malloc 多线程性能退化问题（3-30x 差距） |

**关键风险与缓解**：
- cross-rs 最新发布版为 v0.2.5（2024 年），main 分支活跃但无稳定新版 → 推荐从 git 安装
- macOS runner 费用约为 Linux 的 10 倍 → 仅 macOS 目标使用 macOS runner，Linux 目标用 cross-rs 在 ubuntu runner 上交叉编译
- musl malloc 多线程性能差 → 集成 mimalloc 全局分配器

> **来源**: 综合本报告第 2-7 节调研结论

---

## 2. cross-rs 分析

### 2.1 工作原理

cross-rs 是一个基于 Docker/Podman 容器的零配置交叉编译工具（zero-setup cross-compilation），为每个目标平台提供预构建的容器镜像，镜像内包含完整的交叉编译工具链（GCC、binutils、libc 等）。用户只需将 `cargo build` 替换为 `cross build`，无需手动配置交叉编译环境。

**工作流程**：
1. 解析目标 triple（如 `aarch64-unknown-linux-musl`）
2. 拉取/启动对应的 Docker 容器
3. 将项目源码挂载到容器内
4. 在容器内执行 `cargo build --target <triple>`
5. 输出编译产物到宿主机的 `target/` 目录

```bash
# 安装（推荐从 git 安装以获取最新修复）
cargo install cross --git https://github.com/cross-rs/cross

# 使用
cross build --release --target aarch64-unknown-linux-musl
```

> **来源**: [cross-rs/cross GitHub](https://github.com/cross-rs/cross)

### 2.2 目标平台支持状况

| 目标 Triple | 支持状态 | libc | GCC 版本 | QEMU | 备注 |
|---|---|---|---|---|---|
| `x86_64-unknown-linux-gnu` | ✅ 完全支持 | glibc | 9.2.0+ | 不需要 | 与宿主机同架构，无需模拟 |
| `aarch64-unknown-linux-gnu` | ✅ 完全支持 | glibc | 9.2.0+ | 5.1.0+ | 需 QEMU 用户态模拟运行测试 |
| `x86_64-unknown-linux-musl` | ✅ 完全支持 | musl 1.2.0 | 9.2.0 | 支持 | 生成完全静态链接二进制，static-pie 默认链接模式 |
| `aarch64-unknown-linux-musl` | ✅ 完全支持 | musl 1.2.0 | 9.2.0 | 5.1.0 | 生成完全静态链接二进制 |
| `aarch64-apple-darwin` | ❌ 不支持 | — | — | — | Apple 许可证限制，无法分发 macOS SDK |

其他支持的 musl 目标包括：`arm-unknown-linux-musleabi`、`armv7-unknown-linux-musleabihf`、`i686-unknown-linux-musl` 等。

> **来源**: [cross-rs/cross PR #753 — target validation](https://github.com/cross-rs/cross/pull/753), [cross-rs/cross-toolchains](https://github.com/cross-rs/cross-toolchains), [cross-rs PR #1063 — musl static-pie linkage](https://github.com/cross-rs/cross/pull/1063)

### 2.3 macOS 交叉编译限制

cross-rs **无法**为 `*-apple-darwin` 目标提供官方 Docker 镜像，原因如下：

- **许可证限制**: Apple macOS SDK 许可协议禁止在非 Apple 硬件上重新分发，cross-rs 团队因此无法发布包含 macOS SDK 的镜像
- **osxcross 方案**: 用户可通过 [osxcross](https://github.com/tpoechtrager/osxcross) 自行打包 macOS SDK 并构建自定义 Docker 镜像，但需要额外手动配置且合规性存在灰色地带
- **推荐做法**: 在原生 macOS 环境（如 CI 中的 macOS runner）上编译 darwin 目标

> **来源**: [cross-rs/cross-toolchains README](https://github.com/cross-rs/cross-toolchains) — "due to licensing reasons, we cannot provide images of `*-apple-darwin` targets"

### 2.4 musl 目标与完全静态二进制

对于 ScriptGuard 的"单一静态二进制"需求，musl 目标是 Linux 平台的最佳选择：

- **完全静态链接**: 使用 musl libc 编译的二进制不依赖任何动态库，`ldd` 报告 "not a dynamic executable"
- **跨发行版兼容**: 同一二进制可在 Ubuntu、CentOS、Alpine 等任何 Linux 发行版上运行
- **容器友好**: 可使用 `FROM scratch` 构建极小 Docker 镜像（通常 5-10 MB）
- **TLS 注意事项**: 使用 `openssl-sys` 的项目需添加 `features = ["vendored"]` 或切换到 `rustls`（推荐后者）

**⚠️ musl 性能注意事项**:

musl 默认 malloc 实现在多线程场景下有显著性能退化（**3-30x 减速**）。强烈推荐使用替代分配器：

| 分配器 | 多线程性能提升 | 跨平台 | ScriptGuard 推荐 |
|---|---|---|---|
| musl 默认 malloc | 基准 (1x) | 仅 Linux | — |
| **mimalloc** | **~3x 提升**（Rspack 基准: 6.39s → 1.70s） | ✅ Linux / macOS / Windows | ✅ 推荐 |
| jemalloc | ~1.15x 提升 | ⚠️ Linux / macOS（不支持 Windows） | 备选 |

集成 mimalloc 非常简单：
```toml
# Cargo.toml
[dependencies]
mimalloc = { version = "0.1", default-features = false }
```

```rust
// main.rs
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;
```

```bash
# musl 静态编译
cross build --release --target x86_64-unknown-linux-musl
cross build --release --target aarch64-unknown-linux-musl

# 验证静态链接
file target/x86_64-unknown-linux-musl/release/scriptguard
# 输出: ELF 64-bit LSB executable, x86-64, statically linked
```

> **来源**: [Raniz' Blog — Performance of static Rust with MUSL](https://raniz.blog/2025-02-06_rust-musl-malloc/), [Rspack PR #6071 — mimalloc for musl](https://github.com/web-infra-dev/rspack/pull/6071), [Tweag — Supercharging Rust static executables with mimalloc](https://tweag.io/blog/2023-08-10-rust-static-link-with-mimalloc/)

### 2.5 自定义 Docker 镜像

当项目需要额外系统库（如 OpenSSL、zlib 等）时，cross-rs 支持通过 `Cross.toml` 配置自定义 Docker 镜像或 pre-build 钩子：

**方式一：pre-build 命令**（在构建前安装系统库）
```toml
# Cross.toml
[build]
pre-build = [
    "dpkg --add-architecture $CROSS_DEB_ARCH",
    "apt-get update && apt-get --assume-yes install libssl-dev:$CROSS_DEB_ARCH"
]
```

**方式二：自定义 Dockerfile**
```toml
# Cross.toml
[target.aarch64-unknown-linux-musl]
dockerfile = { file = "./Dockerfile.aarch64", context = "." }
```

**方式三：自定义预构建镜像**
```toml
# Cross.toml
[target.x86_64-unknown-linux-musl]
image = "my-registry/my-cross-image:latest"
```

**多目标配置**：每个目标可有独立的 pre-build 和镜像配置，也可在 `[build]` 中配置全局默认值。

**已知问题**：v0.2.5 中空 `pre-build` 会导致镜像查找失败，需设置 `CROSS_BUILD_OPTS="--output=type=docker"` 绕过。main 分支已修复。

> **来源**: [cross-rs PR #678 — dockerfile and pre-build support](https://github.com/cross-rs/cross/pull/678), [cross-rs Issue #1526 — empty pre-build bug](https://github.com/cross-rs/cross/issues/1526), [cross-rs Issue #1244 — multi-target config](https://github.com/cross-rs/cross/issues/1244)

### 2.6 版本与维护状态

| 属性 | 值 |
|---|---|
| 最新稳定版 | v0.2.5（2024 年 2 月） |
| 下一版本 | v0.3.0 开发中（不打算发布 v0.2.6 补丁） |
| 仓库活跃度 | 最近推送 2026-03-25，持续维护中 |
| GitHub Stars | 8,079+ |
| 贡献者 | 140+ |
| Fork 数 | 444 |
| 开放 Issue 数 | 247 |
| Docker 依赖 | 必须（Docker 或 Podman） |
| 许可证 | Apache License 2.0 |
| 已知活跃问题 | Docker 镜像构建 CI 偶有失败；个别目标存在 GLIBC 兼容性问题 |
| Zig 后端集成 | 通过 [PR #880](https://github.com/cross-rs/cross/pull/880) 支持 zig cc 作为可选编译后端 |

**注**: 虽然最新发布版本是 2024 年的 v0.2.5，但 main 分支持续接受 PR 和修复。团队正专注于 v0.3.0 的开发，而非发布增量补丁版本。推荐从 git 安装以获取最新修复。

> **来源**: [cross-rs/cross GitHub](https://github.com/cross-rs/cross), [Issue #1718 — v0.2.6 release request](https://github.com/cross-rs/cross/issues/1718), [Issue #1675 — release build issues](https://github.com/cross-rs/cross/issues/1675)

---

## 3. cargo-zigbuild 分析

### 3.1 工作原理

cargo-zigbuild 是一个 Cargo 子命令，利用 Zig 语言内置的 C/C++ 交叉编译器作为链接器（linker）。Zig 的编译器工具链原生支持数十个目标平台，无需为每个平台单独安装交叉编译工具链。

**工作流程**：
1. 替代系统链接器（ld），使用 Zig 作为 C 编译器和链接器
2. 通过 `zig cc --target=<triple>` 处理 C/C++ 依赖的编译和链接
3. Rust 代码本身仍由 `rustc` 编译，仅链接阶段使用 Zig

```bash
# 安装方式一：通过 Cargo
cargo install --locked cargo-zigbuild

# 安装方式二：通过 pip（自动安装 Zig）
pip install cargo-zigbuild

# 添加目标平台
rustup target add aarch64-unknown-linux-gnu
rustup target add aarch64-apple-darwin

# 交叉编译
cargo zigbuild --release --target aarch64-unknown-linux-gnu
cargo zigbuild --release --target aarch64-apple-darwin
```

> **来源**: [rust-cross/cargo-zigbuild GitHub](https://github.com/rust-cross/cargo-zigbuild)

### 3.2 相对 cross-rs 的优势

| 优势维度 | 说明 |
|---|---|
| **无 Docker 依赖** | 直接在宿主机运行，无需 Docker/Podman |
| **构建速度** | 比基于 Docker 的方案快 5-10 倍（消除容器启动和文件系统挂载开销） |
| **工具链体积** | Zig 工具链约 40-80 MB，远小于 Docker 镜像（每个目标 500 MB - 2 GB） |
| **macOS 目标支持** | 可从 Linux 交叉编译到 macOS（通过 Docker 镜像预装 macOS SDK） |
| **安装简便** | `pip install cargo-zigbuild` 一条命令完成（含 Zig 安装） |
| **CI 集成** | 无需 Docker-in-Docker，直接运行，简化 CI 配置 |

> **来源**: [How We Achieved 5-10x Faster Rust Docker Builds with Zigbuild](https://www.drmhse.com/posts/fast-rust-docker-builds-with-zigbuild/), [cargo-dist Issue #74 — cross-compilation comparison](https://github.com/axodotdev/cargo-dist/issues/74)

### 3.3 macOS 目标支持

cargo-zigbuild 提供两种从 Linux 编译 macOS 目标的方式：

**方式一：使用官方 Docker 镜像（推荐用于 CI）**
```bash
docker run --rm -it -v $(pwd):/io -w /io ghcr.io/rust-cross/cargo-zigbuild \
  cargo zigbuild --release --target aarch64-apple-darwin
```

Docker 镜像详情：
- 镜像大小: ~3.89 GB
- 预装 macOS SDK: MacOSX11.3.sdk（`SDKROOT=/opt/MacOSX11.3.sdk`）
- 预装 Rust: 1.85.0
- 预装目标: Linux (gnu/musl)、macOS (x86_64 + aarch64)、Windows 等
- 内置 Zig 版本: 0.15.2

**方式二：本地安装 macOS SDK**
需要自行获取 macOS SDK 并配置环境变量，合规性同样存在灰色地带。

**注意**：虽然 cargo-zigbuild 技术上能从 Linux 交叉编译 macOS 二进制，但因 SDK 合规性问题和无法在 Linux 上运行 macOS 测试，对于 CI 场景仍推荐使用原生 macOS runner。

> **来源**: [rust-cross/cargo-zigbuild GitHub — macOS cross-compilation](https://github.com/rust-cross/cargo-zigbuild), [ghcr.io 镜像信息](https://docker.aityp.com/image/ghcr.io/rust-cross/cargo-zigbuild:latest)

### 3.4 已知限制与成熟度

| 限制 | 影响 | 严重程度 |
|---|---|---|
| Zig 兼容性 | Rust nightly 新增的链接器标志（如 `-znostart-stop-gc`）可能不被 Zig 支持 | 中 — 可通过 `RUSTFLAGS` 绕过 |
| 初始化开销 | cargo-zigbuild 本身有约 16-17x 的开销（相比直接调用 `zig cc`），版本检查和进程启动耗时接近编译本身 | 中 — 小项目更明显，大项目可忽略 |
| C/C++ 依赖 | 部分复杂 C 依赖可能无法通过 Zig 正确编译 | 中 — 需逐案测试 |
| macOS SDK | 从 Linux 交叉编译 macOS 仍需 SDK，合规性存在灰色地带 | 低 — CI 中可用原生 runner |
| 打开的 Issues | 18 个（截至 2026 年 3 月） | 低 — 活跃维护中 |

> **来源**: [cargo-zigbuild Issue #327 — nightly linking](https://github.com/rust-cross/cargo-zigbuild/issues/327), [Issue #244 — performance overhead](https://github.com/rust-cross/cargo-zigbuild/issues/244), [cargo-dist Issue #74 — described as "new kid on the block"](https://github.com/axodotdev/cargo-dist/issues/74)

### 3.5 版本与维护状态

| 属性 | 值 |
|---|---|
| 最新版本 | v0.22.1（2026 年 2 月 18 日） |
| 兼容 Zig 版本 | 0.15.2（Docker 镜像内置） |
| 仓库活跃度 | 最近推送 2026-03-25，活跃维护中 |
| GitHub Stars | 2,401+ |
| 总发布数 | 105 |
| 贡献者 | 40+ |
| Docker 依赖 | 否（但 macOS 交叉编译可选用 Docker） |
| 许可证 | MIT |
| 安装渠道 | crates.io、PyPI、Docker Hub、Arch Linux extra |

近期版本历史：
- v0.22.1 (2026-02-18) — 修复 `exported_symbols_list` 链接器参数支持
- v0.22.0 (2026-02-14)
- v0.21.8 (2026-02-12)
- v0.21.7 (2026-02-12)

> **来源**: [rust-cross/cargo-zigbuild GitHub](https://github.com/rust-cross/cargo-zigbuild), [PyPI cargo-zigbuild](https://pypi.org/project/cargo-zigbuild/), [Arch Linux 包](https://archlinux.org/packages/extra/x86_64/cargo-zigbuild/)

---

## 4. 交叉编译工具对比

### 4.1 综合对比表

| 维度 | cross-rs | cargo-zigbuild | ScriptGuard 推荐 |
|---|---|---|---|
| **Linux x86_64 支持** | ✅ 完全支持 (gnu + musl) | ✅ 完全支持 | 两者皆可 |
| **Linux aarch64 支持** | ✅ 完全支持 (gnu + musl) | ✅ 完全支持 | 两者皆可 |
| **macOS aarch64 支持** | ❌ 官方不支持 | ⚠️ 需 SDK（Docker 镜像可用） | CI 原生编译 |
| **musl 静态链接** | ✅ 原生支持，static-pie 默认 | ✅ 支持 | cross-rs 更成熟 |
| **Docker 依赖** | 必须 | 不需要（macOS 交叉编译可选） | zigbuild 更轻量 |
| **构建速度** | 较慢（容器启动 + 文件系统挂载开销） | 快 5-10x | zigbuild 胜出 |
| **工具链体积** | 大（每目标 500MB+ Docker 镜像） | 小（Zig ~60MB） | zigbuild 胜出 |
| **生态成熟度** | 高（8K+ stars, 444 forks, 4+ 年） | 中高（2.4K stars, 105 版本，活跃迭代） | cross-rs 更稳定 |
| **CI 集成** | 需 Docker-in-Docker 或 DinD 服务 | 直接运行，无特殊要求 | zigbuild 更简单 |
| **C 依赖兼容性** | 优秀（完整 GCC 工具链） | 良好（Zig 偶有不兼容） | cross-rs 更可靠 |
| **自定义系统库** | ✅ pre-build 钩子 + 自定义 Dockerfile | ⚠️ 依赖 Zig 内置支持 | cross-rs 更灵活 |
| **维护状态** | 活跃（v0.3.0 开发中） | 活跃（频繁发布） | 两者均可 |
| **安装方式** | `cargo install cross --git ...` | `cargo install cargo-zigbuild` 或 `pip install` | zigbuild 更灵活 |
| **测试能力** | 内置 QEMU 支持，可运行交叉编译测试 | 仅编译，不含测试执行 | cross-rs 胜出 |

### 4.2 ScriptGuard 场景评估

对于 ScriptGuard 的构建需求（Rust CLI + daemon，最小 C 依赖），**推荐混合策略**：

- **Linux 目标**: 使用 **cross-rs + musl** — 生成完全静态二进制，成熟可靠，内置 QEMU 支持可运行测试
- **macOS 目标**: 使用 **原生 macOS CI runner** — 避免交叉编译复杂性和 SDK 合规问题，可直接运行测试

混合策略的理由：
1. ScriptGuard 主要依赖 Rust 原生库（notify, tokio, axum），C 依赖极少，cross-rs 足以胜任
2. macOS 二进制通常无需完全静态链接（系统 dylib 由 macOS 保证兼容性）
3. 原生 macOS runner 可直接运行测试，确保功能正确性
4. 若未来 CI 成本需优化，可将 Linux 构建切换到 cargo-zigbuild（无需 Docker，更快）

> **来源**: 综合 cross-rs 和 cargo-zigbuild 官方文档，以及 [cargo-dist Issue #74](https://github.com/axodotdev/cargo-dist/issues/74) 中的社区对比讨论

---

## 5. CI 流水线策略

### 5.1 GitHub Actions 矩阵构建

推荐使用策略矩阵（strategy matrix）为三个目标平台并行构建：

```yaml
name: Release Build
on:
  push:
    tags: ['v*']

permissions:
  contents: write

jobs:
  build:
    strategy:
      fail-fast: false
      matrix:
        include:
          - target: x86_64-unknown-linux-musl
            os: ubuntu-latest
            use_cross: true
            artifact_name: scriptguard-x86_64-unknown-linux-musl
          - target: aarch64-unknown-linux-musl
            os: ubuntu-latest
            use_cross: true
            artifact_name: scriptguard-aarch64-unknown-linux-musl
          - target: aarch64-apple-darwin
            os: macos-15
            use_cross: false
            artifact_name: scriptguard-aarch64-apple-darwin
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4

      - uses: dtolnay/rust-toolchain@stable
        with:
          targets: ${{ matrix.target }}

      - name: Setup sccache
        uses: mozilla-actions/sccache-action@v0.0.9

      - uses: actions/cache@v4
        with:
          path: |
            ~/.cargo/registry/index/
            ~/.cargo/registry/cache/
            ~/.cargo/git/db/
          key: cargo-registry-${{ matrix.target }}-${{ hashFiles('**/Cargo.lock') }}
          restore-keys: cargo-registry-${{ matrix.target }}-

      - name: Install cross
        if: matrix.use_cross
        run: cargo install cross --git https://github.com/cross-rs/cross

      - name: Build
        env:
          SCCACHE_GHA_ENABLED: "true"
          RUSTC_WRAPPER: "sccache"
        run: |
          if [ "${{ matrix.use_cross }}" = "true" ]; then
            cross build --release --target ${{ matrix.target }}
          else
            cargo build --release --target ${{ matrix.target }}
          fi

      - name: Package
        run: |
          cd target/${{ matrix.target }}/release
          tar czf ../../../${{ matrix.artifact_name }}.tar.gz scriptguard

      - uses: actions/upload-artifact@v4
        with:
          name: ${{ matrix.artifact_name }}
          path: ${{ matrix.artifact_name }}.tar.gz

  release:
    needs: build
    runs-on: ubuntu-latest
    steps:
      - uses: actions/download-artifact@v4

      - name: Create GitHub Release
        uses: softprops/action-gh-release@v2
        with:
          files: |
            scriptguard-*/scriptguard-*.tar.gz
          generate_release_notes: true
```

> **来源**: [Building a cross platform Rust CI/CD pipeline with GitHub Actions](https://ahmedjama.com/blog/2025/12/cross-platform-rust-pipeline-github-actions), [houseabsolute/actions-rust-cross](https://github.com/houseabsolute/actions-rust-cross)

### 5.2 macOS ARM64 Runner 可用性

| Runner 标签 | 架构 | 规格 | 状态 | 备注 |
|---|---|---|---|---|
| `macos-14` | Apple Silicon (M1) | 3 vCPU, 7 GB RAM | ⚠️ 弃用中 | 2026-07-06 开始弃用，2026-11-02 完全停止 |
| `macos-15` | Apple Silicon (M1/M2) | 3 vCPU, 7 GB RAM | ✅ 推荐 | 当前稳定版本，预装 Rust 1.94.1 |
| `macos-15-xlarge` | Apple Silicon (M2) | 5 vCPU, 14 GB RAM | ✅ 可用 | 付费 larger runner |
| `macos-latest` | Apple Silicon | 3 vCPU, 7 GB RAM | ✅ 推荐 | 自 2025-08 指向 macOS 15 |
| `macos-26` (Tahoe) | Apple Silicon | 3 vCPU, 7 GB RAM | 🆕 已 GA | macOS 26 Tahoe，最新可用版本 |

**弃用时间线**：
- `macos-13`: 2025 年 12 月 4 日已完全退役
- `macos-14`: 2026 年 7 月 6 日起弃用，2026 年 11 月 2 日完全停止支持
- `macos-latest` 标签于 2025 年 8 月 4 日迁移至 macOS 15

**Runner 定价（2026 年）**：

| Runner 类型 | 每分钟费用 | 相对 Linux 倍率 |
|---|---|---|
| Ubuntu (Linux) | $0.006/min | 1x (基准) |
| Windows | $0.010/min | ~1.7x |
| macOS (标准) | $0.062/min | ~10x |

> **来源**: [actions/runner-images releases](https://github.com/actions/runner-images), [GitHub Actions runner pricing](https://docs.github.com/billing/reference/actions-runner-pricing), [GitHub Actions 2026 pricing changes](https://dev.to/shubhamoriginx/github-actions-changed-pricing-in-2026-heres-exactly-what-youre-paying-now-51db)

### 5.3 原生编译 vs 交叉编译

| 维度 | 原生编译（每平台独立 runner） | 交叉编译（单平台 + cross/zigbuild） |
|---|---|---|
| **构建可靠性** | 高 — 无交叉编译兼容问题 | 中 — 可能遇到工具链兼容问题 |
| **macOS 支持** | 直接可用 | 需要 macOS SDK（合规性问题） |
| **CI 成本** | 较高 — macOS runner 约为 Linux 的 10 倍 | 低 — 仅用 Linux runner |
| **维护复杂度** | 低 — 标准 cargo build | 中 — 需维护交叉编译工具链 |
| **测试能力** | 可直接运行测试 | Linux 目标可用 QEMU，macOS 不可测 |
| **构建速度** | macOS runner 启动较慢（约 30-60s） | Linux runner 启动快（约 5-10s） |

**ScriptGuard 推荐**: **混合策略** — Linux 目标使用 cross-rs 交叉编译（省成本），macOS 目标使用原生 runner 编译（保可靠性）。

**每次发布构建成本估算**：

| 目标 | 方案 | Runner | 预计耗时 | 成本 |
|---|---|---|---|---|
| linux-x86_64-musl | cross-rs | ubuntu-latest | ~5 min | $0.03 |
| linux-aarch64-musl | cross-rs | ubuntu-latest | ~8 min | $0.05 |
| macos-aarch64 | native | macos-15 | ~5 min | $0.31 |
| **合计** | | | ~18 min | **~$0.39** |

### 5.4 缓存策略

#### 推荐方案：sccache + Cargo Registry 缓存

sccache 是 Mozilla 维护的编译缓存工具（v0.14.0，2026 年 2 月），比缓存整个 `target/` 目录更高效：

- **细粒度缓存**: 缓存单个编译单元（.o 文件），而非整个 `target/` 目录
- **存储后端**: 直接使用 GitHub Actions Cache API
- **跨 Job 共享**: 不同构建 Job 可复用相同的编译缓存
- **新特性**: v0.14.0 增加 `SCCACHE_BASEDIRS` 多目录配置、Objective-C 支持

#### 缓存策略对比

| 策略 | 缓存粒度 | 缓存大小 | 首次构建 | 增量构建 | 推荐度 |
|---|---|---|---|---|---|
| 无缓存 | — | 0 | 慢 | 慢 | ❌ |
| `actions/cache` + `target/` | 目录级 | 大（1-5 GB） | 慢 | 中 | ⚠️ |
| `actions/cache` + registry | 依赖级 | 小（100-500 MB） | 慢 | 中快 | ✅ |
| sccache | 编译单元级 | 中（200-800 MB） | 中 | 快 | ✅✅ |
| **sccache + registry 缓存** | **组合** | **中** | **中** | **最快** | **✅✅✅** |

> **来源**: [Fast Rust Builds with sccache and GitHub Actions](https://depot.dev/blog/sccache-in-github-actions), [mozilla/sccache GitHub](https://github.com/mozilla/sccache), [sccache v0.14.0 release](https://newreleases.io/project/github/mozilla/sccache/release/v0.14.0)

### 5.5 发布自动化

#### 方案一：softprops/action-gh-release（推荐 MVP 阶段）

tag 触发的自动构建和发布流程，见 5.1 节完整工作流示例。

#### 方案二：cargo-dist（推荐成熟期）

cargo-dist（v0.31.0，2026 年 2 月 23 日；1.0.0-rc.1 已于 2025 年 1 月发布）可完全自动化发布流程：

```bash
# 初始化（生成 CI 配置、安装脚本、Homebrew formula 等）
cargo dist init

# 发布（自动构建、打包、上传、发布）
git tag v0.1.0
git push --tags
```

cargo-dist 自动处理：
- 规划发布 → 多平台编译 → 打包压缩
- 上传到 GitHub Releases → 生成 release notes
- 生成 Homebrew formula（通过 linkage 分析自动推断依赖）
- 生成 shell 安装脚本 + PowerShell 安装脚本

#### 方案三：rust-build-package-release-action（2026 年新工具）

支持 cargo-zigbuild 交叉编译、`.deb`/`.rpm`/`.apk`/`.dmg`/`.msi` 打包、Sigstore/cosign 签名、SBOM 生成。

> **来源**: [axodotdev/cargo-dist GitHub](https://github.com/axodotdev/cargo-dist), [cargo-dist 文档](https://axodotdev.github.io/cargo-dist), [michaelklishin/rust-build-package-release-action](https://github.com/michaelklishin/rust-build-package-release-action)

---

## 6. 分发渠道

### 6.1 GitHub Releases + Shell 安装脚本

**curl | sh 模式**：
```bash
curl -fsSL https://raw.githubusercontent.com/user/scriptguard/main/install.sh | sh
```

安装脚本负责：检测 OS/架构 → 下载对应二进制 → 解压到 `~/.local/bin` 或 `/usr/local/bin` → 设置权限。

- **优势**: 最低安装摩擦，无需预装任何包管理器
- **劣势**: 安全顾虑（管道执行远程脚本）；无自动更新；无卸载管理
- **musl 注意**: 安装脚本无法可靠检测目标系统的 libc 类型。推荐默认下载 musl 静态二进制（兼容所有 Linux 发行版，包括 Alpine）

> **来源**: [nextest-rs/nextest Issue #1326 — installer on Alpine/musl](https://github.com/nextest-rs/nextest/issues/1326)

### 6.2 Homebrew Tap

创建独立的 `homebrew-tap` 仓库，发布 Homebrew formula：

```ruby
class Scriptguard < Formula
  desc "File guardian daemon for CLI tools"
  homepage "https://github.com/user/scriptguard"
  version "0.1.0"

  on_macos do
    on_arm do
      url "https://github.com/.../scriptguard-aarch64-apple-darwin.tar.gz"
      sha256 "..."
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/.../scriptguard-aarch64-unknown-linux-musl.tar.gz"
      sha256 "..."
    end
    on_intel do
      url "https://github.com/.../scriptguard-x86_64-unknown-linux-musl.tar.gz"
      sha256 "..."
    end
  end

  def install
    bin.install "scriptguard"
  end
end
```

创建步骤：
1. 创建 GitHub 仓库 `homebrew-scriptguard`
2. 使用 `brew tap-new` 生成目录结构
3. 在 `Formula/` 目录下添加 `scriptguard.rb`
4. CI 中自动更新 sha256 校验和

- **优势**: macOS 用户首选安装方式；支持 `brew upgrade` 自动更新；Linuxbrew 覆盖 Linux
- **劣势**: 需维护独立仓库；formula 更新需配合 CI 自动化

> **来源**: [Homebrew Tap 创建指南](https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap), [Homebrew and One-Line Installers for My Rust CLI](https://ivaniscoding.github.io/posts/rustpackaging2/), [Distribute Open-Source Tools with Homebrew Taps](https://casraf.dev/2025/01/distribute-open-source-tools-with-homebrew-taps-a-beginners-guide)

### 6.3 cargo binstall 集成

在 `Cargo.toml` 中添加元数据，让 `cargo binstall` 自动从 GitHub Releases 下载预编译二进制：

```toml
[package.metadata.binstall]
pkg-url = "{ repo }/releases/download/v{ version }/scriptguard-{ target }.tar.gz"
pkg-fmt = "tgz"
bin-dir = "scriptguard"

[package.metadata.binstall.signing]
algorithm = "minisign"
pubkey = "..."
```

```bash
# 用户安装（自动下载预编译二进制，无需编译）
cargo binstall scriptguard
```

- **优势**: Rust 开发者友好；自动检测平台；回退到 `cargo install` 源码编译；支持 minisign 签名验证
- **劣势**: 需用户预装 cargo-binstall；非 Rust 开发者不熟悉
- **版本说明**: 当前 v1.17.9（2026-03-29），v1.8.0+ 支持禁用策略，v1.17.6+ 支持签名配置

> **来源**: [cargo-bins/cargo-binstall GitHub](https://github.com/cargo-bins/cargo-binstall)

### 6.4 cargo install（源码编译）

```bash
cargo install scriptguard
```

- **优势**: Rust 生态标准方式；无需预编译二进制
- **劣势**: 需 Rust 工具链；编译耗时（数分钟）

### 6.5 AUR / Nix 包（附加渠道）

#### AUR（Arch User Repository）

Arch Linux 用户可通过 AUR 安装。需创建 `PKGBUILD` 文件：

```bash
pkgname=scriptguard-bin
pkgver=0.1.0
pkgrel=1
pkgdesc="File guardian daemon for CLI tools"
arch=('x86_64' 'aarch64')
url="https://github.com/user/scriptguard"
license=('MIT')
source_x86_64=("$url/releases/download/v$pkgver/scriptguard-x86_64-unknown-linux-musl.tar.gz")
source_aarch64=("$url/releases/download/v$pkgver/scriptguard-aarch64-unknown-linux-musl.tar.gz")
sha256sums_x86_64=('...')
sha256sums_aarch64=('...')

package() {
    install -Dm755 scriptguard "$pkgdir/usr/bin/scriptguard"
}
```

- **维护成本**: 低（仅需更新版本号和校验和）
- **用户覆盖**: Arch Linux / Manjaro 用户

#### Nix Flake

可通过 `nix-init` 工具自动生成初始 derivation，然后手动完善：

```nix
{
  description = "ScriptGuard - File guardian daemon";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs = { self, nixpkgs }: {
    packages.x86_64-linux.default = nixpkgs.legacyPackages.x86_64-linux.rustPlatform.buildRustPackage {
      pname = "scriptguard";
      version = "0.1.0";
      src = self;
      cargoLock.lockFile = ./Cargo.lock;
    };
  };
}
```

- **维护成本**: 中（需理解 Nix 生态）
- **用户覆盖**: NixOS 用户、使用 Nix 包管理器的开发者

> **来源**: [nix-community/nix-init](https://github.com/nix-community/nix-init), [Arch Wiki — PKGBUILD](https://wiki.archlinux.org/title/PKGBUILD)

### 6.6 分发渠道对比表

| 维度 | GitHub Releases + curl\|sh | Homebrew Tap | cargo binstall | cargo install | AUR | Nix Flake |
|---|---|---|---|---|---|---|
| **安装摩擦** | ⭐ 极低 | ⭐⭐ 低 | ⭐⭐⭐ 中 | ⭐⭐⭐⭐ 高 | ⭐⭐ 低 | ⭐⭐⭐ 中 |
| **前置依赖** | curl, sh | Homebrew | cargo, cargo-binstall | Rust 工具链 | AUR helper | Nix |
| **自动更新** | ❌ 无 | ✅ `brew upgrade` | ❌ 手动重装 | ❌ 无 | ✅ AUR helper | ✅ `nix flake update` |
| **平台覆盖** | ✅ 全平台 | ✅ macOS + Linux | ✅ 全平台 | ✅ 全平台 | ⚠️ Arch 系 | ⚠️ Nix 用户 |
| **目标用户** | 所有用户 | macOS 用户 / 运维 | Rust 开发者 | Rust 开发者 | Arch 用户 | Nix 用户 |
| **安全性** | ⚠️ 管道执行风险 | ✅ Homebrew 审核 | ✅ crates.io 来源 | ✅ crates.io 来源 | ⚠️ AUR 用户自审 | ✅ 可复现构建 |
| **维护成本** | 低 | 中 | 低 | 无 | 低 | 中 |
| **安装速度** | 快（秒级） | 快（秒级） | 快（秒级） | 慢（分钟级） | 快（秒级） | 中（首次构建慢） |

---

## 7. ScriptGuard 推荐方案

### 7.1 构建策略总结

| 目标平台 | 构建方式 | CI Runner | 工具 | 产物类型 |
|---|---|---|---|---|
| `x86_64-unknown-linux-musl` | 交叉编译 | `ubuntu-latest` | cross-rs | 静态二进制 |
| `aarch64-unknown-linux-musl` | 交叉编译 | `ubuntu-latest` | cross-rs | 静态二进制 |
| `aarch64-apple-darwin` | 原生编译 | `macos-15` | cargo build | 动态二进制（macOS 标准） |

### 7.2 分发策略总结

| 阶段 | 渠道 | 优先级 |
|---|---|---|
| MVP（v0.1.0） | GitHub Releases + 安装脚本 + cargo install | P0 |
| 成长期（v0.2.0+） | 添加 Homebrew Tap + cargo binstall 元数据 | P1 |
| 成熟期 | 考虑 cargo-dist 自动化全流程；可选 AUR / Nix 包 | P2 |

### 7.3 关键决策

| # | 决策 | 理由 | 来源 |
|---|---|---|---|
| 1 | Linux 使用 musl 静态链接 | 确保单文件分发，零运行时依赖，跨发行版兼容 | [musl 静态编译指南](https://oneuptime.com/blog/post/2026-03-04-compile-rust-musl-static-binaries-rhel/view) |
| 2 | macOS 使用原生 CI 编译 | 避免 SDK 合规风险，保证构建可靠性，可直接运行测试 | [cross-rs/cross-toolchains](https://github.com/cross-rs/cross-toolchains) |
| 3 | sccache 加速 CI | 细粒度缓存比 target/ 目录缓存更高效 | [mozilla/sccache](https://github.com/mozilla/sccache) |
| 4 | 集成 mimalloc 分配器 | 解决 musl 默认 malloc 多线程 3-30x 性能退化问题 | [Raniz' Blog](https://raniz.blog/2025-02-06_rust-musl-malloc/) |
| 5 | cargo-dist 作为长期目标 | 统一管理构建、打包、发布、Homebrew formula 生成 | [axodotdev/cargo-dist](https://github.com/axodotdev/cargo-dist) |
| 6 | TLS 使用 rustls | 避免 OpenSSL 在 musl 静态链接时的复杂性 | [Rust musl 最佳实践](https://dev.to/abhishekpareek/build-statically-linked-rust-binary-with-musl-and-avoid-a-common-pitfall-ahc) |

### 7.4 Release Profile 优化

推荐在 `Cargo.toml` 中配置以下 release profile：

```toml
[profile.release]
opt-level = 3
lto = true
codegen-units = 1
panic = "abort"
strip = true
```

| 选项 | 作用 | 对构建时间影响 |
|---|---|---|
| `opt-level = 3` | 最大化运行时性能优化 | 中 |
| `lto = true` | 链接时优化（Link-Time Optimization），减小二进制体积 | 高（构建显著变慢） |
| `codegen-units = 1` | 单 codegen 单元，启用更多优化机会 | 高 |
| `panic = "abort"` | panic 时直接 abort，省去 unwind 表 | 低 |
| `strip = true` | 剥离调试符号 | 无 |

对于 musl 静态二进制，以上配置可将最终二进制从 ~20-30 MB 压缩到 ~5-10 MB。

> **来源**: [How to Deploy Rust Applications to Production](https://oneuptime.com/blog/post/2026-02-01-rust-deploy-production/view)

---

## 8. 参考资料

| 来源 | 链接 |
|---|---|
| cross-rs/cross | https://github.com/cross-rs/cross |
| cross-rs/cross-toolchains | https://github.com/cross-rs/cross-toolchains |
| cross-rs PR #753 — target validation | https://github.com/cross-rs/cross/pull/753 |
| cross-rs PR #678 — dockerfile and pre-build | https://github.com/cross-rs/cross/pull/678 |
| cross-rs PR #1063 — musl static-pie linkage | https://github.com/cross-rs/cross/pull/1063 |
| cross-rs PR #1125 — musl libc linking | https://github.com/cross-rs/cross/pull/1125 |
| cross-rs Issue #751 — aarch64 host support | https://github.com/cross-rs/cross/issues/751 |
| cross-rs Issue #1718 — v0.2.6 release request | https://github.com/cross-rs/cross/issues/1718 |
| rust-cross/cargo-zigbuild | https://github.com/rust-cross/cargo-zigbuild |
| cargo-zigbuild PyPI | https://pypi.org/project/cargo-zigbuild/ |
| cargo-zigbuild Issue #283 — universal2 | https://github.com/rust-cross/cargo-zigbuild/issues/283 |
| cargo-zigbuild Issue #327 — nightly linking | https://github.com/rust-cross/cargo-zigbuild/issues/327 |
| cargo-zigbuild Issue #244 — performance | https://github.com/rust-cross/cargo-zigbuild/issues/244 |
| cargo-bins/cargo-binstall | https://github.com/cargo-bins/cargo-binstall |
| axodotdev/cargo-dist | https://github.com/axodotdev/cargo-dist |
| cargo-dist 文档 | https://axodotdev.github.io/cargo-dist |
| cargo-dist Homebrew formula | https://formulae.brew.sh/formula/cargo-dist |
| cargo-dist Issue #74 — cross-compilation | https://github.com/axodotdev/cargo-dist/issues/74 |
| mozilla/sccache | https://github.com/mozilla/sccache |
| sccache v0.14.0 release | https://newreleases.io/project/github/mozilla/sccache/release/v0.14.0 |
| houseabsolute/actions-rust-cross | https://github.com/houseabsolute/actions-rust-cross |
| rust-build-package-release-action | https://github.com/michaelklishin/rust-build-package-release-action |
| GitHub Actions runner-images | https://github.com/actions/runner-images |
| GitHub Actions runner 定价 | https://docs.github.com/billing/reference/actions-runner-pricing |
| GitHub Actions 2026 定价变更 | https://dev.to/shubhamoriginx/github-actions-changed-pricing-in-2026-heres-exactly-what-youre-paying-now-51db |
| Rust musl 静态编译指南 | https://oneuptime.com/blog/post/2026-03-04-compile-rust-musl-static-binaries-rhel/view |
| Rust 生产部署指南 | https://oneuptime.com/blog/post/2026-02-01-rust-deploy-production/view |
| musl malloc 性能分析 | https://raniz.blog/2025-02-06_rust-musl-malloc/ |
| mimalloc for musl (Rspack) | https://github.com/web-infra-dev/rspack/pull/6071 |
| mimalloc 静态链接 (Tweag) | https://tweag.io/blog/2023-08-10-rust-static-link-with-mimalloc/ |
| Zigbuild 性能提升案例 | https://www.drmhse.com/posts/fast-rust-docker-builds-with-zigbuild/ |
| GitHub Actions Rust CI/CD 指南 | https://ahmedjama.com/blog/2025/12/cross-platform-rust-pipeline-github-actions |
| sccache + GitHub Actions | https://depot.dev/blog/sccache-in-github-actions |
| Homebrew Tap 创建指南 | https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap |
| Homebrew Tap 分发指南 | https://casraf.dev/2025/01/distribute-open-source-tools-with-homebrew-taps-a-beginners-guide |
| Rust CLI Homebrew 分发经验 | https://ivaniscoding.github.io/posts/rustpackaging2/ |
| nextest-rs musl 安装器问题 | https://github.com/nextest-rs/nextest/issues/1326 |
| nix-community/nix-init | https://github.com/nix-community/nix-init |
| Arch Wiki PKGBUILD | https://wiki.archlinux.org/title/PKGBUILD |
