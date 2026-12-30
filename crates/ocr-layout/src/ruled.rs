//! Use a continuous divider plus horizontal rules on both sides of each
//! record. A repeated pair of left margins alone could be a chat or menu.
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
