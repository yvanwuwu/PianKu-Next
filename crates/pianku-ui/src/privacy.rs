//! Privacy Mode visual helpers:
//! - Smooth cached Gaussian-blurred versions of local cover/avatar images
//! - Soft blurred-text placeholder bars for titles

use gpui_kit::{
    Image, ImageFormat, IntoElement, ParentElement, Styled,
    component::{Theme, v_flex},
    div, px, relative,
};
use image::imageops::FilterType;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

fn blur_cache() -> &'static Mutex<HashMap<PathBuf, Option<Arc<Image>>>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<Image>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn vertical_crop_cache() -> &'static Mutex<HashMap<PathBuf, Option<Arc<Image>>>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<Image>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns a right-aligned 2:3 vertical crop of a landscape cover image (cached in memory),
/// matching CSS `object-fit: cover; object-position: right center;` for JAV jacket covers.
pub fn vertical_poster_image(path: &Path) -> Option<Arc<Image>> {
    {
        let cache = vertical_crop_cache()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = cache.get(path) {
            return entry.clone();
        }
    }

    let generated = generate_vertical_crop(path);
    {
        let mut cache = vertical_crop_cache()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        cache.insert(path.to_path_buf(), generated.clone());
    }
    generated
}

fn generate_vertical_crop(path: &Path) -> Option<Arc<Image>> {
    let img = image::open(path).ok()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    // Only right-crop when image is wider than a 2:3 portrait frame.
    let target_w = ((h as f32) * (2.0 / 3.0)).round() as u32;
    let cropped = if w > target_w.saturating_add(4) {
        let cw = target_w.clamp(1, w);
        let x = w.saturating_sub(cw);
        img.crop_imm(x, 0, cw, h)
    } else {
        img
    };
    let rgb = cropped.to_rgb8();
    let mut buf = Cursor::new(Vec::new());
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 88);
    enc.encode(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .ok()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Jpeg,
        buf.into_inner(),
    )))
}

/// Returns a heavily blurred, GPU-ready thumbnail of `path` (cached in memory).
///
/// Downsampling to ~22px + Gaussian blur + GPU bilinear upscaling produces an authentic,
/// silky-smooth `filter: blur(22px)` look while taking <2ms and <1KB per image.
pub fn blurred_image(path: &Path) -> Option<Arc<Image>> {
    {
        let cache = blur_cache().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = cache.get(path) {
            return entry.clone();
        }
    }

    let generated = generate_blurred(path);
    {
        let mut cache = blur_cache().lock().unwrap_or_else(|p| p.into_inner());
        cache.insert(path.to_path_buf(), generated.clone());
    }
    generated
}

fn generate_blurred(path: &Path) -> Option<Arc<Image>> {
    let img = image::open(path).ok()?;
    let small = img.resize(24, 24, FilterType::Triangle);
    let blurred = image::imageops::blur(&small, 2.4);
    let mut buf = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(blurred)
        .write_to(&mut buf, image::ImageFormat::Png)
        .ok()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        buf.into_inner(),
    )))
}

/// Soft multi-line blurred text bar mimicking CSS `filter: blur(6px)` on titles.
pub fn blurred_title_bars(two_lines: bool, theme: &Theme) -> impl IntoElement {
    let tint_a = theme.muted_foreground.opacity(0.24);
    let tint_b = theme.muted_foreground.opacity(0.18);

    v_flex()
        .w_full()
        .gap_1p5()
        .py(px(2.0))
        .child(
            div()
                .h(px(10.0))
                .w(relative(0.92))
                .rounded(px(999.0))
                .bg(tint_a),
        )
        .when(two_lines, |el| {
            el.child(
                div()
                    .h(px(10.0))
                    .w(relative(0.64))
                    .rounded(px(999.0))
                    .bg(tint_b),
            )
        })
}

/// Single-line compact blurred title bar (for list rows & download popover items).
pub fn blurred_title_inline(theme: &Theme) -> impl IntoElement {
    div()
        .flex_1()
        .h(px(11.0))
        .max_w(px(180.0))
        .rounded(px(999.0))
        .bg(theme.muted_foreground.opacity(0.24))
}

use gpui_kit::prelude::FluentBuilder as _;
