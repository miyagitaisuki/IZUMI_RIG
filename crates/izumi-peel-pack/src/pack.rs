//! Layer packing: sanitize names, order by painter's rank, strip alpha noise and
//! write `parts/*.png` + `layout.json` (`psd2live-layout` v1).

use crate::alpha::{
    audit_layer_alpha, decode_straight_rgba_srgb, encode_png_rgba, strip_alpha_noise_and_crop,
    verify_no_stray_low_alpha,
};
use crate::error::PackError;
use crate::manifest::{
    validate_manifest_and_assets, validate_raw_manifest_json, Canvas, GroupEntry, ImageRef,
    LayerEntry, LayoutManifest,
};
use image::imageops::FilterType;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Rank used for layers whose name is not in the vocabulary (drawn last, no group).
pub const UNKNOWN_RANK: usize = 999;

/// Normalized stems whose near-white pixels are legitimate (`EC-01` false positives):
/// eye whites, nose, teeth/tongue/mouth interiors and hands.
const SMALL_LAYER_STEMS: &[&str] = &[
    "eyewhite", "irides", "iris", "eyelash", "eyebrow", "nose", "mouth", "tooth", "tongue",
];

/// True when `stem` (raw file stem) names a small layer that must not be gated on white fringe.
pub fn is_small_layer_stem(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    let normalized = normalize_stem(&lower);
    SMALL_LAYER_STEMS.contains(&normalized.as_str())
        || normalized == "hand"
        || normalized.starts_with("hand_")
}

/// Options for one packing run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PackOptions {
    /// Canvas size declared in `layout.json`; also the required layer image size (`EC-03`).
    pub canvas: (f64, f64),
    /// Resize mismatching layers to the canvas with Lanczos3 instead of failing (`EC-03`).
    pub resize_to_canvas: bool,
    /// Fail closed when a regular layer breaks the `RT-02` alpha gate.
    pub strict_alpha: bool,
}

impl PackOptions {
    pub fn new(canvas: (f64, f64)) -> Self {
        Self {
            canvas,
            resize_to_canvas: false,
            strict_alpha: false,
        }
    }
}

/// One vocabulary entry: painter's rank plus optional group path.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LayerRule {
    pub rank: usize,
    #[serde(default)]
    pub group: Option<String>,
}

/// Exact-name vocabulary mapping a normalized layer name to its rank/group.
#[derive(Debug, Clone)]
pub struct LayerVocabulary {
    rules: BTreeMap<String, LayerRule>,
}

const DEFAULT_RULES: &[(&str, usize, Option<&str>)] = &[
    ("back_hair", 10, Some("head")),
    ("ear", 20, Some("head")),
    ("ears", 20, Some("head")),
    ("neck", 30, None),
    ("footwear", 34, None),
    ("legwear", 36, None),
    ("bottomwear", 38, None),
    ("topwear", 40, None),
    ("body", 40, None),
    ("face", 50, Some("head")),
    ("face_detail", 55, Some("head")),
    ("eyewhite", 60, Some("head/eyes")),
    ("irides", 65, Some("head/eyes")),
    ("iris", 65, Some("head/eyes")),
    ("eyelash", 70, Some("head/eyes")),
    ("eyebrow", 75, Some("head")),
    ("nose", 80, Some("head")),
    ("mouth", 85, Some("head")),
    ("tooth", 85, Some("head")),
    ("tongue", 85, Some("head")),
    ("hand", 90, Some("hand_system")),
    ("handwear", 90, Some("hand_system")),
    ("arm", 90, Some("hand_system")),
    ("side_hair", 95, Some("head")),
    ("front_hair", 100, Some("head")),
];

impl Default for LayerVocabulary {
    fn default() -> Self {
        let rules = DEFAULT_RULES
            .iter()
            .map(|(name, rank, group)| {
                (
                    (*name).to_owned(),
                    LayerRule {
                        rank: *rank,
                        group: group.map(str::to_owned),
                    },
                )
            })
            .collect();
        Self { rules }
    }
}

impl LayerVocabulary {
    /// Loads a JSON file `{ "name": { "rank": 10, "group": "head" }, ... }` that
    /// extends/overrides the built-in vocabulary.
    pub fn from_json_file(path: &Path) -> Result<Self, PackError> {
        let text = fs::read_to_string(path).map_err(|source| PackError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let extra: BTreeMap<String, LayerRule> = serde_json::from_str(&text)?;
        let mut vocab = Self::default();
        for (name, rule) in extra {
            vocab.rules.insert(name.to_ascii_lowercase(), rule);
        }
        Ok(vocab)
    }

    /// Returns `(rank, group)` using exact match after stripping `_l/_r/_left/_right`
    /// (or `-l/-r/-left/-right` from `see-through --tblr_split`) and trailing `_<digits>`/`-<digits>`.
    /// Unknown names yield `None`.
    pub fn lookup(&self, stem: &str) -> Option<(usize, Option<&str>)> {
        let lower = stem.to_ascii_lowercase();
        let candidates = [lower.clone(), normalize_stem(&lower)];
        candidates.iter().find_map(|c| {
            self.rules
                .get(c)
                .map(|rule| (rule.rank, rule.group.as_deref()))
        })
    }
}

fn normalize_stem(lower: &str) -> String {
    let mut s = lower;
    // Strip trailing `_<digits>` / `-<digits>` first, then a side suffix (so `hand_l_2` and `eyewhite-l` work).
    for _ in 0..2 {
        if let Some((head, tail)) = s.rsplit_once(['_', '-']) {
            let is_num = !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit());
            if is_num || matches!(tail, "l" | "r" | "left" | "right") {
                s = head;
            }
        }
    }
    s.to_owned()
}

/// Lowercases to `[a-z0-9_-]`, maps spaces to `_`, drops everything else.
pub fn sanitize_ascii_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else if ch == ' ' {
            out.push('_');
        }
    }
    if out.is_empty() {
        "layer".to_owned()
    } else {
        out
    }
}

/// Packs every `*.png` in `input_dir` into `out_dir`. Returns the stems that were not in
/// the vocabulary (placed last, ungrouped) so callers can warn.
pub fn pack_directory(
    name: &str,
    input_dir: &Path,
    out_dir: &Path,
    options: PackOptions,
    vocab: &LayerVocabulary,
) -> Result<Vec<String>, PackError> {
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| PackError::Io { path, source }
    };

    let mut inputs: Vec<(String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(input_dir).map_err(io_err(input_dir))? {
        let path = entry.map_err(io_err(input_dir))?.path();
        if path.extension().and_then(|s| s.to_str()) == Some("png") {
            let raw_stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("layer");
            inputs.push((sanitize_ascii_stem(raw_stem), path));
        }
    }

    let mut seen = HashSet::new();
    for (stem, path) in &inputs {
        if !seen.insert(stem.clone()) {
            return Err(PackError::DuplicateLayerName {
                stem: stem.clone(),
                path: path.clone(),
            });
        }
    }
    if inputs.is_empty() {
        return Err(PackError::ManifestValidation(format!(
            "no .png layers found in {}",
            input_dir.display()
        )));
    }
    inputs.sort_by_key(|(stem, _)| {
        let rank = vocab.lookup(stem).map_or(UNKNOWN_RANK, |(r, _)| r);
        (rank, stem.clone())
    });

    // Build everything in a sibling temp dir, then swap it in, so a failure never leaves
    // a half-written (or stale-mixed) output directory behind.
    let staging = staging_dir(out_dir);
    let _ = fs::remove_dir_all(&staging);
    let result = build_into(name, &inputs, &staging, options, vocab);
    match result {
        Ok(unknown) => {
            // Replace only what we own (`parts/`, `layout.json`); never wipe `out_dir`.
            fs::create_dir_all(out_dir).map_err(io_err(out_dir))?;
            let parts = out_dir.join("parts");
            if parts.exists() {
                fs::remove_dir_all(&parts).map_err(io_err(&parts))?;
            }
            fs::rename(staging.join("parts"), &parts).map_err(io_err(&parts))?;
            let layout = out_dir.join("layout.json");
            fs::rename(staging.join("layout.json"), &layout).map_err(io_err(&layout))?;
            let _ = fs::remove_dir_all(&staging);
            Ok(unknown)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

fn staging_dir(out_dir: &Path) -> PathBuf {
    let mut name = out_dir
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".packing");
    out_dir.with_file_name(name)
}

fn build_into(
    name: &str,
    inputs: &[(String, PathBuf)],
    root: &Path,
    options: PackOptions,
    vocab: &LayerVocabulary,
) -> Result<Vec<String>, PackError> {
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| PackError::Io { path, source }
    };
    let canvas_w = options.canvas.0 as u32;
    let canvas_h = options.canvas.1 as u32;
    if canvas_w == 0 || canvas_h == 0 {
        return Err(PackError::ManifestValidation(format!(
            "canvas must be at least 1x1, got {}x{}",
            options.canvas.0, options.canvas.1
        )));
    }
    let parts_dir = root.join("parts");
    fs::create_dir_all(&parts_dir).map_err(io_err(&parts_dir))?;

    let mut layers = Vec::with_capacity(inputs.len());
    let mut unknown = Vec::new();
    for (stem, path) in inputs {
        let raw = fs::read(path).map_err(io_err(path))?;
        let mut img = decode_straight_rgba_srgb(&raw)?;

        // `EC-03`: every layer must share the canvas size unless explicitly renormalized.
        let (img_w, img_h) = img.dimensions();
        if (img_w, img_h) != (canvas_w, canvas_h) {
            if !options.resize_to_canvas {
                return Err(PackError::LayerDimensionMismatch {
                    path: path.clone(),
                    actual_w: img_w,
                    actual_h: img_h,
                    canvas_w,
                    canvas_h,
                });
            }
            eprintln!(
                "warning: resized {stem} from {img_w}x{img_h} to {canvas_w}x{canvas_h} \
                 (--resize-to-canvas, Lanczos3)"
            );
            img = image::imageops::resize(&img, canvas_w, canvas_h, FilterType::Lanczos3);
        }

        let (cropped, rect) = strip_alpha_noise_and_crop(&mut img)?;
        verify_no_stray_low_alpha(&cropped)?;

        let is_small_layer = is_small_layer_stem(stem);
        let audit = audit_layer_alpha(&cropped, is_small_layer);
        if audit.stray_islands > 0 {
            eprintln!(
                "warning: {stem}: {} stray alpha island(s) smaller than {} px \
                 (EC-01 dust, check the peel pass)",
                audit.stray_islands,
                crate::alpha::STRAY_ISLAND_MAX_PIXELS
            );
        }
        if !audit.passes() {
            let detail = audit.failures().join("; ");
            if options.strict_alpha && !is_small_layer {
                return Err(PackError::AlphaGateFailed {
                    stem: stem.clone(),
                    detail,
                });
            }
            eprintln!("warning: {stem}: alpha gate RT-02 not met -> {detail}");
        }

        let rel_path = format!("parts/{stem}.png");
        let out_png = root.join(&rel_path);
        fs::write(&out_png, encode_png_rgba(&cropped)?).map_err(io_err(&out_png))?;

        let group = match vocab.lookup(stem) {
            Some((_, g)) => g.map(str::to_owned),
            None => {
                unknown.push(stem.clone());
                None
            }
        };
        layers.push(LayerEntry {
            id: format!("layer_{stem}"),
            name: stem.to_ascii_uppercase(),
            group,
            image: ImageRef {
                path: rel_path,
                width: f64::from(cropped.width()),
                height: f64::from(cropped.height()),
            },
            rect,
            tags: Vec::new(),
            variant: None,
            visible: Some(true),
            opacity: Some(1.0),
        });
    }

    let group_entry = |path: &str| GroupEntry {
        path: path.to_owned(),
        visible: true,
        opacity: 1.0,
    };
    let manifest = LayoutManifest {
        format: "psd2live-layout".to_owned(),
        version: 1,
        name: name.to_owned(),
        canvas: Canvas {
            width: options.canvas.0,
            height: options.canvas.1,
        },
        groups: vec![
            group_entry("head"),
            group_entry("head/eyes"),
            group_entry("hand_system"),
        ],
        layers,
    };

    let json_text = serde_json::to_string_pretty(&manifest)?;
    validate_raw_manifest_json(&json_text)?;
    validate_manifest_and_assets(&manifest, root, true)?;
    let layout_path = root.join("layout.json");
    fs::write(&layout_path, json_text).map_err(io_err(&layout_path))?;
    Ok(unknown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("izumi_pack_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        p
    }

    fn write_layer(dir: &Path, file: &str) {
        let mut img = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
        for y in 8..16 {
            for x in 8..16 {
                img.put_pixel(x, y, Rgba([10, 20, 30, 255]));
            }
        }
        fs::write(dir.join(file), encode_png_rgba(&img).expect("png")).expect("write");
    }

    #[test]
    fn sanitize_keeps_ascii_and_defaults() {
        assert_eq!(sanitize_ascii_stem("Front Hair"), "front_hair");
        assert_eq!(sanitize_ascii_stem("tóc"), "tc");
        assert_eq!(sanitize_ascii_stem("日本語"), "layer");
    }

    #[test]
    fn vocabulary_is_exact_not_substring() {
        let v = LayerVocabulary::default();
        assert_eq!(v.lookup("ear"), Some((20, Some("head"))));
        assert_eq!(v.lookup("hand_l"), Some((90, Some("hand_system"))));
        assert_eq!(v.lookup("hand_r_2"), Some((90, Some("hand_system"))));
        assert_eq!(v.lookup("irides_l"), Some((65, Some("head/eyes"))));
        // Former substring false positives.
        assert_eq!(v.lookup("tear_drop"), None);
        assert_eq!(v.lookup("earring"), None);
        assert_eq!(v.lookup("alarm"), None);
        assert_eq!(v.lookup("handle"), None);
    }

    #[test]
    fn pack_orders_layers_and_reports_unknown() {
        let input = tmp("in_order");
        let out = tmp("out_order").join("pack");
        write_layer(&input, "front_hair.png");
        write_layer(&input, "FACE.png");
        write_layer(&input, "back_hair.png");
        write_layer(&input, "tear_drop.png");

        let unknown = pack_directory(
            "t",
            &input,
            &out,
            PackOptions::new((32.0, 32.0)),
            &LayerVocabulary::default(),
        )
        .expect("pack");
        assert_eq!(unknown, vec!["tear_drop".to_owned()]);

        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out.join("layout.json")).expect("read"))
                .expect("json");
        let names: Vec<&str> = json["layers"]
            .as_array()
            .expect("layers")
            .iter()
            .map(|l| l["name"].as_str().expect("name"))
            .collect();
        assert_eq!(names, ["BACK_HAIR", "FACE", "FRONT_HAIR", "TEAR_DROP"]);
        assert!(json["layers"][3].get("group").is_none());
        assert!(!staging_dir(&out).exists());
    }

    #[test]
    fn pack_rejects_names_colliding_after_sanitize() {
        let input = tmp("in_dup");
        let out = tmp("out_dup").join("pack");
        // Distinct files on every OS (Windows is case-insensitive), same stem once sanitized.
        write_layer(&input, "front hair.png");
        write_layer(&input, "front_hair.png");
        let err = pack_directory(
            "t",
            &input,
            &out,
            PackOptions::new((32.0, 32.0)),
            &LayerVocabulary::default(),
        )
        .expect_err("duplicate");
        assert!(matches!(err, PackError::DuplicateLayerName { .. }));
        assert!(!out.exists());
    }

    #[test]
    fn failed_pack_keeps_previous_output_and_leaves_no_staging() {
        let input = tmp("in_fail");
        let out = tmp("out_fail").join("pack");
        write_layer(&input, "face.png");
        pack_directory(
            "t",
            &input,
            &out,
            PackOptions::new((32.0, 32.0)),
            &LayerVocabulary::default(),
        )
        .expect("first pack");
        // Second run has a fully transparent layer -> EmptyLayerPixels.
        let bad = tmp("in_fail2");
        let blank = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
        fs::write(bad.join("face.png"), encode_png_rgba(&blank).expect("png")).expect("write");
        let err = pack_directory(
            "t",
            &bad,
            &out,
            PackOptions::new((32.0, 32.0)),
            &LayerVocabulary::default(),
        )
        .expect_err("empty layer");
        assert!(matches!(err, PackError::EmptyLayerPixels));
        assert!(out.join("layout.json").exists());
        assert!(!staging_dir(&out).exists());
    }

    #[test]
    fn stale_parts_do_not_survive_repack() {
        let input = tmp("in_stale");
        let out = tmp("out_stale").join("pack");
        write_layer(&input, "face.png");
        write_layer(&input, "nose.png");
        let v = LayerVocabulary::default();
        pack_directory("t", &input, &out, PackOptions::new((32.0, 32.0)), &v).expect("first");
        fs::remove_file(input.join("nose.png")).expect("rm");
        pack_directory("t", &input, &out, PackOptions::new((32.0, 32.0)), &v).expect("second");
        assert!(!out.join("parts/nose.png").exists());
    }

    #[test]
    fn custom_vocabulary_json_extends_defaults() {
        let dir = tmp("vocab");
        let f = dir.join("v.json");
        fs::write(&f, r#"{"Tear_Drop":{"rank":77,"group":"head"}}"#).expect("write");
        let v = LayerVocabulary::from_json_file(&f).expect("load");
        assert_eq!(v.lookup("tear_drop"), Some((77, Some("head"))));
        assert_eq!(v.lookup("face"), Some((50, Some("head"))));
    }

    fn write_sprite(dir: &Path, file: &str, w: u32, h: u32) {
        let mut img = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 0]));
        for y in 8..h.min(24) {
            for x in 8..w.min(24) {
                img.put_pixel(x, y, Rgba([10, 20, 30, 255]));
            }
        }
        fs::write(dir.join(file), encode_png_rgba(&img).expect("png")).expect("write");
    }

    #[test]
    fn ec03_rejects_layer_that_does_not_match_canvas() {
        let input = tmp("in_ec03_bad");
        let out = tmp("out_ec03_bad").join("pack");
        write_sprite(&input, "face.png", 32, 32);
        write_sprite(&input, "nose.png", 40, 40);
        let err = pack_directory(
            "t",
            &input,
            &out,
            PackOptions::new((32.0, 32.0)),
            &LayerVocabulary::default(),
        )
        .expect_err("EC-03 must reject the mismatched layer");
        match err {
            PackError::LayerDimensionMismatch {
                actual_w,
                actual_h,
                canvas_w,
                canvas_h,
                ..
            } => assert_eq!((actual_w, actual_h, canvas_w, canvas_h), (40, 40, 32, 32)),
            other => panic!("unexpected error: {other}"),
        }
        assert!(!out.exists(), "no output on a rejected pack");
    }

    #[test]
    fn ec03_resize_to_canvas_normalizes_and_keeps_rect_valid() {
        let input = tmp("in_ec03_ok");
        let out = tmp("out_ec03_ok").join("pack");
        write_sprite(&input, "face.png", 32, 32);
        write_sprite(&input, "nose.png", 40, 40);
        let mut options = PackOptions::new((32.0, 32.0));
        options.resize_to_canvas = true;
        let unknown = pack_directory("t", &input, &out, options, &LayerVocabulary::default())
            .expect("resize then pack");
        assert!(unknown.is_empty());

        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out.join("layout.json")).expect("read"))
                .expect("json");
        assert_eq!(json["canvas"]["width"], 32.0);
        for layer in json["layers"].as_array().expect("layers") {
            let rect = &layer["rect"];
            let left = rect["left"].as_f64().expect("left");
            let top = rect["top"].as_f64().expect("top");
            let width = rect["width"].as_f64().expect("width");
            let height = rect["height"].as_f64().expect("height");
            assert!(left >= 0.0 && top >= 0.0);
            assert!(left + width <= 32.0 && top + height <= 32.0);
            assert!(width > 0.0 && height > 0.0);
        }
        assert!(!staging_dir(&out).exists());
    }

    fn write_fringed_layer(dir: &Path, file: &str) {
        let mut img = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
        for y in 8..24 {
            for x in 8..24 {
                img.put_pixel(x, y, Rgba([10, 20, 30, 255]));
            }
        }
        // Near-white semi-transparent rim: 16 of 256 visible pixels => 6.25% >> 0.8%.
        for x in 8..24 {
            img.put_pixel(x, 7, Rgba([250, 250, 250, 128]));
        }
        fs::write(dir.join(file), encode_png_rgba(&img).expect("png")).expect("write");
    }

    #[test]
    fn rt02_warns_by_default_and_fails_with_strict_alpha() {
        let input = tmp("in_strict");
        let out = tmp("out_strict").join("pack");
        write_fringed_layer(&input, "face.png");
        write_fringed_layer(&input, "mouth.png");

        let lenient = pack_directory(
            "t",
            &input,
            &out,
            PackOptions::new((32.0, 32.0)),
            &LayerVocabulary::default(),
        );
        assert!(lenient.is_ok(), "default packing warns, it does not fail");

        let mut strict = PackOptions::new((32.0, 32.0));
        strict.strict_alpha = true;
        let err = pack_directory("t", &input, &out, strict, &LayerVocabulary::default())
            .expect_err("strict alpha must fail on the big layer");
        match err {
            PackError::AlphaGateFailed { stem, detail } => {
                assert_eq!(stem, "face");
                assert!(detail.contains("white_fringe"), "detail: {detail}");
            }
            other => panic!("unexpected error: {other}"),
        }
        assert!(
            out.join("layout.json").exists(),
            "previous output stays intact"
        );
    }

    #[test]
    fn rt02_strict_alpha_ignores_small_layers() {
        let input = tmp("in_strict_small");
        let out = tmp("out_strict_small").join("pack");
        write_fringed_layer(&input, "eyewhite.png");
        let mut strict = PackOptions::new((32.0, 32.0));
        strict.strict_alpha = true;
        pack_directory("t", &input, &out, strict, &LayerVocabulary::default())
            .expect("eyewhite is a small layer: near-white is expected");
    }

    #[test]
    fn small_layer_stems_are_classified_after_normalization() {
        for stem in [
            "eyewhite",
            "eyewhite-l",
            "irides_l",
            "irides-r",
            "iris_r",
            "eyelash_2",
            "eyebrow",
            "nose",
            "mouth",
            "tooth",
            "tongue",
            "hand_l",
            "hand_r_3",
        ] {
            assert!(is_small_layer_stem(stem), "{stem} should be small");
        }
        for stem in [
            "face",
            "front_hair",
            "body",
            "handle",
            "handwear-l",
            "back_hair",
        ] {
            assert!(!is_small_layer_stem(stem), "{stem} should not be small");
        }
    }

    #[test]
    fn vocabulary_matches_seethrough_hyphen_splits_and_body_layers() {
        let vocab = LayerVocabulary::default();
        for (stem, expected_group) in [
            ("ears-l", Some("head")),
            ("ears-r", Some("head")),
            ("eyewhite-l", Some("head/eyes")),
            ("irides-r", Some("head/eyes")),
            ("eyelash-l", Some("head/eyes")),
            ("eyebrow-r", Some("head")),
            ("handwear-l", Some("hand_system")),
            ("handwear-r", Some("hand_system")),
            ("bottomwear", None),
            ("legwear", None),
            ("footwear", None),
        ] {
            let (rank, group) = vocab
                .lookup(stem)
                .unwrap_or_else(|| panic!("{stem} should match vocabulary"));
            assert!(rank < UNKNOWN_RANK, "{stem} rank {rank} should be known");
            assert_eq!(group, expected_group, "{stem} group");
        }
        let eyewhite_rank = vocab.lookup("eyewhite-l").expect("eyewhite-l").0;
        let front_hair_rank = vocab.lookup("front_hair").expect("front_hair").0;
        assert!(eyewhite_rank < front_hair_rank);
    }
}
