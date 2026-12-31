//! A pair of repeated margins can also be a chat or a menu. Require
//! either a visible grid or a complete, shaded label-and-description table.
use super::{Output, Row, columns};
use std::ops::RangeInclusive;

struct Image<'a> {
    width: usize,
    rgb: &'a [[u8; 3]],
}

impl Image<'_> {
    // Look for a narrow line of either polarity. Most samples must agree,
    // allowing for intersections with perpendicular rules.
    fn line(&self, span: [f64; 2], axis: RangeInclusive<f64>, pitch: f64, vertical: bool) -> bool {
        let (w, h) = (self.width, self.rgb.len() / self.width);
        let (along, across, stride, step) = if vertical { (h, w, w, 1) } else { (w, h, 1, w) };
        let [from, to] = span;
        let d = (0.09 * pitch).round().max(1.) as usize;
        let (start, end) = (axis.start().round() as usize, axis.end().round() as usize);
        if from < 0.
            || to >= along as f64
            || from >= to
            || start < d
            || end.saturating_add(d) >= across
        {
            return false;
        }
        let intensity = |i: usize| self.rgb[i].into_iter().map(i16::from).sum::<i16>();
        (start..=end).any(|center| {
            let mut votes: i16 = 0;
            for i in 0..16 {
                let x = (from + (to - from) * (i as f64 + 0.5) / 16.) as usize;
                let p = x * stride + center * step;
                let a = intensity(p - step * d) - intensity(p);
                let b = intensity(p + step * d) - intensity(p);
                votes += i16::from(a.min(b) >= 36) - i16::from(a.max(b) <= -36);
            }
            votes.abs() >= 13
        })
    }

    fn levels(&self, l: f64, r: f64, y: f64) -> Option<(i16, i16)> {
        if l < 0. || y < 0. {
            return None;
        }
        let line = self.rgb.chunks_exact(self.width).nth(y as usize)?;
        let pixels = line.get(l as usize..=r as usize)?;
        Some(pixels.iter().fold((765, 0), |(lo, hi), &rgb| {
            let v = rgb.into_iter().map(i16::from).sum::<i16>();
            (lo.min(v), hi.max(v))
        }))
    }

    // Without vertical rules, require a full page of labels and descriptions,
    // a visibly distinct two-part header and a rule after each complete sentence.
    fn descriptions(&self, rows: &[Row], h: f64) -> Option<String> {
        let head = rows.first()?;
        let [a, b] = head.cells.as_slice() else {
            return None;
        };
        let pitch = rows.get(1)?.y - head.y;
        if !(1.2 * h..=3.2 * h).contains(&pitch)
            || b.left - a.left < 8. * h
            || (a.y() - b.y()).abs() > 0.2 * h
        {
            return None;
        }
        for c in [a, b] {
            let (lo, hi) = self.levels(c.left, c.right, c.y())?;
            if hi - lo < 60
                || c.height() < 1.05 * h
                || c.width() > 5. * h
                || !c.text.chars().all(|x| x.is_alphabetic() || x == ' ')
            {
                return None;
            }
        }
        let end = rows
            .iter()
            .flat_map(|r| &r.cells)
            .map(|c| c.right)
            .fold(b.right, f64::max);
        let span = [a.left, end];
        let fill = |y| {
            let (lo, hi) = self.levels(a.left, end, y)?;
            (hi - lo <= 12).then_some((lo + hi) / 2)
        };
        let paper = fill(head.y - 0.75 * pitch)?;
        let shade = fill(head.y - 0.35 * pitch)?;
        if (paper - shade).abs() < 24 || (fill(head.y + 0.35 * pitch)? - shade).abs() > 12 {
            return None;
        }

        // Sampled votes alone can miss a narrow break between two lists.
        let zone = |y: f64| y - 0.12 * pitch..=y + 0.12 * pitch;
        let rule = |y: f64| {
            let band = zone(y);
            self.line(span, band.clone(), pitch, false)
                && (*band.start() as usize..=*band.end() as usize).any(|i| {
                    self.levels(a.left, end, i as f64).is_some_and(|(lo, hi)| {
                        hi <= paper.min(shade) - 36 || lo >= paper.max(shade) + 36
                    })
                })
        };
        if !rule(head.y - 0.5 * pitch) || !rule(head.y + 0.5 * pitch) {
            return None;
        }
        let sentence = |s: &str| s.ends_with(['.', '?', '!', '。', '？', '！']);
        let mut text = format!("{}\t{}", a.text, b.text);
        let mut pair = [String::new(), String::new()];
        let mut wrap = None;
        let mut records = 0;
        for lines in rows.windows(2) {
            let (prev, row) = (&lines[0], &lines[1]);
            let right = row.cells.last()?;
            let step = row.y - prev.y;
            if row.cells.len() > 2
                || (right.left - b.left).abs() > 0.4 * h
                || row
                    .cells
                    .iter()
                    .any(|c| !c.text.chars().any(char::is_alphabetic))
            {
                return None;
            }
            if let [left, _] = row.cells.as_slice()
                && ((left.y() - right.y()).abs() > 0.2 * h
                    || (left.left - a.left).abs() > 0.4 * h
                    || right.left - left.right < 0.5 * h)
            {
                return None;
            }
            let first = pair[0].is_empty();
            if first {
                let [left, _] = row.cells.as_slice() else {
                    return None;
                };
                if (step - pitch).abs() > 0.25 * h
                    || (fill(row.y - 0.35 * pitch)? - paper).abs() > 12
                    || left.width() < 1.2 * a.width()
                    || right.width() < 2. * b.width()
                    || sentence(&left.text)
                {
                    return None;
                }
            } else {
                // Confirm wrapping on the right before joining a line in
                // both columns. Both preceding lines must fill their cells.
                if !(0.5 * pitch..=0.78 * pitch).contains(&step)
                    || end - prev.cells.last()?.right > 1.5 * h
                    || self.line([a.left, b.left], zone(prev.y + 0.5 * pitch), pitch, false)
                    || row.cells.len() == 2
                        && (wrap.is_none()
                            || prev.cells.len() != 2
                            || b.left - prev.cells[0].right > 1.5 * h)
                    || (*wrap.get_or_insert(step) - step).abs() > 0.15 * h
                {
                    return None;
                }
            }
            for (dst, c) in pair.iter_mut().rev().zip(row.cells.iter().rev()) {
                if !first
                    && c.text.starts_with(|c: char| c.is_ascii())
                    && !dst.ends_with(['-', '‐', '‑', '–', '—'])
                {
                    dst.push(' ');
                }
                dst.push_str(&c.text);
            }
            if sentence(&right.text) {
                if !rule(row.y + 0.5 * pitch) {
                    return None;
                }
                for (sep, s) in ['\n', '\t'].into_iter().zip(&mut pair) {
                    text.push(sep);
                    text.push_str(s);
                    s.clear();
                }
                records += 1;
            }
        }
        (records >= 3 && pair[0].is_empty()).then_some(text)
    }

    // Return the number of physical lines examined even on a missing bottom
    // rule, so a clipped grid cannot trigger repeated scans of the same rows.
    fn scan(&self, rows: &[Row], h: f64) -> Option<(usize, bool)> {
        let [a, b] = rows[0].cells.as_slice() else {
            return None;
        };
        let pitch = rows[1].y - rows[0].y;
        if !(1.2 * h..=3.2 * h).contains(&pitch)
            || rows[1].cells.len() != 2
            || b.left - a.right < h
            || a.width().max(b.width()) > 8. * h
        {
            return None;
        }
        let span = [a.left, b.right];
        let rule = |y: f64| self.line(span, y - 0.18 * pitch..=y + 0.18 * pitch, pitch, false);
        let divider = a.right.max(b.left - pitch)..=b.left;
        let depth = [rows[0].y, rows[2].y];
        if !rule(rows[0].y - 0.5 * pitch) || !self.line(depth, divider, pitch, true) {
            return None;
        }
        let mut records = 1;
        let mut count = 1;
        for pair in rows.windows(2) {
            let (prev, row) = (&pair[0], &pair[1]);
            let delta = row.y - prev.y;
            let right = row.cells.last()?;
            if (right.left - b.left).abs() > 0.6 * h {
                break;
            }
            if rule(prev.y + 0.5 * pitch) {
                let [left, _] = row.cells.as_slice() else {
                    break;
                };
                if (delta - pitch).abs() > 0.3 * h
                    || (left.left - a.left).abs() > 0.6 * h
                    || right.left - left.right < 0.5 * h
                {
                    break;
                }
                records += 1;
            } else if records == 1
                || row.cells.len() != 1
                || delta > 0.8 * pitch
                || prev.cells.last()?.width() < 8. * h
                || !right.text.chars().any(char::is_alphabetic)
            {
                break;
            }
            count += 1;
        }
        Some((count, records >= 4 && rule(rows[count - 1].y + 0.5 * pitch)))
    }
}

pub(super) fn render(rows: &[Row], h: f64, width: usize, rgb: &[[u8; 3]], out: &mut Output) {
    let image = Image { width, rgb };
    if let Some(table) = image.descriptions(rows, h) {
        out.0 = table;
        return;
    }
    let mut start = 0;
    let mut i = 0;
    while i + 3 < rows.len() {
        let (n, confirmed) = image.scan(&rows[i..], h).unwrap_or((1, false));
        if confirmed {
            columns::render(&rows[start..i], h, out);
            for row in &rows[i..i + n] {
                if let [cell] = row.cells.as_slice() {
                    if cell.text.starts_with(|c: char| c.is_ascii()) {
                        out.0.push(' ');
                    }
                    out.0.push_str(&cell.text);
                } else {
                    out.table_row(row, &rows[i]);
                }
            }
            start = i + n;
        }
        i += n;
    }
    columns::render(&rows[start..], h, out);
}
