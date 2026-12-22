//! Every frame of an animated GIF, WebP or PNG.

use std::io::Cursor;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, DynamicImage, Frames, ImageFormat};

use crate::{DecodeError, Decoded, Limits};

/// One frame of an animation: the whole canvas, with disposal and blending applied.
#[derive(Clone, Debug)]
pub struct Frame {
    /// The picture to show.
    pub picture: Decoded,
    /// How long to show it.
    pub delay: Duration,
}

/// The most decoded bytes one animation may hold. A longer one shows its first frame.
pub const MAX_ANIMATION_BYTES: usize = 16 * 1024 * 1024;

/// A delay at or below this is read as [`SLOW_DELAY`], as browsers do.
const FAST_DELAY: Duration = Duration::from_millis(10);
/// What a delay of [`FAST_DELAY`] or less means.
const SLOW_DELAY: Duration = Duration::from_millis(100);

/// The frames of `bytes`, each downscaled to fit `target_long_edge`.
///
/// Empty when the source is a still, when it has one frame, or when its frames would exceed
/// [`MAX_ANIMATION_BYTES`]. The caller shows [`crate::decode_scaled`] then.
///
/// # Errors
///
/// [`DecodeError::Decode`] for a damaged animation.
pub fn decode_frames(
    bytes: &[u8],
    target_long_edge: u32,
    limits: Limits,
) -> Result<Vec<Frame>, DecodeError> {
    let max = target_long_edge.min(limits.max_dimension).max(1);
    let cursor = Cursor::new(bytes);
    let frames: Frames<'_> = match image::guess_format(bytes)? {
        ImageFormat::Gif => GifDecoder::new(cursor)?.into_frames(),
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(cursor)?;
            if !decoder.has_animation() {
                return Ok(Vec::new());
            }
            decoder.into_frames()
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::new(cursor)?;
            if !decoder.is_apng()? {
                return Ok(Vec::new());
            }
            decoder.apng()?.into_frames()
        }
        _ => return Ok(Vec::new()),
    };

    let mut out = Vec::new();
    let mut held = 0;
    for frame in frames {
        let frame = frame?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let delay =
            Duration::from_micros(u64::from(numerator) * 1000 / u64::from(denominator.max(1)));
        let picture = crate::finish(DynamicImage::ImageRgba8(frame.into_buffer()), max)?;
        held += picture.texels.len();
        if held > MAX_ANIMATION_BYTES {
            return Ok(Vec::new());
        }
        out.push(Frame {
            picture,
            delay: if delay <= FAST_DELAY {
                SLOW_DELAY
            } else {
                delay
            },
        });
    }
    if out.len() < 2 {
        out.clear();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Rgba, RgbaImage};

    use super::*;

    /// A GIF with one solid 2×2 frame for each colour.
    fn gif(frames: &[([u8; 4], u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = GifEncoder::new(&mut bytes);
        for &(colour, millis) in frames {
            let frame = image::Frame::from_parts(
                RgbaImage::from_pixel(2, 2, Rgba(colour)),
                0,
                0,
                Delay::from_numer_denom_ms(millis, 1),
            );
            encoder.encode_frame(frame).expect("a small frame encodes");
        }
        drop(encoder);
        bytes
    }

    #[test]
    fn an_animation_keeps_its_frames_and_reads_a_tiny_delay_as_slow() {
        let bytes = gif(&[([255, 0, 0, 255], 40), ([0, 255, 0, 255], 0)]);
        let frames = decode_frames(&bytes, 64, Limits::default()).expect("a good GIF");
        assert_eq!(frames.len(), 2);
        assert_eq!(&frames[0].picture.texels[..4], &[255, 0, 0, 255]);
        assert_eq!(&frames[1].picture.texels[..4], &[0, 255, 0, 255]);
        assert_eq!(frames[0].delay, Duration::from_millis(40));
        assert_eq!(frames[1].delay, SLOW_DELAY);
    }

    #[test]
    fn one_frame_is_a_still() {
        let bytes = gif(&[([255, 0, 0, 255], 40)]);
        assert!(
            decode_frames(&bytes, 64, Limits::default())
                .expect("a good GIF")
                .is_empty()
        );
    }
}
