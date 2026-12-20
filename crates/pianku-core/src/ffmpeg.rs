//! FFmpeg plumbing shared by every clip operation.
//!
//! - [`JobCtl`]: progress reporting and cancellation for long renders.
//! - [`VideoEncoder`]: hardware encoder detection (NVENC / QSV / AMF / VideoToolbox) with
//!   libx264 as the fallback. A hardware encode that fails is retried on the CPU.
//! - [`cut_segment`]: copy cut, or an accurate cut. Accurate cuts on H.264 sources use a
//!   "smart cut": only the part between the cut point and the next keyframe is
//!   re-encoded, the rest is stream-copied. Any problem falls back to a full re-encode.
//! - [`render_ranges`]: cut several ranges in parallel and join them.
//! - [`concat_files`]: lossless join with optional re-encode fallback.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;

// ---------------------------------------------------------------------------------------
// Job control
// ---------------------------------------------------------------------------------------

type ProgressFn = Arc<dyn Fn(f64) + Send + Sync>;

/// Progress (0.0–1.0) and cancellation handle passed down to ffmpeg runs.
#[derive(Clone, Default)]
pub struct JobCtl {
    cancel: Arc<AtomicBool>,
    progress: Option<ProgressFn>,
}

/// Error message used when a job is cancelled; callers can match on it.
pub const CANCELLED_MSG: &str = "操作已取消";

impl JobCtl {
    pub fn new(cancel: Arc<AtomicBool>, progress: impl Fn(f64) + Send + Sync + 'static) -> Self {
        Self {
            cancel,
            progress: Some(Arc::new(progress)),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> anyhow::Result<()> {
        if self.is_cancelled() {
            anyhow::bail!(CANCELLED_MSG);
        }
        Ok(())
    }

    pub fn report(&self, frac: f64) {
        if let Some(p) = &self.progress {
            p(frac.clamp(0.0, 1.0));
        }
    }

    /// A child handle whose 0–1 progress maps onto `[offset, offset + weight]` of this one.
    pub fn scaled(&self, offset: f64, weight: f64) -> JobCtl {
        let parent = self.progress.clone();
        JobCtl {
            cancel: Arc::clone(&self.cancel),
            progress: parent.map(|p| -> ProgressFn {
                Arc::new(move |f: f64| p(offset + f.clamp(0.0, 1.0) * weight))
            }),
        }
    }
}

pub fn is_cancelled_error(e: &anyhow::Error) -> bool {
    e.to_string() == CANCELLED_MSG
}

// ---------------------------------------------------------------------------------------
// Temp dir guard
// ---------------------------------------------------------------------------------------

/// Directory removed (recursively) when dropped, so error paths never leave temp files.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn create(path: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------------------
// Running ffmpeg
// ---------------------------------------------------------------------------------------

pub fn new_cmd(bin: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(bin);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Parse one `-progress` line; returns the output time in seconds for `out_time_us` /
/// `out_time_ms` (both are microseconds in ffmpeg).
pub fn parse_progress_line(line: &str) -> Option<f64> {
    let (k, v) = line.trim().split_once('=')?;
    match k {
        "out_time_us" | "out_time_ms" => v.trim().parse::<i64>().ok().map(|us| us as f64 / 1e6),
        _ => None,
    }
}

/// Run ffmpeg with `args`, reporting progress against `expected_secs` and honouring
/// cancellation. The common flags (`-y`, quiet logging, `-progress`) are added here.
pub fn run_ffmpeg(
    ffmpeg: &Path,
    args: &[OsString],
    expected_secs: f64,
    ctl: &JobCtl,
) -> anyhow::Result<()> {
    ctl.check()?;
    let mut child = new_cmd(ffmpeg)
        .args(["-y", "-hide_banner", "-loglevel", "error", "-nostats"])
        .args(["-progress", "pipe:1"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("无法启动 ffmpeg（请先在「设置」中检查 FFmpeg 路径）: {e}"))?;

    let stdout = child.stdout.take();
    let progress_ctl = ctl.clone();
    let out_thread = std::thread::spawn(move || {
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(t) = parse_progress_line(&line)
                    && expected_secs > 0.0
                {
                    progress_ctl.report(t / expected_secs);
                }
            }
        }
    });
    let stderr = child.stderr.take();
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_end(&mut buf);
        }
        buf
    });

    let status = loop {
        if ctl.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_thread.join();
            let _ = err_thread.join();
            anyhow::bail!(CANCELLED_MSG);
        }
        match child.try_wait()? {
            Some(s) => break s,
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let _ = out_thread.join();
    let stderr = err_thread.join().unwrap_or_default();
    if !status.success() {
        let text = String::from_utf8_lossy(&stderr);
        let text = text.trim();
        // Keep the tail; ffmpeg can be very chatty.
        let tail: String = text
            .chars()
            .rev()
            .take(2000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        anyhow::bail!("{tail}");
    }
    ctl.report(1.0);
    Ok(())
}

fn os(v: impl AsRef<OsStr>) -> OsString {
    v.as_ref().to_os_string()
}

fn secs(v: f64) -> OsString {
    OsString::from(format!("{v:.3}"))
}

// ---------------------------------------------------------------------------------------
// Probing
// ---------------------------------------------------------------------------------------

/// Zero-dependency pure-Rust MP4 `moov/mvhd` duration parser (<0.2ms, no `ffprobe.exe` needed!).
pub fn probe_mp4_duration_native(path: &Path) -> Option<f64> {
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    let mut pos: u64 = 0;

    fn read_box_header(
        f: &mut std::fs::File,
        pos: u64,
        end: u64,
    ) -> Option<([u8; 4], u64, u64)> {
        if pos + 8 > end {
            return None;
        }
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut hdr = [0u8; 8];
        f.read_exact(&mut hdr).ok()?;
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let (box_size, header_len) = if size32 == 1 {
            if pos + 16 > end {
                return None;
            }
            let mut ext = [0u8; 8];
            f.read_exact(&mut ext).ok()?;
            (u64::from_be_bytes(ext), 16u64)
        } else if size32 == 0 {
            (end - pos, 8u64)
        } else {
            (size32, 8u64)
        };
        if box_size < header_len || pos + box_size > end {
            return None;
        }
        Some((kind, pos + header_len, pos + box_size))
    }

    while let Some((kind, data_start, box_end)) = read_box_header(&mut f, pos, file_len) {
        if &kind == b"moov" {
            let mut inner = data_start;
            while let Some((ikind, idata, iend)) = read_box_header(&mut f, inner, box_end) {
                if &ikind == b"mvhd" && iend >= idata + 20 {
                    f.seek(SeekFrom::Start(idata)).ok()?;
                    let mut v = [0u8; 4];
                    f.read_exact(&mut v).ok()?;
                    let version = v[0];
                    if version == 0 && iend >= idata + 20 {
                        let mut body = [0u8; 16];
                        f.read_exact(&mut body).ok()?;
                        let timescale =
                            u32::from_be_bytes([body[8], body[9], body[10], body[11]]) as f64;
                        let duration =
                            u32::from_be_bytes([body[12], body[13], body[14], body[15]]) as f64;
                        if timescale > 0.0 && duration > 0.0 {
                            return Some(duration / timescale);
                        }
                    } else if version == 1 && iend >= idata + 32 {
                        let mut body = [0u8; 28];
                        f.read_exact(&mut body).ok()?;
                        let timescale =
                            u32::from_be_bytes([body[16], body[17], body[18], body[19]]) as f64;
                        let duration = u64::from_be_bytes([
                            body[20], body[21], body[22], body[23], body[24], body[25], body[26],
                            body[27],
                        ]) as f64;
                        if timescale > 0.0 && duration > 0.0 {
                            return Some(duration / timescale);
                        }
                    }
                    return None;
                }
                inner = iend;
            }
            return None;
        }
        pos = box_end;
    }
    None
}

pub fn probe_duration_secs(ffprobe: &Path, path: &Path) -> Option<f64> {
    if let Some(d) = probe_mp4_duration_native(path)
        && d.is_finite()
        && d > 0.0
    {
        return Some(d);
    }
    let out = new_cmd(ffprobe)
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
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|d| d.is_finite() && *d > 0.0)
}

#[derive(Debug, Default, Clone)]
pub struct VideoStreamInfo {
    pub codec: String,
    pub pix_fmt: String,
    /// Container start time; keyframe timestamps are relative to this for `-ss`.
    pub start_time: f64,
}

pub fn probe_video_stream(ffprobe: &Path, path: &Path) -> Option<VideoStreamInfo> {
    let out = new_cmd(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,pix_fmt:format=start_time",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut info = VideoStreamInfo::default();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        match line.split_once('=') {
            Some(("codec_name", v)) => info.codec = v.trim().to_string(),
            Some(("pix_fmt", v)) => info.pix_fmt = v.trim().to_string(),
            Some(("start_time", v)) => info.start_time = v.trim().parse().unwrap_or(0.0),
            _ => {}
        }
    }
    (!info.codec.is_empty()).then_some(info)
}

/// Keyframe times (relative to the container start) in `[from, from + window]`.
pub fn probe_keyframes(
    ffprobe: &Path,
    path: &Path,
    start_time: f64,
    from: f64,
    window: f64,
) -> Option<Vec<f64>> {
    let abs_from = (from + start_time - 1.0).max(0.0);
    let out = new_cmd(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-skip_frame",
            "nokey",
            "-show_entries",
            "frame=pts_time,best_effort_timestamp_time",
            "-of",
            "csv=p=0",
            "-read_intervals",
        ])
        .arg(format!("{abs_from:.3}%+{:.3}", window + 1.0))
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut v: Vec<f64> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            l.split(',')
                .filter_map(|x| x.trim().parse::<f64>().ok())
                .next()
        })
        .map(|t| t - start_time)
        .collect();
    v.sort_by(f64::total_cmp);
    v.dedup();
    Some(v)
}

/// First keyframe at or after `start` (within 20 ms counts as "at").
pub fn next_keyframe(keyframes: &[f64], start: f64) -> Option<f64> {
    keyframes.iter().copied().find(|&k| k >= start - 0.02)
}

// ---------------------------------------------------------------------------------------
// Encoders
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoEncoder {
    Nvenc,
    Qsv,
    Amf,
    VideoToolbox,
    X264,
}

impl VideoEncoder {
    pub fn is_hardware(self) -> bool {
        self != VideoEncoder::X264
    }

    pub fn label(self) -> &'static str {
        match self {
            VideoEncoder::Nvenc => "NVIDIA NVENC",
            VideoEncoder::Qsv => "Intel Quick Sync",
            VideoEncoder::Amf => "AMD AMF",
            VideoEncoder::VideoToolbox => "Apple VideoToolbox",
            VideoEncoder::X264 => "CPU (libx264)",
        }
    }

    /// H.264 encode arguments at roughly the quality of `libx264 -crf 18`.
    pub fn h264_args(self) -> &'static [&'static str] {
        match self {
            VideoEncoder::Nvenc => &[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p5",
                "-rc",
                "vbr",
                "-cq",
                "19",
                "-b:v",
                "0",
                "-pix_fmt",
                "yuv420p",
            ],
            VideoEncoder::Qsv => &[
                "-c:v",
                "h264_qsv",
                "-preset",
                "medium",
                "-global_quality",
                "20",
                "-pix_fmt",
                "nv12",
            ],
            VideoEncoder::Amf => &[
                "-c:v", "h264_amf", "-quality", "quality", "-rc", "cqp", "-qp_i", "18", "-qp_p",
                "20", "-qp_b", "22", "-pix_fmt", "yuv420p",
            ],
            VideoEncoder::VideoToolbox => &[
                "-c:v",
                "h264_videotoolbox",
                "-q:v",
                "65",
                "-pix_fmt",
                "yuv420p",
            ],
            VideoEncoder::X264 => &["-c:v", "libx264", "-preset", "veryfast", "-crf", "18"],
        }
    }

    fn candidates() -> &'static [VideoEncoder] {
        if cfg!(target_os = "macos") {
            &[VideoEncoder::VideoToolbox]
        } else if cfg!(target_os = "windows") {
            &[VideoEncoder::Nvenc, VideoEncoder::Qsv, VideoEncoder::Amf]
        } else {
            &[VideoEncoder::Nvenc, VideoEncoder::Qsv]
        }
    }

    /// How many encodes of this kind may run at once (consumer NVENC allows few sessions).
    pub fn parallelism(self) -> usize {
        if self.is_hardware() { 2 } else { 1 }
    }
}

/// Encode a tiny synthetic clip to see whether an encoder really works on this machine.
fn encoder_works(ffmpeg: &Path, enc: VideoEncoder) -> bool {
    new_cmd(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("color=c=black:s=320x240:r=25:d=0.4")
        .args(enc.h264_args())
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

static ENCODER_CACHE: OnceLock<Mutex<HashMap<PathBuf, VideoEncoder>>> = OnceLock::new();

/// Best working H.264 encoder for this ffmpeg, cached per binary path.
/// `allow_hardware = false` always returns libx264.
pub fn detect_encoder(ffmpeg: &Path, allow_hardware: bool) -> VideoEncoder {
    if !allow_hardware {
        return VideoEncoder::X264;
    }
    let cache = ENCODER_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(e) = cache.lock().ok().and_then(|c| c.get(ffmpeg).copied()) {
        return e;
    }
    let listed = new_cmd(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let found = VideoEncoder::candidates()
        .iter()
        .copied()
        .filter(|e| listed.contains(e.h264_args()[1]))
        .find(|&e| encoder_works(ffmpeg, e))
        .unwrap_or(VideoEncoder::X264);
    if let Ok(mut c) = cache.lock() {
        c.insert(ffmpeg.to_path_buf(), found);
    }
    found
}

/// Tools + preferences passed to every operation.
#[derive(Clone)]
pub struct Ff {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub encoder: VideoEncoder,
}

impl Ff {
    pub fn new(ffmpeg: &Path, ffprobe: &Path, allow_hardware: bool) -> Self {
        Self {
            ffmpeg: ffmpeg.to_path_buf(),
            ffprobe: ffprobe.to_path_buf(),
            encoder: detect_encoder(ffmpeg, allow_hardware),
        }
    }

    /// Run `build(encoder)`; if a hardware encode fails, retry once with libx264.
    fn with_encoder_fallback(
        &self,
        ctl: &JobCtl,
        mut build: impl FnMut(VideoEncoder) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        match build(self.encoder) {
            Ok(()) => Ok(()),
            Err(e) if is_cancelled_error(&e) || !self.encoder.is_hardware() => Err(e),
            Err(e) => {
                tracing::warn!("hardware encode failed, retrying on CPU: {e:#}");
                ctl.check()?;
                build(VideoEncoder::X264)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Cutting
// ---------------------------------------------------------------------------------------

const AUDIO_AAC: [&str; 4] = ["-c:a", "aac", "-b:a", "192k"];

fn copy_cut_args(src: &Path, start: f64, dur: f64, dst: &Path) -> Vec<OsString> {
    let mut a = vec![
        os("-ss"),
        secs(start),
        os("-i"),
        os(src),
        os("-t"),
        secs(dur),
    ];
    a.extend(
        [
            "-c",
            "copy",
            "-avoid_negative_ts",
            "make_zero",
            "-movflags",
            "+faststart",
        ]
        .iter()
        .map(os),
    );
    a.push(os(dst));
    a
}

fn full_encode_args(
    src: &Path,
    start: f64,
    dur: f64,
    enc: VideoEncoder,
    dst: &Path,
) -> Vec<OsString> {
    let mut a = vec![
        os("-ss"),
        secs(start),
        os("-i"),
        os(src),
        os("-t"),
        secs(dur),
    ];
    a.extend(enc.h264_args().iter().map(os));
    a.extend(AUDIO_AAC.iter().map(os));
    a.extend(["-movflags", "+faststart"].iter().map(os));
    a.push(os(dst));
    a
}

fn full_encode(
    ff: &Ff,
    src: &Path,
    start: f64,
    end: f64,
    dst: &Path,
    ctl: &JobCtl,
) -> anyhow::Result<()> {
    let dur = end - start;
    ff.with_encoder_fallback(ctl, |enc| {
        run_ffmpeg(
            &ff.ffmpeg,
            &full_encode_args(src, start, dur, enc, dst),
            dur,
            ctl,
        )
    })
}

/// Cut `[start, end]` of `src` into `dst` (mp4).
/// `accurate = false`: stream copy (fast, starts at the previous keyframe).
/// `accurate = true`: frame-accurate; smart cut when possible, otherwise full re-encode.
pub fn cut_segment(
    ff: &Ff,
    src: &Path,
    start: f64,
    end: f64,
    dst: &Path,
    accurate: bool,
    ctl: &JobCtl,
) -> anyhow::Result<()> {
    let dur = end - start;
    if !accurate {
        return run_ffmpeg(&ff.ffmpeg, &copy_cut_args(src, start, dur, dst), dur, ctl);
    }
    match smart_cut(ff, src, start, end, dst, ctl) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(e) if is_cancelled_error(&e) => return Err(e),
        Err(e) => tracing::info!("smart cut not usable, re-encoding: {e:#}"),
    }
    let _ = std::fs::remove_file(dst);
    full_encode(ff, src, start, end, dst, ctl)
}

/// Returns `Ok(false)` when the source is not suitable (caller re-encodes fully).
fn smart_cut(
    ff: &Ff,
    src: &Path,
    start: f64,
    end: f64,
    dst: &Path,
    ctl: &JobCtl,
) -> anyhow::Result<bool> {
    let info = match probe_video_stream(&ff.ffprobe, src) {
        Some(i) => i,
        None => return Ok(false),
    };
    if info.codec != "h264" || info.pix_fmt != "yuv420p" {
        return Ok(false);
    }
    let window = (end - start).min(30.0);
    let kfs = probe_keyframes(&ff.ffprobe, src, info.start_time, start, window).unwrap_or_default();
    let k = match next_keyframe(&kfs, start) {
        Some(k) if k < end - 0.5 => k,
        _ => return Ok(false), // no keyframe inside the segment: nothing to copy
    };
    let dur = end - start;

    let tmp = TempDir::create(dst.with_extension(format!("smart_{}", uuid::Uuid::new_v4())))?;
    let head = tmp.path().join("head.ts");
    let tail = tmp.path().join("tail.ts");
    let list = tmp.path().join("list.txt");
    let mut parts: Vec<&Path> = Vec::new();

    let head_secs = k - start;
    if head_secs > 0.02 {
        // Re-encode only [start, k): video only, audio is handled in the final mux.
        ff.with_encoder_fallback(ctl, |enc| {
            let mut a = vec![
                os("-ss"),
                secs(start),
                os("-i"),
                os(src),
                os("-t"),
                OsString::from(format!("{head_secs:.6}")),
                os("-an"),
                os("-sn"),
                os("-map"),
                os("0:v:0"),
            ];
            a.extend(enc.h264_args().iter().map(os));
            a.extend(["-f", "mpegts"].iter().map(os));
            a.push(os(&head));
            run_ffmpeg(&ff.ffmpeg, &a, head_secs, &ctl.scaled(0.0, 0.4))
        })?;
        parts.push(&head);
    }

    // Copy [k, end]. Seek a hair past k so the demuxer lands exactly on that keyframe.
    let tail_secs = end - k;
    let tail_args = vec![
        os("-ss"),
        OsString::from(format!("{:.6}", k + 0.0005)),
        os("-i"),
        os(src),
        os("-t"),
        OsString::from(format!("{tail_secs:.6}")),
        os("-an"),
        os("-sn"),
        os("-map"),
        os("0:v:0"),
        os("-c:v"),
        os("copy"),
        os("-f"),
        os("mpegts"),
        os(&tail),
    ];
    run_ffmpeg(&ff.ffmpeg, &tail_args, tail_secs, &ctl.scaled(0.4, 0.3))?;
    parts.push(&tail);

    write_concat_list(&list, &parts)?;

    // Join video, add accurately cut audio (re-encoded to AAC, cheap).
    let mux_args = vec![
        os("-f"),
        os("concat"),
        os("-safe"),
        os("0"),
        os("-i"),
        os(&list),
        os("-ss"),
        secs(start),
        os("-t"),
        secs(dur),
        os("-i"),
        os(src),
        os("-map"),
        os("0:v:0"),
        os("-map"),
        os("1:a:0?"),
        os("-c:v"),
        os("copy"),
        os("-c:a"),
        os("aac"),
        os("-b:a"),
        os("192k"),
        os("-shortest"),
        os("-movflags"),
        os("+faststart"),
        os(dst),
    ];
    run_ffmpeg(&ff.ffmpeg, &mux_args, dur, &ctl.scaled(0.7, 0.2))?;

    // Verify: duration matches and the joint decodes cleanly.
    let got = probe_duration_secs(&ff.ffprobe, dst).unwrap_or(0.0);
    if (got - dur).abs() > (dur * 0.02).max(0.5) {
        anyhow::bail!("smart cut duration {got:.2}s != {dur:.2}s");
    }
    let check_secs = (head_secs + 2.0).min(dur);
    let out = new_cmd(&ff.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-t"])
        .arg(format!("{check_secs:.3}"))
        .arg("-i")
        .arg(dst)
        .args(["-map", "0:v:0", "-f", "null", "-"])
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() || !out.stderr.is_empty() {
        anyhow::bail!(
            "smart cut decode check failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    ctl.report(1.0);
    Ok(true)
}

fn write_concat_list(list: &Path, parts: &[&Path]) -> anyhow::Result<()> {
    let mut s = String::new();
    for p in parts {
        let escaped = p.to_string_lossy().replace('\'', "'\\''");
        s.push_str(&format!("file '{escaped}'\n"));
    }
    std::fs::write(list, s)?;
    Ok(())
}

/// Join `parts` into `dst`. Tries a lossless join first; with `reencode_fallback` a
/// failed join is retried as a re-encode (needed when clips have different codecs).
pub fn concat_files(
    ff: &Ff,
    parts: &[PathBuf],
    dst: &Path,
    expected_secs: f64,
    reencode_fallback: bool,
    ctl: &JobCtl,
) -> anyhow::Result<()> {
    if parts.len() == 1 {
        std::fs::copy(&parts[0], dst)?;
        ctl.report(1.0);
        return Ok(());
    }
    let list = dst.with_extension(format!("concat_{}.txt", uuid::Uuid::new_v4()));
    let refs: Vec<&Path> = parts.iter().map(|p| p.as_path()).collect();
    write_concat_list(&list, &refs)?;
    let base = [
        os("-f"),
        os("concat"),
        os("-safe"),
        os("0"),
        os("-i"),
        os(&list),
    ];

    let mut copy_args = base.to_vec();
    copy_args.extend(["-c", "copy", "-movflags", "+faststart"].iter().map(os));
    copy_args.push(os(dst));
    let mut res = run_ffmpeg(&ff.ffmpeg, &copy_args, expected_secs, ctl);

    if let Err(e) = &res
        && reencode_fallback
        && !is_cancelled_error(e)
    {
        res = ff.with_encoder_fallback(ctl, |enc| {
            let mut a = base.to_vec();
            a.extend(enc.h264_args().iter().map(os));
            a.extend(AUDIO_AAC.iter().map(os));
            a.extend(["-movflags", "+faststart"].iter().map(os));
            a.push(os(dst));
            run_ffmpeg(&ff.ffmpeg, &a, expected_secs, ctl)
        });
    }
    let _ = std::fs::remove_file(&list);
    if res.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    res
}

/// Cut `ranges` of `src` (in parallel) and join them into `dst`.
/// Returns `(duration_secs, size_bytes)` of the verified result.
pub fn render_ranges(
    ff: &Ff,
    src: &Path,
    ranges: &[(f64, f64)],
    dst: &Path,
    tmp_dir: &Path,
    accurate: bool,
    ctl: &JobCtl,
) -> anyhow::Result<(f64, u64)> {
    let tmp = TempDir::create(tmp_dir.to_path_buf())?;
    let total: f64 = ranges.iter().map(|(s, e)| e - s).sum::<f64>().max(0.001);
    let parts: Vec<PathBuf> = (0..ranges.len())
        .map(|i| tmp.path().join(format!("seg_{i:03}.mp4")))
        .collect();

    // Cutting is ~90% of the work; joining the rest.
    let per_seg = Arc::new(Mutex::new(vec![0.0f64; ranges.len()]));
    let workers = if accurate {
        ff.encoder.parallelism()
    } else {
        4
    }
    .min(ranges.len())
    .max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let first_err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    // Stop the other workers when one fails.
    let stop = Arc::new(AtomicBool::new(false));

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= ranges.len() || stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let (s, e) = ranges[i];
                    let weight = (e - s) / total;
                    let per_seg = Arc::clone(&per_seg);
                    let parent = ctl.clone();
                    let seg_ctl = JobCtl {
                        cancel: Arc::clone(&ctl.cancel),
                        progress: Some(Arc::new(move |f: f64| {
                            if let Ok(mut v) = per_seg.lock() {
                                v[i] = f * weight;
                                parent.report(v.iter().sum::<f64>() * 0.9);
                            }
                        })),
                    };
                    if let Err(err) = cut_segment(ff, src, s, e, &parts[i], accurate, &seg_ctl) {
                        stop.store(true, Ordering::Relaxed);
                        if let Ok(mut slot) = first_err.lock() {
                            slot.get_or_insert(err);
                        }
                        break;
                    }
                }
            });
        }
    });
    if let Some(e) = first_err.into_inner().ok().flatten() {
        if is_cancelled_error(&e) {
            return Err(e);
        }
        anyhow::bail!("ffmpeg 切分片段失败: {e:#}");
    }
    ctl.check()?;

    if parts.len() == 1 {
        if std::fs::rename(&parts[0], dst).is_err() {
            std::fs::copy(&parts[0], dst)?;
        }
    } else {
        concat_files(ff, &parts, dst, total, false, &ctl.scaled(0.9, 0.1))
            .map_err(|e| anyhow::anyhow!("ffmpeg 合并片段失败: {e:#}"))?;
    }
    drop(tmp);

    let size_bytes = std::fs::metadata(dst).map(|m| m.len()).unwrap_or(0);
    let duration_secs = probe_duration_secs(&ff.ffprobe, dst).unwrap_or(total);
    if size_bytes == 0 || duration_secs <= 0.0 {
        let _ = std::fs::remove_file(dst);
        anyhow::bail!("生成成品校验失败");
    }
    ctl.report(1.0);
    Ok((duration_secs, size_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_lines() {
        assert_eq!(parse_progress_line("out_time_us=1500000"), Some(1.5));
        assert_eq!(parse_progress_line("out_time_ms=2000000"), Some(2.0));
        assert_eq!(parse_progress_line("out_time=00:00:01.5"), None);
        assert_eq!(parse_progress_line("progress=end"), None);
        assert_eq!(parse_progress_line("out_time_us=N/A"), None);
    }

    #[test]
    fn keyframe_selection() {
        let k = [0.0, 2.0, 4.0, 6.0];
        assert_eq!(next_keyframe(&k, 2.5), Some(4.0));
        assert_eq!(next_keyframe(&k, 3.99), Some(4.0));
        assert_eq!(next_keyframe(&k, 4.01), Some(4.0)); // within 20 ms
        assert_eq!(next_keyframe(&k, 6.5), None);
    }

    #[test]
    fn scaled_progress_maps_into_parent_range() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = Arc::clone(&seen);
        let ctl = JobCtl::new(Arc::new(AtomicBool::new(false)), move |f| {
            s2.lock().unwrap().push(f)
        });
        let child = ctl.scaled(0.5, 0.25);
        child.report(0.0);
        child.report(1.0);
        child.report(2.0); // clamped
        assert_eq!(*seen.lock().unwrap(), vec![0.5, 0.75, 0.75]);
    }

    #[test]
    fn cancel_is_detected() {
        let flag = Arc::new(AtomicBool::new(false));
        let ctl = JobCtl::new(Arc::clone(&flag), |_| {});
        assert!(ctl.check().is_ok());
        flag.store(true, Ordering::Relaxed);
        let err = ctl.check().unwrap_err();
        assert!(is_cancelled_error(&err));
        assert!(ctl.scaled(0.0, 1.0).is_cancelled());
    }

    #[test]
    fn x264_args_match_previous_quality() {
        assert_eq!(
            VideoEncoder::X264.h264_args(),
            &["-c:v", "libx264", "-preset", "veryfast", "-crf", "18"]
        );
        assert!(!VideoEncoder::X264.is_hardware());
        assert_eq!(
            detect_encoder(Path::new("/nonexistent/ffmpeg"), false),
            VideoEncoder::X264
        );
    }

    #[test]
    fn temp_dir_is_removed_on_drop() {
        let base = std::env::temp_dir().join(format!("pianku-tmp-{}", uuid::Uuid::new_v4()));
        {
            let t = TempDir::create(base.clone()).unwrap();
            std::fs::write(t.path().join("x"), b"1").unwrap();
        }
        assert!(!base.exists());
    }
}
