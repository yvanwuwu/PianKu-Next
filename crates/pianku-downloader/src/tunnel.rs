use futures_util::StreamExt;
use pianku_core::config::ClientSettings;
use pianku_core::logger::{log_info, log_warn};
use reqwest::{Client, Proxy};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncSeekExt, AsyncWriteExt, BufWriter};

const MULTIPART_THRESHOLD: u64 = 8 * 1024 * 1024; // 8 MiB
const MIN_PART_SIZE: u64 = 4 * 1024 * 1024; // 4 MiB
const MAX_CONCURRENT_PARTS: usize = 4;
const WRITE_BUF_SIZE: usize = 256 * 1024; // 256 KiB
const FLUSH_INTERVAL_BYTES: u64 = 1024 * 1024; // 1 MiB
const CHUNK_READ_TIMEOUT: Duration = Duration::from_secs(20);
const SPEED_WINDOW: Duration = Duration::from_millis(5000);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(300);

/// Build a reqwest Client that ALWAYS routes through the local Hysteria2 HTTP proxy
/// (explicitly ignoring system NO_PROXY=127.0.0.1 so http://127.0.0.1:18888 and :6800
/// reach 远端节点 over the Hysteria2 tunnel!).
pub fn build_tunnel_client(settings: &ClientSettings, timeout_secs: u64) -> anyhow::Result<Client> {
    let proxy = Proxy::all(&settings.hy2_proxy_url)?.no_proxy(None);
    let client = Client::builder()
        .proxy(proxy)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(timeout_secs))
        .build()?;
    Ok(client)
}

/// Build a streaming client (no overall body timeout, only connect timeout) for large pulls.
pub fn build_stream_client(settings: &ClientSettings) -> anyhow::Result<Client> {
    let proxy = Proxy::all(&settings.hy2_proxy_url)?.no_proxy(None);
    let client = Client::builder()
        .proxy(proxy)
        .connect_timeout(Duration::from_secs(15))
        .build()?;
    Ok(client)
}

/// Sliding-window speed tracker (5s window) to smooth out QUIC loss/retransmit bursts.
struct SpeedTracker {
    samples: VecDeque<(Instant, u64)>,
}

impl SpeedTracker {
    fn new(initial_bytes: u64) -> Self {
        let mut samples = VecDeque::with_capacity(24);
        samples.push_back((Instant::now(), initial_bytes));
        Self { samples }
    }

    fn record(&mut self, now: Instant, total_bytes: u64) -> f64 {
        self.samples.push_back((now, total_bytes));
        while self.samples.len() > 2 {
            if let Some(&(oldest_t, _)) = self.samples.front()
                && now.duration_since(oldest_t) > SPEED_WINDOW
            {
                self.samples.pop_front();
                continue;
            }
            break;
        }
        if let (Some(&(first_t, first_b)), Some(&(last_t, last_b))) =
            (self.samples.front(), self.samples.back())
        {
            let dt = last_t.duration_since(first_t).as_secs_f64();
            if dt >= 0.4 {
                return (last_b.saturating_sub(first_b) as f64) / dt;
            }
        }
        0.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PartSpec {
    start: u64,
    end: u64,
    flushed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MultipartState {
    total_size: u64,
    parts: Vec<PartSpec>,
}

fn sidecar_path(dest_path: &Path, suffix: &str) -> PathBuf {
    let mut os = dest_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Stop signal for a pull. `cancel()` aborts and discards the partial download;
/// `pause()` aborts but keeps `.tdl.part` / `.tdl.state` so the pull resumes later.
#[derive(Debug, Default)]
pub struct StopFlag {
    stop: AtomicBool,
    keep_partial: AtomicBool,
}

impl StopFlag {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
    pub fn pause(&self) {
        self.keep_partial.store(true, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }
    fn is_set(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
    fn keeps_partial(&self) -> bool {
        self.keep_partial.load(Ordering::SeqCst)
    }
}

fn is_cancelled(flag: &Option<Arc<StopFlag>>) -> bool {
    flag.as_ref().map(|f| f.is_set()).unwrap_or(false)
}

fn keep_partial(flag: &Option<Arc<StopFlag>>) -> bool {
    flag.as_ref().map(|f| f.keeps_partial()).unwrap_or(false)
}

/// Download a remote URL via Hysteria2 with full HTTP Range (206) resume.
pub async fn download_with_range_resume<F>(
    settings: &ClientSettings,
    url: &str,
    dest_path: &Path,
    on_progress: F,
) -> anyhow::Result<u64>
where
    F: FnMut(u64, u64, f64),
{
    download_with_range_resume_cancellable(settings, url, dest_path, None, on_progress).await
}

/// Cancellable variant of `download_with_range_resume`.
/// Uses 4-way concurrent Range connections for files >= 8 MiB to eliminate single-stream
/// QUIC head-of-line blocking under high packet loss, with 2.5s sliding-window speed smoothing.
pub async fn download_with_range_resume_cancellable<F>(
    settings: &ClientSettings,
    url: &str,
    dest_path: &Path,
    cancel_flag: Option<Arc<StopFlag>>,
    mut on_progress: F,
) -> anyhow::Result<u64>
where
    F: FnMut(u64, u64, f64),
{
    if is_cancelled(&cancel_flag) {
        anyhow::bail!("cancelled");
    }
    if let Some(parent) = dest_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let client = build_stream_client(settings)?;

    // 1. HEAD request to discover total Content-Length & Range support
    let head = client
        .head(url)
        .header("X-API-Token", &settings.api_token)
        .send()
        .await?;
    if !head.status().is_success() {
        anyhow::bail!("HEAD {url} failed with HTTP {}", head.status());
    }
    let total_size: u64 = head
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("Server did not return Content-Length"))?;

    let accept_ranges = head
        .headers()
        .get(reqwest::header::ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.eq_ignore_ascii_case("bytes"))
        .unwrap_or(false);

    // If destination already exists with exact expected size, skip download
    if total_size > 0
        && dest_path.is_file()
        && let Ok(meta) = tokio::fs::metadata(dest_path).await
        && meta.len() == total_size
    {
        log_info(
            "tunnel",
            format!(
                "Destination already complete ({:.1} MB), skipping pull",
                total_size as f64 / (1024.0 * 1024.0)
            ),
        );
        on_progress(total_size, total_size, 0.0);
        return Ok(total_size);
    }

    if accept_ranges && total_size >= MULTIPART_THRESHOLD {
        download_multipart_range(
            &client,
            &settings.api_token,
            url,
            dest_path,
            total_size,
            cancel_flag,
            on_progress,
        )
        .await
    } else {
        download_single_range(
            &client,
            &settings.api_token,
            url,
            dest_path,
            total_size,
            cancel_flag,
            on_progress,
        )
        .await
    }
}

async fn download_multipart_range<F>(
    client: &Client,
    api_token: &str,
    url: &str,
    dest_path: &Path,
    total_size: u64,
    cancel_flag: Option<Arc<StopFlag>>,
    mut on_progress: F,
) -> anyhow::Result<u64>
where
    F: FnMut(u64, u64, f64),
{
    let part_path = sidecar_path(dest_path, ".tdl.part");
    let state_path = sidecar_path(dest_path, ".tdl.state");

    // Try to resume existing multipart state
    let mut state_opt: Option<MultipartState> = None;
    if part_path.is_file()
        && state_path.is_file()
        && let (Ok(meta), Ok(raw)) = (
            tokio::fs::metadata(&part_path).await,
            tokio::fs::read_to_string(&state_path).await,
        )
        && meta.len() == total_size
        && let Ok(st) = serde_json::from_str::<MultipartState>(&raw)
    {
        let valid = st.total_size == total_size
            && !st.parts.is_empty()
            && st.parts.iter().all(|p| {
                p.start <= p.end && p.end < total_size && p.flushed <= p.end - p.start + 1
            });
        if valid {
            state_opt = Some(st);
        }
    }

    let state = match state_opt {
        Some(st) => st,
        None => {
            // Create & pre-allocate .tdl.part file
            let f = tokio::fs::File::create(&part_path).await?;
            f.set_len(total_size).await?;
            drop(f);

            let num_parts = ((total_size / MIN_PART_SIZE) as usize).clamp(1, MAX_CONCURRENT_PARTS);
            let chunk_size = total_size / (num_parts as u64);
            let mut parts = Vec::with_capacity(num_parts);
            for i in 0..num_parts {
                let start = (i as u64) * chunk_size;
                let end = if i == num_parts - 1 {
                    total_size - 1
                } else {
                    start + chunk_size - 1
                };
                parts.push(PartSpec {
                    start,
                    end,
                    flushed: 0,
                });
            }
            let st = MultipartState { total_size, parts };
            if let Ok(json) = serde_json::to_string(&st) {
                let _ = tokio::fs::write(&state_path, json).await;
            }
            st
        }
    };

    let initial_done: u64 = state.parts.iter().map(|p| p.flushed).sum();
    log_info(
        "tunnel",
        format!(
            "Multipart pull ({} parts): {:.1} MB (resumed {:.1} MB)",
            state.parts.len(),
            total_size as f64 / (1024.0 * 1024.0),
            initial_done as f64 / (1024.0 * 1024.0)
        ),
    );
    let total_downloaded = Arc::new(AtomicU64::new(initial_done));
    let part_flushed: Arc<Vec<AtomicU64>> = Arc::new(
        state
            .parts
            .iter()
            .map(|p| AtomicU64::new(p.flushed))
            .collect(),
    );

    let mut handles = Vec::with_capacity(state.parts.len());
    for (idx, part) in state.parts.iter().enumerate() {
        let client_c = client.clone();
        let token_c = api_token.to_string();
        let url_c = url.to_string();
        let part_path_c = part_path.clone();
        let total_dl_c = Arc::clone(&total_downloaded);
        let flushed_vec_c = Arc::clone(&part_flushed);
        let cancel_c = cancel_flag.clone();
        let start = part.start;
        let end = part.end;

        let handle = tokio::spawn(async move {
            download_one_part(
                &client_c,
                &token_c,
                &url_c,
                &part_path_c,
                start,
                end,
                idx,
                &flushed_vec_c,
                &total_dl_c,
                cancel_c,
            )
            .await
        });
        handles.push(handle);
    }

    // Progress & state persistence ticker while workers run
    let mut tracker = SpeedTracker::new(initial_done);
    let mut tick = tokio::time::interval(PROGRESS_INTERVAL);
    let mut tick_count = 0u64;

    loop {
        if handles.iter().all(|h| h.is_finished()) {
            break;
        }
        tick.tick().await;
        tick_count += 1;

        if is_cancelled(&cancel_flag) {
            for h in &handles {
                h.abort();
            }
            if keep_partial(&cancel_flag) {
                persist_multipart_state(&state_path, total_size, &state.parts, &part_flushed).await;
                log_info("tunnel", "Multipart pull paused, kept .tdl.part/.state");
            } else {
                let _ = tokio::fs::remove_file(&part_path).await;
                let _ = tokio::fs::remove_file(&state_path).await;
                log_info(
                    "tunnel",
                    "Multipart pull cancelled, cleaned .tdl.part/.state",
                );
            }
            anyhow::bail!("cancelled");
        }

        let dl = total_downloaded.load(Ordering::Relaxed).min(total_size);
        let spd = tracker.record(Instant::now(), dl);
        on_progress(dl, total_size, spd);

        // Persist resume state every ~1.5s
        if tick_count.is_multiple_of(5) {
            persist_multipart_state(&state_path, total_size, &state.parts, &part_flushed).await;
        }
    }

    // Always persist latest flushed progress before inspecting worker results
    persist_multipart_state(&state_path, total_size, &state.parts, &part_flushed).await;

    let mut first_err: Option<anyhow::Error> = None;
    for handle in handles {
        match handle.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(anyhow::anyhow!("Part worker join error: {e}"));
                }
            }
        }
    }

    if let Some(err) = first_err {
        return Err(err);
    }

    // Final strict byte verification across all parts
    let verified_sum: u64 = part_flushed.iter().map(|a| a.load(Ordering::Acquire)).sum();
    if verified_sum != total_size {
        anyhow::bail!("Multipart byte count mismatch ({verified_sum}/{total_size} bytes)");
    }

    let meta = tokio::fs::metadata(&part_path).await?;
    if meta.len() != total_size {
        anyhow::bail!(
            "Part file size mismatch on disk ({}/{total_size} bytes)",
            meta.len()
        );
    }

    // Atomically move .tdl.part -> dest_path and clean up state
    if dest_path.exists() {
        let _ = tokio::fs::remove_file(dest_path).await;
    }
    tokio::fs::rename(&part_path, dest_path).await?;
    let _ = tokio::fs::remove_file(&state_path).await;

    on_progress(total_size, total_size, 0.0);
    Ok(total_size)
}

async fn persist_multipart_state(
    state_path: &Path,
    total_size: u64,
    specs: &[PartSpec],
    flushed: &[AtomicU64],
) {
    let parts: Vec<PartSpec> = specs
        .iter()
        .enumerate()
        .map(|(i, p)| PartSpec {
            start: p.start,
            end: p.end,
            flushed: flushed[i].load(Ordering::Acquire),
        })
        .collect();
    let st = MultipartState { total_size, parts };
    if let Ok(json) = serde_json::to_string(&st) {
        let _ = tokio::fs::write(state_path, json).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_one_part(
    client: &Client,
    api_token: &str,
    url: &str,
    part_path: &Path,
    start: u64,
    end: u64,
    idx: usize,
    flushed_vec: &[AtomicU64],
    total_downloaded: &AtomicU64,
    cancel_flag: Option<Arc<StopFlag>>,
) -> anyhow::Result<()> {
    let expected_len = end - start + 1;
    let max_attempts = 5u32;
    let mut attempts = 0u32;

    loop {
        if is_cancelled(&cancel_flag) {
            anyhow::bail!("cancelled");
        }
        let already = flushed_vec[idx].load(Ordering::Acquire);
        if already >= expected_len {
            return Ok(());
        }

        attempts += 1;
        let cur_start = start + already;

        let resp_res = client
            .get(url)
            .header("X-API-Token", api_token)
            .header(reqwest::header::RANGE, format!("bytes={cur_start}-{end}"))
            .send()
            .await;

        let resp = match resp_res {
            Ok(r) => r,
            Err(e) => {
                log_warn(
                    "tunnel",
                    format!("Part {idx} attempt {attempts} failed: {e}"),
                );
                if attempts >= max_attempts {
                    anyhow::bail!("Part {idx} request failed after {attempts} attempts: {e}");
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };

        if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            let st = resp.status();
            log_warn(
                "tunnel",
                format!("Part {idx} attempt {attempts} got HTTP {st}"),
            );
            if attempts >= max_attempts {
                anyhow::bail!("Part {idx} expected HTTP 206, got HTTP {st}");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }

        let mut raw_file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(part_path)
            .await?;
        raw_file.seek(std::io::SeekFrom::Start(cur_start)).await?;
        let mut writer = BufWriter::with_capacity(WRITE_BUF_SIZE, raw_file);

        let mut stream = resp.bytes_stream();
        let mut part_written = already;
        let mut unflushed_bytes = 0u64;
        let mut stream_err: Option<String> = None;

        loop {
            if is_cancelled(&cancel_flag) {
                anyhow::bail!("cancelled");
            }
            match tokio::time::timeout(CHUNK_READ_TIMEOUT, stream.next()).await {
                Ok(Some(Ok(chunk))) => {
                    let remaining = expected_len.saturating_sub(part_written);
                    if remaining == 0 {
                        break;
                    }
                    let take = (chunk.len() as u64).min(remaining) as usize;
                    writer.write_all(&chunk[..take]).await?;
                    part_written += take as u64;
                    unflushed_bytes += take as u64;
                    total_downloaded.fetch_add(take as u64, Ordering::Relaxed);

                    if unflushed_bytes >= FLUSH_INTERVAL_BYTES {
                        writer.flush().await?;
                        flushed_vec[idx].store(part_written, Ordering::Release);
                        unflushed_bytes = 0;
                    }
                }
                Ok(Some(Err(e))) => {
                    stream_err = Some(e.to_string());
                    break;
                }
                Ok(None) => break,
                Err(_) => {
                    stream_err = Some("chunk read timeout (20s)".to_string());
                    break;
                }
            }
        }

        writer.flush().await?;
        flushed_vec[idx].store(part_written, Ordering::Release);
        drop(writer);

        if part_written == expected_len {
            return Ok(());
        }

        log_warn(
            "tunnel",
            format!(
                "Part {idx} incomplete ({part_written}/{expected_len}), attempt {attempts}: {}",
                stream_err.as_deref().unwrap_or("EOF")
            ),
        );
        if attempts >= max_attempts {
            anyhow::bail!(
                "Part {idx} incomplete after {attempts} attempts ({part_written}/{expected_len} bytes): {}",
                stream_err.unwrap_or_else(|| "EOF".into())
            );
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn download_single_range<F>(
    client: &Client,
    api_token: &str,
    url: &str,
    dest_path: &Path,
    total_size: u64,
    cancel_flag: Option<Arc<StopFlag>>,
    mut on_progress: F,
) -> anyhow::Result<u64>
where
    F: FnMut(u64, u64, f64),
{
    let part_path = sidecar_path(dest_path, ".tdl.part");
    let mut attempts = 0u32;
    let max_attempts = 4u32;

    loop {
        if is_cancelled(&cancel_flag) {
            if !keep_partial(&cancel_flag) {
                let _ = tokio::fs::remove_file(&part_path).await;
            }
            anyhow::bail!("cancelled");
        }
        attempts += 1;

        let mut offset = if part_path.is_file() {
            tokio::fs::metadata(&part_path)
                .await
                .map(|m| m.len())
                .unwrap_or(0)
        } else {
            0
        };

        if offset == total_size && total_size > 0 {
            if dest_path.exists() {
                let _ = tokio::fs::remove_file(dest_path).await;
            }
            tokio::fs::rename(&part_path, dest_path).await?;
            on_progress(total_size, total_size, 0.0);
            return Ok(total_size);
        }
        if offset > total_size {
            let _ = tokio::fs::remove_file(&part_path).await;
            offset = 0;
        }

        let mut req = client.get(url).header("X-API-Token", api_token);
        if offset > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                if attempts >= max_attempts {
                    return Err(e.into());
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };

        let status = resp.status();
        if status != reqwest::StatusCode::OK && status != reqwest::StatusCode::PARTIAL_CONTENT {
            if attempts >= max_attempts {
                anyhow::bail!("GET {url} returned HTTP {status}");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }

        let raw_file = if offset > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT {
            let mut f = tokio::fs::OpenOptions::new()
                .create(true)
                .truncate(false) // resume: keep the bytes already downloaded
                .write(true)
                .open(&part_path)
                .await?;
            f.seek(std::io::SeekFrom::Start(offset)).await?;
            f
        } else {
            offset = 0;
            tokio::fs::File::create(&part_path).await?
        };
        let mut writer = BufWriter::with_capacity(WRITE_BUF_SIZE, raw_file);

        let mut stream = resp.bytes_stream();
        let mut downloaded = offset;
        let mut tracker = SpeedTracker::new(downloaded);
        let mut last_emit = Instant::now();
        let mut stream_err: Option<String> = None;

        loop {
            if is_cancelled(&cancel_flag) {
                let _ = writer.flush().await;
                drop(writer);
                if !keep_partial(&cancel_flag) {
                    let _ = tokio::fs::remove_file(&part_path).await;
                }
                anyhow::bail!("cancelled");
            }
            match tokio::time::timeout(CHUNK_READ_TIMEOUT, stream.next()).await {
                Ok(Some(Ok(chunk))) => {
                    writer.write_all(&chunk).await?;
                    downloaded += chunk.len() as u64;

                    let now = Instant::now();
                    if now.duration_since(last_emit) >= PROGRESS_INTERVAL
                        || downloaded == total_size
                    {
                        let spd = tracker.record(now, downloaded);
                        on_progress(downloaded, total_size, spd);
                        last_emit = now;
                    }
                }
                Ok(Some(Err(e))) => {
                    stream_err = Some(e.to_string());
                    break;
                }
                Ok(None) => break,
                Err(_) => {
                    stream_err = Some("chunk read timeout (20s)".to_string());
                    break;
                }
            }
        }

        writer.flush().await?;
        drop(writer);

        if downloaded == total_size {
            if dest_path.exists() {
                let _ = tokio::fs::remove_file(dest_path).await;
            }
            tokio::fs::rename(&part_path, dest_path).await?;
            on_progress(total_size, total_size, 0.0);
            return Ok(total_size);
        }

        if attempts >= max_attempts {
            anyhow::bail!(
                "Incomplete pull after {attempts} attempts ({downloaded}/{total_size} bytes): {}",
                stream_err.unwrap_or_else(|| "EOF".into())
            );
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}
