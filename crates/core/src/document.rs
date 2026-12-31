//! Whole documents: reading a file into paragraphs, and writing the translated copy back.
//!
//! The panel works on a selection; a file arrives as a structure that has to survive the
//! round trip. Formats that keep their text in a package (docx, epub) are rewritten in
//! place — the paragraph that held a sentence holds its translation — so styles, images
//! and reading order stay with the document. Plain text, Markdown and subtitles are
//! read into blocks and written back as text. A PDF has no text layer to rewrite; its
//! translation is saved beside it as Markdown.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use encoding_rs::Encoding;
use roxmltree::Document as Xml;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

mod markup;
mod pdf;
mod rich_text;
mod segments;

pub use segments::Translations;

const FILE_LIMIT: u64 = 128 * 1024 * 1024;
const XML_LIMIT: u64 = 64 * 1024 * 1024;
const MIMETYPE_LIMIT: u64 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Text,
    Markdown,
    Srt,
    Vtt,
    Docx,
    Epub,
    Pdf,
}

/// The extensions the file picker offers, in the order it lists them.
pub const EXTENSIONS: &[&str] = &["txt", "md", "markdown", "srt", "vtt", "docx", "epub", "pdf"];

impl Format {
    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "txt" => Self::Text,
            "md" | "markdown" => Self::Markdown,
            "srt" => Self::Srt,
            "vtt" => Self::Vtt,
            "docx" => Self::Docx,
            "epub" => Self::Epub,
            "pdf" => Self::Pdf,
            _ => return None,
        })
    }

    /// The format of a file whose extension said nothing useful: an exported document is
    /// recognised by its header, everything else is read as plain text.
    fn sniff(path: &Path, bytes: &[u8]) -> Self {
        if let Some(format) = Self::from_path(path) {
            return format;
        }
        if bytes.starts_with(b"%PDF-") {
            return Self::Pdf;
        }
        if let Ok(mut archive) = ZipArchive::new(Cursor::new(bytes)) {
            if archive.by_name("[Content_Types].xml").is_ok() {
                return Self::Docx;
            }
            if let Ok(entry) = archive.by_name("mimetype") {
                let mut kind = String::new();
                if entry.take(MIMETYPE_LIMIT).read_to_string(&mut kind).is_ok()
                    && kind.trim() == "application/epub+zip"
                {
                    return Self::Epub;
                }
            }
        }
        Self::Text
    }

    /// The extension the translated copy gets. A PDF has no writer here, so its text is
    /// saved as Markdown rather than pretending to be a PDF.
    pub fn output_extension(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Markdown | Self::Pdf => "md",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Docx => "docx",
            Self::Epub => "epub",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Heading(u8),
    Paragraph,
    Cue,
    /// Verbatim content such as a Markdown fence or a displayed equation.
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    pub text: String,
}

impl Block {
    pub fn translatable(&self) -> bool {
        self.kind != BlockKind::Code && !self.text.trim().is_empty()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentError {
    #[error("{0}")]
    Io(String),
    #[error("这个文件打不开：{0}")]
    Package(String),
    #[error("{0}")]
    Unsupported(String),
}

pub struct Document {
    pub path: PathBuf,
    pub format: Format,
    pub title: String,
    pub blocks: Vec<Block>,
    spans: Vec<Vec<std::ops::Range<usize>>>,
    layout: rich_text::Layout,
    source: Source,
}

enum Source {
    Extracted,
    // Markup outside the numbered text spans never reaches a translator.
    Markup {
        original: String,
        cues: Vec<std::ops::Range<usize>>,
        utf8_bom: bool,
    },
    /// The original package, kept so the translated copy can keep everything the text
    /// does not touch.
    Package {
        bytes: Vec<u8>,
        parts: Vec<rich_text::Part>,
    },
}

impl Document {
    /// The line directly preceding a parsed cue is its original time range.
    /// Leave settings (alignment, position) in the file, outside the preview.
    pub fn cue_timing(&self, index: usize) -> Option<(&str, &str)> {
        if !matches!(self.format, Format::Srt | Format::Vtt) {
            return None;
        }
        let Source::Markup { original, cues, .. } = &self.source else {
            return None;
        };
        let header = original
            .get(..cues.get(index)?.start)?
            .trim_end_matches(['\r', '\n'])
            .rsplit(['\r', '\n'])
            .next()?;
        let (start, end) = header.split_once("-->")?;
        Some((start.trim(), end.split_whitespace().next()?))
    }

    pub fn open(path: &Path) -> Result<Self, DocumentError> {
        let bytes = read_file_limited(path)?;
        let format = Format::sniff(path, &bytes);
        Self::parse(path, format, bytes, false)
    }

    /// Parse a caller-supplied document without accepting filesystem paths.
    /// Bound the expanded work separately from the transport's encoded length.
    pub fn from_bytes(format: Format, bytes: Vec<u8>) -> Result<Self, DocumentError> {
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(DocumentError::Unsupported("接口文档上限为 8 MB。".into()));
        }
        if matches!(format, Format::Epub | Format::Docx) {
            let invalid = || DocumentError::Package("请提供完整且大小合适的文档压缩包。".into());
            let mut archive = ZipArchive::new(Cursor::new(&bytes)).map_err(|_| invalid())?;
            if archive.len() > 2048 {
                return Err(invalid());
            }
            let mut remaining = 32 * 1024 * 1024u64;
            for index in 0..archive.len() {
                let file = archive.by_index_raw(index).map_err(|_| invalid())?;
                // The ZIP reader can normalize absolute names into relative paths.
                // Unchanged members are copied to the output, so check their original
                // cross-platform paths before rendering anything for the caller.
                let name = file.name().map_err(|_| invalid())?;
                if name.starts_with(['/', '\\'])
                    || name.as_bytes().get(1) == Some(&b':')
                    || name.split(['/', '\\']).any(|part| part == "..")
                    || file.enclosed_name().is_none()
                    || file.is_symlink()
                    || file.size() > 16 * 1024 * 1024
                {
                    return Err(invalid());
                }
                remaining = remaining.checked_sub(file.size()).ok_or_else(invalid)?;
            }
        }
        Self::parse(Path::new(""), format, bytes, true)
    }

    fn parse(
        path: &Path,
        format: Format,
        bytes: Vec<u8>,
        supplied: bool,
    ) -> Result<Self, DocumentError> {
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("文档")
            .to_string();
        let mut spans = Vec::new();
        let mut layout = rich_text::Layout::default();
        let (blocks, source) = match format {
            Format::Text => {
                let original = decode_text(&bytes);
                let cues = paragraph_ranges(&original);
                let blocks = cues
                    .iter()
                    .map(|range| Block {
                        kind: BlockKind::Paragraph,
                        text: original[range.clone()].replace("\r\n", "\n"),
                    })
                    .collect();
                (
                    blocks,
                    Source::Markup {
                        original,
                        cues,
                        utf8_bom: bytes.starts_with(b"\xef\xbb\xbf"),
                    },
                )
            }
            Format::Markdown => {
                let original = decode_text(&bytes);
                let parsed = markup::markdown(&original)?;
                spans = parsed.spans;
                (
                    parsed.blocks,
                    Source::Markup {
                        original,
                        cues: parsed.cues,
                        utf8_bom: bytes.starts_with(b"\xef\xbb\xbf"),
                    },
                )
            }
            Format::Srt | Format::Vtt => {
                let original = decode_text(&bytes);
                let cues = parse_subtitles(&original, format == Format::Vtt);
                let blocks = cues
                    .iter()
                    .map(|cue| {
                        let text = original[cue.clone()].to_owned();
                        let edits = markup::subtitle_spans(&text);
                        let kind = if edits.is_empty() {
                            BlockKind::Code
                        } else {
                            BlockKind::Cue
                        };
                        spans.push(edits);
                        Block { kind, text }
                    })
                    .collect();
                (
                    blocks,
                    Source::Markup {
                        original,
                        cues,
                        utf8_bom: bytes.starts_with(b"\xef\xbb\xbf"),
                    },
                )
            }
            Format::Docx | Format::Epub => {
                let mut archive = open_archive(&bytes)?;
                let files = if format == Format::Docx {
                    vec!["word/document.xml".to_owned()]
                } else {
                    epub_text_files_from_archive(&mut archive)?
                };
                if supplied && files.len() > 512 {
                    return Err(DocumentError::Package(
                        "请拆分 EPUB 或检查重复章节。".into(),
                    ));
                }
                let mut blocks = Vec::new();
                let mut parts = Vec::new();
                for file in files {
                    let text = read_archive_entry(&mut archive, &file)?;
                    parts.push(rich_text::Part::read(
                        file,
                        &text,
                        format,
                        &mut blocks,
                        &mut spans,
                        &mut layout,
                    )?);
                }
                (blocks, Source::Package { bytes, parts })
            }
            Format::Pdf => (
                std::panic::catch_unwind(|| pdf::blocks(&bytes))
                    .map_err(|_| {
                        DocumentError::Package("PDF 读取失败，请检查文件是否加密或损坏。".into())
                    })?
                    .map_err(|_| {
                        DocumentError::Package("PDF 读取失败，请检查文件是否加密或损坏。".into())
                    })?,
                Source::Extracted,
            ),
        };
        if blocks.iter().all(|block| block.text.trim().is_empty()) {
            let message = match format {
                Format::Pdf | Format::Docx | Format::Epub => {
                    "这个文件里没有可以翻译的文字。扫描件需要先做文字识别。"
                }
                Format::Srt | Format::Vtt => "没有读到字幕文字，请检查时间码和字幕内容。",
                Format::Text | Format::Markdown => "这个文件里没有可以翻译的文字。",
            };
            return Err(DocumentError::Unsupported(message.to_owned()));
        }
        if matches!(format, Format::Text | Format::Pdf) {
            spans = blocks.iter().map(segments::plain_spans).collect();
        }
        Ok(Self {
            path: path.to_path_buf(),
            format,
            title,
            blocks,
            spans,
            layout,
            source,
        })
    }

    /// Write the translated copy next to `out`. Blocks without a translation keep their
    /// source text, so a partial result is still a complete document.
    /// Whole-block input is supported when each changed paragraph has one
    /// editable span. For rich text use [`Self::translation_segments`] and
    /// [`Self::save_translations`] to keep links and styles attached.
    pub fn save(&self, translations: &[Option<String>], out: &Path) -> Result<(), DocumentError> {
        self.save_translations(&self.whole_blocks(translations)?, out)
    }

    pub fn save_translations(
        &self,
        translations: &Translations,
        out: &Path,
    ) -> Result<(), DocumentError> {
        self.save_with(out, || self.render_translations(translations))
    }

    /// Save bilingual output (original paired with translation) for text, Markdown,
    /// subtitles (SRT/VTT), and PDF-to-Markdown exports.
    pub fn save_bilingual(
        &self,
        translations: &Translations,
        out: &Path,
    ) -> Result<(), DocumentError> {
        self.save_with(out, || self.render_bilingual(translations))
    }

    fn save_with(
        &self,
        out: &Path,
        render: impl FnOnce() -> Result<Vec<u8>, DocumentError>,
    ) -> Result<(), DocumentError> {
        if out == self.path
            || (out.exists()
                && self.path.exists()
                && same_file::is_same_file(&self.path, out).map_err(|_| {
                    DocumentError::Io("无法检查保存位置，请重新选择文件夹。".into())
                })?)
        {
            return Err(DocumentError::Io("请选择其他文件名，保留源文件".into()));
        }
        write_file(out, &render()?)
    }

    pub fn supports_bilingual_export(&self) -> bool {
        matches!(
            self.format,
            Format::Text | Format::Markdown | Format::Srt | Format::Vtt | Format::Pdf
        )
    }

    /// Render bilingual output keeping original structure, timestamps, and code blocks.
    /// - SRT/VTT: original line(s) followed by translated line(s) inside each cue.
    /// - TXT/Markdown/PDF: original paragraph followed by translated paragraph (code verbatim).
    pub fn render_bilingual(&self, translations: &Translations) -> Result<Vec<u8>, DocumentError> {
        match (&self.source, self.format) {
            (Source::Extracted, Format::Pdf) => {
                let body = self
                    .blocks
                    .iter()
                    .enumerate()
                    .map(|(index, block)| {
                        if block.translatable()
                            && let Some(translated) = translations.get(index)
                            && translated.trim() != block.text.trim()
                        {
                            format!("{}\n\n{}", block.text, translated)
                        } else {
                            block.text.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                Ok(format!("{}\n", body.trim_end()).into_bytes())
            }
            (
                Source::Markup {
                    original,
                    cues,
                    utf8_bom,
                },
                Format::Text | Format::Markdown | Format::Srt | Format::Vtt,
            ) => {
                let eol = if original.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                let sep = match self.format {
                    Format::Srt | Format::Vtt => eol.to_string(),
                    Format::Text | Format::Markdown => format!("{eol}{eol}"),
                    _ => unreachable!(),
                };
                let mut body = String::with_capacity(original.len() * 2);
                if *utf8_bom {
                    body.push('\u{feff}');
                }
                let mut cursor = 0;
                for (index, cue) in cues.iter().enumerate() {
                    let Some(value) = translations.get(index) else {
                        continue;
                    };
                    body.push_str(&original[cursor..cue.start]);
                    let source_slice = &original[cue.clone()];
                    if value.trim().is_empty() || value.trim() == source_slice.trim() {
                        body.push_str(source_slice);
                    } else if self.format == Format::Text {
                        body.push_str(source_slice);
                        body.push_str(&sep);
                        write_paragraph(&mut body, source_slice, value);
                    } else {
                        body.push_str(source_slice);
                        body.push_str(&sep);
                        body.push_str(value);
                    }
                    cursor = cue.end;
                }
                body.push_str(&original[cursor..]);
                if self.format == Format::Text
                    && self.path.as_os_str().is_empty()
                    && !body.ends_with(['\n', '\r'])
                {
                    body.push('\n');
                }
                Ok(body.into_bytes())
            }
            (Source::Package { .. }, Format::Docx | Format::Epub) => {
                Err(DocumentError::Unsupported(
                    "DOCX 和 EPUB 暂仅支持导出译文；双语导出支持 TXT、Markdown、SRT、VTT 和 PDF。"
                        .to_string(),
                ))
            }
            _ => Err(DocumentError::Unsupported(
                "这个格式不能导出双语译文".to_string(),
            )),
        }
    }

    /// Preserve the same structural markup for a file export and a headless reply.
    /// Returns [`DocumentError::Unsupported`] if a translated block crosses
    /// multiple editable spans. Pass individual [`Self::translation_segments`]
    /// results to [`Self::render_translations`] for those documents.
    pub fn render(&self, translations: &[Option<String>]) -> Result<Vec<u8>, DocumentError> {
        self.render_translations(&self.whole_blocks(translations)?)
    }

    pub fn render_translations(
        &self,
        translations: &Translations,
    ) -> Result<Vec<u8>, DocumentError> {
        match (&self.source, self.format) {
            // A PDF's text is saved as Markdown: there is no writer here that could put
            // the translation back on the original page.
            (Source::Extracted, Format::Pdf) => {
                let body = self
                    .blocks
                    .iter()
                    .enumerate()
                    .map(|(index, block)| {
                        if block.translatable() {
                            translations.get(index).unwrap_or(&block.text)
                        } else {
                            &block.text
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                Ok(format!("{}\n", body.trim_end()).into_bytes())
            }
            (
                Source::Markup {
                    original,
                    cues,
                    utf8_bom,
                },
                Format::Text | Format::Markdown | Format::Srt | Format::Vtt,
            ) => {
                // Keep heading delimiters, fences, cue timing, and untranslated passages.
                let mut body = String::with_capacity(original.len());
                if *utf8_bom {
                    body.push('\u{feff}');
                }
                let mut cursor = 0;
                for (index, cue) in cues.iter().enumerate() {
                    let Some(value) = translations.get(index) else {
                        continue;
                    };
                    body.push_str(&original[cursor..cue.start]);
                    if self.format == Format::Text {
                        write_paragraph(&mut body, &original[cue.clone()], value);
                    } else {
                        body.push_str(value);
                    }
                    cursor = cue.end;
                }
                body.push_str(&original[cursor..]);
                // The text API historically terminates its output with a newline.
                // A desktop file keeps the source's final line exactly as written.
                if self.format == Format::Text
                    && self.path.as_os_str().is_empty()
                    && !body.ends_with(['\n', '\r'])
                {
                    body.push('\n');
                }
                Ok(body.into_bytes())
            }
            (Source::Package { bytes, parts }, Format::Docx | Format::Epub) => {
                let mut archive = open_archive(bytes)?;
                let mut changed = Vec::new();
                for part in parts {
                    let xml = read_archive_entry(&mut archive, &part.name)?;
                    if let Some(rewritten) =
                        part.rewrite(&xml, translations, &self.blocks, &self.spans)
                    {
                        changed.push((part.name.clone(), rewritten.into_bytes()));
                    }
                }
                if changed.is_empty() {
                    return Ok(bytes.clone());
                }
                rewrite_package_many(bytes, &changed)
            }
            _ => Err(DocumentError::Unsupported(
                "这个格式不能保存译文".to_string(),
            )),
        }
    }

    /// The filename the save dialog starts with: the source name, the target language's
    /// code, and the extension this format can actually write.
    pub fn suggested_name(&self, target_language: &str) -> String {
        self.suggested_name_with_mode(target_language, false)
    }

    pub fn suggested_name_with_mode(&self, target_language: &str, bilingual: bool) -> String {
        let stem = self
            .path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("译文");
        let code = crate::language::Lang::from_name(target_language)
            .map(|lang| lang.code())
            .unwrap_or("translated");
        let ext = self.format.output_extension();
        if bilingual && self.supports_bilingual_export() {
            format!("{stem}.{code}.bilingual.{ext}")
        } else {
            format!("{stem}.{code}.{ext}")
        }
    }
}

fn read_file_limited(path: &Path) -> Result<Vec<u8>, DocumentError> {
    let map_io = |error: std::io::Error| {
        use std::io::ErrorKind;
        DocumentError::Io(match error.kind() {
            ErrorKind::NotFound => "找不到文件，请重新选择。".into(),
            // Windows reports access denied for a directory opened as a file.
            kind if kind == ErrorKind::IsADirectory || path.is_dir() => {
                "请选择文件，当前选中的是文件夹。".into()
            }
            ErrorKind::PermissionDenied => "没有读取权限，请检查文件权限后重试。".into(),
            _ => "读取失败，请检查文件路径和访问权限。".into(),
        })
    };
    if path.is_dir() {
        return Err(DocumentError::Io("请选择文件，当前选中的是文件夹。".into()));
    }
    let file = std::fs::File::open(path).map_err(map_io)?;
    if file
        .metadata()
        .is_ok_and(|metadata| metadata.len() > FILE_LIMIT)
    {
        return Err(DocumentError::Package("这个文件太大了".to_string()));
    }
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(map_io)?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(DocumentError::Package("这个文件太大了".to_string()));
    }
    Ok(bytes)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), DocumentError> {
    // Publish only a complete copy, even when rewriting a large package fails.
    let parent = parent_dir(path);
    let write = || -> std::io::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    };
    write().map_err(|error| {
        DocumentError::Io(match error.kind() {
            std::io::ErrorKind::PermissionDenied => "没有写入权限，请选择其他文件夹。".into(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                "找不到保存目录，请重新选择文件夹。".into()
            }
            _ => "保存失败，请检查可用空间或更换保存位置。".into(),
        })
    })
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// UTF-8 when it is valid, otherwise the encoding the byte patterns suggest. A Chinese
/// text file is often GBK, and decoding it as UTF-8 would turn it into replacement
/// characters that can never be translated back.
fn decode_text(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.trim_start_matches('\u{feff}').to_string();
    }
    if let Some((encoding, bom)) = Encoding::for_bom(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[bom..]);
        return text.into_owned();
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let encoding = detector.guess(None, true);
    let (text, _, _) = encoding.decode(bytes);
    text.into_owned()
}

/// Keep the original terminator with each physical line, including CRLF.
fn text_lines(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let end = text.find(['\r', '\n']).map_or(text.len(), |i| {
            i + if text[i..].starts_with("\r\n") { 2 } else { 1 }
        });
        let (line, rest) = text.split_at(end);
        text = rest;
        Some(line)
    })
}

/// Translate a paragraph as one passage. Long paragraphs keep the existing
/// per-line jobs, each anchored to its source range for a partial save.
fn paragraph_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    let mut first = 0;
    let mut offset = 0;
    for line in text_lines(text).chain([""]) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if ranges.len() > first + 1 {
                let range = ranges[first].start..ranges[ranges.len() - 1].end;
                if text[range.clone()].chars().nth(3_000).is_none() {
                    ranges.truncate(first + 1);
                    ranges[first] = range;
                }
            }
            first = ranges.len();
        } else {
            let start = offset + line.len() - line.trim_start().len();
            ranges.push(start..start + trimmed.len());
        }
        offset += line.len();
    }
    ranges
}

fn write_paragraph(output: &mut String, original: &str, value: &str) {
    // When the provider kept the line count, every indentation and trailing
    // space has a matching place. A reflowed sentence keeps its new line count.
    if !original.contains(['\r', '\n']) || text_lines(original).count() != text_lines(value).count()
    {
        output.push_str(value);
        return;
    }
    for (source, translated) in text_lines(original).zip(text_lines(value)) {
        output.push_str(&source[..source.len() - source.trim_start().len()]);
        output.push_str(translated.trim());
        output.push_str(&source[source.trim_end().len()..]);
    }
}

// ---------------------------------------------------------------------------
// Subtitles
// ---------------------------------------------------------------------------

/// Keep byte ranges into the decoded file so saving only replaces cue payloads.
fn parse_subtitles(text: &str, vtt: bool) -> Vec<std::ops::Range<usize>> {
    let mut cues = Vec::new();
    let mut offset = 0;
    let mut block_start = 0;
    // A final empty line flushes a cue even when the file lacks a trailing newline.
    for line in text_lines(text).chain([""]) {
        let end = offset;
        offset += line.len();
        if !line.trim().is_empty() {
            continue;
        }
        let block = &text[block_start..end];
        let mut begin = block_start;
        block_start = offset;
        if vtt
            && matches!(
                block.split_whitespace().next(),
                Some("NOTE" | "STYLE" | "REGION" | "WEBVTT")
            )
        {
            continue;
        }
        // A cue starts with an optional identifier, then its timing line.
        for header in text_lines(block).take(2) {
            begin += header.len();
            if header.contains("-->") {
                let len = text[begin..end].trim_end().len();
                if len > 0 {
                    cues.push(begin..begin + len);
                }
                break;
            }
        }
    }
    cues
}

// ---------------------------------------------------------------------------
// Packages: docx and epub
// ---------------------------------------------------------------------------

fn xml_error(section: &str, error: roxmltree::Error) -> DocumentError {
    let pos = error.pos();
    DocumentError::Package(format!(
        "{section}异常（第 {} 行，第 {} 列），请重新导出。",
        pos.row, pos.col
    ))
}

fn open_archive(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, DocumentError> {
    ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| DocumentError::Package("压缩包损坏或格式有误，请重新导出文档。".into()))
}

#[cfg(test)]
fn read_package_entry(bytes: &[u8], name: &str) -> Result<String, DocumentError> {
    let mut archive = open_archive(bytes)?;
    read_archive_entry(&mut archive, name)
}

fn read_archive_entry(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    name: &str,
) -> Result<String, DocumentError> {
    read_archive_entry_limited(archive, name, XML_LIMIT)
}

fn read_archive_entry_limited(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    name: &str,
    limit: u64,
) -> Result<String, DocumentError> {
    let entry = archive
        .by_name(name)
        .map_err(|_| DocumentError::Package("缺少文档组件，请重新导出文档。".into()))?;
    let declared = entry.size();
    if declared > limit {
        return Err(DocumentError::Package("这个文件太大了".to_string()));
    }
    let mut bytes = Vec::new();
    entry
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DocumentError::Package("无法读取文档内容，请检查文件是否损坏。".into()))?;
    if bytes.len() as u64 > limit {
        return Err(DocumentError::Package("这个文件太大了".to_string()));
    }
    if bytes.len() as u64 != declared {
        return Err(DocumentError::Package("文档组件长度异常。".into()));
    }
    String::from_utf8(bytes)
        .map_err(|_| DocumentError::Package("无法读取文档内容，请检查文件是否损坏。".into()))
}

/// The XHTML files in reading order, as named inside the package.
fn epub_text_files_from_archive(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
) -> Result<Vec<String>, DocumentError> {
    let container = read_archive_entry(archive, "META-INF/container.xml")?;
    let container = Xml::parse(&container).map_err(|error| xml_error("EPUB 结构", error))?;
    let rootfile = container
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "rootfile")
        .and_then(|node| node.attribute("full-path"))
        .and_then(|path| resolve_epub_path("", path))
        .ok_or_else(|| DocumentError::Package("这个 EPUB 找不到正文".to_string()))?;
    let base = rootfile.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let package = read_archive_entry(archive, &rootfile)?;
    let package = Xml::parse(&package).map_err(|error| xml_error("EPUB 结构", error))?;
    let mut manifest = std::collections::HashMap::new();
    for item in package
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "item")
    {
        let id = item.attribute("id").unwrap_or_default().to_string();
        let href = item.attribute("href").unwrap_or_default().to_string();
        let kind = item.attribute("media-type").unwrap_or_default().to_string();
        manifest.insert(id, (href, kind));
    }
    let mut files = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for itemref in package
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "itemref")
    {
        let Some(idref) = itemref.attribute("idref") else {
            continue;
        };
        let Some((href, kind)) = manifest.get(idref) else {
            continue;
        };
        if !(kind.contains("html") || kind.contains("xml")) {
            continue;
        }
        let Some(resolved) = resolve_epub_path(base, href) else {
            continue;
        };
        if seen.insert(resolved.clone()) {
            files.push(resolved);
        }
    }
    if files.is_empty() {
        return Err(DocumentError::Package(
            "这个 EPUB 找不到可翻译的正文".to_string(),
        ));
    }
    Ok(files)
}

fn resolve_epub_path(base: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next()?.trim();
    if href.is_empty() {
        return None;
    }
    let joined = if base.is_empty() || href.starts_with('/') {
        href.to_string()
    } else {
        format!("{base}/{href}")
    };
    let decoded = percent_decode(&joined);
    let mut parts = Vec::new();
    for segment in decoded.split('/') {
        match segment {
            "" | "." => continue,
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn apply_replacements(
    xml: &str,
    mut replacements: Vec<(std::ops::Range<usize>, String)>,
) -> String {
    replacements.sort_by_key(|(range, _)| range.start);
    let mut output = String::with_capacity(xml.len());
    let mut cursor = 0;
    for (range, value) in replacements {
        if range.start < cursor || range.end > xml.len() {
            continue;
        }
        output.push_str(&xml[cursor..range.start]);
        output.push_str(&value);
        cursor = range.end;
    }
    output.push_str(&xml[cursor..]);
    output
}

fn escape_xml(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            // Strip illegal XML 1.0 control characters so saved DOCX/EPUB stays well-formed.
            '\u{0}'..='\u{8}'
            | '\u{b}'
            | '\u{c}'
            | '\u{e}'..='\u{1f}'
            | '\u{fffe}'
            | '\u{ffff}' => {}
            _ => output.push(ch),
        }
    }
    output
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            output.push(byte);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&output).to_string()
}

fn rewrite_package_many(
    bytes: &[u8],
    changed: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, DocumentError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| DocumentError::Package("压缩包损坏或格式有误，请重新导出文档。".into()))?;
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let mut written = std::collections::HashSet::new();
    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|_| DocumentError::Io("无法生成译文文件，请检查文档并重试。".into()))?;
        let name = file
            .name()
            .map_err(|_| DocumentError::Package("无法读取文档组件名称，请重新导出文档。".into()))?
            .into_owned();
        if let Some((_, content)) = changed.iter().find(|(changed, _)| *changed == name) {
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer
                .start_file(&name, options)
                .map_err(|_| DocumentError::Io("无法生成译文文件，请检查文档并重试。".into()))?;
            writer
                .write_all(content)
                .map_err(|_| DocumentError::Io("无法生成译文文件，请检查文档并重试。".into()))?;
            written.insert(name);
        } else {
            writer
                .raw_copy_file(file)
                .map_err(|_| DocumentError::Io("无法生成译文文件，请检查文档并重试。".into()))?;
        }
    }
    // A translation can be saved before the package is read; never silently drop a file.
    for (name, content) in changed {
        if written.contains(name) {
            continue;
        }
        writer
            .start_file(name, SimpleFileOptions::default())
            .map_err(|_| DocumentError::Io("无法生成译文文件，请检查文档并重试。".into()))?;
        writer
            .write_all(content)
            .map_err(|_| DocumentError::Io("无法生成译文文件，请检查文档并重试。".into()))?;
    }
    let cursor = writer
        .finish()
        .map_err(|_| DocumentError::Io("无法生成译文文件，请检查文档并重试。".into()))?;
    Ok(cursor.into_inner())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[test]
    fn empty_text_and_missing_subtitles_have_specific_guidance() {
        let dir = tempfile::tempdir().unwrap();
        for ext in ["txt", "md", "srt", "vtt"] {
            let file = dir.path().join(format!("empty.{ext}"));
            std::fs::write(&file, "").unwrap();
            let message = Document::open(&file).err().unwrap().to_string();
            assert!(!message.contains("扫描件"));
            assert_eq!(message.contains("时间码"), matches!(ext, "srt" | "vtt"));
        }
    }

    #[test]
    fn file_errors_offer_recovery_without_system_paths() {
        let zip = read_package_entry(b"bad", "word/document.xml").unwrap_err();
        assert!(zip.to_string().contains("压缩包损坏"));
        let xml = xml_error("EPUB 正文", Xml::parse("<bad").unwrap_err());
        assert!(xml.to_string().contains("EPUB 正文异常（第 1 行"));
        let file = tempfile::NamedTempFile::new().unwrap();
        let save = write_file(&file.path().join("copy.txt"), b"text").unwrap_err();
        assert_eq!(save.to_string(), "找不到保存目录，请重新选择文件夹。");
    }

    use super::*;

    fn word_document(xml: &str) -> Document {
        Document::from_bytes(Format::Docx, package(&[("word/document.xml", xml)])).unwrap()
    }

    fn word_xml(bytes: &[u8]) -> String {
        read_package_entry(bytes, "word/document.xml").unwrap()
    }

    fn package(files: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for &(name, content) in files {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn ebook(chapter: &str) -> Vec<u8> {
        package(&[
            ("mimetype", "application/epub+zip"),
            (
                "META-INF/container.xml",
                r#"<container><rootfile full-path="book.opf"/></container>"#,
            ),
            (
                "book.opf",
                r#"<package><manifest><item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="chapter"/></spine></package>"#,
            ),
            ("chapter.xhtml", chapter),
            ("cover.svg", "<svg/>"),
        ])
    }

    fn translate(doc: &Document, pairs: &[(&str, &str)]) -> Translations {
        let mut results = doc.translations();
        let mut input = doc.translation_segments().peekable();
        for &(source, translated) in pairs {
            let (index, text) = input.next().expect("expected another editable segment");
            assert_eq!(text, source);
            let finished = results.push(doc, index, translated.to_string());
            assert_eq!(
                finished,
                input.peek().is_none_or(|&(next, _)| next != index)
            );
        }
        assert_eq!(input.next(), None);
        results
    }

    #[test]
    fn inline_links_follow_the_translated_label_in_both_package_formats() {
        let docx = r#"<w:document xmlns:w="w" xmlns:r="r"><w:body><w:p><w:r><w:t xml:space="preserve">Please read </w:t></w:r><w:hyperlink r:id="rId7"><w:r><w:rPr><w:b/></w:rPr><w:t>the guide</w:t></w:r></w:hyperlink><w:r><w:t xml:space="preserve"> before Friday.</w:t></w:r></w:p></w:body></w:document>"#;
        let xhtml = r#"<html><body><p>Please read <a href="guide.xhtml?x=1&amp;y=2">the guide</a> before Friday.</p></body></html>"#;
        let relationship = r#"<Relationship Id="rId7" Target="https://example.org/guide"/>"#;
        for (format, bytes, name, original) in [
            (
                Format::Docx,
                package(&[
                    ("word/document.xml", docx),
                    ("word/_rels/document.xml.rels", relationship),
                ]),
                "word/document.xml",
                docx,
            ),
            (Format::Epub, ebook(xhtml), "chapter.xhtml", xhtml),
        ] {
            let doc = Document::from_bytes(format, bytes).unwrap();
            assert_eq!(doc.blocks.len(), 1);
            let results = translate(
                &doc,
                &[
                    (
                        "Please read the guide before Friday.",
                        "请在周五前阅读指南。",
                    ),
                    ("Please read", "请阅读"),
                    ("the guide", "指南"),
                    ("before Friday.", "周五之前。"),
                ],
            );
            assert_eq!(results.get(0), Some("请在周五前阅读指南。"));
            let output = doc.render_translations(&results).unwrap();
            let xml = read_package_entry(&output, name).unwrap();
            assert_eq!(
                xml,
                original
                    .replace("Please read ", "请在周五前阅读")
                    .replace("the guide", "指南")
                    .replace(" before Friday.", "。")
            );
            let parsed = Xml::parse(&xml).unwrap();
            let link = parsed
                .descendants()
                .find(|n| matches!(n.tag_name().name(), "hyperlink" | "a"))
                .unwrap();
            assert_eq!(
                link.descendants()
                    .filter(roxmltree::Node::is_text)
                    .filter_map(|n| n.text())
                    .collect::<String>(),
                "指南"
            );
            if format == Format::Docx {
                assert_eq!(
                    read_package_entry(&output, "word/_rels/document.xml.rels").unwrap(),
                    relationship
                );
            } else {
                assert_eq!(read_package_entry(&output, "cover.svg").unwrap(), "<svg/>");
            }
            let reopened = Document::from_bytes(format, output).unwrap();
            assert_eq!(reopened.blocks[0].text, "请在周五前阅读指南。");
        }
    }

    #[test]
    fn word_adds_preserved_spaces_when_translating_to_english() {
        let xml = r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>请阅读</w:t></w:r><w:hyperlink><w:r><w:t>指南</w:t></w:r></w:hyperlink><w:r><w:t xml:space="default">了解详情。</w:t></w:r></w:p></w:body></w:document>"#;
        let doc = word_document(xml);
        let results = translate(
            &doc,
            &[
                ("请阅读指南了解详情。", "Read the guide for details."),
                ("请阅读", "Read"),
                ("指南", "the guide"),
                ("了解详情。", "For details."),
            ],
        );
        let output = word_xml(&doc.render_translations(&results).unwrap());
        assert!(output.contains(r#"<w:t xml:space="preserve">Read </w:t>"#));
        assert!(output.contains(r#"<w:t xml:space="preserve"> for details.</w:t>"#));
        assert_eq!(
            word_document(&output).blocks[0].text,
            "Read the guide for details."
        );
    }

    #[test]
    fn adjacent_chinese_runs_separate_english_words_outside_links() {
        let docx = r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>请阅读</w:t></w:r><w:hyperlink><w:r><w:t>指南</w:t></w:r></w:hyperlink></w:p><w:p><w:hyperlink><w:r><w:t>指南</w:t></w:r></w:hyperlink><w:r><w:t>已发布</w:t></w:r></w:p></w:body></w:document>"#;
        let xhtml = r#"<html><body><p>请阅读<a href="guide">指南</a></p><p><a href="guide">指南</a>已发布</p></body></html>"#;
        for doc in [
            word_document(docx),
            Document::from_bytes(Format::Epub, ebook(xhtml)).unwrap(),
        ] {
            let values = translate(
                &doc,
                &[
                    ("请阅读", " Read "),
                    ("指南", "the guide"),
                    ("指南", "The guide"),
                    ("已发布", "is available."),
                ],
            );
            assert_eq!(values.get(0), Some("Read the guide"));
            assert_eq!(values.get(1), Some("The guide is available."));
            let bytes = doc.render_translations(&values).unwrap();
            if doc.format == Format::Docx {
                let xml = word_xml(&bytes);
                assert!(xml.contains(r#"<w:t xml:space="preserve">Read </w:t>"#));
                assert!(xml.contains(r#"<w:t xml:space="preserve"> is available.</w:t>"#));
            } else {
                let xml = read_package_entry(&bytes, "chapter.xhtml").unwrap();
                assert!(xml.contains(r#"Read <a href="guide">the guide</a>"#));
                assert!(xml.contains(r#"<a href="guide">The guide</a> is available."#));
            }
            let saved = Document::from_bytes(doc.format, bytes).unwrap();
            assert_eq!(saved.blocks[0].text, "Read the guide");
            assert_eq!(saved.blocks[1].text, "The guide is available.");
        }
    }

    #[test]
    fn epub_replaces_coalesced_cdata_once_and_preserves_literal_addresses() {
        let input = r#"<html><body><p>One <![CDATA[& two]]> more.</p><p>See <a href="https://example.org">https://example.org</a> now.</p></body></html>"#;
        let doc = Document::from_bytes(Format::Epub, ebook(input)).unwrap();
        let results = translate(
            &doc,
            &[
                ("One & two more.", "壹 & 贰。"),
                ("See", "查看"),
                ("now.", "即可。"),
            ],
        );
        let output =
            read_package_entry(&doc.render_translations(&results).unwrap(), "chapter.xhtml")
                .unwrap();
        assert_eq!(
            output,
            input
                .replace("One <![CDATA[& two]]> more.", "壹 &amp; 贰。")
                .replace("See", "查看")
                .replace("now.", "即可。")
        );
    }

    #[test]
    fn saving_mixed_line_endings_preserves_bom_and_unedited_markdown() {
        let input = "\u{feff}# Title\r\n\r\n> Hello\r\n> World\n> Again\r\n";
        let doc = Document::from_bytes(Format::Markdown, input.as_bytes().to_vec()).unwrap();
        assert_eq!(doc.render(&[]).unwrap(), input.as_bytes());
        let results = translate(
            &doc,
            &[
                ("Title", "标题"),
                ("Hello", "你好"),
                ("World", "世界"),
                ("Again", "再见"),
            ],
        );
        assert_eq!(
            doc.render_translations(&results).unwrap(),
            "\u{feff}# 标题\r\n\r\n> 你好\r\n> 世界\n> 再见\r\n".as_bytes()
        );
    }

    #[test]
    fn overly_nested_xml_returns_a_recoverable_error() {
        let input = format!(
            "<html><body>{}<p>Hello</p>{}</body></html>",
            "<div>".repeat(128),
            "</div>".repeat(128)
        );
        let error = Document::from_bytes(Format::Epub, ebook(&input))
            .err()
            .unwrap();
        assert!(error.to_string().contains("嵌套过深"));
    }

    #[test]
    fn incomplete_or_ambiguous_formatting_preserves_readable_links() {
        let xml =
            r#"<html><body><p>Read <a href="book">guide</a> today.</p><p>Next.</p></body></html>"#;
        let bytes = ebook(xml);
        let doc = Document::from_bytes(Format::Epub, bytes.clone()).unwrap();
        let mut results = doc.translations();
        assert!(!results.push(&doc, 0, "guide and guide".into()));
        assert!(!results.push(&doc, 0, "Voir".into()));
        assert!(!results.push(&doc, 0, "guide".into()));
        assert_eq!(results.get(0), None);
        assert_eq!(doc.render_translations(&results).unwrap(), bytes);
        assert!(results.push(&doc, 0, "aujourd’hui.".into()));
        assert!(!results.push(&doc, 0, "late answer".into()));
        let copy = doc.render_translations(&results).unwrap();
        assert_eq!(
            read_package_entry(&copy, "chapter.xhtml").unwrap(),
            xml.replace("Read ", "Voir ")
                .replace(" today.", " aujourd’hui.")
        );
    }

    #[test]
    fn docx_tabs_breaks_tracked_changes_and_styles_stay_in_place() {
        let xml = r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Enter</w:t><w:tab/><w:t>date</w:t><w:br/></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">Name </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>required</w:t></w:r><w:del><w:r><w:t>private</w:t></w:r></w:del><w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r></w:p></w:body></w:document>"#;
        let doc = word_document(xml);
        assert_eq!(doc.blocks[0].text, "Enter\tdate\nName required");
        let results = translate(
            &doc,
            &[
                ("Enter", "输入"),
                ("date", "日期"),
                ("Name", "姓名"),
                ("required", "必填 <&>\u{0}\u{ffff}"),
            ],
        );
        let copy = word_xml(&doc.render_translations(&results).unwrap());
        assert_eq!(
            copy,
            xml.replace("Enter", "输入")
                .replace("date", "日期")
                .replace("Name", "姓名")
                .replace("required", "必填 &lt;&amp;&gt;")
        );
        Xml::parse(&copy).unwrap();
    }

    #[test]
    fn nested_epub_blocks_skip_code_scripts_and_protected_text() {
        let xml = r#"<html><head><title>Book</title></head><body><blockquote><p>Read <code>api_key</code> first.</p><p><em>Bold</em><br/>Then <span translate="no">RiboTran</span>.</p></blockquote><script>let s = "hello"</script><p hidden="hidden">secret</p><p title="&hellip;">The end</p></body></html>"#;
        let doc = Document::from_bytes(Format::Epub, ebook(xml)).unwrap();
        assert_eq!(doc.blocks.len(), 3);
        assert_eq!(doc.blocks[1].text, "Bold\nThen RiboTran.");
        let results = translate(
            &doc,
            &[
                ("Read", "Lire"),
                ("first.", "d’abord."),
                ("Bold", "Gras"),
                ("Then", "Puis"),
                ("The end", "Fin & suite"),
            ],
        );
        let copy = read_package_entry(&doc.render_translations(&results).unwrap(), "chapter.xhtml")
            .unwrap();
        assert_eq!(
            copy,
            xml.replace("Read", "Lire")
                .replace("first.", "d’abord.")
                .replace("Bold", "Gras")
                .replace("Then", "Puis")
                .replace("The end", "Fin &amp; suite")
        );
    }

    #[test]
    fn markdown_excludes_hidden_and_untranslatable_html_from_requests_and_edits() {
        let input = concat!(
            "Start <SPAN title='1 > 0' TrAnSlAtE = \"NO\">private **bold** ",
            "<span>nested</span><i>nested italic</i> tail</span> finish.\r\n\r\n",
            "Read <abbr CLASS='label notranslate tag'>raw <kbd>key</kbd></abbr> now.\r\n\r\n",
            "Show <mark hidden>secret\r\n[link](guide) and notes</MARK> here.\r\n\r\n",
            "Open <b translate=no>term <i>inside</i> end</b> first.\r\n\r\n",
            "Next <span hidden=\"until-found\"><script>let tag = '</span>';</script>never</span> please.",
        );
        let doc = Document::from_bytes(Format::Markdown, input.as_bytes().to_vec()).unwrap();
        let pairs = [
            ("Start", "开头"),
            ("finish.", "结尾。"),
            ("Read", "阅读"),
            ("now.", "现在。"),
            ("Show", "显示"),
            ("here.", "这里。"),
            ("Open", "打开"),
            ("first.", "优先。"),
            ("Next", "下一个"),
            ("please.", "请。"),
        ];
        let results = translate(&doc, &pairs);
        let expected = pairs
            .iter()
            .fold(input.to_owned(), |text, (from, to)| text.replace(from, to));
        assert_eq!(
            doc.render_translations(&results).unwrap(),
            expected.as_bytes()
        );
    }

    #[test]
    fn markdown_html_exclusions_respect_real_attributes_and_empty_tags() {
        let input = concat!(
            "Before <span title='hidden translate=no' data-hidden>visible</span> ",
            "<b data-translate='no' class=\"notranslated\">also visible</b> ",
            "<span translate=yes>translate me</span> ",
            "<br hidden>after break <img translate=no src='a.png'>after image ",
            "<span hidden />after empty <!-- <b hidden> -->after comment.\n\n",
            "Keep <code>raw <i>inner</i> end</code> moving.",
        );
        let doc = Document::from_bytes(Format::Markdown, input.as_bytes().to_vec()).unwrap();
        let texts: Vec<_> = doc.translation_segments().map(|(_, text)| text).collect();
        assert_eq!(
            texts,
            [
                "Before",
                "visible",
                "also visible",
                "translate me",
                "after break",
                "after image",
                "after empty",
                "after comment.",
                "Keep",
                "moving."
            ]
        );
    }

    #[test]
    fn markdown_html_exclusions_span_lines_and_markdown_blocks() {
        let input = concat!(
            "Begin <span\n title='notice'\n translate='n&#111;'>private\ncontinuation</span> end.\n\n",
            "<div hidden>\n\n## Internal heading\n\n",
            "<div>inner</div>\n\n- secret text\n\n</div>\n\n",
            "Public section.\n",
        );
        let doc = Document::from_bytes(Format::Markdown, input.as_bytes().to_vec()).unwrap();
        let texts: Vec<_> = doc.translation_segments().map(|(_, text)| text).collect();
        assert_eq!(texts, ["Begin", "end.", "Public section."]);
    }

    #[test]
    fn markdown_keeps_link_targets_verbatim_code_references_and_table_syntax() {
        let input = concat!(
            "# [Read **carefully**](https://example.org/a_(b)?x=1&y=2 \"Title\") ###\r\n\r\n",
            "- [x] Use ``x = `a` `` and <code>api_key</code>.\r\n\r\n",
            "[See][ref] or <https://example.org>\r\n\r\n[ref]: https://example.org/private\r\n\r\n",
            "| Word |\r\n| --- |\r\n| Value |\r\n\r\n    let a = 1;\r\n",
        );
        let doc = Document::from_bytes(Format::Markdown, input.as_bytes().to_vec()).unwrap();
        let results = translate(
            &doc,
            &[
                ("Read", "阅读"),
                ("carefully", "仔细"),
                ("Use", "使用"),
                ("and", "和"),
                ("See", "参阅"),
                ("or", "或"),
                ("Word", "单词"),
                ("Value", "值|示例"),
            ],
        );
        let output = String::from_utf8(doc.render_translations(&results).unwrap()).unwrap();
        assert_eq!(
            output,
            input
                .replace("Read", "阅读")
                .replace("carefully", "仔细")
                .replace("Use", "使用")
                .replace(" and ", " 和 ")
                .replace("See", "参阅")
                .replace(" or ", " 或 ")
                .replace("Word", "单词")
                .replace("Value", "值\\|示例")
        );
    }

    #[test]
    fn markdown_numeric_prose_stays_out_of_ordered_lists() {
        let input = "Step one\n\nStep two\n\nValue";
        let doc = Document::from_bytes(Format::Markdown, input.as_bytes().to_vec()).unwrap();
        let results = translate(
            &doc,
            &[
                ("Step one", "1. Open"),
                ("Step two", "2) Close"),
                ("Value", "2.5 seconds"),
            ],
        );
        assert_eq!(
            doc.render_translations(&results).unwrap(),
            b"1\\. Open\n\n2\\) Close\n\n2.5 seconds"
        );
    }

    #[test]
    fn vtt_keeps_cr_only_lines_and_cue_settings() {
        let input = "WEBVTT\r\rid\r00:01.000 --> 00:02.000 align:start\rHello\rWorld\r";
        let doc = Document::from_bytes(Format::Vtt, input.as_bytes().to_vec()).unwrap();
        assert_eq!(doc.cue_timing(0), Some(("00:01.000", "00:02.000")));
        let results = translate(&doc, &[("Hello", "你好"), ("World", "世界")]);
        assert_eq!(
            String::from_utf8(doc.render_translations(&results).unwrap()).unwrap(),
            input.replace("Hello", "你好").replace("World", "世界")
        );
    }

    #[test]
    fn subtitle_frames_keep_timestamps_voice_tags_and_original_line_endings() {
        for (format, header) in [
            (Format::Srt, "1\r\n00:00:01,000 --> 00:00:02,000\r\n"),
            (
                Format::Vtt,
                "WEBVTT\r\n\r\nid\r\n00:01.000 --> 00:02.000 align:start\r\n",
            ),
        ] {
            let text = format!("{header}<v Alice><i>Hello</i>\r\n{{\\an8}}World<00:01.500>!\r\n");
            let doc = Document::from_bytes(format, text.as_bytes().to_vec()).unwrap();
            let results = translate(
                &doc,
                &[("Hello", "你好 <小明>"), ("World", "世界\n\n& 大家")],
            );
            let output = String::from_utf8(doc.render_translations(&results).unwrap()).unwrap();
            assert_eq!(
                output,
                text.replace("Hello", "你好 &lt;小明&gt;")
                    .replace("World", "世界 &amp; 大家")
            );
            assert_eq!(doc.blocks.len(), 1);
        }
    }

    fn uploaded_docx(extra: &str) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        writer.start_file("word/document.xml", options).unwrap();
        writer.write_all(br#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
        writer.start_file(extra, options).unwrap();
        writer.write_all(b"unchanged").unwrap();
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn uploaded_docx_round_trips_without_using_a_filesystem_path() {
        let extra = "word/media/photo.png";
        let doc = Document::from_bytes(Format::Docx, uploaded_docx(extra)).unwrap();
        assert_eq!(doc.blocks[0].text, "Hello");
        let bytes = doc.render(&[Some("你好 & 早安".into())]).unwrap();
        assert_eq!(read_package_entry(&bytes, extra).unwrap(), "unchanged");
        let copy = Document::from_bytes(Format::Docx, bytes).unwrap();
        assert_eq!(copy.blocks[0].text, "你好 & 早安");
    }

    #[test]
    fn uploaded_documents_reject_oversized_files_and_escaping_zip_paths() {
        assert!(matches!(
            Document::from_bytes(Format::Text, vec![b'a'; 8 * 1024 * 1024 + 1]),
            Err(DocumentError::Unsupported(_))
        ));
        for path in [
            "../outside",
            "word/../../outside",
            "/outside",
            r"\outside",
            r"C:\outside",
        ] {
            assert!(matches!(
                Document::from_bytes(Format::Docx, uploaded_docx(path)),
                Err(DocumentError::Package(_))
            ));
        }
    }

    fn translations(blocks: &[Block], value: &str) -> Vec<Option<String>> {
        blocks
            .iter()
            .map(|block| block.translatable().then(|| value.to_string()))
            .collect()
    }

    #[test]
    fn opening_a_directory_suggests_selecting_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let error = Document::open(dir.path()).err().unwrap();
        assert_eq!(error.to_string(), "请选择文件，当前选中的是文件夹。");
    }

    #[test]
    fn missing_file_suggests_choosing_another() {
        let dir = tempfile::tempdir().unwrap();
        let error = Document::open(&dir.path().join("missing.txt"))
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "找不到文件，请重新选择。");
    }

    #[test]
    fn save_protects_the_source_and_replaces_only_the_destination() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.txt");
        let alias = dir.path().join("alias.txt");
        let out = dir.path().join("copy.txt");
        std::fs::write(&source, "original").unwrap();
        std::fs::hard_link(&source, &alias).unwrap();
        let doc = Document::open(&source).unwrap();
        let translated = translations(&doc.blocks, "译文");
        assert_eq!(
            doc.save(&translated, &source).unwrap_err().to_string(),
            "请选择其他文件名，保留源文件"
        );
        assert!(doc.save(&translated, &alias).is_err());
        std::fs::write(&out, "older").unwrap();
        doc.save(&translated, &out).unwrap();
        assert_eq!(std::fs::read_to_string(out).unwrap().trim(), "译文");
        assert_eq!(std::fs::read_to_string(source).unwrap(), "original");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn blank_lines_separate_text_paragraphs() {
        let doc = Document::from_bytes(
            Format::Text,
            b"first\nline\n\nsecond\r\n\r\n\r\nthird".to_vec(),
        )
        .unwrap();
        let texts: Vec<_> = doc.translation_segments().map(|(_, text)| text).collect();
        assert_eq!(texts, vec!["first\nline", "second", "third"]);
    }

    #[test]
    fn text_file_preserves_layout_for_partial_and_full_saves() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("outline.txt");
        let copy = dir.path().join("copy.txt");
        let input = "\u{feff}\r\n  First  \r\n\tsecond line\t\r\n \t\r\n\r\n   Last   ";
        std::fs::write(&source, input).unwrap();
        let doc = Document::open(&source).unwrap();
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(doc.render(&[]).unwrap(), input.as_bytes());
        doc.save(&[Some("首先\n第二行".into())], &copy).unwrap();
        let partial = input
            .replace("First", "首先")
            .replace("second line", "第二行");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), partial);
        doc.save(&[Some("首先\n第二行".into()), Some("末尾".into())], &copy)
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(copy).unwrap(),
            partial.replace("Last", "末尾")
        );
        assert_eq!(std::fs::read_to_string(source).unwrap(), input);
    }

    #[test]
    fn long_text_split_keeps_each_original_line_separator() {
        let first = "一段文字".repeat(800);
        let raw = format!("\t{first} \r\n  Keep this line.\n\tFinish.\r\n");
        let doc = Document::from_bytes(Format::Text, raw.as_bytes().to_owned()).unwrap();
        assert_eq!(doc.blocks.len(), 3);
        let output = doc
            .render(&[Some("Start".into()), None, Some("结束。".into())])
            .unwrap();
        assert_eq!(
            output,
            "\tStart \r\n  Keep this line.\n\t结束。\r\n".as_bytes()
        );
        let simple = Document::from_bytes(Format::Text, b"Hello".to_vec()).unwrap();
        assert_eq!(simple.render(&[Some("Hi".into())]).unwrap(), b"Hi\n");
    }

    #[test]
    fn markdown_only_translates_the_heading_text() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("test.markdown");
        let copy = dir.path().join("translated.md");
        let input =
            "  ##\t River walk  ###\r\n### #42\r\n\r\n```rs\r\nlet x = 42;\r\n```\r\n\r\nLast";
        std::fs::write(&source, input).unwrap();
        let doc = Document::open(&source).unwrap();
        assert_eq!(doc.blocks[0].text, "River walk");
        assert_eq!(doc.blocks[1].text, "#42");
        doc.save(
            &[Some("河边漫步".into()), None, Some("changed!".into())],
            &copy,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(copy).unwrap(),
            input.replace("River walk", "河边漫步")
        );
    }

    #[test]
    fn markdown_keeps_fences_out_of_translation() {
        let blocks = markup::markdown("# Title\n\nHello\n\n```\nlet a = 1;\n```\n\nEnd")
            .unwrap()
            .blocks;
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0].kind, BlockKind::Heading(1));
        assert_eq!(blocks[2].kind, BlockKind::Code);
        assert!(!blocks[2].translatable());
        assert_eq!(blocks[3].text, "End");
    }

    #[test]
    fn markdown_fences_match_the_marker_and_length_even_after_a_bom() {
        for marker in ["````", "~~~~"] {
            let code = format!(
                "{marker}md\n{}\nexample\n{marker}more\nsecret\n{marker}",
                &marker[..3]
            );
            let bytes = format!("\u{feff}{code}\n\nEnd");
            let blocks = markup::markdown(&decode_text(bytes.as_bytes()))
                .unwrap()
                .blocks;
            assert_eq!(blocks.len(), 2);
            assert_eq!(blocks[0].kind, BlockKind::Code);
            assert_eq!(blocks[0].text, code);
            assert_eq!(blocks[1].text, "End");
        }
    }

    #[test]
    fn subtitles_only_replace_the_cue_text() {
        let dir = tempfile::tempdir().unwrap();
        let header = "WEBVTT - captions\r\n\r\nSTYLE\r\n::cue { color: white }\r\n\r\nNOTE comment\r\nmore notes\r\n\r\n";
        for (ext, original) in [
            (
                "vtt",
                format!("{header}intro\r\n00:01.000 --> 00:02.000 align:start\r\nNOTEBOOK\r\n"),
            ),
            (
                "srt",
                "42\r\n00:00:01,000 --> 00:00:02,000\r\nNOTEBOOK\r\n".to_string(),
            ),
        ] {
            let path = dir.path().join(format!("subtitles.{ext}"));
            let out = dir.path().join(format!("out.{ext}"));
            std::fs::write(&path, &original).unwrap();
            let doc = Document::open(&path).unwrap();
            assert_eq!(doc.blocks.len(), 1);
            assert_eq!(doc.blocks[0].text, "NOTEBOOK");
            assert_eq!(
                doc.cue_timing(0),
                Some(if ext == "srt" {
                    ("00:00:01,000", "00:00:02,000")
                } else {
                    ("00:01.000", "00:02.000")
                })
            );
            assert_eq!(doc.cue_timing(1), None);
            doc.save(&[Some("笔记本".into())], &out).unwrap();
            assert_eq!(
                std::fs::read_to_string(out).unwrap(),
                original.replace("NOTEBOOK", "笔记本")
            );
        }
    }

    #[test]
    fn subtitles_keep_their_timing() {
        let text =
            "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n2\n00:00:03,000 --> 00:00:04,000\nWorld";
        let cues = parse_subtitles(text, false);
        assert_eq!(cues.len(), 2);
        assert_eq!(&text[cues[0].clone()], "Hello");
        assert_eq!(&text[cues[1].clone()], "World");
    }

    #[test]
    fn a_srt_copy_is_written_with_the_new_text_and_the_old_timing() {
        let dir = std::env::temp_dir().join(format!("ribotran-srt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.srt");
        std::fs::write(&path, "1\n00:00:01,000 --> 00:00:02,000\nHello\n").unwrap();
        let document = Document::open(&path).unwrap();
        let out = dir.join("out.srt");
        document
            .save(&translations(&document.blocks, "你好"), &out)
            .unwrap();
        let written = std::fs::read_to_string(out).unwrap();
        assert!(written.contains("00:00:01,000 --> 00:00:02,000"));
        assert!(written.contains("你好"));
        assert!(!written.contains("Hello"));

        let bi_out = dir.join("out.bilingual.srt");
        let bi_tr = document
            .whole_blocks(&translations(&document.blocks, "你好"))
            .unwrap();
        document.save_bilingual(&bi_tr, &bi_out).unwrap();
        let bi_written = std::fs::read_to_string(bi_out).unwrap();
        assert_eq!(
            bi_written,
            "1\n00:00:01,000 --> 00:00:02,000\nHello\n你好\n"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn markdown_bilingual_export_pairs_prose_and_keeps_code_verbatim() {
        let md = "# Title\n\nHello world.\n\n```rust\nlet x = 1;\n```\n";
        let doc = Document::from_bytes(Format::Markdown, md.as_bytes().to_vec()).unwrap();
        let mut tr = doc.translations();
        for (i, text) in doc.translation_segments() {
            let translated = if text == "Title" {
                "标题"
            } else {
                "你好世界。"
            };
            tr.push(&doc, i, translated.to_string());
        }
        let rendered = String::from_utf8(doc.render_bilingual(&tr).unwrap()).unwrap();
        assert!(rendered.contains("Title\n\n标题"), "{rendered}");
        assert!(
            rendered.contains("Hello world.\n\n你好世界。"),
            "{rendered}"
        );
        assert_eq!(rendered.matches("let x = 1;").count(), 1, "{rendered}");
    }

    #[test]
    fn docx_round_trip_preserves_entries_with_unicode_names() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.docx");
        let copy = dir.path().join("copy.docx");
        let xml = r#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#;
        let mut writer = ZipWriter::new(std::fs::File::create(&source).unwrap());
        for (name, content) in [("word/document.xml", xml), ("word/media/图.svg", "<svg/>")] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();

        let doc = Document::open(&source).unwrap();
        doc.save(&[Some("你好".into())], &copy).unwrap();
        assert_eq!(Document::open(&copy).unwrap().blocks[0].text, "你好");
        let bytes = std::fs::read(copy).unwrap();
        assert_eq!(
            read_package_entry(&bytes, "word/media/图.svg").unwrap(),
            "<svg/>"
        );
    }

    #[test]
    fn docx_paragraphs_are_read_in_order() {
        let xml = r#"<?xml version="1.0"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p>
                <w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>world</w:t></w:r></w:p>
              </w:body>
            </w:document>"#;
        let blocks = word_document(xml).blocks;
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, BlockKind::Heading(1));
        assert_eq!(blocks[1].text, "Hello world");
    }

    #[test]
    fn a_docx_paragraph_keeps_its_runs_and_takes_the_translation_once() {
        let xml = r#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>world</w:t></w:r></w:p></w:body></w:document>"#;
        let rewritten = word_xml(
            &word_document(xml)
                .render(&[Some("你好世界".to_string())])
                .unwrap(),
        );
        assert!(rewritten.contains("<w:t>你好世界</w:t>"));
        assert_eq!(rewritten.matches("<w:r>").count(), 2);
    }

    #[test]
    fn docx_preserves_fields_and_only_translates_visible_paragraphs() {
        let xml = r#"<w:document xmlns:w="x"><w:body>
            <w:p><w:r><w:instrText> PAGE </w:instrText></w:r></w:p>
            <w:p><w:r><w:instrText> REF bookmark </w:instrText></w:r><w:r><w:t>Hello</w:t></w:r></w:p>
            <w:p><w:r><w:t>World</w:t></w:r></w:p>
        </w:body></w:document>"#;
        let blocks = word_document(xml).blocks;
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "Hello");
        let saved = word_xml(
            &word_document(xml)
                .render(&[Some("你好 & 欢迎".into()), None])
                .unwrap(),
        );
        assert_eq!(saved, xml.replace("Hello", "你好 &amp; 欢迎"));
    }

    #[test]
    fn entities_are_escaped_when_written_into_xml() {
        assert_eq!(escape_xml("a < b & c"), "a &lt; b &amp; c");
        assert_eq!(escape_xml("a\u{0000}\u{000b}\tb\nc"), "a\tb\nc");
    }

    #[test]
    fn epub_paths_normalize_relative_segments_and_reject_traversal() {
        assert_eq!(
            resolve_epub_path("OEBPS", "./Text/ch1.xhtml#sec1").as_deref(),
            Some("OEBPS/Text/ch1.xhtml")
        );
        assert_eq!(
            resolve_epub_path("OEBPS/opf", "../Text/ch%201.xhtml?v=1").as_deref(),
            Some("OEBPS/Text/ch 1.xhtml")
        );
        assert_eq!(resolve_epub_path("OEBPS", "../../etc/passwd"), None);
        assert_eq!(resolve_epub_path("", "../escape.xhtml"), None);
    }

    #[test]
    fn bare_filename_resolves_parent_to_current_directory() {
        assert_eq!(parent_dir(Path::new("out.txt")), Path::new("."));
        assert_eq!(parent_dir(Path::new("/tmp/out.txt")), Path::new("/tmp"));
    }

    #[test]
    fn epub_round_trip_handles_partial_translations_and_deduplicates_fragments() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("book.epub");
        let copy = dir.path().join("book.zh.epub");
        let container = r#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#;
        let opf = r#"<?xml version="1.0"?><package><manifest>
            <item id="c1" href="./ch1.xhtml#top" media-type="application/xhtml+xml"/>
            <item id="c2" href="ch1.xhtml#bottom" media-type="application/xhtml+xml"/>
        </manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#;
        let xhtml = r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>First</p><p>Second</p></body></html>"#;

        let mut writer = ZipWriter::new(std::fs::File::create(&source).unwrap());
        for (name, content) in [
            ("mimetype", "application/epub+zip"),
            ("META-INF/container.xml", container),
            ("OEBPS/content.opf", opf),
            ("OEBPS/ch1.xhtml", xhtml),
        ] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();

        let doc = Document::open(&source).unwrap();
        assert_eq!(doc.blocks.len(), 2);
        // Fewer translation slots than blocks must not panic.
        doc.save(&[Some("第一段".into())], &copy).unwrap();
        let reopened = Document::open(&copy).unwrap();
        assert_eq!(reopened.blocks[0].text, "第一段");
        assert_eq!(reopened.blocks[1].text, "Second");
    }

    #[test]
    fn archive_entry_enforces_actual_decompressed_size_limit() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            writer
                .start_file("word/document.xml", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&vec![b'a'; 1024]).unwrap();
            writer.finish().unwrap();
        }
        let bytes = cursor.into_inner();
        let mut archive = open_archive(&bytes).unwrap();
        let error = read_archive_entry_limited(&mut archive, "word/document.xml", 128).unwrap_err();
        assert!(error.to_string().contains("太大"));
    }

    #[test]
    fn malformed_pdf_returns_error_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("broken.pdf");
        std::fs::write(
            &pdf,
            b"%PDF-1.7\n1 0 obj\n<< /Length 999999 >>\nstream\nbad",
        )
        .unwrap();
        let error = Document::open(&pdf).err().unwrap();
        assert!(error.to_string().contains("PDF 读取失败"));
    }
}
