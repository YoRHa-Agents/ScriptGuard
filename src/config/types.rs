use std::path::PathBuf;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub version: u32,
    pub global: GlobalConfig,
    pub web: WebConfig,
    #[serde(default, rename = "guard")]
    pub guards: Vec<GuardRule>,
    #[serde(default)]
    pub secrets: SecretsConfig,
    #[serde(default)]
    pub sync: Option<SyncConfig>,
    #[serde(default)]
    pub deploy: Option<DeployConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalConfig {
    pub log_level: String,
    pub data_dir: String,
    #[serde(default = "default_original_store")]
    pub original_store: String,
    #[serde(default = "default_max_versions")]
    pub max_versions: usize,
    #[serde(default = "default_hash_check_interval")]
    pub hash_check_interval: u64,
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
    #[serde(default)]
    pub retention: RetentionPolicy,
}

fn default_original_store() -> String { "~/.local/share/scriptguard/originals".into() }
fn default_max_versions() -> usize { 50 }
fn default_hash_check_interval() -> u64 { 60 }
fn default_debounce_ms() -> u64 { 500 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionPolicy {
    #[serde(default = "default_retention_mode")]
    pub mode: RetentionMode,
    #[serde(default = "default_prune_interval")]
    pub prune_interval_secs: u64,
    #[serde(default = "default_max_versions")]
    pub keep_versions: usize,
    #[serde(default)]
    pub keep_days: u32,
    #[serde(default)]
    pub max_disk_mb: u64,
    #[serde(default = "default_true")]
    pub protect_manual_backups: bool,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            mode: RetentionMode::Periodic,
            prune_interval_secs: 86400,
            keep_versions: 50,
            keep_days: 90,
            max_disk_mb: 500,
            protect_manual_backups: true,
        }
    }
}

fn default_retention_mode() -> RetentionMode { RetentionMode::Periodic }
fn default_prune_interval() -> u64 { 86400 }
fn default_true() -> bool { true }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RetentionMode {
    Manual,
    Periodic,
    Threshold,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub tls: bool,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
}

fn default_bind() -> String { "127.0.0.1".into() }
fn default_port() -> u16 { 9876 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardRule {
    pub name: String,
    pub path: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub method: String,
    pub wrapper: Option<String>,
    pub content: Option<String>,
    pub post_restore_cmd: Option<String>,
}

impl GuardRule {
    pub fn injection_method(&self) -> InjectionMethod {
        match self.method.as_str() {
            "redirect" => InjectionMethod::Redirect {
                wrapper_template: self.wrapper.clone().unwrap_or_default(),
            },
            "prepend" => InjectionMethod::Prepend {
                content: self.content.clone().unwrap_or_default(),
            },
            "append" => InjectionMethod::Append {
                content: self.content.clone().unwrap_or_default(),
            },
            "replace" => InjectionMethod::Replace {
                content: self.content.clone().unwrap_or_default(),
            },
            _ => InjectionMethod::Prepend {
                content: self.content.clone().unwrap_or_default(),
            },
        }
    }

    pub fn expanded_path(&self) -> PathBuf {
        PathBuf::from(shellexpand::tilde(&self.path).into_owned())
    }
}

#[derive(Debug, Clone)]
pub enum InjectionMethod {
    Redirect { wrapper_template: String },
    Prepend { content: String },
    Append { content: String },
    Replace { content: String },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SecretsConfig {
    #[serde(default = "default_secret_backend")]
    pub backend: String,
    pub age_identity: Option<String>,
    pub age_recipients: Option<String>,
}

fn default_secret_backend() -> String { "keyring".into() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConfig {
    pub enabled: bool,
    pub method: String,
    pub git: Option<GitSyncConfig>,
    pub s3: Option<S3SyncConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitSyncConfig {
    pub remote: String,
    pub branch: String,
    #[serde(default)]
    pub auto_push_interval: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct S3SyncConfig {
    pub endpoint: Option<String>,
    pub bucket: Option<String>,
    pub prefix: Option<String>,
    pub access_key_ref: Option<String>,
    pub secret_key_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployConfig {
    #[serde(default = "default_true")]
    pub include_config: bool,
    #[serde(default = "default_true")]
    pub include_wrapper_templates: bool,
    #[serde(default)]
    pub include_version_history: bool,
    #[serde(default)]
    pub include_originals: bool,
    #[serde(default = "default_export_format")]
    pub export_format: String,
    pub ssh: Option<SshDefaults>,
    #[serde(default)]
    pub hosts: Vec<HostEntry>,
}

fn default_export_format() -> String { "tar.gz".into() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshDefaults {
    #[serde(default)]
    pub user: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub identity_file: String,
    #[serde(default = "default_remote_config_dir")]
    pub remote_config_dir: String,
    #[serde(default = "default_remote_data_dir")]
    pub remote_data_dir: String,
    #[serde(default = "default_true")]
    pub auto_reload: bool,
}

fn default_ssh_port() -> u16 { 22 }
fn default_remote_config_dir() -> String { "~/.config/scriptguard".into() }
fn default_remote_data_dir() -> String { "~/.local/share/scriptguard".into() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostEntry {
    pub alias: String,
    pub host: String,
    #[serde(default)]
    pub user: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default = "default_true")]
    pub skip_secrets: bool,
}
