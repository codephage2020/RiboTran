//! Exercise the native Unicode edit control without opening the clipboard,
//! changing focus or sending global input. The isolated paste test runs separately.
#![cfg(target_os = "windows")]

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Controls::{EM_CANUNDO, EM_GETSEL, EM_REPLACESEL, EM_SETSEL, WC_EDITW};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowTextW, HWND_MESSAGE, SendMessageW, WINDOW_EX_STYLE,
    WM_UNDO, WS_CHILD,
};
use windows::core::{HSTRING, PCWSTR};

#[test]
fn hidden_edit_replaces_unicode_selection_and_undoes() {
    // Both the prefix and the selected text contain a UTF-16 surrogate pair.
    let (prefix, selection, suffix) = ("前🌍", "原文🧭", "末尾");
    let original = HSTRING::from(format!("{prefix}{selection}{suffix}"));
    let replacement = HSTRING::from("校对后 🚆");
    let expected = HSTRING::from(format!("{prefix}{replacement}{suffix}"));
    let start = prefix.encode_utf16().count();
    let end = start + selection.encode_utf16().count();
    let field = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WC_EDITW,
            PCWSTR(original.as_ptr()),
            WS_CHILD,
            0,
            0,
            640,
            60,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .expect("CreateWindowExW(hidden edit control)");
    let matches = |expected: &HSTRING| {
        let mut text = [0u16; 128];
        let len = unsafe { GetWindowTextW(field, &mut text) };
        len as usize == expected.len() && text[..len as usize] == **expected
    };
    let initial = matches(&original);
    // All messages are synchronous and target only the control we just created.
    let (range, replaced, can_undo, undone) = unsafe {
        SendMessageW(
            field,
            EM_SETSEL,
            Some(WPARAM(start)),
            Some(LPARAM(end as isize)),
        );
        let range = SendMessageW(field, EM_GETSEL, None, None).0 as usize;
        SendMessageW(
            field,
            EM_REPLACESEL,
            Some(WPARAM(1)),
            Some(LPARAM(replacement.as_ptr() as isize)),
        );
        let replaced = matches(&expected);
        let can_undo = SendMessageW(field, EM_CANUNDO, None, None).0 != 0;
        SendMessageW(field, WM_UNDO, None, None);
        (range, replaced, can_undo, matches(&original))
    };
    unsafe { DestroyWindow(field) }.expect("DestroyWindow(hidden edit control)");
    assert!(initial, "initial Unicode text mismatch");
    assert_eq!((range & 0xffff, range >> 16), (start, end));
    assert!(replaced, "EM_REPLACESEL changed the wrong text");
    assert!(can_undo, "replacement did not create an undo record");
    assert!(undone, "WM_UNDO failed to restore the original UTF-16 text");
}
