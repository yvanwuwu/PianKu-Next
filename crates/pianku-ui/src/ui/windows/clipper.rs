//! Phase 5: Independent Dark-Themed Player & Lossless FFmpeg Clipper Workbench Window.
//!
//! Always styled in dark mode (per `docs/UI_DESIGN.md` Section 4) regardless of main theme.

use crate::format::{fmt_bytes, fmt_duration, fmt_timecode, parse_timecode};
use crate::runtime::UiRuntime;
use crate::state::AppStore;
use crate::theme::PianKuPalette;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, Render, Styled, StyledImage as _, Subscription, Window,
    component::{
        Sizable as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, img,
    prelude::FluentBuilder as _,
    px, relative, rgb,
};
use pianku_core::clipper::ExcludeRange;

pub struct ClipperWindow {
    code: String,
    store: Entity<AppStore>,
    start_input: Entity<InputState>,
    end_input: Entity<InputState>,
    label_input: Entity<InputState>,
    tier: String,
    accurate: bool,
    exclude_ranges: Vec<ExcludeRange>,
    _sub: Subscription,
}

impl ClipperWindow {
    pub fn new(code: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AppStore::global(cx);
        let start_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("00:00:00 或秒数")
                .default_value("00:00:00")
        });
        let end_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("00:01:00 或秒数")
                .default_value("00:01:00")
        });
        let label_input = cx.new(|cx| InputState::new(window, cx).placeholder("片段标签（可选）"));
        let sub = cx.observe(&store, |_, _, cx| cx.notify());

        Self {
            code,
            store,
            start_input,
            end_input,
            label_input,
            tier: "highlight".into(),
            accurate: false,
            exclude_ranges: Vec::new(),
            _sub: sub,
        }
    }

    fn parsed_bounds(&self, cx: &App) -> Option<(f64, f64)> {
        let s = parse_timecode(&self.start_input.read(cx).value())?;
        let e = parse_timecode(&self.end_input.read(cx).value())?;
        if e > s { Some((s, e)) } else { None }
    }
}

impl Render for ClipperWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Always dark palette for player/clipper window!
        let dark = PianKuPalette::dark();
        let state = self.store.read(cx);
        let video = state.video_by_code(&self.code).cloned();
        let core = UiRuntime::global(cx).core();
        let stream_url = format!(
            "{}/video/{}?token={}",
            core.media_base_url(),
            urlencoding::encode(&self.code.to_ascii_uppercase()),
            urlencoding::encode(core.media_token())
        );

        let cover_path = video
            .as_ref()
            .and_then(|v| core.resolve_asset_path(&v.cover));
        let duration = video
            .as_ref()
            .map(|v| v.duration_secs)
            .unwrap_or(0.0)
            .max(1.0);
        let clips = video
            .as_ref()
            .map(|v| v.user.clips.clone())
            .unwrap_or_default();
        let has_merged = video
            .as_ref()
            .is_some_and(|v| !v.user.merged_preview_rel.is_empty());

        let running_clip_jobs: Vec<_> = state
            .jobs
            .iter()
            .filter(|j| j.code.eq_ignore_ascii_case(&self.code) && !j.status.is_terminal())
            .cloned()
            .collect();

        let code_play = self.code.clone();
        let st_play = self.store.clone();
        let url_copy = stream_url.clone();

        v_flex()
            .size_full()
            .bg(dark.canvas)
            .text_color(dark.text)
            .child(
                TitleBar::new().h(px(38.0)).bg(dark.surface).child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(dark.text)
                                .child(format!("播放与无损剪辑工作台 · {}", self.code)),
                        )
                        .when_some(video.as_ref(), |el, v| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(dark.text2)
                                    .truncate()
                                    .child(v.title.clone()),
                            )
                        }),
                ),
            )
            // Top Dark Stage: Poster/Preview + System/Stream Playback Controls
            .child(
                h_flex()
                    .h(px(230.0))
                    .p_4()
                    .gap_4()
                    .bg(rgb(0x141518))
                    .border_b_1()
                    .border_color(dark.border)
                    .child(
                        div()
                            .w(px(340.0))
                            .h_full()
                            .rounded(px(10.0))
                            .bg(dark.surface)
                            .border_1()
                            .border_color(dark.border)
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(cover_path, |el, p| {
                                el.child(img(p).size_full().object_fit(ObjectFit::Cover))
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .justify_between()
                            .child(
                                v_flex()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(dark.text)
                                            .child(
                                                video
                                                    .as_ref()
                                                    .map(|v| v.title.clone())
                                                    .unwrap_or_else(|| self.code.clone()),
                                            ),
                                    )
                                    .child(div().text_xs().text_color(dark.text2).child(format!(
                                        "总片长 {} · 本机 Range 流服务已就绪",
                                        fmt_duration(duration)
                                    )))
                                    .child(
                                        div()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(px(6.0))
                                            .bg(dark.surface)
                                            .text_xs()
                                            .text_color(dark.text2)
                                            .truncate()
                                            .child(stream_url),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("clip-play-sys")
                                            .primary()
                                            .small()
                                            .label("▶ 系统播放器打开（mpv / PotPlayer / VLC）")
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_play.update(cx, |s, cx| {
                                                    s.play_in_system(code_play.clone(), cx);
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new("clip-copy-url")
                                            .ghost()
                                            .small()
                                            .label("复制流媒体地址")
                                            .on_click(move |_, _, cx: &mut App| {
                                                cx.write_to_clipboard(
                                                    gpui_kit::ClipboardItem::new_string(
                                                        url_copy.clone(),
                                                    ),
                                                );
                                            }),
                                    ),
                            ),
                    ),
            )
            // Visual Timeline Bar (shows clips & exclude ranges proportionally)
            .child(
                v_flex()
                    .px_5()
                    .py_3()
                    .gap_2()
                    .bg(dark.surface)
                    .border_b_1()
                    .border_color(dark.border)
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .text_color(dark.text2)
                            .child("可视化时间轴（紫=精华 / 蓝=备选 / 绿=纯素 / 红=剔除区间）")
                            .child(format!("00:00:00  ──  {}", fmt_timecode(duration))),
                    )
                    .child(
                        div()
                            .relative()
                            .h(px(26.0))
                            .w_full()
                            .rounded(px(6.0))
                            .bg(dark.canvas)
                            .border_1()
                            .border_color(dark.border)
                            .overflow_hidden()
                            .children(clips.iter().map(|c| {
                                let left = (c.start_secs / duration).clamp(0.0, 1.0) as f32;
                                let width = ((c.end_secs - c.start_secs) / duration)
                                    .clamp(0.008, 1.0 - left as f64)
                                    as f32;
                                let color = match c.tier.as_str() {
                                    "highlight" => dark.info,
                                    "sfw" => dark.success,
                                    _ => dark.accent,
                                };
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(left))
                                    .w(relative(width))
                                    .bg(color.opacity(0.75))
                            }))
                            .children(self.exclude_ranges.iter().map(|r| {
                                let left = (r.start_secs / duration).clamp(0.0, 1.0) as f32;
                                let width = ((r.end_secs - r.start_secs) / duration)
                                    .clamp(0.008, 1.0 - left as f64)
                                    as f32;
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(left))
                                    .w(relative(width))
                                    .bg(dark.danger.opacity(0.75))
                            })),
                    ),
            )
            // Cutting Controls Row
            .child(
                h_flex()
                    .px_5()
                    .py_3()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .bg(dark.surface)
                    .border_b_1()
                    .border_color(dark.border)
                    .child(
                        div()
                            .w(px(124.0))
                            .child(Input::new(&self.start_input).small()),
                    )
                    .child(div().text_xs().text_color(dark.text2).child("→"))
                    .child(
                        div()
                            .w(px(124.0))
                            .child(Input::new(&self.end_input).small()),
                    )
                    .child(
                        div()
                            .w(px(160.0))
                            .child(Input::new(&self.label_input).small()),
                    )
                    .children(
                        [("highlight", "精华"), ("keep", "备选"), ("sfw", "纯素")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (val, lbl))| {
                                let active = self.tier == val;
                                Button::new(("tier", i))
                                    .xsmall()
                                    .when(active, |b| b.info())
                                    .when(!active, |b| b.ghost())
                                    .label(lbl)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.tier = val.into();
                                        cx.notify();
                                    }))
                            }),
                    )
                    .child(
                        Button::new("toggle-accurate")
                            .xsmall()
                            .when(self.accurate, |b| b.warning())
                            .when(!self.accurate, |b| b.ghost())
                            .label(if self.accurate {
                                "智能精准帧切（硬件编码）"
                            } else {
                                "无损极速直切 (-c copy)"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.accurate = !this.accurate;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("btn-do-clip")
                            .primary()
                            .small()
                            .label("裁剪片段")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some((s, e)) = this.parsed_bounds(cx) {
                                    let label = this.label_input.read(cx).value().to_string();
                                    let code = this.code.clone();
                                    let tier = this.tier.clone();
                                    let accurate = this.accurate;
                                    this.store.update(cx, |st, cx| {
                                        st.create_clip(
                                            code,
                                            s,
                                            e,
                                            label,
                                            tier,
                                            String::new(),
                                            accurate,
                                            cx,
                                        );
                                    });
                                }
                            })),
                    )
                    .child(
                        Button::new("btn-add-exclude")
                            .danger()
                            .small()
                            .label("+ 标为剔除区间")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some((s, e)) = this.parsed_bounds(cx) {
                                    this.exclude_ranges.push(ExcludeRange {
                                        start_secs: s,
                                        end_secs: e,
                                    });
                                    cx.notify();
                                }
                            })),
                    ),
            )
            // Running FFmpeg Job Banner
            .when(!running_clip_jobs.is_empty(), |el| {
                el.child(
                    v_flex()
                        .px_5()
                        .py_2()
                        .gap_1()
                        .bg(dark.accent_subtle)
                        .children(running_clip_jobs.into_iter().map(|job| {
                            let jid = job.id.clone();
                            let st = self.store.clone();
                            let pct = (job.progress * 100.0).round() as u32;
                            h_flex()
                                .justify_between()
                                .items_center()
                                .text_xs()
                                .child(format!("⚙ {} · {} ({pct}%)", job.title, job.detail))
                                .child(
                                    Button::new("cancel-clip-job")
                                        .danger()
                                        .xsmall()
                                        .label("取消渲染")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st.update(cx, |s, cx| s.cancel_job(&jid, cx));
                                        }),
                                )
                        })),
                )
            })
            // Bottom Area: Rendered Clips List + Exclude Queue + Merge / Apply Main
            .child(
                v_flex()
                    .id("clipper-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p_5()
                    .gap_4()
                    .when(!self.exclude_ranges.is_empty(), |el| {
                        el.child(
                            v_flex()
                                .p_3()
                                .gap_2()
                                .rounded(px(8.0))
                                .bg(dark.surface)
                                .border_1()
                                .border_color(dark.danger)
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .child(format!(
                                                    "待剔除区间（{} 段）",
                                                    self.exclude_ranges.len()
                                                )),
                                        )
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .child(
                                                    Button::new("clear-excludes")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("清空")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.exclude_ranges.clear();
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("exec-excludes")
                                                        .danger()
                                                        .xsmall()
                                                        .label("执行剔除并合并预览")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let code = this.code.clone();
                                                            let ranges =
                                                                this.exclude_ranges.clone();
                                                            let acc = this.accurate;
                                                            this.store.update(cx, |s, cx| {
                                                                s.cut_exclude_ranges(
                                                                    code, ranges, acc, cx,
                                                                );
                                                            });
                                                        })),
                                                ),
                                        ),
                                )
                                .children(self.exclude_ranges.iter().enumerate().map(|(i, r)| {
                                    div().text_xs().text_color(dark.text2).child(format!(
                                        "#{}  {} → {}",
                                        i + 1,
                                        fmt_timecode(r.start_secs),
                                        fmt_timecode(r.end_secs)
                                    ))
                                })),
                        )
                    })
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child(format!("已切出片段（{}）", clips.len())),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .when(!clips.is_empty(), |el| {
                                        let code = self.code.clone();
                                        let st = self.store.clone();
                                        el.child(
                                            Button::new("btn-merge-clips")
                                                .primary()
                                                .xsmall()
                                                .label("一键合并全部片段")
                                                .on_click(move |_, _, cx: &mut App| {
                                                    st.update(cx, |s, cx| {
                                                        s.merge_clips(code.clone(), None, cx);
                                                    });
                                                }),
                                        )
                                    })
                                    .when(has_merged, |el| {
                                        let code = self.code.clone();
                                        let st = self.store.clone();
                                        el.child(
                                            Button::new("btn-apply-main")
                                                .success()
                                                .xsmall()
                                                .label("确认替换主体（原片入回收站）")
                                                .on_click(move |_, _, cx: &mut App| {
                                                    st.update(cx, |s, cx| {
                                                        s.apply_merged_as_main(
                                                            code.clone(),
                                                            true,
                                                            true,
                                                            true,
                                                            cx,
                                                        );
                                                    });
                                                }),
                                        )
                                    }),
                            ),
                    )
                    .children(clips.into_iter().enumerate().map(|(i, clip)| {
                        let code_del = self.code.clone();
                        let cid_del = clip.id.clone();
                        let st_del = self.store.clone();
                        let code_tier = self.code.clone();
                        let cid_tier = clip.id.clone();
                        let next_tier = match clip.tier.as_str() {
                            "highlight" => "keep",
                            "keep" => "sfw",
                            _ => "highlight",
                        };
                        let st_tier = self.store.clone();

                        h_flex()
                            .p_3()
                            .rounded(px(8.0))
                            .bg(dark.surface)
                            .border_1()
                            .border_color(dark.border)
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        Button::new(("clip-tier-cyc", i))
                                            .xsmall()
                                            .info()
                                            .label(clip.tier.clone())
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_tier.update(cx, |s, cx| {
                                                    s.set_clip_tier(
                                                        code_tier.clone(),
                                                        cid_tier.clone(),
                                                        next_tier.into(),
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                                    .child(div().text_sm().child(if clip.label.is_empty() {
                                        format!("片段 #{}", i + 1)
                                    } else {
                                        clip.label.clone()
                                    }))
                                    .child(div().text_xs().text_color(dark.text2).child(format!(
                                        "{} → {} ({}) · {}",
                                        fmt_timecode(clip.start_secs),
                                        fmt_timecode(clip.end_secs),
                                        fmt_duration(clip.duration_secs),
                                        fmt_bytes(clip.size_bytes)
                                    ))),
                            )
                            .child(
                                Button::new(("clip-del", i))
                                    .danger()
                                    .xsmall()
                                    .label("删除")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_del.update(cx, |s, cx| {
                                            s.delete_clip(code_del.clone(), cid_del.clone(), cx);
                                        });
                                    }),
                            )
                    })),
            )
    }
}
