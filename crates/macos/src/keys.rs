//! Synthetic keyboard events and the secure-input check.

use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
};

pub const KEY_C: u16 = 8;
pub const KEY_V: u16 = 9;

pub fn send_command_key(key: u16) -> bool {
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
    for key_down in [true, false] {
        let Some(event) = CGEvent::new_keyboard_event(source.as_deref(), key, key_down) else {
            return false;
        };
        CGEvent::set_flags(Some(&event), CGEventFlags::MaskCommand);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
    true
}

pub fn send_command_c() -> bool {
    send_command_key(KEY_C)
}

pub fn can_post_events() -> bool {
    objc2_core_graphics::CGPreflightPostEventAccess()
}

/// Direct a reviewed paste to the original host, even if the frontmost
/// application changes between checking the selection and posting the keys.
pub fn send_command_v(pid: i32) -> bool {
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
    let key = |down| CGEvent::new_keyboard_event(source.as_deref(), KEY_V, down);
    let (Some(down), Some(up)) = (key(true), key(false)) else {
        return false;
    };
    if pid <= 0
        || !can_post_events()
        || secure_input_enabled()
        || crate::app::frontmost_pid() != Some(pid)
    {
        return false;
    }
    for event in [down, up] {
        CGEvent::set_flags(Some(&event), CGEventFlags::MaskCommand);
        CGEvent::post_to_pid(pid, Some(&event));
    }
    true
}

/// Whether the system is in secure input mode; keyboard events must not be synthesized while
/// a password field owns the keyboard.
pub fn secure_input_enabled() -> bool {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn IsSecureEventInputEnabled() -> u8;
    }
    unsafe { IsSecureEventInputEnabled() != 0 }
}
