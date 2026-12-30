//! A menu's shortcut column can consist of single characters separated by
//! large gaps. Text detection often skips these entirely. Require a group
//! of aligned shortcuts, each with a matching label, before adding a key.
use super::{AtomicBool, Mat, Ordering, RgbImage, RustO, TextResult, geometry, imageops};

struct Candidate {
    index: usize,
    y: i32,
    h: i32,
    left: i32,
    right: i32,
    symbols: String,
    key: Option<geometry::Rect>,
}

fn scan(image: &RgbImage, items: &[TextResult], cancel: &AtomicBool) -> Vec<Candidate> {
    let mut budget = 1_800_000;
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
        let last = marks.last().unwrap();
        let right = key.map_or(last.x + last.w, |k| k.x + k.w);
        if let Some(k) = &mut key {
            k.x += x as usize;
            k.y += y as usize;
        }
        found.push(Candidate {
            index: i,
            y: (y + h / 2) as i32,
            h: h as i32,
            left: x as i32 + marks[0].x as i32,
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
    let mut old = None;
    for pad in [(h / 10).max(1), h / 4] {
        if cancel.load(Ordering::Acquire)
            || x + w + pad > image.width()
            || y + h + pad > image.height()
        {
            return None;
        }
        let im = imageops::crop_imm(
            image,
            x.checked_sub(pad)?,
            y.checked_sub(pad)?,
            w + 2 * pad,
            h + 2 * pad,
        )
        .to_image();
        let mat = Mat::from_rgb8(im.width(), im.height(), im.into_raw()).ok()?;
        let result = engine.rec.run(&[mat], false).ok()?;
        let text = result.txts.into_iter().next()?;
        if !(0.96..=1.).contains(result.scores.first()?)
            || !(text.len() == 1 && text.as_bytes()[0].is_ascii_alphanumeric()
                || matches!(text.as_str(), "Enter" | "Space" | "Esc" | "Tab" | "Return"))
        {
            return None;
        }
        if old.as_ref().is_some_and(|o| o != &text) {
            return None;
        }
        old = Some(text);
    }
    old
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
    if rows.iter().any(|r| {
        (r.right - rows[0].right).abs() > r.h || (items[r.index].frame.left - x).abs() > r.h as f32
    }) || rows
        .windows(2)
        .any(|a| a[1].y - a[0].y < a[0].h.max(a[1].h))
    {
        return;
    }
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
        // Never drop an existing key. A fragment over a modifier can
        // itself look like an unrelated letter, digit or arrow.
        let rest = if let Some(rest) = prev.strip_suffix(&key) {
            rest
        } else if row.key.is_some_and(|k| {
            old.iter().all(|&i| {
                let f = items[i].frame;
                f.left + f.width <= k.x as f32
            })
        }) {
            &prev
        } else {
            continue;
        };
        if rest.chars().count() > row.symbols.chars().count() {
            continue;
        }
        for i in old {
            items[i].text.clear();
        }
        items[row.index].text.push('\t');
        items[row.index].text.push_str(&row.symbols);
        items[row.index].text.push_str(&key);
    }
}
