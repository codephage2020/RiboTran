//! Geometric recognition of keyboard modifiers absent from the model dictionary.
//! Compare the ink to scale-independent strokes, never to a system font or a
//! stored crop. Skip weak, clipped or ambiguous images.
use super::Mark;
use image::RgbImage;

#[derive(Copy, Clone)]
pub(super) struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

type Segment = (f32, f32, f32, f32);

fn dist((x, y): (f32, f32), (a, b, c, d): Segment) -> f32 {
    let (u, v) = (c - a, d - b);
    let t = (((x - a) * u + (y - b) * v) / (u * u + v * v)).clamp(0., 1.);
    ((a - x + u * t).powi(2) + (b - y + v * t).powi(2)).sqrt()
}

#[derive(Clone, Copy)]
enum Shape {
    Command {
        radius: f32,
        center: f32,
        weight: f32,
    },
    Option {
        weight: f32,
    },
    Shift {
        head: f32,
        weight: f32,
    },
    Delete {
        tip: f32,
        cross: f32,
        weight: f32,
    },
}

impl Shape {
    // Distance from the ink at normalized glyph coordinates. Fold symmetric
    // shapes before projecting onto the nearest line or loop.
    fn distance(self, x: f32, y: f32) -> f32 {
        let a = x.min(1. - x);
        let b = y.min(1. - y);
        match self {
            Self::Command {
                radius,
                center,
                weight,
            } => {
                let circle = (((a - center).powi(2) + (b - center).powi(2)).sqrt() - radius).abs();
                let at = center + radius;
                circle
                    .min(dist((a, b), (center, at, 0.5, at)))
                    .min(dist((a, b), (at, center, at, 0.5)))
                    - weight
            }
            Self::Option { weight: r } => {
                let edge = 1. - r;
                dist((x, y), (r, r, 0.31, r))
                    .min(dist((x, y), (0.31, r, 0.68, edge)))
                    .min(dist((x, y), (0.68, edge, edge, edge)))
                    .min(dist((x, y), (0.63, r, edge, r)))
                    - r
            }
            Self::Shift { head: h, weight: r } => {
                dist((a, y), (r, h, 0.5, r))
                    .min(dist((a, y), (r, h, 0.3, h)))
                    .min(dist((a, y), (0.3, h, 0.3, 1. - r)))
                    .min(dist((a, y), (0.3, 1. - r, 0.5, 1. - r)))
                    - r
            }
            Self::Delete {
                tip: p,
                cross: k,
                weight: r,
            } => {
                dist((x, b), (r, 0.5, p, r))
                    .min(dist((x, b), (p, r, 1. - r, r)))
                    .min(dist((x, b), (1. - r, r, 1. - r, 0.5)))
                    .min(dist((x, b), (0.47, k, 0.62, 0.5)))
                    .min(dist((x, b), (0.62, 0.5, 0.77, k)))
                    - r
            }
        }
    }
}
// Stroke weights and proportions for narrow and wide system typefaces.
const COMMAND: Shape = Shape::Command {
    radius: 0.13,
    center: 0.19,
    weight: 0.067,
};
const BROAD: Shape = Shape::Command {
    radius: 0.162,
    center: 0.216,
    weight: 0.061,
};
const OPTION: &[Shape] = &[
    Shape::Option { weight: 0.108 },
    Shape::Option { weight: 0.055 },
];
const SHIFT: &[Shape] = &[
    Shape::Shift {
        head: 0.39,
        weight: 0.087,
    },
    Shape::Shift {
        head: 0.57,
        weight: 0.054,
    },
    Shape::Shift {
        head: 0.51,
        weight: 0.043,
    },
    Shape::Shift {
        head: 0.26,
        weight: 0.049,
    },
];
const DELETE: &[Shape] = &[
    Shape::Delete {
        tip: 0.30,
        cross: 0.3,
        weight: 0.08,
    },
    Shape::Delete {
        tip: 0.355,
        cross: 0.3,
        weight: 0.046,
    },
    Shape::Delete {
        tip: 0.35,
        cross: 0.18,
        weight: 0.084,
    },
];

struct Line {
    ink: Vec<u8>,
    width: usize,
    threshold: u8,
    faint: u8,
    height: usize,
}
impl Line {
    fn new(image: &RgbImage, sparse: bool) -> Option<Self> {
        let mut histogram = [0usize; 256];
        let mut ink: Vec<u8> = image
            .pixels()
            .map(|pixel| {
                let [r, g, b] = pixel.0.map(u32::from);
                let l = ((r * 299 + g * 587 + b * 114 + 500) / 1000) as u8;
                histogram[l as usize] += 1;
                l
            })
            .collect();
        if ink.is_empty() {
            return None;
        }
        let light = histogram[..120].iter().sum::<usize>() * 2 < ink.len();
        if light {
            histogram.reverse();
            for v in &mut ink {
                *v = 255 - *v;
            }
        }
        let quantile = |n: usize| {
            let mut total = 0;
            histogram
                .iter()
                .position(|&k| {
                    total += k;
                    total > n
                })
                .unwrap_or(255) as u8
        };
        let bg = quantile(ink.len() / 2);
        let fg = quantile(if sparse {
            ink.len() - 1 - (ink.len() / 1000).min(32)
        } else {
            ink.len() * 98 / 100
        });
        if fg.saturating_sub(bg) < 82 {
            return None;
        }
        let threshold = bg + ((fg - bg) as f32 * 0.42).round() as u8;
        Some(Self {
            ink,
            width: image.width() as usize,
            height: image.height() as usize,
            threshold,
            faint: bg + ((fg - bg) as f32 * 0.30).round() as u8,
        })
    }

    fn column_threshold(&self, thin: bool) -> u8 {
        if thin { self.faint } else { self.threshold }
    }

    // A regular pass can stop at one clear modifier and a key while a paler
    // modifier earlier in the same column remains below its threshold.
    fn faint_outside(&self, marks: &[Mark], key: Option<Rect>) -> bool {
        let end = key
            .map(|k| k.x)
            .or_else(|| marks.last().map(|m| m.x + m.w + self.height * 2))
            .unwrap_or(self.width)
            .min(self.width);
        if end < 4 {
            return false;
        }
        let mut columns = vec![false; end];
        for row in self.ink.chunks_exact(self.width) {
            for (column, &value) in columns.iter_mut().zip(&row[..end]) {
                *column |= value > self.faint;
            }
        }
        for mark in marks {
            let left = mark.x.min(end);
            let right = (mark.x + mark.w).min(end);
            if left < right {
                columns[left..right].fill(false);
            }
        }
        let mut run = 0;
        for column in columns {
            run = if column { run + 1 } else { 0 };
            if run >= 4 {
                return true;
            }
        }
        false
    }

    // A line frame may include thin rules at its edges.
    fn bounds(&self, l: usize, r: usize, thin: bool) -> Option<Rect> {
        // Small modifiers can be much paler than a neighbouring key.
        // Keep their antialiased edges out of the vertical extent.
        let threshold = if thin && r - l <= 16 {
            let peak = self
                .ink
                .chunks_exact(self.width)
                .flat_map(|row| &row[l..r])
                .copied()
                .max()?;
            self.faint + peak.saturating_sub(self.faint) / 6
        } else {
            self.column_threshold(thin)
        };
        let min_height = if thin { 12 } else { 19 };
        let mut top = self.height;
        let mut bottom = 0;
        for (y, row) in self.ink.chunks_exact(self.width).enumerate() {
            if row[l..r].iter().any(|&v| v > threshold) {
                top = top.min(y);
                bottom = y + 1;
            }
        }
        let h = bottom.checked_sub(top)?;
        ((6..=48).contains(&h)
            && h * 100 >= self.height * min_height
            && h * 100 <= self.height * 82)
            .then_some(Rect {
                x: l,
                y: top,
                w: r - l,
                h,
            })
    }

    // Normalized correlation tolerates dark backgrounds and antialiasing.
    fn correlation(&self, b: Rect, symbol: Shape, dx: f32, dy: f32) -> f32 {
        let mut xy = 0.;
        let mut x = 0.;
        let mut y = 0.;
        let mut xx = 0.;
        let mut yy = 0.;
        let side = b.w.min(b.h) as f32;
        let step = if b.w.min(b.h) >= 24 { 2 } else { 1 };
        for j in (0..b.h).step_by(step) {
            for i in (0..b.w).step_by(step) {
                let u = (i as f32 + 0.5 - dx) / b.w as f32;
                let v = (j as f32 + 0.5 - dy) / b.h as f32;
                let a = (0.5 - symbol.distance(u, v) * side).clamp(0., 1.);
                let z = self.ink[(b.y + j) * self.width + b.x + i] as f32;
                xy += z * a;
                x += a;
                y += z;
                xx += a * a;
                yy += z * z;
            }
        }
        let n = (b.w.div_ceil(step) * b.h.div_ceil(step)) as f32;
        let contrast = n * yy - y * y;
        if contrast < 16. * n * n {
            return 0.;
        }
        (n * xy - x * y) / ((n * xx - x * x) * contrast).max(1.).sqrt()
    }

    fn matches(&self, b: Rect, symbol: Shape, threshold: f32, budget: &mut usize) -> bool {
        let work = if b.h.min(b.w) >= 24 {
            b.w.div_ceil(2) * b.h.div_ceil(2)
        } else {
            b.w * b.h
        };
        if *budget < work {
            return false;
        }
        *budget -= work;
        let mut best = self.correlation(b, symbol, 0., 0.);
        if best < 0.35 || best >= threshold {
            return best >= threshold;
        }
        for dx in [-0.42, 0., 0.42] {
            for dy in [-0.42, 0., 0.42] {
                if dx == 0. && dy == 0. {
                    continue;
                }
                if *budget < work {
                    return false;
                }
                *budget -= work;
                best = best.max(self.correlation(b, symbol, dx, dy));
                if best >= threshold {
                    return true;
                }
            }
        }
        false
    }
}

pub(super) fn detect(im: &RgbImage, budget: &mut usize) -> Vec<Mark> {
    let Some(line) = Line::new(im, false) else {
        return vec![];
    };
    line.marks(budget, false)
}

impl Line {
    fn marks(&self, budget: &mut usize, thin: bool) -> Vec<Mark> {
        let line = self;
        let threshold = self.column_threshold(thin);
        let mut columns = vec![false; line.width];
        for row in line.ink.chunks_exact(line.width) {
            for (col, &v) in columns.iter_mut().zip(row) {
                *col |= v > threshold;
            }
        }
        let mut out = vec![];
        let mut r = 0;
        while r < line.width {
            if !columns[r] {
                r += 1;
                continue;
            }
            let l = r;
            while r < line.width && columns[r] {
                r += 1;
            }
            if r - l < 4 || r - l > line.height || *budget == 0 {
                continue;
            }
            let Some(mut b) = line.bounds(l, r, thin) else {
                continue;
            };
            let mut ratio = b.w as f32 / b.h as f32;
            // A modifier and an adjoining letter can share one ink column.
            let mut touching = false;
            if (1.24..1.92).contains(&ratio)
                && b.w >= 12
                && b.h * 100 < line.height * 62
                && let Some(half) = line.bounds(l, l + b.w.div_ceil(2), thin)
                && (0.82..=1.22).contains(&(half.w as f32 / half.h as f32))
                && line.matches(half, COMMAND, 0.72, budget)
            {
                b = half;
                ratio = 1.;
                touching = true;
            }
            let symbol = if touching
                || (0.83..=1.22).contains(&ratio)
                    && (line.matches(b, COMMAND, 0.72, budget)
                        || b.h >= 10 && line.matches(b, BROAD, 0.73, budget))
            {
                '⌘'
            } else if (0.88..=1.86).contains(&ratio)
                && OPTION.iter().any(|&s| line.matches(b, s, 0.75, budget))
            {
                '⌥'
            } else if (0.48..=1.32).contains(&ratio)
                && SHIFT.iter().any(|&s| line.matches(b, s, 0.79, budget))
            {
                '⇧'
            } else if (1.18..=1.77).contains(&ratio)
                && DELETE.iter().any(|&s| line.matches(b, s, 0.79, budget))
            {
                '⌫'
            } else {
                continue;
            };
            out.push(Mark {
                x: b.x,
                y: b.y,
                w: b.w,
                h: b.h,
                symbol,
                touching,
            });
        }
        out
    }
}

/// A shortcut column has no other ink before or between the modifiers.
/// Return the remaining, unlabelled key for an independent read.
pub(super) fn keycap(image: &RgbImage, budget: &mut usize) -> Option<(Vec<Mark>, Option<Rect>)> {
    let line = Line::new(image, true)?;
    let Some((marks, key)) = read_keycap(&line, budget, false) else {
        return (*budget > 0)
            .then(|| read_keycap(&line, budget, true))
            .flatten();
    };
    // Keep the first complete read unless lower-contrast ink reveals
    // additional modifiers before the key. Use the same shared budget.
    if marks.len() < 4
        && *budget > 0
        && line.faint_outside(&marks, key)
        && let Some(thin) = read_keycap(&line, budget, true)
        && thin.0.len() > marks.len()
    {
        return Some(thin);
    }
    Some((marks, key))
}

fn read_keycap(line: &Line, budget: &mut usize, thin: bool) -> Option<(Vec<Mark>, Option<Rect>)> {
    let threshold = line.column_threshold(thin);
    let marks = line.marks(budget, thin);
    if !(1..=4).contains(&marks.len())
        || marks
            .iter()
            .any(|m| m.touching || 2 * (2 * m.y + m.h).abs_diff(line.height) > line.height)
    {
        return None;
    }
    let mut last = 0;
    let mut start = line.width;
    for row in line.ink.chunks_exact(line.width) {
        let mut end = 0;
        for m in &marks {
            if row[end..m.x].iter().any(|&z| z > threshold) {
                return None;
            }
            end = m.x + m.w;
        }
        for (i, &v) in row.iter().enumerate().skip(end) {
            if v > threshold {
                start = start.min(i);
                last = last.max(i + 1);
            }
        }
    }
    let m = marks.last()?;
    let key = if last > 0 {
        let b = line.bounds(start, last, thin)?;
        if start - m.x - m.w > line.height * 2 || b.h < 8 || b.w > line.height * 4 || b.w * 4 < b.h
        {
            return None;
        }
        Some(b)
    } else {
        if m.symbol != '⌫' {
            return None;
        }
        None
    };
    Some((marks, key))
}
