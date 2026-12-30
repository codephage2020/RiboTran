use std::sync::atomic::{AtomicBool, Ordering};

/// Composite RGBA before handing pixels to a recognizer that ignores alpha.
/// Pick a background that contrasts with the visible ink. Hidden RGB values
/// must neither influence the choice nor show up as text.
/// Returns false on cancellation, in which case the caller drops the image.
pub fn flatten_alpha(rgba: &mut [u8], cancel: &AtomicBool) -> bool {
    const CHUNK: usize = 1024 * 1024;
    let mut balance = 0_i64;
    let mut opaque = true;
    for chunk in rgba.chunks(CHUNK) {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        for &[r, g, b, a] in chunk.as_chunks::<4>().0 {
            opaque &= a == 255;
            let luma = 77 * i64::from(r) + 150 * i64::from(g) + 29 * i64::from(b);
            balance += (luma - 128 * 256) * i64::from(a);
        }
    }
    if opaque {
        return true;
    }
    let bg = if balance <= 0 { 255 } else { 0 };
    for chunk in rgba.chunks_mut(CHUNK) {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        for pixel in chunk.as_chunks_mut::<4>().0 {
            let a = u32::from(pixel[3]);
            if a < 255 {
                for c in &mut pixel[..3] {
                    *c = ((u32::from(*c) * a + bg * (255 - a) + 127) / 255) as u8;
                }
                pixel[3] = 255;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_ink_uses_only_visible_pixels_to_choose_contrast() {
        for (ink, bg) in [(0, 255), (255, 0)] {
            let mut rgba = [bg, bg, bg, 0, ink, ink, ink, 128, 123, 129, 86, 0];
            assert!(flatten_alpha(&mut rgba, &AtomicBool::new(false)));
            let blended = if ink == 0 { 127 } else { 128 };
            assert_eq!(
                rgba,
                [
                    bg, bg, bg, 255, blended, blended, blended, 255, bg, bg, bg, 255
                ]
            );
        }
        let mut rgba = [3, 9, 27, 255, 0, 255, 255, 255];
        assert!(!flatten_alpha(&mut rgba, &AtomicBool::new(true)));
        assert!(flatten_alpha(&mut rgba, &AtomicBool::new(false)));
        assert_eq!(rgba, [3, 9, 27, 255, 0, 255, 255, 255]);
    }
}
