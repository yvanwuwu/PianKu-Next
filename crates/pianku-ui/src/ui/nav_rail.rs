//! Left navigation rail matching original PianKu:
//! pure white surface, top "导航" + collapse header, 3 grouped nav sections with badges,
//! and bottom portable library disk usage footer with "换库" + Refresh buttons.

use crate::format::fmt_bytes;
use crate::state::AppStore;
use gpui_kit::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window,
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};
use pianku_app::{MainTab, NavGroup};
use std::path::Path;

fn tab_icon(tab: MainTab) -> IconName {
    match tab {
        MainTab::Library => IconName::GalleryVerticalEnd,
        MainTab::Actresses => IconName::User,
        MainTab::Downloads => IconName::ArrowDown,
        MainTab::Uploads => IconName::ArrowUp,
        MainTab::Cloud => IconName::Globe,
        MainTab::Settings => IconName::Settings,
    }
}

pub fn render_nav_rail(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let active_tab = state.active_tab;
    let collapsed = state.sidebar_collapsed;
    let snap = state.snapshot.as_ref();

    let video_count = snap.map(|s| s.videos.len()).unwrap_or(0);
    let actress_count = snap.map(|s| s.actresses.len()).unwrap_or(0);
    let dl_badge_count = {
        let active = state.active_download_count();
        if active > 0 {
            active
        } else {
            state.m3u8_tasks.len()
        }
    };
    let active_ul = state.active_upload_count();

    let root_str = snap
        .and_then(|s| s.library_root.clone())
        .unwrap_or_default();
    let root_short = if root_str.is_empty() {
        "未挂载片库".to_string()
    } else {
        Path::new(&root_str)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| root_str.clone())
    };
    let lib_valid = snap.is_some_and(|s| s.library_valid);
    let lib_used = snap.map(|s| s.library_used_bytes).unwrap_or(0);
    let disk_total = snap.map(|s| s.disk_total_bytes).unwrap_or(0);
    let disk_free = snap.map(|s| s.disk_free_bytes).unwrap_or(0);
    let disk_used = disk_total.saturating_sub(disk_free);
    let lib_frac = if disk_total > 0 {
        (lib_used as f64 / disk_total as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let other_frac = if disk_total > 0 {
        (disk_used.saturating_sub(lib_used) as f64 / disk_total as f64)
            .clamp(0.0, (1.0 - lib_frac as f64).max(0.0)) as f32
    } else {
        0.0
    };

    let theme = cx.theme();
    let rail_width = if collapsed { px(58.0) } else { px(198.0) };

    let render_group = |group: NavGroup| {
        let items = MainTab::ALL
            .into_iter()
            .filter(|tab| tab.group() == group)
            .map(|tab| {
                let is_active = tab == active_tab;
                let store_click = store.clone();
                let badge = match tab {
                    MainTab::Library if video_count > 0 => Some(video_count.to_string()),
                    MainTab::Actresses if actress_count > 0 => Some(actress_count.to_string()),
                    MainTab::Downloads if dl_badge_count > 0 => Some(dl_badge_count.to_string()),
                    MainTab::Uploads if active_ul > 0 => Some(active_ul.to_string()),
                    _ => None,
                };

                h_flex()
                    .id(("nav-item", tab as usize))
                    .h(px(36.0))
                    .px(if collapsed { px(0.0) } else { px(10.0) })
                    .rounded(px(8.0))
                    .border_1()
                    .items_center()
                    .when(collapsed, |el| el.justify_center())
                    .when(!collapsed, |el| el.justify_between())
                    .cursor_pointer()
                    .when(is_active, |el| {
                        el.bg(theme.sidebar_accent)
                            .border_color(theme.primary.opacity(0.35))
                            .text_color(theme.sidebar_accent_foreground)
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    })
                    .when(!is_active, |el| {
                        el.border_color(gpui_kit::transparent_black())
                            .text_color(theme.muted_foreground)
                            .hover(|style| style.bg(theme.background).text_color(theme.foreground))
                    })
                    .on_click(move |_, _, cx: &mut App| {
                        store_click.update(cx, |s, cx| s.set_tab(tab, cx));
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2p5()
                            .child(Icon::new(tab_icon(tab)).small())
                            .when(!collapsed, |el| {
                                el.child(div().text_sm().child(tab.label()))
                            }),
                    )
                    .when(!collapsed, |el| {
                        el.when_some(badge, |el, count| {
                            el.child(
                                div()
                                    .min_w(px(20.0))
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(if is_active {
                                        theme.primary.opacity(0.14)
                                    } else {
                                        theme.muted
                                    })
                                    .text_color(if is_active {
                                        theme.primary
                                    } else {
                                        theme.foreground
                                    })
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child(count),
                            )
                        })
                    })
            });

        v_flex().gap_1().children(items)
    };

    let st_toggle = store.clone();
    let st_pick = store.clone();
    let st_rescan = store.clone();

    v_flex()
        .w(rail_width)
        .h_full()
        .flex_shrink_0()
        .bg(theme.popover)
        .border_r_1()
        .border_color(theme.border)
        .justify_between()
        // Top header + nav groups
        .child(
            v_flex()
                .child(
                    h_flex()
                        .h(px(44.0))
                        .px_3()
                        .items_center()
                        .when(collapsed, |el| el.justify_center())
                        .when(!collapsed, |el| el.justify_between())
                        .border_b_1()
                        .border_color(theme.border)
                        .when(!collapsed, |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("导航"),
                            )
                        })
                        .child(
                            Button::new("nav-collapse")
                                .ghost()
                                .xsmall()
                                .icon(if collapsed {
                                    IconName::PanelLeftOpen
                                } else {
                                    IconName::PanelLeftClose
                                })
                                .tooltip(if collapsed {
                                    "展开侧边栏 (Ctrl+B)"
                                } else {
                                    "收起侧边栏 (Ctrl+B)"
                                })
                                .on_click(move |_, _, cx: &mut App| {
                                    st_toggle.update(cx, |s, cx| s.toggle_sidebar(cx));
                                }),
                        ),
                )
                .child(
                    v_flex()
                        .p_2p5()
                        .gap_3()
                        .child(render_group(NavGroup::Browse))
                        .child(div().h(px(1.0)).mx_1().bg(theme.border))
                        .child(render_group(NavGroup::Transfer))
                        .child(div().h(px(1.0)).mx_1().bg(theme.border))
                        .child(render_group(NavGroup::System)),
                ),
        )
        // Bottom portable disk status + Switch / Refresh buttons
        .child(
            v_flex()
                .p_2p5()
                .gap_2()
                .border_t_1()
                .border_color(theme.border)
                .when(!collapsed, |el| {
                    el.child(
                        h_flex()
                            .px_1()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Icon::new(IconName::Folder)
                                    .xsmall()
                                    .text_color(theme.warning),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(root_short),
                            ),
                    )
                    .when(
                        lib_valid && (disk_total > 0 || lib_used > 0),
                        |el| {
                            el.child(
                                v_flex()
                                    .px_1()
                                    .gap_1()
                                    .when(disk_total > 0, |el| {
                                        el.child(
                                            h_flex()
                                                .h(px(3.0))
                                                .w_full()
                                                .rounded(px(999.0))
                                                .bg(theme.border)
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(relative(lib_frac))
                                                        .bg(theme.primary),
                                                )
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(relative(other_frac))
                                                        .bg(theme.muted_foreground.opacity(0.4)),
                                                ),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(if disk_total > 0 {
                                                format!(
                                                    "片库 {} / {}",
                                                    fmt_bytes(lib_used),
                                                    fmt_bytes(disk_total)
                                                )
                                            } else {
                                                format!("片库 {}", fmt_bytes(lib_used))
                                            }),
                                    )
                                    .when(disk_total > 0, |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground.opacity(0.85))
                                                .truncate()
                                                .child(format!("硬盘余 {}", fmt_bytes(disk_free))),
                                        )
                                    }),
                            )
                        },
                    )
                })
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .when(collapsed, |el| el.flex_col())
                        .child(
                            Button::new("nav-switch-lib")
                                .xsmall()
                                .when(!collapsed, |b| b.flex_1().label("换库"))
                                .icon(IconName::FolderOpen)
                                .tooltip("切换片库目录")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_pick.update(cx, |s, cx| s.pick_library_root(cx));
                                }),
                        )
                        .child(
                            Button::new("nav-rescan-lib")
                                .xsmall()
                                .icon(IconName::RefreshCw)
                                .tooltip("重新扫描硬盘与元数据")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_rescan.update(cx, |s, cx| s.refresh_snapshot(cx));
                                }),
                        ),
                ),
        )
}
