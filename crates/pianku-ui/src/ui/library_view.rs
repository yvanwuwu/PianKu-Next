//! Home Library View — 1:1 visual parity with original PianKu:
//! - Row 1 white topbar: Quick-filter pills with counts + Year selector + Rating pills + Grid/List/Aspect buttons
//! - Row 2 canvas sub-bar: Count / Directory / Sync time + 6 rounded sort pills
//! - Virtualized Poster Grid (16:10 horizontal or 2:3 vertical) & List View
//! - Clean Poster Cards: top-left dark code pill, bottom-right duration pill, 2-line title, blue actress + date

use crate::format::{fmt_bytes, fmt_duration, fmt_unix_date};
use crate::privacy::{
    blurred_image, blurred_title_bars, blurred_title_inline, vertical_poster_image,
};
use crate::runtime::UiRuntime;
use crate::state::{AppStore, LayoutMode};
use crate::theme::PianKuPalette;
use gpui_kit::{
    App, Context, Entity, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage as _, UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, img,
    prelude::FluentBuilder as _,
    px, rgb, rgba, uniform_list,
};
use pianku_app::query::{QuickFilter, SortBy};
use pianku_core::store::LibraryVideoItem;
use std::path::PathBuf;

const SORT_FIELDS: [(&str, SortBy, SortBy, bool); 6] = [
    ("发行日期", SortBy::ReleaseDesc, SortBy::ReleaseAsc, true),
    (
        "入库时间",
        SortBy::DownloadedDesc,
        SortBy::DownloadedAsc,
        true,
    ),
    ("番号", SortBy::CodeAsc, SortBy::CodeDesc, false),
    ("评分", SortBy::RatingDesc, SortBy::RatingAsc, true),
    ("片长", SortBy::DurationDesc, SortBy::DurationAsc, true),
    ("体积", SortBy::SizeDesc, SortBy::SizeAsc, true),
];

pub fn render_library_view(
    store: &Entity<AppStore>,
    scroll_handle: &UniformListScrollHandle,
    window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let has_valid_lib = state
        .snapshot
        .as_ref()
        .is_some_and(|s| s.library_valid || !s.videos.is_empty());

    if !has_valid_lib {
        return render_empty_library_state(store, cx).into_any_element();
    }

    let snap = state.snapshot.clone().unwrap();
    let warnings = snap.warnings.clone();
    let total_videos = snap.videos.len();
    let matched_count = state.filtered_indices.len();
    let q = state.video_query.clone();
    let facets = state.facets.clone();
    let layout = state.layout_mode;
    let vertical_poster = state.vertical_poster;
    let privacy_mode = state.privacy_mode;
    let year_dropdown_open = state.year_dropdown_open;
    let hover_preview_code = state.hover_preview_code.clone();
    let hover_preview_frame = state.hover_preview_frame.clone();
    let hover_preview_seg = state.hover_preview_seg;
    let hover_preview_anchor = state.hover_preview_anchor;
    let hover_preview_shown_at = state.hover_preview_shown_at;
    let selected_code = state.selected_code.clone();
    let lib_root = snap.library_root.clone().unwrap_or_default();
    let synced_text = fmt_unix_date(snap.last_exported_at);

    // Responsive column count matching original `minColWidth` (240px horiz / 175px vertical)
    let win_w: f32 = window.viewport_size().width.into();
    let win_h: f32 = window.viewport_size().height.into();
    let sidebar_w = if state.sidebar_collapsed { 58.0 } else { 198.0 };
    let detail_w = if state.detail_panel_open { 384.0 } else { 0.0 };
    let content_w = (win_w - sidebar_w - detail_w).max(300.0);
    let content_h = (win_h - 46.0).max(300.0);
    let avail_w = (content_w - 40.0).max(260.0);
    let min_col = if vertical_poster { 175.0 } else { 240.0 };
    let cols = ((avail_w / min_col).floor() as usize).clamp(1, 7);
    let card_w = (avail_w - 16.0 * (cols.saturating_sub(1) as f32)) / (cols as f32);
    let cover_h = if vertical_poster {
        (card_w * 1.5).clamp(240.0, 380.0)
    } else {
        (card_w * 0.625).clamp(150.0, 228.0)
    };
    let row_h = cover_h + 78.0 + 16.0;

    let row_count = match layout {
        LayoutMode::Grid => matched_count.div_ceil(cols),
        LayoutMode::List => matched_count,
    };

    let quick_pills: [(QuickFilter, &str, usize); 5] = [
        (QuickFilter::All, "全部影片", total_videos),
        (QuickFilter::Available, "现有可播", facets.available_count),
        (QuickFilter::Finalized, "决定版", facets.finalized_count),
        (QuickFilter::Cloud, "云端定稿", facets.cloud_count),
        (QuickFilter::Favorite, "我的收藏", facets.fav_count),
    ];

    let year_facets = facets.years.clone();
    let cur_year = q.year.clone();
    let year_label = if cur_year.is_empty() || cur_year == "all" {
        "全部年份".to_string()
    } else {
        cur_year.clone()
    };

    let st_year = store.clone();
    let st_reset = store.clone();
    let st_grid = store.clone();
    let st_list = store.clone();
    let st_aspect = store.clone();
    let store_for_list = store.clone();
    let scroll_handle_clone = scroll_handle.clone();

    let st_year_close = store.clone();

    v_flex()
        .relative()
        .flex_1()
        .h_full()
        .overflow_hidden()
        .bg(theme.background)
        // Corrupt-file warning banner (only when needed)
        .when(!warnings.is_empty(), |el| {
            el.child(
                v_flex()
                    .mx_4()
                    .mt_2()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .rounded(px(8.0))
                    .bg(theme.danger.opacity(0.12))
                    .border_1()
                    .border_color(theme.danger.opacity(0.4))
                    .children(warnings.into_iter().map(|w| {
                        div()
                            .text_xs()
                            .text_color(theme.danger)
                            .child(format!("⚠ {w}"))
                    })),
            )
        })
        // Row 1: Clean White Filter Topbar
        .child(
            h_flex()
                .min_h(px(48.0))
                .px_4()
                .py_2()
                .gap_2p5()
                .items_center()
                .justify_between()
                .flex_wrap()
                .bg(theme.popover)
                .border_b_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .items_center()
                        .gap_2p5()
                        .flex_wrap()
                        // Quick-filter pills with counts
                        .child(h_flex().items_center().gap_1p5().flex_wrap().children(
                            quick_pills.into_iter().map(|(qf, label, count)| {
                                let active = q.quick_filter == qf;
                                let st = store.clone();
                                h_flex()
                                    .id(("qf-pill", qf as usize))
                                    .h(px(28.0))
                                    .px(px(11.0))
                                    .gap_1()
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
                                        el.bg(theme.background)
                                            .border_color(theme.border)
                                            .text_color(theme.foreground)
                                            .hover(|s| s.bg(theme.muted))
                                    })
                                    .on_click(move |_, _, cx: &mut App| {
                                        st.update(cx, |s, cx| s.set_quick_filter(qf, cx));
                                    })
                                    .when(qf == QuickFilter::Cloud, |el| {
                                        el.child(Icon::new(IconName::Globe).xsmall())
                                    })
                                    .child(label)
                                    .child(
                                        div()
                                            .text_xs()
                                            .opacity(if active { 0.85 } else { 0.65 })
                                            .child(count.to_string()),
                                    )
                            }),
                        ))
                        // Year selector pill (opens real dropdown menu)
                        .when(!year_facets.is_empty(), |el| {
                            el.child(
                                h_flex()
                                    .id("year-select-pill")
                                    .h(px(28.0))
                                    .px(px(10.0))
                                    .gap_1p5()
                                    .rounded(px(6.0))
                                    .bg(theme.popover)
                                    .border_1()
                                    .border_color(if cur_year.is_empty() || cur_year == "all" {
                                        if year_dropdown_open {
                                            theme.primary
                                        } else {
                                            theme.border
                                        }
                                    } else {
                                        theme.primary
                                    })
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.background))
                                    .text_xs()
                                    .text_color(theme.foreground)
                                    .child(year_label)
                                    .child(
                                        Icon::new(IconName::ChevronDown)
                                            .xsmall()
                                            .text_color(theme.muted_foreground),
                                    )
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_year.update(cx, |s, cx| {
                                            s.toggle_year_dropdown(cx);
                                        });
                                    }),
                            )
                        })
                        // Rating pills: 评分不限 / ≥3★ / ≥4★ / ≥5★
                        .child(h_flex().items_center().gap_1().children(
                            [0u8, 3, 4, 5].into_iter().map(|r| {
                                let active = q.min_rating == r;
                                let st = store.clone();
                                let lbl = if r == 0 {
                                    "评分不限".to_string()
                                } else {
                                    format!("≥{r}★")
                                };
                                h_flex()
                                    .id(("rate-pill", r as usize))
                                    .h(px(28.0))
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
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    })
                                    .when(!active, |el| {
                                        el.bg(theme.background)
                                            .border_color(theme.border)
                                            .text_color(theme.foreground)
                                            .hover(|s| s.bg(theme.muted))
                                    })
                                    .on_click(move |_, _, cx: &mut App| {
                                        st.update(cx, |s, cx| s.set_min_rating(r, cx));
                                    })
                                    .child(lbl)
                            }),
                        ))
                        // Active actress chip (when clicked from card/actresses page)
                        .when(!q.actress.is_empty() && q.actress != "all", |el| {
                            let st = store.clone();
                            el.child(
                                Button::new("chip-actress")
                                    .xsmall()
                                    .info()
                                    .label(format!("演员: {} ✕", q.actress))
                                    .on_click(move |_, _, cx: &mut App| {
                                        st.update(cx, |s, cx| {
                                            s.set_actress_filter(String::new(), cx);
                                        });
                                    }),
                            )
                        })
                        // Reset button when any filter is active
                        .when(q.has_active_filters(), |el| {
                            el.child(
                                Button::new("btn-reset-filters")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::RotateCw)
                                    .label("重置")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_reset.update(cx, |s, cx| s.reset_video_filters(cx));
                                    }),
                            )
                        }),
                )
                // Far-right 3 view-mode square icon buttons (Grid / List / Aspect)
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .id("view-grid-btn")
                                .w(px(30.0))
                                .h(px(30.0))
                                .rounded(px(8.0))
                                .border_1()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(layout == LayoutMode::Grid, |el| {
                                    el.bg(theme.primary)
                                        .border_color(theme.primary)
                                        .text_color(theme.primary_foreground)
                                })
                                .when(layout != LayoutMode::Grid, |el| {
                                    el.bg(theme.popover)
                                        .border_color(theme.border)
                                        .text_color(theme.muted_foreground)
                                        .hover(|s| s.bg(theme.background))
                                })
                                .child(Icon::new(IconName::LayoutDashboard).small())
                                .on_click(move |_, _, cx: &mut App| {
                                    st_grid.update(cx, |s, cx| {
                                        s.set_layout_mode(LayoutMode::Grid, cx);
                                    });
                                }),
                        )
                        .child(
                            h_flex()
                                .id("view-list-btn")
                                .w(px(30.0))
                                .h(px(30.0))
                                .rounded(px(8.0))
                                .border_1()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(layout == LayoutMode::List, |el| {
                                    el.bg(theme.primary)
                                        .border_color(theme.primary)
                                        .text_color(theme.primary_foreground)
                                })
                                .when(layout != LayoutMode::List, |el| {
                                    el.bg(theme.popover)
                                        .border_color(theme.border)
                                        .text_color(theme.muted_foreground)
                                        .hover(|s| s.bg(theme.background))
                                })
                                .child(Icon::new(IconName::Menu).small())
                                .on_click(move |_, _, cx: &mut App| {
                                    st_list.update(cx, |s, cx| {
                                        s.set_layout_mode(LayoutMode::List, cx);
                                    });
                                }),
                        )
                        .when(layout == LayoutMode::Grid, |el| {
                            el.child(
                                h_flex()
                                    .id("view-aspect-btn")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded(px(8.0))
                                    .border_1()
                                    .bg(theme.popover)
                                    .border_color(if vertical_poster {
                                        theme.primary
                                    } else {
                                        theme.border
                                    })
                                    .text_color(if vertical_poster {
                                        theme.primary
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.background))
                                    .child(
                                        Icon::new(if vertical_poster {
                                            IconName::Frame
                                        } else {
                                            IconName::Square
                                        })
                                        .small(),
                                    )
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_aspect.update(cx, |s, cx| s.toggle_vertical_poster(cx));
                                    }),
                            )
                        }),
                ),
        )
        // Row 2: Canvas Sub-bar (Info on left + Sort pills on right)
        .child(
            h_flex()
                .px_5()
                .pt_3p5()
                .pb_2p5()
                .gap_3()
                .items_center()
                .justify_between()
                .flex_wrap()
                .child(
                    h_flex()
                        .items_center()
                        .gap_3()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(
                            h_flex()
                                .gap_1()
                                .child("显示")
                                .child(
                                    div()
                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                        .text_color(theme.foreground)
                                        .child(matched_count.to_string()),
                                )
                                .child(format!("/ {total_videos} 部影片")),
                        )
                        .when(!lib_root.is_empty(), |el| {
                            el.child(format!("目录: {lib_root}"))
                        })
                        .when(!synced_text.is_empty(), |el| {
                            el.child(format!("同步于 {synced_text}"))
                        }),
                )
                .child(h_flex().items_center().gap_1p5().flex_wrap().children(
                    SORT_FIELDS.into_iter().enumerate().map(
                        |(i, (lbl, desc, asc, default_desc))| {
                            let is_desc = q.sort_by == desc;
                            let is_asc = q.sort_by == asc;
                            let active = is_desc || is_asc;
                            let next = if is_desc {
                                asc
                            } else if is_asc || default_desc {
                                desc
                            } else {
                                asc
                            };
                            let st = store.clone();
                            h_flex()
                                .id(("sort-pill", i))
                                .h(px(26.0))
                                .px(px(11.0))
                                .gap_1()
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
                                        .text_color(theme.muted_foreground)
                                        .hover(|s| s.bg(theme.muted).text_color(theme.foreground))
                                })
                                .on_click(move |_, _, cx: &mut App| {
                                    st.update(cx, |s, cx| s.set_sort_by(next, cx));
                                })
                                .child(lbl)
                                .when(is_desc, |el| el.child("↓"))
                                .when(is_asc, |el| el.child("↑"))
                        },
                    ),
                )),
        )
        // Virtualized Poster Wall / List
        .child(if matched_count == 0 {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("没有符合当前筛选条件的影片。"),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .px_5()
                .pb_4()
                .child(
                    uniform_list("video-wall-list", row_count, move |range, _window, cx| {
                        let st = store_for_list.read(cx);
                        let Some(snap) = st.snapshot.as_ref() else {
                            return Vec::new();
                        };
                        let core = UiRuntime::global(cx).core();
                        let mut rows = Vec::with_capacity(range.len());

                        match layout {
                            LayoutMode::Grid => {
                                for row_idx in range {
                                    let start = row_idx * cols;
                                    let end = (start + cols).min(st.filtered_indices.len());
                                    let mut row_el =
                                        h_flex().w_full().h(px(row_h)).pb(px(16.0)).gap(px(16.0));
                                    for (col_idx, &vid_idx) in
                                        st.filtered_indices[start..end].iter().enumerate()
                                    {
                                        let video = &snap.videos[vid_idx];
                                        let cover = core.resolve_asset_path(&video.cover);
                                        let is_selected = selected_code
                                            .as_deref()
                                            .is_some_and(|c| c.eq_ignore_ascii_case(&video.code));
                                        let card_cx =
                                            20.0 + (col_idx as f32) * (card_w + 16.0) + card_w / 2.0;
                                        row_el = row_el.child(render_video_card(
                                            video,
                                            cover,
                                            cover_h,
                                            card_cx,
                                            is_selected,
                                            privacy_mode,
                                            vertical_poster,
                                            &store_for_list,
                                            cx,
                                        ));
                                    }
                                    for _ in (end - start)..cols {
                                        row_el = row_el.child(div().flex_1());
                                    }
                                    rows.push(row_el.into_any_element());
                                }
                            }
                            LayoutMode::List => {
                                for row_idx in range {
                                    let vid_idx = st.filtered_indices[row_idx];
                                    let video = &snap.videos[vid_idx];
                                    let cover = core.resolve_asset_path(&video.cover);
                                    let is_selected = selected_code
                                        .as_deref()
                                        .is_some_and(|c| c.eq_ignore_ascii_case(&video.code));
                                    rows.push(
                                        render_video_list_row(
                                            video,
                                            cover,
                                            is_selected,
                                            privacy_mode,
                                            &store_for_list,
                                            cx,
                                        )
                                        .into_any_element(),
                                    );
                                }
                            }
                        }
                        rows
                    })
                    .track_scroll(&scroll_handle_clone)
                    .size_full(),
                )
                .into_any_element()
        })
        // Floating Year Dropdown Menu Overlay
        .when(year_dropdown_open && !year_facets.is_empty(), |el| {
            let st_all = store.clone();
            let is_all = cur_year.is_empty() || cur_year == "all";
            let mut menu = v_flex()
                .w(px(164.0))
                .max_h(px(300.0))
                .overflow_y_scrollbar()
                .p_1p5()
                .gap_0p5()
                .rounded(px(10.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    h_flex()
                        .id("year-opt-all")
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(6.0))
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .text_xs()
                        .when(is_all, |e| {
                            e.bg(theme.primary.opacity(0.12))
                                .text_color(theme.primary)
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                        })
                        .when(!is_all, |e| {
                            e.text_color(theme.foreground).hover(|s| s.bg(theme.muted))
                        })
                        .on_click(move |_, _, cx: &mut App| {
                            st_all.update(cx, |s, cx| s.set_year_filter(String::new(), cx));
                        })
                        .child("全部年份")
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(total_videos.to_string()),
                        ),
                );

            for (idx, (yr, cnt)) in year_facets.iter().enumerate() {
                let active = cur_year == *yr;
                let st_yr = store.clone();
                let yr_val = yr.clone();
                menu = menu.child(
                    h_flex()
                        .id(("year-opt", idx))
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(6.0))
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .text_xs()
                        .when(active, |e| {
                            e.bg(theme.primary.opacity(0.12))
                                .text_color(theme.primary)
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                        })
                        .when(!active, |e| {
                            e.text_color(theme.foreground).hover(|s| s.bg(theme.muted))
                        })
                        .on_click(move |_, _, cx: &mut App| {
                            st_yr.update(cx, |s, cx| s.set_year_filter(yr_val.clone(), cx));
                        })
                        .child(yr.clone())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(cnt.to_string()),
                        ),
                );
            }

            el.child(
                div()
                    .id("year-dropdown-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_, _, cx| {
                        st_year_close.update(cx, |s, cx| s.close_year_dropdown(cx));
                    })
                    .child(div().absolute().top(px(46.0)).left(px(452.0)).child(menu)),
            )
        })
        // Floating 16:9 Live Video Hover Preview centered over hovered card with smooth pop-in animation
        .when(!privacy_mode, |el| {
            el.when_some(hover_preview_frame, |el, frame| {
                let code_lbl = hover_preview_code.clone().unwrap_or_default();
                let code_click = code_lbl.clone();
                let st_pop_hover = store.clone();
                let st_pop_click = store.clone();

                // Cubic ease-out pop-in animation (0.85 -> 1.0 scale & 0.0 -> 1.0 opacity over 180ms)
                let t = hover_preview_shown_at
                    .map(|st| (st.elapsed().as_secs_f32() / 0.18).clamp(0.0, 1.0))
                    .unwrap_or(1.0);
                let ease = 1.0 - (1.0 - t).powi(3);
                let base_w = (card_w * 1.48).clamp(352.0, 440.0).min(content_w - 24.0);
                let base_h = base_w * 9.0 / 16.0;
                let pop_w = base_w * (0.85 + 0.15 * ease);
                let pop_h = base_h * (0.85 + 0.15 * ease);

                let (anchor_x, anchor_y) =
                    hover_preview_anchor.unwrap_or((content_w / 2.0, content_h / 2.0));
                let pad = 12.0f32;
                let left = (anchor_x - pop_w / 2.0).clamp(pad, (content_w - pop_w - pad).max(pad));
                let top = (anchor_y - pop_h / 2.0).clamp(pad, (content_h - pop_h - pad).max(pad));

                el.child(
                    div()
                        .id("hover-preview-popover")
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(pop_w))
                        .h(px(pop_h))
                        .opacity(ease)
                        .rounded(px(10.0))
                        .bg(rgb(0x0D0F14))
                        .border_1()
                        .border_color(rgba(0xFFFFFF36))
                        .shadow_2xl()
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_hover(move |hovered, _, cx: &mut App| {
                            st_pop_hover.update(cx, |s, cx| s.set_hover_popover(*hovered, cx));
                        })
                        .on_click(move |_, _, cx: &mut App| {
                            st_pop_click.update(cx, |s, cx| {
                                s.select_video(code_click.clone(), true, cx);
                            });
                        })
                        .child(img(frame).size_full().object_fit(ObjectFit::Contain))
                        .child(
                            h_flex()
                                .absolute()
                                .left_2()
                                .right_2()
                                .bottom_2()
                                .gap_1()
                                .children((0..crate::preview::PREVIEW_BUCKETS).map(|i| {
                                    let on = i < hover_preview_seg;
                                    div().flex_1().h(px(3.0)).rounded(px(2.0)).bg(if on {
                                        theme.primary
                                    } else {
                                        rgba(0xFFFFFF44).into()
                                    })
                                })),
                        ),
                )
            })
        })
        .into_any_element()
}

fn render_video_card(
    video: &LibraryVideoItem,
    cover_path: Option<PathBuf>,
    cover_h: f32,
    card_cx: f32,
    is_selected: bool,
    privacy_mode: bool,
    vertical_poster: bool,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let palette = cx.global::<PianKuPalette>();
    let code_sel = video.code.clone();
    let code_hover = video.code.clone();
    let code_move = video.code.clone();
    let can_preview = !privacy_mode && video.file_status == "available";
    let actress_click = video.actress.clone();
    let store_sel = store.clone();
    let store_hover = store.clone();
    let store_move = store.clone();
    let store_actress = store.clone();

    let display_title = if video.title.is_empty() {
        video.filename.clone()
    } else {
        video.title.clone()
    };
    let blurred_cover = if privacy_mode {
        cover_path.as_deref().and_then(blurred_image)
    } else {
        None
    };
    let vertical_cover = if !privacy_mode && vertical_poster {
        cover_path.as_deref().and_then(vertical_poster_image)
    } else {
        None
    };

    v_flex()
        .id(gpui_kit::SharedString::from(format!(
            "vcard-{}",
            video.code
        )))
        .flex_1()
        .h_full()
        .rounded(px(10.0))
        .bg(theme.popover)
        .border_1()
        .border_color(if is_selected {
            theme.primary
        } else {
            theme.border
        })
        .overflow_hidden()
        .cursor_pointer()
        .hover(|s| s.border_color(theme.primary.opacity(0.65)))
        .on_click(move |_, _, cx: &mut App| {
            store_sel.update(cx, |s, cx| s.select_video(code_sel.clone(), true, cx));
        })
        .when(can_preview, |el| {
            el.on_mouse_move(move |ev: &gpui_kit::MouseMoveEvent, _, cx: &mut App| {
                let py: f32 = ev.position.y.into();
                let anchor_y = (py - 46.0).max(80.0);
                store_move.update(cx, |s, cx| {
                    s.start_hover_preview(code_move.clone(), (card_cx, anchor_y), cx);
                });
            })
            .on_hover(move |hovered, _, cx: &mut App| {
                if !*hovered {
                    store_hover.update(cx, |s, cx| s.stop_hover_card(&code_hover, cx));
                }
            })
        })
        // Poster Cover
        .child(
            div()
                .relative()
                .h(px(cover_h))
                .w_full()
                .bg(theme.muted)
                .overflow_hidden()
                .when(!privacy_mode && vertical_poster, |el| {
                    el.when_some(vertical_cover, |el, vimg| {
                        el.child(img(vimg).size_full().object_fit(ObjectFit::Cover))
                    })
                })
                .when(!privacy_mode && !vertical_poster, |el| {
                    el.when_some(cover_path, |el, path| {
                        el.child(img(path).size_full().object_fit(ObjectFit::Cover))
                    })
                })
                .when(privacy_mode, |el| {
                    el.when_some(blurred_cover, |el, b| {
                        el.child(img(b).size_full().object_fit(ObjectFit::Cover))
                    })
                })
                // Top-left dark code badge + Top-right status badges (matching Screenshot 1)
                .child(
                    h_flex()
                        .absolute()
                        .top_2()
                        .left_2()
                        .right_2()
                        .justify_between()
                        .items_start()
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(rgba(0x101218C8))
                                .text_color(rgb(0xFFFFFF))
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .child(video.code.clone()),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .when(video.file_status == "missing", |el| {
                                    el.child(status_badge("缺失", theme.danger))
                                })
                                .when(
                                    video.storage_mode == "cloud" || video.storage_mode == "both",
                                    |el| el.child(status_badge("云端", theme.primary)),
                                )
                                .when(video.user.finalized, |el| {
                                    el.child(status_badge("决定版", theme.warning))
                                })
                                .when(video.user.trimmed, |el| {
                                    el.child(status_badge("已裁剪", theme.info))
                                }),
                        ),
                )
                // Bottom-right dark duration pill
                .when(video.duration_secs > 0.0, |el| {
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
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(fmt_duration(video.duration_secs)),
                    )
                }),
        )
        // Clean 2-part Card Footer: 2-line Title + Bottom Meta (Blue Actress | Date)
        .child(
            v_flex()
                .flex_1()
                .px_3()
                .py_2()
                .justify_between()
                .gap_1()
                .child(if privacy_mode {
                    div()
                        .h(px(36.0))
                        .w_full()
                        .child(blurred_title_bars(true, theme))
                        .into_any_element()
                } else {
                    div()
                        .h(px(36.0))
                        .overflow_hidden()
                        .text_xs()
                        .line_height(px(18.0))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(display_title)
                        .into_any_element()
                })
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .id(gpui_kit::SharedString::from(format!(
                                    "card-act-{}",
                                    video.code
                                )))
                                .text_color(theme.primary)
                                .truncate()
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child(video.actress.clone())
                                .on_click(move |_, _, cx: &mut App| {
                                    cx.stop_propagation();
                                    store_actress.update(cx, |s, cx| {
                                        s.set_actress_filter(actress_click.clone(), cx);
                                    });
                                }),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap_1p5()
                                .text_color(theme.muted_foreground)
                                .when(video.user.favorite, |el| {
                                    el.child(div().text_color(palette.favorite).child("♥"))
                                })
                                .when(video.user.rating > 0, |el| {
                                    el.child(
                                        div()
                                            .text_color(theme.warning)
                                            .child(format!("★{}", video.user.rating)),
                                    )
                                })
                                .child(if video.release_date.is_empty() {
                                    "--".to_string()
                                } else {
                                    video.release_date.clone()
                                }),
                        ),
                ),
        )
}

fn status_badge(text: &str, bg: gpui_kit::Hsla) -> impl IntoElement {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(bg)
        .text_color(rgb(0xFFFFFF))
        .text_xs()
        .child(text.to_string())
}

fn render_video_list_row(
    video: &LibraryVideoItem,
    cover_path: Option<PathBuf>,
    is_selected: bool,
    privacy_mode: bool,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let palette = cx.global::<PianKuPalette>();
    let code_sel = video.code.clone();
    let code_play = video.code.clone();
    let store_sel = store.clone();
    let store_play = store.clone();

    let blurred_thumb = if privacy_mode {
        cover_path.as_deref().and_then(blurred_image)
    } else {
        None
    };

    div().w_full().pb_1p5().child(
        h_flex()
            .id(gpui_kit::SharedString::from(format!("vrow-{}", video.code)))
            .w_full()
            .h(px(58.0))
            .px_3()
            .gap_3()
            .items_center()
            .rounded(px(8.0))
            .bg(if is_selected {
                theme.accent
            } else {
                theme.popover
            })
            .border_1()
            .border_color(if is_selected {
                theme.primary
            } else {
                theme.border
            })
            .cursor_pointer()
            .on_click(move |_, _, cx: &mut App| {
                store_sel.update(cx, |s, cx| s.select_video(code_sel.clone(), true, cx));
            })
            .child(
                div()
                    .w(px(74.0))
                    .h(px(44.0))
                    .rounded(px(6.0))
                    .bg(theme.muted)
                    .overflow_hidden()
                    .flex_shrink_0()
                    .when(!privacy_mode, |el| {
                        el.when_some(cover_path, |el, p| {
                            el.child(img(p).size_full().object_fit(ObjectFit::Cover))
                        })
                    })
                    .when(privacy_mode, |el| {
                        el.when_some(blurred_thumb, |el, b| {
                            el.child(img(b).size_full().object_fit(ObjectFit::Cover))
                        })
                    }),
            )
            .child(
                div()
                    .w(px(108.0))
                    .flex_shrink_0()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(theme.primary)
                    .child(video.code.clone()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(if privacy_mode {
                        blurred_title_inline(theme).into_any_element()
                    } else {
                        div()
                            .text_sm()
                            .text_color(theme.foreground)
                            .truncate()
                            .child(video.title.clone())
                            .into_any_element()
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(format!("{} · {}", video.actress, video.maker)),
                    ),
            )
            .child(
                div()
                    .w(px(86.0))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(video.release_date.clone()),
            )
            .child(
                div()
                    .w(px(66.0))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(fmt_duration(video.duration_secs)),
            )
            .child(
                div()
                    .w(px(78.0))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(fmt_bytes(video.size_bytes)),
            )
            .child(
                div()
                    .w(px(28.0))
                    .text_xs()
                    .text_color(if video.user.favorite {
                        palette.favorite
                    } else {
                        theme.muted_foreground
                    })
                    .child(if video.user.favorite { "♥" } else { "" }),
            )
            .child(
                Button::new(gpui_kit::SharedString::from(format!(
                    "row-play-{}",
                    video.code
                )))
                .ghost()
                .xsmall()
                .label("播放")
                .on_click(move |_, _, cx: &mut App| {
                    cx.stop_propagation();
                    store_play.update(cx, |s, cx| {
                        s.play_in_system(code_play.clone(), cx);
                    });
                }),
            ),
    )
}

fn render_empty_library_state(
    store: &Entity<AppStore>,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let recent: Vec<String> = state
        .snapshot
        .as_ref()
        .map(|s| s.recent_libraries.clone())
        .unwrap_or_else(|| {
            UiRuntime::global(cx)
                .core()
                .config_snapshot()
                .recent_libraries
        });
    let loading = state.loading_snapshot;
    let store_pick = store.clone();

    v_flex()
        .flex_1()
        .h_full()
        .items_center()
        .justify_center()
        .p_8()
        .child(
            v_flex()
                .w(px(520.0))
                .p_6()
                .gap_4()
                .rounded(px(12.0))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(IconName::HardDrive).text_color(theme.primary))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child(if loading {
                                    "正在加载影片库…"
                                } else {
                                    "欢迎使用 PianKu 便携影片库"
                                }),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("选择存放影片与 .library/ 数据目录的主文件夹。所有收藏、评分、标签都会保存在硬盘内，换任何电脑打开都能延续。"),
                )
                .child(
                    h_flex().gap_2().child(
                        Button::new("empty-pick-root")
                            .primary()
                            .icon(IconName::FolderOpen)
                            .label("选择影片库主目录")
                            .on_click(move |_, _, cx: &mut App| {
                                store_pick.update(cx, |s, cx| s.pick_library_root(cx));
                            }),
                    ),
                )
                .when(!recent.is_empty(), |el| {
                    el.child(
                        v_flex()
                            .pt_2()
                            .gap_1p5()
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("最近打开"),
                            )
                            .children(recent.into_iter().enumerate().map(|(i, path)| {
                                let p_buf = PathBuf::from(&path);
                                let st = store.clone();
                                Button::new(("recent-lib", i))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::HardDrive)
                                    .label(path)
                                    .on_click(move |_, _, cx: &mut App| {
                                        st.update(cx, |s, cx| {
                                            s.set_library_root(p_buf.clone(), cx);
                                        });
                                    })
                            })),
                    )
                }),
        )
}
