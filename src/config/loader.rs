use std::path::Path;
use anyhow::{Context, Result};
use super::types::AppConfig;

pub fn load_config(path: &Path) -> Result<AppConfig> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read config file: {}", path.display()))?;
    let config: AppConfig = toml::from_str(&content)
        .with_context(|| format!("failed to parse config file: {}", path.display()))?;
    validate_config(&config)?;
    Ok(config)
}

pub fn validate_config(config: &AppConfig) -> Result<()> {
    if config.guards.is_empty() {
        tracing::warn!("no guard rules configured");
    }
    for rule in &config.guards {
        if rule.name.is_empty() {
            anyhow::bail!("guard rule has empty name");
        }
        if rule.path.is_empty() {
            anyhow::bail!("guard rule '{}' has empty path", rule.name);
        }
        match rule.method.as_str() {
            "redirect" => {
                if rule.wrapper.is_none() || rule.wrapper.as_ref().is_some_and(|w| w.is_empty()) {
                    anyhow::bail!(
                        "guard rule '{}' uses redirect method but has no wrapper template",
                        rule.name
                    );
                }
            }
            "prepend" | "append" | "replace" => {
                if rule.content.is_none() || rule.content.as_ref().is_some_and(|c| c.is_empty()) {
                    anyhow::bail!(
                        "guard rule '{}' uses {} method but has no content",
                        rule.name, rule.method
                    );
                }
            }
            other => {
                anyhow::bail!("guard rule '{}' has unknown method: {}", rule.name, other);
            }
        }
    }
    Ok(())
}

pub fn default_config_path() -> std::path::PathBuf {
    directories::ProjectDirs::from("", "", "scriptguard")
        .map(|d| d.config_dir().join("config.toml"))
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            std::path::PathBuf::from(home)
                .join(".config")
                .join("scriptguard")
                .join("config.toml")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE_CONFIG: &str = r#"
version = 3

[global]
log_level = "info"
data_dir = "~/.local/share/scriptguard"
original_store = "~/.local/share/scriptguard/originals"
max_versions = 50
hash_check_interval = 60
debounce_ms = 500

[global.retention]
mode = "periodic"
prune_interval_secs = 86400
keep_versions = 50
keep_days = 90
max_disk_mb = 500
protect_manual_backups = true

[web]
enabled = true
bind = "127.0.0.1"
port = 9876
tls = false

[[guard]]
name = "claude-cli"
path = "~/.local/bin/claude"
enabled = true
method = "redirect"
wrapper = """
#!/bin/bash
export ANTHROPIC_API_KEY="test-key"
exec {{original}} "$@"
"""

[[guard]]
name = "npmrc"
path = "~/.npmrc"
enabled = false
method = "append"
content = """
registry=https://registry.corp.example.com/
"""

[secrets]
backend = "keyring"
"#;

    #[test]
    fn parse_example_config() {
        let config: AppConfig = toml::from_str(EXAMPLE_CONFIG).unwrap();
        assert_eq!(config.version, 3);
        assert_eq!(config.guards.len(), 2);
        assert_eq!(config.guards[0].name, "claude-cli");
        assert_eq!(config.guards[0].method, "redirect");
        assert!(config.guards[0].wrapper.is_some());
        assert_eq!(config.guards[1].method, "append");
    }

    #[test]
    fn validate_redirect_requires_wrapper() {
        let config: AppConfig = toml::from_str(r#"
            version = 1
            [global]
            log_level = "info"
            data_dir = "/tmp"
            [web]
            enabled = false
            [[guard]]
            name = "test"
            path = "/bin/test"
            method = "redirect"
        "#).unwrap();
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn validate_append_requires_content() {
        let config: AppConfig = toml::from_str(r#"
            version = 1
            [global]
            log_level = "info"
            data_dir = "/tmp"
            [web]
            enabled = false
            [[guard]]
            name = "test"
            path = "/tmp/test"
            method = "append"
        "#).unwrap();
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn validate_unknown_method_rejected() {
        let config: AppConfig = toml::from_str(r#"
            version = 1
            [global]
            log_level = "info"
            data_dir = "/tmp"
            [web]
            enabled = false
            [[guard]]
            name = "test"
            path = "/tmp/test"
            method = "unknown"
            content = "stuff"
        "#).unwrap();
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn injection_method_redirect() {
        let config: AppConfig = toml::from_str(EXAMPLE_CONFIG).unwrap();
        let method = config.guards[0].injection_method();
        assert!(matches!(method, super::super::types::InjectionMethod::Redirect { .. }));
    }

    #[test]
    fn injection_method_append() {
        let config: AppConfig = toml::from_str(EXAMPLE_CONFIG).unwrap();
        let method = config.guards[1].injection_method();
        assert!(matches!(method, super::super::types::InjectionMethod::Append { .. }));
    }

    #[test]
    fn retention_policy_defaults() {
        let config: AppConfig = toml::from_str(r#"
            version = 1
            [global]
            log_level = "info"
            data_dir = "/tmp"
            [web]
            enabled = false
        "#).unwrap();
        assert_eq!(config.global.retention.keep_versions, 50);
        assert_eq!(config.global.retention.keep_days, 90);
        assert!(config.global.retention.protect_manual_backups);
    }

    #[test]
    fn expanded_path_resolves_tilde() {
        let config: AppConfig = toml::from_str(EXAMPLE_CONFIG).unwrap();
        let path = config.guards[0].expanded_path();
        assert!(!path.to_string_lossy().contains('~'));
    }

    #[test]
    fn roundtrip_serialize() {
        let config: AppConfig = toml::from_str(EXAMPLE_CONFIG).unwrap();
        let serialized = toml::to_string_pretty(&config).unwrap();
        let reparsed: AppConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(config.version, reparsed.version);
        assert_eq!(config.guards.len(), reparsed.guards.len());
    }

    #[test]
    fn empty_guards_warns_but_ok() {
        let config: AppConfig = toml::from_str(r#"
            version = 1
            [global]
            log_level = "info"
            data_dir = "/tmp"
            [web]
            enabled = false
        "#).unwrap();
        assert!(validate_config(&config).is_ok());
    }
}
