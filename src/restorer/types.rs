use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionEntry {
    pub hash: String,
    pub timestamp: DateTime<Utc>,
    pub source: VersionSource,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum VersionSource {
    UpstreamUpdate,
    ManualBackup,
    PreRestoreSnapshot,
    RedirectOriginal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PruneResult {
    pub versions_removed: usize,
    pub bytes_freed: u64,
    pub files_affected: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageStats {
    pub total_versions: usize,
    pub total_bytes: u64,
    pub originals_count: usize,
    pub originals_bytes: u64,
    pub oldest_version: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FileManifest {
    pub name: String,
    pub path: String,
    pub versions: Vec<VersionEntry>,
}

#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error("version not found: {0}")]
    VersionNotFound(String),
    #[error("file lock acquisition failed: {0}")]
    LockFailed(String),
    #[error("atomic rename failed: {0}")]
    AtomicRenameFailed(String),
    #[error("integrity check failed: expected {expected}, got {actual}")]
    IntegrityError { expected: String, actual: String },
    #[error("original file not found in store for: {0}")]
    OriginalNotFound(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
