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
use roxmltree::{Document as Xml, Node};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

mod pdf;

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
    source: Source,
}

enum Source {
    Text,
    // Markup outside the numbered text spans never reaches a translator.
    Markup {
        original: String,
        cues: Vec<std::ops::Range<usize>>,
    },
    /// The original package, kept so the translated copy can keep everything the text
    /// does not touch.
    Package(Vec<u8>),
}

impl Document {
    /// The line directly preceding a parsed cue is its original time range.
    /// Leave settings (alignment, position) in the file, outside the preview.
    pub fn cue_timing(&self, index: usize) -> Option<(&str, &str)> {
        if !matches!(self.format, Format::Srt | Format::Vtt) {
            return None;
        }
        let Source::Markup { original, cues } = &self.source else {
            return None;
        };
        let header = original
            .get(..cues.get(index)?.start)?
            .lines()
            .next_back()?;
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
        let (blocks, source) = match format {
            Format::Text => (paragraphs(&decode_text(&bytes)), Source::Text),
            Format::Markdown => {
                let original = decode_text(&bytes);
                let (blocks, cues) = markdown_blocks(&original);
                (blocks, Source::Markup { original, cues })
            }
            Format::Srt | Format::Vtt => {
                let original = decode_text(&bytes);
                let cues = parse_subtitles(&original, format == Format::Vtt);
                let blocks = cues
                    .iter()
                    .map(|cue| Block {
                        kind: BlockKind::Cue,
                        text: original[cue.clone()].replace("\r\n", "\n"),
                    })
                    .collect();
                (blocks, Source::Markup { original, cues })
            }
            Format::Docx => {
                let text = package_text(&bytes, "word/document.xml")?;
                let blocks = docx_blocks(&text)?;
                (blocks, Source::Package(bytes))
            }
            Format::Epub => {
                let mut archive = open_archive(&bytes)?;
                let files = epub_text_files_from_archive(&mut archive)?;
                if supplied && files.len() > 512 {
                    return Err(DocumentError::Package(
                        "请拆分 EPUB 或检查重复章节。".into(),
                    ));
                }
                let mut blocks = Vec::new();
                for file in &files {
                    let text = read_archive_entry(&mut archive, file)?;
                    blocks.extend(epub_blocks(&text)?);
                }
                (blocks, Source::Package(bytes))
            }
            Format::Pdf => (
                std::panic::catch_unwind(|| pdf::blocks(&bytes))
                    .map_err(|_| {
                        DocumentError::Package("PDF 读取失败，请检查文件是否加密或损坏。".into())
                    })?
                    .map_err(|_| {
                        DocumentError::Package("PDF 读取失败，请检查文件是否加密或损坏。".into())
                    })?,
                Source::Text,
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
        Ok(Self {
            path: path.to_path_buf(),
            format,
            title,
            blocks,
            source,
        })
    }

    /// Write the translated copy next to `out`. Blocks without a translation keep their
    /// source text, so a partial result is still a complete document.
    pub fn save(&self, translations: &[Option<String>], out: &Path) -> Result<(), DocumentError> {
        if out == self.path
            || (out.exists()
                && self.path.exists()
                && same_file::is_same_file(&self.path, out).map_err(|_| {
                    DocumentError::Io("无法检查保存位置，请重新选择文件夹。".into())
                })?)
        {
            return Err(DocumentError::Io("请选择其他文件名，保留源文件".into()));
        }
        write_file(out, &self.render(translations)?)
    }

    /// Preserve the same structural markup for a file export and a headless reply.
    pub fn render(&self, translations: &[Option<String>]) -> Result<Vec<u8>, DocumentError> {
        let text = |index: usize| -> &str {
            translations
                .get(index)
                .and_then(|value| value.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(&self.blocks[index].text)
        };
        match (&self.source, self.format) {
            // A PDF's text is saved as Markdown: there is no writer here that could put
            // the translation back on the original page.
            (Source::Text, Format::Text | Format::Pdf) => {
                let body = self
                    .blocks
                    .iter()
                    .enumerate()
                    .map(|(index, block)| {
                        if block.translatable() {
                            text(index)
                        } else {
                            &block.text
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                Ok(format!("{}\n", body.trim_end()).into_bytes())
            }
            (Source::Markup { original, cues }, Format::Markdown | Format::Srt | Format::Vtt) => {
                // Keep heading delimiters, fences, cue timing, and untranslated passages.
                let mut body = String::with_capacity(original.len());
                let mut cursor = 0;
                for ((cue, translation), block) in cues.iter().zip(translations).zip(&self.blocks) {
                    if !block.translatable() {
                        continue;
                    }
                    let Some(value) = translation
                        .as_deref()
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                    else {
                        continue;
                    };
                    body.push_str(&original[cursor..cue.start]);
                    if matches!(block.kind, BlockKind::Heading(_)) {
                        body.push_str(&value.lines().collect::<Vec<_>>().join(" "));
                    } else if original[cue.clone()].contains("\r\n")
                        || original[..cue.start].ends_with("\r\n")
                    {
                        body.push_str(&value.replace("\r\n", "\n").replace('\n', "\r\n"));
                    } else {
                        body.push_str(value);
                    }
                    cursor = cue.end;
                }
                body.push_str(&original[cursor..]);
                Ok(body.into_bytes())
            }
            (Source::Package(bytes), Format::Docx) => {
                let xml = package_text(bytes, "word/document.xml")?;
                let blocks = self.translations_for_blocks(translations);
                let rewritten = rewrite_docx(&xml, &blocks)?;
                rewrite_package_many(
                    bytes,
                    &[("word/document.xml".to_string(), rewritten.into_bytes())],
                )
            }
            (Source::Package(bytes), Format::Epub) => {
                let mut archive = open_archive(bytes)?;
                let files = epub_text_files_from_archive(&mut archive)?;
                let mut remaining: Vec<Option<String>> = self
                    .blocks
                    .iter()
                    .enumerate()
                    .map(|(index, block)| {
                        if block.translatable() {
                            translations
                                .get(index)
                                .cloned()
                                .flatten()
                                .map(|value| value.trim().to_string())
                                .filter(|value| !value.is_empty())
                        } else {
                            None
                        }
                    })
                    .collect();
                let mut changed = Vec::new();
                for file in files {
                    let xml = read_archive_entry(&mut archive, &file)?;
                    let (rewritten, consumed) = rewrite_epub_file(&xml, &remaining)?;
                    remaining.drain(..consumed.min(remaining.len()));
                    changed.push((file, rewritten.into_bytes()));
                }
                rewrite_package_many(bytes, &changed)
            }
            _ => Err(DocumentError::Unsupported(
                "这个格式不能保存译文".to_string(),
            )),
        }
    }

    fn translations_for_blocks(&self, translations: &[Option<String>]) -> Vec<Option<String>> {
        self.blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                if !block.translatable() {
                    return None;
                }
                translations
                    .get(index)
                    .cloned()
                    .flatten()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            })
            .collect()
    }

    /// The filename the save dialog starts with: the source name, the target language's
    /// code, and the extension this format can actually write.
    pub fn suggested_name(&self, target_language: &str) -> String {
        let stem = self
            .path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("译文");
        let code = crate::language::Lang::from_name(target_language)
            .map(|lang| lang.code())
            .unwrap_or("translated");
        format!("{stem}.{code}.{}", self.format.output_extension())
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

/// Blank-line-separated paragraphs. A file without blank lines still becomes several
/// blocks when it is long enough for one request, so a wall of text can be translated.
fn paragraphs(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    for part in text.replace("\r\n", "\n").split("\n\n") {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if part.chars().count() > 3_000 {
            for line in part.split('\n') {
                let line = line.trim();
                if !line.is_empty() {
                    blocks.push(Block {
                        kind: BlockKind::Paragraph,
                        text: line.to_string(),
                    });
                }
            }
            continue;
        }
        blocks.push(Block {
            kind: BlockKind::Paragraph,
            text: part.to_string(),
        });
    }
    blocks
}

fn markdown_blocks(text: &str) -> (Vec<Block>, Vec<std::ops::Range<usize>>) {
    let mut spans = Vec::new();
    let mut fence = None;
    let mut start = 0;
    let mut offset = 0;
    // Keep original byte offsets, including CRLF, indentation and closing ATX markers.
    let mut push = |kind, from: usize, end: usize| {
        let raw = &text[from..end];
        let body = if kind == BlockKind::Code {
            raw.trim_end()
        } else {
            raw.trim()
        };
        if !body.is_empty() {
            let at = if kind == BlockKind::Code {
                from
            } else {
                from + raw.len() - raw.trim_start().len()
            };
            spans.push((
                Block {
                    kind,
                    text: body.replace("\r\n", "\n"),
                },
                at..at + body.len(),
            ));
        }
    };
    for raw in text.split_inclusive('\n') {
        let previous = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim_start();
        if let Some((marker, width)) = fence {
            let rest = trimmed.trim_start_matches(marker);
            if trimmed.len() - rest.len() >= width && rest.trim().is_empty() {
                push(BlockKind::Code, start, offset);
                start = offset;
                fence = None;
            }
            continue;
        }
        if let Some(marker @ ('`' | '~')) = trimmed.chars().next()
            && trimmed.len() - trimmed.trim_start_matches(marker).len() >= 3
        {
            push(BlockKind::Paragraph, start, previous);
            start = previous;
            fence = Some((
                marker,
                trimmed.len() - trimmed.trim_start_matches(marker).len(),
            ));
            continue;
        }
        if trimmed.is_empty() {
            push(BlockKind::Paragraph, start, previous);
            start = offset;
            continue;
        }
        let hashes = trimmed.len() - trimmed.trim_start_matches('#').len();
        if (1..=6).contains(&hashes)
            && (trimmed.len() == hashes || trimmed[hashes..].starts_with([' ', '\t']))
        {
            push(BlockKind::Paragraph, start, previous);
            let after = &trimmed[hashes..];
            let prefix = previous + line.len() - after.len();
            let without_hashes = after.trim_end().trim_end_matches('#');
            let title = if without_hashes.ends_with([' ', '\t']) {
                without_hashes
            } else {
                after
            };
            push(
                BlockKind::Heading(hashes as u8),
                prefix,
                prefix + title.len(),
            );
            start = offset;
        }
    }
    push(
        if fence.is_some() {
            BlockKind::Code
        } else {
            BlockKind::Paragraph
        },
        start,
        text.len(),
    );
    spans.into_iter().unzip()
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
    for line in text.split_inclusive('\n').chain([""]) {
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
        for header in block.split_inclusive('\n').take(2) {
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

fn package_text(bytes: &[u8], name: &str) -> Result<String, DocumentError> {
    let entry = read_package_entry(bytes, name)?;
    Ok(entry)
}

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

// Word field instructions, tracked deletions and nested text boxes have their own
// semantics. Read and write the same visible runs belonging to this paragraph.
fn word_paragraphs<'a, 'input>(
    document: &'a Xml<'input>,
) -> impl Iterator<Item = Node<'a, 'input>> {
    let namespace = document.root_element().tag_name().namespace();
    document.descendants().filter(move |node| {
        node.is_element()
            && node.tag_name().namespace() == namespace
            && node.tag_name().name() == "p"
    })
}

fn word_text_nodes<'a, 'input>(
    paragraph: Node<'a, 'input>,
) -> impl Iterator<Item = Node<'a, 'input>> {
    let namespace = paragraph.tag_name().namespace();
    paragraph.descendants().filter(move |node| {
        node.is_text()
            && node.parent_element().is_some_and(|parent| {
                parent.tag_name().namespace() == namespace && parent.tag_name().name() == "t"
            })
            && node
                .ancestors()
                .find(|n| n.is_element() && n.tag_name().name() == "p")
                == Some(paragraph)
    })
}

fn docx_blocks(xml: &str) -> Result<Vec<Block>, DocumentError> {
    let document = Xml::parse(xml).map_err(|error| xml_error("Word 文档结构", error))?;
    let mut blocks = Vec::new();
    for paragraph in word_paragraphs(&document) {
        let text = word_text_nodes(paragraph)
            .filter_map(|node| node.text())
            .collect::<String>();
        let text = text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let kind = paragraph_style(paragraph)
            .filter(|style| style.to_ascii_lowercase().starts_with("heading"))
            .and_then(|style| style.chars().last().and_then(|ch| ch.to_digit(10)))
            .map(|level| BlockKind::Heading(level.min(6) as u8))
            .unwrap_or(BlockKind::Paragraph);
        blocks.push(Block { kind, text });
    }
    Ok(blocks)
}

fn paragraph_style(paragraph: Node) -> Option<String> {
    paragraph
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "pStyle")
        .and_then(|node| {
            node.attributes()
                .find(|attribute| attribute.name() == "val")
                .map(|attribute| attribute.value().to_string())
        })
}

fn element_text(element: Node<'_, '_>) -> String {
    let mut text = String::new();
    for node in element.descendants().filter(|node| node.is_text()) {
        text.push_str(node.text().unwrap_or_default());
    }
    text.trim().to_string()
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

const XHTML_BLOCKS: &[&str] = &[
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "blockquote",
    "td",
    "th",
    "dd",
    "dt",
    "figcaption",
];

fn epub_blocks(xml: &str) -> Result<Vec<Block>, DocumentError> {
    let xml = sanitize_entities(xml);
    let document = Xml::parse(&xml).map_err(|error| xml_error("EPUB 正文", error))?;
    let mut blocks = Vec::new();
    for element in document.descendants().filter(|node| {
        node.is_element()
            && XHTML_BLOCKS.contains(&node.tag_name().name())
            && !has_block_ancestor(*node)
    }) {
        let text = element_text(element);
        if text.trim().is_empty() {
            continue;
        }
        let kind = match element.tag_name().name() {
            "h1" => BlockKind::Heading(1),
            "h2" => BlockKind::Heading(2),
            "h3" => BlockKind::Heading(3),
            "h4" => BlockKind::Heading(4),
            "h5" => BlockKind::Heading(5),
            "h6" => BlockKind::Heading(6),
            _ => BlockKind::Paragraph,
        };
        blocks.push(Block { kind, text });
    }
    Ok(blocks)
}

fn has_block_ancestor(node: Node<'_, '_>) -> bool {
    node.ancestors()
        .skip(1)
        .any(|ancestor| ancestor.is_element() && XHTML_BLOCKS.contains(&ancestor.tag_name().name()))
}

/// Rewrite every block element in one XHTML file from the run of translations that
/// belongs to it. Returns the new XML and how many translations it consumed.
fn rewrite_epub_file(
    xml: &str,
    translations: &[Option<String>],
) -> Result<(String, usize), DocumentError> {
    let sanitized = sanitize_entities(xml);
    let document = Xml::parse(&sanitized).map_err(|error| xml_error("EPUB 正文", error))?;
    let elements: Vec<Node<'_, '_>> = document
        .descendants()
        .filter(|node| {
            node.is_element()
                && XHTML_BLOCKS.contains(&node.tag_name().name())
                && !has_block_ancestor(*node)
                && !element_text(*node).trim().is_empty()
        })
        .collect();
    let mut replacements: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut consumed = 0;
    for element in elements {
        let Some(translation) = translations.get(consumed).and_then(|value| value.as_ref()) else {
            consumed += 1;
            continue;
        };
        let text_nodes: Vec<Node> = element
            .descendants()
            .filter(|node| node.is_text() && !node.text().unwrap_or_default().trim().is_empty())
            .collect();
        for (index, node) in text_nodes.iter().enumerate() {
            let value = if index == 0 {
                escape_xml(translation)
            } else {
                String::new()
            };
            replacements.push((node.range(), value));
        }
        consumed += 1;
    }
    Ok((apply_replacements(&sanitized, replacements), consumed))
}

fn rewrite_docx(xml: &str, translations: &[Option<String>]) -> Result<String, DocumentError> {
    let document = Xml::parse(xml).map_err(|error| xml_error("文档结构", error))?;
    let mut replacements = Vec::new();
    let mut translations = translations.iter();
    for paragraph in word_paragraphs(&document) {
        let nodes: Vec<_> = word_text_nodes(paragraph).collect();
        if !nodes
            .iter()
            .any(|node| !node.text().unwrap_or_default().trim().is_empty())
        {
            continue;
        }
        let Some(Some(translation)) = translations.next() else {
            continue;
        };
        let mut value = Some(escape_xml(translation));
        for node in nodes {
            replacements.push((node.range(), value.take().unwrap_or_default()));
        }
    }
    Ok(apply_replacements(xml, replacements))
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
            '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' => {}
            _ => output.push(ch),
        }
    }
    output
}

/// XHTML in the wild uses the HTML named entities; an XML parser only knows the five
/// predefined ones. Rewrite the common rest to numeric references before parsing.
fn sanitize_entities(xml: &str) -> String {
    const NAMED: &[(&str, &str)] = &[
        ("&nbsp;", "&#160;"),
        ("&mdash;", "&#8212;"),
        ("&ndash;", "&#8211;"),
        ("&hellip;", "&#8230;"),
        ("&rsquo;", "&#8217;"),
        ("&lsquo;", "&#8216;"),
        ("&rdquo;", "&#8221;"),
        ("&ldquo;", "&#8220;"),
        ("&copy;", "&#169;"),
        ("&middot;", "&#183;"),
        ("&deg;", "&#176;"),
    ];
    let mut output = xml.to_string();
    for (from, to) in NAMED {
        output = output.replace(from, to);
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
        let blocks = paragraphs("first\nline\n\nsecond\r\n\r\n\r\nthird");
        let texts: Vec<&str> = blocks.iter().map(|block| block.text.as_str()).collect();
        assert_eq!(texts, vec!["first\nline", "second", "third"]);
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
        let (blocks, _) = markdown_blocks("# Title\n\nHello\n\n```\nlet a = 1;\n```\n\nEnd");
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
            let (blocks, _) = markdown_blocks(&decode_text(bytes.as_bytes()));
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
        let _ = std::fs::remove_dir_all(dir);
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
        let blocks = docx_blocks(xml).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, BlockKind::Heading(1));
        assert_eq!(blocks[1].text, "Hello world");
    }

    #[test]
    fn a_docx_paragraph_keeps_its_runs_and_takes_the_translation_once() {
        let xml = r#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>world</w:t></w:r></w:p></w:body></w:document>"#;
        let rewritten = rewrite_docx(xml, &[Some("你好世界".to_string())]).unwrap();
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
        let blocks = docx_blocks(xml).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "Hello");
        let saved = rewrite_docx(xml, &[Some("你好 & 欢迎".into()), None]).unwrap();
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
