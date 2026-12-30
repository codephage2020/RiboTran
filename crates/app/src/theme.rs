//! Colours and type for the native look: system UI for controls and source text, a system
//! serif for results, following the window's light or dark appearance.

use gpui::{Hsla, SharedString, WindowAppearance, rgb, rgba};

#[derive(Clone, Debug)]
pub struct Theme {
    pub background: Hsla,
    pub navigation: Hsla,
    pub surface: Hsla,
    pub paper: Hsla,
    pub surface_dim: Hsla,
    pub border: Hsla,
    pub field_border: Hsla,
    pub switch_track: Hsla,
    pub switch_thumb: Hsla,
    pub selected_ink: Hsla,
    pub dark: bool,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_tertiary: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    /// Accent used as a text or icon colour. Darker than [`Self::accent`] in the light
    /// appearance, where the plain accent is too faint to read on paper.
    pub accent_text: Hsla,
    pub ui_font: SharedString,
    pub serif_font: SharedString,
    /// Code blocks in a translated document keep their columns.
    pub mono_font: SharedString,
}

pub fn theme(appearance: WindowAppearance) -> Theme {
    #[cfg(target_os = "macos")]
    let mono_font: SharedString = "Menlo".into();
    #[cfg(not(target_os = "macos"))]
    let mono_font: SharedString = "Consolas".into();
    let dark = matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    if dark {
        Theme {
            background: rgb(0x11141E).into(),
            navigation: rgb(0x272A38).into(),
            surface: rgb(0x232533).into(),
            paper: rgb(0x1D202D).into(),
            surface_dim: rgba(0xE1E7FF17).into(),
            border: rgba(0xE1E7FF24).into(),
            field_border: rgba(0xD4DFFF31).into(),
            switch_track: rgb(0x555D71).into(),
            switch_thumb: rgb(crate::pine::IVORY).into(),
            selected_ink: rgb(crate::pine::INK).into(),
            dark,
            text_primary: rgb(crate::pine::IVORY).into(),
            text_secondary: rgb(0xE7E7F5).into(),
            text_tertiary: rgb(0xDADCEA).into(),
            accent: rgb(0xBDC9FF).into(),
            accent_soft: rgba(0x99AEFF3D).into(),
            accent_text: rgb(0xD7DFFF).into(),
            ui_font: ".SystemUIFont".into(),
            serif_font: "Georgia".into(),
            mono_font: mono_font.clone(),
        }
    } else {
        Theme {
            background: rgb(0xFFFDF9).into(),
            navigation: rgb(0xE6E9F3).into(),
            surface: rgb(0xFFFDF9).into(),
            paper: rgb(0xFEFCFA).into(),
            surface_dim: rgba(0x29355A0F).into(),
            border: rgba(0x313D601C).into(),
            field_border: rgba(0x47516A28).into(),
            switch_track: rgb(0xA8ABBA).into(),
            switch_thumb: rgb(0xFFFDF9).into(),
            selected_ink: rgb(crate::pine::IVORY).into(),
            dark,
            text_primary: rgb(0x181C2B).into(),
            text_secondary: rgb(0x353946).into(),
            text_tertiary: rgb(0x3A3E4D).into(),
            accent: rgb(0x3B4DA7).into(),
            accent_soft: rgba(0x516CFF28).into(),
            accent_text: rgb(0x253875).into(),
            ui_font: ".SystemUIFont".into(),
            serif_font: "Georgia".into(),
            mono_font,
        }
    }
}

// Shared control metrics. Heights also drive the panel's fitting calculations.
pub const RADIUS: f32 = 13.;
pub const PANE_RADIUS: f32 = 21.;
pub const INNER_RADIUS: f32 = 9.;
pub const BUTTON_HEIGHT: f32 = 34.;
pub const COMPACT_HEIGHT: f32 = 28.;
pub const CAPTION: f32 = 12.;
pub const LABEL: f32 = 13.;
pub const ROW_TITLE: f32 = 13.5;
pub const CAPTION_LINE: f32 = 18.;
pub const LABEL_LINE: f32 = 20.;
pub const PAGE_TITLE: f32 = 20.;
pub const PRESS: f32 = 0.72;

pub const DOCUMENT_WIDTH: f32 = 720.0;
pub const DOCUMENT_WIDE_WIDTH: f32 = 1040.0;

pub const PANEL_WIDTH: f32 = 800.0;
pub const PANEL_MIN_WIDTH: f32 = 400.0;
pub const WINDOW_INSET: f32 = 28.0;
pub const SOURCE_FONT_SIZE: f32 = 16.0;
pub const SOURCE_LINE_HEIGHT: f32 = 26.0;
pub const RESULT_FONT_SIZE: f32 = 19.0;
pub const RESULT_LINE_HEIGHT: f32 = 32.0;
pub const CONTROL_HEIGHT: f32 = 56.0;
pub const PANEL_RADIUS: f32 = 27.0;
/// The selection bar: a single row of chips that sits beside a selection.
pub const BAR_HEIGHT: f32 = 44.0;
pub const BAR_BUTTON: f32 = 32.0;
pub const BAR_PADDING: f32 = 10.0;
pub const BAR_MIN_WIDTH: f32 = 160.0;
pub const BAR_MAX_WIDTH: f32 = 560.0;

#[cfg(target_os = "macos")]
pub const PRIMARY_MOD: &str = "⌘";
#[cfg(target_os = "windows")]
pub const PRIMARY_MOD: &str = "Ctrl+";
#[cfg(target_os = "macos")]
pub const SHIFT_MOD: &str = "⇧";
#[cfg(target_os = "windows")]
pub const SHIFT_MOD: &str = "Shift+";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pine::{INDIGO, INK, IVORY, PERIWINKLE};

    fn contrast(fg: Hsla, bg: Hsla) -> f32 {
        fn luminance(c: Hsla) -> f32 {
            let c = c.to_rgb();
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        }
        let (a, b) = (luminance(fg), luminance(bg));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn window_labels_remain_legible_across_the_arc() {
        use crate::glass;
        for mode in [WindowAppearance::Light, WindowAppearance::Dark] {
            let t = theme(mode);
            let [top, mut bottom] = glass::window_colors(t.dark);
            // Choose the desktop colour that gives the least contrast.
            let desktop = rgb(if t.dark { 0xffffff } else { 0 });
            for row in 0..=40 {
                bottom.a = row as f32 / 40.;
                let mut tint = top.blend(bottom);
                tint.a = glass::tint_opacity(t.dark);
                let paper = desktop.blend(tint);
                for col in 0..=40 {
                    let light = glass::horizon_light(col as f32 / 40., bottom.a, t.dark);
                    let bg = paper.blend(light).into();
                    for ink in [
                        t.text_primary,
                        t.text_secondary,
                        t.text_tertiary,
                        t.accent_text,
                    ] {
                        let ratio = contrast(ink, bg);
                        assert!(ratio >= 4.5, "{mode:?} {ink:?} over {bg:?}: {ratio}");
                    }
                    assert!(contrast(t.accent, bg) >= 3.);
                }
            }
        }
    }

    #[test]
    fn glass_highlights_keep_toolbar_labels_legible() {
        use crate::glass;
        for mode in [WindowAppearance::Light, WindowAppearance::Dark] {
            let t = theme(mode);
            for base in [t.background, t.paper, t.navigation, t.surface] {
                let [top, bottom] = glass::raised_colors(&t);
                for bg in [
                    base.blend(top).blend(glass::rim_highlight(&t)),
                    base.blend(bottom),
                    base.blend(t.accent_soft),
                ] {
                    for ink in [t.text_primary, t.text_secondary, t.accent_text] {
                        let ratio = contrast(ink, bg);
                        assert!(ratio >= 4.5, "{mode:?} {ink:?} over {bg:?}: {ratio}");
                    }
                }
            }
            let top = Hsla::from(rgb(if t.dark { IVORY } else { INDIGO }));
            assert!(contrast(t.selected_ink, top.blend(rgba(glass::PRIMARY_GLINT).into())) >= 4.5);
        }
    }

    #[test]
    fn text_and_focus_are_legible_across_appearances() {
        for mode in [
            WindowAppearance::Light,
            WindowAppearance::Dark,
            WindowAppearance::VibrantLight,
            WindowAppearance::VibrantDark,
        ] {
            let t = theme(mode);
            for bg in [t.paper, t.surface, t.background, t.navigation] {
                for fg in [
                    t.text_primary,
                    t.text_secondary,
                    t.text_tertiary,
                    t.accent_text,
                ] {
                    assert!(contrast(fg, bg) >= 4.5);
                }
                assert!(contrast(t.accent, bg) >= 3.);
            }
            for stop in if t.dark {
                [IVORY, PERIWINKLE]
            } else {
                [INDIGO, INK]
            } {
                assert!(contrast(t.selected_ink, rgb(stop).into()) >= 4.5);
            }
        }
    }
}
