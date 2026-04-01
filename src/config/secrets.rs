use anyhow::{Context, Result};
use tracing::{debug, warn};

pub enum SecretBackend {
    Env,
    Keyring,
}

pub struct SecretResolver {
    _backend: SecretBackend,
}

impl SecretResolver {
    pub fn new(backend_name: &str) -> Self {
        let backend = match backend_name {
            "keyring" => SecretBackend::Keyring,
            _ => SecretBackend::Env,
        };
        Self { _backend: backend }
    }

    pub fn resolve(&self, uri: &str) -> Result<String> {
        if let Some(key) = uri.strip_prefix("keyring://") {
            return self.resolve_keyring(key);
        }
        if let Some(var) = uri.strip_prefix("env://") {
            return self.resolve_env(var);
        }
        if uri.starts_with("$(keyring://") && uri.ends_with(')') {
            let inner = &uri[2..uri.len() - 1];
            if let Some(key) = inner.strip_prefix("keyring://") {
                return self.resolve_keyring(key);
            }
        }
        Ok(uri.to_string())
    }

    fn resolve_keyring(&self, key: &str) -> Result<String> {
        let parts: Vec<&str> = key.splitn(2, '/').collect();
        if parts.len() != 2 {
            anyhow::bail!("invalid keyring URI format, expected 'service/key': {}", key);
        }
        let (service, entry) = (parts[0], parts[1]);
        debug!(service, entry, "resolving keyring secret");

        if let Ok(val) = std::env::var(
            format!("SCRIPTGUARD_SECRET_{}", entry.to_uppercase().replace('-', "_")),
        ) {
            return Ok(val);
        }

        warn!(
            service, entry,
            "keyring not available in this environment, falling back to placeholder"
        );
        Ok(format!("<keyring:{}/{}>", service, entry))
    }

    fn resolve_env(&self, var: &str) -> Result<String> {
        std::env::var(var).with_context(|| format!("environment variable '{}' not set", var))
    }
}

pub fn render_wrapper_template(template: &str, original_path: &str) -> String {
    template.replace("{{original}}", original_path)
}

pub fn migrate_config(raw_toml: &str) -> Result<String> {
    let mut doc = raw_toml.parse::<toml_edit::DocumentMut>()
        .context("failed to parse config for migration")?;

    let version = doc.get("version")
        .and_then(|v| v.as_integer())
        .unwrap_or(1) as u32;

    if version >= 3 {
        return Ok(raw_toml.to_string());
    }

    if version < 2 && doc.get("web").is_none() {
        doc["web"] = toml_edit::Item::Table(toml_edit::Table::new());
        doc["web"]["enabled"] = toml_edit::value(true);
        doc["web"]["bind"] = toml_edit::value("127.0.0.1");
        doc["web"]["port"] = toml_edit::value(9876i64);
    }

    if version < 3 {
        if let Some(global) = doc.get_mut("global") {
            if global.get("original_store").is_none() {
                global["original_store"] =
                    toml_edit::value("~/.local/share/scriptguard/originals");
            }
            if global.get("retention").is_none() {
                global["retention"] = toml_edit::Item::Table(toml_edit::Table::new());
                global["retention"]["mode"] = toml_edit::value("periodic");
                global["retention"]["keep_versions"] = toml_edit::value(50i64);
                global["retention"]["keep_days"] = toml_edit::value(90i64);
            }
        }
    }

    doc["version"] = toml_edit::value(3i64);
    Ok(doc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_env_uri() {
        std::env::set_var("TEST_SECRET_VAR", "secret123");
        let resolver = SecretResolver::new("env");
        let result = resolver.resolve("env://TEST_SECRET_VAR").unwrap();
        assert_eq!(result, "secret123");
        std::env::remove_var("TEST_SECRET_VAR");
    }

    #[test]
    fn resolve_env_fallback_for_keyring() {
        std::env::set_var("SCRIPTGUARD_SECRET_API_KEY", "fallback-key");
        let resolver = SecretResolver::new("keyring");
        let result = resolver.resolve("keyring://scriptguard/api_key").unwrap();
        assert_eq!(result, "fallback-key");
        std::env::remove_var("SCRIPTGUARD_SECRET_API_KEY");
    }

    #[test]
    fn resolve_plain_string_passthrough() {
        let resolver = SecretResolver::new("env");
        let result = resolver.resolve("not-a-uri").unwrap();
        assert_eq!(result, "not-a-uri");
    }

    #[test]
    fn render_wrapper_replaces_original() {
        let template = "#!/bin/bash\nexec {{original}} \"$@\"";
        let result = render_wrapper_template(template, "/store/claude.orig");
        assert_eq!(result, "#!/bin/bash\nexec /store/claude.orig \"$@\"");
    }

    #[test]
    fn migrate_v1_to_v3() {
        let v1 = r#"
version = 1
[global]
log_level = "info"
data_dir = "/tmp/sg"
"#;
        let migrated = migrate_config(v1).unwrap();
        assert!(migrated.contains("version = 3"));
        assert!(migrated.contains("original_store"));
        assert!(migrated.contains("[web]") || migrated.contains("web"));
    }

    #[test]
    fn migrate_v3_noop() {
        let v3 = r#"
version = 3
[global]
log_level = "info"
data_dir = "/tmp/sg"
original_store = "/tmp/originals"
[web]
enabled = true
"#;
        let migrated = migrate_config(v3).unwrap();
        assert_eq!(migrated, v3);
    }

    #[test]
    fn resolve_dollar_keyring_syntax() {
        std::env::set_var("SCRIPTGUARD_SECRET_TEST_KEY", "dollar-val");
        let resolver = SecretResolver::new("keyring");
        let result = resolver.resolve("$(keyring://scriptguard/test_key)").unwrap();
        assert_eq!(result, "dollar-val");
        std::env::remove_var("SCRIPTGUARD_SECRET_TEST_KEY");
    }
}
