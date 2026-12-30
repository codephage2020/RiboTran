//! Exercise native getters and setters on an offscreen view. No AX permission
//! or open window is required. The test runs on the main thread for AppKit.
#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    use objc2::{MainThreadMarker, rc::Retained, sel};
    use objc2_app_kit::{
        NSAccessibility, NSAccessibilityButtonRole, NSAccessibilityElement,
        NSAccessibilitySecureTextFieldSubrole, NSAccessibilityStaticTextRole,
        NSAccessibilityTextAreaRole, NSAccessibilityTextFieldRole, NSView,
    };
    use objc2_foundation::{NSNotFound, NSPoint, NSRange, NSRect, NSSize, NSString};
    use ribotran_macos::accessibility::{Control, Edit, Editor, TextLayout, TextLines, Tree};
    use ribotran_macos::ax::AxRect;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    // A wrapped first line, a scrolled-off row and an empty last row.
    struct Scrolled;
    impl TextLayout for Scrolled {
        fn lines(&self, text: &str) -> Option<TextLines> {
            TextLines::from_layout(text, [0, 1, 9, 11], 1..3)
        }

        fn frame(&self, _: &str, range: std::ops::Range<usize>) -> Option<AxRect> {
            (range == (1..3)).then_some(AxRect {
                x: 14.,
                y: 5.,
                width: 18.,
                height: 23.,
            })
        }

        fn index(&self, _: &str, x: f64, y: f64) -> Option<usize> {
            ((14.0..32.0).contains(&x) && (5.0..28.0).contains(&y)).then_some(1)
        }
    }

    let view = NSView::new(MainThreadMarker::new().unwrap());
    view.setFrameSize(NSSize::new(300., 140.));
    let mut tree = Tree::default();
    let edits = Rc::new(RefCell::new(Vec::new()));
    let field = |secure: bool, text: &str, selection| {
        let event_log = edits.clone();
        Control {
            label: "Editor".into(),
            focused: true,
            focus: None,
            editor: Some(Editor {
                multiline: !secure,
                secure,
                content: Some((text.to_owned(), selection)),
                layout: None,
                edit: Rc::new(move |event| event_log.borrow_mut().push(event)),
            }),
            bounds: AxRect {
                x: 0.,
                y: 0.,
                width: 180.,
                height: 36.,
            },
            press: None,
        }
    };
    let child = || {
        view.accessibilityChildren()
            .unwrap()
            .objectAtIndex(0)
            .downcast::<NSAccessibilityElement>()
            .unwrap()
    };
    let ptr = Retained::as_ptr(&view).cast_mut().cast();
    let unknown = NSRange::new(NSNotFound as usize, 0);
    // SAFETY: the NSView lives throughout the test. All values are NSStrings.
    unsafe {
        tree.update(ptr, vec![field(false, "A🌏中", 1..3)]);
        let area = child();
        assert_eq!(
            area.accessibilityRole().as_deref(),
            Some(NSAccessibilityTextAreaRole)
        );
        assert_eq!(area.accessibilityLabel().unwrap().to_string(), "Editor");
        assert!(area.isAccessibilityElement() && area.isAccessibilityEnabled());
        assert!(area.isAccessibilitySelectorAllowed(sel!(accessibilityStringForRange:)));
        assert!(!area.isAccessibilitySelectorAllowed(sel!(accessibilityPerformPress)));
        assert_eq!(
            area.accessibilityValue()
                .unwrap()
                .downcast::<NSString>()
                .unwrap()
                .to_string(),
            "A🌏中"
        );
        assert_eq!(area.accessibilitySelectedTextRange(), NSRange::new(1, 2));
        assert!(area.isAccessibilityFocused());
        assert!(area.isAccessibilitySelectorAllowed(objc2::sel!(setAccessibilityValue:)));
        assert_eq!(area.accessibilityNumberOfCharacters(), 4);
        assert_eq!(
            area.accessibilitySelectedText()
                .as_deref()
                .map(ToString::to_string)
                .as_deref(),
            Some("🌏")
        );
        assert!(edits.borrow().is_empty());
        let emoji = NSRange::new(1, 2);
        assert_eq!(
            area.accessibilityStringForRange(emoji).unwrap().to_string(),
            "🌏"
        );
        assert_eq!(
            area.accessibilityAttributedStringForRange(emoji)
                .unwrap()
                .string()
                .to_string(),
            "🌏"
        );
        assert_eq!(area.accessibilityRangeForIndex(1), emoji);
        assert_eq!(area.accessibilityRangeForIndex(2), emoji);
        assert_eq!(area.accessibilityRangeForIndex(4), NSRange::new(4, 0));
        assert_eq!(area.accessibilityRangeForIndex(-1), unknown);
        assert_eq!(area.accessibilityRangeForIndex(5), unknown);
        assert_eq!(
            area.accessibilityVisibleCharacterRange(),
            NSRange::new(0, 4)
        );
        for invalid in [
            NSRange::new(2, 0),
            NSRange::new(1, 1),
            NSRange::new(1, 4),
            NSRange::new(usize::MAX, 7),
            unknown,
        ] {
            area.setAccessibilitySelectedTextRange(invalid);
            assert!(area.accessibilityStringForRange(invalid).is_none());
            assert!(
                area.accessibilityAttributedStringForRange(invalid)
                    .is_none()
            );
        }
        assert!(edits.borrow().is_empty());
        let value = NSString::from_str("Friday");
        area.setAccessibilitySelectedTextRange(NSRange::new(0, 1));
        area.setAccessibilitySelectedText(Some(&value));
        area.setAccessibilityValue(Some(&value));
        assert!(matches!(edits.take().as_slice(),
            [Edit::Selection(range), Edit::Replace(rep), Edit::Value(val)]
            if *range == (0..1) && rep == "Friday" && val == "Friday"));
        tree.update(ptr, vec![field(false, "Friday", 6..6)]);
        assert!(std::ptr::eq(&*area, &*child()));
        assert_eq!(area.accessibilitySelectedTextRange(), NSRange::new(6, 0));
        assert_eq!(area.accessibilitySelectedText().unwrap().len(), 0);
        assert_eq!(area.accessibilityNumberOfCharacters(), 6);
        let mut wrapped = field(false, "A🌏中\nB\n", 5..5);
        wrapped.editor.as_mut().unwrap().layout = Some(Box::new(Scrolled));
        tree.update(ptr, vec![wrapped]);
        assert!(area.isAccessibilitySelectorAllowed(sel!(accessibilityFrameForRange:)));
        assert_eq!(area.accessibilityInsertionPointLineNumber(), 2);
        assert_eq!(area.accessibilityLineForIndex(3), 1);
        assert_eq!(area.accessibilityLineForIndex(7), 3);
        assert_eq!(area.accessibilityLineForIndex(-1), NSNotFound);
        assert_eq!(area.accessibilityLineForIndex(8), NSNotFound);
        assert_eq!(area.accessibilityRangeForLine(1), NSRange::new(1, 4));
        assert_eq!(area.accessibilityRangeForLine(3), NSRange::new(7, 0));
        assert_eq!(area.accessibilityRangeForLine(4), unknown);
        assert_eq!(area.accessibilityRangeForLine(-1), unknown);
        assert_eq!(
            area.accessibilityVisibleCharacterRange(),
            NSRange::new(1, 6)
        );
        assert_eq!(
            area.accessibilityFrameForRange(emoji),
            NSRect::new(NSPoint::new(14., 112.), NSSize::new(18., 23.))
        );
        assert_eq!(
            area.accessibilityRangeForPosition(NSPoint::new(20., 120.)),
            emoji
        );
        assert_eq!(
            area.accessibilityRangeForPosition(NSPoint::new(f64::NAN, 120.)),
            unknown
        );
        let mut masked = field(true, "hidden", 0..6);
        masked.editor.as_mut().unwrap().layout = Some(Box::new(Scrolled));
        tree.update(ptr, vec![masked]);
        let secret = child();
        assert!(!area.isAccessibilityFocused());
        assert!(!area.isAccessibilityEnabled());
        assert!(area.accessibilityValue().is_none());
        assert_eq!(area.accessibilityNumberOfCharacters(), 0);
        assert!(area.accessibilitySelectedText().is_none());
        assert!(area.accessibilityStringForRange(emoji).is_none());
        assert!(!area.isAccessibilitySelectorAllowed(objc2::sel!(setAccessibilityValue:)));
        assert!(!secret.isAccessibilitySelectorAllowed(objc2::sel!(setAccessibilitySelectedText:)));
        assert_eq!(
            secret.accessibilityRole().as_deref(),
            Some(NSAccessibilityTextFieldRole)
        );
        assert_eq!(
            secret.accessibilitySubrole().as_deref(),
            Some(NSAccessibilitySecureTextFieldSubrole)
        );
        assert!(!secret.isAccessibilitySelectorAllowed(sel!(accessibilityStringForRange:)));
        assert!(!secret.isAccessibilitySelectorAllowed(sel!(accessibilityFrameForRange:)));
        assert_eq!(secret.accessibilityFrameForRange(emoji), NSRect::default());
        assert_eq!(
            secret.accessibilityRangeForPosition(NSPoint::new(20., 120.)),
            unknown
        );
        assert!(
            secret
                .accessibilityStringForRange(NSRange::new(0, 1))
                .is_none()
        );
        assert_eq!(secret.accessibilityRangeForIndex(0), unknown);
        assert_eq!(secret.accessibilityRangeForLine(0), unknown);
        assert_eq!(secret.accessibilityNumberOfCharacters(), 0);
        assert!(secret.accessibilityValue().is_none());
        assert!(secret.accessibilitySelectedText().is_none());
        assert_eq!(secret.accessibilitySelectedTextRange().length, 0);
        secret.setAccessibilityValue(Some(&value));
        secret.setAccessibilitySelectedText(Some(&value));
        secret.setAccessibilitySelectedTextRange(NSRange::new(0, 1));
        area.setAccessibilityValue(Some(&value));
        let mut normal = field(false, "visible", 0..7);
        normal.editor.as_mut().unwrap().multiline = false;
        tree.update(ptr, vec![normal]);
        let single = child();
        assert_eq!(
            single.accessibilityRole().as_deref(),
            Some(NSAccessibilityTextFieldRole)
        );
        assert!(single.accessibilitySubrole().is_none());
        assert!(single.isAccessibilitySelectorAllowed(sel!(setAccessibilityValue:)));
        let mut hidden = field(false, "ignored", 0..7);
        let editor = hidden.editor.as_mut().unwrap();
        editor.multiline = false;
        editor.content = None;
        tree.update(ptr, vec![hidden]);
        assert!(std::ptr::eq(&*single, &*child()));
        assert!(single.accessibilityValue().is_none());
        assert!(
            single
                .accessibilityStringForRange(NSRange::new(0, 1))
                .is_none()
        );
        assert!(!single.isAccessibilitySelectorAllowed(sel!(setAccessibilityValue:)));
        single.setAccessibilityValue(Some(&value));
        tree.update(ptr, Vec::new());
        assert!(edits.borrow().is_empty());

        let moves = Rc::new(Cell::new(0));
        let presses = Rc::new(Cell::new(0));
        let action = |count: &Rc<Cell<u32>>| {
            let count = count.clone();
            Rc::new(move || count.set(count.get() + 1)) as Rc<dyn Fn()>
        };
        tree.update(
            ptr,
            vec![Control {
                label: "Save".into(),
                editor: None,
                focus: Some(action(&moves)),
                focused: false,
                press: Some(action(&presses)),
                bounds: AxRect {
                    x: 0.,
                    y: 0.,
                    width: 70.,
                    height: 30.,
                },
            }],
        );
        let button = child();
        assert_eq!(
            button.accessibilityRole().as_deref(),
            Some(NSAccessibilityButtonRole)
        );
        assert!(button.isAccessibilitySelectorAllowed(sel!(accessibilityPerformPress)));
        assert!(button.isAccessibilitySelectorAllowed(sel!(setAccessibilityFocused:)));
        button.setAccessibilityFocused(false);
        assert_eq!(moves.get(), 0);
        button.setAccessibilityFocused(true);
        assert_eq!((moves.get(), presses.get()), (1, 0));
        assert!(button.accessibilityPerformPress());
        assert_eq!((moves.get(), presses.get()), (1, 1));
        tree.update(
            ptr,
            vec![Control {
                label: "Save".into(),
                editor: None,
                focus: None,
                focused: false,
                press: None,
                bounds: AxRect {
                    x: 0.,
                    y: 0.,
                    width: 70.,
                    height: 30.,
                },
            }],
        );
        let label = child();
        assert_eq!(
            label.accessibilityRole().as_deref(),
            Some(NSAccessibilityStaticTextRole)
        );
        assert!(!label.isAccessibilitySelectorAllowed(sel!(accessibilityPerformPress)));
        assert!(!label.isAccessibilitySelectorAllowed(sel!(setAccessibilityFocused:)));
        assert!(!label.accessibilityPerformPress());
        assert!(!button.isAccessibilitySelectorAllowed(sel!(accessibilityPerformPress)));
        drop(tree);
        assert!(!label.isAccessibilityEnabled());
        button.setAccessibilityFocused(true);
        assert!(!button.accessibilityPerformPress());
        assert_eq!((moves.get(), presses.get()), (1, 1));
    }
    println!(
        "Offscreen AppKit passed: five roles, actions, text ranges, scroll geometry, focus, hidden values and detached controls"
    );
}
