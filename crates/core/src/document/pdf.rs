//! Recover structure while the PDF's text positions and drawing commands are available.
//! Keep the stream's reading order (in particular, across columns).
use super::{Block, BlockKind};
use pdf_extract::{ColorSpace, MediaBox, OutputDev, OutputError, Path, PathOp, Transform};
use std::collections::HashSet;

pub(super) fn blocks(bytes: &[u8]) -> Result<Vec<Block>, OutputError> {
    let mut doc = pdf_extract::Document::load_mem(bytes)?;
    if doc.is_encrypted() {
        doc.decrypt("")?;
    }
    let mut output = Layout::default();
    pdf_extract::output_doc(&doc, &mut output)?;
    Ok(paragraphs(&mut output.lines))
}

#[derive(Default)]
struct Layout {
    lines: Vec<Line>,
    glyphs: Vec<Glyph>,
    bars: Vec<Bar>,
    word_start: bool,
}

struct Glyph {
    text: String,
    x: f64,
    end: f64,
    y: f64,
    size: f64,
    word_start: bool,
    rotated: bool,
}

// TeX draws a rule between the numerator and denominator in the content stream.
struct Bar {
    at: usize,
    left: f64,
    right: f64,
    y: f64,
}

type Output = Result<(), OutputError>;

impl OutputDev for Layout {
    fn begin_page(&mut self, _: u32, _: &MediaBox, _: Option<(f64, f64, f64, f64)>) -> Output {
        Ok(())
    }

    fn begin_word(&mut self) -> Output {
        self.word_start = true;
        Ok(())
    }

    fn end_word(&mut self) -> Output {
        Ok(())
    }

    fn end_line(&mut self) -> Output {
        Ok(())
    }

    fn output_character(
        &mut self,
        t: &Transform,
        width: f64,
        _: f64,
        font: f64,
        ch: &str,
    ) -> Output {
        let size = font.abs() * (t.m11 * t.m22 - t.m12 * t.m21).abs().sqrt();
        // Measure positions along the text baseline, including rotated plot labels.
        let rotated = t.m12.abs() > t.m11.abs();
        let (x, y) = if rotated {
            (t.m32 * t.m12.signum(), -t.m31 * t.m12.signum())
        } else {
            (t.m31, t.m32)
        };
        let text = match ch {
            "ﬀ" => "ff",
            "ﬁ" => "fi",
            "ﬂ" => "fl",
            "ﬃ" => "ffi",
            "ﬄ" => "ffl",
            "ﬅ" | "ﬆ" => "st",
            _ => ch,
        };
        self.glyphs.push(Glyph {
            text: text.to_owned(),
            x,
            end: x + width * size,
            y,
            size: size.max(0.001),
            word_start: std::mem::take(&mut self.word_start),
            rotated,
        });
        Ok(())
    }

    fn stroke(&mut self, t: &Transform, _: &ColorSpace, _: &[f64], path: &Path) -> Output {
        // Ignore complex paths (figures), vertical lines and thick rectangles.
        let (x, y, end) = match path.ops.as_slice() {
            [PathOp::MoveTo(x, y), PathOp::LineTo(end, v)] if y == v => (*x, *y, *end),
            [PathOp::Rect(x, y, w, h)] if (h * t.m22).abs() < 1.5 => (*x, *y, x + w),
            _ => return Ok(()),
        };
        if t.m12 == 0.0 {
            let a = x * t.m11 + t.m31;
            let b = end * t.m11 + t.m31;
            self.bars.push(Bar {
                at: self.glyphs.len(),
                left: a.min(b),
                right: a.max(b),
                y: y * t.m22 + t.m32,
            });
        }
        Ok(())
    }

    fn fill(&mut self, t: &Transform, color: &ColorSpace, values: &[f64], path: &Path) -> Output {
        self.stroke(t, color, values, path)
    }

    fn end_page(&mut self) -> Output {
        let glyphs = &mut self.glyphs;
        // A radical's origin lies at the top of its argument.
        for i in 1..glyphs.len() {
            if glyphs[i - 1].text == "√" && (glyphs[i].y - glyphs[i - 1].y).abs() < glyphs[i].size
            {
                glyphs[i - 1].y = glyphs[i].y;
            }
        }
        for bar in self.bars.drain(..).rev() {
            bar.fold(glyphs);
        }
        let mut row = glyphs.as_slice();
        let mut first = true;
        while let Some(start) = row.first() {
            // A footnote may start with a raised reference number.
            let base = row
                .get(1)
                .filter(|g| g.size > start.size * 1.2 && (g.y - start.y).abs() < g.size * 0.65)
                .unwrap_or(start);
            let end = row
                .windows(2)
                .position(|pair| {
                    let next = &pair[1];
                    let dy = (base.y - next.y).abs();
                    next.rotated != base.rotated
                        || dy > base.size * 0.78
                        || (next.x < pair[0].x && dy > base.size * 0.5)
                })
                .map_or(row.len(), |i| i + 1);
            let (line, rest) = row.split_at(end);
            let text = render(line);
            if !text.is_empty() {
                self.lines.push(Line {
                    text,
                    x: start.x,
                    right: line[end - 1].end,
                    y: base.y,
                    size: base.size,
                    first,
                    rotated: base.rotated,
                });
                first = false;
            }
            row = rest;
        }
        glyphs.clear();
        Ok(())
    }
}

impl Bar {
    fn fold(self, glyphs: &mut Vec<Glyph>) {
        let Some((before, after)) = glyphs.split_at_checked(self.at) else {
            return;
        };
        let inside = |g: &&Glyph| g.x >= self.left - 0.5 && g.end <= self.right + 0.5;
        let above = before
            .iter()
            .rev()
            .take_while(inside)
            .take_while(|g| g.y > self.y && g.y - self.y < g.size * 1.3)
            .count();
        let below = after
            .iter()
            .take_while(inside)
            .take_while(|g| g.y < self.y && self.y - g.y < g.size * 1.7)
            .count();
        if above == 0 || below == 0 {
            return;
        }
        let top = &before[before.len() - above..];
        let bottom = &after[..below];
        let size = top[0].size.max(bottom[0].size);
        // Reject underlines, table rules and radical overbars.
        if self.right - self.left > size * 20.0
            || top[0].y - self.y > size * 0.75
            || self.y - bottom[0].y < size * 0.45
            || [top, bottom].iter().any(|row| {
                row.windows(2).any(|pair| pair[1].x - pair[0].end > size)
                    || (row[0].x + row[row.len() - 1].end - self.left - self.right).abs() > size
            })
        {
            return;
        }
        let term = |run: &[Glyph]| {
            let s = render(run);
            if s.contains(['+', '−', '-', '=', ' ']) {
                format!("({s})")
            } else {
                s
            }
        };
        let fraction = Glyph {
            text: format!("{} / {}", term(top), term(bottom)),
            x: self.left,
            end: self.right,
            y: self.y - size * 0.25,
            size,
            word_start: true,
            rotated: false,
        };
        glyphs.splice(self.at - above..self.at + below, [fraction]);
    }
}

fn render(mut run: &[Glyph]) -> String {
    let mut base = &run[0];
    let mut end = base.x;
    let mut text = String::new();
    while let Some(g) = run.first() {
        let shift = g.y - base.y;
        let gap = g.x - end;
        if g.size < base.size * 0.91
            && shift.abs() > base.size * 0.10
            && shift.abs() < base.size * 0.75
            && gap < base.size * 0.22
        {
            let count = run
                .iter()
                .take_while(|c| (c.y - g.y).abs() < g.size * 0.08)
                .count();
            let index = run[..count]
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>();
            script(&mut text, &index, shift > 0.);
            end = run[count - 1].end;
            run = &run[count..];
        } else {
            if g.word_start
                && gap > g.size * 0.10
                && !text.ends_with(['(', '[', '{', '√'])
                && !g.text.starts_with([')', ']', '}', ',', '.', ';', ':'])
            {
                text.push(' ');
            }
            text.push_str(&g.text);
            end = g.end;
            base = g;
            run = &run[1..];
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn script(out: &mut String, index: &str, upper: bool) {
    let (plain, raised) = if upper {
        ("0123456789+-−=()Tin", "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁻⁼⁽⁾ᵀⁱⁿ")
    } else {
        (
            "0123456789+-−=()aehijklmnoprstuvx",
            "₀₁₂₃₄₅₆₇₈₉₊₋₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓ",
        )
    };
    let mapped: Option<String> = index
        .chars()
        .map(|ch| {
            plain
                .chars()
                .zip(raised.chars())
                .find_map(|(p, r)| (ch == p).then_some(r))
        })
        .collect();
    if let Some(s) = mapped {
        out.push_str(&s);
    } else {
        out.push_str(if upper { "^{" } else { "_{" });
        out.push_str(index);
        out.push('}');
    }
}

struct Line {
    text: String,
    x: f64,
    right: f64,
    y: f64,
    size: f64,
    first: bool,
    rotated: bool,
}

impl Line {
    // A full line at the bottom of one column can continue at the top of
    // the next. Keep that sentence intact even when the next word is a name.
    fn continues_in(&self, next: &Line) -> bool {
        !next.first
            && !self.rotated
            && !next.rotated
            && (next.size - self.size).abs() < self.size * 0.1
            && next.y - self.y > self.size * 5.
            && self.right - self.x > self.size * 10.
            && (0.0..5.0).contains(&((next.x - self.right) / self.size))
            && !self.text.ends_with(['.', '!', '?', ':'])
    }
}

fn paragraphs(lines: &mut [Line]) -> Vec<Block> {
    let words: HashSet<_> = lines
        .iter()
        .flat_map(|l| l.text.split(|c: char| !c.is_alphanumeric() && c != '-'))
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    // At a page or column break a page number, table or caption may intervene.
    // Complete the word on the next body line, keeping the intervening text.
    for i in 1..lines.len() {
        let (before, after) = lines.split_at_mut(i);
        let prev = &mut before[i - 1];
        if !prev.text.ends_with('-') || prev.rotated || prev.continues_in(&after[0]) {
            continue;
        }
        let Some(next) = after.iter_mut().take(12).find(|l| {
            (l.size - prev.size).abs() < prev.size * 0.05 && l.text.chars().any(char::is_alphabetic)
        }) else {
            continue;
        };
        if (next.first || prev.continues_in(next))
            && next.text.starts_with(|c: char| c.is_ascii_lowercase())
            && let Some((prefix, word)) = prev.text.rsplit_once(' ')
        {
            let mut joined = word.to_owned();
            join_word(&mut joined, &next.text, &words);
            next.text = joined;
            prev.text.truncate(prefix.len());
        }
    }
    let mut blocks: Vec<Block> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let s = &line.text;
        if line.rotated
            && !line.first
            && lines[i - 1].rotated
            && (lines[i - 1].x - line.x).abs() < line.size
            && let Some(last) = blocks.last_mut()
        {
            last.text.push(' ');
            last.text.push_str(s);
            continue;
        }
        let literal = crate::terminology::is_literal(s);
        if !literal
            && !line.first
            && let Some(block) = blocks.last_mut()
            && block.kind == BlockKind::Paragraph
            && block.text.len() + s.len() <= 3000
        {
            let prev = &lines[i - 1];
            let step = (prev.y - line.y) / line.size;
            let wrap = prev.continues_in(line)
                || (0.78..1.48).contains(&step)
                    && (prev.size - line.size).abs() < line.size * 0.15
                    && (line.x - prev.x).abs() < line.size * 2.5
                    && (line.x - prev.x < line.size * 0.6 || !prev.text.ends_with(['.', '!', '?']));
            if wrap && prev.text.ends_with(['-', '\u{ad}']) {
                join_word(&mut block.text, s, &words);
                continue;
            }
            if wrap && prev.text.split_whitespace().count() >= 4 {
                block.text.push(' ');
                block.text.push_str(s);
                continue;
            }
        }
        blocks.push(Block {
            text: s.clone(),
            kind: if literal {
                BlockKind::Code
            } else {
                BlockKind::Paragraph
            },
        });
    }
    blocks
}

fn join_word(text: &mut String, next: &str, words: &HashSet<String>) {
    let left = text
        .trim_end_matches(['-', '\u{ad}'])
        .rsplit(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap()
        .to_ascii_lowercase();
    let right = next
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap()
        .to_ascii_lowercase();
    // Prefer the document's own spelling. Keep hyphens in compounds, model
    // numbers and language pairs even when the pair occurs only once.
    let joined = format!("{left}{right}");
    let compound = words.contains(&format!("{left}-{right}"))
        || right.is_empty()
        || left.is_empty()
        || left.ends_with(|c: char| c.is_numeric())
        || next.starts_with(|c: char| c.is_uppercase() || c.is_numeric())
        || matches!(
            right.as_str(),
            "to" | "of"
                | "the"
                | "based"
                | "level"
                | "wise"
                | "free"
                | "aligned"
                | "specific"
                | "quality"
        )
        || matches!(
            left.as_str(),
            "well" | "self" | "state" | "fully" | "cross" | "pre" | "non"
        );
    if text.ends_with('\u{ad}') || words.contains(&joined) || !compound {
        text.pop();
    }
    text.push_str(next);
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Layout {
        fn put(&mut self, text: &str, x: f64, y: f64, size: f64) {
            self.begin_word().unwrap();
            for (i, ch) in text.chars().enumerate() {
                let t = Transform::row_major(1., 0., 0., 1., x + i as f64 * size / 2., y);
                self.output_character(&t, 0.5, 0., size, &ch.to_string())
                    .unwrap();
            }
        }

        fn rule(&mut self, x: f64, y: f64, end: f64) {
            let path = Path {
                ops: vec![PathOp::MoveTo(x, y), PathOp::LineTo(end, y)],
            };
            self.stroke(
                &Transform::identity(),
                &ColorSpace::DeviceGray,
                &[0.],
                &path,
            )
            .unwrap();
        }
    }

    #[test]
    fn fractions_and_scripts_survive_extraction() {
        let mut pdf = Layout::default();
        pdf.put("2.3 · 10", 0., 120., 10.);
        pdf.put("19", 40., 123.5, 7.);
        pdf.put("f(x) = (", 0., 90., 10.);
        pdf.put("QK", 41., 96.7, 10.);
        pdf.put("T", 51., 100.3, 7.);
        pdf.rule(41., 92.5, 55.);
        pdf.put("√", 41., 90., 10.);
        pdf.rule(46., 90., 55.);
        pdf.put("d", 46., 82.5, 10.);
        pdf.put("k", 51., 81., 7.);
        pdf.put(")", 56., 90., 10.);
        pdf.end_page().unwrap();
        let blocks = paragraphs(&mut pdf.lines);
        assert_eq!(blocks[0].text, "2.3 · 10¹⁹");
        assert_eq!(blocks[1].text, "f(x) = (QKᵀ / √dₖ)");
        assert!(blocks.iter().all(|b| !b.translatable()));
    }

    #[test]
    fn a_table_header_is_not_a_fraction() {
        let mut pdf = Layout::default();
        pdf.put("Error rate", 0., 90., 10.);
        pdf.rule(0., 86., 50.);
        pdf.put("val", 0., 78., 10.);
        pdf.put("test", 30., 78., 10.);
        pdf.end_page().unwrap();
        assert_eq!(pdf.lines[0].text, "Error rate");
        assert_eq!(pdf.lines[1].text, "val test");
    }

    #[test]
    fn a_metric_and_its_dataset_stay_in_one_sentence_across_columns() {
        let mut pdf = Layout::default();
        pdf.put("Our model has 3.57% error on the", 0., 40., 10.);
        pdf.put("ImageNet test set.", 180., 710., 10.);
        pdf.end_page().unwrap();
        let blocks = paragraphs(&mut pdf.lines);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].text,
            "Our model has 3.57% error on the ImageNet test set."
        );
    }

    #[test]
    fn join_words_within_columns_and_across_a_page_number() {
        let mut pdf = Layout::default();
        pdf.put("The diﬃcult learn-", 0., 90., 10.);
        pdf.put("ing task uses high-", 0., 78., 10.);
        pdf.put("quality English-", 0., 66., 10.);
        pdf.put("to-German data.", 0., 54., 10.);
        pdf.put("A reference to classi-", 150., 90., 10.);
        pdf.put("ﬁcation and opti-", 150., 78., 10.);
        pdf.put("1", 120., 12., 10.);
        pdf.end_page().unwrap();
        pdf.put("mization.", 0., 90., 10.);
        pdf.end_page().unwrap();
        let blocks = paragraphs(&mut pdf.lines);
        assert_eq!(
            blocks[0].text,
            "The difficult learning task uses high-quality English-to-German data."
        );
        assert_eq!(blocks[1].text, "A reference to classification and");
        assert_eq!(blocks[2].text, "1");
        assert_eq!(blocks[3].text, "optimization.");
    }
}
