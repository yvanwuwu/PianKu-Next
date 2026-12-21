//! Full Tabbed Settings View with inline forms across all 4 tabs (zero pop-up dialogs!).
//!
//! Tabs:
//! 1. 片库与整理 (`Library`)
//! 2. Google Drive (`Cloud`)
//! 3. M3U8 隧道下载 (`Downloader` + embedded Hysteria2)
//! 4. FFmpeg 剪辑 (`Ffmpeg`)

use crate::format::fmt_bytes;
use crate::runtime::UiRuntime;
use crate::state::{AppStore, SettingsSubTab};
use crate::ui::windows;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};
use pianku_app::ToastLevel;
use pianku_core::config::config_path;

pub struct SettingsView {
    store: Entity<AppStore>,
    // Downloader & embedded Hysteria2 inline form
    dl_url_in: Entity<InputState>,
    dl_tok_in: Entity<InputState>,
    dl_proxy_in: Entity<InputState>,
    hy2_srv_in: Entity<InputState>,
    hy2_auth_in: Entity<InputState>,
    hy2_sni_in: Entity<InputState>,
    hy2_insecure: bool,
    dl_synced: bool,
    // Google Drive inline form
    gd_cid_in: Entity<InputState>,
    gd_sec_in: Entity<InputState>,
    gd_folder_in: Entity<InputState>,
    gd_proxy_in: Entity<InputState>,
    gd_synced: bool,
    // FFmpeg inline form
    ff_path_in: Entity<InputState>,
    ff_synced: bool,
    _sub: Subscription,
}

impl SettingsView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = store.read(cx);
        let dl = state.dl_settings.clone();
        let gd = state.gdrive_status.clone();
        let ff = state.ffmpeg_status.clone();

        let dl_url_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("http://127.0.0.1:18889")
                .default_value(dl.server_url.clone())
        });
        let dl_tok_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("远端下载节点 API Token")
                .default_value(dl.api_token.clone())
        });
        let dl_proxy_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("http://127.0.0.1:10809")
                .default_value(dl.hy2_proxy_url.clone())
        });
        let hy2_srv_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("host:port 或 hysteria2://... 分享链接（留空不启用内置）")
                .default_value(dl.hy2_server.clone())
        });
        let hy2_auth_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Hysteria2 认证密码（分享链接已含密码可留空）")
                .default_value(dl.hy2_auth.clone())
        });
        let hy2_sni_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("可选 TLS SNI（留空默认同服务器域名）")
                .default_value(dl.hy2_sni.clone())
        });

        let gd_cid_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("OAuth Client ID")
                .default_value(gd.as_ref().map(|g| g.client_id.clone()).unwrap_or_default())
        });
        let gd_sec_in = cx.new(|cx| {
            InputState::new(window, cx).placeholder("OAuth Client Secret（留空保持已有密钥）")
        });
        let gd_folder_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("云端根目录名，如 PianKu")
                .default_value(
                    gd.as_ref()
                        .map(|g| g.root_folder.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "PianKu".into()),
                )
        });
        let gd_proxy_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("代理 URL（可选）")
                .default_value(gd.as_ref().map(|g| g.proxy_url.clone()).unwrap_or_default())
        });

        let ff_path_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("ffmpeg.exe 完整路径或目录（留空则自动检测）")
                .default_value(
                    ff.as_ref()
                        .map(|f| f.configured_path.clone())
                        .unwrap_or_default(),
                )
        });

        let sub = cx.observe(&store, |_, _, cx| cx.notify());

        Self {
            store,
            dl_url_in,
            dl_tok_in,
            dl_proxy_in,
            hy2_srv_in,
            hy2_auth_in,
            hy2_sni_in,
            hy2_insecure: dl.hy2_insecure,
            dl_synced: !dl.hy2_server.is_empty() || !dl.api_token.is_empty(),
            gd_cid_in,
            gd_sec_in,
            gd_folder_in,
            gd_proxy_in,
            gd_synced: gd.is_some(),
            ff_path_in,
            ff_synced: ff.is_some(),
            _sub: sub,
        }
    }

    fn sync_from_store_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.store.read(cx);
        let dl = state.dl_settings.clone();
        let gd = state.gdrive_status.clone();
        let ff = state.ffmpeg_status.clone();

        if !self.dl_synced
            && (!dl.hy2_server.is_empty()
                || !dl.api_token.is_empty()
                || dl.server_url != "http://127.0.0.1:18888")
        {
            self.dl_synced = true;
            self.hy2_insecure = dl.hy2_insecure;
            self.dl_url_in
                .update(cx, |s, cx| s.set_value(dl.server_url, window, cx));
            self.dl_tok_in
                .update(cx, |s, cx| s.set_value(dl.api_token, window, cx));
            self.dl_proxy_in
                .update(cx, |s, cx| s.set_value(dl.hy2_proxy_url, window, cx));
            self.hy2_srv_in
                .update(cx, |s, cx| s.set_value(dl.hy2_server, window, cx));
            self.hy2_auth_in
                .update(cx, |s, cx| s.set_value(dl.hy2_auth, window, cx));
            self.hy2_sni_in
                .update(cx, |s, cx| s.set_value(dl.hy2_sni, window, cx));
        }
        if !self.gd_synced
            && let Some(g) = gd
        {
            self.gd_synced = true;
            self.gd_cid_in
                .update(cx, |s, cx| s.set_value(g.client_id, window, cx));
            let folder = if g.root_folder.is_empty() {
                "PianKu".to_string()
            } else {
                g.root_folder
            };
            self.gd_folder_in
                .update(cx, |s, cx| s.set_value(folder, window, cx));
            self.gd_proxy_in
                .update(cx, |s, cx| s.set_value(g.proxy_url, window, cx));
        }
        if !self.ff_synced
            && let Some(f) = ff
        {
            self.ff_synced = true;
            self.ff_path_in
                .update(cx, |s, cx| s.set_value(f.configured_path, window, cx));
        }
    }

    fn card(&self, cx: &Context<Self>) -> gpui_kit::Div {
        let theme = cx.theme();
        v_flex()
            .p_4()
            .gap_3()
            .rounded(px(10.0))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
    }

    fn field(&self, label: &str, input: &Entity<InputState>, cx: &Context<Self>) -> gpui_kit::Div {
        let theme = cx.theme();
        v_flex()
            .flex_1()
            .min_w(px(220.0))
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(label.to_string()),
            )
            .child(Input::new(input).small())
    }

    fn render_library_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx);
        let theme = cx.theme();
        let snap = state.snapshot.as_ref();
        let root_text = snap
            .and_then(|s| s.library_root.clone())
            .unwrap_or_else(|| "尚未挂载片库目录".into());
        let used = snap.map(|s| s.library_used_bytes).unwrap_or(0);
        let disk_total = snap.map(|s| s.disk_total_bytes).unwrap_or(0);
        let disk_free = snap.map(|s| s.disk_free_bytes).unwrap_or(0);
        let disk_used_frac = if disk_total > 0 {
            ((disk_total.saturating_sub(disk_free)) as f64 / disk_total as f64).clamp(0.0, 1.0)
                as f32
        } else {
            0.0
        };

        let st_pick = self.store.clone();
        let st_scan = self.store.clone();
        let st_trash = self.store.clone();
        let trash_count = state.trash_stats.as_ref().map(|t| t.file_count).unwrap_or(0);
        let trash_bytes = state.trash_stats.as_ref().map(|t| t.total_bytes).unwrap_or(0);

        v_flex()
            .gap_4()
            .child(
                self.card(cx)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child("当前片库与硬盘整理"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("set-pick-root")
                                            .ghost()
                                            .xsmall()
                                            .label("切换片库目录")
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_pick.update(cx, |s, cx| s.pick_library_root(cx));
                                            }),
                                    )
                                    .child(
                                        Button::new("set-rescan")
                                            .ghost()
                                            .xsmall()
                                            .label("重新扫描")
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_scan.update(cx, |s, cx| s.refresh_snapshot(cx));
                                            }),
                                    )
                                    .child(
                                        Button::new("set-organize")
                                            .primary()
                                            .xsmall()
                                            .label("按演员整理硬盘目录")
                                            .on_click(|_, _, cx: &mut App| {
                                                windows::open_organize_window(cx);
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(6.0))
                            .bg(theme.background)
                            .text_xs()
                            .child(root_text),
                    )
                    .when(disk_total > 0, |el| {
                        el.child(
                            v_flex()
                                .gap_1()
                                .child(div().text_xs().text_color(theme.muted_foreground).child(
                                    format!(
                                        "片库占用 {} · 磁盘剩余 {} / 总容量 {}",
                                        fmt_bytes(used),
                                        fmt_bytes(disk_free),
                                        fmt_bytes(disk_total)
                                    ),
                                ))
                                .child(
                                    div()
                                        .h(px(6.0))
                                        .w_full()
                                        .rounded(px(999.0))
                                        .bg(theme.muted)
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(disk_used_frac))
                                                .bg(theme.primary),
                                        ),
                                ),
                        )
                    }),
            )
            .child(
                self.card(cx).child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(
                            v_flex()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .child("原片回收站 (.library/trash/)"),
                                )
                                .child(div().text_xs().text_color(theme.muted_foreground).child(
                                    format!(
                                        "当前保留 {trash_count} 个替换下来的原片，共 {}",
                                        if trash_bytes > 0 {
                                            fmt_bytes(trash_bytes)
                                        } else {
                                            "--".to_string()
                                        }
                                    ),
                                )),
                        )
                        .child(
                            Button::new("set-lib-empty-trash")
                                .danger()
                                .xsmall()
                                .disabled(trash_count == 0)
                                .label("清空回收站")
                                .on_click(move |_, _, cx: &mut App| {
                                    st_trash.update(cx, |s, cx| s.empty_trash(cx));
                                }),
                        ),
                ),
            )
            .child(
                self.card(cx)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("本机统一配置文件"),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(6.0))
                            .bg(theme.background)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(config_path().to_string_lossy().to_string()),
                    ),
            )
    }

    fn render_cloud_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let gd = self.store.read(cx).gdrive_status.clone();
        let st_auth = self.store.clone();
        let st_logout = self.store.clone();

        self.card(cx)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("Google Drive OAuth 凭据"),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("gd-save-inline")
                                    .primary()
                                    .xsmall()
                                    .label("保存配置")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let cid =
                                            this.gd_cid_in.read(cx).value().trim().to_string();
                                        let sec_raw =
                                            this.gd_sec_in.read(cx).value().trim().to_string();
                                        let secret = if sec_raw.is_empty() {
                                            None
                                        } else {
                                            Some(sec_raw)
                                        };
                                        let folder =
                                            this.gd_folder_in.read(cx).value().trim().to_string();
                                        let proxy =
                                            this.gd_proxy_in.read(cx).value().trim().to_string();
                                        this.store.update(cx, |s, cx| {
                                            s.save_gdrive_config(cid, secret, folder, proxy, cx);
                                        });
                                    })),
                            )
                            .child(
                                Button::new("gd-do-auth")
                                    .xsmall()
                                    .label("浏览器授权登录")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_auth.update(cx, |s, cx| s.authorize_gdrive(cx));
                                    }),
                            )
                            .when(gd.as_ref().is_some_and(|g| g.authorized), |el| {
                                el.child(
                                    Button::new("gd-do-logout")
                                        .danger()
                                        .xsmall()
                                        .label("退出授权")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_logout.update(cx, |s, cx| s.logout_gdrive(cx));
                                        }),
                                )
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(self.field("OAuth Client ID", &self.gd_cid_in, cx))
                    .child(self.field(
                        "OAuth Client Secret（留空保持已有密钥）",
                        &self.gd_sec_in,
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(self.field("云端根目录名", &self.gd_folder_in, cx))
                    .child(self.field("代理 URL（可选）", &self.gd_proxy_in, cx)),
            )
            .child(match gd {
                None => div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("授权状态：尚未加载云盘状态")
                    .into_any_element(),
                Some(g) => div()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(if g.authorized {
                        theme.success
                    } else {
                        theme.muted_foreground
                    })
                    .child(format!(
                        "授权状态：{} · 密钥：{}",
                        if g.authorized { "✓ 已授权" } else { "未授权" },
                        if g.has_client_secret {
                            "已保存"
                        } else {
                            "未配置"
                        }
                    ))
                    .into_any_element(),
            })
    }

    fn render_downloader_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx);
        let theme = cx.theme();
        let dl_health = state.dl_health.clone();
        let core = UiRuntime::global(cx).core();
        let token = core.push_token();
        let port = core.push_port();

        let st_check = self.store.clone();
        let st_regen = self.store.clone();
        let st_copy = self.store.clone();

        v_flex()
            .gap_4()
            .child(
                self.card(cx)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child("远端 m3u8 下载节点与内置 Hysteria2 隧道"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("dl-cfg-check")
                                            .xsmall()
                                            .label("检查连接")
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_check.update(cx, |s, cx| s.check_dl_health(cx));
                                            }),
                                    )
                                    .child(
                                        Button::new("dl-cfg-save")
                                            .primary()
                                            .xsmall()
                                            .label("保存并应用")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let mut next =
                                                    this.store.read(cx).dl_settings.clone();
                                                next.server_url = this
                                                    .dl_url_in
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                next.api_token = this
                                                    .dl_tok_in
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                next.hy2_proxy_url = this
                                                    .dl_proxy_in
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                next.hy2_server = this
                                                    .hy2_srv_in
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                next.hy2_auth = this
                                                    .hy2_auth_in
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                next.hy2_sni = this
                                                    .hy2_sni_in
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                next.hy2_insecure = this.hy2_insecure;
                                                this.store.update(cx, |s, cx| {
                                                    s.save_dl_settings(next, cx);
                                                });
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(self.field("远端服务 URL", &self.dl_url_in, cx))
                            .child(self.field("API Token", &self.dl_tok_in, cx)),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(self.field(
                                "本地隧道代理 URL（默认 http://127.0.0.1:10809）",
                                &self.dl_proxy_in,
                                cx,
                            ))
                            .child(self.field(
                                "内置 Hysteria2 节点（host:port 或 hysteria2:// 链接）",
                                &self.hy2_srv_in,
                                cx,
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(self.field("内置 Hysteria2 认证密码", &self.hy2_auth_in, cx))
                            .child(self.field("TLS SNI（可选）", &self.hy2_sni_in, cx)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("跳过 TLS 证书校验（自签名证书）"),
                            )
                            .child(
                                Switch::new("hy2-insecure-inline")
                                    .checked(self.hy2_insecure)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.hy2_insecure = *checked;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child({
                        let (msg, col) = match dl_health {
                            None => (
                                "连接状态：未检测（点击右上角「检查连接」）".to_string(),
                                theme.muted_foreground,
                            ),
                            Some(Ok(h)) => (
                                format!(
                                    "连接状态：✓ 在线 v{} · 活跃任务 {} · 可用 {:.1} GB",
                                    h.version, h.active_jobs, h.free_gb
                                ),
                                theme.success,
                            ),
                            Some(Err(e)) => (format!("连接状态：✕ 失败（{e}）"), theme.danger),
                        };
                        div()
                            .pt_1()
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(col)
                            .child(msg)
                    }),
            )
            .child(
                self.card(cx)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(format!("本机油猴推送鉴权（127.0.0.1:{port}）")),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(6.0))
                            .bg(theme.background)
                            .text_xs()
                            .child(token.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("set-copy-tok")
                                    .xsmall()
                                    .label("复制 Token")
                                    .on_click(move |_, _, cx: &mut App| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            token.clone(),
                                        ));
                                        st_copy.update(cx, |s, cx| {
                                            s.toast(ToastLevel::Success, "配对 Token 已复制", cx);
                                        });
                                    }),
                            )
                            .child(
                                Button::new("set-regen-tok")
                                    .danger()
                                    .xsmall()
                                    .label("重新生成配对 Token")
                                    .on_click(move |_, _, cx: &mut App| {
                                        let res =
                                            UiRuntime::global(cx).core().regenerate_push_token();
                                        st_regen.update(cx, |s, cx| match res {
                                            Ok(_) => {
                                                s.toast(
                                                    ToastLevel::Warning,
                                                    "已重新生成配对 Token，请同步更新油猴脚本",
                                                    cx,
                                                );
                                                cx.notify();
                                            }
                                            Err(e) => s.toast(
                                                ToastLevel::Error,
                                                format!("生成失败：{e}"),
                                                cx,
                                            ),
                                        });
                                    }),
                            ),
                    ),
            )
    }

    fn render_ffmpeg_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx);
        let theme = cx.theme();
        let ff = state.ffmpeg_status.clone();
        let trash = state.trash_stats.clone();
        let cpu_only = ff.as_ref().is_some_and(|f| f.cpu_encode_only);

        let st_cpu = self.store.clone();
        let st_ref = self.store.clone();
        let st_trash = self.store.clone();

        v_flex()
            .gap_4()
            .child(
                self.card(cx)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child("FFmpeg 与硬件编码器"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("ff-recheck")
                                            .ghost()
                                            .xsmall()
                                            .label("重新检测")
                                            .on_click(move |_, _, cx: &mut App| {
                                                st_ref.update(cx, |s, cx| {
                                                    s.refresh_ffmpeg_status(cx)
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new("ff-save-path")
                                            .primary()
                                            .xsmall()
                                            .label("保存路径")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let val = this
                                                    .ff_path_in
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                this.store.update(cx, |s, cx| {
                                                    s.set_ffmpeg_path(val, cx);
                                                });
                                            })),
                                    ),
                            ),
                    )
                    .child(self.field(
                        "自定义 FFmpeg 路径（ffmpeg.exe 或所在目录，留空则自动检测）",
                        &self.ff_path_in,
                        cx,
                    ))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("仅使用 CPU (libx264) 编码（关闭 NVENC / QSV / AMF 硬件加速）"),
                            )
                            .child(
                                Switch::new("ff-cpu-sw")
                                    .checked(cpu_only)
                                    .on_click(move |checked: &bool, _, cx: &mut App| {
                                        let v = *checked;
                                        st_cpu.update(cx, |s, cx| s.set_cpu_encode_only(v, cx));
                                    }),
                            ),
                    )
                    .child(match ff {
                        None => div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("正在检测 FFmpeg…")
                            .into_any_element(),
                        Some(st) => v_flex()
                            .gap_1()
                            .text_xs()
                            .child(format!(
                                "状态：{} · 来源：{} · 当前编码器：{}",
                                if st.available {
                                    "✓ 可用"
                                } else {
                                    "✕ 未找到（仅剪辑导出需要，播放与预览已内置）"
                                },
                                st.source,
                                st.encoder
                            ))
                            .when(!st.resolved_ffmpeg.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("可执行文件：{}", st.resolved_ffmpeg)),
                                )
                            })
                            .when(!st.version.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("版本：{}", st.version)),
                                )
                            })
                            .into_any_element(),
                    }),
            )
            .child(
                self.card(cx)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child("剪辑替换回收站 (.library/.trash)"),
                            )
                            .child(
                                Button::new("trash-empty")
                                    .danger()
                                    .xsmall()
                                    .disabled(trash.as_ref().is_none_or(|t| t.file_count == 0))
                                    .label("清空回收站")
                                    .on_click(move |_, _, cx: &mut App| {
                                        st_trash.update(cx, |s, cx| s.empty_trash(cx));
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(match trash {
                                Some(t) => format!(
                                    "当前回收站有 {} 个原片备份，共占用 {}",
                                    t.file_count,
                                    fmt_bytes(t.total_bytes)
                                ),
                                None => "尚未挂载片库".into(),
                            }),
                    ),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_from_store_if_needed(window, cx);
        let sub = self.store.read(cx).settings_tab;
        let theme = cx.theme();

        let tabs = [
            (SettingsSubTab::Library, "片库与整理"),
            (SettingsSubTab::Cloud, "Google Drive"),
            (SettingsSubTab::Downloader, "M3U8 隧道下载"),
            (SettingsSubTab::Ffmpeg, "FFmpeg 剪辑"),
        ];

        v_flex()
            .id("settings-view-scroll")
            .flex_1()
            .w_full()
            .min_w_0()
            .h_full()
            .overflow_y_scrollbar()
            .p_5()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(960.0))
                    .mx_auto()
                    .gap_4()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(theme.foreground)
                                    .child("PianKu 系统设置"),
                            )
                            .child(div().text_xs().text_color(theme.muted_foreground).child(
                                "配置按模块分页管理，所有参数可直接在页面表单修改保存，均随 data/settings.json 便携移动。",
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .pb_2()
                            .border_b_1()
                            .border_color(theme.border)
                            .flex_wrap()
                            .children(tabs.into_iter().map(|(t, lbl)| {
                                let active = sub == t;
                                let st = self.store.clone();
                                Button::new(("set-tab", t as usize))
                                    .small()
                                    .when(active, |b| b.primary())
                                    .when(!active, |b| b.ghost())
                                    .label(lbl)
                                    .on_click(move |_, _, cx: &mut App| {
                                        st.update(cx, |s, cx| s.set_settings_tab(t, cx));
                                    })
                            })),
                    )
                    .child(match sub {
                        SettingsSubTab::Library => self.render_library_tab(cx).into_any_element(),
                        SettingsSubTab::Ffmpeg => self.render_ffmpeg_tab(cx).into_any_element(),
                        SettingsSubTab::Downloader => {
                            self.render_downloader_tab(cx).into_any_element()
                        }
                        SettingsSubTab::Cloud => self.render_cloud_tab(cx).into_any_element(),
                    }),
            )
    }
}
