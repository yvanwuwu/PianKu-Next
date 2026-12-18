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

    v_flex()
        .id("cloud-view-scroll")
        .flex_1()
        .h_full()
        .overflow_y_scrollbar()
        .p_5()
        .gap_4()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xl()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child("Google Drive 云盘影片"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "已归档云端影片 {} 部 · 本地删除后仍可通过本机 Range 代理在线流式播放",
                                    cloud_videos.len()
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("cloud-sync-remote")
                                .primary()
                                .small()
                                .disabled(!authorized || loading)
                                .label(if loading {
                                    "拉取云端列表中…"
                                } else {
                                    "刷新并对账云端文件"
                                })
                                .on_click(move |_, _, cx: &mut App| {
                                    st_sync.update(cx, |s, cx| s.refresh_remote_files(cx));
                                }),
                        )
                        .child(
                            Button::new("cloud-settings")
                                .ghost()
                                .small()
                                .label("云盘设置")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_cfg.update(cx, |s, cx| {
                                        s.set_settings_tab(SettingsSubTab::Cloud, cx);
                                        s.set_tab(MainTab::Settings, cx);
                                    });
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
        })
}
