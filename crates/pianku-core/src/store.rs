use crate::jsonio::{
    atomic_write as atomic_write_json, load_for_display, load_or_default as load_json_or_default,
    load_or_else,
};
use crate::media::MediaRegistry;
use crate::model::{
    ActorVideosFile, ActressEntry, ActressesIndex, CatalogVideoEntry, CloudVideoInfo,
    LibraryMetaFile, OverridesFile, UserActressMeta, UserDataFile, UserVideoMeta, VideoOverride,
    VideoSegmentMark, now_unix, sanitize_key,
};
use crate::scanner::{FileIndex, resolve_video_path};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

static LIBRARY_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Serialises every read-modify-write of the `.library` JSON files in this process.
/// Hold it only around the load → modify → save step, never across a long render, and
/// never re-enter it (it is not reentrant).
pub fn library_write_lock() -> std::sync::MutexGuard<'static, ()> {
    LIBRARY_WRITE.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryVideoItem {
    pub code: String,
    pub filename: String,
    pub downloaded_from: String,
    pub title: String,
    pub jp_title: String,
    pub titles: BTreeMap<String, String>,
    pub actress: String,
    pub credited_as: String,
    pub cover: String,
    pub covers: BTreeMap<String, String>,
    pub urls: BTreeMap<String, String>,
    pub release_date: String,
    pub genres: Vec<String>,
    pub series: String,
    pub maker: String,
    pub director: String,
    pub label: String,
    pub duration_secs: f64,
    pub size_bytes: u64,
    pub orig_duration_secs: f64,
    pub orig_size_bytes: u64,
    pub downloaded_at: u64,
    /// "available" | "missing" (true if playable via local disk OR Google Drive cloud)
    pub file_status: String,
    /// "local" | "cloud" | "both" | "missing"
    pub storage_mode: String,
    pub file_path: Option<String>,
    pub user: UserVideoMeta,
    pub has_override: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryActressItem {
    pub name: String,
    pub jp_name: String,
    pub aliases: Vec<String>,
    pub avatar: String,
    pub height: String,
    pub measurements: String,
    pub birthday: String,
    pub urls: BTreeMap<String, String>,
    pub video_count: usize,
    pub available_count: usize,
    pub updated_at: u64,
    pub user: UserActressMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibrarySnapshot {
    pub library_root: Option<String>,
    pub library_valid: bool,
    pub has_metadata: bool,
    pub media_base_url: String,
    pub media_token: String,
    pub recent_libraries: Vec<String>,
    pub last_exported_at: u64,
    #[serde(default)]
    pub library_used_bytes: u64,
    #[serde(default)]
    pub disk_total_bytes: u64,
    #[serde(default)]
    pub disk_free_bytes: u64,
    pub videos: Vec<LibraryVideoItem>,
    pub actresses: Vec<LibraryActressItem>,
    /// Library files that could not be read/parsed. Shown to the user; while any are
    /// present, writes to those files are refused instead of overwriting them.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct VideoUserMetaPatch {
    pub favorite: Option<bool>,
    pub rating: Option<u8>,
    pub watched: Option<bool>,
    pub playback_pos_secs: Option<f64>,
    pub tags: Option<Vec<String>>,
    pub note: Option<String>,
    pub co_actresses: Option<Vec<String>>,
    pub segments: Option<Vec<VideoSegmentMark>>,
    pub finalized: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ActressUserMetaPatch {
    pub favorite: Option<bool>,
    pub rating: Option<u8>,
    pub tags: Option<Vec<String>>,
    pub note: Option<String>,
    pub collection_status: Option<String>,
    pub solo_completed: Option<bool>,
    pub collab_completed: Option<bool>,
    pub collected_until: Option<String>,
    pub missing_count: Option<u32>,
    pub missing_codes: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct VideoMetaPatch {
    pub title: Option<String>,
    pub jp_title: Option<String>,
    pub actress: Option<String>,
    pub release_date: Option<String>,
    pub genres: Option<Vec<String>>,
    pub series: Option<String>,
    pub maker: Option<String>,
    pub director: Option<String>,
    pub label: Option<String>,
    pub cover: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ActressProfilePatch {
    pub jp_name: Option<String>,
    pub aliases: Option<Vec<String>>,
    pub height: Option<String>,
    pub measurements: Option<String>,
    pub birthday: Option<String>,
    pub urls: Option<BTreeMap<String, String>>,
}

fn lib_dir(root: &Path) -> PathBuf {
    root.join(".library")
}

/// Return this library's stable id, generating one the first time.
///
/// Stored in its own file `.library/library-id` (not in `library.json`) because older
/// TunnelDL builds rewrite `library.json` with a struct that would drop unknown fields;
/// losing the id would orphan the keychain credentials keyed by it.
pub fn ensure_library_id(root: &Path) -> anyhow::Result<String> {
    use anyhow::Context;
    let path = lib_dir(root).join("library-id");
    match std::fs::read_to_string(&path) {
        Ok(raw) => {
            let id = raw.trim().to_string();
            if id.is_empty() {
                anyhow::bail!("{} 是空文件，请删除后重试", path.display());
            }
            return Ok(id);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(e).with_context(|| format!("无法读取 {}", path.display()));
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    std::fs::create_dir_all(lib_dir(root))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format!("{id}\n"))?;
    std::fs::rename(&tmp, &path)?;
    Ok(id)
}

fn empty_actor_file(actress_name: &str) -> ActorVideosFile {
    ActorVideosFile {
        actress: actress_name.to_string(),
        updated_at: now_unix(),
        videos: BTreeMap::new(),
    }
}

fn actor_file_path(root: &Path, actress_name: &str) -> PathBuf {
    let key = sanitize_key(actress_name);
    lib_dir(root).join("actors").join(format!("{key}.json"))
}

/// Load an actor file for a read-modify-write cycle (errors abort before any write).
fn load_actor_file(root: &Path, actress_name: &str) -> anyhow::Result<ActorVideosFile> {
    load_or_else(&actor_file_path(root, actress_name), || {
        empty_actor_file(actress_name)
    })
}

/// Load an actor file for read-only display; failures are collected into `warnings`.
fn load_actor_file_for_display(
    root: &Path,
    actress_name: &str,
    warnings: &mut Vec<String>,
) -> ActorVideosFile {
    match load_actor_file(root, actress_name) {
        Ok(af) => af,
        Err(e) => {
            let msg = format!("{e:#}");
            crate::logger::log_error("library", &msg);
            warnings.push(msg);
            empty_actor_file(actress_name)
        }
    }
}

fn apply_override(v: &mut CatalogVideoEntry, ov: &VideoOverride) {
    if let Some(ref s) = ov.title {
        v.title = s.clone();
    }
    if let Some(ref s) = ov.jp_title {
        v.jp_title = s.clone();
    }
    if let Some(ref s) = ov.release_date {
        v.release_date = s.clone();
    }
    if let Some(ref g) = ov.genres {
        v.genres = g.clone();
    }
    if let Some(ref s) = ov.series {
        v.series = s.clone();
    }
    if let Some(ref s) = ov.maker {
        v.maker = s.clone();
    }
    if let Some(ref s) = ov.director {
        v.director = s.clone();
    }
    if let Some(ref s) = ov.label {
        v.label = s.clone();
    }
    if let Some(ref s) = ov.cover {
        v.cover = s.clone();
    }
}

/// Compute `(library_used_bytes, disk_total_bytes, disk_free_bytes)` for `root`,
/// skipping top-level `ignored_dirs` (while counting `.library/`, `clips/`, and video files).
fn compute_library_storage(root: &Path, ignored_dirs: &[String]) -> (u64, u64, u64) {
    let disk_total = fs4::total_space(root).unwrap_or(0);
    let disk_free = fs4::available_space(root).unwrap_or(0);

    let ignored: std::collections::HashSet<String> = ignored_dirs
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();

    let mut used: u64 = 0;
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let p = entry.path();
            if ft.is_dir() {
                if depth == 0 {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if ignored.contains(&name) {
                        continue;
                    }
                }
                if depth < 8 {
                    stack.push((p, depth + 1));
                }
            } else if ft.is_file()
                && let Ok(meta) = entry.metadata()
            {
                used = used.saturating_add(meta.len());
            }
        }
    }
    (used, disk_total, disk_free)
}

pub fn build_snapshot(
    root: Option<&Path>,
    media_base_url: &str,
    media_token: &str,
    recent_libraries: &[String],
) -> (LibrarySnapshot, MediaRegistry) {
    let Some(root) = root else {
        return (
            LibrarySnapshot {
                library_root: None,
                library_valid: false,
                has_metadata: false,
                media_base_url: media_base_url.to_string(),
                media_token: media_token.to_string(),
                recent_libraries: recent_libraries.to_vec(),
                last_exported_at: 0,
                library_used_bytes: 0,
                disk_total_bytes: 0,
                disk_free_bytes: 0,
                videos: vec![],
                actresses: vec![],
                warnings: vec![],
            },
            MediaRegistry::default(),
        );
    };

    let root_str = root.to_string_lossy().to_string();
    if !root.is_dir() {
        return (
            LibrarySnapshot {
                library_root: Some(root_str),
                library_valid: false,
                has_metadata: false,
                media_base_url: media_base_url.to_string(),
                media_token: media_token.to_string(),
                recent_libraries: recent_libraries.to_vec(),
                last_exported_at: 0,
                library_used_bytes: 0,
                disk_total_bytes: 0,
                disk_free_bytes: 0,
                videos: vec![],
                actresses: vec![],
                warnings: vec![],
            },
            MediaRegistry::default(),
        );
    }

    let ld = lib_dir(root);
    let has_metadata = ld.join("actresses.json").is_file();
    let mut warnings: Vec<String> = Vec::new();
    let meta: LibraryMetaFile = load_for_display(&ld.join("library.json"), &mut warnings);
    let index: ActressesIndex = load_for_display(&ld.join("actresses.json"), &mut warnings);
    let user_data: UserDataFile =
        load_for_display(&crate::config::user_data_path(root), &mut warnings);
    let overrides: OverridesFile = load_for_display(&ld.join("overrides.json"), &mut warnings);

    let file_index = FileIndex::scan(root, &meta.ignored_dirs);

    let mut videos = Vec::new();
    let mut actresses = Vec::new();
    let mut video_paths: HashMap<String, PathBuf> = HashMap::new();
    let mut cloud_file_ids: HashMap<String, String> = HashMap::new();

    for (name, actor_entry) in &index.actresses {
        let actor_file = load_actor_file_for_display(root, name, &mut warnings);
        let mut available_count = 0usize;

        for (code, raw_v) in &actor_file.videos {
            let mut v = raw_v.clone();
            let code_upper = code.to_ascii_uppercase();
            let has_override = if let Some(ov) = overrides.videos.get(&code_upper) {
                apply_override(&mut v, ov);
                true
            } else {
                false
            };

            let user = user_data
                .videos
                .get(&code_upper)
                .cloned()
                .unwrap_or_default();

            let has_cloud = user
                .cloud
                .as_ref()
                .map(|c| !c.file_id.trim().is_empty())
                .unwrap_or(false);
            if let Some(ref c) = user.cloud
                && !c.file_id.trim().is_empty()
            {
                cloud_file_ids.insert(code_upper.clone(), c.file_id.clone());
            }

            let resolved = resolve_video_path(root, &v, &meta.custom_paths, &file_index);
            let has_local = resolved.is_some();
            let file_path = match resolved {
                Some(p) => {
                    let s = p.to_string_lossy().to_string();
                    video_paths.insert(code_upper.clone(), p);
                    Some(s)
                }
                None => None,
            };

            let (file_status, storage_mode) = match (has_local, has_cloud) {
                (true, true) => {
                    available_count += 1;
                    ("available".to_string(), "both".to_string())
                }
                (true, false) => {
                    available_count += 1;
                    ("available".to_string(), "local".to_string())
                }
                (false, true) => {
                    available_count += 1;
                    ("available".to_string(), "cloud".to_string())
                }
                (false, false) => ("missing".to_string(), "missing".to_string()),
            };

            let eff_duration = if let Some(ref c) = user.cloud {
                if !has_local && c.duration_secs > 0.0 {
                    c.duration_secs
                } else if user.trimmed && user.trimmed_duration_secs > 0.0 {
                    user.trimmed_duration_secs
                } else {
                    v.duration_secs
                }
            } else if user.trimmed && user.trimmed_duration_secs > 0.0 {
                user.trimmed_duration_secs
            } else {
                v.duration_secs
            };
            let eff_size = if let Some(ref c) = user.cloud {
                if !has_local && c.size_bytes > 0 {
                    c.size_bytes
                } else if user.trimmed && user.trimmed_size_bytes > 0 {
                    user.trimmed_size_bytes
                } else {
                    v.size_bytes
                }
            } else if user.trimmed && user.trimmed_size_bytes > 0 {
                user.trimmed_size_bytes
            } else {
                v.size_bytes
            };

            videos.push(LibraryVideoItem {
                code: if v.code.is_empty() {
                    code.clone()
                } else {
                    v.code
                },
                filename: v.filename,
                downloaded_from: v.downloaded_from,
                title: v.title,
                jp_title: v.jp_title,
                titles: v.titles,
                actress: if v.actress.is_empty() {
                    name.clone()
                } else {
                    v.actress
                },
                credited_as: v.credited_as,
                cover: v.cover,
                covers: v.covers,
                urls: v.urls,
                release_date: v.release_date,
                genres: v.genres,
                series: v.series,
                maker: v.maker,
                director: v.director,
                label: v.label,
                duration_secs: eff_duration,
                size_bytes: eff_size,
                orig_duration_secs: v.duration_secs,
                orig_size_bytes: v.size_bytes,
                downloaded_at: v.downloaded_at,
                file_status,
                storage_mode,
                file_path,
                user,
                has_override,
            });
        }

        let user_actress = user_data.actresses.get(name).cloned().unwrap_or_default();

        actresses.push(LibraryActressItem {
            name: name.clone(),
            jp_name: actor_entry.jp_name.clone(),
            aliases: actor_entry.aliases.clone(),
            avatar: actor_entry.avatar.clone(),
            height: actor_entry.height.clone(),
            measurements: actor_entry.measurements.clone(),
            birthday: actor_entry.birthday.clone(),
            urls: actor_entry.urls.clone(),
            video_count: actor_file.videos.len(),
            available_count,
            updated_at: actor_entry.updated_at,
            user: user_actress,
        });
    }

    // Recompute video_count / available_count to include co-starring videos tagged in `user.co_actresses`
    for a in &mut actresses {
        let mut total = 0usize;
        let mut avail = 0usize;
        for v in &videos {
            let matches = v.actress == a.name || v.user.co_actresses.iter().any(|c| c == &a.name);
            if matches {
                total += 1;
                if v.file_status == "available" {
                    avail += 1;
                }
            }
        }
        a.video_count = total;
        a.available_count = avail;
    }

    // Default sort: newest release_date / downloaded_at first
    videos.sort_by(|a, b| {
        b.release_date
            .cmp(&a.release_date)
            .then_with(|| b.downloaded_at.cmp(&a.downloaded_at))
            .then_with(|| a.code.cmp(&b.code))
    });

    actresses.sort_by(|a, b| {
        b.user
            .favorite
            .cmp(&a.user.favorite)
            .then_with(|| b.video_count.cmp(&a.video_count))
            .then_with(|| a.name.cmp(&b.name))
    });

    let registry = MediaRegistry {
        library_root: Some(root.to_path_buf()),
        video_paths,
        cloud_file_ids,
    };

    let (library_used_bytes, disk_total_bytes, disk_free_bytes) =
        compute_library_storage(root, &meta.ignored_dirs);

    let snapshot = LibrarySnapshot {
        library_root: Some(root_str),
        library_valid: true,
        has_metadata,
        media_base_url: media_base_url.to_string(),
        media_token: media_token.to_string(),
        recent_libraries: recent_libraries.to_vec(),
        last_exported_at: meta.last_exported_at,
        library_used_bytes,
        disk_total_bytes,
        disk_free_bytes,
        videos,
        actresses,
        warnings,
    };

    (snapshot, registry)
}

pub fn set_video_user_meta(
    root: &Path,
    code: &str,
    patch: VideoUserMetaPatch,
) -> anyhow::Result<UserVideoMeta> {
    let path = crate::config::user_data_path(root);
    let mut data: UserDataFile = load_json_or_default(&path)?;
    let key = code.trim().to_ascii_uppercase();
    let entry = data.videos.entry(key).or_default();

    if let Some(fav) = patch.favorite {
        entry.favorite = fav;
    }
    if let Some(r) = patch.rating {
        entry.rating = r.min(5);
    }
    if let Some(w) = patch.watched {
        entry.watched = w;
        if w && entry.watched_at == 0 {
            entry.watched_at = now_unix();
        }
    }
    if let Some(pos) = patch.playback_pos_secs {
        entry.playback_pos_secs = pos.max(0.0);
    }
    if let Some(tags) = patch.tags {
        let mut clean: Vec<String> = Vec::new();
        for t in tags {
            let trimmed = t.trim().to_string();
            if !trimmed.is_empty() && !clean.contains(&trimmed) {
                clean.push(trimmed);
            }
        }
        entry.tags = clean;
    }
    if let Some(note) = patch.note {
        entry.note = note;
    }
    if let Some(co) = patch.co_actresses {
        let mut clean: Vec<String> = Vec::new();
        for a in co {
            let trimmed = a.trim().to_string();
            if !trimmed.is_empty() && !clean.contains(&trimmed) {
                clean.push(trimmed);
            }
        }
        entry.co_actresses = clean;
    }
    if let Some(segs) = patch.segments {
        entry.segments = segs;
    }
    if let Some(fin) = patch.finalized {
        entry.finalized = fin;
    }

    let result = entry.clone();
    data.updated_at = now_unix();
    atomic_write_json(&path, &data)?;
    Ok(result)
}

/// Persist verified cloud archive metadata for `code` and delete the local file to free space.
pub fn record_cloud_upload(
    root: &Path,
    code: &str,
    cloud: CloudVideoInfo,
    local_file_to_delete: Option<&Path>,
) -> anyhow::Result<()> {
    let path = crate::config::user_data_path(root);
    let mut data: UserDataFile = load_json_or_default(&path)?;
    let key = code.trim().to_ascii_uppercase();
    let entry = data.videos.entry(key.clone()).or_default();
    entry.finalized = true;
    entry.cloud = Some(cloud);
    data.updated_at = now_unix();
    atomic_write_json(&path, &data)?;

    if let Some(lp) = local_file_to_delete
        && lp.is_file()
    {
        let _ = std::fs::remove_file(lp);
    }

    let meta_path = lib_dir(root).join("library.json");
    let mut meta: LibraryMetaFile = load_json_or_default(&meta_path)?;
    if meta.custom_paths.remove(&key).is_some() {
        meta.updated_at = now_unix();
        let _ = atomic_write_json(&meta_path, &meta);
    }

    Ok(())
}

fn mutate_cloud_entries(
    root: &Path,
    mut pred: impl FnMut(&str, &mut UserVideoMeta) -> bool,
) -> anyhow::Result<bool> {
    let path = crate::config::user_data_path(root);
    let mut data: UserDataFile = load_json_or_default(&path)?;
    let mut changed = false;
    for (code, entry) in data.videos.iter_mut() {
        if pred(code, entry) {
            changed = true;
        }
    }
    if changed {
        data.updated_at = now_unix();
        atomic_write_json(&path, &data)?;
    }
    Ok(changed)
}

/// Remove cloud metadata from `user.json` after deleting the remote Google Drive file.
pub fn clear_cloud_record(root: &Path, code: &str) -> anyhow::Result<()> {
    let key = code.trim().to_ascii_uppercase();
    mutate_cloud_entries(root, |k, entry| {
        if k == key && entry.cloud.is_some() {
            entry.cloud = None;
            true
        } else {
            false
        }
    })?;
    Ok(())
}

/// Remove cloud metadata for any video pointing at `file_id` after deleting from Cloud Drive view.
pub fn clear_cloud_record_by_file_id(root: &Path, file_id: &str) -> anyhow::Result<bool> {
    let target = file_id.trim();
    if target.is_empty() {
        return Ok(false);
    }
    mutate_cloud_entries(root, |_, entry| {
        if entry.cloud.as_ref().is_some_and(|c| c.file_id == target) {
            entry.cloud = None;
            true
        } else {
            false
        }
    })
}

/// Clear stale cloud metadata whose remote file under `root_folder` no longer exists on Google Drive.
pub fn reconcile_cloud_records(
    root: &Path,
    root_folder: &str,
    live_file_ids: &std::collections::HashSet<String>,
) -> anyhow::Result<bool> {
    let prefix = format!(
        "{}/",
        if root_folder.trim().is_empty() {
            "PianKu"
        } else {
            root_folder.trim()
        }
    );
    mutate_cloud_entries(root, |_, entry| {
        let should_clear = entry.cloud.as_ref().is_some_and(|c| {
            !live_file_ids.contains(&c.file_id)
                && (c.remote_path.is_empty() || c.remote_path.starts_with(&prefix))
        });
        if should_clear {
            entry.cloud = None;
            true
        } else {
            false
        }
    })
}

pub fn set_actress_user_meta(
    root: &Path,
    name: &str,
    patch: ActressUserMetaPatch,
) -> anyhow::Result<UserActressMeta> {
    let path = crate::config::user_data_path(root);
    let mut data: UserDataFile = load_json_or_default(&path)?;
    let entry = data.actresses.entry(name.trim().to_string()).or_default();

    if let Some(fav) = patch.favorite {
        entry.favorite = fav;
    }
    if let Some(r) = patch.rating {
        entry.rating = r.min(5);
    }
    if let Some(tags) = patch.tags {
        let mut clean = Vec::new();
        for t in tags {
            let trimmed = t.trim().to_string();
            if !trimmed.is_empty() && !clean.contains(&trimmed) {
                clean.push(trimmed);
            }
        }
        entry.tags = clean;
    }
    if let Some(note) = patch.note {
        entry.note = note;
    }
    if let Some(st) = patch.collection_status {
        entry.collection_status = st.trim().to_string();
    }
    if let Some(sc) = patch.solo_completed {
        entry.solo_completed = sc;
    }
    if let Some(cc) = patch.collab_completed {
        entry.collab_completed = cc;
    }
    if let Some(until) = patch.collected_until {
        entry.collected_until = until.trim().to_string();
    }
    if let Some(cnt) = patch.missing_count {
        entry.missing_count = cnt;
    }
    if let Some(codes) = patch.missing_codes {
        let mut clean = Vec::new();
        for c in codes {
            let t = c.trim().to_ascii_uppercase();
            if !t.is_empty() && !clean.contains(&t) {
                clean.push(t);
            }
        }
        entry.missing_codes = clean;
    }

    let result = entry.clone();
    data.updated_at = now_unix();
    atomic_write_json(&path, &data)?;
    Ok(result)
}

pub fn move_video_actress(root: &Path, code: &str, new_actress: &str) -> anyhow::Result<()> {
    let code_upper = code.trim().to_ascii_uppercase();
    let new_name = new_actress.trim();
    if code_upper.is_empty() || new_name.is_empty() {
        return Ok(());
    }

    let idx_path = lib_dir(root).join("actresses.json");
    let mut index: ActressesIndex = load_json_or_default(&idx_path)?;

    let mut found_video: Option<(String, CatalogVideoEntry)> = None;
    let names: Vec<String> = index.actresses.keys().cloned().collect();
    for actor_name in names {
        let mut af = load_actor_file(root, &actor_name)?;
        if let Some(v) = af.videos.remove(&code_upper) {
            if actor_name == new_name {
                return Ok(());
            }
            af.updated_at = now_unix();
            let old_key = sanitize_key(&actor_name);
            atomic_write_json(
                &lib_dir(root).join("actors").join(format!("{old_key}.json")),
                &af,
            )?;
            if let Some(a) = index.actresses.get_mut(&actor_name) {
                a.video_count = af.videos.len();
                a.updated_at = now_unix();
            }
            found_video = Some((actor_name, v));
            break;
        }
    }

    let Some((old_name, mut video)) = found_video else {
        anyhow::bail!("未找到影片 {code_upper}");
    };

    if video.credited_as.is_empty() {
        video.credited_as = old_name;
    }
    video.actress = new_name.to_string();

    let new_key = sanitize_key(new_name);
    let mut dst_af = load_actor_file(root, new_name)?;
    dst_af.actress = new_name.to_string();
    dst_af.videos.insert(code_upper, video);
    dst_af.updated_at = now_unix();
    atomic_write_json(
        &lib_dir(root).join("actors").join(format!("{new_key}.json")),
        &dst_af,
    )?;

    let dst_entry = index
        .actresses
        .entry(new_name.to_string())
        .or_insert_with(|| ActressEntry {
            name: new_name.to_string(),
            jp_name: String::new(),
            aliases: Vec::new(),
            avatar: String::new(),
            height: String::new(),
            measurements: String::new(),
            birthday: String::new(),
            urls: BTreeMap::new(),
            videos_file: format!("actors/{new_key}.json"),
            video_count: 0,
            updated_at: now_unix(),
        });
    dst_entry.video_count = dst_af.videos.len();
    dst_entry.updated_at = now_unix();

    index.updated_at = now_unix();
    atomic_write_json(&idx_path, &index)?;
    Ok(())
}

pub fn update_video_meta(root: &Path, code: &str, patch: VideoMetaPatch) -> anyhow::Result<()> {
    let code_upper = code.trim().to_ascii_uppercase();
    if let Some(ref new_actress) = patch.actress {
        let trimmed = new_actress.trim();
        if !trimmed.is_empty() {
            move_video_actress(root, &code_upper, trimmed)?;
        }
    }

    let ov_path = lib_dir(root).join("overrides.json");
    let mut ovs: OverridesFile = load_json_or_default(&ov_path)?;
    let entry = ovs.videos.entry(code_upper).or_default();

    if let Some(v) = patch.title {
        entry.title = Some(v);
    }
    if let Some(v) = patch.jp_title {
        entry.jp_title = Some(v);
    }
    if let Some(v) = patch.release_date {
        entry.release_date = Some(v);
    }
    if let Some(v) = patch.genres {
        entry.genres = Some(v);
    }
    if let Some(v) = patch.series {
        entry.series = Some(v);
    }
    if let Some(v) = patch.maker {
        entry.maker = Some(v);
    }
    if let Some(v) = patch.director {
        entry.director = Some(v);
    }
    if let Some(v) = patch.label {
        entry.label = Some(v);
    }
    if let Some(v) = patch.cover {
        entry.cover = Some(v);
    }

    ovs.updated_at = now_unix();
    atomic_write_json(&ov_path, &ovs)?;
    Ok(())
}

pub fn update_actress_profile(
    root: &Path,
    name: &str,
    patch: ActressProfilePatch,
) -> anyhow::Result<()> {
    let idx_path = lib_dir(root).join("actresses.json");
    let mut index: ActressesIndex = load_json_or_default(&idx_path)?;
    let Some(actor) = index.actresses.get_mut(name) else {
        anyhow::bail!("未找到演员 {name}");
    };
    if let Some(jp) = patch.jp_name {
        actor.jp_name = jp.trim().to_string();
    }
    if let Some(aliases) = patch.aliases {
        let mut clean = Vec::new();
        for a in aliases {
            let t = a.trim().to_string();
            if !t.is_empty() && t != name && !clean.contains(&t) {
                clean.push(t);
            }
        }
        actor.aliases = clean;
    }
    if let Some(h) = patch.height {
        actor.height = h.trim().to_string();
    }
    if let Some(m) = patch.measurements {
        actor.measurements = m.trim().to_string();
    }
    if let Some(b) = patch.birthday {
        actor.birthday = b.trim().to_string();
    }
    if let Some(urls) = patch.urls {
        let mut clean = BTreeMap::new();
        for (k, v) in urls {
            let ks = k.trim().to_string();
            let vs = v.trim().to_string();
            if !ks.is_empty() && !vs.is_empty() {
                clean.insert(ks, vs);
            }
        }
        actor.urls = clean;
    }
    actor.updated_at = now_unix();
    index.updated_at = now_unix();
    atomic_write_json(&idx_path, &index)?;
    Ok(())
}

pub fn merge_actress(root: &Path, from_name: &str, into_name: &str) -> anyhow::Result<()> {
    let from = from_name.trim();
    let into = into_name.trim();
    if from.is_empty() || into.is_empty() || from == into {
        anyhow::bail!("源演员和目标演员无效或相同");
    }

    let idx_path = lib_dir(root).join("actresses.json");
    let mut index: ActressesIndex = load_json_or_default(&idx_path)?;
    let Some(from_entry) = index.actresses.remove(from) else {
        anyhow::bail!("未找到源演员 {from}");
    };
    if !index.actresses.contains_key(into) {
        // restore and bail
        index.actresses.insert(from.to_string(), from_entry);
        anyhow::bail!("未找到目标演员 {into}");
    }

    let from_af = load_actor_file(root, from)?;
    let mut into_af = load_actor_file(root, into)?;
    into_af.actress = into.to_string();

    for (code, mut v) in from_af.videos {
        if v.credited_as.is_empty() {
            v.credited_as = from.to_string();
        }
        v.actress = into.to_string();
        into_af.videos.entry(code).or_insert(v);
    }

    let into_key = sanitize_key(into);
    into_af.updated_at = now_unix();
    atomic_write_json(
        &lib_dir(root)
            .join("actors")
            .join(format!("{into_key}.json")),
        &into_af,
    )?;

    let from_key = sanitize_key(from);
    if from_key != into_key {
        let _ = std::fs::remove_file(
            lib_dir(root)
                .join("actors")
                .join(format!("{from_key}.json")),
        );
    }

    if let Some(dst) = index.actresses.get_mut(into) {
        let mut push_alias = |s: &str| {
            let t = s.trim();
            if !t.is_empty() && t != into && !dst.aliases.iter().any(|x| x == t) {
                dst.aliases.push(t.to_string());
            }
        };
        push_alias(from);
        push_alias(&from_entry.jp_name);
        for a in &from_entry.aliases {
            push_alias(a);
        }
        if dst.jp_name.is_empty() && !from_entry.jp_name.is_empty() {
            dst.jp_name = from_entry.jp_name;
        }
        if dst.avatar.is_empty() && !from_entry.avatar.is_empty() {
            dst.avatar = from_entry.avatar;
        }
        if dst.height.is_empty() && !from_entry.height.is_empty() {
            dst.height = from_entry.height;
        }
        if dst.measurements.is_empty() && !from_entry.measurements.is_empty() {
            dst.measurements = from_entry.measurements;
        }
        if dst.birthday.is_empty() && !from_entry.birthday.is_empty() {
            dst.birthday = from_entry.birthday;
        }
        for (site, url) in from_entry.urls {
            dst.urls.entry(site).or_insert(url);
        }
        dst.video_count = into_af.videos.len();
        dst.updated_at = now_unix();
    }

    index.updated_at = now_unix();
    atomic_write_json(&idx_path, &index)?;

    // Migrate user.json actress markers if target doesn't have one
    let user_path = crate::config::user_data_path(root);
    let mut user_data: UserDataFile = load_json_or_default(&user_path)?;
    if let Some(from_u) = user_data.actresses.remove(from) {
        user_data
            .actresses
            .entry(into.to_string())
            .or_insert(from_u);
        user_data.updated_at = now_unix();
        atomic_write_json(&user_path, &user_data)?;
    }

    Ok(())
}

pub fn relocate_video(root: &Path, code: &str, file_path: &Path) -> anyhow::Result<()> {
    if !file_path.is_file() {
        anyhow::bail!("所选文件不存在: {}", file_path.display());
    }
    let meta_path = lib_dir(root).join("library.json");
    let mut meta: LibraryMetaFile = load_json_or_default(&meta_path)?;

    let stored = match file_path.strip_prefix(root) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => file_path.to_string_lossy().to_string(),
    };

    meta.custom_paths
        .insert(code.trim().to_ascii_uppercase(), stored);
    meta.updated_at = now_unix();
    atomic_write_json(&meta_path, &meta)?;
    Ok(())
}

pub fn set_actress_avatar(root: &Path, name: &str, src_image: &Path) -> anyhow::Result<()> {
    if !src_image.is_file() {
        anyhow::bail!("所选头像图片不存在: {}", src_image.display());
    }
    let ext = src_image
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif"))
        .unwrap_or_else(|| "jpg".to_string());

    let avatars_dir = lib_dir(root).join("avatars");
    std::fs::create_dir_all(&avatars_dir)?;

    let key = sanitize_key(name);
    let file_name = format!("{key}.{ext}");
    let dst_path = avatars_dir.join(&file_name);
    std::fs::copy(src_image, &dst_path)?;

    let idx_path = lib_dir(root).join("actresses.json");
    let mut index: ActressesIndex = load_json_or_default(&idx_path)?;
    let Some(actor) = index.actresses.get_mut(name) else {
        anyhow::bail!("未找到演员 {name}");
    };
    actor.avatar = format!("avatars/{file_name}");
    actor.updated_at = now_unix();
    index.updated_at = now_unix();
    atomic_write_json(&idx_path, &index)?;
    Ok(())
}

fn normalize_image_ext(ext: &str) -> &'static str {
    match ext
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "jpeg" | "jpg" => "jpg",
        "png" => "png",
        "webp" => "webp",
        "gif" => "gif",
        "avif" => "avif",
        _ => "jpg",
    }
}

fn detect_image_ext(bytes: &[u8], content_type: Option<&str>, url: &str) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
    {
        return Some("avif");
    }
    if let Some(ct) = content_type {
        let ct = ct.to_ascii_lowercase();
        let sub = ct
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .strip_prefix("image/");
        return sub
            .filter(|s| matches!(*s, "jpeg" | "jpg" | "png" | "webp" | "gif" | "avif"))
            .map(normalize_image_ext);
    }
    let path_part = url.split('?').next().unwrap_or(url);
    path_part
        .rsplit('.')
        .next()
        .filter(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif"
            )
        })
        .map(normalize_image_ext)
}

pub fn set_video_cover_bytes(
    root: &Path,
    code: &str,
    bytes: &[u8],
    ext: &str,
) -> anyhow::Result<String> {
    let code_upper = code.trim().to_ascii_uppercase();
    if code_upper.is_empty() {
        anyhow::bail!("影片番号为空，无法设置封面");
    }
    if bytes.is_empty() {
        anyhow::bail!("封面图片内容为空");
    }

    let covers_dir = lib_dir(root).join("covers");
    std::fs::create_dir_all(&covers_dir)?;

    let key = sanitize_key(&code_upper);
    let prefix = format!("{key}_custom");
    if let Ok(entries) = std::fs::read_dir(&covers_dir) {
        for ent in entries.flatten() {
            let name = ent.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with(&prefix) {
                let _ = std::fs::remove_file(ent.path());
            }
        }
    }

    let ext = normalize_image_ext(ext);
    let file_name = format!("{prefix}_{}.{ext}", now_unix());
    let dst_path = covers_dir.join(&file_name);
    let tmp_path = covers_dir.join(format!(".{file_name}.tmp"));
    std::fs::write(&tmp_path, bytes)?;
    std::fs::rename(&tmp_path, &dst_path)?;

    let rel = format!("covers/{file_name}");
    let ov_path = lib_dir(root).join("overrides.json");
    let mut ovs: OverridesFile = load_json_or_default(&ov_path)?;
    ovs.videos.entry(code_upper).or_default().cover = Some(rel.clone());
    ovs.updated_at = now_unix();
    atomic_write_json(&ov_path, &ovs)?;
    Ok(rel)
}

pub fn set_video_cover_file(root: &Path, code: &str, src_image: &Path) -> anyhow::Result<String> {
    if !src_image.is_file() {
        anyhow::bail!("所选封面图片不存在: {}", src_image.display());
    }
    let bytes = std::fs::read(src_image)?;
    let ext = src_image
        .extension()
        .and_then(|e| e.to_str())
        .map(normalize_image_ext)
        .unwrap_or("jpg");
    set_video_cover_bytes(root, code, &bytes, ext)
}

pub async fn download_cover_image(root: &Path, url: &str) -> anyhow::Result<(Vec<u8>, String)> {
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        anyhow::bail!("封面链接需以 http:// 或 https:// 开头");
    }

    let fetch = |proxy: &str| {
        let proxy = proxy.to_string();
        let url = url.to_string();
        async move {
            let client = crate::gdrive::build_http_client(&proxy)?;
            let resp = client
                .get(&url)
                .header(reqwest::header::USER_AGENT, "Mozilla/5.0")
                .timeout(std::time::Duration::from_secs(20))
                .send()
                .await?;
            if !resp.status().is_success() {
                anyhow::bail!("HTTP {}", resp.status());
            }
            let ct = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let bytes = resp.bytes().await?;
            if bytes.len() > 20 * 1024 * 1024 {
                anyhow::bail!("封面图片超过 20 MB 限制");
            }
            Ok::<_, anyhow::Error>((bytes.to_vec(), ct))
        }
    };

    let (bytes, ct) = match fetch("").await {
        Ok(res) => res,
        Err(direct_err) => {
            let dl_proxy =
                crate::config::ClientSettings::load_for_library(Some(root)).hy2_proxy_url;
            let gd_proxy = crate::config::load_unified_settings()
                .gdrive
                .get("proxy_url")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let proxy = if !dl_proxy.trim().is_empty() {
                dl_proxy
            } else {
                gd_proxy
            };
            if proxy.trim().is_empty() {
                anyhow::bail!("下载封面失败: {direct_err}");
            }
            fetch(&proxy)
                .await
                .map_err(|proxy_err| anyhow::anyhow!("直连与代理下载封面均失败: {proxy_err}"))?
        }
    };

    let Some(ext) = detect_image_ext(&bytes, ct.as_deref(), url) else {
        anyhow::bail!("下载的内容不是有效的图片（可能是网页或被拦截）");
    };
    Ok((bytes, ext.to_string()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizeMoveItem {
    pub code: String,
    pub actress: String,
    pub from_rel: String,
    pub to_rel: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizePlan {
    pub moves: Vec<OrganizeMoveItem>,
    pub skipped_conflicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizeResult {
    pub moved_count: usize,
    pub removed_empty_dirs: usize,
    pub skipped_conflicts: Vec<String>,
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

/// Preview which video files inside `root` are outside their canonical `{actress}/` subfolder.
pub fn plan_organize_files(root: &Path) -> anyhow::Result<OrganizePlan> {
    let mut moves = Vec::new();
    let mut skipped_conflicts = Vec::new();
    if !root.is_dir() {
        return Ok(OrganizePlan {
            moves,
            skipped_conflicts,
        });
    }

    let ld = lib_dir(root);
    let meta: LibraryMetaFile = load_json_or_default(&ld.join("library.json"))?;
    let index: ActressesIndex = load_json_or_default(&ld.join("actresses.json"))?;
    let file_index = FileIndex::scan(root, &meta.ignored_dirs);

    let mut seen_sources = std::collections::HashSet::new();
    let mut planned_targets = std::collections::HashSet::new();

    for name in index.actresses.keys() {
        let actor_file = load_actor_file(root, name)?;
        let target_folder = sanitize_key(name);
        let target_dir = root.join(&target_folder);

        for (code, v) in &actor_file.videos {
            let Some(cur_path) = resolve_video_path(root, v, &meta.custom_paths, &file_index)
            else {
                continue;
            };
            if !cur_path.starts_with(root) || !seen_sources.insert(cur_path.clone()) {
                continue;
            }
            let Some(fname) = cur_path.file_name() else {
                continue;
            };
            let dst_path = target_dir.join(fname);
            if dst_path == cur_path {
                continue;
            }
            let from_rel = to_rel_posix(root, &cur_path);
            let to_rel = to_rel_posix(root, &dst_path);

            if dst_path.exists() || !planned_targets.insert(dst_path.clone()) {
                skipped_conflicts.push(format!("{code}: 目标已存在 {to_rel}"));
                continue;
            }

            moves.push(OrganizeMoveItem {
                code: code.clone(),
                actress: name.clone(),
                from_rel,
                to_rel,
            });
        }
    }

    moves.sort_by(|a, b| a.actress.cmp(&b.actress).then_with(|| a.code.cmp(&b.code)));
    Ok(OrganizePlan {
        moves,
        skipped_conflicts,
    })
}

/// Execute same-drive file moves into `{root}/{actress}/` and remove newly emptied directories.
pub fn execute_organize_files(root: &Path) -> anyhow::Result<OrganizeResult> {
    let plan = plan_organize_files(root)?;
    let mut moved_count = 0usize;
    let mut skipped_conflicts = plan.skipped_conflicts;
    let mut candidate_empty_dirs: Vec<PathBuf> = Vec::new();
    let mut moved_codes: Vec<String> = Vec::new();

    for item in plan.moves {
        let src = root.join(item.from_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let dst = root.join(item.to_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !src.is_file() {
            continue;
        }
        if dst.exists() {
            skipped_conflicts.push(format!("{}: 目标已存在 {}", item.code, item.to_rel));
            continue;
        }
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Some(old_parent) = src.parent()
            && old_parent != root
        {
            candidate_empty_dirs.push(old_parent.to_path_buf());
        }
        std::fs::rename(&src, &dst)?;
        moved_count += 1;
        moved_codes.push(item.code.to_ascii_uppercase());
    }

    // Clear stale custom_paths entries for moved videos
    if !moved_codes.is_empty() {
        let meta_path = lib_dir(root).join("library.json");
        let mut meta: LibraryMetaFile = load_json_or_default(&meta_path)?;
        let mut changed = false;
        for c in &moved_codes {
            if meta.custom_paths.remove(c).is_some() {
                changed = true;
            }
        }
        if changed {
            meta.updated_at = now_unix();
            atomic_write_json(&meta_path, &meta)?;
        }
    }

    // Remove empty old folders (never root or .library)
    candidate_empty_dirs.sort();
    candidate_empty_dirs.dedup();
    let lib_hidden = lib_dir(root);
    let mut removed_empty_dirs = 0usize;
    for dir in candidate_empty_dirs {
        if dir != root
            && dir != lib_hidden
            && dir.starts_with(root)
            && std::fs::remove_dir(&dir).is_ok()
        {
            removed_empty_dirs += 1;
        }
    }

    Ok(OrganizeResult {
        moved_count,
        removed_empty_dirs,
        skipped_conflicts,
    })
}

/// Safely move a video file to any user-chosen directory or external drive (cross-device safe).
/// Never hardcodes any path: `target_dir` comes from the user's folder picker.
pub fn move_video_to_dir(
    root: &Path,
    code: &str,
    actress: &str,
    src_video: &Path,
    target_dir: &Path,
    group_by_actress: bool,
) -> anyhow::Result<PathBuf> {
    if !src_video.is_file() {
        anyhow::bail!("源视频文件不存在: {}", src_video.display());
    }
    if !target_dir.exists() {
        std::fs::create_dir_all(target_dir)?;
    }
    let fname = src_video
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("无法解析视频文件名"))?;
    let dst_dir = if group_by_actress && !actress.trim().is_empty() {
        let d = target_dir.join(sanitize_key(actress.trim()));
        std::fs::create_dir_all(&d)?;
        d
    } else {
        target_dir.to_path_buf()
    };
    let dst_path = dst_dir.join(fname);
    if dst_path == src_video {
        return Ok(dst_path);
    }
    if dst_path.exists() {
        anyhow::bail!("目标位置已存在同名文件: {}", dst_path.display());
    }

    // Cross-device safe move: try rename first, fallback to copy + size verify + remove
    if std::fs::rename(src_video, &dst_path).is_err() {
        let src_len = std::fs::metadata(src_video)?.len();
        std::fs::copy(src_video, &dst_path)?;
        let dst_len = std::fs::metadata(&dst_path)?.len();
        if dst_len != src_len {
            let _ = std::fs::remove_file(&dst_path);
            anyhow::bail!("跨盘复制校验失败（大小不一致），已保留原文件");
        }
        std::fs::remove_file(src_video)?;
    }

    // Update custom_paths in library.json
    let code_upper = code.trim().to_ascii_uppercase();
    let meta_path = lib_dir(root).join("library.json");
    let mut meta: LibraryMetaFile = load_json_or_default(&meta_path)?;
    if let Ok(rel) = dst_path.strip_prefix(root) {
        let rel_posix = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("/");
        meta.custom_paths.insert(code_upper, rel_posix);
    } else {
        meta.custom_paths
            .insert(code_upper, dst_path.to_string_lossy().to_string());
    }
    meta.updated_at = now_unix();
    atomic_write_json(&meta_path, &meta)?;

    Ok(dst_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_id_is_created_once_and_stable() {
        let root = std::env::temp_dir().join(format!("pianku-libid-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let a = ensure_library_id(&root).unwrap();
        let b = ensure_library_id(&root).unwrap();
        assert_eq!(a, b);
        assert!(root.join(".library").join("library-id").is_file());
        // library.json is untouched by id handling
        assert!(!root.join(".library").join("library.json").exists());
    }

    #[test]
    fn corrupt_user_json_blocks_writes() {
        let root = std::env::temp_dir().join(format!("pianku-corrupt-{}", uuid::Uuid::new_v4()));
        let lib = root.join(".library");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("user.json"), "{ truncated").unwrap();
        let patch = VideoUserMetaPatch {
            favorite: Some(true),
            ..Default::default()
        };
        assert!(set_video_user_meta(&root, "ABC-123", patch).is_err());
        assert_eq!(
            std::fs::read_to_string(lib.join("user.json")).unwrap(),
            "{ truncated"
        );
    }

    #[test]
    fn set_video_cover_updates_override_and_replaces_old_custom() {
        let root = std::env::temp_dir().join(format!("pianku-cover-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join(".library")).unwrap();
        let rel1 = set_video_cover_bytes(&root, "hei-004t", b"\xff\xd8\xff\xe0", "jpg").unwrap();
        assert!(rel1.starts_with("covers/HEI-004T_custom_"));
        assert!(root.join(".library").join(&rel1).is_file());

        let rel2 = set_video_cover_bytes(&root, "HEI-004T", b"\x89PNG\r\n\x1a\n", "png").unwrap();
        assert!(rel2.ends_with(".png"));
        assert!(root.join(".library").join(&rel2).is_file());
        if rel1 != rel2 {
            assert!(!root.join(".library").join(&rel1).exists());
        }
        let ovs: OverridesFile =
            load_json_or_default(&root.join(".library/overrides.json")).unwrap();
        assert_eq!(ovs.videos["HEI-004T"].cover.as_deref(), Some(rel2.as_str()));
    }
}
