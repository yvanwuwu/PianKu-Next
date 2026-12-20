use crate::jsonio::{atomic_write, load_or_quarantine};
use crate::logger::log_error;
use crate::secrets;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// User appearance preference persisted in machine-local `settings.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePref {
    /// Clean light theme (Design Plan A, default).
    #[default]
    Light,
    /// Soft graphite dark theme (Design Plan C).
    Dark,
    /// Follow OS appearance.
    System,
}

impl ThemePref {
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "清爽浅色",
            Self::Dark => "柔和暗色",
            Self::System => "跟随系统",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
            Self::System => Self::Light,
        }
    }
}

fn default_player_volume() -> f64 {
    100.0
}

fn default_player_speed() -> f64 {
    1.0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PianKuConfig {
    #[serde(default)]
    pub last_library_root: Option<String>,
    #[serde(default)]
    pub recent_libraries: Vec<String>,
    /// Optional custom FFmpeg executable path or bin directory (empty = auto-detect)
    #[serde(default)]
    pub ffmpeg_path: String,
    /// Never use GPU encoders for accurate cuts / re-encodes (libx264 only).
    #[serde(default)]
    pub cpu_encode_only: bool,
    /// Preferred appearance theme (Light / Dark / System).
    #[serde(default)]
    pub theme: ThemePref,
    /// Left navigation rail collapsed state.
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Remembered built-in player volume (0..=100).
    #[serde(default = "default_player_volume")]
    pub player_volume: f64,
    /// Remembered built-in player mute state.
    #[serde(default)]
    pub player_muted: bool,
    /// Remembered built-in player playback speed.
    #[serde(default = "default_player_speed")]
    pub player_speed: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FfmpegStatus {
    pub available: bool,
    pub configured_path: String,
    pub resolved_ffmpeg: String,
    pub resolved_ffprobe: String,
    /// "custom" | "portable" | "system" | "missing"
    pub source: String,
    pub version: String,
    /// Encoder used for re-encodes, e.g. "NVIDIA NVENC" or "CPU (libx264)".
    pub encoder: String,
    pub cpu_encode_only: bool,
}

/// Portable app data directory next to the executable: `<exe_dir>/data/`.
/// Keeps all local configs, logs, download queues, and temp caches self-contained.
pub fn portable_data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        return dir.join("data");
    }
    PathBuf::from("data")
}

/// Unified single-file settings stored at `<exe_dir>/data/settings.json`.
pub fn unified_settings_path() -> PathBuf {
    portable_data_dir().join("settings.json")
}

static SETTINGS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UnifiedSettings {
    #[serde(default)]
    pub app: serde_json::Value,
    #[serde(default)]
    pub downloader: serde_json::Value,
    #[serde(default)]
    pub gdrive: serde_json::Value,
    #[serde(default)]
    pub secrets: std::collections::BTreeMap<String, String>,
}

fn read_legacy_json(path: &Path) -> Option<serde_json::Value> {
    if !path.is_file() {
        return None;
    }
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub fn load_unified_settings() -> UnifiedSettings {
    let _g = SETTINGS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let path = unified_settings_path();
    if path.is_file()
        && let Some(u) = load_or_quarantine::<UnifiedSettings>(&path)
    {
        return u;
    }
    let data_dir = portable_data_dir();
    let mut u = UnifiedSettings::default();
    let mut migrated = false;
    if let Some(v) = read_legacy_json(&data_dir.join("config.json")) {
        u.app = v;
        migrated = true;
    }
    if let Some(v) = read_legacy_json(&data_dir.join("downloader.json")) {
        u.downloader = v;
        migrated = true;
    }
    if let Some(v) = read_legacy_json(&data_dir.join("gdrive_auth.json")) {
        u.gdrive = v;
        migrated = true;
    }
    if let Some(serde_json::Value::Object(map)) =
        read_legacy_json(&data_dir.join("credentials.json"))
    {
        for (k, v) in map {
            if let Some(s) = v.as_str() {
                u.secrets.insert(k, s.to_string());
            }
        }
        migrated = true;
    }
    if migrated {
        let _ = crate::jsonio::atomic_write_private(&path, &u);
    }
    u
}

pub fn update_unified_settings<F>(f: F) -> anyhow::Result<()>
where
    F: FnOnce(&mut UnifiedSettings),
{
    let _g = SETTINGS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let path = unified_settings_path();
    let mut u = if path.is_file() {
        load_or_quarantine::<UnifiedSettings>(&path).unwrap_or_default()
    } else {
        UnifiedSettings::default()
    };
    f(&mut u);
    crate::jsonio::atomic_write_private(&path, &u)
}

pub fn config_path() -> PathBuf {
    unified_settings_path()
}

impl PianKuConfig {
    pub fn load() -> Self {
        let u = load_unified_settings();
        if u.app.is_object()
            && let Ok(cfg) = serde_json::from_value::<Self>(u.app)
        {
            return cfg;
        }
        Self::default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let val = serde_json::to_value(self)?;
        update_unified_settings(|u| {
            u.app = val;
        })
    }

    pub fn record_library(&mut self, root: &Path) {
        let s = root.to_string_lossy().to_string();
        self.last_library_root = Some(s.clone());
        self.recent_libraries.retain(|x| x != &s);
        self.recent_libraries.insert(0, s);
        self.recent_libraries.truncate(8);
        let _ = self.save();
    }
}

/// Detect a portable `.library/` directory next to (or above) the executable.
/// This allows dropping the portable PianKu binary directly into the external drive.
pub fn detect_portable_root() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.to_path_buf());
        if let Some(p1) = dir.parent() {
            candidates.push(p1.to_path_buf());
            if let Some(p2) = p1.parent() {
                candidates.push(p2.to_path_buf());
            }
        }
    }
    candidates
        .into_iter()
        .find(|dir| dir.join(".library").is_dir())
}

pub fn resolve_initial_root(cfg: &PianKuConfig) -> Option<PathBuf> {
    if let Some(portable) = detect_portable_root() {
        return Some(portable);
    }
    if let Some(ref last) = cfg.last_library_root {
        let p = PathBuf::from(last);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

fn exe_name(base: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

fn probe_sibling(ffmpeg_path: &Path) -> PathBuf {
    if let Some(parent) = ffmpeg_path.parent() {
        let sibling = parent.join(exe_name("ffprobe"));
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(exe_name("ffprobe"))
}

/// Resolve `(ffmpeg, ffprobe, source)` in priority order:
/// 1. User-configured `ffmpeg_path` (either executable or directory containing ffmpeg)
/// 2. Portable `{library_root}/.library/bin/ffmpeg` or `{exe_dir}/ffmpeg`
/// 3. System `PATH`
pub fn resolve_ffmpeg_bins(
    cfg: &PianKuConfig,
    library_root: Option<&Path>,
) -> (PathBuf, PathBuf, String) {
    let ff_bin = exe_name("ffmpeg");

    // 1. Custom configured path
    let custom = cfg.ffmpeg_path.trim();
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        if p.is_file() {
            let probe = probe_sibling(&p);
            return (p, probe, "custom".to_string());
        }
        if p.is_dir() {
            let candidate = p.join(&ff_bin);
            if candidate.is_file() {
                let probe = probe_sibling(&candidate);
                return (candidate, probe, "custom".to_string());
            }
        }
    }

    // 2. Portable / cached locations: <exe_dir>/data/bin/ffmpeg, <exe_dir>/data/cache/bin/ffmpeg,
    //    {library_root}/.library/bin/ffmpeg, or next to PianKu binary
    let data_bin = portable_data_dir().join("bin").join(&ff_bin);
    if data_bin.is_file() {
        let probe = probe_sibling(&data_bin);
        return (data_bin, probe, "portable".to_string());
    }
    let cache_bin = portable_data_dir().join("cache").join("bin").join(&ff_bin);
    if cache_bin.is_file() {
        let probe = probe_sibling(&cache_bin);
        return (cache_bin, probe, "portable".to_string());
    }
    if let Some(root) = library_root {
        let lib_bin = root.join(".library").join("bin").join(&ff_bin);
        if lib_bin.is_file() {
            let probe = probe_sibling(&lib_bin);
            return (lib_bin, probe, "portable".to_string());
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let local_bin = dir.join(&ff_bin);
        if local_bin.is_file() {
            let probe = probe_sibling(&local_bin);
            return (local_bin, probe, "portable".to_string());
        }
        let sub_bin = dir.join("bin").join(&ff_bin);
        if sub_bin.is_file() {
            let probe = probe_sibling(&sub_bin);
            return (sub_bin, probe, "portable".to_string());
        }
    }

    // 3. System PATH
    (
        PathBuf::from(&ff_bin),
        PathBuf::from(exe_name("ffprobe")),
        "system".to_string(),
    )
}

pub fn check_ffmpeg_status(cfg: &PianKuConfig, library_root: Option<&Path>) -> FfmpegStatus {
    let (ffmpeg, ffprobe, source) = resolve_ffmpeg_bins(cfg, library_root);
    let mut cmd = std::process::Command::new(&ffmpeg);
    cmd.arg("-version");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    match cmd.output() {
        Ok(out) if out.status.success() => {
            let first_line = String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            FfmpegStatus {
                available: true,
                configured_path: cfg.ffmpeg_path.clone(),
                resolved_ffmpeg: ffmpeg.to_string_lossy().to_string(),
                resolved_ffprobe: ffprobe.to_string_lossy().to_string(),
                source,
                version: first_line,
                encoder: crate::ffmpeg::detect_encoder(&ffmpeg, !cfg.cpu_encode_only)
                    .label()
                    .to_string(),
                cpu_encode_only: cfg.cpu_encode_only,
            }
        }
        _ => FfmpegStatus {
            available: false,
            configured_path: cfg.ffmpeg_path.clone(),
            resolved_ffmpeg: ffmpeg.to_string_lossy().to_string(),
            resolved_ffprobe: ffprobe.to_string_lossy().to_string(),
            source: "missing".to_string(),
            version: String::new(),
            encoder: String::new(),
            cpu_encode_only: cfg.cpu_encode_only,
        },
    }
}

/// M3U8 tunnel downloader settings (portable in `{library_root}/.library/downloader.json`).
/// `m3u8_output_dir == ""` means dynamically save into the currently open PianKu library root.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientSettings {
    #[serde(default = "default_hy2_proxy")]
    pub hy2_proxy_url: String,
    #[serde(default = "default_server_url")]
    pub server_url: String,
    /// Server API token. Stored in plain text in `downloader.json` on purpose (user
    /// decision 2026-12-10): it travels with the drive so a new machine needs no setup.
    /// Empty by default — there is no built-in placeholder token any more.
    #[serde(default)]
    pub api_token: String,
    /// Optional custom download staging directory. Empty = dynamically use current library root!
    #[serde(default)]
    pub m3u8_output_dir: String,
    #[serde(default = "default_threads")]
    pub threads: u32,
    #[serde(default = "default_remote_concurrency")]
    pub remote_concurrency: usize,
    #[serde(default = "default_pull_concurrency")]
    pub pull_concurrency: usize,
    /// Local HTTP receiver port for ScriptCat userscript push (default: 17980)
    #[serde(default = "default_push_port")]
    pub local_push_port: u16,
    /// Automatically organize downloads into `{output_dir}/{actress}/` subfolders
    #[serde(default = "default_true")]
    pub m3u8_group_by_actress: bool,
    /// Automatically synced with currently open PianKu library root (never hardcoded)
    #[serde(default)]
    pub library_export_dir: String,
    /// Embedded Hysteria2 server (`host:port` or full `hysteria2://...` share URI). Empty = disabled.
    #[serde(default)]
    pub hy2_server: String,
    /// Embedded Hysteria2 auth password (optional if already embedded in `hysteria2://` URI).
    #[serde(default)]
    pub hy2_auth: String,
    /// Optional TLS SNI for embedded Hysteria2 (defaults to server hostname).
    #[serde(default)]
    pub hy2_sni: String,
    /// Skip TLS certificate verification for self-signed Hysteria2 servers.
    #[serde(default)]
    pub hy2_insecure: bool,
}

fn default_hy2_proxy() -> String {
    "http://127.0.0.1:10809".to_string()
}
fn default_server_url() -> String {
    "http://127.0.0.1:18888".to_string()
}
/// Placeholder shipped as the default by older versions; treated as "no token".
const LEGACY_PLACEHOLDER_TOKEN: &str = "change-me-api-token";
fn default_threads() -> u32 {
    12
}
fn default_remote_concurrency() -> usize {
    3
}
fn default_pull_concurrency() -> usize {
    1
}
fn default_push_port() -> u16 {
    17980
}
fn default_true() -> bool {
    true
}

impl Default for ClientSettings {
    fn default() -> Self {
        Self {
            hy2_proxy_url: default_hy2_proxy(),
            server_url: default_server_url(),
            api_token: String::new(),
            m3u8_output_dir: String::new(),
            threads: default_threads(),
            remote_concurrency: default_remote_concurrency(),
            pull_concurrency: default_pull_concurrency(),
            local_push_port: default_push_port(),
            m3u8_group_by_actress: true,
            library_export_dir: String::new(),
            hy2_server: String::new(),
            hy2_auth: String::new(),
            hy2_sni: String::new(),
            hy2_insecure: false,
        }
    }
}

pub fn downloader_settings_path(_library_root: Option<&Path>) -> PathBuf {
    portable_data_dir().join("downloader.json")
}

impl ClientSettings {
    /// Load portable downloader settings from `.library/downloader.json`, falling back to
    /// `~/.config/pianku/downloader.json` or inheriting server config from TunnelDL on first run.
    pub fn load_for_library(library_root: Option<&Path>) -> Self {
        let u = load_unified_settings();
        if u.downloader.is_object()
            && let Ok(mut parsed) = serde_json::from_value::<Self>(u.downloader)
        {
            if let Some(root) = library_root {
                parsed.library_export_dir = root.to_string_lossy().to_string();
            }
            return parsed;
        }
        let mut candidates = Vec::new();
        if let Some(root) = library_root {
            candidates.push(root.join(".library").join("downloader.json"));
        }
        candidates.push(downloader_settings_path(None));
        let tunnel_legacy = dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("tunnel-dl")
            .join("settings.json");

        for p in &candidates {
            if let Some(mut parsed) = load_or_quarantine::<Self>(p) {
                if let Some(root) = library_root {
                    parsed.library_export_dir = root.to_string_lossy().to_string();
                }
                parsed.normalize_token(Some(p));
                return parsed;
            }
        }

        // First-time migration: inherit server_url / api_token / proxy from TunnelDL if available
        let mut settings = Self::default();
        if tunnel_legacy.is_file()
            && let Ok(raw) = std::fs::read_to_string(&tunnel_legacy)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
        {
            if let Some(s) = val.get("hy2_proxy_url").and_then(|v| v.as_str()) {
                settings.hy2_proxy_url = s.to_string();
            }
            if let Some(s) = val.get("server_url").and_then(|v| v.as_str()) {
                settings.server_url = s.to_string();
            }
            if let Some(s) = val.get("api_token").and_then(|v| v.as_str()) {
                settings.api_token = s.to_string();
            }
            if let Some(n) = val.get("threads").and_then(|v| v.as_u64()) {
                settings.threads = n as u32;
            }
            if let Some(n) = val.get("local_push_port").and_then(|v| v.as_u64()) {
                settings.local_push_port = n as u16;
            }
        }
        if let Some(root) = library_root {
            settings.library_export_dir = root.to_string_lossy().to_string();
        }
        // TunnelDL's own settings file is never rewritten here (TunnelDL still uses it).
        settings.normalize_token(None);
        settings
    }

    /// Drop the old placeholder token, and bring back a token that an intermediate build
    /// of the phase-0 branch had moved into the keychain (then remove it from there).
    fn normalize_token(&mut self, file: Option<&Path>) {
        if self.api_token.trim() == LEGACY_PLACEHOLDER_TOKEN {
            self.api_token.clear();
        }
        if !self.api_token.trim().is_empty() {
            return;
        }
        match secrets::get(secrets::DOWNLOADER_TOKEN) {
            Ok(Some(t)) if !t.trim().is_empty() => {
                self.api_token = t;
                if let Some(p) = file
                    && let Err(e) = atomic_write(p, self)
                {
                    log_error("config", format!("写回下载服务器 token 失败: {e:#}"));
                    return;
                }
                let _ = secrets::delete(secrets::DOWNLOADER_TOKEN);
            }
            Ok(_) => {}
            Err(e) => log_error("secrets", format!("读取旧的下载服务器 token 失败: {e:#}")),
        }
    }

    pub fn save_for_library(&self, _library_root: Option<&Path>) -> anyhow::Result<()> {
        let val = serde_json::to_value(self)?;
        update_unified_settings(|u| {
            u.downloader = val;
        })
    }

    /// Resolve effective download directory: custom staging dir if configured,
    /// otherwise dynamically use the currently open PianKu library root.
    pub fn effective_output_dir(&self) -> PathBuf {
        let custom = self.m3u8_output_dir.trim();
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
        let lib = self.library_export_dir.trim();
        if !lib.is_empty() {
            return PathBuf::from(lib);
        }
        dirs::video_dir()
            .or_else(dirs::download_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("PianKu")
    }
}

pub fn cache_dir() -> PathBuf {
    portable_data_dir().join("cache")
}

/// Per-library personal user data file stored on the client side:
/// `<exe_dir>/data/users/<library-id>.json`.
/// Keeps personal ratings, watch progress, tags, clips, and cloud records isolated per client,
/// while `.library/` remains a shared public media catalog.
pub fn user_data_path(library_root: &Path) -> PathBuf {
    let id_file = library_root.join(".library").join("library-id");
    let lib_id = std::fs::read_to_string(&id_file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".to_string());
    let safe_id: String = lib_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dst = portable_data_dir()
        .join("users")
        .join(format!("{safe_id}.json"));
    // One-time migration from legacy `.library/user.json`
    if !dst.exists() {
        let legacy = library_root.join(".library").join("user.json");
        if legacy.is_file() {
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(&legacy, &dst);
        }
    }
    dst
}
