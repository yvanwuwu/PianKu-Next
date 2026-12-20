//! Phase 6a: m3u8 Download Queue, Add Task Dialog, Pairing Token / Userscript Copy,
//! Remote Server Health Check, and Client / Remote Logs Viewer.

use crate::format::{fmt_bytes, fmt_speed};
use crate::runtime::UiRuntime;
use crate::state::{AppStore, M3u8Action};
use crate::ui::windows;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Styled, Window,
    component::{
        ActiveTheme as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};
use pianku_app::ToastLevel;
use pianku_core::model::VideoExtraMeta;
use pianku_downloader::pipeline::{AddM3u8ItemReq, M3u8TaskItem, PipelineStage};
use std::collections::HashMap;

pub fn render_downloads_view(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let tasks = state.m3u8_tasks.clone();
    let health = state.dl_health.clone();
    let client_logs = state.dl_client_logs.clone();
    let remote_logs = state.dl_remote_logs.clone();
    let core = UiRuntime::global(cx).core();
    let push_token = core.push_token();
    let push_port = core.push_port();
    let server_url = state.dl_settings.server_url.clone();

    let st_add = store.clone();
    let st_pause_all = store.clone();
    let st_resume_all = store.clone();
    let st_clear = store.clone();
    let st_health = store.clone();
    let st_logs_c = store.clone();
    let st_logs_r = store.clone();
    let st_copy_tok = store.clone();
    let st_copy_us = store.clone();

    v_flex()
        .id("downloads-view-scroll")
        .flex_1()
        .w_full()
        .min_w_0()
        .h_full()
        .overflow_y_scrollbar()
        .p_5()
        .child(
            v_flex()
                .w_full()
                .max_w(px(1100.0))
                .mx_auto()
                .gap_4()
        // Header & Actions
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xl()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child("m3u8 下载队列"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "远端节点：{server_url} · 本机推送端口 127.0.0.1:{push_port}"
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .flex_wrap()
                        .child(
                            Button::new("dl-add-task")
                                .primary()
                                .small()
                                .label("+ 新增 m3u8 任务")
                                .on_click(move |_, window, cx: &mut App| {
                                    open_add_m3u8_dialog(st_add.clone(), window, cx);
                                }),
                        )
                        .child(
                            Button::new("dl-pause-all")
                                .small()
                                .label("全部暂停")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_pause_all.update(cx, |s, cx| {
                                        s.m3u8_action(M3u8Action::PauseAll, cx)
                                    });
                                }),
                        )
                        .child(
                            Button::new("dl-resume-all")
                                .small()
                                .label("全部继续")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_resume_all.update(cx, |s, cx| {
                                        s.m3u8_action(M3u8Action::ResumeAll, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new("dl-clear-done")
                                .ghost()
                                .small()
                                .label("清理已完成")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_clear.update(cx, |s, cx| {
                                        s.m3u8_action(M3u8Action::ClearFinished, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new("dl-open-tasks-win")
                                .ghost()
                                .small()
                                .label("独立任务窗口")
                                .on_click(|_, _, cx: &mut App| windows::open_tasks_window(cx)),
                        ),
                ),
        )
        // Health & Userscript Pairing Bar
        .child(
            h_flex()
                .p_3()
                .gap_3()
                .rounded(px(10.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .items_center()
                .justify_between()
                .flex_wrap()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("dl-check-health")
                                .xsmall()
                                .label("检测远端服务")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_health.update(cx, |s, cx| s.check_dl_health(cx));
                                }),
                        )
                        .child(div().text_xs().text_color(theme.muted_foreground).child(
                            match health {
                                None => "未检测".into(),
                                Some(Ok(h)) => format!(
                                    "✓ 在线 v{} · 活跃任务 {} · 可用 {:.1} GB",
                                    h.version, h.active_jobs, h.free_gb
                                ),
                                Some(Err(e)) => format!("✕ 连接失败：{e}"),
                            },
                        )),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(
                            Button::new("dl-copy-token")
                                .ghost()
                                .xsmall()
                                .label("复制油猴配对 Token")
                                .on_click(move |_, _, cx: &mut App| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        push_token.clone(),
                                    ));
                                    st_copy_tok.update(cx, |s, cx| {
                                        s.toast(
                                            ToastLevel::Success,
                                            "配对 Token 已复制到剪贴板",
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .child(
                            Button::new("dl-copy-userscript")
                                .ghost()
                                .xsmall()
                                .label("复制油猴脚本源码")
                                .on_click(move |_, _, cx: &mut App| {
                                    let src = UiRuntime::global(cx).core().userscript_source();
                                    cx.write_to_clipboard(ClipboardItem::new_string(src));
                                    st_copy_us.update(cx, |s, cx| {
                                        s.toast(
                                            ToastLevel::Success,
                                            "含当前配对 Token 的油猴脚本已复制",
                                            cx,
                                        );
                                    });
                                }),
                        ),
                ),
        )
        // Queue List
        .child(if tasks.is_empty() {
            v_flex()
                .p_6()
                .rounded(px(10.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.foreground)
                        .child("当前没有 m3u8 下载任务"),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(
                    "可通过油猴脚本一键推送到 127.0.0.1:17980，或点击上方「+ 新增 m3u8 任务」。",
                ))
                .into_any_element()
        } else {
            v_flex()
                .gap_2p5()
                .children(
                    tasks
                        .into_iter()
                        .enumerate()
                        .map(|(i, t)| render_m3u8_task_card(i, t, store, cx)),
                )
                .into_any_element()
        })
        // Logs Panel (Client + Remote)
        .child(
            v_flex()
                .p_4()
                .gap_2()
                .rounded(px(10.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child("运行日志（客户端 / 远端节点）"),
                        )
                        .child(
                            h_flex()
                                .gap_1p5()
                                .child(
                                    Button::new("dl-ref-clogs")
                                        .ghost()
                                        .xsmall()
                                        .label("刷新本机日志")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_logs_c.update(cx, |s, cx| s.refresh_client_logs(cx));
                                        }),
                                )
                                .child(
                                    Button::new("dl-ref-rlogs")
                                        .ghost()
                                        .xsmall()
                                        .label("拉取远端日志")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_logs_r.update(cx, |s, cx| s.refresh_remote_logs(cx));
                                        }),
                                ),
                        ),
                )
                .child(
                    v_flex()
                        .max_h(px(180.0))
                        .p_2p5()
                        .rounded(px(6.0))
                        .bg(theme.background)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .gap_0p5()
                        .children(
                            client_logs
                                .iter()
                                .rev()
                                .take(12)
                                .chain(remote_logs.iter().rev().take(8))
                                .map(|line| div().truncate().child(line.clone())),
                        ),
                ),
        ),
        )
}

fn stage_label(stage: &PipelineStage) -> &'static str {
    match stage {
        PipelineStage::Queued => "排队中",
        PipelineStage::RemoteDownloading => "远端下载",
        PipelineStage::RemotePacking => "远端打包",
        PipelineStage::WaitingPull => "等待拉取",
        PipelineStage::Pulling => "隧道拉取",
        PipelineStage::Muxing => "本地混流",
        PipelineStage::Verifying => "校验入库",
        PipelineStage::Done => "已完成",
        PipelineStage::Failed => "失败",
        PipelineStage::Cancelled => "已取消",
        PipelineStage::Paused => "已暂停",
    }
}

fn stage_display(task: &M3u8TaskItem) -> String {
    match task.stage {
        PipelineStage::Muxing if task.mux_phase == "排队等待封装" => "等待封装 (排队中)".into(),
        PipelineStage::Muxing | PipelineStage::Verifying if !task.mux_phase.is_empty() => {
            format!("{} ({})", stage_label(&task.stage), task.mux_phase)
        }
        PipelineStage::WaitingPull if task.pull_total > 0 => {
            if task.pull_bytes > 0 {
                format!(
                    "{} (已拉 {} / {})",
                    stage_label(&task.stage),
                    fmt_bytes(task.pull_bytes),
                    fmt_bytes(task.pull_total)
                )
            } else {
                format!("{} ({}，排队中)", stage_label(&task.stage), fmt_bytes(task.pull_total))
            }
        }
        _ => stage_label(&task.stage).into(),
    }
}

fn task_progress(task: &M3u8TaskItem) -> f32 {
    match task.stage {
        PipelineStage::Done => 1.0,
        PipelineStage::Muxing | PipelineStage::Verifying => {
            (task.mux_progress.clamp(0.0, 100.0) / 100.0) as f32
        }
        PipelineStage::Pulling | PipelineStage::WaitingPull => {
            if task.pull_total > 0 {
                (task.pull_bytes as f64 / task.pull_total as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        }
        PipelineStage::Paused | PipelineStage::Failed | PipelineStage::Cancelled => {
            if task.pull_total > 0 {
                (task.pull_bytes as f64 / task.pull_total as f64).clamp(0.0, 1.0) as f32
            } else if task.remote_tot > 0 {
                (task.remote_cnt as f64 / task.remote_tot as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        }
        PipelineStage::RemoteDownloading => {
            if task.remote_tot > 0 {
                (task.remote_cnt as f64 / task.remote_tot as f64).clamp(0.0, 1.0) as f32
            } else {
                0.15
            }
        }
        PipelineStage::RemotePacking => 0.9,
        PipelineStage::Queued => 0.0,
    }
}

pub fn render_m3u8_task_card(
    idx: usize,
    task: M3u8TaskItem,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let pct = task_progress(&task);
    let status_color = match task.stage {
        PipelineStage::Done => theme.success,
        PipelineStage::Failed => theme.danger,
        PipelineStage::Paused | PipelineStage::Cancelled => theme.warning,
        _ => theme.primary,
    };
    let is_terminal = matches!(
        task.stage,
        PipelineStage::Done | PipelineStage::Failed | PipelineStage::Cancelled
    );
    let speed = if task.pull_speed > 0.0 {
        task.pull_speed as u64
    } else {
        task.remote_speed as u64
    };
    let bytes_info = if task.pull_total > 0 {
        format!(
            "{} / {}",
            fmt_bytes(task.pull_bytes),
            fmt_bytes(task.pull_total)
        )
    } else if task.remote_bytes > 0 {
        fmt_bytes(task.remote_bytes)
    } else {
        "—".into()
    };

    let id_pause = task.id.clone();
    let id_resume = task.id.clone();
    let id_retry = task.id.clone();
    let id_cancel = task.id.clone();
    let id_remove = task.id.clone();
    let st1 = store.clone();
    let st2 = store.clone();
    let st3 = store.clone();
    let st4 = store.clone();
    let st5 = store.clone();

    v_flex()
        .p_3p5()
        .gap_2()
        .rounded(px(10.0))
        .bg(theme.popover)
        .border_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .truncate()
                                .child(if task.title.is_empty() {
                                    task.code.clone()
                                } else {
                                    task.title.clone()
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(format!(
                                    "{} · {} · {} · {}",
                                    task.actress,
                                    stage_display(&task),
                                    bytes_info,
                                    fmt_speed(speed)
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .when(!is_terminal && task.stage != PipelineStage::Paused, |el| {
                            el.child(
                                Button::new(("m3u8-pause", idx))
                                    .xsmall()
                                    .ghost()
                                    .label("暂停")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st1.update(cx, |s, cx| {
                                            s.m3u8_action(M3u8Action::Pause(id_pause.clone()), cx);
                                        });
                                    }),
                            )
                        })
                        .when(task.stage == PipelineStage::Paused, |el| {
                            el.child(
                                Button::new(("m3u8-resume", idx))
                                    .xsmall()
                                    .primary()
                                    .label("继续")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st2.update(cx, |s, cx| {
                                            s.m3u8_action(
                                                M3u8Action::Resume(id_resume.clone()),
                                                cx,
                                            );
                                        });
                                    }),
                            )
                        })
                        .when(
                            matches!(task.stage, PipelineStage::Failed | PipelineStage::Cancelled),
                            |el| {
                                el.child(
                                    Button::new(("m3u8-retry", idx))
                                        .xsmall()
                                        .label("重试")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st3.update(cx, |s, cx| {
                                                s.m3u8_action(
                                                    M3u8Action::Retry(id_retry.clone()),
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                            },
                        )
                        .when(!is_terminal, |el| {
                            el.child(
                                Button::new(("m3u8-cancel", idx))
                                    .xsmall()
                                    .danger()
                                    .label("取消")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st4.update(cx, |s, cx| {
                                            s.m3u8_action(
                                                M3u8Action::Cancel(id_cancel.clone()),
                                                cx,
                                            );
                                        });
                                    }),
                            )
                        })
                        .when(is_terminal, |el| {
                            el.child(
                                Button::new(("m3u8-rm", idx))
                                    .xsmall()
                                    .ghost()
                                    .label("移除")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st5.update(cx, |s, cx| {
                                            s.m3u8_action(
                                                M3u8Action::Remove(id_remove.clone()),
                                                cx,
                                            );
                                        });
                                    }),
                            )
                        }),
                ),
        )
        .child(
            div()
                .h(px(5.0))
                .w_full()
                .rounded(px(999.0))
                .bg(theme.muted)
                .overflow_hidden()
                .child(div().h_full().w(relative(pct)).bg(status_color)),
        )
        .when_some(task.error.filter(|e| !e.is_empty()), |el, err| {
            el.child(div().text_xs().text_color(theme.danger).child(err))
        })
}

fn open_add_m3u8_dialog(store: Entity<AppStore>, window: &mut Window, cx: &mut App) {
    let url_in = cx.new(|cx| InputState::new(window, cx).placeholder("https://.../playlist.m3u8"));
    let title_in = cx.new(|cx| InputState::new(window, cx).placeholder("番号 / 标题（可选）"));
    let actress_in = cx.new(|cx| InputState::new(window, cx).placeholder("演员名（可选）"));
    let referer_in = cx.new(|cx| InputState::new(window, cx).placeholder("Referer（可选）"));

    window.open_dialog(cx, move |dialog, _, _| {
        let u_c = url_in.clone();
        let t_c = title_in.clone();
        let a_c = actress_in.clone();
        let r_c = referer_in.clone();
        let st = store.clone();

        dialog
            .title("新增 m3u8 下载任务")
            .child(
                v_flex()
                    .gap_2()
                    .child(Input::new(&url_in).small())
                    .child(Input::new(&title_in).small())
                    .child(Input::new(&actress_in).small())
                    .child(Input::new(&referer_in).small()),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("add-m3u8-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("add-m3u8-ok")
                            .primary()
                            .small()
                            .label("加入队列")
                            .on_click(move |_, w, cx| {
                                let url = u_c.read(cx).value().trim().to_string();
                                if !url.is_empty() {
                                    let mut headers = HashMap::new();
                                    let referer = r_c.read(cx).value().trim().to_string();
                                    if !referer.is_empty() {
                                        headers.insert("Referer".to_string(), referer);
                                    }
                                    let req = AddM3u8ItemReq {
                                        title: t_c.read(cx).value().trim().to_string(),
                                        url,
                                        headers,
                                        engine: "auto".into(),
                                        actress: a_c.read(cx).value().trim().to_string(),
                                        page_url: String::new(),
                                        cover_url: String::new(),
                                        avatar_url: String::new(),
                                        meta: VideoExtraMeta::default(),
                                    };
                                    st.update(cx, |s, cx| s.enqueue_m3u8(vec![req], cx));
                                    w.close_dialog(cx);
                                }
                            }),
                    ),
            )
    });
}
