//! The clipboard fallback and image copy.
//!
//! The macOS implementation restores every pasteboard item after a synthetic copy. On
//! Windows the clipboard is a format list owned by one process at a time, so this module
//! snapshots every HGLOBAL format (and bitmaps) and puts them back with the Win32
//! clipboard API. That keeps the user's original clipboard intact when RiboTran uses
//! Ctrl+C to read a selection that UI Automation could not expose.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DeleteObject, HGDIOBJ};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_BITMAP, CF_DIB, CF_DSPBITMAP, CF_DSPENHMETAFILE, CF_DSPMETAFILEPICT, CF_ENHMETAFILE,
    CF_GDIOBJFIRST, CF_GDIOBJLAST, CF_METAFILEPICT, CF_OWNERDISPLAY, CF_PALETTE, CF_PRIVATEFIRST,
    CF_PRIVATELAST, CF_UNICODETEXT,
};
use windows::Win32::UI::WindowsAndMessaging::{CopyImage, IMAGE_BITMAP, LR_CREATEDIBSECTION};

use crate::keys;

fn open_clipboard() -> bool {
    for _ in 0..40 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

fn global_bytes(handle: HANDLE) -> Option<Vec<u8>> {
    if handle.0.is_null() {
        return None;
    }
    let global = HGLOBAL(handle.0);
    let size = unsafe { GlobalSize(global) };
    if size == 0 {
        return None;
    }
    let pointer = unsafe { GlobalLock(global) };
    if pointer.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(pointer as *const u8, size) }.to_vec();
    let _ = unsafe { GlobalUnlock(global) };
    Some(bytes)
}

fn alloc_global(bytes: &[u8]) -> Option<HGLOBAL> {
    if bytes.is_empty() {
        return None;
    }
    let global = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.ok()?;
    let pointer = unsafe { GlobalLock(global) };
    if pointer.is_null() {
        let _ = unsafe { GlobalFree(Some(global)) };
        return None;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer as *mut u8, bytes.len());
    }
    let _ = unsafe { GlobalUnlock(global) };
    Some(global)
}

fn is_non_global_format(format: u32) -> bool {
    format == CF_ENHMETAFILE.0 as u32
        || format == CF_METAFILEPICT.0 as u32
        || format == CF_PALETTE.0 as u32
        || format == CF_OWNERDISPLAY.0 as u32
        || format == CF_DSPBITMAP.0 as u32
        || format == CF_DSPMETAFILEPICT.0 as u32
        || format == CF_DSPENHMETAFILE.0 as u32
        || (CF_PRIVATEFIRST.0 as u32..=CF_PRIVATELAST.0 as u32).contains(&format)
        || (CF_GDIOBJFIRST.0 as u32..=CF_GDIOBJLAST.0 as u32).contains(&format)
}

// A newer clipboard entry may supersede a snapshot before it is restored.
#[derive(Debug)]
struct Bitmap(std::cell::Cell<Option<isize>>);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if let Some(raw) = self.0.take() {
            // SAFETY: CopyImage created a private bitmap that was never handed back.
            let _ = unsafe { DeleteObject(HGDIOBJ(raw as *mut core::ffi::c_void)) };
        }
    }
}

#[derive(Debug)]
enum Payload {
    Global(Vec<u8>),
    Bitmap(Bitmap),
}

#[derive(Debug)]
struct ClipboardItem {
    format: u32,
    payload: Payload,
}

#[derive(Debug, Default)]
pub struct PasteboardSnapshot {
    pub change_count: isize,
    captured: bool,
    items: Vec<ClipboardItem>,
}

impl PasteboardSnapshot {
    pub fn take() -> Self {
        if !open_clipboard() {
            return Self {
                change_count: change_count(),
                captured: false,
                items: Vec::new(),
            };
        }
        let change_count = change_count();
        let mut items = Vec::new();
        let mut format = 0u32;
        loop {
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            let payload = match format {
                f if f == CF_BITMAP.0 as u32 => {
                    match unsafe { GetClipboardData(CF_BITMAP.0 as u32) }
                        .ok()
                        .filter(|handle| !handle.0.is_null())
                    {
                        Some(handle) => {
                            unsafe { CopyImage(handle, IMAGE_BITMAP, 0, 0, LR_CREATEDIBSECTION) }
                                .ok()
                                .filter(|copy| !copy.0.is_null())
                                .map(|copy| Payload::Bitmap(Bitmap(Some(copy.0 as isize).into())))
                        }
                        None => None,
                    }
                }
                f if is_non_global_format(f) => {
                    // These formats own GDI/private handles rather than plain HGLOBAL
                    // memory. Restoring raw bytes or touching them with GlobalLock is unsafe.
                    None
                }
                _ => unsafe { GetClipboardData(format) }
                    .ok()
                    .and_then(global_bytes)
                    .map(Payload::Global),
            };
            if let Some(payload) = payload {
                items.push(ClipboardItem { format, payload });
            }
        }
        let _ = unsafe { CloseClipboard() };
        Self {
            change_count,
            captured: true,
            items,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn restore(&self) {
        self.restore_matching(None);
    }

    fn restore_matching(&self, expected: Option<isize>) -> bool {
        if !self.captured || !open_clipboard() {
            return false;
        }
        // Compare under the clipboard lock, including after any OpenClipboard retries.
        if expected.is_some_and(|count| change_count() != count) {
            let _ = unsafe { CloseClipboard() };
            return false;
        }
        if unsafe { EmptyClipboard() }.is_err() {
            let _ = unsafe { CloseClipboard() };
            return false;
        }
        for item in &self.items {
            match &item.payload {
                Payload::Global(bytes) => {
                    if let Some(global) = alloc_global(bytes) {
                        let handle = HANDLE(global.0);
                        if unsafe { SetClipboardData(item.format, Some(handle)) }.is_err() {
                            let _ = unsafe { GlobalFree(Some(global)) };
                        }
                    }
                }
                Payload::Bitmap(bitmap) => {
                    let Some(raw) = bitmap.0.take() else { continue };
                    let handle = HANDLE(raw as *mut core::ffi::c_void);
                    if unsafe { SetClipboardData(CF_BITMAP.0 as u32, Some(handle)) }.is_err() {
                        unsafe {
                            let _ = DeleteObject(HGDIOBJ(handle.0));
                        }
                    }
                }
            }
        }
        let _ = unsafe { CloseClipboard() };
        true
    }
}

pub fn change_count() -> isize {
    unsafe { GetClipboardSequenceNumber() as isize }
}

pub fn read_text() -> Option<String> {
    if !open_clipboard() {
        return None;
    }
    let text = unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) }
        .ok()
        .and_then(global_bytes)
        .map(|bytes| {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .take_while(|unit| *unit != 0)
                .collect();
            String::from_utf16_lossy(&units)
        });
    let _ = unsafe { CloseClipboard() };
    text
}

pub(crate) fn try_write_text(text: &str) -> bool {
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let bytes: Vec<u8> = utf16.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    if !open_clipboard() {
        return false;
    }
    let mut written = false;
    if unsafe { EmptyClipboard() }.is_ok()
        && let Some(global) = alloc_global(&bytes)
    {
        let handle = HANDLE(global.0);
        if unsafe { SetClipboardData(CF_UNICODETEXT.0 as u32, Some(handle)) }.is_ok() {
            written = true;
        } else {
            let _ = unsafe { GlobalFree(Some(global)) };
        }
    }
    let _ = unsafe { CloseClipboard() };
    written
}

pub fn write_text(text: &str) {
    let _ = try_write_text(text);
}

pub fn clear() {
    if open_clipboard() {
        let _ = unsafe { EmptyClipboard() };
        let _ = unsafe { CloseClipboard() };
    }
}

fn decode_png(png: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    let (color, _) = (info.color_type, info.bit_depth);
    let pixels = &buffer[..info.buffer_size()];
    let capacity = usize::try_from(info.width)
        .ok()?
        .checked_mul(usize::try_from(info.height).ok()?)?
        .checked_mul(4)?;
    let mut rgba = Vec::with_capacity(capacity);
    match color {
        png::ColorType::Rgba => rgba.extend_from_slice(pixels),
        png::ColorType::Rgb => {
            for pixel in pixels.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for value in pixels {
                rgba.extend_from_slice(&[*value, *value, *value, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for pixel in pixels.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some((info.width as usize, info.height as usize, rgba))
}

/// Put a PNG on the clipboard as CF_DIB. The TIFF representation is a macOS
/// pasteboard convenience and is unused here; the argument stays for API parity.
pub fn write_image(png: &[u8], _tiff: &[u8]) {
    let Some((width, height, rgba)) = decode_png(png) else {
        return;
    };
    if width == 0 || height == 0 || width > i32::MAX as usize || height > i32::MAX as usize {
        return;
    }
    let result = arboard::Clipboard::new().and_then(|mut clipboard| {
        clipboard.set_image(arboard::ImageData {
            width,
            height,
            bytes: std::borrow::Cow::Owned(rgba.clone()),
        })
    });
    if result.is_ok() {
        return;
    }

    // Fallback: build a 32-bit top-down DIB and put it on the clipboard directly.
    let Some(pixel_bytes) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        return;
    };
    let mut header = BITMAPINFO::default();
    header.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    header.bmiHeader.biWidth = width as i32;
    header.bmiHeader.biHeight = -(height as i32);
    header.bmiHeader.biPlanes = 1;
    header.bmiHeader.biBitCount = 32;
    header.bmiHeader.biCompression = BI_RGB.0;
    let mut bgra = Vec::with_capacity(pixel_bytes);
    for pixel in rgba.as_chunks::<4>().0 {
        bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    let mut dib = Vec::with_capacity(size_of::<BITMAPINFOHEADER>() + bgra.len());
    dib.extend_from_slice(unsafe {
        std::slice::from_raw_parts(
            &header.bmiHeader as *const BITMAPINFOHEADER as *const u8,
            size_of::<BITMAPINFOHEADER>(),
        )
    });
    dib.extend_from_slice(&bgra);
    if !open_clipboard() {
        return;
    }
    if unsafe { EmptyClipboard() }.is_ok()
        && let Some(global) = alloc_global(&dib)
    {
        let handle = HANDLE(global.0);
        if unsafe { SetClipboardData(CF_DIB.0 as u32, Some(handle)) }.is_err() {
            let _ = unsafe { GlobalFree(Some(global)) };
        }
    }
    let _ = unsafe { CloseClipboard() };
}

/// Copy the frontmost application's selection with Ctrl+C, then restore the clipboard.
pub fn copy_selection() -> Option<String> {
    if keys::secure_input_enabled() {
        return None;
    }
    let snapshot = PasteboardSnapshot::take();
    if !keys::send_command_c() {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut copied = None;
    while Instant::now() < deadline {
        let observed = change_count();
        if observed != snapshot.change_count {
            copied = Some(observed);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let expected = copied?;
    let text = read_text();
    restore_if_unchanged(&snapshot, expected);
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

pub fn restore_if_unchanged(snapshot: &PasteboardSnapshot, expected_change_count: isize) -> bool {
    snapshot.restore_matching(Some(expected_change_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_non_global_gdi_and_private_clipboard_formats() {
        for format in [
            CF_ENHMETAFILE.0 as u32,
            CF_METAFILEPICT.0 as u32,
            CF_PALETTE.0 as u32,
            CF_OWNERDISPLAY.0 as u32,
            CF_DSPBITMAP.0 as u32,
            CF_DSPMETAFILEPICT.0 as u32,
            CF_DSPENHMETAFILE.0 as u32,
            CF_PRIVATEFIRST.0 as u32,
            CF_PRIVATELAST.0 as u32,
            CF_GDIOBJFIRST.0 as u32,
            CF_GDIOBJLAST.0 as u32,
        ] {
            assert!(is_non_global_format(format), "format {format}");
        }
        for format in [CF_UNICODETEXT.0 as u32, CF_DIB.0 as u32, 0xC000] {
            assert!(!is_non_global_format(format), "format {format}");
        }
    }

    #[test]
    fn uncaptured_snapshot_does_not_overwrite_clipboard() {
        let snapshot = PasteboardSnapshot::default();
        assert!(!snapshot.restore_matching(None));
    }
}
