//! WinRT needs opaque BGRA. Transparent pixels may contain arbitrary RGB
//! values, including text that is completely hidden in the original image.

use super::{AtomicBool, OcrError, check_active};

const CHUNK: usize = 1024 * 1024;

pub(super) fn prepare(
    rgba: &mut [u8],
    has_alpha: bool,
    cancel: &AtomicBool,
) -> Result<(), OcrError> {
    if has_alpha && !ribotran_ocr_layout::flatten_alpha(rgba, cancel) {
        return Err(OcrError::Failed("识别已停止。".into()));
    }
    for chunk in rgba.chunks_mut(CHUNK) {
        check_active(cancel)?;
        for p in chunk.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_colors_become_bgra_without_changing_their_values() {
        for alpha in [true, false] {
            let mut pixels = [10, 90, 128, 255, 255, 2, 8, 255];
            prepare(&mut pixels, alpha, &AtomicBool::new(false)).unwrap();
            assert_eq!(pixels, [128, 90, 10, 255, 8, 2, 255, 255]);
        }
    }

    #[test]
    fn hidden_colors_neither_vote_nor_survive_the_composite() {
        for ink in [0, 255] {
            let bg = 255 - ink;
            let mut pixels = vec![ink, ink, ink, 255, ink, ink, ink, 128];
            for _ in 0..32 {
                pixels.extend([bg, bg, bg, 0, 103, 21, 80, 0]);
            }
            prepare(&mut pixels, true, &AtomicBool::new(false)).unwrap();
            assert_eq!(pixels[..4], [ink, ink, ink, 255]);
            let half = if ink == 0 { 127 } else { 128 };
            assert_eq!(pixels[4..8], [half, half, half, 255]);
            assert!(
                pixels[8..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| *p == [bg, bg, bg, 255])
            );
        }
    }

    #[test]
    fn fully_transparent_pages_become_blank_and_cancellation_precedes_conversion() {
        let mut pixels = [1, 2, 3, 0, 127, 224, 255, 0];
        for alpha in [true, false] {
            assert!(prepare(&mut pixels, alpha, &AtomicBool::new(true)).is_err());
            assert_eq!(pixels[0], 1);
        }
        prepare(&mut pixels, true, &AtomicBool::new(false)).unwrap();
        assert_eq!(pixels, [255; 8]);
    }
}
