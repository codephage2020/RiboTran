//! Coordinate the in-place translation overlay with its background worker.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{AsyncApp, Context, Timer};
use ribotran_core::{Settings, batch::BatchRequest, keychain::ServiceSecrets};

use super::AppState;
use crate::layer::LayerBlock;
use crate::platform::ax::{AxRect, AxTextBlock};

/// A worker starts before its first overlay frame. Closing the layer also
/// invalidates queued frames and the timer for any previous notice.
#[derive(Default)]
pub(super) struct LayerState {
    generation: u64,
    source_pid: Option<i32>,
    cancel: Option<Arc<AtomicBool>>,
}

impl LayerState {
    pub(super) fn loading(&self) -> bool {
        self.cancel.is_some()
    }

    fn begin(&mut self, pid: i32) -> (u64, Arc<AtomicBool>) {
        self.reset();
        self.source_pid = Some(pid);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        (self.generation, cancel)
    }

    fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.source_pid = None;
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    }
}

enum LayerOutcome {
    /// Place the overlay once, then fill it in as each batch arrives.
    Open {
        window: AxRect,
        blocks: Vec<LayerBlock>,
    },
    Batch(Vec<LayerBlock>),
    Done,
    Empty,
    Failed(String),
}

impl AppState {
    pub fn layer_translate(&mut self, whole_window: bool, cx: &mut Context<Self>) {
        self.layer_translate_for(whole_window, None, cx);
    }

    /// `application` names the window to translate when the pointer cannot: a menu click
    /// leaves the pointer on the menu and this process's own tray window in front.
    pub fn layer_translate_for(
        &mut self,
        whole_window: bool,
        application: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        if self.capture_running {
            return;
        }
        if self.layer.loading() {
            self.layer_notice("已取消".into(), cx);
            return;
        }
        let target = application.filter(|pid| *pid != crate::platform::app::self_pid());
        if self.layer_visible {
            let current = target.or_else(|| {
                crate::platform::app::frontmost_application().map(|application| application.pid)
            });
            let same_app = self
                .layer
                .source_pid
                .is_some_and(|pid| current == Some(pid));
            self.hide_layer(cx);
            if same_app {
                return;
            }
        }
        if !crate::platform::permissions::accessibility_trusted() {
            crate::platform::permissions::request_accessibility();
            self.set_toast("请先授权辅助功能".to_string(), cx);
            self.show_panel(false, cx);
            return;
        }
        let pid = match target {
            Some(pid) => pid,
            None => {
                let Some(application) = crate::platform::app::frontmost_application() else {
                    return;
                };
                if application.is_self() {
                    return;
                }
                application.pid
            }
        };
        self.close_copy_menu(cx);
        self.hide_panel(cx);
        let mouse = crate::platform::window::mouse_location_ax().unwrap_or((0.0, 0.0));
        let settings = self.settings.clone();
        let api_key = self.api_key.clone();
        let secrets = self.service_secrets.clone();
        let (generation, cancel) = self.layer.begin(pid);
        let (sender, receiver) = async_channel::unbounded::<LayerOutcome>();

        std::thread::spawn(move || {
            let outcome = translate_layer(
                &LayerJob {
                    pid,
                    mouse,
                    whole_window,
                    secrets,
                    settings,
                    api_key,
                },
                &cancel,
                &|update| {
                    let _ = sender.send_blocking(update);
                },
            );
            let _ = sender.send_blocking(outcome);
        });
        cx.spawn(async move |this, cx| {
            while let Ok(outcome) = receiver.recv().await {
                let still_waiting =
                    matches!(outcome, LayerOutcome::Open { .. } | LayerOutcome::Batch(_));
                let alive = this.update(cx, |state, cx| {
                    if state.layer.generation != generation {
                        return false;
                    }
                    if !still_waiting {
                        state.layer.cancel = None;
                    }
                    state.handle_layer(outcome, cx);
                    still_waiting
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn handle_layer(&mut self, outcome: LayerOutcome, cx: &mut Context<Self>) {
        match outcome {
            LayerOutcome::Open { window, blocks } => {
                let (Some(view), Some(ns_view)) = (self.layer_view.clone(), self.layer_ns_view)
                else {
                    return;
                };
                let (x, y, width, height) = crate::native_window::overlay_frame_for_ax(window);
                crate::platform::window::set_overlay_frame(ns_view, x, y, width, height);
                view.update(cx, |view, cx| view.set_blocks(blocks, cx));
                crate::platform::window::show_overlay(ns_view);
                self.layer_visible = true;
                cx.notify();
            }
            LayerOutcome::Batch(blocks) => {
                if let Some(view) = &self.layer_view {
                    view.update(cx, |view, cx| view.append_translations(blocks, cx));
                }
            }
            LayerOutcome::Done => {}
            LayerOutcome::Empty => self.layer_notice("这一块没有可翻译的文字".into(), cx),
            LayerOutcome::Failed(message) => self.layer_notice(message, cx),
        }
    }

    // The panel is hidden during in-place translation. Keep focus in the source editor.
    fn layer_notice(&mut self, message: String, cx: &mut Context<Self>) {
        use crate::platform::window;
        self.hide_layer(cx);
        let (Some(view), Some(handle), Some(screen)) = (
            self.layer_view.clone(),
            self.layer_ns_view,
            window::screen_at_mouse(),
        ) else {
            return;
        };
        let scale = if cfg!(target_os = "windows") {
            screen.scale
        } else {
            1.0
        };
        let width = ((message.chars().count() as f64 * 14.0 + 66.0).clamp(138.0, 440.0) * scale)
            .min(screen.width);
        let height = if message.chars().count() > 28 {
            86.0
        } else {
            44.0
        } * scale;
        let x = screen.x + (screen.width - width) / 2.;
        let y = if cfg!(target_os = "macos") {
            screen.y + screen.height - height - 28.0 * scale
        } else {
            screen.y + 28.0 * scale
        };
        window::set_overlay_frame(handle, x, y, width, height);
        view.update(cx, |v, cx| {
            v.set_notice(message, (width / scale) as f32, (height / scale) as f32, cx)
        });
        window::show_overlay(handle);
        let generation = self.layer.generation;
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(Duration::from_millis(2200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.layer.generation == generation && !this.layer_visible {
                    this.hide_layer(cx);
                }
            });
        })
        .detach();
    }

    pub fn layer_preview(&mut self, cx: &mut Context<Self>) {
        let window = AxRect {
            x: 180.0,
            y: 140.0,
            width: 900.0,
            height: 480.0,
        };
        let blocks = vec![
            LayerBlock {
                x: 24.0,
                y: 24.0,
                width: 520.0,
                height: 52.0,
                text: "新的存储引擎把每一次写入都记在只追加的日志里。".to_string(),
                font_size: 16.0,
                pending: false,
            },
            LayerBlock {
                x: 24.0,
                y: 96.0,
                width: 640.0,
                height: 74.0,
                text: "This paragraph has been translated in place, on paper, above the application that owns it.".to_string(),
                font_size: 15.0,
                pending: false,
            },
        ];
        self.handle_layer(LayerOutcome::Open { window, blocks }, cx);
    }

    pub fn hide_layer(&mut self, cx: &mut Context<Self>) {
        self.layer.reset();
        if let Some(ns_view) = self.layer_ns_view {
            crate::platform::window::hide_overlay(ns_view);
        }
        if let Some(view) = &self.layer_view {
            view.update(cx, |view, cx| view.clear(cx));
        }
        self.layer_visible = false;
        cx.notify();
    }
}

/// What the layer thread needs: where to read from, and how to ask the model.
struct LayerJob {
    pid: i32,
    mouse: (f64, f64),
    whole_window: bool,
    secrets: ServiceSecrets,
    settings: Settings,
    api_key: String,
}

/// The placeholder drawn while the request is in flight: one chip where the paragraph will
/// be replaced, or a single one in the window's corner when the whole window is the target.
fn pending_blocks(
    window: &AxRect,
    blocks: &[AxTextBlock],
    whole_window: bool,
    scale: f64,
) -> Vec<LayerBlock> {
    if whole_window || blocks.is_empty() {
        return vec![LayerBlock {
            x: 12.0,
            y: 10.0,
            width: 96.0,
            height: 24.0,
            text: "翻译中".to_string(),
            font_size: 14.0,
            pending: true,
        }];
    }
    blocks
        .iter()
        .map(|block| LayerBlock {
            x: ((block.rect.x - window.x) / scale) as f32,
            y: ((block.rect.y - window.y) / scale) as f32,
            width: (block.rect.width / scale).max(96.0) as f32,
            height: (block.rect.height / scale).max(24.0) as f32,
            font_size: ((block.rect.height / scale).clamp(12.0, 22.0) as f32 * 0.78).max(12.0),
            text: "翻译中".to_string(),
            pending: true,
        })
        .collect()
}

fn translate_layer(
    job: &LayerJob,
    cancel: &AtomicBool,
    on_update: &dyn Fn(LayerOutcome),
) -> LayerOutcome {
    let (pid, mouse, whole_window) = (job.pid, job.mouse, job.whole_window);
    let (settings, api_key) = (&job.settings, job.api_key.as_str());
    if cancel.load(Ordering::Acquire) {
        return LayerOutcome::Done;
    }
    let (window, blocks) = if whole_window {
        let Some(window) = crate::platform::ax::focused_window_rect(pid) else {
            return LayerOutcome::Empty;
        };
        (window, crate::platform::ax::window_text_blocks(pid, 80))
    } else {
        let Some((block, window)) =
            crate::platform::ax::paragraph_context_at_position(pid, mouse.0, mouse.1)
        else {
            return LayerOutcome::Empty;
        };
        (window, vec![block])
    };
    if cancel.load(Ordering::Acquire) {
        return LayerOutcome::Done;
    }
    if blocks.is_empty() {
        return LayerOutcome::Empty;
    }
    // The overlay window itself is placed in physical pixels, but GPUI lays its content out
    // in logical ones; the source rectangles are physical, so they have to come down.
    let scale = crate::platform::window::scale_for_screen_rect(
        window.x,
        window.y,
        window.width,
        window.height,
    );
    on_update(LayerOutcome::Open {
        window,
        blocks: pending_blocks(&window, &blocks, whole_window, scale),
    });
    let (my_language, foreign_language) = settings.request_languages();
    let target = if !whole_window
        && ribotran_core::language::is_my_language(&blocks[0].text, &my_language)
    {
        foreign_language
    } else {
        my_language
    };
    let texts: Vec<_> = blocks.iter().map(|b| b.text.clone()).collect();
    let request = BatchRequest {
        settings,
        api_key,
        secrets: &job.secrets,
        target: &target,
        cancel,
    };
    let outcome = crate::glossary::translate_batch(&texts, &request, &mut |start, values| {
        let translated = blocks[start..]
            .iter()
            .zip(values)
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(block, text)| LayerBlock {
                x: ((block.rect.x - window.x) / scale) as f32,
                y: ((block.rect.y - window.y) / scale) as f32,
                width: (block.rect.width / scale).max(48.0) as f32,
                height: (block.rect.height / scale).max(18.0) as f32,
                text,
                font_size: (block.rect.height / scale).clamp(12.0, 22.0) as f32 * 0.78,
                pending: false,
            })
            .collect();
        on_update(LayerOutcome::Batch(translated));
    });
    match outcome {
        Ok(()) => LayerOutcome::Done,
        Err(error) => LayerOutcome::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_before_the_first_frame_stops_the_worker_and_rejects_late_frames() {
        let mut layer = LayerState::default();
        let (first, cancelled) = layer.begin(10);
        assert!(layer.loading());
        layer.reset();
        assert!(cancelled.load(Ordering::Acquire));
        assert!(!layer.loading());
        assert!(layer.source_pid.is_none());
        assert_ne!(first, layer.generation);

        let (second, active) = layer.begin(10);
        assert_ne!(first, second);
        assert!(!active.load(Ordering::Acquire));
        assert_eq!(layer.source_pid, Some(10));
    }
}
