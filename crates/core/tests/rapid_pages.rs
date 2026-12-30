//! Full-size strip regressions. Truth is the typesetter's input, including
//! empty space, punctuation, negative amounts and tab-delimited fields.
use ribotran_core::rapid::recognize;

#[test]
fn a_light_receipt_keeps_every_single_digit_and_empty_cell() {
    let image = include_bytes!("../../../tests/ocr-stress/light-receipt-3580.png");
    let expected = include_str!("../../../tests/ocr-stress/light-receipt-3580.txt");
    let lines: Vec<_> = expected.lines().collect();
    assert_eq!(lines.len(), 84);
    assert_eq!(recognize(image).unwrap().lines().collect::<Vec<_>>(), lines);

    // Remove real glyphs from the quantity column of the same 80-row
    // receipt. A missed detection and a genuinely empty cell look identical
    // to a layout-only repair. The image has a 41-pixel row pitch.
    let original = image::load_from_memory(image).unwrap().to_rgb8();
    for offset in 0..5 {
        let mut blank = original.clone();
        let mut reference: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
        for row in (offset..80).step_by(5) {
            let y = 209 + row * 41;
            let paper = blank[(460, y)];
            for j in y - 3..y + 35 {
                for i in 466..540 {
                    blank.put_pixel(i, j, paper);
                }
            }
            let line = &mut reference[3 + row as usize];
            let mut cols: Vec<_> = line.split('\t').collect();
            assert_eq!(cols.len(), 4);
            cols[2] = "";
            *line = cols.join("\t");
        }
        let mut encoded = std::io::Cursor::new(Vec::new());
        blank
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let output = recognize(encoded.get_ref()).unwrap();
        assert_eq!(output.lines().count(), lines.len());
        for (row, (actual, truth)) in output.lines().zip(reference).enumerate() {
            assert_eq!(actual, truth, "offset {offset}, receipt line {}", row + 1);
        }
    }
}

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
