//! Phase 6b: Independent Task Manager Window (Downloads / Uploads / FFmpeg & Organize Jobs).

use crate::format::{fmt_bytes, fmt_speed};
use crate::state::AppStore;
use crate::ui::downloads_view::render_m3u8_task_card;
use gpui_kit::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Subscription, Window,
    component::{
        ActiveTheme as _, Sizable as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};
use pianku_app::JobStatus;

pub struct TasksWindow {
    store: Entity<AppStore>,
    _sub: Subscription,
}

impl TasksWindow {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AppStore::global(cx);
        store.update(cx, |s, cx| {
            s.refresh_m3u8_tasks(cx);
            s.refresh_upload_sessions(cx);
        });
        let sub = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, _sub: sub }
    }
}

impl Render for TasksWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx);
        let theme = cx.theme();
        let m3u8_tasks = state.m3u8_tasks.clone();
        let uploads: Vec<_> = state.upload_progress.values().cloned().collect();
        let jobs = state.jobs.clone();
        let st_clear = self.store.clone();

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                TitleBar::new().h(px(38.0)).child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child("任务管理器"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "下载 {} · 上传 {} · 剪辑/整理 {}",
                                    state.active_download_count(),
                                    state.active_upload_count(),
                                    state.active_job_count()
                                )),
                        ),
                ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .p_4()
                    .gap_4()
                    // Column 1: m3u8 Downloads
                    .child(
                        v_flex()
                            .id("tasks-col-dl")
                            .flex_1()
                            .h_full()
                            .overflow_y_scrollbar()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child(format!("m3u8 下载（{}）", m3u8_tasks.len())),
                            )
                            .when(m3u8_tasks.is_empty(), |el| {
                                el.child(empty_col_note("暂无下载任务", cx))
                            })
                            .children(
                                m3u8_tasks
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, t)| render_m3u8_task_card(i, t, &self.store, cx)),
                            ),
                    )
                    // Column 2: GDrive Uploads
                    .child(
                        v_flex()
                            .id("tasks-col-ul")
                            .flex_1()
                            .h_full()
                            .overflow_y_scrollbar()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child(format!("云盘上传（{}）", uploads.len())),
                            )
                            .when(uploads.is_empty(), |el| {
                                el.child(empty_col_note("暂无进行中的上传", cx))
                            })
                            .children(uploads.into_iter().enumerate().map(|(i, u)| {
                                let code_p = u.code.clone();
                                let code_c = u.code.clone();
                                let st_p = self.store.clone();
                                let st_c = self.store.clone();
                                let frac = (u.percent.clamp(0.0, 100.0) / 100.0) as f32;
                                v_flex()
                                    .p_3()
                                    .gap_1p5()
                                    .rounded(px(8.0))
                                    .bg(theme.popover)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .child(u.code),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.primary)
                                                    .child(format!("{:.1}%", u.percent)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(px(5.0))
                                            .w_full()
                                            .rounded(px(999.0))
                                            .bg(theme.muted)
                                            .overflow_hidden()
                                            .child(
                                                div().h_full().w(relative(frac)).bg(theme.primary),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "{} / {} · {}",
                                                fmt_bytes(u.bytes_sent),
                                                fmt_bytes(u.total_bytes),
                                                fmt_speed(u.speed_bps)
                                            ))
                                            .child(
                                                h_flex()
                                                    .gap_1()
                                                    .child(
                                                        Button::new(("tul-p", i))
                                                            .ghost()
                                                            .xsmall()
                                                            .label("暂停")
                                                            .on_click(move |_, _, cx: &mut App| {
                                                                st_p.update(cx, |s, cx| {
                                                                    s.pause_gdrive_upload(
                                                                        &code_p, cx,
                                                                    );
                                                                });
                                                            }),
                                                    )
                                                    .child(
                                                        Button::new(("tul-c", i))
                                                            .danger()
                                                            .xsmall()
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
                            })),
                    )
                    // Column 3: FFmpeg Clips & Organize Jobs
                    .child(
                        v_flex()
                            .id("tasks-col-jobs")
                            .flex_1()
                            .h_full()
                            .overflow_y_scrollbar()
                            .gap_2()
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .child(format!("剪辑 / 整理任务（{}）", jobs.len())),
                                    )
                                    .child(
                                        Button::new("tasks-clear-jobs")
                                            .ghost()
                                            .xsmall()
                                            .label("清空已结束")
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_clear.update(cx, |s, cx| {
                                                    s.clear_finished_jobs(cx);
                                                });
                                            }),
                                    ),
                            )
                            .when(jobs.is_empty(), |el| {
                                el.child(empty_col_note("暂无后台渲染或整理任务", cx))
                            })
                            .children(jobs.into_iter().enumerate().map(|(i, job)| {
                                let jid = job.id.clone();
                                let st = self.store.clone();
                                let color = match job.status {
                                    JobStatus::Running => theme.primary,
                                    JobStatus::Completed => theme.success,
                                    JobStatus::Cancelled => theme.warning,
                                    JobStatus::Failed => theme.danger,
                                };
                                v_flex()
                                    .p_3()
                                    .gap_1p5()
                                    .rounded(px(8.0))
                                    .bg(theme.popover)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .child(job.title),
                                            )
                                            .when(job.status == JobStatus::Running, |el| {
                                                el.child(
                                                    Button::new(("tjob-cancel", i))
                                                        .danger()
                                                        .xsmall()
                                                        .label("取消")
                                                        .on_click(move |_, _, cx: &mut App| {
                                                            st.update(cx, |s, cx| {
                                                                s.cancel_job(&jid, cx);
                                                            });
                                                        }),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .h(px(5.0))
                                            .w_full()
                                            .rounded(px(999.0))
                                            .bg(theme.muted)
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(job.progress.clamp(0.0, 1.0)))
                                                    .bg(color),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(job.detail),
                                    )
                            })),
                    ),
            )
    }
}

fn empty_col_note(text: &str, cx: &Context<TasksWindow>) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .p_4()
        .rounded(px(8.0))
        .bg(theme.popover)
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(text.to_string())
}
