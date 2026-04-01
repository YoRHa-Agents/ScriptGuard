use std::path::Path;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::info;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportBundle {
    pub created_at: String,
    pub hostname: String,
    pub version: String,
    pub guard_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployResult {
    pub files_transferred: usize,
    pub bytes_transferred: u64,
    pub guards_deployed: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum ImportStrategy {
    Merge,
    Overwrite,
}

pub fn export_config(config_path: &Path, output: &Path) -> Result<ExportBundle> {
    let content = std::fs::read(config_path)
        .with_context(|| format!("failed to read config: {}", config_path.display()))?;

    std::fs::write(output, &content)
        .with_context(|| format!("failed to write export: {}", output.display()))?;

    let hostname = hostname::get()
        .map(|h| h.to_string_lossy().to_string())
        .unwrap_or_else(|_| "unknown".into());

    info!(output = %output.display(), "config exported");

    Ok(ExportBundle {
        created_at: chrono::Utc::now().to_rfc3339(),
        hostname,
        version: env!("CARGO_PKG_VERSION").into(),
        guard_count: 0,
        total_bytes: content.len() as u64,
    })
}

pub fn import_config(
    archive: &Path,
    target_config: &Path,
    _strategy: ImportStrategy,
) -> Result<DeployResult> {
    let content = std::fs::read(archive)
        .with_context(|| format!("failed to read import file: {}", archive.display()))?;

    if let Some(parent) = target_config.parent() {
        std::fs::create_dir_all(parent)?;
    }

    std::fs::write(target_config, &content)?;
    info!(path = %target_config.display(), "config imported");

    Ok(DeployResult {
        files_transferred: 1,
        bytes_transferred: content.len() as u64,
        guards_deployed: 0,
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_import_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let exported = dir.path().join("export.toml");
        let imported = dir.path().join("imported.toml");

        std::fs::write(&config, b"version = 3\n[global]\nlog_level = \"info\"\ndata_dir = \"/tmp\"").unwrap();

        export_config(&config, &exported).unwrap();
        assert!(exported.exists());

        import_config(&exported, &imported, ImportStrategy::Overwrite).unwrap();
        assert!(imported.exists());

        let original = std::fs::read_to_string(&config).unwrap();
        let round_tripped = std::fs::read_to_string(&imported).unwrap();
        assert_eq!(original, round_tripped);
    }
}
