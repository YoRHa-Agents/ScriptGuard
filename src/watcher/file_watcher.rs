use std::path::PathBuf;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex};
use anyhow::Result;
use super::types::{FileEvent, WatchTarget};

pub struct FileWatcher {
    targets: Arc<Mutex<HashMap<PathBuf, WatchTarget>>>,
    event_tx: broadcast::Sender<FileEvent>,
    _event_rx: broadcast::Receiver<FileEvent>,
}

impl FileWatcher {
    pub fn new() -> Self {
        let (tx, rx) = broadcast::channel(256);
        Self {
            targets: Arc::new(Mutex::new(HashMap::new())),
            event_tx: tx,
            _event_rx: rx,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<FileEvent> {
        self.event_tx.subscribe()
    }

    pub async fn add_target(&self, target: WatchTarget) -> Result<()> {
        let mut targets = self.targets.lock().await;
        targets.insert(target.path.clone(), target);
        Ok(())
    }

    pub async fn remove_target(&self, path: &PathBuf) -> Result<()> {
        let mut targets = self.targets.lock().await;
        targets.remove(path);
        Ok(())
    }

    pub fn compute_hash(path: &std::path::Path) -> Result<String> {
        let content = std::fs::read(path)?;
        let hash = blake3::hash(&content);
        Ok(hash.to_hex().to_string())
    }

    pub async fn check_all(&self) -> Result<Vec<FileEvent>> {
        let targets = self.targets.lock().await;
        let mut events = Vec::new();
        for (path, target) in targets.iter() {
            if !path.exists() {
                continue;
            }
            if let Some(ref expected) = target.expected_hash {
                let actual = Self::compute_hash(path)?;
                if &actual != expected {
                    let event = FileEvent::Modified(path.clone());
                    events.push(event.clone());
                    let _ = self.event_tx.send(event);
                }
            }
        }
        Ok(events)
    }
}

impl Default for FileWatcher {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_hash_works() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.txt");
        std::fs::write(&file, b"hello world").unwrap();
        let hash = FileWatcher::compute_hash(&file).unwrap();
        assert!(!hash.is_empty());
        assert_eq!(hash.len(), 64);
    }

    #[test]
    fn hash_changes_on_content_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.txt");
        std::fs::write(&file, b"version 1").unwrap();
        let hash1 = FileWatcher::compute_hash(&file).unwrap();
        std::fs::write(&file, b"version 2").unwrap();
        let hash2 = FileWatcher::compute_hash(&file).unwrap();
        assert_ne!(hash1, hash2);
    }

    #[tokio::test]
    async fn add_and_remove_target() {
        let watcher = FileWatcher::new();
        let target = WatchTarget {
            path: PathBuf::from("/tmp/test"),
            expected_hash: None,
        };
        watcher.add_target(target).await.unwrap();
        watcher.remove_target(&PathBuf::from("/tmp/test")).await.unwrap();
    }
}
