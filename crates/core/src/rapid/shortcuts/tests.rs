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

#[test]
fn four_loops_survive_reversed_contrast_but_plain_arrows_and_letters_do_not() {
    let command = [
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
        let image = bitmap(bg, fg, &command);
        assert!(geometry::detect(&image, &mut 0).is_empty());
        let marks = geometry::detect(&image, &mut 200_000);
        assert_eq!(marks.iter().map(|m| m.symbol).collect::<String>(), "⌘");
        assert!(geometry::detect(&bitmap(bg, fg, &other), &mut 200_000).is_empty());
        let original = image.clone();
        assert_ne!(draw(&image, &marks, 'X').unwrap(), original);
        assert_eq!(image, original);
    }
    assert!(geometry::detect(&bitmap(180, 200, &command), &mut 200_000).is_empty());
}

#[test]
fn uncertain_or_clipped_glyphs_are_skipped() {
    let mut m = mark('⇧');
    let image = bitmap(255, 0, &["########"]);
    assert!(draw(&image, std::slice::from_ref(&m), 'X').is_some());
    m.y = 1;
    assert!(draw(&image, &[m], 'X').is_none());
}
