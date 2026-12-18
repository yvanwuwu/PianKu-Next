use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// GET /health response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResp {
    pub ok: bool,
    pub version: String,
    pub active_jobs: usize,
    pub free_gb: f64,
    pub tmp_dir: String,
    pub downloads_dir: String,
}

/// POST /jobs request (privacy-first: only anonymous job_id, never real title)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateM3u8JobReq {
    pub job_id: String,
    pub url: String,
    #[serde(default = "default_threads")]
    pub threads: u32,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// Optional preferred engine: "auto" | "re" | "yt-dlp"
    #[serde(default = "default_engine")]
    pub engine: String,
}

fn default_threads() -> u32 {
    12
}

fn default_engine() -> String {
    "auto".to_string()
}

/// Lifecycle stage of a remote m3u8 job
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStage {
    Queued,
    Starting,
    Downloading,
    Packing,
    Done,
    Failed,
    Cancelled,
}

/// GET /jobs/:job_id response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct M3u8JobStatus {
    pub job_id: String,
    pub stage: JobStage,
    pub engine: String,
    /// Downloaded segments / progress count
    pub cnt: u64,
    /// Total segments (0 if unknown yet)
    pub tot: u64,
    /// Downloaded bytes on disk (all files in job dir)
    pub bytes: u64,
    /// Instantaneous speed (bytes/sec)
    pub inst_spd: f64,
    /// Average speed (bytes/sec)
    pub avg_spd: f64,
    /// Download phase duration in seconds
    pub dl_dur: f64,
    /// Pack phase duration in seconds
    pub pack_dur: f64,
    /// Final .tar archive size in bytes (available when stage == Done)
    pub tar_bytes: u64,
    /// Whether an existing .tar was reused from cache
    pub reused: bool,
    /// Error message when stage == Failed
    pub error: Option<String>,
    /// Unix timestamp (seconds) of last update
    pub updated_at: u64,
}

/// GET /remnants?ids=id1,id2 response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemnantsResp {
    pub remnants: Vec<String>,
}

/// Item in GET /downloads (Aria2 C:\Downloads files)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadFileInfo {
    pub name: String,
    pub size: u64,
    pub modified_at: u64,
    pub is_dir: bool,
}

/// GET /downloads response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadsListResp {
    pub files: Vec<DownloadFileInfo>,
}

/// Generic simple ok response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OkResp {
    pub ok: bool,
    pub message: Option<String>,
}

/// GET /logs or GET /jobs/{job_id}/logs response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogsResp {
    pub lines: Vec<String>,
}
