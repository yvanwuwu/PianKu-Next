#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod format;
#[cfg(windows)]
mod mf_player;
mod mpv_player;
mod preview;
mod privacy;
mod runtime;
mod state;
mod theme;
mod ui;

use crate::actions::register_keybindings;
use crate::runtime::UiRuntime;
use crate::state::AppStore;
use crate::theme::apply_theme;
use crate::ui::shell::AppShell;
use gpui_kit::{
    AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions, component::TitleBar, px,
    size,
};

fn main() {
    pianku_core::logger::init_logger();
    tracing::info!("starting PianKu-Next");

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            register_keybindings(cx);

            let core = UiRuntime::init(cx).expect("failed to initialize PianKu backend runtime");
            let initial_theme = core.config_snapshot().theme;
            apply_theme(initial_theme, None, cx);
            AppStore::init(cx);

            cx.on_app_quit(|cx| {
                UiRuntime::global(cx).core().shutdown();
                async {}
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.0), px(640.0))),
                ..TitleBar::window_options()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| AppShell::new(window, cx))
            })
            .detach_and_log_err(cx);

            cx.activate(true);
        });
}
