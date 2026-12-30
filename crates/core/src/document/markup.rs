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
    let mut protected = HtmlProtection::default();
    while let Some(mut node) = stack.pop() {
        let mut kind = match &node {
            Node::Paragraph(_) | Node::TableCell(_) => BlockKind::Paragraph,
            Node::Heading(heading) => BlockKind::Heading(heading.depth),
            Node::Html(html) => {
                // An HTML wrapper can enclose Markdown separated by blank lines.
                protected.visit(&html.value);
                BlockKind::Code
            }
            Node::Code(_) | Node::Math(_) => BlockKind::Code,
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
        let spans = inline_spans(text, &range, inline, &mut protected);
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

/// Track the outer excluded element and its same-name descendants. Other
/// elements cannot end the exclusion, regardless of how they are nested.
#[derive(Default)]
struct HtmlProtection {
    name: String,
    depth: usize,
    raw_text: Option<String>,
}

impl HtmlProtection {
    fn active(&self) -> bool {
        self.depth > 0 || self.raw_text.is_some()
    }

    fn visit(&mut self, html: &str) {
        const VOID: &[&str] = &[
            "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
            "source", "track", "wbr",
        ];
        // mdast supplies one tag per inline node, but several in an HTML
        // block. Skip comments and keep quoted '>' characters inside tags.
        static TAGS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?s)<!--.*?-->|<!\[CDATA\[.*?\]\]>|<\?.*?\?>|",
                r"<(/?)([a-zA-Z][a-zA-Z0-9-]*)",
                r#"((?:[^<>"']|"[^"]*"|'[^']*')*)>"#,
            ))
            .unwrap()
        });
        for tag in TAGS.captures_iter(html) {
            let Some(name) = tag.get(2) else { continue };
            let name = name.as_str().to_ascii_lowercase();
            let attrs = tag[3].trim();
            if attrs.ends_with('/') || VOID.contains(&name.as_str()) {
                continue;
            }
            let closing = &tag[1] == "/";
            // A literal "</span>" inside JavaScript or CSS cannot close an
            // enclosing hidden span.
            if let Some(raw) = self.raw_text.as_deref() {
                if closing && raw == name {
                    self.raw_text = None;
                }
                continue;
            }
            if !closing && matches!(name.as_str(), "script" | "style") {
                self.raw_text = Some(name);
                continue;
            }
            if self.depth > 0 {
                if name == self.name {
                    if closing {
                        self.depth -= 1;
                    } else {
                        self.depth += 1;
                    }
                }
            } else if !closing
                && (matches!(name.as_str(), "code" | "kbd" | "samp" | "pre" | "math")
                    || excludes_translation(attrs))
            {
                self.name = name;
                self.depth = 1;
            }
        }
    }
}

fn excludes_translation(attrs: &str) -> bool {
    if attrs.is_empty() {
        return false;
    }
    // Let the HTML parser handle quoting, case and character references.
    // A neutral element also works for tags requiring a specific parent.
    let fragment = scraper::Html::parse_fragment(&format!("<span {attrs}>"));
    let Some(element) = fragment.root_element().child_elements().next() else {
        return false;
    };
    let element = element.value();
    element.attr("hidden").is_some()
        || element
            .attr("translate")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("no"))
        || element
            .classes()
            .any(|class| class.eq_ignore_ascii_case("notranslate"))
}

fn inline_spans(
    text: &str,
    block: &Range<usize>,
    mut stack: Vec<Node>,
    protected: &mut HtmlProtection,
) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    while let Some(mut node) = stack.pop() {
        let Some(range) = source_range(&node) else {
            continue;
        };
        let Some(raw) = text.get(range.clone()) else {
            continue;
        };
        match &node {
            Node::Html(html) => protected.visit(&html.value),
            // Auto-links and shortcut/collapsed references use the visible
            // text as their address or reference key.
            Node::Link(_) if !raw.starts_with('[') => {}
            Node::LinkReference(link) if link.reference_kind != ReferenceKind::Full => {}
            Node::Text(_)
                if !protected.active() && range.start >= block.start && range.end <= block.end =>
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
