use crate::error::PackError;
use image::{DynamicImage, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::Cursor;

/// Pixel alpha values strictly below this threshold are treated as background noise.
pub const ALPHA_NOISE_THRESHOLD: u8 = 16;

/// Bounding rectangle in `psd2live-layout` v1 coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// Decodes PNG bytes into an 8-bit straight (unpremultiplied) RGBA image.
pub fn decode_straight_rgba_srgb(bytes: &[u8]) -> Result<RgbaImage, PackError> {
    let dyn_img: DynamicImage = image::load_from_memory_with_format(bytes, ImageFormat::Png)?;
    Ok(dyn_img.to_rgba8())
}

/// Encodes an `RgbaImage` as lossless PNG bytes (without non-sRGB iCCP chunks).
pub fn encode_png_rgba(img: &RgbaImage) -> Result<Vec<u8>, PackError> {
    let mut out = Vec::new();
    let mut cursor = Cursor::new(&mut out);
    DynamicImage::ImageRgba8(img.clone()).write_to(&mut cursor, ImageFormat::Png)?;
    Ok(out)
}

/// Zeroes out stray background pixels (`alpha < 16`) and crops to the tight bounding box.
pub fn strip_alpha_noise_and_crop(img: &mut RgbaImage) -> Result<(RgbaImage, Rect), PackError> {
    let (w, h) = img.dimensions();
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    for y in 0..h {
        for x in 0..w {
            let px = img.get_pixel_mut(x, y);
            if px[3] < ALPHA_NOISE_THRESHOLD {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
                px[3] = 0;
            } else {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if !found {
        return Err(PackError::EmptyLayerPixels);
    }

    let crop_w = max_x - min_x + 1;
    let crop_h = max_y - min_y + 1;
    let cropped = image::imageops::crop_imm(img, min_x, min_y, crop_w, crop_h).to_image();
    let rect = Rect {
        left: f64::from(min_x),
        top: f64::from(min_y),
        width: f64::from(crop_w),
        height: f64::from(crop_h),
    };
    Ok((cropped, rect))
}

/// Verifies that no stray low-alpha pixels (`1..=15`) remain (RT-02).
pub fn verify_no_stray_low_alpha(img: &RgbaImage) -> Result<(), PackError> {
    let (w, h) = img.dimensions();
    for y in 0..h {
        for x in 0..w {
            let alpha = img.get_pixel(x, y)[3];
            if (1..ALPHA_NOISE_THRESHOLD).contains(&alpha) {
                return Err(PackError::StrayLowAlpha { x, y, alpha });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn rt02_strips_alpha_under_16_before_bbox_crop() {
        let mut img = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        // Stray Nano Banana 3 corner noise (alpha = 4) that would inflate bbox if > 0.
        img.put_pixel(0, 0, Rgba([255, 255, 255, 4]));
        img.put_pixel(63, 63, Rgba([255, 255, 255, 15]));
        // Real sprite region at (20..30, 10..25).
        for y in 10..25 {
            for x in 20..30 {
                img.put_pixel(x, y, Rgba([120, 80, 200, 255]));
            }
        }

        let (cropped, rect) = strip_alpha_noise_and_crop(&mut img).expect("crop succeeds");
        assert_eq!(cropped.dimensions(), (10, 15));
        assert_eq!(
            rect,
            Rect {
                left: 20.0,
                top: 10.0,
                width: 10.0,
                height: 15.0,
            }
        );
        verify_no_stray_low_alpha(&cropped).expect("no stray low alpha");
    }

    #[test]
    fn rt02_rejects_empty_transparent_layer() {
        let mut img = RgbaImage::from_pixel(32, 32, Rgba([255, 255, 255, 5]));
        let err = strip_alpha_noise_and_crop(&mut img).expect_err("expected Err");
        assert!(matches!(err, PackError::EmptyLayerPixels));
    }
}
