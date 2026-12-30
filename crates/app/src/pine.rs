//! The selection bar and translation indicator share the window's indigo and amber.
use crate::{glass, theme::Theme};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, Background, Bounds, Div, ElementId, Hsla, IntoElement, ParentElement, Pixels, RenderOnce,
    Styled, Task, Timer, Window, canvas, div, fill, point, px, rgb, size,
};
use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};

pub const IVORY: u32 = 0xFCFBFF;
pub const PERIWINKLE: u32 = 0xAFBCFF;
pub const INDIGO: u32 = 0x465CC0;
pub const INK: u32 = 0x253473;

pub fn selected(theme: &Theme) -> Background {
    if theme.dark {
        glass::gradient(158., rgb(IVORY), rgb(PERIWINKLE))
    } else {
        glass::gradient(158., rgb(INDIGO), rgb(INK))
    }
}

/// The trailing controls share a lens. Its width stays fixed during copy feedback.
pub fn bar(theme: &Theme, divider: f32) -> Div {
    let radius = crate::theme::BAR_HEIGHT * 0.5;
    div()
        .absolute()
        .inset_0()
        .child(glass::horizon(theme, radius))
        .child(glass::rim(theme, radius))
        .child(
            glass::raised(theme, radius - 4.)
                .absolute()
                .left(px(divider - 1.))
                .right(px(4.))
                .top(px(4.))
                .bottom(px(4.)),
        )
}

const CYCLE: Duration = Duration::from_millis(1840);

#[derive(Clone, Copy, Debug)]
struct Lens {
    x: f32,
    y: f32,
    radius: f32,
    blue: bool,
}

/// One revolution exchanges the two highlights twice. The front lens rises
/// and refracts more light. Swap paint order only at the separated extremes.
fn orbit(t: f32) -> [Lens; 2] {
    let phase = TAU * t;
    let (depth, side) = (phase - 0.18 * (2. * phase).sin()).sin_cos();
    let lens = |blue: bool| {
        let sign = if blue { 1. } else { -1. };
        Lens {
            x: -sign * side * 9.,
            y: -sign * depth * 3.5,
            radius: 5.7 + sign * depth * 0.75,
            blue,
        }
    };
    [lens(depth < 0.), lens(depth >= 0.)]
}

fn paint_lens(bounds: Bounds<Pixels>, lens: Lens, dark: bool, window: &mut Window) {
    let scale = f32::from(bounds.size.height) / 24.;
    let center = bounds.center() + point(px(scale * lens.x), px(scale * lens.y));
    let r = px(lens.radius * scale);
    let disk = Bounds::new(center - point(r, r), size(r * 2., r * 2.));
    let (pale, deep, glow) = match (lens.blue, dark) {
        (true, false) => (0xB6C5FF, 0x3C53CF, 0x4D6BFE),
        (true, true) => (0xEEF1FF, 0x718CFF, 0x8399FF),
        (false, false) => (0xFFDDAC, 0xDC7139, 0xF6A554),
        (false, true) => (0xFFF0D4, 0xF69257, 0xFFAC69),
    };
    window.paint_shadows(
        disk,
        r.into(),
        &[glass::shade(
            Hsla::from(rgb(glow)).alpha(if dark { 0.43 } else { 0.30 }),
            0.,
            scale,
            6. * scale,
        )],
    );
    window.paint_quad(fill(disk, glass::gradient(152., rgb(pale), rgb(deep))).corner_radii(r));
    let shine = Hsla::from(rgb(IVORY));
    let reflection = Bounds::new(center - point(r * 0.58, r * 0.78), size(r * 1.11, r * 0.66));
    window.paint_quad(
        fill(
            reflection,
            glass::gradient(177., shine.alpha(0.90), shine.alpha(0.)),
        )
        .corner_radii(r * 0.33),
    );
}

fn lights(dark: bool, t: f32, compact: bool) -> impl IntoElement {
    let (w, h) = if compact { (26., 16.) } else { (38., 24.) };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for lens in orbit(t) {
                paint_lens(bounds, lens, dark, window);
            }
        },
    )
    .w(px(w))
    .h(px(h))
    .flex_shrink_0()
}

fn reveal(elapsed: Duration, delay: Duration) -> f32 {
    (elapsed.saturating_sub(delay).as_secs_f32() / 0.20).min(1.)
}

const WAIT_DELAY: Duration = Duration::from_millis(350);

/// The view reserves a fixed slot. A quick answer drops the timer without
/// scheduling a single animation frame. Retries have their own request id.
#[derive(IntoElement)]
struct WaitLights {
    id: ElementId,
    dark: bool,
    label: Option<&'static str>,
}

struct Delay {
    start: Instant,
    ready: bool,
    _wake: Task<()>,
}

pub fn activity(id: impl Into<ElementId>, dark: bool) -> impl IntoElement {
    WaitLights {
        id: id.into(),
        dark,
        label: None,
    }
}

pub fn waiting(id: impl Into<ElementId>, label: &'static str, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .font_family(theme.ui_font.clone())
        .text_size(px(14.))
        .text_color(theme.text_secondary)
        .child(WaitLights {
            id: id.into(),
            dark: theme.dark,
            label: Some(label),
        })
}

fn progress(elapsed: Duration, reduced: bool) -> (f32, f32) {
    if reduced {
        return (0., 1.);
    }
    let active = elapsed.saturating_sub(WAIT_DELAY);
    (
        active.div_duration_f64(CYCLE).fract() as f32,
        active.div_duration_f32(crate::motion::FADE).min(1.),
    )
}

impl RenderOnce for WaitLights {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let row = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(7.))
            .when(self.label.is_none(), |el| el.w(px(26.)).h(px(16.)))
            .when(self.label.is_some(), |el| el.h(px(24.)));
        let delay = window.use_keyed_state(self.id, cx, |_, cx| Delay {
            start: Instant::now(),
            ready: false,
            _wake: cx.spawn(async move |this, cx| {
                Timer::after(WAIT_DELAY).await;
                let _ = this.update(cx, |state: &mut Delay, cx| {
                    state.ready = true;
                    cx.notify();
                });
            }),
        });
        let delay = delay.read(cx);
        if !delay.ready {
            return row;
        }
        let reduced = crate::platform::window::reduce_motion();
        if !reduced {
            window.request_animation_frame();
        }
        let elapsed = delay.start.elapsed();
        let (phase, fade) = progress(elapsed, reduced);
        let row = row
            .opacity(fade)
            .child(lights(self.dark, phase, self.label.is_none()));
        let Some(label) = self.label else { return row };
        if reduced {
            return row.child(label);
        }
        let status = reveal(elapsed, Duration::from_millis(650));
        let timer = reveal(elapsed, Duration::from_secs(2));
        row.when(status > 0., |row| {
            row.child(div().opacity(status).child(label))
        })
        .when(timer > 0., |row| {
            row.child(
                div()
                    .opacity(timer)
                    .text_size(px(12.5))
                    .child(format!("{} 秒", elapsed.as_secs())),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_starts_after_the_quiet_period_and_reduced_motion_is_static() {
        assert_eq!(progress(Duration::ZERO, false), (0., 0.));
        assert_eq!(progress(WAIT_DELAY, false), (0., 0.));
        assert_eq!(progress(WAIT_DELAY + CYCLE, false), (0., 1.));
        assert_eq!(progress(WAIT_DELAY + CYCLE / 2, false), (0.5, 1.));
        for elapsed in [WAIT_DELAY, WAIT_DELAY + CYCLE / 2, Duration::from_secs(30)] {
            assert_eq!(progress(elapsed, true), (0., 1.));
        }
    }

    #[test]
    fn fast_translations_skip_the_label_and_elapsed_time() {
        let ms = Duration::from_millis;
        assert_eq!(reveal(ms(600), ms(650)), 0.);
        assert_eq!(reveal(ms(750), ms(650)), 0.5);
        assert_eq!(reveal(ms(850), ms(650)), 1.);
        assert_eq!(reveal(ms(1999), ms(2000)), 0.);
        assert_eq!(reveal(ms(2100), ms(2000)), 0.5);
        assert_eq!(reveal(ms(3500), ms(2000)), 1.);
    }

    #[test]
    fn lights_exchange_places_and_return_without_clipping_or_jumping() {
        let blue = |t| orbit(t).into_iter().find(|v| v.blue).unwrap();
        assert_eq!(blue(0.).x, -9.);
        assert_eq!(blue(0.5).x, 9.);
        assert!((blue(1.).y - blue(0.).y).abs() < 1e-5);
        assert!(orbit(0.25)[1].blue);
        assert!(!orbit(0.75)[1].blue);
        for frame in 0..=200 {
            let [back, front] = orbit(frame as f32 / 200.);
            assert_ne!(back.blue, front.blue);
            assert!(back.radius <= front.radius);
            assert_eq!(back.x, -front.x);
            assert_eq!(back.y, -front.y);
            for lens in [back, front] {
                assert!(lens.x.abs() + lens.radius <= 19.);
                assert!(lens.y.abs() + lens.radius <= 12.);
            }
        }
    }
}
