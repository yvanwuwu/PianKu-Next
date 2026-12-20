//! Custom window title bar matching PianKu's original layout:
//! real app icon + "PianKu", aligned global search box with `Ctrl K` keycap,
//! Privacy Mode switch (`Alt+P`), and circular Download/Task trigger button.

use crate::state::AppStore;
use gpui_kit::{
    App, Context, Entity, Image, ImageFormat, InteractiveElement, IntoElement, MouseButton,
    ObjectFit, ParentElement, StatefulInteractiveElement, Styled, StyledImage as _, Window,
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _, TitleBar, h_flex,
        input::{Input, InputState},
    },
    div, img,
    prelude::FluentBuilder as _,
    px, rgb,
};
use std::sync::{Arc, OnceLock};

fn brand_icon() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    Arc::clone(ICON.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../../assets/icon-64.png").to_vec(),
        ))
    }))
}

pub fn render_title_bar(
    store: &Entity<AppStore>,
    search_input: &Entity<InputState>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let privacy = state.privacy_mode;
    let dl_open = state.dl_popover_open;
    let search_empty = state.video_query.query.is_empty();
    let active_dl = state.active_download_count();
    let active_ul = state.active_upload_count();
    let theme = cx.theme();

    let st_privacy = store.clone();
    let st_ul = store.clone();
    let st_dl = store.clone();

    TitleBar::new().h(px(46.0)).child(
        h_flex()
            .w_full()
            .h_full()
            .items_center()
            .gap_3()
            .pr_2()
            // Left: Brand icon + "PianKu" (width aligned with sidebar)
            .child(
                h_flex()
                    .w(px(186.0))
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(5.0))
                            .overflow_hidden()
                            .flex_shrink_0()
                            .child(img(brand_icon()).size_full().object_fit(ObjectFit::Cover)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("PianKu"),
                    ),
            )
            // Global Search Input aligned with content column (generous width & height)
            .child(
                div()
                    .flex_1()
                    .min_w(px(260.0))
                    .max_w(px(520.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        Input::new(search_input)
                            .small()
                            .cleanable(true)
                            .prefix(
                                Icon::new(IconName::Search)
                                    .small()
                                    .text_color(theme.muted_foreground),
                            )
                            .when(search_empty, |inp| {
                                inp.suffix(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .bg(theme.popover)
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Ctrl K"),
                                )
                            }),
                    ),
            )
            // Flexible drag spacer
            .child(div().flex_1())
            // Right controls: Privacy Mode Switch + Upload pill (when active) + Circular Download Tasks button
            .child(
                h_flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        h_flex()
                            .id("titlebar-privacy-toggle")
                            .items_center()
                            .gap_1p5()
                            .px_2()
                            .py_1()
                            .rounded(px(999.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.muted))
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(move |_, _, cx: &mut App| {
                                st_privacy.update(cx, |s, cx| s.toggle_privacy_mode(cx));
                            })
                            .child(
                                Icon::new(if privacy {
                                    IconName::EyeOff
                                } else {
                                    IconName::Eye
                                })
                                .xsmall()
                                .text_color(if privacy {
                                    theme.warning
                                } else {
                                    theme.muted_foreground
                                }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(if privacy {
                                        gpui_kit::FontWeight::MEDIUM
                                    } else {
                                        gpui_kit::FontWeight::NORMAL
                                    })
                                    .text_color(if privacy {
                                        theme.warning
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child("隐私模式"),
                            )
                            // Pill switch track + thumb (amber when active)
                            .child(
                                h_flex()
                                    .w(px(32.0))
                                    .h(px(18.0))
                                    .p(px(2.0))
                                    .rounded(px(999.0))
                                    .items_center()
                                    .when(privacy, |el| el.justify_end().bg(theme.warning))
                                    .when(!privacy, |el| el.justify_start().bg(theme.border))
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .h(px(14.0))
                                            .rounded(px(999.0))
                                            .bg(rgb(0xFFFFFF)),
                                    ),
                            ),
                    )
                    .when(active_ul > 0, |el| {
                        el.child(
                            h_flex()
                                .id("titlebar-uploads-pill")
                                .h(px(26.0))
                                .px_2()
                                .gap_1()
                                .rounded(px(999.0))
                                .bg(theme.accent)
                                .border_1()
                                .border_color(theme.primary)
                                .items_center()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                })
                                .on_click(move |_, _, cx: &mut App| {
                                    st_ul.update(cx, |s, cx| {
                                        s.set_tab(pianku_app::MainTab::Uploads, cx);
                                    });
                                })
                                .child(
                                    Icon::new(IconName::ArrowUp)
                                        .xsmall()
                                        .text_color(theme.primary),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.primary)
                                        .child(active_ul.to_string()),
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .id("titlebar-dl-trigger")
                            .h(px(28.0))
                            .min_w(px(28.0))
                            .px(if active_dl > 0 { px(8.0) } else { px(0.0) })
                            .gap_1()
                            .rounded(px(999.0))
                            .bg(if dl_open || active_dl > 0 {
                                theme.accent
                            } else {
                                theme.popover
                            })
                            .border_1()
                            .border_color(if dl_open || active_dl > 0 {
                                theme.primary
                            } else {
                                theme.border
                            })
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(move |_, _, cx: &mut App| {
                                st_dl.update(cx, |s, cx| s.toggle_dl_popover(cx));
                            })
                            .child(Icon::new(IconName::ArrowDown).xsmall().text_color(
                                if dl_open || active_dl > 0 {
                                    theme.primary
                                } else {
                                    theme.muted_foreground
                                },
                            ))
                            .when(active_dl > 0, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(theme.primary)
                                        .child(active_dl.to_string()),
                                )
                            }),
                    ),
            ),
    )
}
