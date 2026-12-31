//! The document window: a whole file translated and set as paper.
//!
//! The page fills in while the job runs, one batch at a time, and the reader can switch
//! between the translation alone, the source above each passage, and two columns. The
//! list measures only what is on screen, so a book does not have to be laid out at once.

use crate::theme as ui;
use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    ListAlignment, ListState, Render, Subscription, Window, div, list, prelude::*, px,
};

use ribotran_core::document::{BlockKind, Format};

use crate::components::{TextButton, TextButtonVariant, glyph};
use crate::glass;
use crate::settings::accessible;
use crate::state::{AppState, DocumentLayout, DocumentPhase, DocumentSession};
use crate::theme::{
    DOCUMENT_WIDE_WIDTH, DOCUMENT_WIDTH, RESULT_FONT_SIZE, RESULT_LINE_HEIGHT, Theme, theme,
};

pub struct DocumentView {
    #[cfg(target_os = "macos")]
    pub(crate) accessibility: accessible::Frame,
    state: Entity<AppState>,
    focus_handle: FocusHandle,
    list: ListState,
    seen_generation: u64,
    seen_version: u64,
    seen_blocks: usize,
    seen_layout: DocumentLayout,
    invalidated_until: usize,
    saving: bool,
    _appearance: Option<Subscription>,
}

impl DocumentView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let (blocks, version, layout) = {
            let state = state.read(cx);
            let session = state.document.as_ref();
            (
                session.map_or(0, |session| session.blocks().len()),
                session.map_or(0, |session| session.version),
                session.map_or(DocumentLayout::Translation, |session| session.layout),
            )
        };
        let invalidated_until = {
            let state = state.read(cx);
            state
                .document
                .as_ref()
                .map_or(0, |session| session.changed_end)
        };
        let view = Self {
            #[cfg(target_os = "macos")]
            accessibility: Default::default(),
            state: state.clone(),
            focus_handle: cx.focus_handle(),
            list: ListState::new(blocks, ListAlignment::Top, px(600.)),
            seen_generation: state.read(cx).document_generation,
            seen_version: version,
            seen_blocks: blocks,
            seen_layout: layout,
            invalidated_until,
            saving: false,
            _appearance: None,
        };
        // Translation arrives in batches. Re-measure only the passages that arrived, so
        // the reader keeps their place; a new file or another layout re-measures all.
        cx.observe(&state, |this, state, cx| {
            let (count, version, layout, changed_start, changed_end) = {
                let state = state.read(cx);
                let session = state.document.as_ref();
                (
                    session.map_or(0, |session| session.blocks().len()),
                    session.map_or(0, |session| session.version),
                    session.map_or(DocumentLayout::Translation, |session| session.layout),
                    session.map_or(0, |session| session.changed_start),
                    session.map_or(0, |session| session.changed_end),
                )
            };
            let generation = state.read(cx).document_generation;
            if version == this.seen_version && generation == this.seen_generation {
                return;
            }
            this.seen_generation = generation;
            this.seen_version = version;
            if count != this.seen_blocks {
                this.seen_blocks = count;
                this.invalidated_until = changed_end;
                this.list.reset(count);
            } else if layout != this.seen_layout {
                this.remeasure(0..count);
            } else if changed_end > this.invalidated_until {
                let start = this.invalidated_until.max(changed_start).min(count);
                let end = changed_end.min(count);
                if start < end {
                    this.remeasure(start..end);
                }
                this.invalidated_until = changed_end;
            }
            this.seen_layout = layout;
            cx.notify();
        })
        .detach();
        // Closing the window ends the job; nothing would be reading the rest.
        cx.on_release(|this, cx| {
            this.state.update(cx, |state, cx| state.stop_document(cx));
        })
        .detach();
        view
    }

    /// Mark a run of blocks for measuring again without moving the reader: the item at
    /// the top of the viewport stays there, at the same distance from its top edge.
    fn remeasure(&self, range: Range<usize>) {
        let top = self.list.logical_scroll_top();
        self.list.splice(range.clone(), range.len());
        self.list.scroll_to(top);
    }

    pub fn watch_appearance(&mut self, subscription: Subscription) {
        self._appearance = Some(subscription);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let (name, extension, source, generation) = {
            let state = self.state.read(cx);
            let Some(session) = state.document.as_ref() else {
                return;
            };
            let Some(document) = session.document.as_ref() else {
                return;
            };
            if !session.has_output() {
                return;
            }
            let bilingual = session.layout != DocumentLayout::Translation
                && document.supports_bilingual_export();
            (
                document.suggested_name_with_mode(&session.target, bilingual),
                document.format.output_extension(),
                session.path.clone(),
                state.document_generation,
            )
        };
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title("保存译文")
            .set_file_name(name)
            .add_filter("译文", &[extension]);
        if let Some(directory) = source.parent() {
            dialog = dialog.set_directory(directory);
        }
        // A native modal loop can re-enter GPUI while the key or click handler
        // still borrows the app. Start the dialog after that update completes.
        self.saving = true;
        cx.spawn(async move |this, cx| {
            let file = dialog.save_file().await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                if let Some(file) = file {
                    this.state.update(cx, |state, cx| {
                        // Retrying the same path and language also starts a new job.
                        if state.document_generation == generation {
                            state.save_document(file.path().to_path_buf(), cx);
                        }
                    });
                }
            });
        })
        .detach();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.to_ascii_lowercase();
        let modifiers = event.keystroke.modifiers;
        let primary = primary_modifier(modifiers);
        let plain = primary && !modifiers.shift && !modifiers.alt;
        let reading = !primary && !modifiers.alt && !modifiers.control && !modifiers.platform;
        if key == "escape" {
            window.remove_window();
        } else if reading && key == "tab" {
            if modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
        } else if reading && !modifiers.shift && self.scroll(&key) {
            cx.notify();
        } else if let Some(layout) = plain.then(|| layout_shortcut(&key)).flatten() {
            self.state
                .update(cx, |state, cx| state.set_document_layout(layout, cx));
        } else if plain && key == "s" {
            self.save(cx);
        } else if plain && key == "c" {
            self.state.update(cx, |state, cx| state.copy_document(cx));
        } else if plain && key == "r" {
            self.state
                .update(cx, |state, cx| state.retranslate_document(cx));
        } else if plain && key == "." {
            self.state.update(cx, |state, cx| state.stop_document(cx));
        } else {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    fn scroll(&self, key: &str) -> bool {
        if self.list.item_count() == 0 {
            return false;
        }
        let line = px(RESULT_LINE_HEIGHT);
        let page = (self.list.viewport_bounds().size.height - line).max(line);
        match key {
            "up" => self.list.scroll_by(-line),
            "down" => self.list.scroll_by(line),
            "pageup" => self.list.scroll_by(-page),
            "pagedown" => self.list.scroll_by(page),
            "home" => self.list.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }),
            "end" => self.list.scroll_to(gpui::ListOffset {
                item_ix: self.list.item_count(),
                offset_in_item: px(0.),
            }),
            _ => return false,
        }
        true
    }
}

impl Focusable for DocumentView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn layout_shortcut(key: &str) -> Option<DocumentLayout> {
    match key {
        "1" => Some(DocumentLayout::Translation),
        "2" => Some(DocumentLayout::Bilingual),
        "3" => Some(DocumentLayout::SideBySide),
        _ => None,
    }
}

fn primary_modifier(modifiers: gpui::Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        modifiers.platform
    }
    #[cfg(not(target_os = "macos"))]
    {
        modifiers.control
    }
}

const PAGE_MARGIN: f32 = 14.;

struct HeaderState {
    title: String,
    status: Option<String>,
    layout: DocumentLayout,
    translating: bool,
    waiting_for_first_batch: bool,
    retryable: bool,
    copyable: bool,
}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(window.appearance());
        let snapshot = {
            let state = self.state.read(cx);
            state.document.as_ref().map(|session| {
                let status = match &session.phase {
                    DocumentPhase::Reading => "正在读取…".to_string(),
                    DocumentPhase::Translating => {
                        format!(
                            "{} · {} / {} · {}",
                            session.target, session.done, session.total, session.processing_label
                        )
                    }
                    DocumentPhase::Ready => session.note.clone().unwrap_or_else(|| {
                        if session.total == 0 {
                            "没有需要翻译的文字".to_string()
                        } else {
                            format!(
                                "{} · {} 段 · {}",
                                session.target, session.total, session.processing_label
                            )
                        }
                    }),
                    DocumentPhase::Failed(message) => message.clone(),
                };
                let empty: Option<EmptyMessage> = if session.document.is_none() {
                    match &session.phase {
                        DocumentPhase::Reading => Some(EmptyMessage {
                            text: "正在读取…".to_string(),
                            hint: None,
                            choose: false,
                        }),
                        DocumentPhase::Failed(message) => Some(EmptyMessage {
                            text: message.clone(),
                            hint: None,
                            choose: true,
                        }),
                        _ => Some(EmptyMessage {
                            text: "已停止".to_string(),
                            hint: None,
                            choose: true,
                        }),
                    }
                } else if session.blocks().is_empty() {
                    Some(EmptyMessage {
                        text: "这个文件里没有可以翻译的文字。".to_string(),
                        hint: None,
                        choose: true,
                    })
                } else {
                    None
                };
                (
                    HeaderState {
                        title: session.title.clone(),
                        // Until the file is read the body already carries the state; the
                        // header would only repeat it.
                        status: session.document.as_ref().map(|_| status),
                        layout: session.layout,
                        translating: session.phase == DocumentPhase::Translating,
                        waiting_for_first_batch: session.phase == DocumentPhase::Translating
                            && session.done == 0,
                        retryable: session.document.is_some(),
                        copyable: session.has_output(),
                    },
                    session.blocks().len(),
                    empty,
                )
            })
        };
        let (header, block_count, empty) = snapshot.unwrap_or_else(|| {
            (
                HeaderState {
                    title: "翻译文件".to_string(),
                    status: None,
                    layout: DocumentLayout::Translation,
                    translating: false,
                    waiting_for_first_batch: false,
                    retryable: false,
                    copyable: false,
                },
                0,
                Some(EmptyMessage {
                    text: "还没有打开文件".to_string(),
                    hint: Some("支持文本、Markdown、Word、字幕、EPUB 和 PDF。"),
                    choose: true,
                }),
            )
        });

        let body: AnyElement = match empty {
            Some(empty) => empty_view(empty, &theme).into_any_element(),
            None if block_count == 0 => div().flex_1().into_any_element(),
            None => div()
                .flex_1()
                .min_h(px(0.))
                .pb(px(24.))
                .overflow_hidden()
                .child(
                    list(self.list.clone(), {
                        let state = self.state.clone();
                        let theme = theme.clone();
                        move |index, window, cx| {
                            let state = state.read(cx);
                            let Some(session) = state.document.as_ref() else {
                                return div().into_any_element();
                            };
                            render_block(
                                session,
                                index,
                                &theme,
                                f32::from(window.viewport_size().width) - PAGE_MARGIN * 2.,
                            )
                        }
                    })
                    .size_full(),
                )
                .into_any_element(),
        };

        render_shell(
            &theme,
            header,
            body,
            window.viewport_size().width >= px(760.),
            self,
            cx,
        )
    }
}

fn render_shell(
    theme: &Theme,
    header: HeaderState,
    body: AnyElement,
    wide: bool,
    view: &DocumentView,
    cx: &mut Context<DocumentView>,
) -> Div {
    let layouts = [
        (
            "document-layout-translation",
            DocumentLayout::Translation,
            "icons/reader.svg",
        ),
        (
            "document-layout-bilingual",
            DocumentLayout::Bilingual,
            "icons/bilingual.svg",
        ),
        (
            "document-layout-side",
            DocumentLayout::SideBySide,
            "icons/columns.svg",
        ),
    ];
    let button = |id, label, icon| {
        if wide {
            TextButton::new(id, label).icon(icon)
        } else {
            TextButton::icon_only(id, icon, label)
        }
        .keyboard()
    };
    div()
        .key_context("Document")
        .track_focus(&view.focus_handle)
        .on_key_down(cx.listener(DocumentView::on_key_down))
        .on_children_prepainted(|_, window, cx| accessible::publish(window, cx, false))
        .flex()
        .flex_col()
        .size_full()
        .relative()
        .bg(glass::tint(theme))
        .font_family(theme.ui_font.clone())
        .text_color(theme.text_primary)
        .child(glass::horizon(theme, 0.))
        .child(
            glass::titlebar()
                .child(
                    glass::drag_region()
                        .when(wide, |row| {
                            row.child(glyph("icons/reader.svg", 23., theme.accent_text))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(ui::ROW_TITLE))
                                        .line_height(px(ui::LABEL_LINE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .map(|el| {
                                            accessible::description(
                                                el.relative(),
                                                header.title.clone(),
                                            )
                                        })
                                        .child(header.title),
                                )
                                .when_some(header.status, |row, status| {
                                    row.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .when(header.waiting_for_first_batch && wide, |el| {
                                                el.child(crate::pine::activity(
                                                    "document-wait",
                                                    theme.dark,
                                                ))
                                            })
                                            .child(
                                                div()
                                                    .min_w(px(0.))
                                                    .truncate()
                                                    .text_size(px(ui::CAPTION))
                                                    .line_height(px(ui::CAPTION_LINE))
                                                    .text_color(theme.text_secondary)
                                                    .map(|el| {
                                                        accessible::description(
                                                            el.relative(),
                                                            status.clone(),
                                                        )
                                                    })
                                                    .child(status),
                                            ),
                                    )
                                }),
                        ),
                )
                .child(glass::rail(theme).flex_shrink_0().children(layouts.map(
                    |(id, layout, icon)| {
                        button(id, layout.label(), icon)
                            .variant(TextButtonVariant::Segment)
                            .selected(layout == header.layout)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.set_document_layout(layout, cx));
                            }))
                    },
                )))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(header.translating, |row| {
                            row.child(button("document-stop", "停止", "icons/stop.svg").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| state.stop_document(cx));
                                }),
                            ))
                        })
                        .when(!header.translating, |row| {
                            row.child(
                                button("document-retry", "重新翻译", "icons/retry.svg")
                                    .disabled(!header.retryable)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state
                                            .update(cx, |state, cx| state.retranslate_document(cx));
                                    })),
                            )
                        })
                        .child(
                            button("document-copy", "复制", "icons/copy.svg")
                                .variant(TextButtonVariant::Control)
                                .disabled(!header.copyable)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| state.copy_document(cx));
                                })),
                        )
                        .child(
                            button("document-save", "保存…", "icons/save.svg")
                                .variant(TextButtonVariant::Primary)
                                .disabled(!header.copyable)
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
        .child(
            glass::pane(theme)
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .overflow_hidden()
                .mx(px(PAGE_MARGIN))
                .mb(px(PAGE_MARGIN))
                .bg(glass::gradient(
                    161.,
                    theme.surface.alpha(0.52),
                    theme.paper.alpha(0.78),
                ))
                .child(body),
        )
}

struct EmptyMessage {
    text: String,
    hint: Option<&'static str>,
    choose: bool,
}

fn empty_view(message: EmptyMessage, theme: &Theme) -> Div {
    div()
        .flex_1()
        .min_h(px(0.))
        .px(px(48.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .child(glyph("icons/reader.svg", 36., theme.accent_text))
        .child(
            div()
                .text_center()
                .text_size(px(13.))
                .line_height(px(21.))
                .text_color(theme.text_secondary)
                .map(|el| accessible::description(el.relative(), message.text.clone()))
                .child(message.text),
        )
        .when_some(message.hint, |this, hint| {
            this.child(
                div()
                    .text_center()
                    .text_size(px(ui::CAPTION))
                    .line_height(px(18.))
                    .text_color(theme.text_tertiary)
                    .map(|el| accessible::description(el.relative(), hint))
                    .child(hint),
            )
        })
        .when(message.choose, |this| {
            this.child(
                TextButton::new("document-choose", "选择文件…")
                    .keyboard()
                    .icon("icons/plus.svg")
                    .variant(TextButtonVariant::Primary)
                    .on_click(|_, _, cx| crate::app::translate_file(cx)),
            )
        })
}

fn render_block(
    session: &DocumentSession,
    index: usize,
    theme: &Theme,
    window_width: f32,
) -> AnyElement {
    let Some(block) = session.block(index) else {
        return div().into_any_element();
    };
    let kind = block.kind;
    let source = block.text.as_str();
    let translation = session.translated(index);
    // The file and clipboard keep Markdown syntax. Both reading columns
    // express the level through type, even when a service repeats the prefix.
    let (source, translation) = match (kind, session.document.as_ref().map(|d| d.format)) {
        (BlockKind::Heading(level), Some(Format::Markdown)) => (
            heading_label(source, level),
            translation.map(|text| heading_label(text, level)),
        ),
        _ => (source, translation),
    };
    let pending = session.phase == DocumentPhase::Translating
        && block.translatable()
        && translation.is_none();

    let content: AnyElement = if kind == BlockKind::Code {
        code_block(source, theme).into_any_element()
    } else {
        match session.layout {
            DocumentLayout::Translation => match translation {
                Some(text) => translated_text(text, kind, theme).into_any_element(),
                // The header reports the wait once. Keep each source readable
                // and reserve the translated line height as batches arrive.
                None if pending => source_text(source, kind, theme)
                    .line_height(px(RESULT_LINE_HEIGHT))
                    .into_any_element(),
                None => source_text(source, kind, theme).into_any_element(),
            },
            DocumentLayout::Bilingual => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(source_text(source, kind, theme))
                .when(pending, |row| row.child(div().h(px(RESULT_LINE_HEIGHT))))
                .when_some(translation, |row, text| {
                    row.child(translated_text(text, kind, theme))
                })
                .into_any_element(),
            DocumentLayout::SideBySide => {
                let translated: AnyElement = match translation {
                    Some(text) => translated_text(text, kind, theme).into_any_element(),
                    None => div().into_any_element(),
                };
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(18.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child(source_text(source, kind, theme)),
                    )
                    .child(div().w(px(1.)).flex_shrink_0().h_full().bg(theme.border))
                    .child(div().flex_1().min_w(px(0.)).child(translated))
                    .into_any_element()
            }
        }
    };

    let inset: f32 = if window_width < 720. { 28. } else { 56. };
    let max_width = if session.layout == DocumentLayout::SideBySide {
        DOCUMENT_WIDE_WIDTH
    } else {
        DOCUMENT_WIDTH
    };
    let width = (window_width - inset * 2.).min(max_width).max(200.);
    let (top, bottom): (f32, f32) = match kind {
        BlockKind::Heading(1) => (24., 4.),
        BlockKind::Heading(_) => (16., 4.),
        BlockKind::Code => (9., 9.),
        _ => (7., 7.),
    };
    let top = if index == 0 { top + 14. } else { top };

    div()
        .w_full()
        .px(px(inset))
        .pt(px(top))
        .pb(px(bottom))
        .flex()
        .justify_center()
        .child(
            div()
                .w(px(width))
                .when_some(
                    session.document.as_ref().and_then(|d| d.cue_timing(index)),
                    |el, (start, end)| {
                        el.child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme.accent_text)
                                .mb(px(4.))
                                .map(|el| {
                                    accessible::description(
                                        el.relative(),
                                        format!("{start} 到 {end}"),
                                    )
                                })
                                .child(format!("{start}  →  {end}")),
                        )
                    },
                )
                .child(content),
        )
        .into_any_element()
}

fn heading_label(text: &str, level: u8) -> &str {
    let rest = text.trim_start_matches('#');
    if text.len() - rest.len() == usize::from(level) && rest.starts_with(' ') {
        rest.trim_start()
    } else {
        text
    }
}

fn heading_size(level: u8) -> f32 {
    match level {
        1 => 30.,
        2 => 24.,
        3 => 20.,
        _ => 17.5,
    }
}

fn heading_line(level: u8) -> f32 {
    match level {
        1 => 42.,
        2 => 36.,
        3 => 31.,
        _ => 28.,
    }
}

fn translated_text(text: &str, kind: BlockKind, theme: &Theme) -> Div {
    let base = div()
        .w_full()
        .font_family(theme.serif_font.clone())
        .text_color(theme.text_primary)
        .map(|el| accessible::description(el.relative(), format!("译文，{text}")))
        .child(text.to_string());
    match kind {
        BlockKind::Heading(level) => base
            .text_size(px(heading_size(level)))
            .line_height(px(heading_line(level)))
            .font_weight(FontWeight::SEMIBOLD),
        _ => base
            .text_size(px(RESULT_FONT_SIZE))
            .line_height(px(RESULT_LINE_HEIGHT)),
    }
}

fn source_text(text: &str, kind: BlockKind, theme: &Theme) -> Div {
    if kind == BlockKind::Code {
        return code_block(text, theme);
    }
    let base = div()
        .w_full()
        .font_family(theme.ui_font.clone())
        .text_color(theme.text_secondary)
        .map(|el| accessible::description(el.relative(), format!("原文，{text}")))
        .child(text.to_string());
    match kind {
        BlockKind::Heading(level) => base
            .text_size(px((heading_size(level) * 0.75).max(14.)))
            .line_height(px((heading_line(level) * 0.8).max(22.)))
            .font_weight(FontWeight::SEMIBOLD),
        _ => base.text_size(px(ui::ROW_TITLE)).line_height(px(22.)),
    }
}

fn code_block(text: &str, theme: &Theme) -> Div {
    glass::well(theme, ui::RADIUS, false)
        .w_full()
        .px(px(12.))
        .py(px(10.))
        .font_family(theme.mono_font.clone())
        .text_size(px(ui::LABEL))
        .line_height(px(20.))
        .text_color(theme.text_secondary)
        .map(|el| accessible::description(el.relative(), format!("代码，{text}")))
        .child(text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_headings_hide_only_the_matching_markdown_prefix() {
        assert_eq!(heading_label("##  By the river", 2), "By the river");
        assert_eq!(heading_label("## 沿河而行", 2), "沿河而行");
        assert_eq!(heading_label("沿河而行", 2), "沿河而行");
        assert_eq!(heading_label("#42", 1), "#42");
        assert_eq!(heading_label("## Part 1", 1), "## Part 1");
        assert_eq!(heading_label("# #1", 1), "#1");
    }

    #[test]
    fn document_keys_follow_the_visible_layout_order() {
        assert_eq!(layout_shortcut("1"), Some(DocumentLayout::Translation));
        assert_eq!(layout_shortcut("2"), Some(DocumentLayout::Bilingual));
        assert_eq!(layout_shortcut("3"), Some(DocumentLayout::SideBySide));
        assert_eq!(layout_shortcut("4"), None);
    }
}
