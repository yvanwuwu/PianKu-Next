use crate::state::{
    AppState, JobEntry, cached_done_status, empty_status, format_utc_hms, is_active, now_unix,
};
use m3u8_protocol::{CreateM3u8JobReq, JobStage, M3u8JobStatus};
use regex::Regex;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

const YTDLP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub fn validate_job_id(job_id: &str) -> bool {
    (4..=64).contains(&job_id.len())
        && job_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_cf_hls(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.contains("surrit.com") || u.contains("missav")
}

/// Engine order for a request: an explicit engine is used alone; "auto" tries
/// N_m3u8DL-RE first and falls back to yt-dlp (yt-dlp only for CF hosts).
pub fn engine_plan(engine: &str, url: &str) -> Vec<&'static str> {
    match engine {
        "yt-dlp" => vec!["yt-dlp"],
        "re" => vec!["re"],
        _ if is_cf_hls(url) => vec!["yt-dlp"],
        _ => vec!["re", "yt-dlp"],
    }
}

/// Extracts `(done, total)` from engine output:
/// yt-dlp prints `(frag 12/450)`, N_m3u8DL-RE prints `12/450 2.67%`.
pub fn parse_frag_progress(line: &str) -> Option<(u64, u64)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)(?:frag\s+(\d+)\s*/\s*(\d+))|(?:(?:\s|^)(\d+)/(\d+)\s+\d+(?:\.\d+)?%)")
            .expect("valid regex")
    });
    let caps = re.captures(line)?;
    let (c, t) = caps
        .get(1)
        .zip(caps.get(2))
        .or_else(|| caps.get(3).zip(caps.get(4)))?;
    let (c, t) = (
        c.as_str().parse::<u64>().ok()?,
        t.as_str().parse::<u64>().ok()?,
    );
    (t > 0 && c <= t).then_some((c, t))
}

/// Read the live file size on disk. On Windows NTFS, `fs::metadata` returns a
/// stale cached size (`0`) while another process (`yt-dlp`) holds `out.ts` open
/// in append mode; opening a shared read handle queries `GetFileInformationByHandle`
/// so live bytes update continuously.
fn live_file_len(path: &Path, meta: &std::fs::Metadata) -> u64 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
        if let Ok(f) = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_ALL)
            .open(path)
            && let Ok(m) = f.metadata()
        {
            return m.len();
        }
    }
    let _ = path;
    meta.len()
}

/// Recursively scans a job dir: (total bytes, media file count, segment count
/// from the largest .m3u8 playlist found).
pub fn scan_dir_stats(dir: &Path) -> (u64, u64, u64) {
    let (mut bytes, mut media, mut segs) = (0u64, 0u64, 0u64);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let p = entry.path();
            if meta.is_dir() {
                stack.push(p);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let file_len = live_file_len(&p, &meta);
            bytes = bytes.saturating_add(file_len);
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "ts" | "m4s" | "mp4" | "aac" | "m4a") {
                media += 1;
            } else if ext == "m3u8"
                && file_len < 4 * 1024 * 1024
                && let Ok(text) = std::fs::read_to_string(&p)
            {
                let n = text
                    .lines()
                    .filter(|l| l.trim_start().starts_with("#EXTINF:"))
                    .count() as u64;
                segs = segs.max(n);
            }
        }
    }
    (bytes, media, segs)
}

/// Packs every file under `job_dir` into a store-only tar (`tar_tmp`, then
/// renamed to `tar_final`). Returns the tar size.
pub fn pack_job_dir_to_tar(
    job_dir: &Path,
    tar_tmp: &Path,
    tar_final: &Path,
) -> anyhow::Result<u64> {
    let _ = std::fs::remove_file(tar_tmp);
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack = vec![job_dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        for entry in std::fs::read_dir(&cur)?.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                files.push(p);
            }
        }
    }
    files.sort();
    if files.is_empty() {
        anyhow::bail!("No downloaded media files found to pack");
    }

    let mut builder = tar::Builder::new(std::fs::File::create(tar_tmp)?);
    for abs in &files {
        let rel = abs.strip_prefix(job_dir).unwrap_or(abs);
        builder.append_path_with_name(abs, rel)?;
    }
    let file = builder.into_inner()?;
    file.sync_all()?;
    drop(file);

    let _ = std::fs::remove_file(tar_final);
    std::fs::rename(tar_tmp, tar_final)?;
    Ok(std::fs::metadata(tar_final)?.len())
}

/// POST /jobs. Returns the cached result, the already-running job, or a new
/// queued job.
pub async fn start_job(state: Arc<AppState>, req: CreateM3u8JobReq) -> M3u8JobStatus {
    let job_id = req.job_id.clone();
    let _ = std::fs::create_dir_all(state.config.tmp_dir());

    // 1. Finished .tar on disk -> reuse.
    if let Some(st) = disk_done_status(&state, &job_id) {
        let mut jobs = state.jobs.write().await;
        let run_id = state.new_run_id();
        let mb = st.tar_bytes as f64 / (1024.0 * 1024.0);
        jobs.insert(
            job_id.clone(),
            JobEntry {
                status: st.clone(),
                run_id,
                cancel: CancellationToken::new(),
                logs: vec![format!(
                    "[{}][INFO] Reused cached .tar ({mb:.1} MB)",
                    format_utc_hms()
                )],
                req: None,
            },
        );
        drop(jobs);
        state.push_log(
            "INFO",
            format!("Job {job_id} reused cached .tar ({mb:.1} MB)"),
        );
        return st;
    }

    // 2. Already queued/running -> return as-is (idempotent submit).
    if let Some(st) = state.status_of(&job_id).await
        && is_active(&st.stage)
    {
        return st;
    }

    // 3. New job.
    let threads = req.threads.clamp(1, state.config.max_threads.max(1));
    let status = enqueue(&state, req, Vec::new()).await;
    state.push_log(
        "INFO",
        format!(
            "Job {job_id} queued (engine={}, threads={threads})",
            status.engine
        ),
    );
    status
}

/// Returns a Done status when `<id>.done` and a non-empty `<id>.tar` exist.
pub fn disk_done_status(state: &AppState, job_id: &str) -> Option<M3u8JobStatus> {
    if !state.config.job_done(job_id).is_file() {
        return None;
    }
    let len = std::fs::metadata(state.config.job_tar(job_id)).ok()?.len();
    (len > 0).then(|| cached_done_status(job_id, len))
}

/// Inserts a queued entry and spawns its worker.
async fn enqueue(state: &Arc<AppState>, req: CreateM3u8JobReq, logs: Vec<String>) -> M3u8JobStatus {
    let job_id = req.job_id.clone();
    let run_id = state.new_run_id();
    let cancel = CancellationToken::new();
    let status = empty_status(&job_id, JobStage::Queued, &req.engine);
    let mut logs = logs;
    logs.push(format!(
        "[{}][INFO] Job queued (engine={}, threads={})",
        format_utc_hms(),
        req.engine,
        req.threads
    ));
    {
        let mut jobs = state.jobs.write().await;
        jobs.insert(
            job_id.clone(),
            JobEntry {
                status: status.clone(),
                run_id,
                cancel: cancel.clone(),
                logs,
                req: Some(req.clone()),
            },
        );
    }
    let _ = state.events.send(status.clone());
    state.persist().await;

    let st = Arc::clone(state);
    tokio::spawn(async move { run_job(st, req, run_id, cancel).await });
    status
}

/// Re-creates jobs from `jobs.json` after a restart. Active jobs are queued
/// again from scratch (their partial downloads are discarded); finished ones
/// are kept only if their files still exist.
pub async fn restore_jobs(state: &Arc<AppState>) {
    let persisted = state.load_persisted();
    let mut resumed = 0usize;
    for pj in persisted {
        let id = pj.status.job_id.clone();
        if !validate_job_id(&id) {
            continue;
        }
        match (&pj.status.stage, pj.req) {
            (stage, Some(req)) if is_active(stage) => {
                let note = format!(
                    "[{}][INFO] Server restarted during '{:?}', job re-queued",
                    format_utc_hms(),
                    stage
                );
                enqueue(state, req, vec![note]).await;
                resumed += 1;
            }
            (stage, None) if is_active(stage) => {
                let mut st = pj.status;
                st.stage = JobStage::Failed;
                st.error = Some("Server restarted and the job could not be resumed".into());
                st.updated_at = now_unix();
                insert_static(state, st).await;
            }
            (JobStage::Done, _) => {
                if disk_done_status(state, &id).is_some() {
                    insert_static(state, pj.status).await;
                }
            }
            _ => insert_static(state, pj.status).await,
        }
    }
    if resumed > 0 {
        state.push_log(
            "INFO",
            format!("Resumed {resumed} unfinished job(s) from jobs.json"),
        );
    }
    state.persist().await;
}

async fn insert_static(state: &AppState, status: M3u8JobStatus) {
    let run_id = state.new_run_id();
    state.jobs.write().await.insert(
        status.job_id.clone(),
        JobEntry {
            status,
            run_id,
            cancel: CancellationToken::new(),
            logs: vec![],
            req: None,
        },
    );
}

/// Extracts the fragment number when yt-dlp crashes with
/// `[Errno 2] No such file or directory: '...out.ts-Frag736'` after skipping
/// an unavailable (403/404) fragment under concurrent `-N` downloads.
pub fn parse_missing_frag(err: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE
        .get_or_init(|| Regex::new(r"No such file or directory.*-Frag(\d+)").expect("valid regex"));
    re.captures(err)?
        .get(1)?
        .as_str()
        .parse::<u64>()
        .ok()
        .filter(|&n| n > 0)
}

/// Advances `out.ts.ytdl`'s `current_fragment.index` to at least `frag_idx`
/// so yt-dlp resumes from `frag_idx + 1` without discarding `out.ts`.
pub fn advance_ytdlp_resume_index(job_dir: &Path, frag_idx: u64) -> anyhow::Result<u64> {
    let ytdl_path = job_dir.join("out.ts.ytdl");
    let mut doc: serde_json::Value = if let Ok(raw) = std::fs::read_to_string(&ytdl_path) {
        serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };
    let cur = doc
        .pointer("/downloader/current_fragment/index")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let next = cur.max(frag_idx);
    if !doc.is_object() {
        doc = serde_json::json!({});
    }
    let dl = doc
        .as_object_mut()
        .unwrap()
        .entry("downloader")
        .or_insert_with(|| serde_json::json!({}));
    if !dl.is_object() {
        *dl = serde_json::json!({});
    }
    let dl_obj = dl.as_object_mut().unwrap();
    dl_obj.insert(
        "current_fragment".to_string(),
        serde_json::json!({ "index": next }),
    );
    dl_obj
        .entry("extra_state")
        .or_insert_with(|| serde_json::json!({}));
    std::fs::write(&ytdl_path, serde_json::to_string(&doc)?)?;
    Ok(next)
}

/// Remove leftover `*-Frag*` temp files before (re)starting yt-dlp so it
/// resumes cleanly from `out.ts` + `out.ts.ytdl` without hitting HTTP 416 on
/// already-completed fragment files.
async fn cleanup_ytdlp_frags(job_dir: &Path) {
    let dir = job_dir.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.contains("-Frag") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    })
    .await;
}

struct SlotGuard {
    state: Arc<AppState>,
    job_id: String,
    released: bool,
}

impl SlotGuard {
    fn new(state: Arc<AppState>, job_id: String) -> Self {
        Self {
            state,
            job_id,
            released: false,
        }
    }

    async fn release(mut self) {
        self.released = true;
        self.state.release_job_slot(&self.job_id).await;
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        if !self.released {
            let st = Arc::clone(&self.state);
            let id = self.job_id.clone();
            tokio::spawn(async move {
                st.release_job_slot(&id).await;
            });
        }
    }
}

async fn acquire_download_slot(
    state: &Arc<AppState>,
    job_id: &str,
    cancel: &CancellationToken,
) -> Option<SlotGuard> {
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        if state.try_admit_job(job_id).await {
            return Some(SlotGuard::new(Arc::clone(state), job_id.to_string()));
        }
        tokio::select! {
            _ = cancel.cancelled() => return None,
            _ = state.slot_notify.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
    }
}

async fn run_job(
    state: Arc<AppState>,
    req: CreateM3u8JobReq,
    run_id: u64,
    cancel: CancellationToken,
) {
    let job_id = req.job_id.clone();

    // Wait for a bandwidth-aware download slot (or cancellation while queued).
    let Some(slot_guard) = acquire_download_slot(&state, &job_id, &cancel).await else {
        mark_cancelled(&state, &job_id, run_id).await;
        return;
    };

    let job_dir = state.config.job_dir(&job_id);
    let tar_tmp = state.config.job_tar_tmp(&job_id);
    let tar_final = state.config.job_tar(&job_id);
    let done_path = state.config.job_done(&job_id);

    state
        .update_status(&job_id, run_id, |s| s.stage = JobStage::Starting)
        .await;

    let _ = tokio::fs::remove_dir_all(&job_dir).await;
    let _ = tokio::fs::remove_file(&tar_tmp).await;
    if let Err(e) = tokio::fs::create_dir_all(&job_dir).await {
        slot_guard.release().await;
        fail(
            &state,
            &job_id,
            run_id,
            format!("Failed to create job dir: {e}"),
        )
        .await;
        return;
    }

    let max_threads = state.config.max_threads.max(1);
    let mut threads = req.threads.clamp(1, max_threads);
    let dl_start = Instant::now();
    let mut last_err = String::new();
    let mut ok = false;

    for (idx, engine) in engine_plan(&req.engine, &req.url).into_iter().enumerate() {
        if idx > 0 {
            let _ = tokio::fs::remove_dir_all(&job_dir).await;
            let _ = tokio::fs::create_dir_all(&job_dir).await;
        }
        let mut stalls = 0u8;
        let mut frag_skips = 0u32;
        const MAX_FRAG_SKIPS: u32 = 30;
        loop {
            state
                .update_status(&job_id, run_id, |s| {
                    s.stage = JobStage::Downloading;
                    s.engine = engine.to_string();
                    s.error = None;
                })
                .await;
            state
                .append_job_log(
                    &job_id,
                    "INFO",
                    format!("Starting engine={engine}, threads={threads}"),
                )
                .await;

            let ctx = EngineCtx {
                state: &state,
                job_id: &job_id,
                run_id,
                url: &req.url,
                headers: &req.headers,
                threads,
                job_dir: &job_dir,
                dl_start,
                cancel: &cancel,
            };
            match run_single_engine(ctx, engine).await {
                EngineOutcome::Success => {
                    ok = true;
                    break;
                }
                EngineOutcome::BoostThreads(next_threads) => {
                    state.push_log(
                        "INFO",
                        format!(
                            "Job {job_id} scaling threads {threads} -> {next_threads} to saturate bandwidth"
                        ),
                    );
                    state
                        .append_job_log(
                            &job_id,
                            "INFO",
                            format!("Bandwidth not saturated, scaling threads {threads} -> {next_threads}"),
                        )
                        .await;
                    threads = next_threads.clamp(1, max_threads);
                    continue;
                }
                EngineOutcome::Stalled => {
                    stalls += 1;
                    if stalls <= 2 {
                        let cap = if is_cf_hls(&req.url) {
                            max_threads.min(16)
                        } else {
                            max_threads
                        };
                        threads = (threads.saturating_add(4)).min(cap);
                        state.push_log(
                            "WARN",
                            format!("Job {job_id} stalled (0 bytes for 90s), restarting with threads={threads}"),
                        );
                        state
                            .append_job_log(
                                &job_id,
                                "WARN",
                                format!("Download stalled, restarting (attempt {stalls}/2, threads={threads})"),
                            )
                            .await;
                        continue;
                    }
                    last_err = format!("{engine} stalled repeatedly");
                    break;
                }
                EngineOutcome::Cancelled => {
                    slot_guard.release().await;
                    let _ = tokio::fs::remove_dir_all(&job_dir).await;
                    mark_cancelled(&state, &job_id, run_id).await;
                    return;
                }
                EngineOutcome::Failed(err) => {
                    if engine == "yt-dlp"
                        && let Some(missing_frag) = parse_missing_frag(&err)
                        && frag_skips < MAX_FRAG_SKIPS
                    {
                        frag_skips += 1;
                        let jd = job_dir.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            advance_ytdlp_resume_index(&jd, missing_frag)
                        })
                        .await;
                        cleanup_ytdlp_frags(&job_dir).await;
                        if let Ok(Ok(new_idx)) = res {
                            state.push_log(
                                "WARN",
                                format!(
                                    "Job {job_id} skipped missing fragment {missing_frag} ({frag_skips}/{MAX_FRAG_SKIPS}), resuming from index {new_idx}"
                                ),
                            );
                            state
                                .append_job_log(
                                    &job_id,
                                    "WARN",
                                    format!(
                                        "Skipped unavailable fragment {missing_frag} ({frag_skips}/{MAX_FRAG_SKIPS}), resuming from {new_idx}"
                                    ),
                                )
                                .await;
                            continue;
                        }
                    }
                    state.push_log(
                        "WARN",
                        format!("Job {job_id} engine {engine} failed: {err}"),
                    );
                    state
                        .append_job_log(&job_id, "WARN", format!("Engine {engine} failed: {err}"))
                        .await;
                    last_err = err;
                    break;
                }
            }
        }
        if ok {
            break;
        }
    }

    // The download slot is released before packing (or on failure) so queued jobs start immediately.
    slot_guard.release().await;

    if !ok {
        let _ = tokio::fs::remove_dir_all(&job_dir).await;
        fail(&state, &job_id, run_id, last_err).await;
        return;
    }

    let dl_dur = dl_start.elapsed().as_secs_f64();
    state
        .update_status(&job_id, run_id, |s| {
            s.stage = JobStage::Packing;
            s.dl_dur = dl_dur;
            s.inst_spd = 0.0;
        })
        .await;

    let pack_start = Instant::now();
    let (jd, tt, tf) = (job_dir.clone(), tar_tmp.clone(), tar_final.clone());
    let pack_res = tokio::task::spawn_blocking(move || pack_job_dir_to_tar(&jd, &tt, &tf)).await;

    // Privacy + disk: raw segments are deleted right after packing.
    let _ = tokio::fs::remove_dir_all(&job_dir).await;

    let tar_bytes = match pack_res {
        Ok(Ok(n)) => n,
        Ok(Err(e)) => {
            let _ = tokio::fs::remove_file(&tar_tmp).await;
            fail(&state, &job_id, run_id, format!("Tar pack failed: {e}")).await;
            return;
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&tar_tmp).await;
            fail(&state, &job_id, run_id, format!("Tar task join error: {e}")).await;
            return;
        }
    };

    if cancel.is_cancelled() {
        // Deleted while packing: the DELETE handler already removed files, but
        // the tar may have been renamed afterwards.
        let _ = tokio::fs::remove_file(&tar_final).await;
        mark_cancelled(&state, &job_id, run_id).await;
        return;
    }

    let pack_dur = pack_start.elapsed().as_secs_f64();
    let _ = tokio::fs::write(&done_path, b"ok").await;
    state
        .update_status(&job_id, run_id, |s| {
            s.stage = JobStage::Done;
            s.pack_dur = pack_dur;
            s.tar_bytes = tar_bytes;
            s.bytes = tar_bytes;
            s.inst_spd = 0.0;
            if dl_dur > 0.0 {
                s.avg_spd = tar_bytes as f64 / dl_dur;
            }
        })
        .await;
    let mb = tar_bytes as f64 / (1024.0 * 1024.0);
    state.push_log(
        "INFO",
        format!("Job {job_id} done: tar={mb:.1} MB, dl={dl_dur:.1}s, pack={pack_dur:.1}s"),
    );
    state
        .append_job_log(
            &job_id,
            "INFO",
            format!("Packed .tar={mb:.1} MB (dl={dl_dur:.1}s, pack={pack_dur:.1}s), raw segments deleted"),
        )
        .await;
}

async fn fail(state: &AppState, job_id: &str, run_id: u64, err: String) {
    state.push_log("WARN", format!("Job {job_id} failed: {err}"));
    state
        .update_status(job_id, run_id, |s| {
            s.stage = JobStage::Failed;
            s.inst_spd = 0.0;
            s.error = Some(err);
        })
        .await;
}

async fn mark_cancelled(state: &AppState, job_id: &str, run_id: u64) {
    state
        .update_status(job_id, run_id, |s| {
            s.stage = JobStage::Cancelled;
            s.inst_spd = 0.0;
            s.error = Some("Cancelled by client".into());
        })
        .await;
}

enum EngineOutcome {
    Success,
    BoostThreads(u32),
    Stalled,
    Cancelled,
    Failed(String),
}

struct EngineCtx<'a> {
    state: &'a Arc<AppState>,
    job_id: &'a str,
    run_id: u64,
    url: &'a str,
    headers: &'a HashMap<String, String>,
    threads: u32,
    job_dir: &'a Path,
    dl_start: Instant,
    cancel: &'a CancellationToken,
}

/// Effective per-job rate limit in KiB/s (0 = unlimited).
pub fn effective_rate_limit(configured_kib: u64, _url: &str) -> u64 {
    configured_kib
}

fn build_command(ctx: &EngineCtx<'_>, engine: &str) -> Command {
    let cfg = &ctx.state.config;
    let rate = effective_rate_limit(cfg.rate_limit_kib, ctx.url);
    if engine == "re" {
        let mut c = Command::new(cfg.re_bin());
        c.arg(ctx.url)
            .arg("--save-dir")
            .arg(ctx.job_dir)
            .arg("--save-name")
            .arg("out")
            .arg("--tmp-dir")
            .arg(ctx.job_dir)
            .arg("--thread-count")
            .arg(ctx.threads.to_string())
            .args(["--download-retry-count", "5"])
            .args(["--skip-merge", "true"])
            .args(["--del-after-done", "false"])
            .args(["--no-log", "true"])
            .args(["--auto-select", "true"]);
        if rate > 0 {
            c.arg("--max-speed").arg(format!("{rate}K"));
        }
        for (k, v) in ctx.headers {
            c.arg("-H").arg(format!("{k}: {v}"));
        }
        c
    } else {
        let cf = is_cf_hls(ctx.url);
        let n = ctx.threads;
        let mut c = Command::new(cfg.ytdlp_bin());
        c.env("PYTHONUNBUFFERED", "1")
            .arg("-N")
            .arg(n.to_string())
            .arg("--no-part")
            .arg("--hls-use-mpegts")
            .args(["--retries", "10"])
            .args(["--fragment-retries", if cf { "5" } else { "12" }])
            .args([
                "--retry-sleep",
                if cf {
                    "fragment:exp=1:8"
                } else {
                    "fragment:exp=1:10"
                },
            ])
            .arg("--skip-unavailable-fragments")
            .args(["--progress-delta", "0.5"])
            .arg("--newline");
        if cf {
            c.args(["--impersonate", "chrome"]);
        } else {
            c.args(["--user-agent", YTDLP_UA]);
        }
        if rate > 0 {
            c.arg("--limit-rate").arg(format!("{rate}K"));
        }
        c.arg("-o").arg(ctx.job_dir.join("out.ts"));
        for (k, v) in ctx.headers {
            c.arg("--add-header").arg(format!("{k}: {v}"));
        }
        c.arg(ctx.url);
        c
    }
}

async fn kill_process_tree(pid: Option<u32>) {
    let Some(pid) = pid else { return };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("taskkill");
        c.args(["/F", "/T", "/PID", &pid.to_string()]);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("kill");
        c.args(["-9", &pid.to_string()]);
        c
    };
    let _ = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

fn push_tail(buf: &mut Vec<String>, line: String) {
    if buf.len() >= 10 {
        buf.remove(0);
    }
    buf.push(line);
}

fn interesting_stdout(lower: &str) -> bool {
    [
        "warn", "error", "429", "403", "retry", "fail", "vid ", "aud ", "done",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

async fn run_single_engine(ctx: EngineCtx<'_>, engine: &str) -> EngineOutcome {
    if engine == "yt-dlp" {
        cleanup_ytdlp_frags(ctx.job_dir).await;
    }
    let jd_init = ctx.job_dir.to_path_buf();
    let (init_bytes, _, _) = tokio::task::spawn_blocking(move || scan_dir_stats(&jd_init))
        .await
        .unwrap_or((0, 0, 0));

    let mut cmd = build_command(&ctx, engine);
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return EngineOutcome::Failed(format!("Failed to spawn {engine}: {e}")),
    };
    let pid = child.id();

    let parsed = Arc::new(RwLock::new((0u64, 0u64)));
    let tail = Arc::new(RwLock::new(Vec::<String>::new()));
    let saw_throttle = Arc::new(AtomicBool::new(false));

    if let Some(out) = child.stdout.take() {
        let (parsed, tail, st, jid, throttle) = (
            Arc::clone(&parsed),
            Arc::clone(&tail),
            Arc::clone(ctx.state),
            ctx.job_id.to_string(),
            Arc::clone(&saw_throttle),
        );
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(p) = parse_frag_progress(&line) {
                    *parsed.write().await = p;
                }
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let short: String = t.chars().take(200).collect();
                let lower = short.to_ascii_lowercase();
                if lower.contains("403") || lower.contains("429") {
                    throttle.store(true, Ordering::Relaxed);
                }
                if interesting_stdout(&lower) {
                    st.append_job_log(&jid, "OUT", &short).await;
                }
                push_tail(&mut *tail.write().await, short);
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        let (tail, st, jid, throttle) = (
            Arc::clone(&tail),
            Arc::clone(ctx.state),
            ctx.job_id.to_string(),
            Arc::clone(&saw_throttle),
        );
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let short: String = t.chars().take(200).collect();
                let lower = short.to_ascii_lowercase();
                if lower.contains("403") || lower.contains("429") {
                    throttle.store(true, Ordering::Relaxed);
                }
                st.append_job_log(&jid, "STDERR", &short).await;
                push_tail(&mut *tail.write().await, short);
            }
        });
    }

    // Every 500ms: disk bytes, speed over a 3.5s window, segment counts,
    // plus bandwidth-saturation thread boost and stall watchdog.
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    let mut samples: VecDeque<(Instant, u64)> = VecDeque::from([(Instant::now(), init_bytes)]);
    let mut peak = init_bytes;
    let engine_started = Instant::now();
    let mut last_advance = Instant::now();
    let cf = is_cf_hls(ctx.url);
    let max_threads = if cf {
        ctx.state.config.max_threads.clamp(1, 16)
    } else {
        ctx.state.config.max_threads.max(1)
    };

    loop {
        tokio::select! {
            _ = ctx.cancel.cancelled() => {
                // Kill process tree BEFORE killing the direct child so PyInstaller
                // child processes (yt-dlp) are terminated cleanly on Windows.
                kill_process_tree(pid).await;
                let _ = child.kill().await;
                return EngineOutcome::Cancelled;
            }
            res = child.wait() => {
                return match res {
                    Ok(exit) if exit.success() => {
                        let jd = ctx.job_dir.to_path_buf();
                        let (bytes, files, _) = tokio::task::spawn_blocking(move || scan_dir_stats(&jd))
                            .await
                            .unwrap_or((0, 0, 0));
                        if bytes == 0 || files == 0 {
                            EngineOutcome::Failed(format!("{engine} exited 0 but produced no files"))
                        } else {
                            EngineOutcome::Success
                        }
                    }
                    Ok(exit) => {
                        // Give the reader tasks a moment to flush the last lines.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let t = tail.read().await.join(" | ");
                        EngineOutcome::Failed(format!("{engine} exited with {:?}: {t}", exit.code()))
                    }
                    Err(e) => EngineOutcome::Failed(format!("wait error on {engine}: {e}")),
                };
            }
            _ = tick.tick() => {
                let jd = ctx.job_dir.to_path_buf();
                let (bytes, media, m3u8_tot) = tokio::task::spawn_blocking(move || scan_dir_stats(&jd))
                    .await
                    .unwrap_or((0, 0, 0));
                let now = Instant::now();
                if bytes > peak {
                    peak = bytes;
                    last_advance = now;
                }
                samples.push_back((now, peak));
                while samples.len() > 2
                    && samples.front().is_some_and(|&(t, _)| now.duration_since(t) > Duration::from_millis(5000))
                {
                    samples.pop_front();
                }
                let inst = match (samples.front(), samples.back()) {
                    (Some(&(ft, fb)), Some(&(lt, lb))) => {
                        let dt = lt.duration_since(ft).as_secs_f64();
                        if dt >= 0.4 { lb.saturating_sub(fb) as f64 / dt } else { 0.0 }
                    }
                    _ => 0.0,
                };
                let elapsed = ctx.dl_start.elapsed().as_secs_f64().max(0.1);
                let (pc, pt) = *parsed.read().await;
                let (cnt, tot) = if pt > 0 {
                    (pc, pt)
                } else if m3u8_tot > 0 {
                    (media.min(m3u8_tot), m3u8_tot)
                } else {
                    (media, 0)
                };
                ctx.state.update_status(ctx.job_id, ctx.run_id, |s| {
                    s.bytes = peak;
                    s.cnt = cnt;
                    s.tot = tot;
                    s.inst_spd = inst;
                    s.avg_spd = peak as f64 / elapsed;
                    s.dl_dur = elapsed;
                }).await;

                let run_secs = engine_started.elapsed().as_secs();
                if run_secs >= 8 {
                    ctx.state.slot_notify.notify_waiters();
                }

                // Stall watchdog: 90s with zero byte growth -> kill & restart.
                if run_secs >= 90 && now.duration_since(last_advance) >= Duration::from_secs(90) {
                    kill_process_tree(pid).await;
                    let _ = child.kill().await;
                    return EngineOutcome::Stalled;
                }

                // Bandwidth-saturation thread escalation: after 25s warmup, if
                // total bandwidth is still below 80% of target and queued jobs
                // aren't waiting to take the slack (or dynamic cap reached),
                // step up threads up to max_threads (unless upstream 403/429
                // throttling was observed).
                let target_kib = ctx.state.config.target_bandwidth_kib;
                if run_secs >= 25
                    && target_kib > 0
                    && ctx.threads < max_threads
                    && !saw_throttle.load(Ordering::Relaxed)
                {
                    let (total_bps, active_cnt, queued_cnt) =
                        ctx.state.aggregate_download_speed().await;
                    let target_bps = target_kib as f64 * 1024.0;
                    let fair_share = target_bps / (active_cnt.max(1) as f64);
                    let max_dyn = ctx
                        .state
                        .config
                        .max_dynamic_jobs
                        .max(ctx.state.config.max_concurrent_jobs.max(1));
                    if total_bps < target_bps * 0.80
                        && inst < fair_share * 0.70
                        && (queued_cnt == 0 || active_cnt >= max_dyn)
                    {
                        let next_threads = if cf {
                            ctx.threads.saturating_add(4).min(max_threads)
                        } else {
                            ctx.threads.saturating_mul(2).min(max_threads)
                        };
                        if next_threads > ctx.threads {
                            kill_process_tree(pid).await;
                            let _ = child.kill().await;
                            return EngineOutcome::BoostThreads(next_threads);
                        }
                    }
                }
            }
        }
    }
}

/// DELETE /jobs/{id}: cancels a running job and removes every file for it.
/// The client only calls this after it has verified its local copy.
pub async fn cancel_and_delete_job(state: &AppState, job_id: &str) {
    let removed = state.jobs.write().await.remove(job_id);
    if let Some(entry) = removed {
        let was_active = is_active(&entry.status.stage);
        entry.cancel.cancel();
        state.release_job_slot(job_id).await;
        if was_active {
            // Let taskkill /T terminate yt-dlp and release file handles (Windows).
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
    }
    let cfg = &state.config;
    if tokio::fs::remove_dir_all(cfg.job_dir(job_id))
        .await
        .is_err()
    {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let _ = tokio::fs::remove_dir_all(cfg.job_dir(job_id)).await;
    }
    let _ = tokio::fs::remove_file(cfg.job_tar(job_id)).await;
    let _ = tokio::fs::remove_file(cfg.job_tar_tmp(job_id)).await;
    let _ = tokio::fs::remove_file(cfg.job_done(job_id)).await;
    state.persist().await;
    state.push_log("INFO", format!("Cleaned job {job_id} from memory and disk"));
}

/// Hourly GC: forgets terminal jobs older than the TTL and deletes leftovers in
/// tmp_dir that are older than the TTL and not owned by an active job.
pub async fn run_gc_loop(state: Arc<AppState>) {
    let mut interval = tokio::time::interval(Duration::from_secs(3600));
    loop {
        interval.tick().await;
        gc_once(&state).await;
    }
}

pub async fn gc_once(state: &AppState) {
    let ttl_secs = state.config.gc_ttl_hours * 3600;
    let now = now_unix();
    let active: Vec<String> = {
        let mut jobs = state.jobs.write().await;
        let before = jobs.len();
        jobs.retain(|_, e| {
            is_active(&e.status.stage) || now.saturating_sub(e.status.updated_at) <= ttl_secs
        });
        let removed = before - jobs.len();
        if removed > 0 {
            state.push_log("INFO", format!("GC pruned {removed} stale job entries"));
        }
        jobs.iter()
            .filter(|(_, e)| is_active(&e.status.stage))
            .map(|(k, _)| k.clone())
            .collect()
    };
    state.persist().await;

    let tmp_dir = state.config.tmp_dir();
    let Ok(mut rd) = tokio::fs::read_dir(&tmp_dir).await else {
        return;
    };
    let ttl = Duration::from_secs(ttl_secs);
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        let base = name
            .trim_end_matches(".tar.tmp")
            .trim_end_matches(".tar")
            .trim_end_matches(".done");
        if active.iter().any(|id| id == base) {
            continue;
        }
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|m| SystemTime::now().duration_since(m).ok())
            .is_some_and(|age| age > ttl);
        if old {
            let path = entry.path();
            state.push_log("INFO", format!("GC removing stale temp item {name}"));
            if meta.is_dir() {
                let _ = tokio::fs::remove_dir_all(&path).await;
            } else {
                let _ = tokio::fs::remove_file(&path).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_id_rules() {
        assert!(validate_job_id("abcd"));
        assert!(validate_job_id("job_01-XYZ"));
        assert!(!validate_job_id("abc"));
        assert!(!validate_job_id(&"a".repeat(65)));
        assert!(!validate_job_id("../etc"));
        assert!(!validate_job_id("ab cd"));
        assert!(!validate_job_id("ab.cd"));
    }

    #[test]
    fn frag_progress() {
        assert_eq!(
            parse_frag_progress("[download]  12.3% of ~1.2GiB at 3MiB/s ETA 01:00 (frag 12/450)"),
            Some((12, 450))
        );
        assert_eq!(
            parse_frag_progress(
                "Vid 1920x1080 | 2 Mbps ━━━━━ 120/840 14.29% 80MB/560MB 5MBps 00:01:30"
            ),
            Some((120, 840))
        );
        assert_eq!(parse_frag_progress("frag 5/0"), None);
        assert_eq!(parse_frag_progress("frag 9/5"), None);
        assert_eq!(parse_frag_progress("version 1/2 nothing"), None);
    }

    #[test]
    fn engines() {
        assert_eq!(
            engine_plan("auto", "https://a.com/x.m3u8"),
            vec!["re", "yt-dlp"]
        );
        assert_eq!(
            engine_plan("auto", "https://surrit.com/x.m3u8"),
            vec!["yt-dlp"]
        );
        assert_eq!(engine_plan("re", "https://surrit.com/x.m3u8"), vec!["re"]);
        assert_eq!(engine_plan("yt-dlp", "https://a.com"), vec!["yt-dlp"]);
    }

    #[test]
    fn missing_frag_recovery() {
        let err = "ERROR: Unable to download video: [Errno 2] No such file or directory: 'C:\\\\ProgramData\\\\pianku-m3u8\\\\tmp\\\\j86e\\\\out.ts-Frag736'";
        assert_eq!(parse_missing_frag(err), Some(736));
        assert_eq!(parse_missing_frag("HTTP Error 403"), None);

        let dir = std::env::temp_dir().join(format!("m3u8srv-ytdl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("out.ts.ytdl"),
            r#"{"downloader": {"current_fragment": {"index": 735}, "extra_state": {}}}"#,
        )
        .unwrap();
        assert_eq!(advance_ytdlp_resume_index(&dir, 736).unwrap(), 736);
        assert_eq!(advance_ytdlp_resume_index(&dir, 700).unwrap(), 736);
        let raw = std::fs::read_to_string(dir.join("out.ts.ytdl")).unwrap();
        assert!(raw.contains("\"index\":736"), "{raw}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rate_limits() {
        assert_eq!(effective_rate_limit(0, "https://a.com"), 0);
        assert_eq!(effective_rate_limit(500, "https://a.com"), 500);
        assert_eq!(effective_rate_limit(0, "https://surrit.com/a"), 0);
        assert_eq!(
            effective_rate_limit(100_000, "https://surrit.com/a"),
            100_000
        );
        assert_eq!(effective_rate_limit(100, "https://surrit.com/a"), 100);
    }

    #[test]
    fn scan_and_pack() {
        let root = std::env::temp_dir().join(format!("m3u8srv-pack-{}", std::process::id()));
        let job = root.join("job");
        std::fs::create_dir_all(job.join("sub")).unwrap();
        std::fs::write(
            job.join("index.m3u8"),
            "#EXTM3U\n#EXTINF:4,\na.ts\n#EXTINF:4,\nb.ts\n",
        )
        .unwrap();
        std::fs::write(job.join("sub/a.ts"), vec![1u8; 1000]).unwrap();
        std::fs::write(job.join("sub/b.ts"), vec![2u8; 500]).unwrap();
        let (bytes, media, segs) = scan_dir_stats(&job);
        assert_eq!(media, 2);
        assert_eq!(segs, 2);
        assert!(bytes >= 1500);

        let tar_tmp = root.join("job.tar.tmp");
        let tar_final = root.join("job.tar");
        let size = pack_job_dir_to_tar(&job, &tar_tmp, &tar_final).unwrap();
        assert!(size > 1500);
        assert!(!tar_tmp.exists());
        let mut ar = tar::Archive::new(std::fs::File::open(&tar_final).unwrap());
        let mut names: Vec<String> = ar
            .entries()
            .unwrap()
            .map(|e| {
                e.unwrap()
                    .path()
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        names.sort();
        assert_eq!(names, vec!["index.m3u8", "sub/a.ts", "sub/b.ts"]);

        std::fs::create_dir_all(root.join("empty")).unwrap();
        assert!(pack_job_dir_to_tar(&root.join("empty"), &tar_tmp, &root.join("e.tar")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
