//! The clipboard fallback: copy the selection in an application that cannot report it,
//! then put every pasteboard item back exactly as it was.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};

use crate::keys;

// Serialize synthetic copies and temporary writes. Copying over a staged paste
// would restore the draft under a new sequence and orphan the user's snapshot.
static STAGED_PASTE: Mutex<Option<isize>> = Mutex::new(None);

const UTF8_TEXT: &str = "public.utf8-plain-text";
const TRANSIENT_TYPE: &str = "org.nspasteboard.TransientType";

#[derive(Clone, Debug, Default)]
pub struct PasteboardSnapshot {
    pub change_count: isize,
    captured: bool,
    items: Vec<Vec<(String, Vec<u8>)>>,
}

impl PasteboardSnapshot {
    pub fn take() -> Self {
        objc2::rc::autoreleasepool(|_| {
            let pasteboard = NSPasteboard::generalPasteboard();
            let change_count = pasteboard.changeCount();
            let mut items = Vec::new();
            // An empty board is restorable. An access error or a missing
            // promised representation must leave the original board intact.
            let unavailable = || Self {
                change_count,
                ..Self::default()
            };
            let Some(pasteboard_items) = pasteboard.pasteboardItems() else {
                return unavailable();
            };
            for item in pasteboard_items.iter() {
                let mut copies = Vec::new();
                for kind in item.types().iter() {
                    let Some(data) = item.dataForType(&kind) else {
                        return unavailable();
                    };
                    copies.push((kind.to_string(), data.to_vec()));
                }
                if copies.is_empty() {
                    return unavailable();
                }
                items.push(copies);
            }
            Self {
                change_count,
                captured: pasteboard.changeCount() == change_count,
                items,
            }
        })
    }

    pub fn is_complete(&self) -> bool {
        self.captured
    }

    fn can_copy(&self, current: isize, staged: Option<isize>) -> bool {
        self.is_complete() && self.change_count == current && staged != Some(current)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Restore every item and type. The restored content is marked transient so clipboard
    /// managers do not record the user's original selection a second time.
    pub fn restore(&self) {
        let pasteboard = NSPasteboard::generalPasteboard();
        let _ = self.restore_matching(&pasteboard, None);
    }

    /// Return our clearContents sequence even if writing the original items fails.
    /// None means we never cleared the board.
    fn restore_matching(
        &self,
        pasteboard: &NSPasteboard,
        expected: Option<isize>,
    ) -> Option<(isize, bool)> {
        if !self.captured {
            return None;
        }
        objc2::rc::autoreleasepool(|_| {
            let mut objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = Vec::new();
            for snapshot in &self.items {
                let item = NSPasteboardItem::new();
                for (kind, bytes) in snapshot {
                    let name = NSString::from_str(kind);
                    let data = NSData::with_bytes(bytes);
                    if !item.setData_forType(&data, &name) {
                        return None;
                    }
                }
                let transient = NSString::from_str(TRANSIENT_TYPE);
                let marker = NSData::with_bytes(&[]);
                item.setData_forType(&marker, &transient);
                objects.push(ProtocolObject::from_retained(item));
            }
            let references: Vec<&ProtocolObject<dyn NSPasteboardWriting>> =
                objects.iter().map(|object| &**object).collect();
            let array = NSArray::from_slice(&references);
            // Reconstructing large items can take time. Check ownership immediately
            // before the destructive operation, after preparing all representations.
            if expected.is_some_and(|count| pasteboard.changeCount() != count) {
                return None;
            }
            let owned = pasteboard.clearContents();
            let restored = pasteboard.changeCount() == owned
                && (objects.is_empty() || pasteboard.writeObjects(&array));
            Some((owned, restored))
        })
    }
}

pub fn change_count() -> isize {
    NSPasteboard::generalPasteboard().changeCount()
}

pub fn read_text() -> Option<String> {
    objc2::rc::autoreleasepool(|_| {
        let pasteboard = NSPasteboard::generalPasteboard();
        let kind = NSString::from_str(UTF8_TEXT);
        pasteboard.stringForType(&kind).map(|text| text.to_string())
    })
}

pub fn write_text(text: &str) {
    objc2::rc::autoreleasepool(|_| {
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        let kind = NSString::from_str(UTF8_TEXT);
        pasteboard.setString_forType(&NSString::from_str(text), &kind);
    });
}

/// `None` leaves the clipboard untouched. Once we own it, return the sequence
/// from the ownership change even on failure so the caller can roll back.
pub fn write_text_if_unchanged(text: &str, expected: isize) -> Option<(isize, bool)> {
    let mut staged = STAGED_PASTE.try_lock().ok()?;
    objc2::rc::autoreleasepool(|_| {
        let pasteboard = NSPasteboard::generalPasteboard();
        let kind = NSString::from_str(UTF8_TEXT);
        let transient = NSString::from_str(TRANSIENT_TYPE);
        let types = NSArray::from_slice(&[&*kind, &*transient]);
        let marker = NSData::with_bytes(&[]);
        let value = NSString::from_str(text);
        if pasteboard.changeCount() != expected {
            return None;
        }
        // SAFETY: Both types are supplied immediately, with no owner object.
        let owned = unsafe { pasteboard.declareTypes_owner(&types, None) };
        *staged = Some(owned);
        let written = pasteboard.changeCount() == owned
            && pasteboard.setData_forType(Some(&marker), &transient)
            && pasteboard.changeCount() == owned
            && pasteboard.setString_forType(&value, &kind);
        Some((owned, written))
    })
}

pub fn clear() {
    NSPasteboard::generalPasteboard().clearContents();
}

/// Put a PNG and a TIFF of the same image on the pasteboard. Some applications only read
/// TIFF, so the card carries both representations and no text.
pub fn write_image(png: &[u8], tiff: &[u8]) {
    objc2::rc::autoreleasepool(|_| {
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        let item = NSPasteboardItem::new();
        let png_type = NSString::from_str("public.png");
        let tiff_type = NSString::from_str("public.tiff");
        item.setData_forType(&NSData::with_bytes(png), &png_type);
        item.setData_forType(&NSData::with_bytes(tiff), &tiff_type);
        let object = ProtocolObject::from_retained(item);
        let references: [&ProtocolObject<dyn NSPasteboardWriting>; 1] = [&*object];
        let array = NSArray::from_slice(&references);
        pasteboard.writeObjects(&array);
    });
}

/// Copy the frontmost application's selection by sending ⌘C, then restore the pasteboard.
/// Returns trimmed text, or `None` when the application copied nothing readable.
pub fn copy_selection() -> Option<String> {
    if keys::secure_input_enabled() {
        return None;
    }
    let staged = STAGED_PASTE.try_lock().ok()?;
    let snapshot = PasteboardSnapshot::take();
    if !snapshot.can_copy(change_count(), *staged) || !keys::send_command_c() {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(50);
    let mut copied = None;
    while Instant::now() < deadline {
        let observed = change_count();
        if observed != snapshot.change_count {
            copied = Some(observed);
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let expected = copied?;
    let text = read_text();
    if !restore_if_unchanged(&snapshot, expected) {
        return None;
    }
    let trimmed = text.map(|text| text.trim().to_string());
    trimmed.filter(|text| !text.is_empty())
}

/// Write the given text only when no newer user clipboard content has appeared since
/// `expected_change_count`. Used after an automatic replacement is confirmed.
pub fn restore_if_unchanged(snapshot: &PasteboardSnapshot, expected_change_count: isize) -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    snapshot
        .restore_matching(&pasteboard, Some(expected_change_count))
        .is_some_and(|(_, restored)| restored)
}

/// Restore a reviewed paste. The caller can retry a failed write only while
/// the clipboard still belongs to this operation.
pub fn restore_staged(snapshot: &PasteboardSnapshot, expected: &mut isize) -> bool {
    let Ok(mut staged) = STAGED_PASTE.try_lock() else {
        return false;
    };
    let pasteboard = NSPasteboard::generalPasteboard();
    restore_staged_with(
        &mut staged,
        expected,
        |count| snapshot.restore_matching(&pasteboard, Some(count)),
        || pasteboard.changeCount(),
    )
}

fn restore_staged_with(
    staged: &mut Option<isize>,
    expected: &mut isize,
    restore: impl FnOnce(isize) -> Option<(isize, bool)>,
    current: impl FnOnce() -> isize,
) -> bool {
    if *staged != Some(*expected) {
        return false;
    }
    let owned = match restore(*expected) {
        Some((_, true)) => {
            *staged = None;
            return true;
        }
        Some((owned, false)) => owned,
        None => *expected,
    };
    // Only clearContents can issue a new retry sequence. A later changeCount
    // can veto that sequence but must never become the next write target.
    if current() == owned {
        *staged = Some(owned);
        *expected = owned;
    } else {
        *staged = None;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_restore_retries_only_our_own_clear_sequence() {
        let mut staged = Some(9);
        let mut expected = 9;
        // Preparing the snapshot failed before clearContents.
        assert!(!restore_staged_with(
            &mut staged,
            &mut expected,
            |_| None,
            || 9,
        ));
        assert_eq!((staged, expected), (Some(9), 9));
        assert!(!restore_staged_with(
            &mut staged,
            &mut expected,
            |count| {
                assert_eq!(count, 9);
                Some((10, false))
            },
            || 10,
        ));
        assert_eq!((staged, expected), (Some(10), 10));
        assert!(restore_staged_with(
            &mut staged,
            &mut expected,
            |count| {
                assert_eq!(count, 10);
                Some((11, true))
            },
            || panic!("restored"),
        ));
        assert_eq!((staged, expected), (None, 10));
    }

    #[test]
    fn a_user_copy_before_or_after_clear_never_becomes_a_retry_target() {
        for result in [None, Some((10, false))] {
            let mut staged = Some(9);
            let mut expected = 9;
            assert!(!restore_staged_with(
                &mut staged,
                &mut expected,
                |_| result,
                || 11,
            ));
            assert_eq!((staged, expected), (None, 9));
        }
    }

    #[test]
    fn a_stale_timer_leaves_a_newer_staged_paste_intact() {
        let mut staged = Some(10);
        let mut expected = 9;
        assert!(!restore_staged_with(
            &mut staged,
            &mut expected,
            |_| panic!("stale restore"),
            || panic!("wrong owner"),
        ));
        assert_eq!((staged, expected), (Some(10), 9));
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
    fn distinguishes_an_empty_clipboard_from_a_failed_capture() {
        let mut snapshot = PasteboardSnapshot::default();
        assert!(!snapshot.is_complete());
        snapshot.captured = true;
        assert!(snapshot.is_empty() && snapshot.is_complete());
    }
}
