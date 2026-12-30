//! Make visible window controls available to assistive technology.
//! A transparent layout child measures each hit box. Pressing it through
//! AppKit invokes the same listener and validation as keyboard activation.
use gpui::{App, ClickEvent, Div, Stateful, Window, prelude::*};

#[cfg(target_os = "macos")]
use {
    super::SettingsView,
    crate::platform::{
        accessibility::{Control, Editor, Tree},
        ax::AxRect,
    },
    gpui::{KeyboardClickEvent, Styled, canvas},
    std::{cell::RefCell, rc::Rc},
};

#[cfg(target_os = "macos")]
#[derive(Default)]
pub(crate) struct Frame {
    controls: RefCell<Vec<Control>>,
    tree: RefCell<Tree>,
}

pub(crate) fn button(
    el: Stateful<Div>,
    label: impl Into<String>,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    #[cfg(target_os = "macos")]
    {
        let handler = Rc::new(handler);
        el.child(measure(label.into(), Some(handler.clone()), None, None))
            .on_click(move |event, window, cx| handler(event, window, cx))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = label;
        el.on_click(handler)
    }
}

/// GPUI owns a button's tab stop. Keep its focus handle stable over redraws
/// so native focus changes never have to simulate a button press.
#[cfg(target_os = "macos")]
pub(crate) fn keyboard_button(
    el: Stateful<Div>,
    id: gpui::ElementId,
    label: String,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let focus = window.with_global_id(id, |key, window| {
        window.with_element_state(key, |existing: Option<gpui::FocusHandle>, _| {
            let handle = existing.unwrap_or_else(|| cx.focus_handle().tab_index(0).tab_stop(true));
            (handle.clone(), handle)
        })
    });
    let handler = Rc::new(handler);
    el.track_focus(&focus)
        .child(measure(label, Some(handler.clone()), None, Some(focus)))
        .on_click(move |event, window, cx| handler(event, window, cx))
}

pub(crate) fn description(el: Div, label: impl Into<String>) -> Div {
    #[cfg(target_os = "macos")]
    {
        el.child(measure(label.into(), None, None, None))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = label;
        el
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn editor(
    label: String,
    field: Editor,
    focus: gpui::FocusHandle,
) -> impl gpui::IntoElement {
    measure(label, None, Some(field), Some(focus))
}

#[cfg(target_os = "macos")]
fn measure(
    label: String,
    handler: Option<crate::components::ClickHandler>,
    editor: Option<Editor>,
    focus: Option<gpui::FocusHandle>,
) -> impl gpui::IntoElement {
    canvas(
        move |bounds, window, cx| {
            let Some((frame, _, waiting)) = root(window, cx) else {
                return;
            };
            if waiting && bounds.origin.y >= gpui::px(56.) {
                return;
            }
            let bounds = bounds.intersect(&window.content_mask().bounds);
            if bounds.size.width <= gpui::px(0.) || bounds.size.height <= gpui::px(0.) {
                return;
            }
            let focused = focus.as_ref().is_some_and(|f| f.is_focused(window));
            let focus = focus.map(|handle| {
                let app = window.to_async(cx);
                Rc::new(move || {
                    let handle = handle.clone();
                    app.spawn(async move |cx| {
                        let _ = cx.update(|window, _| handle.focus(window));
                    })
                    .detach();
                }) as Rc<dyn Fn()>
            });
            let press = handler
                .map(|handler| {
                    let app = window.to_async(cx);
                    Rc::new(move || {
                        let handler = handler.clone();
                        // Defer to GPUI's foreground executor to avoid re-entering a
                        // render from an AppKit accessibility callback.
                        app.spawn(async move |cx| {
                            let click = ClickEvent::Keyboard(KeyboardClickEvent {
                                bounds,
                                ..Default::default()
                            });
                            let _ = cx.update(|window, cx| handler(&click, window, cx));
                        })
                        .detach();
                    }) as Rc<dyn Fn()>
                })
                .or_else(|| focus.clone());
            frame.controls.borrow_mut().push(Control {
                editor,
                focus,
                focused,
                label,
                press,
                bounds: AxRect {
                    x: f32::from(bounds.origin.x).into(),
                    y: f32::from(bounds.origin.y).into(),
                    width: f32::from(bounds.size.width).into(),
                    height: f32::from(bounds.size.height).into(),
                },
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// A picker is drawn in a deferred layer. While it's open, only the visible
/// choices are actionable, just like a pointer click on the menu.
pub(crate) fn publish(window: &mut Window, cx: &mut App, picker: bool) {
    #[cfg(target_os = "macos")]
    {
        let Some((frame, has_picker, _)) = root(window, cx) else {
            return;
        };
        let controls = frame.controls.take();
        if picker != has_picker {
            return;
        }
        if let Some(view) = crate::native_window::native_view(window) {
            // SAFETY: the raw view is borrowed from this live GPUI window.
            unsafe { frame.tree.borrow_mut().update(view, controls) };
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, cx, picker);
}

#[cfg(target_os = "macos")]
fn root<'a>(window: &Window, cx: &'a App) -> Option<(&'a Frame, bool, bool)> {
    if let Some(settings) = window.root::<SettingsView>().flatten() {
        let settings = settings.read(cx);
        return Some((
            &settings.accessibility,
            settings.picker.is_some(),
            settings
                .tab
                .waits_for_credentials(settings.model.read(cx).credentials),
        ));
    }
    if let Some(document) = window
        .root::<crate::document_view::DocumentView>()
        .flatten()
    {
        return Some((&document.read(cx).accessibility, false, false));
    }
    let panel = window.root::<crate::panel::PanelView>().flatten()?;
    let panel = panel.read(cx);
    Some((&panel.accessibility, panel.menu_visible(cx), false))
}
