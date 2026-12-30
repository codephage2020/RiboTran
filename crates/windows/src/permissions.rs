//! System permissions used by the shortcuts, selection import and screen capture.
//!
//! Windows does not gate UI Automation or GDI screen capture behind a per-application
//! consent dialog. The checks therefore report the platform's actual state. The only
//! real restriction is elevation: a non-elevated process can read windows of the same
//! or lower integrity level, not an administrator's window. UI Automation reports that
//! as an access error, which the selection code turns into the clipboard's Ctrl+C
//! fallback.

pub fn accessibility_trusted() -> bool {
    true
}

/// There is no system prompt to show. UIA either works or returns an error per call.
pub fn request_accessibility() -> bool {
    true
}

pub fn screen_recording_trusted() -> bool {
    true
}

/// Windows' screen-capture API needs no permission; there is no list to add the app to.
pub fn request_screen_recording() -> bool {
    true
}
