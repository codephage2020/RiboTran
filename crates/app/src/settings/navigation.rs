//! Settings toolbar, window shortcuts and feedback for the active page.
use super::*;

/// Settings' own chord: Command on macOS, Control on Windows. `modifiers.platform` is the
/// Command key, which Windows reports as Win; the global shortcut configuration uses it,
/// the window's keyboard shortcuts do not.
fn primary_modifier(modifiers: gpui::Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        modifiers.platform
    }
    #[cfg(target_os = "windows")]
    {
        modifiers.control
    }
}

fn shortcut_tab(key: &str) -> Option<SettingsTab> {
    let index = key.parse::<usize>().ok()?.checked_sub(1)?;
    SettingsTab::ALL.get(index).copied()
}

fn only_primary_pressed(modifiers: gpui::Modifiers) -> bool {
    primary_modifier(modifiers)
        && modifiers.control != modifiers.platform
        && !modifiers.shift
        && !modifiers.alt
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionShortcut {
    Delete,
    Move(isize),
}

fn action_shortcut(key: &str, modifiers: gpui::Modifiers, editing: bool) -> Option<ActionShortcut> {
    if editing {
        return None;
    }
    let alt_only = modifiers.alt && !modifiers.control && !modifiers.platform && !modifiers.shift;
    match key {
        "backspace" | "delete" if only_primary_pressed(modifiers) => Some(ActionShortcut::Delete),
        "left" if alt_only => Some(ActionShortcut::Move(-1)),
        "right" if alt_only => Some(ActionShortcut::Move(1)),
        _ => None,
    }
}

fn status_label(theme: &Theme, text: &str) -> gpui::Div {
    accessible::description(
        div()
            .relative()
            .text_size(px(ui::CAPTION))
            .text_color(theme.text_secondary)
            .child(text.to_owned()),
        text.to_owned(),
    )
}

pub(super) fn shortcut_text(text: &str) -> String {
    #[cfg(target_os = "macos")]
    {
        text.to_string()
    }
    #[cfg(target_os = "windows")]
    {
        windows_shortcut_text(text)
    }
}

#[cfg(any(test, target_os = "windows"))]
fn windows_shortcut_text(text: &str) -> String {
    let mut label = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '⌘' => label.push_str("Ctrl"),
            '⌥' => label.push_str("Alt"),
            '⇧' => label.push_str("Shift"),
            '⌃' => label.push_str("Win"),
            '⌫' => label.push_str("Backspace"),
            '↵' => label.push_str("Enter"),
            _ => label.push(ch),
        }
        // A standalone modifier in a validation hint has no following key.
        if matches!(ch, '⌘' | '⌥' | '⇧' | '⌃')
            && chars
                .peek()
                .is_some_and(|c| !c.is_whitespace() && *c != '、')
        {
            label.push('+');
        }
    }
    label
}

impl SettingsView {
    pub(super) fn clear_hint(&mut self, cx: &mut Context<Self>) {
        self.credential_attempt = 0;
        if self.hint.take().is_some() {
            cx.notify();
        }
    }

    /// A confirmation such as 「已保存」.
    pub(super) fn say(&mut self, text: impl Into<String>) {
        self.credential_attempt = 0;
        self.hint = Some(Status {
            text: text.into(),
            visible_while_dirty: false,
        });
    }

    pub(super) fn fail(&mut self, text: impl Into<String>) {
        self.keep_hint(text);
    }

    pub(super) fn keep_hint(&mut self, text: impl Into<String>) {
        self.credential_attempt = 0;
        self.hint = Some(Status {
            text: text.into(),
            visible_while_dirty: true,
        });
    }

    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording.is_some() {
            self.record_shortcut(event, window, cx);
        } else if self.handle_shortcut(event, window, cx) {
            cx.stop_propagation();
            window.prevent_default();
        }
    }

    /// The action list shares a page with name, prompt and collection inputs.
    /// Text editing chords must leave the selected action intact.
    fn action_input_focused(&self, window: &Window, cx: &App) -> bool {
        [&self.name_input, &self.prompt_input]
            .into_iter()
            .chain(self.catalog_search_input.get(&ServiceKind::Collection))
            .chain(self.service_inputs.values())
            .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Window shortcuts run after the focused input has handled its own keys.
    fn handle_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.to_ascii_lowercase();
        let modifiers = event.keystroke.modifiers;
        let command = primary_modifier(modifiers);
        let primary_only = only_primary_pressed(modifiers);
        // Tab shortcuts follow the order of the toolbar.
        if primary_only && let Some(tab) = shortcut_tab(&key) {
            window.focus(&self.focus_handle);
            self.select_tab(tab, cx);
            return true;
        }
        if self
            .tab
            .waits_for_credentials(self.model.read(cx).credentials)
        {
            return false;
        }
        if key == "tab" && !command && !modifiers.control && !modifiers.alt {
            if modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            return true;
        }
        if primary_only && key == "s" {
            self.save_tab(window, cx);
            return true;
        }
        if primary_only
            && key == "enter"
            && matches!(self.tab, SettingsTab::Actions | SettingsTab::OpenService)
        {
            if self.tab == SettingsTab::OpenService {
                self.run_endpoint_test(cx);
            } else {
                self.run_preview(cx);
            }
            return true;
        }
        if primary_only && key == "z" && self.can_undo_action(cx) {
            self.undo_action(cx);
            return true;
        }
        if self.tab == SettingsTab::Actions
            && (primary_only || modifiers.alt)
            && let Some(command) =
                action_shortcut(&key, modifiers, self.action_input_focused(window, cx))
        {
            match command {
                ActionShortcut::Delete => self.delete_action(cx),
                ActionShortcut::Move(delta) => self.move_action(delta, cx),
            }
            return true;
        }
        if key == "escape" {
            if self.tab == SettingsTab::OpenService {
                if self.open_test.is_some() || self.service_check.is_some() {
                    self.clear_open_test();
                    cx.notify();
                    return true;
                }
                if self.open_section != open_service::OpenSection::Overview
                    && !self.is_open_service_dirty(cx)
                {
                    self.select_open_section(open_service::OpenSection::Overview, cx);
                    return true;
                }
            }
            if self.tab == SettingsTab::Actions
                && !self.action_dirty(cx)
                && self.preview.as_ref().is_some_and(PreviewRecord::is_running)
            {
                self.stop_preview(cx);
                return true;
            }
            if !self.dirty_forms(cx).is_empty() {
                self.discard_forms(cx);
                return true;
            }
        }
        false
    }

    /// The line a page shows while nothing is unsaved and nothing just happened. The model
    /// service speaks only while its own form is open; another engine's row is not its
    /// business.
    fn page_status(&self, cx: &App) -> Option<String> {
        match self.tab {
            SettingsTab::Translate if self.model_is_open() => self.model_status(cx),
            SettingsTab::Triggers => {
                permission_guide(self.permissions, self.permission_request).map(str::to_owned)
            }
            _ => None,
        }
    }

    pub(super) fn navigation(
        &self,
        t: &Theme,
        controls: gpui::Div,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let selected = self.tab;
        let lens_theme = t.clone();
        let width = 48.;
        let height = 44.;
        let gap = 2.;
        let tabs = div()
            .relative()
            .flex()
            .gap(px(gap))
            .child(Animated::position(
                "settings-lens",
                f32::from(selected.index()) * (width + gap),
                SWITCH,
                move |x| {
                    glass::raised(&lens_theme, height * 0.5)
                        .absolute()
                        .top_0()
                        .left(px(x))
                        .w(px(width))
                        .h(px(height))
                        .into_any_element()
                },
            ))
            .children(SettingsTab::ALL.map(|tab| {
                let active = tab == selected;
                let ink = if active {
                    t.accent_text
                } else {
                    t.text_secondary
                };
                div()
                    .id(gpui::ElementId::Name(
                        format!("settings-tab-{}", tab.key()).into(),
                    ))
                    .w(px(width))
                    .h(px(height))
                    .flex_shrink_0()
                    .rounded_full()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .items_center()
                    .justify_center()
                    .tab_index(0)
                    .focus(|s| s.border_2().border_color(t.accent))
                    .tooltip(tooltip(format!(
                        "{}  {}{}",
                        tab.title(),
                        ui::PRIMARY_MOD,
                        tab.index() + 1
                    )))
                    .cursor_pointer()
                    .when(!active, |el| el.hover(|s| s.bg(t.surface_dim)))
                    .active(|s| s.opacity(ui::PRESS))
                    .map(|el| {
                        accessible::button(
                            el,
                            format!(
                                "{}设置{}",
                                tab.title(),
                                if active { "，已选中" } else { "" }
                            ),
                            cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus_handle);
                                this.select_tab(tab, cx);
                            }),
                        )
                    })
                    .child(glyph(tab.icon(), 16., ink))
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_color(ink)
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .child(tab.title()),
                    )
            }));
        // Equal drag regions keep the tabs centered even as the page title changes.
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(px(56.))
            .child(
                div().flex().flex_1().h_full().child(
                    glass::drag_region()
                        .pl(px(if cfg!(target_os = "macos") { 90. } else { 20. }))
                        .child(
                            div()
                                .whitespace_nowrap()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(17.))
                                .child(selected.title()),
                        ),
                ),
            )
            .child(glass::rail(t).flex_shrink_0().child(tabs))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .h_full()
                    .items_center()
                    .child(glass::drag_region())
                    .child(controls.mr(px(16.))),
            )
    }

    fn page_credential_issue(&self, cx: &App) -> Option<keychain::KeychainError> {
        let state = self.model.read(cx);
        let issues = &state.credential_issues;
        let selected = |kind| {
            self.selected_services
                .get(&kind)
                .and_then(|id| issues.for_service(kind, id))
        };
        match self.tab {
            SettingsTab::Translate if self.translation_section == TranslationSection::Glossary => {
                None
            }
            SettingsTab::Translate
                if self.translation_section == TranslationSection::Recognition =>
            {
                selected(ServiceKind::Recognize)
            }
            SettingsTab::Translate => selected(ServiceKind::Translate),
            SettingsTab::Speech => selected(ServiceKind::Tts),
            SettingsTab::Actions => selected(ServiceKind::Collection).or_else(|| {
                let engine = crate::writing::resolve(&state.settings, true, false);
                issues
                    .model
                    .filter(|_| engine == Some(WritingService::Model))
            }),
            SettingsTab::OpenService if state.settings.server_auth_required => issues.token,
            _ => None,
        }
    }

    fn retry_page_credentials(&mut self, cx: &mut Context<Self>) {
        if self.model.read(cx).credentials != CredentialAccess::Denied {
            return;
        }
        self.credential_attempt += 1;
        self.hint = None;
        self.model
            .update(cx, |state, cx| state.retry_credentials(cx));
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    pub(super) fn open_keychain_button(&self, cx: &Context<Self>) -> TextButton {
        TextButton::new("open-keychain", "打开钥匙串")
            .keyboard()
            .on_click(cx.listener(|_, _, _, cx| {
                // Only open Apple's utility. Never lock the login keychain,
                // change its access rules, or ask for a password in our UI.
                let task = cx.background_executor().spawn(async {
                    std::process::Command::new("/usr/bin/open")
                        .args(["-b", "com.apple.keychainaccess"])
                        .status()
                });
                cx.spawn(async move |view, cx: &mut AsyncApp| {
                    if !task.await.is_ok_and(|status| status.success()) {
                        let _ = view.update(cx, |view, cx| {
                            view.fail("请用聚焦搜索打开「钥匙串访问」。");
                            cx.notify();
                        });
                    }
                })
                .detach();
            }))
    }

    /// Keep the form at a stable height while editing. Short confirmations and
    /// actions share the title bar. Longer guidance and errors get their own line.
    pub(super) fn page_feedback(
        &self,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> (gpui::Div, Option<gpui::AnyElement>) {
        let dirty = self.dirty_forms(cx);
        let unsaved = !dirty.is_empty();
        let recording = self.recording.is_some();
        let model_open = self.model_is_open();
        let model_dirty = dirty.contains(&Form::Model);
        let checking = model_open && self.model.read(cx).check_running;
        let mut message = bar_message(self.hint.as_ref(), unsaved, recording, self.page_status(cx));
        if model_open && model_dirty && self.model_changed_externally(cx) {
            message = Some(model::MODEL_CONFLICT.to_owned());
        }
        let mut controls = div().flex().items_center().gap_1().min_w(px(0.));
        // At 640 pt the right-hand slot is 151 pt wide. Keep the secondary
        // Keychain action with its explanation so the retry label stays visible.
        #[cfg(target_os = "macos")]
        let mut keychain_action = None;
        #[cfg(target_os = "windows")]
        let keychain_action: Option<TextButton> = None;

        if recording {
            controls = controls.child(
                TextButton::new("cancel-recording", "取消")
                    .accessible_label("取消录制 Esc")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_recording(cx))),
            );
        } else if unsaved {
            controls = controls
                .child(
                    TextButton::new("discard-forms", "放弃")
                        .accessible_label("放弃修改 Esc")
                        .keyboard()
                        .on_click(cx.listener(|this, _, _, cx| this.discard_forms(cx))),
                )
                .child(
                    TextButton::new("save-tab", "保存")
                        .accessible_label(format!("保存 {}S", ui::PRIMARY_MOD))
                        .keyboard()
                        .icon("icons/check.svg")
                        .variant(TextButtonVariant::Primary)
                        .disabled(model_dirty && self.model.read(cx).check_running)
                        .on_click(cx.listener(|this, _, window, cx| this.save_tab(window, cx))),
                );
        } else if let Some(error) = self.page_credential_issue(cx) {
            let title = if self.tab == SettingsTab::OpenService {
                "访问令牌"
            } else {
                "密钥"
            };
            if self.model.read(cx).credentials == CredentialAccess::Pending {
                controls = controls
                    .child(crate::pine::activity("retrying-keychain", theme.dark))
                    .child(CREDENTIAL_WAIT);
                message = None;
            } else {
                let prefix = if self.credential_attempt == 0 {
                    format!("{title}读取失败")
                } else {
                    format!("第 {} 次重试失败", self.credential_attempt)
                };
                if self
                    .hint
                    .as_ref()
                    .is_none_or(|hint| !hint.visible_while_dirty)
                {
                    message = Some(format!("{prefix} · {}", error.guidance()));
                }
                #[cfg(target_os = "macos")]
                if error.can_open_keychain() {
                    keychain_action = Some(self.open_keychain_button(cx));
                }
                controls = controls.child(
                    TextButton::new("retry-keychain", format!("重试读取{title}"))
                        .icon("icons/retry.svg")
                        .keyboard()
                        .on_click(cx.listener(|this, _, _, cx| this.retry_page_credentials(cx))),
                );
            }
        } else if self.credential_attempt > 0 && !checking {
            let feedback = if self.tab == SettingsTab::OpenService {
                if self.model.read(cx).server_token.is_empty() {
                    "尚未保存访问令牌"
                } else {
                    "已读取访问令牌"
                }
            } else if model_open && self.model.read(cx).api_key.is_empty() {
                "尚未保存模型密钥"
            } else {
                "已恢复密钥访问"
            };
            controls = controls.child(status_label(theme, feedback));
            message = None;
        } else if self.can_undo_action(cx) {
            controls = controls.child(
                TextButton::new("undo", shortcut_text("撤销 ⌘Z"))
                    .keyboard()
                    .on_click(cx.listener(|this, _, _, cx| this.undo_action(cx))),
            );
        } else if checking {
            controls = controls
                .child(crate::pine::activity("model-check-wait", theme.dark))
                .child(status_label(theme, "检查中"));
            if self.hint.is_none() {
                message = None;
            }
        } else if self
            .hint
            .as_ref()
            .is_none_or(|hint| !hint.visible_while_dirty)
            && message
                .as_ref()
                .is_some_and(|text| text.chars().count() <= 12)
            && let Some(text) = message.take()
        {
            controls = controls.child(fade_in(
                status_label(theme, &text),
                gpui::ElementId::Name(format!("confirmation-{text}").into()),
                FADE,
            ));
        }
        let footer = message.map(|text| {
            let id = gpui::ElementId::Name(format!("bar-message-{text}").into());
            fade_in(
                glass::pane(theme)
                    .flex_shrink_0()
                    .mx(px(16.))
                    .mb(px(10.))
                    .px(px(12.))
                    .py(px(if keychain_action.is_some() { 2. } else { 7. }))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(glyph("icons/info.svg", 15., theme.text_secondary))
                    .map(|el| accessible::description(el, text.clone()))
                    .child(
                        div()
                            .id("settings-message")
                            .flex_1()
                            .min_w(px(0.))
                            .max_h(px(54.))
                            .overflow_y_scroll()
                            .text_size(px(ui::CAPTION))
                            .line_height(px(ui::CAPTION_LINE))
                            .text_color(theme.text_secondary)
                            .child(text),
                    )
                    .children(keychain_action),
                id,
                FADE,
            )
        });
        (controls, footer)
    }
}

/// Keep errors visible during editing. Short confirmations share the title bar
/// with the controls, and a clean page may fall back to its own status line.
fn bar_message(
    hint: Option<&Status>,
    unsaved: bool,
    recording: bool,
    page_status: Option<String>,
) -> Option<String> {
    match hint {
        Some(hint) if hint.visible_while_dirty || !unsaved => Some(hint.text.clone()),
        _ if unsaved || recording => None,
        _ => page_status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_shortcuts_follow_the_titles_in_the_toolbar() {
        for (index, tab) in SettingsTab::ALL.into_iter().enumerate() {
            assert_eq!(shortcut_tab(&(index + 1).to_string()), Some(tab));
        }
        assert_eq!(shortcut_tab("4").map(SettingsTab::title), Some("开放服务"));
        for key in ["0", "7", "s", "enter"] {
            assert_eq!(shortcut_tab(key), None);
        }
    }

    #[test]
    fn windows_shortcut_hints_distinguish_modifier_names_from_chords() {
        assert_eq!(
            windows_shortcut_text("请加上 ⌘、⌥ 或 ⌃"),
            "请加上 Ctrl、Alt 或 Win"
        );
        assert_eq!(
            windows_shortcut_text("⇧ 已用于整窗翻译"),
            "Shift 已用于整窗翻译"
        );
        assert_eq!(
            windows_shortcut_text("⌫ 不设置 · Esc 取消"),
            "Backspace 不设置 · Esc 取消"
        );
        assert_eq!(
            windows_shortcut_text("撤销 ⌘Z · ⌥← ⌥→"),
            "撤销 Ctrl+Z · Alt+← Alt+→"
        );
    }

    #[test]
    fn settings_chords_use_the_platform_primary_modifier() {
        let platform = gpui::Modifiers {
            platform: true,
            ..Default::default()
        };
        let control = gpui::Modifiers {
            control: true,
            ..Default::default()
        };
        assert!(!only_primary_pressed(gpui::Modifiers {
            control: true,
            ..platform
        }));
        assert!(!only_primary_pressed(gpui::Modifiers {
            shift: true,
            ..control
        }));
        assert!(!only_primary_pressed(gpui::Modifiers {
            alt: true,
            ..platform
        }));
        #[cfg(target_os = "macos")]
        {
            assert!(only_primary_pressed(platform));
            assert!(!only_primary_pressed(control));
        }
        #[cfg(target_os = "windows")]
        {
            assert!(!only_primary_pressed(platform));
            assert!(only_primary_pressed(control));
        }
    }

    #[test]
    fn text_editing_chords_cannot_delete_or_reorder_actions() {
        let primary = gpui::Modifiers {
            platform: cfg!(target_os = "macos"),
            control: cfg!(target_os = "windows"),
            ..Default::default()
        };
        let alt = gpui::Modifiers {
            alt: true,
            ..Default::default()
        };
        for key in ["backspace", "delete"] {
            assert_eq!(
                action_shortcut(key, primary, false),
                Some(ActionShortcut::Delete)
            );
            assert_eq!(action_shortcut(key, primary, true), None);
            assert_eq!(
                action_shortcut(
                    key,
                    gpui::Modifiers {
                        alt: true,
                        ..primary
                    },
                    false
                ),
                None
            );
        }
        for (key, delta) in [("left", -1), ("right", 1)] {
            assert_eq!(
                action_shortcut(key, alt, false),
                Some(ActionShortcut::Move(delta))
            );
            assert_eq!(action_shortcut(key, alt, true), None);
        }
    }

    #[test]
    fn draft_feedback_and_permission_guide_follow_the_current_state() {
        let hint = Status {
            text: "已撤销放弃的修改".into(),
            visible_while_dirty: true,
        };
        assert_eq!(
            bar_message(Some(&hint), true, false, None).as_deref(),
            Some(hint.text.as_str())
        );
        assert!(
            permission_guide((true, false), None)
                .unwrap()
                .contains("重启")
        );
        assert!(
            permission_guide((false, true), None)
                .unwrap()
                .contains("辅助功能")
        );
        assert_eq!(permission_guide((true, true), None), None);
    }

    #[test]
    fn permission_guidance_tracks_the_last_request_and_respects_grants() {
        let ax = Some(Permission::Accessibility);
        let screen = Some(Permission::ScreenRecording);
        assert_eq!(
            permission_guide((false, false), ax),
            permission_guide((false, true), None)
        );
        assert_eq!(
            permission_guide((false, false), screen),
            permission_guide((true, false), None)
        );
        assert!(
            permission_guide((true, false), ax)
                .unwrap()
                .contains("重启")
        );
        assert!(
            permission_guide((false, true), screen)
                .unwrap()
                .contains("辅助功能")
        );
        assert_eq!(permission_guide((true, true), screen), None);
    }

    #[test]
    fn a_saved_message_disappears_once_the_form_is_dirty() {
        let saved = Status {
            text: "已保存".to_string(),
            visible_while_dirty: false,
        };
        let failure = Status {
            text: "端口要是 1–65535 之间的数字".to_string(),
            visible_while_dirty: true,
        };
        assert_eq!(
            bar_message(Some(&saved), false, false, None).as_deref(),
            Some("已保存")
        );
        assert_eq!(bar_message(Some(&saved), true, false, None), None);
        assert_eq!(
            bar_message(Some(&failure), true, false, None).as_deref(),
            Some("端口要是 1–65535 之间的数字")
        );
        assert_eq!(
            bar_message(None, false, false, Some("10:53 检查通过".to_string())).as_deref(),
            Some("10:53 检查通过")
        );
        assert_eq!(bar_message(None, false, true, None), None);
    }
}
