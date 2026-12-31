//! A menu's shortcut column can consist of single characters separated by
//! large gaps. Text detection often skips these entirely. Require a group
//! of aligned shortcuts, each with a matching label, before adding a key.
use super::{AtomicBool, Mat, Ordering, RgbImage, RustO, TextResult, geometry, imageops};

pub(super) struct Candidate {
    index: usize,
    y: i32,
    h: i32,
    left: i32,
    right: i32,
    symbols: String,
    key: Option<geometry::Rect>,
}

pub(super) fn scan(image: &RgbImage, items: &[TextResult], cancel: &AtomicBool) -> Vec<Candidate> {
    let mut budget = 4_000_000;
    let mut pixels = 2_400_000u32;
    let x = image.width() / 2;
    let mut found = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if budget < 512 || cancel.load(Ordering::Acquire) {
            break;
        }
        let f = item.frame;
        if !(16.0..=80.0).contains(&f.height)
            || !(0.0..=x as f32 * 0.4).contains(&f.left)
            || !(0.0..=image.height() as f32 - f.height).contains(&f.top)
            || !f.width.is_finite()
            || f.left + f.width > x as f32
            || f.width < 2. * f.height
        {
            continue;
        }
        let h = (f.height * 1.25).round() as u32;
        let y = (f.top + f.height / 2. - (h / 2) as f32).round() as u32;
        if y.saturating_add(h) > image.height() || h * x > pixels {
            continue;
        }
        pixels -= h * x;
        let im = imageops::crop_imm(image, x, y, x, h).to_image();
        let Some((marks, mut key)) = geometry::keycap(&im, &mut budget) else {
            continue;
        };
        let right = key.map_or_else(|| marks.last().map_or(0, |m| m.x + m.w), |k| k.x + k.w);
        let left = marks
            .first()
            .map_or_else(|| key.map_or(0, |k| k.x), |m| m.x);
        if let Some(k) = &mut key {
            k.x += x as usize;
            k.y += y as usize;
        }
        found.push(Candidate {
            index: i,
            y: (y + h / 2) as i32,
            h: h as i32,
            left: x as i32 + left as i32,
            right: x as i32 + right as i32,
            symbols: marks.iter().map(|m| m.symbol).collect(),
            key,
        });
    }
    found
}

fn read(
    engine: &mut RustO,
    image: &RgbImage,
    k: geometry::Rect,
    cancel: &AtomicBool,
) -> Option<String> {
    let (x, y, w, h) = (k.x as u32, k.y as u32, k.w as u32, k.h as u32);
    let mut votes = Vec::new();
    for divisor in [4, 3, 8, 2, 6] {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let pad = (h / divisor).max(1);
        let left = x.saturating_sub(pad);
        let top = y.saturating_sub(pad);
        let right = (x + w + pad).min(image.width());
        let bottom = (y + h + pad).min(image.height());
        let im = imageops::crop_imm(image, left, top, right - left, bottom - top).to_image();
        let Ok(mat) = Mat::from_rgb8(im.width(), im.height(), im.into_raw()) else {
            continue;
        };
        let Ok(result) = engine.rec.run(&[mat], false) else {
            continue;
        };
        let Some(&score) = result.scores.first() else {
            continue;
        };
        let Some(text) = result.txts.into_iter().next() else {
            continue;
        };
        let Some(normal) = key_text(&text) else {
            continue;
        };
        votes.push((normal, score));
        if votes.len() >= 2 {
            let recent = &votes[votes.len() - 2..];
            if recent[0].0 == recent[1].0 && recent.iter().all(|vote| vote.1 >= 0.96) {
                return Some(if recent[0].1 >= recent[1].1 {
                    recent[0].0.clone()
                } else {
                    recent[1].0.clone()
                });
            }
        }
    }
    let wanted = accepted_key(&votes)?.to_owned();
    votes
        .into_iter()
        .filter(|vote| vote.0 == wanted)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|vote| vote.0)
}

pub(super) fn accepted_key(votes: &[(String, f32)]) -> Option<&str> {
    let best = votes.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    let agreeing = votes.iter().filter(|vote| vote.0 == best.0).count();
    let accepted = agreeing >= 3 && best.1 >= 0.80
        || agreeing >= 4 && agreeing == votes.len() && best.1 >= 0.75;
    accepted.then_some(best.0.as_str())
}

pub(super) fn key_text(text: &str) -> Option<String> {
    let mut chars = text.chars();
    if let Some(c) = chars.next()
        && chars.next().is_none()
        && (c.is_ascii_alphanumeric() || matches!(c, '↑' | '↓' | '←' | '→' | '↵' | '⌫' | '⌦'))
    {
        return Some(if c.is_ascii_alphabetic() {
            c.to_ascii_uppercase().to_string()
        } else {
            c.to_string()
        });
    }
    let lower = text.to_ascii_lowercase();
    let word = match lower.as_str() {
        "enter" => "Enter",
        "return" => "Return",
        "space" => "Space",
        "esc" => "Esc",
        "tab" => "Tab",
        "delete" => "Delete",
        _ => {
            let bytes = text.as_bytes();
            let function = (2..=3).contains(&bytes.len())
                && matches!(bytes[0], b'F' | b'f')
                && bytes[1..].iter().all(u8::is_ascii_digit)
                && text[1..]
                    .parse::<u8>()
                    .is_ok_and(|number| (1..=24).contains(&number));
            return function.then(|| text.to_ascii_uppercase());
        }
    };
    Some(word.to_string())
}

// Re-read a low-confidence label only when two independent crops agree, and
// accept the result only when it is a one-edit correction of the original.
// This keeps the common trailing-duplicate fix while leaving unrelated text
// alone.
pub(super) fn close_label(old: &str, new: &str) -> bool {
    let a: Vec<char> = old.chars().collect();
    let b: Vec<char> = new.chars().collect();
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (short, long) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    let mut i = 0;
    while i < short.len() && short[i] == long[i] {
        i += 1;
    }
    let mut j = 0;
    while j < short.len() - i && short[short.len() - 1 - j] == long[long.len() - 1 - j] {
        j += 1;
    }
    if short.len() == long.len() {
        short.len() - i - j <= 1
    } else {
        short.len() - i - j == 0
    }
}

pub(super) fn take_read(reads: &mut usize) -> bool {
    if *reads == 0 {
        false
    } else {
        *reads -= 1;
        true
    }
}

pub(super) fn accepted_label(votes: &[(String, f32)]) -> Option<&str> {
    let first = votes.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    let agreeing = votes.iter().filter(|vote| vote.0 == first.0).count();
    (agreeing >= 2 && first.1 >= 0.95).then_some(first.0.as_str())
}

fn label_text(
    engine: &mut RustO,
    image: &RgbImage,
    item: &TextResult,
    cancel: &AtomicBool,
    reads: &mut usize,
) -> Option<String> {
    if item.score >= 0.95 {
        return None;
    }
    let f = item.frame;
    if f.left < 0.
        || f.top < 0.
        || f.width < 0.
        || f.height < 0.
        || !f.width.is_finite()
        || !f.height.is_finite()
        || f.left > image.width() as f32
        || f.top > image.height() as f32
        || f.left + f.width > image.width() as f32
        || f.top + f.height > image.height() as f32
    {
        return None;
    }
    let (x, y) = (f.left.round() as u32, f.top.round() as u32);
    let (w, h) = (f.width.round() as u32, f.height.round() as u32);
    let mut votes = Vec::new();
    for divisor in [8, 4, 3] {
        if cancel.load(Ordering::Acquire) || !take_read(reads) {
            return None;
        }
        let pad = (h / divisor).max(2);
        let left = x.saturating_sub(pad);
        let top = y.saturating_sub(pad);
        let right = (x + w + pad).min(image.width());
        let bottom = (y + h + pad).min(image.height());
        let im = imageops::crop_imm(image, left, top, right - left, bottom - top).to_image();
        let Ok(mat) = Mat::from_rgb8(im.width(), im.height(), im.into_raw()) else {
            continue;
        };
        let Ok(result) = engine.rec.run(&[mat], false) else {
            continue;
        };
        let Some(&score) = result.scores.first() else {
            continue;
        };
        let Some(text) = result.txts.into_iter().next() else {
            continue;
        };
        let text = text.trim().to_owned();
        if !text.is_empty()
            && !text.contains(['\n', '\t'])
            && close_label(&item.text, &text)
            && score >= 0.90
        {
            votes.push((text, score));
        }
    }
    accepted_label(&votes).map(str::to_owned)
}

pub(super) fn refine(
    engine: &mut RustO,
    image: &RgbImage,
    items: &mut [TextResult],
    cancel: &AtomicBool,
) {
    if !(4..=144).contains(&items.len())
        || !(240..=3400).contains(&image.width())
        || image.height() > 4500
    {
        return;
    }
    let mut rows = scan(image, items, cancel);
    if rows.len() < 4
        || !rows.iter().any(|r| r.symbols.contains('⌘'))
        || !rows.iter().any(|r| r.symbols.contains(['⌥', '⇧']))
    {
        return;
    }
    rows.sort_by_key(|r| r.y);
    let x = items[rows[0].index].frame.left;
    if rows
        .iter()
        .any(|r| (items[r.index].frame.left - x).abs() > r.h as f32)
        || rows
            .windows(2)
            .any(|a| a[1].y - a[0].y < a[0].h.max(a[1].h))
    {
        return;
    }
    let mut label_reads = 12;
    for row in rows.into_iter().take(20) {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let key = match row.key {
            Some(k) => {
                let Some(key) = read(engine, image, k, cancel) else {
                    continue;
                };
                key
            }
            None => String::new(),
        };
        let mut old = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let f = item.frame;
            if i != row.index && (f.top + f.height * 0.5 - row.y as f32).abs() < row.h as f32 * 0.52
            {
                old.push(i);
            }
        }
        if old.iter().any(|&i| {
            let f = items[i].frame;
            f.left < (row.left - row.h / 2) as f32
                || f.left + f.width > (row.right + row.h / 2) as f32
        }) {
            continue;
        }
        let prev: String = old
            .iter()
            .flat_map(|&i| items[i].text.chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        // A key read by several independent crops can replace a partial or
        // wrong OCR fragment inside this shortcut column. When geometry
        // contains no separate key, retain the stricter suffix check.
        if row.key.is_none() {
            let rest = if let Some(rest) = prev.strip_suffix(&key) {
                rest
            } else {
                continue;
            };
            if rest.chars().count() > row.symbols.chars().count() {
                continue;
            }
        }
        if let Some(label) = label_text(engine, image, &items[row.index], cancel, &mut label_reads)
        {
            items[row.index].text = label;
        }
        for i in old {
            items[i].text.clear();
        }
        items[row.index].text.push('\t');
        items[row.index].text.push_str(&row.symbols);
        items[row.index].text.push_str(&key);
    }
}
