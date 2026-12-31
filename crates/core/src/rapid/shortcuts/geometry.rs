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
        forward: bool,
    },
    Arrow {
        direction: Direction,
        weight: f32,
    },
    Return {
        weight: f32,
    },
}

#[derive(Clone, Copy)]
enum Direction {
    Right,
    Left,
    Down,
    Up,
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
                forward,
            } => {
                let x = if forward { 1. - x } else { x };
                dist((x, b), (r, 0.5, p, r))
                    .min(dist((x, b), (p, r, 1. - r, r)))
                    .min(dist((x, b), (1. - r, r, 1. - r, 0.5)))
                    .min(dist((x, b), (0.47, k, 0.62, 0.5)))
                    .min(dist((x, b), (0.62, 0.5, 0.77, k)))
                    - r
            }
            Self::Arrow {
                direction,
                weight: r,
            } => {
                let (x, y) = match direction {
                    Direction::Right => (x, y),
                    Direction::Left => (1. - x, y),
                    Direction::Down => (y, x),
                    Direction::Up => (1. - y, x),
                };
                dist((x, y), (0.04, 0.5, 0.93, 0.5))
                    .min(dist((x, y), (0.59, 0.12, 0.93, 0.5)))
                    .min(dist((x, y), (0.59, 0.88, 0.93, 0.5)))
                    - r
            }
            Self::Return { weight: r } => {
                dist((x, y), (0.88, 0.12, 0.88, 0.66))
                    .min(dist((x, y), (0.88, 0.66, 0.10, 0.66)))
                    .min(dist((x, y), (0.10, 0.66, 0.37, 0.42)))
                    .min(dist((x, y), (0.10, 0.66, 0.37, 0.90)))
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
        forward: false,
    },
    Shape::Delete {
        tip: 0.355,
        cross: 0.3,
        weight: 0.046,
        forward: false,
    },
    Shape::Delete {
        tip: 0.35,
        cross: 0.18,
        weight: 0.084,
        forward: false,
    },
];
const FORWARD_DELETE: &[Shape] = &[
    Shape::Delete {
        tip: 0.30,
        cross: 0.3,
        weight: 0.08,
        forward: true,
    },
    Shape::Delete {
        tip: 0.355,
        cross: 0.3,
        weight: 0.046,
        forward: true,
    },
    Shape::Delete {
        tip: 0.35,
        cross: 0.18,
        weight: 0.084,
        forward: true,
    },
];
const RETURN: &[Shape] = &[
    Shape::Return { weight: 0.085 },
    Shape::Return { weight: 0.052 },
];

fn arrows(direction: Direction) -> [Shape; 2] {
    [
        Shape::Arrow {
            direction,
            weight: 0.085,
        },
        Shape::Arrow {
            direction,
            weight: 0.052,
        },
    ]
}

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

    // A line frame may include thin rules at its edges.
    fn bounds(&self, l: usize, r: usize, thin: bool, min_height: usize) -> Option<Rect> {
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
        let mut runs: Vec<(usize, usize, usize)> = Vec::new();
        for (y, row) in self.ink.chunks_exact(self.width).enumerate() {
            let count = row[l..r].iter().filter(|&&v| v > threshold).count();
            if count == 0 {
                continue;
            }
            if let Some((_, bottom, ink)) = runs.last_mut()
                && y <= *bottom + 2
            {
                *bottom = y + 1;
                *ink += count;
            } else {
                runs.push((y, y + 1, count));
            }
        }
        // A keycap outline can pass through the same columns above and
        // below the glyph. Keep the stroke group with the most ink, while
        // retaining the full height of word keys and disconnected glyphs.
        let (top, bottom, _) = runs.into_iter().max_by(|a, b| {
            a.2.cmp(&b.2).then_with(|| {
                let da = (a.0 + a.1).abs_diff(self.height);
                let db = (b.0 + b.1).abs_diff(self.height);
                db.cmp(&da)
            })
        })?;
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

    fn remove_keycap_frames(&mut self, budget: &mut usize) -> bool {
        let pixels = self.width.saturating_mul(self.height);
        if *budget < pixels {
            *budget = 0;
            return false;
        }
        *budget -= pixels;
        let mask: Vec<bool> = self.ink.iter().map(|&value| value > self.faint).collect();
        let mut seen = vec![false; pixels];
        let mut pending = Vec::new();
        let mut component = Vec::new();
        for start in 0..pixels {
            if !mask[start] || seen[start] {
                continue;
            }
            seen[start] = true;
            pending.push(start);
            component.clear();
            let (mut left, mut right) = (self.width, 0);
            let (mut top, mut bottom) = (self.height, 0);
            while let Some(pixel) = pending.pop() {
                component.push(pixel);
                let x = pixel % self.width;
                let y = pixel / self.width;
                left = left.min(x);
                right = right.max(x + 1);
                top = top.min(y);
                bottom = bottom.max(y + 1);
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= self.width as isize || ny >= self.height as isize {
                        continue;
                    }
                    let next = ny as usize * self.width + nx as usize;
                    if mask[next] && !seen[next] {
                        seen[next] = true;
                        pending.push(next);
                    }
                }
            }
            let w = right - left;
            let h = bottom - top;
            let area = w * h;
            let hollow = component.len() * 100 < area * 55;
            let horizontal_rule = w * 100 >= self.height * 80 && h <= 5;
            let vertical_rule = h * 100 >= self.height * 55 && w <= 5;
            let wide_frame = w * 100 >= self.height * 110 && h * 100 >= self.height * 45 && hollow;
            // Some decorative frames omit the bottom edge and span only
            // 80–109% of the crop width. Keep this narrower rule sparse so
            // hollow keyboard glyphs such as a wide backspace survive.
            let narrow_frame = w * 100 >= self.height * 80
                && w * 100 < self.height * 110
                && h * 100 >= self.height * 45
                && component.len() * 100 < area * 20;
            let edge_fragment = bottom * 4 <= self.height || top * 4 >= self.height * 3;
            if horizontal_rule || vertical_rule || wide_frame || narrow_frame || edge_fragment {
                let (pad_x, pad_y) = if vertical_rule {
                    (6, 2)
                } else if horizontal_rule {
                    (2, 4)
                } else if edge_fragment {
                    (2, 1)
                } else {
                    (3, 3)
                };
                for pixel in &component {
                    let x = pixel % self.width;
                    let y = pixel / self.width;
                    for yy in y.saturating_sub(pad_y)..(y + pad_y + 1).min(self.height) {
                        for xx in x.saturating_sub(pad_x)..(x + pad_x + 1).min(self.width) {
                            self.ink[yy * self.width + xx] = 0;
                        }
                    }
                }
            }
        }
        true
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

    fn best(&self, b: Rect, symbol: Shape, budget: &mut usize) -> f32 {
        let work = if b.h.min(b.w) >= 24 {
            b.w.div_ceil(2) * b.h.div_ceil(2)
        } else {
            b.w * b.h
        };
        if *budget < work {
            *budget = 0;
            return 0.;
        }
        *budget -= work;
        let mut best = self.correlation(b, symbol, 0., 0.);
        for dx in [-0.42, 0., 0.42] {
            for dy in [-0.42, 0., 0.42] {
                if dx == 0. && dy == 0. {
                    continue;
                }
                if *budget < work {
                    *budget = 0;
                    return best;
                }
                *budget -= work;
                best = best.max(self.correlation(b, symbol, dx, dy));
            }
        }
        best
    }

    fn shape_score(&self, b: Rect, shapes: &[Shape], budget: &mut usize) -> f32 {
        shapes
            .iter()
            .map(|&shape| self.best(b, shape, budget))
            .fold(0., f32::max)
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
        self.marks_split(budget, thin, false).0
    }

    fn marks_split(&self, budget: &mut usize, thin: bool, keycap: bool) -> (Vec<Mark>, Vec<Mark>) {
        let line = self;
        let threshold = self.column_threshold(thin);
        let strict_height = if thin { 12 } else { 19 };
        let candidate_height = if keycap { 12 } else { strict_height };
        let mut columns = vec![false; line.width];
        for row in line.ink.chunks_exact(line.width) {
            for (col, &v) in columns.iter_mut().zip(row) {
                *col |= v > threshold;
            }
        }
        let mut strict = vec![];
        let mut extra = vec![];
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
            let Some(mut b) = line.bounds(l, r, thin, candidate_height) else {
                continue;
            };
            let mut ratio = b.w as f32 / b.h as f32;
            // A modifier and an adjoining letter can share one ink column.
            let mut touching = false;
            if (1.24..1.92).contains(&ratio)
                && b.w >= 12
                && b.h * 100 < line.height * 62
                && let Some(half) = line.bounds(l, l + b.w.div_ceil(2), thin, candidate_height)
                && (0.82..=1.22).contains(&(half.w as f32 / half.h as f32))
                && line.matches(half, COMMAND, 0.72, budget)
            {
                b = half;
                ratio = 1.;
                touching = true;
            }
            let is_strict = b.h * 100 >= line.height * strict_height;
            let symbol = if keycap {
                line.keycap_symbol(b, ratio, budget)
            } else {
                if touching
                    || (0.83..=1.22).contains(&ratio)
                        && (line.matches(b, COMMAND, 0.72, budget)
                            || b.h >= 10 && line.matches(b, BROAD, 0.73, budget))
                {
                    Some('⌘')
                } else if (0.88..=1.86).contains(&ratio)
                    && OPTION.iter().any(|&s| line.matches(b, s, 0.75, budget))
                {
                    Some('⌥')
                } else if (0.48..=1.32).contains(&ratio)
                    && SHIFT.iter().any(|&s| line.matches(b, s, 0.79, budget))
                {
                    Some('⇧')
                } else if (1.18..=1.77).contains(&ratio)
                    && DELETE.iter().any(|&s| line.matches(b, s, 0.79, budget))
                {
                    Some('⌫')
                } else {
                    None
                }
            };
            let Some(symbol) = symbol else {
                continue;
            };
            let mark = Mark {
                x: b.x,
                y: b.y,
                w: b.w,
                h: b.h,
                symbol,
                touching,
            };
            if is_strict {
                strict.push(mark);
            } else {
                extra.push(mark);
            }
        }
        (strict, extra)
    }

    fn keycap_symbol(&self, b: Rect, ratio: f32, budget: &mut usize) -> Option<char> {
        let mut best = None::<(char, f32)>;
        let mut consider = |symbol: char, score: f32, threshold: f32| {
            if score >= threshold && best.is_none_or(|(_, old)| score > old) {
                best = Some((symbol, score));
            }
        };
        if (0.83..=1.22).contains(&ratio) {
            let score = self
                .best(b, COMMAND, budget)
                .max(self.best(b, BROAD, budget));
            consider('⌘', score, 0.64);
        }
        if (0.70..=2.60).contains(&ratio) {
            let score = self.shape_score(b, OPTION, budget);
            consider('⌥', score, 0.60);
        }
        if (0.48..=1.32).contains(&ratio) {
            let score = self.shape_score(b, SHIFT, budget);
            // Thin outlined Shift glyphs lose their pale diagonals at low
            // contrast. The arrow/bar/feet shape remains distinct even when
            // only its brighter central strokes survive.
            consider('⇧', score, 0.44);
        }
        if (1.08..=1.92).contains(&ratio) {
            let back = self.shape_score(b, DELETE, budget);
            let forward = self.shape_score(b, FORWARD_DELETE, budget);
            if (back - forward).abs() >= 0.025 {
                if back > forward {
                    consider('⌫', back, 0.45);
                } else {
                    consider('⌦', forward, 0.45);
                }
            }
        }
        best.map(|(symbol, _)| symbol)
    }

    fn key_shape(&self, b: Rect, budget: &mut usize) -> Option<char> {
        // Compare arrow shapes before returning a combined glyph box as an
        // arrow. A standalone arrow has no dark key letter beside it; a thin
        // outlined Shift in front of a key does.
        let ratio = b.w as f32 / b.h as f32;
        if (0.55..=1.50).contains(&ratio) {
            let mut arrow = None::<(char, f32)>;
            for (symbol, direction) in [
                ('→', Direction::Right),
                ('←', Direction::Left),
                ('↓', Direction::Down),
                ('↑', Direction::Up),
            ] {
                let score = self.shape_score(b, &arrows(direction), budget);
                if arrow.is_none_or(|(_, old)| score > old) {
                    arrow = Some((symbol, score));
                }
            }
            if let Some((symbol, score)) = arrow {
                if score >= 0.68 {
                    return Some(symbol);
                }
                // The box spans two glyphs. Look for a separate dark cluster on
                // its right; an outlined Shift plus a key has one.
                let mut dark_columns = vec![false; b.w];
                let mut dark_rows = 0;
                for y in b.y..b.y + b.h {
                    let row = &self.ink[y * self.width + b.x..y * self.width + b.x + b.w];
                    for (i, &v) in row.iter().enumerate() {
                        if v > self.threshold {
                            dark_columns[i] = true;
                            dark_rows += 1;
                        }
                    }
                }
                if dark_rows * 100 < b.w * b.h * 5 {
                    return Some(symbol);
                }
                let mut split = None;
                let mut r = 0;
                while r < b.w {
                    if !dark_columns[r] {
                        r += 1;
                        continue;
                    }
                    let l = r;
                    while r < b.w && dark_columns[r] {
                        r += 1;
                    }
                    let mut top = b.h;
                    let mut bottom = 0;
                    for y in b.y..b.y + b.h {
                        if self.ink[y * self.width + b.x + l..y * self.width + b.x + r]
                            .iter()
                            .any(|&v| v > self.threshold)
                        {
                            top = top.min(y - b.y);
                            bottom = (y - b.y + 1).max(bottom);
                        }
                    }
                    if bottom.saturating_sub(top) * 100 >= b.h * 40 && bottom < b.h - 3 {
                        split = Some(l);
                    }
                    if split.is_some() {
                        break;
                    }
                }
                if score >= 0.50 && split.is_some() {
                    return None;
                }
            }
        }
        if (1.0..=1.80).contains(&ratio) {
            let score = self.shape_score(b, RETURN, budget);
            if score >= 0.52 {
                return Some('↵');
            }
        }
        None
    }
}

/// A shortcut column has no other ink before or between the modifiers.
/// Return the remaining, unlabelled key for an independent read.
pub(super) fn keycap(image: &RgbImage, budget: &mut usize) -> Option<(Vec<Mark>, Option<Rect>)> {
    if *budget == 0 {
        return None;
    }
    let mut line = Line::new(image, true)?;
    if !line.remove_keycap_frames(budget) {
        return None;
    }
    let (strict, extra) = line.marks_split(budget, false, true);
    let mut candidates = strict;
    candidates.extend(extra);
    candidates.sort_by_key(|m| m.x);
    let mut chosen = read_keycap(&line, &candidates, false);
    if *budget > 0 {
        let (mut thin, extra) = line.marks_split(budget, true, true);
        thin.extend(extra);
        thin.sort_by_key(|m| m.x);
        if !thin.is_empty() {
            chosen = prefer(chosen, read_keycap(&line, &thin, true));
        }
    }
    let (mut marks, mut key) = chosen?;
    if let Some(b) = key
        && let Some(symbol) = line.key_shape(b, budget)
    {
        marks.push(Mark {
            x: b.x,
            y: b.y,
            w: b.w,
            h: b.h,
            symbol,
            touching: false,
        });
        key = None;
    }
    (!marks.is_empty() || key.is_some()).then_some((marks, key))
}

pub(super) fn prefer(
    old: Option<(Vec<Mark>, Option<Rect>)>,
    new: Option<(Vec<Mark>, Option<Rect>)>,
) -> Option<(Vec<Mark>, Option<Rect>)> {
    let Some((new_marks, new_key)) = new else {
        return old;
    };
    let Some((old_marks, old_key)) = old else {
        return Some((new_marks, new_key));
    };
    if new_marks.len() > old_marks.len()
        && supports(&old_marks, &new_marks)
        && right_edge(&new_marks, new_key) == right_edge(&old_marks, old_key)
    {
        Some((new_marks, new_key))
    } else {
        Some((old_marks, old_key))
    }
}

fn supports(strong: &[Mark], thin: &[Mark]) -> bool {
    strong.iter().all(|mark| {
        thin.iter().any(|candidate| {
            candidate.symbol == mark.symbol
                && candidate.x < mark.x + mark.w
                && mark.x < candidate.x + candidate.w
        })
    })
}

fn right_edge(marks: &[Mark], key: Option<Rect>) -> usize {
    key.map_or_else(
        || marks.last().map_or(0, |mark| mark.x + mark.w),
        |key| key.x + key.w,
    )
}

fn read_keycap(line: &Line, proposed: &[Mark], thin: bool) -> Option<(Vec<Mark>, Option<Rect>)> {
    let threshold = line.column_threshold(thin);
    // Read the modifiers as a prefix: no other ink may sit before or
    // between them. A letter inside a word key can correlate with a
    // modifier stroke, so stop at the first break and keep the rest as key.
    let mut marks = Vec::new();
    let had = !proposed.is_empty();
    let mut end = 0;
    for mark in proposed.iter().cloned() {
        if mark.touching
            || 2 * (2 * mark.y + mark.h).abs_diff(line.height) > line.height
            || line
                .ink
                .chunks_exact(line.width)
                .any(|row| row[end..mark.x].iter().any(|&z| z > threshold))
        {
            break;
        }
        end = mark.x + mark.w;
        marks.push(mark);
    }
    if marks.len() > 4 || had && marks.is_empty() {
        return None;
    }
    let mut last = 0;
    let mut start = line.width;
    for row in line.ink.chunks_exact(line.width) {
        for (i, &value) in row.iter().enumerate().skip(end) {
            if value > threshold {
                start = start.min(i);
                last = last.max(i + 1);
            }
        }
    }
    let key = if last > 0 {
        let b = line.bounds(start, last, thin, if thin { 12 } else { 19 })?;
        // Without a modifier this must be one compact key shape (arrow or
        // Return). Two unrelated ink islands can share one bounding box.
        if marks.is_empty() && b.w > b.h * 2 {
            return None;
        }
        let gap = marks.last().map_or(0, |m| start.saturating_sub(m.x + m.w));
        if gap > line.height * 2 || b.h < 8 || b.w > line.height * 4 || b.w * 4 < b.h {
            return None;
        }
        Some(b)
    } else {
        if marks.last().is_none_or(|m| !matches!(m.symbol, '⌫' | '⌦')) {
            return None;
        }
        None
    };
    if marks.is_empty() && key.is_none() {
        return None;
    }
    Some((marks, key))
}
