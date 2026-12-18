//! Phase 3b: Docked right-hand Video Detail Panel with inline markers, cover replacement,
//! metadata editing dialog, clip list, and cloud/file actions.

use crate::format::{fmt_bytes, fmt_duration};
use crate::privacy::{blurred_image, blurred_title_bars};
use crate::runtime::UiRuntime;
use crate::state::AppStore;
use crate::theme::PianKuPalette;
use crate::ui::windows;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, StatefulInteractiveElement, Styled, StyledImage as _, Window,
    component::{
        ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, img,
    prelude::FluentBuilder as _,
    px,
};
use pianku_core::store::{LibraryVideoItem, VideoMetaPatch, VideoUserMetaPatch};

pub fn render_detail_panel(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let theme = cx.theme();
    let palette = *cx.global::<PianKuPalette>();
    let video = store.read(cx).selected_video().cloned();
    let store_close = store.clone();

    v_flex()
        .w(px(356.0))
        .h_full()
        .flex_shrink_0()
        .bg(theme.popover)
        .border_l_1()
        .border_color(theme.border)
        // Header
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
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(
                            video
                                .as_ref()
                                .map(|v| format!("影片详情 · {}", v.code))
                                .unwrap_or_else(|| "详情面板".into()),
                        ),
                )
                .child(
                    Button::new("detail-close")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("关闭详情 (Esc)")
                        .on_click(move |_, _, cx: &mut App| {
                            store_close.update(cx, |s, cx| s.close_detail_panel(cx));
                        }),
                ),
        )
        // Body
        .child(match video {
            None => v_flex()
                .flex_1()
                .p_6()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.foreground)
                        .child("尚未选中影片"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("在海报墙或列表中点击任意影片，即可在此查看与编辑详情。"),
                )
                .into_any_element(),
            Some(v) => render_video_detail_body(v, store, palette, cx).into_any_element(),
        })
}

fn render_video_detail_body(
    video: LibraryVideoItem,
    store: &Entity<AppStore>,
    palette: PianKuPalette,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let theme = cx.theme();
    let privacy = store.read(cx).privacy_mode;
    let core = UiRuntime::global(cx).core();
    let cover_path = core.resolve_asset_path(&video.cover);
    let blurred_cover = if privacy {
        cover_path.as_deref().and_then(blurred_image)
    } else {
        None
    };
    let has_local = video.file_status == "available";
    let has_cloud = video.storage_mode == "cloud" || video.storage_mode == "both";

    let code_play = video.code.clone();
    let code_clip = video.code.clone();
    let code_cover = video.code.clone();
    let code_reveal = video.code.clone();
    let code_relocate = video.code.clone();
    let code_upload = video.code.clone();
    let code_del_local = video.code.clone();
    let actress_upload = video.actress.clone();
    let dur_upload = video.duration_secs;
    let video_for_edit = video.clone();

    let st_play = store.clone();
    let st_cover = store.clone();
    let st_reveal = store.clone();
    let st_relocate = store.clone();
    let st_upload = store.clone();
    let st_del_local = store.clone();
    let st_edit = store.clone();

    let is_fav = video.user.favorite;
    let is_watched = video.user.watched;
    let is_finalized = video.user.finalized;
    let cur_rating = video.user.rating;

    let code_fav = video.code.clone();
    let st_fav = store.clone();
    let code_watch = video.code.clone();
    let st_watch = store.clone();
    let code_fin = video.code.clone();
    let st_fin = store.clone();

    v_flex()
        .id("detail-scroll-body")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .p_4()
        .gap_3p5()
        // Cover preview
        .child(
            div()
                .relative()
                .h(px(196.0))
                .w_full()
                .rounded(px(10.0))
                .bg(theme.muted)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .when(!privacy, |el| {
                    el.when_some(cover_path, |el, p| {
                        el.child(img(p).size_full().object_fit(ObjectFit::Cover))
                    })
                })
                .when(privacy, |el| {
                    el.when_some(blurred_cover, |el, b| {
                        el.child(img(b).size_full().object_fit(ObjectFit::Cover))
                    })
                })
                .child(
                    div().absolute().bottom_2().right_2().child(
                        Button::new("detail-change-cover")
                            .xsmall()
                            .label("换封面")
                            .on_click(move |_, _, cx: &mut App| {
                                st_cover.update(cx, |s, cx| {
                                    s.pick_video_cover(code_cover.clone(), cx);
                                });
                            }),
                    ),
                ),
        )
        // Title & Code
        .child(if privacy {
            blurred_title_bars(true, theme).into_any_element()
        } else {
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(video.title.clone()),
                )
                .when(
                    !video.jp_title.is_empty() && video.jp_title != video.title,
                    |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(video.jp_title.clone()),
                        )
                    },
                )
                .into_any_element()
        })
        // Primary Actions: Play + Clipper Workbench
        .child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("detail-play")
                        .primary()
                        .small()
                        .flex_1()
                        .label(if has_local {
                            "系统播放"
                        } else {
                            "云端流式播放"
                        })
                        .on_click(move |_, _, cx: &mut App| {
                            st_play.update(cx, |s, cx| s.play_in_system(code_play.clone(), cx));
                        }),
                )
                .when(has_local, |el| {
                    el.child(
                        Button::new("detail-clipper")
                            .small()
                            .flex_1()
                            .label("剪辑工作台")
                            .on_click(move |_, _, cx: &mut App| {
                                windows::open_clipper_window(code_clip.clone(), cx);
                            }),
                    )
                }),
        )
        // Quick Personal Markers: Favorite / Watched / Finalized + 5-Star Rating
        .child(
            v_flex()
                .p_3()
                .gap_2()
                .rounded(px(8.0))
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(
                            Button::new("detail-fav")
                                .xsmall()
                                .when(is_fav, |b| b.danger())
                                .when(!is_fav, |b| b.ghost())
                                .label(if is_fav {
                                    "♥ 已收藏"
                                } else {
                                    "♡ 收藏"
                                })
                                .on_click(move |_, _, cx: &mut App| {
                                    st_fav.update(cx, |s, cx| {
                                        s.set_video_user_meta(
                                            code_fav.clone(),
                                            VideoUserMetaPatch {
                                                favorite: Some(!is_fav),
                                                ..Default::default()
                                            },
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .child(
                            Button::new("detail-watched")
                                .xsmall()
                                .when(is_watched, |b| b.success())
                                .when(!is_watched, |b| b.ghost())
                                .label(if is_watched { "✓ 已看" } else { "未看" })
                                .on_click(move |_, _, cx: &mut App| {
                                    st_watch.update(cx, |s, cx| {
                                        s.set_video_user_meta(
                                            code_watch.clone(),
                                            VideoUserMetaPatch {
                                                watched: Some(!is_watched),
                                                ..Default::default()
                                            },
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .child(
                            Button::new("detail-finalized")
                                .xsmall()
                                .when(is_finalized, |b| b.info())
                                .when(!is_finalized, |b| b.ghost())
                                .label(if is_finalized {
                                    "已定稿"
                                } else {
                                    "标定稿"
                                })
                                .on_click(move |_, _, cx: &mut App| {
                                    st_fin.update(cx, |s, cx| {
                                        s.set_video_user_meta(
                                            code_fin.clone(),
                                            VideoUserMetaPatch {
                                                finalized: Some(!is_finalized),
                                                ..Default::default()
                                            },
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("评分："),
                        )
                        .children((1u8..=5u8).map(|star| {
                            let lit = star <= cur_rating;
                            let next = if cur_rating == star { 0 } else { star };
                            let c = video.code.clone();
                            let st = store.clone();
                            div()
                                .id(("star-rate", star as usize))
                                .px(px(3.0))
                                .cursor_pointer()
                                .text_sm()
                                .text_color(if lit { theme.warning } else { palette.text3 })
                                .child("★")
                                .on_click(move |_, _, cx: &mut App| {
                                    st.update(cx, |s, cx| {
                                        s.set_video_user_meta(
                                            c.clone(),
                                            VideoUserMetaPatch {
                                                rating: Some(next),
                                                ..Default::default()
                                            },
                                            cx,
                                        );
                                    });
                                })
                        })),
                ),
        )
        // Metadata Key-Value Grid + Edit button
        .child(
            v_flex()
                .p_3()
                .gap_1p5()
                .rounded(px(8.0))
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child("基础信息"),
                        )
                        .child(
                            Button::new("detail-edit-meta")
                                .ghost()
                                .xsmall()
                                .label("编辑元数据")
                                .on_click(move |_, window, cx: &mut App| {
                                    open_edit_video_dialog(
                                        video_for_edit.clone(),
                                        st_edit.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                )
                .child(meta_row("演员", &video.actress, cx))
                .child(meta_row("发行日期", &video.release_date, cx))
                .child(meta_row("时长", &fmt_duration(video.duration_secs), cx))
                .child(meta_row("体积", &fmt_bytes(video.size_bytes), cx))
                .child(meta_row("片商", &video.maker, cx))
                .child(meta_row("系列", &video.series, cx))
                .child(meta_row("存储", &video.storage_mode, cx))
                .when(!video.genres.is_empty(), |el| {
                    el.child(h_flex().pt_1().gap_1().flex_wrap().children(
                        video.genres.iter().take(10).enumerate().map(|(i, g)| {
                            let g_click = g.clone();
                            let st = store.clone();
                            div()
                                .id(("dgenre", i))
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.muted)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .cursor_pointer()
                                .child(g.clone())
                                .on_click(move |_, _, cx: &mut App| {
                                    st.update(cx, |s, cx| {
                                        s.toggle_genre_filter(g_click.clone(), cx);
                                    });
                                })
                        }),
                    ))
                }),
        )
        // Clips summary
        .when(!video.user.clips.is_empty(), |el| {
            el.child(
                v_flex()
                    .p_3()
                    .gap_1p5()
                    .rounded(px(8.0))
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(format!("已剪辑片段（{}）", video.user.clips.len())),
                    )
                    .children(video.user.clips.iter().map(|clip| {
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "[{}] {}",
                                clip.tier,
                                if clip.label.is_empty() {
                                    "片段"
                                } else {
                                    &clip.label
                                }
                            ))
                            .child(format!(
                                "{} - {}",
                                fmt_duration(clip.start_secs),
                                fmt_duration(clip.end_secs)
                            ))
                    })),
            )
        })
        // File & Cloud Operations
        .child(
            h_flex()
                .gap_1p5()
                .flex_wrap()
                .when(has_local, |el| {
                    el.child(
                        Button::new("detail-reveal")
                            .xsmall()
                            .label("定位文件")
                            .on_click(move |_, _, cx: &mut App| {
                                st_reveal.update(cx, |s, cx| {
                                    s.reveal_video_file(code_reveal.clone(), cx);
                                });
                            }),
                    )
                })
                .child(
                    Button::new("detail-relocate")
                        .xsmall()
                        .ghost()
                        .label("重定位")
                        .on_click(move |_, _, cx: &mut App| {
                            st_relocate.update(cx, |s, cx| {
                                s.pick_relocate_video(code_relocate.clone(), cx);
                            });
                        }),
                )
                .when(has_local && !has_cloud, |el| {
                    el.child(
                        Button::new("detail-upload-gd")
                            .xsmall()
                            .info()
                            .label("上传到 GDrive")
                            .on_click(move |_, _, cx: &mut App| {
                                st_upload.update(cx, |s, cx| {
                                    s.upload_video_to_gdrive(
                                        code_upload.clone(),
                                        actress_upload.clone(),
                                        dur_upload,
                                        false,
                                        cx,
                                    );
                                });
                            }),
                    )
                })
                .when(has_local && has_cloud, |el| {
                    el.child(
                        Button::new("detail-del-local")
                            .xsmall()
                            .danger()
                            .label("删本地留云端")
                            .on_click(move |_, _, cx: &mut App| {
                                st_del_local.update(cx, |s, cx| {
                                    s.delete_local_after_cloud(code_del_local.clone(), cx);
                                });
                            }),
                    )
                }),
        )
}

fn meta_row(
    label: &str,
    value: &str,
    cx: &Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(
            div()
                .text_color(theme.muted_foreground)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_color(theme.foreground)
                .truncate()
                .child(if value.is_empty() {
                    "—".to_string()
                } else {
                    value.to_string()
                }),
        )
}

fn open_edit_video_dialog(
    video: LibraryVideoItem,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let title_in = cx.new(|cx| InputState::new(window, cx).default_value(video.title.clone()));
    let actress_in = cx.new(|cx| InputState::new(window, cx).default_value(video.actress.clone()));
    let date_in =
        cx.new(|cx| InputState::new(window, cx).default_value(video.release_date.clone()));
    let maker_in = cx.new(|cx| InputState::new(window, cx).default_value(video.maker.clone()));
    let series_in = cx.new(|cx| InputState::new(window, cx).default_value(video.series.clone()));
    let genres_in = cx.new(|cx| InputState::new(window, cx).default_value(video.genres.join(", ")));
    let code = video.code.clone();

    window.open_dialog(cx, move |dialog, _, _| {
        let t_in = title_in.clone();
        let a_in = actress_in.clone();
        let d_in = date_in.clone();
        let m_in = maker_in.clone();
        let s_in = series_in.clone();
        let g_in = genres_in.clone();
        let code_c = code.clone();
        let st = store.clone();

        dialog
            .title(format!("编辑元数据 · {code}"))
            .child(
                v_flex()
                    .gap_2p5()
                    .child(field_group("标题", Input::new(&title_in).small()))
                    .child(field_group("演员", Input::new(&actress_in).small()))
                    .child(field_group(
                        "发行日期 (YYYY-MM-DD)",
                        Input::new(&date_in).small(),
                    ))
                    .child(field_group("片商", Input::new(&maker_in).small()))
                    .child(field_group("系列", Input::new(&series_in).small()))
                    .child(field_group(
                        "类型（逗号分隔）",
                        Input::new(&genres_in).small(),
                    )),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("edit-meta-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("edit-meta-save")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(move |_, window, cx| {
                                let genres: Vec<String> = g_in
                                    .read(cx)
                                    .value()
                                    .split([',', '，'])
                                    .map(|x| x.trim().to_string())
                                    .filter(|x| !x.is_empty())
                                    .collect();
                                let patch = VideoMetaPatch {
                                    title: Some(t_in.read(cx).value().to_string()),
                                    actress: Some(a_in.read(cx).value().to_string()),
                                    release_date: Some(d_in.read(cx).value().to_string()),
                                    maker: Some(m_in.read(cx).value().to_string()),
                                    series: Some(s_in.read(cx).value().to_string()),
                                    genres: Some(genres),
                                    ..Default::default()
                                };
                                st.update(cx, |s, cx| {
                                    s.update_video_meta(code_c.clone(), patch, cx);
                                });
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

fn field_group(label: &str, input: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_xs().child(label.to_string()))
        .child(input)
}
