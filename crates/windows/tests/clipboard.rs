//! Real Win32 paste/undo, confined to a new noninteractive window station.
//! The station owns a separate clipboard. Keep this as the only test in this
//! executable: changing the station is process-wide, even for test threads.
#![cfg(target_os = "windows")]

use ribotran_windows::pasteboard::{
    PasteboardSnapshot, change_count, read_text, restore_if_unchanged, write_text,
    write_text_if_unchanged,
};
use windows::Win32::Foundation::{HANDLE, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, CloseWindowStation, CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS,
    DESKTOP_CREATEWINDOW, DESKTOP_READOBJECTS, DESKTOP_WRITEOBJECTS, GetProcessWindowStation,
    GetThreadDesktop, GetUserObjectInformationW, SetProcessWindowStation, SetThreadDesktop,
    UOI_FLAGS, USEROBJECTFLAGS,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::{EM_SETSEL, WC_EDITW};
use windows::Win32::UI::WindowsAndMessaging::{
    CWF_CREATE_ONLY, CreateWindowExW, DestroyWindow, GetWindowTextW, HWND_MESSAGE, SendMessageW,
    WINDOW_EX_STYLE, WINSTA_ACCESSCLIPBOARD, WINSTA_ACCESSGLOBALATOMS, WINSTA_CREATEDESKTOP,
    WINSTA_READATTRIBUTES, WM_PASTE, WM_UNDO, WS_CHILD, WSF_VISIBLE,
};
use windows::core::{PCWSTR, w};

#[test]
fn isolated_native_paste_undo_and_restore() -> windows::core::Result<()> {
    // Request a new system-named station with no desktop switching rights.
    // Fail before any clipboard operation if isolation is unavailable.
    let original_station = unsafe { GetProcessWindowStation()? };
    let original_desktop = unsafe { GetThreadDesktop(GetCurrentThreadId())? };
    let station = unsafe {
        CreateWindowStationW(
            PCWSTR::null(),
            CWF_CREATE_ONLY,
            (WINSTA_ACCESSCLIPBOARD
                | WINSTA_ACCESSGLOBALATOMS
                | WINSTA_CREATEDESKTOP
                | WINSTA_READATTRIBUTES) as u32,
            None,
        )?
    };
    unsafe { SetProcessWindowStation(station)? };
    let desktop = unsafe {
        CreateDesktopW(
            w!("RiboTranClipboardTest"),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS::default(),
            DESKTOP_READOBJECTS.0 | DESKTOP_WRITEOBJECTS.0 | DESKTOP_CREATEWINDOW.0,
            None,
        )?
    };
    unsafe { SetThreadDesktop(desktop)? };
    let current = unsafe { GetProcessWindowStation()? };
    let mut flags = USEROBJECTFLAGS::default();
    unsafe {
        GetUserObjectInformationW(
            HANDLE(current.0),
            UOI_FLAGS,
            Some((&raw mut flags).cast()),
            size_of::<USEROBJECTFLAGS>() as u32,
            None,
        )?;
    }
    assert_ne!(current, original_station);
    assert_eq!(flags.dwFlags & WSF_VISIBLE as u32, 0);

    let initial = PasteboardSnapshot::take();
    assert!(initial.is_empty() && initial.is_complete());
    let exclusion =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    assert_ne!(exclusion, 0);
    let saved = "RiboTran 原文 🌍";
    let draft = "校对后 🚆";
    write_text(saved);
    assert_eq!(read_text().as_deref(), Some(saved));
    assert!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_err());
    let snapshot = PasteboardSnapshot::take();
    assert!(snapshot.is_complete() && !snapshot.is_empty());
    let (receipt, written) = write_text_if_unchanged(draft, snapshot.change_count).unwrap();
    assert!(written);
    assert_ne!(receipt, snapshot.change_count);
    assert_eq!(read_text().as_deref(), Some(draft));
    assert!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_ok());

    // Direct the paste only to our own hidden edit control. No global key events.
    let field = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WC_EDITW,
            w!("A--Z"),
            WS_CHILD,
            0,
            0,
            640,
            60,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )?
    };
    let contents = || {
        let mut text = [0; 128];
        let len = unsafe { GetWindowTextW(field, &mut text) };
        String::from_utf16(&text[..len as usize]).unwrap()
    };
    unsafe {
        SendMessageW(field, EM_SETSEL, Some(WPARAM(1)), Some(LPARAM(3)));
        SendMessageW(field, WM_PASTE, None, None);
    }
    assert_eq!(contents(), format!("A{draft}Z"));
    unsafe { SendMessageW(field, WM_UNDO, None, None) };
    assert_eq!(contents(), "A--Z");
    unsafe { DestroyWindow(field)? };

    assert!(restore_if_unchanged(&snapshot, receipt));
    assert_eq!(read_text().as_deref(), Some(saved));
    assert!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_err());
    assert!(!snapshot.is_complete());
    let snapshot = PasteboardSnapshot::take();
    let (receipt, written) = write_text_if_unchanged(draft, snapshot.change_count).unwrap();
    assert!(written);
    write_text("newer copy");
    assert!(write_text_if_unchanged("stale", receipt).is_none());
    assert!(!restore_if_unchanged(&snapshot, receipt));
    assert_eq!(read_text().as_deref(), Some("newer copy"));
    assert!(restore_if_unchanged(&initial, change_count()));
    assert!(read_text().is_none());

    unsafe {
        SetProcessWindowStation(original_station)?;
        SetThreadDesktop(original_desktop)?;
        CloseDesktop(desktop)?;
        CloseWindowStation(station)?;
    }
    Ok(())
}
