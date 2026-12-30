//! Source ranges keep Markdown syntax, subtitle controls and verbatim text local.
//! The parser only identifies what to edit. The writer uses the original bytes.

use super::{Block, BlockKind, DocumentError, segments::editable};
use markdown::{
    ParseOptions,
    mdast::{Node, ReferenceKind},
    to_mdast,
};
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

pub(super) struct Markup {
    pub blocks: Vec<Block>,
    pub cues: Vec<Range<usize>>,
    pub spans: Vec<Vec<Range<usize>>>,
}

fn source_range(node: &Node) -> Option<Range<usize>> {
    let pos = node.position()?;
    Some(pos.start.offset..pos.end.offset)
}

fn push_children(node: &mut Node, stack: &mut Vec<Node>) {
    if let Some(children) = node.children_mut() {
        stack.extend(children.drain(..).rev());
    }
}

/// Use the bounds of the first and last inline child to leave ATX and
/// setext heading markers, table borders and task checkboxes untouched.
pub(super) fn markdown(text: &str) -> Result<Markup, DocumentError> {
    let mut options = ParseOptions::gfm();
    options.constructs.frontmatter = true;
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    let root = to_mdast(text, &options)
        .map_err(|_| DocumentError::Unsupported("Markdown 结构异常，请检查格式后重试。".into()))?;
    let mut result = Markup {
        blocks: Vec::new(),
        cues: Vec::new(),
        spans: Vec::new(),
    };
    // Drain the tree iteratively, including on deeply nested lists and quotes.
    let mut stack = vec![root];
    while let Some(mut node) = stack.pop() {
        let mut kind = match &node {
            Node::Paragraph(_) | Node::TableCell(_) => BlockKind::Paragraph,
            Node::Heading(heading) => BlockKind::Heading(heading.depth),
            Node::Code(_) | Node::Math(_) | Node::Html(_) => BlockKind::Code,
            _ => {
                push_children(&mut node, &mut stack);
                continue;
            }
        };
        let range = if kind == BlockKind::Code {
            source_range(&node)
        } else {
            node.children().and_then(|items| {
                Some(source_range(items.first()?)?.start..source_range(items.last()?)?.end)
            })
        };
        let Some(mut range) = range else { continue };
        // An ATX heading may itself start with a hash, e.g. "### #42".
        // Keep such a literal hash in the preview, outside the editable span.
        if let BlockKind::Heading(_) = kind
            && let Some(outer) = source_range(&node)
            && let Some(raw) = text.get(outer.clone())
        {
            let title = raw.trim_start().trim_start_matches('#');
            if title.starts_with([' ', '\t']) {
                range.start = range.start.min(outer.end - title.trim_start().len());
            }
        }
        let Some(raw) = text.get(range.clone()).filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let mut inline = Vec::new();
        push_children(&mut node, &mut inline);
        let spans = inline_spans(text, &range, inline);
        if spans.is_empty() {
            kind = BlockKind::Code;
        }
        result.blocks.push(Block {
            kind,
            text: if kind == BlockKind::Code {
                raw.replace("\r\n", "\n")
            } else {
                raw.to_owned()
            },
        });
        result.cues.push(range);
        result.spans.push(spans);
    }
    Ok(result)
}

fn inline_spans(text: &str, block: &Range<usize>, mut stack: Vec<Node>) -> Vec<Range<usize>> {
    static RAW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^<(/?)(?:code|kbd|samp|pre|script|style|math)\b").unwrap()
    });
    let mut protected = 0usize;
    let mut spans = Vec::new();
    while let Some(mut node) = stack.pop() {
        let Some(range) = source_range(&node) else {
            continue;
        };
        let Some(raw) = text.get(range.clone()) else {
            continue;
        };
        match &node {
            Node::Html(_) => {
                if let Some(tag) = RAW.captures(raw)
                    && !raw.ends_with("/>")
                {
                    if &tag[1] == "/" {
                        protected = protected.saturating_sub(1);
                    } else {
                        protected += 1;
                    }
                }
            }
            // Auto-links and shortcut/collapsed references use the visible
            // text as their address or reference key.
            Node::Link(_) if !raw.starts_with('[') => {}
            Node::LinkReference(link) if link.reference_kind != ReferenceKind::Full => {}
            Node::Text(_)
                if protected == 0 && range.start >= block.start && range.end <= block.end =>
            {
                let mut offset = range.start;
                for line in super::text_lines(raw) {
                    let mut start = offset;
                    // CommonMark includes quote prefixes in the source range of a
                    // text node that continues on the next physical line.
                    if start > range.start {
                        let mut content = line.trim_start();
                        while let Some(rest) = content.strip_prefix('>') {
                            content = rest.trim_start();
                        }
                        start += line.len() - content.len();
                    }
                    offset += line.len();
                    if let Some(edit) = editable(text, start..offset) {
                        spans.push(edit.start - block.start..edit.end - block.start);
                    }
                }
            }
            _ => push_children(&mut node, &mut stack),
        }
    }
    spans
}

pub(super) fn subtitle_spans(text: &str) -> Vec<Range<usize>> {
    static CONTROL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)</?[a-z][^<>\r\n]*>|<\d{2}:[\d:.]+>|\{\\[^}\r\n]*\}|\\[nh]|\r\n?|\n|&(?:#[0-9]+|#x[0-9a-f]+|[a-z]+);"
    ).unwrap()
    });
    let mut spans = Vec::new();
    let mut cursor = 0;
    for control in CONTROL.find_iter(text) {
        if let Some(range) = editable(text, cursor..control.start()) {
            spans.push(range);
        }
        cursor = control.end();
    }
    if let Some(range) = editable(text, cursor..text.len()) {
        spans.push(range);
    }
    spans
}
