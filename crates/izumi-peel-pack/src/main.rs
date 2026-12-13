use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use image::ImageFormat;
use izumi_peel_pack::alpha::{decode_straight_rgba_srgb, encode_png_rgba};
use izumi_peel_pack::error::PackError;
use izumi_peel_pack::nano_banana::{
    apply_image_size, build_hard_mask_payload_with, build_layer_peel_payload_with, dry_run_summary,
    preserve_mask_seam, ApiSettings, ImageSize, NanoBananaClient, ThinkingLevel, MIN_TIMEOUT_SECS,
};
use izumi_peel_pack::pack::{pack_directory, LayerVocabulary, PackOptions};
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
        /// Build and validate the payload, print a summary, and exit without touching the
        /// network or reading `GEMINI_API_KEY`.
        #[arg(long)]
        dry_run: bool,
        /// System instruction sent with the request (kept across `previous_interaction_id`
        /// rounds). A value starting with `@` is read from that file.
        #[arg(long)]
        system_instruction: Option<String>,
        /// Read the system instruction from a file (equivalent to `--system-instruction @PATH`).
        #[arg(long)]
        system_instruction_file: Option<PathBuf>,
        /// Output image size preset (`512px`, `1K`, `2K`, `4K`).
        #[arg(long)]
        image_size: Option<String>,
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
        /// Build and validate the payload, print a summary, and exit without touching the
        /// network or reading `GEMINI_API_KEY`.
        #[arg(long)]
        dry_run: bool,
        /// Output image size preset (`512px`, `1K`, `2K`, `4K`).
        #[arg(long)]
        image_size: Option<String>,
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
        /// Resize layers that do not match the canvas (Lanczos3) instead of failing (`EC-03`).
        #[arg(long)]
        resize_to_canvas: bool,
        /// Fail closed when a regular layer breaks the `RT-02` alpha gate.
        #[arg(long)]
        strict_alpha: bool,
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
            dry_run,
            system_instruction,
            system_instruction_file,
            image_size,
        } => {
            let parsed_size = image_size.as_deref().map(ImageSize::parse).transpose()?;
            let instruction =
                resolve_system_instruction(system_instruction, system_instruction_file)?;
            let bytes = fs::read(&input).with_context(|| format!("read {}", input.display()))?;
            let settings = ApiSettings::from_env();
            let mut payload = build_layer_peel_payload_with(
                &settings,
                &bytes,
                &prompt,
                previous_interaction_id.as_deref(),
                ThinkingLevel::High,
                "auto",
                instruction.as_deref(),
            )?;
            apply_image_size(&mut payload, parsed_size);
            if dry_run {
                print!("{}", dry_run_summary(&payload, &settings));
                return Ok(());
            }
            let client = NanoBananaClient::with_settings(&settings, read_api_key()?, timeout_secs)?;
            let saved = client.run_and_save(&payload, &out_dir)?;
            println!("interaction_id={}", saved.id);
            println!(
                "interaction_id_file={}",
                out_dir
                    .join(izumi_peel_pack::nano_banana::INTERACTION_ID_FILE)
                    .display()
            );
        }
        Command::HardMask {
            base,
            mask,
            hand_rest_ref,
            prompt,
            out_dir,
            timeout_secs,
            dry_run,
            image_size,
        } => {
            let parsed_size = image_size.as_deref().map(ImageSize::parse).transpose()?;
            let base_bytes = fs::read(&base).with_context(|| format!("read {}", base.display()))?;
            let mask_bytes = fs::read(&mask).with_context(|| format!("read {}", mask.display()))?;
            let ref_bytes = hand_rest_ref
                .as_ref()
                .map(|p| fs::read(p).with_context(|| format!("read {}", p.display())))
                .transpose()?;
            let settings = ApiSettings::from_env();
            let mut payload = build_hard_mask_payload_with(
                &settings,
                &base_bytes,
                &mask_bytes,
                ref_bytes.as_deref(),
                &prompt,
                ThinkingLevel::High,
            )?;
            apply_image_size(&mut payload, parsed_size);
            if dry_run {
                print!("{}", dry_run_summary(&payload, &settings));
                return Ok(());
            }
            let client = NanoBananaClient::with_settings(&settings, read_api_key()?, timeout_secs)?;
            let saved = client.run_and_save(&payload, &out_dir)?;
            apply_seam_preservation(&saved.files, &base_bytes, &mask_bytes)?;
            println!("interaction_id={}", saved.id);
            println!(
                "interaction_id_file={}",
                out_dir
                    .join(izumi_peel_pack::nano_banana::INTERACTION_ID_FILE)
                    .display()
            );
        }
        Command::Pack {
            name,
            input_dir,
            out_dir,
            canvas_width,
            canvas_height,
            layer_map,
            resize_to_canvas,
            strict_alpha,
        } => {
            let vocab = match layer_map {
                Some(path) => LayerVocabulary::from_json_file(&path)?,
                None => LayerVocabulary::default(),
            };
            let options = PackOptions {
                canvas: (canvas_width, canvas_height),
                resize_to_canvas,
                strict_alpha,
            };
            let unknown = pack_directory(&name, &input_dir, &out_dir, options, &vocab)?;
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

/// Resolves `--system-instruction` / `--system-instruction-file`, treating `@path` as a file.
fn resolve_system_instruction(
    inline: Option<String>,
    file: Option<PathBuf>,
) -> Result<Option<String>> {
    let from_file = |path: &PathBuf| -> Result<String> {
        fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
    };
    if let Some(path) = file {
        return Ok(Some(from_file(&path)?));
    }
    match inline {
        None => Ok(None),
        Some(text) => match text.strip_prefix('@') {
            Some(path) => Ok(Some(from_file(&PathBuf::from(path))?)),
            None => Ok(Some(text)),
        },
    }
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
