//! Synthetic keyboard input.
//!
//! Windows has no secure-event-input state: a password field simply does not expose its
//! selection through UI Automation, and the selection code withholds the value there.
//! Synthetic keys are still used for the clipboard fallback and for replacing text.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_C, VK_CONTROL, VK_V,
};

pub const KEY_C: u16 = VK_C.0;
pub const KEY_V: u16 = VK_V.0;

fn keyboard(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Send the Windows equivalent of the macOS command chord: Ctrl+key.
pub fn send_command_key(key: u16) -> bool {
    let inputs = [
        keyboard(VK_CONTROL, false),
        keyboard(VIRTUAL_KEY(key), false),
        keyboard(VIRTUAL_KEY(key), true),
        keyboard(VK_CONTROL, true),
    ];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

pub fn send_command_c() -> bool {
    send_command_key(KEY_C)
}

pub fn send_command_v(pid: i32) -> bool {
    pid > 0 && crate::app::frontmost_pid() == Some(pid) && send_command_key(KEY_V)
}

/// Windows never enters a process-wide secure input state.
pub fn secure_input_enabled() -> bool {
    false
}
