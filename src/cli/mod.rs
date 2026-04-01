use std::path::PathBuf;
use clap::{Parser, Subcommand};
use anyhow::Result;
use tracing::info;

use crate::config::default_config_path;
use crate::daemon::Daemon;

#[derive(Parser)]
#[command(name = "scriptguard", about = "File guardian daemon", version)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Config file path
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the daemon in foreground
    Run,
    /// One-shot check of all guard rules
    Check,
    /// Show current status
    Status,
    /// Install as system service (systemd user service or macOS LaunchAgent)
    InstallService,
    /// Uninstall system service
    UninstallService,
    /// Export config to archive file
    Export {
        /// Output file path
        output: PathBuf,
    },
    /// Import config from archive file
    Import {
        /// Input file path
        input: PathBuf,
    },
    /// Prune old versions from CAS store
    Prune {
        /// Number of versions to keep per file
        #[arg(short, long, default_value = "50")]
        keep: usize,
    },
}

impl Cli {
    pub async fn run(self) -> Result<()> {
        let config_path = self.config.unwrap_or_else(default_config_path);

        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .init();

        match self.command.unwrap_or(Commands::Run) {
            Commands::Run => {
                info!(config = %config_path.display(), "starting ScriptGuard");
                let daemon = Daemon::new(config_path)?;
                daemon.run().await
            }
            Commands::Check => {
                let daemon = Daemon::new(config_path)?;
                let (checked, restored) = daemon.check_all_once()?;
                println!("Checked {} files, restored {}", checked, restored);
                Ok(())
            }
            Commands::Status => {
                let config = crate::config::load_config(&config_path)?;
                println!("ScriptGuard v{}", env!("CARGO_PKG_VERSION"));
                println!("Config: {}", config_path.display());
                println!("Guard rules: {}", config.guards.len());
                println!(
                    "Active guards: {}",
                    config.guards.iter().filter(|g| g.enabled).count()
                );
                println!("Web UI: {}", if config.web.enabled { "enabled" } else { "disabled" });
                let status = crate::service::get_service_status(
                    &crate::service::ServiceConfig::default(),
                );
                println!("Service: {:?}", status);
                Ok(())
            }
            Commands::InstallService => {
                let config = crate::service::ServiceConfig::default();
                let path = crate::service::install_service(&config)?;
                println!("Service installed: {}", path.display());
                println!("Start with: systemctl --user start scriptguard");
                Ok(())
            }
            Commands::UninstallService => {
                let config = crate::service::ServiceConfig::default();
                crate::service::uninstall_service(&config)?;
                println!("Service uninstalled");
                Ok(())
            }
            Commands::Export { output } => {
                let bundle = crate::deploy::export_config(&config_path, &output)?;
                println!("Exported {} bytes to {}", bundle.total_bytes, output.display());
                Ok(())
            }
            Commands::Import { input } => {
                let result = crate::deploy::import_config(
                    &input,
                    &config_path,
                    crate::deploy::ImportStrategy::Overwrite,
                )?;
                println!(
                    "Imported {} files ({} bytes)",
                    result.files_transferred, result.bytes_transferred
                );
                Ok(())
            }
            Commands::Prune { keep } => {
                let config = crate::config::load_config(&config_path)?;
                let data_dir = PathBuf::from(
                    shellexpand::tilde(&config.global.data_dir).into_owned(),
                );
                let original_store = PathBuf::from(
                    shellexpand::tilde(&config.global.original_store).into_owned(),
                );
                let store = crate::restorer::CasStore::new(&data_dir, &original_store)?;
                let result = store.prune_all(keep)?;
                println!(
                    "Pruned {} versions, freed {} bytes across {} files",
                    result.versions_removed, result.bytes_freed, result.files_affected,
                );
                Ok(())
            }
        }
    }
}
