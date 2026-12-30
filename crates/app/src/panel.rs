//! The floating panel: source editor, action bar and streamed result.

mod assistant;
use crate::theme as ui;
use assistant::Task;
use gpui::{
    AnyElement, App, Context, CursorStyle, ElementId, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, MouseButton, Render, ScrollHandle, Subscription, Window, actions, div, prelude::*,
    px, size,
};
use ribotran_core::config::{MODEL_SERVICE, Shortcut, ShortcutModifiers, TRANSLATE_ID, TextAction};
use ribotran_core::language;
use ribotran_core::service::ServiceKind;

use crate::components::{TextButton, TextButtonVariant, action_icon, glyph, tooltip};
use crate::glass;
use crate::picker::{Choice, Choices, Picker};
use crate::state::{
    AppState, CREDENTIAL_WAIT, CopyFeedback, CredentialAccess, PanelMode, ResultPhase,
};
use crate::text_area::TextArea;
use crate::theme::{
    BAR_HEIGHT, BAR_MAX_WIDTH, BAR_MIN_WIDTH, BAR_PADDING, CONTROL_HEIGHT, PANEL_MIN_WIDTH,
    PANEL_RADIUS, PANEL_WIDTH, PRIMARY_MOD, RESULT_FONT_SIZE, RESULT_LINE_HEIGHT, SHIFT_MOD,
    SOURCE_FONT_SIZE, SOURCE_LINE_HEIGHT, WINDOW_INSET, theme,
};

/// The result header's height; the copy button sits in it.
const RESULT_HEADER_HEIGHT: f32 = ui::COMPACT_HEIGHT;
const SOURCE_LIMIT: f32 = 220.;
const OPTIONS_HEIGHT: f32 = 48.;
const QUICK_TOP: f32 = 18.;
const QUICK_FOOTER: f32 = 60.;
const QUICK_INSET: f32 = 21.;
const CLOSE_SPACE: f32 = 44.;
const QUICK_WIDTH_DELTA: f32 = QUICK_INSET + CLOSE_SPACE - 2. * WINDOW_INSET;
const EDITOR_TOP: f32 = 15.;
const COMPACT_EDITOR_TOP: f32 = 10.;
const SOURCE_GAP: f32 = 10.;
const SOURCE_CHROME: f32 = DRAG_STRIP_HEIGHT + EDITOR_TOP + SOURCE_GAP;
const FRAME: f32 = 12.;
const RESULT_TOP: f32 = 12.;
const RESULT_GAP: f32 = 8.;
const RESULT_BOTTOM: f32 = 18.;
const TOOLS_HEADER: f32 = 34.;
const COPY_MENU_GAP: f32 = 6.0;
const COPY_MENU_WIDTH: f32 = if cfg!(windows) { 231. } else { 188. };
const COPY_MENU_HEIGHT: f32 = 74.0;
/// The space between the action bar's controls.
const BAR_GAP: f32 = 4.0;
/// The rule between the actions and the copy and read-aloud controls.
const BAR_RULE_WIDTH: f32 = 1.0;
/// The part of the panel's top padding that moves the window when dragged.
const DRAG_STRIP_HEIGHT: f32 = 12.0;

actions!(
    ribotran_panel,
    [
        HidePanel,
        Submit,
        StopRequest,
        NextAction,
        PreviousAction,
        CopyResult,
        CopyImage,
        OpenSettings,
        EditForeignLanguage,
        AskEditor,
        Explain,
        PreviousDraft,
        NextDraft,
    ]
);

/// Overrides live with the open text. Only Settings writes persistent preferences.
#[derive(Default)]
struct TranslationOptions {
    target: Option<String>,
    engine: Option<String>,
}

impl TranslationOptions {
    fn target(&self, settings: &ribotran_core::Settings, source: &str) -> String {
        self.target.clone().unwrap_or_else(|| {
            let (my, other) = settings.request_languages();
            if language::is_my_language(source, &my) {
                other
            } else {
                my
            }
        })
    }

    fn request_settings(
        &self,
        defaults: &ribotran_core::Settings,
        source: &str,
    ) -> ribotran_core::Settings {
        let mut request = defaults.clone();
        if let Some(target) = &self.target {
            let (my, _) = defaults.request_languages();
            if language::is_my_language(source, &my) {
                request.foreign_language.clone_from(target);
            } else {
                request.my_language.clone_from(target);
            }
        }
        if let Some(engine) = &self.engine {
            request.translate_service.clone_from(engine);
        }
        request
    }
}

pub struct PanelView {
    options: TranslationOptions,
    model: Entity<AppState>,
    editor: Entity<TextArea>,
    instruction: Entity<TextArea>,
    ai: assistant::Session,
    ai_started: bool,
    expanded_errors: Option<u64>,
    foreign_input: Entity<TextArea>,
    focus_handle: FocusHandle,
    bar_scroll: ScrollHandle,
    bar_generation: u64,
    action_scroll: ScrollHandle,
    shown_action: Option<usize>,
    result_scroll: ScrollHandle,
    last_revision: u64,
    scroll_result: Option<u64>,
    show_tools: bool,
    foreign_editing: bool,
    picker: Option<Entity<Picker>>,
    source_folded: bool,
    show_options: bool,
    custom_instruction: bool,
    /// Keeps the light/dark observer alive so the panel repaints when the system appearance
    /// changes while it is on screen.
    appearance_subscription: Option<Subscription>,
}

impl PanelView {
    pub fn new(model: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextArea::new("输入或选中要翻译的文字", px(SOURCE_LIMIT), cx));
        let instruction = cx.new(|cx| TextArea::new("", px(36.), cx));
        cx.observe(&instruction, |_, _, cx| cx.notify()).detach();

        let foreign_input = cx.new(|cx| TextArea::new("English", px(24.), cx));
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        cx.observe(&foreign_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        Self {
            model,
            options: TranslationOptions::default(),
            editor,
            instruction,
            ai: Default::default(),
            ai_started: false,
            expanded_errors: None,
            foreign_input,
            focus_handle: cx.focus_handle(),
            bar_scroll: ScrollHandle::new(),
            bar_generation: 0,
            action_scroll: ScrollHandle::new(),
            shown_action: None,
            result_scroll: ScrollHandle::new(),
            last_revision: 0,
            scroll_result: None,
            show_tools: false,
            foreign_editing: false,
            picker: None,
            source_folded: false,
            show_options: false,
            custom_instruction: false,
            appearance_subscription: None,
        }
    }

    /// Keep the window's appearance observer for as long as this view lives.
    pub fn watch_appearance(&mut self, subscription: Subscription) {
        self.appearance_subscription = Some(subscription);
    }

    pub fn prepare_panel(&mut self, folded: bool) {
        self.picker = None;
        self.source_folded = folded;
        self.show_options = false;
        self.custom_instruction = false;
        self.show_tools = false;
        self.foreign_editing = false;
    }

    pub fn has_overrides(&self) -> bool {
        self.options.target.is_some() || self.options.engine.is_some()
    }

    pub fn set_source(&mut self, text: String, cx: &mut Context<Self>) {
        self.options = TranslationOptions::default();
        self.prepare_panel(false);
        self.shown_action = None;
        self.editor
            .update(cx, |editor, cx| editor.set_text(text, cx));
        self.foreign_editing = false;
    }

    pub fn submit_now(&mut self, cx: &mut Context<Self>) {
        self.submit_text(cx);
    }

    pub fn editor_focus_handle(&self, cx: &App) -> FocusHandle {
        if self.model.read(cx).credentials == CredentialAccess::Pending {
            return self.focus_handle.clone();
        }
        self.editor.read(cx).focus_handle(cx)
    }

    fn submit_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submit_text(cx) {
            self.editor.read(cx).focus(window);
        }
    }

    fn submit_text(&mut self, cx: &mut Context<Self>) -> bool {
        let source = self.editor.read(cx).text().to_string();
        if source.trim().is_empty() {
            return false;
        }
        let mode = self
            .model
            .read(cx)
            .active_action()
            .map(|action| action.id.clone())
            .unwrap_or_else(|| TRANSLATE_ID.to_string());
        // While waiting for consent, keep the source editable on cancellation.
        // The original request folds it again only when it actually starts.
        if self.model.read(cx).credentials == CredentialAccess::Pending {
            self.source_folded = false;
        }
        self.model.update(cx, |state, cx| {
            let settings = if mode == TRANSLATE_ID {
                self.options.request_settings(&state.settings, &source)
            } else {
                state.settings.clone()
            };
            state.submit(source, mode, settings, cx);
        });
        true
    }

    fn hide_panel(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.foreign_editing {
            self.cancel_foreign(cx);
            window.focus(&self.focus_handle);
        } else if self.show_options {
            self.show_options = false;
            cx.notify();
        } else if self.ai.reply
            || self.custom_instruction
            || self
                .instruction
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            self.ai.reply = false;
            self.custom_instruction = false;
            window.focus(&self.focus_handle);
            cx.notify();
        } else {
            self.model.update(cx, |state, cx| state.hide_panel(cx));
        }
    }

    fn on_submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai.id.is_some()
            && self
                .instruction
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            self.send_instruction(window, cx);
        } else if self.foreign_editing {
            self.commit_foreign(window, cx);
        } else {
            self.submit_current(window, cx);
        }
    }

    fn stop_request(&mut self, _: &StopRequest, _window: &mut Window, cx: &mut Context<Self>) {
        if self.ai.pending.is_some() {
            self.ai.stop();
            cx.notify();
            return;
        }
        self.model.update(cx, |state, cx| state.stop(cx));
    }

    fn next_action(&mut self, _: &NextAction, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_action(true, window, cx);
    }

    fn previous_action(&mut self, _: &PreviousAction, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_action(false, window, cx);
    }

    fn cycle_action(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.foreign_editing || self.model.read(cx).is_streaming() {
            return;
        }
        self.source_folded = false;
        self.show_tools = true;
        self.show_options = false;
        self.model
            .update(cx, |state, cx| state.cycle_action(forward, cx));
        self.editor.read(cx).focus(window);
    }

    fn copy_result(&mut self, _: &CopyResult, window: &mut Window, cx: &mut Context<Self>) {
        self.model.update(cx, |state, cx| state.close_copy_menu(cx));
        let input = if self
            .instruction
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
        {
            &self.instruction
        } else {
            &self.editor
        };
        if input.read(cx).focus_handle(cx).is_focused(window)
            && let Some(text) = input.read(cx).selected_text()
        {
            self.model.update(cx, |state, cx| state.copy_text(text, cx));
            return;
        }
        self.model.update(cx, |state, cx| state.copy_result(cx));
    }

    fn copy_image(&mut self, _: &CopyImage, _window: &mut Window, cx: &mut Context<Self>) {
        self.model
            .update(cx, |state, cx| state.copy_result_image(cx));
    }

    fn open_settings(&mut self, _: &OpenSettings, _window: &mut Window, cx: &mut Context<Self>) {
        self.model.update(cx, |state, cx| state.open_settings(cx));
    }

    fn edit_foreign(
        &mut self,
        _: &EditForeignLanguage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.model.read(cx);
        if state.is_streaming()
            || state.active_action != TRANSLATE_ID
            || self.editor.read(cx).text().trim().is_empty()
            || self.picker.is_some()
        {
            return;
        }
        self.foreign_editing = false;
        self.custom_instruction = false;
        self.ai.reply = false;
        window.focus(&self.focus_handle);
        self.choose_target(gpui::point(px(150.), px(24.)), window, cx);
    }

    fn select_action(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).is_streaming() {
            return;
        }
        self.foreign_editing = false;
        self.model
            .update(cx, |state, cx| state.set_active_action(id, cx));
        self.editor.read(cx).focus(window);
    }

    fn choose_target(
        &mut self,
        origin: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.source_text(cx);
        let to = self.options.target(&self.model.read(cx).settings, &source);
        let choices = Choices::languages(&to, language::detect_lang(&source));
        // The keyboard shortcut can open the picker directly from a compact result.
        let options_were_visible = self.show_options;
        self.show_options = true;
        self.model.update(cx, |state, cx| state.close_copy_menu(cx));
        self.picker = Some(Picker::at(
            origin,
            choices,
            window,
            cx.listener(move |this, choice: &Option<String>, window, cx| {
                this.picker = None;
                this.show_options = options_were_visible;
                cx.notify();
                if let Some(value) = choice {
                    if value.is_empty() {
                        this.start_foreign(window, cx);
                        this.foreign_input
                            .update(cx, |input, cx| input.select_all(cx));
                    } else {
                        this.foreign_input
                            .update(cx, |input, cx| input.set_text(value, cx));
                        this.commit_foreign(window, cx);
                    }
                }
            }),
            cx,
        ));
        cx.notify();
    }

    fn choose_engine(
        &mut self,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.model.read(cx);
        if state.is_streaming() || state.active_action != TRANSLATE_ID {
            self.model.update(cx, |s, cx| s.open_writing_settings(cx));
            return;
        }
        let current = self
            .options
            .engine
            .as_ref()
            .unwrap_or(&state.settings.translate_service);
        let mut choices = Vec::new();
        if state.model_configured() || crate::local_ai::available() {
            let name = if state.model_configured() {
                state.settings.model.model.clone()
            } else {
                "本机 AI".into()
            };
            choices.push(
                Choice::new(MODEL_SERVICE, name)
                    .icon("icons/model.svg")
                    .checked(current == MODEL_SERVICE),
            );
        }
        for item in &state.settings.services {
            if item.kind != ServiceKind::Translate || item.id == MODEL_SERVICE {
                continue;
            }
            if let Some(def) = ribotran_core::service::definition(item.kind, &item.id) {
                let dictionary = item.id.ends_with("dict");
                choices.push(
                    Choice::new(&item.id, def.name)
                        .icon(if dictionary {
                            "icons/book.svg"
                        } else {
                            "icons/globe.svg"
                        })
                        .detail(if item.id == "ecdict" {
                            "离线"
                        } else {
                            "在线"
                        })
                        .checked(current == &item.id),
                );
            }
        }
        choices.push(Choice::new("", "管理翻译引擎…").icon("icons/settings.svg"));
        self.model.update(cx, |state, cx| state.close_copy_menu(cx));
        self.picker = Some(Picker::open(
            click,
            Choices::list(choices),
            window,
            cx.listener(|this, choice: &Option<String>, window, cx| {
                this.picker = None;
                cx.notify();
                let Some(id) = choice else {
                    return;
                };
                if id.is_empty() {
                    this.model.update(cx, |s, cx| s.open_settings_services(cx));
                    return;
                }
                let state = this.model.read(cx);
                let current = this
                    .options
                    .engine
                    .as_ref()
                    .unwrap_or(&state.settings.translate_service);
                if current != id && !state.is_streaming() {
                    this.options.engine =
                        (id != &state.settings.translate_service).then(|| id.clone());
                    this.show_options = false;
                    this.submit_current(window, cx);
                }
            }),
            cx,
        ));
        cx.notify();
    }

    fn start_foreign(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.model.read(cx);
        if state.is_streaming() {
            return;
        }
        let Some(action) = state.active_action() else {
            return;
        };
        if action.id != TRANSLATE_ID {
            return;
        }
        let source = self.editor.read(cx).text();
        if source.trim().is_empty() {
            return;
        }
        let value = self.options.target(&state.settings, source);
        self.foreign_input
            .update(cx, |input, cx| input.set_text(value, cx));
        self.show_options = true;
        self.foreign_editing = true;
        self.foreign_input.read(cx).focus(window);
        cx.notify();
    }

    fn commit_foreign(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.foreign_input.read(cx).text().trim().to_string();
        if value.is_empty() {
            self.cancel_foreign(cx);
            return;
        }
        let source = self.editor.read(cx).text();
        if language::is_my_language(source, &value) {
            self.model.update(cx, |state, cx| {
                state.set_toast("请选择与原文不同的目标语言".into(), cx)
            });
            return;
        }
        let defaults = &self.model.read(cx).settings;
        let changed = self.options.target(defaults, source) != value;
        let default_target = TranslationOptions::default().target(defaults, source);
        self.options.target = (value != default_target).then_some(value);
        self.foreign_editing = false;
        self.editor.read(cx).focus(window);
        if changed {
            self.show_options = false;
            self.submit_current(window, cx);
        }
        cx.notify();
    }

    fn cancel_foreign(&mut self, cx: &mut Context<Self>) {
        self.foreign_editing = false;
        cx.notify();
    }

    pub fn source_text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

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

    fn has_result_heading(&self, cx: &App) -> bool {
        let state = self.model.read(cx);
        self.ai.multiple()
            || state.active_action != TRANSLATE_ID
            || state.result.as_ref().is_some_and(|r| {
                !r.is_streaming()
                    && (r.stale(
                        self.editor.read(cx).text(),
                        &state.active_action,
                        &state.settings,
                    ) || r.alternatives.iter().any(|answer| answer.error.is_some())
                        || r.phase != ResultPhase::Completed)
            })
    }

    fn extra_height(&self, cx: &App) -> f32 {
        let options = if self.show_options {
            OPTIONS_HEIGHT
        } else {
            0.
        };
        let heading = if self.source_folded && self.has_result_heading(cx) {
            RESULT_HEADER_HEIGHT + RESULT_GAP
        } else {
            0.
        };
        self.assistant_height(cx) + options + heading
    }

    fn desired_height(&self, shaped_height: Option<f32>, cx: &App) -> f32 {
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
    fn sync_bounds(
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

impl Focusable for PanelView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_ai(cx);
        let hint = if self.ai.reply {
            "写下大意，如「周五前发你」"
        } else {
            "如「改成给客户的邮件」"
        };
        self.instruction
            .update(cx, |field, cx| field.set_placeholder(hint, cx));
        if self.model.read(cx).panel_mode == PanelMode::Bar {
            return self.render_bar(window, cx).into_any_element();
        }
        if self.model.read(cx).credentials == CredentialAccess::Pending {
            let theme = theme(window.appearance());
            return div()
                .key_context("Panel")
                .track_focus(&self.focus_handle)
                .on_action(cx.listener(Self::hide_panel))
                .relative()
                .size_full()
                .rounded(px(PANEL_RADIUS))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(glass::tint(&theme))
                .font_family(theme.ui_font.clone())
                .text_color(theme.text_primary)
                .text_size(px(ui::ROW_TITLE))
                .child(glass::horizon(&theme, PANEL_RADIUS))
                .child(crate::pine::activity("keychain-panel", theme.dark))
                .child(CREDENTIAL_WAIT)
                .child(div().absolute().top(px(12.)).right(px(10.)).child(
                    TextButton::icon_only("wait-close", "icons/close.svg", "关闭  Esc").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |s, cx| s.hide_panel(cx))
                        }),
                    ),
                ))
                .into_any_element();
        }
        self.render_panel(window, cx)
    }
}

impl PanelView {
    fn render_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.model.read(cx);
        let settings = &state.settings;
        let result = &state.result;
        let panel_width = state.panel_width;
        let active_id = state
            .active_action()
            .map(|action| action.id.clone())
            .unwrap_or_else(|| TRANSLATE_ID.to_string());
        let copy_feedback = state.copy_feedback;
        let copy_menu_open = state.copy_menu_open;
        let action_engine =
            crate::writing::for_action(settings, !state.api_key.is_empty(), &active_id);
        let configured =
            action_engine.is_some() || (active_id == TRANSLATE_ID && state.is_configured());
        let toast = state.toast.clone();

        let theme = theme(window.appearance());
        let source = self.editor.read(cx).text().to_string();
        let show_foreign = active_id == TRANSLATE_ID && !source.trim().is_empty();
        let streaming = state.is_streaming();
        let waiting = result.as_ref().filter(|r| {
            state.panel_mode == PanelMode::Full
                && r.is_streaming()
                && r.text.is_empty()
                && r.alternatives.is_empty()
                && self.ai.id.is_none()
                && copy_feedback.is_none()
        });
        let waiting_id = waiting.map(|r| r.id);
        let stale = result
            .as_ref()
            .map(|result| result.stale(&source, &active_id, settings))
            .unwrap_or(false);
        let copyable = result.as_ref().is_some_and(|result| result.is_copyable());
        let configuration_failed = result.as_ref().is_some_and(|result| {
            matches!(
                &result.phase,
                ResultPhase::Failed(error) if error.is_configuration_error()
            )
        });

        #[cfg(target_os = "macos")]
        let available = state.selection_panel.map(|p| p.available_height() as f32);
        #[cfg(not(target_os = "macos"))]
        let available: Option<f32> = None;
        #[cfg(target_os = "macos")]
        let move_button = state
            .selection_panel
            .and_then(|p| p.can_move_down())
            .map(|down| {
                let label = if down { "移到底部" } else { "移到顶部" };
                TextButton::icon_only(
                    "move-reader",
                    if down {
                        "icons/arrow-down.svg"
                    } else {
                        "icons/arrow-up.svg"
                    },
                    label,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model.update(cx, |state, cx| {
                        if let Some(panel) = state.selection_panel.as_mut() {
                            panel.flip_overlay();
                            state.close_copy_menu(cx);
                            cx.notify();
                        }
                    });
                }))
            });
        #[cfg(not(target_os = "macos"))]
        let move_button: Option<TextButton> = None;
        let overlay = move_button.is_some();
        let (quick_move, reader_move) = if self.source_folded {
            (move_button, None)
        } else {
            (None, move_button)
        };
        // A selection can leave only a shallow strip above or below it.
        // Start in the result instead of opening onto a clipped source editor.
        let minimum = if self.source_folded {
            Self::folded_height_for(Some(""), 0, panel_width)
        } else {
            Self::height_for(&source, Some(""), 0, copy_menu_open, panel_width)
        };
        let compact =
            !self.source_folded && (overlay || available.is_some_and(|height| height < minimum));
        let reader = compact && !self.show_tools && !self.show_options;
        let folded = self.source_folded && !reader;
        let result_top = if folded {
            QUICK_TOP
        } else if reader {
            6.
        } else {
            RESULT_TOP
        };
        let heading = !folded || self.has_result_heading(cx);
        let result_width = if folded {
            panel_width - QUICK_WIDTH_DELTA
        } else {
            panel_width
        };
        if (reader || folded) && self.editor.read(cx).focus_handle(cx).is_focused(window) {
            // Keep Escape and Copy routed to the panel while the editor is hidden.
            window.focus(&self.focus_handle);
        }
        // A user reading an earlier paragraph must not be pulled to the end
        // by each streamed chunk or by an alternative translation arriving.
        let result_id = result.as_ref().map(|r| r.id);
        if self.scroll_result != result_id {
            self.scroll_result = result_id;
            self.result_scroll.set_offset(Default::default());
        }
        if let Some(result) = result
            && result.revision != self.last_revision
        {
            self.last_revision = result.revision;
            if available.is_none() && result.is_streaming() {
                self.result_scroll.scroll_to_bottom();
            }
        }

        let (control_label, control_icon) = if streaming {
            (format!("停止 {PRIMARY_MOD}."), "icons/stop.svg")
        } else if configuration_failed {
            (format!("模型设置 {PRIMARY_MOD},"), "icons/settings.svg")
        } else if result.is_some() && !stale {
            let label = if active_id == TRANSLATE_ID {
                "重新翻译"
            } else {
                "重新执行"
            };
            (format!("{label}  ↵"), "icons/retry.svg")
        } else {
            let label = if active_id == TRANSLATE_ID {
                "翻译"
            } else {
                "执行"
            };
            (format!("{label}  ↵"), "icons/arrow-right.svg")
        };
        let control_enabled = streaming || configuration_failed || !source.trim().is_empty();

        let (body, shaped_height) = result
            .as_ref()
            .filter(|r| !r.text.is_empty() && waiting_id.is_none())
            .map(|r| {
                let text = if r.is_streaming() {
                    format!("{}▍", r.text)
                } else {
                    r.text.clone()
                };
                let (body, height) = result_display(text, result_width, &theme, window);
                let primary_only = folded
                    && r.note().is_none()
                    && r.visible_answers(self.expanded_errors == Some(r.id))
                        .next()
                        .is_none();
                (Some(body), height.filter(|_| primary_only))
            })
            .unwrap_or_default();
        cx.defer_in(window, move |this, window, cx| {
            this.sync_bounds(shaped_height, window, cx)
        });
        let source_limit = available
            .filter(|_| compact)
            .map(compact_source_limit)
            .unwrap_or(SOURCE_LIMIT);
        self.editor
            .update(cx, |editor, cx| editor.set_max_height(px(source_limit), cx));
        let state = self.model.read(cx);
        let result = &state.result;
        let settings = &state.settings;
        let actions = &settings.actions;
        // Reveal a keyboard-selected action once. Let the user scroll freely
        // while streamed content and other parts of the panel keep updating.
        let active_index = actions.iter().position(|a| a.id == active_id);
        if self.shown_action != active_index {
            self.shown_action = active_index;
            if let Some(index) = active_index {
                self.action_scroll.scroll_to_item(index);
            }
        }
        let translate_shortcut = settings.shortcut.as_ref().map(shortcut_glyphs);

        let (copy_label, copy_icon): (String, &str) = match copy_feedback {
            Some(CopyFeedback::Text) => ("已复制".into(), "icons/check.svg"),
            Some(CopyFeedback::Image) => ("已复制图片".into(), "icons/check.svg"),
            Some(CopyFeedback::ImageTooLong) => ("图片过长".into(), "icons/info.svg"),
            None if stale && result.is_some() => ("复制上次结果".into(), "icons/copy.svg"),
            None => (format!("复制 {PRIMARY_MOD}C"), "icons/copy.svg"),
        };
        let show_copy = copyable || copy_feedback.is_some();
        let engine = self
            .options
            .engine
            .as_deref()
            .unwrap_or(&settings.translate_service);
        let copy_controls = || {
            glass::primary(
                &theme,
                if folded {
                    ui::BUTTON_HEIGHT * 0.5
                } else {
                    RESULT_HEADER_HEIGHT * 0.5
                },
            )
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(px(if folded {
                ui::BUTTON_HEIGHT
            } else {
                RESULT_HEADER_HEIGHT
            }))
            .text_size(px(ui::CAPTION))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.selected_ink)
            .child(
                div()
                    .id("copy-result")
                    .h_full()
                    .w(px(if folded { 46. } else { 36. }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(tooltip(copy_label.clone()))
                    .when(copyable, |element| {
                        element
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .active(|s| s.opacity(ui::PRESS))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.model.update(cx, |state, cx| state.copy_result(cx));
                            }))
                    })
                    .child(glyph(copy_icon, 16., theme.selected_ink)),
            )
            .when(copyable && !folded, |row| {
                row.child(
                    div()
                        .w(px(1.))
                        .h(px(14.))
                        .bg(theme.selected_ink.alpha(0.32)),
                )
                .child(
                    div()
                        .id("copy-menu-toggle")
                        .tooltip(tooltip("更多复制方式"))
                        .h_full()
                        .w(px(26.))
                        .pr(px(2.))
                        .rounded(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(copy_menu_open, |s| s.bg(theme.selected_ink.alpha(0.12)))
                        .hover(|style| style.bg(theme.selected_ink.alpha(0.15)))
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.model
                                .update(cx, |state, cx| state.toggle_copy_menu(cx));
                        }))
                        .child(glyph(
                            if copy_menu_open {
                                "icons/chevron-up.svg"
                            } else {
                                "icons/chevron-down.svg"
                            },
                            13.,
                            theme.selected_ink,
                        )),
                )
            })
        };
        let speak_button = || {
            copyable.then(|| {
                TextButton::icon_only("speak-result", "icons/listen.svg", "朗读结果").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |state, cx| state.speak_result(cx));
                    }),
                )
            })
        };
        let collect_button = || {
            (copyable && !settings.collection_service.is_empty()).then(|| {
                TextButton::icon_only("collect-result", "icons/bookmark.svg", "收藏结果").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |state, cx| state.collect_result(cx));
                    }),
                )
            })
        };
        let (service_label, show_assistant_engine) = if active_id == TRANSLATE_ID
            && engine != MODEL_SERVICE
        {
            (
                Some(settings.service_label(ServiceKind::Translate, engine)),
                true,
            )
        } else if let Some(action) =
            action_engine.filter(|s| *s != ribotran_core::config::WritingService::Model)
        {
            (
                Some(action.label().into()),
                crate::writing::resolve(settings, !state.api_key.is_empty(), true) != action_engine,
            )
        } else {
            let name = settings.model.model.trim();
            (
                Some(if name.is_empty() {
                    "选择引擎".into()
                } else {
                    name.into()
                }),
                crate::writing::resolve(settings, !state.api_key.is_empty(), true) != action_engine,
            )
        };

        let failures = result.as_ref().and_then(|r| {
            let mut errors = r.alternatives.iter().filter(|a| a.error.is_some());
            let first = errors.next()?;
            let label = match errors.count() {
                0 => format!("{} 异常", first.label),
                n => format!("{} 等 {} 项异常", first.label, n + 1),
            };
            (r.phase == ResultPhase::Completed && !stale).then_some((r.id, label))
        });
        let expanded = self.expanded_errors;
        let failure_button = failures.map(|(id, label)| {
            let open = expanded == Some(id);
            let marker = if open {
                "icons/chevron-up.svg"
            } else {
                "icons/chevron-down.svg"
            };
            div()
                .id("service-failures")
                .cursor_pointer()
                .text_size(px(ui::CAPTION))
                .text_color(theme.text_secondary)
                .rounded(px(ui::INNER_RADIUS))
                .px(px(5.))
                .hover(|s| s.bg(theme.surface_dim))
                .flex()
                .items_center()
                .gap_1()
                .min_w(px(0.))
                .child(div().truncate().child(label))
                .child(glyph(marker, 13., theme.text_secondary))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.expanded_errors = (!open).then_some(id);
                    cx.notify();
                }))
        });

        let control = || {
            TextButton::icon_only("control",control_icon,control_label.clone())
                            .variant(if configuration_failed || (control_enabled && !streaming && result.is_none()) {TextButtonVariant::Primary} else if folded {TextButtonVariant::Plain} else {TextButtonVariant::Control})
                            .disabled(!control_enabled)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let model = this.model.read(cx);
                                let streaming = model.is_streaming();
                                let configuration_failed = model.result.as_ref().is_some_and(|result| {
                                    matches!(&result.phase, ResultPhase::Failed(error) if error.is_configuration_error())
                                });
                                if streaming {
                                    this.model.update(cx, |state, cx| state.stop(cx));
                                } else if configuration_failed {
                                    this.model.update(cx, |state, cx| state.open_settings(cx));
                                } else {
                                    this.submit_current(window, cx);
                                }
                            }))
        };
        let more = || {
            TextButton::icon_only(
                if self.show_options {
                    "hide-options"
                } else {
                    "more"
                },
                "icons/more.svg",
                "语言、引擎与设置",
            )
            .selected(self.show_options)
            .on_click(cx.listener(|this, _, window, cx| {
                this.show_options = !this.show_options;
                this.foreign_editing = false;
                this.custom_instruction = false;
                this.ai.reply = false;
                window.focus(&this.focus_handle);
                this.model.update(cx, |s, cx| s.close_copy_menu(cx));
                cx.notify();
            }))
        };
        let fold_source = || {
            TextButton::icon_only(
                "fold-source",
                if folded {
                    "icons/pen.svg"
                } else {
                    "icons/chevron-up.svg"
                },
                if folded {
                    "编辑原文"
                } else {
                    "收起原文"
                },
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.source_folded = !this.source_folded;
                this.ai_started = true;
                this.show_tools = !this.source_folded;
                this.foreign_editing = false;
                this.show_options = false;
                this.model.update(cx, |s, cx| s.close_copy_menu(cx));
                if this.source_folded {
                    window.focus(&this.focus_handle);
                } else {
                    this.editor.read(cx).focus(window);
                }
                cx.notify();
            }))
        };
        let editor_focus = self.editor.read(cx).focus_handle(cx).is_focused(window);
        let panel = div()
            .key_context("Panel")
            .track_focus(&self.focus_handle)
            .flex().flex_col().size_full()
            .bg(glass::tint(&theme))
            .font_family(theme.ui_font.clone())
            .text_color(theme.text_primary)
            .rounded(px(PANEL_RADIUS))
            .border_1()
            .border_color(theme.surface.alpha(if theme.dark { 0.28 } else { 0.68 }))
            .overflow_hidden().relative()
            .child(glass::horizon(&theme, PANEL_RADIUS - 1.))
            .on_action(cx.listener(Self::hide_panel))
            .on_action(cx.listener(Self::on_submit))
            .on_action(cx.listener(Self::stop_request))
            .on_action(cx.listener(Self::next_action))
            .on_action(cx.listener(Self::previous_action))
            .on_action(cx.listener(Self::copy_result))
            .on_action(cx.listener(Self::copy_image))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::edit_foreign))
            .on_action(cx.listener(|this,_:&AskEditor,window,cx|{
                if this.ai.id.is_some() {
                    this.custom_instruction = false;
                    this.toggle_prompt(false,window,cx);
                }
            }))
            .on_action(cx.listener(|this,_:&Explain,_,cx|this.toggle_reading(cx)))
            .on_action(cx.listener(|this,_:&PreviousDraft,_,cx|this.step(-1,cx)))
            .on_action(cx.listener(|this,_:&NextDraft,_,cx|this.step(1,cx)))
            .when(!reader && !folded, |panel|panel.child(
                    glass::pane(&theme)
                        .mt(px(DRAG_STRIP_HEIGHT))
                        .mx(px(FRAME))
                        .mb(px(SOURCE_GAP))
                        .flex_shrink_0()
                        .flex().flex_col()
                        .when(editor_focus, |el| el.child(
                            div().absolute().inset_0().rounded(px(ui::PANE_RADIUS))
                                .border_1().border_color(theme.accent.opacity(0.32))
                        ))
                        .child(
                            div()
                        .flex_shrink_0()
                        .pl(px(WINDOW_INSET - FRAME))
                        .pr(px(CLOSE_SPACE - FRAME))
                        .pt(px(if compact { COMPACT_EDITOR_TOP } else { EDITOR_TOP }))
                        .text_size(px(SOURCE_FONT_SIZE))
                        .line_height(px(SOURCE_LINE_HEIGHT))
                        .font_family(theme.ui_font.clone())
                        .text_color(theme.text_primary)
                        .cursor_text()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.editor.read(cx).focus(window);
                                this.model.update(cx, |state, cx| state.close_copy_menu(cx));
                            }),
                        )
                        .child(self.editor.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .h(px(CONTROL_HEIGHT))
                        .px(px(10.))
                        .flex().items_center().justify_between().gap_3()
                        .child(
                            glass::rail(&theme)
                                .min_w(px(0.))
                                .child(
                                    div().id("panel-actions")
                                        .track_scroll(&self.action_scroll)
                                        .flex().items_center().gap(px(2.))
                                        .overflow_x_scroll()
                                        .children(actions.iter().map(|action| {
                                            let id = action.id.clone();
                                            action_button(action)
                                                .variant(TextButtonVariant::Segment)
                                                .selected(action.id == active_id)
                                                .disabled(streaming)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.select_action(id.clone(), window, cx)
                                                }))
                                        })),
                                ),
                        )
                        .child(div().flex().items_center().flex_shrink_0().gap(px(5.))
                            .when(!source.is_empty(),|row|row
                                .child(TextButton::icon_only("listen-original","icons/listen.svg","朗读原文")
                                    .on_click(cx.listener(|this,_,_,cx|{
                                        let text = this.source_text(cx);
                                        this.model.update(cx,|s,cx|s.speak_text(text,cx));
                                    })))
                                .when(result.is_some(),|row|row.child(fold_source())))
                            .child(more())
                            .child(control()))
                ))
            )
            .child(
                (if folded {
                    div().relative().pl(px(QUICK_INSET)).pr(px(CLOSE_SPACE))
                } else {
                    glass::pane(&theme)
                        .mx(px(FRAME)).mb(px(FRAME))
                        .when(reader, |el| el.mt(px(DRAG_STRIP_HEIGHT)))
                        .px(px(WINDOW_INSET - FRAME))
                        .pb(px(if reader { 6. } else { RESULT_BOTTOM }))
                })
                    .flex_1().min_h(px(0.))
                    .pt(px(result_top))
                    .flex().flex_col()
                    .when(heading && (waiting_id.is_none() || (reader && overlay)), |el| el.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .h(px(RESULT_HEADER_HEIGHT)).flex_shrink_0()
                            .child(
                                div()
                                    .min_w(px(0.)).text_size(px(ui::LABEL))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.accent_text)
                                    .flex().items_center().gap(px(7.))
                                    .when(!reader, |el| el.child(glyph(self.result_icon(&active_id), 16., theme.accent_text)))
                                    .child(div().min_w(px(0.)).truncate().child(if let Some(result) = result {
                                        if stale && !result.is_streaming() {
                                            "上次结果 · 待更新".to_string()
                                        } else if self.ai.multiple() {
                                            self.ai.title()
                                        } else if waiting_id.is_some() {
                                            if active_id == TRANSLATE_ID { "译文".into() } else { "结果".into() }
                                        } else if result.is_streaming() && active_id == TRANSLATE_ID {
                                            "正在翻译…".into()
                                        } else if self.ai.id.is_some() && active_id == TRANSLATE_ID {
                                            "译文".into()
                                        } else {
                                            result.title()
                                        }
                                    } else {
                                        "结果".to_string()
                                    }))
                                    .when(reader, |row| row.child(TextButton::icon_only("selection-tools", "icons/pen.svg","编辑原文与切换引擎")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_tools = true;
                                            this.source_folded=false;
                                            cx.notify();
                                        })))
                                        .when_some(reader_move, |row, button| row.child(button)))
                                    .when_some(failure_button, |el, button| el.child(button)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1().flex_shrink_0()
                                    .when(self.ai.multiple(),|el|el
                                        .child(self.draft_button(-1,cx))
                                        .child(self.draft_button(1,cx)))
                                    .when(!folded, |row| row
                                        .when_some(collect_button(), |element,button|element.child(button))
                                        .when_some(speak_button(), |element,button|element.child(button))
                                        .when(show_copy, |element| element.child(copy_controls())))
                                    .when(reader, |row| row.child(TextButton::icon_only("reader-close", "icons/close.svg", "关闭")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.model.update(cx, |state,cx| state.hide_panel(cx));
                                        })))),
                            ),
                    )
                    )
                    .when_some(waiting_id, |el, id| {
                        let label = if active_id == TRANSLATE_ID { "翻译中" } else { "处理中" };
                        el.child(crate::pine::waiting(("panel-wait", id), label, &theme))
                    })
                    .when(waiting_id.is_none(), |el| el.child(
                        div()
                            .when(heading,|row|row.mt(px(RESULT_GAP)))
                            .flex_1()
                            .min_h(px(0.))
                            .id("result-scroll")
                            .overflow_y_scroll()
                            .track_scroll(&self.result_scroll)
                            .font_family(theme.serif_font.clone())
                            .text_size(px(RESULT_FONT_SIZE))
                            .line_height(px(RESULT_LINE_HEIGHT))
                            .text_color(theme.text_primary)
                            .when(result.is_none(), |element| {
                                element
                                    .font_family(theme.ui_font.clone())
                                    .text_size(px(13.))
                                    .line_height(px(21.))
                                    .text_color(theme.text_secondary)
                                    .child(if configured {
                                        match &translate_shortcut {
                                            Some(keys) => {
                                                format!("选中文字后按 {keys}，或在上方输入。")
                                            }
                                            None => "在上方输入要翻译的文字。".to_string(),
                                        }
                                    } else {
                                        format!("按 {PRIMARY_MOD}, 选择 Google 翻译或配置自己的模型。")
                                    })
                                    .when(configured && source.is_empty() && active_id == TRANSLATE_ID,|el|el.child(
                                        div().mt(px(5.)).text_color(theme.accent_text).id("try-sample").cursor_pointer()
                                            .on_click(cx.listener(|this,_,window,cx|{
                                                this.set_source("I’m on the fence about the proposal. Can we talk it through tomorrow?".into(),cx);
                                                this.submit_current(window,cx);
                                            })).flex().items_center().gap_2()
                                            .child(glyph("icons/play.svg", 12., theme.accent_text))
                                            .child("试译一句   I’m on the fence about the proposal…")))
                            })
                            .when_some(result.as_ref(), |element, result| {
                                // The note belongs to the result, so it scrolls with it and sits
                                // directly under the title when there is no text to show.
                                element
                                    .children(body)
                                    .when(result.text.is_empty() && result.is_streaming(),|el|el.child(crate::pine::activity(("parallel-wait",result.id), theme.dark)))
                                    .when_some(self.note(&theme,cx),|el,note|el.child(note))
                                    .when_some(result.note(), |element, note| {
                                        element.child(
                                            div()
                                                .mt(px(8.))
                                                .font_family(theme.ui_font.clone())
                                                .text_size(px(12.))
                                                .line_height(px(19.))
                                                .text_color(theme.text_secondary)
                                                .child(note),
                                        )
                                    })
                                    .children(result.visible_answers(expanded == Some(result.id)).cloned().map(
                                        |answer| {
                                            div()
                                                .mt(px(16.))
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .font_family(theme.ui_font.clone())
                                                        .text_size(px(ui::CAPTION))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme.text_secondary)
                                                        .child(answer.label),
                                                )
                                                .child(match answer.error {
                                                    Some(error) => div()
                                                        .font_family(theme.ui_font.clone())
                                                        .text_size(px(12.))
                                                        .line_height(px(19.))
                                                        .text_color(theme.text_secondary)
                                                        .child(error)
                                                        .into_any_element(),
                                                    None => div()
                                                        .text_size(px(RESULT_FONT_SIZE))
                                                        .line_height(px(RESULT_LINE_HEIGHT))
                                                        .child(result_display(answer.text, result_width, &theme, window).0)
                                                        .into_any_element(),
                                                })
                                        },
                                    ))
                            }),
                    ))
            .when(copy_menu_open, |element| {
                let menu_backdrop_top = result_top + RESULT_HEADER_HEIGHT;
                let strip = if !reader && self.ai.id.is_some() { self.strip_height(cx) } else { 0. };
                let menu_row = if reader { 26. } else { 30. };
                let first_row = if stale && result.is_some() {
                    "复制上次结果"
                } else {
                    "复制结果"
                };
                element
                    // Draw above the assistant strip as well as the result so the first
                    // outside click dismisses the menu without executing another action.
                    .child(gpui::deferred(div().absolute()
                        .top(px(menu_backdrop_top)).left(px(-FRAME)).right(px(-FRAME))
                        .bottom(px(-FRAME - strip))
                    .child(
                        div()
                            .id("copy-menu-backdrop")
                            .absolute().inset_0()
                            .occlude()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |state, cx| state.close_copy_menu(cx));
                                }),
                            ),
                    )
                    .child(
                        glass::pane(&theme)
                            .id("copy-menu")
                            // Keep the dismiss backdrop from consuming presses on menu rows.
                            .occlude()
                            .absolute()
                            .top(px(COPY_MENU_GAP))
                            .right(px(WINDOW_INSET))
                            .w(px(COPY_MENU_WIDTH))
                            .p(px(if reader { 4. } else { 6. }))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .bg(theme.background)
                            .child(
                                div()
                                    .id("copy-menu-result")
                                    .h(px(menu_row))
                                    .pl(px(10.))
                                    .pr(px(6.))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .rounded(px(ui::RADIUS))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .hover(|style| style.bg(theme.surface_dim).cursor_pointer())
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.model.update(cx, |state, cx| {
                                                state.copy_result(cx)
                                            });
                                        }),
                                    )
                                    .child(div().flex().items_center().gap_2()
                                        .child(glyph("icons/copy.svg", 15., theme.accent_text))
                                        .child(first_row))
                                    .child(key_cap(format!("{PRIMARY_MOD}C"), &theme)),
                            )
                            .child(
                                div()
                                    .id("copy-menu-image")
                                    .h(px(menu_row))
                                    .pl(px(10.))
                                    .pr(px(6.))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .rounded(px(ui::RADIUS))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .hover(|style| style.bg(theme.surface_dim).cursor_pointer())
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.model.update(cx, |state, cx| {
                                                state.copy_result_image(cx)
                                            });
                                        }),
                                    )
                                    .child(div().flex().items_center().gap_2()
                                        .child(glyph("icons/picture.svg", 15., theme.accent_text))
                                        .child("复制图片"))
                                    .child(key_cap(copy_image_glyphs(), &theme)),
                            ),
                    )))
            })
            )
            .when(folded, |root|root.child(
                div().flex().flex_shrink_0().items_center().justify_between()
                    .px(px(FRAME + 2.)).h(px(QUICK_FOOTER)).pb(px(2.))
                    .child(glass::rail(&theme)
                        .child(fold_source())
                        .when_some(speak_button(),|row,button|row.child(button))
                        .when_some(collect_button(),|row,button|row.child(button))
                        .when(self.ai.id.is_some(), |row|row
                            .child(div().mx(px(4.)).w(px(1.)).h(px(14.)).bg(theme.text_secondary.alpha(0.23)))
                            .child(TextButton::icon_only("read-note","icons/book.svg",format!("读懂原文  {PRIMARY_MOD}E"))
                                .selected(self.ai.pending == Some(Task::Read) || (!self.ai.collapsed && (self.ai.note.is_some() || self.ai.alternative.is_some())))
                                .on_click(cx.listener(|this,_,_,cx|this.toggle_reading(cx))))
                            .child(TextButton::icon_only(if self.custom_instruction {"hide-edits"} else {"custom-edit"},"icons/model.svg",format!("改写与语气  {PRIMARY_MOD}K"))
                                .selected(self.custom_instruction)
                                .on_click(cx.listener(|this,_,window,cx|this.toggle_prompt(false,window,cx))))
                            .child(TextButton::icon_only(if self.ai.reply {"hide-reply"}else{"quick-reply"},"icons/reply.svg","帮我回")
                                .selected(self.ai.reply)
                                .on_click(cx.listener(|this,_,window,cx|this.toggle_prompt(true,window,cx))))
                        ))
                    .child(div().flex().items_center().gap(px(7.))
                        .when_some(quick_move,|row,button|row.child(button))
                        .when(streaming || stale || !copyable,|row|row.child(control()))
                        .when(show_copy,|row|row.child(copy_controls()))
                        .child(more()))
            ))
            .when(!reader && self.ai.id.is_some() && self.strip_height(cx)>0., |el|el.child(self.editor_strip(&theme,show_assistant_engine,window,cx)))
            .when(self.show_options, |el|el.child(self.options_row(&source,show_foreign,service_label,&theme,cx)))
            .when(!reader,|el|el.child(div().absolute().top(px(if folded { 12. } else { 16. })).right(px(if folded {10.}else{15.}))
                .child(TextButton::icon_only("panel-close","icons/close.svg","关闭  Esc")
                    .on_click(cx.listener(|this,_,_,cx|this.model.update(cx,|s,cx|s.hide_panel(cx)))))))
            .children(self.picker.clone())
            // Last, so it paints over the source area rather than under it: GPUI draws
            // siblings in order, and an absolute child placed earlier is still covered by
            // an opaque one placed later.
            .when_some(toast, |element, toast| {
                element.child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .left(px(WINDOW_INSET))
                        .right(px(WINDOW_INSET))
                        .flex()
                        .justify_center()
                        .child(
                            glass::raised(&theme, 16.)
                                .px(px(12.))
                                .py(px(6.))
                                .bg(theme.background)
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.accent_text)
                                .child(toast),
                        ),
                )
            })
            // The panel has no title bar and the source block's padding is the only chrome
            // at its top, so that strip is the handle. It sits above everything: the press
            // is handed to the window server instead of reaching whatever is underneath.
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .right(px(0.))
                    .h(px(DRAG_STRIP_HEIGHT))
                    .flex().items_center().justify_center()
                    .child(div().w(px(36.)).h(px(3.)).rounded(px(1.5)).bg(theme.text_secondary.alpha(0.30)))
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _, window, cx| {
                            // A manual drag hands placement back to the user.
                            #[cfg(target_os = "macos")]
                            _this.model.update(cx, |state, _| state.selection_panel = None);
                            if let Some(view) = crate::native_window::native_view(window) {
                                crate::native_window::start_dragging(view);
                            }
                            cx.stop_propagation();
                        }),
                    ),
            );
        if !reader && let Some(height) = available {
            let minimum = minimum + self.extra_height(cx);
            if compact || height < minimum {
                let scroll = div()
                    .id("selection-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .child(panel.min_h(px(minimum)));
                return div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(glass::tint(&theme))
                    .rounded(px(PANEL_RADIUS))
                    .overflow_hidden()
                    .when(compact, |column| {
                        column.child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .px(px(WINDOW_INSET))
                                .h(px(TOOLS_HEADER))
                                .items_center()
                                .child(
                                    TextButton::icon_only(
                                        "selection-reader",
                                        "icons/previous.svg",
                                        "返回译文",
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.show_tools = false;
                                            this.source_folded = true;
                                            this.show_options = false;
                                            this.foreign_editing = false;
                                            this.model
                                                .update(cx, |state, cx| state.close_copy_menu(cx));
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                    })
                    .child(scroll)
                    .into_any_element();
            }
        }
        panel.into_any_element()
    }
}

impl PanelView {
    /// The action bar is the panel in its smallest form: one row that sits beside the
    /// selection, carrying the configured actions and the two things most likely wanted
    /// next — copy and read aloud. It never takes the keyboard, so it stays a passing
    /// layer over the document the user is reading.
    fn render_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (actions, copied) = {
            let state = self.model.read(cx);
            if self.bar_generation != state.panel_generation {
                self.bar_generation = state.panel_generation;
                self.bar_scroll.set_offset(Default::default());
            }
            (
                state.settings.actions.clone(),
                state.copy_feedback.is_some(),
            )
        };
        let theme = theme(window.appearance());
        let width = Self::bar_width_for(&actions);
        let trailing = BAR_PADDING + ui::BAR_BUTTON * 2. + BAR_GAP * 2.;
        let divider = width - trailing - BAR_RULE_WIDTH * 0.5;
        let available = width - trailing - BAR_RULE_WIDTH - BAR_GAP - BAR_PADDING;
        let (page_width, pages) = bar_pages(&actions, available);
        let page_count = pages.len();
        let arrow = |next: bool| {
            let (id, icon, hint) = if next {
                ("bar-next", "icons/next.svg", "下一组动作")
            } else {
                ("bar-previous", "icons/previous.svg", "上一组动作")
            };
            TextButton::icon_only(id, icon, hint)
                .variant(TextButtonVariant::Bar)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let at = (-f32::from(this.bar_scroll.offset().x) / page_width).round() as usize;
                    let step = if next { 1 } else { page_count - 1 };
                    this.bar_scroll.scroll_to_item((at + step) % page_count);
                    cx.notify();
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(BAR_GAP))
            // The non-activating bar does not always get a viewport resize event.
            .w(px(width))
            .h(px(BAR_HEIGHT))
            .px(px(BAR_PADDING))
            .bg(glass::tint(&theme))
            .font_family(theme.ui_font.clone())
            .rounded(px(PANEL_RADIUS))
            .overflow_hidden()
            .relative()
            .child(crate::pine::bar(&theme, divider))
            // Whole pages for mouse users, with native horizontal scrolling on a trackpad.
            .when(page_count > 1, |el| el.child(arrow(false)))
            .child(
                div()
                    .id("bar-actions")
                    .w(px(page_width))
                    .flex_shrink_0()
                    .track_scroll(&self.bar_scroll)
                    .flex()
                    .overflow_x_scroll()
                    .children(pages.into_iter().map(|page| {
                        div()
                            .w(px(page_width))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(BAR_GAP))
                            .children(page.iter().map(|action| {
                                let id = action.id.clone();
                                action_button(action)
                                    .variant(TextButtonVariant::Bar)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.model.update(cx, |state, cx| {
                                            state.choose_action_from_bar(id.clone(), cx)
                                        });
                                    }))
                            }))
                    })),
            )
            .when(page_count > 1, |el| el.child(arrow(true)))
            .child(div().flex_shrink_0().w(px(BAR_RULE_WIDTH)))
            .child(
                TextButton::icon_only(
                    "bar-copy",
                    if copied {
                        "icons/check.svg"
                    } else {
                        "icons/copy.svg"
                    },
                    if copied { "已复制" } else { "复制原文" },
                )
                .variant(TextButtonVariant::Bar)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model
                        .update(cx, |state, cx| state.copy_bar_selection(cx));
                })),
            )
            .child(
                TextButton::icon_only("bar-speak", "icons/listen.svg", "朗读原文")
                    .variant(TextButtonVariant::Bar)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model
                            .update(cx, |state, cx| state.speak_bar_selection(cx));
                    })),
            )
    }
}

/// The shortcut the way this platform writes key caps: `option+a` reads as 「⌥A」 on macOS
/// and 「Alt+A」 on Windows.
pub(crate) fn shortcut_glyphs(shortcut: &Shortcut) -> String {
    let mut text = modifier_glyphs(shortcut.modifiers);
    for character in shortcut.key.chars() {
        text.extend(character.to_uppercase());
    }
    text
}

#[cfg(target_os = "macos")]
fn modifier_glyphs(modifiers: ShortcutModifiers) -> String {
    let mut text = String::new();
    for (pressed, glyph) in [
        (modifiers.control, '⌃'),
        (modifiers.option, '⌥'),
        (modifiers.shift, '⇧'),
        (modifiers.command, '⌘'),
    ] {
        if pressed {
            text.push(glyph);
        }
    }
    text
}

/// Windows has no glyph set for its modifiers, so the words are spelled out in the order
/// the system writes them: Win, Ctrl, Alt, Shift, key. `command` is the Win key here:
/// `services::hotkey_for` maps it to `Meta`, and global-hotkey registers `META` as
/// `MOD_WIN` on Windows. The Ctrl chord in `keys::send_command_key` is only for the
/// panel's own editing shortcuts, not for the global shortcut configuration.
#[cfg(target_os = "windows")]
fn modifier_glyphs(modifiers: ShortcutModifiers) -> String {
    let mut text = String::new();
    if modifiers.command {
        text.push_str("Win+");
    }
    if modifiers.control {
        text.push_str(PRIMARY_MOD);
    }
    if modifiers.option {
        text.push_str("Alt+");
    }
    if modifiers.shift {
        text.push_str(SHIFT_MOD);
    }
    text
}

/// The copy-image chord as the platform writes it: Shift before Command on macOS, Ctrl
/// before Shift on Windows.
fn copy_image_glyphs() -> String {
    #[cfg(target_os = "macos")]
    {
        format!("{SHIFT_MOD}{PRIMARY_MOD}C")
    }
    #[cfg(target_os = "windows")]
    {
        format!("{PRIMARY_MOD}{SHIFT_MOD}C")
    }
}

fn key_cap(key: String, theme: &crate::theme::Theme) -> impl IntoElement + use<> {
    div()
        .h(px(18.))
        .px(px(6.))
        .flex()
        .items_center()
        .rounded(px(ui::INNER_RADIUS))
        .bg(theme.surface_dim)
        .text_size(px(ui::CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_secondary)
        .child(key)
}

/// The width one character takes at `font_size`: an ideograph is a full em, Latin text is
/// about half of one. The panel's width and height estimates share this.
fn text_advance(text: &str, font_size: f32) -> f32 {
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

// Keep a user-defined name visible even when it replaces a built-in label.
fn symbolic(action: &TextAction) -> bool {
    matches!(
        (action.id.as_str(), action.name.as_str()),
        (TRANSLATE_ID, "翻译") | (ribotran_core::config::IMPROVE_ID, "改进")
    )
}

fn action_button(action: &TextAction) -> TextButton {
    let id = ElementId::Name(action.id.clone().into());
    let icon = action_icon(&action.id);
    if symbolic(action) {
        TextButton::icon_only(id, icon, action.name.clone())
    } else {
        TextButton::new(id, action.name.clone()).icon(icon)
    }
}

fn chip_width(action: &TextAction) -> f32 {
    if symbolic(action) {
        ui::BAR_BUTTON
    } else {
        text_advance(&action.name, ui::CAPTION) + 14. + 5. + 16.
    }
}

/// Only reserve the two paging buttons when the chips would overrun the bar.
/// Keep an oversized custom action on its own page so its label can truncate.
fn bar_pages(actions: &[TextAction], available: f32) -> (f32, Vec<&[TextAction]>) {
    let total: f32 = actions.iter().map(|a| chip_width(a) + BAR_GAP).sum();
    if total <= available + BAR_GAP + 0.01 {
        return (available, vec![actions]);
    }
    let width = available - 2. * (ui::COMPACT_HEIGHT + BAR_GAP);
    let mut pages = Vec::new();
    let (mut start, mut used) = (0, 0.);
    for (index, action) in actions.iter().enumerate() {
        let chip = chip_width(action);
        if index > start && used + chip > width {
            pages.push(&actions[start..index]);
            start = index;
            used = 0.;
        }
        used += chip + BAR_GAP;
    }
    pages.push(&actions[start..]);
    if pages.len() == 1 {
        return (available, pages);
    }
    (width, pages)
}

// GPUI can wrap immediately before full-width punctuation. Use the actual
// glyph boundaries, keeping the stored answer intact for copy and speech.
fn result_display(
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
fn compact_source_limit(height: f32) -> f32 {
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

fn estimate_height(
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
    fn temporary_choices_follow_the_answer_and_leave_defaults_intact() {
        let saved = ribotran_core::Settings {
            my_language: "简体中文".into(),
            foreign_language: "English".into(),
            translate_service: MODEL_SERVICE.into(),
            ..Default::default()
        };
        let once = TranslationOptions {
            target: Some("日本語".into()),
            engine: Some("ecdict".into()),
        };
        for source in ["Can you join us on Friday?", "星期五可以加入我们吗？"] {
            let request = once.request_settings(&saved, source);
            let target = once.target(&saved, source);
            assert_eq!(target, "日本語");
            assert_eq!(
                TranslationOptions::default().target(&request, source),
                target
            );
            assert_eq!(request.translate_service, "ecdict");
        }
        assert_eq!(saved.translate_service, MODEL_SERVICE);
        assert_eq!(
            TranslationOptions::default().target(&saved, "Can you join us on Friday?"),
            "简体中文"
        );
        assert_eq!(
            TranslationOptions::default().target(&saved, "星期五可以加入我们吗？"),
            "English"
        );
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
    fn the_action_bar_hugs_its_controls() {
        let action = |name: &str| {
            let mut action = TextAction::translate();
            action.name = name.to_string();
            action
        };
        let translate = TextAction::translate();
        let improve = TextAction::improve();
        let two = PanelView::bar_width_for(&[translate.clone(), improve.clone()]);
        assert_eq!(
            two,
            BAR_PADDING * 2. + 4. * ui::BAR_BUTTON + 4. * BAR_GAP + BAR_RULE_WIDTH
        );
        assert!((BAR_MIN_WIDTH..180.0).contains(&two), "{two}");
        let custom = action("解释");
        let three = PanelView::bar_width_for(&[translate, improve, custom.clone()]);
        assert_eq!(three, two + chip_width(&custom) + BAR_GAP);
        assert!(!symbolic(&custom));
        let many: Vec<_> = (0..12).map(|_| action("润色并改写")).collect();
        assert_eq!(PanelView::bar_width_for(&many), BAR_MAX_WIDTH);
        assert_eq!(PanelView::min_width_for(&many), PANEL_WIDTH);
    }

    #[test]
    fn overflow_pages_keep_whole_actions_in_order() {
        let mut actions = vec![TextAction::translate(); 11];
        actions[5].name = "a long custom name ".repeat(8);
        let (width, pages) = bar_pages(&actions, 405.);
        assert!(pages.len() > 1);
        assert_eq!(width + (ui::COMPACT_HEIGHT + BAR_GAP) * 2., 405.);
        assert!(
            pages
                .iter()
                .any(|p| p.len() == 1 && p[0].name == actions[5].name)
        );
        for page in &pages {
            let used: f32 = page.iter().map(|a| chip_width(a) + BAR_GAP).sum();
            assert!(page.len() == 1 || used - BAR_GAP <= width);
        }
        assert_eq!(pages.concat(), actions);
        let (width, short) = bar_pages(&actions[..2], 405.);
        assert_eq!(width, 405.);
        assert_eq!(short.len(), 1);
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

    #[test]
    fn the_empty_hint_names_the_configured_shortcut() {
        let shortcut: Shortcut = "option+a".parse().expect("a parseable shortcut");
        #[cfg(target_os = "macos")]
        assert_eq!(shortcut_glyphs(&shortcut), "⌥A");
        #[cfg(target_os = "windows")]
        assert_eq!(shortcut_glyphs(&shortcut), "Alt+A");

        let default_shortcut: Shortcut = "control+alt+a".parse().expect("a parseable shortcut");
        #[cfg(target_os = "macos")]
        assert_eq!(shortcut_glyphs(&default_shortcut), "⌃⌥A");
        #[cfg(target_os = "windows")]
        assert_eq!(shortcut_glyphs(&default_shortcut), "Ctrl+Alt+A");

        // Global shortcuts map `command` to Meta, which Windows registers as MOD_WIN.
        let shortcut: Shortcut = "command+shift+c".parse().expect("a parseable shortcut");
        #[cfg(target_os = "macos")]
        assert_eq!(shortcut_glyphs(&shortcut), "⇧⌘C");
        #[cfg(target_os = "windows")]
        assert_eq!(shortcut_glyphs(&shortcut), "Win+Shift+C");
    }

    #[test]
    fn the_copy_menu_writes_the_image_chord_in_platform_order() {
        #[cfg(target_os = "macos")]
        assert_eq!(copy_image_glyphs(), "⇧⌘C");
        #[cfg(target_os = "windows")]
        assert_eq!(copy_image_glyphs(), "Ctrl+Shift+C");
    }
}
