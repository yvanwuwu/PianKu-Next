//! Phase 4b: Independent Organize Preview Window (Before → After diff & Confirm execution).

use crate::state::AppStore;
use gpui_kit::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

pub struct OrganizeWindow {
    store: Entity<AppStore>,
    _sub: Subscription,
}

impl OrganizeWindow {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AppStore::global(cx);
        store.update(cx, |s, cx| s.load_organize_plan(cx));
        let sub = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, _sub: sub }
    }
}

impl Render for OrganizeWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx);
        let theme = cx.theme();
        let loading = state.organize_loading;
        let plan = state.organize_plan.clone();
        let st_refresh = self.store.clone();
        let st_exec = self.store.clone();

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
                                .child("硬盘一键整理预览"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("散落影片按演员目录归位"),
                        ),
                ),
            )
            .child(
                h_flex()
                    .px_5()
                    .py_3()
                    .items_center()
                    .justify_between()
                    .bg(theme.popover)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(match &plan {
                                Some(p) => format!(
                                    "计划移动 {} 个文件，冲突跳过 {} 个",
                                    p.moves.len(),
                                    p.skipped_conflicts.len()
                                ),
                                None if loading => "正在分析硬盘目录结构…".into(),
                                None => "暂无整理计划".into(),
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("org-refresh")
                                    .ghost()
                                    .small()
                                    .label("重新扫描")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_refresh.update(cx, |s, cx| s.load_organize_plan(cx));
                                    }),
                            )
                            .child(
                                Button::new("org-exec")
                                    .primary()
                                    .small()
                                    .disabled(
                                        loading || plan.as_ref().is_none_or(|p| p.moves.is_empty()),
                                    )
                                    .label("确认执行归位")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_exec.update(cx, |s, cx| s.execute_organize(cx));
                                    }),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .id("org-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p_5()
                    .gap_2()
                    .when_some(plan, |el, p| {
                        if p.moves.is_empty() && p.skipped_conflicts.is_empty() {
                            el.child(
                                div()
                                    .p_6()
                                    .rounded(px(10.0))
                                    .bg(theme.popover)
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_sm()
                                    .text_color(theme.success)
                                    .child("✓ 所有本地影片均已按演员归位整齐，无需移动。"),
                            )
                        } else {
                            el.children(p.moves.into_iter().map(|m| {
                                h_flex()
                                    .p_3()
                                    .gap_3()
                                    .rounded(px(8.0))
                                    .bg(theme.popover)
                                    .border_1()
                                    .border_color(theme.border)
                                    .items_center()
                                    .text_xs()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(theme.primary)
                                            .child(m.code),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(m.from_rel),
                                    )
                                    .child(div().text_color(theme.primary).child("→"))
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(m.to_rel),
                                    )
                            }))
                            .when(
                                !p.skipped_conflicts.is_empty(),
                                |el| {
                                    el.child(
                                        v_flex()
                                            .mt_3()
                                            .p_3()
                                            .gap_1()
                                            .rounded(px(8.0))
                                            .bg(theme.warning.opacity(0.14))
                                            .border_1()
                                            .border_color(theme.warning)
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .child(format!(
                                                        "冲突跳过（{}）",
                                                        p.skipped_conflicts.len()
                                                    )),
                                            )
                                            .children(
                                                p.skipped_conflicts.into_iter().map(|c| {
                                                    div().text_xs().child(format!("• {c}"))
                                                }),
                                            ),
                                    )
                                },
                            )
                        }
                    }),
            )
    }
}
