#![forbid(unsafe_code)]

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use image::ImageFormat;
use izumi_peel_pack::alpha::{decode_straight_rgba_srgb, encode_png_rgba};
use izumi_peel_pack::error::PackError;
use izumi_peel_pack::nano_banana::{
    build_hard_mask_payload, build_layer_peel_payload, preserve_mask_seam, NanoBananaClient,
    ThinkingLevel, MIN_TIMEOUT_SECS,
};
use izumi_peel_pack::pack::{pack_directory, LayerVocabulary};
use std::fs;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "izumi-peel-pack",
    version,
    about = "Nano Banana 3 layer peel + psd2live-layout packer. The API key is read from the GEMINI_API_KEY environment variable."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run one Iterative Layer Peel pass via Gemini Interactions API.
    Peel {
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
        /// Optional JSON file extending the built-in layer vocabulary
        /// (`{"name": {"rank": 10, "group": "head"}}`).
        #[arg(long)]
        layer_map: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Peel {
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
            let client = NanoBananaClient::new(read_api_key()?, timeout_secs)?;
            let saved = client.run_and_save(&payload, &out_dir)?;
            println!("interaction_id={}", saved.id);
        }
        Command::HardMask {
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
            let client = NanoBananaClient::new(read_api_key()?, timeout_secs)?;
            let saved = client.run_and_save(&payload, &out_dir)?;
            apply_seam_preservation(&saved.files, &base_bytes, &mask_bytes)?;
            println!("interaction_id={}", saved.id);
        }
        Command::Pack {
            name,
            input_dir,
            out_dir,
            canvas_width,
            canvas_height,
            layer_map,
        } => {
            let vocab = match layer_map {
                Some(path) => LayerVocabulary::from_json_file(&path)?,
                None => LayerVocabulary::default(),
            };
            let unknown = pack_directory(
                &name,
                &input_dir,
                &out_dir,
                (canvas_width, canvas_height),
                &vocab,
            )?;
            for stem in &unknown {
                eprintln!(
                    "warning: layer `{stem}` is not in the layer vocabulary; placed last, ungrouped \
                     (use --layer-map to define it)"
                );
            }
            println!("packed layers into {}", out_dir.display());
        }
    }
    Ok(())
}

fn read_api_key() -> Result<String, PackError> {
    match std::env::var("GEMINI_API_KEY") {
        Ok(k) if !k.trim().is_empty() => Ok(k),
        _ => Err(PackError::MissingApiKey("GEMINI_API_KEY".to_owned())),
    }
}

/// Re-applies original `base` pixels outside the mask to the files written by this run only.
fn apply_seam_preservation(files: &[PathBuf], base_bytes: &[u8], mask_bytes: &[u8]) -> Result<()> {
    let base_img = decode_straight_rgba_srgb(base_bytes)?;
    let mask_img = image::load_from_memory_with_format(mask_bytes, ImageFormat::Png)?.to_luma8();
    for path in files {
        let raw = fs::read(path)?;
        let mut generated = decode_straight_rgba_srgb(&raw)?;
        if generated.dimensions() != base_img.dimensions() {
            return Err(PackError::SeamDimensionMismatch { path: path.clone() }.into());
        }
        preserve_mask_seam(&mut generated, &base_img, &mask_img);
        fs::write(path, encode_png_rgba(&generated)?)?;
    }
    Ok(())
}
