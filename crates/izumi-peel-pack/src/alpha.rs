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

/// Maximum share of visible pixels allowed on a white-ish anti-aliased fringe (`EC-01`).
pub const WHITE_FRINGE_MAX_RATIO: f64 = 0.008;
/// Maximum share of visible pixels allowed with low partial alpha (`RT-02`).
pub const LOW_ALPHA_MAX_RATIO: f64 = 0.015;
/// Connected components smaller than this many pixels count as stray islands (`EC-01`).
pub const STRAY_ISLAND_MAX_PIXELS: u32 = 16;

/// Result of auditing one layer's alpha channel (`RT-02` / `EC-01`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlphaAuditReport {
    /// Pixels that survive the `alpha >= 16` threshold.
    pub visible_pixels: u64,
    /// 4-connected components smaller than [`STRAY_ISLAND_MAX_PIXELS`], the main blob excluded.
    pub stray_islands: u32,
    /// Pixels with `16 <= alpha < 240` and `R, G, B >= 235`, over `visible_pixels`.
    pub white_fringe_ratio: f64,
    /// Pixels with `16 <= alpha < 64`, over `visible_pixels`.
    pub low_alpha_ratio: f64,
    /// Small layers (eye whites, teeth, hands) legitimately contain near-white fully visible
    /// pixels, so the white-fringe ratio is not gated for them.
    pub is_small_layer: bool,
}

impl AlphaAuditReport {
    pub fn white_fringe_ok(&self) -> bool {
        self.white_fringe_ratio <= WHITE_FRINGE_MAX_RATIO
    }

    pub fn low_alpha_ok(&self) -> bool {
        self.low_alpha_ratio <= LOW_ALPHA_MAX_RATIO
    }

    /// `RT-02` gate: the low-alpha ratio always applies, the white-fringe ratio only for
    /// regular layers.
    pub fn passes(&self) -> bool {
        self.low_alpha_ok() && (self.is_small_layer || self.white_fringe_ok())
    }

    /// Human-readable reasons the layer fails the gate (empty when it passes).
    pub fn failures(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.low_alpha_ok() {
            out.push(format!(
                "low_alpha_ratio {:.4} > {LOW_ALPHA_MAX_RATIO:.3} (semi-transparent 16..64)",
                self.low_alpha_ratio
            ));
        }
        if !self.is_small_layer && !self.white_fringe_ok() {
            out.push(format!(
                "white_fringe_ratio {:.4} > {WHITE_FRINGE_MAX_RATIO:.3} (near-white 16..240 edge pixels)",
                self.white_fringe_ratio
            ));
        }
        out
    }

    /// One-line audit summary for CLI warnings.
    pub fn summary(&self) -> String {
        format!(
            "alpha audit: visible={} stray_islands={} white_fringe={:.4} low_alpha={:.4}{}",
            self.visible_pixels,
            self.stray_islands,
            self.white_fringe_ratio,
            self.low_alpha_ratio,
            if self.is_small_layer {
                " (small layer: white fringe not gated)"
            } else {
                ""
            }
        )
    }
}

/// Audits alpha hygiene of a layer (`RT-02` / `EC-01`): stray islands, white fringe, low alpha.
pub fn audit_layer_alpha(img: &RgbaImage, is_small_layer: bool) -> AlphaAuditReport {
    let mut visible = 0u64;
    let mut fringe = 0u64;
    let mut low = 0u64;

    for px in img.pixels() {
        let alpha = px[3];
        if alpha < ALPHA_NOISE_THRESHOLD {
            continue;
        }
        visible += 1;
        if alpha < 64 {
            low += 1;
        }
        if alpha < 240 && px[0] >= 235 && px[1] >= 235 && px[2] >= 235 {
            fringe += 1;
        }
    }

    let ratio = |n: u64| {
        if visible == 0 {
            0.0
        } else {
            n as f64 / visible as f64
        }
    };

    AlphaAuditReport {
        visible_pixels: visible,
        stray_islands: count_stray_islands(img),
        white_fringe_ratio: ratio(fringe),
        low_alpha_ratio: ratio(low),
        is_small_layer,
    }
}

/// Counts 4-connected visible components smaller than [`STRAY_ISLAND_MAX_PIXELS`], ignoring the
/// largest component (the layer body itself).
fn count_stray_islands(img: &RgbaImage) -> u32 {
    fn is_visible(img: &RgbaImage, x: u32, y: u32) -> bool {
        img.get_pixel(x, y)[3] >= ALPHA_NOISE_THRESHOLD
    }

    fn push_if_visible(
        img: &RgbaImage,
        seen: &mut [bool],
        stack: &mut Vec<(u32, u32)>,
        width: u32,
        x: u32,
        y: u32,
    ) {
        let i = (y * width + x) as usize;
        if !seen[i] && is_visible(img, x, y) {
            seen[i] = true;
            stack.push((x, y));
        }
    }

    let (w, h) = img.dimensions();
    let mut seen = vec![false; (w as usize) * (h as usize)];
    let mut areas: Vec<u32> = Vec::new();
    let mut stack: Vec<(u32, u32)> = Vec::new();

    for y in 0..h {
        for x in 0..w {
            let start = (y * w + x) as usize;
            if seen[start] || !is_visible(img, x, y) {
                continue;
            }
            let mut area = 0u32;
            seen[start] = true;
            stack.push((x, y));
            while let Some((cx, cy)) = stack.pop() {
                area += 1;
                if cx > 0 {
                    push_if_visible(img, &mut seen, &mut stack, w, cx - 1, cy);
                }
                if cy > 0 {
                    push_if_visible(img, &mut seen, &mut stack, w, cx, cy - 1);
                }
                if cx + 1 < w {
                    push_if_visible(img, &mut seen, &mut stack, w, cx + 1, cy);
                }
                if cy + 1 < h {
                    push_if_visible(img, &mut seen, &mut stack, w, cx, cy + 1);
                }
            }
            areas.push(area);
        }
    }

    let Some((main_pos, _)) = areas.iter().enumerate().max_by_key(|(_, area)| **area) else {
        return 0;
    };
    areas
        .iter()
        .enumerate()
        .filter(|(pos, area)| *pos != main_pos && **area < STRAY_ISLAND_MAX_PIXELS)
        .count() as u32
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

    fn sprite_32() -> RgbaImage {
        let mut img = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
        for y in 8..24 {
            for x in 8..24 {
                img.put_pixel(x, y, Rgba([120, 80, 200, 255]));
            }
        }
        img
    }

    #[test]
    fn rt02_clean_layer_passes_the_alpha_gate() {
        let report = audit_layer_alpha(&sprite_32(), false);
        assert_eq!(report.visible_pixels, 16 * 16);
        assert_eq!(report.stray_islands, 0);
        assert_eq!(report.white_fringe_ratio, 0.0);
        assert_eq!(report.low_alpha_ratio, 0.0);
        assert!(report.passes());
        assert!(report.failures().is_empty());
    }

    #[test]
    fn ec01_stray_islands_are_counted() {
        let mut img = sprite_32();
        // Two detached 2x2 / 1x1 dust blobs plus one 6x6 blob (not "small").
        for y in 2..4 {
            for x in 2..4 {
                img.put_pixel(x, y, Rgba([10, 20, 30, 255]));
            }
        }
        img.put_pixel(29, 29, Rgba([10, 20, 30, 255]));
        for y in 26..32 {
            for x in 0..6 {
                img.put_pixel(x, y, Rgba([10, 20, 30, 255]));
            }
        }
        let report = audit_layer_alpha(&img, false);
        assert_eq!(
            report.stray_islands, 2,
            "4px + 1px blobs; 6x6 blob is not small"
        );
        assert!(
            report.passes(),
            "stray islands are reported, they do not fail the gate"
        );
    }

    #[test]
    fn ec01_white_fringe_over_threshold_is_detected() {
        let mut img = RgbaImage::from_pixel(100, 100, Rgba([0, 0, 0, 0]));
        // 1000 visible pixels, 20 of them near-white semi-transparent => 2% > 0.8%.
        for y in 10..40 {
            for x in 10..40 {
                img.put_pixel(x, y, Rgba([120, 80, 200, 255]));
            }
        }
        for x in 10..30 {
            img.put_pixel(x, 9, Rgba([250, 250, 250, 128]));
        }
        let report = audit_layer_alpha(&img, false);
        assert!(report.white_fringe_ratio > WHITE_FRINGE_MAX_RATIO);
        assert!(!report.passes());
        assert!(report.failures().iter().any(|f| f.contains("white_fringe")));
    }

    #[test]
    fn rt02_eyewhite_white_is_not_flagged_as_fringe() {
        let mut img = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        for y in 10..50 {
            for x in 10..50 {
                // Pure white eye white, half of it with partial alpha.
                let alpha = if y % 2 == 0 { 255 } else { 200 };
                img.put_pixel(x, y, Rgba([255, 255, 255, alpha]));
            }
        }
        let big = audit_layer_alpha(&img, false);
        assert!(
            !big.passes(),
            "a regular layer with that much near-white must fail"
        );
        let small = audit_layer_alpha(&img, true);
        assert!(
            small.passes(),
            "eyewhite must not be flagged for near-white pixels"
        );
        assert!(small.white_fringe_ratio > WHITE_FRINGE_MAX_RATIO);
    }

    #[test]
    fn rt02_low_alpha_ratio_over_threshold_is_detected() {
        let mut img = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
        for y in 0..10 {
            for x in 0..10 {
                // 100 px window: 20 solid + 10 semi-transparent 32 => >1.5%.
                img.put_pixel(x, y, Rgba([60, 70, 80, 255]));
            }
        }
        for x in 0..10 {
            img.put_pixel(x, 10, Rgba([60, 70, 80, 32]));
        }
        let report = audit_layer_alpha(&img, false);
        assert!(report.low_alpha_ratio > LOW_ALPHA_MAX_RATIO);
        assert!(!report.passes());
        assert!(report.failures().iter().any(|f| f.contains("low_alpha")));
    }
}
