use crate::tunnel::build_tunnel_client;
use pianku_core::config::ClientSettings;
use pianku_core::jsonio::{atomic_write as atomic_write_json, load_or_default, load_or_else};
use pianku_core::logger::{log_info, log_warn};
pub use pianku_core::model::{
    ActorVideosFile, ActressEntry, ActressesIndex, CatalogVideoEntry, ExportCatalogResult,
    LibraryMetaFile, VideoExtraMeta, now_unix, sanitize_key,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncMediaItemReq {
    pub code: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub actress: String,
    #[serde(default)]
    pub actress_jp: String,
    #[serde(default)]
    pub actress_url: String,
    #[serde(default)]
    pub height: String,
    #[serde(default)]
    pub measurements: String,
    #[serde(default)]
    pub birthday: String,
    #[serde(default)]
    pub page_url: String,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub avatar_url: String,
    #[serde(default)]
    pub referer: String,
    #[serde(default)]
    pub meta: VideoExtraMeta,
}

/// Persistent catalog staging directory inside `<exe_dir>/data/catalog`
pub fn catalog_root() -> PathBuf {
    pianku_core::config::portable_data_dir().join("catalog")
}

pub fn actresses_index_path() -> PathBuf {
    catalog_root().join("actresses.json")
}

pub fn actors_dir() -> PathBuf {
    catalog_root().join("actors")
}

pub fn detect_source(page_url: &str, referer: &str, m3u8_url: &str) -> String {
    let combined = format!("{page_url} {referer} {m3u8_url}").to_ascii_lowercase();
    if combined.contains("missav") || combined.contains("surrit.com") {
        "missav".to_string()
    } else if combined.contains("jable") || combined.contains("mushroomtrack") {
        "jable".to_string()
    } else {
        "other".to_string()
    }
}

pub fn load_actresses_index() -> ActressesIndex {
    let path = actresses_index_path();
    let mut idx = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<ActressesIndex>(&s).ok())
        .unwrap_or_default();
    idx.version = 2;
    idx
}

pub fn load_actor_videos(actor_key: &str) -> ActorVideosFile {
    let path = actors_dir().join(format!("{actor_key}.json"));
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<ActorVideosFile>(&s).ok())
        .unwrap_or_else(|| ActorVideosFile {
            actress: actor_key.to_string(),
            updated_at: now_unix(),
            videos: BTreeMap::new(),
        })
}

/// Strip parenthesized alias lists from a raw actress name:
/// e.g. `"浜崎りお（森下えりか、篠原絵梨香）"` -> `("浜崎りお", ["森下えりか", "篠原絵梨香"])`
pub fn split_actress_name_and_aliases(raw: &str) -> (String, Vec<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), Vec::new());
    }
    let mut primary = String::new();
    let mut alias_buf = String::new();
    let mut aliases = Vec::new();
    let mut depth = 0usize;

    for ch in trimmed.chars() {
        match ch {
            '(' | '（' => {
                if depth > 0 {
                    alias_buf.push('、');
                }
                depth += 1;
            }
            ')' | '）' => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        for part in alias_buf.split([',', '，', '、', '/']) {
                            let t = part.trim();
                            if !t.is_empty() && !aliases.iter().any(|x| x == t) {
                                aliases.push(t.to_string());
                            }
                        }
                        alias_buf.clear();
                    }
                }
            }
            _ => {
                if depth == 0 {
                    primary.push(ch);
                } else {
                    alias_buf.push(ch);
                }
            }
        }
    }
    if !alias_buf.is_empty() {
        for part in alias_buf.split([',', '，', '、', '/']) {
            let t = part.trim();
            if !t.is_empty() && !aliases.iter().any(|x| x == t) {
                aliases.push(t.to_string());
            }
        }
    }
    let clean_primary = primary.trim().to_string();
    aliases.retain(|a| a != &clean_primary);
    if clean_primary.is_empty() {
        (trimmed.to_string(), Vec::new())
    } else {
        (clean_primary, aliases)
    }
}

/// Resolve an actress name or Japanese name to an existing canonical actress entry if one matches.
pub fn resolve_canonical_actress(index: &ActressesIndex, name: &str, jp_name: &str) -> String {
    let (n, n_aliases) = split_actress_name_and_aliases(name);
    let (jp, jp_aliases) = split_actress_name_and_aliases(jp_name);
    let mut candidates: Vec<&str> = Vec::new();
    if !n.is_empty() {
        candidates.push(&n);
    }
    if !jp.is_empty() {
        candidates.push(&jp);
    }
    for a in &n_aliases {
        candidates.push(a.as_str());
    }
    for a in &jp_aliases {
        candidates.push(a.as_str());
    }

    for (canon, entry) in &index.actresses {
        for cand in &candidates {
            if canon == *cand || entry.jp_name == *cand || entry.aliases.iter().any(|a| a == *cand)
            {
                return canon.clone();
            }
        }
    }
    if !n.is_empty() {
        n
    } else if !jp.is_empty() {
        jp
    } else {
        "未分类".to_string()
    }
}

fn push_unique(vec: &mut Vec<String>, val: &str) {
    let v = val.trim();
    if !v.is_empty() && !vec.iter().any(|x| x == v) {
        vec.push(v.to_string());
    }
}

/// Upsert a completed video into its canonical actress JSON file and update `actresses.json`.
/// Manual associations `code -> actress` (original scraped attributes stay untouched).
fn links_path() -> PathBuf {
    catalog_root().join("links.json")
}

pub fn load_links() -> BTreeMap<String, String> {
    std::fs::read_to_string(links_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_link(code: &str, actress: &str) -> anyhow::Result<()> {
    let code = code.trim().to_ascii_uppercase();
    if code.is_empty() {
        return Ok(());
    }
    let mut links = load_links();
    if actress.trim().is_empty() || actress.trim() == "未分类" {
        links.remove(&code);
    } else {
        links.insert(code, actress.trim().to_string());
    }
    atomic_write_json(&links_path(), &links)
}

pub fn upsert_catalog_video(mut entry: CatalogVideoEntry, actress_jp: &str) -> anyhow::Result<()> {
    if let Some(linked) = load_links().get(&entry.code.trim().to_ascii_uppercase()) {
        if entry.credited_as.is_empty() && entry.actress != *linked {
            entry.credited_as = entry.actress.clone();
        }
        entry.actress = linked.clone();
    }
    let mut index = load_actresses_index();
    let canonical = resolve_canonical_actress(&index, &entry.actress, actress_jp);
    let actor_key = sanitize_key(&canonical);
    let video_key = if entry.code.trim().is_empty() {
        sanitize_key(&entry.filename)
    } else {
        entry.code.trim().to_ascii_uppercase()
    };

    let mut actor_file = load_actor_videos(&actor_key);
    actor_file.actress = canonical.clone();
    actor_file.updated_at = now_unix();

    let mut merged = entry;
    merged.actress = canonical.clone();
    if let Some(prev) = actor_file.videos.get(&video_key) {
        if merged.cover.is_empty() && !prev.cover.is_empty() {
            merged.cover = prev.cover.clone();
        }
        if merged.jp_title.is_empty() && !prev.jp_title.is_empty() {
            merged.jp_title = prev.jp_title.clone();
        }
        if merged.release_date.is_empty() && !prev.release_date.is_empty() {
            merged.release_date = prev.release_date.clone();
        }
        if merged.genres.is_empty() && !prev.genres.is_empty() {
            merged.genres = prev.genres.clone();
        }
        if merged.series.is_empty() && !prev.series.is_empty() {
            merged.series = prev.series.clone();
        }
        if merged.maker.is_empty() && !prev.maker.is_empty() {
            merged.maker = prev.maker.clone();
        }
        if merged.director.is_empty() && !prev.director.is_empty() {
            merged.director = prev.director.clone();
        }
        if merged.label.is_empty() && !prev.label.is_empty() {
            merged.label = prev.label.clone();
        }
        if merged.downloaded_from.is_empty() && !prev.downloaded_from.is_empty() {
            merged.downloaded_from = prev.downloaded_from.clone();
        }
        for (k, v) in &prev.titles {
            merged.titles.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &prev.covers {
            merged.covers.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &prev.urls {
            merged.urls.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    actor_file.videos.insert(video_key, merged);

    let actor_path = actors_dir().join(format!("{actor_key}.json"));
    atomic_write_json(&actor_path, &actor_file)?;

    // Update master actresses.json
    index.updated_at = now_unix();
    let count = actor_file.videos.len();
    let videos_rel = format!("actors/{actor_key}.json");
    let rec = index
        .actresses
        .entry(canonical.clone())
        .or_insert_with(|| ActressEntry {
            name: canonical.clone(),
            jp_name: String::new(),
            aliases: Vec::new(),
            avatar: String::new(),
            height: String::new(),
            measurements: String::new(),
            birthday: String::new(),
            urls: BTreeMap::new(),
            videos_file: videos_rel.clone(),
            video_count: count,
            updated_at: now_unix(),
        });
    if !actress_jp.trim().is_empty() {
        if rec.jp_name.is_empty() {
            rec.jp_name = actress_jp.trim().to_string();
        }
        if actress_jp.trim() != canonical {
            push_unique(&mut rec.aliases, actress_jp);
        }
    }
    rec.videos_file = videos_rel;
    rec.video_count = count;
    rec.updated_at = now_unix();

    atomic_write_json(&actresses_index_path(), &index)?;
    Ok(())
}

/// Move a video entry between actress files when the user renames an actress in History.
pub fn move_video_actress(code: &str, old_actress: &str, new_actress: &str) -> anyhow::Result<()> {
    let video_key = code.trim().to_ascii_uppercase();
    if video_key.is_empty() {
        return Ok(());
    }
    let old_name = if old_actress.trim().is_empty() {
        "未分类"
    } else {
        old_actress.trim()
    };
    let new_name = if new_actress.trim().is_empty() {
        "未分类"
    } else {
        new_actress.trim()
    };
    if old_name == new_name {
        return Ok(());
    }

    let old_key = sanitize_key(old_name);
    let mut old_file = load_actor_videos(&old_key);
    let Some(mut video) = old_file.videos.remove(&video_key) else {
        return Ok(());
    };
    old_file.updated_at = now_unix();
    let old_path = actors_dir().join(format!("{old_key}.json"));
    atomic_write_json(&old_path, &old_file)?;

    let mut index = load_actresses_index();
    if let Some(old_entry) = index.actresses.get_mut(old_name) {
        old_entry.video_count = old_file.videos.len();
        old_entry.updated_at = now_unix();
    }
    if old_name != "未分类" && new_name != "未分类" {
        let new_key = sanitize_key(new_name);
        let new_entry = index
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
        push_unique(&mut new_entry.aliases, old_name);
    }
    atomic_write_json(&actresses_index_path(), &index)?;

    if video.credited_as.is_empty() && old_name != "未分类" {
        video.credited_as = old_name.to_string();
    }
    save_link(&video_key, new_name)?;
    video.actress = new_name.to_string();
    upsert_catalog_video(video, "")?;
    Ok(())
}

fn guess_img_ext(url: &str, content_type: Option<&str>) -> &'static str {
    if let Some(ct) = content_type {
        let low = ct.to_ascii_lowercase();
        if low.contains("webp") {
            return "webp";
        }
        if low.contains("png") {
            return "png";
        }
    }
    let clean = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if clean.ends_with(".webp") {
        "webp"
    } else if clean.ends_with(".png") {
        "png"
    } else {
        "jpg"
    }
}

/// Download an image (cover or avatar) via Hysteria2 tunnel to `dest_dir/{stem}.{ext}`.
pub async fn download_catalog_image(
    settings: &ClientSettings,
    url: &str,
    referer: &str,
    sub_dir: &str,
    stem: &str,
) -> Option<String> {
    let url = url.trim();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return None;
    }
    let dir = catalog_root().join(sub_dir);
    let safe_stem = sanitize_key(stem);

    for ext in ["jpg", "webp", "png"] {
        let existing = dir.join(format!("{safe_stem}.{ext}"));
        if let Ok(meta) = tokio::fs::metadata(&existing).await
            && meta.len() > 256
        {
            return Some(format!("{sub_dir}/{safe_stem}.{ext}"));
        }
    }

    let client = build_tunnel_client(settings, 20).ok()?;
    let mut req = client.get(url).header(
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    );
    if !referer.is_empty() {
        req = req.header("Referer", referer);
    }

    let resp = match req.send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            log_warn("catalog", format!("Image HTTP {} for {url}", r.status()));
            return None;
        }
        Err(e) => {
            log_warn("catalog", format!("Image download failed for {url}: {e}"));
            return None;
        }
    };

    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let ext = guess_img_ext(url, ct.as_deref());
    let bytes = resp.bytes().await.ok()?;
    if bytes.len() < 256 {
        return None;
    }

    let _ = tokio::fs::create_dir_all(&dir).await;
    let file_path = dir.join(format!("{safe_stem}.{ext}"));
    if tokio::fs::write(&file_path, &bytes).await.is_ok() {
        let rel = format!("{sub_dir}/{safe_stem}.{ext}");
        log_info(
            "catalog",
            format!("Saved {rel} ({:.1} KB)", bytes.len() as f64 / 1024.0),
        );
        Some(rel)
    } else {
        None
    }
}

/// Update actress profile fields (avatar, jp_name, height, measurements, birthday, site URL) in `actresses.json`.
#[allow(clippy::too_many_arguments)]
pub fn upsert_actress_profile(
    name: &str,
    jp_name: &str,
    avatar_rel: &str,
    height: &str,
    measurements: &str,
    birthday: &str,
    source: &str,
    actress_url: &str,
) -> anyhow::Result<String> {
    let mut index = load_actresses_index();
    let canonical = resolve_canonical_actress(&index, name, jp_name);
    if canonical == "未分类" {
        return Ok(canonical);
    }
    let key = sanitize_key(&canonical);
    index.updated_at = now_unix();
    let entry = index
        .actresses
        .entry(canonical.clone())
        .or_insert_with(|| ActressEntry {
            name: canonical.clone(),
            jp_name: String::new(),
            aliases: Vec::new(),
            avatar: String::new(),
            height: String::new(),
            measurements: String::new(),
            birthday: String::new(),
            urls: BTreeMap::new(),
            videos_file: format!("actors/{key}.json"),
            video_count: 0,
            updated_at: now_unix(),
        });

    if !jp_name.trim().is_empty() {
        entry.jp_name = jp_name.trim().to_string();
        if jp_name.trim() != canonical {
            push_unique(&mut entry.aliases, jp_name);
        }
    }
    if !name.trim().is_empty() && name.trim() != canonical {
        push_unique(&mut entry.aliases, name);
    }
    if !avatar_rel.is_empty() {
        entry.avatar = avatar_rel.to_string();
    }
    if !height.trim().is_empty() {
        entry.height = height.trim().to_string();
    }
    if !measurements.trim().is_empty() {
        entry.measurements = measurements.trim().to_string();
    }
    if !birthday.trim().is_empty() {
        entry.birthday = birthday.trim().to_string();
    }
    if !source.is_empty() && !actress_url.trim().is_empty() {
        entry
            .urls
            .insert(source.to_string(), actress_url.trim().to_string());
    }
    entry.updated_at = now_unix();
    atomic_write_json(&actresses_index_path(), &index)?;
    Ok(canonical)
}

/// Batch-sync actress profile, covers, titles, URLs, and full video metadata from userscript.
pub async fn sync_catalog_media(settings: &ClientSettings, items: Vec<SyncMediaItemReq>) -> usize {
    let mut updated = 0usize;

    for item in items {
        let code = item.code.trim().to_ascii_uppercase();
        let src = if !item.source.trim().is_empty() {
            item.source.trim().to_ascii_lowercase()
        } else {
            detect_source(&item.page_url, &item.referer, "")
        };
        let actress_jp = if !item.actress_jp.is_empty() {
            item.actress_jp.clone()
        } else {
            item.meta.actress_jp.clone()
        };

        // Resolve or locate actor by existing video code first (handles Jable JP name -> MissAV CN name link!)
        let mut index = load_actresses_index();
        let mut target_actor: Option<String> = None;
        if !code.is_empty() {
            for name in index.actresses.keys() {
                let key = sanitize_key(name);
                let af = load_actor_videos(&key);
                if af.videos.contains_key(&code) {
                    target_actor = Some(name.clone());
                    break;
                }
            }
        }

        let profile_name = target_actor
            .as_deref()
            .filter(|n| *n != "未分类")
            .unwrap_or(&item.actress);

        // 1. Download actress avatar (MissAV has real avatar) & upsert actress profile
        let avatar_rel = if !item.avatar_url.is_empty() && !profile_name.trim().is_empty() {
            let canon = resolve_canonical_actress(&index, profile_name, &actress_jp);
            download_catalog_image(settings, &item.avatar_url, &item.referer, "avatars", &canon)
                .await
                .unwrap_or_default()
        } else {
            String::new()
        };

        if !profile_name.trim().is_empty() || !actress_jp.trim().is_empty() {
            let effective_jp =
                if src == "jable" && actress_jp.is_empty() && profile_name != item.actress {
                    item.actress.as_str()
                } else {
                    actress_jp.as_str()
                };
            if upsert_actress_profile(
                profile_name,
                effective_jp,
                &avatar_rel,
                &item.height,
                &item.measurements,
                &item.birthday,
                &src,
                &item.actress_url,
            )
            .is_ok()
                && code.is_empty()
            {
                updated += 1;
            }
            index = load_actresses_index();
        }

        if code.is_empty() {
            continue;
        }

        // 2. Download site-specific cover: covers/{CODE}_{source}.ext
        let cover_stem = if src == "missav" || src == "jable" {
            format!("{code}_{src}")
        } else {
            code.clone()
        };
        let cover_rel = if !item.cover_url.is_empty() {
            download_catalog_image(
                settings,
                &item.cover_url,
                &item.referer,
                "covers",
                &cover_stem,
            )
            .await
        } else {
            None
        };

        if let Some(actor_name) = target_actor {
            let key = sanitize_key(&actor_name);
            let mut af = load_actor_videos(&key);
            if let Some(v) = af.videos.get_mut(&code) {
                let mut changed = false;
                if let Some(c) = cover_rel {
                    v.covers.insert(src.clone(), c.clone());
                    if v.cover.is_empty() || v.downloaded_from == src {
                        v.cover = c;
                    }
                    changed = true;
                }
                if !item.page_url.is_empty() {
                    v.urls.insert(src.clone(), item.page_url.clone());
                    changed = true;
                }
                if !item.title.trim().is_empty() {
                    v.titles.insert(src.clone(), item.title.trim().to_string());
                    changed = true;
                }
                // Merge MissAV detail metadata (图5)
                if !item.meta.jp_title.is_empty() {
                    v.jp_title = item.meta.jp_title.clone();
                    changed = true;
                }
                if !item.meta.release_date.is_empty() {
                    v.release_date = item.meta.release_date.clone();
                    changed = true;
                }
                if !item.meta.genres.is_empty() {
                    v.genres = item.meta.genres.clone();
                    changed = true;
                }
                if !item.meta.series.is_empty() {
                    v.series = item.meta.series.clone();
                    changed = true;
                }
                if !item.meta.maker.is_empty() {
                    v.maker = item.meta.maker.clone();
                    changed = true;
                }
                if !item.meta.director.is_empty() {
                    v.director = item.meta.director.clone();
                    changed = true;
                }
                if !item.meta.label.is_empty() {
                    v.label = item.meta.label.clone();
                    changed = true;
                }
                if changed {
                    af.updated_at = now_unix();
                    let _ = atomic_write_json(&actors_dir().join(format!("{key}.json")), &af);
                    updated += 1;
                }
            }
        }
        let _ = index;
    }
    updated
}

fn copy_dir_incremental(src_dir: &Path, dst_dir: &Path) -> anyhow::Result<usize> {
    if !src_dir.is_dir() {
        return Ok(0);
    }
    std::fs::create_dir_all(dst_dir)?;
    let mut copied = 0usize;
    for entry in std::fs::read_dir(src_dir)? {
        let entry = entry?;
        let src_path = entry.path();
        if !src_path.is_file() {
            continue;
        }
        let dst_path = dst_dir.join(entry.file_name());
        let src_len = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let need_copy = match std::fs::metadata(&dst_path) {
            Ok(dst_meta) => dst_meta.len() != src_len,
            Err(_) => true,
        };
        if need_copy {
            std::fs::copy(&src_path, &dst_path)?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn merge_video_entry(
    dst: &mut CatalogVideoEntry,
    src: &CatalogVideoEntry,
    canon_actress: &str,
) -> bool {
    let mut changed = false;
    if dst.actress != canon_actress {
        dst.actress = canon_actress.to_string();
        changed = true;
    }
    if dst.filename.is_empty() && !src.filename.is_empty() {
        dst.filename = src.filename.clone();
        changed = true;
    }
    if dst.downloaded_from.is_empty() && !src.downloaded_from.is_empty() {
        dst.downloaded_from = src.downloaded_from.clone();
        changed = true;
    }
    if dst.title.is_empty() && !src.title.is_empty() {
        dst.title = src.title.clone();
        changed = true;
    }
    if dst.jp_title.is_empty() && !src.jp_title.is_empty() {
        dst.jp_title = src.jp_title.clone();
        changed = true;
    }
    for (k, v) in &src.titles {
        if !v.is_empty() && !dst.titles.contains_key(k) {
            dst.titles.insert(k.clone(), v.clone());
            changed = true;
        }
    }
    if dst.credited_as.is_empty() && !src.credited_as.is_empty() {
        dst.credited_as = src.credited_as.clone();
        changed = true;
    }
    if dst.cover.is_empty() && !src.cover.is_empty() {
        dst.cover = src.cover.clone();
        changed = true;
    }
    for (k, v) in &src.covers {
        if !v.is_empty() && !dst.covers.contains_key(k) {
            dst.covers.insert(k.clone(), v.clone());
            changed = true;
        }
    }
    for (k, v) in &src.urls {
        if !v.is_empty() && !dst.urls.contains_key(k) {
            dst.urls.insert(k.clone(), v.clone());
            changed = true;
        }
    }
    if dst.m3u8_url.is_empty() && !src.m3u8_url.is_empty() {
        dst.m3u8_url = src.m3u8_url.clone();
        changed = true;
    }
    if dst.release_date.is_empty() && !src.release_date.is_empty() {
        dst.release_date = src.release_date.clone();
        changed = true;
    }
    if dst.genres.is_empty() && !src.genres.is_empty() {
        dst.genres = src.genres.clone();
        changed = true;
    }
    if dst.series.is_empty() && !src.series.is_empty() {
        dst.series = src.series.clone();
        changed = true;
    }
    if dst.maker.is_empty() && !src.maker.is_empty() {
        dst.maker = src.maker.clone();
        changed = true;
    }
    if dst.director.is_empty() && !src.director.is_empty() {
        dst.director = src.director.clone();
        changed = true;
    }
    if dst.label.is_empty() && !src.label.is_empty() {
        dst.label = src.label.clone();
        changed = true;
    }
    if dst.duration_secs <= 0.0 && src.duration_secs > 0.0 {
        dst.duration_secs = src.duration_secs;
        changed = true;
    }
    if dst.size_bytes == 0 && src.size_bytes > 0 {
        dst.size_bytes = src.size_bytes;
        changed = true;
    }
    if dst.downloaded_at == 0 && src.downloaded_at > 0 {
        dst.downloaded_at = src.downloaded_at;
        changed = true;
    }
    changed
}

/// Incrementally export TunnelDL's local catalog metadata and cover/avatar images
/// into `{library_root}/.library/` without touching any video files, `user.json`, or `overrides.json`.
pub fn export_catalog_to_library(library_root: &Path) -> anyhow::Result<ExportCatalogResult> {
    let _lock = pianku_core::store::library_write_lock();
    if !library_root.is_dir() {
        anyhow::bail!(
            "目标同步目录不存在（外接磁盘可能未挂载）: {}",
            library_root.display()
        );
    }

    let lib_dir = library_root.join(".library");
    let dst_actors_dir = lib_dir.join("actors");
    std::fs::create_dir_all(&dst_actors_dir)?;

    let src_index = load_actresses_index();
    let dst_index_path = lib_dir.join("actresses.json");
    let mut dst_index: ActressesIndex = load_or_default(&dst_index_path)?;
    dst_index.version = 2;

    let mut videos_added = 0usize;
    let mut videos_updated = 0usize;

    for (src_name, src_actor) in &src_index.actresses {
        let canon = resolve_canonical_actress(&dst_index, src_name, &src_actor.jp_name);
        let canon_key = sanitize_key(&canon);
        let src_key = sanitize_key(src_name);

        let dst_actor = dst_index
            .actresses
            .entry(canon.clone())
            .or_insert_with(|| ActressEntry {
                name: canon.clone(),
                jp_name: src_actor.jp_name.clone(),
                aliases: src_actor.aliases.clone(),
                avatar: src_actor.avatar.clone(),
                height: src_actor.height.clone(),
                measurements: src_actor.measurements.clone(),
                birthday: src_actor.birthday.clone(),
                urls: src_actor.urls.clone(),
                videos_file: format!("actors/{canon_key}.json"),
                video_count: 0,
                updated_at: now_unix(),
            });

        if dst_actor.jp_name.is_empty() && !src_actor.jp_name.is_empty() {
            dst_actor.jp_name = src_actor.jp_name.clone();
        }
        if dst_actor.avatar.is_empty() && !src_actor.avatar.is_empty() {
            dst_actor.avatar = src_actor.avatar.clone();
        }
        if dst_actor.height.is_empty() && !src_actor.height.is_empty() {
            dst_actor.height = src_actor.height.clone();
        }
        if dst_actor.measurements.is_empty() && !src_actor.measurements.is_empty() {
            dst_actor.measurements = src_actor.measurements.clone();
        }
        if dst_actor.birthday.is_empty() && !src_actor.birthday.is_empty() {
            dst_actor.birthday = src_actor.birthday.clone();
        }
        for (site, url) in &src_actor.urls {
            if !url.is_empty() && !dst_actor.urls.contains_key(site) {
                dst_actor.urls.insert(site.clone(), url.clone());
            }
        }
        for alias in &src_actor.aliases {
            if !alias.is_empty() && alias != &canon && !dst_actor.aliases.contains(alias) {
                dst_actor.aliases.push(alias.clone());
            }
        }
        if src_name != &canon && !dst_actor.aliases.contains(src_name) {
            dst_actor.aliases.push(src_name.clone());
        }

        let src_videos = load_actor_videos(&src_key);
        let dst_actor_path = dst_actors_dir.join(format!("{canon_key}.json"));
        let mut dst_videos: ActorVideosFile = load_or_else(&dst_actor_path, || ActorVideosFile {
            actress: canon.clone(),
            updated_at: now_unix(),
            videos: BTreeMap::new(),
        })?;

        let mut actor_changed = false;
        for (code, src_v) in &src_videos.videos {
            if let Some(existing) = dst_videos.videos.get_mut(code) {
                if merge_video_entry(existing, src_v, &canon) {
                    videos_updated += 1;
                    actor_changed = true;
                }
            } else {
                let mut cloned = src_v.clone();
                cloned.actress = canon.clone();
                dst_videos.videos.insert(code.clone(), cloned);
                videos_added += 1;
                actor_changed = true;
            }
        }

        dst_actor.video_count = dst_videos.videos.len();
        dst_actor.videos_file = format!("actors/{canon_key}.json");
        if actor_changed || !dst_actor_path.is_file() {
            dst_videos.actress = canon.clone();
            dst_videos.updated_at = now_unix();
            dst_actor.updated_at = now_unix();
            atomic_write_json(&dst_actor_path, &dst_videos)?;
        }
    }

    dst_index.updated_at = now_unix();
    atomic_write_json(&dst_index_path, &dst_index)?;

    let covers_copied =
        copy_dir_incremental(&catalog_root().join("covers"), &lib_dir.join("covers"))?;
    let avatars_copied =
        copy_dir_incremental(&catalog_root().join("avatars"), &lib_dir.join("avatars"))?;

    let meta_path = lib_dir.join("library.json");
    let mut meta: LibraryMetaFile = load_or_default(&meta_path)?;
    let now = now_unix();
    meta.last_exported_at = now;
    meta.updated_at = now;
    atomic_write_json(&meta_path, &meta)?;

    log_info(
        "catalog",
        format!(
            "已同步索引到归档目录 {} (分组: {}, 新增: {}, 更新: {}, 图片: +{})",
            lib_dir.display(),
            dst_index.actresses.len(),
            videos_added,
            videos_updated,
            covers_copied + avatars_copied
        ),
    );

    Ok(ExportCatalogResult {
        target_dir: lib_dir.to_string_lossy().to_string(),
        actresses_total: dst_index.actresses.len(),
        videos_added,
        videos_updated,
        images_copied: covers_copied + avatars_copied,
    })
}
