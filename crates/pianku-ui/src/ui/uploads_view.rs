//! Phase 7a: Google Drive Resumable Upload Queue (64MiB streaming chunks, pause/resume/cancel).

use crate::format::{fmt_bytes, fmt_speed};
use crate::state::{AppStore, SettingsSubTab};
use gpui_kit::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Styled, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};
use pianku_app::MainTab;

pub fn render_uploads_view(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let authorized = state.gdrive_status.as_ref().is_some_and(|g| g.authorized);
    let progress_items: Vec<_> = state.upload_progress.values().cloned().collect();
    let sessions: Vec<(String, _)> = state
        .upload_sessions
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    // Candidate finalized local-only videos available to queue for upload (matching Old PianKu)
    let finalized_candidates: Vec<_> = state
        .snapshot
        .as_ref()
        .map(|s| {
            s.videos
                .iter()
                .filter(|v| {
                    v.user.finalized && v.file_status == "available" && v.storage_mode == "local"
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let st_settings = store.clone();
    let st_refresh = store.clone();
    let active_upload_count = progress_items.len() + sessions.len();

    let content = v_flex()
        .w_full()
        .max_w(px(1080.0))
        .mx_auto()
        .gap_4()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_3()
                .flex_wrap()
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .text_color(theme.foreground)
                                .child("Google Drive 上传队列"),
                        )
                        .child(div().text_xs().text_color(theme.muted_foreground).child(
                            "支持 64 MiB 流式分片断点续传（暂停或重启不丢进度）；上传并校验完成后保留本地，供你先试播网盘再手动删除本地释放空间。",
                        )),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .px_2p5()
                                .py_1()
                                .rounded(px(999.0))
                                .bg(if authorized {
                                    theme.success.opacity(0.14)
                                } else {
                                    theme.warning.opacity(0.14)
                                })
                                .text_color(if authorized {
                                    theme.success
                                } else {
                                    theme.warning
                                })
                                .text_xs()
                                .child(if authorized {
                                    "已授权 Google Drive"
                                } else {
                                    "未授权 Google Drive"
                                }),
                        )
                        .child(
                            Button::new("ul-refresh")
                                .ghost()
                                .small()
                                .label("刷新断点")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_refresh.update(cx, |s, cx| s.refresh_upload_sessions(cx));
                                }),
                        )
                        .child(
                            Button::new("ul-goto-auth")
                                .ghost()
                                .small()
                                .label("网盘设置")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_settings.update(cx, |s, cx| {
                                        s.set_settings_tab(SettingsSubTab::Cloud, cx);
                                        s.set_tab(MainTab::Settings, cx);
                                    });
                                }),
                        ),
                ),
        )
        // Current upload tasks section (always shown, matching Screenshot 10)
        .child(
            v_flex()
                .w_full()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(format!("当前上传任务 ({active_upload_count})")),
                )
                .when(progress_items.is_empty() && sessions.is_empty(), |el| {
                    el.child(
                        div()
                            .w_full()
                            .py_8()
                            .px_4()
                            .rounded(px(10.0))
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .text_center()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("当前没有进行中或暂停的上传任务。将影片标为「决定版」后即可在下方或详情页一键上传。"),
                    )
                }),
        )
        // Active Upload Progress Cards
        .when(!progress_items.is_empty(), |el| {
            el.child(
                v_flex()
                    .gap_2p5()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("实时上传进度"),
                    )
                    .children(progress_items.into_iter().enumerate().map(|(i, p)| {
                        let code_p = p.code.clone();
                        let code_c = p.code.clone();
                        let st_p = store.clone();
                        let st_c = store.clone();
                        let running =
                            !matches!(p.stage.as_str(), "done" | "error" | "cancelled" | "paused");
                        let frac = (p.percent.clamp(0.0, 100.0) / 100.0) as f32;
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
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(theme.primary)
                                                    .child(p.code),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(p.message),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_1p5()
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!(
                                                        "{} / {} · {} ({:.1}%)",
                                                        fmt_bytes(p.bytes_sent),
                                                        fmt_bytes(p.total_bytes),
                                                        fmt_speed(p.speed_bps),
                                                        p.percent
                                                    )),
                                            )
                                            .when(running, |el| {
                                                el.child(
                                                    Button::new(("ul-pause", i))
                                                        .xsmall()
                                                        .ghost()
                                                        .label("暂停")
                                                        .on_click(move |_, _, cx: &mut App| {
                                                            st_p.update(cx, |s, cx| {
                                                                s.pause_gdrive_upload(&code_p, cx);
                                                            });
                                                        }),
                                                )
                                            })
                                            .child(
                                                Button::new(("ul-cancel", i))
                                                    .xsmall()
                                                    .danger()
                                                    .label("取消")
                                                    .on_click(move |_, _, cx: &mut App| {
                                                        st_c.update(cx, |s, cx| {
                                                            s.cancel_gdrive_upload(
                                                                code_c.clone(),
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .h(px(6.0))
                                    .w_full()
                                    .rounded(px(999.0))
                                    .bg(theme.muted)
                                    .overflow_hidden()
                                    .child(div().h_full().w(relative(frac)).bg(theme.primary)),
                            )
                    })),
            )
        })
        // Saved Breakpoint Sessions
        .when(!sessions.is_empty(), |el| {
            el.child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(format!("已保存的断点续传会话（{}）", sessions.len())),
                    )
                    .children(
                        sessions
                            .into_iter()
                            .enumerate()
                            .map(|(i, (code_key, sess))| {
                                let code_r = code_key.clone();
                                let actress_r = state
                                    .video_by_code(&code_key)
                                    .map(|v| v.actress.clone())
                                    .unwrap_or_default();
                                let code_c = code_key.clone();
                                let st_r = store.clone();
                                let st_c = store.clone();
                                h_flex()
                                    .p_3()
                                    .rounded(px(8.0))
                                    .bg(theme.popover)
                                    .border_1()
                                    .border_color(theme.border)
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        v_flex()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .child(format!(
                                                        "{code_key} · {}",
                                                        sess.remote_path
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!(
                                                        "已传 {} / {}",
                                                        fmt_bytes(sess.bytes_sent),
                                                        fmt_bytes(sess.total_bytes)
                                                    )),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_1p5()
                                            .child(
                                                Button::new(("sess-resume", i))
                                                    .primary()
                                                    .xsmall()
                                                    .label("继续上传")
                                                    .on_click(move |_, _, cx: &mut App| {
                                                        st_r.update(cx, |s, cx| {
                                                            s.upload_video_to_gdrive(
                                                                code_r.clone(),
                                                                actress_r.clone(),
                                                                0.0,
                                                                false,
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                            )
                                            .child(
                                                Button::new(("sess-abort", i))
                                                    .danger()
                                                    .xsmall()
                                                    .label("丢弃断点")
                                                    .on_click(move |_, _, cx: &mut App| {
                                                        st_c.update(cx, |s, cx| {
                                                            s.cancel_gdrive_upload(
                                                                code_c.clone(),
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                            ),
                                    )
                            }),
                    ),
            )
        })
        // Finalized Local Videos Ready to Upload (matching Screenshot 10)
        .child(
            v_flex()
                .w_full()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(format!("待上传的决定版 ({})", finalized_candidates.len())),
                )
                .when(finalized_candidates.is_empty(), |el| {
                    el.child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(px(10.0))
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("没有待上传的本地决定版影片。在影片详情页点击「标为决定版」后会自动出现在这里。"),
                    )
                })
                .children(finalized_candidates.into_iter().enumerate().map(|(i, v)| {
                    let c1 = v.code.clone();
                    let a1 = v.actress.clone();
                    let d1 = v.duration_secs;
                    let c2 = v.code.clone();
                    let a2 = v.actress.clone();
                    let d2 = v.duration_secs;
                    let st1 = store.clone();
                    let st2 = store.clone();
                    h_flex()
                        .px_3()
                        .py_2()
                        .rounded(px(8.0))
                        .bg(theme.popover)
                        .border_1()
                        .border_color(theme.border)
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(96.0))
                                        .text_xs()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(theme.primary)
                                        .child(v.code),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .text_xs()
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(v.title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(fmt_bytes(v.size_bytes)),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .child(
                                    Button::new(("ul-keep", i))
                                        .xsmall()
                                        .disabled(!authorized)
                                        .label("备份上传")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st1.update(cx, |s, cx| {
                                                s.upload_video_to_gdrive(
                                                    c1.clone(),
                                                    a1.clone(),
                                                    d1,
                                                    false,
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .child(
                                    Button::new(("ul-move", i))
                                        .xsmall()
                                        .info()
                                        .disabled(!authorized)
                                        .label("上传后删本地")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st2.update(cx, |s, cx| {
                                                s.upload_video_to_gdrive(
                                                    c2.clone(),
                                                    a2.clone(),
                                                    d2,
                                                    true,
                                                    cx,
                                                );
                                            });
                                        }),
                                ),
                        )
                })),
        );

    v_flex()
        .id("uploads-view-scroll")
        .flex_1()
        .w_full()
        .min_w_0()
        .h_full()
        .overflow_y_scrollbar()
        .p_5()
        .child(content)
}
