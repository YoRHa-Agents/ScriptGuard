use assert_fs::prelude::*;

#[test]
fn config_parse_full_example() {
    let config_content = r#"
version = 3

[global]
log_level = "info"
data_dir = "/tmp/sg-test"
original_store = "/tmp/sg-test/originals"
max_versions = 10
hash_check_interval = 30
debounce_ms = 250

[global.retention]
mode = "periodic"
prune_interval_secs = 3600
keep_versions = 10
keep_days = 30
max_disk_mb = 100
protect_manual_backups = true

[web]
enabled = true
bind = "127.0.0.1"
port = 19876

[[guard]]
name = "test-redirect"
path = "/tmp/sg-test/target.sh"
enabled = true
method = "redirect"
wrapper = """
#!/bin/bash
export TEST_VAR=hello
exec {{original}} "$@"
"""

[[guard]]
name = "test-append"
path = "/tmp/sg-test/config.txt"
enabled = true
method = "append"
content = "\nnew_setting=true\n"

[secrets]
backend = "env"
"#;
    let config: scriptguard::config::AppConfig = toml::from_str(config_content).unwrap();
    assert_eq!(config.version, 3);
    assert_eq!(config.guards.len(), 2);
    assert_eq!(config.guards[0].method, "redirect");
    assert!(config.guards[0].wrapper.is_some());
    assert_eq!(config.guards[1].method, "append");
    assert!(config.guards[1].content.is_some());
    scriptguard::config::validate_config(&config).unwrap();
}

#[test]
fn cas_store_full_lifecycle() {
    let dir = assert_fs::TempDir::new().unwrap();
    let data_dir = dir.child("data");
    let originals = dir.child("originals");
    data_dir.create_dir_all().unwrap();

    let store = scriptguard::restorer::CasStore::new(
        data_dir.path(),
        originals.path(),
    ).unwrap();

    let target = dir.child("script.sh");
    target.write_str("#!/bin/bash\necho original").unwrap();

    let entry = store.backup(target.path(), scriptguard::restorer::VersionSource::ManualBackup).unwrap();
    assert!(!entry.hash.is_empty());

    target.write_str("overwritten by update").unwrap();
    store.restore(target.path(), &entry.hash).unwrap();

    let content = std::fs::read_to_string(target.path()).unwrap();
    assert_eq!(content, "#!/bin/bash\necho original");
}

#[test]
fn redirect_mode_full_flow() {
    let dir = assert_fs::TempDir::new().unwrap();
    let data_dir = dir.child("data");
    let originals = dir.child("originals");
    let store = scriptguard::restorer::CasStore::new(
        data_dir.path(), originals.path(),
    ).unwrap();

    let target = dir.child("claude");
    target.write_str("#!/bin/bash\n# real claude binary\necho claude v1").unwrap();

    let wrapper_tmpl = "#!/bin/bash\nexport API_KEY=secret\nexec {{original}} \"$@\"\n";
    store.redirect_deploy(target.path(), wrapper_tmpl).unwrap();

    let orig = store.get_original_path(target.path()).unwrap();
    assert!(orig.exists());
    let orig_content = std::fs::read_to_string(&orig).unwrap();
    assert!(orig_content.contains("real claude binary"));

    let wrapper = std::fs::read_to_string(target.path()).unwrap();
    assert!(wrapper.contains("export API_KEY=secret"));
    assert!(wrapper.contains(&orig.to_string_lossy().to_string()));
}

#[test]
fn redirect_mode_upstream_update_recovery() {
    let dir = assert_fs::TempDir::new().unwrap();
    let data_dir = dir.child("data");
    let originals = dir.child("originals");
    let store = scriptguard::restorer::CasStore::new(
        data_dir.path(), originals.path(),
    ).unwrap();

    let target = dir.child("tool");
    target.write_str("#!/bin/bash\ntool-v1").unwrap();
    let wrapper_tmpl = "#!/bin/bash\nexport KEY=val\nexec {{original}} \"$@\"\n";
    store.redirect_deploy(target.path(), wrapper_tmpl).unwrap();

    target.write_str("#!/bin/bash\ntool-v2-updated").unwrap();

    store.redirect_deploy(target.path(), wrapper_tmpl).unwrap();

    let orig = store.get_original_path(target.path()).unwrap();
    let orig_content = std::fs::read_to_string(&orig).unwrap();
    assert!(orig_content.contains("tool-v2-updated"));

    let wrapper = std::fs::read_to_string(target.path()).unwrap();
    assert!(wrapper.contains("exec"));
    assert!(wrapper.contains("export KEY=val"));
}

#[test]
fn prepend_injection_integration() {
    let dir = assert_fs::TempDir::new().unwrap();
    let data_dir = dir.child("data");
    let originals = dir.child("originals");
    let store = scriptguard::restorer::CasStore::new(
        data_dir.path(), originals.path(),
    ).unwrap();

    let target = dir.child("run.sh");
    target.write_str("echo main logic\n").unwrap();

    let method = scriptguard::config::InjectionMethod::Prepend {
        content: "#!/bin/bash\nexport VAR=1\n".into(),
    };
    store.apply_injection(target.path(), &method).unwrap();

    let result = std::fs::read_to_string(target.path()).unwrap();
    assert!(result.starts_with("#!/bin/bash\nexport VAR=1\n"));
    assert!(result.contains("echo main logic"));
}

#[test]
fn append_injection_integration() {
    let dir = assert_fs::TempDir::new().unwrap();
    let data_dir = dir.child("data");
    let originals = dir.child("originals");
    let store = scriptguard::restorer::CasStore::new(
        data_dir.path(), originals.path(),
    ).unwrap();

    let target = dir.child("config.ini");
    target.write_str("[main]\nkey=value\n").unwrap();

    let method = scriptguard::config::InjectionMethod::Append {
        content: "[extra]\nnew_key=new_value\n".into(),
    };
    store.apply_injection(target.path(), &method).unwrap();

    let result = std::fs::read_to_string(target.path()).unwrap();
    assert!(result.starts_with("[main]\nkey=value\n"));
    assert!(result.contains("[extra]\nnew_key=new_value"));
}

#[test]
fn replace_injection_integration() {
    let dir = assert_fs::TempDir::new().unwrap();
    let data_dir = dir.child("data");
    let originals = dir.child("originals");
    let store = scriptguard::restorer::CasStore::new(
        data_dir.path(), originals.path(),
    ).unwrap();

    let target = dir.child("replaced.txt");
    target.write_str("old content").unwrap();

    let method = scriptguard::config::InjectionMethod::Replace {
        content: "completely new content".into(),
    };
    store.apply_injection(target.path(), &method).unwrap();

    let result = std::fs::read_to_string(target.path()).unwrap();
    assert_eq!(result, "completely new content");
}

#[test]
fn hash_detects_file_change() {
    let dir = assert_fs::TempDir::new().unwrap();
    let file = dir.child("test.bin");
    file.write_binary(b"initial content").unwrap();

    let hash1 = scriptguard::watcher::FileWatcher::compute_hash(file.path()).unwrap();
    file.write_binary(b"modified content").unwrap();
    let hash2 = scriptguard::watcher::FileWatcher::compute_hash(file.path()).unwrap();

    assert_ne!(hash1, hash2);
    assert_eq!(hash1.len(), 64);
}

#[test]
fn version_history_tracks_backups() {
    let dir = assert_fs::TempDir::new().unwrap();
    let data_dir = dir.child("data");
    let originals = dir.child("originals");
    let store = scriptguard::restorer::CasStore::new(
        data_dir.path(), originals.path(),
    ).unwrap();

    let target = dir.child("tracked.txt");

    target.write_str("version 1").unwrap();
    store.backup(target.path(), scriptguard::restorer::VersionSource::UpstreamUpdate).unwrap();

    target.write_str("version 2").unwrap();
    store.backup(target.path(), scriptguard::restorer::VersionSource::UpstreamUpdate).unwrap();

    target.write_str("version 3").unwrap();
    store.backup(target.path(), scriptguard::restorer::VersionSource::ManualBackup).unwrap();

    let versions = store.list_versions(target.path()).unwrap();
    assert_eq!(versions.len(), 3);
    assert_eq!(versions[0].source, scriptguard::restorer::VersionSource::ManualBackup);
}

#[test]
fn config_migration_v1_to_v3() {
    let v1_config = r#"
version = 1
[global]
log_level = "debug"
data_dir = "/tmp/old-sg"
"#;
    let migrated = scriptguard::config::migrate_config(v1_config).unwrap();
    assert!(migrated.contains("version = 3"));
    assert!(migrated.contains("original_store"));
}

#[test]
fn secret_resolver_env_backend() {
    std::env::set_var("SCRIPTGUARD_SECRET_MY_KEY", "resolved-secret");
    let resolver = scriptguard::config::SecretResolver::new("keyring");
    let result = resolver.resolve("keyring://scriptguard/my_key").unwrap();
    assert_eq!(result, "resolved-secret");
    std::env::remove_var("SCRIPTGUARD_SECRET_MY_KEY");
}

#[test]
fn storage_stats_accumulate() {
    let dir = assert_fs::TempDir::new().unwrap();
    let data_dir = dir.child("data");
    let originals = dir.child("originals");
    let store = scriptguard::restorer::CasStore::new(
        data_dir.path(), originals.path(),
    ).unwrap();

    let f1 = dir.child("a.txt");
    let f2 = dir.child("b.txt");
    f1.write_str("file a content").unwrap();
    f2.write_str("file b content").unwrap();

    store.backup(f1.path(), scriptguard::restorer::VersionSource::ManualBackup).unwrap();
    store.backup(f2.path(), scriptguard::restorer::VersionSource::ManualBackup).unwrap();

    let stats = store.storage_stats().unwrap();
    assert_eq!(stats.total_versions, 2);
    assert!(stats.total_bytes > 0);
}

#[test]
fn deploy_export_import_roundtrip() {
    let dir = assert_fs::TempDir::new().unwrap();
    let config_file = dir.child("config.toml");
    config_file.write_str("version = 3\n[global]\nlog_level = \"info\"\ndata_dir = \"/tmp\"\n[web]\nenabled = false\n").unwrap();

    let export_file = dir.child("export.toml");
    scriptguard::deploy::export_config(config_file.path(), export_file.path()).unwrap();
    assert!(export_file.path().exists());

    let import_target = dir.child("imported.toml");
    scriptguard::deploy::import_config(
        export_file.path(),
        import_target.path(),
        scriptguard::deploy::ImportStrategy::Overwrite,
    ).unwrap();

    let original = std::fs::read_to_string(config_file.path()).unwrap();
    let imported = std::fs::read_to_string(import_target.path()).unwrap();
    assert_eq!(original, imported);
}

#[test]
fn service_systemd_unit_generation() {
    let config = scriptguard::service::ServiceConfig::default();
    let unit = scriptguard::service::generate_systemd_unit(&config);
    assert!(unit.contains("Type=notify"));
    assert!(unit.contains("Restart=on-failure"));
    assert!(unit.contains("WatchdogSec=30s"));
}

#[test]
fn service_launchd_plist_generation() {
    let config = scriptguard::service::ServiceConfig::default();
    let plist = scriptguard::service::generate_launchd_plist(&config);
    assert!(plist.contains("<?xml version="));
    assert!(plist.contains("KeepAlive"));
    assert!(plist.contains("RunAtLoad"));
}
