use crate::alpha::Rect;
use crate::error::PackError;
use image::ImageFormat;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupEntry {
    pub path: String,
    pub visible: bool,
    pub opacity: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageRef {
    pub path: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerEntry {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub image: ImageRef,
    pub rect: Rect,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutManifest {
    pub format: String,
    pub version: u32,
    pub name: String,
    pub canvas: Canvas,
    pub groups: Vec<GroupEntry>,
    pub layers: Vec<LayerEntry>,
}

/// Validates raw JSON string for forbidden non-spec fields (`x/y/w/h`, `groups[].id/parent`).
pub fn validate_raw_manifest_json(raw: &str) -> Result<(), PackError> {
    let val: Value = serde_json::from_str(raw)?;
    if let Some(groups) = val.get("groups").and_then(Value::as_array) {
        for (idx, g) in groups.iter().enumerate() {
            if let Some(obj) = g.as_object() {
                for bad in ["id", "parent"] {
                    if obj.contains_key(bad) {
                        return Err(PackError::ManifestValidation(format!(
                            "groups[{idx}] contains forbidden key `{bad}`"
                        )));
                    }
                }
            }
        }
    }
    if let Some(layers) = val.get("layers").and_then(Value::as_array) {
        for (idx, l) in layers.iter().enumerate() {
            if let Some(obj) = l.as_object() {
                for bad in ["x", "y", "w", "h"] {
                    if obj.contains_key(bad) {
                        return Err(PackError::ManifestValidation(format!(
                            "layers[{idx}] contains forbidden key `{bad}`"
                        )));
                    }
                }
                if let Some(rect) = obj.get("rect").and_then(Value::as_object) {
                    for bad in ["x", "y", "w", "h"] {
                        if rect.contains_key(bad) {
                            return Err(PackError::ManifestValidation(format!(
                                "layers[{idx}].rect contains forbidden key `{bad}`"
                            )));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Report produced when a lower garment/underlayer reaches up past the safe chest line
/// beneath an upper garment (`catchlight-auto-rig` commit `7751ea7` collar-fold prevention).
#[derive(Debug, Clone, PartialEq)]
pub struct TorsoOverlapReport {
    /// Safe waist row (`upper.y1`) to avoid compressing the torso and folding the collar.
    pub safe_waist_y: f64,
    /// Upper chest guide row (`shoulder_y + face_height * 0.5`) to keep jaw interpolation steady.
    pub chest_guide_y: f64,
    /// Original lower-layer top edge that would have inverted the torso mesh.
    pub lower_top_y: f64,
}

/// Checks whether a lower garment/body layer (`bottomwear`, `pelvis`, `skirt`, `lower`) extends
/// upward past the chest guide beneath an upper garment (`topwear`, `torso`, `jacket`, `shirt`),
/// following `hyperlogue/catchlight` commit `7751ea7`.
///
/// Returns `Some(TorsoOverlapReport)` when overlap risk is detected; `None` otherwise.
#[must_use]
pub fn check_overlapping_garments(manifest: &LayoutManifest) -> Option<TorsoOverlapReport> {
    let matches_any = |name: &str, keys: &[&str]| {
        let lower = name.to_ascii_lowercase();
        keys.iter().any(|k| lower.contains(k))
    };

    let face_box = manifest
        .layers
        .iter()
        .filter(|l| matches_any(&l.name, &["face", "head"]))
        .map(|l| l.rect)
        .reduce(union_rect)?;
    let upper_box = manifest
        .layers
        .iter()
        .filter(|l| matches_any(&l.name, &["topwear", "torso", "jacket", "shirt", "body"]))
        .map(|l| l.rect)
        .reduce(union_rect)?;
    let lower_box = manifest
        .layers
        .iter()
        .filter(|l| {
            matches_any(
                &l.name,
                &["bottomwear", "pelvis", "skirt", "pants", "lower"],
            )
        })
        .map(|l| l.rect)
        .reduce(union_rect)?;

    let shoulder_y = upper_box.top;
    let upper_bottom = upper_box.top + upper_box.height;
    let lower_top = lower_box.top;
    let lower_bottom = lower_box.top + lower_box.height;
    let face_height = face_box.height.max(0.0);
    let chest_guide_y = shoulder_y + face_height * 0.5;

    if lower_top < chest_guide_y && upper_bottom < lower_bottom {
        Some(TorsoOverlapReport {
            safe_waist_y: upper_bottom.max(chest_guide_y),
            chest_guide_y,
            lower_top_y: lower_top,
        })
    } else {
        None
    }
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let left = a.left.min(b.left);
    let top = a.top.min(b.top);
    let right = (a.left + a.width).max(b.left + b.width);
    let bottom = (a.top + a.height).max(b.top + b.height);
    Rect {
        left,
        top,
        width: (right - left).max(0.0),
        height: (bottom - top).max(0.0),
    }
}

/// Validates manifest structure, ASCII paths, PNG dimensions, and painter's order (RT-03).
pub fn validate_manifest_and_assets(
    manifest: &LayoutManifest,
    root_dir: &Path,
    check_files: bool,
) -> Result<(), PackError> {
    if manifest.format != "psd2live-layout" {
        return Err(PackError::ManifestValidation(format!(
            "unexpected format `{}`",
            manifest.format
        )));
    }
    if manifest.version != 1 {
        return Err(PackError::ManifestValidation(format!(
            "unexpected version `{}`",
            manifest.version
        )));
    }

    let group_paths: HashSet<&str> = manifest.groups.iter().map(|g| g.path.as_str()).collect();
    for (idx, layer) in manifest.layers.iter().enumerate() {
        if let Some(grp) = &layer.group {
            if !group_paths.contains(grp.as_str()) {
                return Err(PackError::ManifestValidation(format!(
                    "layers[{idx}] group `{grp}` not found in groups[]"
                )));
            }
        }
        let p = &layer.image.path;
        if !p.is_ascii() || p.contains('\\') || p.starts_with('/') || p.contains("..") {
            return Err(PackError::ManifestValidation(format!(
                "layers[{idx}].image.path `{p}` must be relative ASCII using `/`"
            )));
        }
        if check_files {
            let full = root_dir.join(p);
            let bytes = fs::read(&full).map_err(|source| PackError::Io {
                path: full.clone(),
                source,
            })?;
            let img = image::load_from_memory_with_format(&bytes, ImageFormat::Png)?;
            let (w, h) = (img.width(), img.height());
            if (w, h) != (layer.image.width, layer.image.height) {
                return Err(PackError::ManifestValidation(format!(
                    "layers[{idx}] dimensions {w}x{h} != manifest {}x{}",
                    layer.image.width, layer.image.height
                )));
            }
        }
    }

    validate_painters_order(&manifest.layers)
}

fn validate_painters_order(layers: &[LayerEntry]) -> Result<(), PackError> {
    let find_idx = |needle: &str| {
        layers
            .iter()
            .position(|l| l.name.eq_ignore_ascii_case(needle))
    };
    if let (Some(back), Some(face)) = (find_idx("BACK_HAIR"), find_idx("FACE")) {
        if back >= face {
            return Err(PackError::ManifestValidation(
                "painter's order violation: BACK_HAIR must precede FACE".to_owned(),
            ));
        }
    }
    if let (Some(face), Some(front)) = (find_idx("FACE"), find_idx("FRONT_HAIR")) {
        if face >= front {
            return Err(PackError::ManifestValidation(
                "painter's order violation: FACE must precede FRONT_HAIR".to_owned(),
            ));
        }
    }
    if let (Some(irides), Some(lash)) = (find_idx("IRIDES_L"), find_idx("EYELASH_L")) {
        if irides >= lash {
            return Err(PackError::ManifestValidation(
                "painter's order violation: IRIDES_L must precede EYELASH_L".to_owned(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_layer(name: &str, group: Option<&str>, path: &str) -> LayerEntry {
        LayerEntry {
            id: name.to_lowercase(),
            name: name.to_owned(),
            group: group.map(str::to_owned),
            image: ImageRef {
                path: path.to_owned(),
                width: 100,
                height: 100,
            },
            rect: Rect {
                left: 0.0,
                top: 0.0,
                width: 100.0,
                height: 100.0,
            },
            tags: vec![],
            variant: None,
            visible: Some(true),
            opacity: Some(1.0),
        }
    }

    #[test]
    fn rt03_validates_schema_groups_and_painters_order() {
        let manifest = LayoutManifest {
            format: "psd2live-layout".to_owned(),
            version: 1,
            name: "izumi_adult".to_owned(),
            canvas: Canvas {
                width: 2048,
                height: 2048,
            },
            groups: vec![GroupEntry {
                path: "head".to_owned(),
                visible: true,
                opacity: 1.0,
            }],
            layers: vec![
                sample_layer("BACK_HAIR", Some("head"), "parts/back_hair.png"),
                sample_layer("FACE", Some("head"), "parts/face.png"),
                sample_layer("FRONT_HAIR", Some("head"), "parts/front_hair.png"),
            ],
        };
        let raw = serde_json::to_string(&manifest).expect("serialize");
        validate_raw_manifest_json(&raw).expect("raw json valid");
        validate_manifest_and_assets(&manifest, Path::new("."), false).expect("manifest valid");
    }

    #[test]
    fn rt03_rejects_backwards_painters_order() {
        let manifest = LayoutManifest {
            format: "psd2live-layout".to_owned(),
            version: 1,
            name: "izumi_adult".to_owned(),
            canvas: Canvas {
                width: 2048,
                height: 2048,
            },
            groups: vec![],
            layers: vec![
                sample_layer("FACE", None, "parts/face.png"),
                sample_layer("BACK_HAIR", None, "parts/back_hair.png"),
            ],
        };
        let err = validate_manifest_and_assets(&manifest, Path::new("."), false)
            .expect_err("expected Err");
        assert!(matches!(err, PackError::ManifestValidation(_)));
    }

    #[test]
    fn rt03_rejects_forbidden_xywh_and_non_ascii_path() {
        let bad_json = r#"{"format":"psd2live-layout","version":1,"groups":[{"id":"1","path":"h","visible":true,"opacity":1.0}],"layers":[{"rect":{"x":0}}]}"#;
        assert!(validate_raw_manifest_json(bad_json).is_err());

        let manifest = LayoutManifest {
            format: "psd2live-layout".to_owned(),
            version: 1,
            name: "izumi_adult".to_owned(),
            canvas: Canvas {
                width: 2048,
                height: 2048,
            },
            groups: vec![],
            layers: vec![sample_layer("FACE", None, "parts/tóc_mái.png")],
        };
        assert!(validate_manifest_and_assets(&manifest, Path::new("."), false).is_err());
    }

    #[test]
    fn rt03_serializes_canvas_and_image_dims_as_integers() {
        let manifest = LayoutManifest {
            format: "psd2live-layout".to_owned(),
            version: 1,
            name: "izumi_adult".to_owned(),
            canvas: Canvas {
                width: 1280,
                height: 1280,
            },
            groups: vec![GroupEntry {
                path: "head".to_owned(),
                visible: true,
                opacity: 1.0,
            }],
            layers: vec![
                sample_layer("BACK_HAIR", Some("head"), "parts/back_hair.png"),
                sample_layer("FACE", Some("head"), "parts/face.png"),
            ],
        };
        let raw = serde_json::to_string(&manifest).expect("serialize");
        let val: Value = serde_json::from_str(&raw).expect("parse");
        assert!(val["canvas"]["width"].is_u64(), "canvas.width: {raw}");
        assert!(val["canvas"]["height"].is_u64(), "canvas.height: {raw}");
        for layer in val["layers"].as_array().expect("layers") {
            assert!(layer["image"]["width"].is_u64(), "image.width: {layer}");
            assert!(layer["image"]["height"].is_u64(), "image.height: {layer}");
        }
    }

    #[test]
    fn catchlight_7751ea7_detects_overlapping_lower_garment_reaching_collar() {
        let mut face = sample_layer("face", Some("head"), "parts/face.png");
        face.rect = Rect {
            left: 90.0,
            top: 40.0,
            width: 120.0,
            height: 120.0,
        };
        let mut torso = sample_layer("torso", Some("body"), "parts/torso.png");
        torso.rect = Rect {
            left: 10.0,
            top: 180.0,
            width: 280.0,
            height: 200.0,
        };
        let mut pelvis = sample_layer("pelvis", Some("body"), "parts/pelvis.png");
        pelvis.rect = Rect {
            left: 40.0,
            top: 188.0,
            width: 220.0,
            height: 400.0,
        };
        let overlapping = LayoutManifest {
            format: "psd2live-layout".to_owned(),
            version: 1,
            name: "overlap_case".to_owned(),
            canvas: Canvas {
                width: 300,
                height: 600,
            },
            groups: vec![],
            layers: vec![face.clone(), torso.clone(), pelvis],
        };
        let report = check_overlapping_garments(&overlapping).expect("overlap detected");
        assert!((report.safe_waist_y - 380.0).abs() < f64::EPSILON);
        assert!((report.chest_guide_y - 240.0).abs() < f64::EPSILON);
        assert!((report.lower_top_y - 188.0).abs() < f64::EPSILON);

        let mut normal_pelvis = sample_layer("pelvis", Some("body"), "parts/pelvis.png");
        normal_pelvis.rect = Rect {
            left: 40.0,
            top: 375.0,
            width: 220.0,
            height: 213.0,
        };
        let normal = LayoutManifest {
            format: "psd2live-layout".to_owned(),
            version: 1,
            name: "normal_case".to_owned(),
            canvas: Canvas {
                width: 300,
                height: 600,
            },
            groups: vec![],
            layers: vec![face, torso, normal_pelvis],
        };
        assert!(check_overlapping_garments(&normal).is_none());
    }
}
