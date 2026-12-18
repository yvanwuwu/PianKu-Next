use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn sanitize_key(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "未分类".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActressEntry {
    pub name: String,
    #[serde(default)]
    pub jp_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub avatar: String,
    #[serde(default)]
    pub height: String,
    #[serde(default)]
    pub measurements: String,
    #[serde(default)]
    pub birthday: String,
    /// Actress page URLs keyed by site ("missav" / "jable")
    #[serde(default)]
    pub urls: BTreeMap<String, String>,
    pub videos_file: String,
    #[serde(default)]
    pub video_count: usize,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActressesIndex {
    pub version: u32,
    pub updated_at: u64,
    pub actresses: BTreeMap<String, ActressEntry>,
}

impl Default for ActressesIndex {
    fn default() -> Self {
        Self {
            version: 2,
            updated_at: now_unix(),
            actresses: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VideoExtraMeta {
    #[serde(default)]
    pub jp_title: String,
    #[serde(default)]
    pub actress_jp: String,
    #[serde(default)]
    pub release_date: String,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub series: String,
    #[serde(default)]
    pub maker: String,
    #[serde(default)]
    pub director: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogVideoEntry {
    pub code: String,
    pub filename: String,
    /// Actual site where the video was downloaded from: "missav" | "jable" | "other"
    #[serde(default)]
    pub downloaded_from: String,
    pub title: String,
    #[serde(default)]
    pub jp_title: String,
    /// Titles per site ("jable" / "missav")
    #[serde(default)]
    pub titles: BTreeMap<String, String>,
    /// Linked actress (association; used for grouping in the library)
    pub actress: String,
    /// Name the site originally credited (never overwritten by manual linking)
    #[serde(default)]
    pub credited_as: String,
    /// Primary cover relative path (from downloaded site if available)
    #[serde(default)]
    pub cover: String,
    /// Covers per site ("jable" / "missav")
    #[serde(default)]
    pub covers: BTreeMap<String, String>,
    /// Webpage URLs per site ("jable" / "missav")
    #[serde(default)]
    pub urls: BTreeMap<String, String>,
    #[serde(default)]
    pub m3u8_url: String,
    #[serde(default)]
    pub release_date: String,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub series: String,
    #[serde(default)]
    pub maker: String,
    #[serde(default)]
    pub director: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub duration_secs: f64,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub downloaded_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActorVideosFile {
    pub actress: String,
    pub updated_at: u64,
    pub videos: BTreeMap<String, CatalogVideoEntry>,
}

/// `.library/library.json` metadata & manual path bindings (relative POSIX paths)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryMetaFile {
    pub version: u32,
    pub updated_at: u64,
    #[serde(default)]
    pub last_exported_at: u64,
    /// Ignored top-level directories when scanning (e.g. ["youtube"])
    #[serde(default = "default_ignored_dirs")]
    pub ignored_dirs: Vec<String>,
    /// Manual file relocations: video code (UPPER) -> relative POSIX path under library_root
    #[serde(default)]
    pub custom_paths: BTreeMap<String, String>,
}

fn default_ignored_dirs() -> Vec<String> {
    vec!["youtube".to_string()]
}

impl Default for LibraryMetaFile {
    fn default() -> Self {
        Self {
            version: 1,
            updated_at: now_unix(),
            last_exported_at: 0,
            ignored_dirs: default_ignored_dirs(),
            custom_paths: BTreeMap::new(),
        }
    }
}

fn default_clip_tier() -> String {
    "highlight".to_string()
}

/// A trimmed video clip stored under `{原影片目录}/clips/{code}/`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoClipItem {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// "highlight" (精华) | "keep" (非精华/备选) | "sfw" (纯素)
    #[serde(default = "default_clip_tier")]
    pub tier: String,
    /// Optional target actress for splitting multi-actress videos into individual actress libraries
    #[serde(default)]
    pub target_actress: String,
    pub start_secs: f64,
    pub end_secs: f64,
    #[serde(default)]
    pub duration_secs: f64,
    #[serde(default)]
    pub size_bytes: u64,
    /// Relative POSIX path under library_root (or legacy `.library/`)
    pub rel_path: String,
    #[serde(default)]
    pub accurate: bool,
    #[serde(default)]
    pub created_at: u64,
}

/// A lightweight non-destructive timeline segment marker stored in `.library/user.json`.
/// Users can freely add, edit, re-classify, and merge segments across multiple viewings
/// before rendering once with FFmpeg.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoSegmentMark {
    pub id: String,
    pub start_secs: f64,
    pub end_secs: f64,
    /// "highlight" (精华) | "keep" (非精华) | "sfw" (纯素) | "boring" (无聊)
    #[serde(default = "default_clip_tier")]
    pub tier: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub target_actress: String,
}

/// Cloud archive info stored per video in `.library/user.json`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CloudVideoInfo {
    /// Cloud provider, currently "gdrive"
    #[serde(default)]
    pub provider: String,
    /// Google Drive file ID
    #[serde(default)]
    pub file_id: String,
    /// Logical path in Google Drive, e.g. "PianKu/早野詩/EBOD-876.mp4"
    #[serde(default)]
    pub remote_path: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub duration_secs: f64,
    #[serde(default)]
    pub uploaded_at: u64,
}

/// Per-video user markers stored in `.library/user.json`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserVideoMeta {
    #[serde(default)]
    pub favorite: bool,
    /// 0 = unrated, 1..=5 stars
    #[serde(default)]
    pub rating: u8,
    #[serde(default)]
    pub watched: bool,
    #[serde(default)]
    pub watched_at: u64,
    #[serde(default)]
    pub playback_pos_secs: f64,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub note: String,
    /// Non-destructive dual-track classified timeline segments
    #[serde(default)]
    pub segments: Vec<VideoSegmentMark>,
    /// Trimmed clips belonging to this video
    #[serde(default)]
    pub clips: Vec<VideoClipItem>,
    /// Merged preview relative path before replacing main video
    #[serde(default)]
    pub merged_preview_rel: String,
    /// Which clips were merged into preview: "highlight" | "all" | "exclude"
    #[serde(default)]
    pub merged_preview_tier: String,
    #[serde(default)]
    pub merged_preview_duration: f64,
    #[serde(default)]
    pub merged_preview_size: u64,
    /// Whether this video's main file has been replaced by trimmed merge
    #[serde(default)]
    pub trimmed: bool,
    #[serde(default)]
    pub trimmed_at: u64,
    #[serde(default)]
    pub trimmed_duration_secs: f64,
    #[serde(default)]
    pub trimmed_size_bytes: u64,
    /// Original multi-actress video code if this entry was split out from an omnibus video
    #[serde(default)]
    pub split_from: String,
    /// Additional co-starring actresses tagged by the user (shown in each actress's page under 全部/合作)
    #[serde(default)]
    pub co_actresses: Vec<String>,
    /// Marked by user as Final / Definitive edition (unlocks Upload to Google Drive)
    #[serde(default)]
    pub finalized: bool,
    /// Cloud archive metadata (Google Drive file_id etc.) when uploaded
    #[serde(default)]
    pub cloud: Option<CloudVideoInfo>,
}

/// Per-actress user markers stored in `.library/user.json`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserActressMeta {
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub rating: u8,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub note: String,
    /// Collection progress: "" | "collecting" | "caught_up" | "completed"
    #[serde(default)]
    pub collection_status: String,
    /// Solo works completely collected
    #[serde(default)]
    pub solo_completed: bool,
    /// Collaboration works completely collected
    #[serde(default)]
    pub collab_completed: bool,
    /// Date up to which collection is complete, e.g. "2026-12-06"
    #[serde(default)]
    pub collected_until: String,
    /// Remaining uncollected works count
    #[serde(default)]
    pub missing_count: u32,
    /// Optional specific missing video codes
    #[serde(default)]
    pub missing_codes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserDataFile {
    pub version: u32,
    pub updated_at: u64,
    #[serde(default)]
    pub videos: BTreeMap<String, UserVideoMeta>,
    #[serde(default)]
    pub actresses: BTreeMap<String, UserActressMeta>,
}

impl Default for UserDataFile {
    fn default() -> Self {
        Self {
            version: 1,
            updated_at: now_unix(),
            videos: BTreeMap::new(),
            actresses: BTreeMap::new(),
        }
    }
}

/// Manual metadata overrides stored in `.library/overrides.json`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VideoOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jp_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genres: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub director: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverridesFile {
    pub version: u32,
    pub updated_at: u64,
    #[serde(default)]
    pub videos: BTreeMap<String, VideoOverride>,
}

impl Default for OverridesFile {
    fn default() -> Self {
        Self {
            version: 1,
            updated_at: now_unix(),
            videos: BTreeMap::new(),
        }
    }
}

/// Summary returned by TunnelDL's `export_catalog_to_library` command
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportCatalogResult {
    pub target_dir: String,
    pub actresses_total: usize,
    pub videos_added: usize,
    pub videos_updated: usize,
    pub images_copied: usize,
}
