//! Application-level Windows state: the frontmost application, activation and the
//! system's reduced-motion preference.
//!
//! A Windows build has no menu-bar application policy: the panel is an ordinary topmost
//! tool window, so the accessory-policy and activation hooks exist only to keep the
//! application crate identical on both platforms.

use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, WIN32_ERROR,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyValueW};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetShellWindow, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, HSTRING, PWSTR};

/// An absent login item is already disabled. Use the native status code because
/// reg.exe reports missing values and access errors with the same exit code.
pub fn remove_login_item(subkey: &str, name: &str) -> std::io::Result<()> {
    let key = HSTRING::from(subkey);
    let value = HSTRING::from(name);
    // SAFETY: both strings are nul-terminated and live through this synchronous call.
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, &value) };
    removal_result(status)
}

fn removal_result(status: WIN32_ERROR) -> std::io::Result<()> {
    match status {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        error => Err(std::io::Error::from_raw_os_error(error.0 as i32)),
    }
}

#[test]
fn removing_a_missing_login_item_succeeds_but_denied_access_is_reported() {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    assert!(removal_result(ERROR_SUCCESS).is_ok());
    assert!(removal_result(ERROR_FILE_NOT_FOUND).is_ok());
    assert_eq!(
        removal_result(ERROR_ACCESS_DENIED).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontmostApplication {
    pub pid: i32,
    pub bundle_id: Option<String>,
    pub name: Option<String>,
}

impl FrontmostApplication {
    pub fn is_self(&self) -> bool {
        self.pid == std::process::id() as i32
    }
}

struct WindowSearch {
    pid: u32,
    found: Vec<HWND>,
}

unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: the pointer is the `WindowSearch` that lives for the duration of
    // `EnumWindows`, and Windows calls this callback synchronously on this thread.
    let search = unsafe { &mut *(lparam.0 as *mut WindowSearch) };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == search.pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
        search.found.push(hwnd);
    }
    BOOL(1)
}

/// Every visible top-level window owned by `pid`, with the foreground one first.
pub(crate) fn windows_of_pid(pid: i32) -> Vec<HWND> {
    let Ok(pid) = u32::try_from(pid) else {
        return Vec::new();
    };
    let foreground = unsafe { GetForegroundWindow() };
    let mut search = WindowSearch {
        pid,
        found: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(collect_window),
            LPARAM(&mut search as *mut WindowSearch as isize),
        );
    }
    search.found.sort_by_key(|hwnd| *hwnd != foreground);
    search.found
}

/// The window of `pid` that the user is looking at, or its first visible window.
pub(crate) fn top_level_window(pid: i32) -> Option<HWND> {
    windows_of_pid(pid).into_iter().next()
}

pub(crate) fn window_title(hwnd: HWND) -> Option<String> {
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    if length <= 0 {
        return None;
    }
    let mut buffer = vec![0u16; length as usize + 1];
    let written = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    if written <= 0 {
        return None;
    }
    let title = String::from_utf16_lossy(&buffer[..written as usize]);
    (!title.trim().is_empty()).then_some(title)
}

fn process_image_path(pid: u32) -> Option<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let result = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
    };
    unsafe {
        let _ = CloseHandle(process);
    }
    result.ok()?;
    Some(String::from_utf16_lossy(&buffer[..size as usize]))
}

pub fn frontmost_application() -> Option<FrontmostApplication> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }
    Some(FrontmostApplication {
        pid: pid as i32,
        bundle_id: process_image_path(pid),
        name: window_title(hwnd),
    })
}

/// The frontmost pid alone, for callers that poll it often and need no application details.
pub fn frontmost_pid() -> Option<i32> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    (pid != 0).then_some(pid as i32)
}

/// Whether this process owns the foreground window.
pub fn is_frontmost() -> bool {
    frontmost_pid() == Some(self_pid())
}

/// Whether the foreground window is the shell itself — the desktop or the taskbar — rather
/// than a document. Explorer owns both the desktop and every File Explorer window, so the
/// process is not enough to tell them apart; the window class is.
pub fn foreground_is_shell() -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return false;
    }
    if hwnd == unsafe { GetShellWindow() } {
        return true;
    }
    let mut buffer = [0u16; 64];
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) } as usize;
    let class = String::from_utf16_lossy(&buffer[..length.min(buffer.len())]);
    // The overflow flyout on Windows 11 is where an unpinned tray icon lives; reaching the
    // icon through it makes explorer's flyout the foreground window.
    matches!(
        class.as_str(),
        "Progman" | "WorkerW" | "XamlExplorerHostIslandWindow"
    ) || class.starts_with("Shell_TrayWnd")
        || class.starts_with("Shell_SecondaryTrayWnd")
        || class.starts_with("TopLevelWindowForOverflow")
}

/// Windows has no Dock/accessory distinction; a GPUI window is already an ordinary
/// application window. Kept for API parity with `ribotran-macos`.
pub fn set_accessory_activation_policy() {}

pub fn self_pid() -> i32 {
    std::process::id() as i32
}

/// Bring one of this process's windows forward. The foreground-window lock can refuse
/// this call when another process is active, which is harmless: the panel path calls
/// `window::show_panel`, and the Settings path already called `cx.activate(true)`.
pub fn activate_application() {
    if let Some(hwnd) = top_level_window(self_pid()) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd);
        }
    }
}

/// A development binary has no version resource, so the crate version is the truth.
pub fn bundle_short_version() -> Option<String> {
    Some(env!("CARGO_PKG_VERSION").to_string())
}
