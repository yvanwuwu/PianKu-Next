//! Phase 3b: Docked right-hand Video Detail Panel with inline markers, cover replacement,
//! metadata editing dialog, clip list, and cloud/file actions.

use crate::format::{fmt_bytes, fmt_duration};
use crate::privacy::{blurred_image, blurred_title_bars};
use crate::runtime::UiRuntime;
use crate::state::AppStore;
use crate::theme::PianKuPalette;
use crate::ui::windows;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, StatefulInteractiveElement, Styled, StyledImage as _, Window,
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
    px, rgb, rgba,
};
use pianku_app::MainTab;
use pianku_core::store::{LibraryVideoItem, VideoMetaPatch, VideoUserMetaPatch};

fn format_source_name(site: &str) -> String {
    match site.to_ascii_lowercase().as_str() {
        "jable" => "Jable".into(),
        "missav" => "MissAV".into(),
        "javdb" => "JavDB".into(),
        other => other.to_string(),
    }
}

pub fn render_detail_panel(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let theme = cx.theme();
    let palette = *cx.global::<PianKuPalette>();
    let video = store.read(cx).selected_video().cloned();
    let store_close = store.clone();
    let store_edit = store.clone();
    let video_for_header_edit = video.clone();

    v_flex()
        .w(px(384.0))
        .h_full()
        .flex_shrink_0()
        .bg(theme.popover)
        .border_l_1()
        .border_color(theme.border)
        // Header: Dark code pill + "下载自 X" badge on left; "✎ 编辑元数据" + Close on right
        .child(
            h_flex()
                .h(px(48.0))
                .px_4()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap_2()
                .border_b_1()
                .border_color(theme.border)
                .child(match &video {
                    Some(v) => h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .bg(rgb(0x1E222B))
                                .text_color(rgb(0xFFFFFF))
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .child(v.code.clone()),
                        )
                        .when(!v.downloaded_from.is_empty(), |el| {
                            el.child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.5))
                                    .rounded(px(999.0))
                                    .bg(theme.primary.opacity(0.12))
                                    .text_color(theme.primary)
                                    .text_xs()
                                    .child(format!("下载自 {}", format_source_name(&v.downloaded_from))),
                            )
                        })
                        .into_any_element(),
                    None => div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child("影片详情")
                        .into_any_element(),
                })
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .flex_shrink_0()
                        .when_some(video_for_header_edit, |el, v_edit| {
                            el.child(
                                Button::new("detail-header-edit-meta")
                                    .ghost()
                                    .xsmall()
                                    .label("✎ 编辑元数据")
                                    .on_click(move |_, window, cx: &mut App| {
                                        open_edit_video_dialog(
                                            v_edit.clone(),
                                            store_edit.clone(),
                                            window,
                                            cx,
                                        );
                                    }),
                            )
                        })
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
    _palette: PianKuPalette,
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
    let code_sys_play = video.code.clone();
    let code_clip = video.code.clone();
    let code_cover = video.code.clone();
    let code_reveal = video.code.clone();
    let code_relocate = video.code.clone();
    let code_upload = video.code.clone();
    let code_del_local = video.code.clone();
    let actress_upload = video.actress.clone();
    let actress_jump = video.actress.clone();
    let dur_upload = video.duration_secs;
    let video_for_user = video.clone();

    let st_sys_play = store.clone();
    let st_cover = store.clone();
    let st_reveal = store.clone();
    let st_relocate = store.clone();
    let st_upload = store.clone();
    let st_del_local = store.clone();
    let st_actress = store.clone();
    let st_user_dlg = store.clone();

    let is_fav = video.user.favorite;
    let is_finalized = video.user.finalized;
    let cur_rating = video.user.rating;
    let user_tags = video.user.tags.clone();
    let user_note = video.user.note.clone();
    let co_actresses = video.user.co_actresses.clone();

    let code_fav = video.code.clone();
    let st_fav = store.clone();
    let code_fin = video.code.clone();
    let st_fin = store.clone();

    let source_covers: Vec<(String, String)> = video
        .covers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let multi_titles: Vec<(String, String)> = if video.titles.len() > 1 {
        video
            .titles
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    } else {
        Vec::new()
    };

    v_flex()
        .id("detail-scroll-body")
        .flex_1()
        .w_full()
        .min_w_0()
        .min_h_0()
        .overflow_y_scrollbar()
        .p_4()
        .gap_3p5()
        // Cover preview (bottom-left "换封面", bottom-right source site pills)
        .child(
            div()
                .relative()
                .h(px(206.0))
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
                    div().absolute().bottom_2().left_2().child(
                        Button::new("detail-change-cover")
                            .xsmall()
                            .label("换封面")
                            .on_click(move |_, _, cx: &mut App| {
                                st_cover.update(cx, |s, cx| {
                                    s.pick_video_cover(code_cover.clone(), cx);
                                });
                            }),
                    ),
                )
                .when(!source_covers.is_empty(), |el| {
                    el.child(
                        h_flex()
                            .absolute()
                            .bottom_2()
                            .right_2()
                            .gap_1()
                            .children(source_covers.iter().enumerate().map(|(i, (site, rel))| {
                                let is_active = rel == &video.cover;
                                let code_sw = video.code.clone();
                                let rel_sw = rel.clone();
                                let site_lbl = site.to_ascii_lowercase();
                                let st_sw = store.clone();
                                div()
                                    .id(("detail-cover-src", i))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(999.0))
                                    .cursor_pointer()
                                    .bg(if is_active {
                                        theme.primary
                                    } else {
                                        rgba(0xFFFFFFDD).into()
                                    })
                                    .text_color(if is_active {
                                        rgb(0xFFFFFF)
                                    } else {
                                        rgb(0x20242D)
                                    })
                                    .text_xs()
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_sw.update(cx, |s, cx| {
                                            s.update_video_meta(
                                                code_sw.clone(),
                                                VideoMetaPatch {
                                                    cover: Some(rel_sw.clone()),
                                                    ..Default::default()
                                                },
                                                cx,
                                            );
                                        });
                                    })
                                    .child(site_lbl)
                            })),
                    )
                }),
        )
        // Title & JP Subtitle
        .child(if privacy {
            blurred_title_bars(true, theme).into_any_element()
        } else {
            v_flex()
                .w_full()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::BOLD)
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
        // Action Button Rows (matching Screenshot 6)
        .child(
            v_flex()
                .w_full()
                .gap_2()
                .child(
                    h_flex()
                        .w_full()
                        .gap_1p5()
                        .flex_wrap()
                        .child(
                            Button::new("detail-play-now")
                                .primary()
                                .small()
                                .label(if has_local {
                                    "▶ 立即播放"
                                } else {
                                    "▶ 云端播放"
                                })
                                .on_click(move |_, _, cx: &mut App| {
                                    windows::open_player_window(code_play.clone(), cx);
                                }),
                        )
                        .when(has_local, |el| {
                            el.child(
                                Button::new("detail-clipper")
                                    .small()
                                    .ghost()
                                    .label("✂ 裁剪片段")
                                    .on_click(move |_, _, cx: &mut App| {
                                        windows::open_clipper_window(code_clip.clone(), cx);
                                    }),
                            )
                        })
                        .child(
                            Button::new("detail-sys-player")
                                .small()
                                .ghost()
                                .label("↗ 系统播放器")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_sys_play.update(cx, |s, cx| {
                                        s.play_in_system(code_sys_play.clone(), cx);
                                    });
                                }),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap_1p5()
                        .flex_wrap()
                        .when(has_local, |el| {
                            el.child(
                                Button::new("detail-reveal")
                                    .small()
                                    .ghost()
                                    .label("打开目录")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_reveal.update(cx, |s, cx| {
                                            s.reveal_video_file(code_reveal.clone(), cx);
                                        });
                                    }),
                            )
                        })
                        .child(
                            Button::new("detail-relocate")
                                .small()
                                .ghost()
                                .label("重新定位文件")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_relocate.update(cx, |s, cx| {
                                        s.pick_relocate_video(code_relocate.clone(), cx);
                                    });
                                }),
                        )
                        .when(has_local && !has_cloud, |el| {
                            el.child(
                                Button::new("detail-upload-gd")
                                    .small()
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
                                    .small()
                                    .danger()
                                    .label("删本地留云端")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_del_local.update(cx, |s, cx| {
                                            s.delete_local_after_cloud(code_del_local.clone(), cx);
                                        });
                                    }),
                            )
                        }),
                ),
        )
        // Personal Card: Favorite / Finalized / 5 Stars / Tags / Note
        .child(
            v_flex()
                .w_full()
                .p_3()
                .gap_2p5()
                .rounded(px(10.0))
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_1p5()
                        .flex_wrap()
                        .child(
                            Button::new("detail-fav")
                                .xsmall()
                                .when(is_fav, |b| b.danger())
                                .when(!is_fav, |b| b.ghost())
                                .label(if is_fav { "♥ 已收藏" } else { "♡ 收藏" })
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
                            Button::new("detail-finalized")
                                .xsmall()
                                .when(is_finalized, |b| b.info())
                                .when(!is_finalized, |b| b.ghost())
                                .label(if is_finalized {
                                    "✓ 决定版"
                                } else {
                                    "标为决定版"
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
                        )
                        .child(h_flex().items_center().gap_0p5().children(
                            (1u8..=5u8).map(|star| {
                                let lit = star <= cur_rating;
                                let next = if cur_rating == star { 0 } else { star };
                                let c = video.code.clone();
                                let st = store.clone();
                                div()
                                    .id(("star-rate", star as usize))
                                    .px(px(2.0))
                                    .cursor_pointer()
                                    .text_sm()
                                    .text_color(if lit {
                                        theme.warning
                                    } else {
                                        theme.muted_foreground.opacity(0.45)
                                    })
                                    .child(if lit { "★" } else { "☆" })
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
                            }),
                        )),
                )
                // Personal tags + quick edit button
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_1p5()
                        .flex_wrap()
                        .children(user_tags.iter().enumerate().map(|(i, tag)| {
                            let st = store.clone();
                            let code_c = video.code.clone();
                            let mut next_tags = user_tags.clone();
                            next_tags.retain(|t| t != tag);
                            div()
                                .id(("utag", i))
                                .px_2()
                                .py(px(1.5))
                                .rounded(px(999.0))
                                .bg(theme.primary.opacity(0.12))
                                .text_color(theme.primary)
                                .text_xs()
                                .cursor_pointer()
                                .on_click(move |_, _, cx: &mut App| {
                                    st.update(cx, |s, cx| {
                                        s.set_video_user_meta(
                                            code_c.clone(),
                                            VideoUserMetaPatch {
                                                tags: Some(next_tags.clone()),
                                                ..Default::default()
                                            },
                                            cx,
                                        );
                                    });
                                })
                                .child(format!("{tag} ×"))
                        }))
                        .child(
                            Button::new("detail-edit-user-meta")
                                .xsmall()
                                .ghost()
                                .label("+ 标签 / 备注 / 合拍")
                                .on_click(move |_, window, cx: &mut App| {
                                    open_edit_video_user_dialog(
                                        video_for_user.clone(),
                                        st_user_dlg.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                )
                // Personal note preview
                .child(
                    div()
                        .w_full()
                        .px_2p5()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(theme.popover)
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(if user_note.is_empty() {
                            theme.muted_foreground
                        } else {
                            theme.foreground
                        })
                        .child(if user_note.is_empty() {
                            "个人备注（点击上方「+ 标签 / 备注 / 合拍」填写）".to_string()
                        } else {
                            user_note
                        }),
                ),
        )
        // Full Metadata Table (matching Screenshot 6 row-by-row)
        .child(
            v_flex()
                .w_full()
                .gap_2p5()
                // 演员 (clickable blue pill)
                .child(kv_row(
                    "演员",
                    div()
                        .id("detail-actress-pill")
                        .px(px(10.0))
                        .py(px(2.0))
                        .rounded(px(999.0))
                        .bg(theme.primary)
                        .text_color(theme.primary_foreground)
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .cursor_pointer()
                        .on_click(move |_, _, cx: &mut App| {
                            st_actress.update(cx, |s, cx| {
                                s.select_actress(Some(actress_jump.clone()), cx);
                                s.set_tab(MainTab::Actresses, cx);
                            });
                        })
                        .child(if video.actress.is_empty() {
                            "未知".to_string()
                        } else {
                            video.actress.clone()
                        }),
                    cx,
                ))
                // 合拍标注
                .when(!co_actresses.is_empty(), |el| {
                    el.child(kv_row(
                        "合拍标注",
                        h_flex().gap_1().flex_wrap().children(
                            co_actresses.iter().enumerate().map(|(i, ca)| {
                                let st = store.clone();
                                let code_c = video.code.clone();
                                let mut next_ca = co_actresses.clone();
                                next_ca.retain(|x| x != ca);
                                div()
                                    .id(("coact", i))
                                    .px_2()
                                    .py(px(1.5))
                                    .rounded(px(999.0))
                                    .bg(theme.muted)
                                    .text_color(theme.foreground)
                                    .text_xs()
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx: &mut App| {
                                        st.update(cx, |s, cx| {
                                            s.set_video_user_meta(
                                                code_c.clone(),
                                                VideoUserMetaPatch {
                                                    co_actresses: Some(next_ca.clone()),
                                                    ..Default::default()
                                                },
                                                cx,
                                            );
                                        });
                                    })
                                    .child(format!("{ca} ×"))
                            }),
                        ),
                        cx,
                    ))
                })
                // 发行日期
                .child(kv_row(
                    "发行日期",
                    div()
                        .text_xs()
                        .text_color(theme.foreground)
                        .child(if video.release_date.is_empty() {
                            "—".to_string()
                        } else {
                            video.release_date.clone()
                        }),
                    cx,
                ))
                // 时长 / 大小
                .child(kv_row(
                    "时长 / 大小",
                    div().text_xs().text_color(theme.foreground).child(format!(
                        "{} · {}",
                        fmt_duration(video.duration_secs),
                        fmt_bytes(video.size_bytes)
                    )),
                    cx,
                ))
                // 厂商
                .when(!video.maker.is_empty(), |el| {
                    el.child(kv_row(
                        "厂商",
                        div()
                            .px_2()
                            .py(px(1.5))
                            .rounded(px(999.0))
                            .bg(theme.muted)
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(video.maker.clone()),
                        cx,
                    ))
                })
                // 系列
                .when(!video.series.is_empty(), |el| {
                    el.child(kv_row(
                        "系列",
                        div()
                            .px_2()
                            .py(px(1.5))
                            .rounded(px(6.0))
                            .bg(theme.muted)
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(video.series.clone()),
                        cx,
                    ))
                })
                // 导演
                .when(!video.director.is_empty(), |el| {
                    el.child(kv_row(
                        "导演",
                        div()
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(video.director.clone()),
                        cx,
                    ))
                })
                // 厂牌
                .when(!video.label.is_empty(), |el| {
                    el.child(kv_row(
                        "厂牌",
                        div()
                            .px_2()
                            .py(px(1.5))
                            .rounded(px(6.0))
                            .bg(theme.muted)
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(video.label.clone()),
                        cx,
                    ))
                })
                // 署名 (credited_as)
                .when(
                    !video.credited_as.is_empty() && video.credited_as != video.actress,
                    |el| {
                        el.child(kv_row(
                            "原署名",
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(video.credited_as.clone()),
                            cx,
                        ))
                    },
                )
                // 多源标题切换 (titles)
                .when(!multi_titles.is_empty(), |el| {
                    el.child(kv_row(
                        "多源标题",
                        h_flex().gap_1().flex_wrap().children(
                            multi_titles.iter().enumerate().map(|(i, (site, t))| {
                                let active = t == &video.title;
                                let code_t = video.code.clone();
                                let title_t = t.clone();
                                let st_t = store.clone();
                                div()
                                    .id(("dtitle-src", i))
                                    .px_2()
                                    .py(px(1.5))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .cursor_pointer()
                                    .text_xs()
                                    .when(active, |e| {
                                        e.bg(theme.primary.opacity(0.14))
                                            .border_color(theme.primary)
                                            .text_color(theme.primary)
                                    })
                                    .when(!active, |e| {
                                        e.bg(theme.muted)
                                            .border_color(theme.border)
                                            .text_color(theme.foreground)
                                    })
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_t.update(cx, |s, cx| {
                                            s.update_video_meta(
                                                code_t.clone(),
                                                VideoMetaPatch {
                                                    title: Some(title_t.clone()),
                                                    ..Default::default()
                                                },
                                                cx,
                                            );
                                        });
                                    })
                                    .child(format!("用 {} 标题", format_source_name(site)))
                            }),
                        ),
                        cx,
                    ))
                })
                // 类型
                .when(!video.genres.is_empty(), |el| {
                    el.child(kv_row(
                        "类型",
                        h_flex().gap_1().flex_wrap().children(
                            video.genres.iter().enumerate().map(|(i, g)| {
                                let g_click = g.clone();
                                let st = store.clone();
                                div()
                                    .id(("dgenre", i))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(6.0))
                                    .bg(theme.muted)
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_xs()
                                    .text_color(theme.foreground)
                                    .cursor_pointer()
                                    .hover(|s| s.border_color(theme.primary))
                                    .child(g.clone())
                                    .on_click(move |_, _, cx: &mut App| {
                                        st.update(cx, |s, cx| {
                                            s.toggle_genre_filter(g_click.clone(), cx);
                                        });
                                    })
                            }),
                        ),
                        cx,
                    ))
                })
                // 下载来源
                .when(!video.downloaded_from.is_empty(), |el| {
                    el.child(kv_row(
                        "下载来源",
                        div()
                            .px_2()
                            .py(px(1.5))
                            .rounded(px(999.0))
                            .bg(theme.primary.opacity(0.12))
                            .text_xs()
                            .text_color(theme.primary)
                            .child(format_source_name(&video.downloaded_from)),
                        cx,
                    ))
                })
                // 原站链接 (open + copy)
                .when(!video.urls.is_empty(), |el| {
                    el.child(kv_row(
                        "原站链接",
                        v_flex().w_full().min_w_0().gap_1p5().children(
                            video.urls.iter().enumerate().map(|(i, (site, url))| {
                                let u_open = url.clone();
                                let u_copy = url.clone();
                                let st_o = store.clone();
                                let st_c = store.clone();
                                let is_dl = site.eq_ignore_ascii_case(&video.downloaded_from);
                                let site_lbl = if is_dl {
                                    format!("{} (下载源) ↗", format_source_name(site))
                                } else {
                                    format!("{} ↗", format_source_name(site))
                                };
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Button::new(("durl-open", i))
                                            .xsmall()
                                            .ghost()
                                            .label(site_lbl)
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_o.update(cx, |s, cx| {
                                                    s.open_external_url(u_open.clone(), cx);
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new(("durl-copy", i))
                                            .xsmall()
                                            .ghost()
                                            .label("复制")
                                            .on_click(move |_, _, cx: &mut App| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    u_copy.clone(),
                                                ));
                                                st_c.update(cx, |s, cx| {
                                                    s.toast(
                                                        pianku_app::ToastLevel::Success,
                                                        "已复制原站链接",
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                            }),
                        ),
                        cx,
                    ))
                })
                // 本地文件
                .when_some(video.file_path.clone(), |el, fp| {
                    el.child(kv_row(
                        "本地文件",
                        div()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(fp),
                        cx,
                    ))
                }),
        )
        // Clips summary
        .when(!video.user.clips.is_empty(), |el| {
            el.child(
                v_flex()
                    .w_full()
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
}

fn kv_row(
    label: &str,
    content: impl IntoElement,
    cx: &Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap_2p5()
        .child(
            div()
                .w(px(68.0))
                .flex_shrink_0()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label.to_string()),
        )
        .child(div().flex_1().min_w_0().child(content))
}

fn open_edit_video_user_dialog(
    video: LibraryVideoItem,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let tags_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("个人标签，逗号分隔")
            .default_value(video.user.tags.join(", "))
    });
    let co_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("合拍参演演员，逗号分隔")
            .default_value(video.user.co_actresses.join(", "))
    });
    let note_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("个人备注...")
            .default_value(video.user.note.clone())
    });
    let code = video.code.clone();

    window.open_dialog(cx, move |dialog, _, _| {
        let t_in = tags_in.clone();
        let c_in = co_in.clone();
        let n_in = note_in.clone();
        let code_c = code.clone();
        let st = store.clone();

        dialog
            .title(format!("个人标签 / 备注 / 合拍 · {code}"))
            .child(
                v_flex()
                    .gap_2p5()
                    .child(field_group("个人标签（逗号分隔）", Input::new(&tags_in).small()))
                    .child(field_group("合拍参演演员（逗号分隔）", Input::new(&co_in).small()))
                    .child(field_group("个人备注", Input::new(&note_in).small())),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("user-meta-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("user-meta-save")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(move |_, w, cx| {
                                let tags: Vec<String> = t_in
                                    .read(cx)
                                    .value()
                                    .split([',', '，'])
                                    .map(|x| x.trim().to_string())
                                    .filter(|x| !x.is_empty())
                                    .collect();
                                let co: Vec<String> = c_in
                                    .read(cx)
                                    .value()
                                    .split([',', '，'])
                                    .map(|x| x.trim().to_string())
                                    .filter(|x| !x.is_empty())
                                    .collect();
                                st.update(cx, |s, cx| {
                                    s.set_video_user_meta(
                                        code_c.clone(),
                                        VideoUserMetaPatch {
                                            tags: Some(tags),
                                            co_actresses: Some(co),
                                            note: Some(n_in.read(cx).value().to_string()),
                                            ..Default::default()
                                        },
                                        cx,
                                    );
                                });
                                w.close_dialog(cx);
                            }),
                    ),
            )
    });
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
