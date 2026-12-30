//! Access to the native window behind a GPUI window.
//!
//! macOS exposes the content `NSView`; Windows exposes the top-level `HWND`. Both are
//! passed to the platform's `window` module as an opaque pointer.

pub use crate::platform::window::*;

use std::ffi::c_void;

pub fn native_view(window: &mut gpui::Window) -> Option<*mut c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr()),
        #[cfg(target_os = "windows")]
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as *mut c_void),
        _ => None,
    }
}

/// Convert an Accessibility rectangle into the coordinate space `set_overlay_frame`
/// expects. macOS uses a bottom-left AppKit origin; Windows already uses top-left screen
/// pixels, which is also what UI Automation reports.
pub fn overlay_frame_for_ax(rect: crate::platform::ax::AxRect) -> (f64, f64, f64, f64) {
    #[cfg(target_os = "macos")]
    {
        let screen_height = crate::platform::window::primary_screen_height();
        (
            rect.x,
            screen_height - rect.y - rect.height,
            rect.width,
            rect.height,
        )
    }
    #[cfg(target_os = "windows")]
    {
        (rect.x, rect.y, rect.width, rect.height)
    }
}
