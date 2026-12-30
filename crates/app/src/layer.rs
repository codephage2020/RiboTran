//! The in-place translation layer: paragraphs of the source window replaced by their
//! translations on paper, in one click-through overlay window above the source application.

use crate::{components::glyph, glass};
use gpui::{Context, IntoElement, Render, Subscription, Window, div, prelude::*, px};

use crate::theme::theme;

#[derive(Clone, Debug, PartialEq)]
pub struct LayerBlock {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text: String,
    pub font_size: f32,
    /// A placeholder shown while the translation is on its way, set in secondary ink so it
    /// cannot be mistaken for the answer.
    pub pending: bool,
}

pub struct LayerView {
    notice: Option<(String, f32, f32)>,
    blocks: Vec<LayerBlock>,
    /// Keeps the light/dark observer alive so an open overlay repaints when the system
    /// appearance changes under it.
    appearance_subscription: Option<Subscription>,
}

impl LayerView {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            blocks: Vec::new(),
            notice: None,
            appearance_subscription: None,
        }
    }

    /// Keep the window's appearance observer for as long as this view lives.
    pub fn watch_appearance(&mut self, subscription: Subscription) {
        self.appearance_subscription = Some(subscription);
    }

    pub fn set_notice(&mut self, message: String, width: f32, height: f32, cx: &mut Context<Self>) {
        self.blocks.clear();
        self.notice = Some((message, width, height));
        cx.notify();
    }

    pub fn set_blocks(&mut self, blocks: Vec<LayerBlock>, cx: &mut Context<Self>) {
        self.notice = None;
        self.blocks = blocks;
        cx.notify();
    }

    pub fn append_translations(&mut self, blocks: Vec<LayerBlock>, cx: &mut Context<Self>) {
        // The first reply replaces the placeholder. Later batches keep their predecessors.
        if self.blocks.first().is_some_and(|block| block.pending) {
            self.blocks.clear();
        }
        self.blocks.extend(blocks);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if self.notice.take().is_some() || !self.blocks.is_empty() {
            self.blocks.clear();
            cx.notify();
        }
    }
}

impl Render for LayerView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(window.appearance());
        div()
            .relative()
            .size_full()
            .when_some(self.notice.clone(), |el, (text, width, height)| {
                el.child(
                    glass::raised(&theme, (height * 0.5).min(22.))
                        // The native window may resize before the GPUI viewport catches up.
                        .absolute()
                        .top(px(0.))
                        .left(px(0.))
                        .w(px(width))
                        .h(px(height))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .bg(theme.background)
                        .child(glyph("icons/translate.svg", 16., theme.accent_text))
                        .font_family(theme.ui_font.clone())
                        .px(px(14.))
                        .text_size(px(13.))
                        .text_color(theme.text_primary)
                        .child(div().min_w(px(0.)).child(text)),
                )
            })
            .children(self.blocks.iter().map(|block| {
                let font_size = block.font_size.clamp(11.0, 18.0);
                let line_height = font_size * 1.45;
                div()
                    .absolute()
                    .left(px(block.x))
                    .top(px(block.y))
                    .w(px(block.width))
                    .min_h(px(block.height))
                    // Paper alone. A stroke and a corner radius turn each paragraph into a
                    // card that competes with the words; in place, the fill only has to make
                    // the translation readable over whatever it covers.
                    .bg(theme.paper)
                    .font_family(if block.pending {
                        theme.ui_font.clone()
                    } else {
                        theme.serif_font.clone()
                    })
                    .text_size(px(font_size))
                    .line_height(px(line_height))
                    .text_color(if block.pending {
                        theme.text_secondary
                    } else {
                        theme.text_primary
                    })
                    .child(block.text.clone())
                    .when(block.pending, |row| {
                        row.flex()
                            .items_center()
                            .gap(px(6.))
                            .child(crate::pine::activity("layer-wait", theme.dark))
                    })
            }))
    }
}
