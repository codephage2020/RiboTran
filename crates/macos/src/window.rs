//! Turning a GPUI window into a floating, non-activating panel.

use crate::ax::AxRect;
use std::cell::Cell;
use std::ffi::c_void;

use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSColor, NSEvent, NSFloatingWindowLevel, NSScreen, NSView, NSWindow,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSSize, NSString};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

fn window_for_view(ns_view: *mut c_void) -> Option<objc2::rc::Retained<NSWindow>> {
    if ns_view.is_null() {
        return None;
    }
    // The pointer comes from GPUI's own NSView and lives as long as the window.
    let view = unsafe { &*(ns_view as *const NSView) };
    view.window()
}

/// The Metal surface stays first responder. Its transparent pixels reveal a
/// single, automatically resized AppKit glass backing underneath the controls.
pub fn install_glass(ns_view: *mut c_void, radius: f64) {
    use objc2_app_kit::{
        NSAutoresizingMaskOptions as Resize, NSGlassEffectView, NSWindowOrderingMode,
    };

    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    if ns_view.is_null() || !objc2::available!(macos = 26.0) {
        return;
    }
    // SAFETY: the handle comes from the live GPUI window on the main thread.
    let view = unsafe { &*(ns_view as *const NSView) };
    let Some(parent) = view.window().and_then(|window| window.contentView()) else {
        return;
    };
    let glass = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(marker), view.frame());
    glass.setCornerRadius(radius);
    glass.setAutoresizingMask(Resize::ViewWidthSizable | Resize::ViewHeightSizable);
    parent.addSubview_positioned_relativeTo(&glass, NSWindowOrderingMode::Below, Some(view));
    // NSGlassEffectView casts a soft drop shadow around its rounded shape; without
    // clipping the window's contentView and glass layer to the same continuous squircle,
    // that shadow bleeds into the four square corners of the borderless panel window.
    let targets: [&NSView; 2] = [&parent, &glass];
    for target in targets {
        target.setWantsLayer(true);
        if let Some(layer) = target.layer() {
            layer.setCornerRadius(radius);
            layer.setCornerCurve(unsafe { objc2_quartz_core::kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
            layer.setShadowOpacity(0.0);
        }
    }
}

pub fn translucent_windows() -> bool {
    let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
    objc2::available!(macos = 26.0)
        && !workspace.accessibilityDisplayShouldReduceTransparency()
        && !workspace.accessibilityDisplayShouldIncreaseContrast()
}

/// Make the GPUI window a borderless non-activating panel: it can take the keyboard without
/// activating RiboTran or moving the user out of the application they were reading.
pub fn configure_panel(ns_view: *mut c_void) {
    let Some(window) = window_for_view(ns_view) else {
        return;
    };
    window.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
    window.setLevel(NSFloatingWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    // The window server derives a rectangular shadow from GPUI's transparent
    // layer-backed surface instead of the rounded alpha pixels. Disable that
    // shadow so square corners do not show around the glass panel.
    window.setHasShadow(false);
    window.setHidesOnDeactivate(false);
    // The panel has no title bar, so the only way to move it is the drag strip the view
    // offers; the window server does the moving.
    window.setMovable(true);
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    window.setIgnoresMouseEvents(false);
}

/// Move the panel with the pointer, the way a title bar would. Called from the press that
/// lands on the panel's top edge: the window server takes over the drag from there.
pub fn start_dragging(ns_view: *mut c_void) {
    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    let Some(window) = window_for_view(ns_view) else {
        return;
    };
    let Some(event) = NSApplication::sharedApplication(marker).currentEvent() else {
        return;
    };
    window.performWindowDragWithEvent(&event);
}

pub fn show_panel(ns_view: *mut c_void) -> bool {
    let Some(window) = window_for_view(ns_view) else {
        return false;
    };
    window.setHasShadow(false);
    window.makeKeyAndOrderFront(None);
    let view = unsafe { &*(ns_view as *const NSView) };
    // Changing the style mask can leave the window itself as first responder.
    // The GPUI view owns the NSTextInputClient for typing and IME composition.
    window.makeFirstResponder(Some(view));
    true
}

/// Show the panel without taking the keyboard. The action bar is a passing layer over the
/// application the user is reading, so the clicks stay with that document until a chip is
/// pressed.
pub fn show_panel_passive(ns_view: *mut c_void) -> bool {
    let Some(window) = window_for_view(ns_view) else {
        return false;
    };
    window.setHasShadow(false);
    window.orderFrontRegardless();
    // While ordered out, the view may have received the scale change
    // before the window acquired its new screen. Synchronize GPUI's
    // drawable and logical scale once the destination screen is known.
    // SAFETY: this is the live GPUI view checked by window_for_view above.
    let view = unsafe { &*(ns_view as *const NSView) };
    view.viewDidChangeBackingProperties();
    true
}

/// The selection reader runs asynchronously. Save the two outside-app mouse
/// events so moving towards the bar while AX is busy cannot move its anchor.
pub struct DragMonitor {
    token: Option<objc2::rc::Retained<objc2::runtime::AnyObject>>,
    last: std::rc::Rc<Cell<Option<(std::time::Instant, NSPoint, NSPoint)>>>,
}

impl DragMonitor {
    pub fn install() -> Self {
        use objc2_app_kit::{NSEventMask, NSEventType};
        let last = std::rc::Rc::new(Cell::new(None));
        let output = last.clone();
        let start = Cell::new(None);
        let block = block2::RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| {
            // AppKit supplies a live event on the main thread. Global events
            // have no local window, so their location is in screen points.
            let event = unsafe { event.as_ref() };
            let p = event.locationInWindow();
            if event.r#type() == NSEventType::LeftMouseDown {
                start.set(Some(p));
                output.set(None);
            } else {
                output.set(Some((
                    std::time::Instant::now(),
                    start.take().unwrap_or(p),
                    p,
                )));
            }
        });
        let token = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::LeftMouseDown | NSEventMask::LeftMouseUp,
            &block,
        );
        Self { token, last }
    }

    pub fn take_bounds(&self) -> Option<AxRect> {
        let primary = primary_screen_height();
        let to_ax = |p: NSPoint| (p.x, primary - p.y);
        let (start, end) = match self.last.take() {
            Some((t, a, b)) if t.elapsed() < std::time::Duration::from_millis(500) => {
                (to_ax(a), to_ax(b))
            }
            _ => {
                let p = mouse_location_ax()?;
                (p, p)
            }
        };
        Some(drag_bounds(start, end))
    }
}

impl Drop for DragMonitor {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            // This token is owned by this monitor and removed exactly once.
            unsafe { NSEvent::removeMonitor(&token) };
        }
    }
}

fn drag_bounds(a: (f64, f64), b: (f64, f64)) -> AxRect {
    // The pointer is inside the line. Reserve half a line on either side
    // for renderers like PDFKit that return text without any geometry.
    AxRect {
        x: a.0.min(b.0),
        y: a.1.min(b.1) - 16.,
        width: (a.0 - b.0).abs().max(1.),
        height: (a.1 - b.1).abs() + 32.,
    }
}

pub fn selection_anchor(
    rect: Option<AxRect>,
    drag: AxRect,
    source_window: impl FnOnce() -> Option<AxRect>,
) -> AxRect {
    // Reject stale/off-screen ranges.
    let Some(bounds) = rect.filter(|r| {
        r.x <= drag.x + drag.width + 24.
            && drag.x <= r.x + r.width + 24.
            && r.y <= drag.y + drag.height
            && drag.y <= r.y + r.height
    }) else {
        // PDFKit and embedded web views may give us only the two endpoints.
        // With a tall selection, a short final line tells us nothing about
        // the width of the intervening lines. Reserve the document window
        // horizontally, keeping the drag's vertical extent.
        if drag.height < 128. {
            return drag;
        }
        if let Some(window) = source_window().filter(|w| {
            w.x <= drag.x
                && w.x + w.width >= drag.x + drag.width
                && w.y <= drag.y + drag.height
                && w.y + w.height >= drag.y
        }) {
            return AxRect {
                x: window.x,
                width: window.width,
                ..drag
            };
        }
        // An unknown horizontal extent rules out side placement.
        return AxRect {
            x: drag.x + (drag.width - 1.) / 2.,
            width: 1.,
            ..drag
        };
    };
    // A short native range sometimes includes trailing editor whitespace.
    // For longer drags the intervening lines can extend far beyond both
    // endpoints. Keep the full range for side placement in that case.
    if bounds.height <= 64. && drag.width > 1. && bounds.width > drag.width + 64. {
        return AxRect {
            x: drag.x,
            width: drag.width,
            ..bounds
        };
    }
    bounds
}

/// A tap begins and ends between two polls of the selection watcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimaryButton {
    Up,
    Down,
    Tapped,
}

/// Quartz counts presses even when the entire click falls between two polls.
/// The first poll establishes a baseline so the launch click is ignored.
pub fn primary_button() -> PrimaryButton {
    thread_local! {
        static LAST_PRESS: Cell<Option<u32>> = const { Cell::new(None) };
    }
    let count = CGEventSource::counter_for_event_type(
        CGEventSourceStateID::CombinedSessionState,
        CGEventType::LeftMouseDown,
    );
    let previous = LAST_PRESS.with(|last| last.replace(Some(count)));
    button_sample(previous, count, NSEvent::pressedMouseButtons() & 1 != 0)
}

fn button_sample(previous: Option<u32>, count: u32, down: bool) -> PrimaryButton {
    if down {
        PrimaryButton::Down
    } else if previous.is_some_and(|old| old != count) {
        PrimaryButton::Tapped
    } else {
        PrimaryButton::Up
    }
}

/// The traffic lights share the toolbar. Leave a margin above and below it.
pub fn settings_frame(preferred: f32, minimum: f32) -> Option<(f32, f32)> {
    let screen = NSScreen::mainScreen(MainThreadMarker::new()?)?;
    let frame = screen.frame();
    let visible = screen.visibleFrame();
    let top = frame.origin.y + frame.size.height - visible.origin.y - visible.size.height;
    let height = (visible.size.height - 32.).clamp(minimum.into(), preferred.into());
    let inset = ((visible.size.height - height) * 0.5).max(0.);
    Some(((top + inset) as f32, height as f32))
}

pub fn focus_window(ns_view: *mut c_void) {
    if let Some(window) = window_for_view(ns_view) {
        window.makeKeyAndOrderFront(None);
    }
}

pub fn hide_panel(ns_view: *mut c_void) {
    if let Some(window) = window_for_view(ns_view) {
        window.orderOut(None);
    }
}

pub fn is_panel_key(ns_view: *mut c_void) -> bool {
    window_for_view(ns_view)
        .map(|window| window.isKeyWindow())
        .unwrap_or(false)
}

/// Whether the pointer is over our own window. A click on the action bar is a command for
/// RiboTran, not a new selection in the application behind it, and the release that runs it
/// must not be read back as one.
pub fn pointer_over_panel(ns_view: *mut c_void) -> bool {
    let Some(window) = window_for_view(ns_view) else {
        return false;
    };
    let frame = window.frame();
    let mouse = NSEvent::mouseLocation();
    mouse.x >= frame.origin.x
        && mouse.x <= frame.origin.x + frame.size.width
        && mouse.y >= frame.origin.y
        && mouse.y <= frame.origin.y + frame.size.height
}

/// Move the panel so its top-left corner sits at `(x, y)`, measured in Accessibility
/// coordinates. The size is left alone: `Window::resize` keeps this corner, so the frame
/// can grow into the panel's full height without rising over the text it is translating.
fn set_top_left(window: &NSWindow, x: f64, y: f64, primary_height: f64) {
    // AppKit measures from the bottom left, so the origin is one window height below the
    // top edge. A later resize keeps the top edge, whatever the height becomes.
    let height = window.frame().size.height;
    window.setFrameOrigin(NSPoint::new(x, primary_height - y - height));
}

/// Place the panel at the design's position on the screen containing the pointer.
pub fn position_panel_at_mouse(
    ns_view: *mut c_void,
    width: f64,
    height: f64,
) -> Option<ScreenFrame> {
    let screen = screen_at_mouse()?;
    let window = window_for_view(ns_view)?;
    // AppKit expects the top edge here. Subtracting the new height twice
    // puts the editor under the Dock while the translation is streaming.
    let top = screen.y + (screen.height * 0.8).max(height).min(screen.height);
    let x = screen.x + (screen.width - width) / 2.0;
    let current = window.frame().size.height;
    window.setFrameOrigin(NSPoint::new(x, top - current));
    Some(screen)
}

/// Keep the panel's bottom edge on the screen once it grows to `height`.
///
/// The panel grows downward from its top-left corner, so a result that runs past the work
/// area would put the last lines out of reach. The top moves up by the overflow, and only
/// when the overflow is real.
pub fn fit_panel_height(ns_view: *mut c_void, height: f64) -> f64 {
    let Some(window) = window_for_view(ns_view) else {
        return height;
    };
    let Some(marker) = MainThreadMarker::new() else {
        return height;
    };
    let Some(visible) = visible_frame(&window, marker) else {
        return height;
    };
    // GPUI queues setContentSize, which preserves the top edge. Move the
    // current frame by the overflow before that resize takes effect.
    let frame = window.frame();
    let (origin, height) = fitted_frame(frame, visible, height);
    if (origin - frame.origin.y).abs() > 0.5 {
        window.setFrameOrigin(NSPoint::new(frame.origin.x, origin));
    }
    height
}

fn fitted_frame(frame: NSRect, visible: NSRect, requested: f64) -> (f64, f64) {
    let height = requested.min(visible.size.height);
    let top = (frame.origin.y + frame.size.height).clamp(
        visible.origin.y + height,
        visible.origin.y + visible.size.height,
    );
    (top - frame.size.height, height)
}

/// The visible area of the screen the window is on, in AppKit coordinates.
fn visible_frame(window: &NSWindow, marker: MainThreadMarker) -> Option<NSRect> {
    let frame = window.frame();
    let centre = NSPoint::new(
        frame.origin.x + frame.size.width / 2.0,
        frame.origin.y + frame.size.height / 2.0,
    );
    for screen in NSScreen::screens(marker).iter() {
        let bounds = screen.frame();
        if centre.x >= bounds.origin.x
            && centre.x <= bounds.origin.x + bounds.size.width
            && centre.y >= bounds.origin.y
            && centre.y <= bounds.origin.y + bounds.size.height
        {
            return Some(screen.visibleFrame());
        }
    }
    NSScreen::mainScreen(marker).map(|screen| screen.visibleFrame())
}

/// Place the panel next to a selection instead of at the pointer's 80% anchor. `anchor` is
/// in Accessibility coordinates (top-left origin); the screen is whatever contains it.
pub fn position_panel_near(
    ns_view: *mut c_void,
    anchor: AxRect,
    width: f64,
    height: f64,
) -> Option<ScreenFrame> {
    let window = window_for_view(ns_view)?;
    let PanelDisplay { area, primary, .. } = selection_screen(anchor, None)?;
    let (x, y) = place_near(anchor, (width, height), area, 8.0);
    set_top_left(&window, x, y, primary);
    Some(area)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PanelDisplay {
    id: u32,
    bounds: AxRect,
    area: ScreenFrame,
    primary: f64,
}

fn display_id(screen: &NSScreen) -> Option<u32> {
    let number = screen
        .deviceDescription()
        .objectForKey(&NSString::from_str("NSScreenNumber"))?;
    Some(number.downcast_ref::<NSNumber>()?.unsignedIntValue())
}

fn selection_screen(anchor: AxRect, previous: Option<u32>) -> Option<PanelDisplay> {
    let marker = MainThreadMarker::new()?;
    let screens = NSScreen::screens(marker);
    let first = screens.firstObject()?;
    let primary = first.frame().size.height;
    let x = anchor.x + anchor.width / 2.;
    let y = primary - (anchor.y + anchor.height / 2.);
    // Follow the physical display across resolution and origin changes. On
    // disconnect, adopt the primary display, including for subsequent updates.
    let matched = screens.iter().find(|screen| {
        if let Some(id) = previous {
            return display_id(screen) == Some(id);
        }
        let f = screen.frame();
        x >= f.origin.x
            && x < f.origin.x + f.size.width
            && y >= f.origin.y
            && y < f.origin.y + f.size.height
    });
    let screen = match (matched, previous) {
        (Some(found), _) => found,
        (None, Some(_)) => first,
        (None, None) => NSScreen::mainScreen(marker)?,
    };
    let f = screen.frame();
    let v = screen.visibleFrame();
    if f.size.width <= 0. || f.size.height <= 0. || v.size.width <= 16. || v.size.height <= 16. {
        return None;
    }
    Some(PanelDisplay {
        id: display_id(&screen)?,
        primary,
        bounds: AxRect {
            x: f.origin.x,
            y: primary - f.origin.y - f.size.height,
            width: f.size.width,
            height: f.size.height,
        },
        area: ScreenFrame {
            x: v.origin.x,
            y: primary - v.origin.y - v.size.height,
            width: v.size.width,
            height: v.size.height,
            scale: screen.backingScaleFactor(),
        },
    })
}

/// Geometry for the lifetime of a panel opened from the selection bar.
/// Keep the same edge as translation, streamed drafts and notes arrive.
#[derive(Clone, Copy, Debug)]
pub struct SelectionPanel {
    pub width: f64,
    x: f64,
    top: f64,
    bottom: f64,
    preferred_y: Option<f64>,
    // Only present when every placement overlaps the selection.
    other_top: Option<f64>,
    display: PanelDisplay,
    displaced: bool,
    anchor: AxRect,
    requested_width: f64,
    min_width: f64,
}

impl SelectionPanel {
    pub fn new(anchor: AxRect, width: f64, min_width: f64) -> Option<Self> {
        Some(Self::on_display(
            anchor,
            width,
            min_width,
            selection_screen(anchor, None)?,
        ))
    }

    fn target_display(&self, window: &NSWindow) -> Option<PanelDisplay> {
        // After a disconnect AppKit can restore the source and panel together
        // on reconnect, even when the new display has a different number.
        // Follow that move only for a panel displaced by the system.
        let id = if self.displaced {
            window
                .screen()
                .and_then(|screen| display_id(&screen))
                .unwrap_or(self.display.id)
        } else {
            self.display.id
        };
        selection_screen(self.anchor, Some(id))
    }

    pub fn refresh(&mut self, view: *mut c_void) -> bool {
        let Some(display) = window_for_view(view).and_then(|w| self.target_display(&w)) else {
            return false;
        };
        self.relayout(display)
    }

    fn relayout(&mut self, display: PanelDisplay) -> bool {
        if display == self.display {
            return false;
        }
        // Project the selection in full-screen coordinates. Moving the Dock
        // only changes the available area, so it must not rescale the anchor.
        let from = self.display.bounds;
        let to = display.bounds;
        let sx = to.width / from.width;
        let sy = to.height / from.height;
        let a = self.anchor;
        let anchor = AxRect {
            x: to.x + (a.x - from.x) * sx,
            y: to.y + (a.y - from.y) * sy,
            width: a.width * sx,
            height: a.height * sy,
        };
        let mut next = Self::on_display(anchor, self.requested_width, self.min_width, display);
        next.displaced = if display.id == self.display.id {
            self.displaced
        } else {
            !self.displaced
        };
        if let (Some(current), Some(new)) = (self.can_move_down(), next.can_move_down())
            && current != new
        {
            next.flip_overlay();
        }
        *self = next;
        true
    }

    #[cfg(test)]
    fn place(a: AxRect, width: f64, min_width: f64, area: ScreenFrame, primary: f64) -> Self {
        let bounds = AxRect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
        };
        Self::on_display(
            a,
            width,
            min_width,
            PanelDisplay {
                id: 1,
                bounds,
                area,
                primary,
            },
        )
    }

    fn on_display(a: AxRect, requested_width: f64, min_width: f64, display: PanelDisplay) -> Self {
        let area = display.area;
        const GAP: f64 = 8.;
        // Leave room for a one-line result, the assistant and a short note.
        const READING_HEIGHT: f64 = 420.;
        // Minimum height for the compact reader and its copy menu.
        const MIN_READER_HEIGHT: f64 = 128.;
        // If overlap is unavoidable, leave room for five 30pt lines and the header.
        const OVERLAY_HEIGHT: f64 = 220.;
        let left = area.x + GAP;
        let right = area.x + area.width - GAP;
        let top = area.y + GAP;
        let bottom = area.y + area.height - GAP;
        let below = a.y + a.height + GAP;
        let above = a.y - GAP;
        let width = requested_width.min(right - left);
        let x = (a.x + a.width / 2. - width / 2.).clamp(left, (right - width).max(left));
        let mut panel = Self {
            width,
            x,
            top,
            bottom,
            preferred_y: None,
            other_top: None,
            display,
            displaced: false,
            anchor: a,
            requested_width,
            min_width,
        };
        let up = above - top;
        let down = bottom - below;
        let left_space = a.x - GAP - left;
        let right_space = right - a.x - a.width - GAP;
        // Keep the host's selection menu above the line clear when a
        // one-line result with assistant controls fits below the bar.
        let prefer_below = down >= up && down >= 346.;
        // A lone mouse-up gives only the end of the line. Its horizontal
        // extent is unknown, so only vertical placement is safe.
        if !prefer_below
            && a.width > 1.
            && up.max(down) < READING_HEIGHT
            && left_space.max(right_space) >= min_width
        {
            // A side placement leaves the full display height available.
            panel.width = width.min(left_space.max(right_space));
            panel.x = if right_space >= panel.width {
                a.x + a.width + GAP
            } else {
                a.x - GAP - panel.width
            };
            panel.preferred_y = Some((a.y - 64.).clamp(top, (bottom - READING_HEIGHT).max(top)));
        } else if up.max(down) < MIN_READER_HEIGHT {
            // Keep two disjoint reading positions so either end of the
            // document can be uncovered without resizing or losing focus.
            let height = OVERLAY_HEIGHT
                .min(((bottom - top) / 2.).max(MIN_READER_HEIGHT))
                .min(bottom - top);
            let lower = bottom - height;
            panel.top = if up >= down { top } else { lower };
            panel.bottom = panel.top + height;
            if lower > top {
                panel.other_top = Some(if up >= down { lower } else { top });
            }
        } else if down >= READING_HEIGHT || down >= up {
            panel.top = below;
        } else {
            panel.bottom = above;
            panel.preferred_y = Some(panel.bottom);
        }
        panel
    }

    pub fn available_height(self) -> f64 {
        self.bottom - self.top
    }

    pub fn can_move_down(self) -> Option<bool> {
        self.other_top.map(|y| y > self.top)
    }

    pub fn flip_overlay(&mut self) {
        let height = self.available_height();
        if let Some(other) = &mut self.other_top {
            std::mem::swap(&mut self.top, other);
            self.bottom = self.top + height;
        }
    }

    fn frame(self, height: f64) -> NSRect {
        let height = height.min(self.available_height());
        let y = self
            .preferred_y
            .unwrap_or(self.top)
            .min(self.bottom - height);
        NSRect::new(
            NSPoint::new(self.x, self.display.primary - y - height),
            NSSize::new(self.width, height),
        )
    }

    /// Like GPUI's resize, run outside the current GPUI update. AppKit calls
    /// the view's resize handler synchronously. A single native frame change
    /// avoids a transient frame at the new position with the previous size.
    pub fn resize(self, view: *mut c_void, height: f64) -> Option<impl FnOnce() + 'static> {
        let window = window_for_view(view)?;
        let frame = self.frame(height);
        let old = window.frame();
        if (old.origin.x - frame.origin.x).abs() < 0.5
            && (old.origin.y - frame.origin.y).abs() < 0.5
            && (old.size.width - frame.size.width).abs() < 0.5
            && (old.size.height - frame.size.height).abs() < 0.5
        {
            return None;
        }
        Some(move || {
            // AppKit may have already rescued the panel during a display
            // change. Never undo that move with a queued, stale frame.
            if self.target_display(&window) == Some(self.display) {
                window.setFrame_display(frame, false);
            }
        })
    }
}

/// Where a `width` by `height` rectangle goes next to `anchor`, in top-left Origin
/// coordinates: below the selection by default, above when the bottom of the work area is
/// too close, and clamped into the work area on both axes.
fn place_near(
    anchor: AxRect,
    (width, height): (f64, f64),
    area: ScreenFrame,
    gap: f64,
) -> (f64, f64) {
    let lowest = (area.y + area.height - height).max(area.y);
    let below = anchor.y + anchor.height + gap;
    let above = anchor.y - gap - height;
    let y = if below <= lowest {
        below
    } else if above >= area.y {
        above
    } else if anchor.y - area.y > area.y + area.height - (anchor.y + anchor.height) {
        // Neither side fits the bar. Cover as little text as possible.
        area.y
    } else {
        lowest
    };
    let y = y.clamp(area.y, lowest);
    let rightmost = (area.x + area.width - width).max(area.x);
    let x = (anchor.x + anchor.width / 2.0 - width / 2.0).clamp(area.x, rightmost);
    (x, y)
}

pub fn screen_at_mouse() -> Option<ScreenFrame> {
    let marker = MainThreadMarker::new()?;
    let mouse = NSEvent::mouseLocation();
    let screens = NSScreen::screens(marker);
    let mut fallback = None;
    for screen in screens.iter() {
        let frame = screen.frame();
        let visible = screen.visibleFrame();
        let candidate = ScreenFrame {
            x: visible.origin.x,
            y: visible.origin.y,
            width: visible.size.width,
            height: visible.size.height,
            scale: screen.backingScaleFactor(),
        };
        if fallback.is_none() {
            fallback = Some(candidate);
        }
        if mouse.x >= frame.origin.x
            && mouse.x <= frame.origin.x + frame.size.width
            && mouse.y >= frame.origin.y
            && mouse.y <= frame.origin.y + frame.size.height
        {
            return Some(candidate);
        }
    }
    fallback
}

/// The pointer in Accessibility coordinates: the primary display's top-left origin,
/// y increasing downward. AppKit's mouse location uses the bottom-left origin.
pub fn mouse_location_ax() -> Option<(f64, f64)> {
    let marker = MainThreadMarker::new()?;
    let mouse = NSEvent::mouseLocation();
    let screen = NSScreen::screens(marker).firstObject()?;
    let height = screen.frame().size.height;
    Some((mouse.x, height - mouse.y))
}

pub fn primary_screen_height() -> f64 {
    let Some(marker) = MainThreadMarker::new() else {
        return 0.0;
    };
    // AppKit mainScreen follows keyboard focus. AX uses the primary display.
    NSScreen::screens(marker)
        .firstObject()
        .map(|screen| screen.frame().size.height)
        .unwrap_or(0.0)
}

pub fn configure_overlay(ns_view: *mut c_void) {
    let Some(window) = window_for_view(ns_view) else {
        return;
    };
    window.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
    window.setLevel(NSFloatingWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setHidesOnDeactivate(false);
    window.setMovable(false);
    window.setIgnoresMouseEvents(true);
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
}

pub fn set_overlay_frame(ns_view: *mut c_void, x: f64, y: f64, width: f64, height: f64) {
    if let Some(window) = window_for_view(ns_view) {
        window.setFrame_display(
            NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)),
            true,
        );
    }
}

pub fn show_overlay(ns_view: *mut c_void) {
    if let Some(window) = window_for_view(ns_view) {
        window.orderFrontRegardless();
    }
}

pub fn hide_overlay(ns_view: *mut c_void) {
    if let Some(window) = window_for_view(ns_view) {
        window.orderOut(None);
    }
}

pub fn main_screen_scale() -> f64 {
    let Some(marker) = MainThreadMarker::new() else {
        return 1.0;
    };
    NSScreen::mainScreen(marker)
        .map(|screen| screen.backingScaleFactor())
        .unwrap_or(1.0)
}

/// Accessibility on macOS reports points, which are already the logical pixels GPUI lays
/// out in, so a screen rectangle carries no scale of its own.
pub fn scale_for_screen_rect(_x: f64, _y: f64, _width: f64, _height: f64) -> f64 {
    1.0
}

pub fn reduce_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_quick_clicks_without_replaying_a_drag_or_the_launch_click() {
        use PrimaryButton::*;
        assert_eq!(button_sample(None, 25, false), Up);
        assert_eq!(button_sample(Some(25), 27, false), Tapped);
        assert_eq!(button_sample(Some(27), 27, false), Up);
        assert_eq!(button_sample(Some(27), 28, true), Down);
        assert_eq!(button_sample(Some(28), 28, true), Down);
        assert_eq!(button_sample(Some(28), 28, false), Up);
        assert_eq!(button_sample(Some(u32::MAX), 0, false), Tapped);
    }

    fn area() -> ScreenFrame {
        ScreenFrame {
            x: 0.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0,
            scale: 1.0,
        }
    }

    fn anchor(x: f64, y: f64, width: f64, height: f64) -> AxRect {
        AxRect {
            x,
            y,
            width,
            height,
        }
    }

    fn monitor(id: u32, x: f64, y: f64, w: f64, h: f64, scale: f64) -> PanelDisplay {
        PanelDisplay {
            id,
            primary: 820.,
            bounds: anchor(x, y, w, h),
            area: ScreenFrame {
                x,
                y: y + 30.,
                width: w,
                height: h - 30.,
                scale,
            },
        }
    }

    #[test]
    fn dock_change_preserves_the_chosen_side_and_updates_both_positions() {
        let mut display = monitor(1, 0., 0., 1312., 820., 2.);
        let mut panel =
            SelectionPanel::on_display(anchor(15., 70., 1162., 654.), 628., 440., display);
        if panel.can_move_down() == Some(true) {
            panel.flip_overlay();
        }
        assert_eq!(panel.frame(800.).origin.y, 8.);
        display.area.height -= 76.;
        assert!(panel.relayout(display));
        assert_eq!(panel.frame(800.).origin.y, 84.);
        panel.flip_overlay();
        assert_eq!(panel.top, 38.);
        assert!(!panel.relayout(display));
    }

    #[test]
    fn side_dock_insets_do_not_rescale_the_selection() {
        let mut display = monitor(2, -1280., -80., 1280., 744., 1.);
        let selection = anchor(-1274., -11., 458., 76.);
        let mut panel = SelectionPanel::on_display(selection, 480., 440., display);
        display.area.x += 48.;
        display.area.width -= 48.;
        assert!(panel.relayout(display));
        assert_eq!(panel.anchor, selection);
        assert_eq!(panel.x, -1224.);
        assert_eq!(panel.top, 73.);
    }

    #[test]
    fn rescaling_moves_the_anchor_and_restores_the_requested_width() {
        let wide = monitor(2, -1280., -80., 1280., 744., 1.);
        let mut panel =
            SelectionPanel::on_display(anchor(-1265., -11., 1162., 654.), 628., 440., wide);
        let small = monitor(2, -960., -80., 960., 558., 2.);
        assert!(panel.relayout(small));
        assert!(panel.x >= -952. && panel.x + panel.width <= -8.);
        assert_eq!(panel.width, 628.);
        assert_eq!(panel.available_height(), 220.);
        assert!(panel.relayout(monitor(2, -600., -80., 600., 540., 2.)));
        assert_eq!(panel.width, 584.);
        assert!(panel.relayout(wide));
        assert_eq!(panel.width, 628.);
        assert!((panel.x + 998.).abs() < 0.001);
    }

    #[test]
    fn unplug_adopts_the_remaining_screen_until_the_system_restores_the_panel() {
        let ext = monitor(7, -1280., -80., 1280., 744., 1.);
        let mut panel =
            SelectionPanel::on_display(anchor(-1265., -11., 1162., 654.), 628., 440., ext);
        let mut main = monitor(1, 0., 0., 1312., 820., 2.);
        main.area.height -= 76.;
        assert!(panel.relayout(main));
        assert_eq!(panel.display.id, 1);
        assert!(panel.x >= 8. && panel.x + panel.width <= 1304.);
        let first = panel.frame(800.);
        assert!(!panel.relayout(main));
        assert_eq!(panel.frame(800.), first);
        panel.flip_overlay();
        assert!(panel.top >= 38. && panel.bottom <= 736.);
        assert!(panel.displaced);
        assert!(panel.relayout(PanelDisplay { id: 8, ..ext }));
        assert_eq!(panel.display.id, 8);
        assert!(!panel.displaced);
        assert!(panel.x >= -1272. && panel.x + panel.width <= -8.);
    }

    #[test]
    fn expanded_panel_stays_clear_while_results_stream() {
        let screen = ScreenFrame {
            x: 0.,
            y: 30.,
            width: 1312.,
            height: 714.,
            scale: 2.,
        };
        let chat = SelectionPanel::place(anchor(661., 347., 83., 32.), 480., 440., screen, 820.);
        for height in [244., 346., 556.] {
            let r = chat.frame(height);
            assert_eq!(820. - r.origin.y - r.size.height, 387.);
        }
        for selection in [
            anchor(330., 415., 395., 24.), // Safari
            anchor(205., 350., 636., 95.), // PDF with room for a narrower panel
            anchor(5., 706., 68., 28.),
            anchor(1244., 121., 64., 28.),
            anchor(744., 347., 1., 32.), // unknown line width
            anchor(10., 350., 1250., 95.),
        ] {
            let layout = SelectionPanel::place(selection, 488., 440., screen, 820.);
            for h in [244., 346., 400., 556., 668., 800.] {
                let r = layout.frame(h);
                let x = r.origin.x;
                let y = 820. - r.origin.y - r.size.height;
                let right = x + r.size.width;
                let bottom = y + r.size.height;
                assert!(x >= 8. && right <= 1304. && y >= 38. && bottom <= 736.);
                assert!(r.size.width >= 440. && r.size.height >= 220.);
                let vertical =
                    bottom <= selection.y - 8. || y >= selection.y + selection.height + 8.;
                let horizontal =
                    right <= selection.x - 8. || x >= selection.x + selection.width + 8.;
                assert!(
                    vertical || (selection.width > 1. && horizontal),
                    "{selection:?} {r:?}"
                );
            }
        }
    }

    #[test]
    fn expanded_panel_grows_upwards_on_offset_display() {
        let screen = ScreenFrame {
            x: -1280.,
            y: -80.,
            width: 1280.,
            height: 900.,
            scale: 1.,
        };
        let layout =
            SelectionPanel::place(anchor(-949., 413., 423., 29.), 480., 440., screen, 820.);
        let initial = layout.frame(244.);
        let full = layout.frame(800.);
        assert_eq!(initial.origin, full.origin);
        assert_eq!(full.origin.y, 820. - (413. - 8.));
        assert_eq!(full.origin.y + full.size.height, 892.);
        assert!(full.origin.x >= -1272. && full.origin.x + full.size.width <= -8.);
    }

    #[test]
    fn growing_panel_keeps_its_editor_above_the_dock() {
        let visible = NSRect::new(NSPoint::new(0., 74.), NSSize::new(1312., 716.));
        let panel = NSRect::new(NSPoint::new(416., 112.), NSSize::new(480., 244.));
        let (origin, height) = fitted_frame(panel, visible, 400.);
        assert_eq!(origin + panel.size.height - height, visible.origin.y);
        let (origin, height) = fitted_frame(panel, visible, 800.);
        assert_eq!(height, visible.size.height);
        assert_eq!(origin + panel.size.height, 790.);
        assert_eq!(fitted_frame(panel, visible, 230.), (112., 230.));
    }

    #[test]
    fn sits_below_the_selection() {
        let (x, y) = place_near(
            anchor(600.0, 100.0, 200.0, 20.0),
            (800.0, 300.0),
            area(),
            8.0,
        );
        assert_eq!((x, y), (300.0, 128.0));
    }

    #[test]
    fn flips_above_near_the_bottom() {
        let (x, y) = place_near(
            anchor(600.0, 800.0, 200.0, 20.0),
            (800.0, 300.0),
            area(),
            8.0,
        );
        assert_eq!((x, y), (300.0, 492.0));
    }

    #[test]
    fn stays_inside_the_right_edge() {
        let (x, _) = place_near(
            anchor(1400.0, 100.0, 30.0, 20.0),
            (800.0, 300.0),
            area(),
            8.0,
        );
        assert_eq!(x, 640.0);
    }

    #[test]
    fn taller_than_the_screen_pins_to_the_top() {
        let (_, y) = place_near(
            anchor(600.0, 400.0, 200.0, 20.0),
            (800.0, 1000.0),
            area(),
            8.0,
        );
        assert_eq!(y, 0.0);
    }

    #[test]
    fn chat_selection_is_centered_in_either_direction() {
        let a = (661., 363.);
        let b = (744., 363.);
        let drag = drag_bounds(a, b);
        assert_eq!(drag, drag_bounds(b, a));
        assert_eq!(selection_anchor(None, drag, || None), drag);
        assert_eq!(
            selection_anchor(Some(anchor(4., 699., 60., 14.)), drag, || None),
            drag
        );
        assert_eq!(place_near(drag, (210., 40.), area(), 8.), (597.5, 387.));
    }

    #[test]
    fn reverse_pdf_drag_clears_both_lines() {
        let drag = drag_bounds((841., 429.), (205., 366.));
        assert_eq!(place_near(drag, (210., 40.), area(), 8.), (418., 453.));
    }

    #[test]
    fn native_range_keeps_line_height_without_trailing_whitespace() {
        let drag = drag_bounds((601., 263.), (111., 236.));
        assert_eq!(
            selection_anchor(Some(anchor(110., 223., 1073., 52.)), drag, || None),
            anchor(111., 223., 490., 52.)
        );
        let exact = anchor(110., 223., 445., 26.);
        assert_eq!(selection_anchor(Some(exact), drag, || None), exact);
    }

    #[test]
    fn short_last_line_without_range_does_not_invite_side_placement() {
        for (x, y) in [(0., 30.), (-1280., -50.)] {
            let window = anchor(x, y, 1280., 710.);
            let area = ScreenFrame {
                x,
                y,
                width: 1280.,
                height: 714.,
                scale: 1.,
            };
            let start = (x + 19., y + 65.);
            let end = (x + 281., y + 674.);
            for drag in [drag_bounds(start, end), drag_bounds(end, start)] {
                let a = selection_anchor(None, drag, || Some(window));
                assert_eq!(
                    a,
                    AxRect {
                        x,
                        width: 1280.,
                        ..drag
                    }
                );
                let unknown = selection_anchor(Some(anchor(3000., 0., 2., 8.)), drag, || None);
                assert_eq!(unknown.width, 1.);
                for selection in [a, unknown] {
                    let layout = SelectionPanel::place(selection, 655., 440., area, 820.);
                    assert_eq!(layout.can_move_down(), Some(true));
                    assert_eq!(layout.available_height(), 220.);
                }
            }
        }
    }

    #[test]
    fn nearly_full_selection_can_be_read_from_either_edge() {
        for (x, y, scale) in [(0., 30., 2.), (-1312., -50., 1.)] {
            let area = ScreenFrame {
                x,
                y,
                width: 1312.,
                height: 716.,
                scale,
            };
            for (offset, down) in [(38., true), (16., false)] {
                let selection = anchor(x + 12., y + offset, 1291., 662.);
                let (_, bar_y) = place_near(selection, (210., 40.), area, 8.);
                assert_eq!(bar_y, y + if down { 0. } else { 676. });
                let mut layout = SelectionPanel::place(selection, 800., 440., area, 820.);
                assert_eq!(layout.can_move_down(), Some(down));
                let first = layout.frame(458.);
                assert_eq!(first.size.height, 220.);
                assert_eq!(first, layout.frame(800.));
                layout.flip_overlay();
                let second = layout.frame(800.);
                assert_eq!(layout.can_move_down(), Some(!down));
                assert_eq!(first.size, second.size);
                assert!((first.origin.y - second.origin.y).abs() >= first.size.height);
                for frame in [first, second] {
                    let top = 820. - frame.origin.y - frame.size.height;
                    assert!(top == y + 8. || top == y + 716. - 8. - frame.size.height);
                }
                layout.flip_overlay();
                assert_eq!(layout.frame(458.), first);
            }
        }
    }

    #[test]
    fn compact_reader_still_fits_with_exactly_128_points_free() {
        let selection = anchor(10., 144., 1420., 750.);
        let layout = SelectionPanel::place(selection, 800., 440., area(), 900.);
        assert_eq!(layout.available_height(), 128.);
        assert_eq!(layout.can_move_down(), None);
    }

    #[test]
    fn wrapped_selection_keeps_the_middle_lines_clear_in_both_directions() {
        let area = ScreenFrame {
            x: 0.,
            y: 30.,
            width: 1312.,
            height: 714.,
            scale: 2.,
        };
        for (rect, start, end) in [
            (anchor(64., 185., 710., 461.), (64., 195.), (248., 636.)),
            (anchor(140., 208., 1025., 380.), (140., 218.), (558., 578.)),
        ] {
            for drag in [drag_bounds(start, end), drag_bounds(end, start)] {
                let selection = selection_anchor(Some(rect), drag, || None);
                assert_eq!(selection, rect);
                let layout = SelectionPanel::place(selection, 800., 440., area, 820.);
                assert_eq!(layout.can_move_down(), None);
                for h in [458., 800.] {
                    let frame = layout.frame(h);
                    let right = frame.origin.x + frame.size.width;
                    let bottom = 820. - frame.origin.y;
                    assert!(right <= 1304. && bottom <= 736.);
                    assert!(frame.origin.x >= rect.x + rect.width + 8. || bottom <= rect.y - 8.);
                    assert!(frame.size.height >= 128.);
                }
            }
        }
    }

    #[test]
    fn negative_origins_and_mixed_scale_use_logical_points() {
        let screen = ScreenFrame {
            x: -1280.,
            y: -80.,
            width: 1280.,
            height: 900.,
            scale: 1.,
        };
        for scale in [1., 2.] {
            let screen = ScreenFrame { scale, ..screen };
            for (r, expected) in [
                (anchor(-949., 413., 423., 29.), (-842.5, 450.)),
                (anchor(-1279., -79., 32., 24.), (-1280., -47.)),
                (anchor(-50., 790., 49., 26.), (-210., 742.)),
            ] {
                assert_eq!(place_near(r, (210., 40.), screen, 8.), expected);
            }
        }
    }
}
