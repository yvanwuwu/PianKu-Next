//! Phase 7b: Google Drive Cloud Archive & Remote Files Reconciler.

use crate::format::{fmt_bytes, fmt_duration};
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
    px,
};
use pianku_app::MainTab;

pub fn render_cloud_view(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let authorized = state.gdrive_status.as_ref().is_some_and(|g| g.authorized);
    let cloud_videos: Vec<_> = state
        .snapshot
        .as_ref()
        .map(|s| {
            s.videos
                .iter()
                .filter(|v| v.storage_mode == "cloud" || v.storage_mode == "both")
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let remote_files = state.remote_files.clone();
    let loading = state.remote_files_loading;

    let st_sync = store.clone();
    let st_cfg = store.clone();
    let total_cloud_bytes: u64 = if !remote_files.is_empty() {
        remote_files.iter().map(|f| f.size_bytes).sum()
    } else {
        cloud_videos.iter().map(|v| v.size_bytes).sum()
    };
    let root_folder = state
        .gdrive_status
        .as_ref()
        .map(|g| g.root_folder.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "PianKu".into());
    let file_count_display = if !remote_files.is_empty() {
        remote_files.len()
    } else {
        cloud_videos.len()
    };

    v_flex()
        .id("cloud-view-scroll")
        .flex_1()
        .w_full()
        .min_w_0()
        .h_full()
        .overflow_y_scrollbar()
        .p_5()
        .child(
            v_flex()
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
                                        .child("Google Drive 网盘管理"),
                                )
                                .child(div().text_xs().text_color(theme.muted_foreground).child(
                                    "独立浏览与管理 Google Drive 云端文件，支持直接流式播放与清理云端文件。",
                                )),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .when(authorized, |el| {
                                    el.child(
                                        Button::new("cloud-sync-remote")
                                            .primary()
                                            .small()
                                            .disabled(loading)
                                            .label(if loading {
                                                "拉取云端列表中…"
                                            } else {
                                                "刷新并对账云端文件"
                                            })
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_sync
                                                    .update(cx, |s, cx| s.refresh_remote_files(cx));
                                            }),
                                    )
                                })
                                .child(
                                    Button::new("cloud-settings")
                                        .ghost()
                                        .small()
                                        .label("账号与根目录设置")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_cfg.update(cx, |s, cx| {
                                                s.set_settings_tab(SettingsSubTab::Cloud, cx);
                                                s.set_tab(MainTab::Settings, cx);
                                            });
                                        }),
                                ),
                        ),
                )
                // 3-column Summary Stat Cards (matching Screenshot 12)
                .child(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .child(
                            v_flex()
                                .flex_1()
                                .p_4()
                                .gap_1()
                                .rounded(px(10.0))
                                .bg(theme.popover)
                                .border_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("云端文件"),
                                )
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                        .text_color(theme.foreground)
                                        .child(format!("{file_count_display} 部")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("片库已归档 {} 部", cloud_videos.len())),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .p_4()
                                .gap_1()
                                .rounded(px(10.0))
                                .bg(theme.popover)
                                .border_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("云端总占用"),
                                )
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                        .text_color(theme.foreground)
                                        .child(if total_cloud_bytes > 0 {
                                            fmt_bytes(total_cloud_bytes)
                                        } else {
                                            "--".to_string()
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("目录: {root_folder}/")),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .p_4()
                                .gap_1()
                                .rounded(px(10.0))
                                .bg(theme.popover)
                                .border_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Google Drive 账号"),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                        .text_color(if authorized {
                                            theme.success
                                        } else {
                                            theme.danger
                                        })
                                        .child(if authorized { "已授权" } else { "未授权" }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(if authorized {
                                            "支持在线流式播放与远程管理"
                                        } else {
                                            "请先在设置中完成授权"
                                        }),
                                ),
                        ),
                )
        // Cloud-backed library videos
        .child(
            v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(format!("片库已归档云端影片（{}）", cloud_videos.len())),
                )
                .when(cloud_videos.is_empty(), |el| {
                    el.child(
                        div()
                            .p_4()
                            .rounded(px(8.0))
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("暂无云端归档影片，可在影片详情面板或「上传」页发起 Google Drive 分片上传。"),
                    )
                })
                .children(cloud_videos.into_iter().enumerate().map(|(i, v)| {
                    let has_local = v.file_status == "available";
                    let code_play = v.code.clone();
                    let code_del_local = v.code.clone();
                    let code_del_cloud = v.code.clone();
                    let st_p = store.clone();
                    let st_dl = store.clone();
                    let st_dc = store.clone();
                    h_flex()
                        .p_3()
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
                                .gap_2p5()
                                .items_center()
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
                                        .text_sm()
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(v.title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "{} · {} · {}",
                                            v.actress,
                                            fmt_duration(v.duration_secs),
                                            if has_local { "本地+云端" } else { "仅云端" }
                                        )),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .child(
                                    Button::new(("cld-play", i))
                                        .primary()
                                        .xsmall()
                                        .label("在线播放")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_p.update(cx, |s, cx| {
                                                s.play_in_system(code_play.clone(), cx);
                                            });
                                        }),
                                )
                                .when(has_local, |el| {
                                    el.child(
                                        Button::new(("cld-del-local", i))
                                            .warning()
                                            .xsmall()
                                            .label("删本地")
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_dl.update(cx, |s, cx| {
                                                    s.delete_local_after_cloud(
                                                        code_del_local.clone(),
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                                })
                                .child(
                                    Button::new(("cld-del-remote", i))
                                        .danger()
                                        .xsmall()
                                        .label("删云端")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_dc.update(cx, |s, cx| {
                                                s.delete_cloud_video(
                                                    code_del_cloud.clone(),
                                                    true,
                                                    cx,
                                                );
                                            });
                                        }),
                                ),
                        )
                })),
        )
        // Remote Drive raw file listing
        .when(!remote_files.is_empty(), |el| {
            el.child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(format!("Google Drive 远端文件列表（{}）", remote_files.len())),
                    )
                    .children(remote_files.into_iter().enumerate().map(|(i, item)| {
                        let fid = item.file_id.clone();
                        let st = store.clone();
                        h_flex()
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_3()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(if item.folder_path.is_empty() {
                                                item.name
                                            } else {
                                                format!("{}/{}", item.folder_path, item.name)
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_color(theme.muted_foreground)
                                            .child(fmt_bytes(item.size_bytes)),
                                    ),
                            )
                            .child(
                                Button::new(("rem-del", i))
                                    .danger()
                                    .xsmall()
                                    .label("删除远端文件")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st.update(cx, |s, cx| {
                                            s.delete_remote_file(fid.clone(), cx);
                                        });
                                    }),
                            )
                    })),
            )
        }),
        )
}
