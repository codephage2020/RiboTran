//! Region capture for screenshot translation.
//!
//! A topmost borderless window displays the frozen desktop while the user drags
//! a rectangle. Once the overlay closes, we crop the frozen image and save the
//! selected region with a small margin as a PNG for OCR.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection,
    CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, FrameRect, GdiFlush, GetDC, HBITMAP, HBRUSH, HDC, HGDIOBJ, InvalidateRect,
    PAINTSTRUCT, ReleaseDC, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetClientRect, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IDC_CROSS,
    LoadCursorW, MSG, RegisterClassW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_SHOW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, UnregisterClassW, WM_CLOSE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("已取消")]
    Cancelled,
    #[error("截图失败：{0}")]
    Failed(String),
}

/// A 32-bit top-down bitmap selected into its own memory DC.
///
/// `StretchDIBits` misreads source rectangles for top-down `BITMAPINFO`s; behind a DC,
/// `BitBlt` needs no orientation guesswork.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    byte_len: usize,
    width: i32,
    height: i32,
}

fn surface_byte_len(width: i32, height: i32) -> Option<usize> {
    if width <= 0 || height <= 0 {
        return None;
    }
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)
}

impl Surface {
    fn new(reference: HDC, width: i32, height: i32) -> Option<Self> {
        let byte_len = surface_byte_len(width, height)?;
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        // Negative height asks for a top-down bitmap, matching screen coordinates.
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB.0;
        let mut bits = std::ptr::null_mut();
        // SAFETY: the header describes the requested bitmap; `bits` receives its pixels.
        let bitmap =
            unsafe { CreateDIBSection(Some(reference), &info, DIB_RGB_COLORS, &mut bits, None, 0) }
                .ok()?;
        if bits.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            return None;
        }
        // SAFETY: the bitmap is deleted on every path that does not return a surface.
        let dc = unsafe { CreateCompatibleDC(Some(reference)) };
        if dc.0.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            return None;
        }
        // SAFETY: `dc` was just created and owns no other bitmap.
        let previous = unsafe { SelectObject(dc, HGDIOBJ(bitmap.0)) };
        if previous.0.is_null() || previous.0 as isize == -1 {
            unsafe {
                let _ = DeleteDC(dc);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            previous,
            bits: bits.cast::<u8>(),
            byte_len,
            width,
            height,
        })
    }

    fn pixels(&self) -> &[u8] {
        // SAFETY: the DIB section owns `byte_len` bytes until it is deleted.
        unsafe { std::slice::from_raw_parts(self.bits, self.byte_len) }
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `pixels`, and this is the only live borrow of the buffer.
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.byte_len) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: the surface owns these handles; the DC is emptied before it is deleted.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
        }
    }
}

struct FrozenScreen {
    origin_x: i32,
    origin_y: i32,
    screen: Surface,
    /// The same pixels at 55% brightness, drawn outside the selection.
    ///
    /// `AlphaBlend` with a constant alpha silently draws nothing on some machines, so the
    /// shade ships as real pixels and is blitted with `SRCCOPY`.
    dimmed: Surface,
}

/// Screen-space selection: x, y, width, height.
type CaptureRect = (i32, i32, i32, i32);

fn point_from_lparam(lparam: LPARAM) -> POINT {
    let x = (lparam.0 & 0xffff) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
    POINT { x, y }
}

fn freeze_screen(
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
) -> Result<FrozenScreen, CaptureError> {
    // SAFETY: every handle is created and released within this function, and the two
    // surfaces are moved out together, keeping their DCs alive for the window and the crop.
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return Err(CaptureError::Failed("无法读取屏幕".to_string()));
        }
        let frozen = (|| {
            let surface = Surface::new(screen, width, height)
                .ok_or_else(|| CaptureError::Failed("无法创建截图缓冲区".to_string()))?;
            BitBlt(
                surface.dc,
                0,
                0,
                width,
                height,
                Some(screen),
                origin_x,
                origin_y,
                SRCCOPY,
            )
            .map_err(|_| CaptureError::Failed("无法读取屏幕像素".to_string()))?;
            let _ = GdiFlush();
            let mut dimmed = Surface::new(screen, width, height)
                .ok_or_else(|| CaptureError::Failed("无法创建截图缓冲区".to_string()))?;
            dim_into(surface.pixels(), dimmed.pixels_mut());
            let _ = GdiFlush();
            Ok(FrozenScreen {
                origin_x,
                origin_y,
                screen: surface,
                dimmed,
            })
        })();
        let _ = ReleaseDC(None, screen);
        frozen
    }
}

/// Scale every colour channel to 55% for the shaded outside of the selection.
fn dim_into(source: &[u8], target: &mut [u8]) {
    for (pixel, dimmed) in source
        .as_chunks::<4>()
        .0
        .iter()
        .zip(target.as_chunks_mut::<4>().0)
    {
        dimmed[0] = (u16::from(pixel[0]) * 140 / 255) as u8;
        dimmed[1] = (u16::from(pixel[1]) * 140 / 255) as u8;
        dimmed[2] = (u16::from(pixel[2]) * 140 / 255) as u8;
        dimmed[3] = pixel[3];
    }
}

struct SelectionState {
    dragging: bool,
    start: POINT,
    current: POINT,
    rect: Option<RECT>,
    done: bool,
    cancelled: bool,
    screen_dc: HDC,
    dimmed_dc: HDC,
    width: i32,
    height: i32,
}

impl SelectionState {
    fn new(frozen: &FrozenScreen) -> Self {
        Self {
            dragging: false,
            start: POINT::default(),
            current: POINT::default(),
            rect: None,
            done: false,
            cancelled: false,
            screen_dc: frozen.screen.dc,
            dimmed_dc: frozen.dimmed.dc,
            width: frozen.screen.width,
            height: frozen.screen.height,
        }
    }

    fn selection_rect(&self) -> Option<RECT> {
        if !self.dragging {
            return self.rect;
        }
        let left = self.start.x.min(self.current.x);
        let top = self.start.y.min(self.current.y);
        let right = self.start.x.max(self.current.x);
        let bottom = self.start.y.max(self.current.y);
        (right - left >= 2 && bottom - top >= 2).then_some(RECT {
            left,
            top,
            right,
            bottom,
        })
    }
}

/// Copy one `area` of a frozen surface onto the same area of the window.
///
/// The window sits exactly over the virtual desktop, so client coordinates are also
/// bitmap coordinates and no scaling is involved.
fn blit_area(hdc: HDC, area: &RECT, source: HDC, width: i32, height: i32) {
    // Keep the area inside the surface in case the window ends up a little larger than
    // the desktop, which happens on mixed-DPI multi-monitor setups.
    let left = area.left.max(0);
    let top = area.top.max(0);
    let right = area.right.min(width);
    let bottom = area.bottom.min(height);
    if right <= left || bottom <= top {
        return;
    }
    // SAFETY: both DCs are alive for the duration of the call, and the clip above keeps
    // the source rectangle inside the surface.
    let _ = unsafe {
        BitBlt(
            hdc,
            left,
            top,
            right - left,
            bottom - top,
            Some(source),
            left,
            top,
            SRCCOPY,
        )
    };
}

/// The four bands of `client` lying outside `selection`: above, below, left and right.
fn outside_rects(client: &RECT, selection: &RECT) -> [RECT; 4] {
    [
        RECT {
            left: client.left,
            top: client.top,
            right: client.right,
            bottom: selection.top,
        },
        RECT {
            left: client.left,
            top: selection.bottom,
            right: client.right,
            bottom: client.bottom,
        },
        RECT {
            left: client.left,
            top: selection.top,
            right: selection.left,
            bottom: selection.bottom,
        },
        RECT {
            left: selection.right,
            top: selection.top,
            right: client.right,
            bottom: selection.bottom,
        },
    ]
}

unsafe extern "system" fn selection_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` holds the `SelectionState` created by `select_region`; it
    // outlives the window and is reclaimed after the message loop exits.
    let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SelectionState };
    match message {
        WM_LBUTTONDOWN => {
            if !state.is_null() {
                let point = point_from_lparam(lparam);
                unsafe {
                    (*state).dragging = true;
                    (*state).start = point;
                    (*state).current = point;
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !state.is_null() && unsafe { (*state).dragging } {
                unsafe {
                    (*state).current = point_from_lparam(lparam);
                }
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if !state.is_null() {
                unsafe {
                    let point = point_from_lparam(lparam);
                    (*state).current = point;
                    // Compute while `dragging` is still true; otherwise `selection_rect`
                    // returns the previous (empty) rectangle.
                    let rect = (*state).selection_rect();
                    (*state).dragging = false;
                    (*state).rect = rect;
                    (*state).done = true;
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            if !state.is_null() {
                unsafe {
                    (*state).cancelled = true;
                    (*state).done = true;
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 && !state.is_null() {
                unsafe {
                    (*state).cancelled = true;
                    (*state).done = true;
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
            let mut client = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut client) };
            if !state.is_null() {
                let screen_dc = unsafe { (*state).screen_dc };
                let dimmed_dc = unsafe { (*state).dimmed_dc };
                let width = unsafe { (*state).width };
                let height = unsafe { (*state).height };
                match unsafe { (*state).selection_rect() } {
                    Some(rect) => {
                        // Shade everything but the selection, then draw the selection at
                        // full brightness.
                        for band in outside_rects(&client, &rect) {
                            blit_area(hdc, &band, dimmed_dc, width, height);
                        }
                        blit_area(hdc, &rect, screen_dc, width, height);
                        let frame = unsafe { CreateSolidBrush(COLORREF(0x00FF_FFFF)) };
                        if !frame.0.is_null() {
                            unsafe {
                                let _ = FrameRect(hdc, &rect, frame);
                                let _ = DeleteObject(HGDIOBJ(frame.0));
                            }
                        }
                    }
                    // Before the drag starts, show the desktop unchanged, the way the
                    // system pickers do; the crosshair and the hint line say what to do.
                    None => blit_area(hdc, &client, screen_dc, width, height),
                }
            }
            let mut hint: Vec<u16> = "拖动选择区域 · 右键或 Esc 取消".encode_utf16().collect();
            let mut hint_rect = RECT {
                left: 0,
                top: 24,
                right: client.right,
                bottom: 64,
            };
            unsafe {
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x00F0_F0F0));
                DrawTextW(
                    hdc,
                    &mut hint,
                    &mut hint_rect,
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                );
            }
            let _ = unsafe { EndPaint(hwnd, &paint) };
            LRESULT(0)
        }
        WM_CLOSE | WM_DESTROY => {
            if !state.is_null() {
                unsafe {
                    if !(*state).done {
                        (*state).cancelled = true;
                        (*state).done = true;
                    }
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

struct DpiAwarenessGuard(DPI_AWARENESS_CONTEXT);

impl DpiAwarenessGuard {
    fn per_monitor_v2() -> Self {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        Self(previous)
    }
}

impl Drop for DpiAwarenessGuard {
    fn drop(&mut self) {
        // NULL indicates SetThreadDpiAwarenessContext failed; note that -1 is the
        // valid DPI_AWARENESS_CONTEXT_UNAWARE sentinel, so check only for NULL.
        if !self.0.0.is_null() {
            unsafe {
                let _ = SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

struct ClassRegistration {
    class_name: PCWSTR,
    instance: HINSTANCE,
    registered: bool,
}

impl Drop for ClassRegistration {
    fn drop(&mut self) {
        if self.registered {
            unsafe {
                let _ = UnregisterClassW(self.class_name, Some(self.instance));
            }
        }
    }
}

fn select_region() -> Result<(CaptureRect, FrozenScreen), CaptureError> {
    let _dpi = DpiAwarenessGuard::per_monitor_v2();
    let origin_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let origin_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if width <= 0 || height <= 0 {
        return Err(CaptureError::Failed("找不到可截图的显示器".to_string()));
    }
    let frozen = freeze_screen(origin_x, origin_y, width, height)?;
    let instance = unsafe { GetModuleHandleW(None) }
        .map_err(|error| CaptureError::Failed(error.to_string()))?;
    let instance = HINSTANCE(instance.0);
    let class_name = w!("RiboTranRegionCapture");
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(selection_window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: Default::default(),
        hCursor: unsafe { LoadCursorW(None, IDC_CROSS) }.unwrap_or_default(),
        hbrBackground: HBRUSH::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: class_name,
    };
    let atom = unsafe { RegisterClassW(&class) };
    let _class_guard = ClassRegistration {
        class_name,
        instance,
        registered: atom != 0,
    };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name,
            w!("RiboTran 截图翻译"),
            WS_POPUP,
            origin_x,
            origin_y,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )
    }
    .map_err(|error| CaptureError::Failed(error.to_string()))?;

    let state = Box::into_raw(Box::new(SelectionState::new(&frozen)));
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        SetCapture(hwnd);
        let _ = SetFocus(Some(hwnd));
    }

    let mut message = MSG::default();
    loop {
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if result.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        if unsafe { (*state).done } {
            break;
        }
    }
    unsafe {
        let _ = ReleaseCapture();
        let done = (*state).done;
        let cancelled = (*state).cancelled;
        let rect = (*state).rect;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        drop(Box::from_raw(state));
        if !done || cancelled {
            return Err(CaptureError::Cancelled);
        }
        let Some(rect) = rect else {
            return Err(CaptureError::Cancelled);
        };
        if rect.right - rect.left < 2 || rect.bottom - rect.top < 2 {
            return Err(CaptureError::Cancelled);
        }
        // The selection was drawn in client coordinates; the frozen screen has the same
        // origin, so these are also the crop coordinates.
        Ok((
            (
                origin_x + rect.left,
                origin_y + rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            ),
            frozen,
        ))
    }
}

fn padded_crop_bounds(
    (x, y, width, height): CaptureRect,
    (origin_x, origin_y, surface_width, surface_height): CaptureRect,
    pad: i32,
) -> Option<CaptureRect> {
    let left = x.saturating_sub(pad).max(origin_x);
    let top = y.saturating_sub(pad).max(origin_y);
    let right = x
        .saturating_add(width)
        .saturating_add(pad)
        .min(origin_x.saturating_add(surface_width));
    let bottom = y
        .saturating_add(height)
        .saturating_add(pad)
        .min(origin_y.saturating_add(surface_height));
    (right > left && bottom > top).then_some((left, top, right - left, bottom - top))
}

/// Crop the frozen desktop instead of taking a second screenshot. The macOS region picker
/// also returns the pixels the user saw when the selection started, not the live screen.
fn crop_frozen(
    frozen: &FrozenScreen,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<Vec<u8>, CaptureError> {
    let full_width = frozen.screen.width;
    let full_height = frozen.screen.height;
    let bits = frozen.screen.pixels();
    let left = (x - frozen.origin_x).clamp(0, full_width);
    let top = (y - frozen.origin_y).clamp(0, full_height);
    let right = left.saturating_add(width).clamp(0, full_width);
    let bottom = top.saturating_add(height).clamp(0, full_height);
    if right <= left || bottom <= top {
        return Err(CaptureError::Failed("截图区域不在桌面内".to_string()));
    }
    let capacity = surface_byte_len(right - left, bottom - top)
        .ok_or_else(|| CaptureError::Failed("截图尺寸溢出".to_string()))?;
    let mut rgba = Vec::with_capacity(capacity);
    for row in top..bottom {
        let row_offset = (row as usize) * (full_width as usize);
        let start = (row_offset + left as usize) * 4;
        let end = (row_offset + right as usize) * 4;
        for pixel in bits[start..end].as_chunks::<4>().0 {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
    }
    Ok(rgba)
}

fn write_png(path: &PathBuf, rgba: &[u8], width: i32, height: i32) -> Result<(), CaptureError> {
    let file =
        std::fs::File::create(path).map_err(|error| CaptureError::Failed(error.to_string()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|error| CaptureError::Failed(error.to_string()))?;
    writer
        .write_image_data(rgba)
        .map_err(|error| CaptureError::Failed(error.to_string()))?;
    Ok(())
}

pub fn capture_interactively() -> Result<PathBuf, CaptureError> {
    let ((x, y, width, height), frozen) = select_region()?;
    // A tight drag can clip the glyphs' top and bottom rows; the OCR engine needs a few
    // pixels of margin around the text. Expand inside the frozen desktop.
    let (left, top, width, height) = padded_crop_bounds(
        (x, y, width, height),
        (
            frozen.origin_x,
            frozen.origin_y,
            frozen.screen.width,
            frozen.screen.height,
        ),
        12,
    )
    .ok_or_else(|| CaptureError::Failed("截图区域不在桌面内".to_string()))?;
    let pixels = crop_frozen(&frozen, left, top, width, height)?;
    let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "ribotran-capture-{}-{}-{seq}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0)
    ));
    if let Err(error) = write_png(&path, &pixels, width, height) {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_rect_is_computed_before_dragging_is_cleared() {
        let state = SelectionState {
            dragging: true,
            start: POINT { x: 10, y: 20 },
            current: POINT { x: 110, y: 80 },
            rect: None,
            done: false,
            cancelled: false,
            screen_dc: HDC::default(),
            dimmed_dc: HDC::default(),
            width: 200,
            height: 100,
        };
        let rect = state.selection_rect().expect("a drag has a rectangle");
        assert_eq!(rect.left, 10);
        assert_eq!(rect.top, 20);
        assert_eq!(rect.right, 110);
        assert_eq!(rect.bottom, 80);
    }

    #[test]
    fn a_click_without_movement_is_not_a_capture() {
        let state = SelectionState {
            dragging: true,
            start: POINT { x: 10, y: 20 },
            current: POINT { x: 11, y: 21 },
            rect: None,
            done: false,
            cancelled: false,
            screen_dc: HDC::default(),
            dimmed_dc: HDC::default(),
            width: 200,
            height: 100,
        };
        assert!(state.selection_rect().is_none());
    }

    #[test]
    fn the_shade_copy_dims_colour_but_keeps_alpha() {
        let source = [200u8, 100, 50, 255, 0, 0, 0, 0];
        let mut dimmed = [0u8; 8];
        dim_into(&source, &mut dimmed);
        assert_eq!(dimmed, [109, 54, 27, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn shading_around_a_selection_covers_the_client_without_overlap() {
        let client = RECT {
            left: 0,
            top: 0,
            right: 200,
            bottom: 100,
        };
        let selection = RECT {
            left: 40,
            top: 20,
            right: 120,
            bottom: 60,
        };
        let bands = outside_rects(&client, &selection);
        let area: i32 = bands
            .iter()
            .map(|band| (band.right - band.left).max(0) * (band.bottom - band.top).max(0))
            .sum();
        let selected = (selection.right - selection.left) * (selection.bottom - selection.top);
        assert_eq!(area, client.right * client.bottom - selected);
        for band in bands {
            // Nothing may be shaded inside the selection, or the crop would look dimmed.
            let horizontal_overlap = band.left < selection.right && band.right > selection.left;
            let vertical_overlap = band.top < selection.bottom && band.bottom > selection.top;
            assert!(!(horizontal_overlap && vertical_overlap));
        }
    }

    #[test]
    fn surface_byte_len_rejects_non_positive_and_overflowing_sizes() {
        assert_eq!(surface_byte_len(1920, 1080), Some(1920 * 1080 * 4));
        assert_eq!(surface_byte_len(0, 100), None);
        assert_eq!(surface_byte_len(-10, 100), None);
    }

    #[test]
    fn padded_crop_clamps_to_negative_origin_virtual_desktop() {
        let desktop = (-1280, -80, 2560, 1440);
        assert_eq!(
            padded_crop_bounds((-1280, -80, 100, 40), desktop, 12),
            Some((-1280, -80, 112, 52))
        );
        assert_eq!(
            padded_crop_bounds((1250, 1340, 30, 20), desktop, 12),
            Some((1238, 1328, 42, 32))
        );
    }
}
