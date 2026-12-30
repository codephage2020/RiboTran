//! Make the visible settings controls available to assistive technology.
//! A transparent layout child measures each hit box. Pressing it through
//! AppKit invokes the same listener and validation as keyboard activation.
use gpui::{App, ClickEvent, Div, Stateful, Window, prelude::*};

#[cfg(target_os = "macos")]
use {
    super::SettingsView,
    crate::platform::{
        accessibility::{Control, Tree},
        ax::AxRect,
    },
    gpui::{KeyboardClickEvent, Styled, canvas},
    std::{cell::RefCell, rc::Rc},
};

#[cfg(target_os = "macos")]
#[derive(Default)]
pub(super) struct Frame {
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
        el.child(measure(label.into(), Some(handler.clone())))
            .on_click(move |event, window, cx| handler(event, window, cx))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = label;
        el.on_click(handler)
    }
}

pub(super) fn description(el: Div, label: impl Into<String>) -> Div {
    #[cfg(target_os = "macos")]
    {
        el.child(measure(label.into(), None))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = label;
        el
    }
}

#[cfg(target_os = "macos")]
fn measure(
    label: String,
    handler: Option<crate::components::ClickHandler>,
) -> impl gpui::IntoElement {
    canvas(
        move |bounds, window, cx| {
            let Some(settings) = window.root::<SettingsView>().flatten() else {
                return;
            };
            let settings = settings.read(cx);
            // Mirror the credential overlay. Only title-bar navigation is live
            // while a form is waiting for the keychain.
            if settings
                .tab
                .waits_for_credentials(settings.model.read(cx).credentials)
                && bounds.origin.y >= gpui::px(56.)
            {
                return;
            }
            let bounds = bounds.intersect(&window.content_mask().bounds);
            if bounds.size.width <= gpui::px(0.) || bounds.size.height <= gpui::px(0.) {
                return;
            }
            let press = handler.map(|handler| {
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
            });
            settings.accessibility.controls.borrow_mut().push(Control {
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
        let Some(settings) = window.root::<SettingsView>().flatten() else {
            return;
        };
        let settings = settings.read(cx);
        let frame = &settings.accessibility;
        let controls = frame.controls.take();
        if picker != settings.picker.is_some() {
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
