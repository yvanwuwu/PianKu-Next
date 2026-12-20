//! 16:9 Live Video Hover Preview powered by streaming FFmpeg MJPEG pipe.
//!
//! Spawns a lightweight `ffmpeg` subprocess per 2.2s clip bucket (8 shuffled buckets between
//! 8% and 92% of duration), decoding real moving video at ~16fps (`400x225`) directly from
//! `stdout` JPEG frames (`FFD8 .. FFD9`) with zero temp files. Dropping/cancelling kills
//! the child process immediately.

use gpui_kit::{Image, ImageFormat};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

pub const PREVIEW_BUCKETS: usize = 8;
pub const CLIP_DURATION_SECS: f64 = 2.2;
pub const PREVIEW_FPS: u32 = 15;

/// Deterministic-ish shuffled bucket order (different per hover via system nanos).
pub fn shuffled_buckets() -> [usize; PREVIEW_BUCKETS] {
    let mut arr = [0, 1, 2, 3, 4, 5, 6, 7];
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 ^ d.as_secs())
        .unwrap_or(0x9E3779B97F4A7C15);
    for i in (1..PREVIEW_BUCKETS).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let j = (seed >> 33) as usize % (i + 1);
        arr.swap(i, j);
    }
    arr
}

/// Computes the start timestamp for `bucket` (0..8) between 8% and 92% of `duration_secs`.
pub fn bucket_start_secs(duration_secs: f64, bucket: usize) -> f64 {
    let d = if duration_secs > 10.0 {
        duration_secs
    } else {
        600.0
    };
    let lo = d * 0.08;
    let span = (d * 0.84) / (PREVIEW_BUCKETS as f64);
    (lo + span * (bucket as f64 + 0.2)).min((d - 3.0).max(0.5))
}

/// Streams a single ~2.2s video clip at `PREVIEW_FPS` from `ts_secs`, sending decoded JPEG
/// frames through `frame_tx`. Automatically kills `ffmpeg` when `frame_tx` is dropped/closed.
pub async fn stream_clip_frames(
    ffmpeg_bin: &Path,
    file_path: &Path,
    ts_secs: f64,
    frame_tx: tokio::sync::mpsc::Sender<Arc<Image>>,
) {
    let mut cmd = Command::new(ffmpeg_bin);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd.kill_on_drop(true);

    let vf = format!(
        "fps={PREVIEW_FPS},scale=400:225:force_original_aspect_ratio=decrease,pad=400:225:(ow-iw)/2:(oh-ih)/2:black"
    );

    let Ok(mut child) = cmd
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &format!("{ts_secs:.2}"),
            "-t",
            &format!("{CLIP_DURATION_SECS:.2}"),
            "-i",
        ])
        .arg(file_path)
        .args([
            "-an",
            "-sn",
            "-vf",
            &vf,
            "-f",
            "image2pipe",
            "-vcodec",
            "mjpeg",
            "-q:v",
            "6",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill().await;
        return;
    };

    let mut read_buf = [0u8; 32 * 1024];
    let mut acc: Vec<u8> = Vec::with_capacity(64 * 1024);

    loop {
        match stdout.read(&mut read_buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                acc.extend_from_slice(&read_buf[..n]);
                // Extract complete JPEG frames delimited by SOI (FF D8) .. EOI (FF D9)
                loop {
                    let Some(soi) = find_marker(&acc, 0xFF, 0xD8, 0) else {
                        acc.clear();
                        break;
                    };
                    if soi > 0 {
                        acc.drain(..soi);
                    }
                    let Some(eoi) = find_marker(&acc, 0xFF, 0xD9, 2) else {
                        break;
                    };
                    let end = eoi + 2;
                    let jpeg_bytes = acc[..end].to_vec();
                    acc.drain(..end);

                    let img = Arc::new(Image::from_bytes(ImageFormat::Jpeg, jpeg_bytes));
                    if frame_tx.send(img).await.is_err() {
                        let _ = child.kill().await;
                        return;
                    }
                }
            }
        }
    }

    let _ = child.kill().await;
}

fn find_marker(buf: &[u8], b0: u8, b1: u8, from: usize) -> Option<usize> {
    if buf.len() < from + 2 {
        return None;
    }
    let mut i = from;
    while i + 1 < buf.len() {
        if buf[i] == b0 && buf[i + 1] == b1 {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Resolves the ffmpeg executable path from current app config.
pub fn resolve_ffmpeg_path(library_root: Option<&Path>) -> PathBuf {
    let cfg = pianku_core::config::PianKuConfig::load();
    let (ffmpeg, _, _) = pianku_core::config::resolve_ffmpeg_bins(&cfg, library_root);
    ffmpeg
}
