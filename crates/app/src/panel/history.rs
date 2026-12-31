//! Local translation and lookup history browser inside the floating panel.
use super::*;
use ribotran_core::history::HistoryEntry;

impl PanelView {
    pub(super) fn toggle_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_history = !self.show_history;
        self.show_options = false;
        self.foreign_editing = false;
        self.custom_instruction = false;
        self.ai.reply = false;
        self.picker = None;
        self.model.update(cx, |s, cx| s.close_copy_menu(cx));
        if self.show_history {
            self.source_folded = false;
            self.history_search.read(cx).focus(window);
        } else {
            window.focus(&self.focus_handle);
        }
        cx.notify();
    }

    pub(super) fn history_button(&self, cx: &Context<Self>) -> TextButton {
        TextButton::icon_only(
            "toggle-history",
            "icons/brief.svg",
            format!("翻译历史  {PRIMARY_MOD}Y"),
        )
        .selected(self.show_history)
        .on_click(cx.listener(|this, _, window, cx| this.toggle_history(window, cx)))
    }

    fn restore_history_entry(
        &mut self,
        entry: HistoryEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_history = false;
        self.show_options = false;
        self.options = TranslationOptions::default();
        self.editor
            .update(cx, |editor, cx| editor.set_text(entry.source.clone(), cx));
        self.model.update(cx, |state, cx| {
            state.restore_history_entry(&entry, cx);
        });
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub(super) fn render_history_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(window.appearance());
        let query = self.history_search.read(cx).text().to_string();
        let store = self.model.read(cx).store.history_store();
        let save_enabled = self.model.read(cx).settings.save_history;
        let entries = store.query(Some(query.as_str()), None, self.history_pinned_only, 80);
        let total = store.count();
        cx.defer_in(window, move |this, window, cx| {
            this.sync_bounds(None, window, cx)
        });

        #[cfg(target_os = "macos")]
        let native_glass = crate::native_window::translucent_windows();
        #[cfg(not(target_os = "macos"))]
        let native_glass = false;

        div()
            .key_context("Panel")
            .on_children_prepainted(|_, window, cx| {
                crate::settings::accessible::publish(window, cx, false)
            })
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .bg(glass::tint(&theme))
            .font_family(theme.ui_font.clone())
            .text_color(theme.text_primary)
            .rounded(px(PANEL_RADIUS))
            .when(!native_glass, |el| {
                el.border_1()
                    .border_color(theme.surface.alpha(if theme.dark { 0.28 } else { 0.68 }))
            })
            .overflow_hidden()
            .relative()
            .child(glass::horizon(
                &theme,
                if native_glass {
                    PANEL_RADIUS
                } else {
                    PANEL_RADIUS - 1.
                },
            ))
            .on_action(cx.listener(Self::hide_panel))
            .on_action(cx.listener(|this, _: &ToggleHistory, window, cx| {
                this.toggle_history(window, cx);
            }))
            .on_action(cx.listener(Self::open_settings))
            .child(
                div()
                    .pt(px(DRAG_STRIP_HEIGHT + 8.))
                    .px(px(WINDOW_INSET - 6.))
                    .pb(px(10.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                TextButton::icon_only(
                                    "history-back",
                                    "icons/previous.svg",
                                    "返回浮窗  Esc",
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.toggle_history(window, cx);
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .text_size(px(ui::ROW_TITLE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(format!("本机历史（{total}）")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                TextButton::new(
                                    "history-pinned-filter",
                                    if self.history_pinned_only {
                                        "仅看置顶"
                                    } else {
                                        "全部"
                                    },
                                )
                                .icon("icons/bookmark.svg")
                                .selected(self.history_pinned_only)
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.history_pinned_only = !this.history_pinned_only;
                                        cx.notify();
                                    },
                                )),
                            )
                            .when(total > 0, |row| {
                                row.child(
                                    TextButton::icon_only(
                                        "history-clear",
                                        "icons/delete.svg",
                                        "清空未置顶历史",
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            let store = this.model.read(cx).store.history_store();
                                            let _ = store.clear(true);
                                            this.model.update(cx, |s, cx| {
                                                s.set_toast("已清空未置顶历史".into(), cx)
                                            });
                                            cx.notify();
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .child(
                div().px(px(WINDOW_INSET - 6.)).pb(px(10.)).child(
                    glass::well(
                        &theme,
                        ui::INNER_RADIUS,
                        self.history_search
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window),
                    )
                    .px(px(10.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(glyph("icons/search.svg", 14., theme.text_tertiary))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child(self.history_search.clone()),
                    ),
                ),
            )
            .child(
                glass::pane(&theme)
                    .mx(px(FRAME))
                    .mb(px(FRAME))
                    .px(px(12.))
                    .pt(px(10.))
                    .pb(px(14.))
                    .flex_1()
                    .min_h(px(0.))
                    .id("history-scroll")
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(entries.is_empty(), |el| {
                        el.child(
                            div()
                                .py(px(24.))
                                .text_size(px(ui::LABEL))
                                .text_color(theme.text_secondary)
                                .child(if !save_enabled && total == 0 {
                                    "当前未开启历史记录。可在「设置 → 触发」中开启。"
                                } else if !query.trim().is_empty() {
                                    "没有匹配的历史记录。"
                                } else if self.history_pinned_only {
                                    "暂无置顶记录。"
                                } else {
                                    "翻译或查词完成后，记录会保存在本机。"
                                }),
                        )
                    })
                    .children(entries.into_iter().enumerate().map(|(idx, entry)| {
                        let restore_entry = entry.clone();
                        let copy_text = entry.result.clone();
                        let pin_id = entry.id.clone();
                        let del_id = entry.id.clone();
                        let pinned = entry.pinned;
                        let kind_label = history_kind_label(&entry.kind);
                        let meta = if entry.service.is_empty() {
                            kind_label.to_string()
                        } else {
                            format!("{kind_label} · {}", entry.service)
                        };
                        div()
                            .id(gpui::ElementId::Name(format!("history-row-{idx}").into()))
                            .rounded(px(ui::INNER_RADIUS))
                            .px(px(10.))
                            .py(px(8.))
                            .bg(theme.surface.alpha(if pinned { 0.55 } else { 0.30 }))
                            .hover(|s| s.bg(theme.accent_soft))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.restore_history_entry(restore_entry.clone(), window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .truncate()
                                            .text_size(px(ui::LABEL))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_primary)
                                            .child(first_line(&entry.source)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .flex_shrink_0()
                                            .child(
                                                TextButton::icon_only(
                                                    gpui::ElementId::Name(
                                                        format!("history-pin-{idx}").into(),
                                                    ),
                                                    "icons/bookmark.svg",
                                                    if pinned { "取消置顶" } else { "置顶" },
                                                )
                                                .selected(pinned)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let store =
                                                        this.model.read(cx).store.history_store();
                                                    let _ = store.toggle_pin(&pin_id);
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                TextButton::icon_only(
                                                    gpui::ElementId::Name(
                                                        format!("history-copy-{idx}").into(),
                                                    ),
                                                    "icons/copy.svg",
                                                    "复制译文",
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.model.update(cx, |s, cx| {
                                                        s.copy_text(copy_text.clone(), cx);
                                                        s.set_toast("已复制译文".into(), cx);
                                                    });
                                                })),
                                            )
                                            .child(
                                                TextButton::icon_only(
                                                    gpui::ElementId::Name(
                                                        format!("history-del-{idx}").into(),
                                                    ),
                                                    "icons/delete.svg",
                                                    "删除",
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let store =
                                                        this.model.read(cx).store.history_store();
                                                    let _ = store.remove(&del_id);
                                                    cx.notify();
                                                })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family(theme.serif_font.clone())
                                    .text_size(px(14.))
                                    .text_color(theme.text_secondary)
                                    .child(first_line(&entry.result)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.text_tertiary)
                                    .child(meta),
                            )
                    })),
            )
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .right(px(0.))
                    .h(px(DRAG_STRIP_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(36.))
                            .h(px(3.))
                            .rounded(px(1.5))
                            .bg(theme.text_secondary.alpha(0.30)),
                    )
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _, window, cx| {
                            #[cfg(target_os = "macos")]
                            _this
                                .model
                                .update(cx, |state, _| state.selection_panel = None);
                            if let Some(view) = crate::native_window::native_view(window) {
                                crate::native_window::start_dragging(view);
                            }
                            cx.stop_propagation();
                        }),
                    ),
            )
            .into_any_element()
    }
}

fn history_kind_label(kind: &str) -> &str {
    match kind {
        "translate" => "翻译",
        "lookup" => "查词",
        "improve" => "改进",
        "reply" => "回复",
        "rewrite" => "改写",
        "explain" => "解读",
        other => other,
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}
