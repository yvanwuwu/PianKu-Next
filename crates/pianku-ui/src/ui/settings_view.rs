//! Phase 8: Full Tabbed Settings View (Library & Appearance, FFmpeg & Trash, Downloader, Google Drive).

use crate::format::fmt_bytes;
use crate::runtime::UiRuntime;
use crate::state::{AppStore, SettingsSubTab};
use crate::ui::windows;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Styled, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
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
use pianku_core::config::{ClientSettings, config_path};

pub fn render_settings_view(
    store: &Entity<AppStore>,
    _window: &mut Window,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let sub = store.read(cx).settings_tab;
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
                            "配置按模块分页管理，均支持随 .library/ 便携移动，换电脑插盘即用。",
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
                            let st = store.clone();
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
                    SettingsSubTab::Library => render_library_tab(store, cx).into_any_element(),
                    SettingsSubTab::Ffmpeg => render_ffmpeg_tab(store, cx).into_any_element(),
                    SettingsSubTab::Downloader => {
                        render_downloader_tab(store, cx).into_any_element()
                    }
                    SettingsSubTab::Cloud => render_cloud_tab(store, cx).into_any_element(),
                }),
        )
}

fn card(cx: &Context<crate::ui::shell::AppShell>) -> gpui_kit::Div {
    let theme = cx.theme();
    v_flex()
        .p_4()
        .gap_3()
        .rounded(px(10.0))
        .bg(theme.popover)
        .border_1()
        .border_color(theme.border)
}

fn render_library_tab(
    store: &Entity<AppStore>,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let snap = state.snapshot.as_ref();
    let root_text = snap
        .and_then(|s| s.library_root.clone())
        .unwrap_or_else(|| "尚未挂载片库目录".into());
    let used = snap.map(|s| s.library_used_bytes).unwrap_or(0);
    let disk_total = snap.map(|s| s.disk_total_bytes).unwrap_or(0);
    let disk_free = snap.map(|s| s.disk_free_bytes).unwrap_or(0);
    let disk_used_frac = if disk_total > 0 {
        ((disk_total.saturating_sub(disk_free)) as f64 / disk_total as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let st_pick = store.clone();
    let st_scan = store.clone();
    let st_trash = store.clone();
    let trash_count = state.trash_stats.as_ref().map(|t| t.file_count).unwrap_or(0);
    let trash_bytes = state.trash_stats.as_ref().map(|t| t.total_bytes).unwrap_or(0);

    v_flex()
        .gap_4()
        .child(
            card(cx)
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
            card(cx).child(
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
            card(cx)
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

fn render_ffmpeg_tab(
    store: &Entity<AppStore>,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let ff = state.ffmpeg_status.clone();
    let trash = state.trash_stats.clone();
    let cpu_only = ff.as_ref().is_some_and(|f| f.cpu_encode_only);
    let configured_path = ff
        .as_ref()
        .map(|f| f.configured_path.clone())
        .unwrap_or_default();

    let st_cpu = store.clone();
    let st_path = store.clone();
    let st_ref = store.clone();
    let st_trash = store.clone();

    v_flex()
        .gap_4()
        .child(
            card(cx)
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
                                .gap_1p5()
                                .child(
                                    Button::new("ff-edit-path")
                                        .xsmall()
                                        .label("自定义路径")
                                        .on_click(move |_, window, cx: &mut App| {
                                            open_ffmpeg_path_dialog(
                                                configured_path.clone(),
                                                st_path.clone(),
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                                .child(
                                    Button::new("ff-recheck")
                                        .ghost()
                                        .xsmall()
                                        .label("重新检测")
                                        .on_click(move |_, _, cx: &mut App| {
                                            st_ref.update(cx, |s, cx| s.refresh_ffmpeg_status(cx));
                                        }),
                                ),
                        ),
                )
                .child(match ff {
                    None => div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("正在检测 FFmpeg…")
                        .into_any_element(),
                    Some(st) => v_flex()
                        .gap_1p5()
                        .text_xs()
                        .child(format!(
                            "状态：{} · 来源：{} · 当前编码器：{}",
                            if st.available {
                                "✓ 可用"
                            } else {
                                "✕ 未找到"
                            },
                            st.source,
                            st.encoder
                        ))
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!("可执行文件：{}", st.resolved_ffmpeg)),
                        )
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!("版本：{}", st.version)),
                        )
                        .into_any_element(),
                })
                .child(
                    h_flex().child(
                        Button::new("ff-cpu-toggle")
                            .xsmall()
                            .when(cpu_only, |b| b.warning())
                            .when(!cpu_only, |b| b.ghost())
                            .label(if cpu_only {
                                "✓ 已开启：仅使用 CPU (libx264) 编码"
                            } else {
                                "自动检测硬件加速编码（NVENC / QSV / AMF / VideoToolbox）"
                            })
                            .on_click(move |_, _, cx: &mut App| {
                                st_cpu.update(cx, |s, cx| s.set_cpu_encode_only(!cpu_only, cx));
                            }),
                    ),
                ),
        )
        .child(
            card(cx)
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

fn render_downloader_tab(
    store: &Entity<AppStore>,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let state = store.read(cx);
    let theme = cx.theme();
    let cfg = state.dl_settings.clone();
    let core = UiRuntime::global(cx).core();
    let token = core.push_token();
    let port = core.push_port();

    let cfg_for_edit = cfg.clone();
    let st_edit = store.clone();
    let st_regen = store.clone();
    let st_copy = store.clone();

    v_flex()
        .gap_4()
        .child(
            card(cx)
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child("远端 m3u8 下载节点与 Hysteria2 隧道"),
                        )
                        .child(
                            Button::new("dl-cfg-edit")
                                .primary()
                                .xsmall()
                                .label("修改节点与代理")
                                .on_click(move |_, window, cx: &mut App| {
                                    open_dl_settings_dialog(
                                        cfg_for_edit.clone(),
                                        st_edit.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("服务端地址：{}", cfg.server_url))
                        .child(format!("隧道代理地址：{}", cfg.hy2_proxy_url))
                        .child(format!(
                            "内置 Hysteria2 节点：{}",
                            if cfg.hy2_server.trim().is_empty() {
                                "未在设置中配置（自动复用外部代理或读取 hysteria.yaml）".to_string()
                            } else {
                                format!(
                                    "{}{}",
                                    cfg.hy2_server.trim(),
                                    if cfg.hy2_insecure { " (跳过证书校验)" } else { "" }
                                )
                            }
                        ))
                        .child(format!(
                            "API Token：{}",
                            if cfg.api_token.is_empty() {
                                "未配置"
                            } else {
                                "已配置（保存在 data/settings.json）"
                            }
                        )),
                ),
        )
        .child(
            card(cx)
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
                                    cx.write_to_clipboard(ClipboardItem::new_string(token.clone()));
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
                                    let res = UiRuntime::global(cx).core().regenerate_push_token();
                                    st_regen.update(cx, |s, cx| match res {
                                        Ok(_) => {
                                            s.toast(
                                                ToastLevel::Warning,
                                                "已重新生成配对 Token，请同步更新油猴脚本",
                                                cx,
                                            );
                                            cx.notify();
                                        }
                                        Err(e) => {
                                            s.toast(ToastLevel::Error, format!("生成失败：{e}"), cx)
                                        }
                                    });
                                }),
                        ),
                ),
        )
}

fn render_cloud_tab(
    store: &Entity<AppStore>,
    cx: &mut Context<crate::ui::shell::AppShell>,
) -> impl IntoElement {
    let theme = cx.theme();
    let gd = store.read(cx).gdrive_status.clone();
    let st_edit = store.clone();
    let st_auth = store.clone();
    let st_logout = store.clone();
    let gd_for_edit = gd.clone();

    card(cx)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child("Google Drive OAuth 凭据（本机系统钥匙串存储）"),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(
                            Button::new("gd-edit-cfg")
                                .xsmall()
                                .label("配置 OAuth 凭据")
                                .on_click(move |_, window, cx: &mut App| {
                                    open_gdrive_config_dialog(
                                        gd_for_edit.clone(),
                                        st_edit.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                        )
                        .child(
                            Button::new("gd-do-auth")
                                .primary()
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
        .child(match gd {
            None => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("尚未挂载片库或未加载云盘状态")
                .into_any_element(),
            Some(g) => v_flex()
                .gap_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!(
                    "授权状态：{}",
                    if g.authorized {
                        format!("✓ 已授权 ({})", g.account_email)
                    } else {
                        "未授权".into()
                    }
                ))
                .child(format!("云端根目录：{}", g.root_folder))
                .child(format!(
                    "代理设置：{}",
                    if g.proxy_url.is_empty() {
                        "直连"
                    } else {
                        &g.proxy_url
                    }
                ))
                .into_any_element(),
        })
}

fn open_ffmpeg_path_dialog(
    current: String,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let path_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("留空自动查找；或填写 ffmpeg 可执行文件/目录路径")
            .default_value(current)
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let p_c = path_in.clone();
        let st = store.clone();
        dialog
            .title("设置自定义 FFmpeg 路径")
            .child(Input::new(&path_in).small())
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("ff-p-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ff-p-save")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(move |_, w, cx| {
                                let val = p_c.read(cx).value().to_string();
                                st.update(cx, |s, cx| s.set_ffmpeg_path(val, cx));
                                w.close_dialog(cx);
                            }),
                    ),
            )
    });
}

fn open_dl_settings_dialog(
    current: ClientSettings,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let url_in = cx.new(|cx| InputState::new(window, cx).default_value(current.server_url.clone()));
    let tok_in = cx.new(|cx| InputState::new(window, cx).default_value(current.api_token.clone()));
    let proxy_in =
        cx.new(|cx| InputState::new(window, cx).default_value(current.hy2_proxy_url.clone()));
    let hy2_srv_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("host:port 或 hysteria2://... 链接（留空则不启用内置）")
            .default_value(current.hy2_server.clone())
    });
    let hy2_auth_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("认证密码（分享链接已含密码可留空）")
            .default_value(current.hy2_auth.clone())
    });
    let hy2_sni_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("可选 TLS SNI（留空默认同服务器域名）")
            .default_value(current.hy2_sni.clone())
    });
    let hy2_insecure_state = std::rc::Rc::new(std::cell::Cell::new(current.hy2_insecure));

    window.open_dialog(cx, move |dialog, _, _| {
        let u_c = url_in.clone();
        let t_c = tok_in.clone();
        let p_c = proxy_in.clone();
        let hs_c = hy2_srv_in.clone();
        let ha_c = hy2_auth_in.clone();
        let hsni_c = hy2_sni_in.clone();
        let hins_c = hy2_insecure_state.clone();
        let hins_toggle = hy2_insecure_state.clone();
        let cur_insecure = hy2_insecure_state.get();
        let base_cfg = current.clone();
        let st = store.clone();
        dialog
            .title("配置远端 m3u8 下载服务与内置 Hysteria2")
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_xs().child("远端服务 URL"))
                    .child(Input::new(&url_in).small())
                    .child(div().text_xs().child("API Token"))
                    .child(Input::new(&tok_in).small())
                    .child(div().text_xs().child("本地隧道代理 URL（默认 http://127.0.0.1:10809）"))
                    .child(Input::new(&proxy_in).small())
                    .child(div().text_xs().pt_1().child("内置 Hysteria2 节点（支持 host:port 或 hysteria2:// 分享链接）"))
                    .child(Input::new(&hy2_srv_in).small())
                    .child(div().text_xs().child("内置 Hysteria2 认证密码"))
                    .child(Input::new(&hy2_auth_in).small())
                    .child(div().text_xs().child("TLS SNI（可选）"))
                    .child(Input::new(&hy2_sni_in).small())
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .child(div().text_xs().child("跳过 TLS 证书校验（自签名证书）"))
                            .child(
                                Switch::new("hy2-insecure-sw")
                                    .checked(cur_insecure)
                                    .on_click(move |checked, _, _| {
                                        hins_toggle.set(*checked);
                                    }),
                            ),
                    ),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("dl-s-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("dl-s-save")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(move |_, w, cx| {
                                let mut next = base_cfg.clone();
                                next.server_url = u_c.read(cx).value().trim().to_string();
                                next.api_token = t_c.read(cx).value().trim().to_string();
                                next.hy2_proxy_url = p_c.read(cx).value().trim().to_string();
                                next.hy2_server = hs_c.read(cx).value().trim().to_string();
                                next.hy2_auth = ha_c.read(cx).value().trim().to_string();
                                next.hy2_sni = hsni_c.read(cx).value().trim().to_string();
                                next.hy2_insecure = hins_c.get();
                                st.update(cx, |s, cx| s.save_dl_settings(next, cx));
                                w.close_dialog(cx);
                            }),
                    ),
            )
    });
}

fn open_gdrive_config_dialog(
    current: Option<pianku_core::gdrive::GDriveStatus>,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let cid_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("OAuth Client ID")
            .default_value(
                current
                    .as_ref()
                    .map(|g| g.client_id.clone())
                    .unwrap_or_default(),
            )
    });
    let sec_in = cx.new(|cx| {
        InputState::new(window, cx).placeholder("OAuth Client Secret（留空保持已有密钥）")
    });
    let folder_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("云端根目录名，如 PianKu")
            .default_value(
                current
                    .as_ref()
                    .map(|g| g.root_folder.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "PianKu".into()),
            )
    });
    let proxy_in = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("代理 URL（可选）")
            .default_value(
                current
                    .as_ref()
                    .map(|g| g.proxy_url.clone())
                    .unwrap_or_default(),
            )
    });

    window.open_dialog(cx, move |dialog, _, _| {
        let c1 = cid_in.clone();
        let c2 = sec_in.clone();
        let c3 = folder_in.clone();
        let c4 = proxy_in.clone();
        let st = store.clone();
        dialog
            .title("配置 Google Drive OAuth")
            .child(
                v_flex()
                    .gap_2()
                    .child(Input::new(&cid_in).small())
                    .child(Input::new(&sec_in).small())
                    .child(Input::new(&folder_in).small())
                    .child(Input::new(&proxy_in).small()),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("gd-c-cancel")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("gd-c-save")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(move |_, w, cx| {
                                let secret_raw = c2.read(cx).value().trim().to_string();
                                let secret = if secret_raw.is_empty() {
                                    None
                                } else {
                                    Some(secret_raw)
                                };
                                st.update(cx, |s, cx| {
                                    s.save_gdrive_config(
                                        c1.read(cx).value().trim().to_string(),
                                        secret,
                                        c3.read(cx).value().trim().to_string(),
                                        c4.read(cx).value().trim().to_string(),
                                        cx,
                                    );
                                });
                                w.close_dialog(cx);
                            }),
                    ),
            )
    });
}
