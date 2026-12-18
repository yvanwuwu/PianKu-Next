//! Phase 4a: Actresses collection progress dashboard, profile editor, merge alias, and solo/collab video list.

use crate::format::fmt_duration;
use crate::privacy::blurred_image;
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
    px,
};
use pianku_app::MainTab;
use pianku_app::actresses::{
    ActressStatusFilter, CollabFilter, effective_missing, is_collab_done, is_solo_done,
};
use pianku_core::store::{ActressProfilePatch, ActressUserMetaPatch, LibraryActressItem};

pub fn render_actresses_view(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let selected = store.read(cx).selected_actress.clone();
    if let Some(name) = selected {
        return render_actress_detail(&name, store, cx).into_any_element();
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

fn render_actress_detail(
    name: &str,
    store: &Entity<AppStore>,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let Some(actress) = state.actress_by_name(name).cloned() else {
        return v_flex().p_6().child("未找到该演员").into_any_element();
    };
    let core = UiRuntime::global(cx).core();
    let privacy = state.privacy_mode;
    let avatar = core.resolve_asset_path(&actress.avatar);
    let blurred_avatar = if privacy {
        avatar.as_deref().and_then(blurred_image)
    } else {
        None
    };
    let av = state.selected_actress_videos.clone();
    let collab_filter = state.actress_collab_filter;
    let videos: Vec<_> = av
        .codes
        .iter()
        .filter_map(|c| state.video_by_code(c).cloned())
        .collect();

    let st_back = store.clone();
    let st_avatar = store.clone();
    let st_fav = store.clone();
    let st_solo = store.clone();
    let st_collab = store.clone();
    let st_lib = store.clone();
    let st_edit = store.clone();
    let st_merge = store.clone();

    let a_fav = actress.user.favorite;
    let a_solo = is_solo_done(&actress);
    let a_collab = is_collab_done(&actress);
    let name_avatar = actress.name.clone();
    let name_fav = actress.name.clone();
    let name_solo = actress.name.clone();
    let name_collab = actress.name.clone();
    let name_lib = actress.name.clone();
    let name_merge = actress.name.clone();
    let actress_for_edit = actress.clone();

    v_flex()
        .id("actress-detail-scroll")
        .flex_1()
        .h_full()
        .overflow_y_scrollbar()
        .p_5()
        .gap_4()
        // Back + Profile Header
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    Button::new("act-back")
                        .ghost()
                        .small()
                        .label("← 返回演员列表")
                        .on_click(move |_, _, cx: &mut App| {
                            st_back.update(cx, |s, cx| s.select_actress(None, cx));
                        }),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(
                            Button::new("act-filter-in-lib")
                                .small()
                                .label("在片库中查看")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_lib.update(cx, |s, cx| {
                                        s.set_actress_filter(name_lib.clone(), cx);
                                        s.set_tab(MainTab::Library, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new("act-edit-profile")
                                .small()
                                .ghost()
                                .label("编辑资料")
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
                            Button::new("act-merge-alias")
                                .small()
                                .ghost()
                                .label("合并别名")
                                .on_click(move |_, window, cx: &mut App| {
                                    open_merge_actress_dialog(
                                        name_merge.clone(),
                                        st_merge.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                ),
        )
        // Profile Card
        .child(
            h_flex()
                .p_4()
                .gap_4()
                .rounded(px(10.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .items_center()
                .child(
                    v_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .w(px(76.0))
                                .h(px(76.0))
                                .rounded(px(999.0))
                                .bg(theme.muted)
                                .overflow_hidden()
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
                        .child(
                            Button::new("act-change-avatar")
                                .ghost()
                                .xsmall()
                                .label("换头像")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_avatar.update(cx, |s, cx| {
                                        s.pick_actress_avatar(name_avatar.clone(), cx);
                                    });
                                }),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .gap_2()
                        .child(
                            h_flex()
                                .items_baseline()
                                .gap_2()
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(theme.foreground)
                                        .child(actress.name.clone()),
                                )
                                .when(!actress.jp_name.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_sm()
                                            .text_color(theme.muted_foreground)
                                            .child(actress.jp_name.clone()),
                                    )
                                }),
                        )
                        .when(!actress.aliases.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("别名：{}", actress.aliases.join(" / "))),
                            )
                        })
                        .child(
                            h_flex()
                                .gap_1p5()
                                .flex_wrap()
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
                                .child(
                                    Button::new("act-solo-done")
                                        .xsmall()
                                        .when(a_solo, |b| b.success())
                                        .when(!a_solo, |b| b.ghost())
                                        .label(if a_solo {
                                            "✓ 单体已收齐"
                                        } else {
                                            "标记单体收齐"
                                        })
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_solo.update(cx, |s, cx| {
                                                s.set_actress_user_meta(
                                                    name_solo.clone(),
                                                    ActressUserMetaPatch {
                                                        solo_completed: Some(!a_solo),
                                                        ..Default::default()
                                                    },
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("act-collab-done")
                                        .xsmall()
                                        .when(a_collab, |b| b.info())
                                        .when(!a_collab, |b| b.ghost())
                                        .label(if a_collab {
                                            "✓ 合演已收齐"
                                        } else {
                                            "标记合演收齐"
                                        })
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_collab.update(cx, |s, cx| {
                                                s.set_actress_user_meta(
                                                    name_collab.clone(),
                                                    ActressUserMetaPatch {
                                                        collab_completed: Some(!a_collab),
                                                        ..Default::default()
                                                    },
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .children(actress.urls.iter().enumerate().map(
                                    |(i, (site, url))| {
                                        let u = url.clone();
                                        let st = store.clone();
                                        Button::new(("act-url", i))
                                            .ghost()
                                            .xsmall()
                                            .label(format!("↗ {site}"))
                                            .on_click(move |_, _, cx: &mut App| {
                                                st.update(cx, |s, cx| {
                                                    s.open_external_url(u.clone(), cx);
                                                });
                                            })
                                    },
                                )),
                        ),
                ),
        )
        // Solo / Collab filter bar
        .child(
            h_flex().gap_2().children(
                [
                    (
                        CollabFilter::All,
                        format!("全部 ({})", av.solo_count + av.collab_count),
                    ),
                    (CollabFilter::Solo, format!("单体 ({})", av.solo_count)),
                    (CollabFilter::Collab, format!("合演 ({})", av.collab_count)),
                ]
                .into_iter()
                .map(|(cf, lbl)| {
                    let active = collab_filter == cf;
                    let st = store.clone();
                    Button::new(("cf", cf as usize))
                        .xsmall()
                        .when(active, |b| b.primary())
                        .when(!active, |b| b.ghost())
                        .label(lbl)
                        .on_click(move |_, _, cx: &mut App| {
                            st.update(cx, |s, cx| s.set_actress_collab_filter(cf, cx));
                        })
                }),
            ),
        )
        // Video list for this actress
        .child(v_flex().gap_2().children(videos.into_iter().map(|v| {
            let code_sel = v.code.clone();
            let code_play = v.code.clone();
            let st_sel = store.clone();
            let st_play = store.clone();
            h_flex()
                .id(gpui_kit::SharedString::from(format!("av-{}", v.code)))
                .px_3()
                .py_2()
                .rounded(px(8.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .items_center()
                .justify_between()
                .gap_3()
                .cursor_pointer()
                .on_click(move |_, _, cx: &mut App| {
                    st_sel.update(cx, |s, cx| s.select_video(code_sel.clone(), true, cx));
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .w(px(100.0))
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.primary)
                                .child(v.code.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .text_color(theme.foreground)
                                .truncate()
                                .child(v.title.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(v.release_date.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(fmt_duration(v.duration_secs)),
                        )
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "av-play-{}",
                                v.code
                            )))
                            .ghost()
                            .xsmall()
                            .label("播放")
                            .on_click(move |_, _, cx: &mut App| {
                                cx.stop_propagation();
                                st_play.update(cx, |s, cx| {
                                    s.play_in_system(code_play.clone(), cx);
                                });
                            }),
                        ),
                )
        })))
        .into_any_element()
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
