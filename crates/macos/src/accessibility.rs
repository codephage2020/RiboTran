//! Native semantics for custom-drawn controls, scoped to a single window.
use std::{cell::RefCell, ffi::c_void, rc::Rc};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject,
};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSAccessibilityElement,
    NSAccessibilityLayoutChangedNotification, NSAccessibilityPostNotification,
    NSAccessibilityStaticTextRole, NSView,
};
use objc2_foundation::{NSArray, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};

use crate::ax::AxRect;

pub struct Control {
    pub label: String,
    pub bounds: AxRect,
    pub press: Option<Rc<dyn Fn()>>,
}

struct Properties {
    label: String,
    press: RefCell<Option<Rc<dyn Fn()>>>,
}

define_class!(
    // SAFETY: the element lives entirely on AppKit's main thread and exposes
    // only the standard, argument-free NSAccessibility press action.
    #[unsafe(super = NSAccessibilityElement)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Properties]
    #[name = "RiboTranAccessibleControl"]
    struct Element;

    unsafe impl NSObjectProtocol for Element {}

    impl Element {
        #[unsafe(method(accessibilityPerformPress))]
        fn press(&self) -> bool {
            let action = self.ivars().press.borrow().clone();
            if let Some(press) = action {
                press();
                true
            } else {
                false
            }
        }
    }
);

#[derive(Default)]
pub struct Tree {
    children: Vec<Retained<Element>>,
}

impl Tree {
    /// Reuse unchanged elements so hovering or repainting doesn't interrupt
    /// navigation. A removed element must never invoke an obsolete action.
    ///
    /// # Safety
    /// `ns_view` must be the live GPUI content view for this tree.
    pub unsafe fn update(&mut self, ns_view: *mut c_void, controls: Vec<Control>) {
        let Some(marker) = MainThreadMarker::new() else {
            return;
        };
        // SAFETY: the caller holds the window alive through this update.
        let view = unsafe { &*ns_view.cast::<NSView>() };
        let mut previous = std::mem::take(&mut self.children);
        let mut changed = previous.len() != controls.len();
        for Control {
            label,
            bounds,
            press,
        } in controls
        {
            let button = press.is_some();
            let same = |el: &Retained<Element>| {
                el.ivars().label == label && el.ivars().press.borrow().is_some() == button
            };
            let element = if let Some(i) = previous.iter().position(same) {
                changed |= i != 0;
                previous.remove(i)
            } else {
                changed = true;
                let label_text = NSString::from_str(&label);
                let obj = Element::alloc(marker).set_ivars(Properties {
                    label,
                    press: RefCell::default(),
                });
                // SAFETY: normal superclass initializer. The parent is the
                // NSView containing the control, the role constants are static.
                let element: Retained<Element> = unsafe { msg_send![super(obj), init] };
                unsafe {
                    element.setAccessibilityParent(Some(view));
                    element.setAccessibilityRole(Some(if button {
                        NSAccessibilityButtonRole
                    } else {
                        NSAccessibilityStaticTextRole
                    }));
                }
                element.setAccessibilityElement(true);
                element.setAccessibilityEnabled(true);
                element.setAccessibilityLabel(Some(&label_text));
                element
            };
            element.ivars().press.replace(press);
            let y = if view.isFlipped() {
                bounds.y
            } else {
                view.bounds().size.height - bounds.y - bounds.height
            };
            element.setAccessibilityFrameInParentSpace(NSRect::new(
                NSPoint::new(bounds.x, y),
                NSSize::new(bounds.width, bounds.height),
            ));
            self.children.push(element);
        }
        for old in previous {
            old.ivars().press.take();
        }
        if changed {
            let children = self
                .children
                .iter()
                .map(|el| &***el as &AnyObject)
                .collect::<Vec<_>>();
            let array = NSArray::from_slice(&children);
            // SAFETY: the array contains only accessible children of this view.
            unsafe {
                view.setAccessibilityChildren((!children.is_empty()).then_some(&array));
                NSAccessibilityPostNotification(view, NSAccessibilityLayoutChangedNotification);
            }
        }
    }
}
