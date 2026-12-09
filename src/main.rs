#![forbid(unsafe_code)]

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use image::ImageFormat;
use izumi_peel_pack::alpha::{
    decode_straight_rgba_srgb, encode_png_rgba, strip_alpha_noise_and_crop,
    verify_no_stray_low_alpha,
};
use izumi_peel_pack::manifest::{
    validate_manifest_and_assets, validate_raw_manifest_json, Canvas, GroupEntry, ImageRef,
    LayerEntry, LayoutManifest,
};
use izumi_peel_pack::nano_banana::{
    build_hard_mask_payload, build_layer_peel_payload, preserve_mask_seam, NanoBananaClient,
    ThinkingLevel, MIN_TIMEOUT_SECS,
};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "izumi-peel-pack",
    version,
    about = "PR 1: Nano Banana 3 & psd2live-layout CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run one Iterative Layer Peel pass via Gemini Interactions API.
    Peel {
        #[arg(long, env = "GEMINI_API_KEY")]
        api_key: String,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        prompt: String,
        #[arg(long)]
        out_dir: PathBuf,
        #[arg(long)]
        previous_interaction_id: Option<String>,
        #[arg(long, default_value_t = MIN_TIMEOUT_SECS)]
        timeout_secs: u64,
    },
    /// Generate a Hand Swap Variant using Binary Hard Mask on an opaque 2048x2048 base_image.
    HardMask {
        #[arg(long, env = "GEMINI_API_KEY")]
        api_key: String,
        #[arg(long)]
        base: PathBuf,
        #[arg(long)]
        mask: PathBuf,
        #[arg(long)]
        hand_rest_ref: Option<PathBuf>,
        #[arg(long)]
        prompt: String,
        #[arg(long)]
        out_dir: PathBuf,
        #[arg(long, default_value_t = MIN_TIMEOUT_SECS)]
        timeout_secs: u64,
    },
    /// Strip alpha < 16, crop bounding boxes, and write parts/*.png + layout.json (psd2live-layout v1).
    Pack {
        #[arg(long)]
        name: String,
        #[arg(long)]
        input_dir: PathBuf,
        #[arg(long)]
        out_dir: PathBuf,
        #[arg(long, default_value_t = 2048.0)]
        canvas_width: f64,
        #[arg(long, default_value_t = 2048.0)]
        canvas_height: f64,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Peel {
            api_key,
            input,
            prompt,
            out_dir,
            previous_interaction_id,
            timeout_secs,
        } => {
            let bytes = fs::read(&input).with_context(|| format!("read {}", input.display()))?;
            let payload = build_layer_peel_payload(
                &bytes,
                &prompt,
                previous_interaction_id.as_deref(),
                ThinkingLevel::High,
                "auto",
            )?;
            let client = NanoBananaClient::new(api_key, timeout_secs)?;
            let id = client.run_and_save(&payload, &out_dir)?;
            println!("interaction_id={id}");
        }
        Command::HardMask {
            api_key,
            base,
            mask,
            hand_rest_ref,
            prompt,
            out_dir,
            timeout_secs,
        } => {
            let base_bytes = fs::read(&base).with_context(|| format!("read {}", base.display()))?;
            let mask_bytes = fs::read(&mask).with_context(|| format!("read {}", mask.display()))?;
            let ref_bytes = hand_rest_ref
                .as_ref()
                .map(|p| fs::read(p).with_context(|| format!("read {}", p.display())))
                .transpose()?;
            let payload = build_hard_mask_payload(
                &base_bytes,
                &mask_bytes,
                ref_bytes.as_deref(),
                &prompt,
                ThinkingLevel::High,
            )?;
            let client = NanoBananaClient::new(api_key, timeout_secs)?;
            let id = client.run_and_save(&payload, &out_dir)?;
            apply_seam_preservation(&out_dir, &base_bytes, &mask_bytes)?;
            println!("interaction_id={id}");
        }
        Command::Pack {
            name,
            input_dir,
            out_dir,
            canvas_width,
            canvas_height,
        } => {
            pack_directory(&name, &input_dir, &out_dir, canvas_width, canvas_height)?;
        }
    }
    Ok(())
}

fn apply_seam_preservation(out_dir: &Path, base_bytes: &[u8], mask_bytes: &[u8]) -> Result<()> {
    let base_img = decode_straight_rgba_srgb(base_bytes)?;
    let mask_img = image::load_from_memory_with_format(mask_bytes, ImageFormat::Png)?.to_luma8();
    for entry in fs::read_dir(out_dir)?.filter_map(|e| e.ok()) {
        if entry.path().extension().and_then(|s| s.to_str()) == Some("png") {
            let raw = fs::read(entry.path())?;
            let mut generated = decode_straight_rgba_srgb(&raw)?;
            preserve_mask_seam(&mut generated, &base_img, &mask_img);
            fs::write(entry.path(), encode_png_rgba(&generated)?)?;
        }
    }
    Ok(())
}

fn sanitize_ascii_stem(raw: &str) -> String {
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

fn painters_rank_and_group(stem: &str) -> (usize, Option<&'static str>) {
    let s = stem.to_ascii_lowercase();
    if s.contains("back_hair") {
        (10, Some("head"))
    } else if s.contains("ear") {
        (20, Some("head"))
    } else if s.contains("neck") {
        (30, None)
    } else if s.contains("topwear") || s.contains("body") {
        (40, None)
    } else if s.contains("face_detail") {
        (55, Some("head"))
    } else if s.contains("face") {
        (50, Some("head"))
    } else if s.contains("eyewhite") {
        (60, Some("head/eyes"))
    } else if s.contains("irides") || s.contains("iris") {
        (65, Some("head/eyes"))
    } else if s.contains("eyelash") {
        (70, Some("head/eyes"))
    } else if s.contains("eyebrow") {
        (75, Some("head"))
    } else if s.contains("nose") {
        (80, Some("head"))
    } else if s.contains("mouth") || s.contains("tooth") || s.contains("tongue") {
        (85, Some("head"))
    } else if s.contains("hand") || s.contains("arm") {
        (90, Some("hand_system"))
    } else if s.contains("side_hair") {
        (95, Some("head"))
    } else if s.contains("front_hair") {
        (100, Some("head"))
    } else {
        (999, None)
    }
}

fn pack_directory(
    name: &str,
    input_dir: &Path,
    out_dir: &Path,
    canvas_width: f64,
    canvas_height: f64,
) -> Result<()> {
    let parts_dir = out_dir.join("parts");
    fs::create_dir_all(&parts_dir)?;

    let mut entries: Vec<_> = fs::read_dir(input_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
        .collect();
    entries.sort_by_key(|e| {
        let stem = e
            .path()
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("layer")
            .to_owned();
        let (rank, _) = painters_rank_and_group(&stem);
        (rank, stem)
    });

    let mut layers = Vec::with_capacity(entries.len());
    for entry in entries {
        let raw_stem = entry
            .path()
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("layer")
            .to_owned();
        let stem = sanitize_ascii_stem(&raw_stem);
        let file_name = format!("{stem}.png");

        let raw = fs::read(entry.path())?;
        let mut img = decode_straight_rgba_srgb(&raw)?;
        let (cropped, rect) = strip_alpha_noise_and_crop(&mut img)?;
        verify_no_stray_low_alpha(&cropped)?;

        let rel_path = format!("parts/{file_name}");
        let out_png = parts_dir.join(&file_name);
        fs::write(&out_png, encode_png_rgba(&cropped)?)?;

        let (_, group) = painters_rank_and_group(&stem);
        layers.push(LayerEntry {
            id: format!("layer_{stem}"),
            name: stem.to_ascii_uppercase(),
            group: group.map(str::to_owned),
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

    let manifest = LayoutManifest {
        format: "psd2live-layout".to_owned(),
        version: 1,
        name: name.to_owned(),
        canvas: Canvas {
            width: canvas_width,
            height: canvas_height,
        },
        groups: vec![
            GroupEntry {
                path: "head".to_owned(),
                visible: true,
                opacity: 1.0,
            },
            GroupEntry {
                path: "head/eyes".to_owned(),
                visible: true,
                opacity: 1.0,
            },
            GroupEntry {
                path: "hand_system".to_owned(),
                visible: true,
                opacity: 1.0,
            },
        ],
        layers,
    };

    let json_text = serde_json::to_string_pretty(&manifest)?;
    validate_raw_manifest_json(&json_text)?;
    validate_manifest_and_assets(&manifest, out_dir, true)?;
    fs::write(out_dir.join("layout.json"), json_text)?;
    println!(
        "packed {} layers into {}",
        manifest.layers.len(),
        out_dir.display()
    );
    Ok(())
}
