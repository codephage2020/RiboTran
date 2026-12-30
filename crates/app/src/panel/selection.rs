//! The compact action bar shown beside a text selection.
use super::layout::text_advance;
use super::*;

impl PanelView {
    /// The action bar is the panel in its smallest form: one row that sits beside the
    /// selection, carrying the configured actions and the two things most likely wanted
    /// next — copy and read aloud. It never takes the keyboard, so it stays a passing
    /// layer over the document the user is reading.
    pub(super) fn render_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (actions, copied) = {
            let state = self.model.read(cx);
            if self.bar_generation != state.panel_generation {
                self.bar_generation = state.panel_generation;
                self.bar_scroll.set_offset(Default::default());
            }
            (
                state.settings.actions.clone(),
                state.copy_feedback.is_some(),
            )
        };
        let theme = theme(window.appearance());
        let width = Self::bar_width_for(&actions);
        let trailing = BAR_PADDING + ui::BAR_BUTTON * 2. + BAR_GAP * 2.;
        let divider = width - trailing - BAR_RULE_WIDTH * 0.5;
        let available = width - trailing - BAR_RULE_WIDTH - BAR_GAP - BAR_PADDING;
        let (page_width, pages) = bar_pages(&actions, available);
        let page_count = pages.len();
        let arrow = |next: bool| {
            let (id, icon, hint) = if next {
                ("bar-next", "icons/next.svg", "下一组动作")
            } else {
                ("bar-previous", "icons/previous.svg", "上一组动作")
            };
            TextButton::icon_only(id, icon, hint)
                .variant(TextButtonVariant::Bar)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let at = (-f32::from(this.bar_scroll.offset().x) / page_width).round() as usize;
                    let step = if next { 1 } else { page_count - 1 };
                    this.bar_scroll.scroll_to_item((at + step) % page_count);
                    cx.notify();
                }))
        };
        div()
            .on_children_prepainted(|_, window, cx| {
                crate::settings::accessible::publish(window, cx, false)
            })
            .flex()
            .items_center()
            .gap(px(BAR_GAP))
            // The non-activating bar does not always get a viewport resize event.
            .w(px(width))
            .h(px(BAR_HEIGHT))
            .px(px(BAR_PADDING))
            .bg(glass::tint(&theme))
            .font_family(theme.ui_font.clone())
            .rounded(px(PANEL_RADIUS))
            .overflow_hidden()
            .relative()
            .child(crate::pine::bar(&theme, divider))
            // Whole pages for mouse users, with native horizontal scrolling on a trackpad.
            .when(page_count > 1, |el| el.child(arrow(false)))
            .child(
                div()
                    .id("bar-actions")
                    .w(px(page_width))
                    .flex_shrink_0()
                    .track_scroll(&self.bar_scroll)
                    .flex()
                    .overflow_x_scroll()
                    .children(pages.into_iter().map(|page| {
                        div()
                            .w(px(page_width))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(BAR_GAP))
                            .children(page.iter().map(|action| {
                                let id = action.id.clone();
                                action_button(action)
                                    .variant(TextButtonVariant::Bar)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.model.update(cx, |state, cx| {
                                            state.choose_action_from_bar(id.clone(), cx)
                                        });
                                    }))
                            }))
                    })),
            )
            .when(page_count > 1, |el| el.child(arrow(true)))
            .child(div().flex_shrink_0().w(px(BAR_RULE_WIDTH)))
            .child(
                TextButton::icon_only(
                    "bar-copy",
                    if copied {
                        "icons/check.svg"
                    } else {
                        "icons/copy.svg"
                    },
                    if copied { "已复制" } else { "复制原文" },
                )
                .variant(TextButtonVariant::Bar)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model
                        .update(cx, |state, cx| state.copy_bar_selection(cx));
                })),
            )
            .child(
                TextButton::icon_only("bar-speak", "icons/listen.svg", {
                    let settings = &self.model.read(cx).settings;
                    format!(
                        "朗读原文 · {}",
                        destination(settings, ServiceKind::Tts, &settings.tts_service)
                    )
                })
                .variant(TextButtonVariant::Bar)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model
                        .update(cx, |state, cx| state.speak_bar_selection(cx));
                })),
            )
    }
}

// Keep a user-defined name visible even when it replaces a built-in label.
fn symbolic(action: &TextAction) -> bool {
    matches!(
        (action.id.as_str(), action.name.as_str()),
        (TRANSLATE_ID, "翻译") | (ribotran_core::config::IMPROVE_ID, "改进")
    )
}

pub(super) fn action_button(action: &TextAction) -> TextButton {
    let id = ElementId::Name(action.id.clone().into());
    let icon = action_icon(&action.id);
    if symbolic(action) {
        TextButton::icon_only(id, icon, action.name.clone())
    } else {
        TextButton::new(id, action.name.clone()).icon(icon)
    }
}

pub(super) fn chip_width(action: &TextAction) -> f32 {
    if symbolic(action) {
        ui::BAR_BUTTON
    } else {
        text_advance(&action.name, ui::CAPTION) + 14. + 5. + 16.
    }
}

/// Only reserve the two paging buttons when the chips would overrun the bar.
/// Keep an oversized custom action on its own page so its label can truncate.
fn bar_pages(actions: &[TextAction], available: f32) -> (f32, Vec<&[TextAction]>) {
    let total: f32 = actions.iter().map(|a| chip_width(a) + BAR_GAP).sum();
    if total <= available + BAR_GAP + 0.01 {
        return (available, vec![actions]);
    }
    let width = available - 2. * (ui::COMPACT_HEIGHT + BAR_GAP);
    let mut pages = Vec::new();
    let (mut start, mut used) = (0, 0.);
    for (index, action) in actions.iter().enumerate() {
        let chip = chip_width(action);
        if index > start && used + chip > width {
            pages.push(&actions[start..index]);
            start = index;
            used = 0.;
        }
        used += chip + BAR_GAP;
    }
    pages.push(&actions[start..]);
    if pages.len() == 1 {
        return (available, pages);
    }
    (width, pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_action_bar_hugs_its_controls() {
        let action = |name: &str| {
            let mut action = TextAction::translate();
            action.name = name.to_string();
            action
        };
        let translate = TextAction::translate();
        let improve = TextAction::improve();
        let two = PanelView::bar_width_for(&[translate.clone(), improve.clone()]);
        assert_eq!(
            two,
            BAR_PADDING * 2. + 4. * ui::BAR_BUTTON + 4. * BAR_GAP + BAR_RULE_WIDTH
        );
        assert!((BAR_MIN_WIDTH..180.0).contains(&two), "{two}");
        let custom = action("解释");
        let three = PanelView::bar_width_for(&[translate, improve, custom.clone()]);
        assert_eq!(three, two + chip_width(&custom) + BAR_GAP);
        assert!(!symbolic(&custom));
        let many: Vec<_> = (0..12).map(|_| action("润色并改写")).collect();
        assert_eq!(PanelView::bar_width_for(&many), BAR_MAX_WIDTH);
        assert_eq!(PanelView::min_width_for(&many), PANEL_WIDTH);
    }

    #[test]
    fn overflow_pages_keep_whole_actions_in_order() {
        let mut actions = vec![TextAction::translate(); 11];
        actions[5].name = "a long custom name ".repeat(8);
        let (width, pages) = bar_pages(&actions, 405.);
        assert!(pages.len() > 1);
        assert_eq!(width + (ui::COMPACT_HEIGHT + BAR_GAP) * 2., 405.);
        assert!(
            pages
                .iter()
                .any(|p| p.len() == 1 && p[0].name == actions[5].name)
        );
        for page in &pages {
            let used: f32 = page.iter().map(|a| chip_width(a) + BAR_GAP).sum();
            assert!(page.len() == 1 || used - BAR_GAP <= width);
        }
        assert_eq!(pages.concat(), actions);
        let (width, short) = bar_pages(&actions[..2], 405.);
        assert_eq!(width, 405.);
        assert_eq!(short.len(), 1);
    }
}
