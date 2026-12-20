//! Browser-style floating Download Popover anchored under the TitleBar download button,
//! matching the original PianKu `TitleBar.tsx` popover 1:1.

use crate::format::{fmt_bytes, fmt_speed};
use crate::privacy::blurred_title_inline;
use crate::state::{AppStore, M3u8Action};
use gpui_kit::{
    App, BoxShadow, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window,
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, scroll::ScrollableElement as _,
        v_flex,
    },
    div, hsla, point,
    prelude::FluentBuilder as _,
    px, relative,
};
use pianku_app::MainTab;
use pianku_downloader::pipeline::{M3u8TaskItem, PipelineStage};

fn is_active(t: &M3u8TaskItem) -> bool {
    !matches!(
        t.stage,
        PipelineStage::Done | PipelineStage::Failed | PipelineStage::Cancelled
    )
}

fn task_pct(t: &M3u8TaskItem) -> f32 {
    match t.stage {
        PipelineStage::Done => 100.0,
        PipelineStage::Muxing | PipelineStage::Verifying => t.mux_progress.clamp(0.0, 100.0) as f32,
        PipelineStage::Pulling | PipelineStage::WaitingPull => {
            if t.pull_total > 0 {
                ((t.pull_bytes as f64 / t.pull_total as f64) * 100.0).clamp(0.0, 100.0) as f32
            } else {
                0.0
            }
        }
        PipelineStage::Paused | PipelineStage::Failed | PipelineStage::Cancelled => {
            if t.pull_total > 0 {
                ((t.pull_bytes as f64 / t.pull_total as f64) * 100.0).clamp(0.0, 100.0) as f32
            } else if t.remote_tot > 0 {
                ((t.remote_cnt as f64 / t.remote_tot as f64) * 100.0).clamp(0.0, 100.0) as f32
            } else {
                0.0
            }
        }
        PipelineStage::RemoteDownloading if t.remote_tot > 0 => {
            ((t.remote_cnt as f64 / t.remote_tot as f64) * 100.0).clamp(0.0, 100.0) as f32
        }
        PipelineStage::RemotePacking => 90.0,
        _ => 0.0,
    }
}

fn task_speed_bps(t: &M3u8TaskItem) -> u64 {
    if t.pull_speed > 0.0 {
        t.pull_speed as u64
    } else if t.remote_speed > 0.0 {
        t.remote_speed as u64
    } else {
        0
    }
}

fn stage_detail(t: &M3u8TaskItem) -> String {
    match t.stage {
        PipelineStage::Queued => "排队中".into(),
        PipelineStage::RemoteDownloading if t.remote_tot > 0 => {
            format!("远端下载 · {}/{} 分片", t.remote_cnt, t.remote_tot)
        }
        PipelineStage::RemoteDownloading => "远端下载中".into(),
        PipelineStage::RemotePacking => "远端打包中".into(),
        PipelineStage::WaitingPull if t.pull_total > 0 && t.pull_bytes > 0 => format!(
            "等待拉取 · {} / {}",
            fmt_bytes(t.pull_bytes),
            fmt_bytes(t.pull_total)
        ),
        PipelineStage::WaitingPull if t.pull_total > 0 => {
            format!("等待拉取 · {}", fmt_bytes(t.pull_total))
        }
        PipelineStage::WaitingPull => "等待拉取".into(),
        PipelineStage::Pulling if t.pull_total > 0 => format!(
            "隧道拉取 · {} / {}",
            fmt_bytes(t.pull_bytes),
            fmt_bytes(t.pull_total)
        ),
        PipelineStage::Pulling => "隧道拉取中".into(),
        PipelineStage::Muxing if t.mux_phase == "排队等待封装" => "等待封装".into(),
        PipelineStage::Muxing if !t.mux_phase.is_empty() => format!("本地混流 · {}", t.mux_phase),
        PipelineStage::Muxing => "本地混流".into(),
        PipelineStage::Verifying if !t.mux_phase.is_empty() => {
            format!("校验入库 · {}", t.mux_phase)
        }
        PipelineStage::Verifying => "校验入库".into(),
        PipelineStage::Paused => "已暂停".into(),
        PipelineStage::Done => "已入库".into(),
        PipelineStage::Failed => "失败".into(),
        PipelineStage::Cancelled => "已取消".into(),
    }
}

pub fn render_download_popover_overlay(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let privacy = state.privacy_mode;
    let all_tasks = &state.m3u8_tasks;

    let mut ordered: Vec<M3u8TaskItem> =
        all_tasks.iter().filter(|t| is_active(t)).cloned().collect();
    let active_count = ordered.len();
    let total_speed: u64 = ordered.iter().map(task_speed_bps).sum();
    ordered.extend(all_tasks.iter().filter(|t| !is_active(t)).cloned());
    ordered.truncate(30);

    let finished_count = all_tasks.len().saturating_sub(active_count);
    let total_count = all_tasks.len();

    let st_backdrop = store.clone();
    let st_clear = store.clone();
    let st_all = store.clone();

    let popover_shadow = vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, if theme.is_dark() { 0.5 } else { 0.16 }),
        offset: point(px(0.0), px(12.0)),
        blur_radius: px(32.0),
        spread_radius: px(0.0),
        inset: false,
    }];

    // Full-screen transparent backdrop to dismiss on click-outside
    div()
        .id("dl-popover-backdrop")
        .absolute()
        .inset_0()
        .on_click(move |_, _, cx: &mut App| {
            st_backdrop.update(cx, |s, cx| s.close_dl_popover(cx));
        })
        .child(
            // Floating Popover Panel anchored right beneath the TitleBar download circle
            v_flex()
                .id("dl-popover-panel")
                .absolute()
                .top(px(46.0))
                .right(px(124.0))
                .w(px(416.0))
                .max_h(px(460.0))
                .rounded(px(12.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .shadow(popover_shadow)
                .overflow_hidden()
                .on_click(|_, _, cx: &mut App| {
                    cx.stop_propagation();
                })
                // Popover Header
                .child(
                    h_flex()
                        .h(px(44.0))
                        .px_4()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                        .text_color(theme.foreground)
                                        .child("下载"),
                                )
                                .when(active_count > 0, |el| {
                                    el.child(
                                        div()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(theme.accent)
                                            .text_color(theme.primary)
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .child(if total_speed > 0 {
                                                format!(
                                                    "进行中 {active_count} · {}",
                                                    fmt_speed(total_speed)
                                                )
                                            } else {
                                                format!("进行中 {active_count}")
                                            }),
                                    )
                                })
                                .when(active_count == 0 && total_count > 0, |el| {
                                    el.child(
                                        div()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(theme.muted)
                                            .text_color(theme.muted_foreground)
                                            .text_xs()
                                            .child(format!("{total_count} 项")),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .when(finished_count > 0, |el| {
                                    el.child(
                                        h_flex()
                                            .id("dl-pop-clear")
                                            .px_2()
                                            .py_1()
                                            .gap_1()
                                            .rounded(px(6.0))
                                            .items_center()
                                            .cursor_pointer()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .hover(|s| {
                                                s.bg(theme.muted).text_color(theme.foreground)
                                            })
                                            .child(Icon::new(IconName::Delete).xsmall())
                                            .child("清理")
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_clear.update(cx, |s, cx| {
                                                    s.m3u8_action(M3u8Action::ClearFinished, cx);
                                                });
                                            }),
                                    )
                                })
                                .child(
                                    h_flex()
                                        .id("dl-pop-all")
                                        .px_2()
                                        .py_1()
                                        .gap_1()
                                        .rounded(px(6.0))
                                        .items_center()
                                        .cursor_pointer()
                                        .text_xs()
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .text_color(theme.primary)
                                        .hover(|s| s.bg(theme.accent))
                                        .child("全部")
                                        .child(Icon::new(IconName::ExternalLink).xsmall())
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_all.update(cx, |s, cx| {
                                                s.close_dl_popover(cx);
                                                s.set_tab(MainTab::Downloads, cx);
                                            });
                                        }),
                                ),
                        ),
                )
                // Popover Body List
                .child(if ordered.is_empty() {
                    v_flex()
                        .py_10()
                        .px_6()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(40.0))
                                .h(px(40.0))
                                .rounded(px(999.0))
                                .bg(theme.muted)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::ArrowDown)
                                        .text_color(theme.muted_foreground),
                                ),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child("暂无下载任务"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("通过油猴脚本一键推送，或进入「下载」页添加"),
                        )
                        .into_any_element()
                } else {
                    v_flex()
                        .id("dl-pop-list-scroll")
                        .max_h(px(404.0))
                        .overflow_y_scrollbar()
                        .p_2()
                        .gap_1()
                        .children(
                            ordered
                                .into_iter()
                                .enumerate()
                                .map(|(i, task)| render_popover_item(i, task, privacy, store, cx)),
                        )
                        .into_any_element()
                }),
        )
}

fn render_popover_item(
    idx: usize,
    task: M3u8TaskItem,
    privacy: bool,
    store: &Entity<AppStore>,
    cx: &Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let theme = cx.theme();
    let active = is_active(&task);
    let is_done = task.stage == PipelineStage::Done;
    let is_failed = task.stage == PipelineStage::Failed;
    let is_cancelled = task.stage == PipelineStage::Cancelled;
    let can_open_detail = is_done && !task.code.is_empty();
    let pct = task_pct(&task);
    let speed = task_speed_bps(&task);

    let (icon_name, icon_fg, icon_bg) = if active {
        (IconName::ArrowDown, theme.primary, theme.accent)
    } else if is_done {
        (
            IconName::CircleCheck,
            theme.success,
            theme.success.opacity(0.14),
        )
    } else if is_failed {
        (
            IconName::CircleAlert,
            theme.danger,
            theme.danger.opacity(0.14),
        )
    } else {
        (IconName::CircleX, theme.muted_foreground, theme.muted)
    };

    let code_detail = task.code.clone();
    let code_play = task.code.clone();
    let id_cancel = task.id.clone();
    let id_retry = task.id.clone();
    let id_remove = task.id.clone();

    let st_detail = store.clone();
    let st_play = store.clone();
    let st_cancel = store.clone();
    let st_retry = store.clone();
    let st_remove = store.clone();

    let title_text = if task.title.is_empty() {
        task.url.clone()
    } else {
        task.title.clone()
    };

    h_flex()
        .id(("dl-pop-item", idx))
        .w_full()
        .px_2p5()
        .py_2()
        .gap_3()
        .rounded(px(10.0))
        .items_center()
        .when(can_open_detail, |el| el.cursor_pointer())
        .hover(|s| s.bg(theme.background))
        .on_click(move |_, _, cx: &mut App| {
            if can_open_detail {
                st_detail.update(cx, |s, cx| {
                    s.close_dl_popover(cx);
                    s.set_tab(MainTab::Library, cx);
                    s.select_video(code_detail.clone(), true, cx);
                });
            }
        })
        // Left 32x32 status icon badge
        .child(
            div()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(8.0))
                .bg(icon_bg)
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon_name).small().text_color(icon_fg)),
        )
        // Middle: Code + Title row, and Status/Progress row
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .when(!task.code.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(theme.muted)
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(task.code.clone()),
                            )
                        })
                        .child(if privacy {
                            blurred_title_inline(theme).into_any_element()
                        } else {
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme.foreground)
                                .truncate()
                                .child(title_text)
                                .into_any_element()
                        }),
                )
                .child(if active {
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .h(px(4.0))
                                .w_full()
                                .rounded(px(999.0))
                                .bg(theme.muted)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative((pct / 100.0).clamp(0.03, 1.0)))
                                        .bg(theme.primary),
                                ),
                        )
                        .child(
                            h_flex()
                                .justify_between()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(div().truncate().child(stage_detail(&task)))
                                .child(div().flex_shrink_0().child(if speed > 0 {
                                    format!("{pct:.1}% · {}", fmt_speed(speed))
                                } else {
                                    format!("{pct:.1}%")
                                })),
                        )
                        .into_any_element()
                } else if is_done {
                    h_flex()
                        .justify_between()
                        .items_center()
                        .text_xs()
                        .child(
                            div()
                                .text_color(theme.success)
                                .child(if task.pull_total > 0 {
                                    format!("已入库 · {}", fmt_bytes(task.pull_total))
                                } else {
                                    "已入库".to_string()
                                }),
                        )
                        .when(!task.code.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child("点击查看详情"),
                            )
                        })
                        .into_any_element()
                } else {
                    div()
                        .text_xs()
                        .text_color(if is_failed {
                            theme.danger
                        } else {
                            theme.muted_foreground
                        })
                        .truncate()
                        .child(if is_failed {
                            match &task.error {
                                Some(e) if !e.is_empty() => format!("失败 · {e}"),
                                _ => "失败".to_string(),
                            }
                        } else if is_cancelled {
                            "已取消".to_string()
                        } else {
                            stage_detail(&task)
                        })
                        .into_any_element()
                }),
        )
        // Right quick action buttons (Play / Cancel / Retry / Remove)
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .when(is_done && !task.code.is_empty(), |el| {
                    el.child(
                        div()
                            .id(("dl-pop-play", idx))
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(6.0))
                            .bg(theme.accent)
                            .text_color(theme.primary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.primary).text_color(theme.primary_foreground))
                            .child(Icon::new(IconName::Play).xsmall())
                            .on_click(move |_, _, cx: &mut App| {
                                cx.stop_propagation();
                                st_play.update(cx, |s, cx| {
                                    s.close_dl_popover(cx);
                                    s.play_in_system(code_play.clone(), cx);
                                });
                            }),
                    )
                })
                .when(active, |el| {
                    el.child(
                        div()
                            .id(("dl-pop-cancel", idx))
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .text_color(theme.muted_foreground)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.danger.opacity(0.14)).text_color(theme.danger))
                            .child(Icon::new(IconName::Close).xsmall())
                            .on_click(move |_, _, cx: &mut App| {
                                cx.stop_propagation();
                                st_cancel.update(cx, |s, cx| {
                                    s.m3u8_action(M3u8Action::Cancel(id_cancel.clone()), cx);
                                });
                            }),
                    )
                })
                .when(is_failed || is_cancelled, |el| {
                    el.child(
                        div()
                            .id(("dl-pop-retry", idx))
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .text_color(theme.muted_foreground)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.muted).text_color(theme.foreground))
                            .child(Icon::new(IconName::RotateCw).xsmall())
                            .on_click(move |_, _, cx: &mut App| {
                                cx.stop_propagation();
                                st_retry.update(cx, |s, cx| {
                                    s.m3u8_action(M3u8Action::Retry(id_retry.clone()), cx);
                                });
                            }),
                    )
                })
                .when(!active, |el| {
                    el.child(
                        div()
                            .id(("dl-pop-remove", idx))
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .text_color(theme.muted_foreground)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.muted).text_color(theme.foreground))
                            .child(Icon::new(IconName::Close).xsmall())
                            .on_click(move |_, _, cx: &mut App| {
                                cx.stop_propagation();
                                st_remove.update(cx, |s, cx| {
                                    s.m3u8_action(M3u8Action::Remove(id_remove.clone()), cx);
                                });
                            }),
                    )
                }),
        )
}
