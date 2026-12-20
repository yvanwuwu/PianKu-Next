//! Cross-platform embedded video player powered by dynamically-loaded `libmpv` + `mpv_render_context`.
//!
//! - 100% single-window GPUI rendering (ZERO native child HWND / NSView / X11 airspace issues!).
//! - Uses `vo=libmpv` + `hwdec=auto-safe` + `mpv_render_context` (`MPV_RENDER_API_TYPE_SW` -> `bgra`),
//!   outputting zero-conversion BGRA frames directly into `gpui_kit::RenderImage`.
//! - Translucent overlays, upward speed popups, and auto-hide controls are all ordinary GPUI Flexbox
//!   elements inside one window — identical across Windows, macOS, and Linux.

use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

// libmpv/render.h stable ABI constants
const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;
const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

#[repr(C)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
}

type FnMpvCreate = unsafe extern "C" fn() -> *mut c_void;
type FnMpvInitialize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpvTerminateDestroy = unsafe extern "C" fn(*mut c_void);
type FnMpvSetOptionString =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnMpvCommand = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
type FnMpvSetProperty =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvGetProperty =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;

type FnMpvRenderContextCreate =
    unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *const MpvRenderParam) -> c_int;
type FnMpvRenderContextFree = unsafe extern "C" fn(*mut c_void);
type FnMpvRenderContextUpdate = unsafe extern "C" fn(*mut c_void) -> u64;
type FnMpvRenderContextRender =
    unsafe extern "C" fn(*mut c_void, *const MpvRenderParam) -> c_int;
type FnMpvRenderUpdateCb = unsafe extern "C" fn(*mut c_void);
type FnMpvRenderContextSetUpdateCallback =
    unsafe extern "C" fn(*mut c_void, Option<FnMpvRenderUpdateCb>, *mut c_void);

struct MpvApi {
    create: FnMpvCreate,
    initialize: FnMpvInitialize,
    terminate_destroy: FnMpvTerminateDestroy,
    set_option_string: FnMpvSetOptionString,
    command: FnMpvCommand,
    set_property: FnMpvSetProperty,
    get_property: FnMpvGetProperty,
    render_create: FnMpvRenderContextCreate,
    render_free: FnMpvRenderContextFree,
    render_update: FnMpvRenderContextUpdate,
    render_render: FnMpvRenderContextRender,
    render_set_cb: FnMpvRenderContextSetUpdateCallback,
}

unsafe impl Send for MpvApi {}
unsafe impl Sync for MpvApi {}

#[cfg(windows)]
fn load_mpv_api() -> Option<&'static MpvApi> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    static API: OnceLock<Option<MpvApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let mut paths = Vec::new();
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            paths.push(dir.join("data").join("bin").join("libmpv-2.dll"));
            paths.push(dir.join("data").join("bin").join("mpv-2.dll"));
            paths.push(dir.join("libmpv-2.dll"));
            paths.push(dir.join("mpv-2.dll"));
        }
        paths.push(PathBuf::from("libmpv-2.dll"));
        paths.push(PathBuf::from("mpv-2.dll"));

        let mut lib: HMODULE = ptr::null_mut();
        for p in paths {
            let wide: Vec<u16> = OsStr::new(p.as_os_str())
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let handle = LoadLibraryW(wide.as_ptr());
            if !handle.is_null() {
                lib = handle;
                tracing::info!("Loaded libmpv from {}", p.display());
                break;
            }
        }
        if lib.is_null() {
            tracing::warn!("libmpv-2.dll not found in data/bin/ or PATH");
            return None;
        }

        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let cname = CString::new($name).ok()?;
                let ptr = GetProcAddress(lib, cname.as_ptr() as *const u8)?;
                std::mem::transmute::<_, $ty>(ptr)
            }};
        }

        Some(MpvApi {
            create: sym!("mpv_create", FnMpvCreate),
            initialize: sym!("mpv_initialize", FnMpvInitialize),
            terminate_destroy: sym!("mpv_terminate_destroy", FnMpvTerminateDestroy),
            set_option_string: sym!("mpv_set_option_string", FnMpvSetOptionString),
            command: sym!("mpv_command", FnMpvCommand),
            set_property: sym!("mpv_set_property", FnMpvSetProperty),
            get_property: sym!("mpv_get_property", FnMpvGetProperty),
            render_create: sym!("mpv_render_context_create", FnMpvRenderContextCreate),
            render_free: sym!("mpv_render_context_free", FnMpvRenderContextFree),
            render_update: sym!("mpv_render_context_update", FnMpvRenderContextUpdate),
            render_render: sym!("mpv_render_context_render", FnMpvRenderContextRender),
            render_set_cb: sym!(
                "mpv_render_context_set_update_callback",
                FnMpvRenderContextSetUpdateCallback
            ),
        })
    })
    .as_ref()
}

#[cfg(unix)]
fn load_mpv_api() -> Option<&'static MpvApi> {
    use std::path::PathBuf;

    static API: OnceLock<Option<MpvApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let mut paths: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            #[cfg(target_os = "macos")]
            {
                paths.push(dir.join("data").join("bin").join("libmpv.2.dylib"));
                paths.push(dir.join("libmpv.2.dylib"));
                paths.push(dir.join("../Frameworks/libmpv.2.dylib"));
            }
            #[cfg(not(target_os = "macos"))]
            {
                paths.push(dir.join("data").join("bin").join("libmpv.so.2"));
                paths.push(dir.join("libmpv.so.2"));
            }
        }
        #[cfg(target_os = "macos")]
        {
            paths.push(PathBuf::from("/opt/homebrew/lib/libmpv.2.dylib"));
            paths.push(PathBuf::from("/usr/local/lib/libmpv.2.dylib"));
            paths.push(PathBuf::from("libmpv.2.dylib"));
            paths.push(PathBuf::from("libmpv.dylib"));
        }
        #[cfg(not(target_os = "macos"))]
        {
            paths.push(PathBuf::from("libmpv.so.2"));
            paths.push(PathBuf::from("libmpv.so.1"));
            paths.push(PathBuf::from("libmpv.so"));
        }

        let mut lib: *mut c_void = ptr::null_mut();
        for p in paths {
            if let Ok(cp) = CString::new(p.to_string_lossy().as_bytes()) {
                let h = libc::dlopen(cp.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if !h.is_null() {
                    lib = h;
                    tracing::info!("Loaded libmpv from {}", p.display());
                    break;
                }
            }
        }
        if lib.is_null() {
            tracing::warn!("libmpv shared library not found");
            return None;
        }

        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let cname = CString::new($name).ok()?;
                let p = libc::dlsym(lib, cname.as_ptr());
                if p.is_null() {
                    tracing::error!("libmpv missing symbol {}", $name);
                    return None;
                }
                std::mem::transmute::<*mut c_void, $ty>(p)
            }};
        }

        Some(MpvApi {
            create: sym!("mpv_create", FnMpvCreate),
            initialize: sym!("mpv_initialize", FnMpvInitialize),
            terminate_destroy: sym!("mpv_terminate_destroy", FnMpvTerminateDestroy),
            set_option_string: sym!("mpv_set_option_string", FnMpvSetOptionString),
            command: sym!("mpv_command", FnMpvCommand),
            set_property: sym!("mpv_set_property", FnMpvSetProperty),
            get_property: sym!("mpv_get_property", FnMpvGetProperty),
            render_create: sym!("mpv_render_context_create", FnMpvRenderContextCreate),
            render_free: sym!("mpv_render_context_free", FnMpvRenderContextFree),
            render_update: sym!("mpv_render_context_update", FnMpvRenderContextUpdate),
            render_render: sym!("mpv_render_context_render", FnMpvRenderContextRender),
            render_set_cb: sym!(
                "mpv_render_context_set_update_callback",
                FnMpvRenderContextSetUpdateCallback
            ),
        })
    })
    .as_ref()
}

unsafe extern "C" fn on_mpv_render_update(ctx: *mut c_void) {
    if !ctx.is_null() {
        let flag = unsafe { &*(ctx as *const AtomicBool) };
        flag.store(true, Ordering::Release);
    }
}

pub enum MpvPlayer {
    #[cfg(windows)]
    Native(crate::mf_player::MfPlayer),
    LibMpv(LibMpvBackend),
}

pub struct LibMpvBackend {
    api: &'static MpvApi,
    ctx: *mut c_void,
    render_ctx: *mut c_void,
    frame_dirty: Arc<AtomicBool>,
    cb_raw: *const AtomicBool,
    last_render_size: (u32, u32),
}

impl MpvPlayer {
    pub fn new(
        media_target: &str,
        initial_pos: f64,
        initial_volume: f64,
        initial_muted: bool,
        initial_speed: f64,
    ) -> Result<Self, String> {
        // On Windows, prefer zero-DLL native Media Foundation (IMFMediaEngine + D3D11) for MP4/H.264.
        #[cfg(windows)]
        {
            match crate::mf_player::MfPlayer::new(
                media_target,
                initial_pos,
                initial_volume,
                initial_muted,
                initial_speed,
            ) {
                Ok(native) => return Ok(Self::Native(native)),
                Err(mf_err) => {
                    tracing::warn!("Windows Media Foundation player init failed, trying libmpv fallback: {mf_err}");
                }
            }
        }
        LibMpvBackend::new(
            media_target,
            initial_pos,
            initial_volume,
            initial_muted,
            initial_speed,
        )
        .map(Self::LibMpv)
    }

    pub fn render_frame_if_needed(&mut self, target_w: u32, target_h: u32) -> Option<Arc<RenderImage>> {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.render_frame_if_needed(target_w, target_h),
            Self::LibMpv(m) => m.render_frame_if_needed(target_w, target_h),
        }
    }

    #[allow(dead_code)]
    pub fn set_pause(&self, paused: bool) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.set_pause(paused),
            Self::LibMpv(m) => m.set_pause(paused),
        }
    }

    pub fn is_paused(&self) -> bool {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.is_paused(),
            Self::LibMpv(m) => m.is_paused(),
        }
    }

    pub fn toggle_pause(&self) -> bool {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.toggle_pause(),
            Self::LibMpv(m) => m.toggle_pause(),
        }
    }

    pub fn seek_absolute(&mut self, secs: f64) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.seek_absolute(secs),
            Self::LibMpv(m) => m.seek_absolute(secs),
        }
    }

    pub fn seek_preview(&mut self, secs: f64) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.seek_preview(secs),
            Self::LibMpv(m) => m.seek_preview(secs),
        }
    }

    pub fn seek_relative(&mut self, delta: f64) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.seek_relative(delta),
            Self::LibMpv(m) => m.seek_relative(delta),
        }
    }

    pub fn frame_step(&mut self) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.frame_step(),
            Self::LibMpv(m) => m.frame_step(),
        }
    }

    pub fn frame_back_step(&mut self) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.frame_back_step(),
            Self::LibMpv(m) => m.frame_back_step(),
        }
    }

    pub fn set_speed(&mut self, speed: f64) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.set_speed(speed),
            Self::LibMpv(m) => m.set_speed(speed),
        }
    }

    pub fn set_mute(&self, muted: bool) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.set_mute(muted),
            Self::LibMpv(m) => m.set_mute(muted),
        }
    }

    pub fn set_volume(&self, vol: f64) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.set_volume(vol),
            Self::LibMpv(m) => m.set_volume(vol),
        }
    }

    pub fn set_loop_file(&self, loop_on: bool) {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.set_loop_file(loop_on),
            Self::LibMpv(m) => m.set_loop_file(loop_on),
        }
    }

    pub fn is_muted(&self) -> bool {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.is_muted(),
            Self::LibMpv(m) => m.is_muted(),
        }
    }

    pub fn time_pos(&self) -> Option<f64> {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.time_pos(),
            Self::LibMpv(m) => m.time_pos(),
        }
    }

    pub fn duration(&self) -> Option<f64> {
        match self {
            #[cfg(windows)]
            Self::Native(n) => n.duration(),
            Self::LibMpv(m) => m.duration(),
        }
    }
}

impl LibMpvBackend {
    pub fn new(
        media_target: &str,
        initial_pos: f64,
        initial_volume: f64,
        initial_muted: bool,
        initial_speed: f64,
    ) -> Result<Self, String> {
        let api = load_mpv_api().ok_or_else(|| {
            if cfg!(windows) {
                "未找到 libmpv-2.dll（请将其放在 data/bin/libmpv-2.dll）".to_string()
            } else if cfg!(target_os = "macos") {
                "未找到 libmpv.2.dylib（可通过 brew install mpv 安装）".to_string()
            } else {
                "未找到 libmpv.so.2（请安装 libmpv2 系统库）".to_string()
            }
        })?;

        let ctx = unsafe { (api.create)() };
        if ctx.is_null() {
            return Err("mpv_create 返回空指针".into());
        }

        let set_opt_str = |k: &str, v: &str| {
            if let (Ok(ck), Ok(cv)) = (CString::new(k), CString::new(v)) {
                unsafe { (api.set_option_string)(ctx, ck.as_ptr(), cv.as_ptr()) };
            }
        };

        set_opt_str("vo", "libmpv");
        set_opt_str("hwdec", "auto-safe");
        set_opt_str("keep-open", "yes");
        set_opt_str("osc", "no");
        set_opt_str("osd-level", "0");
        set_opt_str("input-default-bindings", "no");
        set_opt_str("input-vo-keyboard", "no");
        set_opt_str("background-color", "#000000");
        if initial_pos > 5.0 {
            set_opt_str("start", &format!("{initial_pos:.2}"));
        }
        set_opt_str("volume", &format!("{:.1}", initial_volume.clamp(0.0, 100.0)));
        set_opt_str("mute", if initial_muted { "yes" } else { "no" });
        set_opt_str("speed", &format!("{:.2}", initial_speed.clamp(0.25, 4.0)));

        let rc = unsafe { (api.initialize)(ctx) };
        if rc < 0 {
            unsafe { (api.terminate_destroy)(ctx) };
            return Err(format!("mpv_initialize 失败 (code {rc})"));
        }

        let api_type = CString::new("sw").unwrap();
        let params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let mut render_ctx: *mut c_void = ptr::null_mut();
        let rrc = unsafe { (api.render_create)(&mut render_ctx, ctx, params.as_ptr()) };
        if rrc < 0 || render_ctx.is_null() {
            unsafe { (api.terminate_destroy)(ctx) };
            return Err(format!("mpv_render_context_create 失败 (code {rrc})"));
        }

        let frame_dirty = Arc::new(AtomicBool::new(true));
        let cb_raw = Arc::into_raw(Arc::clone(&frame_dirty));
        unsafe {
            (api.render_set_cb)(render_ctx, Some(on_mpv_render_update), cb_raw as *mut c_void);
        }

        let player = Self {
            api,
            ctx,
            render_ctx,
            frame_dirty,
            cb_raw,
            last_render_size: (0, 0),
        };
        player.load_media(media_target);
        Ok(player)
    }

    pub fn load_media(&self, target: &str) {
        let Ok(cmd) = CString::new("loadfile") else {
            return;
        };
        let Ok(path) = CString::new(target) else {
            return;
        };
        let Ok(mode) = CString::new("replace") else {
            return;
        };
        let args = [cmd.as_ptr(), path.as_ptr(), mode.as_ptr(), ptr::null()];
        unsafe {
            (self.api.command)(self.ctx, args.as_ptr());
        }
    }

    /// Renders a new zero-conversion BGRA `RenderImage` when mpv signals a fresh frame or viewport resizes.
    pub fn render_frame_if_needed(&mut self, target_w: u32, target_h: u32) -> Option<Arc<RenderImage>> {
        // Clamp to max 1920x1080 (preserving aspect ratio) for crispness + ultra-low CPU
        let mut w = target_w.max(64);
        let mut h = target_h.max(64);
        if w > 1920 || h > 1080 {
            let sx = 1920.0 / w as f32;
            let sy = 1080.0 / h as f32;
            let s = sx.min(sy);
            w = ((w as f32 * s).round() as u32).max(64);
            h = ((h as f32 * s).round() as u32).max(64);
        }
        w &= !1;
        h &= !1;
        if w < 64 || h < 64 {
            return None;
        }

        let resized = (w, h) != self.last_render_size;
        let dirty = self.frame_dirty.swap(false, Ordering::AcqRel);
        if !dirty && !resized {
            return None;
        }

        let flags = unsafe { (self.api.render_update)(self.render_ctx) };
        if (flags & MPV_RENDER_UPDATE_FRAME) == 0 && !resized {
            return None;
        }

        self.last_render_size = (w, h);
        let mut size_arr: [c_int; 2] = [w as c_int, h as c_int];
        let mut stride: usize = (w as usize) * 4;
        let mut buf = vec![0u8; stride * (h as usize)];
        let fmt = b"bgra\0";

        let params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_SIZE,
                data: size_arr.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_FORMAT,
                data: fmt.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_STRIDE,
                data: &mut stride as *mut usize as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_POINTER,
                data: buf.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        let rc = unsafe { (self.api.render_render)(self.render_ctx, params.as_ptr()) };
        if rc < 0 {
            return None;
        }

        let rgba = RgbaImage::from_raw(w, h, buf)?;
        let frame = Frame::new(rgba);
        Some(Arc::new(RenderImage::new(vec![frame])))
    }

    pub fn set_pause(&self, paused: bool) {
        let mut flag: c_int = if paused { 1 } else { 0 };
        if let Ok(ck) = CString::new("pause") {
            unsafe {
                (self.api.set_property)(
                    self.ctx,
                    ck.as_ptr(),
                    MPV_FORMAT_FLAG,
                    &mut flag as *mut c_int as *mut c_void,
                );
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        let mut flag: c_int = 0;
        if let Ok(ck) = CString::new("pause") {
            let rc = unsafe {
                (self.api.get_property)(
                    self.ctx,
                    ck.as_ptr(),
                    MPV_FORMAT_FLAG,
                    &mut flag as *mut c_int as *mut c_void,
                )
            };
            if rc >= 0 {
                return flag != 0;
            }
        }
        false
    }

    pub fn toggle_pause(&self) -> bool {
        let next = !self.is_paused();
        self.set_pause(next);
        next
    }

    pub fn seek_absolute(&self, secs: f64) {
        let s = secs.max(0.0);
        if let (Ok(c0), Ok(c1), Ok(c2)) = (
            CString::new("seek"),
            CString::new(format!("{s:.3}")),
            CString::new("absolute+exact"),
        ) {
            let args = [c0.as_ptr(), c1.as_ptr(), c2.as_ptr(), ptr::null()];
            unsafe { (self.api.command)(self.ctx, args.as_ptr()) };
        }
    }

    pub fn seek_preview(&self, secs: f64) {
        let s = secs.max(0.0);
        if let (Ok(c0), Ok(c1), Ok(c2)) = (
            CString::new("seek"),
            CString::new(format!("{s:.3}")),
            CString::new("absolute+keyframes"),
        ) {
            let args = [c0.as_ptr(), c1.as_ptr(), c2.as_ptr(), ptr::null()];
            unsafe { (self.api.command)(self.ctx, args.as_ptr()) };
        }
    }

    pub fn seek_relative(&self, delta: f64) {
        if let (Ok(c0), Ok(c1), Ok(c2)) = (
            CString::new("seek"),
            CString::new(format!("{delta:.3}")),
            CString::new("relative"),
        ) {
            let args = [c0.as_ptr(), c1.as_ptr(), c2.as_ptr(), ptr::null()];
            unsafe { (self.api.command)(self.ctx, args.as_ptr()) };
        }
    }

    pub fn frame_step(&self) {
        if let Ok(c0) = CString::new("frame-step") {
            let args = [c0.as_ptr(), ptr::null()];
            unsafe { (self.api.command)(self.ctx, args.as_ptr()) };
        }
    }

    pub fn frame_back_step(&self) {
        if let Ok(c0) = CString::new("frame-back-step") {
            let args = [c0.as_ptr(), ptr::null()];
            unsafe { (self.api.command)(self.ctx, args.as_ptr()) };
        }
    }

    pub fn set_speed(&self, mut speed: f64) {
        if let Ok(ck) = CString::new("speed") {
            unsafe {
                (self.api.set_property)(
                    self.ctx,
                    ck.as_ptr(),
                    MPV_FORMAT_DOUBLE,
                    &mut speed as *mut f64 as *mut c_void,
                );
            }
        }
    }

    pub fn set_mute(&self, muted: bool) {
        let mut flag: c_int = if muted { 1 } else { 0 };
        if let Ok(ck) = CString::new("mute") {
            unsafe {
                (self.api.set_property)(
                    self.ctx,
                    ck.as_ptr(),
                    MPV_FORMAT_FLAG,
                    &mut flag as *mut c_int as *mut c_void,
                );
            }
        }
    }

    pub fn set_volume(&self, mut vol: f64) {
        vol = vol.clamp(0.0, 150.0);
        if let Ok(ck) = CString::new("volume") {
            unsafe {
                (self.api.set_property)(
                    self.ctx,
                    ck.as_ptr(),
                    MPV_FORMAT_DOUBLE,
                    &mut vol as *mut f64 as *mut c_void,
                );
            }
        }
    }

    pub fn set_loop_file(&self, loop_on: bool) {
        if let (Ok(ck), Ok(cv)) = (
            CString::new("loop-file"),
            CString::new(if loop_on { "inf" } else { "no" }),
        ) {
            unsafe { (self.api.set_option_string)(self.ctx, ck.as_ptr(), cv.as_ptr()) };
        }
    }

    pub fn is_muted(&self) -> bool {
        let mut flag: c_int = 0;
        if let Ok(ck) = CString::new("mute") {
            let rc = unsafe {
                (self.api.get_property)(
                    self.ctx,
                    ck.as_ptr(),
                    MPV_FORMAT_FLAG,
                    &mut flag as *mut c_int as *mut c_void,
                )
            };
            if rc >= 0 {
                return flag != 0;
            }
        }
        false
    }

    pub fn time_pos(&self) -> Option<f64> {
        let mut val: f64 = 0.0;
        if let Ok(ck) = CString::new("time-pos") {
            let rc = unsafe {
                (self.api.get_property)(
                    self.ctx,
                    ck.as_ptr(),
                    MPV_FORMAT_DOUBLE,
                    &mut val as *mut f64 as *mut c_void,
                )
            };
            if rc >= 0 && val.is_finite() {
                return Some(val.max(0.0));
            }
        }
        None
    }

    pub fn duration(&self) -> Option<f64> {
        let mut val: f64 = 0.0;
        if let Ok(ck) = CString::new("duration") {
            let rc = unsafe {
                (self.api.get_property)(
                    self.ctx,
                    ck.as_ptr(),
                    MPV_FORMAT_DOUBLE,
                    &mut val as *mut f64 as *mut c_void,
                )
            };
            if rc >= 0 && val.is_finite() && val > 0.0 {
                return Some(val);
            }
        }
        None
    }
}

impl Drop for LibMpvBackend {
    fn drop(&mut self) {
        unsafe {
            (self.api.render_set_cb)(self.render_ctx, None, ptr::null_mut());
            (self.api.render_free)(self.render_ctx);
            (self.api.terminate_destroy)(self.ctx);
            let _ = Arc::from_raw(self.cb_raw);
        }
    }
}
