//! Reactive GPUI application store mirroring `pianku-app` and UI chrome state.

use crate::runtime::UiRuntime;
use crate::theme::apply_theme;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, Global, PathPromptOptions, Window,
};
use m3u8_protocol::HealthResp;
use pianku_app::actresses::{
    ActressStatusCounts, ActressStatusFilter, ActressVideos, CollabFilter, actress_videos,
    filter_actresses, status_counts,
};
use pianku_app::query::{
    Facets, QuickFilter, SortBy, VideoQuery, facets, filter_videos, recount_actresses,
};
use pianku_app::{AppEvent, JobInfo, MainTab, ToastLevel};
use pianku_core::clipper::{ExcludeRange, TrashStats};
use pianku_core::config::{ClientSettings, FfmpegStatus, ThemePref};
use pianku_core::gdrive::{
    GDriveRemoteItem, GDriveStatus, SavedUploadSession, UploadProgressPayload,
};
use pianku_core::store::{
    ActressProfilePatch, ActressUserMetaPatch, LibraryActressItem, LibrarySnapshot,
    LibraryVideoItem, OrganizePlan, VideoMetaPatch, VideoUserMetaPatch,
};
use pianku_downloader::pipeline::{AddM3u8ItemReq, M3u8TaskItem, PipelineStage};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum StoreEvent {
    Toast { level: ToastLevel, message: String },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LayoutMode {
    #[default]
    Grid,
    List,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub enum CardSize {
    Small,
    #[default]
    Medium,
    Large,
}

#[allow(dead_code)]
impl CardSize {
    pub fn columns(self) -> usize {
        match self {
            Self::Small => 5,
            Self::Medium => 4,
            Self::Large => 3,
        }
    }

    pub fn row_height(self) -> f32 {
        match self {
            Self::Small => 226.0,
            Self::Medium => 264.0,
            Self::Large => 316.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "小",
            Self::Medium => "中",
            Self::Large => "大",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsSubTab {
    #[default]
    Library,
    Ffmpeg,
    Downloader,
    Cloud,
}

pub struct AppStore {
    // Navigation & Chrome
    pub active_tab: MainTab,
    pub settings_tab: SettingsSubTab,
    pub theme_pref: ThemePref,
    pub sidebar_collapsed: bool,
    pub detail_panel_open: bool,
    pub privacy_mode: bool,
    pub vertical_poster: bool,
    pub dl_popover_open: bool,
    pub year_dropdown_open: bool,

    // 16:9 Live Hover Preview state
    pub hover_preview_code: Option<String>,
    pub hover_preview_frame: Option<Arc<gpui_kit::Image>>,
    pub hover_preview_seg: usize,
    pub hover_preview_anchor: Option<(f32, f32)>,
    pub hover_preview_shown_at: Option<std::time::Instant>,
    hover_on_card: bool,
    hover_on_popover: bool,
    hover_preview_gen: u64,

    // Library & Video Wall
    pub snapshot: Option<Arc<LibrarySnapshot>>,
    pub loading_snapshot: bool,
    pub video_query: VideoQuery,
    pub filtered_indices: Vec<usize>,
    pub facets: Facets,
    pub layout_mode: LayoutMode,
    pub card_size: CardSize,
    pub selected_code: Option<String>,

    // Actresses
    pub actress_status: ActressStatusFilter,
    pub actress_search: String,
    pub actress_names: Vec<String>,
    pub actress_counts: ActressStatusCounts,
    pub selected_actress: Option<String>,
    pub actress_collab_filter: CollabFilter,
    pub selected_actress_videos: ActressVideos,

    // Organize
    pub organize_plan: Option<OrganizePlan>,
    pub organize_loading: bool,

    // Background Jobs, Downloads, Uploads, Cloud
    pub jobs: Vec<JobInfo>,
    pub m3u8_tasks: Vec<M3u8TaskItem>,
    pub dl_settings: ClientSettings,
    pub dl_health: Option<Result<HealthResp, String>>,
    pub dl_client_logs: Vec<String>,
    pub dl_remote_logs: Vec<String>,

    pub gdrive_status: Option<GDriveStatus>,
    pub upload_sessions: BTreeMap<String, SavedUploadSession>,
    pub upload_progress: BTreeMap<String, UploadProgressPayload>,
    pub remote_files: Vec<GDriveRemoteItem>,
    pub remote_files_loading: bool,

    // System / Settings
    pub ffmpeg_status: Option<FfmpegStatus>,
    pub trash_stats: Option<TrashStats>,
}

impl EventEmitter<StoreEvent> for AppStore {}

pub struct GlobalStore(pub Entity<AppStore>);

impl Global for GlobalStore {}

impl AppStore {
    pub fn init(cx: &mut App) -> Entity<Self> {
        let core = UiRuntime::global(cx).core().clone();
        let cfg = core.config_snapshot();
        let initial_snap = core.cached_snapshot_sync();
        let jobs = core.jobs().list();

        let entity = cx.new(|_| {
            let mut store = Self {
                active_tab: MainTab::Library,
                settings_tab: SettingsSubTab::Library,
                theme_pref: cfg.theme,
                sidebar_collapsed: cfg.sidebar_collapsed,
                detail_panel_open: false,
                privacy_mode: false,
                vertical_poster: false,
                dl_popover_open: false,
                year_dropdown_open: false,
                hover_preview_code: None,
                hover_preview_frame: None,
                hover_preview_seg: 0,
                hover_preview_anchor: None,
                hover_preview_shown_at: None,
                hover_on_card: false,
                hover_on_popover: false,
                hover_preview_gen: 0,
                snapshot: initial_snap,
                loading_snapshot: true,
                video_query: VideoQuery::default(),
                filtered_indices: Vec::new(),
                facets: Facets::default(),
                layout_mode: LayoutMode::Grid,
                card_size: CardSize::Medium,
                selected_code: None,
                actress_status: ActressStatusFilter::All,
                actress_search: String::new(),
                actress_names: Vec::new(),
                actress_counts: ActressStatusCounts::default(),
                selected_actress: None,
                actress_collab_filter: CollabFilter::All,
                selected_actress_videos: ActressVideos::default(),
                organize_plan: None,
                organize_loading: false,
                jobs,
                m3u8_tasks: Vec::new(),
                dl_settings: ClientSettings::default(),
                dl_health: None,
                dl_client_logs: Vec::new(),
                dl_remote_logs: Vec::new(),
                gdrive_status: None,
                upload_sessions: BTreeMap::new(),
                upload_progress: BTreeMap::new(),
                remote_files: Vec::new(),
                remote_files_loading: false,
                ffmpeg_status: None,
                trash_stats: None,
            };
            store.recompute_derived();
            store
        });

        cx.set_global(GlobalStore(entity.clone()));
        Self::start_event_pump(entity.clone(), cx);
        Self::hydrate_initial_data(entity.clone(), cx);
        entity
    }

    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalStore>().0.clone()
    }

    // -------------------------------------------------------------------------
    // Read Helpers
    // -------------------------------------------------------------------------

    pub fn active_job_count(&self) -> usize {
        self.jobs.iter().filter(|j| !j.status.is_terminal()).count()
    }

    pub fn active_download_count(&self) -> usize {
        self.m3u8_tasks
            .iter()
            .filter(|t| {
                !matches!(
                    t.stage,
                    PipelineStage::Done | PipelineStage::Failed | PipelineStage::Cancelled
                )
            })
            .count()
    }

    pub fn active_upload_count(&self) -> usize {
        self.upload_progress
            .values()
            .filter(|p| !matches!(p.stage.as_str(), "done" | "error" | "cancelled" | "paused"))
            .count()
    }

    #[allow(dead_code)]
    pub fn cloud_video_count(&self) -> usize {
        self.snapshot
            .as_ref()
            .map(|s| {
                s.videos
                    .iter()
                    .filter(|v| v.storage_mode == "cloud" || v.storage_mode == "both")
                    .count()
            })
            .unwrap_or(0)
    }

    pub fn video_by_code(&self, code: &str) -> Option<&LibraryVideoItem> {
        self.snapshot
            .as_ref()?
            .videos
            .iter()
            .find(|v| v.code.eq_ignore_ascii_case(code))
    }

    pub fn selected_video(&self) -> Option<&LibraryVideoItem> {
        self.selected_code
            .as_deref()
            .and_then(|c| self.video_by_code(c))
    }

    pub fn actress_by_name(&self, name: &str) -> Option<&LibraryActressItem> {
        self.snapshot
            .as_ref()?
            .actresses
            .iter()
            .find(|a| a.name == name)
    }

    pub fn recompute_derived(&mut self) {
        if let Some(snap) = &self.snapshot {
            self.filtered_indices = filter_videos(&snap.videos, &snap.actresses, &self.video_query);
            self.facets = facets(&snap.videos);
            self.actress_counts = status_counts(&snap.actresses);
            self.actress_names =
                filter_actresses(&snap.actresses, self.actress_status, &self.actress_search);
            self.selected_actress_videos = self
                .selected_actress
                .as_deref()
                .map(|name| actress_videos(&snap.videos, name, self.actress_collab_filter))
                .unwrap_or_default();
        } else {
            self.filtered_indices.clear();
            self.facets = Facets::default();
            self.actress_counts = ActressStatusCounts::default();
            self.actress_names.clear();
            self.selected_actress_videos = ActressVideos::default();
        }
    }

    pub fn toast(&self, level: ToastLevel, message: impl Into<String>, cx: &mut Context<Self>) {
        cx.emit(StoreEvent::Toast {
            level,
            message: message.into(),
        });
    }

    // -------------------------------------------------------------------------
    // Navigation & Chrome Mutations
    // -------------------------------------------------------------------------

    pub fn set_tab(&mut self, tab: MainTab, cx: &mut Context<Self>) {
        if self.active_tab != tab {
            self.active_tab = tab;
            if tab == MainTab::Settings {
                self.refresh_ffmpeg_status(cx);
                self.refresh_trash_stats(cx);
                self.refresh_gdrive_status(cx);
                self.refresh_dl_settings(cx);
            } else if tab == MainTab::Downloads {
                self.refresh_m3u8_tasks(cx);
                self.refresh_client_logs(cx);
            } else if tab == MainTab::Uploads {
                self.refresh_gdrive_status(cx);
                self.refresh_upload_sessions(cx);
            } else if tab == MainTab::Cloud {
                self.refresh_gdrive_status(cx);
            }
            cx.notify();
        }
    }

    pub fn set_settings_tab(&mut self, sub: SettingsSubTab, cx: &mut Context<Self>) {
        self.settings_tab = sub;
        cx.notify();
    }

    pub fn set_search_query(&mut self, query: String, cx: &mut Context<Self>) {
        if self.video_query.query != query {
            self.video_query.query = query.clone();
            if self.active_tab == MainTab::Actresses {
                self.actress_search = query;
            }
            self.recompute_derived();
            cx.notify();
        }
    }

    pub fn set_quick_filter(&mut self, qf: QuickFilter, cx: &mut Context<Self>) {
        self.video_query.quick_filter = qf;
        self.recompute_derived();
        cx.notify();
    }

    pub fn set_sort_by(&mut self, sort: SortBy, cx: &mut Context<Self>) {
        self.video_query.sort_by = sort;
        self.recompute_derived();
        cx.notify();
    }

    pub fn set_actress_filter(&mut self, actress: String, cx: &mut Context<Self>) {
        self.video_query.actress = actress;
        self.recompute_derived();
        cx.notify();
    }

    pub fn toggle_genre_filter(&mut self, genre: String, cx: &mut Context<Self>) {
        if let Some(pos) = self.video_query.genres.iter().position(|g| g == &genre) {
            self.video_query.genres.remove(pos);
        } else {
            self.video_query.genres.push(genre);
        }
        self.recompute_derived();
        cx.notify();
    }

    pub fn set_year_filter(&mut self, year: String, cx: &mut Context<Self>) {
        self.video_query.year = year;
        self.year_dropdown_open = false;
        self.recompute_derived();
        cx.notify();
    }

    pub fn toggle_year_dropdown(&mut self, cx: &mut Context<Self>) {
        self.year_dropdown_open = !self.year_dropdown_open;
        cx.notify();
    }

    pub fn close_year_dropdown(&mut self, cx: &mut Context<Self>) {
        if self.year_dropdown_open {
            self.year_dropdown_open = false;
            cx.notify();
        }
    }

    pub fn start_hover_preview(
        &mut self,
        code: String,
        anchor: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if self.privacy_mode {
            return;
        }
        self.hover_on_card = true;
        if self
            .hover_preview_code
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(&code))
        {
            return;
        }
        let Some(video) = self.video_by_code(&code).cloned() else {
            return;
        };
        let Some(file_path) = video.file_path.as_deref().map(std::path::PathBuf::from) else {
            return;
        };
        if video.file_status != "available" || !file_path.is_file() {
            return;
        }

        self.hover_preview_gen = self.hover_preview_gen.wrapping_add(1);
        let generation = self.hover_preview_gen;
        let duration = video.duration_secs;
        let lib_root = self
            .snapshot
            .as_ref()
            .and_then(|s| s.library_root.as_deref())
            .map(std::path::PathBuf::from);
        let code_upper = code.to_ascii_uppercase();
        let rt = UiRuntime::global(cx).handle().clone();

        cx.spawn(async move |this, cx| {
            // 320ms hover intent delay
            let (tx_delay, rx_delay) = tokio::sync::oneshot::channel::<()>();
            rt.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(320)).await;
                let _ = tx_delay.send(());
            });
            let _ = rx_delay.await;

            let still_active = this
                .read_with(cx, |s, _| {
                    s.hover_preview_gen == generation
                        && !s.privacy_mode
                        && (s.hover_on_card || s.hover_on_popover)
                })
                .unwrap_or(false);
            if !still_active {
                return;
            }

            let ffmpeg = crate::preview::resolve_ffmpeg_path(lib_root.as_deref());
            let frame_interval =
                std::time::Duration::from_millis(1000 / crate::preview::PREVIEW_FPS as u64);

            loop {
                let order = crate::preview::shuffled_buckets();
                for (step_idx, bucket) in order.into_iter().enumerate() {
                    let alive = this
                        .read_with(cx, |s, _| {
                            s.hover_preview_gen == generation
                                && !s.privacy_mode
                                && (s.hover_on_card || s.hover_on_popover)
                        })
                        .unwrap_or(false);
                    if !alive {
                        return;
                    }

                    let ts = crate::preview::bucket_start_secs(duration, bucket);
                    let (frame_tx, mut frame_rx) = tokio::sync::mpsc::channel(4);
                    let ff = ffmpeg.clone();
                    let fp = file_path.clone();
                    let producer = rt.spawn(async move {
                        crate::preview::stream_clip_frames(&ff, &fp, ts, frame_tx).await;
                    });

                    let mut last_tick = std::time::Instant::now() - frame_interval;
                    while let Some(frame) = frame_rx.recv().await {
                        // Pace frames at target FPS (~15fps) for smooth video motion
                        let elapsed = last_tick.elapsed();
                        if elapsed < frame_interval {
                            let wait = frame_interval - elapsed;
                            let (tx_p, rx_p) = tokio::sync::oneshot::channel::<()>();
                            rt.spawn(async move {
                                tokio::time::sleep(wait).await;
                                let _ = tx_p.send(());
                            });
                            let _ = rx_p.await;
                        }
                        last_tick = std::time::Instant::now();

                        let ok = this
                            .update(cx, |s, cx| {
                                if s.hover_preview_gen != generation
                                    || s.privacy_mode
                                    || (!s.hover_on_card && !s.hover_on_popover)
                                {
                                    return false;
                                }
                                if s.hover_preview_shown_at.is_none() {
                                    s.hover_preview_shown_at = Some(std::time::Instant::now());
                                }
                                s.hover_preview_code = Some(code_upper.clone());
                                s.hover_preview_anchor = Some(anchor);
                                s.hover_preview_frame = Some(frame);
                                s.hover_preview_seg = step_idx + 1;
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !ok {
                            drop(frame_rx);
                            producer.abort();
                            return;
                        }
                    }
                    producer.abort();
                }
            }
        })
        .detach();
    }

    pub fn set_hover_popover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.hover_on_popover = hovered;
        if !hovered {
            self.schedule_hover_close_check(cx);
        }
    }

    pub fn stop_hover_card(&mut self, _code: &str, cx: &mut Context<Self>) {
        self.hover_on_card = false;
        self.schedule_hover_close_check(cx);
    }

    fn schedule_hover_close_check(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx).handle().clone();
        cx.spawn(async move |this, cx| {
            let (tx, rx) = tokio::sync::oneshot::channel::<()>();
            rt.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                let _ = tx.send(());
            });
            let _ = rx.await;
            let _ = this.update(cx, |s, cx| {
                if !s.hover_on_card && !s.hover_on_popover {
                    s.hover_preview_gen = s.hover_preview_gen.wrapping_add(1);
                    if s.hover_preview_code.is_some() || s.hover_preview_frame.is_some() {
                        s.hover_preview_code = None;
                        s.hover_preview_frame = None;
                        s.hover_preview_anchor = None;
                        s.hover_preview_shown_at = None;
                        s.hover_preview_seg = 0;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    #[allow(dead_code)]
    pub fn set_maker_filter(&mut self, maker: String, cx: &mut Context<Self>) {
        self.video_query.maker = maker;
        self.recompute_derived();
        cx.notify();
    }

    pub fn set_min_rating(&mut self, rating: u8, cx: &mut Context<Self>) {
        self.video_query.min_rating = rating;
        self.recompute_derived();
        cx.notify();
    }

    pub fn toggle_privacy_mode(&mut self, cx: &mut Context<Self>) {
        self.privacy_mode = !self.privacy_mode;
        cx.notify();
    }

    pub fn toggle_vertical_poster(&mut self, cx: &mut Context<Self>) {
        self.vertical_poster = !self.vertical_poster;
        cx.notify();
    }

    pub fn toggle_dl_popover(&mut self, cx: &mut Context<Self>) {
        self.dl_popover_open = !self.dl_popover_open;
        if self.dl_popover_open {
            self.refresh_m3u8_tasks(cx);
        }
        cx.notify();
    }

    pub fn close_dl_popover(&mut self, cx: &mut Context<Self>) {
        if self.dl_popover_open {
            self.dl_popover_open = false;
            cx.notify();
        }
    }

    pub fn reset_video_filters(&mut self, cx: &mut Context<Self>) {
        let sort_by = self.video_query.sort_by;
        self.video_query = VideoQuery {
            sort_by,
            ..VideoQuery::default()
        };
        self.recompute_derived();
        cx.notify();
    }

    pub fn set_layout_mode(&mut self, mode: LayoutMode, cx: &mut Context<Self>) {
        self.layout_mode = mode;
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn set_card_size(&mut self, size: CardSize, cx: &mut Context<Self>) {
        self.card_size = size;
        cx.notify();
    }

    pub fn select_video(&mut self, code: String, open_panel: bool, cx: &mut Context<Self>) {
        self.selected_code = Some(code);
        if open_panel {
            self.detail_panel_open = true;
        }
        cx.notify();
    }

    pub fn set_actress_status(&mut self, st: ActressStatusFilter, cx: &mut Context<Self>) {
        self.actress_status = st;
        self.recompute_derived();
        cx.notify();
    }

    pub fn select_actress(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.selected_actress = name;
        self.actress_collab_filter = CollabFilter::All;
        self.recompute_derived();
        cx.notify();
    }

    pub fn set_actress_collab_filter(&mut self, f: CollabFilter, cx: &mut Context<Self>) {
        self.actress_collab_filter = f;
        self.recompute_derived();
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        let collapsed = self.sidebar_collapsed;
        let core = UiRuntime::global(cx).core().clone();
        let _ = core.set_sidebar_collapsed(collapsed);
        cx.notify();
    }

    pub fn toggle_detail_panel(&mut self, cx: &mut Context<Self>) {
        self.detail_panel_open = !self.detail_panel_open;
        cx.notify();
    }

    pub fn close_detail_panel(&mut self, cx: &mut Context<Self>) {
        if self.detail_panel_open {
            self.detail_panel_open = false;
            cx.notify();
        }
    }

    pub fn set_theme(&mut self, pref: ThemePref, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_pref = pref;
        apply_theme(pref, Some(window), cx);
        let core = UiRuntime::global(cx).core().clone();
        if let Err(err) = core.set_theme(pref) {
            self.toast(ToastLevel::Warning, format!("保存主题设置失败：{err}"), cx);
        }
        cx.notify();
    }

    pub fn cycle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_theme(self.theme_pref.cycle(), window, cx);
    }

    // -------------------------------------------------------------------------
    // Async Actions bridged to `AppCore`
    // -------------------------------------------------------------------------

    pub fn pick_library_root(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择包含 .library/ 的片库根目录".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update(cx, |store, cx| {
                    store.set_library_root(dir, cx);
                });
            }
        })
        .detach();
    }

    pub fn set_library_root(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.loading_snapshot = true;
        cx.notify();
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.set_library_root(path).await })
                .await;
            let _ = this.update(cx, |store, cx| {
                store.loading_snapshot = false;
                match res {
                    Ok(Ok(_)) => {
                        store.selected_code = None;
                        store.selected_actress = None;
                        store.toast(ToastLevel::Success, "片库目录已切换并完成扫描", cx);
                        store.refresh_gdrive_status(cx);
                        store.refresh_trash_stats(cx);
                        store.refresh_dl_settings(cx);
                    }
                    Ok(Err(e)) => store.toast(ToastLevel::Error, format!("切换片库失败：{e}"), cx),
                    Err(e) => store.toast(ToastLevel::Error, format!("任务异常：{e}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_snapshot(&mut self, cx: &mut Context<Self>) {
        self.loading_snapshot = true;
        cx.notify();
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let _ = handle
                .spawn(async move { core.refresh_snapshot().await })
                .await;
            let _ = this.update(cx, |store, cx| {
                store.loading_snapshot = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_video_user_meta(
        &mut self,
        code: String,
        patch: VideoUserMetaPatch,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.set_video_user_meta(code, patch).await })
                .await;
            if let Ok(Err(e)) = res {
                let _ = this.update(cx, |s, cx| {
                    s.toast(ToastLevel::Error, format!("更新标记失败：{e}"), cx);
                });
            }
        })
        .detach();
    }

    pub fn set_actress_user_meta(
        &mut self,
        name: String,
        patch: ActressUserMetaPatch,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.set_actress_user_meta(name, patch).await })
                .await;
            if let Ok(Err(e)) = res {
                let _ = this.update(cx, |s, cx| {
                    s.toast(ToastLevel::Error, format!("更新演员状态失败：{e}"), cx);
                });
            }
        })
        .detach();
    }

    pub fn update_video_meta(
        &mut self,
        code: String,
        patch: VideoMetaPatch,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.update_video_meta(code, patch).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => s.toast(ToastLevel::Success, "影片元数据已保存", cx),
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("保存元数据失败：{e}"), cx),
                Err(e) => s.toast(ToastLevel::Error, format!("任务异常：{e}"), cx),
            });
        })
        .detach();
    }

    pub fn update_actress_profile(
        &mut self,
        name: String,
        patch: ActressProfilePatch,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.update_actress_profile(name, patch).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => s.toast(ToastLevel::Success, "演员资料已更新", cx),
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("更新演员资料失败：{e}"), cx),
                Err(e) => s.toast(ToastLevel::Error, format!("任务异常：{e}"), cx),
            });
        })
        .detach();
    }

    pub fn merge_actress(&mut self, from: String, into: String, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        let into_c = into.clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.merge_actress(from, into).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => {
                    s.selected_actress = Some(into_c);
                    s.recompute_derived();
                    s.toast(ToastLevel::Success, "演员合并完成", cx);
                    cx.notify();
                }
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("合并失败：{e}"), cx),
                Err(e) => s.toast(ToastLevel::Error, format!("任务异常：{e}"), cx),
            });
        })
        .detach();
    }

    pub fn pick_video_cover(&mut self, code: String, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择影片封面图片".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(file) = paths.into_iter().next()
            {
                let _ = this.update(cx, |_, cx| {
                    let rt = UiRuntime::global(cx);
                    let core = rt.core().clone();
                    let handle = rt.handle().clone();
                    cx.spawn(async move |this, cx| {
                        let res = handle
                            .spawn(async move { core.set_video_cover_file(code, file).await })
                            .await;
                        let _ = this.update(cx, |s, cx| match res {
                            Ok(Ok(_)) => s.toast(ToastLevel::Success, "封面已替换", cx),
                            Ok(Err(e)) => {
                                s.toast(ToastLevel::Error, format!("替换封面失败：{e}"), cx)
                            }
                            Err(_) => {}
                        });
                    })
                    .detach();
                });
            }
        })
        .detach();
    }

    pub fn pick_actress_avatar(&mut self, name: String, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择演员头像图片".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(file) = paths.into_iter().next()
            {
                let _ = this.update(cx, |_, cx| {
                    let rt = UiRuntime::global(cx);
                    let core = rt.core().clone();
                    let handle = rt.handle().clone();
                    cx.spawn(async move |this, cx| {
                        let res = handle
                            .spawn(async move { core.set_actress_avatar(name, file).await })
                            .await;
                        let _ = this.update(cx, |s, cx| match res {
                            Ok(Ok(_)) => s.toast(ToastLevel::Success, "头像已更新", cx),
                            Ok(Err(e)) => {
                                s.toast(ToastLevel::Error, format!("更新头像失败：{e}"), cx)
                            }
                            Err(_) => {}
                        });
                    })
                    .detach();
                });
            }
        })
        .detach();
    }

    pub fn pick_relocate_video(&mut self, code: String, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("重新定位影片本地文件".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(file) = paths.into_iter().next()
            {
                let _ = this.update(cx, |_, cx| {
                    let rt = UiRuntime::global(cx);
                    let core = rt.core().clone();
                    let handle = rt.handle().clone();
                    cx.spawn(async move |this, cx| {
                        let res = handle
                            .spawn(async move { core.relocate_video(code, file).await })
                            .await;
                        let _ = this.update(cx, |s, cx| match res {
                            Ok(Ok(_)) => s.toast(ToastLevel::Success, "影片路径已重新绑定", cx),
                            Ok(Err(e)) => {
                                s.toast(ToastLevel::Error, format!("重定位失败：{e}"), cx)
                            }
                            Err(_) => {}
                        });
                    })
                    .detach();
                });
            }
        })
        .detach();
    }

    pub fn play_in_system(&mut self, code: String, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.play_in_system(&code).await })
                .await;
            if let Ok(Err(e)) = res {
                let _ = this.update(cx, |s, cx| {
                    s.toast(ToastLevel::Error, format!("启动播放器失败：{e}"), cx);
                });
            }
        })
        .detach();
    }

    pub fn reveal_video_file(&mut self, code: String, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.reveal_video_file(&code).await })
                .await;
            if let Ok(Err(e)) = res {
                let _ = this.update(cx, |s, cx| {
                    s.toast(ToastLevel::Error, format!("定位文件失败：{e}"), cx);
                });
            }
        })
        .detach();
    }

    pub fn open_external_url(&mut self, url: String, cx: &mut Context<Self>) {
        let core = UiRuntime::global(cx).core().clone();
        if let Err(e) = core.open_external_url(&url) {
            self.toast(ToastLevel::Error, format!("打开链接失败：{e}"), cx);
        }
    }

    // -------------------------------------------------------------------------
    // Organize
    // -------------------------------------------------------------------------

    pub fn load_organize_plan(&mut self, cx: &mut Context<Self>) {
        self.organize_loading = true;
        cx.notify();
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.plan_organize().await })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.organize_loading = false;
                match res {
                    Ok(Ok(plan)) => s.organize_plan = Some(plan),
                    Ok(Err(e)) => s.toast(ToastLevel::Error, format!("生成整理方案失败：{e}"), cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn execute_organize(&mut self, cx: &mut Context<Self>) {
        self.organize_loading = true;
        cx.notify();
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.execute_organize().await })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.organize_loading = false;
                match res {
                    Ok(Ok(_)) => {
                        s.organize_plan = None;
                        s.load_organize_plan(cx);
                    }
                    Ok(Err(e)) => s.toast(ToastLevel::Error, format!("执行整理失败：{e}"), cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Clipper & Jobs
    // -------------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn create_clip(
        &mut self,
        code: String,
        start_secs: f64,
        end_secs: f64,
        label: String,
        tier: String,
        target_actress: String,
        accurate: bool,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move {
                    core.create_clip(
                        code,
                        start_secs,
                        end_secs,
                        label,
                        tier,
                        target_actress,
                        accurate,
                    )
                    .await
                })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => s.toast(ToastLevel::Success, "片段裁剪完成", cx),
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("裁剪失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn merge_clips(&mut self, code: String, tier: Option<String>, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.merge_clips(code, tier).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => s.toast(ToastLevel::Success, "片段合并完成", cx),
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("合并失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn cut_exclude_ranges(
        &mut self,
        code: String,
        ranges: Vec<ExcludeRange>,
        accurate: bool,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.cut_exclude_ranges(code, ranges, accurate).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => s.toast(ToastLevel::Success, "剔除区间渲染完成", cx),
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("剔除渲染失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn delete_clip(&mut self, code: String, clip_id: String, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.delete_clip(code, clip_id).await })
                .await;
            if let Ok(Err(e)) = res {
                let _ = this.update(cx, |s, cx| {
                    s.toast(ToastLevel::Error, format!("删除片段失败：{e}"), cx);
                });
            }
        })
        .detach();
    }

    pub fn set_clip_tier(
        &mut self,
        code: String,
        clip_id: String,
        tier: String,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.set_clip_tier(code, clip_id, tier).await })
                .await;
            if let Ok(Err(e)) = res {
                let _ = this.update(cx, |s, cx| {
                    s.toast(ToastLevel::Error, format!("修改分组失败：{e}"), cx);
                });
            }
        })
        .detach();
    }

    pub fn apply_merged_as_main(
        &mut self,
        code: String,
        delete_original: bool,
        use_trash: bool,
        clear_clips: bool,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move {
                    core.apply_merged_as_main(code, delete_original, use_trash, clear_clips)
                        .await
                })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => s.toast(
                    ToastLevel::Success,
                    "已替换为影片主体（原片已入回收站）",
                    cx,
                ),
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("替换主体失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn cancel_job(&mut self, id: &str, cx: &mut Context<Self>) {
        UiRuntime::global(cx).core().jobs().cancel(id);
    }

    pub fn clear_finished_jobs(&mut self, cx: &mut Context<Self>) {
        let core = UiRuntime::global(cx).core().clone();
        core.jobs().clear_finished();
        self.jobs = core.jobs().list();
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // m3u8 Downloader
    // -------------------------------------------------------------------------

    pub fn refresh_m3u8_tasks(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(tasks) = handle
                .spawn(async move { core.list_m3u8_tasks().await })
                .await
            {
                let _ = this.update(cx, |s, cx| {
                    s.m3u8_tasks = tasks;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn enqueue_m3u8(&mut self, items: Vec<AddM3u8ItemReq>, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(tasks) = handle
                .spawn(async move { core.enqueue_m3u8_tasks(items).await })
                .await
            {
                let _ = this.update(cx, |s, cx| {
                    s.m3u8_tasks = tasks;
                    s.toast(ToastLevel::Success, "已加入 m3u8 下载队列", cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn m3u8_action(&mut self, action: M3u8Action, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let err_opt: Option<String> = handle
                .spawn(async move {
                    match action {
                        M3u8Action::Pause(id) => {
                            core.pause_m3u8_task(&id).await;
                            None
                        }
                        M3u8Action::Resume(id) => {
                            core.resume_m3u8_task(&id).await;
                            None
                        }
                        M3u8Action::Retry(id) => {
                            core.retry_m3u8_task(&id).await;
                            None
                        }
                        M3u8Action::Cancel(id) => core
                            .cancel_m3u8_task(&id)
                            .await
                            .err()
                            .map(|e| e.to_string()),
                        M3u8Action::Remove(id) => {
                            core.remove_m3u8_task(&id).await;
                            None
                        }
                        M3u8Action::PauseAll => {
                            core.pause_all_m3u8().await;
                            None
                        }
                        M3u8Action::ResumeAll => {
                            core.resume_all_m3u8().await;
                            None
                        }
                        M3u8Action::ClearFinished => {
                            core.clear_finished_m3u8().await;
                            None
                        }
                    }
                })
                .await
                .unwrap_or(None);

            let _ = this.update(cx, |s, cx| {
                if let Some(err) = err_opt {
                    s.toast(ToastLevel::Error, format!("下载操作失败：{err}"), cx);
                }
                s.refresh_m3u8_tasks(cx);
            });
        })
        .detach();
    }

    pub fn refresh_dl_settings(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(cfg) = handle.spawn(async move { core.dl_settings().await }).await {
                let _ = this.update(cx, |s, cx| {
                    s.dl_settings = cfg;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn save_dl_settings(&mut self, cfg: ClientSettings, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.save_dl_settings(cfg).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(saved)) => {
                    s.dl_settings = saved;
                    s.toast(ToastLevel::Success, "下载配置已保存", cx);
                    cx.notify();
                }
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("保存下载配置失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn check_dl_health(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.check_dl_server_health().await })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.dl_health = Some(match res {
                    Ok(Ok(h)) => Ok(h),
                    Ok(Err(e)) => Err(e.to_string()),
                    Err(e) => Err(e.to_string()),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_client_logs(&mut self, cx: &mut Context<Self>) {
        self.dl_client_logs = UiRuntime::global(cx).core().dl_client_logs(200);
        cx.notify();
    }

    pub fn refresh_remote_logs(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.dl_remote_logs(200).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(lines)) => {
                    s.dl_remote_logs = lines;
                    cx.notify();
                }
                Ok(Err(e)) => s.toast(ToastLevel::Warning, format!("拉取远端日志失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Google Drive & Cloud
    // -------------------------------------------------------------------------

    pub fn refresh_gdrive_status(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(st)) = handle
                .spawn(async move { core.gdrive_status().await })
                .await
            {
                let _ = this.update(cx, |s, cx| {
                    s.gdrive_status = Some(st);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn save_gdrive_config(
        &mut self,
        client_id: String,
        client_secret: Option<String>,
        root_folder: String,
        proxy_url: String,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move {
                    core.save_gdrive_config(client_id, client_secret, root_folder, proxy_url)
                        .await
                })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(st)) => {
                    s.gdrive_status = Some(st);
                    s.toast(
                        ToastLevel::Success,
                        "Google Drive 配置已保存（凭据已入本机钥匙串）",
                        cx,
                    );
                    cx.notify();
                }
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("保存云盘配置失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn authorize_gdrive(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        self.toast(ToastLevel::Info, "已在浏览器打开 Google OAuth 授权页…", cx);
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.authorize_gdrive().await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(st)) => {
                    s.gdrive_status = Some(st);
                    s.toast(ToastLevel::Success, "Google Drive 授权成功", cx);
                    cx.notify();
                }
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("OAuth 授权失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn logout_gdrive(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(st)) = handle
                .spawn(async move { core.logout_gdrive().await })
                .await
            {
                let _ = this.update(cx, |s, cx| {
                    s.gdrive_status = Some(st);
                    s.toast(ToastLevel::Info, "已退出 Google Drive 授权", cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn refresh_upload_sessions(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(sessions)) = handle
                .spawn(async move { core.gdrive_upload_sessions().await })
                .await
            {
                let _ = this.update(cx, |s, cx| {
                    s.upload_sessions = sessions;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn upload_video_to_gdrive(
        &mut self,
        code: String,
        actress: String,
        duration_secs: f64,
        delete_local: bool,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        self.toast(
            ToastLevel::Info,
            format!("开始分片上传 {code} 到 Google Drive"),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move {
                    core.upload_video_to_gdrive(code, actress, duration_secs, delete_local)
                        .await
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.refresh_upload_sessions(cx);
                if let Ok(Err(e)) = res {
                    s.toast(ToastLevel::Error, format!("上传失败：{e}"), cx);
                }
            });
        })
        .detach();
    }

    pub fn pause_gdrive_upload(&mut self, code: &str, cx: &mut Context<Self>) {
        UiRuntime::global(cx).core().pause_gdrive_upload(code);
    }

    pub fn cancel_gdrive_upload(&mut self, code: String, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let _ = handle
                .spawn(async move { core.cancel_gdrive_upload(&code).await })
                .await;
            let _ = this.update(cx, |s, cx| s.refresh_upload_sessions(cx));
        })
        .detach();
    }

    pub fn refresh_remote_files(&mut self, cx: &mut Context<Self>) {
        self.remote_files_loading = true;
        cx.notify();
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.list_gdrive_remote_files().await })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.remote_files_loading = false;
                match res {
                    Ok(Ok(items)) => s.remote_files = items,
                    Ok(Err(e)) => s.toast(ToastLevel::Error, format!("加载云端文件失败：{e}"), cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn delete_local_after_cloud(&mut self, code: String, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.delete_local_video_after_cloud(&code).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => s.toast(ToastLevel::Success, "已删除本地文件，保留云端在线播放", cx),
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("删除本地文件失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn delete_cloud_video(
        &mut self,
        code: String,
        delete_remote: bool,
        cx: &mut Context<Self>,
    ) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.delete_cloud_video(&code, delete_remote).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(_)) => s.toast(ToastLevel::Success, "已清理云端归档", cx),
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("清理云端失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn delete_remote_file(&mut self, file_id: String, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.delete_gdrive_remote_file(file_id).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(())) => {
                    s.toast(ToastLevel::Success, "已删除云端文件", cx);
                    s.refresh_remote_files(cx);
                }
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("删除失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // System / Settings (FFmpeg & Trash)
    // -------------------------------------------------------------------------

    pub fn refresh_ffmpeg_status(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(st)) = handle
                .spawn(async move { core.ffmpeg_status().await })
                .await
            {
                let _ = this.update(cx, |s, cx| {
                    s.ffmpeg_status = Some(st);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn set_ffmpeg_path(&mut self, path: String, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle
                .spawn(async move { core.set_ffmpeg_path(path).await })
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(st)) => {
                    s.ffmpeg_status = Some(st);
                    s.toast(ToastLevel::Success, "FFmpeg 路径已保存并重新检测", cx);
                    cx.notify();
                }
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("保存 FFmpeg 路径失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn set_cpu_encode_only(&mut self, val: bool, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(st)) = handle
                .spawn(async move { core.set_cpu_encode_only(val).await })
                .await
            {
                let _ = this.update(cx, |s, cx| {
                    s.ffmpeg_status = Some(st);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn refresh_trash_stats(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(st)) = handle.spawn(async move { core.trash_stats().await }).await {
                let _ = this.update(cx, |s, cx| {
                    s.trash_stats = Some(st);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn empty_trash(&mut self, cx: &mut Context<Self>) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let res = handle.spawn(async move { core.empty_trash().await }).await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(st)) => {
                    s.trash_stats = Some(st);
                    s.toast(ToastLevel::Success, "回收站已清空", cx);
                    cx.notify();
                }
                Ok(Err(e)) => s.toast(ToastLevel::Error, format!("清空回收站失败：{e}"), cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Event Pump & Hydration
    // -------------------------------------------------------------------------

    fn hydrate_initial_data(store: Entity<Self>, cx: &mut App) {
        let rt = UiRuntime::global(cx);
        let core = rt.core().clone();
        let handle = rt.handle().clone();
        cx.spawn(async move |cx| {
            let (tasks, dl_cfg, ff, gd, trash) = handle
                .spawn(async move {
                    let tasks = core.list_m3u8_tasks().await;
                    let dl_cfg = core.dl_settings().await;
                    let ff = core.ffmpeg_status().await.ok();
                    let gd = core.gdrive_status().await.ok();
                    let trash = core.trash_stats().await.ok();
                    (tasks, dl_cfg, ff, gd, trash)
                })
                .await
                .unwrap_or_default();

            store.update(cx, |s, cx| {
                s.m3u8_tasks = tasks;
                s.dl_settings = dl_cfg;
                s.ffmpeg_status = ff;
                s.gdrive_status = gd;
                s.trash_stats = trash;
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_event(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        match event {
            AppEvent::ThemeChanged(pref) => {
                if self.theme_pref != pref {
                    self.theme_pref = pref;
                    apply_theme(pref, None, cx);
                    cx.notify();
                }
            }
            AppEvent::SnapshotUpdated(snap) => {
                self.loading_snapshot = false;
                self.snapshot = Some(snap);
                self.recompute_derived();
                cx.notify();
            }
            AppEvent::VideoUserUpdated { code, user } => {
                if let Some(arc) = self.snapshot.as_mut() {
                    let snap = Arc::make_mut(arc);
                    if let Some(v) = snap
                        .videos
                        .iter_mut()
                        .find(|v| v.code.eq_ignore_ascii_case(&code))
                    {
                        v.user = *user;
                    }
                    recount_actresses(&snap.videos, &mut snap.actresses);
                }
                self.recompute_derived();
                cx.notify();
            }
            AppEvent::ActressUserUpdated { name, user } => {
                if let Some(arc) = self.snapshot.as_mut() {
                    let snap = Arc::make_mut(arc);
                    if let Some(a) = snap.actresses.iter_mut().find(|a| a.name == name) {
                        a.user = user;
                    }
                }
                self.recompute_derived();
                cx.notify();
            }
            AppEvent::JobUpdated(info) => {
                if let Some(existing) = self.jobs.iter_mut().find(|j| j.id == info.id) {
                    *existing = info;
                } else {
                    self.jobs.insert(0, info);
                }
                cx.notify();
            }
            AppEvent::M3u8TasksUpdated(tasks) => {
                self.m3u8_tasks = tasks;
                cx.notify();
            }
            AppEvent::UploadProgress(payload) => {
                self.upload_progress.insert(payload.code.clone(), payload);
                cx.notify();
            }
            AppEvent::Toast { level, message } => {
                cx.emit(StoreEvent::Toast { level, message });
            }
        }
    }

    fn start_event_pump(store: Entity<Self>, cx: &mut App) {
        let mut rx = UiRuntime::global(cx).core().events().subscribe();
        let handle = UiRuntime::global(cx).handle().clone();

        cx.spawn(async move |cx| {
            loop {
                let recv = handle.spawn(async move {
                    let res = rx.recv().await;
                    (res, rx)
                });
                let Ok((res, next_rx)) = recv.await else {
                    break;
                };
                rx = next_rx;

                match res {
                    Ok(event) => {
                        store.update(cx, |this, cx| {
                            this.apply_event(event, cx);
                        });
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!("UI event pump lagged by {skipped} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .detach();
    }
}

pub enum M3u8Action {
    Pause(String),
    Resume(String),
    Retry(String),
    Cancel(String),
    Remove(String),
    PauseAll,
    ResumeAll,
    ClearFinished,
}
