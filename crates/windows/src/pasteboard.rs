//! The clipboard fallback and image copy.
//!
//! The macOS implementation restores every pasteboard item after a synthetic copy. On
//! Windows the clipboard is a format list owned by one process at a time, so this module
//! snapshots every HGLOBAL format (and bitmaps) and puts them back with the Win32
//! clipboard API. That keeps the user's original clipboard intact when RiboTran uses
//! Ctrl+C to read a selection that UI Automation could not expose.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError,
};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DeleteObject, HGDIOBJ};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_BITMAP, CF_DIB, CF_DSPBITMAP, CF_DSPENHMETAFILE, CF_DSPMETAFILEPICT, CF_ENHMETAFILE,
    CF_GDIOBJFIRST, CF_GDIOBJLAST, CF_LOCALE, CF_METAFILEPICT, CF_OEMTEXT, CF_OWNERDISPLAY,
    CF_PALETTE, CF_PRIVATEFIRST, CF_PRIVATELAST, CF_TEXT, CF_UNICODETEXT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CopyImage, CreateWindowExW, DestroyWindow, HWND_MESSAGE, IMAGE_BITMAP, LR_CREATEDIBSECTION,
    WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{PCWSTR, w};

use crate::keys;

// Serialize synthetic copies and temporary writes. Copying over a staged paste
// would restore the draft under a new sequence and orphan the user's snapshot.
static STAGED_PASTE: Mutex<Option<isize>> = Mutex::new(None);

// EmptyClipboard assigns the owner supplied to OpenClipboard. With a null owner,
// SetClipboardData can fail after the original data was already emptied.
// Use our own message-only window on the calling thread for writes. All handles
// are rendered eagerly, so the window can be destroyed after CloseClipboard.
struct ClipboardLock {
    window: Option<HWND>,
    open: bool,
}

impl ClipboardLock {
    fn read() -> Option<Self> {
        Self::open(None)
    }

    fn write() -> Option<Self> {
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR::null(),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .ok()?;
        Self::open(Some(window))
    }

    fn open(owner: Option<HWND>) -> Option<Self> {
        for _ in 0..40 {
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Some(Self {
                    window: owner,
                    open: true,
                });
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if let Some(window) = owner {
            let _ = unsafe { DestroyWindow(window) };
        }
        None
    }

    fn formats(&self) -> Option<Vec<u32>> {
        let mut formats = Vec::new();
        let mut format = 0;
        loop {
            // EnumClipboardFormats uses zero for both end-of-list and error.
            unsafe { SetLastError(ERROR_SUCCESS) };
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                return (unsafe { GetLastError() } == ERROR_SUCCESS).then_some(formats);
            }
            formats.push(format);
        }
    }

    /// Closing can add synthesized text formats and advance the sequence.
    /// Keep the one-use owner window alive across the close and recheck under
    /// a fresh lock. Another program can append a format without taking ownership.
    fn finish_staging(mut self, marker: Option<u32>, text: Option<&str>) -> Option<(isize, bool)> {
        let window = self.window?;
        unsafe { CloseClipboard() }.ok()?;
        self.open = false;
        let check = Self::read()?;
        let sequence = change_count();
        if sequence == 0
            || unsafe { GetClipboardOwner() }.ok() != Some(window)
            || !staged_formats_match(&check.formats()?, marker, text.is_some())
            || (text.is_some() && read_text_locked(&check).as_deref() != text)
            || change_count() != sequence
        {
            return None;
        }
        // An empty or marker-only write still needs its original data restored.
        Some((sequence, text.is_some()))
    }
}

fn staged_formats_match(formats: &[u32], marker: Option<u32>, written: bool) -> bool {
    (!written || marker.is_some())
        && marker.is_none_or(|id| formats.contains(&id))
        && formats.contains(&(CF_UNICODETEXT.0 as u32)) == written
        && formats.iter().all(|&id| {
            Some(id) == marker
                || (written
                    && [CF_UNICODETEXT, CF_TEXT, CF_OEMTEXT, CF_LOCALE]
                        .iter()
                        .any(|format| id == format.0 as u32))
        })
}

impl Drop for ClipboardLock {
    fn drop(&mut self) {
        if self.open {
            let _ = unsafe { CloseClipboard() };
        }
        if let Some(window) = self.window {
            let _ = unsafe { DestroyWindow(window) };
        }
    }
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

// Stage an independent handle for every format before allowing a temporary
// write. Restore transfers each handle to Windows exactly once. If the user
// copies something new first, we still own and must free these handles.
#[derive(Debug)]
struct ClipboardItem {
    format: u32,
    raw: std::cell::Cell<Option<isize>>,
}

impl ClipboardItem {
    fn capture(format: u32, _lock: &ClipboardLock) -> Option<Self> {
        // A non-memory format needs its own copy routine. Abandon a partial
        // snapshot rather than losing one representation of the user's copy.
        if is_non_global_format(format) {
            return None;
        }
        let handle = unsafe { GetClipboardData(format) }.ok()?;
        if format != CF_BITMAP.0 as u32 {
            return Self::from_bytes(format, &global_bytes(handle)?);
        }
        let bitmap = unsafe { CopyImage(handle, IMAGE_BITMAP, 0, 0, LR_CREATEDIBSECTION) }.ok()?;
        Some(Self {
            format,
            raw: Some(bitmap.0 as isize).into(),
        })
    }

    fn from_bytes(format: u32, bytes: &[u8]) -> Option<Self> {
        if format == 0 {
            return None;
        }
        Some(Self {
            format,
            raw: Some(alloc_global(bytes)?.0 as isize).into(),
        })
    }

    fn transfer(&self, _lock: &ClipboardLock) -> bool {
        let Some(raw) = self.raw.get() else {
            return false;
        };
        let handle = HANDLE(raw as *mut core::ffi::c_void);
        if unsafe { SetClipboardData(self.format, Some(handle)) }.is_err() {
            return false;
        }
        self.raw.set(None);
        true
    }
}

impl Drop for ClipboardItem {
    fn drop(&mut self) {
        if let Some(raw) = self.raw.take() {
            let pointer = raw as *mut core::ffi::c_void;
            if self.format == CF_BITMAP.0 as u32 {
                // SAFETY: CopyImage created a private bitmap.
                let _ = unsafe { DeleteObject(HGDIOBJ(pointer)) };
            } else {
                // SAFETY: Only copies allocated with GlobalAlloc enter this branch.
                let _ = unsafe { GlobalFree(Some(HGLOBAL(pointer))) };
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct PasteboardSnapshot {
    pub change_count: isize,
    captured: bool,
    items: Vec<ClipboardItem>,
}

impl PasteboardSnapshot {
    pub fn take() -> Self {
        let Some(lock) = ClipboardLock::read() else {
            return Self {
                change_count: change_count(),
                captured: false,
                items: Vec::new(),
            };
        };
        let observed = change_count();
        let items = lock.formats().and_then(|formats| {
            formats
                .into_iter()
                .map(|format| ClipboardItem::capture(format, &lock))
                .collect::<Option<Vec<_>>>()
        });
        Self {
            change_count: observed,
            captured: items.is_some() && change_count() == observed,
            items: items.unwrap_or_default(),
        }
    }

    pub fn is_complete(&self) -> bool {
        self.captured && self.items.iter().all(|item| item.raw.get().is_some())
    }

    fn can_copy(&self, current: isize, staged: Option<isize>) -> bool {
        self.is_complete() && self.change_count == current && staged != Some(current)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn restore(&self) {
        self.restore_matching(None);
    }

    fn restore_matching(&self, expected: Option<isize>) -> bool {
        if !self.is_complete() {
            return false;
        }
        let Some(lock) = ClipboardLock::write() else {
            return false;
        };
        // Compare under the clipboard lock, including after any OpenClipboard retries.
        if expected.is_some_and(|count| change_count() != count)
            || unsafe { EmptyClipboard() }.is_err()
        {
            return false;
        }
        restore_formats(&self.items, |item| item.transfer(&lock))
    }
}

fn restore_formats<T>(items: &[T], mut transfer: impl FnMut(&T) -> bool) -> bool {
    let mut restored = true;
    for item in items {
        // Only a failed SetClipboardData leaves us the handle to retry under
        // this lock. Continue with independent formats even if both calls fail.
        restored &= transfer(item) || transfer(item);
    }
    restored
}

pub fn change_count() -> isize {
    unsafe { GetClipboardSequenceNumber() as isize }
}

pub fn read_text() -> Option<String> {
    read_text_locked(&ClipboardLock::read()?)
}

fn read_text_locked(_lock: &ClipboardLock) -> Option<String> {
    unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) }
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
        })
}

fn write_text_matching(text: &str, expected: Option<isize>) -> Option<(isize, bool)> {
    if text.contains('\0') {
        return None;
    }
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let bytes: Vec<u8> = utf16.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    let payload = ClipboardItem::from_bytes(CF_UNICODETEXT.0 as u32, &bytes)?;
    // Windows honors this marker for both history and cross-device sync.
    // Prepare it before opening the clipboard and transfer it before the
    // temporary draft. Explicit copies keep the user's normal settings.
    let exclusion = if expected.is_some() {
        let format =
            unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
        Some(ClipboardItem::from_bytes(format, &0u32.to_le_bytes())?)
    } else {
        None
    };
    let lock = ClipboardLock::write()?;
    // Check under the clipboard lock after any OpenClipboard retries. A user
    // copy can occur while we wait or while the UTF-16 data is being prepared.
    if expected.is_some_and(|count| count != change_count()) || unsafe { EmptyClipboard() }.is_err()
    {
        return None;
    }
    if let Some(marker) = exclusion {
        let marked = marker.transfer(&lock);
        let written = marked && payload.transfer(&lock);
        lock.finish_staging(marked.then_some(marker.format), written.then_some(text))
    } else {
        let written = payload.transfer(&lock);
        drop(lock);
        Some((change_count(), written))
    }
}

/// Only return a sequence for a write that we still own. A failed transfer
/// with verified ownership can be rolled back, a newer copy takes priority.
pub fn write_text_if_unchanged(text: &str, expected: isize) -> Option<(isize, bool)> {
    let mut staged = STAGED_PASTE.try_lock().ok()?;
    let receipt = write_text_matching(text, Some(expected))?;
    *staged = Some(receipt.0);
    Some(receipt)
}

pub fn write_text(text: &str) {
    let _ = write_text_matching(text, None);
}

pub fn clear() {
    if let Some(_lock) = ClipboardLock::write() {
        let _ = unsafe { EmptyClipboard() };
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
    if let Some(image) = ClipboardItem::from_bytes(CF_DIB.0 as u32, &dib)
        && let Some(lock) = ClipboardLock::write()
        && unsafe { EmptyClipboard() }.is_ok()
    {
        image.transfer(&lock);
    }
}

/// Copy the frontmost application's selection with Ctrl+C, then restore the clipboard.
pub fn copy_selection() -> Option<String> {
    if keys::secure_input_enabled() {
        return None;
    }
    let staged = STAGED_PASTE.try_lock().ok()?;
    let snapshot = PasteboardSnapshot::take();
    if !snapshot.can_copy(change_count(), *staged) || !keys::send_command_c() {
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
    if !restore_if_unchanged(&snapshot, expected) {
        return None;
    }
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
    fn a_temporary_write_accepts_only_its_marker_and_synthesized_text_formats() {
        let exclusion = 0xc001;
        let text = CF_UNICODETEXT.0 as u32;
        let mut formats = vec![exclusion, text];
        assert!(staged_formats_match(&formats, Some(exclusion), true));
        formats.extend([CF_TEXT, CF_OEMTEXT, CF_LOCALE].map(|f| f.0 as u32));
        assert!(staged_formats_match(&formats, Some(exclusion), true));
        formats.push(0xc002);
        assert!(!staged_formats_match(&formats, Some(exclusion), true));
        assert!(!staged_formats_match(&[text], Some(exclusion), true));
        assert!(!staged_formats_match(&[text], None, true));
        assert!(!staged_formats_match(&[exclusion], Some(exclusion), true));
    }

    #[test]
    fn partial_writes_can_only_roll_back_the_formats_transferred() {
        let exclusion = 0xc001;
        assert!(staged_formats_match(&[], None, false));
        assert!(staged_formats_match(&[exclusion], Some(exclusion), false));
        assert!(!staged_formats_match(&[], Some(exclusion), false));
        assert!(!staged_formats_match(&[exclusion], None, false));
        assert!(!staged_formats_match(
            &[exclusion, CF_UNICODETEXT.0 as u32],
            Some(exclusion),
            false,
        ));
    }

    #[test]
    fn synthetic_copy_waits_for_the_staged_paste_to_change_owner() {
        let snapshot = PasteboardSnapshot {
            change_count: 17,
            captured: true,
            ..Default::default()
        };
        assert!(!snapshot.can_copy(17, Some(17)));
        assert!(!snapshot.can_copy(18, Some(17)));
        assert!(snapshot.can_copy(17, Some(16)));
        assert!(snapshot.can_copy(17, None));
        assert!(!PasteboardSnapshot::default().can_copy(0, None));
    }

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
        assert!(!snapshot.is_complete());
        assert!(!snapshot.restore_matching(None));
    }

    #[test]
    fn restore_retries_only_the_failed_format_once() {
        for succeeds_on_retry in [true, false] {
            let mut attempts = [0; 3];
            let restored = restore_formats(&[0usize, 1, 2], |&format| {
                attempts[format] += 1;
                format != 1 || (succeeds_on_retry && attempts[format] == 2)
            });
            assert_eq!(attempts, [1, 2, 1]);
            assert_eq!(restored, succeeds_on_retry);
        }
    }

    #[test]
    fn a_transferred_handle_cannot_be_restored_twice() {
        let mut snapshot = PasteboardSnapshot {
            captured: true,
            ..Default::default()
        };
        assert!(snapshot.is_empty() && snapshot.is_complete());
        snapshot.items.push(ClipboardItem {
            format: CF_UNICODETEXT.0 as u32,
            raw: None.into(),
        });
        assert!(!snapshot.is_complete());
    }
}
