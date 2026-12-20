//! Phase 4a: Actresses collection progress dashboard, profile editor, merge alias, and solo/collab video list.

use crate::format::{fmt_duration, fmt_unix_date};
use crate::privacy::{blurred_image, blurred_title_bars};
use crate::runtime::UiRuntime;
use crate::state::AppStore;
use crate::theme::PianKuPalette;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, StatefulInteractiveElement, Styled, StyledImage as _, Window,
    component::{
        ActiveTheme as _, Sizable as _, WindowExt as _,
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
use pianku_app::actresses::{
    ActressStatusFilter, CollabFilter, effective_missing, is_collab_done, is_solo_done,
};
use pianku_core::store::{ActressProfilePatch, ActressUserMetaPatch, LibraryActressItem};

pub fn render_actresses_view(
    store: &Entity<AppStore>,
    window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let selected = store.read(cx).selected_actress.clone();
    if let Some(name) = selected {
        return render_actress_detail(&name, store, window, cx).into_any_element();
    }

    let state = store.read(cx);
    let theme = cx.theme();
    let palette = *cx.global::<PianKuPalette>();
    let counts = state.actress_counts.clone();
    let status = state.actress_status;
    let total = state
        .snapshot
        .as_ref()
        .map(|s| s.actresses.len())
        .unwrap_or(0);
    let names = state.actress_names.clone();

    let filters: [(ActressStatusFilter, String); 7] = [
        (ActressStatusFilter::All, format!("全部 ({total})")),
        (
            ActressStatusFilter::Favorite,
            format!("收藏 ({})", counts.favorite),
        ),
        (
            ActressStatusFilter::SoloDone,
            format!("单体收齐 ({})", counts.solo_done),
        ),
        (
            ActressStatusFilter::CollabDone,
            format!("合演收齐 ({})", counts.collab_done),
        ),
        (
            ActressStatusFilter::CaughtUp,
            format!("已追平 ({})", counts.caught_up),
        ),
        (
            ActressStatusFilter::Collecting,
            format!("收集中 ({})", counts.collecting),
        ),
        (
            ActressStatusFilter::Unmarked,
            format!("未标记 ({})", counts.unmarked),
        ),
    ];

    let core = UiRuntime::global(cx).core();
    let cards: Vec<_> = names
        .iter()
        .filter_map(|name| state.actress_by_name(name).cloned())
        .map(|a| {
            let avatar = core.resolve_asset_path(&a.avatar);
            (a, avatar)
        })
        .collect();

    v_flex()
        .flex_1()
        .h_full()
        .overflow_hidden()
        .child(
            h_flex()
                .px_4()
                .py_2p5()
                .gap_1p5()
                .flex_wrap()
                .bg(theme.popover)
                .border_b_1()
                .border_color(theme.border)
                .children(filters.into_iter().map(|(f, lbl)| {
                    let active = status == f;
                    let st = store.clone();
                    Button::new(("act-f", f as usize))
                        .xsmall()
                        .when(active, |b| b.primary())
                        .when(!active, |b| b.ghost())
                        .label(lbl)
                        .on_click(move |_, _, cx: &mut App| {
                            st.update(cx, |s, cx| s.set_actress_status(f, cx));
                        })
                })),
        )
        .child(
            v_flex()
                .id("actresses-grid-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p_4()
                .child(if cards.is_empty() {
                    v_flex()
                        .py_12()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("没有符合条件的演员"),
                        )
                        .into_any_element()
                } else {
                    h_flex()
                        .flex_wrap()
                        .gap_3()
                        .children(
                            cards.into_iter().map(|(a, avatar)| {
                                render_actress_card(a, avatar, store, palette, cx)
                            }),
                        )
                        .into_any_element()
                }),
        )
        .into_any_element()
}

fn render_actress_card(
    actress: LibraryActressItem,
    avatar_path: Option<std::path::PathBuf>,
    store: &Entity<AppStore>,
    palette: PianKuPalette,
    cx: &Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let theme = cx.theme();
    let privacy = store.read(cx).privacy_mode;
    let blurred_avatar = if privacy {
        avatar_path.as_deref().and_then(blurred_image)
    } else {
        None
    };
    let solo_done = is_solo_done(&actress);
    let collab_done = is_collab_done(&actress);
    let missing = effective_missing(&actress);
    let name_open = actress.name.clone();
    let st_open = store.clone();

    v_flex()
        .id(gpui_kit::SharedString::from(format!(
            "acard-{}",
            actress.name
        )))
        .w(px(236.0))
        .p_3()
        .gap_2p5()
        .rounded(px(10.0))
        .bg(theme.popover)
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .hover(|s| s.border_color(theme.primary))
        .on_click(move |_, _, cx: &mut App| {
            st_open.update(cx, |s, cx| s.select_actress(Some(name_open.clone()), cx));
        })
        .child(
            h_flex()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .w(px(52.0))
                        .h(px(52.0))
                        .rounded(px(999.0))
                        .bg(theme.muted)
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!privacy, |el| {
                            el.when_some(avatar_path, |el, p| {
                                el.child(img(p).size_full().object_fit(ObjectFit::Cover))
                            })
                        })
                        .when(privacy, |el| {
                            el.when_some(blurred_avatar, |el, b| {
                                el.child(img(b).size_full().object_fit(ObjectFit::Cover))
                            })
                        })
                        .when(actress.avatar.is_empty(), |el| {
                            el.text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.muted_foreground)
                                .child(actress.name.chars().next().unwrap_or('?').to_string())
                        }),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(actress.name.clone()),
                                )
                                .when(actress.user.favorite, |el| {
                                    el.child(
                                        div().text_xs().text_color(palette.favorite).child("♥"),
                                    )
                                }),
                        )
                        .when(!actress.jp_name.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(actress.jp_name.clone()),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{} 部影片", actress.video_count)),
                        ),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_wrap()
                .when(solo_done, |el| {
                    el.child(badge_pill(
                        "单体全",
                        theme.success,
                        theme.primary_foreground,
                    ))
                })
                .when(collab_done, |el| {
                    el.child(badge_pill("合演全", theme.info, theme.primary_foreground))
                })
                .when(missing > 0, |el| {
                    el.child(badge_pill(
                        &format!("缺 {missing}"),
                        theme.warning,
                        theme.primary_foreground,
                    ))
                }),
        )
}

fn today_iso_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // fmt_unix_date returns "YYYY-MM-DD HH:MM" — take date prefix.
    fmt_unix_date(secs)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string()
}

fn format_site_label(site: &str) -> String {
    match site.to_ascii_lowercase().as_str() {
        "jable" => "Jable".into(),
        "missav" => "MissAV".into(),
        "javdb" => "JavDB".into(),
        other => other.to_string(),
    }
}

fn render_actress_detail(
    name: &str,
    store: &Entity<AppStore>,
    window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let Some(actress) = state.actress_by_name(name).cloned() else {
        return v_flex().p_6().child("未找到该演员").into_any_element();
    };
    let core = UiRuntime::global(cx).core();
    let privacy = state.privacy_mode;
    let sidebar_w = if state.sidebar_collapsed { 58.0 } else { 198.0 };
    let detail_w = if state.detail_panel_open { 380.0 } else { 0.0 };
    let win_w: f32 = window.viewport_size().width.into();
    let avail_w = (win_w - sidebar_w - detail_w - 48.0).max(320.0);
    let cols = ((avail_w / 236.0).floor() as usize).clamp(1, 6);
    let card_w = (avail_w - 14.0 * (cols.saturating_sub(1) as f32)) / (cols as f32);
    let cover_h = (card_w * 0.625).clamp(132.0, 210.0);

    let avatar = core.resolve_asset_path(&actress.avatar);
    let blurred_avatar = if privacy {
        avatar.as_deref().and_then(blurred_image)
    } else {
        None
    };
    let av = state.selected_actress_videos.clone();
    let collab_filter = state.actress_collab_filter;
    let selected_code = state.selected_code.clone();
    let videos: Vec<_> = av
        .codes
        .iter()
        .filter_map(|c| state.video_by_code(c).cloned())
        .collect();

    let st_back = store.clone();
    let st_avatar = store.clone();
    let st_avatar2 = store.clone();
    let st_fav = store.clone();
    let st_solo = store.clone();
    let st_collab = store.clone();
    let st_lib = store.clone();
    let st_edit = store.clone();
    let st_merge = store.clone();
    let st_today = store.clone();
    let st_dec = store.clone();
    let st_inc = store.clone();
    let st_track = store.clone();

    let a_fav = actress.user.favorite;
    let a_rating = actress.user.rating;
    let a_status = actress.user.collection_status.clone();
    let a_until = actress.user.collected_until.clone();
    let a_missing = actress.user.missing_count;
    let a_missing_codes = actress.user.missing_codes.clone();
    let a_note = actress.user.note.clone();
    let a_solo = is_solo_done(&actress);
    let a_collab = is_collab_done(&actress);
    let name_avatar = actress.name.clone();
    let name_avatar2 = actress.name.clone();
    let name_fav = actress.name.clone();
    let name_solo = actress.name.clone();
    let name_collab = actress.name.clone();
    let name_lib = actress.name.clone();
    let name_merge = actress.name.clone();
    let name_today = actress.name.clone();
    let name_dec = actress.name.clone();
    let name_inc = actress.name.clone();
    let actress_for_edit = actress.clone();
    let actress_for_track = actress.clone();
    let a_until_solo = a_until.clone();
    let a_until_collab = a_until.clone();
    let a_status_solo = a_status.clone();

    // Build responsive video poster rows
    let mut grid_rows = Vec::new();
    for chunk in videos.chunks(cols) {
        let mut row = h_flex().w_full().min_w_0().gap(px(14.0));
        for v in chunk {
            let v_cover = core.resolve_asset_path(&v.cover);
            let v_blur = if privacy {
                v_cover.as_deref().and_then(blurred_image)
            } else {
                None
            };
            let is_sel = selected_code
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(&v.code));
            let code_sel = v.code.clone();
            let st_sel = store.clone();
            let title_text = if v.title.is_empty() {
                v.filename.clone()
            } else {
                v.title.clone()
            };

            row = row.child(
                v_flex()
                    .id(gpui_kit::SharedString::from(format!("av-card-{}", v.code)))
                    .flex_1()
                    .min_w_0()
                    .rounded(px(10.0))
                    .bg(theme.popover)
                    .border_1()
                    .border_color(if is_sel { theme.primary } else { theme.border })
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(|s| s.border_color(theme.primary.opacity(0.65)))
                    .on_click(move |_, _, cx: &mut App| {
                        st_sel.update(cx, |s, cx| s.select_video(code_sel.clone(), true, cx));
                    })
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(cover_h))
                            .bg(theme.muted)
                            .overflow_hidden()
                            .when(!privacy, |el| {
                                el.when_some(v_cover, |el, p| {
                                    el.child(img(p).size_full().object_fit(ObjectFit::Cover))
                                })
                            })
                            .when(privacy, |el| {
                                el.when_some(v_blur, |el, b| {
                                    el.child(img(b).size_full().object_fit(ObjectFit::Cover))
                                })
                            })
                            .child(
                                div()
                                    .absolute()
                                    .top_2()
                                    .left_2()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(rgba(0x101218C8))
                                    .text_color(rgb(0xFFFFFF))
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .child(v.code.clone()),
                            )
                            .when(v.duration_secs > 0.0, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .bottom_2()
                                        .right_2()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .bg(rgba(0x101218CC))
                                        .text_color(rgb(0xFFFFFF))
                                        .text_xs()
                                        .child(fmt_duration(v.duration_secs)),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .p_2p5()
                            .gap_1()
                            .child(if privacy {
                                div()
                                    .h(px(34.0))
                                    .w_full()
                                    .child(blurred_title_bars(true, theme))
                                    .into_any_element()
                            } else {
                                div()
                                    .h(px(34.0))
                                    .overflow_hidden()
                                    .text_xs()
                                    .line_height(px(17.0))
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(title_text)
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(v.release_date.clone()),
                            ),
                    ),
            );
        }
        for _ in chunk.len()..cols {
            row = row.child(div().flex_1().min_w_0());
        }
        grid_rows.push(row);
    }

    v_flex()
        .id("actress-detail-scroll")
        .flex_1()
        .w_full()
        .min_w_0()
        .h_full()
        .overflow_y_scrollbar()
        .p_5()
        .gap_4()
        // Top Navigation Bar
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new("act-back")
                        .ghost()
                        .small()
                        .label("← 返回全部演员")
                        .on_click(move |_, _, cx: &mut App| {
                            st_back.update(cx, |s, cx| s.select_actress(None, cx));
                        }),
                )
                .child(
                    Button::new("act-filter-in-lib")
                        .small()
                        .ghost()
                        .label("在片库中查看")
                        .on_click(move |_, _, cx: &mut App| {
                            st_lib.update(cx, |s, cx| {
                                s.set_actress_filter(name_lib.clone(), cx);
                                s.set_tab(MainTab::Library, cx);
                            });
                        }),
                ),
        )
        // Hero Profile Card (1:1 parity with Old PianKu Screenshot 4)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .p_4()
                .gap_4()
                .rounded(px(12.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .items_start()
                .flex_wrap()
                // Left: Rounded-square Avatar (118x118)
                .child(
                    div()
                        .id("act-hero-avatar")
                        .w(px(118.0))
                        .h(px(118.0))
                        .flex_shrink_0()
                        .rounded(px(12.0))
                        .bg(theme.muted)
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(move |_, _, cx: &mut App| {
                            st_avatar.update(cx, |s, cx| {
                                s.pick_actress_avatar(name_avatar.clone(), cx);
                            });
                        })
                        .when(!privacy, |el| {
                            el.when_some(avatar, |el, p| {
                                el.child(img(p).size_full().object_fit(ObjectFit::Cover))
                            })
                        })
                        .when(privacy, |el| {
                            el.when_some(blurred_avatar, |el, b| {
                                el.child(img(b).size_full().object_fit(ObjectFit::Cover))
                            })
                        }),
                )
                // Right: Name, Stats, Aliases, Actions, Collection Box
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(260.0))
                        .gap_2()
                        // Row 1: Name + Kana + Favorite + 5 Stars
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap_2p5()
                                .flex_wrap()
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                        .text_color(theme.foreground)
                                        .child(actress.name.clone()),
                                )
                                .when(!actress.jp_name.is_empty() && actress.jp_name != actress.name, |el| {
                                    el.child(
                                        div()
                                            .text_sm()
                                            .text_color(theme.muted_foreground)
                                            .child(actress.jp_name.clone()),
                                    )
                                })
                                .child(
                                    Button::new("act-fav")
                                        .xsmall()
                                        .when(a_fav, |b| b.danger())
                                        .when(!a_fav, |b| b.ghost())
                                        .label(if a_fav { "♥ 已收藏" } else { "♡ 收藏" })
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_fav.update(cx, |s, cx| {
                                                s.set_actress_user_meta(
                                                    name_fav.clone(),
                                                    ActressUserMetaPatch {
                                                        favorite: Some(!a_fav),
                                                        ..Default::default()
                                                    },
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .child(h_flex().items_center().gap_0p5().children(
                                    (1u8..=5).map(|star| {
                                        let st = store.clone();
                                        let nm = actress.name.clone();
                                        let filled = a_rating >= star;
                                        div()
                                            .id(("act-star", star as usize))
                                            .px(px(2.0))
                                            .cursor_pointer()
                                            .text_sm()
                                            .text_color(if filled {
                                                theme.warning
                                            } else {
                                                theme.muted_foreground.opacity(0.4)
                                            })
                                            .on_click(move |_, _, cx: &mut App| {
                                                let next = if a_rating == star { 0 } else { star };
                                                st.update(cx, |s, cx| {
                                                    s.set_actress_user_meta(
                                                        nm.clone(),
                                                        ActressUserMetaPatch {
                                                            rating: Some(next),
                                                            ..Default::default()
                                                        },
                                                        cx,
                                                    );
                                                });
                                            })
                                            .child(if filled { "★" } else { "☆" })
                                    }),
                                )),
                        )
                        // Row 2: Stats (Video count, Birthday, Height, Measurements)
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap_3()
                                .flex_wrap()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "作品: {} 部（可播 {}）",
                                    actress.video_count, actress.available_count
                                ))
                                .when(!actress.birthday.is_empty(), |el| {
                                    el.child(format!("生日: {}", actress.birthday))
                                })
                                .when(!actress.height.is_empty(), |el| {
                                    el.child(format!("身高: {}", actress.height))
                                })
                                .when(!actress.measurements.is_empty(), |el| {
                                    el.child(format!("三围: {}", actress.measurements))
                                }),
                        )
                        // Row 3: Aliases as blue pills
                        .when(!actress.aliases.is_empty(), |el| {
                            el.child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child("别名:"),
                                    )
                                    .children(actress.aliases.iter().map(|al| {
                                        div()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(theme.primary.opacity(0.12))
                                            .text_color(theme.primary)
                                            .text_xs()
                                            .child(al.clone())
                                    })),
                            )
                        })
                        // Row 4: Action buttons (all flex_wrap so never clipped!)
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .mt_1()
                                .child(
                                    Button::new("act-edit-profile")
                                        .xsmall()
                                        .ghost()
                                        .label("✎ 编辑资料")
                                        .on_click(move |_, window, cx: &mut App| {
                                            open_edit_actress_dialog(
                                                actress_for_edit.clone(),
                                                st_edit.clone(),
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                                .child(
                                    Button::new("act-change-avatar")
                                        .xsmall()
                                        .ghost()
                                        .label("更换头像")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_avatar2.update(cx, |s, cx| {
                                                s.pick_actress_avatar(name_avatar2.clone(), cx);
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("act-merge-alias")
                                        .xsmall()
                                        .ghost()
                                        .label("合并到其他演员")
                                        .on_click(move |_, window, cx: &mut App| {
                                            open_merge_actress_dialog(
                                                name_merge.clone(),
                                                st_merge.clone(),
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                                .children(actress.urls.iter().enumerate().map(
                                    |(i, (site, url))| {
                                        let u = url.clone();
                                        let st = store.clone();
                                        Button::new(("act-url", i))
                                            .ghost()
                                            .xsmall()
                                            .label(format!("{} 主页 ↗", format_site_label(site)))
                                            .on_click(move |_, _, cx: &mut App| {
                                                st.update(cx, |s, cx| {
                                                    s.open_external_url(u.clone(), cx);
                                                });
                                            })
                                    },
                                )),
                        )
                        // Inner Collection Progress Tracking Card
                        .child(
                            v_flex()
                                .w_full()
                                .mt_2()
                                .p_3()
                                .gap_2p5()
                                .rounded(px(10.0))
                                .bg(theme.background)
                                .border_1()
                                .border_color(theme.border)
                                // Status pills + Solo / Collab completed
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap_1p5()
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(theme.muted_foreground)
                                                .child("收集进度:"),
                                        )
                                        .children(
                                            [
                                                ("", "未标记"),
                                                ("collecting", "收集中"),
                                                ("caught_up", "已追平（持续更新）"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, (st_val, lbl))| {
                                                let active = a_status == st_val;
                                                let st = store.clone();
                                                let nm = actress.name.clone();
                                                let cur_until = a_until.clone();
                                                let val = st_val.to_string();
                                                h_flex()
                                                    .id(("act-col-st", i))
                                                    .h(px(24.0))
                                                    .px(px(10.0))
                                                    .rounded(px(999.0))
                                                    .border_1()
                                                    .items_center()
                                                    .cursor_pointer()
                                                    .text_xs()
                                                    .when(active, |el| {
                                                        el.bg(theme.primary)
                                                            .border_color(theme.primary)
                                                            .text_color(theme.primary_foreground)
                                                    })
                                                    .when(!active, |el| {
                                                        el.bg(theme.popover)
                                                            .border_color(theme.border)
                                                            .text_color(theme.foreground)
                                                            .hover(|s| s.bg(theme.muted))
                                                    })
                                                    .on_click(move |_, _, cx: &mut App| {
                                                        let until = if val == "caught_up"
                                                            && cur_until.is_empty()
                                                        {
                                                            Some(today_iso_date())
                                                        } else {
                                                            None
                                                        };
                                                        st.update(cx, |s, cx| {
                                                            s.set_actress_user_meta(
                                                                nm.clone(),
                                                                ActressUserMetaPatch {
                                                                    collection_status: Some(
                                                                        val.clone(),
                                                                    ),
                                                                    collected_until: until,
                                                                    ..Default::default()
                                                                },
                                                                cx,
                                                            );
                                                        });
                                                    })
                                                    .child(lbl)
                                            }),
                                        )
                                        .child(
                                            div()
                                                .px_1()
                                                .text_xs()
                                                .text_color(theme.border)
                                                .child("|"),
                                        )
                                        .child(
                                            h_flex()
                                                .id("act-solo-done")
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(999.0))
                                                .border_1()
                                                .items_center()
                                                .cursor_pointer()
                                                .text_xs()
                                                .when(a_solo, |el| {
                                                    el.bg(theme.success.opacity(0.18))
                                                        .border_color(theme.success.opacity(0.55))
                                                        .text_color(theme.success)
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                })
                                                .when(!a_solo, |el| {
                                                    el.bg(theme.popover)
                                                        .border_color(theme.border)
                                                        .text_color(theme.foreground)
                                                        .hover(|s| s.bg(theme.muted))
                                                })
                                                .on_click(move |_, _, cx: &mut App| {
                                                    let next = !a_solo;
                                                    let until = if next && a_until_solo.is_empty() {
                                                        Some(today_iso_date())
                                                    } else {
                                                        None
                                                    };
                                                    let st_reset = if !next
                                                        && a_status_solo == "completed"
                                                    {
                                                        Some(String::new())
                                                    } else {
                                                        None
                                                    };
                                                    st_solo.update(cx, |s, cx| {
                                                        s.set_actress_user_meta(
                                                            name_solo.clone(),
                                                            ActressUserMetaPatch {
                                                                solo_completed: Some(next),
                                                                collected_until: until,
                                                                collection_status: st_reset,
                                                                ..Default::default()
                                                            },
                                                            cx,
                                                        );
                                                    });
                                                })
                                                .child(if a_solo {
                                                    "✓ 单人集齐"
                                                } else {
                                                    "单人集齐"
                                                }),
                                        )
                                        .child(
                                            h_flex()
                                                .id("act-collab-done")
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(999.0))
                                                .border_1()
                                                .items_center()
                                                .cursor_pointer()
                                                .text_xs()
                                                .when(a_collab, |el| {
                                                    el.bg(theme.success.opacity(0.18))
                                                        .border_color(theme.success.opacity(0.55))
                                                        .text_color(theme.success)
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                })
                                                .when(!a_collab, |el| {
                                                    el.bg(theme.popover)
                                                        .border_color(theme.border)
                                                        .text_color(theme.foreground)
                                                        .hover(|s| s.bg(theme.muted))
                                                })
                                                .on_click(move |_, _, cx: &mut App| {
                                                    let next = !a_collab;
                                                    let until =
                                                        if next && a_until_collab.is_empty() {
                                                            Some(today_iso_date())
                                                        } else {
                                                            None
                                                        };
                                                    st_collab.update(cx, |s, cx| {
                                                        s.set_actress_user_meta(
                                                            name_collab.clone(),
                                                            ActressUserMetaPatch {
                                                                collab_completed: Some(next),
                                                                collected_until: until,
                                                                ..Default::default()
                                                            },
                                                            cx,
                                                        );
                                                    });
                                                })
                                                .child(if a_collab {
                                                    "✓ 合作集齐"
                                                } else {
                                                    "合作集齐"
                                                }),
                                        ),
                                )
                                // Deadline + Missing count + Edit Tracking Dialog
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap_3()
                                        .flex_wrap()
                                        .text_xs()
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_color(theme.muted_foreground)
                                                        .child("截止日期:"),
                                                )
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded(px(6.0))
                                                        .bg(theme.popover)
                                                        .border_1()
                                                        .border_color(theme.border)
                                                        .text_color(theme.foreground)
                                                        .child(if a_until.is_empty() {
                                                            "未设置".to_string()
                                                        } else {
                                                            a_until.clone()
                                                        }),
                                                )
                                                .child(
                                                    Button::new("act-until-today")
                                                        .xsmall()
                                                        .ghost()
                                                        .label("今天")
                                                        .on_click(move |_, _, cx: &mut App| {
                                                            let today = today_iso_date();
                                                            st_today.update(cx, |s, cx| {
                                                                s.set_actress_user_meta(
                                                                    name_today.clone(),
                                                                    ActressUserMetaPatch {
                                                                        collected_until: Some(
                                                                            today,
                                                                        ),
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
                                                        .text_color(theme.muted_foreground)
                                                        .child("还差几部:"),
                                                )
                                                .child(
                                                    Button::new("act-miss-dec")
                                                        .xsmall()
                                                        .ghost()
                                                        .label("-")
                                                        .on_click(move |_, _, cx: &mut App| {
                                                            st_dec.update(cx, |s, cx| {
                                                                s.set_actress_user_meta(
                                                                    name_dec.clone(),
                                                                    ActressUserMetaPatch {
                                                                        missing_count: Some(
                                                                            a_missing
                                                                                .saturating_sub(1),
                                                                        ),
                                                                        ..Default::default()
                                                                    },
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded(px(6.0))
                                                        .bg(theme.popover)
                                                        .border_1()
                                                        .border_color(theme.border)
                                                        .text_color(theme.foreground)
                                                        .child(format!("{a_missing} 部")),
                                                )
                                                .child(
                                                    Button::new("act-miss-inc")
                                                        .xsmall()
                                                        .ghost()
                                                        .label("+")
                                                        .on_click(move |_, _, cx: &mut App| {
                                                            st_inc.update(cx, |s, cx| {
                                                                s.set_actress_user_meta(
                                                                    name_inc.clone(),
                                                                    ActressUserMetaPatch {
                                                                        missing_count: Some(
                                                                            a_missing
                                                                                .saturating_add(1),
                                                                        ),
                                                                        ..Default::default()
                                                                    },
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                ),
                                        )
                                        .child(
                                            Button::new("act-edit-tracking")
                                                .xsmall()
                                                .ghost()
                                                .label("✎ 编辑待补番号 / 备注")
                                                .on_click(move |_, window, cx: &mut App| {
                                                    open_actress_tracking_dialog(
                                                        actress_for_track.clone(),
                                                        st_track.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                        ),
                                )
                                // Missing codes chips
                                .when(!a_missing_codes.is_empty(), |el| {
                                    el.child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .gap_1p5()
                                            .flex_wrap()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child("待补番号:"),
                                            )
                                            .children(a_missing_codes.iter().enumerate().map(
                                                |(i, code)| {
                                                    let st = store.clone();
                                                    let nm = actress.name.clone();
                                                    let mut next_codes = a_missing_codes.clone();
                                                    next_codes.retain(|c| c != code);
                                                    h_flex()
                                                        .id(("act-mcode", i))
                                                        .px_2()
                                                        .py(px(1.5))
                                                        .gap_1()
                                                        .rounded(px(6.0))
                                                        .bg(theme.warning.opacity(0.14))
                                                        .text_color(theme.warning)
                                                        .text_xs()
                                                        .cursor_pointer()
                                                        .on_click(move |_, _, cx: &mut App| {
                                                            st.update(cx, |s, cx| {
                                                                s.set_actress_user_meta(
                                                                    nm.clone(),
                                                                    ActressUserMetaPatch {
                                                                        missing_codes: Some(
                                                                            next_codes.clone(),
                                                                        ),
                                                                        ..Default::default()
                                                                    },
                                                                    cx,
                                                                );
                                                            });
                                                        })
                                                        .child(format!("{code} ×"))
                                                },
                                            )),
                                    )
                                })
                                // Note bar
                                .child(
                                    div()
                                        .w_full()
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .bg(theme.popover)
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_xs()
                                        .text_color(if a_note.is_empty() {
                                            theme.muted_foreground
                                        } else {
                                            theme.foreground
                                        })
                                        .child(if a_note.is_empty() {
                                            "演员收集备注（点击上方「编辑待补番号 / 备注」填写）"
                                                .to_string()
                                        } else {
                                            a_note
                                        }),
                                ),
                        ),
                ),
        )
        // Solo / Collab filter pills
        .child(
            h_flex().w_full().gap_2().flex_wrap().children(
                [
                    (
                        CollabFilter::All,
                        format!("全部 ({})", av.solo_count + av.collab_count),
                    ),
                    (CollabFilter::Solo, format!("单人 ({})", av.solo_count)),
                    (CollabFilter::Collab, format!("合作 ({})", av.collab_count)),
                ]
                .into_iter()
                .map(|(cf, lbl)| {
                    let active = collab_filter == cf;
                    let st = store.clone();
                    h_flex()
                        .id(("cf", cf as usize))
                        .h(px(28.0))
                        .px(px(12.0))
                        .rounded(px(999.0))
                        .border_1()
                        .items_center()
                        .cursor_pointer()
                        .text_xs()
                        .when(active, |el| {
                            el.bg(theme.primary)
                                .border_color(theme.primary)
                                .text_color(theme.primary_foreground)
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                        })
                        .when(!active, |el| {
                            el.bg(theme.popover)
                                .border_color(theme.border)
                                .text_color(theme.foreground)
                                .hover(|s| s.bg(theme.muted))
                        })
                        .on_click(move |_, _, cx: &mut App| {
                            st.update(cx, |s, cx| s.set_actress_collab_filter(cf, cx));
                        })
                        .child(lbl)
                }),
            ),
        )
        // Responsive 16:10 Poster Card Grid (matching Screenshot 4)
        .child(v_flex().w_full().min_w_0().gap(px(14.0)).children(grid_rows))
        .into_any_element()
}

fn open_actress_tracking_dialog(
    actress: LibraryActressItem,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let until_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("截止日期，如 2026-12-20")
            .default_value(actress.user.collected_until.clone())
    });
    let codes_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("待补番号，多个用逗号分隔，如 SSIS-001, SONE-123")
            .default_value(actress.user.missing_codes.join(", "))
    });
    let note_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("演员收集备注...")
            .default_value(actress.user.note.clone())
    });
    let name = actress.name.clone();

    window.open_dialog(cx, move |dialog, _, _| {
        let u_c = until_in.clone();
        let c_c = codes_in.clone();
        let n_c = note_in.clone();
        let nm = name.clone();
        let st = store.clone();

        dialog
            .title(format!("收集进度与备注 · {name}"))
            .child(
                v_flex()
                    .gap_2()
                    .child(Input::new(&until_in).small())
                    .child(Input::new(&codes_in).small())
                    .child(Input::new(&note_in).small()),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("act-track-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("act-track-save")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(move |_, w, cx| {
                                let codes: Vec<String> = c_c
                                    .read(cx)
                                    .value()
                                    .split([',', '，', ' '])
                                    .map(|x| x.trim().to_ascii_uppercase())
                                    .filter(|x| !x.is_empty())
                                    .collect();
                                st.update(cx, |s, cx| {
                                    s.set_actress_user_meta(
                                        nm.clone(),
                                        ActressUserMetaPatch {
                                            collected_until: Some(
                                                u_c.read(cx).value().trim().to_string(),
                                            ),
                                            missing_codes: Some(codes),
                                            note: Some(n_c.read(cx).value().to_string()),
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

fn badge_pill(label: &str, bg: gpui_kit::Hsla, fg: gpui_kit::Hsla) -> impl IntoElement {
    div()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .child(label.to_string())
}

fn open_edit_actress_dialog(
    actress: LibraryActressItem,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let jp_in = cx.new(|cx| InputState::new(window, cx).default_value(actress.jp_name.clone()));
    let aliases_in =
        cx.new(|cx| InputState::new(window, cx).default_value(actress.aliases.join(", ")));
    let height_in = cx.new(|cx| InputState::new(window, cx).default_value(actress.height.clone()));
    let meas_in =
        cx.new(|cx| InputState::new(window, cx).default_value(actress.measurements.clone()));
    let bday_in = cx.new(|cx| InputState::new(window, cx).default_value(actress.birthday.clone()));
    let name = actress.name.clone();

    window.open_dialog(cx, move |dialog, _, _| {
        let jp_c = jp_in.clone();
        let al_c = aliases_in.clone();
        let h_c = height_in.clone();
        let m_c = meas_in.clone();
        let b_c = bday_in.clone();
        let name_c = name.clone();
        let st = store.clone();

        dialog
            .title(format!("编辑演员资料 · {name}"))
            .child(
                v_flex()
                    .gap_2()
                    .child(Input::new(&jp_in).small())
                    .child(Input::new(&aliases_in).small())
                    .child(Input::new(&height_in).small())
                    .child(Input::new(&meas_in).small())
                    .child(Input::new(&bday_in).small()),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("act-edit-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("act-edit-save")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(move |_, w, cx| {
                                let aliases: Vec<String> = al_c
                                    .read(cx)
                                    .value()
                                    .split([',', '，'])
                                    .map(|x| x.trim().to_string())
                                    .filter(|x| !x.is_empty())
                                    .collect();
                                let patch = ActressProfilePatch {
                                    jp_name: Some(jp_c.read(cx).value().to_string()),
                                    aliases: Some(aliases),
                                    height: Some(h_c.read(cx).value().to_string()),
                                    measurements: Some(m_c.read(cx).value().to_string()),
                                    birthday: Some(b_c.read(cx).value().to_string()),
                                    ..Default::default()
                                };
                                st.update(cx, |s, cx| {
                                    s.update_actress_profile(name_c.clone(), patch, cx);
                                });
                                w.close_dialog(cx);
                            }),
                    ),
            )
    });
}

fn open_merge_actress_dialog(
    from_name: String,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let target_in =
        cx.new(|cx| InputState::new(window, cx).placeholder("输入要合并到的目标演员名称"));

    window.open_dialog(cx, move |dialog, _, _| {
        let t_in = target_in.clone();
        let from_c = from_name.clone();
        let st = store.clone();

        dialog
            .title(format!("将「{from_name}」合并为其他演员的别名"))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div().text_xs().child(
                            "目标演员将吸收当前演员名下所有影片，原名称会自动加入别名列表。",
                        ),
                    )
                    .child(Input::new(&target_in).small()),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("merge-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("merge-ok")
                            .danger()
                            .small()
                            .label("确认合并")
                            .on_click(move |_, w, cx| {
                                let into = t_in.read(cx).value().trim().to_string();
                                if !into.is_empty() && into != from_c {
                                    st.update(cx, |s, cx| {
                                        s.merge_actress(from_c.clone(), into, cx);
                                    });
                                    w.close_dialog(cx);
                                }
                            }),
                    ),
            )
    });
}
