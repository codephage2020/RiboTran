//! Real Win32 paste/undo, confined to a new noninteractive window station.
//! The station owns a separate clipboard. Keep this as the only test in this
//! executable: changing the station is process-wide, even for test threads.
#![cfg(target_os = "windows")]

use ribotran_windows::pasteboard::{
    PasteboardSnapshot, change_count, read_text, restore_if_unchanged, write_text,
    write_text_if_unchanged,
};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM};
use windows::Win32::Security::{
    ACL, ACL_REVISION, AddAccessAllowedAce, GetTokenInformation, InitializeAcl,
    InitializeSecurityDescriptor, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
    SECURITY_MAX_SID_SIZE, SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, CloseWindowStation, CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS,
    DESKTOP_CREATEWINDOW, DESKTOP_READOBJECTS, DESKTOP_WRITEOBJECTS, GetProcessWindowStation,
    GetThreadDesktop, GetUserObjectInformationW, HWINSTA, SetProcessWindowStation,
    SetThreadDesktop, UOI_FLAGS, UOI_NAME, USEROBJECTFLAGS,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId, OpenProcessToken};
use windows::Win32::UI::Controls::{EM_SETSEL, WC_EDITW};
use windows::Win32::UI::WindowsAndMessaging::{
    CWF_CREATE_ONLY, CreateWindowExW, DestroyWindow, GetWindowTextW, HWND_MESSAGE, SendMessageW,
    WINDOW_EX_STYLE, WINSTA_ACCESSCLIPBOARD, WINSTA_ACCESSGLOBALATOMS, WINSTA_CREATEDESKTOP,
    WINSTA_READATTRIBUTES, WM_PASTE, WM_UNDO, WS_CHILD, WSF_VISIBLE,
};
use windows::core::{GUID, HSTRING, Owned, PCWSTR, w};

const STATION_ACCESS: u32 = (WINSTA_ACCESSCLIPBOARD
    | WINSTA_ACCESSGLOBALATOMS
    | WINSTA_CREATEDESKTOP
    | WINSTA_READATTRIBUTES) as u32;

fn private_station() -> HWINSTA {
    // A null security descriptor grants everyone full access to the new station.
    // Limit it to the test account, without inheritable handles or switch rights.
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .expect("OpenProcessToken(TOKEN_QUERY)");
    let token = unsafe { Owned::new(token) };
    #[repr(C)]
    #[derive(Default)]
    struct User {
        info: TOKEN_USER,
        sid: [u32; SECURITY_MAX_SID_SIZE as usize / 4],
    }
    let mut user = User::default();
    let mut used = 0;
    let mut acl_storage = [0u32; 32];
    let acl = acl_storage.as_mut_ptr().cast::<ACL>();
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let sd = PSECURITY_DESCRIPTOR((&raw mut descriptor).cast());
    unsafe {
        GetTokenInformation(
            *token,
            TokenUser,
            Some((&raw mut user).cast()),
            size_of::<User>() as u32,
            &mut used,
        )
        .expect("GetTokenInformation(TokenUser)");
        InitializeAcl(acl, size_of_val(&acl_storage) as u32, ACL_REVISION)
            .expect("InitializeAcl(station)");
        AddAccessAllowedAce(acl, ACL_REVISION, STATION_ACCESS, user.info.User.Sid)
            .expect("AddAccessAllowedAce(station)");
        InitializeSecurityDescriptor(sd, 1).expect("InitializeSecurityDescriptor(station)");
        SetSecurityDescriptorDacl(sd, true, Some(acl), false)
            .expect("SetSecurityDescriptorDacl(station)");
    }
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        ..Default::default()
    };
    let create = |name| unsafe {
        CreateWindowStationW(name, CWF_CREATE_ONLY, STATION_ACCESS, Some(&security))
    };
    // A null name is derived from the logon session. Other applications can
    // already own it. Never reopen that station, even on an unlocked desktop.
    match create(PCWSTR::null()) {
        Ok(station) => return station,
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {}
        Err(e) => panic!("CreateWindowStationW(session, CWF_CREATE_ONLY): {e:?}"),
    }
    // Explicit names may be denied by Windows. Only retry name collisions.
    for _ in 0..3 {
        let guid = GUID::new().expect("CoCreateGuid(window station)");
        let name = HSTRING::from(format!("RiboTranClipboard-{guid:?}"));
        match create(PCWSTR(name.as_ptr())) {
            Ok(station) => return station,
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => continue,
            Err(e) => panic!(
                "CreateWindowStationW(unique, CWF_CREATE_ONLY) after session name collision: {e:?}"
            ),
        }
    }
    panic!("CreateWindowStationW: all three unique names collided");
}

fn object_name(object: HANDLE) -> String {
    let mut name = [0u16; 256];
    unsafe {
        GetUserObjectInformationW(
            object,
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        )
        .expect("GetUserObjectInformationW(UOI_NAME)");
    }
    let len = name
        .iter()
        .position(|&c| c == 0)
        .expect("unterminated object name");
    assert!(len > 0, "missing station or desktop name");
    String::from_utf16(&name[..len]).expect("invalid station or desktop name")
}

#[test]
#[ignore = "needs an exclusive window station; required in verify.yml"]
fn isolated_native_paste_undo_and_restore() {
    let original_station =
        unsafe { GetProcessWindowStation() }.expect("GetProcessWindowStation(original)");
    let thread = unsafe { GetCurrentThreadId() };
    let original_desktop = unsafe { GetThreadDesktop(thread) }.expect("GetThreadDesktop(original)");
    let station = private_station();
    let expected = object_name(HANDLE(station.0));
    assert!(
        !expected.eq_ignore_ascii_case(&object_name(HANDLE(original_station.0))),
        "test station must differ from the original station"
    );
    unsafe { SetProcessWindowStation(station) }.expect("SetProcessWindowStation(private)");
    let desktop = unsafe {
        CreateDesktopW(
            w!("RiboTranClipboardTest"),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS::default(),
            DESKTOP_READOBJECTS.0 | DESKTOP_WRITEOBJECTS.0 | DESKTOP_CREATEWINDOW.0,
            None,
        )
    }
    .expect("CreateDesktopW(private)");
    unsafe { SetThreadDesktop(desktop) }.expect("SetThreadDesktop(private)");
    let current = unsafe { GetProcessWindowStation() }.expect("GetProcessWindowStation(private)");
    let active = unsafe { GetThreadDesktop(thread) }.expect("GetThreadDesktop(private)");
    assert!(
        object_name(HANDLE(current.0)) == expected,
        "unexpected process station"
    );
    assert!(
        object_name(HANDLE(active.0)) == "RiboTranClipboardTest",
        "unexpected thread desktop"
    );
    let mut flags = USEROBJECTFLAGS::default();
    unsafe {
        GetUserObjectInformationW(
            HANDLE(current.0),
            UOI_FLAGS,
            Some((&raw mut flags).cast()),
            size_of::<USEROBJECTFLAGS>() as u32,
            None,
        )
        .expect("GetUserObjectInformationW(UOI_FLAGS)");
    }
    assert!(current != original_station, "station was not switched");
    assert_eq!(flags.dwFlags & WSF_VISIBLE as u32, 0);

    let outcome = std::panic::catch_unwind(exercise_clipboard);
    unsafe {
        SetProcessWindowStation(original_station).expect("SetProcessWindowStation(restore)");
        SetThreadDesktop(original_desktop).expect("SetThreadDesktop(restore)");
        CloseDesktop(desktop).expect("CloseDesktop(private)");
        CloseWindowStation(station).expect("CloseWindowStation(private)");
    }
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
    eprintln!("Verified private clipboard paste, undo and restoration");
}

fn exercise_clipboard() {
    let initial = PasteboardSnapshot::take();
    assert!(initial.is_empty() && initial.is_complete());
    let exclusion =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    assert_ne!(exclusion, 0);
    let saved = "RiboTran 原文 🌍";
    let draft = "校对后 🚆";
    write_text(saved);
    assert!(
        read_text().as_deref() == Some(saved),
        "initial write failed"
    );
    assert!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_err());
    let snapshot = PasteboardSnapshot::take();
    assert!(snapshot.is_complete() && !snapshot.is_empty());
    assert!(write_text_if_unchanged("multi\0part", snapshot.change_count).is_none());
    assert_eq!(snapshot.change_count, change_count());
    let (receipt, written) = write_text_if_unchanged(draft, snapshot.change_count).unwrap();
    assert!(written);
    assert_ne!(receipt, snapshot.change_count);
    assert_eq!(receipt, change_count(), "sequence changed at commit");
    assert!(read_text().as_deref() == Some(draft), "draft write failed");
    assert!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_ok());
    assert_eq!(receipt, change_count(), "sequence changed on readback");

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
        )
    }
    .expect("CreateWindowExW(private edit control)");
    let contents = || {
        let mut text = [0; 128];
        let len = unsafe { GetWindowTextW(field, &mut text) };
        String::from_utf16(&text[..len as usize]).unwrap()
    };
    unsafe {
        SendMessageW(field, EM_SETSEL, Some(WPARAM(1)), Some(LPARAM(3)));
        SendMessageW(field, WM_PASTE, None, None);
    }
    let pasted = contents();
    unsafe { SendMessageW(field, WM_UNDO, None, None) };
    let undone = contents();
    unsafe { DestroyWindow(field) }.expect("DestroyWindow(private edit control)");
    assert!(pasted == format!("A{draft}Z"), "WM_PASTE failed");
    assert!(undone == "A--Z", "WM_UNDO failed");

    assert_eq!(receipt, change_count(), "sequence changed on paste or undo");
    assert!(restore_if_unchanged(&snapshot, receipt));
    assert!(read_text().as_deref() == Some(saved), "restore failed");
    assert!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_err());
    assert!(!snapshot.is_complete());
    // A deliberate copy of the exact draft is a new owner too.
    let snapshot = PasteboardSnapshot::take();
    let (receipt, written) = write_text_if_unchanged(draft, snapshot.change_count).unwrap();
    assert!(written);
    write_text(draft);
    assert_ne!(receipt, change_count());
    assert!(!restore_if_unchanged(&snapshot, receipt));
    assert!(
        read_text().as_deref() == Some(draft),
        "same-text copy was lost"
    );
    assert!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_err());

    let snapshot = PasteboardSnapshot::take();
    let (receipt, written) = write_text_if_unchanged(draft, snapshot.change_count).unwrap();
    assert!(written);
    write_text("newer copy");
    assert!(write_text_if_unchanged("stale", receipt).is_none());
    assert!(!restore_if_unchanged(&snapshot, receipt));
    assert!(
        read_text().as_deref() == Some("newer copy"),
        "new copy was lost"
    );
    assert!(restore_if_unchanged(&initial, change_count()));
    assert!(read_text().is_none());
}
