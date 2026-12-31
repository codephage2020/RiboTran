//! The floating panel: source editor, action bar and streamed result.

mod assistant;
mod controls;
mod copy;
mod history;
mod layout;
mod options;
mod output;
mod review;
mod selection;
use crate::theme as ui;
use assistant::Task;
use gpui::{
    AnyElement, App, Context, CursorStyle, ElementId, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, MouseButton, Render, ScrollHandle, Subscription, Window, actions, div, prelude::*,
    px, size,
};
use layout::{compact_source_limit, result_display};
use ribotran_core::config::{
    MODEL_SERVICE, OFFLINE_DICTIONARY, Shortcut, ShortcutModifiers, TRANSLATE_ID, TextAction,
};
use ribotran_core::language;
use ribotran_core::service::ServiceKind;
use selection::action_button;

use crate::components::{TextButton, TextButtonVariant, action_icon, glyph, tooltip};
use crate::glass;
use crate::picker::{Choice, Choices, Picker};
use crate::settings::accessible;
use crate::state::privacy::service_label as destination;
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
        ConfirmImprovement,
        Reply,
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
        ToggleHistory,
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
    #[cfg(target_os = "macos")]
    pub(crate) accessibility: crate::settings::accessible::Frame,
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
    show_history: bool,
    history_pinned_only: bool,
    history_search: Entity<TextArea>,
    /// Keeps the light/dark observer alive so the panel repaints when the system appearance
    /// changes while it is on screen.
    appearance_subscription: Option<Subscription>,
}

impl PanelView {
    pub fn new(model: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            TextArea::new("输入或选中要翻译的文字", px(SOURCE_LIMIT), cx)
                .accessibility("原文", false)
        });
        let instruction = cx.new(|cx| TextArea::new("", px(36.), cx));
        cx.observe(&instruction, |_, _, cx| cx.notify()).detach();

        let foreign_input = cx.new(|cx| TextArea::new("English", px(24.), cx));
        let history_search = cx.new(|cx| TextArea::new("搜索原文、译文或服务名", px(28.), cx));
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        cx.observe(&foreign_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&history_search, |_, _, cx| cx.notify()).detach();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        Self {
            #[cfg(target_os = "macos")]
            accessibility: Default::default(),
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
            show_history: false,
            history_pinned_only: false,
            history_search,
            appearance_subscription: None,
        }
    }

    /// Keep the window's appearance observer for as long as this view lives.
    pub fn watch_appearance(&mut self, subscription: Subscription) {
        self.appearance_subscription = Some(subscription);
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn menu_visible(&self, cx: &App) -> bool {
        self.picker.is_some() || self.model.read(cx).copy_menu_open
    }

    pub fn stop_assistant(&mut self, cx: &mut Context<Self>) {
        self.ai.stop();
        cx.notify();
    }

    pub fn prepare_panel(&mut self, folded: bool) {
        self.picker = None;
        self.source_folded = folded;
        self.show_options = false;
        self.custom_instruction = false;
        self.show_tools = false;
        self.foreign_editing = false;
        self.show_history = false;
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
        if self.model.read(cx).review.is_some()
            || self.model.read(cx).credentials == CredentialAccess::Pending
        {
            return self.focus_handle.clone();
        }
        self.editor.read(cx).focus_handle(cx)
    }

    fn try_sample(&mut self, offline: bool, window: &mut Window, cx: &mut Context<Self>) {
        // An accessibility click may arrive after the user has started typing.
        if !self.editor.read(cx).text().is_empty() || self.model.read(cx).is_streaming() {
            return;
        }
        let mut settings = self.model.read(cx).settings.clone();
        let sample = if offline {
            "code review"
        } else {
            "Can you join us on Friday? We are meeting at noon."
        };
        let engine = self.options.engine.clone();
        self.set_source(sample.into(), cx);
        self.options.engine = engine;
        if offline {
            self.options.engine = Some(OFFLINE_DICTIONARY.into());
            self.options.target = Some("简体中文".into());
            // Never send this sample to secondary translators, including when
            // the saved default was just disabled by the local-only switch.
            settings.parallel_translation = false;
            self.show_options = true;
        }
        let settings = self.options.request_settings(&settings, sample);
        self.model.update(cx, |state, cx| {
            state.set_active_action(TRANSLATE_ID.into(), cx);
            state.submit(sample.to_string(), TRANSLATE_ID.into(), settings, cx);
        });
        self.editor.read(cx).focus(window);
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

    fn enable_google_and_try(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).settings.local_only {
            return;
        }
        let saved = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            next.set_translation_default("google");
            let ok = state.store.save_change(&state.settings, &next).is_ok();
            if ok {
                state.settings = next;
                state.set_toast("已启用 Google 翻译（待译文字发往 Google）".into(), cx);
                cx.notify();
            }
            ok
        });
        if saved {
            self.try_sample(false, window, cx);
        }
    }

    fn hide_panel(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.show_history {
            self.show_history = false;
            window.focus(&self.focus_handle);
            cx.notify();
        } else if self.foreign_editing {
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

    pub fn source_text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }
}

impl Focusable for PanelView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.model.read(cx).review.is_some() {
            self.ai.stop();
            return self.review_panel(window, cx);
        }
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
        if self.show_history {
            return self.render_history_panel(window, cx);
        }
        if self.model.read(cx).credentials == CredentialAccess::Pending {
            let theme = theme(window.appearance());
            return div()
                .key_context("Panel")
                .on_children_prepainted(|_, window, cx| {
                    crate::settings::accessible::publish(window, cx, false)
                })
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
        let show_copy = copyable || copy_feedback.is_some();
        let compare = result
            .as_ref()
            .filter(|r| {
                !stale
                    && !self.ai.multiple()
                    && r.mode == ribotran_core::config::IMPROVE_ID
                    && r.phase == ResultPhase::Completed
                    && !r.text.trim().is_empty()
                    && r.source.trim() != r.text.trim()
            })
            .map(|r| r.id);
        let engine = self
            .options
            .engine
            .as_deref()
            .unwrap_or(&settings.translate_service);
        let route = if !stale
            && (self.ai.reply
                || self.custom_instruction
                || self.ai.pending.is_some_and(|task| task != Task::Read))
        {
            crate::state::privacy::writing_label(
                settings,
                crate::writing::resolve(settings, !state.api_key.is_empty(), true),
            )
        } else if let Some(saved) = self.ai.route().filter(|_| self.ai.multiple() && !stale) {
            saved.to_owned()
        } else if let Some(result) = result.as_ref().filter(|_| !stale) {
            result.processing_label.clone()
        } else {
            crate::state::privacy::processing_label(
                settings,
                &active_id,
                engine,
                !state.api_key.is_empty(),
            )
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

        #[cfg(target_os = "macos")]
        let native_glass = crate::native_window::translucent_windows();
        #[cfg(not(target_os = "macos"))]
        let native_glass = false;

        let editor_focus = self.editor.read(cx).focus_handle(cx).is_focused(window);
        let panel = div()
            .key_context("Panel")
            .on_children_prepainted(|_, window, cx| {
                crate::settings::accessible::publish(window, cx, false)
            })
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .bg(glass::tint(&theme))
            .font_family(theme.ui_font.clone())
            .text_color(theme.text_primary)
            .rounded(px(PANEL_RADIUS))
            .when(!native_glass, |el| {
                el.border_1()
                    .border_color(theme.surface.alpha(if theme.dark { 0.28 } else { 0.68 }))
            })
            .overflow_hidden()
            .relative()
            .child(glass::horizon(
                &theme,
                if native_glass {
                    PANEL_RADIUS
                } else {
                    PANEL_RADIUS - 1.
                },
            ))
            .on_action(cx.listener(Self::hide_panel))
            .on_action(cx.listener(Self::on_submit))
            .on_action(cx.listener(Self::stop_request))
            .on_action(cx.listener(Self::next_action))
            .on_action(cx.listener(Self::previous_action))
            .on_action(cx.listener(Self::copy_result))
            .on_action(cx.listener(Self::copy_image))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::edit_foreign))
            .on_action(cx.listener(|this, _: &AskEditor, window, cx| {
                if this.ai.id.is_some() {
                    this.custom_instruction = false;
                    this.toggle_prompt(false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Reply, window, cx| {
                if this.ai.id.is_some() {
                    this.toggle_prompt(true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Explain, _, cx| this.toggle_reading(cx)))
            .on_action(cx.listener(|this, _: &PreviousDraft, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &NextDraft, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &ToggleHistory, window, cx| {
                this.toggle_history(window, cx);
            }))
            .when(!reader && !folded, |panel| {
                panel.child(self.source_pane(&theme, editor_focus, compact, stale, cx))
            })
            .child(
                (if folded {
                    div().relative().pl(px(QUICK_INSET)).pr(px(CLOSE_SPACE))
                } else {
                    glass::pane(&theme)
                        .mx(px(FRAME))
                        .mb(px(FRAME))
                        .when(reader, |el| el.mt(px(DRAG_STRIP_HEIGHT)))
                        .px(px(WINDOW_INSET - FRAME))
                        .pb(px(if reader { 6. } else { RESULT_BOTTOM }))
                })
                .flex_1()
                .min_h(px(0.))
                .pt(px(result_top))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .h(px(RESULT_HEADER_HEIGHT))
                        .flex_shrink_0()
                        .child(
                            div()
                                .min_w(px(0.))
                                .text_size(px(ui::LABEL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.accent_text)
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .when(!reader, |el| {
                                    el.child(glyph(
                                        self.result_icon(&active_id),
                                        16.,
                                        theme.accent_text,
                                    ))
                                })
                                .child(
                                    div()
                                        .min_w(px(0.))
                                        .truncate()
                                        .id("panel-destination")
                                        .tooltip(tooltip(route.clone()))
                                        .child(if let Some(result) = result {
                                            if stale && !result.is_streaming() {
                                                format!("上次结果 · 下次使用 {route}")
                                            } else if self.ai.multiple() {
                                                format!("{} · {route}", self.ai.title())
                                            } else if result.is_streaming()
                                                || result.phase == ResultPhase::Completed
                                            {
                                                route.clone()
                                            } else {
                                                result.title()
                                            }
                                        } else {
                                            route.clone()
                                        }),
                                )
                                .when(reader, |row| {
                                    row.child(
                                        TextButton::icon_only(
                                            "selection-tools",
                                            "icons/pen.svg",
                                            "编辑原文与切换引擎",
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.show_tools = true;
                                                this.source_folded = false;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .when_some(reader_move, |row, button| row.child(button))
                                })
                                .when_some(self.failure_button(&theme, stale, cx), |el, button| {
                                    el.child(button)
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .flex_shrink_0()
                                .when_some(compare, |row, id| {
                                    row.child(TextButton::new("compare", "对比").on_click(
                                        cx.listener(move |this, _, window, cx| {
                                            this.model
                                                .update(cx, |s, cx| s.compare_improvement(id, cx));
                                            window.focus(&this.focus_handle);
                                        }),
                                    ))
                                })
                                .when(self.ai.multiple(), |el| {
                                    el.child(self.draft_button(-1, cx))
                                        .child(self.draft_button(1, cx))
                                })
                                .when(!folded, |row| {
                                    row.child(self.history_button(cx))
                                        .when_some(
                                            self.collect_button(copyable, cx),
                                            |element, button| element.child(button),
                                        )
                                        .when_some(
                                            self.speak_button(copyable, cx),
                                            |element, button| element.child(button),
                                        )
                                        .when(show_copy, |element| {
                                            element
                                                .child(self.copy_controls(&theme, false, stale, cx))
                                        })
                                })
                                .when(reader, |row| {
                                    row.child(
                                        TextButton::icon_only(
                                            "reader-close",
                                            "icons/close.svg",
                                            "关闭",
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.model
                                                    .update(cx, |state, cx| state.hide_panel(cx));
                                            }),
                                        ),
                                    )
                                }),
                        ),
                )
                .when_some(waiting_id, |el, id| {
                    let label = if active_id == TRANSLATE_ID {
                        "翻译中"
                    } else {
                        "处理中"
                    };
                    el.child(crate::pine::waiting(("panel-wait", id), label, &theme))
                })
                .when(waiting_id.is_none(), |el| {
                    let content = output::ResultContent {
                        body,
                        width: result_width,
                        route: &route,
                        stale,
                    };
                    el.child(self.result_content(content, &theme, window, cx))
                })
                .when(copy_menu_open, |el| {
                    el.child(self.copy_menu(&theme, reader, stale, result_top, cx))
                }),
            )
            .when(folded, |root| {
                root.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .px(px(FRAME + 2.))
                        .h(px(QUICK_FOOTER))
                        .pb(px(2.))
                        .child(
                            glass::rail(&theme)
                                .child(self.fold_source_button(true, cx))
                                .child(self.history_button(cx))
                                .when_some(self.speak_button(copyable, cx), |row, button| {
                                    row.child(button)
                                })
                                .when_some(self.collect_button(copyable, cx), |row, button| {
                                    row.child(button)
                                })
                                .when(self.ai.id.is_some(), |row| {
                                    row.child(
                                        div()
                                            .mx(px(4.))
                                            .w(px(1.))
                                            .h(px(14.))
                                            .bg(theme.text_secondary.alpha(0.23)),
                                    )
                                    .child(
                                        TextButton::icon_only(
                                            "read-note",
                                            "icons/book.svg",
                                            format!("读懂原文  {PRIMARY_MOD}E"),
                                        )
                                        .selected(
                                            self.ai.pending == Some(Task::Read)
                                                || (!self.ai.collapsed
                                                    && (self.ai.note.is_some()
                                                        || self.ai.alternative.is_some())),
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.toggle_reading(cx)),
                                        ),
                                    )
                                    .child(
                                        TextButton::icon_only(
                                            if self.custom_instruction {
                                                "hide-edits"
                                            } else {
                                                "custom-edit"
                                            },
                                            "icons/model.svg",
                                            format!("改写与语气  {PRIMARY_MOD}K"),
                                        )
                                        .selected(self.custom_instruction)
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.toggle_prompt(false, window, cx)
                                            }),
                                        ),
                                    )
                                    .child(
                                        TextButton::new(
                                            if self.ai.reply {
                                                "hide-reply"
                                            } else {
                                                "quick-reply"
                                            },
                                            "帮我回",
                                        )
                                        .icon("icons/reply.svg")
                                        .accessible_label(format!("帮我回  {PRIMARY_MOD}R"))
                                        .selected(self.ai.reply)
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.toggle_prompt(true, window, cx)
                                            }),
                                        ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .when_some(quick_move, |row, button| row.child(button))
                                .when(streaming || stale || !copyable, |row| {
                                    row.child(self.control_button(true, stale, cx))
                                })
                                .when(show_copy, |row| {
                                    row.child(self.copy_controls(&theme, true, stale, cx))
                                })
                                .child(self.more_button(cx)),
                        ),
                )
            })
            .when(
                !reader && self.ai.id.is_some() && self.strip_height(cx) > 0.,
                |el| el.child(self.editor_strip(&theme, show_assistant_engine, window, cx)),
            )
            .when(self.show_options, |el| {
                el.child(self.options_row(&source, show_foreign, service_label, &theme, cx))
            })
            .when(!reader, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(if folded { 12. } else { 16. }))
                        .right(px(if folded { 10. } else { 15. }))
                        .child(
                            TextButton::icon_only("panel-close", "icons/close.svg", "关闭  Esc")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |s, cx| s.hide_panel(cx))
                                })),
                        ),
                )
            })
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
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(36.))
                            .h(px(3.))
                            .rounded(px(1.5))
                            .bg(theme.text_secondary.alpha(0.30)),
                    )
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _, window, cx| {
                            // A manual drag hands placement back to the user.
                            #[cfg(target_os = "macos")]
                            _this
                                .model
                                .update(cx, |state, _| state.selection_panel = None);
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

#[cfg(test)]
mod tests {
    use super::*;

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
