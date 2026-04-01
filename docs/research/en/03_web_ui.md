# Web Management UI Research Report

> **Project**: ScriptGuard — Rust file-guarding daemon  
> **Date**: 2026-03-31  
> **Version**: v1.0

---

## 1. Executive Summary

ScriptGuard requires an embedded web management interface for monitoring file guard rules, viewing real-time file change events, managing configuration, and triggering version rollback. The UI must be compiled into a single binary with no separate frontend deployment.

After comprehensive research into Rust web frameworks, frontend embedding strategies, and real-time event push mechanisms, the **recommended stack** is:

- **Web Framework**: **axum** — tokio-native, lowest memory footprint, smallest binary size (3–5 MB), built-in SSE/WebSocket support, maintained by the tokio-rs team ([GitHub][axum-gh])
- **Frontend Embedding**: **htmx + askama** — compile-time templates, zero JavaScript build chain, HTML fragments embedded in binary, lowest development complexity
- **Real-time Push**: **SSE (Server-Sent Events)** — file change events are a unidirectional server→client push scenario; SSE has built-in auto-reconnect, simple implementation, and covers 80% of real-time use cases ([PkgPulse, 2026][sse-vs-ws])

---

## 2. Rust Web Framework Comparison

### 2.1 Overview Table

| Dimension | **axum** | **actix-web** | **warp** |
|-----------|----------|---------------|----------|
| **GitHub Stars** | 25,446 ([GitHub][axum-gh]) | ~24,500 ([GitHub][actix-gh]) | 10,269 ([GitHub][warp-gh]) |
| **Contributors** | 410 ([GitHub][axum-gh]) | 380 ([GitHub][actix-gh]) | 180 ([GitHub][warp-gh]) |
| **Latest Version** | axum-core v0.5.6 (Dec 2025) ([GitHub][axum-gh]) | v4.13.0 (Feb 2026) ([GitHub][actix-gh]) | v0.4.1 (Aug 2025) ([GitHub][warp-gh]) |
| **Last Activity** | 2026-03-25 push ([GitHub][axum-gh]) | 2026-03-29 push ([GitHub][actix-gh]) | 2026-01-28 push ([GitHub][warp-gh]) |
| **Async Runtime** | tokio (native) | actix-rt (tokio-based) | tokio (native) |
| **Binary Size** | 3–5 MB ([Reintech, 2026][reintech]) | 4–6 MB ([Reintech, 2026][reintech]) | 3–5 MB (hyper-based, similar to axum) |
| **Throughput** | ~780K req/s ([Reintech, 2026][reintech]) | ~850K req/s ([Reintech, 2026][reintech]) | Lower than axum/actix (filter overhead) |
| **Memory Usage** | Lowest ([Medium, 2026][medium-actix-axum]) | Higher (actor system overhead) ([Markaicode, 2025][markaicode]) | Moderate |
| **SSE Support** | ✅ Built-in `axum::response::sse` ([docs.rs][axum-sse]) | ✅ Via `actix-sse` crate ([crates.io][actix-sse-crate]) | ✅ Via `warp::sse` |
| **WebSocket Support** | ✅ Built-in `axum::extract::ws` | ✅ Built-in, mature | ✅ Built-in `warp::ws` |
| **Middleware** | Tower service/layer, composable ([Reintech, 2026][reintech]) | Custom middleware system, feature-rich | Filter chain composition |
| **Error Handling** | Type-safe, compile-time extractor checks | Manual error handling, flexible but verbose | Filter rejection system, type-safe |
| **Documentation** | Good, continuously improving ([Red Sky Digital, 2025][redsky]) | Excellent, most mature | Average, fewer examples |
| **Learning Curve** | Moderate | Steeper (actor model) ([Reintech, 2026][reintech]) | Moderate (unique filter concept) |

### 2.2 Detailed Analysis

#### axum

Developed and maintained by the tokio-rs team, built on tokio and hyper. Core advantages include:

- **Seamless tokio ecosystem integration**: No runtime adaptation layer needed, naturally compatible with ScriptGuard's tokio-based file monitoring architecture
- **Tower middleware reuse**: Direct access to tower-http's compression, tracing, cors, and other middleware
- **Compile-time type safety**: Extractor system validates request parameter types at compile time
- **Highest community activity**: 25,446 stars, 410 contributors, frequent updates ([GitHub][axum-gh])

#### actix-web

actix-web has been the long-standing performance benchmark leader:

- **Highest throughput**: ~850K req/s, ranked #1 in 15 out of 22 tests in HttpArena benchmarks ([dev.to, 2026][httparena])
- **Mature ecosystem**: 474 releases, comprehensive documentation ([GitHub][actix-gh])
- **Actor model overhead**: actix-rt is built on tokio but introduces an additional abstraction layer, increasing memory usage and binary size
- **Steeper learning curve**: Actor system concepts are unfriendly to newcomers

#### warp

warp uses a functional filter composition pattern:

- **Declarative routing**: Filter chain composition provides elegant route definition ([Red Sky Digital, 2025][redsky])
- **Declining maintenance activity**: Only 180 contributors, last push 2 months ago, 230 open issues ([GitHub][warp-gh])
- **Limited use cases**: Better suited for microservices and serverless; less intuitive for complex management interfaces

### 2.3 Framework Recommendation

**Recommended: axum**. Rationale:

1. Tokio-native, seamlessly integrating with ScriptGuard's existing async architecture
2. Smallest binary size (3–5 MB), meeting embedded daemon requirements
3. Built-in SSE and WebSocket support with no extra dependencies
4. Most active community, ensuring long-term maintenance
5. Rich Tower middleware ecosystem for quickly adding tracing, compression, etc.

---

## 3. Frontend Embedding Strategies

### 3.1 Comparison Table

| Strategy | Dev Complexity | Binary Size Impact | Hot Reload (Dev) | Toolchain Req. | Maintenance Cost |
|----------|---------------|-------------------|-----------------|----------------|-----------------|
| **rust-embed + SPA** (React/Vue) | Medium-High | +2–10 MB (depends on SPA size) | ✅ (dev server proxy) | Node.js + frontend toolchain | Medium-High |
| **askama** (compile-time templates) | Low-Medium | +Minimal (~KB range) | ❌ (recompile required) | Rust only | Low |
| **tera** (runtime templates) | Medium | +Minimal (template files embedded) | ✅ (runtime loading) | Rust only | Low-Medium |
| **htmx + askama** | Low | +Minimal (~KB range) | ❌ (recompile required) | Rust + HTML only | Lowest |
| **htmx + tera** | Low-Medium | +Minimal | ✅ (runtime loading) | Rust + HTML only | Low |
| **Leptos** (full-stack Rust) | High | +1–3 MB (WASM) | ✅ (cargo-leptos) | Rust + WASM toolchain | Medium |
| **Dioxus** (cross-platform Rust) | High | +2–5 MB (WASM) | ✅ (dx serve) | Rust + WASM toolchain | Medium-High |

### 3.2 Detailed Analysis

#### rust-embed + SPA (React/Vue/Vanilla)

Uses the `rust-embed` crate (v8.11.0, 28M+ downloads, [crates.io][rust-embed-crate]) to embed frontend build artifacts (HTML/CSS/JS) into the binary at compile time.

**Pros**:
- Full freedom in choosing frontend technology; rich UI component ecosystem
- `spa-rs` crate provides out-of-the-box SPA embedding support ([crates.io][spa-rs-crate])
- `rust-embed-for-web` offers pre-compression and ETag optimizations ([GitHub][rust-embed-web-gh])
- Development hot-reload via reverse proxy to frontend dev server

**Cons**:
- Introduces Node.js build dependency, increasing CI/CD complexity
- SPA bundle size significantly increases binary (React minimum ~150KB gzip; with business code and deps can reach 2–10 MB)
- Separate frontend/backend development, longer debugging chain

#### askama (Compile-time Templates)

askama (v0.15.6, 28M+ downloads, [crates.io][askama-crate]) is a Jinja-based compile-time template engine.

**Pros**:
- Generates Rust code at compile time, type-safe, zero runtime overhead ([Leapcell, 2025][leapcell-templates])
- Template errors caught at compile time ([Leapcell, 2025][leapcell-tradeoffs])
- Template content compiled into binary, no external files needed
- Good integration support with axum ([askama docs][askama-docs])

**Cons**:
- Template changes require recompilation
- Template inheritance requires duplicating base template variables in every page's Rust struct ([Evan Schwartz, 2024][mash-stack])
- Pure server-side rendering; interactivity depends on additional solutions

#### tera (Runtime Templates)

tera uses the same Jinja syntax as askama but parses templates at runtime.

**Pros**:
- Runtime flexibility: templates can be loaded from external files or modified at runtime ([Leapcell, 2025][leapcell-tradeoffs])
- No recompilation needed for template changes during development

**Cons**:
- Template errors only appear at runtime ([Leapcell, 2025][leapcell-tradeoffs])
- Slight runtime performance overhead
- Embedding in binary requires additional handling (via `include_str!` or rust-embed)

#### htmx + Templates (askama/tera)

htmx is a lightweight JavaScript library (~14KB gzip) that declaratively enables AJAX requests and partial page updates through HTML attributes.

**Pros**:
- **Lowest development complexity**: No frontend build toolchain needed, pure HTML + htmx attributes ([Matt Righetti, 2024][axum-askama-htmx])
- **Good interactivity**: htmx handles client-side interactions; server returns only HTML fragments
- **Minimal binary size impact**: htmx.min.js ~14KB, templates compiled into binary
- **Production-proven**: Multiple production projects built with the MASH stack — (M)aud/(A)skama + (S)qlx + (H)tmx ([Evan Schwartz, 2024][mash-stack])
- **Progressive enhancement**: Basic functionality works even without JavaScript

**Cons**:
- Complex interaction scenarios (e.g., drag-and-drop, complex form validation) may require additional JavaScript
- Performance inferior to SPA for high-frequency DOM update scenarios

#### Leptos / Dioxus (Rust-native Frontend)

Leptos (20,399 stars, [GitHub][leptos-gh]) and Dioxus (35,232 stars, [GitHub][dioxus-gh]) are Rust-native full-stack frontend frameworks.

**Leptos**:
- Fine-grained reactivity similar to SolidJS ([Reintech, 2026][reintech-leptos])
- Minimal WASM bundle starting around 25KB gzip ([Reintech, 2026][reintech-leptos])
- Server functions allow calling backend logic directly from components
- Supports SSR and progressive hydration

**Dioxus**:
- React-style API targeting cross-platform (web, desktop, mobile, TUI) ([Reintech, 2026][reintech-leptos])
- Larger community (35K stars), but less web-focused than Leptos

**Shared drawbacks**:
- Steep learning curve requiring WASM toolchain mastery
- Significantly increased compile times
- Over-engineering for a simple management interface
- Ecosystem still rapidly iterating; API stability inferior to traditional approaches

### 3.3 Strategy Recommendation

**Recommended: htmx + askama**. Rationale:

1. **Lowest development complexity**: No Node.js, no frontend build toolchain, no WASM
2. **Minimal binary size impact**: htmx.min.js ~14KB + compile-time templates, negligible total addition
3. **Mature axum integration**: Extensive real-world case studies ([Matt Righetti, 2024][axum-askama-htmx])
4. **Fits ScriptGuard requirements**: Management UI interactions (viewing lists, triggering actions, real-time updates) are fully within htmx's capabilities
5. **Type safety**: askama catches template errors at compile time, preventing runtime errors
6. **Single toolchain**: Only Rust + cargo needed, simplifying CI/CD

---

## 4. Real-time Event Push (WebSocket vs SSE)

### 4.1 SSE vs WebSocket Comparison Table

| Dimension | **SSE** | **WebSocket** |
|-----------|---------|---------------|
| **Direction** | Unidirectional (Server → Client) | Bidirectional |
| **Protocol** | HTTP/1.1 or HTTP/2 | WebSocket (separate protocol, HTTP upgrade) |
| **Auto-reconnect** | ✅ Browser built-in | ❌ Manual implementation required |
| **Binary Data** | ❌ Text only | ✅ Binary + Text |
| **HTTP/2 Multiplexing** | ✅ Full support | ❌ Cannot leverage |
| **Browser Support** | 97% ([WebSocket.org, 2025][ws-org]) | 99%+ ([WebSocket.org, 2025][ws-org]) |
| **Connection Limit** | 6 per domain (HTTP/1.1) | No browser limit |
| **Proxy/CDN Compat.** | ✅ Excellent | ⚠️ Good (requires modern CDNs) |
| **Implementation Complexity** | Low | Medium-High |
| **Latency** | ~50ms (HTTP overhead) | ~12ms ([Metatech, 2025][metatech]) |
| **Throughput** | Moderate | 45,000 msg/s ([Metatech, 2025][metatech]) |
| **Memory per Connection** | Low (HTTP connection) | ~2.1KB/connection ([Metatech, 2025][metatech]) |

### 4.2 ScriptGuard Scenario Analysis

ScriptGuard's real-time push requirements:

- **File change event notifications**: Push events to Web UI when monitored files change
- **Event frequency**: Low to moderate (file changes are typically not high-frequency events)
- **Communication direction**: Primarily server→client push; client rarely needs to send messages to server
- **Client count**: Small number of administrators viewing simultaneously (typically 1–5)

### 4.3 SSE Implementation in axum

axum provides native SSE support with concise implementation ([docs.rs][axum-sse]):

```rust
use axum::response::sse::{Event, Sse, KeepAlive};

async fn sse_handler(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = BroadcastStream::new(state.file_events_tx.subscribe())
        .map(|event| {
            Ok(Event::default()
                .event("file_change")
                .data(serde_json::to_string(&event)?))
        });
    Sse::new(stream).keep_alive(KeepAlive::default())
}
```

2025 improvements include: runtime independence ([GitHub PR #3154][axum-sse-pr1]) and custom binary data support ([GitHub PR #3425][axum-sse-pr2]).

### 4.4 SSE Implementation in actix-web

actix-web provides SSE support through the standalone `actix-sse` crate (v0.1.0, July 2025) ([crates.io][actix-sse-crate]):

```rust
#[get("/events")]
async fn events() -> impl Responder {
    let event_stream = /* ... */;
    actix_sse::Sse::from_stream(event_stream)
        .with_keep_alive(Duration::from_secs(5))
}
```

### 4.5 Recommendation

**Recommended: SSE (Server-Sent Events)**. Rationale:

1. **Scenario match**: File change notifications are a textbook unidirectional push scenario; SSE is the perfect fit
2. **Simple implementation**: axum has built-in support; minimal code, low maintenance cost
3. **Auto-reconnect**: Browser natively supports reconnection after disconnection, requiring no extra code
4. **htmx integration**: htmx natively supports SSE (`hx-ext="sse"`), seamlessly complementing the recommended frontend strategy
5. **Low resource usage**: Based on standard HTTP connections, no WebSocket upgrade state to maintain
6. **Covers 80% of use cases**: "In 2026, SSE covers 80% of real-time use cases that developers reach for WebSockets for, with far less infrastructure complexity" ([PkgPulse, 2026][sse-vs-ws])

> **Note**: If bidirectional communication is needed in the future (e.g., real-time collaborative config editing), a WebSocket endpoint can be added alongside SSE — the two are not mutually exclusive.

---

## 5. Recommendations for ScriptGuard

### 5.1 Technology Stack Summary

| Component | Recommendation | Fallback |
|-----------|---------------|----------|
| **Web Framework** | axum | actix-web |
| **Template Engine** | askama (compile-time) | tera (runtime) |
| **Frontend Interaction** | htmx | Vanilla JS / Alpine.js |
| **CSS Framework** | Tailwind CSS (CDN) or PicoCSS | Custom embedded CSS |
| **Real-time Push** | SSE | WebSocket |
| **Static Asset Embedding** | rust-embed (for htmx.min.js and CSS) | include_bytes! |

### 5.2 Estimated Binary Size Impact

| Component | Size Increase |
|-----------|--------------|
| axum + tokio (base) | ~3–5 MB |
| askama templates | ~10–50 KB |
| htmx.min.js | ~14 KB (before gzip) |
| CSS styles | ~5–20 KB |
| **Total Additional Overhead** | **~3.5–5.5 MB** |

### 5.3 Architecture Overview

```
ScriptGuard Binary
├── Core Daemon (file watching, guard rules)
├── Web Server (axum)
│   ├── API Routes (/api/*)
│   │   ├── GET /api/files — List monitored files
│   │   ├── GET /api/rules — List guard rules
│   │   ├── POST /api/rules — Add rule
│   │   ├── DELETE /api/rules/:id — Remove rule
│   │   ├── GET /api/history/:file — Version history
│   │   └── POST /api/rollback/:file — Trigger rollback
│   ├── SSE Endpoint (/events)
│   │   └── Real-time file change event push
│   ├── HTML Pages (askama templates)
│   │   ├── Dashboard — Overview page
│   │   ├── Files — File monitoring list
│   │   ├── Rules — Rule management
│   │   └── History — Version history
│   └── Static Assets (rust-embed)
│       ├── htmx.min.js
│       └── styles.css
```

### 5.4 Suggested Development Roadmap

1. **Phase 1**: axum foundation setup + basic API routes
2. **Phase 2**: askama templates + htmx integration, implementing basic pages
3. **Phase 3**: SSE real-time event push
4. **Phase 4**: Version history viewing and rollback functionality
5. **Phase 5**: UI polish and error handling improvements

---

## 6. References

[axum-gh]: https://github.com/tokio-rs/axum "tokio-rs/axum — GitHub (25,446 stars, 410 contributors)"
[actix-gh]: https://github.com/actix/actix-web "actix/actix-web — GitHub (~24,500 stars, 380 contributors)"
[warp-gh]: https://github.com/seanmonstar/warp "seanmonstar/warp — GitHub (10,269 stars, 180 contributors)"
[reintech]: https://reintech.io/blog/axum-vs-actix-web-vs-rocket-rust-framework-comparison-2026 "Axum vs Actix-web vs Rocket: Rust Web Framework Comparison 2026 — Reintech"
[redsky]: https://redskydigital.com/au/comparing-axum-actix-and-warp-rust-web-frameworks-in-2025/ "Comparing Axum, Actix, and Warp: Rust Web Frameworks in 2025 — Red Sky Digital"
[medium-actix-axum]: https://medium.com/@abhinav.dobhal/actix-web-vs-e1e019714542 "Actix-web vs Axum in 2026 — Medium"
[markaicode]: https://markaicode.com/vs/rust-182-web-development-actix-web-vs-axum-framework-comparison-guide/ "Rust 1.82 Web Development: Actix-web vs Axum — Markaicode, 2025"
[httparena]: https://dev.to/fbio_reis_355b87b508598e/actix-web-1-in-15-out-of-22-tests-dissecting-the-benchmark-king-httparena-deep-dive-114g "Actix-web #1 in 15 Out of 22 Tests — HttpArena Deep Dive, 2026"
[axum-sse]: https://docs.rs/axum/latest/axum/response/sse/index.html "axum::response::sse — docs.rs"
[axum-sse-pr1]: https://github.com/tokio-rs/axum/pull/3154 "Make SSE less dependent on tokio — GitHub PR #3154"
[axum-sse-pr2]: https://github.com/tokio-rs/axum/pull/3425 "Support custom binary data in SSE Event — GitHub PR #3425"
[actix-sse-crate]: https://crates.io/crates/actix-sse "actix-sse v0.1.0 — crates.io"
[rust-embed-crate]: https://crates.io/crates/rust-embed "rust-embed v8.11.0 — crates.io (28M+ downloads)"
[spa-rs-crate]: https://crates.io/crates/spa-rs "spa-rs v0.8.6 — crates.io"
[rust-embed-web-gh]: https://github.com/amtoaer/rust-embed-for-web "rust-embed-for-web — GitHub"
[askama-crate]: https://crates.io/crates/askama "askama — crates.io (28M+ downloads)"
[askama-docs]: https://docs.rs/askama/latest/askama/ "askama — docs.rs"
[leapcell-templates]: https://leapcell.io/blog/seamless-server-side-templating-in-rust-web-applications-with-askama-and-tera "Server-Side Templating with Askama and Tera — Leapcell, 2025"
[leapcell-tradeoffs]: https://leapcell.io/blog/rust-template-engines-compile-time-vs-run-time-vs-macro-tradeoffs "Rust Template Engines: Compile-Time vs Run-Time — Leapcell, 2025"
[axum-askama-htmx]: https://mattrighetti.com/2024/12/05/axum-askama-htmx.html "Axum, Askama, HTMX — Matt Righetti, 2024"
[mash-stack]: https://emschwartz.me/building-a-fast-website-with-the-mash-stack-in-rust/ "Building a fast website with the MASH stack in Rust — Evan Schwartz, 2024"
[reintech-leptos]: https://reintech.io/blog/leptos-vs-yew-vs-dioxus-rust-frontend-framework-comparison-2026 "Leptos vs Yew vs Dioxus: Rust Frontend Framework Comparison 2026 — Reintech"
[leptos-gh]: https://github.com/leptos-rs/leptos "leptos-rs/leptos — GitHub (20,399 stars)"
[dioxus-gh]: https://github.com/DioxusLabs/dioxus "DioxusLabs/dioxus — GitHub (35,232 stars)"
[sse-vs-ws]: https://www.pkgpulse.com/blog/sse-vs-websocket-vs-long-polling-real-time-communication-2026 "SSE vs WebSocket vs Long Polling — PkgPulse, 2026"
[metatech]: https://www.metatech.dev/blog/2025-05-18-websocket-apis-vs-server-sent-events-performance-battle-2025 "WebSocket APIs vs SSE: Performance Battle 2025 — Metatech"
[ws-org]: https://websocket.org/comparisons/sse/ "WebSocket vs SSE: Which One Should You Use? — WebSocket.org"
[oneuptime-sse]: https://oneuptime.com/blog/post/2026-01-27-sse-vs-websockets/view "SSE vs WebSockets for Real-Time Communication — OneUptime, 2026"
