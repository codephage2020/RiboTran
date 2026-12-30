//! Version, updates and links to application settings.
use super::*;
use crate::components::brand;

/// `CFBundleShortVersionString` of the running bundle, or the crate version when the
/// binary is not inside one.
fn bundle_version() -> String {
    // The plist is the single source of truth for a packaged build; a development binary
    // has no bundle, so it reports the crate version instead.
    if let Some(version) = crate::platform::app::bundle_short_version() {
        return version;
    }
    env!("CARGO_PKG_VERSION").to_string()
}

impl SettingsView {
    fn open_feedback(&mut self, cx: &mut Context<Self>) {
        cx.open_url("https://github.com/codephage2020/RiboTran/issues/new");
        cx.notify();
    }

    /// The 关于 page: version, updates, a quick bridge to Open Service, and feedback.
    pub(super) fn about_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use ribotran_core::update::{self, Status};
        let status = self.model.read(cx).update_status.clone();
        let message = match &status {
            Status::Idle => String::new(),
            Status::Checking => "正在检查…".into(),
            Status::Current => "已是最新正式版".into(),
            Status::Available(tag) => format!("可更新至 {tag}"),
            Status::Unpublished => "暂无公开版本，可登录 GitHub 查看发布页".into(),
            Status::Failed => "检查失败，请检查网络后重试".into(),
        };
        let open_summary = match self.model.read(cx).server.as_ref() {
            Some(server) => format!(
                "运行中 · {}{}",
                server.display_url(),
                if settings.server_auth_required {
                    " · 令牌保护"
                } else {
                    ""
                }
            ),
            None if settings.server_enabled => "未在监听，请前往检查端口或令牌".to_string(),
            None => "已关闭 · 开启后供其他应用复用已配置的服务".to_string(),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                glass::pane(theme)
                    .px(px(18.))
                    .py(px(14.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .py(px(4.))
                            .child(brand(58.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(px(ui::PAGE_TITLE))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("RiboTran"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(ui::LABEL))
                                                    .text_color(theme.text_secondary)
                                                    .child(bundle_version()),
                                            ),
                                    )
                                    .when(!message.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .text_size(px(ui::LABEL))
                                                .text_color(theme.text_secondary)
                                                .child(message),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        TextButton::new("check-update", "检查更新")
                                            .variant(TextButtonVariant::Control)
                                            .icon("icons/retry.svg")
                                            .disabled(status == Status::Checking)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.model.update(cx, |state, cx| {
                                                    state.check_updates(cx)
                                                });
                                            })),
                                    )
                                    .child(
                                        TextButton::new(
                                            "release-page",
                                            if matches!(status, Status::Available(_)) {
                                                "下载新版本"
                                            } else {
                                                "发布页"
                                            },
                                        )
                                        .on_click(
                                            move |_, _, cx| {
                                                cx.open_url(&update::releases_url(&status));
                                            },
                                        ),
                                    ),
                            ),
                    )
                    .child(div().h(px(1.)).bg(theme.border))
                    .child(settings_row(
                        theme,
                        "auto-update",
                        "自动检查更新",
                        "启动时和每隔 24 小时访问 GitHub，发现新版本时在菜单中提示。",
                        settings.check_updates,
                        cx.listener(|this, _, _, cx| {
                            let result = this.model.update(cx, |state, cx| {
                                let mut next = state.settings.clone();
                                next.check_updates = !next.check_updates;
                                state.store.save_change(&state.settings, &next)?;
                                state.settings = next;
                                if state.settings.check_updates {
                                    state.check_updates(cx);
                                }
                                cx.notify();
                                Ok::<_, anyhow::Error>(())
                            });
                            if let Err(error) = result {
                                this.fail(format!("无法保存设置：{error}"));
                                cx.notify();
                            }
                        }),
                    )),
            )
            .child(
                glass::pane(theme)
                    .px(px(18.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(ui::ROW_TITLE))
                                            .text_color(theme.text_primary)
                                            .child("开放服务"),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(ui::CAPTION))
                                            .text_color(theme.text_secondary)
                                            .child(open_summary),
                                    ),
                            )
                            .child(
                                TextButton::new("about-open-service", "管理开放服务")
                                    .icon("icons/globe.svg")
                                    .variant(TextButtonVariant::Control)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_open_test();
                                        this.open_section = open_service::OpenSection::Connection;
                                        this.select_tab(SettingsTab::OpenService, cx)
                                    })),
                            ),
                    )
                    .child(div().h(px(1.)).bg(theme.border))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(ui::ROW_TITLE))
                                            .text_color(theme.text_primary)
                                            .child("反馈与建议"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(ui::CAPTION))
                                            .text_color(theme.text_secondary)
                                            .child("报告问题或提出新服务支持需求"),
                                    ),
                            )
                            .child(
                                TextButton::new("feedback", "在 GitHub 提交")
                                    .icon("icons/external.svg")
                                    .variant(TextButtonVariant::Control)
                                    .on_click(cx.listener(|this, _, _, cx| this.open_feedback(cx))),
                            ),
                    ),
            )
            .into_any_element()
    }
}
