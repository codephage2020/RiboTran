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

pub fn send_command_v() -> bool {
    send_command_key(KEY_V)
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
