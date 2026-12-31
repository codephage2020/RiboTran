use super::*;
use image::Rgb;

fn mark(symbol: char) -> Mark {
    Mark {
        x: 4,
        y: 6,
        w: 12,
        h: 12,
        symbol,
        touching: false,
    }
}

#[test]
fn a_key_must_match_both_probes_and_the_surrounding_text() {
    let marks = [mark('⌥'), mark('⌘')];
    let read = |a, b| combine("Press 8K\tto save", &marks, ('H', a), ('X', b));
    assert_eq!(
        read("Press HHK to save", "Press xxKto save").as_deref(),
        Some("Press ⌥⌘K\tto save")
    );
    for (a, b) in [
        ("Press HHK to save", "Press XXZ to save"),
        ("Press HHK to save", "Press XXK to save!"),
        ("Press HK to save", "Press XK to save"),
        ("Press HHHK to save", "Press XXXK to save"),
        ("Press HHK to save", "Press XHK to save"),
        ("Press HHR to save", "Press XXR to save"),
        ("Press HHK to close", "Press XXK to close"),
    ] {
        assert!(read(a, b).is_none(), "{a} / {b}");
    }
}

#[test]
fn allow_fused_letters_only_with_pixel_evidence() {
    let mut cmd = mark('⌘');
    let read =
        |s: &str, mark: &Mark| combine(s, std::slice::from_ref(mark), ('H', "HK"), ('X', "XK"));
    assert!(read("文", &cmd).is_none());
    assert!(read("8MK", &cmd).is_none());
    assert!(read("9 6K", &cmd).is_none());
    assert_eq!(read("96K", &cmd).as_deref(), Some("⌘K"));
    assert_eq!(read("K", &cmd).as_deref(), Some("⌘K"));
    cmd.touching = true;
    assert_eq!(read("文", &cmd).as_deref(), Some("⌘K"));
}

fn bitmap(bg: u8, fg: u8, rows: &[&str]) -> RgbImage {
    let mut image = RgbImage::from_pixel(28, 24, Rgb([bg; 3]));
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.char_indices() {
            if c == '#' {
                image.put_pixel(x as u32 + 5, y as u32 + 6, Rgb([fg; 3]));
            }
        }
    }
    image
}

const COMMAND: [&str; 11] = [
    ".##.....##.",
    "#..#...#..#",
    "#..#...#..#",
    ".#########.",
    "...#...#...",
    "...#...#...",
    "...#...#...",
    ".#########.",
    "#..#...#..#",
    "#..#...#..#",
    ".##.....##.",
];

#[test]
fn four_loops_survive_reversed_contrast_but_plain_arrows_and_letters_do_not() {
    let other = [
        "...#.....#....#",
        "..###....#....#",
        ".#.#.#...#....#",
        "#..#..#..######",
        "...#.....#....#",
        "...#.....#....#",
        "...#.....#....#",
        "...#.....#....#",
    ];
    for (bg, fg) in [(0, 255), (255, 0)] {
        let image = bitmap(bg, fg, &COMMAND);
        assert!(geometry::detect(&image, &mut 0).is_empty());
        let marks = geometry::detect(&image, &mut 200_000);
        assert_eq!(marks.iter().map(|m| m.symbol).collect::<String>(), "⌘");
        assert!(geometry::detect(&bitmap(bg, fg, &other), &mut 200_000).is_empty());
        let original = image.clone();
        assert_ne!(draw(&image, &marks, 'X').unwrap(), original);
        assert_eq!(image, original);
    }
    assert!(geometry::detect(&bitmap(180, 200, &COMMAND), &mut 200_000).is_empty());
}

#[test]
fn uncertain_or_clipped_glyphs_are_skipped() {
    let mut m = mark('⇧');
    let image = bitmap(255, 0, &["########"]);
    assert!(draw(&image, std::slice::from_ref(&m), 'X').is_some());
    m.y = 1;
    assert!(draw(&image, &[m], 'X').is_none());
}

#[test]
fn faint_modifiers_need_a_clear_key_and_a_shared_budget() {
    for (bg, fg) in [(0, 94), (255, 161)] {
        let mut image = bitmap(bg, fg, &COMMAND);
        // A single command symbol has no key.
        assert!(geometry::keycap(&image, &mut 200_000).is_none());
        for y in 6..17 {
            for x in 19..25 {
                if y == 6 || y == 11 || y == 16 || x == 19 {
                    image.put_pixel(x, y, Rgb([255 - bg; 3]));
                }
            }
        }
        // A low-contrast modifier next to a strong E is absent from the
        // normal inline parse. The menu pass can resolve the two regions.
        assert!(geometry::detect(&image, &mut 200_000).is_empty());
        assert!(geometry::keycap(&image, &mut 0).is_none());
        let (marks, key) = geometry::keycap(&image, &mut 200_000).unwrap();
        assert_eq!(marks.iter().map(|m| m.symbol).collect::<String>(), "⌘");
        let key = key.unwrap();
        assert_eq!((key.x, key.y, key.w, key.h), (19, 6, 6, 11));
        // An unrelated stroke before the sequence invalidates the shortcut.
        image.put_pixel(1, 7, Rgb([255 - bg; 3]));
        assert!(geometry::keycap(&image, &mut 200_000).is_none());
    }
}

#[test]
fn mixed_contrast_modifiers_keep_the_fainter_symbol() {
    for (bg, faint_fg) in [(0, 94), (255, 161)] {
        let faint = bitmap(bg, faint_fg, &COMMAND);
        let strong = bitmap(bg, 255 - bg, &COMMAND);
        let mut image = RgbImage::from_pixel(44, 24, Rgb([bg; 3]));
        for (x, y, pixel) in faint.enumerate_pixels() {
            image.put_pixel(x, y, *pixel);
        }
        for (x, y, pixel) in strong.enumerate_pixels() {
            image.put_pixel(x + 16, y, *pixel);
        }
        for y in 6..18 {
            for x in 36..43 {
                if y == 6 || y == 17 || x == 36 || x == 42 {
                    image.put_pixel(x, y, Rgb([255 - bg; 3]));
                }
            }
        }
        let (marks, key) = geometry::keycap(&image, &mut 200_000).unwrap();
        assert_eq!(marks.iter().map(|m| m.symbol).collect::<String>(), "⌘⌘");
        assert_eq!((key.unwrap().x, key.unwrap().y), (36, 6));
    }
}

#[test]
fn key_labels_keep_only_keyboard_syntax() {
    for (text, expected) in [
        ("a", "A"),
        ("Z", "Z"),
        ("7", "7"),
        ("f12", "F12"),
        ("F24", "F24"),
        ("↑", "↑"),
        ("↓", "↓"),
        ("←", "←"),
        ("→", "→"),
        ("↵", "↵"),
        ("⌫", "⌫"),
        ("⌦", "⌦"),
        ("enter", "Enter"),
        ("RETURN", "Return"),
        ("space", "Space"),
        ("Esc", "Esc"),
        ("tab", "Tab"),
        ("delete", "Delete"),
    ] {
        assert_eq!(menu::key_text(text).as_deref(), Some(expected), "{text}");
    }
    for text in [
        "",
        "!",
        "Command",
        "Shift",
        "Return key",
        "A/B",
        "↩",
        "⌃Z",
        "abc",
        "KEY",
        "123",
        "OK",
        "F0",
        "F25",
        "F100",
        "F1x",
        "f1 ",
    ] {
        assert!(menu::key_text(text).is_none(), "{text}");
    }
}

#[test]
fn labels_accept_one_edit_and_require_two_high_confidence_votes() {
    for (old, new) in [
        ("隐藏参考线", "隐藏参考线线"),
        ("隐藏参考线线", "隐藏参考线"),
        ("隐藏参考线", "隐藏参线"),
        ("Save draft", "Save-draft"),
    ] {
        assert!(menu::close_label(old, new), "{old} -> {new}");
    }
    for (old, new) in [
        ("隐藏参考线", "隐藏考试线"),
        ("abcd", "abxyd"),
        ("ab", "ba"),
        ("Save draft", "Savedraft!"),
    ] {
        assert!(!menu::close_label(old, new), "{old} -> {new}");
    }

    let agreeing = [
        ("隐藏参考线".to_owned(), 0.97),
        ("隐藏参考线".to_owned(), 0.96),
    ];
    assert_eq!(menu::accepted_label(&agreeing), Some("隐藏参考线"));
    for votes in [
        vec![
            ("隐藏参考线".to_owned(), 0.94),
            ("隐藏参考线".to_owned(), 0.93),
        ],
        vec![
            ("隐藏参考线".to_owned(), 0.99),
            ("隐藏参考".to_owned(), 0.98),
        ],
    ] {
        assert!(menu::accepted_label(&votes).is_none());
    }

    let mut reads = 3;
    for remaining in [2, 1, 0] {
        assert!(menu::take_read(&mut reads));
        assert_eq!(reads, remaining);
    }
    assert!(!menu::take_read(&mut reads));
    assert_eq!(reads, 0);
}

#[test]
fn key_reads_accept_unanimous_medium_confidence_crops() {
    let vote = |text: &str, score| (text.to_owned(), score);
    let unanimous = [
        vote("X", 0.50),
        vote("X", 0.58),
        vote("X", 0.68),
        vote("X", 0.78),
        vote("X", 0.68),
    ];
    assert_eq!(menu::accepted_key(&unanimous), Some("X"));

    for votes in [
        vec![
            vote("X", 0.78),
            vote("X", 0.78),
            vote("X", 0.74),
            vote("X", 0.73),
            vote("个", 0.51),
        ],
        vec![
            vote("X", 0.78),
            vote("X", 0.77),
            vote("X", 0.76),
            vote("个", 0.51),
        ],
        vec![
            vote("X", 0.90),
            vote("X", 0.89),
            vote("9", 0.88),
            vote("9", 0.87),
        ],
    ] {
        assert!(menu::accepted_key(&votes).is_none(), "{votes:?}");
    }

    let high_confidence = [
        vote("9", 0.99),
        vote("9", 0.98),
        vote("9", 0.82),
        vote("6", 0.70),
    ];
    assert_eq!(menu::accepted_key(&high_confidence), Some("9"));
}

fn rect(x: usize) -> geometry::Rect {
    geometry::Rect {
        x,
        y: 0,
        w: 10,
        h: 10,
    }
}

#[test]
fn thin_pass_only_adds_supported_modifiers_with_the_same_key_edge() {
    let symbol = |x, symbol| Mark {
        x,
        y: 0,
        w: 10,
        h: 10,
        symbol,
        touching: false,
    };
    let old = (vec![symbol(4, '⌘'), symbol(26, '⇧')], Some(rect(40)));
    let extended = (
        vec![symbol(4, '⌘'), symbol(16, '⌥'), symbol(26, '⇧')],
        Some(rect(40)),
    );
    let chosen = geometry::prefer(Some(old.clone()), Some(extended.clone())).unwrap();
    assert_eq!(
        chosen.0.iter().map(|mark| mark.symbol).collect::<String>(),
        "⌘⌥⇧"
    );

    // A shorter read, a missing old mark, or a moved key must not replace
    // the strict pass.
    let fewer = (vec![symbol(4, '⌘')], Some(rect(40)));
    let unsupported = (
        vec![symbol(4, '⌘'), symbol(16, '⌥'), symbol(38, '⇧')],
        Some(rect(40)),
    );
    let moved = (
        vec![symbol(4, '⌘'), symbol(16, '⌥'), symbol(26, '⇧')],
        Some(rect(44)),
    );
    assert_eq!(
        geometry::prefer(Some(old.clone()), Some(fewer))
            .unwrap()
            .0
            .len(),
        2
    );
    assert_eq!(
        geometry::prefer(Some(old.clone()), Some(unsupported))
            .unwrap()
            .0
            .len(),
        2
    );
    assert_eq!(
        geometry::prefer(Some(old.clone()), Some(moved))
            .unwrap()
            .1
            .unwrap()
            .x,
        40
    );
    assert_eq!(
        geometry::prefer(None, Some(extended.clone()))
            .unwrap()
            .0
            .len(),
        3
    );
    assert_eq!(geometry::prefer(Some(old), None).unwrap().0.len(), 2);
}

fn ink_segment(image: &mut RgbImage, (x0, y0): (f32, f32), (x1, y1): (f32, f32), ink: Rgb<u8>) {
    let left = x0.min(x1).floor() as i32 - 1;
    let right = x0.max(x1).ceil() as i32 + 1;
    let top = y0.min(y1).floor() as i32 - 1;
    let bottom = y0.max(y1).ceil() as i32 + 1;
    let dx = x1 - x0;
    let dy = y1 - y0;
    for y in top.max(0)..=bottom.min(image.height() as i32 - 1) {
        for x in left.max(0)..=right.min(image.width() as i32 - 1) {
            let t =
                (((x as f32 - x0) * dx + (y as f32 - y0) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
            let distance =
                ((x as f32 - x0 - dx * t).powi(2) + (y as f32 - y0 - dy * t).powi(2)).sqrt();
            if distance <= 1.0 {
                image.put_pixel(x as u32, y as u32, ink);
            }
        }
    }
}

fn icon(segments: &[(f32, f32, f32, f32)]) -> RgbImage {
    icon_sized(segments, 14, 14, 22)
}

fn icon_sized(segments: &[(f32, f32, f32, f32)], width: u32, height: u32, canvas: u32) -> RgbImage {
    let mut image = RgbImage::from_pixel(canvas, 24, Rgb([255; 3]));
    for &(x0, y0, x1, y1) in segments {
        ink_segment(
            &mut image,
            (2. + x0 * width as f32, 3. + y0 * height as f32),
            (2. + x1 * width as f32, 3. + y1 * height as f32),
            Rgb([0; 3]),
        );
    }
    image
}

#[test]
fn arrows_and_return_are_distinct_standalone_keys() {
    let arrows = vec![
        (
            '→',
            vec![
                (0.04, 0.5, 0.93, 0.5),
                (0.59, 0.12, 0.93, 0.5),
                (0.59, 0.88, 0.93, 0.5),
            ],
        ),
        (
            '←',
            vec![
                (0.96, 0.5, 0.07, 0.5),
                (0.41, 0.12, 0.07, 0.5),
                (0.41, 0.88, 0.07, 0.5),
            ],
        ),
        (
            '↓',
            vec![
                (0.5, 0.04, 0.5, 0.93),
                (0.12, 0.59, 0.5, 0.93),
                (0.88, 0.59, 0.5, 0.93),
            ],
        ),
        (
            '↑',
            vec![
                (0.5, 0.96, 0.5, 0.07),
                (0.12, 0.41, 0.5, 0.07),
                (0.88, 0.41, 0.5, 0.07),
            ],
        ),
        (
            '↵',
            vec![
                (0.88, 0.12, 0.88, 0.66),
                (0.88, 0.66, 0.10, 0.66),
                (0.10, 0.66, 0.37, 0.42),
                (0.10, 0.66, 0.37, 0.90),
            ],
        ),
    ];
    for (expected, segments) in arrows {
        let image = icon(&segments);
        let (marks, key) = geometry::keycap(&image, &mut 500_000)
            .unwrap_or_else(|| panic!("{expected} was not recognized"));
        assert_eq!(
            marks.iter().map(|mark| mark.symbol).collect::<String>(),
            expected.to_string()
        );
        assert!(key.is_none(), "{expected}");
    }
}

fn draw_icon(image: &mut RgbImage, offset: u32, segments: &[(f32, f32, f32, f32)]) {
    for &(x0, y0, x1, y1) in segments {
        ink_segment(
            image,
            (2. + offset as f32 + x0 * 14., 5. + y0 * 14.),
            (2. + offset as f32 + x1 * 14., 5. + y1 * 14.),
            Rgb([0; 3]),
        );
    }
}

#[test]
fn modifier_prefix_keeps_an_arrow_or_return_key() {
    let right = [
        (0.04, 0.5, 0.93, 0.5),
        (0.59, 0.12, 0.93, 0.5),
        (0.59, 0.88, 0.93, 0.5),
    ];
    let ret = [
        (0.88, 0.12, 0.88, 0.66),
        (0.88, 0.66, 0.10, 0.66),
        (0.10, 0.66, 0.37, 0.42),
        (0.10, 0.66, 0.37, 0.90),
    ];
    for (expected, segments) in [('→', right.as_slice()), ('↵', ret.as_slice())] {
        let mut image = RgbImage::from_pixel(58, 24, Rgb([255; 3]));
        paint_pattern(&mut image, 1, 6, &COMMAND, Rgb([0; 3]));
        draw_icon(&mut image, 20, segments);
        let (marks, key) = geometry::keycap(&image, &mut 500_000)
            .unwrap_or_else(|| panic!("{expected} was not recognized"));
        assert_eq!(
            marks.iter().map(|mark| mark.symbol).collect::<String>(),
            format!("⌘{expected}")
        );
        assert!(key.is_none(), "{expected}");
    }
}

#[test]
fn forward_delete_is_distinct_from_backspace() {
    for (expected, segments) in [
        (
            '⌫',
            vec![
                (0.08, 0.5, 0.30, 0.08),
                (0.30, 0.08, 0.92, 0.08),
                (0.92, 0.08, 0.92, 0.5),
                (0.08, 0.5, 0.30, 0.92),
                (0.30, 0.92, 0.92, 0.92),
                (0.92, 0.92, 0.92, 0.5),
                (0.47, 0.3, 0.62, 0.5),
                (0.62, 0.5, 0.77, 0.3),
                (0.47, 0.7, 0.62, 0.5),
                (0.62, 0.5, 0.77, 0.7),
            ],
        ),
        (
            '⌦',
            vec![
                (0.92, 0.5, 0.70, 0.08),
                (0.70, 0.08, 0.08, 0.08),
                (0.08, 0.08, 0.08, 0.5),
                (0.92, 0.5, 0.70, 0.92),
                (0.70, 0.92, 0.08, 0.92),
                (0.08, 0.92, 0.08, 0.5),
                (0.53, 0.3, 0.38, 0.5),
                (0.38, 0.5, 0.23, 0.3),
                (0.53, 0.7, 0.38, 0.5),
                (0.38, 0.5, 0.23, 0.7),
            ],
        ),
    ] {
        let image = icon_sized(&segments, 24, 18, 28);
        let (marks, key) = geometry::keycap(&image, &mut 500_000)
            .unwrap_or_else(|| panic!("{expected} was not recognized"));
        assert_eq!(
            marks.iter().map(|mark| mark.symbol).collect::<String>(),
            expected.to_string()
        );
        assert!(key.is_none(), "{expected}");
    }
}

fn paint_pattern(image: &mut RgbImage, x: u32, y: u32, pattern: &[&str], ink: Rgb<u8>) {
    for (row, line) in pattern.iter().enumerate() {
        for (column, cell) in line.char_indices() {
            if cell == '#' {
                image.put_pixel(x + column as u32, y + row as u32, ink);
            }
        }
    }
}

fn command_line(count: u32) -> RgbImage {
    let key_x = 1 + count * 12;
    let mut image = RgbImage::from_pixel(key_x + 8, 24, Rgb([0; 3]));
    for index in 0..count {
        paint_pattern(&mut image, 1 + index * 12, 6, &COMMAND, Rgb([255; 3]));
    }
    for y in 6..=16 {
        for x in key_x..key_x + 6 {
            if y == 6 || y == 16 || x == key_x {
                image.put_pixel(x, y, Rgb([255; 3]));
            }
        }
    }
    image
}

#[test]
fn keycaps_keep_two_to_four_tight_modifiers_before_the_key() {
    for count in 2..=4 {
        let image = command_line(count);
        let (marks, key) = geometry::keycap(&image, &mut 500_000).unwrap();
        assert_eq!(
            marks.iter().map(|mark| mark.symbol).collect::<String>(),
            "⌘".repeat(count as usize)
        );
        let key = key.unwrap();
        assert_eq!(
            (key.x, key.y, key.w, key.h),
            (1 + count as usize * 12, 6, 6, 11)
        );
    }
}

fn paint_shift(image: &mut RgbImage, left: u32, top: u32, size: u32, ink: Rgb<u8>) {
    let point = |x: f32, y: f32| (left as f32 + x * size as f32, top as f32 + y * size as f32);
    for (x0, y0, x1, y1) in [
        (0.087, 0.39, 0.5, 0.087),
        (0.913, 0.39, 0.5, 0.087),
        (0.087, 0.39, 0.3, 0.39),
        (0.913, 0.39, 0.7, 0.39),
        (0.3, 0.39, 0.3, 0.913),
        (0.7, 0.39, 0.7, 0.913),
        (0.3, 0.913, 0.5, 0.913),
        (0.7, 0.913, 0.5, 0.913),
    ] {
        ink_segment(image, point(x0, y0), point(x1, y1), ink);
    }
}

fn outline_key(image: &mut RgbImage, left: u32, width: u32, ink: Rgb<u8>) {
    for y in 6..=16 {
        for x in left..left + width {
            if y == 6 || y == 16 || x == left {
                image.put_pixel(x, y, ink);
            }
        }
    }
}

#[test]
fn narrow_standalone_arrow_is_read_inside_its_keycap_frame() {
    let mut image = RgbImage::from_pixel(30, 24, Rgb([0; 3]));
    for y in 3..=20 {
        for x in 3..=26 {
            if y == 3 || y == 20 || x == 3 || x == 26 {
                image.put_pixel(x, y, Rgb([255; 3]));
            }
        }
    }
    for (x0, y0, x1, y1) in [
        (0.96, 0.5, 0.07, 0.5),
        (0.41, 0.12, 0.07, 0.5),
        (0.41, 0.88, 0.07, 0.5),
    ] {
        ink_segment(
            &mut image,
            (9. + x0 * 12., 7. + y0 * 10.),
            (9. + x1 * 12., 7. + y1 * 10.),
            Rgb([255; 3]),
        );
    }

    let (marks, key) =
        geometry::keycap(&image, &mut 500_000).expect("the framed left arrow should be recognized");
    assert_eq!(
        marks.iter().map(|mark| mark.symbol).collect::<String>(),
        "←"
    );
    assert!(key.is_none());
}

#[test]
fn shift_like_letters_inside_word_keys_stay_in_the_key() {
    let mut shift = RgbImage::from_pixel(30, 24, Rgb([0; 3]));
    paint_shift(&mut shift, 3, 6, 12, Rgb([255; 3]));
    outline_key(&mut shift, 20, 6, Rgb([255; 3]));
    let (marks, key) = geometry::keycap(&shift, &mut 500_000).unwrap();
    assert_eq!(
        marks.iter().map(|mark| mark.symbol).collect::<String>(),
        "⇧"
    );
    assert!(key.is_some());

    let mut line = RgbImage::from_pixel(46, 24, Rgb([0; 3]));
    paint_pattern(&mut line, 1, 6, &COMMAND, Rgb([255; 3]));
    outline_key(&mut line, 14, 6, Rgb([255; 3]));
    paint_shift(&mut line, 24, 6, 12, Rgb([255; 3]));
    outline_key(&mut line, 38, 6, Rgb([255; 3]));
    let (marks, key) = geometry::keycap(&line, &mut 500_000).unwrap();
    assert_eq!(
        marks.iter().map(|mark| mark.symbol).collect::<String>(),
        "⌘"
    );
    let key = key.unwrap();
    assert_eq!((key.x, key.y, key.w, key.h), (14, 6, 30, 12));
}

fn menu_item(top: f32) -> TextResult {
    TextResult {
        text: "Menu command".to_owned(),
        score: 0.99,
        box_points: [(50., top), (160., top), (160., top + 35.), (50., top + 35.)],
        frame: rusto::Frame {
            width: 110.,
            height: 35.,
            top,
            left: 50.,
        },
    }
}

#[test]
fn shared_scan_budget_reaches_the_end_of_a_long_shortcut_column() {
    const ROWS: usize = 23;
    let row_gap = 90;
    let mut image = RgbImage::from_pixel(1240, ROWS as u32 * row_gap + 60, Rgb([0; 3]));
    let mut items = Vec::new();
    for row in 0..ROWS {
        let top = row as u32 * row_gap + 20;
        items.push(menu_item(top as f32));
        for y in top + 6..=top + 27 {
            for x in 640..=720 {
                if y == top + 6 || y == top + 27 || x == 640 || x == 720 {
                    image.put_pixel(x, y, Rgb([210; 3]));
                }
            }
        }
        paint_pattern(&mut image, 650, top + 12, &COMMAND, Rgb([255; 3]));
        paint_pattern(&mut image, 666, top + 12, &COMMAND, Rgb([255; 3]));
        paint_shift(&mut image, 683, top + 12, 12, Rgb([255; 3]));
        for y in top + 12..=top + 22 {
            for x in 702..=708 {
                if y == top + 12 || y == top + 22 || x == 702 {
                    image.put_pixel(x, y, Rgb([255; 3]));
                }
            }
        }
    }

    let rows = menu::scan(&image, &items, &AtomicBool::new(false));
    assert_eq!(rows.len(), ROWS);
}

fn paint_panel(image: &mut RgbImage, left: u32, top: u32, width: u32, height: u32) {
    for y in top..top + height {
        for x in left..left + width {
            let border = y == top || y == top + height - 1 || x == left || x == left + width - 1;
            let color = if border {
                Rgb([108, 133, 124])
            } else {
                Rgb([56, 77, 70])
            };
            image.put_pixel(x, y, color);
        }
    }
}

#[test]
fn decorative_keycap_frame_does_not_block_modifiers_or_the_key() {
    let mut image = RgbImage::from_pixel(200, 48, Rgb([30, 47, 41]));
    paint_panel(&mut image, 40, 4, 58, 40);
    paint_pattern(&mut image, 48, 18, &COMMAND, Rgb([244, 252, 249]));
    paint_shift(&mut image, 64, 18, 12, Rgb([141, 156, 151]));
    paint_pattern(
        &mut image,
        82,
        19,
        &[
            "######", "#.....", "#.....", "####..", "#.....", "#.....", "#.....", "#.....",
            "######",
        ],
        Rgb([244, 252, 249]),
    );

    let (marks, key) = geometry::keycap(&image, &mut 500_000).unwrap();
    assert_eq!(
        marks.iter().map(|mark| mark.symbol).collect::<String>(),
        "⌘⇧"
    );
    let key = key.unwrap();
    assert!((82..=83).contains(&key.x), "{}", key.x);
    assert!((6..=10).contains(&key.w), "{}", key.w);
}
