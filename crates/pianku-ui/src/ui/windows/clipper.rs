//! Independent Minimalist Light-Mode GPUI Video Player & Dual-Track Clipper Workbench.
//!
//! - Pure Light Mode design: crisp `#FFFFFF` / `#F7F8FA` surfaces, `#1A1D23` icons/text,
//!   delicate `#E2E6EE` hairline borders, prominent circular blue Play/Pause button,
//!   full-width seek bar with timecodes on both ends, interactive volume slider, and engine footer.
//! - Dedicated Player Window (`clipper_mode = false`): zero sidebars, zero clutter.
//! - Dedicated Clipper Window (`clipper_mode = true`): Light Mode dual-track timeline + segment list.

use crate::format::{fmt_bytes, fmt_duration, fmt_timecode};
use crate::mpv_player::MpvPlayer;
use crate::runtime::UiRuntime;
use crate::state::AppStore;
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ObjectFit, ParentElement, Render, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, StyledImage as _, Subscription, Window, canvas,
    component::{
        Icon, Sizable as _, TitleBar, h_flex,
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, img,
    prelude::FluentBuilder as _,
    px, relative, rgb, rgba,
};
use pianku_core::clipper::ExcludeRange;
use pianku_core::config::PianKuConfig;
use pianku_core::model::VideoSegmentMark;
use pianku_core::store::VideoUserMetaPatch;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const TIERS: [(&str, &str, u32); 4] = [
    ("highlight", "★ 精华", 0xD97706),
    ("keep", "📌 非精华", 0xDB2777),
    ("sfw", "🌿 纯素", 0x16A34A),
    ("boring", "🚫 无聊", 0x64748B),
];

fn tier_meta(tier: &str) -> (&'static str, u32) {
    match tier {
        "highlight" => ("★ 精华", 0xD97706),
        "keep" | "non_highlight" => ("📌 非精华", 0xDB2777),
        "sfw" | "plain" => ("🌿 纯素", 0x16A34A),
        "boring" | "trim" => ("🚫 无聊", 0x64748B),
        _ => ("★ 精华", 0xD97706),
    }
}

fn canonical_tier(tier: &str) -> &'static str {
    match tier {
        "highlight" => "highlight",
        "keep" | "non_highlight" => "keep",
        "sfw" | "plain" => "sfw",
        "boring" | "trim" => "boring",
        _ => "highlight",
    }
}

/// Crisp dark-cinema flat button (for clipper actions & titlebar pills).
fn light_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let base = h_flex()
        .id(id.into())
        .h(px(26.0))
        .px(px(9.0))
        .rounded(px(6.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_xs()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .border_1();

    if active {
        base.bg(rgb(0x60A5FA))
            .border_color(rgb(0x60A5FA))
            .text_color(rgb(0x0F172A))
            .hover(|s| s.bg(rgb(0x93C5FD)))
            .child(label.into())
    } else {
        base.bg(rgb(0x22252E))
            .border_color(rgb(0x2F3441))
            .text_color(rgb(0xCBD5E1))
            .hover(|s| s.bg(rgb(0x2C303C)).text_color(rgb(0xF8FAFC)))
            .child(label.into())
    }
}

/// Crisp monochrome inline SVG icon helper (eliminates chunky Windows emojis).
fn vec_icon(svg_bytes: &'static [u8], size_px: f32) -> Icon {
    Icon::default().data(svg_bytes).w(px(size_px)).h(px(size_px))
}

const SVG_PLAY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M7.5 5.25a1 1 0 0 1 1.5-.86l10.5 6.75a1 1 0 0 1 0 1.72L9 19.61a1 1 0 0 1-1.5-.86V5.25Z"/></svg>"#;
const SVG_PAUSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="6.5" y="5" width="3.8" height="14" rx="1.2"/><rect x="13.7" y="5" width="3.8" height="14" rx="1.2"/></svg>"#;
const SVG_SKIP_BACK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 5v14"/><path d="M18 6 9 12l9 6V6Z" fill="currentColor" stroke="none"/></svg>"#;
const SVG_SKIP_FWD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M18 5v14"/><path d="M6 6l9 6-9 6V6Z" fill="currentColor" stroke="none"/></svg>"#;
const SVG_REWIND: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/></svg>"#;
const SVG_FORWARD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/></svg>"#;
const SVG_REPEAT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/></svg>"#;
const SVG_VOL_ON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/></svg>"#;
const SVG_VOL_MUTE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="m22 9-6 6"/><path d="m16 9 6 6"/></svg>"#;
const SVG_FULLSCREEN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M21 8V5a2 2 0 0 0-2-2h-3"/><path d="M3 16v3a2 2 0 0 0 2 2h3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/></svg>"#;
const SVG_SCISSORS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M20 4 8.12 15.88"/><path d="M14.47 14.48 20 20"/><path d="M8.12 8.12 12 12"/></svg>"#;
const SVG_EXTERNAL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/></svg>"#;
const SVG_WIN_MIN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"><path d="M3.5 8h9"/></svg>"#;
const SVG_WIN_MAX: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><rect x="3.5" y="3.5" width="9" height="9" rx="1"/></svg>"#;
const SVG_WIN_RESTORE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><rect x="3" y="5" width="8" height="8" rx="1"/><path d="M5.5 5V3.8A1 1 0 0 1 6.5 2.8h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H11"/></svg>"#;
const SVG_WIN_CLOSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="m4 4 8 8"/><path d="m12 4-8 8"/></svg>"#;

/// Clean Fluent icon button (vector SVG, no colored emoji blocks).
fn svg_btn(
    id: impl Into<SharedString>,
    svg_bytes: &'static [u8],
    icon_size: f32,
    active: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    h_flex()
        .id(id.into())
        .w(px(34.0))
        .h(px(34.0))
        .rounded(px(7.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| {
            el.bg(rgba(0xF9731626)).text_color(rgb(0xFB923C))
        })
        .when(!active, |el| {
            el.text_color(rgb(0xE4E4E7))
                .hover(|s| s.bg(rgba(0xFFFFFF14)).text_color(rgb(0xFFFFFF)))
        })
        .child(vec_icon(svg_bytes, icon_size))
}

/// Clean borderless text-pill button (e.g. speed trigger `1 × ▴`).
fn icon_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    h_flex()
        .id(id.into())
        .h(px(32.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_xs()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .when(active, |el| {
            el.bg(rgba(0xF9731626)).text_color(rgb(0xFB923C))
        })
        .when(!active, |el| {
            el.text_color(rgb(0xE4E4E7))
                .hover(|s| s.bg(rgba(0xFFFFFF14)).text_color(rgb(0xFFFFFF)))
        })
        .child(label.into())
}

const SPEED_OPTIONS: [f64; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];

fn toggle_maximize_window(window: &mut Window) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SW_MAXIMIZE, SW_RESTORE, ShowWindowAsync,
        };
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(h) = handle.as_raw()
        {
            let cmd = if window.is_maximized() {
                SW_RESTORE
            } else {
                SW_MAXIMIZE
            };
            unsafe {
                ShowWindowAsync(h.hwnd.get() as HWND, cmd);
            }
            return;
        }
    }
    window.zoom_window();
}

fn fmt_speed(s: f64) -> String {
    if (s - s.round()).abs() < 0.01 {
        format!("{} ×", s.round() as i32)
    } else if (s * 10.0 - (s * 10.0).round()).abs() < 0.01 {
        format!("{s:.1} ×")
    } else {
        format!("{s:.2} ×")
    }
}

pub struct ClipperWindow {
    code: String,
    store: Entity<AppStore>,
    focus_handle: FocusHandle,
    player: Rc<RefCell<Option<MpvPlayer>>>,
    player_error: Option<String>,
    current_frame: Option<Arc<RenderImage>>,
    stale_frames: Vec<Arc<RenderImage>>,
    video_px_size: Rc<RefCell<(u32, u32)>>,
    label_input: Entity<InputState>,
    current_secs: f64,
    duration_secs: f64,
    last_saved_secs: f64,
    live_pos_bits: Arc<AtomicU64>,
    live_dur_bits: Arc<AtomicU64>,
    core_ref: Arc<pianku_app::AppCore>,
    rt_handle: tokio::runtime::Handle,
    paused: bool,
    muted: bool,
    loop_file: bool,
    volume: f64,
    speed: f64,
    speed_menu_open: bool,
    controls_visible: bool,
    pointer_inside: bool,
    window_active: bool,
    last_activity: std::time::Instant,
    scrubbing: bool,
    vol_dragging: bool,
    scrub_bar_x: Rc<RefCell<(f32, f32)>>,
    vol_bar_x: Rc<RefCell<(f32, f32)>>,
    last_preview_seek: std::time::Instant,
    start_secs: f64,
    end_secs: f64,
    tier: String,
    tier_filter: String,
    accurate: bool,
    clipper_mode: bool,
    clipper_open: bool,
    sidebar_open: bool,
    _sub: Subscription,
    _act_sub: Subscription,
}

impl Drop for ClipperWindow {
    fn drop(&mut self) {
        let pos = f64::from_bits(self.live_pos_bits.load(Ordering::Relaxed));
        let dur = f64::from_bits(self.live_dur_bits.load(Ordering::Relaxed));
        if pos > 1.0 {
            let watched = dur > 10.0 && (pos / dur) >= 0.90;
            let core = Arc::clone(&self.core_ref);
            let code = self.code.clone();
            self.rt_handle.spawn(async move {
                let _ = core
                    .set_video_user_meta(
                        code,
                        VideoUserMetaPatch {
                            playback_pos_secs: Some(pos),
                            watched: if watched { Some(true) } else { None },
                            ..Default::default()
                        },
                    )
                    .await;
            });
        }
    }
}

impl Focusable for ClipperWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ClipperWindow {
    pub fn new(
        code: String,
        clipper_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = AppStore::global(cx);
        let core = UiRuntime::global(cx).core().clone();
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let video = store.read(cx).video_by_code(&code).cloned();
        let initial_dur = video
            .as_ref()
            .map(|v| v.duration_secs)
            .filter(|&d| d > 0.0)
            .unwrap_or(60.0);

        // Remembered playback position (resume if > 5s and not near the very end)
        let saved_pos = video
            .as_ref()
            .map(|v| v.user.playback_pos_secs)
            .unwrap_or(0.0);
        let resume_pos = if saved_pos > 5.0 && (initial_dur <= 20.0 || saved_pos < initial_dur - 15.0)
        {
            saved_pos
        } else {
            0.0
        };

        // Remembered player volume, mute & playback speed from settings.json
        let app_cfg = PianKuConfig::load();
        let init_vol = if app_cfg.player_volume.is_finite() {
            app_cfg.player_volume.clamp(0.0, 100.0)
        } else {
            100.0
        };
        let init_muted = app_cfg.player_muted;
        let init_speed = if app_cfg.player_speed.is_finite() && app_cfg.player_speed >= 0.25 {
            app_cfg.player_speed.clamp(0.25, 4.0)
        } else {
            1.0
        };

        let media_target = video
            .as_ref()
            .filter(|v| v.file_status == "available")
            .and_then(|v| v.file_path.clone())
            .filter(|p| std::path::Path::new(p).is_file())
            .unwrap_or_else(|| {
                format!(
                    "{}/video/{}?token={}",
                    core.media_base_url(),
                    urlencoding::encode(&code.to_ascii_uppercase()),
                    urlencoding::encode(core.media_token())
                )
            });

        let (player_opt, player_error) = match MpvPlayer::new(
            &media_target,
            resume_pos,
            init_vol,
            init_muted,
            init_speed,
        ) {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let player = Rc::new(RefCell::new(player_opt));

        let label_input = cx.new(|cx| InputState::new(window, cx).placeholder("备注(可选)"));
        let sub = cx.observe(&store, |_, _, cx| cx.notify());
        let act_sub = cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            this.window_active = active;
            if active {
                this.last_activity = std::time::Instant::now();
                this.controls_visible = true;
            } else if !this.clipper_mode && !this.paused {
                this.speed_menu_open = false;
                this.controls_visible = false;
            }
            cx.notify();
        });

        let live_pos_bits = Arc::new(AtomicU64::new(resume_pos.to_bits()));
        let live_dur_bits = Arc::new(AtomicU64::new(initial_dur.to_bits()));

        let rt = UiRuntime::global(cx).handle().clone();
        let rt_poll = rt.clone();
        cx.spawn(async move |this, cx| {
            let mut last_persist = std::time::Instant::now();
            let mut tick: u64 = 0;
            loop {
                let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                rt_poll.spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(16)).await;
                    let _ = tx.send(());
                });
                if rx.await.is_err() {
                    break;
                }
                tick = tick.wrapping_add(1);
                let poll_props = tick % 5 == 0;
                let should_persist = last_persist.elapsed() >= std::time::Duration::from_secs(5);
                let alive = this
                    .update(cx, |win, cx| {
                        let mut changed = false;
                        let mut just_paused = false;

                        // 60fps zero-conversion BGRA video frame pump (0% CPU when paused!)
                        let (vw, vh) = *win.video_px_size.borrow();
                        if vw >= 64 && vh >= 64 {
                            let next_frame = win
                                .player
                                .borrow_mut()
                                .as_mut()
                                .and_then(|mpv| mpv.render_frame_if_needed(vw, vh));
                            if let Some(frame) = next_frame {
                                if let Some(old) = win.current_frame.replace(frame) {
                                    win.stale_frames.push(old);
                                }
                                changed = true;
                            }
                        }

                        if poll_props {
                            if let Some(mpv) = win.player.borrow().as_ref() {
                                if !win.scrubbing
                                    && let Some(pos) = mpv.time_pos()
                                    && (pos - win.current_secs).abs() >= 0.05
                                {
                                    win.current_secs = pos;
                                    win.live_pos_bits.store(pos.to_bits(), Ordering::Relaxed);
                                    changed = true;
                                }
                                if let Some(dur) = mpv.duration()
                                    && (dur - win.duration_secs).abs() >= 0.5
                                {
                                    win.duration_secs = dur;
                                    win.live_dur_bits.store(dur.to_bits(), Ordering::Relaxed);
                                    changed = true;
                                }
                                let p = mpv.is_paused();
                                if p != win.paused {
                                    if p {
                                        just_paused = true;
                                        win.controls_visible = true;
                                        win.last_activity = std::time::Instant::now();
                                    }
                                    win.paused = p;
                                    changed = true;
                                }
                                let m = mpv.is_muted();
                                if m != win.muted {
                                    win.muted = m;
                                    changed = true;
                                }
                            }
                            // Win11 Media Player auto-hide logic: retract controls when idle or unfocused while playing
                            if !win.clipper_mode
                                && !win.paused
                                && !win.speed_menu_open
                                && !win.scrubbing
                                && !win.vol_dragging
                                && win.controls_visible
                            {
                                let idle_timeout = if win.pointer_inside && win.window_active {
                                    std::time::Duration::from_millis(2500)
                                } else {
                                    std::time::Duration::from_millis(350)
                                };
                                if win.last_activity.elapsed() >= idle_timeout {
                                    win.controls_visible = false;
                                    changed = true;
                                }
                            }
                            if just_paused || (should_persist && !win.paused) {
                                win.persist_playback_pos(cx);
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if should_persist {
                    last_persist = std::time::Instant::now();
                }
                if !alive {
                    break;
                }
            }
        })
        .detach();

        Self {
            code,
            store,
            focus_handle,
            player,
            player_error,
            current_frame: None,
            stale_frames: Vec::new(),
            video_px_size: Rc::new(RefCell::new((1040, 600))),
            label_input,
            current_secs: resume_pos,
            duration_secs: initial_dur,
            last_saved_secs: resume_pos,
            live_pos_bits,
            live_dur_bits,
            core_ref: core,
            rt_handle: rt,
            paused: false,
            muted: init_muted,
            loop_file: false,
            volume: init_vol,
            speed: init_speed,
            speed_menu_open: false,
            controls_visible: true,
            pointer_inside: true,
            window_active: true,
            last_activity: std::time::Instant::now(),
            scrubbing: false,
            vol_dragging: false,
            scrub_bar_x: Rc::new(RefCell::new((84.0, 400.0))),
            vol_bar_x: Rc::new(RefCell::new((400.0, 76.0))),
            last_preview_seek: std::time::Instant::now(),
            start_secs: resume_pos,
            end_secs: (resume_pos + 60.0).min(initial_dur),
            tier: "highlight".into(),
            tier_filter: "all".into(),
            accurate: false,
            clipper_mode,
            clipper_open: clipper_mode,
            sidebar_open: clipper_mode,
            _sub: sub,
            _act_sub: act_sub,
        }
    }

    fn note_activity(&mut self, cx: &mut Context<Self>) {
        self.last_activity = std::time::Instant::now();
        if !self.controls_visible {
            self.controls_visible = true;
            cx.notify();
        }
    }

    fn apply_speed(&mut self, spd: f64, cx: &mut Context<Self>) {
        self.speed = spd;
        self.speed_menu_open = false;
        self.note_activity(cx);
        if let Some(mpv) = self.player.borrow_mut().as_mut() {
            mpv.set_speed(spd);
        }
        self.save_audio_speed_prefs();
        cx.notify();
    }

    fn persist_playback_pos(&mut self, cx: &mut Context<Self>) {
        if self.current_secs <= 1.0 || (self.current_secs - self.last_saved_secs).abs() < 1.0 {
            return;
        }
        self.last_saved_secs = self.current_secs;
        let watched = self.duration_secs > 10.0 && (self.current_secs / self.duration_secs) >= 0.90;
        let code = self.code.clone();
        let pos = self.current_secs;
        self.store.update(cx, |s, cx| {
            s.set_video_user_meta(
                code,
                VideoUserMetaPatch {
                    playback_pos_secs: Some(pos),
                    watched: if watched { Some(true) } else { None },
                    ..Default::default()
                },
                cx,
            );
        });
    }

    fn save_audio_speed_prefs(&self) {
        let vol = self.volume;
        let muted = self.muted;
        let speed = self.speed;
        self.rt_handle.spawn_blocking(move || {
            let mut cfg = PianKuConfig::load();
            cfg.player_volume = vol;
            cfg.player_muted = muted;
            cfg.player_speed = speed;
            let _ = cfg.save();
        });
    }

    fn seek_to(&mut self, secs: f64, cx: &mut Context<Self>) {
        let clamped = secs.clamp(0.0, self.duration_secs.max(1.0));
        self.current_secs = clamped;
        if let Some(mpv) = self.player.borrow_mut().as_mut() {
            mpv.seek_absolute(clamped);
        }
        cx.notify();
    }

    fn seek_preview_to(&mut self, secs: f64, force: bool, cx: &mut Context<Self>) {
        let clamped = secs.clamp(0.0, self.duration_secs.max(1.0));
        self.current_secs = clamped;
        self.live_pos_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
        if force || self.last_preview_seek.elapsed() >= std::time::Duration::from_millis(55) {
            self.last_preview_seek = std::time::Instant::now();
            if let Some(mpv) = self.player.borrow_mut().as_mut() {
                mpv.seek_preview(clamped);
            }
        }
        cx.notify();
    }

    fn set_volume_live(&mut self, vol: f64, persist: bool, cx: &mut Context<Self>) {
        self.volume = vol.clamp(0.0, 100.0);
        if let Some(mpv) = self.player.borrow().as_ref() {
            if self.volume > 0.0 && self.muted {
                self.muted = false;
                mpv.set_mute(false);
            }
            mpv.set_volume(self.volume);
        }
        if persist {
            self.save_audio_speed_prefs();
        }
        cx.notify();
    }

    fn seek_by(&mut self, delta: f64, cx: &mut Context<Self>) {
        if let Some(mpv) = self.player.borrow_mut().as_mut() {
            mpv.seek_relative(delta);
        }
        self.current_secs = (self.current_secs + delta).clamp(0.0, self.duration_secs.max(1.0));
        cx.notify();
    }

    fn set_volume_to(&mut self, vol: f64, cx: &mut Context<Self>) {
        self.volume = vol.clamp(0.0, 100.0);
        if let Some(mpv) = self.player.borrow().as_ref() {
            if self.volume > 0.0 && self.muted {
                self.muted = false;
                mpv.set_mute(false);
            }
            mpv.set_volume(self.volume);
        }
        self.save_audio_speed_prefs();
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.note_activity(cx);
        let key = ev.keystroke.key.as_str();
        let shift = ev.keystroke.modifiers.shift;
        match key {
            "space" => {
                if let Some(mpv) = self.player.borrow().as_ref() {
                    self.paused = mpv.toggle_pause();
                    cx.notify();
                }
            }
            "left" => self.seek_by(if shift { -30.0 } else { -5.0 }, cx),
            "right" => self.seek_by(if shift { 30.0 } else { 5.0 }, cx),
            "up" => self.set_volume_to(self.volume + 10.0, cx),
            "down" => self.set_volume_to(self.volume - 10.0, cx),
            "f" => window.toggle_fullscreen(),
            "," => {
                if let Some(mpv) = self.player.borrow_mut().as_mut() {
                    mpv.frame_back_step();
                    self.paused = true;
                    cx.notify();
                }
            }
            "." => {
                if let Some(mpv) = self.player.borrow_mut().as_mut() {
                    mpv.frame_step();
                    self.paused = true;
                    cx.notify();
                }
            }
            "m" => {
                self.muted = !self.muted;
                if let Some(mpv) = self.player.borrow().as_ref() {
                    mpv.set_mute(self.muted);
                }
                self.save_audio_speed_prefs();
                cx.notify();
            }
            "i" if self.clipper_mode => {
                self.start_secs = self.current_secs;
                if self.end_secs <= self.start_secs {
                    self.end_secs = (self.start_secs + 30.0).min(self.duration_secs);
                }
                cx.notify();
            }
            "o" if self.clipper_mode => {
                self.end_secs = self.current_secs;
                if self.start_secs >= self.end_secs {
                    self.start_secs = (self.end_secs - 30.0).max(0.0);
                }
                cx.notify();
            }
            "escape" if self.speed_menu_open => {
                self.speed_menu_open = false;
                cx.notify();
            }
            _ => {}
        }
    }
}

impl Render for ClipperWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Free previous video frame GPU textures immediately so VRAM stays flat
        for old in self.stale_frames.drain(..) {
            let _ = window.drop_image(old);
        }
        let state = self.store.read(cx);
        let video = state.video_by_code(&self.code).cloned();

        let title_text = video
            .as_ref()
            .map(|v| v.title.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.code.clone());
        let actress_text = video
            .as_ref()
            .map(|v| v.actress.clone())
            .unwrap_or_default();
        let size_text = video
            .as_ref()
            .map(|v| fmt_bytes(v.size_bytes))
            .unwrap_or_else(|| "—".into());
        let duration = self.duration_secs.max(1.0);
        let clips = video
            .as_ref()
            .map(|v| v.user.clips.clone())
            .unwrap_or_default();
        let segments = video
            .as_ref()
            .map(|v| v.user.segments.clone())
            .unwrap_or_default();
        let boring_ranges: Vec<ExcludeRange> = segments
            .iter()
            .filter(|s| canonical_tier(&s.tier) == "boring" && s.end_secs > s.start_secs)
            .map(|s| ExcludeRange {
                start_secs: s.start_secs,
                end_secs: s.end_secs,
            })
            .collect();
        let has_merged = video
            .as_ref()
            .is_some_and(|v| !v.user.merged_preview_rel.is_empty());

        let running_clip_jobs: Vec<_> = state
            .jobs
            .iter()
            .filter(|j| j.code.eq_ignore_ascii_case(&self.code) && !j.status.is_terminal())
            .cloned()
            .collect();

        // Responsive layout breakpoints & canvas-synced bounds for native libmpv child HWND
        let vp = window.viewport_size();
        let win_w: f32 = vp.width.into();
        let scale = window.scale_factor();
        let titlebar_h = 40.0f32;
        let controls_h = 92.0f32;
        let deck_h = if self.clipper_open { 174.0f32 } else { 0.0f32 };
        let sidebar_w = if self.sidebar_open {
            (win_w * 0.28).clamp(260.0, 316.0)
        } else {
            0.0f32
        };
        let left_w = (win_w - sidebar_w).max(320.0);
        let show_title_text = win_w >= 580.0;
        let show_sys_btn = win_w >= 520.0;
        let show_left_info = left_w >= 760.0;
        let show_frame_btns = left_w >= 620.0;
        let show_vol_slider = left_w >= 540.0;
        let video_size_for_canvas = Rc::clone(&self.video_px_size);

        let play_frac = (self.current_secs / duration).clamp(0.0, 1.0) as f32;
        let vol_frac = if self.muted {
            0.0
        } else {
            (self.volume / 100.0).clamp(0.0, 1.0) as f32
        };
        let sel_start_frac = (self.start_secs / duration).clamp(0.0, 1.0) as f32;
        let sel_end_frac = (self.end_secs / duration).clamp(sel_start_frac as f64, 1.0) as f32;
        let sel_span_secs = (self.end_secs - self.start_secs).max(0.0);

        let filtered_segments: Vec<_> = segments
            .iter()
            .filter(|c| self.tier_filter == "all" || canonical_tier(&c.tier) == self.tier_filter)
            .cloned()
            .collect();
        let segments_for_add = segments.clone();
        let segments_for_del = segments.clone();

        let code_sys = self.code.clone();
        let st_sys = self.store.clone();
        let code_merge = self.code.clone();
        let st_merge = self.store.clone();
        let code_exclude = self.code.clone();
        let st_exclude = self.store.clone();
        let code_replace = self.code.clone();
        let st_replace = self.store.clone();
        let code_add_seg = self.code.clone();
        let st_add_seg = self.store.clone();

        let show_controls = self.clipper_mode
            || self.paused
            || self.speed_menu_open
            || self.scrubbing
            || self.vol_dragging
            || self.controls_visible;
        let scrub_bar_for_canvas = Rc::clone(&self.scrub_bar_x);
        let vol_bar_for_canvas = Rc::clone(&self.vol_bar_x);

        let build_control_bar = |floating: bool, cx: &mut Context<Self>| {
            let bar = v_flex()
                .h(px(controls_h))
                .px_4()
                .py_2p5()
                .gap_2()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .when(floating, |el| {
                    el.absolute()
                        .bottom(px(14.0))
                        .left(px(16.0))
                        .right(px(16.0))
                        .rounded(px(12.0))
                        .bg(rgba(0x101014CC))
                        .border_1()
                        .border_color(rgba(0xFFFFFF1E))
                })
                .when(!floating, |el| {
                    el.w_full()
                        .bg(rgb(0x111113))
                        .border_t_1()
                        .border_color(rgb(0x222226))
                });

            let scrub_c = Rc::clone(&scrub_bar_for_canvas);
            let vol_c = Rc::clone(&vol_bar_for_canvas);
            let title_c = title_text.clone();
            let actress_c = actress_text.clone();
            let size_c = size_text.clone();

            bar
                // Row 1: Draggable Win11 Orange Progress Bar with Live Preview
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .w(px(58.0))
                                .flex_shrink_0()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(if self.scrubbing {
                                    rgb(0xFB923C)
                                } else {
                                    rgb(0xF4F4F5)
                                })
                                .child(fmt_timecode(self.current_secs)),
                        )
                        .child(
                            div()
                                .id("mpv-light-scrub-bar")
                                .relative()
                                .flex_1()
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.note_activity(cx);
                                        this.scrubbing = true;
                                        let (bx, bw) = *this.scrub_bar_x.borrow();
                                        if bw > 4.0 {
                                            let mx: f32 = ev.position.x.into();
                                            let frac = ((mx - bx) / bw).clamp(0.0, 1.0) as f64;
                                            this.seek_preview_to(frac * duration, true, cx);
                                        }
                                    }),
                                )
                                .child(
                                    canvas(
                                        |_, _, _| {},
                                        move |bounds, _, _, _| {
                                            let x: f32 = bounds.origin.x.into();
                                            let w: f32 = bounds.size.width.into();
                                            *scrub_c.borrow_mut() = (x, w);
                                        },
                                    )
                                    .absolute()
                                    .inset_0()
                                    .size_full(),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(if self.scrubbing { 5.0 } else { 4.0 }))
                                        .rounded(px(999.0))
                                        .bg(rgba(0xFFFFFF33))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(play_frac))
                                                .bg(rgb(0xF97316)),
                                        ),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left(relative(play_frac))
                                        .ml(px(if self.scrubbing { -7.5 } else { -6.5 }))
                                        .w(px(if self.scrubbing { 15.0 } else { 13.0 }))
                                        .h(px(if self.scrubbing { 15.0 } else { 13.0 }))
                                        .rounded(px(999.0))
                                        .bg(rgb(0xF97316))
                                        .border_2()
                                        .border_color(if self.scrubbing {
                                            rgb(0xFFFFFF)
                                        } else {
                                            rgb(0x18181B)
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .w(px(58.0))
                                .flex_shrink_0()
                                .text_right()
                                .text_xs()
                                .text_color(rgb(0xD4D4D8))
                                .child(fmt_timecode(duration)),
                        ),
                )
                // Row 2: Title | Transport Controls | Speed (with Pure-GPUI Upward Menu) + Volume + Fullscreen
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .when(show_left_info, |el| {
                            el.child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(rgb(0xFFFFFF))
                                            .truncate()
                                            .child(format!("{} {}", self.code, title_c)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0xD4D4D8))
                                            .truncate()
                                            .child(format!(
                                                "{} · {}",
                                                if actress_c.is_empty() {
                                                    "本地影片"
                                                } else {
                                                    &actress_c
                                                },
                                                size_c
                                            )),
                                    ),
                            )
                        })
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .flex_shrink_0()
                                .when(show_frame_btns, |el| {
                                    el.child(
                                        svg_btn("mpv-fback", SVG_SKIP_BACK, 16.0, false).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.note_activity(cx);
                                                if let Some(mpv) = this.player.borrow_mut().as_mut() {
                                                    mpv.frame_back_step();
                                                    this.paused = true;
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    )
                                })
                                .child(
                                    h_flex()
                                        .id("mpv-back10")
                                        .h(px(34.0))
                                        .px(px(7.0))
                                        .gap_0p5()
                                        .rounded(px(7.0))
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(0xF4F4F5))
                                        .hover(|s| {
                                            s.bg(rgba(0xFFFFFF1C)).text_color(rgb(0xFFFFFF))
                                        })
                                        .child(vec_icon(SVG_REWIND, 15.0))
                                        .child(div().text_xs().child("10"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.note_activity(cx);
                                            this.seek_by(-10.0, cx);
                                        })),
                                )
                                .child(
                                    h_flex()
                                        .id("mpv-play-circle")
                                        .w(px(40.0))
                                        .h(px(40.0))
                                        .rounded(px(999.0))
                                        .bg(rgba(0x1C1C20D8))
                                        .border_2()
                                        .border_color(rgb(0xF97316))
                                        .hover(|s| {
                                            s.bg(rgba(0x2B211CE8)).border_color(rgb(0xFB923C))
                                        })
                                        .text_color(rgb(0xFFFFFF))
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.note_activity(cx);
                                            if let Some(mpv) = this.player.borrow().as_ref() {
                                                this.paused = mpv.toggle_pause();
                                                cx.notify();
                                            }
                                        }))
                                        .child(vec_icon(
                                            if self.paused { SVG_PLAY } else { SVG_PAUSE },
                                            18.0,
                                        )),
                                )
                                .child(
                                    h_flex()
                                        .id("mpv-fwd10")
                                        .h(px(34.0))
                                        .px(px(7.0))
                                        .gap_0p5()
                                        .rounded(px(7.0))
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(0xF4F4F5))
                                        .hover(|s| {
                                            s.bg(rgba(0xFFFFFF1C)).text_color(rgb(0xFFFFFF))
                                        })
                                        .child(div().text_xs().child("30"))
                                        .child(vec_icon(SVG_FORWARD, 15.0))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.note_activity(cx);
                                            this.seek_by(30.0, cx);
                                        })),
                                )
                                .when(show_frame_btns, |el| {
                                    el.child(
                                        svg_btn("mpv-ffwd", SVG_SKIP_FWD, 16.0, false).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.note_activity(cx);
                                                if let Some(mpv) = this.player.borrow_mut().as_mut() {
                                                    mpv.frame_step();
                                                    this.paused = true;
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    )
                                })
                                .child(
                                    svg_btn("mpv-loop", SVG_REPEAT, 15.5, self.loop_file).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.note_activity(cx);
                                            this.loop_file = !this.loop_file;
                                            if let Some(mpv) = this.player.borrow().as_ref() {
                                                mpv.set_loop_file(this.loop_file);
                                            }
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .justify_end()
                                .items_center()
                                .gap_1()
                                // Pure-GPUI Upward Vertical Speed Selector (ZERO coordinate math, ALWAYS aligned!)
                                .child(
                                    div()
                                        .relative()
                                        .child(
                                            icon_btn(
                                                "mpv-speed",
                                                format!(
                                                    "{} {}",
                                                    fmt_speed(self.speed),
                                                    if self.speed_menu_open { "▾" } else { "▴" }
                                                ),
                                                self.speed_menu_open
                                                    || (self.speed - 1.0).abs() > 0.02,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.note_activity(cx);
                                                this.speed_menu_open = !this.speed_menu_open;
                                                cx.notify();
                                            })),
                                        )
                                        .when(self.speed_menu_open, |el| {
                                            el.child(
                                                v_flex()
                                                    .id("win11-speed-menu")
                                                    .absolute()
                                                    .bottom(px(46.0))
                                                    .right(px(-14.0))
                                                    .w(px(110.0))
                                                    .p(px(6.0))
                                                    .gap(px(2.0))
                                                    .rounded(px(10.0))
                                                    .bg(rgba(0x1C1C20EB))
                                                    .border_1()
                                                    .border_color(rgba(0xFFFFFF24))
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation();
                                                    })
                                                    .children(SPEED_OPTIONS.iter().enumerate().map(
                                                        |(idx, &spd)| {
                                                            let active =
                                                                (self.speed - spd).abs() < 0.02;
                                                            h_flex()
                                                                .id(SharedString::from(format!(
                                                                    "w11-spd-{idx}"
                                                                )))
                                                                .w_full()
                                                                .h(px(30.0))
                                                                .px(px(10.0))
                                                                .rounded(px(6.0))
                                                                .items_center()
                                                                .justify_start()
                                                                .gap_2()
                                                                .cursor_pointer()
                                                                .text_xs()
                                                                .font_weight(if active {
                                                                    gpui_kit::FontWeight::SEMIBOLD
                                                                } else {
                                                                    gpui_kit::FontWeight::NORMAL
                                                                })
                                                                .when(active, |s| {
                                                                    s.bg(rgba(0xFFFFFF1C))
                                                                        .text_color(rgb(0xFFFFFF))
                                                                        .child(
                                                                            div()
                                                                                .w(px(3.0))
                                                                                .h(px(14.0))
                                                                                .rounded(px(2.0))
                                                                                .bg(rgb(0xF97316)),
                                                                        )
                                                                })
                                                                .when(!active, |s| {
                                                                    s.text_color(rgb(0xE4E4E7))
                                                                        .hover(|h| {
                                                                            h.bg(rgba(0xFFFFFF12))
                                                                                .text_color(rgb(
                                                                                    0xFFFFFF,
                                                                                ))
                                                                        })
                                                                        .child(
                                                                            div()
                                                                                .w(px(3.0))
                                                                                .h(px(14.0)),
                                                                        )
                                                                })
                                                                .child(fmt_speed(spd))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.apply_speed(spd, cx);
                                                                    },
                                                                ))
                                                        },
                                                    )),
                                            )
                                        }),
                                )
                                .child(
                                    svg_btn(
                                        "mpv-mute",
                                        if self.muted || self.volume <= 0.1 {
                                            SVG_VOL_MUTE
                                        } else {
                                            SVG_VOL_ON
                                        },
                                        16.5,
                                        self.muted,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.note_activity(cx);
                                        this.muted = !this.muted;
                                        if let Some(mpv) = this.player.borrow().as_ref() {
                                            mpv.set_mute(this.muted);
                                        }
                                        this.save_audio_speed_prefs();
                                        cx.notify();
                                    })),
                                )
                                .when(show_vol_slider, |el| {
                                    el.child(
                                        div()
                                            .id("mpv-vol-slider")
                                            .relative()
                                            .w(px(76.0))
                                            .h(px(20.0))
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(
                                                    move |this,
                                                          ev: &gpui_kit::MouseDownEvent,
                                                          _,
                                                          cx| {
                                                        cx.stop_propagation();
                                                        this.note_activity(cx);
                                                        this.vol_dragging = true;
                                                        let (vx, vw) = *this.vol_bar_x.borrow();
                                                        if vw > 4.0 {
                                                            let mx: f32 = ev.position.x.into();
                                                            let frac = ((mx - vx) / vw)
                                                                .clamp(0.0, 1.0)
                                                                as f64;
                                                            this.set_volume_live(
                                                                frac * 100.0,
                                                                false,
                                                                cx,
                                                            );
                                                        }
                                                    },
                                                ),
                                            )
                                            .child(
                                                canvas(
                                                    |_, _, _| {},
                                                    move |bounds, _, _, _| {
                                                        let x: f32 = bounds.origin.x.into();
                                                        let w: f32 = bounds.size.width.into();
                                                        *vol_c.borrow_mut() = (x, w);
                                                    },
                                                )
                                                .absolute()
                                                .inset_0()
                                                .size_full(),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(px(3.5))
                                                    .rounded(px(999.0))
                                                    .bg(rgba(0xFFFFFF33))
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .h_full()
                                                            .w(relative(vol_frac))
                                                            .bg(rgb(0xF97316)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .left(relative(vol_frac))
                                                    .ml(px(-5.5))
                                                    .w(px(11.0))
                                                    .h(px(11.0))
                                                    .rounded(px(999.0))
                                                    .bg(rgb(0xFFFFFF)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(32.0))
                                            .text_xs()
                                            .text_color(rgb(0xD4D4D8))
                                            .child(if self.muted {
                                                "0%".to_string()
                                            } else {
                                                format!("{:.0}%", self.volume)
                                            }),
                                    )
                                })
                                .child(
                                    svg_btn("mpv-fullscreen", SVG_FULLSCREEN, 16.0, false)
                                        .on_click(|_, window, _| {
                                            window.toggle_fullscreen();
                                        }),
                                ),
                        ),
                )
        };

        let floating_bar = (!self.clipper_mode && show_controls)
            .then(|| build_control_bar(true, cx));
        let docked_bar = (self.clipper_mode && show_controls)
            .then(|| build_control_bar(false, cx));

        v_flex()
            .id("pianku-player-root")
            .size_full()
            .bg(rgb(0x000000))
            .text_color(rgb(0xF3F4F6))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(move |this, ev: &gpui_kit::MouseMoveEvent, _, cx| {
                this.pointer_inside = true;
                this.note_activity(cx);
                let mx: f32 = ev.position.x.into();
                if this.scrubbing {
                    let (bx, bw) = *this.scrub_bar_x.borrow();
                    if bw > 4.0 {
                        let frac = ((mx - bx) / bw).clamp(0.0, 1.0) as f64;
                        this.seek_preview_to(frac * this.duration_secs.max(1.0), false, cx);
                    }
                } else if this.vol_dragging {
                    let (vx, vw) = *this.vol_bar_x.borrow();
                    if vw > 4.0 {
                        let frac = ((mx - vx) / vw).clamp(0.0, 1.0) as f64;
                        this.set_volume_live(frac * 100.0, false, cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.scrubbing {
                        this.scrubbing = false;
                        this.seek_to(this.current_secs, cx);
                    }
                    if this.vol_dragging {
                        this.vol_dragging = false;
                        this.save_audio_speed_prefs();
                        cx.notify();
                    }
                }),
            )
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.pointer_inside = *hovered;
                if *hovered {
                    this.note_activity(cx);
                } else if !this.clipper_mode && !this.paused && !this.speed_menu_open {
                    this.last_activity = std::time::Instant::now();
                }
            }))
            // 1. Minimal Win11-Style Titlebar (40px, pure dark #0F0F0F)
            .child(
                TitleBar::new()
                    .window_controls(false)
                    .h(px(titlebar_h))
                    .bg(rgb(0x0F0F0F))
                    .border_b_1()
                    .border_color(rgb(0x1E1E22))
                    .child(
                        h_flex()
                            .w(px((win_w - 8.0).max(200.0)))
                            .max_w(px((win_w - 8.0).max(200.0)))
                            .overflow_hidden()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            // Left: Title
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(rgb(0xF1F5F9))
                                            .flex_shrink_0()
                                            .child(format!("PianKu Player · {}", self.code)),
                                    )
                                    .when(show_title_text, |el| {
                                        el.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(rgb(0x9CA3AF))
                                                .child(title_text.clone()),
                                        )
                                    }),
                            )
                            // Right: Actions + Always-Visible Custom Window Buttons
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .flex_shrink_0()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .when(!self.clipper_mode, |el| {
                                        let c_clip = self.code.clone();
                                        el.child(
                                            h_flex()
                                                .id("player-open-clipper")
                                                .h(px(26.0))
                                                .px(px(8.0))
                                                .gap_1()
                                                .rounded(px(6.0))
                                                .items_center()
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(rgb(0xD4D4D8))
                                                .hover(|s| {
                                                    s.bg(rgba(0xFFFFFF14))
                                                        .text_color(rgb(0xFFFFFF))
                                                })
                                                .child(vec_icon(SVG_SCISSORS, 13.0))
                                                .child("剪辑")
                                                .on_click(move |_, _, cx: &mut App| {
                                                    crate::ui::windows::open_clipper_window(
                                                        c_clip.clone(),
                                                        cx,
                                                    );
                                                }),
                                        )
                                    })
                                    .when(self.clipper_mode, |el| {
                                        el.child(
                                            light_btn(
                                                "clip-toggle-deck",
                                                "✂ 双轨",
                                                self.clipper_open,
                                            )
                                            .h(px(24.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.clipper_open = !this.clipper_open;
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            light_btn(
                                                "clip-toggle-side",
                                                format!("片段 ({})", segments.len()),
                                                self.sidebar_open,
                                            )
                                            .h(px(24.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sidebar_open = !this.sidebar_open;
                                                cx.notify();
                                            })),
                                        )
                                    })
                                    .when(show_sys_btn, |el| {
                                        el.child(
                                            svg_btn("clip-sys-play", SVG_EXTERNAL, 14.0, false)
                                                .w(px(28.0))
                                                .h(px(26.0))
                                                .on_click(move |_, _, cx: &mut App| {
                                                    st_sys.update(cx, |s, cx| {
                                                        s.play_in_system(code_sys.clone(), cx);
                                                    });
                                                }),
                                        )
                                    })
                                    // Crisp Win11 Vector Minimize / Maximize / Close buttons
                                    .child(
                                        h_flex()
                                            .pl_1()
                                            .items_center()
                                            .gap_0p5()
                                            .child(
                                                h_flex()
                                                    .id("pwin-min")
                                                    .w(px(34.0))
                                                    .h(px(28.0))
                                                    .rounded(px(5.0))
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .text_color(rgb(0xD4D4D8))
                                                    .hover(|s| {
                                                        s.bg(rgba(0xFFFFFF16))
                                                            .text_color(rgb(0xFFFFFF))
                                                    })
                                                    .on_click(|_, window, _| {
                                                        window.minimize_window();
                                                    })
                                                    .child(vec_icon(SVG_WIN_MIN, 13.0)),
                                            )
                                            .child(
                                                h_flex()
                                                    .id("pwin-max")
                                                    .w(px(34.0))
                                                    .h(px(28.0))
                                                    .rounded(px(5.0))
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .text_color(rgb(0xD4D4D8))
                                                    .hover(|s| {
                                                        s.bg(rgba(0xFFFFFF16))
                                                            .text_color(rgb(0xFFFFFF))
                                                    })
                                                    .on_click(|_, window, _| {
                                                        toggle_maximize_window(window);
                                                    })
                                                    .child(vec_icon(
                                                        if window.is_maximized() {
                                                            SVG_WIN_RESTORE
                                                        } else {
                                                            SVG_WIN_MAX
                                                        },
                                                        12.5,
                                                    )),
                                            )
                                            .child(
                                                h_flex()
                                                    .id("pwin-close")
                                                    .w(px(36.0))
                                                    .h(px(28.0))
                                                    .rounded(px(5.0))
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .text_color(rgb(0xE4E4E7))
                                                    .hover(|s| {
                                                        s.bg(rgb(0xDC2626))
                                                            .text_color(rgb(0xFFFFFF))
                                                    })
                                                    .on_click(|_, window, _| {
                                                        window.remove_window();
                                                    })
                                                    .child(vec_icon(SVG_WIN_CLOSE, 13.0)),
                                            ),
                                    ),
                            ),
                    ),
            )
            // 2. Main Body
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            // Edge-to-Edge Pure-GPUI Video Surface + Floating Translucent Controls Overlay
                            .child(
                                div()
                                    .id("mpv-video-surface")
                                    .relative()
                                    .flex_1()
                                    .min_h(px(160.0))
                                    .w_full()
                                    .bg(rgb(0x000000))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, ev: &gpui_kit::MouseDownEvent, window, cx| {
                                            this.note_activity(cx);
                                            if this.speed_menu_open {
                                                this.speed_menu_open = false;
                                                cx.notify();
                                                return;
                                            }
                                            if let Some(mpv) = this.player.borrow().as_ref() {
                                                this.paused = mpv.toggle_pause();
                                                cx.notify();
                                            }
                                            if ev.click_count >= 2 {
                                                window.toggle_fullscreen();
                                            }
                                        }),
                                    )
                                    .child(
                                        canvas(
                                            |_, _, _| {},
                                            move |bounds, _, _window, _cx| {
                                                let w: f32 = bounds.size.width.into();
                                                let h: f32 = bounds.size.height.into();
                                                if w > 8.0 && h > 8.0 {
                                                    *video_size_for_canvas.borrow_mut() = (
                                                        (w * scale).round() as u32,
                                                        (h * scale).round() as u32,
                                                    );
                                                }
                                            },
                                        )
                                        .absolute()
                                        .inset_0()
                                        .size_full(),
                                    )
                                    .when_some(self.current_frame.clone(), |el, frame| {
                                        el.child(
                                            img(frame)
                                                .size_full()
                                                .object_fit(ObjectFit::Contain),
                                        )
                                    })
                                    .when_some(self.player_error.clone(), |el, err| {
                                        el.child(
                                            v_flex()
                                                .items_center()
                                                .gap_2()
                                                .p_6()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(rgb(0xDC2626))
                                                        .child(err),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0x64748B))
                                                        .child("可使用右上角「系统播放」或检查 data/bin/libmpv-2.dll。"),
                                                ),
                                        )
                                    })
                                    .when_some(floating_bar, |el, bar| el.child(bar)),
                            )
                            // 3. Docked Bottom Control Bar (only in Clipper Mode)
                            .when_some(docked_bar, |el, bar| el.child(bar))
                            // 4. Optional Light-Mode Dual-Track Clipper Deck (only in Clipper Window)
                            .when(self.clipper_open, |el| {
                                el.child(
                                    v_flex()
                                        .h(px(deck_h))
                                        .w_full()
                                        .px_4()
                                        .py_2()
                                        .gap_2()
                                        .bg(rgb(0xF8FAFC))
                                        .border_t_1()
                                        .border_color(rgb(0xE2E8F0))
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .px_2p5()
                                                .py_1()
                                                .gap_2p5()
                                                .items_center()
                                                .rounded(px(6.0))
                                                .bg(rgb(0xFFFFFF))
                                                .border_1()
                                                .border_color(rgb(0xFDE68A))
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .py(px(1.5))
                                                        .rounded(px(4.0))
                                                        .bg(rgb(0xFEF3C7))
                                                        .text_color(rgb(0xB45309))
                                                        .text_xs()
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .child("片段选区"),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0x334155))
                                                        .child(fmt_duration(self.current_secs)),
                                                )
                                                .child(
                                                    div()
                                                        .relative()
                                                        .flex_1()
                                                        .h(px(5.0))
                                                        .rounded(px(999.0))
                                                        .bg(rgb(0xE2E8F0))
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .absolute()
                                                                .top_0()
                                                                .bottom_0()
                                                                .left(relative(sel_start_frac))
                                                                .w(relative(
                                                                    (sel_end_frac - sel_start_frac)
                                                                        .max(0.008),
                                                                ))
                                                                .bg(rgb(0xF59E0B)),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0x64748B))
                                                        .child(format!(
                                                            "{} ~ {} ({})",
                                                            fmt_duration(self.start_secs),
                                                            fmt_duration(self.end_secs),
                                                            fmt_duration(sel_span_secs)
                                                        )),
                                                ),
                                        )
                                        // Overview Track
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .w(px(44.0))
                                                        .text_xs()
                                                        .text_color(rgb(0x64748B))
                                                        .child("总览轨"),
                                                )
                                                .child(
                                                    div()
                                                        .id("overview-track")
                                                        .relative()
                                                        .flex_1()
                                                        .h(px(24.0))
                                                        .rounded(px(5.0))
                                                        .bg(rgb(0xFFFFFF))
                                                        .border_1()
                                                        .border_color(rgb(0xCBD5E1))
                                                        .overflow_hidden()
                                                        .cursor_pointer()
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _w, cx| {
                                                                let track_left = 68.0f32;
                                                                let track_w = (left_w - 86.0).max(120.0);
                                                                let mx: f32 = ev.position.x.into();
                                                                let frac = ((mx - track_left) / track_w).clamp(0.0, 1.0) as f64;
                                                                this.seek_to(frac * duration, cx);
                                                            }),
                                                        )
                                                        .children(segments.iter().map(|c| {
                                                            let l = (c.start_secs / duration)
                                                                .clamp(0.0, 1.0)
                                                                as f32;
                                                            let w = ((c.end_secs - c.start_secs)
                                                                / duration)
                                                                .clamp(0.006, 1.0 - l as f64)
                                                                as f32;
                                                            let (_, col) = tier_meta(&c.tier);
                                                            div()
                                                                .absolute()
                                                                .top(px(3.0))
                                                                .bottom(px(3.0))
                                                                .left(relative(l))
                                                                .w(relative(w))
                                                                .rounded(px(3.0))
                                                                .bg(rgb(col))
                                                        }))
                                                        .child(
                                                            div()
                                                                .absolute()
                                                                .top_0()
                                                                .bottom_0()
                                                                .left(relative(play_frac))
                                                                .w(px(2.0))
                                                                .bg(rgb(0xEF4444)),
                                                        ),
                                                ),
                                        )
                                        // Selection Track
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .gap_0p5()
                                                .child(
                                                    h_flex()
                                                        .w_full()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .w(px(44.0))
                                                                .text_xs()
                                                                .text_color(rgb(0x64748B))
                                                                .child("选区轨"),
                                                        )
                                                        .child(
                                                            div()
                                                                .relative()
                                                                .flex_1()
                                                                .h(px(20.0))
                                                                .rounded(px(5.0))
                                                                .bg(rgb(0xFFFFFF))
                                                                .border_1()
                                                                .border_color(rgb(0xCBD5E1))
                                                                .overflow_hidden()
                                                                .child(
                                                                    div()
                                                                        .absolute()
                                                                        .top(px(2.0))
                                                                        .bottom(px(2.0))
                                                                        .left(relative(
                                                                            sel_start_frac,
                                                                        ))
                                                                        .w(relative(
                                                                            (sel_end_frac
                                                                                - sel_start_frac)
                                                                                .max(0.01),
                                                                        ))
                                                                        .rounded(px(3.0))
                                                                        .bg(rgba(0xF59E0BCC)),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .absolute()
                                                                        .top_0()
                                                                        .bottom_0()
                                                                        .left(relative(play_frac))
                                                                        .w(px(2.0))
                                                                        .bg(rgb(0xEF4444)),
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .pl(px(52.0))
                                                        .justify_between()
                                                        .text_xs()
                                                        .text_color(rgb(0x94A3B8))
                                                        .child("0:00")
                                                        .child(fmt_duration(duration * 0.25))
                                                        .child(fmt_duration(duration * 0.50))
                                                        .child(fmt_duration(duration * 0.75))
                                                        .child(fmt_duration(duration)),
                                                ),
                                        )
                                        // 4-Tier Marking Bar
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .items_center()
                                                .gap_1p5()
                                                .flex_wrap()
                                                .children(TIERS.iter().map(|(tid, lbl, col)| {
                                                    let active = self.tier == *tid;
                                                    let tid_s = tid.to_string();
                                                    h_flex()
                                                        .id(SharedString::from(format!(
                                                            "tier-pick-{tid}"
                                                        )))
                                                        .h(px(28.0))
                                                        .px_2p5()
                                                        .rounded(px(6.0))
                                                        .border_1()
                                                        .items_center()
                                                        .cursor_pointer()
                                                        .text_xs()
                                                        .when(active, |e| {
                                                            e.bg(rgb(*col))
                                                                .border_color(rgb(*col))
                                                                .text_color(rgb(0xFFFFFF))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::BOLD,
                                                                )
                                                        })
                                                        .when(!active, |e| {
                                                            e.bg(rgb(0xFFFFFF))
                                                                .border_color(rgb(0xCBD5E1))
                                                                .text_color(rgb(0x334155))
                                                                .hover(|s| s.bg(rgb(0xF1F5F9)))
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.tier = tid_s.clone();
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(*lbl)
                                                }))
                                                .child(
                                                    light_btn(
                                                        "clip-set-in",
                                                        format!("[ 设入点 {}", fmt_duration(self.start_secs)),
                                                        false,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.start_secs = this.current_secs;
                                                        if this.end_secs <= this.start_secs {
                                                            this.end_secs = (this.start_secs
                                                                + 30.0)
                                                                .min(this.duration_secs);
                                                        }
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    light_btn(
                                                        "clip-set-out",
                                                        format!("] 设出点 {}", fmt_duration(self.end_secs)),
                                                        false,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.end_secs = this.current_secs;
                                                        if this.start_secs >= this.end_secs {
                                                            this.start_secs =
                                                                (this.end_secs - 30.0).max(0.0);
                                                        }
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    light_btn("clip-preview-sel", "▶ 试看", false)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let s = this.start_secs;
                                                            this.seek_to(s, cx);
                                                            if let Some(mpv) =
                                                                this.player.borrow().as_ref()
                                                            {
                                                                mpv.set_pause(false);
                                                                this.paused = false;
                                                            }
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(120.0))
                                                        .child(Input::new(&self.label_input).xsmall()),
                                                )
                                                .child(
                                                    light_btn("clip-add-seg", "+ 加入分类", true)
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if this.end_secs > this.start_secs {
                                                                    let lbl = this
                                                                        .label_input
                                                                        .read(cx)
                                                                        .value()
                                                                        .trim()
                                                                        .to_string();
                                                                    let mut next =
                                                                        segments_for_add.clone();
                                                                    next.push(VideoSegmentMark {
                                                                        id: format!(
                                                                            "seg-{}",
                                                                            std::time::SystemTime::now()
                                                                                .duration_since(
                                                                                    std::time::UNIX_EPOCH
                                                                                )
                                                                                .map(|d| d.as_millis())
                                                                                .unwrap_or(0)
                                                                        ),
                                                                        start_secs: this.start_secs,
                                                                        end_secs: this.end_secs,
                                                                        tier: this.tier.clone(),
                                                                        label: lbl,
                                                                        target_actress: String::new(),
                                                                    });
                                                                    next.sort_by(|a, b| {
                                                                        a.start_secs
                                                                            .total_cmp(&b.start_secs)
                                                                    });
                                                                    let c = code_add_seg.clone();
                                                                    st_add_seg.update(cx, |st, cx| {
                                                                        st.set_video_user_meta(
                                                                            c,
                                                                            VideoUserMetaPatch {
                                                                                segments: Some(next),
                                                                                ..Default::default()
                                                                            },
                                                                            cx,
                                                                        );
                                                                    });
                                                                }
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                            })
                            // 5. Ultra-Slim Cinema Graphite Engine Status Footer (24px, matching mockup!)
                    )
                    // Light-Mode Right Sidebar: Segment Management List (only in Clipper Window)
                    .when(self.sidebar_open, |el| {
                        el.child(
                            v_flex()
                                .w(px(sidebar_w))
                                .flex_shrink_0()
                                .h_full()
                                .bg(rgb(0xF8FAFC))
                                .border_l_1()
                                .border_color(rgb(0xE2E8F0))
                                .p_3()
                                .gap_3()
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(rgb(0x0F172A))
                                                .child(format!("片段管理列表 ({})", segments.len())),
                                        )
                                        .child(
                                            light_btn(
                                                "clip-acc-toggle",
                                                if self.accurate {
                                                    "精切"
                                                } else {
                                                    "极速直切"
                                                },
                                                self.accurate,
                                            )
                                            .h(px(24.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.accurate = !this.accurate;
                                                cx.notify();
                                            })),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .gap_1p5()
                                        .child(h_flex().gap_1p5().children(
                                            TIERS[0..2].iter().map(|(tid, lbl, col)| {
                                                let cnt = segments
                                                    .iter()
                                                    .filter(|c| canonical_tier(&c.tier) == *tid)
                                                    .count();
                                                h_flex()
                                                    .flex_1()
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .rounded(px(6.0))
                                                    .bg(rgb(0xFFFFFF))
                                                    .border_1()
                                                    .border_color(rgb(0xE2E8F0))
                                                    .justify_between()
                                                    .text_xs()
                                                    .child(div().text_color(rgb(*col)).child(*lbl))
                                                    .child(div().text_color(rgb(0x475569)).child(
                                                        if cnt > 0 {
                                                            cnt.to_string()
                                                        } else {
                                                            "—".into()
                                                        },
                                                    ))
                                            }),
                                        ))
                                        .child(h_flex().gap_1p5().children(
                                            TIERS[2..4].iter().map(|(tid, lbl, col)| {
                                                let cnt = segments
                                                    .iter()
                                                    .filter(|c| canonical_tier(&c.tier) == *tid)
                                                    .count();
                                                h_flex()
                                                    .flex_1()
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .rounded(px(6.0))
                                                    .bg(rgb(0xFFFFFF))
                                                    .border_1()
                                                    .border_color(rgb(0xE2E8F0))
                                                    .justify_between()
                                                    .text_xs()
                                                    .child(div().text_color(rgb(*col)).child(*lbl))
                                                    .child(div().text_color(rgb(0x475569)).child(
                                                        if cnt > 0 {
                                                            cnt.to_string()
                                                        } else {
                                                            "—".into()
                                                        },
                                                    ))
                                            }),
                                        )),
                                )
                                .child(
                                    h_flex().gap_1().flex_wrap().children(
                                        [
                                            ("all", "全部"),
                                            ("highlight", "精华"),
                                            ("keep", "非精华"),
                                            ("sfw", "纯素"),
                                            ("boring", "无聊"),
                                        ]
                                        .into_iter()
                                        .map(|(fid, lbl)| {
                                            let active = self.tier_filter == fid;
                                            let f_s = fid.to_string();
                                            h_flex()
                                                .id(SharedString::from(format!("cfilt-{fid}")))
                                                .h(px(24.0))
                                                .px_2()
                                                .rounded(px(999.0))
                                                .border_1()
                                                .items_center()
                                                .cursor_pointer()
                                                .text_xs()
                                                .when(active, |e| {
                                                    e.bg(rgb(0x2563EB))
                                                        .border_color(rgb(0x2563EB))
                                                        .text_color(rgb(0xFFFFFF))
                                                })
                                                .when(!active, |e| {
                                                    e.bg(rgb(0xFFFFFF))
                                                        .border_color(rgb(0xE2E8F0))
                                                        .text_color(rgb(0x475569))
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.tier_filter = f_s.clone();
                                                    cx.notify();
                                                }))
                                                .child(lbl)
                                        }),
                                    ),
                                )
                                .when(!running_clip_jobs.is_empty(), |el| {
                                    el.child(
                                        v_flex()
                                            .p_2()
                                            .gap_1()
                                            .rounded(px(6.0))
                                            .bg(rgb(0xEFF6FF))
                                            .border_1()
                                            .border_color(rgb(0xBFDBFE))
                                            .children(running_clip_jobs.into_iter().map(|j| {
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(0x1D4ED8))
                                                    .child(format!(
                                                        "⚙ {} · {:.0}%",
                                                        j.title,
                                                        j.progress * 100.0
                                                    ))
                                            })),
                                    )
                                })
                                .child(
                                    v_flex()
                                        .id("clips-side-scroll")
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scrollbar()
                                        .gap_1p5()
                                        .when(filtered_segments.is_empty(), |el| {
                                            el.child(
                                                v_flex()
                                                    .py_8()
                                                    .px_3()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_center()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(0x475569))
                                                            .child("还没有标记片段。"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(0x94A3B8))
                                                            .child("在底部剪辑轨选好入点/出点后，点「+ 加入分类」即可无损暂存，随时导出或剔除无聊区间。"),
                                                    ),
                                            )
                                        })
                                        .children(filtered_segments.into_iter().enumerate().map(
                                            |(i, seg)| {
                                                let (t_lbl, t_col) = tier_meta(&seg.tier);
                                                let sid = seg.id.clone();
                                                let code_d = self.code.clone();
                                                let code_exp = self.code.clone();
                                                let st_d = self.store.clone();
                                                let st_exp = self.store.clone();
                                                let mut next_after_del = segments_for_del.clone();
                                                next_after_del.retain(|s| s.id != sid);
                                                let seek_s = seg.start_secs;
                                                let exp_start = seg.start_secs;
                                                let exp_end = seg.end_secs;
                                                let exp_tier = seg.tier.clone();
                                                let exp_lbl = seg.label.clone();
                                                let exp_acc = self.accurate;
                                                h_flex()
                                                    .id(("seg-row", i))
                                                    .p_2()
                                                    .rounded(px(6.0))
                                                    .bg(rgb(0xFFFFFF))
                                                    .border_1()
                                                    .border_color(rgb(0xE2E8F0))
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1p5()
                                                    .cursor_pointer()
                                                    .hover(|s| s.border_color(rgb(0x2563EB)))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.seek_to(seek_s, cx);
                                                        if let Some(mpv) =
                                                            this.player.borrow().as_ref()
                                                        {
                                                            mpv.set_pause(false);
                                                            this.paused = false;
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        v_flex()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .gap_0p5()
                                                            .child(
                                                                h_flex()
                                                                    .gap_1p5()
                                                                    .items_center()
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(rgb(t_col))
                                                                            .child(t_lbl),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(rgb(0x0F172A))
                                                                            .child(format!(
                                                                                "{} ~ {}",
                                                                                fmt_duration(
                                                                                    seg.start_secs
                                                                                ),
                                                                                fmt_duration(
                                                                                    seg.end_secs
                                                                                )
                                                                            )),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(rgb(0x64748B))
                                                                    .truncate()
                                                                    .child(format!(
                                                                        "{} · {}",
                                                                        if seg.label.is_empty() {
                                                                            "无备注"
                                                                        } else {
                                                                            &seg.label
                                                                        },
                                                                        fmt_duration(
                                                                            (seg.end_secs
                                                                                - seg.start_secs)
                                                                                .max(0.0)
                                                                        )
                                                                    )),
                                                            ),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .gap_1()
                                                            .flex_shrink_0()
                                                            .child(
                                                                div()
                                                                    .id(("exp-seg", i))
                                                                    .px_1p5()
                                                                    .py(px(2.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(rgb(0xEFF6FF))
                                                                    .text_color(rgb(0x2563EB))
                                                                    .text_xs()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(rgb(0xDBEAFE)))
                                                                    .on_click(
                                                                        move |_, _, cx: &mut App| {
                                                                            cx.stop_propagation();
                                                                            st_exp.update(
                                                                                cx,
                                                                                |s, cx| {
                                                                                    s.create_clip(
                                                                                        code_exp
                                                                                            .clone(),
                                                                                        exp_start,
                                                                                        exp_end,
                                                                                        exp_tier
                                                                                            .clone(),
                                                                                        exp_lbl
                                                                                            .clone(),
                                                                                        String::new(
                                                                                        ),
                                                                                        exp_acc,
                                                                                        cx,
                                                                                    );
                                                                                },
                                                                            );
                                                                        },
                                                                    )
                                                                    .child("导出"),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id(("del-seg", i))
                                                                    .px_1p5()
                                                                    .py(px(2.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(rgb(0xFEE2E2))
                                                                    .text_color(rgb(0xDC2626))
                                                                    .text_xs()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(rgb(0xFECACA)))
                                                                    .on_click(
                                                                        move |_, _, cx: &mut App| {
                                                                            cx.stop_propagation();
                                                                            st_d.update(
                                                                                cx,
                                                                                |s, cx| {
                                                                                    s.set_video_user_meta(
                                                                                        code_d.clone(),
                                                                                        VideoUserMetaPatch {
                                                                                            segments: Some(next_after_del.clone()),
                                                                                            ..Default::default()
                                                                                        },
                                                                                        cx,
                                                                                    );
                                                                                },
                                                                            );
                                                                        },
                                                                    )
                                                                    .child("×"),
                                                            ),
                                                    )
                                            },
                                        )),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .gap_1p5()
                                        .pt_2()
                                        .border_t_1()
                                        .border_color(rgb(0xE2E8F0))
                                        .when(!boring_ranges.is_empty(), |el| {
                                            let acc_ex = self.accurate;
                                            let ranges_c = boring_ranges.clone();
                                            el.child(
                                                light_btn(
                                                    "clip-exclude-boring",
                                                    format!(
                                                        "✂ 剔除 {} 段无聊区间",
                                                        ranges_c.len()
                                                    ),
                                                    false,
                                                )
                                                .w_full()
                                                .on_click(move |_, _, cx: &mut App| {
                                                    st_exclude.update(cx, |s, cx| {
                                                        s.cut_exclude_ranges(
                                                            code_exclude.clone(),
                                                            ranges_c.clone(),
                                                            acc_ex,
                                                            cx,
                                                        );
                                                    });
                                                }),
                                            )
                                        })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .gap_1p5()
                                                .child(
                                                    light_btn(
                                                        "clip-merge-all",
                                                        format!("合并已导出 ({})", clips.len()),
                                                        true,
                                                    )
                                                    .flex_1()
                                                    .on_click(move |_, _, cx: &mut App| {
                                                        st_merge.update(cx, |s, cx| {
                                                            s.merge_clips(
                                                                code_merge.clone(),
                                                                None,
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                                )
                                                .when(has_merged, |el| {
                                                    el.child(
                                                        div()
                                                            .id("clip-confirm-replace")
                                                            .h(px(28.0))
                                                            .px_2p5()
                                                            .rounded(px(7.0))
                                                            .bg(rgb(0xDC2626))
                                                            .text_color(rgb(0xFFFFFF))
                                                            .text_xs()
                                                            .flex()
                                                            .items_center()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(rgb(0xB91C1C)))
                                                            .on_click(move |_, _, cx: &mut App| {
                                                                st_replace.update(cx, |s, cx| {
                                                                    s.apply_merged_as_main(
                                                                        code_replace.clone(),
                                                                        true,
                                                                        true,
                                                                        false,
                                                                        cx,
                                                                    );
                                                                });
                                                            })
                                                            .child("替换原片"),
                                                    )
                                                }),
                                        ),
                                ),
                        )
                    }),
            )
    }
}
