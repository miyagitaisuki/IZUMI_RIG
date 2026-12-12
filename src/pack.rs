//! Layer packing: sanitize names, order by painter's rank, strip alpha noise and
//! write `parts/*.png` + `layout.json` (`psd2live-layout` v1).

use crate::alpha::{
    decode_straight_rgba_srgb, encode_png_rgba, strip_alpha_noise_and_crop,
    verify_no_stray_low_alpha,
};
use crate::error::PackError;
use crate::manifest::{
    validate_manifest_and_assets, validate_raw_manifest_json, Canvas, GroupEntry, ImageRef,
    LayerEntry, LayoutManifest,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Rank used for layers whose name is not in the vocabulary (drawn last, no group).
pub const UNKNOWN_RANK: usize = 999;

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
    /// and trailing `_<digits>`. Unknown names yield `None`.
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
    // Strip trailing `_<digits>` first, then a side suffix (so `hand_l_2` works).
    for _ in 0..2 {
        if let Some((head, tail)) = s.rsplit_once('_') {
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
    canvas: (f64, f64),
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
    let result = build_into(name, &inputs, &staging, canvas, vocab);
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
    canvas: (f64, f64),
    vocab: &LayerVocabulary,
) -> Result<Vec<String>, PackError> {
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| PackError::Io { path, source }
    };
    let parts_dir = root.join("parts");
    fs::create_dir_all(&parts_dir).map_err(io_err(&parts_dir))?;

    let mut layers = Vec::with_capacity(inputs.len());
    let mut unknown = Vec::new();
    for (stem, path) in inputs {
        let raw = fs::read(path).map_err(io_err(path))?;
        let mut img = decode_straight_rgba_srgb(&raw)?;
        let (cropped, rect) = strip_alpha_noise_and_crop(&mut img)?;
        verify_no_stray_low_alpha(&cropped)?;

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
            width: canvas.0,
            height: canvas.1,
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
            (2048.0, 2048.0),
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
            (2048.0, 2048.0),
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
            (2048.0, 2048.0),
            &LayerVocabulary::default(),
        )
        .expect("first pack");
        // Second run has a fully transparent layer -> EmptyLayerPixels.
        let bad = tmp("in_fail2");
        let blank = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0]));
        fs::write(bad.join("face.png"), encode_png_rgba(&blank).expect("png")).expect("write");
        let err = pack_directory(
            "t",
            &bad,
            &out,
            (2048.0, 2048.0),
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
        pack_directory("t", &input, &out, (2048.0, 2048.0), &v).expect("first");
        fs::remove_file(input.join("nose.png")).expect("rm");
        pack_directory("t", &input, &out, (2048.0, 2048.0), &v).expect("second");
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
}
