//! Turning a GPUI window into RiboTran's floating panel and click-through overlay.
//!
//! GPUI gives us a plain Win32 window. The panel is a borderless topmost tool window that
//! can take the keyboard without appearing in Alt+Tab; the translation overlay is the
//! same window with `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE` so clicks reach the application
//! underneath.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY, DWMWA_TRANSITIONS_FORCEDISABLED,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetFocus, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClientRect, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, HTCAPTION, HWND_TOPMOST, SM_CYSCREEN, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_NCLBUTTONDOWN, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};

#[derive(Clone, Copy, Debug)]
pub struct ScreenFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

fn hwnd(window: *mut c_void) -> Option<HWND> {
    (!window.is_null()).then_some(HWND(window))
}

fn scale_for(hwnd: HWND) -> f64 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 }
}

fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect)
}

/// Make the GPUI window a borderless topmost tool window.
pub fn configure_panel(window: *mut c_void) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        // SetWindowPos owns the topmost state.
        let style = (style | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let disabled = windows::core::BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disabled as *const _ as *const c_void,
            size_of::<windows::core::BOOL>() as u32,
        );
        // GPUI paints the rounded panel into a transparent surface. Forcing
        // system corners adds a rectangular DWM shadow around that surface,
        // even with non-client rendering disabled.
        let policy = DWMNCRP_DISABLED;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY,
            &policy as *const _ as *const c_void,
            size_of_val(&policy) as u32,
        );
    }
}

pub fn show_panel(window: *mut c_void) -> bool {
    let Some(hwnd) = hwnd(window) else {
        return false;
    };
    unsafe {
        // The action bar shows passively with `WS_EX_NOACTIVATE`; a promoted panel has to
        // drop it before it can take the keyboard.
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if style & WS_EX_NOACTIVATE.0 != 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (style & !WS_EX_NOACTIVATE.0) as isize);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    true
}

/// Show the panel without taking the keyboard. The action bar is a passing layer over the
/// application the user is reading, so the clicks stay with that document until a chip is
/// pressed.
pub fn show_panel_passive(window: *mut c_void) -> bool {
    let Some(hwnd) = hwnd(window) else {
        return false;
    };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (style | WS_EX_NOACTIVATE.0) as isize);
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        if SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags | SWP_SHOWWINDOW).is_err() {
            return false;
        }
        // A hidden launch can leave the bar behind the document even when
        // SetWindowPos reports success. Retry just the z-order after it is visible.
        let topmost = || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        if topmost() {
            return true;
        }
        let retry = flags | SWP_NOOWNERZORDER;
        SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, retry).is_ok() && topmost()
    }
}

/// Move the panel with the pointer, the way a title bar would. `WM_NCLBUTTONDOWN` on the
/// caption area hands the drag to the window manager, which is what a borderless window
/// needs to move like a normal one.
pub fn start_dragging(window: *mut c_void) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    unsafe {
        let _ = ReleaseCapture();
        let _ = SendMessageW(
            hwnd,
            WM_NCLBUTTONDOWN,
            Some(WPARAM(HTCAPTION as usize)),
            Some(LPARAM(0)),
        );
    }
}

/// What the left mouse button did since the previous poll. `Tapped` means a press and
/// release both happened between two polls, which the current-down bit cannot see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimaryButton {
    Up,
    Down,
    Tapped,
}

/// What the left mouse button did since the previous poll. The selection bar polls this
/// to see the press and release of a drag without installing a hook.
pub fn primary_button() -> PrimaryButton {
    let state = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 };
    if state & 0x8000 != 0 {
        PrimaryButton::Down
    } else if state & 0x0001 != 0 {
        PrimaryButton::Tapped
    } else {
        PrimaryButton::Up
    }
}

pub fn focus_window(window: *mut c_void) {
    if let Some(hwnd) = hwnd(window) {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
        }
    }
}

pub fn hide_panel(window: *mut c_void) {
    if let Some(hwnd) = hwnd(window) {
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
}

pub fn is_panel_key(window: *mut c_void) -> bool {
    hwnd(window)
        .map(|hwnd| unsafe { GetForegroundWindow() } == hwnd)
        .unwrap_or(false)
}

/// Whether the pointer is over our own window. A click on the action bar is a command for
/// RiboTran, not a new selection in the application behind it, and the release that runs it
/// must not be read back as one.
pub fn pointer_over_panel(window: *mut c_void) -> bool {
    let Some(hwnd) = hwnd(window) else {
        return false;
    };
    let Some(rect) = window_rect(hwnd) else {
        return false;
    };
    let mut point = POINT::default();
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        return false;
    }
    point.x >= rect.left && point.x <= rect.right && point.y >= rect.top && point.y <= rect.bottom
}

/// Move the panel so its top-left corner sits where the design puts it, leaving the size
/// to `Window::resize`: that keeps this corner, so the frame can grow into the panel's full
/// height without rising over the text it is translating.
fn set_top_left(hwnd: HWND, x: f64, y: f64) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            x.round() as i32,
            y.round() as i32,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Place the panel near the pointer's screen, matching the macOS build's 80% anchor.
pub fn position_panel_at_mouse(
    window: *mut c_void,
    width: f64,
    height: f64,
) -> Option<ScreenFrame> {
    let hwnd = hwnd(window)?;
    let screen = screen_at_mouse()?;
    let scale = screen.scale;
    let x = screen.x + (screen.width - width * scale) / 2.0;
    let y = (screen.y + screen.height * 0.8 - height * scale).max(screen.y);
    set_top_left(hwnd, x, y);
    Some(screen)
}

/// Place the panel next to a selection instead of at the pointer's 80% anchor. The
/// Accessibility rectangle is already physical top-left pixels, so only the panel size has
/// to be scaled.
pub fn position_panel_near(
    window: *mut c_void,
    anchor: crate::ax::AxRect,
    width: f64,
    height: f64,
) -> Option<ScreenFrame> {
    let hwnd = hwnd(window)?;
    let centre = POINT {
        x: (anchor.x + anchor.width / 2.0).round() as i32,
        y: (anchor.y + anchor.height / 2.0).round() as i32,
    };
    let monitor = unsafe { MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST) };
    let mut screen = monitor_frame(monitor)?;
    screen.scale = scale_for_screen_rect(anchor.x, anchor.y, anchor.width, anchor.height);
    let size = (width * screen.scale, height * screen.scale);
    let (x, y) = place_near(anchor, size, screen, 8.0 * screen.scale);
    set_top_left(hwnd, x, y);
    Some(screen)
}

/// Keep the panel's bottom edge on the work area once it grows to `height`, without
/// moving a panel that is taller than the screen above the top of it.
pub fn fit_panel_height(window: *mut c_void, height: f64) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    let Some(rect) = window_rect(hwnd) else {
        return;
    };
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let Some(screen) = monitor_frame(monitor) else {
        return;
    };
    let scale = scale_for(hwnd);
    let height = (height * scale).round();
    let lowest = (screen.y + screen.height - height).max(screen.y);
    let y = (rect.top as f64).min(lowest);
    if (y - rect.top as f64).abs() > 0.5 {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                rect.left,
                y.round() as i32,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

/// Where a `width` by `height` rectangle goes next to `anchor`, in top-left origin
/// coordinates: below the selection by default, above when the bottom of the work area is
/// too close, and clamped into the work area on both axes.
fn place_near(
    anchor: crate::ax::AxRect,
    (width, height): (f64, f64),
    area: ScreenFrame,
    gap: f64,
) -> (f64, f64) {
    let lowest = (area.y + area.height - height).max(area.y);
    let below = anchor.y + anchor.height + gap;
    let above = anchor.y - gap - height;
    let y = if below <= lowest {
        below
    } else if above >= area.y {
        above
    } else {
        lowest
    };
    let y = y.clamp(area.y, lowest);
    let rightmost = (area.x + area.width - width).max(area.x);
    let x = (anchor.x + anchor.width / 2.0 - width / 2.0).clamp(area.x, rightmost);
    (x, y)
}

fn monitor_frame(monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<ScreenFrame> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let work = info.rcWork;
    Some(ScreenFrame {
        x: work.left as f64,
        y: work.top as f64,
        width: (work.right - work.left) as f64,
        height: (work.bottom - work.top) as f64,
        scale: 1.0,
    })
}

pub fn screen_at_mouse() -> Option<ScreenFrame> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok()?;
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let mut frame = monitor_frame(monitor)?;
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    if unsafe {
        windows::Win32::UI::HiDpi::GetDpiForMonitor(
            monitor,
            windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI,
            &mut dpi_x,
            &mut dpi_y,
        )
    }
    .is_ok()
        && dpi_x > 0
    {
        frame.scale = dpi_x as f64 / 96.0;
    } else {
        frame.scale = main_screen_scale();
    }
    Some(frame)
}

/// The scale of the display that a screen rectangle sits on, judged from its centre. The
/// layer reads its source rectangles in physical pixels and draws them in logical ones.
pub fn scale_for_screen_rect(x: f64, y: f64, width: f64, height: f64) -> f64 {
    let point = POINT {
        x: (x + width / 2.0).round() as i32,
        y: (y + height / 2.0).round() as i32,
    };
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    if unsafe {
        windows::Win32::UI::HiDpi::GetDpiForMonitor(
            monitor,
            windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI,
            &mut dpi_x,
            &mut dpi_y,
        )
    }
    .is_ok()
        && dpi_x > 0
    {
        dpi_x as f64 / 96.0
    } else {
        main_screen_scale()
    }
}

/// The pointer in Accessibility coordinates: the virtual desktop's top-left origin,
/// y increasing downward. Windows already reports that coordinate space.
pub fn mouse_location_ax() -> Option<(f64, f64)> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((point.x as f64, point.y as f64))
}

pub fn primary_screen_height() -> f64 {
    unsafe { GetSystemMetrics(SM_CYSCREEN) as f64 }
}

/// The overlay never takes focus and never intercepts clicks.
pub fn configure_overlay(window: *mut c_void) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let style =
            style | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let disabled = windows::core::BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disabled as *const _ as *const c_void,
            size_of::<windows::core::BOOL>() as u32,
        );
    }
}

pub fn set_overlay_frame(window: *mut c_void, x: f64, y: f64, width: f64, height: f64) {
    if let Some(hwnd) = hwnd(window) {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x.round() as i32,
                y.round() as i32,
                width.round() as i32,
                height.round() as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            // GPUI draws in the client area, which sits inside the window's invisible
            // resize border; grow the window by that border so the client area itself
            // lands on the source rectangle.
            let (inset_left, inset_top, inset_right, inset_bottom) =
                match (window_rect(hwnd), client_inset(hwnd)) {
                    (Some(frame), Some((origin, client))) => (
                        (origin.x - frame.left) as f64,
                        (origin.y - frame.top) as f64,
                        (frame.right - origin.x - client.right) as f64,
                        (frame.bottom - origin.y - client.bottom) as f64,
                    ),
                    _ => (0.0, 0.0, 0.0, 0.0),
                };
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                (x - inset_left).round() as i32,
                (y - inset_top).round() as i32,
                (width + inset_left + inset_right).round() as i32,
                (height + inset_top + inset_bottom).round() as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

/// The client area's on-screen origin and size, for measuring the window border around it.
fn client_inset(hwnd: HWND) -> Option<(POINT, RECT)> {
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
        return None;
    }
    let mut origin = POINT::default();
    if !unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool() {
        return None;
    }
    Some((origin, client))
}

pub fn show_overlay(window: *mut c_void) {
    if let Some(hwnd) = hwnd(window) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

pub fn hide_overlay(window: *mut c_void) {
    if let Some(hwnd) = hwnd(window) {
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
}

pub fn main_screen_scale() -> f64 {
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() };
    if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 }
}

/// The accessibility rectangle uses physical top-left screen coordinates, which is the
/// same space as the overlay's Win32 frame. macOS has to flip its bottom-left origin.
pub fn overlay_frame_for_ax(rect: crate::ax::AxRect) -> (f64, f64, f64, f64) {
    (rect.x, rect.y, rect.width, rect.height)
}

pub fn reduce_motion() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled = 1i32;
    // SPI_GETCLIENTAREAANIMATION writes a Win32 BOOL into the supplied buffer.
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            Default::default(),
        )
        .is_ok()
            && enabled == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ax::AxRect;

    #[test]
    fn hidden_bar_becomes_topmost_without_activation() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, IsWindowVisible, WS_POPUP,
        };
        use windows::core::w;

        // A private off-screen window exercises the real Win32 styles without
        // covering the desktop or depending on any foreground application.
        unsafe {
            let bar = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                -30000,
                -30000,
                10,
                10,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let shown = show_panel_passive(bar.0);
            let style = GetWindowLongPtrW(bar, GWL_EXSTYLE) as u32;
            let visible = IsWindowVisible(bar).as_bool();
            let active = GetForegroundWindow() == bar;
            DestroyWindow(bar).unwrap();
            assert!(shown && visible && !active);
            assert_ne!(style & WS_EX_TOPMOST.0, 0);
            assert_ne!(style & WS_EX_NOACTIVATE.0, 0);
        }
    }

    fn area() -> ScreenFrame {
        ScreenFrame {
            x: 0.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0,
            scale: 1.0,
        }
    }

    fn anchor(x: f64, y: f64, width: f64, height: f64) -> AxRect {
        AxRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn sits_below_the_selection() {
        let (x, y) = place_near(
            anchor(600.0, 100.0, 200.0, 20.0),
            (800.0, 300.0),
            area(),
            8.0,
        );
        assert_eq!((x, y), (300.0, 128.0));
    }

    #[test]
    fn flips_above_near_the_bottom() {
        let (x, y) = place_near(
            anchor(600.0, 800.0, 200.0, 20.0),
            (800.0, 300.0),
            area(),
            8.0,
        );
        assert_eq!((x, y), (300.0, 492.0));
    }

    #[test]
    fn stays_inside_the_right_edge() {
        let (x, _) = place_near(
            anchor(1400.0, 100.0, 30.0, 20.0),
            (800.0, 300.0),
            area(),
            8.0,
        );
        assert_eq!(x, 640.0);
    }

    #[test]
    fn taller_than_the_screen_pins_to_the_top() {
        let (_, y) = place_near(
            anchor(600.0, 400.0, 200.0, 20.0),
            (800.0, 1000.0),
            area(),
            8.0,
        );
        assert_eq!(y, 0.0);
    }
}
