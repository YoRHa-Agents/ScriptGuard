use std::sync::Arc;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Json},
    routing::{get, post, delete},
    Router,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, RwLock};
use tower_http::cors::CorsLayer;

use crate::config::AppConfig;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<RwLock<AppConfig>>,
    pub start_time: std::time::Instant,
    pub event_tx: broadcast::Sender<SseEvent>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SseEvent {
    pub id: u64,
    pub timestamp: String,
    pub kind: String,
    pub message: String,
}

#[derive(Serialize)]
struct StatusResponse {
    uptime_secs: u64,
    watched_files: usize,
    active_guards: usize,
    version: String,
}

#[derive(Serialize)]
struct FileInfo {
    name: String,
    path: String,
    enabled: bool,
    status: String,
    method: String,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: String,
    message: String,
    details: Option<String>,
}

#[derive(Serialize)]
struct OkResponse {
    ok: bool,
}

#[derive(Deserialize)]
pub struct CreateRuleRequest {
    pub name: String,
    pub path: String,
    pub method: String,
    pub enabled: Option<bool>,
    pub wrapper: Option<String>,
    pub content: Option<String>,
}

fn api_error(code: &str, message: &str, status: StatusCode) -> impl IntoResponse {
    (
        status,
        Json(ErrorResponse {
            error: ErrorDetail {
                code: code.into(),
                message: message.into(),
                details: None,
            },
        }),
    )
}

async fn get_status(State(state): State<AppState>) -> Json<StatusResponse> {
    let config = state.config.read().await;
    let active = config.guards.iter().filter(|g| g.enabled).count();
    Json(StatusResponse {
        uptime_secs: state.start_time.elapsed().as_secs(),
        watched_files: config.guards.len(),
        active_guards: active,
        version: env!("CARGO_PKG_VERSION").into(),
    })
}

async fn list_files(State(state): State<AppState>) -> Json<Vec<FileInfo>> {
    let config = state.config.read().await;
    let files: Vec<FileInfo> = config.guards.iter().map(|g| FileInfo {
        name: g.name.clone(),
        path: g.path.clone(),
        enabled: g.enabled,
        status: if g.enabled { "healthy".into() } else { "disabled".into() },
        method: g.method.clone(),
    }).collect();
    Json(files)
}

async fn get_file(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let config = state.config.read().await;
    match config.guards.iter().find(|g| g.name == name) {
        Some(g) => Ok(Json(serde_json::json!({
            "name": g.name,
            "path": g.path,
            "method": g.method,
            "enabled": g.enabled,
            "wrapper": g.wrapper,
            "content": g.content,
        }))),
        None => Err(api_error(
            "RULE_NOT_FOUND",
            &format!("Guard rule '{}' not found", name),
            StatusCode::NOT_FOUND,
        )),
    }
}

async fn list_rules(State(state): State<AppState>) -> Json<Vec<serde_json::Value>> {
    let config = state.config.read().await;
    let rules: Vec<serde_json::Value> = config.guards.iter().map(|g| {
        serde_json::json!({
            "name": g.name,
            "path": g.path,
            "method": g.method,
            "enabled": g.enabled,
            "wrapper": g.wrapper,
            "content": g.content,
        })
    }).collect();
    Json(rules)
}

async fn create_rule(
    State(state): State<AppState>,
    Json(req): Json<CreateRuleRequest>,
) -> impl IntoResponse {
    let mut config = state.config.write().await;
    if config.guards.iter().any(|g| g.name == req.name) {
        return Err(api_error(
            "RULE_EXISTS",
            &format!("Guard rule '{}' already exists", req.name),
            StatusCode::CONFLICT,
        ));
    }
    config.guards.push(crate::config::GuardRule {
        name: req.name.clone(),
        path: req.path,
        enabled: req.enabled.unwrap_or(true),
        method: req.method,
        wrapper: req.wrapper,
        content: req.content,
        post_restore_cmd: None,
    });
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "ok": true, "name": req.name }))))
}

async fn delete_rule(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let mut config = state.config.write().await;
    let idx = config.guards.iter().position(|g| g.name == name);
    match idx {
        Some(i) => {
            config.guards.remove(i);
            Ok(Json(OkResponse { ok: true }))
        }
        None => Err(api_error(
            "RULE_NOT_FOUND",
            &format!("Guard rule '{}' not found", name),
            StatusCode::NOT_FOUND,
        )),
    }
}

async fn get_config(State(state): State<AppState>) -> Json<serde_json::Value> {
    let config = state.config.read().await;
    let mut val = serde_json::to_value(&*config).unwrap_or_default();
    if let Some(obj) = val.as_object_mut() {
        obj.remove("secrets");
    }
    Json(val)
}

async fn reload_config(State(_state): State<AppState>) -> Json<OkResponse> {
    Json(OkResponse { ok: true })
}

async fn trigger_check(State(_state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "checked": 0, "restored": 0 }))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/status", get(get_status))
        .route("/api/files", get(list_files))
        .route("/api/files/{name}", get(get_file))
        .route("/api/rules", get(list_rules).post(create_rule))
        .route("/api/rules/{name}", delete(delete_rule))
        .route("/api/config", get(get_config))
        .route("/api/config/reload", post(reload_config))
        .route("/api/check", post(trigger_check))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

pub async fn start_server(web_config: &crate::config::WebConfig, state: AppState) -> anyhow::Result<()> {
    let addr = format!("{}:{}", web_config.bind, web_config.port);
    let router = build_router(state);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(addr = %addr, "web server listening");
    axum::serve(listener, router).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn test_state() -> AppState {
        let config = AppConfig {
            version: 3,
            global: crate::config::GlobalConfig {
                log_level: "info".into(),
                data_dir: "/tmp/sg".into(),
                original_store: "/tmp/sg/originals".into(),
                max_versions: 50,
                hash_check_interval: 60,
                debounce_ms: 500,
                retention: crate::config::RetentionPolicy::default(),
            },
            web: crate::config::WebConfig {
                enabled: true,
                bind: "127.0.0.1".into(),
                port: 9876,
                tls: false,
                tls_cert: None,
                tls_key: None,
            },
            guards: vec![
                crate::config::GuardRule {
                    name: "test-guard".into(),
                    path: "/tmp/test".into(),
                    enabled: true,
                    method: "redirect".into(),
                    wrapper: Some("#!/bin/bash\nexec {{original}} \"$@\"".into()),
                    content: None,
                    post_restore_cmd: None,
                },
            ],
            secrets: crate::config::SecretsConfig::default(),
            sync: None,
            deploy: None,
        };
        let (tx, _rx) = broadcast::channel(16);
        AppState {
            config: Arc::new(RwLock::new(config)),
            start_time: std::time::Instant::now(),
            event_tx: tx,
        }
    }

    #[tokio::test]
    async fn test_status_endpoint() {
        let app = build_router(test_state());
        let response = app
            .oneshot(Request::builder().uri("/api/status").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_list_files() {
        let app = build_router(test_state());
        let response = app
            .oneshot(Request::builder().uri("/api/files").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_get_file_found() {
        let app = build_router(test_state());
        let response = app
            .oneshot(Request::builder().uri("/api/files/test-guard").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_get_file_not_found() {
        let app = build_router(test_state());
        let response = app
            .oneshot(Request::builder().uri("/api/files/nonexistent").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn test_list_rules() {
        let app = build_router(test_state());
        let response = app
            .oneshot(Request::builder().uri("/api/rules").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_get_config_sanitized() {
        let app = build_router(test_state());
        let response = app
            .oneshot(Request::builder().uri("/api/config").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(val.get("secrets").is_none());
    }
}
