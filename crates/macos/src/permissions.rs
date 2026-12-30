//! System permissions used by the shortcuts, selection import and the translation layer.

use objc2_application_services::AXIsProcessTrusted;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString, CFType};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};

pub fn accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Ask macOS to show its Accessibility prompt. The dictionary is the documented
/// `AXTrustedCheckOptionPrompt` option, not a custom heuristic.
pub fn request_accessibility() -> bool {
    let key = CFString::from_static_str("AXTrustedCheckOptionPrompt");
    let value = CFBoolean::new(true);
    let keys: [&CFType; 1] = [&key];
    let values: [&CFType; 1] = [value];
    let options = CFDictionary::from_slices(&keys, &values);
    let options: &CFDictionary =
        unsafe { &*(&*options as *const CFDictionary<CFType, CFType> as *const CFDictionary) };
    unsafe { objc2_application_services::AXIsProcessTrustedWithOptions(Some(options)) }
}

pub fn screen_recording_trusted() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Ask for Screen Recording. macOS shows its own prompt and adds the app to the list.
pub fn request_screen_recording() -> bool {
    CGRequestScreenCaptureAccess()
}
