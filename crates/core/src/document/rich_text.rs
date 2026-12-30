//! Map visible text to its original XML nodes. Adjacent Word runs can be
//! artifacts of editing, so group those with the same style and container.
//! A hyperlink, inline style, field, image or break starts a fresh group.

use super::{
    Block, BlockKind, DocumentError, Format, Translations, apply_replacements, escape_xml,
    segments::editable, xml_error,
};
use regex::Regex;
use roxmltree::{Document as Xml, Node, NodeId, ParsingOptions};
use std::{borrow::Cow, collections::HashSet, ops::Range, sync::LazyLock};

#[derive(Default)]
pub(super) struct Layout {
    pub(super) contextual: HashSet<usize>,
    links: HashSet<(usize, usize)>,
}

impl Layout {
    /// Two independently translated runs can become adjacent English words.
    /// Keep the new separator in the plain text beside a hyperlink.
    pub(super) fn separate_words(
        &self,
        block: usize,
        source: &str,
        spans: &[Range<usize>],
        parts: &mut [String],
    ) {
        static COMPACT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}]").unwrap());
        for (i, pair) in spans.windows(2).enumerate() {
            if pair[0].end != pair[1].start
                || !parts[i].ends_with(|ch: char| ch.is_ascii_alphanumeric())
                || !parts[i + 1].starts_with(|ch: char| ch.is_ascii_alphanumeric())
            {
                continue;
            }
            let boundary = pair[0].end;
            let adjacent =
                source.floor_char_boundary(boundary - 1)..source.ceil_char_boundary(boundary + 1);
            if !COMPACT.is_match(&source[adjacent]) {
                continue;
            }
            if self.links.contains(&(block, i)) {
                parts[i + 1].insert(0, ' ');
            } else {
                parts[i].push(' ');
            }
        }
    }
}

pub(super) struct Part {
    pub name: String,
    edits: Vec<Edit>,
}

struct Edit {
    block: usize,
    span: usize,
    nodes: Vec<Range<usize>>,
    prefix: String,
    suffix: String,
}

impl Part {
    pub fn read(
        name: String,
        xml: &str,
        format: Format,
        blocks: &mut Vec<Block>,
        spans: &mut Vec<Vec<Range<usize>>>,
        layout: &mut Layout,
    ) -> Result<Self, DocumentError> {
        let word = format == Format::Docx;
        let section = if word {
            "Word 文档结构"
        } else {
            "EPUB 正文"
        };
        let (source, shifts) = if word {
            (Cow::Borrowed(xml), Vec::new())
        } else {
            entities(xml)
        };
        let document = Xml::parse_with_options(
            &source,
            ParsingOptions {
                nodes_limit: 1_000_000,
                ..Default::default()
            },
        )
        .map_err(|error| xml_error(section, error))?;
        let mut part = Self {
            name,
            edits: Vec::new(),
        };
        let mut reader = Reader {
            blocks,
            spans,
            layout,
            part: &mut part,
            shifts: &shifts,
            paragraph: None,
            style: None,
        };
        if word {
            reader.word(document.root_element(), 0, None)?;
        } else {
            reader.xhtml(document.root_element(), 0, false)?;
        }
        reader.finish();
        Ok(part)
    }

    /// Preserve bytes outside the edited text, including relationship targets,
    /// whitespace-only nodes, embedded objects, styles and XML declarations.
    pub fn rewrite(
        &self,
        xml: &str,
        results: &Translations,
        blocks: &[Block],
        spans: &[Vec<Range<usize>>],
    ) -> Option<String> {
        let mut replacements = Vec::new();
        for edit in &self.edits {
            let Some((value, aligned)) = results.part(edit.block, edit.span) else {
                continue;
            };
            if (aligned && results.get(edit.block) == Some(&blocks[edit.block].text))
                || (!aligned
                    && value == &blocks[edit.block].text[spans[edit.block][edit.span].clone()])
            {
                continue;
            }
            let escaped = escape_xml(value);
            if !aligned && escaped.trim().is_empty() {
                continue;
            }
            for (index, node) in edit.nodes.iter().enumerate() {
                let mut text = String::new();
                if index == 0 {
                    if !aligned || edit.span == 0 {
                        text.push_str(&escape_xml(&edit.prefix));
                    }
                    text.push_str(&escaped);
                }
                if index + 1 == edit.nodes.len()
                    && (!aligned || edit.span + 1 == spans[edit.block].len())
                {
                    text.push_str(&escape_xml(&edit.suffix));
                }
                if self.name == "word/document.xml" && text.trim().len() != text.len() {
                    preserve_word_spaces(xml, node.start, &mut replacements);
                }
                replacements.push((node.clone(), text));
            }
        }
        (!replacements.is_empty()).then(|| apply_replacements(xml, replacements))
    }
}

/// English introduces spaces at run boundaries even when the source language
/// uses none. Word discards them on opening unless the text opts in.
fn preserve_word_spaces(xml: &str, start: usize, edits: &mut Vec<(Range<usize>, String)>) {
    let Some(before) = xml[..start].strip_suffix('>') else {
        return;
    };
    let Some((_, tag)) = before.rsplit_once('<') else {
        return;
    };
    if tag
        .split_whitespace()
        .next()
        .and_then(|name| name.rsplit(':').next())
        != Some("t")
    {
        return;
    }
    if let Some((_, attr)) = tag.split_once("xml:space") {
        let attr = attr.trim_start().trim_start_matches('=').trim_start();
        if attr.starts_with("\"default\"") || attr.starts_with("'default'") {
            let offset = before.len() - attr.len() + 1;
            edits.push((offset..offset + "default".len(), "preserve".into()));
        }
    } else {
        edits.push((before.len()..before.len(), " xml:space=\"preserve\"".into()));
    }
}

struct Paragraph<'input> {
    kind: BlockKind,
    text: String,
    groups: Vec<Group<'input>>,
}

struct Group<'input> {
    range: Range<usize>,
    style: Style<'input>,
    linked: bool,
    // (decoded text range within the paragraph, original XML byte range)
    nodes: Vec<(Range<usize>, Range<usize>)>,
}

type Style<'a> = (NodeId, Option<&'a str>);

struct Reader<'a, 'input> {
    blocks: &'a mut Vec<Block>,
    spans: &'a mut Vec<Vec<Range<usize>>>,
    layout: &'a mut Layout,
    part: &'a mut Part,
    shifts: &'a [(usize, usize)],
    paragraph: Option<Paragraph<'input>>,
    style: Option<Style<'input>>,
}

impl<'input> Reader<'_, 'input> {
    fn start(&mut self, kind: BlockKind) {
        self.finish();
        self.paragraph = Some(Paragraph {
            kind,
            text: String::new(),
            groups: Vec::new(),
        });
    }

    fn finish(&mut self) {
        self.style = None;
        let Some(p) = self.paragraph.take() else {
            return;
        };
        let text = p.text.trim();
        if text.is_empty() {
            return;
        }
        let offset = p.text.len() - p.text.trim_start().len();
        // A phrase with one inline style can move inside a translated sentence.
        // Only include the sentence when every visible character is editable.
        let contextual = matches!(p.groups.as_slice(), [before, label, after]
            if before.style == after.style && before.style != label.style
                && before.range.start == 0 && before.range.end == label.range.start
                && label.range.end == after.range.start && after.range.end == p.text.len()
                && !text.contains(['\t', '\n', '\u{a0}'])
                && p.groups.iter().all(|g| g.nodes.iter().all(|(r, _)| !p.text[r.clone()].trim().is_empty())));
        let mut spans = Vec::new();
        for group in p.groups {
            let Some(range) = editable(&p.text, group.range) else {
                continue;
            };
            let mut nodes = Vec::new();
            let mut prefix = String::new();
            let mut suffix = String::new();
            for (content, xml) in group.nodes {
                if content.end <= range.start || content.start >= range.end {
                    continue;
                }
                if content.start < range.start {
                    prefix.push_str(&p.text[content.start..range.start]);
                }
                if content.end > range.end {
                    suffix.push_str(&p.text[range.end..content.end]);
                }
                nodes.push(xml);
            }
            if group.linked {
                self.layout.links.insert((self.blocks.len(), spans.len()));
            }
            self.part.edits.push(Edit {
                block: self.blocks.len(),
                span: spans.len(),
                nodes,
                prefix,
                suffix,
            });
            spans.push(range.start - offset..range.end - offset);
        }
        if contextual && spans.len() == 3 {
            self.layout.contextual.insert(self.blocks.len());
        }
        self.blocks.push(Block {
            kind: if spans.is_empty() {
                BlockKind::Code
            } else {
                p.kind
            },
            text: text.to_owned(),
        });
        self.spans.push(spans);
    }

    fn literal(&mut self, value: &str) {
        self.style = None;
        if let Some(p) = &mut self.paragraph {
            p.text.push_str(value);
        }
    }

    fn text(&mut self, node: Node<'_, 'input>, style: Option<Style<'input>>) {
        let Some(p) = &mut self.paragraph else { return };
        let value = node.text().unwrap_or_default();
        let start = p.text.len();
        p.text.push_str(value);
        let end = p.text.len();
        let offset = |index| {
            let n = self.shifts.partition_point(|&(pos, _)| pos <= index);
            index + if n == 0 { 0 } else { self.shifts[n - 1].1 }
        };
        let mut xml = node.range();
        // roxmltree combines adjacent text and CDATA into one logical node,
        // and gives it the byte range of its first lexical fragment.
        let source = node.document().input_text();
        if source[xml.start..].starts_with("<![CDATA[")
            || source[xml.end..].starts_with("<![CDATA[")
        {
            if let Some(next) = node.next_sibling() {
                xml.end = next.range().start;
            } else if let Some(parent) = node.parent()
                && let Some(end) = source[xml.start..parent.range().end].rfind("</")
            {
                xml.end = xml.start + end;
            }
        }
        let entry = (start..end, offset(xml.start)..offset(xml.end));
        if style.is_some()
            && style == self.style
            && let Some(last) = p.groups.last_mut()
        {
            last.range.end = end;
            last.nodes.push(entry);
        } else {
            p.groups.push(Group {
                range: start..end,
                style: style.unwrap_or_else(|| (node.parent().unwrap().id(), None)),
                linked: node
                    .ancestors()
                    .any(|n| matches!(n.tag_name().name(), "a" | "hyperlink")),
                nodes: vec![entry],
            });
        }
        self.style = style;
    }

    fn word(
        &mut self,
        node: Node<'_, 'input>,
        depth: usize,
        mut style: Option<Style<'input>>,
    ) -> Result<(), DocumentError> {
        check_depth(depth)?;
        let namespace = node.document().root_element().tag_name().namespace();
        let name = node.tag_name();
        let word = name.namespace() == namespace;
        let mut parent = None;
        if word {
            match name.name() {
                "p" => {
                    // A drawing can contain a nested text box with its own paragraphs.
                    parent = self.paragraph.take();
                    let kind = node
                        .children()
                        .find(|n| n.has_tag_name("pPr"))
                        .and_then(|n| n.children().find(|n| n.has_tag_name("pStyle")))
                        .and_then(|n| n.attributes().find(|a| a.name() == "val"))
                        .map(|a| a.value().to_ascii_lowercase())
                        .and_then(|s| s.strip_prefix("heading")?.trim().parse::<u8>().ok())
                        .map(|level| BlockKind::Heading(level.clamp(1, 6)))
                        .unwrap_or(BlockKind::Paragraph);
                    self.start(kind);
                }
                "r" => {
                    let properties = node.children().find(|n| n.has_tag_name("rPr"));
                    if properties.is_some_and(|p| {
                        p.children().any(|n| {
                            n.has_tag_name("vanish")
                                && !n.attributes().any(|a| {
                                    a.name() == "val" && matches!(a.value(), "0" | "false" | "off")
                                })
                        })
                    }) {
                        self.style = None;
                        return Ok(());
                    }
                    let raw = properties.map(|p| &node.document().input_text()[p.range()]);
                    style = node.parent().map(|parent| (parent.id(), raw));
                }
                "del" | "moveFrom" | "pPr" | "rPr" | "instrText" | "delText" => {
                    if !matches!(name.name(), "pPr" | "rPr") {
                        self.style = None;
                    }
                    return Ok(());
                }
                "t" => {
                    for text in node.children().filter(Node::is_text) {
                        self.text(text, style);
                    }
                    return Ok(());
                }
                "br" | "cr" => self.literal("\n"),
                "tab" | "ptab" => self.literal("\t"),
                "noBreakHyphen" => self.literal("\u{2011}"),
                "softHyphen" => self.literal("\u{ad}"),
                "drawing" | "object" | "pict" | "fldChar" | "sym" | "footnoteReference"
                | "endnoteReference" | "bookmarkStart" | "bookmarkEnd" | "commentRangeStart"
                | "commentRangeEnd" => self.style = None,
                _ => {}
            }
        }
        for child in node.children().filter(Node::is_element) {
            self.word(child, depth + 1, style)?;
        }
        if word && name.name() == "p" {
            self.finish();
            self.paragraph = parent;
        }
        Ok(())
    }

    fn xhtml(
        &mut self,
        node: Node<'_, 'input>,
        depth: usize,
        literal: bool,
    ) -> Result<(), DocumentError> {
        check_depth(depth)?;
        let name = node.tag_name().name();
        if matches!(
            name,
            "head" | "script" | "style" | "noscript" | "svg" | "math" | "rt" | "rp"
        ) || node.has_attribute("hidden")
        {
            return Ok(());
        }
        let literal = literal
            || matches!(name, "code" | "pre" | "samp" | "kbd")
            || node
                .attribute("translate")
                .is_some_and(|v| v.eq_ignore_ascii_case("no"))
            || node
                .attribute("class")
                .is_some_and(|v| v.split_whitespace().any(|c| c == "notranslate"));
        let kind = match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                Some(BlockKind::Heading(name.as_bytes()[1] - b'0'))
            }
            "body" | "main" | "article" | "section" | "div" | "p" | "li" | "blockquote" | "td"
            | "th" | "dd" | "dt" | "figcaption" | "pre" | "caption" => Some(BlockKind::Paragraph),
            "br" => {
                self.literal("\n");
                None
            }
            _ => None,
        };
        let previous = self.paragraph.as_ref().map(|p| p.kind);
        if let Some(kind) = kind {
            self.start(kind);
        }
        for child in node.children() {
            if child.is_text() {
                if literal {
                    self.literal(child.text().unwrap_or_default());
                } else {
                    self.text(child, None);
                }
            } else if child.is_element() {
                self.xhtml(child, depth + 1, literal)?;
            }
        }
        if kind.is_some() {
            self.finish();
            if let Some(previous) = previous {
                self.start(previous);
            }
        }
        Ok(())
    }
}

fn check_depth(depth: usize) -> Result<(), DocumentError> {
    if depth > 96 {
        return Err(DocumentError::Package(
            "文档结构嵌套过深，请简化后重试。".into(),
        ));
    }
    Ok(())
}

/// roxmltree parses XML entities. Some books include HTML entities too.
/// Track byte offsets so rewriting a chapter keeps the original spellings in
/// untouched text and attributes, including entities of different lengths.
fn entities(xml: &str) -> (Cow<'_, str>, Vec<(usize, usize)>) {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"&(nbsp|mdash|ndash|hellip|rsquo|lsquo|rdquo|ldquo|copy|middot|deg);").unwrap()
    });
    let mut shifts = Vec::new();
    let mut text = String::new();
    let mut cursor = 0;
    for entity in NAMED.find_iter(xml) {
        text.push_str(&xml[cursor..entity.start()]);
        text.push(match entity.as_str() {
            "&nbsp;" => '\u{a0}',
            "&mdash;" => '—',
            "&ndash;" => '–',
            "&hellip;" => '…',
            "&rsquo;" => '’',
            "&lsquo;" => '‘',
            "&rdquo;" => '”',
            "&ldquo;" => '“',
            "&copy;" => '©',
            "&middot;" => '·',
            "&deg;" => '°',
            _ => unreachable!(),
        });
        cursor = entity.end();
        shifts.push((text.len(), cursor - text.len()));
    }
    if shifts.is_empty() {
        return (Cow::Borrowed(xml), shifts);
    }
    text.push_str(&xml[cursor..]);
    (Cow::Owned(text), shifts)
}
