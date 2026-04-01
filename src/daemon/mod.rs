use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use anyhow::Result;
use tracing::{info, warn, error};

use crate::config::{AppConfig, load_config};
use crate::watcher::{FileWatcher, FileEvent, WatchTarget};
use crate::restorer::CasStore;

pub struct Daemon {
    #[allow(dead_code)]
    config_path: PathBuf,
    config: AppConfig,
    watcher: Arc<FileWatcher>,
    store: Arc<CasStore>,
}

impl Daemon {
    pub fn new(config_path: PathBuf) -> Result<Self> {
        let config = load_config(&config_path)?;
        let data_dir = PathBuf::from(shellexpand::tilde(&config.global.data_dir).into_owned());
        let original_store = PathBuf::from(
            shellexpand::tilde(&config.global.original_store).into_owned(),
        );
        let store = CasStore::new(&data_dir, &original_store)?;
        let watcher = FileWatcher::new();

        Ok(Self {
            config_path,
            config,
            watcher: Arc::new(watcher),
            store: Arc::new(store),
        })
    }

    pub async fn run(&self) -> Result<()> {
        info!(
            guards = self.config.guards.len(),
            "ScriptGuard daemon starting"
        );

        for rule in &self.config.guards {
            if !rule.enabled {
                info!(name = %rule.name, "guard rule disabled, skipping");
                continue;
            }

            let path = rule.expanded_path();
            if !path.exists() {
                warn!(name = %rule.name, path = %path.display(), "guarded file does not exist");
                continue;
            }

            let hash = FileWatcher::compute_hash(&path)?;
            let target = WatchTarget {
                path: path.clone(),
                expected_hash: Some(hash),
            };
            self.watcher.add_target(target).await?;
            info!(name = %rule.name, path = %path.display(), "watching file");
        }

        let mut event_rx = self.watcher.subscribe();
        let store = Arc::clone(&self.store);
        let config = self.config.clone();

        let hash_interval = self.config.global.hash_check_interval;
        let watcher_clone = Arc::clone(&self.watcher);
        let store_clone = Arc::clone(&store);
        let config_clone = config.clone();

        let check_handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(
                std::time::Duration::from_secs(hash_interval),
            );
            loop {
                interval.tick().await;
                match watcher_clone.check_all().await {
                    Ok(events) => {
                        for event in events {
                            if let FileEvent::Modified(ref path) = event {
                                Self::handle_change(path, &config_clone, &store_clone);
                            }
                        }
                    }
                    Err(e) => error!(error = %e, "periodic hash check failed"),
                }
            }
        });

        let event_handle = tokio::spawn(async move {
            loop {
                match event_rx.recv().await {
                    Ok(FileEvent::Modified(ref path)) => {
                        Self::handle_change(path, &config, &store);
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        warn!(skipped = n, "event receiver lagged");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        info!("daemon running, press Ctrl+C to stop");

        tokio::signal::ctrl_c().await?;
        info!("received shutdown signal");

        check_handle.abort();
        event_handle.abort();

        info!("ScriptGuard daemon stopped");
        Ok(())
    }

    fn handle_change(
        path: &std::path::Path,
        config: &AppConfig,
        store: &CasStore,
    ) {
        let rule = config.guards.iter().find(|r| {
            r.expanded_path() == path
        });

        let Some(rule) = rule else {
            warn!(path = %path.display(), "change detected on untracked file");
            return;
        };

        info!(name = %rule.name, path = %path.display(), "change detected, restoring");

        if let Err(e) = store.backup(path, crate::restorer::VersionSource::UpstreamUpdate) {
            error!(name = %rule.name, error = %e, "backup failed");
            return;
        }

        let method = rule.injection_method();
        if let Err(e) = store.apply_injection(path, &method) {
            error!(name = %rule.name, error = %e, "injection failed");
            return;
        }

        info!(name = %rule.name, "guard rule re-applied successfully");
    }

    pub fn check_all_once(&self) -> Result<(usize, usize)> {
        let mut checked = 0;
        let restored = 0;

        for rule in &self.config.guards {
            if !rule.enabled {
                continue;
            }
            let path = rule.expanded_path();
            if !path.exists() {
                continue;
            }
            checked += 1;

            let hash = FileWatcher::compute_hash(&path)?;
            info!(name = %rule.name, hash = %&hash[..16], "checked");
        }

        Ok((checked, restored))
    }
}
