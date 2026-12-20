//! Independent native OS windows (Phase 4b Organize Preview, Phase 5 Dark Clipper Workbench,
//! Phase 6b Task Manager).

pub mod clipper;
pub mod organize;
pub mod tasks;

use gpui_kit::{
    App, AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions, component::TitleBar,
    px, size,
};

pub fn open_organize_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(920.0), px(620.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(700.0), px(460.0))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| organize::OrganizeWindow::new(window, cx))
    })
    .detach_and_log_err(cx);
}

pub fn open_tasks_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(980.0), px(640.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(720.0), px(460.0))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| tasks::TasksWindow::new(window, cx))
    })
    .detach_and_log_err(cx);
}

pub fn open_player_window(code: String, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1040.0), px(640.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(480.0), px(320.0))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| clipper::ClipperWindow::new(code, false, window, cx))
    })
    .detach_and_log_err(cx);
}

pub fn open_clipper_window(code: String, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1220.0), px(780.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(760.0), px(520.0))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| clipper::ClipperWindow::new(code, true, window, cx))
    })
    .detach_and_log_err(cx);
}
