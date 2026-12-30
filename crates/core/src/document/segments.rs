//! The preview and progress indicator count paragraphs. A provider receives only
//! their editable text, with each link, style or protected literal as a boundary.

use super::{BlockKind, Document, DocumentError, Format, escape_xml};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Results for one document in source order. A paragraph becomes visible and
/// eligible for export once all its editable spans have arrived.
#[derive(Default)]
pub struct Translations {
    blocks: Vec<Translation>,
}

#[derive(Default)]
struct Translation {
    parts: Vec<String>,
    preview: Option<String>,
    aligned: bool,
}

impl Document {
    /// Each index identifies the paragraph in `blocks`. A mixed paragraph has
    /// several entries with the same index. Preserve order when supplying results.
    pub fn translation_segments(&self) -> impl Iterator<Item = (usize, &str)> {
        self.blocks
            .iter()
            .zip(&self.spans)
            .enumerate()
            .flat_map(|(index, (block, spans))| {
                let sentence = self
                    .layout
                    .contextual
                    .contains(&index)
                    .then_some((index, block.text.as_str()));
                sentence.into_iter().chain(
                    spans.iter().filter_map(move |span| {
                        block.text.get(span.clone()).map(|text| (index, text))
                    }),
                )
            })
    }

    pub fn translations(&self) -> Translations {
        Translations {
            blocks: (0..self.blocks.len())
                .map(|_| Translation::default())
                .collect(),
        }
    }

    /// Compatibility for callers supplying whole paragraphs. A single editable
    /// span can be filled directly, even when it is surrounded by markup.
    pub(super) fn whole_blocks(
        &self,
        values: &[Option<String>],
    ) -> Result<Translations, DocumentError> {
        let mut results = self.translations();
        for (index, (value, spans)) in values.iter().zip(&self.spans).enumerate() {
            let Some(value) = value.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            if spans.is_empty() || self.blocks[index].text == value {
                continue;
            }
            if spans.len() > 1 {
                return Err(DocumentError::Unsupported(
                    "段落含多处格式，请按文档片段提供译文以保留链接和样式。".into(),
                ));
            }
            results.push(self, index, value.to_owned());
        }
        Ok(results)
    }
}

impl Translations {
    /// Accept one result in the order produced by `translation_segments`.
    /// Returns true once for each completed paragraph, including across batches.
    pub fn push(&mut self, document: &Document, index: usize, value: String) -> bool {
        let Some(block) = self.blocks.get_mut(index) else {
            return false;
        };
        let Some(spans) = document.spans.get(index) else {
            return false;
        };
        let contextual = document.layout.contextual.contains(&index);
        let expected = spans.len() + usize::from(contextual);
        if block.preview.is_some() || block.parts.len() >= expected {
            return false;
        }
        let mut value = value;
        value.truncate(value.trim_end().len());
        value.drain(..value.len() - value.trim_start().len());
        block.parts.push(value);
        if block.parts.len() != expected || block.parts.iter().any(String::is_empty) {
            return false;
        }
        if contextual {
            let sentence = block.parts.remove(0);
            if let Some(parts) = align_label(&sentence, &block.parts[1]) {
                block.parts = parts;
                block.preview = Some(sentence);
                block.aligned = true;
                return true;
            }
        }
        let source = &document.blocks[index].text;
        if matches!(document.format, Format::Epub | Format::Docx) {
            document
                .layout
                .separate_words(index, source, spans, &mut block.parts);
        }
        let mut output = String::with_capacity(source.len());
        let mut cursor = 0;
        for (range, value) in spans.iter().zip(&block.parts) {
            output.push_str(&source[cursor..range.start]);
            if value == &source[range.clone()] {
                output.push_str(value);
            } else {
                match document.format {
                    Format::Markdown => markdown_text(value, &mut output),
                    Format::Vtt | Format::Srt => output.push_str(&escape_xml(&single_line(value))),
                    _ => output.push_str(value),
                }
            }
            cursor = range.end;
        }
        output.push_str(&source[cursor..]);
        block.preview = Some(output);
        true
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        self.blocks.get(index)?.preview.as_deref()
    }

    pub(super) fn part(&self, index: usize, span: usize) -> Option<(&str, bool)> {
        let block = self.blocks.get(index)?;
        block.preview.as_ref()?;
        let value = block.parts.get(span)?.as_str();
        Some((value, block.aligned))
    }
}

/// Keep the natural word order only when the label has one unambiguous,
/// whole-word match. The individually translated runs handle every other case.
fn align_label(sentence: &str, label: &str) -> Option<Vec<String>> {
    let label = label.trim_end_matches(['.', '。', ',', '，']);
    if label.is_empty() {
        return None;
    }
    let (before, after) = sentence.split_once(label)?;
    let boundary =
        |at| at == sentence.len() || sentence.split_word_bound_indices().any(|(i, _)| i == at);
    if after.contains(label) || !boundary(before.len()) || !boundary(before.len() + label.len()) {
        return None;
    }
    Some(vec![before.to_owned(), label.to_owned(), after.to_owned()])
}

/// Keep returned text inside its original heading, table cell or subtitle line.
fn single_line(text: &str) -> String {
    text.split(['\r', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn markdown_text(value: &str, output: &mut String) {
    let line = single_line(value);
    if line.starts_with(['#', '!', '-', '+', '=']) {
        output.push('\\');
    }
    // CommonMark recognizes one to nine digits before an ordered-list marker.
    let digits = line.bytes().take(10).take_while(u8::is_ascii_digit).count();
    let ordered = (1..=9).contains(&digits)
        && line[digits..]
            .strip_prefix(['.', ')'])
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']));
    for (index, ch) in line.char_indices() {
        match ch {
            _ if ordered && index == digits => output.push('\\'),
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~' => output.push('\\'),
            _ => {}
        }
        output.push(ch);
    }
}

/// Trim the translatable range, leaving whitespace and punctuation-only tokens
/// in their original text nodes.
pub(super) fn editable(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let raw = text.get(range.clone())?;
    let value = raw.trim();
    if !value.chars().any(char::is_alphabetic) {
        return None;
    }
    // Preserve a destination used as its own visible label.
    if !value.contains(char::is_whitespace)
        && (value.starts_with("www.")
            || value.split_once(':').is_some_and(|(scheme, _)| {
                matches!(
                    scheme.to_ascii_lowercase().as_str(),
                    "http" | "https" | "ftp" | "mailto" | "tel"
                )
            }))
    {
        return None;
    }
    let start = range.start + raw.len() - raw.trim_start().len();
    Some(start..start + value.len())
}

pub(super) fn plain_spans(block: &super::Block) -> Vec<Range<usize>> {
    if block.kind == BlockKind::Code {
        Vec::new()
    } else {
        std::iter::once(0..block.text.len()).collect()
    }
}
