//! Confirm case and dash changes on the original pixels. Keep the layout and spacing.
use image::{RgbImage, imageops};
use rusto::{DetectTextResult, RustO, TextResult, image_impl::Mat};
use std::sync::atomic::{AtomicBool, Ordering};

const X_HEIGHT: &[u8] = b"acemnorsuvwxz";

#[derive(Clone, Copy)]
struct Glyph {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl Glyph {
    // Compare RGB, including antialiased edges above and below the glyph.
    fn matches(self, b: Self, image: &RgbImage) -> bool {
        let a = self;
        let pixel = |g: Glyph, x, y| image.get_pixel(g.x + x, g.y - 1 + y);
        a.w == b.w
            && a.h == b.h
            && a.y.min(b.y) > 0
            && a.y.max(b.y) + a.h < image.height()
            && (0..a.h + 2).all(|y| (0..a.w).all(|x| pixel(a, x, y) == pixel(b, x, y)))
    }
}

struct Line {
    top: u32,
    bottom: u32,
    pitch: f32,
    runs: Vec<Glyph>,
}

impl Line {
    // For monospaced rows, reject glyphs away from the expected cell center.
    fn at(&self, k: usize) -> Option<Glyph> {
        let left = self.runs.first()?.x;
        self.runs.iter().copied().find(|g| {
            let pos = ((g.x - left) * 2 + g.w) as f32 / (2. * self.pitch);
            (pos - k as f32 - 0.5).abs() < 0.2
        })
    }
}

fn ink(image: &RgbImage, row: &TextResult, work: &mut u32) -> Option<Line> {
    let f = row.frame;
    if !(12.0..=72.0).contains(&f.height)
        || !(24.0..=1728.0).contains(&f.width)
        || !(0.0..=image.width() as f32 - f.width).contains(&f.left)
        || !(0.0..=image.height() as f32 - f.height).contains(&f.top)
        || (row.box_points[0].1 - row.box_points[1].1).abs() > f.height * 0.1
    {
        return None;
    }
    let (left, top) = (f.left as u32, f.top as u32);
    let (right, bottom) = (
        (f.left + f.width).ceil() as u32,
        (f.top + f.height).ceil() as u32,
    );
    if right > image.width() || bottom > image.height() {
        return None;
    }
    *work = work.saturating_sub((right - left) * (bottom - top));
    let color = |x, y| image.get_pixel(x, y);
    let bg = color(left, top);
    if *work == 0 || bg != color(right - 1, top) || bg != color(left, bottom - 1) {
        return None;
    }
    let mut runs = Vec::<Glyph>::new();
    for x in left..right {
        let mut ys = (top..bottom).filter(|&y| {
            let p = color(x, y);
            (0..3).any(|k| p[k].abs_diff(bg[k]) >= 64)
        });
        let Some(y) = ys.next() else { continue };
        let end = ys.next_back().unwrap_or(y) + 1;
        if let Some(prev) = runs.last_mut().filter(|p| p.x + p.w == x) {
            let base = (prev.y + prev.h).max(end);
            prev.y = prev.y.min(y);
            prev.h = base - prev.y;
            prev.w += 1;
        } else {
            let h = end - y;
            runs.push(Glyph { x, y, w: 1, h });
        }
    }
    let last = runs.last()?;
    let pitch = (last.x + last.w - runs.first()?.x) as f32 / row.text.chars().count() as f32;
    Some(Line {
        top,
        bottom,
        pitch,
        runs,
    })
}

// Require at least three exact matches across at least two rows, with distinct neighbors.
fn supported(
    image: &RgbImage,
    rows: &[TextResult],
    i: usize,
    g: Glyph,
    guess: u8,
    pitch: f32,
    work: &mut u32,
) -> bool {
    let (mut hits, mut context, mut varied) = (0, None, false);
    let gap = rows[i].frame.height * 0.8;
    let top = rows[i].frame.top;
    let mut prev = top;
    for r in &rows[i.saturating_sub(128)..rows.len().min(i + 129)] {
        let bytes = r.text.as_bytes();
        if (r.frame.top - top).abs() < gap
            || (r.frame.top - prev).abs() < gap
            || !(0.96..=1.).contains(&r.score)
            || !(6..=112).contains(&bytes.len())
            || !bytes.is_ascii()
            || !bytes.contains(&guess)
        {
            continue;
        }
        // Only repeated word-internal hyphens are evidence. Ranges are ambiguous.
        let candidates = bytes.windows(3).enumerate().filter(|(_, s)| {
            s[1] == guess
                && (guess != b'-' || s[0].is_ascii_alphabetic() && s[2].is_ascii_alphabetic())
        });
        if guess == b'-' && candidates.clone().nth(1).is_none() {
            continue;
        }
        let Some(line) = ink(image, r, work) else {
            continue;
        };
        if (line.pitch / pitch - 1.).abs() > 0.05 {
            continue;
        }
        let before = hits;
        for (k, s) in candidates {
            if line.at(k + 1).is_some_and(|p| g.matches(p, image)) {
                varied |= *context.get_or_insert(s) != s;
                hits += 1;
                prev = r.frame.top;
                if before > 0 && hits >= 3 && varied {
                    return true;
                }
            }
        }
    }
    false
}

type Crop = [u32; 4]; // left, top, right and bottom (exclusive)
struct Check {
    replacement: String,
    crops: [Crop; 2],
    expected: String,
    changed: std::ops::Range<usize>,
}
impl Check {
    fn accepts(&self, text: &str, score: f32, conf: &[f32]) -> bool {
        let span = self.changed.clone();
        let min = if span.len() == 1 { 0.95 } else { 0.93 };
        score >= 0.94
            && conf.len() == text.len()
            && text.get(span.clone()) == self.expected.get(span.clone())
            && text.replace(' ', "") == self.expected
            && conf
                .get(span)
                .is_some_and(|xs| xs.iter().all(|&p| p >= min))
    }

    fn confirm(&self, engine: &mut RustO, image: &RgbImage, cancel: &AtomicBool) -> Option<()> {
        for [x, y, r, b] in self.crops {
            let (w, h) = (r.checked_sub(x)?, b.checked_sub(y)?);
            if cancel.load(Ordering::Acquire)
                || r > image.width()
                || b > image.height()
                || !(8..=96).contains(&h)
                || !(12..=512).contains(&w)
                || w > 16 * h
            {
                return None;
            }
            let data = imageops::crop_imm(image, x, y, w, h).to_image().into_raw();
            let mat = Mat::from_rgb8(w, h, data).ok()?;
            let out = engine.rec.run(&[mat], true).ok()?;
            let conf = &out.word_infos.first()?.as_ref()?.confs;
            self.accepts(out.txts.first()?, *out.scores.first()?, conf)
                .then_some(())?;
        }
        Some(())
    }
}

// Three x-height letters and two taller glyphs sharing a baseline.
fn suffix(image: &RgbImage, row: &TextResult, work: &mut u32) -> Option<Check> {
    let mut replacement = row.text.clone();
    let n = replacement.len();
    let runs = ink(image, row, work)?.runs;
    if runs.len() != n || runs.iter().any(|g| g.w < 3) {
        return None;
    }
    let (base, last) = (runs[n - 3], runs[n - 1]);
    let (h, r) = (last.h, last.x + last.w);
    if h < 10
        || base.h < 7
        || h < base.h + 3
        || !(1.25..=1.6).contains(&(h as f32 / base.h as f32))
        || r + h / 2 > (row.frame.left + row.frame.width).ceil() as u32
        || runs[n - 5..].iter().enumerate().any(|(k, g)| {
            let expected = if k < 3 { base.y } else { last.y };
            g.y != expected || (g.y + g.h).abs_diff(base.y + base.h) > 1
        })
    {
        return None;
    }
    let p = h / 9;
    let (x, y) = (base.x.checked_sub(p)?, last.y.checked_sub(p)?);
    let crop = |pad| [x, y, r + pad, last.y + h + p];
    replacement[n - 2..].make_ascii_uppercase();
    Some(Check {
        expected: replacement[n - 3..].to_owned(),
        replacement,
        crops: [crop(p), crop(h / 2)],
        changed: 1..3,
    })
}

fn propose(image: &RgbImage, rows: &[TextResult], i: usize, work: &mut u32) -> Option<Check> {
    let row = &rows[i];
    let s = row.text.as_bytes();
    if !(0.90..0.995).contains(&row.score) || !(5..=112).contains(&s.len()) {
        return None;
    }
    if s.len() <= 14
        && s.iter().all(u8::is_ascii_lowercase)
        && s[s.len() - 5..].iter().all(|c| X_HEIGHT.contains(c))
    {
        return suffix(image, row, work);
    }
    let (replacement, at) = if let Some((a, b)) = row.text.split_once('–') {
        if !a.is_ascii() || !b.is_ascii() || a.len() < 3 || b.len() < 3 {
            return None;
        }
        let pair = [a.as_bytes()[a.len() - 1], b.as_bytes()[0]];
        if !pair.iter().all(u8::is_ascii_alphanumeric) || pair.iter().all(u8::is_ascii_digit) {
            return None;
        }
        (format!("{a}-{b}"), a.len())
    } else {
        if !s.is_ascii() || s.len() < 6 {
            return None;
        }
        let at = s.windows(4).position(|c| {
            c[0].is_ascii_punctuation()
                && c[1].is_ascii_uppercase()
                && X_HEIGHT.contains(&c[1].to_ascii_lowercase())
                && c[2..].iter().all(|b| X_HEIGHT.contains(b))
        })? + 1;
        let mut text = row.text.clone();
        text[at..at + 1].make_ascii_lowercase();
        (text, at)
    };
    let line = ink(image, row, work)?;
    let g = line.at(at)?;
    let guess = replacement.as_bytes()[at];
    if !(8.0..=40.0).contains(&line.pitch) || g.w as f32 > 0.93 * line.pitch || g.x < 2 || g.y < 2 {
        return None;
    }
    let (crops, expected, changed) = if guess == b'-' {
        let near = &replacement[at - 3..at + 4];
        if g.h < 2 || g.w < 4 * g.h || near.contains(' ') {
            return None;
        }
        let mid = g.x + g.w / 2;
        let d = (3.5 * line.pitch).round() as u32;
        let x = mid.checked_sub(d)?;
        let crop = |j| [x, line.top + j, mid + d, line.bottom - j];
        let pad = (line.bottom - line.top) / 6;
        ([crop(pad), crop(pad + 1)], near.to_owned(), 3..4)
    } else {
        // Match both following x-height letters and require a taller glyph in the row.
        let tall = |p: &Glyph| p.y + 3 <= g.y && p.h * 4 >= g.h * 5;
        let level = |p: Glyph| p.y.abs_diff(g.y) <= 1 && (p.y + p.h).abs_diff(g.y + g.h) <= 1;
        if g.h < 8
            || g.h * 2 > line.bottom - line.top
            || !level(line.at(at + 1)?)
            || !level(line.at(at + 2)?)
            || !line.runs.iter().any(tall)
        {
            return None;
        }
        let last = line.runs.last()?;
        let crop = |pad| [g.x - 2, g.y, last.x + last.w + 2, g.y + g.h + 1 + pad];
        let near = replacement[at..].replace(' ', "");
        ([crop(0), crop(g.h / 3)], near, 0..1)
    };
    supported(image, rows, i, g, guess, line.pitch, work).then_some(Check {
        replacement,
        crops,
        expected,
        changed,
    })
}

pub(super) fn refine(
    engine: &mut RustO,
    image: &RgbImage,
    data: &mut DetectTextResult,
    cancel: &AtomicBool,
) {
    let DetectTextResult::Structured(rows) = data else {
        return;
    };
    // Scan at most two megapixels and perform up to four small recognitions.
    let (mut work, mut attempts) = (2_000_000, 2);
    let mut changes = Vec::new();
    for i in (0..rows.len()).rev() {
        if attempts == 0 || work < 4096 || cancel.load(Ordering::Acquire) {
            break;
        }
        let Some(check) = propose(image, rows, i, &mut work) else {
            continue;
        };
        attempts -= 1;
        if check.confirm(engine, image, cancel).is_some() {
            changes.push((i, check.replacement));
        }
    }
    // Never use a correction as evidence for another one.
    if !cancel.load(Ordering::Acquire) {
        for (i, text) in changes {
            rows[i].text = text;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    // Synthetic monospaced rows with an explicit ink height for each letter.
    fn page(words: &[&str]) -> (RgbImage, Vec<TextResult>) {
        let mut image = RgbImage::new(300, words.len() as u32 * 24);
        let mut rows = Vec::new();
        for (i, word) in words.iter().enumerate() {
            let y = i as u32 * 24;
            for (j, c) in word.chars().enumerate() {
                if c == ' ' {
                    continue;
                }
                let x = 4 + j as u32 * 12;
                let (a, b) = match c {
                    '-' | '–' => (12, 14),
                    'A'..='Z' => (6, 18),
                    _ => (9, 18),
                };
                for h in y + a..y + b {
                    for w in x..x + 8 {
                        image.put_pixel(w, h, Rgb([210; 3]));
                    }
                }
            }
            let width = 8. + word.chars().count() as f32 * 12.;
            rows.push(TextResult {
                text: word.to_string(),
                score: 0.98,
                frame: rusto::Frame::new(width, 24., y as f32, 0.),
                box_points: [(0., 0.); 4],
            });
        }
        (image, rows)
    }

    #[test]
    fn require_distinct_support_and_exclude_ranges() {
        let (mut image, mut rows) = page(&["abc–def", "ab-cd ef-gh ij-kl", "po-er uv-aw"]);
        assert!(propose(&image, &rows[..2], 0, &mut 200_000).is_none());
        let c = propose(&image, &rows, 0, &mut 200_000).unwrap();
        assert_eq!(c.replacement, "abc-def");
        assert!(c.accepts("abc-def", 0.99, &[0.98; 7]));
        assert!(!c.accepts("abc–def", 0.99, &[0.98; 7]));
        assert!(!c.accepts("abc-def", 0.99, &[0.94; 7]));
        rows[0].text = "120–150".into();
        assert!(propose(&image, &rows, 0, &mut 200_000).is_none());
        rows[0].text = "abc–def".into();
        image.put_pixel(40, 12, Rgb([209; 3]));
        assert!(propose(&image, &rows, 0, &mut 200_000).is_none());
    }

    #[test]
    fn preserve_case_when_heights_disagree() {
        let (image, mut rows) = page(&["mediaus", "menus", "menUS", "menUs", "menuID"]);
        for row in &mut rows[1..4] {
            row.text = "menus".into();
        }
        for i in [0, 1, 3, 4] {
            assert!(propose(&image, &rows, i, &mut 200_000).is_none());
        }
        let c = propose(&image, &rows, 2, &mut 200_000).unwrap();
        assert_eq!(c.replacement, "menUS");
        assert!(!c.accepts("nUs", 0.99, &[0.99; 3]));
        assert!(!c.accepts("nUS", 0.99, &[0.99, 0.99, 0.8]));
    }

    #[test]
    fn preserve_real_capital_even_with_many_lowercase_references() {
        let (image, mut rows) = page(&["Q.See(4, 1)", "Q.see(4, 1)", "uses sensors", "sessions"]);
        rows[1].text = rows[0].text.clone();
        assert!(propose(&image, &rows, 0, &mut 200_000).is_none());
        let c = propose(&image, &rows, 1, &mut 200_000).unwrap();
        assert_eq!(c.replacement, "Q.see(4, 1)");
        assert!(c.accepts("see(4,1)", 0.99, &[0.98; 8]));
        assert!(!c.accepts("see(4,7)", 0.99, &[0.98; 8]));
    }
}
