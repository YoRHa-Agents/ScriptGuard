# Cross-Platform Build & Distribution Research Report

> **Project**: ScriptGuard — Rust CLI + daemon  
> **Target platforms**: linux-x86_64, linux-aarch64, macos-aarch64 (Apple Silicon)  
> **Distribution format**: Single static binary per platform  
> **Research date**: 2026-03-31  
> **Last updated**: 2026-03-31T18:00:00+08:00

---

## Table of Contents

1. [Executive Summary](#1-executive-summary)
2. [cross-rs Analysis](#2-cross-rs-analysis)
3. [cargo-zigbuild Analysis](#3-cargo-zigbuild-analysis)
4. [Cross-Compilation Tool Comparison](#4-cross-compilation-tool-comparison)
5. [CI Pipeline Strategy](#5-ci-pipeline-strategy)
6. [Distribution Channels](#6-distribution-channels)
7. [Recommendations for ScriptGuard](#7-recommendations-for-scriptguard)
8. [References](#8-references)

---

## 1. Executive Summary

ScriptGuard must produce single static binaries for three target platforms (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `aarch64-apple-darwin`). After systematic research into cross-rs, cargo-zigbuild, CI build strategies, and distribution channels, the core conclusions are:

| Decision Point | Recommendation | Rationale |
|---|---|---|
| **Linux target builds** | cross-rs + musl | Produces fully static binaries; mature ecosystem (8K+ stars); robust musl support |
| **macOS target build** | Native macOS CI runner (`macos-15`) | cross-rs cannot compile darwin targets (Apple SDK license restriction); native compilation is most reliable |
| **CI platform** | GitHub Actions matrix build | Parallel builds for all 3 targets; tag-triggered release automation; sccache for incremental build acceleration |
| **Initial distribution** | GitHub Releases + install script | Covers all users with zero prerequisites |
| **Secondary distribution** | Homebrew Tap + cargo binstall | macOS users prefer Homebrew; Rust community uses binstall |
| **TLS implementation** | rustls (not OpenSSL) | Avoids OpenSSL complexity with musl static linking |
| **Memory allocator** | mimalloc | Addresses musl's default malloc multi-threaded performance degradation (3-30x gap) |

**Key risks and mitigations**:
- cross-rs latest release is v0.2.5 (2024), main branch is active but no stable new release → install from git recommended
- macOS runner costs ~10x Linux runners → use macOS runner only for macOS target; Linux targets use cross-rs on ubuntu runners
- musl malloc has poor multi-threaded performance → integrate mimalloc global allocator

> **Source**: Synthesized from sections 2-7 of this report

---

## 2. cross-rs Analysis

### 2.1 How It Works

cross-rs is a zero-setup cross-compilation tool based on Docker/Podman containers. It provides pre-built container images for each target platform, with each image containing a complete cross-compilation toolchain (GCC, binutils, libc, etc.). Users simply replace `cargo build` with `cross build` — no manual toolchain configuration required.

**Workflow**:
1. Parses the target triple (e.g., `aarch64-unknown-linux-musl`)
2. Pulls/starts the corresponding Docker container
3. Mounts the project source code into the container
4. Runs `cargo build --target <triple>` inside the container
5. Outputs build artifacts to the host's `target/` directory

```bash
# Installation (recommend installing from git for latest fixes)
cargo install cross --git https://github.com/cross-rs/cross

# Usage
cross build --release --target aarch64-unknown-linux-musl
```

> **Source**: [cross-rs/cross GitHub](https://github.com/cross-rs/cross)

### 2.2 Target Platform Support Status

| Target Triple | Status | libc | GCC Version | QEMU | Notes |
|---|---|---|---|---|---|
| `x86_64-unknown-linux-gnu` | ✅ Fully supported | glibc | 9.2.0+ | Not needed | Same architecture as host |
| `aarch64-unknown-linux-gnu` | ✅ Fully supported | glibc | 9.2.0+ | 5.1.0+ | QEMU user-mode emulation for tests |
| `x86_64-unknown-linux-musl` | ✅ Fully supported | musl 1.2.0 | 9.2.0 | Supported | Produces fully static binaries; static-pie default linkage |
| `aarch64-unknown-linux-musl` | ✅ Fully supported | musl 1.2.0 | 9.2.0 | 5.1.0 | Produces fully static binaries |
| `aarch64-apple-darwin` | ❌ Not supported | — | — | — | Licensing restrictions prevent macOS SDK distribution |

Other supported musl targets include: `arm-unknown-linux-musleabi`, `armv7-unknown-linux-musleabihf`, `i686-unknown-linux-musl`, etc.

> **Source**: [cross-rs/cross PR #753 — target validation](https://github.com/cross-rs/cross/pull/753), [cross-rs/cross-toolchains](https://github.com/cross-rs/cross-toolchains), [cross-rs PR #1063 — musl static-pie linkage](https://github.com/cross-rs/cross/pull/1063)

### 2.3 macOS Cross-Compilation Limitations

cross-rs **cannot** provide official Docker images for `*-apple-darwin` targets for the following reasons:

- **Licensing restrictions**: Apple's macOS SDK license prohibits redistribution on non-Apple hardware; the cross-rs team therefore cannot ship images containing the macOS SDK
- **osxcross workaround**: Users can self-package the macOS SDK using [osxcross](https://github.com/tpoechtrager/osxcross) and build custom Docker images, but this requires manual setup and the compliance status is a gray area
- **Recommended approach**: Compile darwin targets on native macOS hardware (e.g., macOS CI runners)

> **Source**: [cross-rs/cross-toolchains README](https://github.com/cross-rs/cross-toolchains) — "due to licensing reasons, we cannot provide images of `*-apple-darwin` targets"

### 2.4 musl Targets and Fully Static Binaries

For ScriptGuard's "single static binary" requirement, musl targets are the optimal choice for Linux:

- **Fully static linking**: Binaries compiled with musl libc have zero dynamic library dependencies; `ldd` reports "not a dynamic executable"
- **Cross-distro compatibility**: The same binary runs on Ubuntu, CentOS, Alpine, and any other Linux distribution
- **Container-friendly**: Enables `FROM scratch` Docker images (typically 5-10 MB)
- **TLS caveat**: Projects using `openssl-sys` need `features = ["vendored"]` or should switch to `rustls` (recommended)

**⚠️ musl Performance Caveat**:

musl's default malloc implementation has significant performance degradation in multi-threaded scenarios, with **3-30x slowdowns** reported for certain workloads. An alternative allocator is strongly recommended:

| Allocator | Multi-thread Perf Gain | Cross-platform | ScriptGuard Recommendation |
|---|---|---|---|
| musl default malloc | Baseline (1x) | Linux only | — |
| **mimalloc** | **~3x improvement** (Rspack benchmark: 6.39s → 1.70s) | ✅ Linux / macOS / Windows | ✅ Recommended |
| jemalloc | ~1.15x improvement | ⚠️ Linux / macOS (no Windows) | Alternative |

Integrating mimalloc is straightforward:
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
# musl static compilation
cross build --release --target x86_64-unknown-linux-musl
cross build --release --target aarch64-unknown-linux-musl

# Verify static linking
file target/x86_64-unknown-linux-musl/release/scriptguard
# Output: ELF 64-bit LSB executable, x86-64, statically linked
```

> **Source**: [Raniz' Blog — Performance of static Rust with MUSL](https://raniz.blog/2025-02-06_rust-musl-malloc/), [Rspack PR #6071 — mimalloc for musl](https://github.com/web-infra-dev/rspack/pull/6071), [Tweag — Supercharging Rust static executables with mimalloc](https://tweag.io/blog/2023-08-10-rust-static-link-with-mimalloc/)

### 2.5 Custom Docker Images

When a project requires additional system libraries (e.g., OpenSSL, zlib), cross-rs supports custom Docker images and pre-build hooks via `Cross.toml`:

**Option 1: pre-build commands** (install system libraries before building)
```toml
# Cross.toml
[build]
pre-build = [
    "dpkg --add-architecture $CROSS_DEB_ARCH",
    "apt-get update && apt-get --assume-yes install libssl-dev:$CROSS_DEB_ARCH"
]
```

**Option 2: Custom Dockerfile**
```toml
# Cross.toml
[target.aarch64-unknown-linux-musl]
dockerfile = { file = "./Dockerfile.aarch64", context = "." }
```

**Option 3: Pre-built custom image**
```toml
# Cross.toml
[target.x86_64-unknown-linux-musl]
image = "my-registry/my-cross-image:latest"
```

**Multi-target configuration**: Each target can have independent pre-build and image configuration, or you can set global defaults in the `[build]` section.

**Known issue**: In v0.2.5, an empty `pre-build` causes image lookup failures. Workaround: set `CROSS_BUILD_OPTS="--output=type=docker"`. Fixed in the main branch.

> **Source**: [cross-rs PR #678 — dockerfile and pre-build support](https://github.com/cross-rs/cross/pull/678), [cross-rs Issue #1526 — empty pre-build bug](https://github.com/cross-rs/cross/issues/1526), [cross-rs Issue #1244 — multi-target config](https://github.com/cross-rs/cross/issues/1244)

### 2.6 Version and Maintenance Status

| Property | Value |
|---|---|
| Latest stable release | v0.2.5 (February 2024) |
| Next version | v0.3.0 in development (no plan for v0.2.6 patch) |
| Repository activity | Last push 2026-03-25, actively maintained |
| GitHub Stars | 8,079+ |
| Contributors | 140+ |
| Forks | 444 |
| Open issues | 247 |
| Docker dependency | Required (Docker or Podman) |
| License | Apache License 2.0 |
| Known active issues | Docker image build CI failures on some targets; GLIBC compatibility issues reported |
| Zig backend integration | Supports zig cc as optional backend via [PR #880](https://github.com/cross-rs/cross/pull/880) |

**Note**: Although the latest tagged release is v0.2.5 from 2024, the main branch continues to receive PRs and fixes. The team is focused on v0.3.0 development rather than incremental patch releases. Installing from git is recommended for the latest fixes.

> **Source**: [cross-rs/cross GitHub](https://github.com/cross-rs/cross), [Issue #1718 — v0.2.6 release request](https://github.com/cross-rs/cross/issues/1718), [Issue #1675 — release build issues](https://github.com/cross-rs/cross/issues/1675)

---

## 3. cargo-zigbuild Analysis

### 3.1 How It Works

cargo-zigbuild is a Cargo subcommand that leverages Zig's built-in C/C++ cross-compiler as a linker. Zig's compiler toolchain natively supports dozens of target platforms, eliminating the need to install separate cross-compilation toolchains per target.

**Workflow**:
1. Replaces the system linker (ld) with Zig as the C compiler and linker
2. Handles C/C++ dependency compilation and linking via `zig cc --target=<triple>`
3. Rust code itself is still compiled by `rustc`; only the linking stage uses Zig

```bash
# Installation option 1: via Cargo
cargo install --locked cargo-zigbuild

# Installation option 2: via pip (auto-installs Zig)
pip install cargo-zigbuild

# Add target platforms
rustup target add aarch64-unknown-linux-gnu
rustup target add aarch64-apple-darwin

# Cross-compile
cargo zigbuild --release --target aarch64-unknown-linux-gnu
cargo zigbuild --release --target aarch64-apple-darwin
```

> **Source**: [rust-cross/cargo-zigbuild GitHub](https://github.com/rust-cross/cargo-zigbuild)

### 3.2 Advantages Over cross-rs

| Advantage | Details |
|---|---|
| **No Docker dependency** | Runs directly on the host; no Docker/Podman required |
| **Build speed** | 5-10x faster than Docker-based approaches (eliminates container startup and filesystem mount overhead) |
| **Toolchain size** | Zig toolchain is ~40-80 MB, far smaller than Docker images (500 MB - 2 GB per target) |
| **macOS target support** | Can cross-compile to macOS from Linux (via Docker images with pre-installed macOS SDK) |
| **Easy installation** | `pip install cargo-zigbuild` — single command (includes Zig installation) |
| **CI integration** | No Docker-in-Docker needed; runs directly, simplifying CI configuration |

> **Source**: [How We Achieved 5-10x Faster Rust Docker Builds with Zigbuild](https://www.drmhse.com/posts/fast-rust-docker-builds-with-zigbuild/), [cargo-dist Issue #74 — cross-compilation comparison](https://github.com/axodotdev/cargo-dist/issues/74)

### 3.3 macOS Target Support

cargo-zigbuild provides two ways to compile macOS targets from Linux:

**Option 1: Official Docker images (recommended for CI)**
```bash
docker run --rm -it -v $(pwd):/io -w /io ghcr.io/rust-cross/cargo-zigbuild \
  cargo zigbuild --release --target aarch64-apple-darwin
```

Docker image details:
- Image size: ~3.89 GB
- Pre-installed macOS SDK: MacOSX11.3.sdk (`SDKROOT=/opt/MacOSX11.3.sdk`)
- Pre-installed Rust: 1.85.0
- Pre-installed targets: Linux (gnu/musl), macOS (x86_64 + aarch64), Windows, etc.
- Built-in Zig version: 0.15.2

**Option 2: Local macOS SDK installation**
Requires manually obtaining the macOS SDK and configuring environment variables; compliance status is similarly a gray area.

**Note**: Although cargo-zigbuild can technically cross-compile macOS binaries from Linux, due to SDK compliance concerns and the inability to run macOS tests on Linux, native macOS CI runners are still recommended for CI scenarios.

> **Source**: [rust-cross/cargo-zigbuild GitHub — macOS cross-compilation](https://github.com/rust-cross/cargo-zigbuild), [ghcr.io image info](https://docker.aityp.com/image/ghcr.io/rust-cross/cargo-zigbuild:latest)

### 3.4 Known Limitations and Maturity

| Limitation | Impact | Severity |
|---|---|---|
| Zig compatibility | New linker flags in Rust nightly (e.g., `-znostart-stop-gc`) may not be supported by Zig | Medium — can be worked around with `RUSTFLAGS` |
| Initialization overhead | cargo-zigbuild itself has ~16-17x overhead compared to calling `zig cc` directly; version checking and process startup take nearly as long as compilation | Medium — more noticeable for small projects; negligible for large ones |
| C/C++ dependencies | Some complex C dependencies may not compile correctly through Zig | Medium — requires case-by-case testing |
| macOS SDK | Cross-compiling to macOS from Linux still requires the SDK; compliance is a gray area | Low — native CI runners available |
| Open issues | 18 (as of March 2026) | Low — actively maintained |

> **Source**: [cargo-zigbuild Issue #327 — nightly linking](https://github.com/rust-cross/cargo-zigbuild/issues/327), [Issue #244 — performance overhead](https://github.com/rust-cross/cargo-zigbuild/issues/244), [cargo-dist Issue #74 — described as "new kid on the block"](https://github.com/axodotdev/cargo-dist/issues/74)

### 3.5 Version and Maintenance Status

| Property | Value |
|---|---|
| Latest version | v0.22.1 (February 18, 2026) |
| Compatible Zig version | 0.15.2 (built into Docker image) |
| Repository activity | Last push 2026-03-25, actively maintained |
| GitHub Stars | 2,401+ |
| Total releases | 105 |
| Contributors | 40+ |
| Docker dependency | No (optional Docker image for macOS cross-compilation) |
| License | MIT |
| Installation channels | crates.io, PyPI, Docker Hub, Arch Linux extra |

Recent version history:
- v0.22.1 (2026-02-18) — fixed `exported_symbols_list` linker argument support
- v0.22.0 (2026-02-14)
- v0.21.8 (2026-02-12)
- v0.21.7 (2026-02-12)

> **Source**: [rust-cross/cargo-zigbuild GitHub](https://github.com/rust-cross/cargo-zigbuild), [PyPI cargo-zigbuild](https://pypi.org/project/cargo-zigbuild/), [Arch Linux package](https://archlinux.org/packages/extra/x86_64/cargo-zigbuild/)

---

## 4. Cross-Compilation Tool Comparison

### 4.1 Comprehensive Comparison Table

| Dimension | cross-rs | cargo-zigbuild | ScriptGuard Recommendation |
|---|---|---|---|
| **Linux x86_64 support** | ✅ Full (gnu + musl) | ✅ Full | Either works |
| **Linux aarch64 support** | ✅ Full (gnu + musl) | ✅ Full | Either works |
| **macOS aarch64 support** | ❌ Not officially supported | ⚠️ Requires SDK (Docker image available) | Use native CI compilation |
| **musl static linking** | ✅ Native support, static-pie default | ✅ Supported | cross-rs more mature |
| **Docker dependency** | Required | Not needed (optional for macOS) | zigbuild is lighter |
| **Build speed** | Slower (container overhead) | 5-10x faster | zigbuild wins |
| **Toolchain size** | Large (500MB+ per target) | Small (~60MB) | zigbuild wins |
| **Ecosystem maturity** | High (8K+ stars, 444 forks, 4+ years) | Medium-high (2.4K stars, 105 releases, active iteration) | cross-rs more stable |
| **CI integration** | Requires Docker-in-Docker or DinD service | Runs directly, no special requirements | zigbuild is simpler |
| **C dependency compatibility** | Excellent (full GCC toolchain) | Good (Zig has occasional incompatibilities) | cross-rs more reliable |
| **Custom system libraries** | ✅ pre-build hooks + custom Dockerfile | ⚠️ Depends on Zig built-in support | cross-rs more flexible |
| **Maintenance status** | Active (v0.3.0 in development) | Active (frequent releases) | Both viable |
| **Installation** | `cargo install cross --git ...` | `cargo install cargo-zigbuild` or `pip install` | zigbuild more flexible |
| **Test capability** | Built-in QEMU support for cross-compiled tests | Compile only, no test execution | cross-rs wins |

### 4.2 ScriptGuard Scenario Assessment

For ScriptGuard's build requirements (Rust CLI + daemon, minimal C dependencies), a **hybrid strategy** is recommended:

- **Linux targets**: Use **cross-rs + musl** — produces fully static binaries, mature and reliable, built-in QEMU support for running tests
- **macOS target**: Use **native macOS CI runner** — avoids cross-compilation complexity and SDK compliance concerns, enables direct test execution

Rationale for the hybrid strategy:
1. ScriptGuard primarily depends on native Rust libraries (notify, tokio, axum) with minimal C dependencies — cross-rs is sufficient
2. macOS binaries typically don't need full static linking (system dylibs are guaranteed compatible by macOS)
3. Native macOS runners can execute tests directly, ensuring functional correctness
4. If CI cost optimization is needed later, Linux builds can be switched to cargo-zigbuild (no Docker, faster)

> **Source**: Synthesized from cross-rs and cargo-zigbuild official documentation, and [cargo-dist Issue #74](https://github.com/axodotdev/cargo-dist/issues/74) community comparison discussion

---

## 5. CI Pipeline Strategy

### 5.1 GitHub Actions Matrix Build

Use a strategy matrix to build in parallel for all three target platforms:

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

> **Source**: [Building a cross platform Rust CI/CD pipeline with GitHub Actions](https://ahmedjama.com/blog/2025/12/cross-platform-rust-pipeline-github-actions), [houseabsolute/actions-rust-cross](https://github.com/houseabsolute/actions-rust-cross)

### 5.2 macOS ARM64 Runner Availability

| Runner Label | Architecture | Specs | Status | Notes |
|---|---|---|---|---|
| `macos-14` | Apple Silicon (M1) | 3 vCPU, 7 GB RAM | ⚠️ Deprecating | Deprecation starts July 6, 2026; fully unsupported Nov 2, 2026 |
| `macos-15` | Apple Silicon (M1/M2) | 3 vCPU, 7 GB RAM | ✅ Recommended | Current stable; pre-installs Rust 1.94.1 |
| `macos-15-xlarge` | Apple Silicon (M2) | 5 vCPU, 14 GB RAM | ✅ Available | Paid larger runner |
| `macos-latest` | Apple Silicon | 3 vCPU, 7 GB RAM | ✅ Recommended | Points to macOS 15 since Aug 2025 |
| `macos-26` (Tahoe) | Apple Silicon | 3 vCPU, 7 GB RAM | 🆕 GA | macOS 26 Tahoe, latest available |

**Deprecation timeline**:
- `macos-13`: Fully retired December 4, 2025
- `macos-14`: Deprecation begins July 6, 2026; fully unsupported November 2, 2026
- `macos-latest` label migrated to macOS 15 starting August 4, 2025

**Runner pricing (2026)**:

| Runner Type | Per-Minute Cost | Relative to Linux |
|---|---|---|
| Ubuntu (Linux) | $0.006/min | 1x (baseline) |
| Windows | $0.010/min | ~1.7x |
| macOS (standard) | $0.062/min | ~10x |

> **Source**: [actions/runner-images releases](https://github.com/actions/runner-images), [GitHub Actions runner pricing](https://docs.github.com/billing/reference/actions-runner-pricing), [GitHub Actions 2026 pricing changes](https://dev.to/shubhamoriginx/github-actions-changed-pricing-in-2026-heres-exactly-what-youre-paying-now-51db)

### 5.3 Native Compilation vs Cross-Compilation

| Dimension | Native (separate runner per platform) | Cross-compilation (single platform + cross/zigbuild) |
|---|---|---|
| **Build reliability** | High — no cross-compilation compatibility issues | Medium — may encounter toolchain incompatibilities |
| **macOS support** | Works directly | Requires macOS SDK (compliance concerns) |
| **CI cost** | Higher — macOS runners cost ~10x Linux runners | Low — Linux runners only |
| **Maintenance complexity** | Low — standard `cargo build` | Medium — must maintain cross-compilation toolchain |
| **Test capability** | Can run tests directly | Linux targets testable via QEMU; macOS targets untestable |
| **Build speed** | macOS runner startup slower (~30-60s) | Linux runner startup fast (~5-10s) |

**ScriptGuard recommendation**: **Hybrid strategy** — cross-compile Linux targets with cross-rs (saves cost), compile macOS target on native runner (ensures reliability).

**Per-release build cost estimate**:

| Target | Strategy | Runner | Est. Duration | Cost |
|---|---|---|---|---|
| linux-x86_64-musl | cross-rs | ubuntu-latest | ~5 min | $0.03 |
| linux-aarch64-musl | cross-rs | ubuntu-latest | ~8 min | $0.05 |
| macos-aarch64 | native | macos-15 | ~5 min | $0.31 |
| **Total** | | | ~18 min | **~$0.39** |

### 5.4 Caching Strategies

#### Recommended: sccache + Cargo Registry Cache

sccache is a compiler caching tool maintained by Mozilla (v0.14.0, February 2026), more efficient than caching the entire `target/` directory:

- **Fine-grained caching**: Caches individual compilation units (.o files), not the entire `target/` directory
- **Storage backend**: Uses GitHub Actions Cache API directly
- **Cross-job sharing**: Different build jobs can reuse the same compilation cache
- **New features**: v0.14.0 adds `SCCACHE_BASEDIRS` multi-directory configuration, Objective-C support

#### Caching Strategy Comparison

| Strategy | Cache Granularity | Cache Size | First Build | Incremental Build | Recommendation |
|---|---|---|---|---|---|
| No cache | — | 0 | Slow | Slow | ❌ |
| `actions/cache` + `target/` | Directory-level | Large (1-5 GB) | Slow | Medium | ⚠️ |
| `actions/cache` + registry | Dependency-level | Small (100-500 MB) | Slow | Medium-fast | ✅ |
| sccache | Compilation-unit-level | Medium (200-800 MB) | Medium | Fast | ✅✅ |
| **sccache + registry cache** | **Combined** | **Medium** | **Medium** | **Fastest** | **✅✅✅** |

> **Source**: [Fast Rust Builds with sccache and GitHub Actions](https://depot.dev/blog/sccache-in-github-actions), [mozilla/sccache GitHub](https://github.com/mozilla/sccache), [sccache v0.14.0 release](https://newreleases.io/project/github/mozilla/sccache/release/v0.14.0)

### 5.5 Release Automation

#### Option 1: softprops/action-gh-release (Recommended for MVP)

Tag-triggered automatic build and release workflow — see section 5.1 for the complete workflow example.

#### Option 2: cargo-dist (Recommended for Maturity Phase)

cargo-dist (v0.31.0, February 23, 2026; 1.0.0-rc.1 released January 2025, approaching stable) can fully automate the release pipeline:

```bash
# Initialize (generates CI config, install scripts, Homebrew formula, etc.)
cargo dist init

# Release (auto-builds, packages, uploads, publishes)
git tag v0.1.0
git push --tags
```

cargo-dist automatically handles:
- Release planning → multi-platform compilation → packaging
- Upload to GitHub Releases → release notes generation
- Homebrew formula generation (with linkage-based automatic dependency inference)
- Shell install script + PowerShell install script generation

#### Option 3: rust-build-package-release-action (New 2026 Tool)

Supports cargo-zigbuild cross-compilation, `.deb`/`.rpm`/`.apk`/`.dmg`/`.msi` packaging, Sigstore/cosign signing, SBOM generation.

> **Source**: [axodotdev/cargo-dist GitHub](https://github.com/axodotdev/cargo-dist), [cargo-dist documentation](https://axodotdev.github.io/cargo-dist), [michaelklishin/rust-build-package-release-action](https://github.com/michaelklishin/rust-build-package-release-action)

---

## 6. Distribution Channels

### 6.1 GitHub Releases + Shell Install Script

**curl | sh pattern**:
```bash
curl -fsSL https://raw.githubusercontent.com/user/scriptguard/main/install.sh | sh
```

The install script: detects OS/architecture → downloads the corresponding binary → extracts to `~/.local/bin` or `/usr/local/bin` → sets permissions.

- **Advantages**: Lowest installation friction; no package manager prerequisite
- **Disadvantages**: Security concerns (piping remote scripts); no auto-update; no uninstall management
- **musl note**: Install scripts cannot reliably detect the target system's libc type. Recommend defaulting to musl static binaries (compatible with all Linux distros including Alpine)

> **Source**: [nextest-rs/nextest Issue #1326 — installer on Alpine/musl](https://github.com/nextest-rs/nextest/issues/1326)

### 6.2 Homebrew Tap

Create a standalone `homebrew-tap` repository with a Homebrew formula:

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

Setup steps:
1. Create GitHub repository `homebrew-scriptguard`
2. Use `brew tap-new` to generate the directory structure
3. Add `scriptguard.rb` in the `Formula/` directory
4. Automate sha256 checksum updates in CI

- **Advantages**: Preferred installation method for macOS users; supports `brew upgrade` auto-update; Linuxbrew covers Linux
- **Disadvantages**: Requires maintaining a separate repository; formula updates need CI automation

> **Source**: [Homebrew Tap creation guide](https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap), [Homebrew and One-Line Installers for My Rust CLI](https://ivaniscoding.github.io/posts/rustpackaging2/), [Distribute Open-Source Tools with Homebrew Taps](https://casraf.dev/2025/01/distribute-open-source-tools-with-homebrew-taps-a-beginners-guide)

### 6.3 cargo binstall Integration

Add metadata to `Cargo.toml` so `cargo binstall` automatically downloads pre-compiled binaries from GitHub Releases:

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
# User installation (auto-downloads pre-compiled binary, no compilation needed)
cargo binstall scriptguard
```

- **Advantages**: Rust developer-friendly; auto-detects platform; falls back to `cargo install` source compilation; supports minisign signature verification
- **Disadvantages**: Requires pre-installed cargo-binstall; unfamiliar to non-Rust developers
- **Version note**: Currently v1.17.9 (2026-03-29); v1.8.0+ supports disabling strategies; v1.17.6+ supports signing configuration

> **Source**: [cargo-bins/cargo-binstall GitHub](https://github.com/cargo-bins/cargo-binstall)

### 6.4 cargo install (Source Compilation)

```bash
cargo install scriptguard
```

- **Advantages**: Standard Rust ecosystem approach; no pre-compiled binaries needed
- **Disadvantages**: Requires Rust toolchain; compilation takes minutes

### 6.5 AUR / Nix Package (Bonus Channels)

#### AUR (Arch User Repository)

Arch Linux users can install via AUR. Requires creating a `PKGBUILD` file:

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

- **Maintenance cost**: Low (only version number and checksum updates)
- **User reach**: Arch Linux / Manjaro users

#### Nix Flake

A Nix flake can be generated initially using `nix-init` and then manually refined:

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

- **Maintenance cost**: Medium (requires understanding of Nix ecosystem)
- **User reach**: NixOS users, developers using the Nix package manager

> **Source**: [nix-community/nix-init](https://github.com/nix-community/nix-init), [Arch Wiki — PKGBUILD](https://wiki.archlinux.org/title/PKGBUILD)

### 6.6 Distribution Channel Comparison Table

| Dimension | GitHub Releases + curl\|sh | Homebrew Tap | cargo binstall | cargo install | AUR | Nix Flake |
|---|---|---|---|---|---|---|
| **Installation friction** | ⭐ Very low | ⭐⭐ Low | ⭐⭐⭐ Medium | ⭐⭐⭐⭐ High | ⭐⭐ Low | ⭐⭐⭐ Medium |
| **Prerequisites** | curl, sh | Homebrew | cargo, cargo-binstall | Rust toolchain | AUR helper | Nix |
| **Auto-update** | ❌ None | ✅ `brew upgrade` | ❌ Manual reinstall | ❌ None | ✅ AUR helper | ✅ `nix flake update` |
| **Platform coverage** | ✅ All platforms | ✅ macOS + Linux | ✅ All platforms | ✅ All platforms | ⚠️ Arch-based only | ⚠️ Nix users only |
| **Target audience** | All users | macOS users / ops | Rust developers | Rust developers | Arch users | Nix users |
| **Security** | ⚠️ Pipe execution risk | ✅ Homebrew review | ✅ crates.io source | ✅ crates.io source | ⚠️ User-reviewed AUR | ✅ Reproducible builds |
| **Maintenance cost** | Low | Medium | Low | None | Low | Medium |
| **Install speed** | Fast (seconds) | Fast (seconds) | Fast (seconds) | Slow (minutes) | Fast (seconds) | Medium (first build slow) |

---

## 7. Recommendations for ScriptGuard

### 7.1 Build Strategy Summary

| Target Platform | Build Method | CI Runner | Tool | Artifact Type |
|---|---|---|---|---|
| `x86_64-unknown-linux-musl` | Cross-compilation | `ubuntu-latest` | cross-rs | Static binary |
| `aarch64-unknown-linux-musl` | Cross-compilation | `ubuntu-latest` | cross-rs | Static binary |
| `aarch64-apple-darwin` | Native compilation | `macos-15` | cargo build | Dynamic binary (macOS standard) |

### 7.2 Distribution Strategy Summary

| Phase | Channels | Priority |
|---|---|---|
| MVP (v0.1.0) | GitHub Releases + install script + cargo install | P0 |
| Growth (v0.2.0+) | Add Homebrew Tap + cargo binstall metadata | P1 |
| Maturity | Consider cargo-dist for full pipeline automation; optionally add AUR / Nix packages | P2 |

### 7.3 Key Decisions

| # | Decision | Rationale | Source |
|---|---|---|---|
| 1 | Use musl static linking for Linux | Ensures single-file distribution with zero runtime dependencies and cross-distro compatibility | [musl static compilation guide](https://oneuptime.com/blog/post/2026-03-04-compile-rust-musl-static-binaries-rhel/view) |
| 2 | Use native CI compilation for macOS | Avoids SDK compliance risks, ensures build reliability, enables direct test execution | [cross-rs/cross-toolchains](https://github.com/cross-rs/cross-toolchains) |
| 3 | Use sccache for CI acceleration | Fine-grained caching is more efficient than caching the `target/` directory | [mozilla/sccache](https://github.com/mozilla/sccache) |
| 4 | Integrate mimalloc allocator | Addresses musl's default malloc 3-30x multi-threaded performance degradation | [Raniz' Blog](https://raniz.blog/2025-02-06_rust-musl-malloc/) |
| 5 | cargo-dist as long-term goal | Unifies build, packaging, publishing, and Homebrew formula generation | [axodotdev/cargo-dist](https://github.com/axodotdev/cargo-dist) |
| 6 | Use rustls for TLS | Avoids OpenSSL complexity with musl static linking | [Rust musl best practices](https://dev.to/abhishekpareek/build-statically-linked-rust-binary-with-musl-and-avoid-a-common-pitfall-ahc) |

### 7.4 Release Profile Optimization

Recommended `Cargo.toml` release profile:

```toml
[profile.release]
opt-level = 3
lto = true
codegen-units = 1
panic = "abort"
strip = true
```

| Option | Effect | Build Time Impact |
|---|---|---|
| `opt-level = 3` | Maximum runtime performance optimization | Medium |
| `lto = true` | Link-Time Optimization; reduces binary size | High (significantly slower builds) |
| `codegen-units = 1` | Single codegen unit; enables more optimization opportunities | High |
| `panic = "abort"` | Abort on panic; eliminates unwind tables | Low |
| `strip = true` | Strips debug symbols | None |

With musl static binaries, these settings can reduce the final binary from ~20-30 MB to ~5-10 MB.

> **Source**: [How to Deploy Rust Applications to Production](https://oneuptime.com/blog/post/2026-02-01-rust-deploy-production/view)

---

## 8. References

| Source | URL |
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
| cargo-dist documentation | https://axodotdev.github.io/cargo-dist |
| cargo-dist Homebrew formula | https://formulae.brew.sh/formula/cargo-dist |
| cargo-dist Issue #74 — cross-compilation | https://github.com/axodotdev/cargo-dist/issues/74 |
| mozilla/sccache | https://github.com/mozilla/sccache |
| sccache v0.14.0 release | https://newreleases.io/project/github/mozilla/sccache/release/v0.14.0 |
| houseabsolute/actions-rust-cross | https://github.com/houseabsolute/actions-rust-cross |
| rust-build-package-release-action | https://github.com/michaelklishin/rust-build-package-release-action |
| GitHub Actions runner-images | https://github.com/actions/runner-images |
| GitHub Actions runner pricing | https://docs.github.com/billing/reference/actions-runner-pricing |
| GitHub Actions 2026 pricing changes | https://dev.to/shubhamoriginx/github-actions-changed-pricing-in-2026-heres-exactly-what-youre-paying-now-51db |
| Rust musl static compilation guide | https://oneuptime.com/blog/post/2026-03-04-compile-rust-musl-static-binaries-rhel/view |
| Rust production deployment guide | https://oneuptime.com/blog/post/2026-02-01-rust-deploy-production/view |
| musl malloc performance analysis | https://raniz.blog/2025-02-06_rust-musl-malloc/ |
| mimalloc for musl (Rspack) | https://github.com/web-infra-dev/rspack/pull/6071 |
| mimalloc static linking (Tweag) | https://tweag.io/blog/2023-08-10-rust-static-link-with-mimalloc/ |
| Zigbuild performance case study | https://www.drmhse.com/posts/fast-rust-docker-builds-with-zigbuild/ |
| GitHub Actions Rust CI/CD guide | https://ahmedjama.com/blog/2025/12/cross-platform-rust-pipeline-github-actions |
| sccache + GitHub Actions | https://depot.dev/blog/sccache-in-github-actions |
| Homebrew Tap creation guide | https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap |
| Homebrew Tap distribution guide | https://casraf.dev/2025/01/distribute-open-source-tools-with-homebrew-taps-a-beginners-guide |
| Rust CLI Homebrew distribution lessons | https://ivaniscoding.github.io/posts/rustpackaging2/ |
| nextest-rs musl installer issue | https://github.com/nextest-rs/nextest/issues/1326 |
| nix-community/nix-init | https://github.com/nix-community/nix-init |
| Arch Wiki PKGBUILD | https://wiki.archlinux.org/title/PKGBUILD |
