//! Main desktop application window shell connecting all 6 tabs, docked Detail panel,
//! independent OS windows, global shortcuts, and notifications.

use crate::actions::*;
use crate::runtime::UiRuntime;
use crate::state::{AppStore, StoreEvent};
use crate::theme::apply_theme;
use crate::ui::{
    actresses_view::render_actresses_view, cloud_view::render_cloud_view,
    detail_panel::render_detail_panel, download_popover::render_download_popover_overlay,
    downloads_view::render_downloads_view, library_view::render_library_view,
    nav_rail::render_nav_rail, settings_view::SettingsView, title_bar::render_title_bar,
    uploads_view::render_uploads_view, windows,
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, WindowExt as _, h_flex,
        input::{InputEvent, InputState},
        notification::{Notification, NotificationType},
        v_flex,
    },
    prelude::FluentBuilder as _,
};
use pianku_app::{MainTab, ToastLevel};
use pianku_core::config::ThemePref;
use pianku_core::store::VideoUserMetaPatch;

pub struct AppShell {
    store: Entity<AppStore>,
    search_input: Entity<InputState>,
    settings_view: Entity<SettingsView>,
    library_scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl AppShell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AppStore::global(cx);
        let focus_handle = cx.focus_handle();

        let initial_pref = store.read(cx).theme_pref;
        apply_theme(initial_pref, Some(window), cx);

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索番号 / 标题 / 演员 / 别名 / 标签...")
        });
        let settings_view = cx.new(|cx| SettingsView::new(store.clone(), window, cx));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe(&store, |_, _, cx| cx.notify()));

        subscriptions.push(cx.subscribe_in(
            &store,
            window,
            |_, _, event: &StoreEvent, window, cx| {
                let StoreEvent::Toast { level, message } = event;
                let note_type = match level {
                    ToastLevel::Info => NotificationType::Info,
                    ToastLevel::Success => NotificationType::Success,
                    ToastLevel::Warning => NotificationType::Warning,
                    ToastLevel::Error => NotificationType::Error,
                };
                window.push_notification(
                    Notification::new()
                        .with_type(note_type)
                        .message(message.clone()),
                    cx,
                );
            },
        ));

        let store_search = store.clone();
        subscriptions.push(
            cx.subscribe(&search_input, move |_, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    store_search.update(cx, |s, cx| s.set_search_query(text, cx));
                }
            }),
        );

        let store_appearance = store.clone();
        subscriptions.push(cx.observe_window_appearance(window, move |_, window, cx| {
            let pref = store_appearance.read(cx).theme_pref;
            if pref == ThemePref::System {
                apply_theme(pref, Some(window), cx);
            }
        }));

        Self {
            store,
            search_input,
            settings_view,
            library_scroll: UniformListScrollHandle::new(),
            focus_handle,
            _subscriptions: subscriptions,
        }
    }

    fn on_focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.focus_handle(cx).focus(window, cx);
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.toggle_sidebar(cx));
    }

    fn on_toggle_detail(&mut self, _: &ToggleDetailPanel, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.toggle_detail_panel(cx));
    }

    fn on_toggle_privacy(&mut self, _: &TogglePrivacyMode, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.toggle_privacy_mode(cx));
    }

    fn on_cycle_theme(&mut self, _: &CycleTheme, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.cycle_theme(window, cx));
    }

    fn on_close_overlay(&mut self, _: &CloseOverlay, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| {
            if s.dl_popover_open {
                s.close_dl_popover(cx);
            } else {
                s.close_detail_panel(cx);
            }
        });
    }

    fn on_play_selected(&mut self, _: &PlaySelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(code) = self.store.read(cx).selected_code.clone() {
            self.store.update(cx, |s, cx| s.play_in_system(code, cx));
        }
    }

    fn on_toggle_fav(
        &mut self,
        _: &ToggleFavoriteSelected,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(v) = self.store.read(cx).selected_video().cloned() {
            self.store.update(cx, |s, cx| {
                s.set_video_user_meta(
                    v.code,
                    VideoUserMetaPatch {
                        favorite: Some(!v.user.favorite),
                        ..Default::default()
                    },
                    cx,
                );
            });
        }
    }

    fn navigate(&mut self, tab: MainTab, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.set_tab(tab, cx));
    }

    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        UiRuntime::global(cx).core().shutdown();
        cx.quit();
    }
}

impl Focusable for AppShell {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx);
        let active_tab = state.active_tab;
        let detail_open = state.detail_panel_open;
        let dl_popover_open = state.dl_popover_open;

        let main_view = match active_tab {
            MainTab::Library => render_library_view(&self.store, &self.library_scroll, window, cx)
                .into_any_element(),
            MainTab::Actresses => render_actresses_view(&self.store, window, cx).into_any_element(),
            MainTab::Downloads => render_downloads_view(&self.store, window, cx).into_any_element(),
            MainTab::Uploads => render_uploads_view(&self.store, window, cx).into_any_element(),
            MainTab::Cloud => render_cloud_view(&self.store, window, cx).into_any_element(),
            MainTab::Settings => self.settings_view.clone().into_any_element(),
        };

        let bg = cx.theme().background;
        let fg = cx.theme().foreground;

        v_flex()
            .relative()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_focus_search))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_detail))
            .on_action(cx.listener(Self::on_toggle_privacy))
            .on_action(cx.listener(Self::on_cycle_theme))
            .on_action(cx.listener(Self::on_close_overlay))
            .on_action(cx.listener(Self::on_play_selected))
            .on_action(cx.listener(Self::on_toggle_fav))
            .on_action(cx.listener(|_, _: &OpenTasksWindow, _, cx| {
                windows::open_tasks_window(cx);
            }))
            .on_action(cx.listener(|_, _: &OpenOrganizeWindow, _, cx| {
                windows::open_organize_window(cx);
            }))
            .on_action(
                cx.listener(|this, _: &NavLibrary, _, cx| this.navigate(MainTab::Library, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NavActresses, _, cx| this.navigate(MainTab::Actresses, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NavDownloads, _, cx| this.navigate(MainTab::Downloads, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NavUploads, _, cx| this.navigate(MainTab::Uploads, cx)),
            )
            .on_action(cx.listener(|this, _: &NavCloud, _, cx| this.navigate(MainTab::Cloud, cx)))
            .on_action(
                cx.listener(|this, _: &NavSettings, _, cx| this.navigate(MainTab::Settings, cx)),
            )
            .on_action(cx.listener(Self::on_quit))
            .child(render_title_bar(
                &self.store,
                &self.search_input,
                window,
                cx,
            ))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(render_nav_rail(&self.store, window, cx))
                    .child(main_view)
                    .when(detail_open, |el| {
                        el.child(render_detail_panel(&self.store, window, cx))
                    }),
            )
            .when(dl_popover_open, |el| {
                el.child(render_download_popover_overlay(&self.store, window, cx))
            })
    }
}
