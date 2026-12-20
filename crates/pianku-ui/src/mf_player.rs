//! Zero-DLL native Windows video player powered by built-in Media Foundation (`IMFMediaEngine`)
//! + D3D11 GPU decoding & BGRA texture transfer directly into `gpui_kit::RenderImage`.
//!
//! - Requires ZERO external DLLs (`mfplat.dll` & `d3d11.dll` ship with every Windows 10/11).
//! - Handles hardware H.264 decoding, WASAPI audio output, A/V sync, seeking, volume/mute,
//!   playback speed, looping, and frame-stepping natively.

#![cfg(windows)]

use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFMediaEngine, IMFMediaEngineClassFactory, IMFMediaEngineEx,
    IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MF_MEDIA_ENGINE_CALLBACK,
    MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_EVENT_ERROR,
    MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFARGB,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFSTARTUP_NOSOCKET, MFStartup,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{BSTR, Interface, Result as WinResult, implement};

fn ensure_mf_started() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| unsafe {
        // Ignore RPC_E_CHANGED_MODE if UI thread already initialized COM as STA
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
            .map_err(|e| format!("MFStartup 失败: {e}"))?;
        Ok(())
    })
    .clone()
}

#[implement(IMFMediaEngineNotify)]
struct MfNotify {
    loaded_meta: Arc<AtomicBool>,
    has_error: Arc<AtomicBool>,
}

impl IMFMediaEngineNotify_Impl for MfNotify_Impl {
    fn EventNotify(&self, event: u32, _param1: usize, _param2: u32) -> WinResult<()> {
        if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32 {
            self.loaded_meta.store(true, Ordering::Release);
        } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.has_error.store(true, Ordering::Release);
        }
        Ok(())
    }
}

pub struct MfPlayer {
    engine: IMFMediaEngine,
    engine_ex: Option<IMFMediaEngineEx>,
    d3d_device: ID3D11Device,
    d3d_ctx: ID3D11DeviceContext,
    rt_tex: Option<ID3D11Texture2D>,
    staging_tex: Option<ID3D11Texture2D>,
    tex_size: (u32, u32),
    loaded_meta: Arc<AtomicBool>,
    has_error: Arc<AtomicBool>,
    pending_seek: Option<f64>,
    desired_speed: f64,
    last_frame_dirty: bool,
}

impl MfPlayer {
    pub fn new(
        media_target: &str,
        initial_pos: f64,
        initial_volume: f64,
        initial_muted: bool,
        initial_speed: f64,
    ) -> Result<Self, String> {
        ensure_mf_started()?;

        unsafe {
            let mut d3d_device: Option<ID3D11Device> = None;
            let mut d3d_ctx: Option<ID3D11DeviceContext> = None;
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                Some(&mut d3d_ctx),
            )
            .map_err(|e| format!("D3D11CreateDevice 失败: {e}"))?;

            let d3d_device = d3d_device.ok_or_else(|| "D3D11Device 为空".to_string())?;
            let d3d_ctx = d3d_ctx.ok_or_else(|| "D3D11DeviceContext 为空".to_string())?;

            if let Ok(mt) = d3d_device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }

            let mut reset_token: u32 = 0;
            let mut dxgi_mgr = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_mgr)
                .map_err(|e| format!("MFCreateDXGIDeviceManager 失败: {e}"))?;
            let dxgi_mgr = dxgi_mgr.ok_or_else(|| "DXGIDeviceManager 为空".to_string())?;
            dxgi_mgr
                .ResetDevice(&d3d_device, reset_token)
                .map_err(|e| format!("DXGIDeviceManager ResetDevice 失败: {e}"))?;

            let loaded_meta = Arc::new(AtomicBool::new(false));
            let has_error = Arc::new(AtomicBool::new(false));
            let notify: IMFMediaEngineNotify = MfNotify {
                loaded_meta: Arc::clone(&loaded_meta),
                has_error: Arc::clone(&has_error),
            }
            .into();

            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)
                .map_err(|e| format!("MFCreateAttributes 失败: {e}"))?;
            let attrs = attrs.ok_or_else(|| "IMFAttributes 为空".to_string())?;
            attrs
                .SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)
                .map_err(|e| format!("SetUnknown CALLBACK 失败: {e}"))?;
            attrs
                .SetUINT32(
                    &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                    DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
                )
                .map_err(|e| format!("SetUINT32 OUTPUT_FORMAT 失败: {e}"))?;
            attrs
                .SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &dxgi_mgr)
                .map_err(|e| format!("SetUnknown DXGI_MANAGER 失败: {e}"))?;

            let factory: IMFMediaEngineClassFactory = CoCreateInstance(
                &CLSID_MFMediaEngineClassFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .map_err(|e| format!("CoCreateInstance MFMediaEngineClassFactory 失败: {e}"))?;

            let engine = factory
                .CreateInstance(0, &attrs)
                .map_err(|e| format!("MFMediaEngine CreateInstance 失败: {e}"))?;
            let engine_ex = engine.cast::<IMFMediaEngineEx>().ok();

            let speed = initial_speed.clamp(0.25, 4.0);
            let _ = engine.SetVolume((initial_volume / 100.0).clamp(0.0, 1.0));
            let _ = engine.SetMuted(initial_muted);
            let _ = engine.SetDefaultPlaybackRate(speed);
            let _ = engine.SetPlaybackRate(speed);

            let bstr = BSTR::from(media_target);
            engine
                .SetSource(&bstr)
                .map_err(|e| format!("MFMediaEngine SetSource 失败: {e}"))?;
            let _ = engine.Play();

            tracing::info!("Started zero-DLL Windows Media Foundation player for {media_target}");

            Ok(Self {
                engine,
                engine_ex,
                d3d_device,
                d3d_ctx,
                rt_tex: None,
                staging_tex: None,
                tex_size: (0, 0),
                loaded_meta,
                has_error,
                pending_seek: if initial_pos > 5.0 {
                    Some(initial_pos)
                } else {
                    None
                },
                desired_speed: speed,
                last_frame_dirty: true,
            })
        }
    }

    fn ensure_textures(&mut self, w: u32, h: u32) -> Result<(), String> {
        if self.tex_size == (w, h) && self.rt_tex.is_some() && self.staging_tex.is_some() {
            return Ok(());
        }
        unsafe {
            let rt_desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut rt_tex = None;
            self.d3d_device
                .CreateTexture2D(&rt_desc, None, Some(&mut rt_tex))
                .map_err(|e| format!("CreateTexture2D rt 失败: {e}"))?;

            let st_desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging_tex = None;
            self.d3d_device
                .CreateTexture2D(&st_desc, None, Some(&mut staging_tex))
                .map_err(|e| format!("CreateTexture2D staging 失败: {e}"))?;

            self.rt_tex = rt_tex;
            self.staging_tex = staging_tex;
            self.tex_size = (w, h);
            Ok(())
        }
    }

    pub fn render_frame_if_needed(
        &mut self,
        target_w: u32,
        target_h: u32,
    ) -> Option<Arc<RenderImage>> {
        if self.has_error.load(Ordering::Acquire) {
            return None;
        }

        unsafe {
            if let Some(pos) = self.pending_seek
                && self.loaded_meta.load(Ordering::Acquire)
            {
                self.pending_seek = None;
                let _ = self.engine.SetCurrentTime(pos);
                let _ = self.engine.SetPlaybackRate(self.desired_speed);
                self.last_frame_dirty = true;
            }

            if !self.engine.HasVideo().as_bool() {
                return None;
            }

            let mut nat_w: u32 = 0;
            let mut nat_h: u32 = 0;
            if self
                .engine
                .GetNativeVideoSize(Some(&mut nat_w), Some(&mut nat_h))
                .is_err()
                || nat_w == 0
                || nat_h == 0
            {
                return None;
            }

            let max_w = target_w.clamp(64, 1920) as f32;
            let max_h = target_h.clamp(64, 1080) as f32;
            let scale = (max_w / nat_w as f32).min(max_h / nat_h as f32).min(1.0);
            let w = (((nat_w as f32 * scale).round() as u32).max(64)) & !1;
            let h = (((nat_h as f32 * scale).round() as u32).max(64)) & !1;

            let tick_ok = self.engine.OnVideoStreamTick().is_ok();
            let resized = (w, h) != self.tex_size;
            if !tick_ok && !resized && !self.last_frame_dirty {
                return None;
            }
            self.last_frame_dirty = false;

            if self.ensure_textures(w, h).is_err() {
                return None;
            }
            let rt_tex = self.rt_tex.as_ref()?;
            let staging_tex = self.staging_tex.as_ref()?;

            let dst_rect = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            let bg = MFARGB {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbAlpha: 255,
            };
            if self
                .engine
                .TransferVideoFrame(rt_tex, None, &dst_rect, Some(&bg))
                .is_err()
            {
                return None;
            }

            self.d3d_ctx.CopyResource(staging_tex, rt_tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .d3d_ctx
                .Map(staging_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .is_err()
            {
                return None;
            }

            let row_bytes = (w as usize) * 4;
            let pitch = mapped.RowPitch as usize;
            let mut buf = vec![0u8; row_bytes * (h as usize)];
            let src_ptr = mapped.pData as *const u8;
            if !src_ptr.is_null() {
                for y in 0..(h as usize) {
                    let src_row = std::slice::from_raw_parts(src_ptr.add(y * pitch), row_bytes);
                    buf[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(src_row);
                }
            }
            self.d3d_ctx.Unmap(staging_tex, 0);

            let rgba = RgbaImage::from_raw(w, h, buf)?;
            let frame = Frame::new(rgba);
            Some(Arc::new(RenderImage::new(vec![frame])))
        }
    }

    pub fn set_pause(&self, paused: bool) {
        unsafe {
            if paused {
                let _ = self.engine.Pause();
            } else {
                let _ = self.engine.Play();
                let _ = self.engine.SetPlaybackRate(self.desired_speed);
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        unsafe { self.engine.IsPaused().as_bool() }
    }

    pub fn toggle_pause(&self) -> bool {
        let next = !self.is_paused();
        self.set_pause(next);
        next
    }

    pub fn seek_absolute(&mut self, secs: f64) {
        self.pending_seek = None;
        self.last_frame_dirty = true;
        unsafe {
            let _ = self.engine.SetCurrentTime(secs.max(0.0));
        }
    }

    pub fn seek_preview(&mut self, secs: f64) {
        self.seek_absolute(secs);
    }

    pub fn seek_relative(&mut self, delta: f64) {
        let cur = self.time_pos().unwrap_or(0.0);
        let dur = self.duration().unwrap_or(f64::MAX);
        self.seek_absolute((cur + delta).clamp(0.0, dur));
    }

    pub fn frame_step(&mut self) {
        self.last_frame_dirty = true;
        unsafe {
            let _ = self.engine.Pause();
            if let Some(ex) = &self.engine_ex {
                let _ = ex.FrameStep(true);
            } else {
                self.seek_relative(1.0 / 30.0);
            }
        }
    }

    pub fn frame_back_step(&mut self) {
        self.last_frame_dirty = true;
        unsafe {
            let _ = self.engine.Pause();
        }
        self.seek_relative(-1.0 / 30.0);
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.desired_speed = speed.clamp(0.25, 4.0);
        unsafe {
            let _ = self.engine.SetDefaultPlaybackRate(self.desired_speed);
            let _ = self.engine.SetPlaybackRate(self.desired_speed);
        }
    }

    pub fn set_mute(&self, muted: bool) {
        unsafe {
            let _ = self.engine.SetMuted(muted);
        }
    }

    pub fn set_volume(&self, vol: f64) {
        unsafe {
            let _ = self.engine.SetVolume((vol / 100.0).clamp(0.0, 1.0));
        }
    }

    pub fn set_loop_file(&self, loop_on: bool) {
        unsafe {
            let _ = self.engine.SetLoop(loop_on);
        }
    }

    pub fn is_muted(&self) -> bool {
        unsafe { self.engine.GetMuted().as_bool() }
    }

    pub fn time_pos(&self) -> Option<f64> {
        let t = unsafe { self.engine.GetCurrentTime() };
        if t.is_finite() && t >= 0.0 {
            Some(t)
        } else {
            None
        }
    }

    pub fn duration(&self) -> Option<f64> {
        let d = unsafe { self.engine.GetDuration() };
        if d.is_finite() && d > 0.0 {
            Some(d)
        } else {
            None
        }
    }
}

impl Drop for MfPlayer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
