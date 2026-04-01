use std::path::{Path, PathBuf};
use std::io::Write;
use anyhow::{Context, Result};
use chrono::Utc;
use super::types::*;

pub struct CasStore {
    cas_dir: PathBuf,
    manifest_dir: PathBuf,
    original_store: PathBuf,
}

impl CasStore {
    pub fn new(data_dir: &Path, original_store: &Path) -> Result<Self> {
        let cas_dir = data_dir.join("cas");
        let manifest_dir = data_dir.join("manifests");
        std::fs::create_dir_all(&cas_dir)?;
        std::fs::create_dir_all(&manifest_dir)?;
        std::fs::create_dir_all(original_store)?;
        Ok(Self {
            cas_dir,
            manifest_dir,
            original_store: original_store.to_path_buf(),
        })
    }

    pub fn backup(&self, path: &Path, source: VersionSource) -> Result<VersionEntry> {
        let content = std::fs::read(path)
            .with_context(|| format!("failed to read file for backup: {}", path.display()))?;
        let hash = blake3::hash(&content).to_hex().to_string();
        let cas_path = self.cas_dir.join(&hash);
        if !cas_path.exists() {
            let mut tmp = tempfile::NamedTempFile::new_in(&self.cas_dir)?;
            tmp.write_all(&content)?;
            tmp.as_file().sync_all()?;
            tmp.persist(&cas_path)
                .map_err(|e| anyhow::anyhow!("failed to persist CAS object: {}", e))?;
        }
        let entry = VersionEntry {
            hash,
            timestamp: Utc::now(),
            source,
            size_bytes: content.len() as u64,
        };
        self.append_manifest(path, &entry)?;
        Ok(entry)
    }

    pub fn restore(&self, target: &Path, hash: &str) -> Result<()> {
        let cas_path = self.cas_dir.join(hash);
        if !cas_path.exists() {
            anyhow::bail!("CAS object not found: {}", hash);
        }
        let content = std::fs::read(&cas_path)?;
        let parent = target.parent().unwrap_or(Path::new("/tmp"));
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&content)?;
        tmp.as_file().sync_all()?;
        let perms = std::fs::metadata(target).ok().map(|m| m.permissions());
        tmp.persist(target)
            .map_err(|e| anyhow::anyhow!("atomic rename failed: {}", e))?;
        if let Some(p) = perms {
            std::fs::set_permissions(target, p)?;
        }
        Ok(())
    }

    pub fn redirect_deploy(
        &self,
        target_path: &Path,
        wrapper_template: &str,
    ) -> Result<VersionEntry> {
        let name = target_path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".into());
        let orig_dest = self.original_store.join(format!("{}.orig", name));

        if target_path.exists() {
            let entry = self.backup(target_path, VersionSource::RedirectOriginal)?;
            std::fs::rename(target_path, &orig_dest)
                .with_context(|| format!("failed to move original to store: {}", target_path.display()))?;

            let wrapper_content = wrapper_template.replace(
                "{{original}}",
                &orig_dest.to_string_lossy(),
            );

            let parent = target_path.parent().unwrap_or(Path::new("/tmp"));
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            tmp.write_all(wrapper_content.as_bytes())?;
            tmp.as_file().sync_all()?;
            tmp.persist(target_path)
                .map_err(|e| anyhow::anyhow!("failed to deploy wrapper: {}", e))?;

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(target_path, std::fs::Permissions::from_mode(0o755))?;
            }

            Ok(entry)
        } else {
            anyhow::bail!("target file does not exist: {}", target_path.display());
        }
    }

    pub fn apply_injection(&self, target: &Path, method: &crate::config::InjectionMethod) -> Result<()> {
        match method {
            crate::config::InjectionMethod::Redirect { wrapper_template } => {
                self.redirect_deploy(target, wrapper_template)?;
                Ok(())
            }
            crate::config::InjectionMethod::Prepend { content } => {
                let existing = std::fs::read_to_string(target)?;
                let new_content = format!("{}{}", content, existing);
                self.atomic_write(target, new_content.as_bytes())
            }
            crate::config::InjectionMethod::Append { content } => {
                let existing = std::fs::read_to_string(target)?;
                let new_content = format!("{}{}", existing, content);
                self.atomic_write(target, new_content.as_bytes())
            }
            crate::config::InjectionMethod::Replace { content } => {
                self.atomic_write(target, content.as_bytes())
            }
        }
    }

    pub fn get_content(&self, hash: &str) -> Result<Vec<u8>> {
        let cas_path = self.cas_dir.join(hash);
        std::fs::read(&cas_path).with_context(|| format!("CAS object not found: {}", hash))
    }

    pub fn list_versions(&self, path: &Path) -> Result<Vec<VersionEntry>> {
        let manifest = self.load_manifest(path)?;
        Ok(manifest.versions)
    }

    pub fn get_original_path(&self, target_path: &Path) -> Result<PathBuf> {
        let name = target_path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let orig = self.original_store.join(format!("{}.orig", name));
        if orig.exists() {
            Ok(orig)
        } else {
            anyhow::bail!("original not found for: {}", target_path.display())
        }
    }

    pub fn storage_stats(&self) -> Result<StorageStats> {
        let mut total_versions = 0usize;
        let mut total_bytes = 0u64;
        let mut oldest: Option<chrono::DateTime<Utc>> = None;

        for entry in std::fs::read_dir(&self.manifest_dir)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|e| e == "json") {
                let content = std::fs::read_to_string(entry.path())?;
                if let Ok(manifest) = serde_json::from_str::<FileManifest>(&content) {
                    total_versions += manifest.versions.len();
                    for v in &manifest.versions {
                        total_bytes += v.size_bytes;
                        if oldest.is_none() || v.timestamp < oldest.unwrap() {
                            oldest = Some(v.timestamp);
                        }
                    }
                }
            }
        }

        let mut originals_count = 0usize;
        let mut originals_bytes = 0u64;
        if self.original_store.exists() {
            for entry in std::fs::read_dir(&self.original_store)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    originals_count += 1;
                    originals_bytes += entry.metadata()?.len();
                }
            }
        }

        Ok(StorageStats {
            total_versions,
            total_bytes,
            originals_count,
            originals_bytes,
            oldest_version: oldest,
        })
    }

    pub fn prune(&self, path: &Path, keep_count: usize) -> Result<PruneResult> {
        let mut manifest = self.load_manifest(path)?;
        let total = manifest.versions.len();
        if total <= keep_count {
            return Ok(PruneResult { versions_removed: 0, bytes_freed: 0, files_affected: 0 });
        }

        let removed_versions: Vec<VersionEntry> = manifest.versions.drain(keep_count..).collect();
        let mut bytes_freed = 0u64;
        for v in &removed_versions {
            bytes_freed += v.size_bytes;
            let cas_path = self.cas_dir.join(&v.hash);
            if cas_path.exists() {
                let _ = std::fs::remove_file(&cas_path);
            }
        }

        let mp = self.manifest_path(path);
        let json = serde_json::to_string_pretty(&manifest)?;
        std::fs::write(&mp, json)?;

        Ok(PruneResult {
            versions_removed: removed_versions.len(),
            bytes_freed,
            files_affected: 1,
        })
    }

    pub fn prune_all(&self, keep_count: usize) -> Result<PruneResult> {
        let mut total_removed = 0;
        let mut total_freed = 0u64;
        let mut files_affected = 0;

        for entry in std::fs::read_dir(&self.manifest_dir)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|e| e == "json") {
                let content = std::fs::read_to_string(entry.path())?;
                if let Ok(manifest) = serde_json::from_str::<FileManifest>(&content) {
                    let path = PathBuf::from(&manifest.path);
                    let result = self.prune(&path, keep_count)?;
                    if result.versions_removed > 0 {
                        total_removed += result.versions_removed;
                        total_freed += result.bytes_freed;
                        files_affected += 1;
                    }
                }
            }
        }

        Ok(PruneResult {
            versions_removed: total_removed,
            bytes_freed: total_freed,
            files_affected,
        })
    }

    fn atomic_write(&self, target: &Path, content: &[u8]) -> Result<()> {
        let parent = target.parent().unwrap_or(Path::new("/tmp"));
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(content)?;
        tmp.as_file().sync_all()?;
        let perms = std::fs::metadata(target).ok().map(|m| m.permissions());
        tmp.persist(target)
            .map_err(|e| anyhow::anyhow!("atomic write failed: {}", e))?;
        if let Some(p) = perms {
            std::fs::set_permissions(target, p)?;
        }
        Ok(())
    }

    fn manifest_path(&self, file_path: &Path) -> PathBuf {
        let name = file_path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".into());
        self.manifest_dir.join(format!("{}.json", name))
    }

    fn load_manifest(&self, path: &Path) -> Result<FileManifest> {
        let mp = self.manifest_path(path);
        if mp.exists() {
            let content = std::fs::read_to_string(&mp)?;
            Ok(serde_json::from_str(&content)?)
        } else {
            Ok(FileManifest {
                name: path.file_name().unwrap_or_default().to_string_lossy().to_string(),
                path: path.to_string_lossy().to_string(),
                versions: Vec::new(),
            })
        }
    }

    fn append_manifest(&self, path: &Path, entry: &VersionEntry) -> Result<()> {
        let mut manifest = self.load_manifest(path)?;
        manifest.versions.insert(0, entry.clone());
        let mp = self.manifest_path(path);
        let json = serde_json::to_string_pretty(&manifest)?;
        std::fs::write(&mp, json)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, CasStore) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let originals = dir.path().join("originals");
        let store = CasStore::new(&data, &originals).unwrap();
        (dir, store)
    }

    #[test]
    fn backup_and_restore() {
        let (dir, store) = setup();
        let file = dir.path().join("target.sh");
        std::fs::write(&file, b"#!/bin/bash\necho hello").unwrap();

        let entry = store.backup(&file, VersionSource::ManualBackup).unwrap();
        assert!(!entry.hash.is_empty());
        assert_eq!(entry.size_bytes, 22);

        std::fs::write(&file, b"overwritten").unwrap();
        store.restore(&file, &entry.hash).unwrap();

        let restored = std::fs::read_to_string(&file).unwrap();
        assert_eq!(restored, "#!/bin/bash\necho hello");
    }

    #[test]
    fn cas_deduplication() {
        let (dir, store) = setup();
        let f1 = dir.path().join("file1.txt");
        let f2 = dir.path().join("file2.txt");
        std::fs::write(&f1, b"same content").unwrap();
        std::fs::write(&f2, b"same content").unwrap();

        let e1 = store.backup(&f1, VersionSource::ManualBackup).unwrap();
        let e2 = store.backup(&f2, VersionSource::ManualBackup).unwrap();
        assert_eq!(e1.hash, e2.hash);
    }

    #[test]
    fn redirect_deploy_moves_original() {
        let (dir, store) = setup();
        let target = dir.path().join("claude");
        std::fs::write(&target, b"#!/bin/bash\nreal-claude-binary").unwrap();

        let wrapper = "#!/bin/bash\nexport KEY=val\nexec {{original}} \"$@\"\n";
        store.redirect_deploy(&target, wrapper).unwrap();

        let orig = store.get_original_path(&target).unwrap();
        assert!(orig.exists());
        let orig_content = std::fs::read_to_string(&orig).unwrap();
        assert_eq!(orig_content, "#!/bin/bash\nreal-claude-binary");

        let wrapper_content = std::fs::read_to_string(&target).unwrap();
        assert!(wrapper_content.contains("export KEY=val"));
        assert!(wrapper_content.contains(&orig.to_string_lossy().to_string()));
    }

    #[test]
    fn list_versions_returns_history() {
        let (dir, store) = setup();
        let file = dir.path().join("test.txt");
        std::fs::write(&file, b"v1").unwrap();
        store.backup(&file, VersionSource::UpstreamUpdate).unwrap();
        std::fs::write(&file, b"v2").unwrap();
        store.backup(&file, VersionSource::UpstreamUpdate).unwrap();

        let versions = store.list_versions(&file).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].source, VersionSource::UpstreamUpdate);
    }

    #[test]
    fn get_content_returns_cas_data() {
        let (dir, store) = setup();
        let file = dir.path().join("data.bin");
        std::fs::write(&file, b"binary-data-here").unwrap();
        let entry = store.backup(&file, VersionSource::ManualBackup).unwrap();

        let content = store.get_content(&entry.hash).unwrap();
        assert_eq!(content, b"binary-data-here");
    }

    #[test]
    fn storage_stats_counts() {
        let (dir, store) = setup();
        let f1 = dir.path().join("a.txt");
        let f2 = dir.path().join("b.txt");
        std::fs::write(&f1, b"aaa").unwrap();
        std::fs::write(&f2, b"bbb").unwrap();
        store.backup(&f1, VersionSource::ManualBackup).unwrap();
        store.backup(&f2, VersionSource::ManualBackup).unwrap();

        let stats = store.storage_stats().unwrap();
        assert_eq!(stats.total_versions, 2);
        assert!(stats.total_bytes > 0);
    }

    #[test]
    fn prune_removes_old_versions() {
        let (dir, store) = setup();
        let file = dir.path().join("versioned.txt");
        for i in 0..5 {
            std::fs::write(&file, format!("version {}", i)).unwrap();
            store.backup(&file, VersionSource::UpstreamUpdate).unwrap();
        }
        let result = store.prune(&file, 2).unwrap();
        assert_eq!(result.versions_removed, 3);
        assert!(result.bytes_freed > 0);
        let remaining = store.list_versions(&file).unwrap();
        assert_eq!(remaining.len(), 2);
    }

    #[test]
    fn prune_all_across_files() {
        let (dir, store) = setup();
        let f1 = dir.path().join("file1.txt");
        let f2 = dir.path().join("file2.txt");
        for i in 0..4 {
            std::fs::write(&f1, format!("f1v{}", i)).unwrap();
            store.backup(&f1, VersionSource::UpstreamUpdate).unwrap();
            std::fs::write(&f2, format!("f2v{}", i)).unwrap();
            store.backup(&f2, VersionSource::UpstreamUpdate).unwrap();
        }
        let result = store.prune_all(1).unwrap();
        assert_eq!(result.files_affected, 2);
        assert_eq!(result.versions_removed, 6);
    }

    #[test]
    fn prepend_injection() {
        let (dir, store) = setup();
        let file = dir.path().join("script.sh");
        std::fs::write(&file, "echo original\n").unwrap();

        let method = crate::config::InjectionMethod::Prepend {
            content: "#!/bin/bash\nexport KEY=val\n".into(),
        };
        store.apply_injection(&file, &method).unwrap();

        let result = std::fs::read_to_string(&file).unwrap();
        assert!(result.starts_with("#!/bin/bash\nexport KEY=val\n"));
        assert!(result.ends_with("echo original\n"));
    }

    #[test]
    fn append_injection() {
        let (dir, store) = setup();
        let file = dir.path().join("config");
        std::fs::write(&file, "existing=true\n").unwrap();

        let method = crate::config::InjectionMethod::Append {
            content: "added=yes\n".into(),
        };
        store.apply_injection(&file, &method).unwrap();

        let result = std::fs::read_to_string(&file).unwrap();
        assert!(result.starts_with("existing=true\n"));
        assert!(result.ends_with("added=yes\n"));
    }
}
