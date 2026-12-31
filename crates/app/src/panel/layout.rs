//! Sizing, reflow and full-width punctuation in the floating panel.
use super::selection::chip_width;
use super::*;

impl PanelView {
    /// `alternatives` is how many parallel answers sit below the primary one; each gets its
    /// own room so a failed service's reason is not left under the fold.
    pub fn height_for(
        source: &str,
        result: Option<&str>,
        alternatives: usize,
        menu_open: bool,
        width: f32,
    ) -> f32 {
        let source_height = source_height_for(source, width);
        let result_height = result_height_for(result, alternatives, width);
        let result_padding =
            RESULT_TOP + RESULT_HEADER_HEIGHT + RESULT_GAP + RESULT_BOTTOM + FRAME + 2.;
        let content =
            SOURCE_CHROME + source_height + CONTROL_HEIGHT + result_padding + result_height;
        // The copy menu hangs below the result header; keep enough panel under it.
        let menu_bottom = SOURCE_CHROME
            + source_height
            + CONTROL_HEIGHT
            + RESULT_TOP
            + RESULT_HEADER_HEIGHT
            + COPY_MENU_GAP
            + COPY_MENU_HEIGHT
            + COPY_MENU_GAP
            + FRAME
            + 2.;
        let total = if menu_open {
            content.max(menu_bottom)
        } else {
            content
        };
        let maximum = if menu_open { 900.0 } else { 760.0 };
        total.clamp(220.0, maximum)
    }

    /// The width a source asks for: wide enough for its longest line, never wider than the
    /// standard panel. A word gets a narrow panel that sits beside the line it came from; a
    /// paragraph gets the full width, where it typesets well.
    pub fn width_for(source: &str) -> f32 {
        if source.trim().is_empty() {
            return PANEL_WIDTH;
        }
        let longest = source
            .split('\n')
            .map(|line| text_advance(line.trim_end(), SOURCE_FONT_SIZE))
            .fold(0.0f32, f32::max);
        (longest + WINDOW_INSET * 2.0).clamp(PANEL_MIN_WIDTH, PANEL_WIDTH)
    }

    /// The narrowest a full panel can be without the action chips colliding with the
    /// control on the right.
    pub fn min_width_for(actions: &[TextAction]) -> f32 {
        let chips: f32 = actions.iter().map(|action| chip_width(action) + 4.0).sum();
        // The submit button stays visible while long action lists scroll.
        (FRAME * 2. + chips + 8. + 12. + ui::BUTTON_HEIGHT + 20.)
            .clamp(PANEL_MIN_WIDTH, PANEL_WIDTH)
    }

    /// The bar is sized by its own contents, not by the selection: the configured actions,
    /// a rule, and the two things most likely wanted next. The row spaces them with
    /// `BAR_GAP`, so this sum is exactly what the row lays out — anything else shows up as
    /// empty space inside the bar.
    pub fn bar_width_for(actions: &[TextAction]) -> f32 {
        let chips: f32 = actions.iter().map(chip_width).sum();
        let gaps = (actions.len() + 2) as f32 * BAR_GAP;
        (BAR_PADDING * 2.0 + chips + gaps + BAR_RULE_WIDTH + 2. * ui::BAR_BUTTON)
            .clamp(BAR_MIN_WIDTH, BAR_MAX_WIDTH)
    }

    /// Text first. A plain answer uses one line of text and one action row.
    pub fn folded_height_for(result: Option<&str>, alternatives: usize, width: f32) -> f32 {
        QUICK_TOP
            + result_height_for(result, alternatives, width - QUICK_WIDTH_DELTA)
            + QUICK_FOOTER
            + 2.
    }

    pub(super) fn extra_height(&self, cx: &App) -> f32 {
        let options = if self.show_options {
            OPTIONS_HEIGHT
        } else {
            0.
        };
        let heading = if self.source_folded {
            RESULT_HEADER_HEIGHT + RESULT_GAP
        } else {
            0.
        };
        self.assistant_height(cx) + options + heading
    }

    fn desired_height(&self, shaped_height: Option<f32>, cx: &App) -> f32 {
        if self.show_history {
            return 460.;
        }
        if let Some(review) = self.model.read(cx).review.as_ref() {
            return (Self::height_for(
                review.source(),
                Some(&review.draft),
                0,
                false,
                self.model.read(cx).panel_width,
            ) + 46.)
                .clamp(280., 620.);
        }
        // For a single answer the renderer already knows where the font wraps.
        if self.source_folded
            && let Some(body) = shaped_height
        {
            return (QUICK_TOP
                + body.min(RESULT_HEIGHT_CAP)
                + QUICK_FOOTER
                + 2.
                + self.extra_height(cx))
            .min(800.);
        }
        let source = self.editor.read(cx).text();
        let state = self.model.read(cx);
        let rendered = state.result.as_ref().map(|result| result.height_text());
        let result = rendered.as_deref();
        let alternatives = state
            .result
            .as_ref()
            .map(|r| {
                r.visible_answers(self.expanded_errors == Some(r.id))
                    .count()
            })
            .unwrap_or_default();
        let standard = if self.source_folded {
            Self::folded_height_for(result, alternatives, state.panel_width)
        } else {
            Self::height_for(
                source,
                result,
                alternatives,
                state.copy_menu_open,
                state.panel_width,
            )
        };
        (standard + self.extra_height(cx)).min(800.)
    }

    /// Keep the window the size its mode asks for: the bar is one row, the panel is as wide
    /// as its source and as tall as its content.
    pub(super) fn sync_bounds(
        &mut self,
        shaped_height: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (width, desired) = {
            let state = self.model.read(cx);
            match state.panel_mode {
                PanelMode::Hidden => return,
                PanelMode::Bar => (Self::bar_width_for(&state.settings.actions), BAR_HEIGHT),
                PanelMode::Full => (state.panel_width, self.desired_height(shaped_height, cx)),
            }
        };
        #[cfg(target_os = "macos")]
        if let Some(view) = crate::native_window::native_view(window)
            && self
                .model
                .read(cx)
                .resize_selection_panel(view, desired, cx)
        {
            return;
        }
        let current = window.bounds().size;
        #[cfg(target_os = "macos")]
        let desired = crate::native_window::native_view(window)
            .map(|view| crate::native_window::fit_panel_height(view, desired as f64) as f32)
            .unwrap_or(desired);
        let current_width: f32 = current.width.into();
        let current_height: f32 = current.height.into();
        if (current_width - width).abs() < 0.5 && (current_height - desired).abs() < 0.5 {
            return;
        }
        // `Window::resize` keeps the top-left corner, which is the corner the panel was
        // placed by, so a taller result grows downward instead of up over the selection.
        #[cfg(target_os = "windows")]
        if let Some(view) = crate::native_window::native_view(window) {
            crate::native_window::fit_panel_height(view, desired as f64);
        }
        window.resize(size(px(width), px(desired)));
        // AppKit applies setContentSize asynchronously. If the last model update
        // also grew the panel, the previous drawable can stay stretched until
        // another input event. Repaint once at the new size, even after streaming ends.
        #[cfg(target_os = "macos")]
        window.on_next_frame(move |window, _| {
            if window.bounds().size != current {
                window.refresh();
            }
        });
    }
}

/// The width one character takes at `font_size`: an ideograph is a full em, Latin text is
/// about half of one. The panel's width and height estimates share this.
pub(super) fn text_advance(text: &str, font_size: f32) -> f32 {
    text.chars()
        .map(|ch| {
            if (ch as u32) > 0x2E80 {
                font_size
            } else {
                font_size * 0.55
            }
        })
        .sum()
}

// GPUI can wrap immediately before full-width punctuation. Use the actual
// glyph boundaries, keeping the stored answer intact for copy and speech.
pub(super) fn result_display(
    mut text: String,
    width: f32,
    theme: &crate::theme::Theme,
    window: &Window,
) -> (String, Option<f32>) {
    if text.len() > 4096 && !text.contains(is_closing_mark) {
        return (text, None);
    }
    let mut style = window.text_style();
    style.font_family = theme.serif_font.clone();
    // One point of border and the content inset on each side.
    let inner = width - 2. * (WINDOW_INSET + 1.);
    // An earlier break can move later rows. Recheck the new boundaries,
    // bounding the work per frame even for very long streamed answers.
    for _ in 0..3 {
        let Ok(lines) = window.text_system().shape_text(
            text.clone().into(),
            px(RESULT_FONT_SIZE),
            &[style.to_run(text.len())],
            Some(px(inner)),
            None,
        ) else {
            break;
        };
        let height = lines
            .iter()
            .map(|line| (line.wrap_boundaries.len() + 1) as f32 * RESULT_LINE_HEIGHT)
            .sum::<f32>()
            .max(RESULT_LINE_HEIGHT);
        let mut rendered = String::new();
        let mut start = 0;
        let mut copied = 0;
        for line in lines {
            let wraps = line
                .wrap_boundaries
                .iter()
                .map(|wrap| line.unwrapped_layout.runs[wrap.run_ix].glyphs[wrap.glyph_ix].index);
            if let Some(at) = first_closing_break(&line.text, wraps) {
                rendered.push_str(&text[copied..start + at]);
                rendered.push('\n');
                copied = start + at;
            }
            start += line.text.len() + 1;
        }
        if copied == 0 {
            return (text, Some(height));
        }
        rendered.push_str(&text[copied..]);
        text = rendered;
    }
    (text, None)
}

fn is_closing_mark(c: char) -> bool {
    "。！？；，、：）】》”’」』…".contains(c)
}

// Moving one character invalidates all later wrap offsets in that paragraph.
// Reusing them can leave a single character between a soft and a hard break.
fn first_closing_break(line: &str, mut wraps: impl Iterator<Item = usize>) -> Option<usize> {
    wraps.find_map(|wrap| closing_break(line, wrap))
}

fn closing_break(line: &str, wrap: usize) -> Option<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    let tail = line.get(wrap..)?;
    if !tail.starts_with(is_closing_mark) {
        return None;
    }
    let count = if tail.trim_end().chars().all(is_closing_mark) {
        2
    } else {
        1
    };
    let prefix = line[..wrap].trim_end_matches(is_closing_mark);
    let end = prefix
        .grapheme_indices(true)
        .rev()
        .take(count)
        .take_while(|(_, s)| s.starts_with(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')));
    end.last().map(|(i, _)| i).filter(|i| *i > 0)
}

// Only the chrome above the editor and the window border consume the
// initial viewport. The actions and the gap below them scroll with the pane.
pub(super) fn compact_source_limit(height: f32) -> f32 {
    let free = height - TOOLS_HEADER - DRAG_STRIP_HEIGHT - COMPACT_EDITOR_TOP - 2.;
    ((free / SOURCE_LINE_HEIGHT).floor() * SOURCE_LINE_HEIGHT)
        .clamp(SOURCE_LINE_HEIGHT, SOURCE_LIMIT)
}

fn source_height_for(source: &str, width: f32) -> f32 {
    estimate_height(
        source,
        width - WINDOW_INSET - CLOSE_SPACE,
        SOURCE_FONT_SIZE,
        SOURCE_LINE_HEIGHT,
        1,
        SOURCE_LIMIT,
    )
}

/// A single answer stops growing here; each parallel answer then adds room of its own below
/// it, so a failed service's reason is not left under the fold.
const RESULT_HEIGHT_CAP: f32 = 360.0;
const ALTERNATIVE_ROOM: f32 = 120.0;
const RESULT_HEIGHT_MAX: f32 = 600.0;

fn result_height_for(result: Option<&str>, alternatives: usize, width: f32) -> f32 {
    let primary = estimate_height(
        result.unwrap_or(""),
        width - WINDOW_INSET * 2.0,
        RESULT_FONT_SIZE,
        RESULT_LINE_HEIGHT,
        if result.is_some() { 1 } else { 2 },
        RESULT_HEIGHT_CAP,
    );
    (primary + alternatives as f32 * ALTERNATIVE_ROOM).min(RESULT_HEIGHT_MAX)
}

pub(super) fn estimate_height(
    text: &str,
    width: f32,
    font_size: f32,
    line_height: f32,
    minimum_lines: usize,
    maximum_height: f32,
) -> f32 {
    let mut height = line_height;
    let mut used = 0.0f32;
    for ch in text.chars() {
        if ch == '\n' {
            used = 0.0;
        } else {
            let advance = if (ch as u32) > 0x2E80 {
                font_size
            } else {
                font_size * 0.55
            };
            if used == 0.0 || used + advance <= width {
                used += advance;
                continue;
            }
            used = advance;
        }
        height += line_height;
        // Once the pane scrolls, the remaining text cannot change its height.
        if height >= maximum_height {
            return maximum_height;
        }
    }
    height.max(line_height * minimum_lines as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_height_counts_wraps_and_blank_lines_until_the_scroll_limit() {
        let height = |text| estimate_height(text, 20., 10., 15., 1, 50.);
        assert_eq!(height("一二"), 15.);
        assert_eq!(height("一二三"), 30.);
        assert_eq!(height("一\n\n"), 45.);
        assert_eq!(height("一二三\n四五六"), 50.);
        assert_eq!(height(&"长".repeat(10_000)), 50.);
    }

    #[test]
    fn single_line_answer_fits_the_small_glass_panel() {
        let height =
            PanelView::folded_height_for(Some("星期五可以加入我们吗？"), 0, PANEL_MIN_WIDTH);
        assert_eq!(height, 112.);
        assert_eq!(
            PanelView::folded_height_for(Some("一句\n两句"), 0, PANEL_MIN_WIDTH),
            height + RESULT_LINE_HEIGHT
        );
        assert!(PanelView::folded_height_for(Some("一句"), 1, PANEL_MIN_WIDTH) > height);
    }

    #[test]
    fn an_isolated_stop_keeps_the_last_two_ideographs() {
        let text = "并在18:45前归还图书。";
        let at = closing_break(text, "并在18:45前归还图书".len()).unwrap();
        assert_eq!(&text[at..], "图书。");
        let text = "他说「已经归还！」";
        assert_eq!(
            &text[closing_break(text, "他说「已经归还！".len()).unwrap()..],
            "归还！」"
        );
    }

    #[test]
    fn final_marks_stay_with_japanese_and_korean_text() {
        for (text, tail) in [
            ("金曜日に参加できませんか？", "んか？"),
            ("함께 가실까요？", "까요？"),
        ] {
            let at = closing_break(text, text.find('？').unwrap()).unwrap();
            assert_eq!(&text[at..], tail);
        }
    }

    #[test]
    fn keeps_punctuation_with_a_han_character_mid_paragraph() {
        let text = "放了一块指示牌。访客凭姓名和电话号码即可借书。";
        let at = closing_break(text, "放了一块指示牌".len()).unwrap();
        assert_eq!(&text[at..], "牌。访客凭姓名和电话号码即可借书。");
        assert_eq!(closing_break("。下一段", 0), None);
    }

    #[test]
    fn reflow_discards_later_breaks_in_the_same_paragraph() {
        let text = "一箱地图，两名志愿者放了一块标牌。访客";
        let mut wraps = text.match_indices(['，', '。']).map(|(i, _)| i);
        let at = first_closing_break(text, &mut wraps).unwrap();
        assert_eq!(&text[..at], "一箱地");
        assert_eq!(wraps.next(), text.find('。'));
    }

    #[test]
    fn natural_breaks_and_non_chinese_words_are_preserved() {
        assert_eq!(closing_break("归还图书。", "归还".len()), None);
        assert_eq!(
            closing_break("抵达时间18:45。", "抵达时间18:45".len()),
            None
        );
        assert_eq!(closing_break("。", 0), None);
        assert_eq!(closing_break("图书。", 1), None);
    }

    #[test]
    fn compact_source_keeps_the_last_line_scrollable() {
        let second =
            TOOLS_HEADER + DRAG_STRIP_HEIGHT + COMPACT_EDITOR_TOP + 2. + 2. * SOURCE_LINE_HEIGHT;
        assert_eq!(compact_source_limit(86.), SOURCE_LINE_HEIGHT);
        assert_eq!(compact_source_limit(second - 1.), SOURCE_LINE_HEIGHT);
        assert_eq!(compact_source_limit(second), 2. * SOURCE_LINE_HEIGHT);
        assert_eq!(compact_source_limit(450.), SOURCE_LIMIT);
    }

    #[test]
    fn the_copy_menu_gets_room_under_the_result_header() {
        let closed = PanelView::height_for("one line", Some("short result"), 0, false, PANEL_WIDTH);
        let open = PanelView::height_for("one line", Some("short result"), 0, true, PANEL_WIDTH);
        let menu_bottom = SOURCE_CHROME
            + source_height_for("one line", PANEL_WIDTH)
            + CONTROL_HEIGHT
            + RESULT_TOP
            + RESULT_HEADER_HEIGHT
            + COPY_MENU_GAP
            + COPY_MENU_HEIGHT;
        assert!(open > closed);
        assert!(open >= menu_bottom + COPY_MENU_GAP + FRAME);
        assert!(closed <= 760.0);
    }

    #[test]
    fn parallel_answers_get_room_below_the_primary_result() {
        // Three source lines keep the panel above its minimum height, so the difference is
        // exactly the room the answers asked for.
        let source = "one\nline\nhere";
        let alone = PanelView::height_for(source, Some("短结果"), 0, false, PANEL_WIDTH);
        let parallel = PanelView::height_for(source, Some("短结果"), 2, false, PANEL_WIDTH);
        assert_eq!(parallel - alone, 2.0 * ALTERNATIVE_ROOM);
        assert!(PanelView::height_for(source, Some("短结果"), 8, false, PANEL_WIDTH) <= 760.0);
    }

    #[test]
    fn the_panel_narrows_to_a_short_selection() {
        assert_eq!(PanelView::width_for("hello"), PANEL_MIN_WIDTH);
        assert_eq!(PanelView::width_for(&"x".repeat(400)), PANEL_WIDTH);
        // An empty source keeps the standard panel, so a fresh open does not jump.
        assert_eq!(PanelView::width_for(""), PANEL_WIDTH);
        assert_eq!(PanelView::width_for("   "), PANEL_WIDTH);
    }

    #[test]
    fn the_width_stays_between_its_bounds() {
        for text in ["a", "短句", &"x".repeat(400), &"字".repeat(200)] {
            let width = PanelView::width_for(text);
            assert!((PANEL_MIN_WIDTH..=PANEL_WIDTH).contains(&width), "{width}");
        }
    }

    #[test]
    fn a_narrow_panel_wraps_to_more_lines_than_a_wide_one() {
        let text = "The quick brown fox jumps over the lazy dog, again and again.".repeat(3);
        let narrow = source_height_for(&text, PANEL_MIN_WIDTH);
        let wide = source_height_for(&text, PANEL_WIDTH);
        assert!(narrow >= wide);
    }

    #[test]
    fn the_height_keeps_its_ceiling() {
        assert!(PanelView::height_for("", None, 0, false, PANEL_WIDTH) >= 220.0);
        let long = "长".repeat(2000);
        assert_eq!(
            PanelView::height_for(&long, Some(&long), 0, false, PANEL_WIDTH),
            SOURCE_CHROME
                + SOURCE_LIMIT
                + CONTROL_HEIGHT
                + RESULT_TOP
                + RESULT_HEADER_HEIGHT
                + RESULT_GAP
                + RESULT_HEIGHT_CAP
                + RESULT_BOTTOM
                + FRAME
                + 2.
        );
        assert_eq!(
            PanelView::height_for(&long, Some(&long), 1, false, PANEL_WIDTH),
            760.0
        );
    }
}
