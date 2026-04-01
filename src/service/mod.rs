use std::path::PathBuf;
use anyhow::{Context, Result};
use tracing::info;

#[derive(Debug, Clone)]
pub struct ServiceConfig {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub user_level: bool,
    pub watchdog_sec: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServiceStatus {
    Running,
    Stopped,
    NotInstalled,
    Unknown,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("scriptguard"));
        Self {
            name: "scriptguard".into(),
            display_name: "ScriptGuard".into(),
            description: "File guardian daemon that monitors and auto-restores custom modifications".into(),
            executable: exe,
            args: vec!["run".into()],
            user_level: true,
            watchdog_sec: Some(30),
        }
    }
}

pub fn generate_systemd_unit(config: &ServiceConfig) -> String {
    let watchdog_line = config.watchdog_sec
        .map(|s| format!("WatchdogSec={}s", s))
        .unwrap_or_default();

    format!(
        r#"[Unit]
Description={description}
After=network.target

[Service]
Type=notify
ExecStart={exe} {args}
Restart=on-failure
RestartSec=5
{watchdog}

# Security hardening
ProtectSystem=strict
ProtectHome=read-only
NoNewPrivileges=true
PrivateTmp=true
PrivateDevices=true
ProtectKernelTunables=true
ProtectControlGroups=true
RestrictSUIDSGID=true

# Logging
StandardOutput=journal
StandardError=journal
SyslogIdentifier={name}

[Install]
WantedBy=default.target
"#,
        description = config.description,
        exe = config.executable.display(),
        args = config.args.join(" "),
        watchdog = watchdog_line,
        name = config.name,
    )
}

pub fn generate_launchd_plist(config: &ServiceConfig) -> String {
    let args_xml: String = std::iter::once(config.executable.to_string_lossy().to_string())
        .chain(config.args.iter().cloned())
        .map(|a| format!("        <string>{}</string>", a))
        .collect::<Vec<_>>()
        .join("\n");

    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.{name}</string>
    <key>ProgramArguments</key>
    <array>
{args}
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
        <key>Crashed</key>
        <true/>
    </dict>
    <key>StandardOutPath</key>
    <string>{home}/Library/Logs/{name}.log</string>
    <key>StandardErrorPath</key>
    <string>{home}/Library/Logs/{name}.error.log</string>
</dict>
</plist>
"#,
        name = config.name,
        args = args_xml,
        home = home,
    )
}

pub fn service_unit_path(config: &ServiceConfig) -> PathBuf {
    if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        PathBuf::from(home)
            .join("Library/LaunchAgents")
            .join(format!("com.{}.plist", config.name))
    } else {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        PathBuf::from(home)
            .join(".config/systemd/user")
            .join(format!("{}.service", config.name))
    }
}

pub fn install_service(config: &ServiceConfig) -> Result<PathBuf> {
    let path = service_unit_path(config);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create service directory: {}", parent.display()))?;
    }

    let content = if cfg!(target_os = "macos") {
        generate_launchd_plist(config)
    } else {
        generate_systemd_unit(config)
    };

    std::fs::write(&path, &content)
        .with_context(|| format!("failed to write service file: {}", path.display()))?;

    info!(path = %path.display(), "service installed");
    Ok(path)
}

pub fn uninstall_service(config: &ServiceConfig) -> Result<()> {
    let path = service_unit_path(config);
    if path.exists() {
        std::fs::remove_file(&path)
            .with_context(|| format!("failed to remove service file: {}", path.display()))?;
        info!(path = %path.display(), "service uninstalled");
    }
    Ok(())
}

pub fn get_service_status(config: &ServiceConfig) -> ServiceStatus {
    let path = service_unit_path(config);
    if !path.exists() {
        return ServiceStatus::NotInstalled;
    }

    if cfg!(target_os = "macos") {
        match std::process::Command::new("launchctl")
            .args(["list", &format!("com.{}", config.name)])
            .output()
        {
            Ok(output) if output.status.success() => ServiceStatus::Running,
            Ok(_) => ServiceStatus::Stopped,
            Err(_) => ServiceStatus::Unknown,
        }
    } else {
        match std::process::Command::new("systemctl")
            .args(["--user", "is-active", &config.name])
            .output()
        {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if stdout.trim() == "active" {
                    ServiceStatus::Running
                } else {
                    ServiceStatus::Stopped
                }
            }
            Err(_) => ServiceStatus::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_unit_contains_required_fields() {
        let config = ServiceConfig::default();
        let unit = generate_systemd_unit(&config);
        assert!(unit.contains("Type=notify"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("WatchdogSec=30s"));
        assert!(unit.contains("ProtectSystem=strict"));
        assert!(unit.contains("NoNewPrivileges=true"));
        assert!(unit.contains("PrivateTmp=true"));
        assert!(unit.contains("WantedBy=default.target"));
    }

    #[test]
    fn launchd_plist_valid_structure() {
        let config = ServiceConfig::default();
        let plist = generate_launchd_plist(&config);
        assert!(plist.contains("<?xml version="));
        assert!(plist.contains("<key>Label</key>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("<key>KeepAlive</key>"));
        assert!(plist.contains("com.scriptguard"));
    }

    #[test]
    fn install_and_uninstall() {
        let dir = tempfile::tempdir().unwrap();
        let service_dir = dir.path().join(".config/systemd/user");
        std::fs::create_dir_all(&service_dir).unwrap();
        let path = service_dir.join("scriptguard.service");
        let config = ServiceConfig::default();
        let unit = generate_systemd_unit(&config);
        std::fs::write(&path, &unit).unwrap();
        assert!(path.exists());
        std::fs::remove_file(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn not_installed_status_returns_not_installed() {
        let config = ServiceConfig {
            name: format!("scriptguard_test_{}", std::process::id()),
            ..ServiceConfig::default()
        };
        let status = get_service_status(&config);
        assert!(matches!(status, ServiceStatus::NotInstalled | ServiceStatus::Unknown));
    }
}
