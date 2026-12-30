//! Controls shared by the settings, translation and document windows.
use gpui::{
    App, ClickEvent, Context, ElementId, FontWeight, IntoElement, ParentElement, Render,
    RenderOnce, SharedString, Styled, Window, div, img, prelude::*, px, svg,
};
use std::rc::Rc;

use crate::glass;
use crate::motion::{Animated, SWITCH};
use crate::theme::{self as ui, Theme, theme};

pub fn brand(size: f32) -> impl IntoElement {
    img(crate::assets::BRAND).size(px(size)).flex_shrink_0()
}

pub fn glyph(path: &'static str, size: f32, ink: gpui::Hsla) -> impl IntoElement {
    svg()
        .path(path)
        .size(px(size))
        .flex_shrink_0()
        .text_color(ink)
}

pub fn action_icon(id: &str) -> &'static str {
    match id {
        ribotran_core::config::TRANSLATE_ID => "icons/translate.svg",
        ribotran_core::config::IMPROVE_ID => "icons/pen.svg",
        _ => "icons/model.svg",
    }
}

/// A selected row is the current inspection target. A service's checkmark
/// remains independent so visiting a different row never implies activation.
pub fn selection(id: ElementId, selected: bool, t: &Theme, radius: f32) -> Animated {
    let t = t.clone();
    Animated::new(id, selected, SWITCH, move |v| {
        if v == 0. {
            return div().absolute().into_any_element();
        }
        glass::raised(&t, radius)
            .absolute()
            .inset_0()
            .opacity(v)
            .into_any_element()
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextButtonVariant {
    #[default]
    Plain,
    Segment,
    Bar,
    Control,
    Primary,
}

pub(crate) type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Both icon-only and labelled controls use the same hover, disable and focus
/// rules. Every icon-only control carries a description for its tooltip.
#[derive(IntoElement)]
pub struct TextButton {
    id: ElementId,
    label: SharedString,
    icon: Option<&'static str>,
    hint: Option<SharedString>,
    variant: TextButtonVariant,
    selected: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
    keyboard: bool,
    accessible_label: Option<String>,
}

impl TextButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            hint: None,
            variant: TextButtonVariant::default(),
            selected: false,
            disabled: false,
            on_click: None,
            keyboard: false,
            accessible_label: None,
        }
    }

    pub fn icon_only(
        id: impl Into<ElementId>,
        path: &'static str,
        hint: impl Into<SharedString>,
    ) -> Self {
        let mut button = Self::new(id, "").icon(path);
        button.hint = Some(hint.into());
        button
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn variant(mut self, variant: TextButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// GPUI dispatches Enter and Space to the focused click listener.
    /// Opt in on views where Tab moves focus between controls.
    pub fn keyboard(mut self) -> Self {
        self.keyboard = true;
        self
    }

    pub fn accessible_label(mut self, label: impl Into<String>) -> Self {
        self.accessible_label = Some(label.into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

struct ButtonHint(SharedString);

pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| ButtonHint(text.clone())).into()
}

impl Render for ButtonHint {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(window.appearance());
        glass::raised(&t, ui::INNER_RADIUS)
            .bg(t.paper)
            .font_family(t.ui_font)
            .text_size(px(ui::CAPTION))
            .text_color(t.text_primary)
            .px(px(10.))
            .py(px(5.))
            .child(self.0.clone())
    }
}

impl RenderOnce for TextButton {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        use TextButtonVariant::*;
        let Self {
            id,
            label,
            icon,
            hint,
            variant,
            selected,
            disabled,
            keyboard,
            accessible_label,
            on_click,
        } = self;
        let t = theme(window.appearance());
        let primary = variant == Primary && !disabled;
        let segment = variant == Segment;
        let icon_only = icon.is_some() && label.is_empty();
        let large = matches!(variant, Control | Primary);
        let height = if icon_only && variant == Bar {
            ui::BAR_BUTTON
        } else if large {
            ui::BUTTON_HEIGHT
        } else {
            ui::COMPACT_HEIGHT
        };
        let radius = height * 0.5;
        let text = if primary {
            t.selected_ink
        } else if variant == Bar || selected {
            t.accent_text
        } else if disabled {
            t.text_tertiary
        } else if large {
            t.text_primary
        } else {
            t.text_secondary
        };
        let surface = if primary {
            glass::primary(&t, radius)
        } else if large && !disabled {
            glass::raised(&t, radius)
        } else {
            div()
                .relative()
                .rounded(px(radius))
                .when(large, |el| el.bg(t.surface_dim))
        };
        let wash = t.surface_dim;
        let accessible_label = accessible_label.unwrap_or_else(|| {
            if icon_only {
                hint.as_ref().map(ToString::to_string).unwrap_or_default()
            } else {
                label.to_string()
            }
        });
        let accessible_label = if selected && !accessible_label.contains("已选中") {
            format!("{accessible_label}，已选中")
        } else {
            accessible_label
        };
        let selection_id = id.clone();
        #[cfg(target_os = "macos")]
        let focus_id = id.clone();
        surface
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .gap(px(5.))
            .h(px(height))
            .when(icon_only, |el| el.w(px(height)))
            .when(!icon_only, |el| el.px(px(if large { 14. } else { 8. })))
            .text_size(px(if large { ui::LABEL } else { ui::CAPTION }))
            .line_height(px(ui::LABEL_LINE))
            .whitespace_nowrap()
            .text_color(text)
            .font_weight(if selected || primary {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .when(segment, |el| {
                el.child(selection(selection_id, selected, &t, radius))
            })
            .when(selected && !segment, |el| el.bg(t.accent_soft))
            .when(disabled, |el| {
                el.cursor(gpui::CursorStyle::OperationNotAllowed)
            })
            .when_some(hint, |el, hint| el.tooltip(tooltip(hint)))
            .when_some(on_click.filter(|_| !disabled), |el, handler| {
                el.cursor_pointer()
                    .when(keyboard, |el| {
                        let ring = if primary { t.selected_ink } else { t.accent };
                        el.tab_index(0).focus(|s| s.border_2().border_color(ring))
                    })
                    .hover(move |s| {
                        if primary || selected || large {
                            s.opacity(0.88)
                        } else {
                            s.bg(wash)
                        }
                    })
                    .active(|s| s.opacity(ui::PRESS))
                    .map(|el| {
                        let click = move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                            handler(event, window, cx)
                        };
                        if !accessible_label.is_empty() {
                            #[cfg(target_os = "macos")]
                            if keyboard {
                                return crate::settings::accessible::keyboard_button(
                                    el,
                                    focus_id,
                                    accessible_label,
                                    click,
                                    window,
                                    _cx,
                                );
                            }
                            crate::settings::accessible::button(el, accessible_label, click)
                        } else {
                            el.on_click(click)
                        }
                    })
            })
            .when_some(icon, |el, path| {
                el.child(glyph(
                    path,
                    if icon_only && variant == Bar {
                        18.
                    } else if icon_only {
                        16.5
                    } else {
                        14.
                    },
                    text,
                ))
            })
            .when(!icon_only, |el| {
                if variant == Bar {
                    el.max_w_full()
                        .flex_shrink()
                        .min_w(px(0.))
                        .child(div().min_w(px(0.)).truncate().child(label))
                } else {
                    el.child(label)
                }
            })
    }
}
