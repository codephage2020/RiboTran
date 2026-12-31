//! Read keyboard symbols outside the recognizer's alphabet. Swap a matched
//! shape for two different probes on private copies of the line. The probes
//! must change exactly the marked positions, leaving the same key labels and
//! surrounding text. Discard the reread if other text would change.
mod geometry;
mod menu;

#[cfg(test)]
mod tests;

use image::{RgbImage, imageops};
use rusto::{DetectTextResult, RustO, TextResult, image_impl::Mat};
use std::sync::atomic::{AtomicBool, Ordering};

const SYMBOLS: &str = "⌘⇧⌥⌫⌦↑↓←→↵";

#[derive(Clone)]
struct Mark {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    symbol: char,
    touching: bool,
}

fn explicit(items: &[TextResult]) -> bool {
    items.iter().any(|item| {
        let s = &item.text;
        s.contains("请按")
            || s.contains("快捷键")
            || s.contains("快速鍵")
            || s.contains("快捷鍵")
            || s.split(|c: char| !c.is_ascii_alphabetic()).any(|word| {
                [
                    "ctrl",
                    "shortcut",
                    "shortcuts",
                    "keyboard",
                    "press",
                    "hotkey",
                    "hotkeys",
                ]
                .iter()
                .any(|w| word.eq_ignore_ascii_case(w))
            })
    })
}

pub(super) fn refine(
    engine: &mut RustO,
    pixels: &RgbImage,
    result: &mut DetectTextResult,
    cancel: &AtomicBool,
) {
    let DetectTextResult::Structured(items) = result else {
        return;
    };
    menu::refine(engine, pixels, items, cancel);
    if cancel.load(Ordering::Acquire) || !explicit(items) {
        return;
    }
    // Per-image limits on shape comparisons, cropped pixels and recognition calls.
    let mut budget = 15_000_000;
    let mut area = 4_000_000u32;
    let mut reads = 48;
    for item in items {
        if reads < 2 || budget == 0 || cancel.load(Ordering::Acquire) {
            break;
        }
        let f = item.frame;
        let (x, y, w, h) = (
            f.left.round() as u32,
            f.top.round() as u32,
            f.width.round() as u32,
            f.height.round() as u32,
        );
        if !f.left.is_finite()
            || !f.top.is_finite()
            || f.left < 0.
            || f.top < 0.
            || !(12..=112).contains(&h)
            || !(8..=2304).contains(&w)
            || x.saturating_add(w) > pixels.width()
            || y.saturating_add(h) > pixels.height()
            || (item.box_points[1].1 - item.box_points[0].1).abs() > h as f32 * 0.12
            || item.text.is_empty()
            || item.text.len() > 512
            || w > 52 * h
            || item.text.contains(|c| SYMBOLS.contains(c))
        {
            continue;
        }
        if w * h > area {
            break;
        }
        area -= w * h;
        let im = imageops::crop_imm(pixels, x, y, w, h).to_image();
        let marks = geometry::detect(&im, &mut budget);
        if marks.is_empty() || marks.len() > 12 {
            continue;
        }
        if let Some(text) = reread(engine, &im, item, &marks, cancel, &mut reads) {
            item.text = text;
        }
    }
}

fn reread(
    engine: &mut RustO,
    im: &RgbImage,
    item: &TextResult,
    marks: &[Mark],
    cancel: &AtomicBool,
    reads: &mut usize,
) -> Option<String> {
    let mut variants: Vec<(char, String)> = Vec::new();
    for stamp in ['H', 'X', 'E', '#', 'F'] {
        if *reads == 0 || cancel.load(Ordering::Acquire) {
            return None;
        }
        let copy = draw(im, marks, stamp)?;
        *reads -= 1;
        let mat = Mat::from_rgb8(copy.width(), copy.height(), copy.into_raw()).ok()?;
        let output = engine.rec.run(&[mat], false).ok()?;
        if !(0.80..=1.).contains(output.scores.first()?) {
            continue;
        }
        let new = output.txts.into_iter().next()?;
        for &(s, ref old) in &variants {
            if let Some(text) = combine(&item.text, marks, (s, old), (stamp, &new)) {
                return Some(text);
            }
        }
        variants.push((stamp, new));
    }
    None
}

fn same(a: char, b: char) -> bool {
    a == b || matches!((a, b), ('，', ',') | (',', '，'))
}

// An unrecognised mark can disappear or leave a spurious character. Match
// every other character to the original. Retain the original whitespace,
// including spaces that disappear from both probe reads.
fn combine(
    original: &str,
    marks: &[Mark],
    (s, a): (char, &str),
    (t, b): (char, &str),
) -> Option<String> {
    let mut old = Vec::new();
    let mut gaps = Vec::new();
    let mut from = 0;
    for (i, c) in original.char_indices().filter(|(_, c)| !c.is_whitespace()) {
        gaps.push(&original[from..i]);
        from = i + c.len_utf8();
        old.push(c);
    }
    gaps.push(&original[from..]);
    // Each slot contains one compatible prefix ending at the given offset.
    // The line and marker count limits above bound the alignment work.
    let mut paths = vec![None; old.len() + 1];
    paths[0] = Some(gaps[0].to_owned());
    let mut other = b.chars().filter(|c| !c.is_whitespace());
    let mut symbols = marks.iter();
    let mut joined = false;
    for x in a.chars().filter(|c| !c.is_whitespace()) {
        let y = other.next()?;
        let mark = if same(x, y) {
            None
        } else if x.eq_ignore_ascii_case(&s) && y.eq_ignore_ascii_case(&t) {
            Some(symbols.next()?)
        } else {
            return None;
        };
        for i in (0..paths.len()).rev() {
            let Some(mut prefix) = paths[i].take() else {
                continue;
            };
            if let Some(m) = mark {
                prefix.push(m.symbol);
                // Two adjacent loops can be read as two digits before a key.
                if m.symbol == '⌘'
                    && m.w >= 12
                    && old
                        .get(i..i + 2)
                        .is_some_and(|p| p.iter().all(char::is_ascii_digit))
                    && old.get(i + 2).is_some_and(char::is_ascii_alphabetic)
                    && gaps[i + 1].is_empty()
                {
                    paths[i + 2] = Some(prefix.clone() + gaps[i + 2]);
                }
                if old
                    .get(i)
                    .is_some_and(|c| c.is_alphanumeric() || SYMBOLS.contains(*c))
                {
                    paths[i + 1] = Some(prefix.clone() + gaps[i + 1]);
                }
                paths[i] = Some(prefix);
            } else {
                if old.get(i).is_some_and(|&c| same(x, c)) {
                    let mut kept = prefix.clone();
                    kept.push(old[i]);
                    kept.push_str(gaps[i + 1]);
                    paths[i + 1] = Some(kept);
                }
                if joined && x.is_ascii_alphabetic() {
                    prefix.push(x);
                    paths[i] = Some(prefix);
                }
            }
        }
        joined = mark.is_some_and(|m| m.touching);
    }
    if other.next().is_some() || symbols.next().is_some() {
        return None;
    }
    paths.pop()?
}

fn draw(im: &RgbImage, marks: &[Mark], stamp: char) -> Option<RgbImage> {
    let mut copy = im.clone();
    for m in marks {
        let h = (m.h as f32 * if stamp == 'E' { 1.5 } else { 1.4 }).round() as usize;
        let top = m.y.checked_sub((h - m.h) / 2)?;
        if top == 0 || (top + h) > im.height() as usize {
            return None;
        }
        let paper = im.get_pixel(m.x as u32, (top - 1) as u32);
        let mut pen = paper;
        let mut contrast = 0;
        for i in m.x..m.x + m.w {
            for j in m.y..m.y + m.h {
                let px = im.get_pixel(i as u32, j as u32);
                let gap = px[1].abs_diff(paper[1]);
                if gap > contrast {
                    contrast = gap;
                    pen = px;
                }
            }
        }
        if contrast < 70 {
            return None;
        }
        for i in 0..m.w {
            for j in 0..h {
                let a = i as f32 / (m.w - 1) as f32;
                let b = j as f32 / (h - 1) as f32;
                let x = a.min(1. - a);
                let y = b.min(1. - b);
                let stroke = match stamp {
                    'H' => x < 0.19 || (y > 0.37 && b <= 0.58),
                    'X' => (x - y).abs() < 0.152,
                    'E' => a < 0.20 || y < 0.14 || y > 0.398,
                    'F' => a < 0.18 || b < 0.15 || (y > 0.39 && b < 0.59 && a < 0.91),
                    _ => (x - 0.28).abs() < 0.11 || (y - 0.33).abs() < 0.10,
                };
                copy.put_pixel(
                    (m.x + i) as u32,
                    (top + j) as u32,
                    if stroke { *pen } else { *paper },
                );
            }
        }
    }
    Some(copy)
}
