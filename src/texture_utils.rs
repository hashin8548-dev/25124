//! Precision-aware conversion for source PNG channels destined for 8-bit GPU formats.
//!
//! Owner-authored 16-bit PNGs remain untouched on disk. Conversion happens only when the
//! existing renderer/compiler explicitly targets an 8-bit RGBA semantic image.

use image::{DynamicImage, ImageBuffer, Rgba};

/// Quantize a UNORM16 component to UNORM8 using round-to-nearest.
///
/// Division by 257 maps [0, 65535] to [0, 255], because 65535 = 257 * 255.
/// Adding 128 implements round-half-up for this integer division.
#[inline]
pub(crate) fn unorm16_to_unorm8(value: u16) -> u8 {
    ((u32::from(value) + 128) / 257) as u8
}

/// Convert Bevy's GPU-facing little-endian RGBA16 UNORM payload to RGBA8 UNORM.
///
/// Bevy 0.20.1 exposes Rgba16Unorm texels as little-endian u16 values, including
/// on the supported x64 target. Require complete four-channel pixels and preserve
/// channel order and alpha.
pub(crate) fn rgba16_unorm_bytes_to_rgba8(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() % 8 != 0 {
        return None;
    }

    let mut output = Vec::with_capacity(bytes.len() / 2);
    for pixel in bytes.chunks_exact(8) {
        for channel in pixel.chunks_exact(2) {
            let sample = u16::from_le_bytes([channel[0], channel[1]]);
            output.push(unorm16_to_unorm8(sample));
        }
    }
    Some(output)
}

/// Convert a decoded PNG image to the renderer/compiler's 8-bit RGBA working format.
///
/// The conversion always passes through RGBA16 so 8-bit sources retain their exact
/// values while 16-bit sources receive the same documented UNORM quantization.
pub(crate) fn dynamic_image_to_rgba8_unorm(image: DynamicImage) -> image::RgbaImage {
    let source = image.to_rgba16();
    let (width, height) = source.dimensions();

    ImageBuffer::from_fn(width, height, |x, y| {
        let [r, g, b, a] = source.get_pixel(x, y).0;
        Rgba([
            unorm16_to_unorm8(r),
            unorm16_to_unorm8(g),
            unorm16_to_unorm8(b),
            unorm16_to_unorm8(a),
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    #[test]
    fn unorm16_to_unorm8_rounds_to_nearest_at_boundaries() {
        let cases = [
            (0, 0),
            (1, 0),
            (128, 0),
            (255, 1),
            (256, 1),
            (257, 1),
            (32_639, 127),
            (32_768, 128),
            (65_406, 254),
            (65_408, 255),
            (65_535, 255),
        ];

        for (source, expected) in cases {
            assert_eq!(
                unorm16_to_unorm8(source),
                expected,
                "unexpected UNORM16 to UNORM8 conversion for {source}"
            );
        }
    }

    #[test]
    fn rgba16_byte_conversion_is_little_endian_and_preserves_channel_order_and_alpha() {
        let source = [0_u16, 128, 32_768, 65_535];
        let bytes: Vec<u8> = source.into_iter().flat_map(u16::to_le_bytes).collect();

        assert_eq!(
            rgba16_unorm_bytes_to_rgba8(&bytes).unwrap(),
            [0, 0, 128, 255]
        );
        assert!(rgba16_unorm_bytes_to_rgba8(&bytes[..7]).is_none());
        assert!(rgba16_unorm_bytes_to_rgba8(&[]).unwrap().is_empty());
    }

    #[test]
    fn dynamic_image_conversion_preserves_existing_rgba8_pixels_exactly() {
        let source = RgbaImage::from_raw(2, 1, vec![0, 1, 127, 128, 254, 255, 200, 17]).unwrap();

        assert_eq!(
            dynamic_image_to_rgba8_unorm(DynamicImage::ImageRgba8(source.clone())),
            source
        );
    }

    #[test]
    fn dynamic_image_conversion_quantizes_rgba16_channels_and_alpha() {
        let source = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_raw(
            2,
            1,
            vec![0, 128, 32_768, 65_535, 65_535, 32_768, 257, 65_408],
        )
        .unwrap();

        let converted = dynamic_image_to_rgba8_unorm(DynamicImage::ImageRgba16(source));
        assert_eq!(converted.as_raw(), &[0, 0, 128, 255, 255, 128, 1, 255]);
    }
}
