use crate::catalog::{
    CatalogVideoEntry, SyncMediaItemReq, VideoExtraMeta, detect_source, download_catalog_image,
    move_video_actress, sync_catalog_media, upsert_actress_profile, upsert_catalog_video,
};
use crate::remote_events::open_job_events;
use crate::tunnel::{
    StopFlag, build_stream_client, build_tunnel_client, download_with_range_resume_cancellable,
};
use m3u8_protocol::{CreateM3u8JobReq, JobStage, LogsResp, M3u8JobStatus};
use pianku_core::config::{ClientSettings, PianKuConfig, cache_dir, resolve_ffmpeg_bins};
use pianku_core::logger::{log_error, log_info, log_warn};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Notify, RwLock, mpsc};

const MAX_PERSISTED_TASKS: usize = 2000;
const MAX_TASK_LOGS: usize = 120;
/// Consecutive failed status polls (~1-2s apart plus request time) tolerated before a
/// task is failed; covers short network drops and a laptop waking from sleep.
const POLL_MAX_ERRS: u32 = 60;

/// Where the download pipeline reports changes. The Tauri app implements this by
/// emitting window events; tests or a native UI can implement it differently.
pub trait EventSink: Send + Sync {
    /// The task list changed (full snapshot of all tasks).
    fn tasks_updated(&self, tasks: &[M3u8TaskItem]);
    /// New videos/metadata were written into the open library.
    fn library_updated(&self);
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddM3u8ItemReq {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_engine")]
    pub engine: String,
    #[serde(default)]
    pub actress: String,
    #[serde(default)]
    pub page_url: String,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub avatar_url: String,
    #[serde(default)]
    pub meta: VideoExtraMeta,
}

fn default_engine() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineStage {
    Queued,
    RemoteDownloading,
    RemotePacking,
    WaitingPull,
    Pulling,
    Muxing,
    Verifying,
    Done,
    Failed,
    Cancelled,
    /// Stopped by the user (or interrupted by a client shutdown); resumable.
    Paused,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct M3u8TaskItem {
    /// Local UI item ID
    pub id: String,
    /// Anonymous remote job_id (privacy-first: never contains title)
    pub job_id: String,
    /// Local real video title (never leaves this machine!)
    pub title: String,
    /// Extracted normalized video code (e.g. "SSIS-024")
    #[serde(default)]
    pub code: String,
    /// Actress name (auto-extracted from title or provided by userscript, editable in History)
    #[serde(default)]
    pub actress: String,
    /// Original webpage URL (MissAV / Jable detail page)
    #[serde(default)]
    pub page_url: String,
    /// Remote cover image URL captured by userscript (cached locally on completion)
    #[serde(default)]
    pub cover_url: String,
    /// Remote actress avatar URL captured by userscript (cached locally on completion)
    #[serde(default)]
    pub avatar_url: String,
    /// Structured detail-page metadata (release_date, jp_title, genres, series, maker, director, label)
    #[serde(default)]
    pub meta: VideoExtraMeta,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub engine: String,
    pub stage: PipelineStage,
    pub remote_engine: String,
    pub remote_bytes: u64,
    pub remote_cnt: u64,
    pub remote_tot: u64,
    pub remote_speed: f64,
    pub pull_bytes: u64,
    pub pull_total: u64,
    pub pull_speed: f64,
    /// Local mux/verify progress in 0.0..=100.0
    #[serde(default)]
    pub mux_progress: f64,
    /// Human-readable sub-phase during Muxing / Verifying
    #[serde(default)]
    pub mux_phase: String,
    pub output_path: Option<String>,
    pub verified_duration_secs: Option<f64>,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub started_at_ms: Option<u64>,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    #[serde(default)]
    pub dl_dur_secs: f64,
    #[serde(default)]
    pub pack_dur_secs: f64,
    #[serde(default)]
    pub pull_dur_secs: f64,
    #[serde(default)]
    pub mux_dur_secs: f64,
    #[serde(default)]
    pub verify_dur_secs: f64,
    #[serde(default)]
    pub logs: Vec<String>,
    /// True when cleared from the active working list but preserved forever in download history
    #[serde(default)]
    pub archived: bool,
    pub error: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

struct SlotGuard {
    counter: Arc<AtomicUsize>,
    notify: Arc<Notify>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
        self.notify.notify_one();
    }
}

pub struct PipelineManager {
    pub tasks: RwLock<Vec<M3u8TaskItem>>,
    pub downloaded_codes: RwLock<BTreeSet<String>>,
    pub library_codes: RwLock<BTreeSet<String>>,
    pub settings: Arc<RwLock<ClientSettings>>,
    pub events: Arc<dyn EventSink>,
    remote_tx: mpsc::UnboundedSender<String>,
    pull_tx: mpsc::UnboundedSender<String>,
    mux_tx: mpsc::UnboundedSender<String>,
    active_remote: Arc<AtomicUsize>,
    remote_notify: Arc<Notify>,
    active_pull: Arc<AtomicUsize>,
    pull_notify: Arc<Notify>,
    cancel_flags: RwLock<HashMap<String, Arc<StopFlag>>>,
}

fn tasks_history_path() -> PathBuf {
    cache_dir().join("tasks.json")
}

fn downloaded_codes_path() -> PathBuf {
    cache_dir().join("downloaded_codes.json")
}

/// Extract normalized uppercase video code from a title (e.g. "SSIS-023", "MBDD-2064", "FC2-PPV-1234567").
pub fn extract_video_code(text: &str) -> Option<String> {
    let upper = text.to_ascii_uppercase();
    // 1. Check FC2-PPV-XXXXXXX first
    if let Some(pos) = upper.find("FC2") {
        let rest = &upper[pos..];
        let digits: String = rest
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .skip_while(|c| *c == '2') // skip the '2' in FC2
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if digits.len() >= 5 {
            return Some(format!("FC2-PPV-{digits}"));
        }
    }

    // 2. Standard pattern: 2..6 ASCII letters (optionally starting with digit like 3DSVR/T28) + '-' + 2..5 digits
    let bytes = upper.as_bytes();
    let len = bytes.len();
    for i in 0..len {
        if bytes[i] == b'-' && i >= 2 && i + 2 < len {
            // Walk left for prefix (alphanumeric with at least 2 letters)
            let mut l = i;
            while l > 0 && bytes[l - 1].is_ascii_alphanumeric() {
                l -= 1;
            }
            let prefix = &upper[l..i];
            let letter_cnt = prefix.bytes().filter(|b| b.is_ascii_alphabetic()).count();
            if prefix.len() < 2 || prefix.len() > 6 || letter_cnt < 2 {
                continue;
            }
            // Walk right for digits (+ optional single suffix letter like HEI-004T)
            let mut r = i + 1;
            while r < len && bytes[r].is_ascii_digit() {
                r += 1;
            }
            let num_len = r - (i + 1);
            if (2..=5).contains(&num_len) {
                if r < len && bytes[r].is_ascii_alphabetic() {
                    r += 1;
                }
                if r < len && bytes[r].is_ascii_alphanumeric() {
                    continue;
                }
                return Some(format!("{prefix}-{}", &upper[i + 1..r]));
            }
        }
    }
    None
}

fn load_downloaded_codes(initial_tasks: &[M3u8TaskItem]) -> BTreeSet<String> {
    let path = downloaded_codes_path();
    let existed = path.is_file();
    let mut set: BTreeSet<String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<BTreeSet<String>>(&raw).ok())
        .unwrap_or_default();

    let before = set.len();
    if !existed && let Some(base) = dirs::cache_dir() {
        for legacy_dir in ["tunnel-dl", "pianku-dl"] {
            let legacy = base.join(legacy_dir).join("downloaded_codes.json");
            if let Ok(raw) = std::fs::read_to_string(&legacy)
                && let Ok(prev) = serde_json::from_str::<BTreeSet<String>>(&raw)
            {
                for code in prev {
                    let c = code.trim().to_ascii_uppercase();
                    if !c.is_empty() {
                        set.insert(c);
                    }
                }
            }
        }
    }

    for t in initial_tasks {
        if t.stage == PipelineStage::Done
            && let Some(code) = extract_video_code(&t.title)
        {
            set.insert(code);
        }
    }
    if set.len() > before || (!existed && !set.is_empty()) {
        save_downloaded_codes(&set);
    }
    set
}

fn save_downloaded_codes(codes: &BTreeSet<String>) {
    let path = downloaded_codes_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(codes) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Best-effort extraction of actress name from common video title formats:
/// - "... - 早野诗"
/// - "... 早野詩" / "... 朝田日葵" (trailing 2..6 CJK/Kana token after whitespace)
pub fn extract_actress_from_title(title: &str) -> String {
    let trimmed = title.trim();
    // 1. Trailing " - <name>"
    if let Some((_, tail)) = trimmed.rsplit_once(" - ") {
        let cand = tail.trim();
        let chars = cand.chars().count();
        if (2..=12).contains(&chars) && !cand.contains("http") && !cand.contains("SPECIAL") {
            return cand.to_string();
        }
    }
    // 2. Trailing whitespace-separated short CJK/Kana name (e.g. "早野詩", "朝田日葵", "朝田ひまり")
    if let Some(last) = trimmed.split_whitespace().last() {
        let chars: Vec<char> = last.chars().collect();
        if (2..=6).contains(&chars.len()) {
            let all_cjk_kana = chars.iter().all(|&c| {
                ('\u{4E00}'..='\u{9FFF}').contains(&c)
                    || ('\u{3040}'..='\u{309F}').contains(&c)
                    || ('\u{30A0}'..='\u{30FF}').contains(&c)
            });
            let not_generic = !matches!(
                last,
                "完全版" | "無碼" | "无码" | "中文" | "字幕" | "高清" | "特典"
            );
            if all_cjk_kana && not_generic {
                return last.to_string();
            }
        }
    }
    String::new()
}

fn load_persisted_tasks() -> Vec<M3u8TaskItem> {
    let path = tasks_history_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(mut list) = serde_json::from_str::<Vec<M3u8TaskItem>>(&raw) else {
        return Vec::new();
    };
    let mut backfilled = false;
    for t in &mut list {
        if t.code.is_empty()
            && let Some(c) = extract_video_code(&t.title)
        {
            t.code = c;
            backfilled = true;
        }
        if t.actress.is_empty() {
            let a = extract_actress_from_title(&t.title);
            if !a.is_empty() {
                t.actress = a;
                backfilled = true;
            }
        }
        if !matches!(
            t.stage,
            PipelineStage::Done | PipelineStage::Failed | PipelineStage::Cancelled
        ) {
            t.stage = PipelineStage::Paused;
            t.remote_speed = 0.0;
            t.pull_speed = 0.0;
            t.error = Some("上次关闭客户端时中断，点「继续」可续传".to_string());
        }
    }
    if backfilled {
        save_persisted_tasks(&list);
    }
    list
}

fn save_persisted_tasks(tasks: &[M3u8TaskItem]) {
    let path = tasks_history_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let slice = if tasks.len() > MAX_PERSISTED_TASKS {
        &tasks[tasks.len() - MAX_PERSISTED_TASKS..]
    } else {
        tasks
    };
    if let Ok(text) = serde_json::to_string_pretty(slice) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

fn send_desktop_notification(_title: &str, _body: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("notify-send")
            .args([title, body])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            body.replace('"', "\\\""),
            title.replace('"', "\\\"")
        );
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .spawn();
    }
}

fn unique_mp4_path(out_dir: &Path, safe_name: &str) -> PathBuf {
    let first = out_dir.join(format!("{safe_name}.mp4"));
    if !first.exists() {
        return first;
    }
    for n in 2..=999 {
        let cand = out_dir.join(format!("{safe_name} ({n}).mp4"));
        if !cand.exists() {
            return cand;
        }
    }
    out_dir.join(format!("{safe_name}_{}.mp4", now_ms()))
}

fn sanitize_filename(name: &str) -> String {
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
        "video".to_string()
    } else {
        trimmed.chars().take(160).collect()
    }
}

impl PipelineManager {
    pub fn new(events: Arc<dyn EventSink>, settings: Arc<RwLock<ClientSettings>>) -> Arc<Self> {
        let (remote_tx, remote_rx) = mpsc::unbounded_channel::<String>();
        let (pull_tx, pull_rx) = mpsc::unbounded_channel::<String>();
        let (mux_tx, mux_rx) = mpsc::unbounded_channel::<String>();
        let initial_tasks = load_persisted_tasks();
        let initial_codes = load_downloaded_codes(&initial_tasks);
        // Backfill standalone catalog from existing completed tasks
        for t in &initial_tasks {
            if t.stage == PipelineStage::Done {
                let filename = t
                    .output_path
                    .as_deref()
                    .and_then(|p| Path::new(p).file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| format!("{}.mp4", sanitize_filename(&t.title)));
                let referer = t.headers.get("Referer").map(|s| s.as_str()).unwrap_or("");
                let src = detect_source(&t.page_url, referer, &t.url);
                let mut titles = BTreeMap::new();
                if !t.title.is_empty() {
                    titles.insert(src.clone(), t.title.clone());
                }
                let mut urls = BTreeMap::new();
                if !t.page_url.is_empty() {
                    urls.insert(src.clone(), t.page_url.clone());
                }
                let entry = CatalogVideoEntry {
                    credited_as: String::new(),
                    code: t.code.clone(),
                    filename,
                    downloaded_from: src,
                    title: t.title.clone(),
                    jp_title: t.meta.jp_title.clone(),
                    titles,
                    actress: t.actress.clone(),
                    cover: String::new(),
                    covers: BTreeMap::new(),
                    urls,
                    m3u8_url: t.url.clone(),
                    release_date: t.meta.release_date.clone(),
                    genres: t.meta.genres.clone(),
                    series: t.meta.series.clone(),
                    maker: t.meta.maker.clone(),
                    director: t.meta.director.clone(),
                    label: t.meta.label.clone(),
                    duration_secs: t.verified_duration_secs.unwrap_or(0.0),
                    size_bytes: if t.pull_total > 0 {
                        t.pull_total
                    } else {
                        t.remote_bytes
                    },
                    downloaded_at: t.finished_at_ms.unwrap_or(t.created_at_ms) / 1000,
                };
                let _ = upsert_catalog_video(entry, &t.meta.actress_jp);
            }
        }
        if !initial_tasks.is_empty() {
            log_info(
                "pipeline",
                format!(
                    "Loaded {} persisted task(s) and {} downloaded code(s) from history",
                    initial_tasks.len(),
                    initial_codes.len()
                ),
            );
        }

        let mgr = Arc::new(Self {
            tasks: RwLock::new(initial_tasks),
            downloaded_codes: RwLock::new(initial_codes),
            library_codes: RwLock::new(BTreeSet::new()),
            settings,
            events,
            remote_tx,
            pull_tx,
            mux_tx,
            active_remote: Arc::new(AtomicUsize::new(0)),
            remote_notify: Arc::new(Notify::new()),
            active_pull: Arc::new(AtomicUsize::new(0)),
            pull_notify: Arc::new(Notify::new()),
            cancel_flags: RwLock::new(HashMap::new()),
        });

        // Stage 1+2 dispatcher: remote download (concurrent N) -> release slot immediately on Packing -> remote pack (unbounded parallel)
        let mgr_prod = Arc::clone(&mgr);
        tokio::spawn(async move {
            mgr_prod.remote_producer_loop(remote_rx).await;
        });

        // Stage 3 dispatcher: Hysteria2 Range pull (default 1, 4 streams per file) -> verified remote delete -> release slot immediately
        let mgr_cons = Arc::clone(&mgr);
        tokio::spawn(async move {
            mgr_cons.local_consumer_loop(pull_rx).await;
        });

        // Stage 4+5 worker: local unpack + ffmpeg mux + ffprobe verify (serial, decoupled from tunnel pull)
        let mgr_mux = Arc::clone(&mgr);
        tokio::spawn(async move {
            mgr_mux.local_mux_loop(mux_rx).await;
        });

        mgr
    }

    pub async fn list_tasks(&self) -> Vec<M3u8TaskItem> {
        self.tasks.read().await.clone()
    }

    pub async fn emit_tasks(&self) {
        let snapshot = self.tasks.read().await.clone();
        self.events.tasks_updated(&snapshot);
    }

    pub async fn persist_now(&self) {
        let snapshot = self.tasks.read().await.clone();
        tokio::task::spawn_blocking(move || save_persisted_tasks(&snapshot))
            .await
            .ok();
    }

    pub async fn record_downloaded_code(&self, title: &str) {
        let Some(code) = extract_video_code(title) else {
            return;
        };
        let inserted = {
            let mut set = self.downloaded_codes.write().await;
            set.insert(code.clone())
        };
        if inserted {
            let snapshot = self.downloaded_codes.read().await.clone();
            tokio::task::spawn_blocking(move || save_downloaded_codes(&snapshot))
                .await
                .ok();
            log_info("pipeline", format!("Recorded downloaded code: {code}"));
        }
    }

    pub async fn set_library_codes(&self, codes: impl IntoIterator<Item = String>) {
        let mut set = BTreeSet::new();
        for c in codes {
            let trimmed = c.trim().to_ascii_uppercase();
            if !trimmed.is_empty() {
                set.insert(trimmed);
            }
        }
        *self.library_codes.write().await = set;
    }

    pub async fn get_codes_snapshot(&self) -> (Vec<String>, Vec<String>) {
        let mut merged = self.downloaded_codes.read().await.clone();
        merged.extend(self.library_codes.read().await.iter().cloned());
        let done_codes: Vec<String> = merged.into_iter().collect();
        let active_codes: Vec<String> = {
            let tasks = self.tasks.read().await;
            tasks
                .iter()
                .filter(|t| {
                    !matches!(
                        t.stage,
                        PipelineStage::Done | PipelineStage::Failed | PipelineStage::Cancelled
                    )
                })
                .filter_map(|t| extract_video_code(&t.title))
                .collect()
        };
        (done_codes, active_codes)
    }

    async fn push_task_log(&self, id: &str, msg: impl Into<String>) {
        let line = msg.into();
        let mut tasks = self.tasks.write().await;
        if let Some(t) = tasks.iter_mut().find(|t| t.id == id) {
            if t.logs.len() >= MAX_TASK_LOGS {
                t.logs.remove(0);
            }
            t.logs.push(line);
        }
    }

    async fn fetch_and_merge_remote_logs(&self, id: &str, job_id: &str, settings: &ClientSettings) {
        let Ok(client) = build_tunnel_client(settings, 10) else {
            return;
        };
        let url = format!(
            "{}/jobs/{}/logs",
            settings.server_url.trim_end_matches('/'),
            job_id
        );
        let Ok(resp) = client
            .get(&url)
            .header("X-API-Token", &settings.api_token)
            .send()
            .await
        else {
            return;
        };
        if !resp.status().is_success() {
            return;
        }
        let Ok(data) = resp.json::<LogsResp>().await else {
            return;
        };
        if data.lines.is_empty() {
            return;
        }
        let mut tasks = self.tasks.write().await;
        if let Some(t) = tasks.iter_mut().find(|t| t.id == id) {
            for line in data.lines {
                let prefixed = format!("[remote] {line}");
                if !t.logs.contains(&prefixed) {
                    if t.logs.len() >= MAX_TASK_LOGS {
                        t.logs.remove(0);
                    }
                    t.logs.push(prefixed);
                }
            }
        }
    }

    pub async fn enqueue_items(&self, items: Vec<AddM3u8ItemReq>) -> Vec<M3u8TaskItem> {
        let mut added = Vec::new();
        {
            let mut tasks = self.tasks.write().await;
            for req in items {
                let url = req.url.trim().to_string();
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    continue;
                }
                // Deduplicate against currently active tasks with same URL
                let dup_active = tasks.iter().any(|t| {
                    t.url == url
                        && !matches!(
                            t.stage,
                            PipelineStage::Done | PipelineStage::Failed | PipelineStage::Cancelled
                        )
                });
                if dup_active {
                    log_warn(
                        "pipeline",
                        format!("Skipped duplicate active URL: {}", req.title),
                    );
                    continue;
                }

                let raw_uuid = uuid::Uuid::new_v4().simple().to_string();
                let job_id = format!("j{}", &raw_uuid[..12]);
                let title = if req.title.trim().is_empty() {
                    job_id.clone()
                } else {
                    req.title.trim().to_string()
                };
                let created = now_ms();
                let code = extract_video_code(&title).unwrap_or_default();
                let req_actress = req.actress.trim();
                let title_actress = extract_actress_from_title(&title);
                let actress = if req_actress.chars().count() >= 2 {
                    req_actress.to_string()
                } else if !title_actress.is_empty() {
                    title_actress
                } else {
                    req_actress.to_string()
                };
                let task = M3u8TaskItem {
                    id: raw_uuid,
                    job_id: job_id.clone(),
                    title: title.clone(),
                    code,
                    actress,
                    page_url: req.page_url.trim().to_string(),
                    cover_url: req.cover_url.trim().to_string(),
                    avatar_url: req.avatar_url.trim().to_string(),
                    meta: req.meta,
                    url,
                    headers: req.headers,
                    engine: req.engine,
                    stage: PipelineStage::Queued,
                    remote_engine: String::new(),
                    remote_bytes: 0,
                    remote_cnt: 0,
                    remote_tot: 0,
                    remote_speed: 0.0,
                    pull_bytes: 0,
                    pull_total: 0,
                    pull_speed: 0.0,
                    mux_progress: 0.0,
                    mux_phase: String::new(),
                    output_path: None,
                    verified_duration_secs: None,
                    created_at_ms: created,
                    started_at_ms: None,
                    finished_at_ms: None,
                    dl_dur_secs: 0.0,
                    pack_dur_secs: 0.0,
                    pull_dur_secs: 0.0,
                    mux_dur_secs: 0.0,
                    verify_dur_secs: 0.0,
                    logs: vec![format!("[local] Enqueued task ({job_id})")],
                    archived: false,
                    error: None,
                };
                let id = task.id.clone();
                log_info("pipeline", format!("Enqueued [{job_id}] {title}"));
                tasks.push(task.clone());
                added.push(task);
                let _ = self.remote_tx.send(id);
            }
        }
        self.emit_tasks().await;
        self.persist_now().await;
        added
    }

    pub async fn retry_task(&self, id: &str) -> bool {
        let ok = {
            let mut tasks = self.tasks.write().await;
            if let Some(t) = tasks.iter_mut().find(|t| t.id == id) {
                t.stage = PipelineStage::Queued;
                t.error = None;
                t.remote_bytes = 0;
                t.remote_cnt = 0;
                t.remote_tot = 0;
                t.remote_speed = 0.0;
                t.pull_bytes = 0;
                t.pull_total = 0;
                t.pull_speed = 0.0;
                t.mux_progress = 0.0;
                t.mux_phase.clear();
                t.started_at_ms = None;
                t.finished_at_ms = None;
                t.dl_dur_secs = 0.0;
                t.pack_dur_secs = 0.0;
                t.pull_dur_secs = 0.0;
                t.mux_dur_secs = 0.0;
                t.verify_dur_secs = 0.0;
                t.logs.push("[local] Retrying task...".to_string());
                log_info("pipeline", format!("Retrying [{}] {}", t.job_id, t.title));
                true
            } else {
                false
            }
        };
        if ok {
            self.cancel_flags.write().await.remove(id);
            let _ = self.remote_tx.send(id.to_string());
            self.emit_tasks().await;
            self.persist_now().await;
        }
        ok
    }

    fn is_pausable(stage: &PipelineStage) -> bool {
        matches!(
            stage,
            PipelineStage::Queued
                | PipelineStage::RemoteDownloading
                | PipelineStage::RemotePacking
                | PipelineStage::WaitingPull
                | PipelineStage::Pulling
        )
    }

    /// Pause one task. The remote server keeps its job (a running download keeps
    /// going, a finished `.tar` is kept); a local pull keeps its partial file.
    pub async fn pause_task(&self, id: &str) -> bool {
        let ok = {
            let mut tasks = self.tasks.write().await;
            match tasks.iter_mut().find(|t| t.id == id) {
                Some(t) if Self::is_pausable(&t.stage) => {
                    t.stage = PipelineStage::Paused;
                    t.remote_speed = 0.0;
                    t.pull_speed = 0.0;
                    t.error = None;
                    t.logs.push("[local] Paused by user".to_string());
                    log_info("pipeline", format!("Paused [{}] {}", t.job_id, t.title));
                    true
                }
                _ => false,
            }
        };
        if ok {
            if let Some(flag) = self.cancel_flags.read().await.get(id) {
                flag.pause();
            }
            self.emit_tasks().await;
            self.persist_now().await;
        }
        ok
    }

    /// Pause every running/queued task. Returns how many were paused.
    pub async fn pause_all(&self) -> usize {
        let ids: Vec<String> = self
            .tasks
            .read()
            .await
            .iter()
            .filter(|t| !t.archived && Self::is_pausable(&t.stage))
            .map(|t| t.id.clone())
            .collect();
        let mut n = 0;
        for id in ids {
            if self.pause_task(&id).await {
                n += 1;
            }
        }
        n
    }

    async fn resume_inner(&self, id: &str) -> bool {
        let ok = {
            let mut tasks = self.tasks.write().await;
            match tasks.iter_mut().find(|t| t.id == id) {
                Some(t) if matches!(t.stage, PipelineStage::Paused | PipelineStage::Failed) => {
                    t.stage = PipelineStage::Queued;
                    t.error = None;
                    t.remote_speed = 0.0;
                    t.pull_speed = 0.0;
                    t.finished_at_ms = None;
                    t.logs.push("[local] Resumed".to_string());
                    log_info("pipeline", format!("Resumed [{}] {}", t.job_id, t.title));
                    true
                }
                _ => false,
            }
        };
        if ok {
            self.cancel_flags.write().await.remove(id);
            let _ = self.remote_tx.send(id.to_string());
        }
        ok
    }

    /// Give a just-paused task's worker loop time to notice (they poll about once a second)
    /// so a quick resume cannot leave two workers following the same task.
    const PAUSE_SETTLE: Duration = Duration::from_millis(1300);

    /// Resume one paused (or failed) task. Resubmitting the same job id lets the server
    /// reattach to a running job or reuse a finished `.tar`; a partial pull continues.
    pub async fn resume_task(&self, id: &str) -> bool {
        tokio::time::sleep(Self::PAUSE_SETTLE).await;
        let ok = self.resume_inner(id).await;
        if ok {
            self.emit_tasks().await;
            self.persist_now().await;
        }
        ok
    }

    /// Resume every paused or failed task in original queue order. Returns the count.
    pub async fn resume_all(&self) -> usize {
        tokio::time::sleep(Self::PAUSE_SETTLE).await;
        let mut ids: Vec<(u64, String)> = self
            .tasks
            .read()
            .await
            .iter()
            .filter(|t| {
                !t.archived && matches!(t.stage, PipelineStage::Paused | PipelineStage::Failed)
            })
            .map(|t| (t.created_at_ms, t.id.clone()))
            .collect();
        ids.sort();
        let mut n = 0;
        for (_, id) in ids {
            if self.resume_inner(&id).await {
                n += 1;
            }
        }
        if n > 0 {
            self.emit_tasks().await;
            self.persist_now().await;
        }
        n
    }

    pub async fn cancel_task(&self, id: &str) -> anyhow::Result<()> {
        if let Some(flag) = self.cancel_flags.read().await.get(id) {
            flag.cancel();
        }
        let job_id_opt = {
            let mut tasks = self.tasks.write().await;
            if let Some(t) = tasks.iter_mut().find(|t| t.id == id) {
                t.stage = PipelineStage::Cancelled;
                t.remote_speed = 0.0;
                t.pull_speed = 0.0;
                t.finished_at_ms = Some(now_ms());
                t.error = None;
                t.logs.push("[local] Cancelled by user".to_string());
                log_info("pipeline", format!("Cancelled [{}] {}", t.job_id, t.title));
                Some(t.job_id.clone())
            } else {
                None
            }
        };
        self.emit_tasks().await;
        self.persist_now().await;

        if let Some(job_id) = job_id_opt {
            let settings = self.settings.read().await.clone();
            if let Ok(client) = build_tunnel_client(&settings, 20) {
                let url = format!(
                    "{}/jobs/{}",
                    settings.server_url.trim_end_matches('/'),
                    job_id
                );
                let _ = client
                    .delete(&url)
                    .header("X-API-Token", &settings.api_token)
                    .send()
                    .await;
            }
        }
        Ok(())
    }

    pub async fn remove_task(&self, id: &str) {
        {
            let mut tasks = self.tasks.write().await;
            if let Some(t) = tasks.iter_mut().find(|t| t.id == id) {
                if t.stage == PipelineStage::Done {
                    // Never delete completed history — only archive it out of the active list
                    t.archived = true;
                } else {
                    tasks.retain(|item| item.id != id);
                }
            }
        }
        self.cancel_flags.write().await.remove(id);
        self.emit_tasks().await;
        self.persist_now().await;
    }

    pub async fn clear_finished(&self) {
        {
            let mut tasks = self.tasks.write().await;
            // Preserve all completed tasks as archived history; remove only failed/cancelled
            for t in tasks.iter_mut() {
                if t.stage == PipelineStage::Done {
                    t.archived = true;
                }
            }
            tasks.retain(|t| !matches!(t.stage, PipelineStage::Failed | PipelineStage::Cancelled));
        }
        self.emit_tasks().await;
        self.persist_now().await;
    }

    pub async fn update_task_meta(
        &self,
        id: &str,
        code: Option<String>,
        actress: Option<String>,
    ) -> bool {
        let mut updated_code: Option<String> = None;
        let mut moved_actress: Option<(String, String, String)> = None;
        let ok = {
            let mut tasks = self.tasks.write().await;
            if let Some(t) = tasks.iter_mut().find(|t| t.id == id) {
                let prev_actress = t.actress.clone();
                if let Some(c) = code {
                    let clean = c.trim().to_ascii_uppercase();
                    t.code = clean.clone();
                    if t.stage == PipelineStage::Done && !clean.is_empty() {
                        updated_code = Some(clean);
                    }
                }
                if let Some(a) = actress {
                    let new_a = a.trim().to_string();
                    if t.stage == PipelineStage::Done && !t.code.is_empty() && prev_actress != new_a
                    {
                        moved_actress = Some((t.code.clone(), prev_actress, new_a.clone()));
                    }
                    t.actress = new_a;
                }
                true
            } else {
                false
            }
        };
        if ok {
            if let Some((c, old_a, new_a)) = moved_actress {
                let _ = move_video_actress(&c, &old_a, &new_a);
                let settings = self.settings.read().await.clone();
                if settings.m3u8_group_by_actress {
                    let base_dir = settings.effective_output_dir();
                    let mut tasks = self.tasks.write().await;
                    if let Some(t) = tasks.iter_mut().find(|t| t.id == id)
                        && let Some(ref cur_path_str) = t.output_path
                    {
                        let cur_path = PathBuf::from(cur_path_str);
                        if cur_path.is_file()
                            && cur_path.starts_with(&base_dir)
                            && let Some(fname) = cur_path.file_name()
                        {
                            let idx = crate::catalog::load_actresses_index();
                            let canon = crate::catalog::resolve_canonical_actress(
                                &idx,
                                &new_a,
                                &t.meta.actress_jp,
                            );
                            let dst_dir = base_dir.join(crate::catalog::sanitize_key(&canon));
                            let dst_path = dst_dir.join(fname);
                            if dst_path != cur_path
                                && !dst_path.exists()
                                && std::fs::create_dir_all(&dst_dir).is_ok()
                                && std::fs::rename(&cur_path, &dst_path).is_ok()
                            {
                                if let Some(old_parent) = cur_path.parent()
                                    && old_parent != base_dir
                                {
                                    let _ = std::fs::remove_dir(old_parent);
                                }
                                t.output_path = Some(dst_path.to_string_lossy().to_string());
                            }
                        }
                    }
                }
            }
            if let Some(c) = updated_code {
                let inserted = {
                    let mut set = self.downloaded_codes.write().await;
                    set.insert(c)
                };
                if inserted {
                    let snapshot = self.downloaded_codes.read().await.clone();
                    tokio::task::spawn_blocking(move || save_downloaded_codes(&snapshot))
                        .await
                        .ok();
                }
            }
            self.emit_tasks().await;
            self.persist_now().await;
        }
        ok
    }

    async fn update_task<F>(&self, id: &str, f: F)
    where
        F: FnOnce(&mut M3u8TaskItem),
    {
        {
            let mut tasks = self.tasks.write().await;
            if let Some(t) = tasks.iter_mut().find(|t| t.id == id) {
                f(t);
            }
        }
        self.emit_tasks().await;
    }

    async fn is_cancelled(&self, id: &str) -> bool {
        let tasks = self.tasks.read().await;
        tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| matches!(t.stage, PipelineStage::Cancelled | PipelineStage::Paused))
            .unwrap_or(true)
    }

    async fn acquire_slot(
        counter: &Arc<AtomicUsize>,
        notify: &Arc<Notify>,
        limit_fn: impl Fn() -> usize,
    ) -> SlotGuard {
        loop {
            let limit = limit_fn().max(1);
            let cur = counter.load(Ordering::Acquire);
            if cur < limit
                && counter
                    .compare_exchange(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                return SlotGuard {
                    counter: Arc::clone(counter),
                    notify: Arc::clone(notify),
                };
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), notify.notified()).await;
        }
    }

    async fn remote_producer_loop(self: Arc<Self>, mut rx: mpsc::UnboundedReceiver<String>) {
        while let Some(task_id) = rx.recv().await {
            if self.is_cancelled(&task_id).await {
                continue;
            }
            let settings_ref = Arc::clone(&self.settings);
            let guard = Self::acquire_slot(&self.active_remote, &self.remote_notify, || {
                settings_ref
                    .try_read()
                    .map(|s| (s.remote_concurrency.saturating_mul(2)).clamp(6, 12))
                    .unwrap_or(3)
            })
            .await;

            if self.is_cancelled(&task_id).await {
                drop(guard);
                continue;
            }

            let mgr = Arc::clone(&self);
            tokio::spawn(async move {
                mgr.process_remote_task(task_id, Some(guard)).await;
            });
        }
    }

    async fn process_remote_task(
        self: Arc<Self>,
        task_id: String,
        mut dl_guard: Option<SlotGuard>,
    ) {
        if self.is_cancelled(&task_id).await {
            return;
        }
        let task_opt = {
            let tasks = self.tasks.read().await;
            tasks.iter().find(|t| t.id == task_id).cloned()
        };
        let Some(task) = task_opt else {
            return;
        };

        let settings = self.settings.read().await.clone();
        let client = match build_tunnel_client(&settings, 30) {
            Ok(c) => c,
            Err(e) => {
                self.update_task(&task_id, |t| {
                    t.stage = PipelineStage::Failed;
                    t.error = Some(format!("代理配置错误: {e}"));
                })
                .await;
                return;
            }
        };

        let base = settings.server_url.trim_end_matches('/');
        let req_body = CreateM3u8JobReq {
            job_id: task.job_id.clone(),
            url: task.url.clone(),
            threads: settings.threads,
            headers: task.headers.clone(),
            engine: task.engine.clone(),
        };

        self.update_task(&task_id, |t| {
            t.stage = PipelineStage::RemoteDownloading;
            t.error = None;
            if t.started_at_ms.is_none() {
                t.started_at_ms = Some(now_ms());
            }
            t.finished_at_ms = None;
        })
        .await;

        // Submit job to 远端节点 (anonymous job_id only!)
        let submit_res = client
            .post(format!("{base}/jobs"))
            .header("X-API-Token", &settings.api_token)
            .json(&req_body)
            .send()
            .await;

        match submit_res {
            Ok(resp) if resp.status().is_success() => {}
            Ok(resp) => {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                self.update_task(&task_id, |t| {
                    t.stage = PipelineStage::Failed;
                    t.error = Some(format!("远端提交失败 HTTP {status}: {body}"));
                })
                .await;
                return;
            }
            Err(e) => {
                self.update_task(&task_id, |t| {
                    t.stage = PipelineStage::Failed;
                    t.error = Some(format!("无法连接 远端节点 服务端: {e}"));
                })
                .await;
                return;
            }
        }

        // Follow remote status until Done / Failed / Cancelled. Servers with
        // the SSE endpoint push updates; otherwise (old tunnel-server, or the
        // stream breaks) fall back to polling every 900ms.
        let mut events = match build_stream_client(&settings) {
            Ok(sc) => tokio::time::timeout(
                Duration::from_secs(10),
                open_job_events(&sc, base, &settings.api_token, &task.job_id),
            )
            .await
            .ok()
            .flatten(),
            Err(_) => None,
        };
        // The server re-sends the status at least every few seconds; a silent
        // stream for this long is considered dead and we switch to polling.
        const SSE_STALL: Duration = Duration::from_secs(20);
        let mut last_event = Instant::now();
        let mut consecutive_errs = 0u32;
        loop {
            if self.is_cancelled(&task_id).await {
                break;
            }
            if let Some(es) = events.as_mut() {
                match tokio::time::timeout(Duration::from_secs(1), es.next_status()).await {
                    // Quiet second: loop to re-check cancellation.
                    Err(_) => {
                        if last_event.elapsed() > SSE_STALL {
                            events = None;
                        }
                        continue;
                    }
                    Ok(Some(Ok(st))) => {
                        last_event = Instant::now();
                        if self.is_cancelled(&task_id).await {
                            break;
                        }
                        if self
                            .apply_remote_status(&task_id, &task, &settings, st, &mut dl_guard)
                            .await
                        {
                            break;
                        }
                        continue;
                    }
                    Ok(Some(Err(_)) | None) => {
                        events = None;
                        continue;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(900)).await;
            if self.is_cancelled(&task_id).await {
                break;
            }

            let poll_res = client
                .get(format!("{base}/jobs/{}", task.job_id))
                .header("X-API-Token", &settings.api_token)
                .send()
                .await;

            if self.is_cancelled(&task_id).await {
                break;
            }

            let st: M3u8JobStatus = match poll_res {
                Ok(resp) if resp.status().is_success() => match resp.json().await {
                    Ok(s) => {
                        consecutive_errs = 0;
                        s
                    }
                    Err(e) => {
                        consecutive_errs += 1;
                        if consecutive_errs > POLL_MAX_ERRS {
                            self.update_task(&task_id, |t| {
                                t.stage = PipelineStage::Failed;
                                t.error = Some(format!("状态解析失败: {e}"));
                            })
                            .await;
                            break;
                        }
                        continue;
                    }
                },
                Ok(resp) => {
                    consecutive_errs += 1;
                    if consecutive_errs > POLL_MAX_ERRS {
                        self.update_task(&task_id, |t| {
                            t.stage = PipelineStage::Failed;
                            t.error = Some(format!("轮询失败 HTTP {}", resp.status()));
                        })
                        .await;
                        break;
                    }
                    continue;
                }
                Err(e) => {
                    consecutive_errs += 1;
                    if consecutive_errs > POLL_MAX_ERRS {
                        self.update_task(&task_id, |t| {
                            t.stage = PipelineStage::Failed;
                            t.error = Some(format!("网络中断: {e}"));
                        })
                        .await;
                        break;
                    }
                    continue;
                }
            };

            if self.is_cancelled(&task_id).await {
                break;
            }

            if self
                .apply_remote_status(&task_id, &task, &settings, st, &mut dl_guard)
                .await
            {
                break;
            }
        }
    }

    /// Applies one remote status to the local task. Returns true when the
    /// remote job reached a terminal stage (stop following it).
    async fn apply_remote_status(
        &self,
        task_id: &str,
        task: &M3u8TaskItem,
        settings: &ClientSettings,
        st: M3u8JobStatus,
        dl_guard: &mut Option<SlotGuard>,
    ) -> bool {
        match st.stage {
            JobStage::Queued | JobStage::Starting | JobStage::Downloading => {
                self.update_task(task_id, |t| {
                    t.stage = PipelineStage::RemoteDownloading;
                    t.remote_engine = st.engine.clone();
                    t.remote_bytes = st.bytes;
                    t.remote_cnt = st.cnt;
                    t.remote_tot = st.tot;
                    t.remote_speed = st.inst_spd;
                    t.dl_dur_secs = st.dl_dur;
                })
                .await;
            }
            JobStage::Packing => {
                // Download finished -> release remote download slot immediately so next queued job starts downloading while this one packs in parallel!
                dl_guard.take();
                self.update_task(task_id, |t| {
                    t.stage = PipelineStage::RemotePacking;
                    t.remote_engine = st.engine.clone();
                    t.remote_bytes = st.bytes;
                    t.remote_speed = 0.0;
                    if st.dl_dur > 0.0 {
                        t.dl_dur_secs = st.dl_dur;
                    }
                })
                .await;
            }
            JobStage::Done => {
                dl_guard.take();
                self.fetch_and_merge_remote_logs(task_id, &task.job_id, settings)
                    .await;
                self.push_task_log(
                    task_id,
                    format!(
                        "[local] Remote packed .tar ({:.1} MB, dl={:.1}s, pack={:.1}s), queued for tunnel pull",
                        st.tar_bytes as f64 / (1024.0 * 1024.0),
                        st.dl_dur,
                        st.pack_dur
                    ),
                )
                .await;
                log_info(
                    "pipeline",
                    format!(
                        "[{}] Remote done: {:.1} MB (dl={:.1}s, pack={:.1}s)",
                        task.job_id,
                        st.tar_bytes as f64 / (1024.0 * 1024.0),
                        st.dl_dur,
                        st.pack_dur
                    ),
                );
                self.update_task(task_id, |t| {
                    t.stage = PipelineStage::WaitingPull;
                    t.remote_engine = st.engine.clone();
                    t.remote_bytes = st.tar_bytes;
                    t.pull_total = st.tar_bytes;
                    t.remote_speed = 0.0;
                    if st.dl_dur > 0.0 {
                        t.dl_dur_secs = st.dl_dur;
                    }
                    if st.pack_dur > 0.0 {
                        t.pack_dur_secs = st.pack_dur;
                    }
                })
                .await;
                self.persist_now().await;
                // Hand off to Stage 3 (tunnel pull queue) immediately in completion order!
                let _ = self.pull_tx.send(task_id.to_string());
                return true;
            }
            JobStage::Failed => {
                self.fetch_and_merge_remote_logs(task_id, &task.job_id, settings)
                    .await;
                let err_msg = st.error.unwrap_or_else(|| "远端下载失败".into());
                log_error(
                    "pipeline",
                    format!("[{}] Remote failed: {err_msg}", task.job_id),
                );
                self.push_task_log(task_id, format!("[local] Remote failed: {err_msg}"))
                    .await;
                self.update_task(task_id, |t| {
                    t.stage = PipelineStage::Failed;
                    t.finished_at_ms = Some(now_ms());
                    t.error = Some(err_msg);
                })
                .await;
                self.persist_now().await;
                return true;
            }
            JobStage::Cancelled => {
                self.update_task(task_id, |t| {
                    t.stage = PipelineStage::Cancelled;
                    t.finished_at_ms = Some(now_ms());
                })
                .await;
                return true;
            }
        }
        false
    }

    async fn local_consumer_loop(self: Arc<Self>, mut rx: mpsc::UnboundedReceiver<String>) {
        while let Some(task_id) = rx.recv().await {
            if self.is_cancelled(&task_id).await {
                continue;
            }
            let settings_ref = Arc::clone(&self.settings);
            let guard = Self::acquire_slot(&self.active_pull, &self.pull_notify, || {
                settings_ref
                    .try_read()
                    .map(|s| s.pull_concurrency.clamp(1, 4))
                    .unwrap_or(1)
            })
            .await;

            if self.is_cancelled(&task_id).await {
                drop(guard);
                continue;
            }

            let mgr = Arc::clone(&self);
            tokio::spawn(async move {
                let _guard = guard;
                mgr.process_local_task(task_id).await;
            });
        }
    }

    async fn process_local_task(self: Arc<Self>, task_id: String) {
        if self.is_cancelled(&task_id).await {
            return;
        }
        let task_opt = {
            let tasks = self.tasks.read().await;
            tasks.iter().find(|t| t.id == task_id).cloned()
        };
        let Some(task) = task_opt else {
            return;
        };

        let settings = self.settings.read().await.clone();
        let base = settings.server_url.trim_end_matches('/');
        let tar_path = cache_dir()
            .join("tars")
            .join(format!("{}.tar", task.job_id));
        if let Some(p) = tar_path.parent() {
            let _ = std::fs::create_dir_all(p);
        }

        self.update_task(&task_id, |t| {
            t.stage = PipelineStage::Pulling;
        })
        .await;

        let dl_url = format!("{base}/jobs/{}/download", task.job_id);
        let mgr_ref = Arc::clone(&self);
        let tid_clone = task_id.clone();
        let pull_start = Instant::now();
        let cancel_flag = StopFlag::new();
        self.cancel_flags
            .write()
            .await
            .insert(task_id.clone(), Arc::clone(&cancel_flag));

        self.push_task_log(&task_id, "[local] Starting 4-way Range pull over Hysteria2")
            .await;

        let (prog_tx, mut prog_rx) = tokio::sync::watch::channel((0u64, 0u64, 0.0f64, 0.0f64));
        let mgr_fwd = Arc::clone(&mgr_ref);
        let tid_fwd = tid_clone.clone();
        let fwd_handle = tokio::spawn(async move {
            while prog_rx.changed().await.is_ok() {
                let (dl, tot, spd, elapsed) = *prog_rx.borrow_and_update();
                mgr_fwd
                    .update_task(&tid_fwd, |t| {
                        t.pull_bytes = dl;
                        t.pull_total = tot;
                        t.pull_speed = spd;
                        t.pull_dur_secs = elapsed;
                    })
                    .await;
            }
        });

        let pull_res = download_with_range_resume_cancellable(
            &settings,
            &dl_url,
            &tar_path,
            Some(cancel_flag),
            |dl, tot, spd| {
                let elapsed = pull_start.elapsed().as_secs_f64();
                let _ = prog_tx.send((dl, tot, spd, elapsed));
            },
        )
        .await;
        drop(prog_tx);
        let _ = fwd_handle.await;

        self.cancel_flags.write().await.remove(&task_id);
        let pull_dur = pull_start.elapsed().as_secs_f64();

        if self.is_cancelled(&task_id).await {
            // Paused keeps the partial pull (.tdl.part/.tdl.state) for resuming.
            let discard = self
                .tasks
                .read()
                .await
                .iter()
                .find(|t| t.id == task_id)
                .map(|t| t.stage != PipelineStage::Paused)
                .unwrap_or(true);
            if discard {
                let _ = tokio::fs::remove_file(&tar_path).await;
            }
            return;
        }

        if let Err(e) = pull_res {
            log_error("pipeline", format!("[{}] Pull failed: {e}", task.job_id));
            self.push_task_log(&task_id, format!("[local] Pull failed: {e}"))
                .await;
            self.update_task(&task_id, |t| {
                t.stage = PipelineStage::Failed;
                t.pull_dur_secs = pull_dur;
                t.finished_at_ms = Some(now_ms());
                t.error = Some(format!("拉回失败（远端保留可重试）: {e}"));
            })
            .await;
            self.persist_now().await;
            return;
        }

        log_info(
            "pipeline",
            format!(
                "[{}] Pull verified in {:.1}s, deleting remote .tar",
                task.job_id, pull_dur
            ),
        );
        self.push_task_log(
            &task_id,
            format!("[local] Pull 100% verified ({pull_dur:.1}s), wiping remote .tar"),
        )
        .await;

        // 100% byte-verified pull succeeded -> immediately wipe remote .tar!
        if let Ok(client) = build_tunnel_client(&settings, 20) {
            let _ = client
                .delete(format!("{base}/jobs/{}", task.job_id))
                .header("X-API-Token", &settings.api_token)
                .send()
                .await;
        }

        // Hand off to Stage 4+5 (local mux + ffprobe) and immediately release Stage 3 tunnel slot!
        self.update_task(&task_id, |t| {
            t.stage = PipelineStage::Muxing;
            t.pull_speed = 0.0;
            t.pull_dur_secs = pull_dur;
            t.mux_progress = 0.0;
            t.mux_phase = "排队等待封装".to_string();
        })
        .await;
        let _ = self.mux_tx.send(task_id);
    }

    async fn local_mux_loop(self: Arc<Self>, mut rx: mpsc::UnboundedReceiver<String>) {
        while let Some(task_id) = rx.recv().await {
            if self.is_cancelled(&task_id).await {
                continue;
            }
            let task_opt = {
                let tasks = self.tasks.read().await;
                tasks.iter().find(|t| t.id == task_id).cloned()
            };
            let Some(task) = task_opt else {
                continue;
            };

            let settings = self.settings.read().await.clone();
            let work_dir = cache_dir().join("work").join(&task.job_id);
            let tar_path = cache_dir()
                .join("tars")
                .join(format!("{}.tar", task.job_id));

            self.update_task(&task_id, |t| {
                t.stage = PipelineStage::Muxing;
                t.pull_speed = 0.0;
                t.mux_progress = 0.0;
                t.mux_phase = "准备解包".to_string();
            })
            .await;

            let base_out_dir = settings.effective_output_dir();
            let out_dir = if settings.m3u8_group_by_actress {
                let idx = crate::catalog::load_actresses_index();
                let canon = crate::catalog::resolve_canonical_actress(
                    &idx,
                    &task.actress,
                    &task.meta.actress_jp,
                );
                let sub = base_out_dir.join(crate::catalog::sanitize_key(&canon));
                let _ = std::fs::create_dir_all(&sub);
                sub
            } else {
                base_out_dir
            };
            let safe_name = sanitize_filename(&task.title);
            let out_mp4 = unique_mp4_path(&out_dir, &safe_name);

            let app_cfg = PianKuConfig::load();
            let lib_root = {
                let s = settings.library_export_dir.trim();
                if !s.is_empty() {
                    Some(PathBuf::from(s))
                } else {
                    app_cfg.last_library_root.as_deref().map(PathBuf::from)
                }
            };
            let (ffmpeg_bin, ffprobe_bin, _) = resolve_ffmpeg_bins(&app_cfg, lib_root.as_deref());

            let (prog_tx, mut prog_rx) = mpsc::unbounded_channel::<(f64, String)>();
            let mgr_prog = Arc::clone(&self);
            let tid_prog = task_id.clone();
            let prog_handle = tokio::spawn(async move {
                let mut last_emit = Instant::now() - Duration::from_secs(1);
                let mut last_phase = String::new();
                while let Some((pct, phase)) = prog_rx.recv().await {
                    let phase_changed = phase != last_phase;
                    if phase_changed || last_emit.elapsed() >= Duration::from_millis(200) {
                        last_emit = Instant::now();
                        last_phase = phase.clone();
                        mgr_prog
                            .update_task(&tid_prog, |t| {
                                t.mux_progress = pct.clamp(0.0, 100.0);
                                t.mux_phase = phase;
                            })
                            .await;
                    }
                }
            });

            let mux_start = Instant::now();
            let mux_res =
                unpack_and_mux(&tar_path, &work_dir, &out_mp4, &ffmpeg_bin, prog_tx).await;
            let _ = prog_handle.await;
            let mux_dur = mux_start.elapsed().as_secs_f64();
            let _ = tokio::fs::remove_dir_all(&work_dir).await;
            let _ = tokio::fs::remove_file(&tar_path).await;

            if let Err(e) = mux_res {
                log_error("pipeline", format!("[{}] Mux failed: {e}", task.job_id));
                self.push_task_log(&task_id, format!("[local] Mux failed: {e}"))
                    .await;
                self.update_task(&task_id, |t| {
                    t.stage = PipelineStage::Failed;
                    t.mux_dur_secs = mux_dur;
                    t.mux_phase.clear();
                    t.finished_at_ms = Some(now_ms());
                    t.error = Some(format!("本地混流失败: {e}"));
                })
                .await;
                self.persist_now().await;
                continue;
            }

            // Local ffprobe self-verification
            self.update_task(&task_id, |t| {
                t.stage = PipelineStage::Verifying;
                t.mux_dur_secs = mux_dur;
                t.mux_progress = 96.0;
                t.mux_phase = "校验视频时长".to_string();
            })
            .await;

            let verify_start = Instant::now();
            let probe_res = probe_mp4_duration(&out_mp4, &ffprobe_bin).await;
            let verify_dur = verify_start.elapsed().as_secs_f64();
            let dur = match probe_res {
                Ok(d) if d > 0.0 => d,
                Ok(d) => {
                    let msg = format!("ffprobe 自检未通过：无效时长 ({d}s)");
                    log_error("pipeline", format!("[{}] {msg}", task.job_id));
                    self.push_task_log(&task_id, format!("[local] {msg}")).await;
                    self.update_task(&task_id, |t| {
                        t.stage = PipelineStage::Failed;
                        t.verify_dur_secs = verify_dur;
                        t.finished_at_ms = Some(now_ms());
                        t.error = Some(msg);
                    })
                    .await;
                    self.persist_now().await;
                    continue;
                }
                Err(e) => {
                    let msg = format!("ffprobe 自检未通过: {e}");
                    log_error("pipeline", format!("[{}] {msg}", task.job_id));
                    self.push_task_log(&task_id, format!("[local] {msg}")).await;
                    self.update_task(&task_id, |t| {
                        t.stage = PipelineStage::Failed;
                        t.verify_dur_secs = verify_dur;
                        t.finished_at_ms = Some(now_ms());
                        t.error = Some(msg);
                    })
                    .await;
                    self.persist_now().await;
                    continue;
                }
            };
            let out_str = out_mp4.to_string_lossy().to_string();
            log_info(
                "pipeline",
                format!(
                    "[{}] Completed -> {} (mux={mux_dur:.1}s, verify={verify_dur:.2}s, dur={dur:.1}s)",
                    task.job_id, out_str
                ),
            );
            self.push_task_log(
                &task_id,
                format!("[local] Done: {out_str} (mux={mux_dur:.1}s, verify={verify_dur:.2}s, dur={dur:.1}s)"),
            )
            .await;
            self.update_task(&task_id, |t| {
                t.stage = PipelineStage::Done;
                t.output_path = Some(out_str.clone());
                t.verified_duration_secs = Some(dur);
                t.verify_dur_secs = verify_dur;
                t.mux_progress = 100.0;
                t.mux_phase.clear();
                t.finished_at_ms = Some(now_ms());
            })
            .await;
            self.record_downloaded_code(&task.title).await;
            self.persist_now().await;

            // Record video + actress relationship in standalone catalog and cache cover/avatar asynchronously
            let cat_task = task.clone();
            let cat_settings = settings.clone();
            let cat_filename = out_mp4
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("{safe_name}.mp4"));
            let cat_size = tokio::fs::metadata(&out_mp4)
                .await
                .map(|m| m.len())
                .unwrap_or(task.pull_total);
            let cat_events = Arc::clone(&self.events);
            tokio::spawn(async move {
                let referer = cat_task
                    .headers
                    .get("Referer")
                    .map(|s| s.as_str())
                    .unwrap_or("");
                let src = detect_source(&cat_task.page_url, referer, &cat_task.url);
                let cover_stem = if src == "missav" || src == "jable" {
                    format!("{}_{src}", cat_task.code)
                } else {
                    cat_task.code.clone()
                };
                let cover_rel = if !cat_task.cover_url.is_empty() && !cat_task.code.is_empty() {
                    download_catalog_image(
                        &cat_settings,
                        &cat_task.cover_url,
                        referer,
                        "covers",
                        &cover_stem,
                    )
                    .await
                    .unwrap_or_default()
                } else {
                    String::new()
                };
                let av_rel = if !cat_task.avatar_url.is_empty() && !cat_task.actress.is_empty() {
                    download_catalog_image(
                        &cat_settings,
                        &cat_task.avatar_url,
                        referer,
                        "avatars",
                        &cat_task.actress,
                    )
                    .await
                    .unwrap_or_default()
                } else {
                    String::new()
                };
                if !cat_task.actress.is_empty() || !cat_task.meta.actress_jp.is_empty() {
                    let _ = upsert_actress_profile(
                        &cat_task.actress,
                        &cat_task.meta.actress_jp,
                        &av_rel,
                        "",
                        "",
                        "",
                        &src,
                        "",
                    );
                }
                let mut titles = BTreeMap::new();
                if !cat_task.title.is_empty() {
                    titles.insert(src.clone(), cat_task.title.clone());
                }
                let mut covers = BTreeMap::new();
                if !cover_rel.is_empty() {
                    covers.insert(src.clone(), cover_rel.clone());
                }
                let mut urls = BTreeMap::new();
                if !cat_task.page_url.is_empty() {
                    urls.insert(src.clone(), cat_task.page_url.clone());
                }
                let entry = CatalogVideoEntry {
                    credited_as: String::new(),
                    code: cat_task.code.clone(),
                    filename: cat_filename,
                    downloaded_from: src,
                    title: cat_task.title.clone(),
                    jp_title: cat_task.meta.jp_title.clone(),
                    titles,
                    actress: cat_task.actress.clone(),
                    cover: cover_rel,
                    covers,
                    urls,
                    m3u8_url: cat_task.url.clone(),
                    release_date: cat_task.meta.release_date.clone(),
                    genres: cat_task.meta.genres.clone(),
                    series: cat_task.meta.series.clone(),
                    maker: cat_task.meta.maker.clone(),
                    director: cat_task.meta.director.clone(),
                    label: cat_task.meta.label.clone(),
                    duration_secs: dur,
                    size_bytes: cat_size,
                    downloaded_at: now_ms() / 1000,
                };
                let actress_jp = cat_task.meta.actress_jp.clone();
                let lib_dir = cat_settings.library_export_dir.trim().to_string();
                // File IO + the library write lock: keep it off the async workers.
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = upsert_catalog_video(entry, &actress_jp);
                    if !lib_dir.is_empty() {
                        let _ = crate::catalog::export_catalog_to_library(std::path::Path::new(
                            &lib_dir,
                        ));
                    }
                })
                .await;
                cat_events.library_updated();
            });

            // Send desktop notification when the last active task completes
            let (remaining_active, done_cnt) = {
                let tasks = self.tasks.read().await;
                let rem = tasks
                    .iter()
                    .filter(|t| {
                        !matches!(
                            t.stage,
                            PipelineStage::Done | PipelineStage::Failed | PipelineStage::Cancelled
                        )
                    })
                    .count();
                let done = tasks
                    .iter()
                    .filter(|t| t.stage == PipelineStage::Done)
                    .count();
                (rem, done)
            };
            if remaining_active == 0 {
                send_desktop_notification(
                    "PianKu 下载全部完成",
                    &format!("已完成 {done_cnt} 个视频任务，已自动入库可立即播放"),
                );
            }
        }
    }
}

async fn unpack_and_mux(
    tar_path: &Path,
    work_dir: &Path,
    out_mp4: &Path,
    ffmpeg: &Path,
    progress_tx: mpsc::UnboundedSender<(f64, String)>,
) -> anyhow::Result<()> {
    if let Some(parent) = out_mp4.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let _ = tokio::fs::remove_dir_all(work_dir).await;
    tokio::fs::create_dir_all(work_dir).await?;

    // Phase 1 (0%..35%): Unpack tar in blocking pool with byte-level progress
    let tp = tar_path.to_path_buf();
    let wd = work_dir.to_path_buf();
    let tx_unpack = progress_tx.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let tar_size = std::fs::metadata(&tp)?.len().max(1);
        let f = std::fs::File::open(&tp)?;
        let mut archive = tar::Archive::new(f);
        let mut unpacked_bytes: u64 = 0;
        let mut file_count: u64 = 0;
        let mut last_send = Instant::now() - Duration::from_secs(1);
        let _ = tx_unpack.send((0.0, "解包分片".to_string()));
        for entry_res in archive.entries()? {
            let mut entry = entry_res?;
            let sz = entry.size();
            entry.unpack_in(&wd)?;
            unpacked_bytes = unpacked_bytes.saturating_add(sz);
            file_count += 1;
            if last_send.elapsed() >= Duration::from_millis(150) {
                last_send = Instant::now();
                let pct = (unpacked_bytes as f64 / tar_size as f64).clamp(0.0, 1.0) * 35.0;
                let _ = tx_unpack.send((pct, format!("解包分片 ({file_count})")));
            }
        }
        let _ = tx_unpack.send((35.0, "准备混流".to_string()));
        Ok(())
    })
    .await??;

    // Locate video and audio files in work_dir and sum total media bytes
    let mut video_files: Vec<PathBuf> = Vec::new();
    let mut audio_files: Vec<PathBuf> = Vec::new();
    let mut input_total_bytes: u64 = 0;
    let mut stack = vec![work_dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let mut rd = tokio::fs::read_dir(&cur).await?;
        while let Ok(Some(entry)) = rd.next_entry().await {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                let ext = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if matches!(ext.as_str(), "ts" | "m4s" | "mp4") {
                    if let Ok(md) = entry.metadata().await {
                        input_total_bytes = input_total_bytes.saturating_add(md.len());
                    }
                    video_files.push(p);
                } else if matches!(ext.as_str(), "aac" | "m4a" | "opus") {
                    if let Ok(md) = entry.metadata().await {
                        input_total_bytes = input_total_bytes.saturating_add(md.len());
                    }
                    audio_files.push(p);
                }
            }
        }
    }
    video_files.sort();
    audio_files.sort();
    let input_total_bytes = input_total_bytes.max(1);

    if video_files.is_empty() && audio_files.is_empty() {
        anyhow::bail!("解包后未找到可混流的媒体文件");
    }

    let make_concat_file = |files: &[PathBuf], name: &str| -> String {
        let _ = name;
        let mut content = String::new();
        for f in files {
            let normalized = f
                .to_string_lossy()
                .replace('\\', "/")
                .replace('\'', "'\\''");
            content.push_str(&format!("file '{normalized}'\n"));
        }
        content
    };

    let mut cmd = Command::new(ffmpeg);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
        "-nostats",
    ]);

    if !video_files.is_empty() {
        if video_files.len() == 1 {
            cmd.arg("-i").arg(&video_files[0]);
        } else {
            let vlist = work_dir.join("concat_video.txt");
            tokio::fs::write(&vlist, make_concat_file(&video_files, "v")).await?;
            cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(&vlist);
        }
    }

    if !audio_files.is_empty() {
        if audio_files.len() == 1 {
            cmd.arg("-i").arg(&audio_files[0]);
        } else {
            let alist = work_dir.join("concat_audio.txt");
            tokio::fs::write(&alist, make_concat_file(&audio_files, "a")).await?;
            cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(&alist);
        }
    }

    let mut child = cmd
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(out_mp4)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("无法启动 ffmpeg ({}): {e}", ffmpeg.display()))?;

    let _ = progress_tx.send((35.0, "混流封装".to_string()));

    // Drain stderr concurrently so the pipe can never block ffmpeg.
    let stderr_handle = child.stderr.take().map(|mut err| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf).await;
            buf
        })
    });

    // Phase 2 (35%..95%): Stream `-progress pipe:1` key=value pairs from stdout.
    // Because we use `-c copy`, output `total_size` closely tracks `input_total_bytes`.
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(val) = line.strip_prefix("total_size=") {
                if let Ok(bytes) = val.trim().parse::<u64>() {
                    let frac = (bytes as f64 / input_total_bytes as f64).clamp(0.0, 1.0);
                    if frac >= 0.98 {
                        let _ = progress_tx.send((92.0, "整理 MP4 索引".to_string()));
                    } else {
                        let _ = progress_tx.send((35.0 + frac * 55.0, "混流封装".to_string()));
                    }
                }
            } else if line.trim() == "progress=end" {
                let _ = progress_tx.send((95.0, "混流完成".to_string()));
            }
        }
    }

    let status = child.wait().await?;
    let stderr_bytes = match stderr_handle {
        Some(h) => h.await.unwrap_or_default(),
        None => Vec::new(),
    };

    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        anyhow::bail!(
            "ffmpeg 混流返回错误码 {:?}{}",
            status.code(),
            if stderr.is_empty() {
                String::new()
            } else {
                format!(": {stderr}")
            }
        );
    }
    Ok(())
}

async fn probe_mp4_duration(path: &Path, ffprobe: &Path) -> anyhow::Result<f64> {
    let mut cmd = Command::new(ffprobe);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = cmd
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()
        .await
        .map_err(|e| anyhow::anyhow!("无法启动 ffprobe ({}): {e}", ffprobe.display()))?;
    if !out.status.success() {
        anyhow::bail!("ffprobe failed");
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let dur: f64 = s.parse()?;
    Ok(dur)
}

/// Start local 127.0.0.1 HTTP receiver so ScriptCat browser userscript can push m3u8 items
/// and query downloaded video codes directly from TunnelDL's download history!
/// Shared secret the userscript must send as `X-PianKu-Token`. Kept in the OS keychain
/// and swappable at runtime (regenerating takes effect immediately).
#[derive(Clone)]
pub struct PushGuard {
    pub token: Arc<std::sync::RwLock<String>>,
    pub port: u16,
}

const PUSH_TOKEN_KEY: &str = "push:token";

fn new_push_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Load the push token from the keychain, creating one on first run.
pub fn load_or_create_push_token() -> String {
    match pianku_core::secrets::get(PUSH_TOKEN_KEY) {
        Ok(Some(t)) if !t.trim().is_empty() => t,
        other => {
            if let Err(e) = other {
                log_error("push", format!("读取推送 token 失败，将生成新的: {e:#}"));
            }
            let t = new_push_token();
            if let Err(e) = pianku_core::secrets::set(PUSH_TOKEN_KEY, &t) {
                log_error("push", format!("保存推送 token 失败: {e:#}"));
            }
            t
        }
    }
}

/// Generate and persist a new push token (the old one stops working immediately).
pub fn regenerate_push_token(guard: &PushGuard) -> anyhow::Result<String> {
    let t = new_push_token();
    pianku_core::secrets::set(PUSH_TOKEN_KEY, &t)?;
    *guard.token.write().unwrap_or_else(|p| p.into_inner()) = t.clone();
    Ok(t)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Reject anything that is not the paired userscript:
/// - `Host` must be `127.0.0.1:<port>` or `localhost:<port>` (blocks DNS-rebinding pages);
/// - `X-PianKu-Token` must match the paired token.
///
/// No CORS headers are sent at all: the userscript uses `GM_xmlhttpRequest`, which is not
/// subject to CORS, while ordinary web pages can neither read responses nor pass the
/// JSON preflight.
async fn push_auth(
    axum::extract::State(guard): axum::extract::State<PushGuard>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    let host = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let allowed_hosts = [
        format!("127.0.0.1:{}", guard.port),
        format!("localhost:{}", guard.port),
    ];
    if !allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({ "ok": false, "error": "forbidden host" })),
        )
            .into_response();
    }

    let provided = req
        .headers()
        .get("x-pianku-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    let expected = guard
        .token
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if expected.is_empty() || !constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({
                "ok": false,
                "error": "unauthorized",
                "message": "推送 token 不正确：请在 PianKu「设置 → 下载」复制配对 token，填到油猴脚本菜单「设置 PianKu 配对 token」里"
            })),
        )
            .into_response();
    }
    next.run(req).await
}

pub const USERSCRIPT_TEMPLATE: &str = include_str!("../../../userscript/m3u8-batch-helper.user.js");

pub fn render_userscript_with_token(token: &str, port: u16) -> String {
    let mut s = USERSCRIPT_TEMPLATE.replace(
        "const DEFAULT_PIANKU_TOKEN = \"\";",
        &format!(
            "const DEFAULT_PIANKU_TOKEN = \"{}\";",
            token.replace('"', "")
        ),
    );
    if port != 17980 {
        s = s.replace("127.0.0.1:17980", &format!("127.0.0.1:{port}"));
    }
    s
}

pub async fn start_local_push_server(pipeline: Arc<PipelineManager>, guard: PushGuard) {
    use axum::{
        Json, Router,
        http::{HeaderMap, StatusCode, header},
        response::IntoResponse,
        routing::{get, post},
    };

    let port = guard.port;
    let script_guard = guard.clone();
    let script_route = Router::new().route(
        "/m3u8-batch-helper.user.js",
        get(move |headers: HeaderMap| {
            let g = script_guard.clone();
            async move {
                let host = headers
                    .get(header::HOST)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if !host.starts_with("127.0.0.1") && !host.starts_with("localhost") {
                    return (StatusCode::FORBIDDEN, "forbidden").into_response();
                }
                let tok = g.token.read().map(|t| t.clone()).unwrap_or_default();
                let body = render_userscript_with_token(&tok, g.port);
                (
                    [(
                        header::CONTENT_TYPE,
                        "application/javascript; charset=utf-8",
                    )],
                    body,
                )
                    .into_response()
            }
        }),
    );

    let auth_routes = Router::new()
        .route(
            "/push",
            post(
                |axum::extract::State(mgr): axum::extract::State<Arc<PipelineManager>>,
                 Json(items): Json<Vec<AddM3u8ItemReq>>| async move {
                    let added = mgr.enqueue_items(items).await;
                    Json(serde_json::json!({ "ok": true, "added": added.len() }))
                },
            ),
        )
        .route(
            "/downloaded-codes",
            get(
                |axum::extract::State(mgr): axum::extract::State<Arc<PipelineManager>>| async move {
                    let (codes, active_codes) = mgr.get_codes_snapshot().await;
                    Json(serde_json::json!({
                        "ok": true,
                        "codes": codes,
                        "active_codes": active_codes
                    }))
                },
            ),
        )
        .route(
            "/sync-catalog-media",
            post(
                |axum::extract::State(mgr): axum::extract::State<Arc<PipelineManager>>,
                 Json(items): Json<Vec<SyncMediaItemReq>>| async move {
                    let settings = mgr.settings.read().await.clone();
                    let updated = sync_catalog_media(&settings, items).await;
                    Json(serde_json::json!({ "ok": true, "updated": updated }))
                },
            ),
        )
        .layer(axum::middleware::from_fn_with_state(guard, push_auth))
        .with_state(pipeline);

    let app = auth_routes.merge(script_route);

    let addr = format!("127.0.0.1:{port}");
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            log_info(
                "push",
                format!("Local userscript server listening on http://{addr} (token required)"),
            );
            let _ = axum::serve(listener, app).await;
        }
        Err(e) => log_error("push", format!("无法监听 {addr}: {e}")),
    }
}
