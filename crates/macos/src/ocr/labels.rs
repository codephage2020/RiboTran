//! Some screenshots have many small labels over dark or tinted backgrounds.
//! Check those pages once more as dark ink on light paper. Keep the original
//! coordinates, numbers and unambiguous readings.
use super::{Line, Pass, check_active, read_lines};
use image::{GrayImage, ImageFormat};
use objc2::AnyThread;
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSData, NSDictionary};
use objc2_vision::VNImageRequestHandler;
use std::{io::Cursor, sync::atomic::AtomicBool};

fn near(a: CGRect, b: CGRect) -> bool {
    let close = |x: f64, w: f64, y: f64, h: f64| {
        (x + w / 2. - y - h / 2.).abs() < w.min(h) * 0.25 && w.min(h) > w.max(h) * 0.65
    };
    close(a.origin.x, a.size.width, b.origin.x, b.size.width)
        && close(a.origin.y, a.size.height, b.origin.y, b.size.height)
}

fn better(first: &Line, next: &Line) -> bool {
    let s = &first.text;
    let t = &next.text;
    if s == t || s.chars().chain(t.chars()).any(char::is_numeric) {
        return false;
    }
    if next.confidence > first.confidence
        && next.confidence >= 0.7
        && t.chars().all(char::is_alphabetic)
    {
        return true;
    }
    // Dictionary correction can turn the final uppercase I of an acronym
    // into a lowercase l. Prefer the literal reading only on exact ties.
    next.confidence == first.confidence
        && first.confidence >= 0.9
        && s.strip_suffix('l').is_some_and(|stem| {
            Some(stem) == t.strip_suffix('I')
                && stem.ends_with(|c: char| c.is_ascii_uppercase())
                && stem.chars().all(|c| c.is_ascii_alphabetic())
        })
}

fn merge(lines: &mut Vec<Line>, retry: Vec<Line>) {
    for alt in retry {
        if let Some(line) = lines.iter_mut().find(|l| near(l.bounds, alt.bounds)) {
            if better(line, &alt) {
                line.text = alt.text;
                line.confidence = alt.confidence;
            }
        } else if alt.confidence >= 0.9 && alt.text.chars().all(char::is_alphabetic) {
            // A dropped button is recoverable if the same label occurs
            // repeatedly in this column, and the box has no existing text.
            let b = alt.bounds;
            let occupied = lines.iter().any(|l| {
                let a = l.bounds;
                a.origin.x < b.origin.x + b.size.width
                    && a.origin.x + a.size.width > b.origin.x
                    && a.origin.y < b.origin.y + b.size.height
                    && a.origin.y + a.size.height > b.origin.y
            });
            if !occupied
                && lines
                    .iter()
                    .filter(|l| {
                        l.text == alt.text
                            && (l.bounds.origin.x - b.origin.x).abs() < 0.2 * b.size.width
                    })
                    .nth(1)
                    .is_some()
            {
                lines.push(alt);
            }
        }
    }
}

pub(super) fn refine(lines: &mut Vec<Line>, img: &GrayImage, cancel: &AtomicBool) {
    if !(12..=500).contains(&lines.len()) || check_active(cancel).is_err() {
        return;
    }
    let weak = lines
        .iter()
        .filter(|l| l.confidence < 0.7 && l.text.chars().count() <= 12)
        .count();
    // Dense controls have short labels on both sides. Narrow headings
    // above full-width paragraphs on a scrolling page do not need this pass.
    let on_side = |right: bool| {
        lines
            .iter()
            .filter(|line| {
                let b = line.bounds;
                b.size.width <= 0.25
                    && if right {
                        b.origin.x > 0.5
                    } else {
                        b.origin.x < 0.4
                    }
            })
            .nth(3)
            .is_some()
    };
    if weak < 6 || weak * 4 < lines.len() || !on_side(true) || !on_side(false) {
        return;
    }
    let mut mask = img.clone();
    let sample = img.as_raw().iter().step_by(109);
    if sample.clone().filter(|&&p| p < 112).count() * 2 > sample.len() {
        image::imageops::invert(&mut mask);
    }
    let mut data = Cursor::new(Vec::new());
    if mask.write_to(&mut data, ImageFormat::Png).is_err() {
        return;
    }
    let handler = VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &NSData::with_bytes(data.get_ref()),
        &NSDictionary::new(),
    );
    if let Ok(retry) = read_lines(&handler, Pass::Labels, Some(&mask), cancel) {
        merge(lines, retry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};
    fn label(y: f64, text: &str, confidence: f32) -> Line {
        Line {
            term: None,
            text: text.into(),
            confidence,
            bounds: CGRect::new(CGPoint::new(0.7, y), CGSize::new(0.1, 0.05)),
        }
    }

    #[test]
    fn avoid_replacing_numbers_or_adding_singletons() {
        let mut lines = vec![
            label(0.1, "1.01", 0.3),
            label(0.2, "保存", 1.),
            label(0.3, "误读", 0.3),
            label(0.4, "ToolAl", 1.),
        ];
        merge(
            &mut lines,
            vec![
                label(0.1, "101", 1.),
                label(0.3, "保存", 1.),
                label(0.401, "ToolAI", 1.),
                label(0.5, "菜单", 1.),
                label(0.6, "保存", 1.),
                label(0.605, "保存", 1.),
            ],
        );
        assert_eq!(
            lines.iter().map(|l| &*l.text).collect::<Vec<_>>(),
            ["1.01", "保存", "保存", "ToolAI", "保存"]
        );
    }
}
