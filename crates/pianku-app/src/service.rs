//! Full UI-agnostic application runtime (`AppCore`).
//!
//! Coordinates configuration, library snapshots, media server, FFmpeg/clipper jobs,
//! Google Drive resumable uploads & cloud playback, m3u8 download pipeline, local
//! userscript push server, and portable Hysteria2 lifecycle.

use crate::events::{AppEvent, EventBus, ToastLevel};
use crate::jobs::{JobKind, JobRegistry};
use crate::query::recount_actresses;
use anyhow::{Result, anyhow, bail};
use m3u8_protocol::{HealthResp, LogsResp};
use pianku_core::clipper::{
    ExcludeRange, TrashStats, apply_merged_as_main, create_video_clip, cut_exclude_ranges,
    delete_video_clip, empty_trash, extract_ranges_and_cut_from_original, get_trash_stats,
    merge_video_clips, render_ranges_preview, reorder_video_clips, set_clip_target_actress,
    set_clip_tier, split_clips_to_actress,
};
use pianku_core::config::{
    ClientSettings, FfmpegStatus, PianKuConfig, ThemePref, check_ffmpeg_status,
    resolve_ffmpeg_bins, resolve_initial_root,
};
use pianku_core::ffmpeg::Ff;
use pianku_core::gdrive::{
    CTRL_CANCELLED, CTRL_PAUSED, CTRL_RUNNING, GDriveRemoteItem, GDriveStatus, SavedUploadSession,
    UploadOutcome, UploadProgressPayload, abort_saved_session, authorize_interactive,
    delete_drive_file, get_gdrive_status, list_remote_files, load_saved_sessions, logout_gdrive,
    save_gdrive_config, upload_video_resumable,
};
use pianku_core::logger;
use pianku_core::media::MediaRegistry;
use pianku_core::model::{CloudVideoInfo, UserActressMeta, UserVideoMeta, now_unix};
use pianku_core::player;
use pianku_core::store::{
    ActressProfilePatch, ActressUserMetaPatch, LibrarySnapshot, OrganizePlan, OrganizeResult,
    VideoMetaPatch, VideoUserMetaPatch, build_snapshot, clear_cloud_record,
    clear_cloud_record_by_file_id, download_cover_image, execute_organize_files,
    library_write_lock, merge_actress, move_video_to_dir, plan_organize_files,
    reconcile_cloud_records, record_cloud_upload, relocate_video, set_actress_avatar,
    set_actress_user_meta, set_video_cover_bytes, set_video_cover_file, set_video_user_meta,
    update_actress_profile, update_video_meta,
};
use pianku_downloader::pipeline::{
    AddM3u8ItemReq, EventSink, M3u8TaskItem, PipelineManager, PushGuard, extract_video_code,
    load_or_create_push_token, regenerate_push_token, render_userscript_with_token,
    start_local_push_server,
};
use pianku_downloader::tunnel::build_tunnel_client;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

struct HysteriaGuard(Mutex<Option<std::process::Child>>);

impl HysteriaGuard {
    fn kill(&self) {
        if let Ok(mut guard) = self.0.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for HysteriaGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(target_os = "windows")]
fn spawn_portable_hysteria() -> Option<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let bin = exe_dir.join("data").join("bin").join("hysteria.exe");
    let cfg = exe_dir.join("data").join("bin").join("hysteria.yaml");
    if !bin.is_file() || !cfg.is_file() {
        return None;
    }

    match std::process::Command::new(&bin)
        .args(["client", "-c"])
        .arg(&cfg)
        .current_dir(exe_dir.join("data").join("bin"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(child) => {
            tracing::info!("started portable hysteria2: {}", bin.display());
            Some(child)
        }
        Err(e) => {
            tracing::warn!("failed to start portable hysteria2: {e}");
            None
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn spawn_portable_hysteria() -> Option<std::process::Child> {
    None
}

struct BusEventSink {
    events: EventBus,
    core_weak: Mutex<Option<std::sync::Weak<AppCore>>>,
    rt: tokio::runtime::Handle,
}

impl EventSink for BusEventSink {
    fn tasks_updated(&self, tasks: &[M3u8TaskItem]) {
        self.events.emit(AppEvent::M3u8TasksUpdated(tasks.to_vec()));
    }

    fn library_updated(&self) {
        if let Some(core) = self
            .core_weak
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|w| w.upgrade())
        {
            self.rt.spawn(async move {
                let _ = core.refresh_snapshot().await;
            });
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct AppCore {
    config: Mutex<PianKuConfig>,
    current_root: Mutex<Option<PathBuf>>,
    write_lock: tokio::sync::Mutex<()>,
    snapshot: Mutex<Option<Arc<LibrarySnapshot>>>,
    events: EventBus,
    jobs: Arc<JobRegistry>,
    media_base_url: String,
    media_token: String,
    media_registry: Arc<RwLock<MediaRegistry>>,
    upload_controls: Mutex<HashMap<String, Arc<AtomicU8>>>,
    dl_settings: Arc<RwLock<ClientSettings>>,
    pipeline: Arc<PipelineManager>,
    push_guard: PushGuard,
    hysteria: HysteriaGuard,
}

impl AppCore {
    /// Bootstraps all backend services onto `rt`: config, media server, download pipeline,
    /// local userscript push server, and optional portable Hysteria2 tunnel.
    pub fn bootstrap(rt: &tokio::runtime::Handle) -> Result<Arc<Self>> {
        let cfg = PianKuConfig::load();
        let initial_root = resolve_initial_root(&cfg);
        let initial_dl = ClientSettings::load_for_library(initial_root.as_deref());
        let push_port = initial_dl.local_push_port;

        let events = EventBus::new();
        let jobs = JobRegistry::new(events.clone());

        let media_registry = Arc::new(RwLock::new(MediaRegistry::default()));
        let (media_base_url, media_token) = rt.block_on(pianku_media::start_media_server(
            Arc::clone(&media_registry),
        ))?;

        let dl_settings = Arc::new(RwLock::new(initial_dl));
        let sink = Arc::new(BusEventSink {
            events: events.clone(),
            core_weak: Mutex::new(None),
            rt: rt.clone(),
        });
        let pipeline = {
            let _guard = rt.enter();
            PipelineManager::new(sink.clone(), Arc::clone(&dl_settings))
        };

        let push_guard = PushGuard {
            token: Arc::new(std::sync::RwLock::new(load_or_create_push_token())),
            port: push_port,
        };
        let pipe_push = Arc::clone(&pipeline);
        let guard_push = push_guard.clone();
        rt.spawn(async move {
            start_local_push_server(pipe_push, guard_push).await;
        });

        let hysteria = HysteriaGuard(Mutex::new(spawn_portable_hysteria()));

        let core = Arc::new(Self {
            config: Mutex::new(cfg),
            current_root: Mutex::new(initial_root),
            write_lock: tokio::sync::Mutex::new(()),
            snapshot: Mutex::new(None),
            events,
            jobs,
            media_base_url,
            media_token,
            media_registry,
            upload_controls: Mutex::new(HashMap::new()),
            dl_settings,
            pipeline,
            push_guard,
            hysteria,
        });

        *lock(&sink.core_weak) = Some(Arc::downgrade(&core));

        // Kick off initial library scan in background immediately.
        let core_init = Arc::clone(&core);
        rt.spawn(async move {
            let _ = core_init.refresh_snapshot().await;
        });

        Ok(core)
    }

    pub fn shutdown(&self) {
        self.hysteria.kill();
    }

    pub fn events(&self) -> &EventBus {
        &self.events
    }

    pub fn jobs(&self) -> &Arc<JobRegistry> {
        &self.jobs
    }

    pub fn media_base_url(&self) -> &str {
        &self.media_base_url
    }

    pub fn media_token(&self) -> &str {
        &self.media_token
    }

    pub fn config_snapshot(&self) -> PianKuConfig {
        lock(&self.config).clone()
    }

    pub fn root_opt(&self) -> Option<PathBuf> {
        lock(&self.current_root).clone()
    }

    pub fn root(&self) -> Result<PathBuf> {
        self.root_opt()
            .ok_or_else(|| anyhow!("尚未挂载影片库目录，请先在「片库」或「设置」中选择移动硬盘"))
    }

    pub fn cached_snapshot_sync(&self) -> Option<Arc<LibrarySnapshot>> {
        lock(&self.snapshot).clone()
    }

    pub fn set_theme(&self, theme: ThemePref) -> Result<()> {
        let mut cfg = lock(&self.config);
        cfg.theme = theme;
        cfg.save()?;
        drop(cfg);
        self.events.emit(AppEvent::ThemeChanged(theme));
        Ok(())
    }

    pub fn set_sidebar_collapsed(&self, collapsed: bool) -> Result<()> {
        let mut cfg = lock(&self.config);
        cfg.sidebar_collapsed = collapsed;
        cfg.save()
    }

    fn ff_config(&self, root: &Path) -> (PathBuf, PathBuf, bool) {
        let cfg = lock(&self.config);
        let (ffmpeg, ffprobe, _) = resolve_ffmpeg_bins(&cfg, Some(root));
        (ffmpeg, ffprobe, !cfg.cpu_encode_only)
    }

    async fn write_lib<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Path) -> Result<T> + Send + 'static,
    {
        let root = self.root()?;
        let _guard = self.write_lock.lock().await;
        tokio::task::spawn_blocking(move || {
            let _lib = library_write_lock();
            f(&root)
        })
        .await?
    }

    fn patch_snapshot(&self, f: impl FnOnce(&mut LibrarySnapshot)) {
        let mut guard = lock(&self.snapshot);
        if let Some(arc) = guard.as_mut() {
            f(Arc::make_mut(arc));
        }
    }

    pub async fn local_video(&self, code: &str) -> Result<PathBuf> {
        let upper = code.trim().to_ascii_uppercase();
        self.media_registry
            .read()
            .await
            .video_paths
            .get(&upper)
            .cloned()
            .ok_or_else(|| anyhow!("未找到影片 {upper} 的本地文件"))
    }

    /// Resolves a local file path for a video cover or actress avatar given a `.library`-relative path.
    pub fn resolve_asset_path(&self, rel: &str) -> Option<PathBuf> {
        let root = self.root_opt()?;
        let trimmed = rel.trim().trim_start_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        let lib_path = root.join(".library").join(trimmed);
        if lib_path.is_file() {
            return Some(lib_path);
        }
        let direct = root.join(trimmed);
        if direct.is_file() {
            return Some(direct);
        }
        None
    }

    // -------------------------------------------------------------------------
    // Library & Snapshot
    // -------------------------------------------------------------------------

    pub async fn refresh_snapshot(&self) -> Arc<LibrarySnapshot> {
        let root = self.root_opt();
        let recent = lock(&self.config).recent_libraries.clone();
        let base = self.media_base_url.clone();
        let token = self.media_token.clone();

        let built = tokio::task::spawn_blocking(move || {
            build_snapshot(root.as_deref(), &base, &token, &recent)
        })
        .await;

        let snapshot = match built {
            Ok((snap, registry)) => {
                *self.media_registry.write().await = registry;
                let lib_codes: Vec<String> = snap
                    .videos
                    .iter()
                    .flat_map(|v| {
                        let mut out = Vec::new();
                        if !v.code.trim().is_empty() {
                            out.push(v.code.clone());
                        }
                        if let Some(c) = extract_video_code(&v.title) {
                            out.push(c);
                        }
                        out
                    })
                    .collect();
                self.pipeline.set_library_codes(lib_codes).await;
                Arc::new(snap)
            }
            Err(e) => Arc::new(LibrarySnapshot {
                library_root: self.root_opt().map(|p| p.to_string_lossy().to_string()),
                library_valid: false,
                has_metadata: false,
                media_base_url: self.media_base_url.clone(),
                media_token: self.media_token.clone(),
                recent_libraries: vec![],
                last_exported_at: 0,
                library_used_bytes: 0,
                disk_total_bytes: 0,
                disk_free_bytes: 0,
                videos: vec![],
                actresses: vec![],
                warnings: vec![format!(
                    "读取片库时后台任务异常退出（{e}），请点击「重新扫描」"
                )],
            }),
        };

        *lock(&self.snapshot) = Some(Arc::clone(&snapshot));
        self.events
            .emit(AppEvent::SnapshotUpdated(Arc::clone(&snapshot)));
        snapshot
    }

    pub async fn set_library_root(&self, path: PathBuf) -> Result<Arc<LibrarySnapshot>> {
        if !path.is_dir() {
            bail!("目录不存在: {}", path.display());
        }
        *lock(&self.current_root) = Some(path.clone());
        lock(&self.config).record_library(&path);

        let pb = path.clone();
        let loaded =
            tokio::task::spawn_blocking(move || ClientSettings::load_for_library(Some(&pb)))
                .await?;
        *self.dl_settings.write().await = loaded;

        Ok(self.refresh_snapshot().await)
    }

    pub async fn set_video_user_meta(
        &self,
        code: String,
        patch: VideoUserMetaPatch,
    ) -> Result<UserVideoMeta> {
        let co_changed = patch.co_actresses.is_some();
        let key = code.trim().to_ascii_uppercase();
        let meta = self
            .write_lib(move |root| set_video_user_meta(root, &code, patch))
            .await?;
        let m = meta.clone();
        self.patch_snapshot(|snap| {
            if let Some(v) = snap
                .videos
                .iter_mut()
                .find(|v| v.code.eq_ignore_ascii_case(&key))
            {
                v.user = m;
            }
            if co_changed {
                recount_actresses(&snap.videos, &mut snap.actresses);
            }
        });
        self.events.emit(AppEvent::VideoUserUpdated {
            code: key,
            user: Box::new(meta.clone()),
        });
        Ok(meta)
    }

    pub async fn set_actress_user_meta(
        &self,
        name: String,
        patch: ActressUserMetaPatch,
    ) -> Result<UserActressMeta> {
        let key = name.clone();
        let meta = self
            .write_lib(move |root| set_actress_user_meta(root, &name, patch))
            .await?;
        let m = meta.clone();
        self.patch_snapshot(|snap| {
            if let Some(a) = snap.actresses.iter_mut().find(|a| a.name == key) {
                a.user = m;
            }
        });
        self.events.emit(AppEvent::ActressUserUpdated {
            name: key,
            user: meta.clone(),
        });
        Ok(meta)
    }

    pub async fn update_video_meta(
        &self,
        code: String,
        patch: VideoMetaPatch,
    ) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| update_video_meta(root, &code, patch))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn update_actress_profile(
        &self,
        name: String,
        patch: ActressProfilePatch,
    ) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| update_actress_profile(root, &name, patch))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn merge_actress(&self, from: String, into: String) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| merge_actress(root, &from, &into))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn set_actress_avatar(
        &self,
        name: String,
        file_path: PathBuf,
    ) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| set_actress_avatar(root, &name, &file_path))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn set_video_cover_file(
        &self,
        code: String,
        file_path: PathBuf,
    ) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| set_video_cover_file(root, &code, &file_path).map(|_| ()))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn set_video_cover_url(
        &self,
        code: String,
        url: String,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let (bytes, ext) = download_cover_image(&root, &url).await?;
        self.write_lib(move |root| set_video_cover_bytes(root, &code, &bytes, &ext).map(|_| ()))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn relocate_video(
        &self,
        code: String,
        file_path: PathBuf,
    ) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| relocate_video(root, &code, &file_path))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn move_video_to_dir(
        &self,
        code: String,
        actress: String,
        target_dir: PathBuf,
        group_by_actress: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let code_upper = code.trim().to_ascii_uppercase();
        let src_video = self.local_video(&code_upper).await?;
        tokio::task::spawn_blocking(move || {
            move_video_to_dir(
                &root,
                &code_upper,
                &actress,
                &src_video,
                &target_dir,
                group_by_actress,
            )
        })
        .await??;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn plan_organize(&self) -> Result<OrganizePlan> {
        let root = self.root()?;
        tokio::task::spawn_blocking(move || plan_organize_files(&root)).await?
    }

    pub async fn execute_organize(&self) -> Result<(OrganizeResult, Arc<LibrarySnapshot>)> {
        let root = self.root()?;
        let (job_id, _cancel) = self.jobs.start(JobKind::Organize, "按演员整理硬盘影片", "");
        self.jobs
            .update_progress(&job_id, 0.25, "正在移动影片文件…");
        let res = tokio::task::spawn_blocking(move || {
            let _lib = library_write_lock();
            execute_organize_files(&root)
        })
        .await?;

        match res {
            Ok(org) => {
                self.jobs.finish(
                    &job_id,
                    format!(
                        "整理完成：移动 {} 个，跳过 {} 个",
                        org.moved_count,
                        org.skipped_conflicts.len()
                    ),
                );
                let snap = self.refresh_snapshot().await;
                self.events.emit(AppEvent::Toast {
                    level: ToastLevel::Success,
                    message: format!("硬盘整理完成：已归位 {} 部影片", org.moved_count),
                });
                Ok((org, snap))
            }
            Err(e) => {
                self.jobs.fail(&job_id, e.to_string());
                Err(e)
            }
        }
    }

    pub async fn trash_stats(&self) -> Result<TrashStats> {
        let root = self.root()?;
        tokio::task::spawn_blocking(move || Ok(get_trash_stats(&root))).await?
    }

    pub async fn empty_trash(&self) -> Result<TrashStats> {
        let root = self.root()?;
        tokio::task::spawn_blocking(move || {
            let _lib = library_write_lock();
            empty_trash(&root)?;
            Ok(get_trash_stats(&root))
        })
        .await?
    }

    // -------------------------------------------------------------------------
    // System playback & FFmpeg
    // -------------------------------------------------------------------------

    pub async fn play_in_system(&self, code: &str) -> Result<()> {
        let upper = code.trim().to_ascii_uppercase();
        let (local_path, has_cloud) = {
            let reg = self.media_registry.read().await;
            (
                reg.video_paths.get(&upper).cloned(),
                reg.cloud_file_ids.contains_key(&upper),
            )
        };
        if let Some(path) = local_path.filter(|p| p.is_file()) {
            return player::open_with_system_player(&path).map_err(|e| anyhow!(e));
        }
        if has_cloud {
            let url = format!(
                "{}/video/{}?token={}",
                self.media_base_url,
                urlencoding::encode(&upper),
                urlencoding::encode(&self.media_token)
            );
            return player::open_external_url(&url).map_err(|e| anyhow!(e));
        }
        bail!("未找到影片 {code} 的本地文件或云端归档")
    }

    pub async fn reveal_video_file(&self, code: &str) -> Result<()> {
        let path = self.local_video(code).await?;
        player::reveal_in_file_manager(&path).map_err(|e| anyhow!(e))
    }

    pub fn open_external_url(&self, url: &str) -> Result<()> {
        player::open_external_url(url).map_err(|e| anyhow!(e))
    }

    pub async fn ffmpeg_status(&self) -> Result<FfmpegStatus> {
        let cfg = self.config_snapshot();
        let root = self.root_opt();
        tokio::task::spawn_blocking(move || Ok(check_ffmpeg_status(&cfg, root.as_deref()))).await?
    }

    pub async fn set_ffmpeg_path(&self, path: String) -> Result<FfmpegStatus> {
        let cfg = {
            let mut c = lock(&self.config);
            c.ffmpeg_path = path.trim().to_string();
            c.save()?;
            c.clone()
        };
        let root = self.root_opt();
        tokio::task::spawn_blocking(move || Ok(check_ffmpeg_status(&cfg, root.as_deref()))).await?
    }

    pub async fn set_cpu_encode_only(&self, value: bool) -> Result<FfmpegStatus> {
        let cfg = {
            let mut c = lock(&self.config);
            c.cpu_encode_only = value;
            c.save()?;
            c.clone()
        };
        let root = self.root_opt();
        tokio::task::spawn_blocking(move || Ok(check_ffmpeg_status(&cfg, root.as_deref()))).await?
    }

    // -------------------------------------------------------------------------
    // Clipper & FFmpeg Jobs
    // -------------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub async fn create_clip(
        &self,
        code: String,
        start_secs: f64,
        end_secs: f64,
        label: String,
        tier: String,
        target_actress: String,
        accurate: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let src_video = self.local_video(&code).await?;
        let (ffmpeg, ffprobe, hw) = self.ff_config(&root);
        let title = format!("裁剪片段 {code}");
        let job_code = code.clone();
        self.jobs
            .run_ffmpeg(JobKind::Clip, title, job_code, move |ctl| {
                let ff = Ff::new(&ffmpeg, &ffprobe, hw);
                create_video_clip(
                    &ff,
                    ctl,
                    &root,
                    &code,
                    &src_video,
                    start_secs,
                    end_secs,
                    &label,
                    &tier,
                    &target_actress,
                    accurate,
                )
            })
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn set_clip_tier(
        &self,
        code: String,
        clip_id: String,
        tier: String,
    ) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| set_clip_tier(root, &code, &clip_id, &tier))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn set_clip_target_actress(
        &self,
        code: String,
        clip_id: String,
        target_actress: String,
    ) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| set_clip_target_actress(root, &code, &clip_id, &target_actress))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn delete_clip(&self, code: String, clip_id: String) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| delete_video_clip(root, &code, &clip_id))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn reorder_clips(
        &self,
        code: String,
        ordered_ids: Vec<String>,
    ) -> Result<Arc<LibrarySnapshot>> {
        self.write_lib(move |root| reorder_video_clips(root, &code, &ordered_ids))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn merge_clips(
        &self,
        code: String,
        tier_filter: Option<String>,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let (ffmpeg, ffprobe, hw) = self.ff_config(&root);
        let title = format!("合并片段 {code}");
        let job_code = code.clone();
        self.jobs
            .run_ffmpeg(JobKind::Clip, title, job_code, move |ctl| {
                let ff = Ff::new(&ffmpeg, &ffprobe, hw);
                merge_video_clips(&ff, ctl, &root, &code, tier_filter.as_deref())
            })
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn cut_exclude_ranges(
        &self,
        code: String,
        ranges: Vec<ExcludeRange>,
        accurate: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let src_video = self.local_video(&code).await?;
        let (ffmpeg, ffprobe, hw) = self.ff_config(&root);
        let title = format!("剔除区间 {code}");
        let job_code = code.clone();
        self.jobs
            .run_ffmpeg(JobKind::Clip, title, job_code, move |ctl| {
                let ff = Ff::new(&ffmpeg, &ffprobe, hw);
                cut_exclude_ranges(&ff, ctl, &root, &code, &src_video, &ranges, accurate)
            })
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn render_ranges_preview(
        &self,
        code: String,
        ranges: Vec<ExcludeRange>,
        tier_label: String,
        accurate: bool,
        replace_original: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let src_video = self.local_video(&code).await?;
        let (ffmpeg, ffprobe, hw) = self.ff_config(&root);
        let title = format!("导出区间 {code}");
        let job_code = code.clone();
        self.jobs
            .run_ffmpeg(JobKind::Clip, title, job_code, move |ctl| {
                let ff = Ff::new(&ffmpeg, &ffprobe, hw);
                render_ranges_preview(
                    &ff,
                    ctl,
                    &root,
                    &code,
                    &src_video,
                    &ranges,
                    &tier_label,
                    accurate,
                    replace_original,
                )
            })
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn extract_and_cut_original(
        &self,
        code: String,
        ranges: Vec<ExcludeRange>,
        tier_label: String,
        extracted_tiers: Vec<String>,
        accurate: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let src_video = self.local_video(&code).await?;
        let (ffmpeg, ffprobe, hw) = self.ff_config(&root);
        let title = format!("从原片剪出 {code}");
        let job_code = code.clone();
        self.jobs
            .run_ffmpeg(JobKind::Clip, title, job_code, move |ctl| {
                let ff = Ff::new(&ffmpeg, &ffprobe, hw);
                extract_ranges_and_cut_from_original(
                    &ff,
                    ctl,
                    &root,
                    &code,
                    &src_video,
                    &ranges,
                    &tier_label,
                    &extracted_tiers,
                    accurate,
                )
            })
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn split_clips_to_actress(
        &self,
        code: String,
        target_actress: String,
        clear_source_clips: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let (ffmpeg, ffprobe, hw) = self.ff_config(&root);
        let title = format!("拆出 {code} → {target_actress}");
        let job_code = code.clone();
        self.jobs
            .run_ffmpeg(JobKind::Clip, title, job_code, move |ctl| {
                let ff = Ff::new(&ffmpeg, &ffprobe, hw);
                split_clips_to_actress(&ff, ctl, &root, &code, &target_actress, clear_source_clips)
            })
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn apply_merged_as_main(
        &self,
        code: String,
        delete_original: bool,
        use_trash: bool,
        clear_clips: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let src_video = self.local_video(&code).await?;
        self.write_lib(move |root| {
            apply_merged_as_main(
                root,
                &code,
                &src_video,
                delete_original,
                use_trash,
                clear_clips,
            )
        })
        .await?;
        Ok(self.refresh_snapshot().await)
    }

    // -------------------------------------------------------------------------
    // Google Drive Cloud & Resumable Uploads
    // -------------------------------------------------------------------------

    pub async fn gdrive_status(&self) -> Result<GDriveStatus> {
        let root = self.root()?;
        tokio::task::spawn_blocking(move || get_gdrive_status(&root)).await?
    }

    pub async fn save_gdrive_config(
        &self,
        client_id: String,
        client_secret: Option<String>,
        root_folder: String,
        proxy_url: String,
    ) -> Result<GDriveStatus> {
        self.write_lib(move |root| {
            save_gdrive_config(
                root,
                &client_id,
                client_secret.as_deref(),
                &root_folder,
                &proxy_url,
            )
        })
        .await
    }

    pub async fn authorize_gdrive(&self) -> Result<GDriveStatus> {
        let root = self.root()?;
        authorize_interactive(&root).await
    }

    pub async fn logout_gdrive(&self) -> Result<GDriveStatus> {
        self.write_lib(logout_gdrive).await
    }

    pub async fn gdrive_upload_sessions(&self) -> Result<BTreeMap<String, SavedUploadSession>> {
        let root = self.root()?;
        tokio::task::spawn_blocking(move || load_saved_sessions(&root)).await?
    }

    pub fn pause_gdrive_upload(&self, code: &str) {
        let key = code.trim().to_ascii_uppercase();
        if let Some(ctrl) = lock(&self.upload_controls).get(&key) {
            ctrl.store(CTRL_PAUSED, Ordering::Relaxed);
        }
    }

    pub async fn cancel_gdrive_upload(&self, code: &str) {
        let key = code.trim().to_ascii_uppercase();
        let was_running = match lock(&self.upload_controls).get(&key) {
            Some(ctrl) => {
                ctrl.store(CTRL_CANCELLED, Ordering::Relaxed);
                true
            }
            None => false,
        };
        if !was_running {
            if let Some(root) = self.root_opt() {
                abort_saved_session(&root, &key).await;
            }
            self.emit_upload_progress(&key, "cancelled", 0, 0, 0.0, "已取消上传并清理云端分片");
        }
    }

    fn emit_upload_progress(
        &self,
        code: &str,
        stage: &str,
        bytes_sent: u64,
        total_bytes: u64,
        percent: f64,
        message: impl Into<String>,
    ) {
        self.events
            .emit(AppEvent::UploadProgress(UploadProgressPayload {
                code: code.to_string(),
                stage: stage.to_string(),
                bytes_sent,
                total_bytes,
                percent,
                speed_bps: 0,
                eta_secs: 0,
                message: message.into(),
            }));
    }

    pub async fn upload_video_to_gdrive(
        &self,
        code: String,
        actress: String,
        duration_secs: f64,
        delete_local: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let code_upper = code.trim().to_ascii_uppercase();
        let local_path = self.local_video(&code_upper).await?;

        let ctrl = Arc::new(AtomicU8::new(CTRL_RUNNING));
        lock(&self.upload_controls).insert(code_upper.clone(), Arc::clone(&ctrl));

        let events_prog = self.events.clone();
        let res = upload_video_resumable(
            &root,
            &code_upper,
            &actress,
            &local_path,
            Arc::clone(&ctrl),
            move |payload| {
                events_prog.emit(AppEvent::UploadProgress(payload));
            },
        )
        .await;

        lock(&self.upload_controls).remove(&code_upper);

        match res {
            Ok(UploadOutcome::Paused {
                bytes_sent,
                total_bytes,
            }) => {
                let pct = if total_bytes > 0 {
                    ((bytes_sent as f64 / total_bytes as f64) * 100.0).min(100.0)
                } else {
                    0.0
                };
                self.emit_upload_progress(
                    &code_upper,
                    "paused",
                    bytes_sent,
                    total_bytes,
                    (pct * 10.0).round() / 10.0,
                    "已暂停上传（断点已保存）",
                );
                Ok(self.refresh_snapshot().await)
            }
            Ok(UploadOutcome::Completed {
                file_id,
                remote_path,
                verified_size,
            }) => {
                let cloud = CloudVideoInfo {
                    provider: "gdrive".to_string(),
                    file_id,
                    remote_path,
                    size_bytes: verified_size,
                    duration_secs,
                    uploaded_at: now_unix(),
                };
                let code_c = code_upper.clone();
                self.write_lib(move |root| {
                    record_cloud_upload(
                        root,
                        &code_c,
                        cloud,
                        if delete_local {
                            Some(&local_path)
                        } else {
                            None
                        },
                    )
                })
                .await?;

                let snap = self.refresh_snapshot().await;
                self.emit_upload_progress(
                    &code_upper,
                    "done",
                    verified_size,
                    verified_size,
                    100.0,
                    "上传校验通过",
                );
                self.events.emit(AppEvent::Toast {
                    level: ToastLevel::Success,
                    message: format!("影片 {code_upper} 已上传到 Google Drive"),
                });
                Ok(snap)
            }
            Err(e) => {
                let cancelled = ctrl.load(Ordering::Relaxed) == CTRL_CANCELLED;
                let msg = e.to_string();
                self.emit_upload_progress(
                    &code_upper,
                    if cancelled { "cancelled" } else { "error" },
                    0,
                    0,
                    0.0,
                    if cancelled {
                        "已取消上传".to_string()
                    } else {
                        msg.clone()
                    },
                );
                Err(e)
            }
        }
    }

    pub async fn delete_local_video_after_cloud(&self, code: &str) -> Result<Arc<LibrarySnapshot>> {
        let code_upper = code.trim().to_ascii_uppercase();
        let (local_path, has_cloud) = {
            let reg = self.media_registry.read().await;
            (
                reg.video_paths.get(&code_upper).cloned(),
                reg.cloud_file_ids.contains_key(&code_upper),
            )
        };
        if !has_cloud {
            bail!("该影片尚未上传到 Google Drive，拒绝删除本地文件");
        }
        if let Some(path) = local_path {
            self.write_lib(move |_| {
                if path.is_file() {
                    std::fs::remove_file(&path)?;
                }
                Ok(())
            })
            .await?;
        }
        Ok(self.refresh_snapshot().await)
    }

    pub async fn delete_cloud_video(
        &self,
        code: &str,
        delete_remote: bool,
    ) -> Result<Arc<LibrarySnapshot>> {
        let root = self.root()?;
        let code_upper = code.trim().to_ascii_uppercase();
        let cloud_id = self
            .media_registry
            .read()
            .await
            .cloud_file_ids
            .get(&code_upper)
            .cloned();
        if delete_remote && let Some(fid) = cloud_id {
            delete_drive_file(&root, &fid).await?;
        }
        self.write_lib(move |root| clear_cloud_record(root, &code_upper))
            .await?;
        Ok(self.refresh_snapshot().await)
    }

    pub async fn list_gdrive_remote_files(&self) -> Result<Vec<GDriveRemoteItem>> {
        let root = self.root()?;
        let items = list_remote_files(&root).await?;
        let live_ids: HashSet<String> = items.iter().map(|i| i.file_id.clone()).collect();
        let root_folder = get_gdrive_status(&root)
            .map(|s| s.root_folder)
            .unwrap_or_default();
        let changed = self
            .write_lib(move |r| reconcile_cloud_records(r, &root_folder, &live_ids))
            .await?;
        if changed {
            let _ = self.refresh_snapshot().await;
        }
        Ok(items)
    }

    pub async fn delete_gdrive_remote_file(&self, file_id: String) -> Result<()> {
        let root = self.root()?;
        delete_drive_file(&root, &file_id).await?;
        let fid = file_id.clone();
        let changed = self
            .write_lib(move |r| clear_cloud_record_by_file_id(r, &fid))
            .await?;
        if changed {
            let _ = self.refresh_snapshot().await;
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // m3u8 Downloader & Userscript Push Server
    // -------------------------------------------------------------------------

    pub fn push_token(&self) -> String {
        self.push_guard
            .token
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn push_port(&self) -> u16 {
        self.push_guard.port
    }

    pub fn regenerate_push_token(&self) -> Result<String> {
        regenerate_push_token(&self.push_guard)
    }

    pub fn userscript_source(&self) -> String {
        let tok = self.push_token();
        render_userscript_with_token(&tok, self.push_guard.port)
    }

    pub async fn dl_settings(&self) -> ClientSettings {
        self.dl_settings.read().await.clone()
    }

    pub async fn save_dl_settings(
        &self,
        mut new_settings: ClientSettings,
    ) -> Result<ClientSettings> {
        let root = self.root_opt();
        if let Some(ref r) = root {
            new_settings.library_export_dir = r.to_string_lossy().to_string();
        }
        let to_save = new_settings.clone();
        tokio::task::spawn_blocking(move || to_save.save_for_library(root.as_deref())).await??;
        *self.dl_settings.write().await = new_settings.clone();
        Ok(new_settings)
    }

    async fn remote_get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        let settings = self.dl_settings.read().await.clone();
        let client = build_tunnel_client(&settings, 10)?;
        let url = format!("{}{path}", settings.server_url.trim_end_matches('/'));
        let resp = client
            .get(&url)
            .header("X-API-Token", &settings.api_token)
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("远端服务返回 HTTP {}", resp.status());
        }
        Ok(resp.json::<T>().await?)
    }

    pub async fn check_dl_server_health(&self) -> Result<HealthResp> {
        self.remote_get("/health").await
    }

    pub async fn dl_remote_logs(&self, tail: usize) -> Result<Vec<String>> {
        let data: LogsResp = self.remote_get(&format!("/logs?tail={tail}")).await?;
        Ok(data.lines)
    }

    pub fn dl_client_logs(&self, tail: usize) -> Vec<String> {
        logger::tail_client_logs(tail)
    }

    pub fn clear_dl_client_logs(&self) {
        logger::clear_client_logs();
    }

    pub async fn list_m3u8_tasks(&self) -> Vec<M3u8TaskItem> {
        self.pipeline.list_tasks().await
    }

    pub async fn enqueue_m3u8_tasks(&self, items: Vec<AddM3u8ItemReq>) -> Vec<M3u8TaskItem> {
        self.pipeline.enqueue_items(items).await
    }

    pub async fn retry_m3u8_task(&self, id: &str) -> bool {
        self.pipeline.retry_task(id).await
    }

    pub async fn pause_m3u8_task(&self, id: &str) -> bool {
        self.pipeline.pause_task(id).await
    }

    pub async fn resume_m3u8_task(&self, id: &str) -> bool {
        self.pipeline.resume_task(id).await
    }

    pub async fn pause_all_m3u8(&self) -> usize {
        self.pipeline.pause_all().await
    }

    pub async fn resume_all_m3u8(&self) -> usize {
        self.pipeline.resume_all().await
    }

    pub async fn cancel_m3u8_task(&self, id: &str) -> Result<()> {
        self.pipeline.cancel_task(id).await
    }

    pub async fn remove_m3u8_task(&self, id: &str) {
        self.pipeline.remove_task(id).await;
    }

    pub async fn clear_finished_m3u8(&self) {
        self.pipeline.clear_finished().await;
    }
}
