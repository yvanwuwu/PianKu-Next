//! Credential storage. Secrets live in `<exe_dir>/data/settings.json` (`secrets` section)
//! and are **never** written to the portable `.library/` drive.

/// Keychain account an intermediate phase-0 build used for the downloader API token.
/// The token now lives in `downloader.json` again; this key is only read to migrate back.
pub const DOWNLOADER_TOKEN: &str = "downloader:api_token";

/// Keychain account for a library's Google Drive secrets bundle.
pub fn gdrive_key(library_id: &str) -> String {
    format!("gdrive:{library_id}")
}

/// Read a secret from `<exe_dir>/data/settings.json` (`secrets` section).
pub fn get(key: &str) -> anyhow::Result<Option<String>> {
    let u = crate::config::load_unified_settings();
    Ok(u.secrets.get(key).cloned())
}

/// Store (or replace) a secret in `<exe_dir>/data/settings.json`.
pub fn set(key: &str, value: &str) -> anyhow::Result<()> {
    let k = key.to_string();
    let v = value.to_string();
    crate::config::update_unified_settings(|u| {
        u.secrets.insert(k, v);
    })
}

/// Remove a secret from `<exe_dir>/data/settings.json`.
pub fn delete(key: &str) -> anyhow::Result<()> {
    let k = key.to_string();
    crate::config::update_unified_settings(|u| {
        u.secrets.remove(&k);
    })
}
