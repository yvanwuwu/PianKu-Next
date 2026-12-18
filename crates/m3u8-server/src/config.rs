use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Placeholder written into fresh config files; the server refuses to start with it.
pub const PLACEHOLDER_TOKEN: &str = "change-me";

/// Server configuration. Loaded from a JSON file, then overridden by
/// `PIANKU_M3U8_*` environment variables (see [`ServerConfig::load`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Address to listen on. Defaults to 127.0.0.1:18889 so it can run next to
    /// the old tunnel-server (18888) during the switch-over.
    pub listen_addr: String,
    /// Shared secret the client sends in `X-API-Token`.
    pub api_token: String,
    /// Root dir for state file, logs and (by default) bin/ and tmp/.
    pub data_dir: PathBuf,
    /// Where `N_m3u8DL-RE` and `yt-dlp` live. Defaults to `<data_dir>/bin`;
    /// falls back to PATH when the binary is not there.
    pub bin_dir: Option<PathBuf>,
    /// Working dir for job folders and packed .tar files. Defaults to `<data_dir>/tmp`.
    pub tmp_dir: Option<PathBuf>,
    /// Finished/failed leftovers older than this are removed by the GC loop.
    pub gc_ttl_hours: u64,
    /// Base minimum concurrent jobs; the scheduler admits more up to
    /// `max_dynamic_jobs` whenever aggregate bandwidth is below `target_bandwidth_kib`.
    pub max_concurrent_jobs: usize,
    /// Upper bound for concurrent downloading jobs during bandwidth scaling.
    pub max_dynamic_jobs: usize,
    /// Target aggregate download bandwidth in KiB/s (0 = disable dynamic scaling).
    pub target_bandwidth_kib: u64,
    /// Upper bound for the per-job thread count requested by clients.
    pub max_threads: u32,
    /// Per-job download speed limit in KiB/s (0 = unlimited).
    pub rate_limit_kib: u64,
    /// New jobs are rejected (HTTP 507) while free disk space in tmp_dir is below this.
    pub min_free_gb: f64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen_addr: "127.0.0.1:18889".into(),
            api_token: PLACEHOLDER_TOKEN.into(),
            data_dir: default_data_dir(),
            bin_dir: None,
            tmp_dir: None,
            gc_ttl_hours: 24,
            max_concurrent_jobs: 3,
            max_dynamic_jobs: 6,
            target_bandwidth_kib: 12 * 1024,
            max_threads: 32,
            rate_limit_kib: 0,
            min_free_gb: 2.0,
        }
    }
}

fn default_data_dir() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\ProgramData\pianku-m3u8")
    } else {
        PathBuf::from("/var/lib/pianku-m3u8")
    }
}

/// Reads an environment variable, treating empty values as unset.
fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

impl ServerConfig {
    /// Config search order: `$PIANKU_M3U8_CONFIG`, `config.json` next to the
    /// executable, then `<default data dir>/config.json`. The first file that
    /// exists is used; a file that fails to parse is a hard error (better than
    /// silently running with defaults).
    pub fn load() -> anyhow::Result<(Self, Option<PathBuf>)> {
        let candidates: Vec<PathBuf> = [
            env_nonempty("PIANKU_M3U8_CONFIG").map(PathBuf::from),
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("config.json"))),
            Some(default_data_dir().join("config.json")),
        ]
        .into_iter()
        .flatten()
        .collect();

        let mut cfg = Self::default();
        let mut source = None;
        for path in candidates {
            if path.is_file() {
                let raw = std::fs::read_to_string(&path)?;
                cfg = Self::from_json(&raw)
                    .map_err(|e| anyhow::anyhow!("invalid config {}: {e}", path.display()))?;
                source = Some(path);
                break;
            }
        }
        cfg.apply_env(env_nonempty);
        Ok((cfg, source))
    }

    pub fn from_json(raw: &str) -> serde_json::Result<Self> {
        serde_json::from_str(raw.trim_start_matches('\u{feff}'))
    }

    /// Applies `PIANKU_M3U8_*` overrides. `get` is injectable for tests.
    pub fn apply_env(&mut self, get: impl Fn(&str) -> Option<String>) {
        if let Some(v) = get("PIANKU_M3U8_LISTEN_ADDR") {
            self.listen_addr = v;
        }
        if let Some(v) = get("PIANKU_M3U8_API_TOKEN") {
            self.api_token = v;
        }
        if let Some(v) = get("PIANKU_M3U8_DATA_DIR") {
            self.data_dir = PathBuf::from(v);
        }
        if let Some(v) = get("PIANKU_M3U8_BIN_DIR") {
            self.bin_dir = Some(PathBuf::from(v));
        }
        if let Some(v) = get("PIANKU_M3U8_TMP_DIR") {
            self.tmp_dir = Some(PathBuf::from(v));
        }
        if let Some(v) = get("PIANKU_M3U8_MAX_JOBS").and_then(|v| v.parse().ok()) {
            self.max_concurrent_jobs = v;
        }
        if let Some(v) = get("PIANKU_M3U8_MAX_DYNAMIC_JOBS").and_then(|v| v.parse().ok()) {
            self.max_dynamic_jobs = v;
        }
        if let Some(v) = get("PIANKU_M3U8_TARGET_BANDWIDTH_KIB").and_then(|v| v.parse().ok()) {
            self.target_bandwidth_kib = v;
        }
        if let Some(v) = get("PIANKU_M3U8_RATE_LIMIT_KIB").and_then(|v| v.parse().ok()) {
            self.rate_limit_kib = v;
        }
        if let Some(v) = get("PIANKU_M3U8_GC_TTL_HOURS").and_then(|v| v.parse().ok()) {
            self.gc_ttl_hours = v;
        }
    }

    /// Rejects configs that would run insecurely or not at all.
    pub fn validate(&self) -> anyhow::Result<()> {
        let t = self.api_token.trim();
        if t.is_empty() || t == PLACEHOLDER_TOKEN || t == "change-me-in-config" {
            anyhow::bail!(
                "api_token is not set: put a long random string into config.json \
                 or PIANKU_M3U8_API_TOKEN"
            );
        }
        if self.max_concurrent_jobs == 0 {
            anyhow::bail!("max_concurrent_jobs must be at least 1");
        }
        Ok(())
    }

    pub fn bin_dir(&self) -> PathBuf {
        self.bin_dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join("bin"))
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.tmp_dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join("tmp"))
    }

    pub fn state_file(&self) -> PathBuf {
        self.data_dir.join("jobs.json")
    }

    pub fn log_file(&self) -> PathBuf {
        self.data_dir.join("m3u8-server.log")
    }

    fn tool(&self, base: &str) -> PathBuf {
        let name = if cfg!(windows) {
            format!("{base}.exe")
        } else {
            base.to_string()
        };
        let p = self.bin_dir().join(&name);
        if p.is_file() { p } else { PathBuf::from(name) }
    }

    pub fn re_bin(&self) -> PathBuf {
        self.tool("N_m3u8DL-RE")
    }

    pub fn ytdlp_bin(&self) -> PathBuf {
        self.tool("yt-dlp")
    }

    pub fn job_dir(&self, job_id: &str) -> PathBuf {
        self.tmp_dir().join(job_id)
    }

    pub fn job_tar(&self, job_id: &str) -> PathBuf {
        self.tmp_dir().join(format!("{job_id}.tar"))
    }

    pub fn job_tar_tmp(&self, job_id: &str) -> PathBuf {
        self.tmp_dir().join(format!("{job_id}.tar.tmp"))
    }

    pub fn job_done(&self, job_id: &str) -> PathBuf {
        self.tmp_dir().join(format!("{job_id}.done"))
    }
}

pub fn ensure_dir(p: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_partial_and_bom() {
        let cfg = ServerConfig::from_json(
            "\u{feff}{\"api_token\":\"abc123abc123\",\"max_concurrent_jobs\":3}",
        )
        .unwrap();
        assert_eq!(cfg.api_token, "abc123abc123");
        assert_eq!(cfg.max_concurrent_jobs, 3);
        assert_eq!(cfg.listen_addr, "127.0.0.1:18889");
        assert_eq!(cfg.tmp_dir(), cfg.data_dir.join("tmp"));
    }

    #[test]
    fn env_overrides() {
        let mut cfg = ServerConfig::default();
        cfg.apply_env(|k| match k {
            "PIANKU_M3U8_API_TOKEN" => Some("tok-from-env".into()),
            "PIANKU_M3U8_MAX_JOBS" => Some("5".into()),
            "PIANKU_M3U8_RATE_LIMIT_KIB" => Some("not-a-number".into()),
            "PIANKU_M3U8_TMP_DIR" => Some("/x/tmp".into()),
            _ => None,
        });
        assert_eq!(cfg.api_token, "tok-from-env");
        assert_eq!(cfg.max_concurrent_jobs, 5);
        assert_eq!(cfg.rate_limit_kib, 0);
        assert_eq!(cfg.tmp_dir(), PathBuf::from("/x/tmp"));
    }

    #[test]
    fn validate_rejects_placeholder() {
        let mut cfg = ServerConfig::default();
        assert!(cfg.validate().is_err());
        cfg.api_token = "a-real-secret".into();
        assert!(cfg.validate().is_ok());
        cfg.max_concurrent_jobs = 0;
        assert!(cfg.validate().is_err());
    }
}
