//! Full-size strip regressions. Truth is the typesetter's input, including
//! empty space, punctuation, negative amounts and tab-delimited fields.
use ribotran_core::rapid::recognize;

#[test]
fn long_dark_receipt_keeps_every_item_and_amount_in_its_column() {
    let text = recognize(include_bytes!(
        "../../../tests/ocr-stress/dark-receipt-8000.png"
    ))
    .unwrap();
    let truth = include_str!("../../../tests/ocr-stress/dark-receipt-8000.txt");
    assert_eq!(truth.lines().filter(|s| s.contains('\t')).count(), 177);
    assert_eq!(text.lines().count(), truth.lines().count());
    for (i, (line, expected)) in text.lines().zip(truth.lines()).enumerate() {
        if expected.contains('\t') {
            assert_eq!(line, expected, "receipt row {}", i + 1);
        } else {
            // Headings and the total use runs of spaces for visual padding.
            assert_eq!(
                line,
                expected.split_whitespace().collect::<Vec<_>>().join(" ")
            );
        }
    }
}

#[test]
fn continuous_banners_preserve_reading_order_and_spacing_across_all_cuts() {
    for (image, expected) in [
        (
            include_bytes!("../../../tests/ocr-stress/wide-en-16384.png").as_slice(),
            include_str!("../../../tests/ocr-stress/wide-en-16384.txt"),
        ),
        (
            include_bytes!("../../../tests/ocr-stress/wide-zh-16384.png").as_slice(),
            include_str!("../../../tests/ocr-stress/wide-zh-16384.txt"),
        ),
    ] {
        let text = recognize(image).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert_eq!(
            text.replace('…', "..."),
            expected.trim_end().replace('…', "...")
        );
    }
}
