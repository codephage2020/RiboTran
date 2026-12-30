//! Motion for the app's controls: an eased value that follows a changing state, a fade
//! for content that appears, with system motion preferences.
//!
//! Everything here is a transition between two states the user just caused, not an
//! entrance effect: a page that was already open keeps showing its final value.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, Div, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Styled, Window, ease_in_out, ease_out_quint,
};

/// The settings motion is short and quiet: 150 to 200 milliseconds is enough to connect a
/// click with its result without making the user wait for it.
pub const SWITCH: Duration = Duration::from_millis(180);
pub const TURN: Duration = Duration::from_millis(150);
pub const FADE: Duration = Duration::from_millis(160);

/// A switch drawn as a fraction: the build closure receives the eased value, 0.0 at the
/// old state and 1.0 at `on`, and paints the frame for it.
pub struct Animated {
    id: ElementId,
    target: f32,
    duration: Duration,
    build: Rc<dyn Fn(f32) -> AnyElement>,
}

struct Eased {
    /// What the previous frame showed.
    visual: f32,
    target: f32,
    from: f32,
    start: Instant,
}

impl Animated {
    pub fn new(
        id: impl Into<ElementId>,
        on: bool,
        duration: Duration,
        build: impl Fn(f32) -> AnyElement + 'static,
    ) -> Self {
        Self::position(id, if on { 1. } else { 0. }, duration, build)
    }

    /// Animate an absolute position, retargeting from the current frame when
    /// keyboard navigation changes tabs mid-transition.
    pub fn position(
        id: impl Into<ElementId>,
        target: f32,
        duration: Duration,
        build: impl Fn(f32) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            target,
            duration,
            build: Rc::new(build),
        }
    }
}

impl Element for Animated {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let target = self.target;
        let duration = self.duration;
        let reduced = crate::platform::window::reduce_motion();
        let visual = window.with_element_state(
            id.expect("Animated has an element id"),
            |state: Option<Eased>, window| {
                // The first frame shows the state it arrives with; only later changes move.
                let mut state = state.unwrap_or(Eased {
                    visual: target,
                    target,
                    from: target,
                    start: Instant::now(),
                });
                if reduced {
                    state.from = target;
                    state.target = target;
                } else if state.target != target {
                    state.from = state.visual;
                    state.target = target;
                    state.start = Instant::now();
                }
                let progress = if state.from == state.target {
                    1.
                } else {
                    (state.start.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.)
                };
                state.visual = state.from + (state.target - state.from) * ease_in_out(progress);
                if progress < 1.0 {
                    window.request_animation_frame();
                }
                (state.visual, state)
            },
        );
        let mut child = (self.build)(visual);
        let layout_id = child.request_layout(window, cx);
        (layout_id, child)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}

impl IntoElement for Animated {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// Fade the div in over `duration`. A new `id` is what restarts the fade: give one to a
/// wrapper every time the content behind it changed, and the change itself animates.
pub fn fade_in(div: Div, id: impl Into<ElementId>, duration: Duration) -> AnyElement {
    if crate::platform::window::reduce_motion() {
        return div.into_any_element();
    }
    div.with_animation(
        id,
        Animation::new(duration).with_easing(ease_out_quint()),
        |element, delta| element.opacity(delta),
    )
    .into_any_element()
}
