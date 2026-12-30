//! A single AppKit backdrop, a cached two-colour light field and transparent
//! foreground surfaces. Only the small raised controls carry a second reflection.
use gpui::{
    Background, Bounds, BoxShadow, Div, Hsla, IntoElement, MouseMoveEvent, ObjectFit,
    ParentElement, RenderImage, Styled, StyledImage, canvas, div, fill, img, linear_color_stop,
    linear_gradient, point, px, rgb, rgba, size,
};
use image::{Frame, Rgba, RgbaImage};
use std::sync::{Arc, OnceLock};

use crate::theme::{self as ui, Theme};
#[cfg(target_os = "macos")]
use gpui::InteractiveElement;

pub fn gradient(angle: f32, a: impl Into<Hsla>, b: impl Into<Hsla>) -> Background {
    linear_gradient(angle, linear_color_stop(a, 0.), linear_color_stop(b, 1.))
}

pub(super) fn shade(color: Hsla, x: f32, y: f32, blur: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(x), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn tint_opacity(dark: bool) -> f32 {
    if dark { 0.89 } else { 0.92 }
}

pub(super) fn window_colors(dark: bool) -> [gpui::Rgba; 2] {
    if dark {
        [rgb(0x111320), rgb(0x0B0D16)]
    } else {
        [rgb(0xFFFEFB), rgb(0xFCF7EE)]
    }
}

/// A minimum tint keeps the foreground readable over a desktop of the opposite
/// appearance. The native backdrop can still reflect light from behind the window.
pub fn tint(t: &Theme) -> Background {
    #[cfg(target_os = "macos")]
    let alpha = if crate::native_window::translucent_windows() {
        tint_opacity(t.dark)
    } else {
        1.
    };
    #[cfg(not(target_os = "macos"))]
    let alpha = 1.;
    let [top, bottom] = window_colors(t.dark);
    gradient(
        180.,
        Hsla::from(top).alpha(alpha),
        Hsla::from(bottom).alpha(alpha),
    )
}

fn smooth(value: f32) -> f32 {
    let x = value.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// 光韵. A broad, asymmetric horizon with a brighter light edge. The light
/// reaches further above the arc than below it. A second, faint reflection
/// keeps the lower controls in the same light as the top of the window.
pub(super) fn horizon_light(x: f32, y: f32, dark: bool) -> gpui::Rgba {
    let side = x - 0.56;
    let ridge = 0.26 + 0.89 * side * side + 0.026 * (x * 7.6 + y * 1.8).sin();
    let h = ridge - y;
    let haze = (-h.max(0.) * 3.6).exp() * smooth((h + 0.18) / 0.2);
    let bloom = (-h.abs() * 13.).exp();
    let caustic = (0.5 + 0.5 * (x * 6.1 + y * 4.2 + 0.9).sin()).powi(3);
    let reflection = (-((h + 0.43) * 3.3).powi(2)).exp() * caustic;
    let split = smooth((x - 0.24 + 0.08 * (y * 6. - x * 4.).sin()) / 0.59);
    let mut amber = rgb(0xF6A554);
    amber.a = split;
    let mut light = rgb(0x4D6BFE).blend(amber);
    // Reflected light at the crest is warmer than the body of the haze.
    let mut edge = rgb(0xFFF3E1);
    edge.a = bloom * if dark { 0.24 } else { 0.13 };
    light = light.blend(edge);
    light.a = if dark {
        0.18 * haze + 0.108 * bloom + 0.095 * reflection
    } else {
        0.208 * haze + 0.145 * bloom + 0.064 * reflection
    };
    light
}

/// A single atlas tile per appearance. GPU scaling follows a window resize
/// without allocating a viewport-sized image or scheduling idle redraws.
pub fn horizon(t: &Theme, radius: f32) -> impl IntoElement + use<> {
    static LIGHT: OnceLock<Arc<RenderImage>> = OnceLock::new();
    static DARK: OnceLock<Arc<RenderImage>> = OnceLock::new();
    let cache = if t.dark { &DARK } else { &LIGHT };
    let image = cache.get_or_init(|| {
        const WIDTH: u32 = 768;
        const HEIGHT: u32 = 448;
        let mut seed = 17u32;
        let buffer = RgbaImage::from_fn(WIDTH, HEIGHT, |x, y| {
            let light = horizon_light(x as f32 / WIDTH as f32, y as f32 / HEIGHT as f32, t.dark);
            // Static dither prevents steps across the long falloff. GPUI's
            // atlas takes BGRA, with straight alpha.
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let dither = (seed >> 24) as f32 / 255. - 0.5;
            let [r, g, b, _] = u32::from(light).to_be_bytes();
            Rgba([b, g, r, (light.a * 255. + dither * 4.).round() as u8])
        });
        Arc::new(RenderImage::new([Frame::new(buffer)]))
    });
    img(image.clone())
        .object_fit(ObjectFit::Fill)
        .absolute()
        .inset_0()
        .size_full()
        .rounded(px(radius))
}

pub(super) const PRIMARY_GLINT: u32 = 0xE6EDFF18;

pub(super) fn rim_highlight(t: &Theme) -> Hsla {
    Hsla::from(rgb(0xFFFFFC)).alpha(if t.dark { 0.075 } else { 0.26 })
}

/// Upper and lower edges catch light from opposite sides. The bevel is
/// inset so it never contributes to layout, scrolling or pointer hit areas.
pub fn rim(t: &Theme, radius: f32) -> Div {
    let light = rim_highlight(t);
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .border_1()
        .border_color(light.alpha(if t.dark { 0.19 } else { 0.62 }))
        .bg(gradient(150., light, light.alpha(0.)))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px((radius - 1.).max(0.)))
                .border_t_1()
                .border_l_1()
                .border_color(light.alpha(if t.dark { 0.10 } else { 0.46 })),
        )
}

/// Specular light on the curved lip. Two stops on each half avoid a texture
/// allocation for every size. Only pointer motion within the pane updates it.
fn reflection(dark: bool) -> impl IntoElement {
    let still = crate::platform::window::reduce_motion();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let r = ui::PANE_RADIUS;
            if width <= r * 2. || height <= 2. {
                return;
            }
            let pointer = window.mouse_position();
            let inside = !still && bounds.contains(&pointer);
            if !still {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                    if !phase.bubble() || event.pressed_button.is_some() {
                        return;
                    }
                    let over = bounds.contains(&event.position);
                    if inside != over || (over && (event.position.x - pointer.x).abs() >= px(3.)) {
                        window.refresh();
                    }
                });
            }
            let x = if inside {
                f32::from(pointer.x - bounds.origin.x) / width
            } else {
                0.28
            };
            let white = Hsla::from(rgb(0xFFFFFF));
            // A soft, wide wash, then a crisp highlight on each opposing edge.
            window.paint_quad(
                fill(
                    bounds,
                    linear_gradient(
                        120. + x * 92.,
                        linear_color_stop(white.alpha(if dark { 0.045 } else { 0.23 }), 0.),
                        linear_color_stop(white.alpha(0.), 0.39),
                    ),
                )
                .corner_radii(px(r)),
            );
            let bright = white.alpha(if dark { 0.43 } else { 0.89 });
            let clear = white.alpha(0.);
            let span = ((width - 2. * r) * 0.30).min(126.);
            let peak = (width * x).clamp(r + span, width - r - span);
            for (center, y) in [(peak, 0.), (width - peak, height - 1.)] {
                for (start, a, b) in [(center - span, clear, bright), (center, bright, clear)] {
                    let origin = bounds.origin + point(px(start), px(y));
                    window.paint_quad(fill(
                        Bounds::new(origin, size(px(span), px(1.))),
                        gradient(90., a, b),
                    ));
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// The large surfaces keep the blue and amber of the window visible.
pub fn pane(t: &Theme) -> Div {
    let shadow = Hsla::from(rgb(if t.dark { 0x050716 } else { 0x403654 }));
    div()
        .relative()
        .rounded(px(ui::PANE_RADIUS))
        .bg(gradient(
            158.,
            t.surface.alpha(if t.dark { 0.41 } else { 0.35 }),
            t.paper.alpha(if t.dark { 0.50 } else { 0.48 }),
        ))
        .shadow(vec![
            shade(shadow.alpha(if t.dark { 0.20 } else { 0.049 }), 1., 6., 19.),
            shade(shadow.alpha(if t.dark { 0.14 } else { 0.035 }), 0., 1., 3.),
        ])
        .child(rim(t, ui::PANE_RADIUS))
        .child(reflection(t.dark))
}

pub(super) fn raised_colors(t: &Theme) -> [Hsla; 2] {
    if t.dark {
        [rgba(0x4D5364D9).into(), rgba(0x2C3043BC).into()]
    } else {
        [rgba(0xFFFFFFD9).into(), rgba(0xFAFCFF83).into()]
    }
}

/// A transparent lens on a rail. The top glint and paired soft shadows make
/// its position readable even when the selected label has only an icon.
pub fn raised(t: &Theme, radius: f32) -> Div {
    let shadow = Hsla::from(rgb(if t.dark { 0x030615 } else { 0x344061 }));
    let [top, bottom] = raised_colors(t);
    div()
        .relative()
        .rounded(px(radius))
        .bg(gradient(166., top, bottom))
        .shadow(vec![
            shade(shadow.alpha(if t.dark { 0.36 } else { 0.135 }), 1., 2.5, 6.),
            shade(shadow.alpha(0.09), 0., 0.5, 1.),
            shade(rim_highlight(t), -1., -1., 2.5),
        ])
        .child(rim(t, radius))
}

/// Light falls across the recessed upper edge and ends on the bright lower lip.
pub fn well(t: &Theme, radius: f32, focused: bool) -> Div {
    let (start, end, lower_edge) = if t.dark {
        (0x070B19AA, 0x1418298F, 0xF0F3FF24)
    } else {
        (0xADB7D341, 0xFFFEFC92, 0xFFFFFFCE)
    };
    let mut shadows = vec![shade(rgba(lower_edge).into(), 0., 1., 1.)];
    if focused {
        shadows.push(BoxShadow {
            spread_radius: px(2.),
            ..shade(t.accent_soft, 0., 0., 1.)
        });
    }
    div()
        .rounded(px(radius))
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgba(start), 0.),
            linear_color_stop(rgba(end), 0.34),
        ))
        .border_1()
        .border_color(if focused {
            t.accent.opacity(0.78)
        } else {
            t.field_border
        })
        .shadow(shadows)
}

pub fn rail(t: &Theme) -> Div {
    div()
        .relative()
        .rounded_full()
        .bg(gradient(
            160.,
            t.navigation.alpha(0.42),
            t.paper.alpha(0.30),
        ))
        .child(rim(t, 18.))
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(4.))
}

pub fn primary(t: &Theme, radius: f32) -> Div {
    let glint = Hsla::from(rgba(PRIMARY_GLINT));
    div()
        .rounded(px(radius))
        .relative()
        .bg(crate::pine::selected(t))
        .shadow(vec![
            shade(
                rgba(if t.dark { 0x06092068 } else { 0x3448A247 }).into(),
                0.,
                3.,
                8.,
            ),
            shade(rgba(0x1A244727).into(), 0., 1., 2.),
        ])
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(radius))
                .border_1()
                .border_color(glint.alpha(0.38))
                .bg(gradient(180., glint, glint.alpha(0.))),
        )
}

/// Reserve the system window buttons only where AppKit uses full-size content.
/// The empty area and title drag the window. Controls are siblings, so a press
/// in the toolbar cannot accidentally start a drag.
pub fn titlebar() -> Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .h(px(64.))
        .pl(px(if cfg!(target_os = "macos") { 96. } else { 22. }))
        .pr(px(20.))
        .gap(px(14.))
}

pub fn drag_region() -> Div {
    let region = div()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .flex()
        .items_center()
        .gap_3();
    #[cfg(target_os = "macos")]
    let region = region.on_mouse_down(gpui::MouseButton::Left, |event, window, _| {
        if event.click_count == 2 {
            window.titlebar_double_click();
        } else if let Some(view) = crate::native_window::native_view(window) {
            crate::native_window::start_dragging(view);
        }
    });
    region
}
