//! PianKu design tokens mapped onto `gpui-kit`'s Theme system.
//!
//! Colors match `design/tokens.json` (Light A & Dark C).

use gpui_kit::{
    App, Global, Hsla, Window, WindowAppearance,
    component::{Theme, ThemeMode},
    rgb,
};
use pianku_core::config::ThemePref;

/// Extra semantic colors from `design/tokens.json` stored as a GPUI `Global`.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct PianKuPalette {
    pub canvas: Hsla,
    pub surface: Hsla,
    pub subtle: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text2: Hsla,
    pub text3: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_subtle: Hsla,
    pub on_accent: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub favorite: Hsla,
    pub info: Hsla,
}

impl Global for PianKuPalette {}

impl PianKuPalette {
    /// Clean Light (Design Plan A — default).
    pub fn light() -> Self {
        Self {
            canvas: rgb(0xF4F5F7).into(),
            surface: rgb(0xFFFFFF).into(),
            subtle: rgb(0xECEEF1).into(),
            border: rgb(0xE1E4E8).into(),
            text: rgb(0x1A1D23).into(),
            text2: rgb(0x5E6573).into(),
            text3: rgb(0x9AA0AA).into(),
            accent: rgb(0x2563EB).into(),
            accent_hover: rgb(0x1D4ED8).into(),
            accent_subtle: rgb(0xE8F0FE).into(),
            on_accent: rgb(0xFFFFFF).into(),
            success: rgb(0x15803D).into(),
            warning: rgb(0xB45309).into(),
            danger: rgb(0xDC2626).into(),
            favorite: rgb(0xE11D48).into(),
            info: rgb(0x7C3AED).into(),
        }
    }

    /// Soft Graphite Dark (Design Plan C).
    pub fn dark() -> Self {
        Self {
            canvas: rgb(0x1F2023).into(),
            surface: rgb(0x28292D).into(),
            subtle: rgb(0x2F3135).into(),
            border: rgb(0x3A3C41).into(),
            text: rgb(0xE8EAED).into(),
            text2: rgb(0xA1A6AF).into(),
            text3: rgb(0x6B7079).into(),
            accent: rgb(0x60A5FA).into(),
            accent_hover: rgb(0x93C5FD).into(),
            accent_subtle: rgb(0x1E3A5F).into(),
            on_accent: rgb(0x0B1220).into(),
            success: rgb(0x4ADE80).into(),
            warning: rgb(0xFBBF24).into(),
            danger: rgb(0xF87171).into(),
            favorite: rgb(0xFB7185).into(),
            info: rgb(0xA78BFA).into(),
        }
    }

    pub fn for_mode(is_dark: bool) -> Self {
        if is_dark { Self::dark() } else { Self::light() }
    }
}

pub fn resolve_theme_mode(pref: ThemePref, window: Option<&Window>, cx: &App) -> ThemeMode {
    match pref {
        ThemePref::Light => ThemeMode::Light,
        ThemePref::Dark => ThemeMode::Dark,
        ThemePref::System => {
            let appearance = window
                .map(|w| w.appearance())
                .unwrap_or_else(|| cx.window_appearance());
            match appearance {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
                WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
            }
        }
    }
}

/// Applies PianKu's token palette to `gpui-kit`'s global `Theme`.
pub fn apply_theme(pref: ThemePref, window: Option<&mut Window>, cx: &mut App) {
    let mode = resolve_theme_mode(pref, window.as_deref(), cx);
    let palette = PianKuPalette::for_mode(mode.is_dark());
    cx.set_global(palette);

    // First switch base mode so default tokens reset cleanly for light/dark.
    Theme::change(mode, window, cx);

    // Then project PianKu's exact tokens on top of `gpui-component`'s Theme.
    Theme::update(cx, |theme| {
        #[cfg(target_os = "windows")]
        {
            theme.font_family = "Microsoft YaHei UI".into();
        }
        #[cfg(target_os = "macos")]
        {
            theme.font_family = "PingFang SC".into();
        }
        theme.font_size = gpui_kit::px(14.0);
        theme.radius = gpui_kit::px(6.0);
        theme.radius_lg = gpui_kit::px(10.0);

        let c = &mut theme.colors;
        c.background = palette.canvas;
        c.foreground = palette.text;
        c.muted = palette.subtle;
        c.muted_foreground = palette.text2;
        c.border = palette.border;
        c.input = palette.border;
        c.ring = palette.accent;

        c.primary = palette.accent;
        c.primary_hover = palette.accent_hover;
        c.primary_active = palette.accent_hover;
        c.primary_foreground = palette.on_accent;
        c.button_primary = palette.accent;
        c.button_primary_hover = palette.accent_hover;
        c.button_primary_active = palette.accent_hover;
        c.button_primary_foreground = palette.on_accent;

        c.secondary = palette.surface;
        c.secondary_hover = palette.subtle;
        c.secondary_active = palette.subtle;
        c.secondary_foreground = palette.text;

        c.accent = palette.accent_subtle;
        c.accent_foreground = palette.accent;

        c.sidebar = palette.subtle;
        c.sidebar_foreground = palette.text;
        c.sidebar_border = palette.border;
        c.sidebar_accent = palette.accent_subtle;
        c.sidebar_accent_foreground = palette.accent;
        c.sidebar_primary = palette.accent;
        c.sidebar_primary_foreground = palette.on_accent;

        c.title_bar = palette.surface;
        c.title_bar_border = palette.border;
        c.status_bar = palette.surface;
        c.status_bar_border = palette.border;

        c.popover = palette.surface;
        c.popover_foreground = palette.text;
        c.group_box = palette.surface;
        c.group_box_foreground = palette.text;
        c.list = palette.surface;
        c.list_hover = palette.subtle;
        c.list_active = palette.accent_subtle;
        c.list_active_border = palette.accent;

        c.link = palette.accent;
        c.link_hover = palette.accent_hover;
        c.link_active = palette.accent_hover;
        c.progress_bar = palette.accent;

        c.success = palette.success;
        c.warning = palette.warning;
        c.danger = palette.danger;
        c.info = palette.info;
        c.red = palette.favorite;
    });
}
