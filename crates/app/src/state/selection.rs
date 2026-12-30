//! Track the latest gesture, wait for accessibility and import the selection.
use std::time::{Duration, Instant};

use gpui::{AsyncApp, Context, Timer};

use super::{AppState, PanelMode};
use crate::platform::ax::AxRect;

/// The selection the action bar is standing next to.
#[derive(Clone, Debug)]
pub struct BarSelection {
    /// The application the selection was read from; the bar checks it again to disappear
    /// when the selection does.
    pub pid: i32,
    pub text: String,
    #[cfg(target_os = "macos")]
    flat_text: Option<String>,
    /// Where the selection is on screen, in Accessibility coordinates.
    pub anchor: Option<AxRect>,
}

/// A retry must stay with the gesture, application and panel that requested it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SelectionRequest {
    pid: i32,
    drag: Option<AxRect>,
    serial: u64,
    panel_generation: u64,
}

/// Keep a single AX worker and at most one waiting read, for the latest gesture.
#[derive(Default)]
pub(super) struct SelectionReads {
    serial: u64,
    reading: bool,
    queued: Option<SelectionRequest>,
    warm: Option<SelectionWarm>,
}

impl SelectionReads {
    fn interrupt(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.queued = None;
        self.warm = None;
    }

    fn request(&self, pid: i32, drag: Option<AxRect>, panel_generation: u64) -> SelectionRequest {
        SelectionRequest {
            pid,
            drag,
            serial: self.serial,
            panel_generation,
        }
    }

    fn current(
        &self,
        request: SelectionRequest,
        frontmost: Option<i32>,
        panel_generation: u64,
    ) -> bool {
        request.serial == self.serial
            && frontmost == Some(request.pid)
            && request.panel_generation == panel_generation
    }

    fn begin(&mut self, request: SelectionRequest) -> bool {
        if self.reading {
            self.queued = Some(request);
            return false;
        }
        self.reading = true;
        true
    }

    fn finish(&mut self) -> Option<SelectionRequest> {
        self.reading = false;
        self.queued.take()
    }
}

/// A selection gesture waiting for its application to finish enabling accessibility.
#[derive(Clone, Copy, Debug)]
struct SelectionWarm {
    request: SelectionRequest,
    until: Instant,
}

/// One answer from the off-thread selection probe.
struct SelectionRead {
    snapshot: Option<crate::platform::ax::SelectionSnapshot>,
    /// The application has not finished exposing its accessibility tree yet.
    pending: bool,
}

/// Chromium builds its web accessibility tree about two seconds after it is asked to;
/// keep looking a little past that before deciding a gesture selected nothing.
const SELECTION_WARM_WINDOW: Duration = Duration::from_millis(3_500);
const SELECTION_WARM_POLL: Duration = Duration::from_millis(150);

impl AppState {
    pub fn cancel_selection_reads(&mut self) {
        self.selection_reads.interrupt();
    }

    /// Bind both reads to the application that owned the release. A full panel may
    /// still be losing focus, in which case the short retry can pick up the selection.
    pub(crate) fn selection_released(
        &mut self,
        drag: Option<AxRect>,
        cx: &mut Context<Self>,
    ) -> Option<SelectionRequest> {
        let pid = crate::platform::app::frontmost_pid()?;
        if pid == crate::platform::app::self_pid() || crate::platform::app::foreground_is_shell() {
            return None;
        }
        self.dismiss_action_bar(cx);
        let request = self
            .selection_reads
            .request(pid, drag, self.panel_generation);
        self.read_selection_snapshot(request, cx);
        Some(request)
    }

    /// One more look shortly after a release: a double click often settles its selection
    /// just after the button comes up.
    pub(crate) fn selection_retry(&mut self, request: SelectionRequest, cx: &mut Context<Self>) {
        if self.panel_mode == PanelMode::Hidden && self.selection_reads.warm.is_none() {
            self.read_selection_snapshot(request, cx);
        }
    }

    /// While the bar is up, look at its application again so it goes away when the
    /// selection does. The bar does not follow a selection that moves.
    pub fn selection_check(&mut self, cx: &mut Context<Self>) {
        if !self.settings.selection_bar || self.panel_mode != PanelMode::Bar {
            self.dismiss_action_bar(cx);
            return;
        }
        let Some(pid) = self.bar_selection.as_ref().map(|bar| bar.pid) else {
            return;
        };
        if crate::platform::keys::secure_input_enabled()
            || crate::platform::app::frontmost_pid() != Some(pid)
        {
            self.dismiss_action_bar(cx);
            return;
        }
        // A liveness check must never displace a waiting mouse release.
        if !self.selection_reads.reading {
            let request = self
                .selection_reads
                .request(pid, None, self.panel_generation);
            self.read_selection_snapshot(request, cx);
        }
    }

    pub fn pointer_over_panel(&self) -> bool {
        self.panel_ns_view
            .is_some_and(crate::platform::window::pointer_over_panel)
    }

    /// Whether a selection may be read right now. The full panel, screen capture, the
    /// original-place overlay and 「改进并替换」 all own the screen while they run.
    fn selection_reading_allowed(&self) -> bool {
        self.settings.selection_bar
            && self.panel_mode != PanelMode::Full
            && !self.capture_running
            && !self.layer_visible
            && !self.layer.loading()
            && self.improvement.is_none()
    }

    fn selection_request_current(&self, request: SelectionRequest) -> bool {
        self.selection_reading_allowed()
            && self.selection_reads.current(
                request,
                crate::platform::app::frontmost_pid(),
                self.panel_generation,
            )
            && !crate::platform::app::foreground_is_shell()
            && crate::platform::permissions::accessibility_trusted()
            && !crate::platform::keys::secure_input_enabled()
    }

    fn read_selection_snapshot(&mut self, request: SelectionRequest, cx: &mut Context<Self>) {
        if !self.selection_request_current(request) || !self.selection_reads.begin(request) {
            return;
        }
        let (sender, receiver) = async_channel::bounded::<SelectionRead>(1);
        std::thread::spawn(move || {
            let read = selection_read(request.pid, request.drag);
            let _ = sender.send_blocking(read);
        });
        let mode = self.panel_mode;
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let read = receiver.recv().await;
            let _ = this.update(cx, |state, cx| {
                let queued = state.selection_reads.finish();
                if let Ok(read) = read
                    && mode == state.panel_mode
                    && state.selection_request_current(request)
                {
                    state.apply_selection(request, read, cx);
                }
                if let Some(next) = queued {
                    state.selection_retry(next, cx);
                }
            });
        })
        .detach();
    }

    fn apply_selection(
        &mut self,
        request: SelectionRequest,
        read: SelectionRead,
        cx: &mut Context<Self>,
    ) {
        let SelectionRequest { pid, drag, .. } = request;
        let SelectionRead { snapshot, pending } = read;
        let text = snapshot
            .as_ref()
            .map(|snapshot| snapshot.text.trim().to_string())
            .filter(|text| !text.is_empty() && text.chars().count() <= 8_000);
        let Some(text) = text else {
            if pending && self.schedule_selection_warm(request, cx) {
                return;
            }
            self.selection_reads.warm = None;
            self.dismiss_action_bar(cx);
            return;
        };
        self.selection_reads.warm = None;
        // A chip may have promoted the bar to the full panel while this read was in
        // flight; the panel owns the screen now.
        if self.panel_mode == PanelMode::Full || !self.settings.selection_bar {
            return;
        }
        #[cfg(target_os = "macos")]
        if drag.is_none()
            && self
                .bar_selection
                .as_ref()
                .is_some_and(|bar| bar.pid == pid && bar.flat_text.as_ref() == Some(&text))
        {
            return;
        }
        let anchor = snapshot
            .as_ref()
            .and_then(|s| s.rect)
            .or_else(pointer_anchor);
        // A periodic check only tests liveness. A new drag may select the
        // very same words at another place in the document.
        if self.bar_selection.as_ref().is_some_and(|bar| {
            bar.pid == pid && bar.text == text && (drag.is_none() || bar.anchor == anchor)
        }) {
            return;
        }
        self.show_action_bar(
            BarSelection {
                pid,
                text,
                anchor,
                #[cfg(target_os = "macos")]
                flat_text: snapshot.and_then(|s| s.flat_text),
            },
            cx,
        );
    }

    /// Wait out a browser that is still enabling accessibility, as happens on the first
    /// selection after Chromium starts. The wait only follows a mouse gesture, gives up
    /// when the user leaves that application, and polls off the UI thread.
    fn schedule_selection_warm(
        &mut self,
        request: SelectionRequest,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.panel_mode != PanelMode::Hidden
            || request.drag.is_none()
            || !self.selection_reading_allowed()
        {
            return false;
        }
        let now = Instant::now();
        let warm = match self.selection_reads.warm {
            Some(warm) if warm.request == request => warm,
            _ => SelectionWarm {
                request,
                until: now + SELECTION_WARM_WINDOW,
            },
        };
        if now >= warm.until {
            return false;
        }
        let serial = request.serial;
        self.selection_reads.warm = Some(warm);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(SELECTION_WARM_POLL).await;
            let _ = this.update(cx, |state, cx| state.selection_warm_tick(serial, cx));
        })
        .detach();
        true
    }

    fn selection_warm_tick(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(warm) = self.selection_reads.warm else {
            return;
        };
        if warm.request.serial != serial {
            return;
        }
        if self.panel_mode != PanelMode::Hidden
            || !self.selection_request_current(warm.request)
            || Instant::now() >= warm.until
        {
            self.selection_reads.warm = None;
            return;
        }
        self.read_selection_snapshot(warm.request, cx);
    }

    /// Translate the frontmost application's selection without asking for input: the
    /// menu bar's 划词翻译 entry.
    ///
    /// A menu click leaves the pointer and the focus on the menu, so the selection comes
    /// from the application that was frontmost before it opened.
    pub fn translate_selection(&mut self, cx: &mut Context<Self>) {
        if self.capture_running {
            return;
        }
        if !crate::platform::permissions::accessibility_trusted() {
            crate::platform::permissions::request_accessibility();
            self.set_toast("请先在系统设置里授权辅助功能".to_string(), cx);
            self.show_panel(false, cx);
            return;
        }
        let pid = crate::platform::app::frontmost_application()
            .filter(|application| !application.is_self())
            .map(|application| application.pid)
            .or_else(crate::services::previous_application);
        let selected = pid.and_then(|pid| {
            if crate::platform::keys::secure_input_enabled() {
                return None;
            }
            crate::platform::ax::selection_snapshot(pid)
                .map(|snapshot| snapshot.text)
                .or_else(|| match crate::platform::ax::read_selection(pid) {
                    crate::platform::ax::SelectionAnswer::Selection(text) => Some(text),
                    _ => None,
                })
        });
        let Some(selected) = selected else {
            self.set_toast("请先选中要翻译的文字".to_string(), cx);
            self.show_panel(false, cx);
            return;
        };
        self.translate_in_panel(selected, cx);
    }
}

/// One off-thread probe of `pid`'s selection, including where the bar should sit.
fn selection_read(pid: i32, drag: Option<AxRect>) -> SelectionRead {
    #[cfg(target_os = "macos")]
    match crate::platform::ax::selection_bar_probe(pid, drag.is_some()) {
        crate::platform::ax::SelectionProbe::Pending => SelectionRead {
            snapshot: None,
            pending: true,
        },
        crate::platform::ax::SelectionProbe::Empty => SelectionRead {
            snapshot: None,
            pending: false,
        },
        crate::platform::ax::SelectionProbe::Selected(mut selection) => {
            if let Some(drag) = drag {
                let anchor =
                    crate::platform::window::selection_anchor(selection.rect, drag, || {
                        crate::platform::ax::focused_window_rect(pid)
                    });
                selection.rect = Some(crate::platform::ax::avoid_selection_controls(pid, anchor));
            }
            SelectionRead {
                snapshot: Some(selection),
                pending: false,
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = drag;
        SelectionRead {
            snapshot: crate::platform::ax::selection_snapshot(pid),
            pending: false,
        }
    }
}

/// A one-point rectangle at the pointer. Applications that report their selected text but
/// not where it is — Chromium's content views, most editors — still end the selection
/// under the pointer, so this is the part of the screen the user is looking at. The fixed
/// 80% anchor put the panel and the bar at the bottom edge instead, away from the words.
fn pointer_anchor() -> Option<AxRect> {
    let (x, y) = crate::platform::window::mouse_location_ax()?;
    Some(AxRect {
        x,
        y,
        width: 1.0,
        height: 1.0,
    })
}

pub(super) fn import_selection(pid: i32) -> (Option<String>, Option<AxRect>) {
    let (text, anchor) = panel_selection(crate::platform::ax::selection_snapshot(pid), || {
        read_selection(&pid)
    });
    // Selections without reported bounds still open beside the pointer.
    let anchor = if text.is_some() {
        anchor.or_else(pointer_anchor)
    } else {
        anchor
    };
    (text, anchor)
}

// Electron can expose text only through AXSelectedTextMarkerRange. Keep it
// together with its bounds, even if the provider returned a zero-area range.
fn panel_selection(
    snapshot: Option<crate::platform::ax::SelectionSnapshot>,
    fallback: impl FnOnce() -> Option<String>,
) -> (Option<String>, Option<AxRect>) {
    match snapshot {
        Some(snapshot) => (Some(snapshot.text), snapshot.rect),
        None => (fallback(), None),
    }
}

pub(crate) fn read_selection(pid: &i32) -> Option<String> {
    if !crate::platform::permissions::accessibility_trusted()
        || crate::platform::keys::secure_input_enabled()
    {
        return None;
    }
    use crate::platform::ax::SelectionAnswer;
    match crate::platform::ax::read_selection(*pid) {
        SelectionAnswer::Selection(text) => Some(text),
        SelectionAnswer::Withheld => None,
        SelectionAnswer::NothingSelected(element_text) => {
            let copied = crate::platform::pasteboard::copy_selection()?;
            // A line copied by an editor with no selection is the cursor's line, and that
            // line is part of the element's own text; a selection elsewhere is not.
            if element_text
                .as_ref()
                .is_some_and(|element| element.contains(&copied))
            {
                None
            } else {
                Some(copied)
            }
        }
        SelectionAnswer::Unreadable(_) => crate::platform::pasteboard::copy_selection(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_only_selection_skips_the_copy_fallback() {
        let snapshot = crate::platform::ax::SelectionSnapshot {
            text: "The train is on time.".into(),
            #[cfg(target_os = "macos")]
            flat_text: None,
            rect: None,
        };
        let (text, anchor) = panel_selection(Some(snapshot), || panic!("unexpected copy"));
        assert_eq!(text.as_deref(), Some("The train is on time."));
        assert_eq!(anchor, None);
        assert_eq!(
            panel_selection(None, || Some("fallback".into())),
            (Some("fallback".into()), None)
        );
    }

    #[test]
    fn slow_selection_keeps_only_the_latest_drag_even_after_its_retry() {
        let mut reads = SelectionReads::default();
        let old = reads.request(10, None, 3);
        assert!(reads.begin(old));

        reads.interrupt();
        let middle = reads.request(10, None, 3);
        assert!(!reads.begin(middle));
        reads.interrupt();
        let drag = AxRect {
            x: -300.,
            y: 30.,
            width: 120.,
            height: 32.,
        };
        let latest = reads.request(10, Some(drag), 3);
        assert!(!reads.begin(latest));
        // The normal short retry also arrives before the first AX call returns.
        assert!(!reads.begin(latest));
        let queued = reads.finish().unwrap();
        assert_eq!(queued, latest);
        assert!(!reads.current(old, Some(10), 3));
        assert!(!reads.current(middle, Some(10), 3));
        assert!(reads.current(queued, Some(10), 3));
        assert!(reads.begin(queued));
        assert_eq!(reads.finish(), None);
    }

    #[test]
    fn selection_results_and_retries_stay_with_the_original_app_and_panel() {
        let mut reads = SelectionReads::default();
        let request = reads.request(10, None, 3);
        assert!(!reads.current(request, Some(11), 3));
        assert!(!reads.current(request, None, 3));
        assert!(!reads.current(request, Some(10), 4));
        assert!(reads.begin(request));
        assert!(!reads.begin(request));
        reads.warm = Some(SelectionWarm {
            request,
            until: Instant::now() + SELECTION_WARM_WINDOW,
        });
        reads.interrupt();
        assert!(reads.warm.is_none());
        assert_eq!(reads.finish(), None);
        assert!(!reads.current(request, Some(10), 3));
    }
}
