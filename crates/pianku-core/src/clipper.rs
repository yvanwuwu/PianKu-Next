use crate::ffmpeg::{Ff, JobCtl, concat_files, cut_segment, is_cancelled_error, render_ranges};
use crate::jsonio::{
    atomic_write as atomic_write_json, load_or_default as load_json_or_default, load_or_else,
};
use crate::model::{
    ActorVideosFile, ActressEntry, ActressesIndex, CatalogVideoEntry, LibraryMetaFile,
    UserDataFile, VideoClipItem, now_unix, sanitize_key,
};
use crate::store::library_write_lock;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashStats {
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExcludeRange {
    pub start_secs: f64,
    pub end_secs: f64,
}

pub use crate::ffmpeg::probe_duration_secs;

fn normalize_tier(tier: &str) -> String {
    match tier.trim() {
        "keep" => "keep".to_string(),
        "sfw" => "sfw".to_string(),
        _ => "highlight".to_string(),
    }
}

fn to_rel_posix(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => path.to_string_lossy().to_string(),
    }
}

fn resolve_clip_abs(library_root: &Path, rel_path: &str) -> PathBuf {
    let p = PathBuf::from(rel_path);
    if p.is_absolute() {
        return p;
    }
    let primary = library_root.join(rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));
    if primary.is_file() {
        return primary;
    }
    let legacy = library_root
        .join(".library")
        .join(rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));
    if legacy.is_file() {
        return legacy;
    }
    primary
}

fn fmt_time_tag(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}h{m:02}m{s:02}s")
    } else {
        format!("{m:02}m{s:02}s")
    }
}

/// Cut a single clip `[start_secs, end_secs]` from `src_video` into `{原影片所在目录}/clips/{code}/`.
#[allow(clippy::too_many_arguments)]
pub fn create_video_clip(
    ff: &Ff,
    ctl: &JobCtl,
    library_root: &Path,
    code: &str,
    src_video: &Path,
    start_secs: f64,
    end_secs: f64,
    label: &str,
    tier: &str,
    target_actress: &str,
    accurate: bool,
) -> anyhow::Result<VideoClipItem> {
    if !src_video.is_file() {
        anyhow::bail!("原视频文件不存在: {}", src_video.display());
    }
    let start = start_secs.max(0.0);
    let dur = end_secs - start;
    if dur < 0.5 {
        anyhow::bail!("片段时长太短（需至少 0.5 秒）");
    }

    let code_upper = code.trim().to_ascii_uppercase();
    let code_dir_name = sanitize_key(&code_upper);
    let src_parent = src_video.parent().unwrap_or(library_root);
    let clips_dir = src_parent.join("clips").join(&code_dir_name);
    std::fs::create_dir_all(&clips_dir)?;

    let clip_id = format!(
        "clip_{}_{}",
        now_unix(),
        &uuid::Uuid::new_v4().to_string()[..6]
    );
    let time_tag = format!("{}-{}", fmt_time_tag(start), fmt_time_tag(end_secs));
    let label_part = if label.trim().is_empty() {
        String::new()
    } else {
        format!("_{}", sanitize_key(label.trim()))
    };
    let file_name = format!(
        "{code_dir_name}_{time_tag}{label_part}_{}.mp4",
        &clip_id[clip_id.len().saturating_sub(6)..]
    );
    let dst_path = clips_dir.join(&file_name);
    let rel_path = to_rel_posix(library_root, &dst_path);

    if let Err(e) = cut_segment(ff, src_video, start, end_secs, &dst_path, accurate, ctl) {
        let _ = std::fs::remove_file(&dst_path);
        if is_cancelled_error(&e) {
            return Err(e);
        }
        anyhow::bail!("ffmpeg 裁剪失败: {e:#}");
    }

    let size_bytes = std::fs::metadata(&dst_path).map(|m| m.len()).unwrap_or(0);
    if size_bytes == 0 {
        let _ = std::fs::remove_file(&dst_path);
        anyhow::bail!("生成的片段为空文件，请尝试开启「精准帧切」重试");
    }
    let real_dur = probe_duration_secs(&ff.ffprobe, &dst_path).unwrap_or(dur);

    let norm_tier = normalize_tier(tier);

    let item = VideoClipItem {
        id: clip_id,
        label: label.trim().to_string(),
        tier: norm_tier,
        target_actress: target_actress.trim().to_string(),
        start_secs: start,
        end_secs,
        duration_secs: real_dur,
        size_bytes,
        rel_path,
        accurate,
        created_at: now_unix(),
    };

    // Persist into .library/user.json
    let _lock = library_write_lock();
    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    let entry = data.videos.entry(code_upper).or_default();
    entry.clips.push(item.clone());
    data.updated_at = now_unix();
    atomic_write_json(&user_path, &data)?;

    Ok(item)
}

pub fn delete_video_clip(library_root: &Path, code: &str, clip_id: &str) -> anyhow::Result<()> {
    let code_upper = code.trim().to_ascii_uppercase();
    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    if let Some(entry) = data.videos.get_mut(&code_upper)
        && let Some(pos) = entry.clips.iter().position(|c| c.id == clip_id)
    {
        let removed = entry.clips.remove(pos);
        let file_path = resolve_clip_abs(library_root, &removed.rel_path);
        let _ = std::fs::remove_file(&file_path);
        if let Some(parent) = file_path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
        data.updated_at = now_unix();
        atomic_write_json(&user_path, &data)?;
    }
    Ok(())
}

pub fn reorder_video_clips(
    library_root: &Path,
    code: &str,
    ordered_ids: &[String],
) -> anyhow::Result<()> {
    let code_upper = code.trim().to_ascii_uppercase();
    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    if let Some(entry) = data.videos.get_mut(&code_upper) {
        let mut new_list = Vec::with_capacity(entry.clips.len());
        for id in ordered_ids {
            if let Some(item) = entry.clips.iter().find(|c| &c.id == id) {
                new_list.push(item.clone());
            }
        }
        // Append any clips not listed (safety)
        for item in &entry.clips {
            if !new_list.iter().any(|x| x.id == item.id) {
                new_list.push(item.clone());
            }
        }
        entry.clips = new_list;
        data.updated_at = now_unix();
        atomic_write_json(&user_path, &data)?;
    }
    Ok(())
}

pub fn set_clip_tier(
    library_root: &Path,
    code: &str,
    clip_id: &str,
    tier: &str,
) -> anyhow::Result<()> {
    let code_upper = code.trim().to_ascii_uppercase();
    let norm_tier = normalize_tier(tier);
    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    if let Some(entry) = data.videos.get_mut(&code_upper)
        && let Some(c) = entry.clips.iter_mut().find(|c| c.id == clip_id)
    {
        c.tier = norm_tier;
        data.updated_at = now_unix();
        atomic_write_json(&user_path, &data)?;
    }
    Ok(())
}

pub fn set_clip_target_actress(
    library_root: &Path,
    code: &str,
    clip_id: &str,
    target_actress: &str,
) -> anyhow::Result<()> {
    let code_upper = code.trim().to_ascii_uppercase();
    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    if let Some(entry) = data.videos.get_mut(&code_upper)
        && let Some(c) = entry.clips.iter_mut().find(|c| c.id == clip_id)
    {
        c.target_actress = target_actress.trim().to_string();
        data.updated_at = now_unix();
        atomic_write_json(&user_path, &data)?;
    }
    Ok(())
}

fn find_catalog_video(
    library_root: &Path,
    code_upper: &str,
) -> anyhow::Result<Option<CatalogVideoEntry>> {
    let lib = library_root.join(".library");
    let idx: ActressesIndex = load_json_or_default(&lib.join("actresses.json"))?;
    for name in idx.actresses.keys() {
        let key = sanitize_key(name);
        let af_path = lib.join("actors").join(format!("{key}.json"));
        let af: Option<ActorVideosFile> = load_or_else(&af_path, || None)?;
        if let Some(v) = af.and_then(|af| af.videos.get(code_upper).cloned()) {
            return Ok(Some(v));
        }
    }
    Ok(None)
}

/// Merge all clips of `src_code` assigned to `target_actress` into a standalone video under
/// `{library_root}/{target_actress}/{src_code}_{target_actress}.mp4` and register it as a
/// dedicated entry under `target_actress` in `.library/actors/{target_actress}.json`.
/// Never modifies or deletes the original multi-actress video file!
pub fn split_clips_to_actress(
    ff: &Ff,
    ctl: &JobCtl,
    library_root: &Path,
    src_code: &str,
    target_actress: &str,
    clear_source_clips: bool,
) -> anyhow::Result<String> {
    let code_upper = src_code.trim().to_ascii_uppercase();
    let target = target_actress.trim();
    if target.is_empty() {
        anyhow::bail!("请先指定目标演员名");
    }

    let user_path = crate::config::user_data_path(library_root);
    let data: UserDataFile = load_json_or_default(&user_path)?;
    let entry = data
        .videos
        .get(&code_upper)
        .ok_or_else(|| anyhow::anyhow!("未找到该影片的裁剪记录"))?;

    let selected: Vec<VideoClipItem> = entry
        .clips
        .iter()
        .filter(|c| c.target_actress.trim() == target)
        .cloned()
        .collect();
    if selected.is_empty() {
        anyhow::bail!("没有分配给「{target}」的片段");
    }

    let mut clip_paths: Vec<PathBuf> = Vec::new();
    for c in &selected {
        let p = resolve_clip_abs(library_root, &c.rel_path);
        if !p.is_file() {
            anyhow::bail!("片段文件丢失: {}", c.rel_path);
        }
        clip_paths.push(p);
    }

    let target_key = sanitize_key(target);
    let code_key = sanitize_key(&code_upper);
    let dst_dir = library_root.join(&target_key);
    std::fs::create_dir_all(&dst_dir)?;

    let out_filename = format!("{code_key}_{target_key}.mp4");
    let out_path = dst_dir.join(&out_filename);

    let expected: f64 = selected.iter().map(|c| c.duration_secs).sum();
    concat_files(ff, &clip_paths, &out_path, expected, true, ctl).map_err(|e| {
        if is_cancelled_error(&e) {
            e
        } else {
            anyhow::anyhow!("ffmpeg 拆出合并失败: {e:#}")
        }
    })?;

    let size_bytes = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    let duration_secs = probe_duration_secs(&ff.ffprobe, &out_path)
        .unwrap_or_else(|| selected.iter().map(|c| c.duration_secs).sum());
    if size_bytes == 0 || duration_secs <= 0.0 {
        let _ = std::fs::remove_file(&out_path);
        anyhow::bail!("拆出成品校验失败");
    }

    // Re-read user data under the write lock: it may have changed during the render.
    let _lock = library_write_lock();
    let mut data: UserDataFile = load_json_or_default(&user_path)?;

    // Create / update standalone catalog entry under `target`
    let now = now_unix();
    let new_code = format!("{code_upper}-{target_key}");
    let new_code_key = new_code.to_ascii_uppercase();
    let orig = find_catalog_video(library_root, &code_upper)?;

    let new_video = match orig {
        Some(mut o) => {
            o.code = new_code.clone();
            o.filename = out_filename.clone();
            o.title = format!("[{target} 拆出] {}", o.title);
            o.actress = target.to_string();
            o.credited_as = target.to_string();
            o.duration_secs = duration_secs;
            o.size_bytes = size_bytes;
            o.downloaded_at = now;
            o
        }
        None => CatalogVideoEntry {
            code: new_code.clone(),
            filename: out_filename.clone(),
            downloaded_from: String::new(),
            title: format!("[{target} 拆出] {code_upper}"),
            jp_title: String::new(),
            titles: BTreeMap::new(),
            actress: target.to_string(),
            credited_as: target.to_string(),
            cover: String::new(),
            covers: BTreeMap::new(),
            urls: BTreeMap::new(),
            m3u8_url: String::new(),
            release_date: String::new(),
            genres: Vec::new(),
            series: String::new(),
            maker: String::new(),
            director: String::new(),
            label: String::new(),
            duration_secs,
            size_bytes,
            downloaded_at: now,
        },
    };

    let lib = library_root.join(".library");
    let dst_af_path = lib.join("actors").join(format!("{target_key}.json"));
    let mut dst_af: ActorVideosFile = load_or_else(&dst_af_path, || ActorVideosFile {
        actress: target.to_string(),
        updated_at: now,
        videos: BTreeMap::new(),
    })?;
    dst_af.actress = target.to_string();
    dst_af.videos.insert(new_code_key.clone(), new_video);
    dst_af.updated_at = now;
    atomic_write_json(&dst_af_path, &dst_af)?;

    let idx_path = lib.join("actresses.json");
    let mut idx: ActressesIndex = load_json_or_default(&idx_path)?;
    let actor_entry = idx
        .actresses
        .entry(target.to_string())
        .or_insert_with(|| ActressEntry {
            name: target.to_string(),
            jp_name: String::new(),
            aliases: Vec::new(),
            avatar: String::new(),
            height: String::new(),
            measurements: String::new(),
            birthday: String::new(),
            urls: BTreeMap::new(),
            videos_file: format!("actors/{target_key}.json"),
            video_count: 0,
            updated_at: now,
        });
    actor_entry.video_count = dst_af.videos.len();
    actor_entry.updated_at = now;
    idx.updated_at = now;
    atomic_write_json(&idx_path, &idx)?;

    // Record trimmed + split_from on the new split video in user.json
    let new_u = data.videos.entry(new_code_key).or_default();
    new_u.trimmed = true;
    new_u.watched = true;
    new_u.trimmed_at = now;
    new_u.trimmed_duration_secs = duration_secs;
    new_u.trimmed_size_bytes = size_bytes;
    new_u.split_from = code_upper.clone();

    // Optionally clean up the split clips from the source multi-actress video
    if clear_source_clips && let Some(src_u) = data.videos.get_mut(&code_upper) {
        let mut dirs_to_clean = Vec::new();
        let mut remaining = Vec::new();
        for c in src_u.clips.drain(..) {
            if c.target_actress.trim() == target {
                let p = resolve_clip_abs(library_root, &c.rel_path);
                if let Some(parent) = p.parent() {
                    dirs_to_clean.push(parent.to_path_buf());
                }
                let _ = std::fs::remove_file(p);
            } else {
                remaining.push(c);
            }
        }
        src_u.clips = remaining;
        for d in dirs_to_clean {
            let _ = std::fs::remove_dir(&d);
            if let Some(grand) = d.parent()
                && grand.file_name().and_then(|s| s.to_str()) == Some("clips")
            {
                let _ = std::fs::remove_dir(grand);
            }
        }
    }

    data.updated_at = now;
    atomic_write_json(&user_path, &data)?;

    Ok(new_code)
}

/// Merge clips of `code` in order into `{code}_合并预览.mp4`.
/// `tier_filter`: `Some("highlight" | "keep" | "sfw")` merges only that tier; `None` merges all clips.
pub fn merge_video_clips(
    ff: &Ff,
    ctl: &JobCtl,
    library_root: &Path,
    code: &str,
    tier_filter: Option<&str>,
) -> anyhow::Result<(String, f64, u64)> {
    let code_upper = code.trim().to_ascii_uppercase();
    let user_path = crate::config::user_data_path(library_root);
    let data: UserDataFile = load_json_or_default(&user_path)?;
    let entry = data
        .videos
        .get(&code_upper)
        .ok_or_else(|| anyhow::anyhow!("未找到该影片的裁剪记录"))?;
    let selected: Vec<&VideoClipItem> = entry
        .clips
        .iter()
        .filter(|c| match tier_filter {
            Some("highlight") => c.tier == "highlight" || c.tier.is_empty(),
            Some("keep") => c.tier == "keep",
            Some("sfw") => c.tier == "sfw",
            _ => true,
        })
        .collect();
    if selected.is_empty() {
        anyhow::bail!("没有符合条件的裁剪片段可合并");
    }

    let mut clip_paths: Vec<PathBuf> = Vec::new();
    for c in &selected {
        let p = resolve_clip_abs(library_root, &c.rel_path);
        if !p.is_file() {
            anyhow::bail!("片段文件丢失: {}", c.rel_path);
        }
        clip_paths.push(p);
    }

    let code_dir_name = sanitize_key(&code_upper);
    let clips_dir = clip_paths[0]
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| library_root.join("clips").join(&code_dir_name));
    std::fs::create_dir_all(&clips_dir)?;

    let merged_path = clips_dir.join(format!("{code_dir_name}_合并预览.mp4"));
    let merged_rel = to_rel_posix(library_root, &merged_path);

    let expected: f64 = selected.iter().map(|c| c.duration_secs).sum();
    concat_files(ff, &clip_paths, &merged_path, expected, true, ctl).map_err(|e| {
        if is_cancelled_error(&e) {
            e
        } else {
            anyhow::anyhow!("ffmpeg 合并失败: {e:#}")
        }
    })?;

    let size_bytes = std::fs::metadata(&merged_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let duration_secs = probe_duration_secs(&ff.ffprobe, &merged_path)
        .unwrap_or_else(|| selected.iter().map(|c| c.duration_secs).sum());
    if size_bytes == 0 || duration_secs <= 0.0 {
        let _ = std::fs::remove_file(&merged_path);
        anyhow::bail!("合并成品校验失败（文件为空或时长异常）");
    }

    let merged_tier = match tier_filter {
        Some("highlight") => "highlight".to_string(),
        Some("keep") => "keep".to_string(),
        Some("sfw") => "sfw".to_string(),
        _ => "all".to_string(),
    };
    let _lock = library_write_lock();
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    if let Some(e) = data.videos.get_mut(&code_upper) {
        e.merged_preview_rel = merged_rel.clone();
        e.merged_preview_tier = merged_tier;
        e.merged_preview_duration = duration_secs;
        e.merged_preview_size = size_bytes;
    }
    data.updated_at = now_unix();
    atomic_write_json(&user_path, &data)?;

    Ok((merged_rel, duration_secs, size_bytes))
}

/// Remove the specified `exclude_ranges` from `src_video` by computing the kept complement
/// segments, cutting each losslessly (or accurately), and concatenating into `{code}_合并预览.mp4`.
pub fn cut_exclude_ranges(
    ff: &Ff,
    ctl: &JobCtl,
    library_root: &Path,
    code: &str,
    src_video: &Path,
    exclude_ranges: &[ExcludeRange],
    accurate: bool,
) -> anyhow::Result<(String, f64, u64)> {
    if !src_video.is_file() {
        anyhow::bail!("原视频文件不存在: {}", src_video.display());
    }
    if exclude_ranges.is_empty() {
        anyhow::bail!("请至少标记一个要剔除的区间");
    }
    let total_dur = probe_duration_secs(&ff.ffprobe, src_video)
        .ok_or_else(|| anyhow::anyhow!("无法读取原视频总时长，请检查 FFmpeg/FFprobe 配置"))?;

    // Sort and merge overlapping exclude intervals
    let mut sorted: Vec<(f64, f64)> = exclude_ranges
        .iter()
        .filter_map(|r| {
            let s = r.start_secs.clamp(0.0, total_dur);
            let e = r.end_secs.clamp(0.0, total_dur);
            if e - s >= 0.5 { Some((s, e)) } else { None }
        })
        .collect();
    if sorted.is_empty() {
        anyhow::bail!("有效的剔除区间为空");
    }
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut merged_ex: Vec<(f64, f64)> = Vec::new();
    for (s, e) in sorted {
        if let Some(last) = merged_ex.last_mut()
            && s <= last.1 + 0.2
        {
            last.1 = last.1.max(e);
            continue;
        }
        merged_ex.push((s, e));
    }

    // Compute complement (kept) segments
    let mut keep_segs: Vec<(f64, f64)> = Vec::new();
    let mut cursor = 0.0;
    for (ex_s, ex_e) in merged_ex {
        if ex_s - cursor >= 0.5 {
            keep_segs.push((cursor, ex_s));
        }
        cursor = cursor.max(ex_e);
    }
    if total_dur - cursor >= 0.5 {
        keep_segs.push((cursor, total_dur));
    }
    if keep_segs.is_empty() {
        anyhow::bail!("剔除区间覆盖了整部影片，没有剩余画面可保留");
    }

    let code_upper = code.trim().to_ascii_uppercase();
    let code_dir_name = sanitize_key(&code_upper);
    let src_parent = src_video.parent().unwrap_or(library_root);
    let clips_dir = src_parent.join("clips").join(&code_dir_name);
    std::fs::create_dir_all(&clips_dir)?;

    let merged_path = clips_dir.join(format!("{code_dir_name}_合并预览.mp4"));
    let merged_rel = to_rel_posix(library_root, &merged_path);
    let tmp_dir = clips_dir.join(format!("_exclude_tmp_{}", now_unix()));
    let (duration_secs, size_bytes) = render_ranges(
        ff,
        src_video,
        &keep_segs,
        &merged_path,
        &tmp_dir,
        accurate,
        ctl,
    )?;

    let _lock = library_write_lock();
    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    let entry = data.videos.entry(code_upper).or_default();
    entry.merged_preview_rel = merged_rel.clone();
    entry.merged_preview_tier = "exclude".to_string();
    entry.merged_preview_duration = duration_secs;
    entry.merged_preview_size = size_bytes;
    data.updated_at = now_unix();
    atomic_write_json(&user_path, &data)?;

    Ok((merged_rel, duration_secs, size_bytes))
}

/// Render an arbitrary list of `(start_secs, end_secs)` ranges from `src_video` into
/// `{原影片目录}/clips/{code}/{code}_合并预览.mp4` in one lossless (or accurate) pass.
/// When `replace_original` is true, atomically replaces `src_video` in-place and deletes
/// the old original + preview so no duplicate copy is kept on disk.
#[allow(clippy::too_many_arguments)]
pub fn render_ranges_preview(
    ff: &Ff,
    ctl: &JobCtl,
    library_root: &Path,
    code: &str,
    src_video: &Path,
    ranges: &[ExcludeRange],
    tier_label: &str,
    accurate: bool,
    replace_original: bool,
) -> anyhow::Result<(String, f64, u64)> {
    if !src_video.is_file() {
        anyhow::bail!("原视频文件不存在: {}", src_video.display());
    }
    let valid: Vec<(f64, f64)> = ranges
        .iter()
        .filter_map(|r| {
            let s = r.start_secs.max(0.0);
            let e = r.end_secs.max(s);
            if e - s >= 0.5 { Some((s, e)) } else { None }
        })
        .collect();
    if valid.is_empty() {
        anyhow::bail!("没有有效的区间可供导出（每段需至少 0.5 秒）");
    }

    let code_upper = code.trim().to_ascii_uppercase();
    let code_dir_name = sanitize_key(&code_upper);
    let src_parent = src_video.parent().unwrap_or(library_root);
    let clips_dir = src_parent.join("clips").join(&code_dir_name);
    std::fs::create_dir_all(&clips_dir)?;

    let merged_path = clips_dir.join(format!("{code_dir_name}_合并预览.mp4"));
    let merged_rel = to_rel_posix(library_root, &merged_path);
    let tmp_dir = clips_dir.join(format!("_render_tmp_{}", now_unix()));
    let (duration_secs, size_bytes) =
        render_ranges(ff, src_video, &valid, &merged_path, &tmp_dir, accurate, ctl)?;

    let _lock = library_write_lock();
    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;

    if replace_original {
        // Atomically replace src_video in-place so we never keep two huge copies on disk
        let orig_parent = src_video
            .parent()
            .ok_or_else(|| anyhow::anyhow!("无法确定原片所在目录"))?;
        let swap_tmp = orig_parent.join(format!(".pianku_swap_{}.mp4", now_unix()));
        if std::fs::rename(&merged_path, &swap_tmp).is_err() {
            std::fs::copy(&merged_path, &swap_tmp)?;
            let _ = std::fs::remove_file(&merged_path);
        }
        // Remove old original & move new trimmed file into exact original path
        if src_video.is_file() {
            std::fs::remove_file(src_video)?;
        }
        std::fs::rename(&swap_tmp, src_video)?;

        // Clean up empty clips/{code} and clips directories if nothing else is inside
        let _ = std::fs::remove_dir(&clips_dir);
        if let Some(grand) = clips_dir.parent()
            && grand.file_name().and_then(|s| s.to_str()) == Some("clips")
        {
            let _ = std::fs::remove_dir(grand);
        }

        // Helper: map an old timestamp `t` onto the new concatenated timeline of `valid` kept ranges
        let map_time = |t: f64| -> f64 {
            let mut acc = 0.0;
            for &(s, e) in &valid {
                if t <= s {
                    return acc;
                }
                if t >= e {
                    acc += e - s;
                } else {
                    return acc + (t - s);
                }
            }
            acc
        };

        let entry = data.videos.entry(code_upper.clone()).or_default();
        // If there was a previous preview file at a different path, remove it too
        if !entry.merged_preview_rel.is_empty() {
            let old_preview = resolve_clip_abs(library_root, &entry.merged_preview_rel);
            let _ = std::fs::remove_file(old_preview);
        }
        entry.merged_preview_rel.clear();
        entry.merged_preview_tier.clear();
        entry.merged_preview_duration = 0.0;
        entry.merged_preview_size = 0;
        entry.trimmed = true;
        entry.trimmed_at = now_unix();
        entry.trimmed_duration_secs = duration_secs;
        entry.trimmed_size_bytes = size_bytes;
        entry.playback_pos_secs = 0.0;

        if tier_label == "exclude" {
            // Drop boring segments and remap remaining segments' timestamps to the new timeline
            let mut remapped = Vec::new();
            for mut seg in entry.segments.drain(..) {
                if seg.tier == "boring" {
                    continue;
                }
                let ns = map_time(seg.start_secs);
                let ne = map_time(seg.end_secs);
                if ne - ns >= 0.5 {
                    seg.start_secs = (ns * 100.0).round() / 100.0;
                    seg.end_secs = (ne * 100.0).round() / 100.0;
                    remapped.push(seg);
                }
            }
            entry.segments = remapped;
        } else {
            entry.segments.clear();
        }

        data.updated_at = now_unix();
        atomic_write_json(&user_path, &data)?;

        let meta_path = library_root.join(".library").join("library.json");
        let mut meta: LibraryMetaFile = load_json_or_default(&meta_path)?;
        if meta.custom_paths.remove(&code_upper).is_some() {
            meta.updated_at = now_unix();
            let _ = atomic_write_json(&meta_path, &meta);
        }

        return Ok((String::new(), duration_secs, size_bytes));
    }

    let entry = data.videos.entry(code_upper).or_default();
    entry.merged_preview_rel = merged_rel.clone();
    entry.merged_preview_tier = tier_label.to_string();
    entry.merged_preview_duration = duration_secs;
    entry.merged_preview_size = size_bytes;
    data.updated_at = now_unix();
    atomic_write_json(&user_path, &data)?;

    Ok((merged_rel, duration_secs, size_bytes))
}

/// Extract selected ranges into a standalone clip file under `{src_parent}/clips/{code}/`
/// AND simultaneously remove those exact ranges from `src_video` in-place so zero video
/// frames are duplicated on disk.
#[allow(clippy::too_many_arguments)]
pub fn extract_ranges_and_cut_from_original(
    ff: &Ff,
    ctl: &JobCtl,
    library_root: &Path,
    code: &str,
    src_video: &Path,
    ranges: &[ExcludeRange],
    tier_label: &str,
    extracted_tiers: &[String],
    accurate: bool,
) -> anyhow::Result<VideoClipItem> {
    if !src_video.is_file() {
        anyhow::bail!("原视频文件不存在: {}", src_video.display());
    }
    let total_dur = probe_duration_secs(&ff.ffprobe, src_video)
        .ok_or_else(|| anyhow::anyhow!("无法读取原视频时长"))?;

    // Normalize & merge extracted ranges
    let mut sorted: Vec<(f64, f64)> = ranges
        .iter()
        .filter_map(|r| {
            let s = r.start_secs.clamp(0.0, total_dur);
            let e = r.end_secs.clamp(s, total_dur);
            if e - s >= 0.5 { Some((s, e)) } else { None }
        })
        .collect();
    if sorted.is_empty() {
        anyhow::bail!("没有有效的区间可供剪出（每段需至少 0.5 秒）");
    }
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut ext_valid: Vec<(f64, f64)> = Vec::new();
    for (s, e) in sorted {
        if let Some(last) = ext_valid.last_mut()
            && s <= last.1 + 0.05
        {
            last.1 = last.1.max(e);
            continue;
        }
        ext_valid.push((s, e));
    }

    // Compute remaining ranges for the original file
    let mut remain_valid: Vec<(f64, f64)> = Vec::new();
    let mut cursor = 0.0;
    for &(s, e) in &ext_valid {
        if s - cursor >= 0.5 {
            remain_valid.push((cursor, s));
        }
        cursor = cursor.max(e);
    }
    if total_dur - cursor >= 0.5 {
        remain_valid.push((cursor, total_dur));
    }
    if remain_valid.is_empty() {
        anyhow::bail!("所选区间已覆盖整部影片，原片没有剩余画面，请勾选「直接替换原片」导出");
    }

    let code_upper = code.trim().to_ascii_uppercase();
    let code_dir_name = sanitize_key(&code_upper);
    let src_parent = src_video.parent().unwrap_or(library_root);
    let clips_dir = src_parent.join("clips").join(&code_dir_name);
    std::fs::create_dir_all(&clips_dir)?;

    let ts = now_unix();
    let tier_cn = match tier_label {
        "highlight" => "精华",
        "keep" => "非精华",
        "sfw" => "纯素",
        _ => "剪出合集",
    };
    let clip_id = format!("cut_{ts}");
    let ext_path = clips_dir.join(format!("{code_dir_name}_{tier_cn}_{ts}.mp4"));
    let ext_tmp = clips_dir.join(format!("_ext_tmp_{ts}"));
    // Progress split by how much video each pass renders.
    let ext_total: f64 = ext_valid.iter().map(|(s, e)| e - s).sum();
    let ext_share = (ext_total / total_dur).clamp(0.05, 0.95);
    let (ext_dur, ext_size) = render_ranges(
        ff,
        src_video,
        &ext_valid,
        &ext_path,
        &ext_tmp,
        accurate,
        &ctl.scaled(0.0, ext_share),
    )?;

    // Now render the remaining part of the original file
    let rem_swap = src_parent.join(format!(".pianku_rem_{ts}.mp4"));
    let rem_tmp = clips_dir.join(format!("_rem_tmp_{ts}"));
    let (rem_dur, rem_size) = match render_ranges(
        ff,
        src_video,
        &remain_valid,
        &rem_swap,
        &rem_tmp,
        accurate,
        &ctl.scaled(ext_share, 1.0 - ext_share),
    ) {
        Ok(res) => res,
        Err(e) => {
            // Roll back extracted file so disk stays clean
            let _ = std::fs::remove_file(&ext_path);
            let _ = std::fs::remove_file(&rem_swap);
            return Err(e);
        }
    };

    let _lock = library_write_lock();
    // Both files verified! Atomically swap original video with the remaining video
    if src_video.is_file() {
        std::fs::remove_file(src_video)?;
    }
    std::fs::rename(&rem_swap, src_video)?;

    // Helper: map old timestamps onto the new remaining timeline
    let map_time = |t: f64| -> f64 {
        let mut acc = 0.0;
        for &(s, e) in &remain_valid {
            if t <= s {
                return acc;
            }
            if t >= e {
                acc += e - s;
            } else {
                return acc + (t - s);
            }
        }
        acc
    };

    let item = VideoClipItem {
        id: clip_id,
        label: format!("{tier_cn}（已从原片剪出）"),
        tier: normalize_tier(tier_label),
        target_actress: String::new(),
        start_secs: ext_valid.first().map(|x| x.0).unwrap_or(0.0),
        end_secs: ext_valid.last().map(|x| x.1).unwrap_or(ext_dur),
        duration_secs: ext_dur,
        size_bytes: ext_size,
        rel_path: to_rel_posix(library_root, &ext_path),
        accurate,
        created_at: ts,
    };

    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    let entry = data.videos.entry(code_upper.clone()).or_default();
    if !entry.merged_preview_rel.is_empty() {
        let old_preview = resolve_clip_abs(library_root, &entry.merged_preview_rel);
        let _ = std::fs::remove_file(old_preview);
        entry.merged_preview_rel.clear();
        entry.merged_preview_tier.clear();
        entry.merged_preview_duration = 0.0;
        entry.merged_preview_size = 0;
    }
    entry.clips.push(item.clone());
    entry.trimmed = true;
    entry.trimmed_at = ts;
    entry.trimmed_duration_secs = rem_dur;
    entry.trimmed_size_bytes = rem_size;
    entry.playback_pos_secs = 0.0;

    // Remove extracted tiers' segments & remap remaining segments to the new timeline
    let mut remapped = Vec::new();
    for mut seg in entry.segments.drain(..) {
        if extracted_tiers.iter().any(|t| t == &seg.tier) {
            continue;
        }
        let ns = map_time(seg.start_secs);
        let ne = map_time(seg.end_secs);
        if ne - ns >= 0.5 {
            seg.start_secs = (ns * 100.0).round() / 100.0;
            seg.end_secs = (ne * 100.0).round() / 100.0;
            remapped.push(seg);
        }
    }
    entry.segments = remapped;

    data.updated_at = ts;
    atomic_write_json(&user_path, &data)?;

    let meta_path = library_root.join(".library").join("library.json");
    let mut meta: LibraryMetaFile = load_json_or_default(&meta_path)?;
    if meta.custom_paths.remove(&code_upper).is_some() {
        meta.updated_at = ts;
        let _ = atomic_write_json(&meta_path, &meta);
    }

    Ok(item)
}

/// Promote `_merged_preview.mp4` to become the main video file of `code`.
/// - `delete_original`: if true, either moves original to `.library/trash/` (when `use_trash`) or permanently deletes it.
/// - `delete_original == false`: keeps original renamed as `{stem}_原片.{ext}` alongside the new trimmed main file.
/// - `clear_clips`: removes individual clip files and clears the clips list.
pub fn apply_merged_as_main(
    library_root: &Path,
    code: &str,
    orig_video_path: &Path,
    delete_original: bool,
    use_trash: bool,
    clear_clips: bool,
) -> anyhow::Result<()> {
    let code_upper = code.trim().to_ascii_uppercase();
    let user_path = crate::config::user_data_path(library_root);
    let mut data: UserDataFile = load_json_or_default(&user_path)?;
    let entry = data
        .videos
        .get(&code_upper)
        .ok_or_else(|| anyhow::anyhow!("未找到影片记录"))?;

    if entry.merged_preview_rel.is_empty() {
        anyhow::bail!("请先点击「一键合并片段」生成合并成品");
    }
    let merged_path = resolve_clip_abs(library_root, &entry.merged_preview_rel);
    if !merged_path.is_file() {
        anyhow::bail!("合并成品文件不存在，请重新合并");
    }

    let merged_dur = entry.merged_preview_duration;
    let merged_size = std::fs::metadata(&merged_path)
        .map(|m| m.len())
        .unwrap_or(entry.merged_preview_size);

    let orig_parent = orig_video_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("无法确定原片所在目录"))?;
    let orig_fname = orig_video_path
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("无法确定原片文件名"))?;

    // Step 1: Move merged file next to original as a temporary file on the same drive
    let swap_tmp = orig_parent.join(format!(".pianku_swap_{}.mp4", now_unix()));
    if std::fs::rename(&merged_path, &swap_tmp).is_err() {
        std::fs::copy(&merged_path, &swap_tmp)?;
        let _ = std::fs::remove_file(&merged_path);
    }

    // Step 2: Handle original file safely
    if orig_video_path.is_file() {
        if delete_original {
            if use_trash {
                let trash_dir = library_root.join(".library").join("trash");
                std::fs::create_dir_all(&trash_dir)?;
                let trash_name = format!(
                    "{}_{}_{}",
                    sanitize_key(&code_upper),
                    now_unix(),
                    orig_fname.to_string_lossy()
                );
                let trash_dst = trash_dir.join(trash_name);
                if std::fs::rename(orig_video_path, &trash_dst).is_err() {
                    std::fs::copy(orig_video_path, &trash_dst)?;
                    std::fs::remove_file(orig_video_path)?;
                }
            } else {
                std::fs::remove_file(orig_video_path)?;
            }
        } else {
            let stem = orig_video_path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| code_upper.clone());
            let ext = orig_video_path
                .extension()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "mp4".to_string());
            let backup = orig_parent.join(format!("{stem}_原片.{ext}"));
            if !backup.exists() {
                let _ = std::fs::rename(orig_video_path, &backup);
            }
        }
    }

    // Step 3: Put merged file at the exact original path (preserves folder & filename!)
    std::fs::rename(&swap_tmp, orig_video_path)?;

    // Step 4: Clean up clips if requested & mark as trimmed in user.json
    if let Some(e) = data.videos.get_mut(&code_upper) {
        if clear_clips {
            let target_tier = e.merged_preview_tier.clone();
            let filter_specific = matches!(target_tier.as_str(), "highlight" | "keep" | "sfw");
            let mut dirs_to_clean = Vec::new();
            let mut remaining = Vec::new();
            for c in e.clips.drain(..) {
                let c_tier = if c.tier.is_empty() {
                    "highlight"
                } else {
                    c.tier.as_str()
                };
                if filter_specific && c_tier != target_tier.as_str() {
                    remaining.push(c);
                    continue;
                }
                let p = resolve_clip_abs(library_root, &c.rel_path);
                if let Some(parent) = p.parent() {
                    dirs_to_clean.push(parent.to_path_buf());
                }
                let _ = std::fs::remove_file(p);
            }
            e.clips = remaining;
            for d in dirs_to_clean {
                let _ = std::fs::remove_dir(&d);
                if let Some(grand) = d.parent()
                    && grand.file_name().and_then(|s| s.to_str()) == Some("clips")
                {
                    let _ = std::fs::remove_dir(grand);
                }
            }
        }
        e.merged_preview_rel.clear();
        e.merged_preview_tier.clear();
        e.merged_preview_duration = 0.0;
        e.merged_preview_size = 0;
        e.trimmed = true;
        e.watched = true;
        e.trimmed_at = now_unix();
        e.trimmed_duration_secs = merged_dur;
        e.trimmed_size_bytes = merged_size;
        e.playback_pos_secs = 0.0;
    }
    data.updated_at = now_unix();
    atomic_write_json(&user_path, &data)?;

    // Ensure custom_paths isn't stale
    let meta_path = library_root.join(".library").join("library.json");
    let mut meta: LibraryMetaFile = load_json_or_default(&meta_path)?;
    if meta.custom_paths.remove(&code_upper).is_some() {
        meta.updated_at = now_unix();
        let _ = atomic_write_json(&meta_path, &meta);
    }

    Ok(())
}

pub fn get_trash_stats(library_root: &Path) -> TrashStats {
    let trash_dir = library_root.join(".library").join("trash");
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;
    if let Ok(entries) = std::fs::read_dir(&trash_dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                file_count += 1;
                total_bytes += meta.len();
            }
        }
    }
    TrashStats {
        file_count,
        total_bytes,
    }
}

pub fn empty_trash(library_root: &Path) -> anyhow::Result<usize> {
    let trash_dir = library_root.join(".library").join("trash");
    let mut removed = 0usize;
    if let Ok(entries) = std::fs::read_dir(&trash_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}
