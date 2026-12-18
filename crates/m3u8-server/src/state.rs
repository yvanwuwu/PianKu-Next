use crate::config::ServerConfig;
use m3u8_protocol::{CreateM3u8JobReq, JobStage, M3u8JobStatus};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, RwLock, broadcast};
use tokio_util::sync::CancellationToken;

pub const MAX_SERVER_LOGS: usize = 600;
pub const MAX_JOB_LOGS: usize = 160;
const MAX_LOG_FILE_BYTES: u64 = 8 * 1024 * 1024;

pub struct JobEntry {
    pub status: M3u8JobStatus,
    /// Identifies the worker run that owns this entry. A job deleted and
    /// re-created under the same id gets a new run id, so a late update from
    /// the old (cancelled) worker can never overwrite the new job.
    pub run_id: u64,
    pub cancel: CancellationToken,
    pub logs: Vec<String>,
    /// Original request (URL + headers). Kept only while the job is active so it
    /// can be resumed after a restart; dropped as soon as the job finishes.
    pub req: Option<CreateM3u8JobReq>,
}

/// On-disk form of a job in `jobs.json`.
#[derive(Serialize, Deserialize)]
pub struct PersistedJob {
    pub status: M3u8JobStatus,
    #[serde(default)]
    pub req: Option<CreateM3u8JobReq>,
}

#[derive(Serialize, Deserialize, Default)]
struct PersistedState {
    jobs: Vec<PersistedJob>,
}

pub struct AppState {
    pub config: ServerConfig,
    pub jobs: RwLock<HashMap<String, JobEntry>>,
    pub server_logs: Mutex<VecDeque<String>>,
    /// Currently admitted downloading jobs and when each began.
    pub admitted: RwLock<HashMap<String, Instant>>,
    /// Notifies queued jobs when a slot opens or bandwidth telemetry updates.
    pub slot_notify: Arc<Notify>,
    /// Every status change is broadcast here for the SSE endpoints.
    pub events: broadcast::Sender<M3u8JobStatus>,
    next_run_id: AtomicU64,
    persist_lock: tokio::sync::Mutex<()>,
    log_file: PathBuf,
}

pub fn is_active(stage: &JobStage) -> bool {
    matches!(
        stage,
        JobStage::Queued | JobStage::Starting | JobStage::Downloading | JobStage::Packing
    )
}

pub fn is_terminal(stage: &JobStage) -> bool {
    !is_active(stage)
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn format_utc_hms() -> String {
    let secs = now_unix();
    format!(
        "{:02}:{:02}:{:02}Z",
        (secs / 3600) % 24,
        (secs / 60) % 60,
        secs % 60
    )
}

pub fn empty_status(job_id: &str, stage: JobStage, engine: &str) -> M3u8JobStatus {
    M3u8JobStatus {
        job_id: job_id.to_string(),
        stage,
        engine: engine.to_string(),
        cnt: 0,
        tot: 0,
        bytes: 0,
        inst_spd: 0.0,
        avg_spd: 0.0,
        dl_dur: 0.0,
        pack_dur: 0.0,
        tar_bytes: 0,
        reused: false,
        error: None,
        updated_at: now_unix(),
    }
}

/// Status reported for a finished .tar found on disk (cache hit / after restart).
pub fn cached_done_status(job_id: &str, tar_bytes: u64) -> M3u8JobStatus {
    M3u8JobStatus {
        cnt: 1,
        tot: 1,
        bytes: tar_bytes,
        tar_bytes,
        reused: true,
        ..empty_status(job_id, JobStage::Done, "cache")
    }
}

/// Constant-time byte comparison (length is not secret).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl AppState {
    pub fn new(config: ServerConfig) -> Self {
        let (events, _) = broadcast::channel(512);
        let log_file = config.log_file();
        Self {
            admitted: RwLock::new(HashMap::new()),
            slot_notify: Arc::new(Notify::new()),
            config,
            jobs: RwLock::new(HashMap::new()),
            server_logs: Mutex::new(VecDeque::with_capacity(MAX_SERVER_LOGS)),
            events,
            next_run_id: AtomicU64::new(1),
            persist_lock: tokio::sync::Mutex::new(()),
            log_file,
        }
    }

    pub fn new_run_id(&self) -> u64 {
        self.next_run_id.fetch_add(1, Ordering::Relaxed)
    }

    pub fn push_log(&self, level: &str, msg: impl AsRef<str>) {
        let msg = msg.as_ref();
        let line = format!("[{}][{}] {}", format_utc_hms(), level, msg);
        match level {
            "WARN" => tracing::warn!("{msg}"),
            "ERROR" => tracing::error!("{msg}"),
            _ => tracing::info!("{msg}"),
        }
        if let Ok(mut buf) = self.server_logs.lock() {
            if buf.len() >= MAX_SERVER_LOGS {
                buf.pop_front();
            }
            buf.push_back(line.clone());
        }
        // Simple size-based rotation: keep one previous file.
        if std::fs::metadata(&self.log_file).is_ok_and(|m| m.len() > MAX_LOG_FILE_BYTES) {
            let _ = std::fs::rename(&self.log_file, self.log_file.with_extension("log.1"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_file)
        {
            let _ = writeln!(f, "{line}");
        }
    }

    pub fn tail_logs(&self, tail: usize) -> Vec<String> {
        let n = tail.clamp(1, MAX_SERVER_LOGS);
        match self.server_logs.lock() {
            Ok(buf) => {
                let skip = buf.len().saturating_sub(n);
                buf.iter().skip(skip).cloned().collect()
            }
            Err(_) => vec![],
        }
    }

    /// Applies `f` to the job's status if `run_id` still owns the entry.
    /// Broadcasts the new status and persists when the stage changed.
    pub async fn update_status<F>(&self, job_id: &str, run_id: u64, f: F)
    where
        F: FnOnce(&mut M3u8JobStatus),
    {
        let (snapshot, stage_changed) = {
            let mut jobs = self.jobs.write().await;
            let Some(entry) = jobs.get_mut(job_id) else {
                return;
            };
            if entry.run_id != run_id {
                return;
            }
            let before = entry.status.stage.clone();
            f(&mut entry.status);
            entry.status.updated_at = now_unix();
            let changed = before != entry.status.stage;
            if changed && is_terminal(&entry.status.stage) {
                // Privacy: forget URL and headers once the job is over.
                entry.req = None;
            }
            (entry.status.clone(), changed)
        };
        let _ = self.events.send(snapshot);
        if stage_changed {
            self.persist().await;
        }
    }

    pub async fn append_job_log(&self, job_id: &str, level: &str, msg: impl AsRef<str>) {
        let line = format!("[{}][{}] {}", format_utc_hms(), level, msg.as_ref());
        let mut jobs = self.jobs.write().await;
        if let Some(entry) = jobs.get_mut(job_id) {
            if entry.logs.len() >= MAX_JOB_LOGS {
                entry.logs.remove(0);
            }
            entry.logs.push(line);
        }
    }

    pub async fn status_of(&self, job_id: &str) -> Option<M3u8JobStatus> {
        self.jobs.read().await.get(job_id).map(|e| e.status.clone())
    }

    pub async fn active_count(&self) -> usize {
        self.jobs
            .read()
            .await
            .values()
            .filter(|e| is_active(&e.status.stage))
            .count()
    }

    /// Bandwidth-aware admission: always allow up to `max_concurrent_jobs`;
    /// when `target_bandwidth_kib > 0` and all running jobs have warmed up (>= 8s)
    /// without saturating 85% of target bandwidth, admit extra jobs up to
    /// `max_dynamic_jobs`.
    pub async fn try_admit_job(&self, job_id: &str) -> bool {
        let base = self.config.max_concurrent_jobs.max(1);
        let max_dyn = self.config.max_dynamic_jobs.max(base);
        let mut admitted = self.admitted.write().await;
        if admitted.contains_key(job_id) {
            return true;
        }
        let active = admitted.len();
        if active < base {
            admitted.insert(job_id.to_string(), Instant::now());
            return true;
        }
        if self.config.target_bandwidth_kib == 0 || active >= max_dyn {
            return false;
        }
        let now = Instant::now();
        let warmed = admitted
            .values()
            .all(|started| now.duration_since(*started) >= Duration::from_secs(8));
        if !warmed {
            return false;
        }
        let jobs = self.jobs.read().await;
        let total_bps: f64 = admitted
            .keys()
            .filter_map(|id| jobs.get(id))
            .map(|e| e.status.inst_spd.max(0.0))
            .sum();
        let target_bps = self.config.target_bandwidth_kib as f64 * 1024.0;
        if total_bps < target_bps * 0.85 {
            admitted.insert(job_id.to_string(), now);
            return true;
        }
        false
    }

    pub async fn release_job_slot(&self, job_id: &str) {
        self.admitted.write().await.remove(job_id);
        self.slot_notify.notify_waiters();
    }

    /// Returns `(total_inst_spd_bps, active_downloading_count, queued_count)`.
    pub async fn aggregate_download_speed(&self) -> (f64, usize, usize) {
        let admitted = self.admitted.read().await;
        let jobs = self.jobs.read().await;
        let total_bps: f64 = admitted
            .keys()
            .filter_map(|id| jobs.get(id))
            .map(|e| e.status.inst_spd.max(0.0))
            .sum();
        let queued = jobs
            .values()
            .filter(|e| e.status.stage == JobStage::Queued)
            .count();
        (total_bps, admitted.len(), queued)
    }

    /// Writes all jobs to `jobs.json` atomically (tmp file + rename).
    pub async fn persist(&self) {
        let _guard = self.persist_lock.lock().await;
        let state = {
            let jobs = self.jobs.read().await;
            let mut list: Vec<PersistedJob> = jobs
                .values()
                .map(|e| PersistedJob {
                    status: e.status.clone(),
                    req: e.req.clone(),
                })
                .collect();
            list.sort_by(|a, b| a.status.job_id.cmp(&b.status.job_id));
            PersistedState { jobs: list }
        };
        let path = self.config.state_file();
        let res = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            let data = serde_json::to_vec_pretty(&state).map_err(std::io::Error::other)?;
            std::fs::write(&tmp, data)?;
            std::fs::rename(&tmp, &path)
        })
        .await;
        match res {
            Ok(Ok(())) => {}
            Ok(Err(e)) => self.push_log("WARN", format!("Failed to save jobs.json: {e}")),
            Err(e) => self.push_log("WARN", format!("Failed to save jobs.json: {e}")),
        }
    }

    /// Reads `jobs.json`. Missing or corrupt files yield an empty list.
    pub fn load_persisted(&self) -> Vec<PersistedJob> {
        let path = self.config.state_file();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return vec![];
        };
        match serde_json::from_str::<PersistedState>(&raw) {
            Ok(s) => s.jobs,
            Err(e) => {
                self.push_log(
                    "WARN",
                    format!("Ignoring unreadable {}: {e}", path.display()),
                );
                vec![]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ct_eq() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret2"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn stage_helpers() {
        assert!(is_active(&JobStage::Queued));
        assert!(is_active(&JobStage::Packing));
        assert!(is_terminal(&JobStage::Done));
        assert!(is_terminal(&JobStage::Cancelled));
    }
}
