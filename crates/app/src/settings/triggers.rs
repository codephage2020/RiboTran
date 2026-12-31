//! Shortcut recording, consent controls and automatic triggers.
use super::*;
use ribotran_core::config::{Shortcut, ShortcutAction, ShortcutModifiers};
use std::str::FromStr;

/// Validation belongs to the key being recorded and clears with that recording.
pub(super) struct ShortcutRecording {
    action: ShortcutAction,
    error: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) enum Permission {
    Accessibility,
    ScreenRecording,
}

// A repeated request may return without another macOS prompt. Keep the next step
// visible for the permission the user actually clicked.
pub(super) fn permission_guide(
    permissions: (bool, bool),
    requested: Option<Permission>,
) -> Option<&'static str> {
    match (permissions, requested) {
        ((true, true), _) => None,
        ((false, true), _) | ((false, false), Some(Permission::Accessibility)) => {
            Some("请在系统设置 → 隐私与安全性 → 辅助功能中开启 RiboTran。")
        }
        ((true, false), _) | ((false, false), Some(Permission::ScreenRecording)) => {
            Some("请在系统设置 → 隐私与安全性 → 屏幕与系统录音中开启 RiboTran，然后重启应用。")
        }
        ((false, false), None) => Some("划词需要辅助功能权限，截图翻译需要屏幕录制权限。"),
    }
}

pub(super) fn read_permissions() -> (bool, bool) {
    (
        crate::platform::permissions::accessibility_trusted(),
        crate::platform::permissions::screen_recording_trusted(),
    )
}

fn shortcut_needs_accessibility(action: ShortcutAction) -> bool {
    matches!(
        action,
        ShortcutAction::ShowPanel
            | ShortcutAction::TranslationLayer
            | ShortcutAction::ImproveSelection
    )
}

fn shortcut_key(key: &str) -> String {
    let key = key.to_ascii_lowercase();
    let mapped = match key.as_str() {
        "enter" => "return",
        "esc" => "escape",
        "del" => "delete",
        other => other,
    };
    mapped.to_string()
}

impl SettingsView {
    /// A grant made in System Settings has no callback. While the window is open, refresh
    /// the two states once a second and redraw only when one of them actually changed.
    pub(super) fn watch_permissions(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                Timer::after(Duration::from_millis(1_000)).await;
                let alive = this
                    .update(cx, |this, cx| {
                        let current = read_permissions();
                        if this.permissions != current {
                            this.permissions = current;
                            this.permission_request = None;
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        })
        .detach();
    }

    fn toggle_local_only(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.local_only;
        let connection_dirty = self.is_open_service_dirty(cx);
        let changed = self
            .model
            .update(cx, |state, cx| state.set_local_only(enabled, cx));
        if changed.is_err() {
            self.fail("本机处理设置保存失败，请检查配置目录权限。");
        } else {
            self.stop_preview(cx);
            self.clear_open_test();
            if !connection_dirty {
                self.load_open_service_form(cx);
            } else if enabled {
                self.restrict_connection_draft();
            }
            self.say(if enabled {
                "已开启仅限本机处理"
            } else {
                "已恢复所选服务"
            });
        }
        cx.notify();
    }

    pub(super) fn record_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(recording) = self.recording.as_mut() else {
            return;
        };
        let action = recording.action;
        cx.stop_propagation();
        window.prevent_default();

        let key = event.keystroke.key.to_ascii_lowercase();
        let modifiers = event.keystroke.modifiers;
        if matches!(
            key.as_str(),
            "shift" | "control" | "alt" | "option" | "cmd" | "command" | "meta" | "platform"
        ) {
            return;
        }
        if key == "escape" {
            self.cancel_recording(cx);
            return;
        }
        if matches!(key.as_str(), "backspace" | "delete")
            && !(modifiers.control || modifiers.alt || modifiers.platform)
        {
            self.set_shortcut(action, None, cx);
            return;
        }
        if !(modifiers.control || modifiers.alt || modifiers.platform) {
            recording.error = Some(shortcut_text("请加上 ⌘、⌥ 或 ⌃"));
            cx.notify();
            return;
        }
        if action == ShortcutAction::TranslationLayer && modifiers.shift {
            recording.error = Some(shortcut_text("⇧ 已用于整窗翻译"));
            cx.notify();
            return;
        }
        let shortcut = Shortcut::new(
            ShortcutModifiers {
                control: modifiers.control,
                option: modifiers.alt,
                shift: modifiers.shift,
                command: modifiers.platform,
            },
            shortcut_key(&key),
        );
        if !services::supports_shortcut(&shortcut) {
            recording.error = Some("请换一个可用的按键".into());
            cx.notify();
            return;
        }
        self.set_shortcut(action, Some(shortcut), cx);
    }

    fn toggle_clipboard_monitor(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.clipboard_monitor;
        if self.save_preference(cx, |next| next.clipboard_monitor = enabled) {
            self.model.update(cx, |state, _| {
                state.clipboard_seen = crate::platform::pasteboard::change_count();
            });
        }
    }

    fn toggle_selection_bar(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.selection_bar;
        if self.save_preference(cx, |next| next.selection_bar = enabled) && !enabled {
            self.model
                .update(cx, |state, cx| state.dismiss_action_bar(cx));
        }
    }

    fn toggle_save_history(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.save_history;
        if self.save_preference(cx, |next| next.save_history = enabled) {
            self.say(if enabled {
                "已开启本机翻译历史"
            } else {
                "已暂停保存翻译历史"
            });
        }
    }

    fn clear_all_history(&mut self, cx: &mut Context<Self>) {
        let store = self.model.read(cx).store.history_store();
        match store.clear(false) {
            Ok(0) => self.say("暂无可清空的历史记录"),
            Ok(n) => self.say(format!("已清空 {n} 条本机历史记录")),
            Err(error) => self.fail(format!("清空历史失败：{error}")),
        }
        cx.notify();
    }

    fn start_recording(&mut self, action: ShortcutAction, cx: &mut Context<Self>) {
        if self.recording.as_ref().is_some_and(|r| r.action == action) {
            self.cancel_recording(cx);
            return;
        }
        self.recording = Some(ShortcutRecording {
            action,
            error: None,
        });
        self.hint = None;
        // Every global shortcut pauses, so the combination being pressed reaches us.
        services::suspend_hotkeys();
        cx.notify();
    }

    pub(super) fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.take().is_none() {
            return;
        }
        self.hint = None;
        services::reregister_hotkeys(&self.model.read(cx).settings.clone());
        cx.notify();
    }

    fn reset_shortcut(&mut self, action: ShortcutAction, cx: &mut Context<Self>) {
        let default = Shortcut::from_str(match action {
            ShortcutAction::ShowPanel => Shortcut::SHOW_DEFAULT,
            ShortcutAction::CaptureText => Shortcut::CAPTURE_DEFAULT,
            ShortcutAction::TranslationLayer => Shortcut::LAYER_DEFAULT,
            ShortcutAction::ImproveSelection => Shortcut::IMPROVE_DEFAULT,
        });
        let Ok(default) = default else {
            return;
        };
        self.set_shortcut(action, Some(default), cx);
    }

    fn set_shortcut(
        &mut self,
        action: ShortcutAction,
        shortcut: Option<Shortcut>,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.model.read(cx).settings.clone();
        settings.set_shortcut(action, shortcut.clone());
        if !settings.has_valid_shortcuts() {
            let conflict = "这个组合已被占用，换一个";
            if let Some(recording) = self.recording.as_mut().filter(|r| r.action == action) {
                recording.error = Some(conflict.into());
            } else {
                self.fail(conflict);
            }
            cx.notify();
            return;
        }
        // Try the combination with the OS before replacing the saved shortcut.
        services::reregister_hotkeys(&settings);
        if shortcut.is_some()
            && let Some(reason) = services::shortcut_issue(action)
        {
            services::reregister_hotkeys(&self.model.read(cx).settings);
            if let Some(recording) = self.recording.as_mut() {
                services::suspend_hotkeys();
                recording.error = Some(reason.into());
            } else {
                self.fail(reason);
            }
            cx.notify();
            return;
        }
        let state = self.model.read(cx);
        if let Err(error) = state.store.save_change(&state.settings, &settings) {
            services::reregister_hotkeys(&self.model.read(cx).settings);
            if self.recording.is_some() {
                services::suspend_hotkeys();
            }
            self.fail(format!("快捷键保存失败，{error}"));
            cx.notify();
            return;
        }
        self.model.update(cx, |state, cx| {
            state.settings = settings.clone();
            cx.notify();
        });
        self.recording = None;
        self.clear_hint(cx);
        cx.notify();
    }

    fn toggle_launch_at_login(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.launch_at_login;
        let mut next = self.model.read(cx).settings.clone();
        next.launch_at_login = enabled;
        let state = self.model.read(cx);
        if let Err(error) = state.store.save_change(&state.settings, &next) {
            self.fail(format!("开机启动保存失败，{error}"));
        } else if let Err(error) = crate::login_item::set_enabled(enabled) {
            let status = if state.store.save_change(&next, &state.settings).is_ok() {
                format!("开机启动设置失败，{error}")
            } else {
                format!("开机启动设置失败，{error}。请检查配置目录权限并重试。")
            };
            self.fail(status);
        } else {
            self.model.update(cx, |state, cx| {
                state.settings = next;
                cx.notify();
            });
            self.clear_hint(cx);
        }
        cx.notify();
    }

    fn grant_accessibility(&mut self, cx: &mut Context<Self>) {
        self.clear_hint(cx);
        self.permission_request = Some(Permission::Accessibility);
        crate::platform::permissions::request_accessibility();
        cx.notify();
    }

    fn grant_screen_recording(&mut self, cx: &mut Context<Self>) {
        self.clear_hint(cx);
        self.permission_request = Some(Permission::ScreenRecording);
        crate::platform::permissions::request_screen_recording();
        cx.notify();
    }

    /// The 触发 page: the four global shortcuts, then when the panel and the bar appear.
    pub(super) fn triggers_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        accessibility: bool,
        screen_recording: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let rows = [
            (
                "显示 RiboTran",
                "用默认动作处理选中文字".to_string(),
                ShortcutAction::ShowPanel,
                Shortcut::SHOW_DEFAULT,
            ),
            (
                "截图翻译",
                crate::state::privacy::capture_destination(settings),
                ShortcutAction::CaptureText,
                Shortcut::CAPTURE_DEFAULT,
            ),
            (
                "原处翻译",
                format!("翻译指针处的段落，加 {} 译整窗", crate::theme::SHIFT_MOD),
                ShortcutAction::TranslationLayer,
                Shortcut::LAYER_DEFAULT,
            ),
            (
                "润色选区",
                "对照改写，确认后替换选区".to_string(),
                ShortcutAction::ImproveSelection,
                Shortcut::IMPROVE_DEFAULT,
            ),
        ];
        let recording = self.recording.as_ref();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                glass::pane(theme)
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(group_title(theme, "全局快捷键"))
                    .child(div().flex().flex_col().children(rows.into_iter().map(
                        |(label, detail, action, default)| {
                            let current = settings.shortcut_for(action).cloned();
                            let value = current
                                .as_ref()
                                .map(crate::panel::shortcut_glyphs)
                                .unwrap_or_else(|| "未设置".to_string());
                            let active = recording.filter(|r| r.action == action);
                            let is_recording = active.is_some();
                            let error = active.and_then(|r| r.error.as_deref()).or_else(|| {
                                (!is_recording && current.is_some())
                                    .then(|| services::shortcut_issue(action))
                                    .flatten()
                            });
                            let can_restore = current
                                .as_ref()
                                .is_none_or(|current| current.configuration_text() != default);
                            let missing_accessibility =
                                !accessibility && shortcut_needs_accessibility(action);
                            let missing_screen_recording =
                                !screen_recording && action == ShortcutAction::CaptureText;
                            let icon = match action {
                                ShortcutAction::ShowPanel => "icons/panel.svg",
                                ShortcutAction::CaptureText => "icons/scan.svg",
                                ShortcutAction::TranslationLayer => "icons/pointer.svg",
                                ShortcutAction::ImproveSelection => "icons/pen.svg",
                            };
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .py(px(3.))
                                .child(glyph(icon, 17., theme.accent_text))
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .min_w(px(0.))
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(94.))
                                                .flex_shrink_0()
                                                .text_size(px(ui::ROW_TITLE))
                                                .text_color(theme.text_primary)
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .text_size(px(ui::CAPTION))
                                                .line_height(px(ui::CAPTION_LINE))
                                                .text_color(if error.is_some() {
                                                    theme.accent_text
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .child(if let Some(error) = error {
                                                    error.to_owned()
                                                } else if is_recording {
                                                    shortcut_text("⌫ 不设置 · Esc 取消")
                                                } else {
                                                    detail
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .when(can_restore, |element| {
                                            element.child(
                                                TextButton::icon_only(
                                                    gpui::ElementId::Name(
                                                        format!("shortcut-reset-{}", action.key())
                                                            .into(),
                                                    ),
                                                    "icons/retry.svg",
                                                    "恢复默认快捷键",
                                                )
                                                .keyboard()
                                                .accessible_label(format!("恢复{label}默认快捷键"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.reset_shortcut(action, cx)
                                                })),
                                            )
                                        })
                                        .when(missing_accessibility, |element| {
                                            element.child(
                                                TextButton::new(
                                                    gpui::ElementId::Name(
                                                        format!(
                                                            "permission-accessibility-{}",
                                                            action.key()
                                                        )
                                                        .into(),
                                                    ),
                                                    "授权辅助功能",
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.grant_accessibility(cx)
                                                })),
                                            )
                                        })
                                        .when(missing_screen_recording, |element| {
                                            element.child(
                                                TextButton::new(
                                                    gpui::ElementId::Name(
                                                        format!(
                                                            "permission-screen-recording-{}",
                                                            action.key()
                                                        )
                                                        .into(),
                                                    ),
                                                    "授权屏幕录制",
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.grant_screen_recording(cx)
                                                })),
                                            )
                                        })
                                        .child(
                                            glass::raised(theme, ui::RADIUS)
                                                .id(gpui::ElementId::Name(
                                                    format!("shortcut-{}", action.key()).into(),
                                                ))
                                                .min_w(px(92.))
                                                .h(px(30.))
                                                .px(px(8.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(ui::INNER_RADIUS))
                                                .when(is_recording, |element| {
                                                    element
                                                        .bg(theme.surface)
                                                        .border_1()
                                                        .border_color(theme.accent)
                                                })
                                                .when(!is_recording, |element| {
                                                    element.hover(|s| s.bg(theme.accent_soft))
                                                })
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if is_recording {
                                                    theme.text_tertiary
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .cursor_pointer()
                                                .tab_index(0)
                                                .focus(|s| s.border_2().border_color(theme.accent))
                                                .map(|el| {
                                                    accessible::button(
                                                        el,
                                                        format!(
                                                            "{label}快捷键，{value}，{}",
                                                            error.unwrap_or("点按修改")
                                                        ),
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.start_recording(action, cx)
                                                        }),
                                                    )
                                                })
                                                .child(if is_recording {
                                                    "按下新组合…".to_string()
                                                } else {
                                                    value
                                                }),
                                        ),
                                )
                        },
                    ))),
            )
            .child(
                glass::pane(theme)
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(group_title(theme, "内容处理与自动触发"))
                    .child(settings_row(
                        theme,
                        "local-only",
                        "仅限本机处理",
                        "暂停外部引擎，关闭局域网和 HTTP 生词本写入。已发出的请求无法撤回。",
                        settings.local_only,
                        cx.listener(|this, _, _, cx| this.toggle_local_only(cx)),
                    ))
                    .child(settings_row(
                        theme,
                        "selection-bar",
                        "划词动作条",
                        "选中文字时在选区旁显示",
                        settings.selection_bar,
                        cx.listener(|this, _, _, cx| this.toggle_selection_bar(cx)),
                    ))
                    .child(settings_row(
                        theme,
                        "clipboard-monitor",
                        "剪贴板翻译",
                        "复制文字后打开翻译面板",
                        settings.clipboard_monitor,
                        cx.listener(|this, _, _, cx| this.toggle_clipboard_monitor(cx)),
                    ))
                    .child({
                        let count = self.model.read(cx).store.history_store().count();
                        let detail = shortcut_text(&if count > 0 {
                            format!("仅保存在本机，按 ⌘Y 回看（已存 {count} 条）")
                        } else {
                            "仅保存在本机，按 ⌘Y 搜索和回看".to_string()
                        });
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_h(px(32.))
                            .child(
                                div()
                                    .id("save-history")
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_h(px(32.))
                                    .rounded(px(ui::INNER_RADIUS))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme.surface_dim))
                                    .tab_index(0)
                                    .focus(|s| s.border_2().border_color(theme.accent))
                                    .map(|el| {
                                        accessible::button(
                                            el,
                                            format!(
                                                "本机翻译历史，{}，{detail}",
                                                if settings.save_history {
                                                    "已开启"
                                                } else {
                                                    "已关闭"
                                                }
                                            ),
                                            cx.listener(|this, _, _, cx| {
                                                this.toggle_save_history(cx)
                                            }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .w(px(123.))
                                            .flex_shrink_0()
                                            .text_size(px(ui::ROW_TITLE))
                                            .text_color(theme.text_primary)
                                            .child("本机翻译历史"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .text_size(px(ui::CAPTION))
                                            .line_height(px(ui::CAPTION_LINE))
                                            .text_color(theme.text_secondary)
                                            .child(detail),
                                    ),
                            )
                            .when(count > 0, |row| {
                                row.child(
                                    TextButton::new("clear-history-settings", "清空")
                                        .icon("icons/delete.svg")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.clear_all_history(cx)
                                            }),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id("save-history-switch")
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.toggle_save_history(cx)),
                                    )
                                    .child(toggle_switch(
                                        theme,
                                        "save-history-toggle",
                                        settings.save_history,
                                    )),
                            )
                    })
                    .child(settings_row(
                        theme,
                        "launch-at-login",
                        "开机启动",
                        "登录时启动 RiboTran",
                        settings.launch_at_login,
                        cx.listener(|this, _, _, cx| this.toggle_launch_at_login(cx)),
                    )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessibility_permission_covers_every_selection_reader() {
        assert!(shortcut_needs_accessibility(ShortcutAction::ShowPanel));
        assert!(shortcut_needs_accessibility(
            ShortcutAction::TranslationLayer
        ));
        assert!(shortcut_needs_accessibility(
            ShortcutAction::ImproveSelection
        ));
        assert!(!shortcut_needs_accessibility(ShortcutAction::CaptureText));
    }
}
