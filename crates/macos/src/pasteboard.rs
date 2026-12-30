//! The clipboard fallback: copy the selection in an application that cannot report it,
//! then put every pasteboard item back exactly as it was.

use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};

use crate::keys;

const UTF8_TEXT: &str = "public.utf8-plain-text";
const TRANSIENT_TYPE: &str = "org.nspasteboard.TransientType";

#[derive(Clone, Debug, Default)]
pub struct PasteboardSnapshot {
    pub change_count: isize,
    items: Vec<Vec<(String, Vec<u8>)>>,
}

impl PasteboardSnapshot {
    pub fn take() -> Self {
        objc2::rc::autoreleasepool(|_| {
            let pasteboard = NSPasteboard::generalPasteboard();
            let change_count = pasteboard.changeCount();
            let mut items = Vec::new();
            if let Some(pasteboard_items) = pasteboard.pasteboardItems() {
                for item in pasteboard_items.iter() {
                    let mut copies = Vec::new();
                    for kind in item.types().iter() {
                        if let Some(data) = item.dataForType(&kind) {
                            copies.push((kind.to_string(), data.to_vec()));
                        }
                    }
                    if !copies.is_empty() {
                        items.push(copies);
                    }
                }
            }
            Self {
                change_count,
                items,
            }
        })
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Restore every item and type. The restored content is marked transient so clipboard
    /// managers do not record the user's original selection a second time.
    pub fn restore(&self) {
        let pasteboard = NSPasteboard::generalPasteboard();
        self.restore_matching(&pasteboard, None);
    }

    fn restore_matching(&self, pasteboard: &NSPasteboard, expected: Option<isize>) -> bool {
        objc2::rc::autoreleasepool(|_| {
            let mut objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = Vec::new();
            for snapshot in &self.items {
                let item = NSPasteboardItem::new();
                for (kind, bytes) in snapshot {
                    let name = NSString::from_str(kind);
                    let data = NSData::with_bytes(bytes);
                    item.setData_forType(&data, &name);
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
                return false;
            }
            pasteboard.clearContents();
            objects.is_empty() || pasteboard.writeObjects(&array)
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
    let snapshot = PasteboardSnapshot::take();
    if change_count() != snapshot.change_count || !keys::send_command_c() {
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
    snapshot.restore_matching(&pasteboard, Some(expected_change_count))
}
