use crate::config::cache_dir;
use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_MEM_LOGS: usize = 800;
const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024; // 5 MiB

struct LoggerInner {
    lines: VecDeque<String>,
    file_path: PathBuf,
}

static GLOBAL_LOGGER: OnceLock<Mutex<LoggerInner>> = OnceLock::new();

pub fn log_file_path() -> PathBuf {
    cache_dir().join("logs").join("client.log")
}

pub fn init_logger() {
    static TRACING_INIT: std::sync::Once = std::sync::Once::new();
    TRACING_INIT.call_once(|| {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            tracing_subscriber::EnvFilter::new(
                "pianku_ui=info,pianku_app=info,pianku_core=info,pianku_downloader=info,warn",
            )
        });
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(true)
            .try_init();
    });

    let path = log_file_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Simple size rotation on startup
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() > MAX_LOG_FILE_BYTES
    {
        let rotated = path.with_extension("log.1");
        let _ = std::fs::remove_file(&rotated);
        let _ = std::fs::rename(&path, &rotated);
    }

    // Load last 100 lines from previous session for seamless troubleshooting
    let mut initial = VecDeque::with_capacity(MAX_MEM_LOGS);
    if let Ok(raw) = std::fs::read_to_string(&path) {
        let all: Vec<&str> = raw.lines().collect();
        let skip = all.len().saturating_sub(100);
        for l in &all[skip..] {
            initial.push_back((*l).to_string());
        }
    }

    let _ = GLOBAL_LOGGER.set(Mutex::new(LoggerInner {
        lines: initial,
        file_path: path,
    }));

    log_info("app", "TunnelDL client started");
}

fn format_hms() -> String {
    // Local-ish offset fallback: use UTC+8 if TZ not easily queried, or pure HH:MM:SS UTC
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let local_secs = secs + 8 * 3600;
    let h = (local_secs / 3600) % 24;
    let m = (local_secs / 60) % 60;
    let s = local_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn log_line(level: &str, scope: &str, msg: impl AsRef<str>) {
    let line = format!("[{}][{}][{}] {}", format_hms(), level, scope, msg.as_ref());
    match level {
        "ERROR" => tracing::error!("[{scope}] {}", msg.as_ref()),
        "WARN" => tracing::warn!("[{scope}] {}", msg.as_ref()),
        _ => tracing::info!("[{scope}] {}", msg.as_ref()),
    }

    if let Some(lock) = GLOBAL_LOGGER.get()
        && let Ok(mut inner) = lock.lock()
    {
        if inner.lines.len() >= MAX_MEM_LOGS {
            inner.lines.pop_front();
        }
        inner.lines.push_back(line.clone());
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&inner.file_path)
        {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn log_info(scope: &str, msg: impl AsRef<str>) {
    log_line("INFO", scope, msg);
}

pub fn log_warn(scope: &str, msg: impl AsRef<str>) {
    log_line("WARN", scope, msg);
}

pub fn log_error(scope: &str, msg: impl AsRef<str>) {
    log_line("ERROR", scope, msg);
}

pub fn tail_client_logs(tail: usize) -> Vec<String> {
    let n = tail.clamp(1, MAX_MEM_LOGS);
    if let Some(lock) = GLOBAL_LOGGER.get()
        && let Ok(inner) = lock.lock()
    {
        let skip = inner.lines.len().saturating_sub(n);
        return inner.lines.iter().skip(skip).cloned().collect();
    }
    vec![]
}

pub fn clear_client_logs() {
    if let Some(lock) = GLOBAL_LOGGER.get()
        && let Ok(mut inner) = lock.lock()
    {
        inner.lines.clear();
    }
}
