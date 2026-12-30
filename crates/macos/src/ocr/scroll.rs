//! Keep the text on tall screenshots near its original scale. A single
//! full-height request can lose most of the body while retaining headings.
use super::{Line, OcrError, check_active, recognize};
use image::{GrayImage, ImageFormat};
use objc2_core_foundation::CGRect;
use std::{io::Cursor, sync::atomic::AtomicBool};

const STRIP: u32 = 1600;
const OVERLAP: u32 = 112;
// Keep a narrow band from both strips, well clear of clipped crop edges.
const BAND: u32 = OVERLAP / 4;

pub(super) fn needed(w: u32, h: u32) -> bool {
    h > 2560 && h > w.saturating_mul(3) / 2
}

// Prefer a quiet band near the planned split. Count transitions, not
// brightness, so dark themes and persistent sidebars work too.
fn seam(img: &GrayImage, target: u32) -> u32 {
    let (w, h) = img.dimensions();
    let distance = OVERLAP.min(target).min(h.saturating_sub(target + 1));
    if w == 0 || distance < 5 {
        return target;
    }
    let rows = (target - distance..=target + distance)
        .map(|y| {
            let start = y as usize * w as usize;
            img.as_raw()[start..start + w as usize]
                .windows(2)
                .filter(|pair| pair[0].abs_diff(pair[1]) > 32)
                .count()
        })
        .collect::<Vec<_>>();
    rows.windows(9)
        .enumerate()
        .min_by_key(|(i, band)| {
            (
                band.iter().sum::<usize>(),
                (i + 4).abs_diff(distance as usize),
            )
        })
        .map_or(target, |(i, _)| target - distance + i as u32 + 4)
}

// Vision uses normalized coordinates with an origin at the lower left.
// Roundoff and detector jitter can put a line on opposite sides of the seam.
fn place(line: &mut Line, offset: u32, height: u32, full: u32, first: u32, end: u32) -> bool {
    let b = &mut line.bounds;
    let y = f64::from(offset) + (1. - b.origin.y) * f64::from(height);
    let size = b.size.height * f64::from(height);
    let centre = y - size / 2.;
    let range = first.saturating_sub(BAND)..end.saturating_add(BAND).min(full);
    if !(f64::from(range.start)..f64::from(range.end)).contains(&centre) {
        return false;
    }
    b.origin.y = 1. - y / f64::from(full);
    b.size.height = size / f64::from(full);
    true
}

fn centre(b: CGRect) -> f64 {
    b.origin.y + b.size.height / 2.
}

fn overlaps(a: CGRect, b: CGRect) -> bool {
    let width =
        (a.origin.x + a.size.width).min(b.origin.x + b.size.width) - a.origin.x.max(b.origin.x);
    (centre(a) - centre(b)).abs() <= 0.4 * a.size.height.min(b.size.height)
        && width >= 0.65 * a.size.width.min(b.size.width)
}

// Compare only across strips. The same words can occur on adjacent lines or
// in several columns, and the two reads can disagree on individual glyphs.
fn join(previous: &mut [Line], part: &mut Vec<Line>, first: u32, full: u32) {
    let split = 1. - f64::from(first) / f64::from(full);
    // Match a little beyond the retained band to cover jitter at its edges.
    let near = |l: &Line| (centre(l.bounds) - split).abs() <= f64::from(2 * BAND) / f64::from(full);
    // Snapshot the geometry so replacing a read cannot change later matches.
    let mut above: Vec<_> = previous
        .iter_mut()
        .filter(|l| near(l))
        .map(|l| (l.bounds, l))
        .collect();
    let below: Vec<_> = part.iter().filter(|l| near(l)).map(|l| l.bounds).collect();
    part.retain_mut(|line| {
        if !near(line) {
            return true;
        }
        let a = line.bounds;
        let mut matches = above.iter_mut().filter(|(b, _)| overlaps(a, *b));
        let Some((b, old)) = matches.next() else {
            return true;
        };
        // A merged row can overlap several fragments. Keep the upper strip's
        // grouping intact unless the match is one-to-one in both directions.
        if line.confidence > old.confidence
            && a.size.width.min(b.size.width) >= 0.75 * a.size.width.max(b.size.width)
            && matches.next().is_none()
            && below.iter().filter(|&&r| overlaps(r, *b)).nth(1).is_none()
        {
            std::mem::swap(*old, line);
        }
        false
    });
}

pub(super) fn read(img: &GrayImage, cancel: &AtomicBool) -> Result<Vec<Line>, OcrError> {
    let (w, h) = img.dimensions();
    let strips = h.div_ceil(STRIP);
    let mut lines = Vec::new();
    let mut previous = 0;
    let mut first: u32 = 0;
    for n in 1..=strips {
        check_active(cancel)?;
        let end = if n == strips {
            h
        } else {
            seam(img, n * h / strips)
        };
        let top = first.saturating_sub(OVERLAP);
        let height = (end + OVERLAP).min(h) - top;
        let mut part = objc2::rc::autoreleasepool(|_| {
            let tile = image::imageops::crop_imm(img, 0, top, w, height).to_image();
            let mut data = Cursor::new(Vec::new());
            tile.write_to(&mut data, ImageFormat::Png)
                .map_err(|_| OcrError::Unreadable)?;
            recognize(data.get_ref(), Some(&tile), cancel)
        })?;
        part.retain_mut(|l| place(l, top, height, h, first, end));
        join(&mut lines[previous..], &mut part, first, h);
        previous = lines.len();
        lines.append(&mut part);
        first = end;
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;
    use objc2_core_foundation::{CGPoint, CGSize};

    #[test]
    fn split_skips_text_on_light_and_dark_pages() {
        for bg in [0, 255] {
            let mut img = GrayImage::from_pixel(100, 3000, Luma([bg]));
            assert!(needed(img.width(), img.height()));
            for y in 1480..1510 {
                for x in (10..90).step_by(2) {
                    img[(x, y)] = Luma([255 - bg]);
                }
            }
            assert_eq!(seam(&img, 1500), 1514);
            assert_eq!(seam(&img, 1000), 1000);
            assert!(read(&img, &AtomicBool::new(true)).is_err());
        }
        assert!(!needed(1920, 2700));
        assert!(!needed(850, 2300));
    }

    fn line(x: f64, y: f64, text: &str) -> Line {
        Line {
            term: None,
            text: text.into(),
            confidence: 1.,
            bounds: CGRect::new(CGPoint::new(x, y), CGSize::new(0.3, 24.)),
        }
    }

    fn stitch(mut upper: Vec<Line>, mut lower: Vec<Line>) -> Vec<Line> {
        for (part, offset, first, end) in [
            (&mut upper, 0, 0, 1000),
            (&mut lower, 1000 - OVERLAP, 1000, 2000),
        ] {
            let height = 1000 + OVERLAP;
            part.retain_mut(|l| {
                let b = &mut l.bounds;
                b.origin.y =
                    1. - (b.origin.y + b.size.height / 2. - f64::from(offset)) / f64::from(height);
                b.size.height /= f64::from(height);
                place(l, offset, height, 2000, first, end)
            });
        }
        join(&mut upper, &mut lower, 1000, 2000);
        upper.append(&mut lower);
        upper
    }

    #[test]
    fn jitter_in_either_direction_keeps_one_line_across_the_entire_band() {
        for y in 960..=1040 {
            for shift in [-2., 0., 2.] {
                let y = f64::from(y);
                let lines = stitch(
                    vec![line(0.1, y, "same")],
                    vec![line(0.102, y + shift, "same")],
                );
                assert_eq!(lines.len(), 1, "y={y} shift={shift}");
                let b = lines[0].bounds;
                assert!((b.size.height - 0.012).abs() < 1e-9);
                let source = if b.origin.x == 0.1 { y } else { y + shift };
                assert!((b.origin.y - (1. - (source + 12.) / 2000.)).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn keep_unique_observations_near_the_seam_and_ignore_clipped_edges() {
        let lines = stitch(
            vec![line(0.1, 1001., "上"), line(0.1, 1106., "edge")],
            vec![line(0.5, 999., "下"), line(0.5, 894., "edge")],
        );
        assert_eq!(
            lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            ["上", "下"]
        );
    }

    #[test]
    fn repeated_labels_on_neighbouring_rows_and_columns_survive() {
        let labels = |dy| {
            [980., 1000., 1020.]
                .into_iter()
                .flat_map(|y| [0.1, 0.45].map(|x| line(x, y + dy, "已完成")))
                .collect::<Vec<_>>()
        };
        let mut lower = labels(1.);
        lower.reverse();
        let lines = stitch(labels(-1.), lower);
        assert_eq!(lines.len(), 6);
        assert_eq!(lines.iter().filter(|l| l.bounds.origin.x == 0.1).count(), 3);
    }

    #[test]
    fn conflicting_reads_keep_the_more_confident_whole_box() {
        for (a, b) in [(999., 1001.), (1001., 999.)] {
            let mut weaker = line(0.1, a, "数量 1O");
            weaker.confidence = 0.45;
            let stronger = line(0.102, b, "数量 10");
            let (above, below) = if a < b {
                (weaker, stronger)
            } else {
                (stronger, weaker)
            };
            let lines = stitch(vec![above], vec![below]);
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].text, "数量 10");
            assert_eq!(lines[0].bounds.origin.x, 0.102);
        }
    }

    #[test]
    fn one_pass_may_split_a_line_at_the_seam() {
        for upper_split in [true, false] {
            let mut whole = line(0.1, 999., "alpha beta");
            whole.bounds.size.width = 0.65;
            let mut parts = vec![line(0.1, 1001., "alpha"), line(0.66, 1001., "beta")];
            parts[0].bounds.size.width = 0.55;
            parts[1].bounds.size.width = 0.09;
            if upper_split {
                parts[0].confidence = 0.4;
            } else {
                whole.confidence = 0.4;
            }
            let lines = if upper_split {
                stitch(parts, vec![whole])
            } else {
                stitch(vec![whole], parts)
            };
            assert_eq!(
                lines
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                "alpha beta"
            );
        }
    }
}
