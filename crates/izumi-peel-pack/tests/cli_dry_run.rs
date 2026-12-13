//! CLI-level checks for the hardening flags: `--dry-run`, env overrides, `--system-instruction`
//! and the `EC-03` canvas gate. Each case spawns the real binary in its own process, so the
//! environment overrides cannot leak into other tests.

use image::{ImageFormat, Luma, Rgba, RgbaImage};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_izumi-peel-pack")
}

fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("izumi_peel_cli_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn write_rgba(path: &Path, img: &RgbaImage) {
    img.save_with_format(path, ImageFormat::Png)
        .expect("write png");
}

fn peel_image() -> RgbaImage {
    RgbaImage::from_pixel(64, 64, Rgba([200, 180, 170, 255]))
}

fn opaque_base(size: u32) -> RgbaImage {
    RgbaImage::from_pixel(size, size, Rgba([180, 160, 150, 255]))
}

fn mask_image(size: u32) -> image::GrayImage {
    let mut mask = image::GrayImage::from_pixel(size, size, Luma([0]));
    mask.put_pixel(10, 10, Luma([255]));
    mask
}

/// Runs the CLI with the API key explicitly removed, so `--dry-run` must not need it.
fn run_dry(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args).env_remove("GEMINI_API_KEY");
    for (key, value) in envs {
        cmd.env(key, value);
    }
    cmd.output().expect("spawn izumi-peel-pack")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

#[test]
fn peel_dry_run_needs_no_api_key_and_prints_the_plan() {
    let dir = tmp("peel_dry");
    let input = dir.join("base.png");
    write_rgba(&input, &peel_image());
    let out_dir = dir.join("out");

    let output = run_dry(
        &[
            "peel",
            "--input",
            input.to_str().expect("path"),
            "--prompt",
            "peel front hair",
            "--out-dir",
            out_dir.to_str().expect("path"),
            "--dry-run",
        ],
        &[],
    );
    assert!(output.status.success(), "dry run must exit 0: {output:?}");
    let text = stdout(&output);
    assert!(text.contains("dry-run"), "summary banner missing: {text}");
    assert!(text.contains("model: gemini-nano-banana-3"));
    assert!(text.contains("api_revision: 2026-05-20"));
    assert!(text.contains("thinking_level: high"));
    assert!(text.contains("images: 1"));
    assert!(text.contains("previous_interaction_id: (none)"));
    assert!(text.contains("system_instruction: (none)"));
    assert!(!out_dir.exists(), "dry run must not write outputs");
    assert!(
        text.lines().all(|line| line.len() < 200),
        "dry-run summary must not print base64 data"
    );
}

#[test]
fn env_overrides_change_model_and_api_revision_header() {
    let dir = tmp("env");
    let input = dir.join("base.png");
    write_rgba(&input, &peel_image());
    let output = run_dry(
        &[
            "peel",
            "--input",
            input.to_str().expect("path"),
            "--prompt",
            "peel hair",
            "--out-dir",
            dir.join("out").to_str().expect("path"),
            "--dry-run",
        ],
        &[
            ("IZUMI_NB_MODEL", "gemini-nano-banana-3-rc"),
            ("IZUMI_NB_API_REVISION", "2026-06-01"),
        ],
    );
    assert!(output.status.success(), "dry run must exit 0: {output:?}");
    let text = stdout(&output);
    assert!(text.contains("model: gemini-nano-banana-3-rc"), "{text}");
    assert!(text.contains("api_revision: 2026-06-01"), "{text}");
}

#[test]
fn blank_env_values_fall_back_to_defaults() {
    let dir = tmp("env_blank");
    let input = dir.join("base.png");
    write_rgba(&input, &peel_image());
    let output = run_dry(
        &[
            "peel",
            "--input",
            input.to_str().expect("path"),
            "--prompt",
            "peel hair",
            "--out-dir",
            dir.join("out").to_str().expect("path"),
            "--dry-run",
        ],
        &[("IZUMI_NB_MODEL", "   "), ("IZUMI_NB_API_REVISION", "")],
    );
    assert!(output.status.success(), "dry run must exit 0: {output:?}");
    let text = stdout(&output);
    assert!(text.contains("model: gemini-nano-banana-3"), "{text}");
    assert!(text.contains("api_revision: 2026-05-20"), "{text}");
}

#[test]
fn system_instruction_is_loaded_inline_and_from_file() {
    let dir = tmp("sysinstr");
    let input = dir.join("base.png");
    write_rgba(&input, &peel_image());
    let out = dir.join("out");

    let inline = run_dry(
        &[
            "peel",
            "--input",
            input.to_str().expect("path"),
            "--prompt",
            "peel hair",
            "--out-dir",
            out.to_str().expect("path"),
            "--dry-run",
            "--system-instruction",
            "Keep the same character.",
        ],
        &[],
    );
    assert!(inline.status.success(), "{inline:?}");
    assert!(
        stdout(&inline).contains("system_instruction: 24 chars"),
        "{}",
        stdout(&inline)
    );

    let instruction_path = dir.join("instruction.txt");
    fs::write(&instruction_path, "Keep the same character.\n").expect("write");
    let from_file = run_dry(
        &[
            "peel",
            "--input",
            input.to_str().expect("path"),
            "--prompt",
            "peel hair",
            "--out-dir",
            out.to_str().expect("path"),
            "--dry-run",
            "--system-instruction-file",
            instruction_path.to_str().expect("path"),
        ],
        &[],
    );
    assert!(from_file.status.success(), "{from_file:?}");
    assert!(
        stdout(&from_file).contains("system_instruction: 24 chars"),
        "{}",
        stdout(&from_file)
    );

    let at_path = format!("@{}", instruction_path.display());
    let at_form = run_dry(
        &[
            "peel",
            "--input",
            input.to_str().expect("path"),
            "--prompt",
            "peel hair",
            "--out-dir",
            out.to_str().expect("path"),
            "--dry-run",
            "--system-instruction",
            &at_path,
        ],
        &[],
    );
    assert!(at_form.status.success(), "{at_form:?}");
    assert!(stdout(&at_form).contains("system_instruction: 24 chars"));
}

#[test]
fn hard_mask_dry_run_validates_opaque_base_and_mask_without_a_key() {
    let dir = tmp("hardmask_dry");
    let base = dir.join("base.png");
    let mask = dir.join("mask.png");
    write_rgba(&base, &opaque_base(512));
    mask_image(512)
        .save_with_format(&mask, ImageFormat::Png)
        .expect("write mask");

    let ok = run_dry(
        &[
            "hard-mask",
            "--base",
            base.to_str().expect("path"),
            "--mask",
            mask.to_str().expect("path"),
            "--prompt",
            "swap hand",
            "--out-dir",
            dir.join("out").to_str().expect("path"),
            "--dry-run",
        ],
        &[],
    );
    assert!(ok.status.success(), "{ok:?}");
    let text = stdout(&ok);
    assert!(text.contains("images: 2"), "{text}");
    assert!(text.contains("model: gemini-nano-banana-3"), "{text}");

    // A transparent base must still fail closed in dry-run mode.
    let bad_base = dir.join("bad_base.png");
    write_rgba(
        &bad_base,
        &RgbaImage::from_pixel(512, 512, Rgba([10, 20, 30, 0])),
    );
    let bad = run_dry(
        &[
            "hard-mask",
            "--base",
            bad_base.to_str().expect("path"),
            "--mask",
            mask.to_str().expect("path"),
            "--prompt",
            "swap hand",
            "--out-dir",
            dir.join("out2").to_str().expect("path"),
            "--dry-run",
        ],
        &[],
    );
    assert!(!bad.status.success(), "transparent base must fail closed");
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(stderr.contains("must be opaque"), "stderr: {stderr}");
}

#[test]
fn pack_rejects_canvas_mismatch_and_normalizes_with_resize_flag() {
    let dir = tmp("pack_canvas");
    let input = dir.join("layers");
    fs::create_dir_all(&input).expect("mkdir");
    let mut face = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
    for y in 8..24 {
        for x in 8..24 {
            face.put_pixel(x, y, Rgba([10, 20, 30, 255]));
        }
    }
    write_rgba(&input.join("face.png"), &face);
    let out = dir.join("packed");

    let rejected = Command::new(bin())
        .args([
            "pack",
            "--name",
            "t",
            "--input-dir",
            input.to_str().expect("path"),
            "--out-dir",
            out.to_str().expect("path"),
            "--canvas-width",
            "64",
            "--canvas-height",
            "64",
        ])
        .output()
        .expect("spawn");
    assert!(
        !rejected.status.success(),
        "EC-03 must reject a 32x32 layer on a 64x64 canvas"
    );
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(stderr.contains("--resize-to-canvas"), "stderr: {stderr}");
    assert!(!out.exists());

    let resized = Command::new(bin())
        .args([
            "pack",
            "--name",
            "t",
            "--input-dir",
            input.to_str().expect("path"),
            "--out-dir",
            out.to_str().expect("path"),
            "--canvas-width",
            "64",
            "--canvas-height",
            "64",
            "--resize-to-canvas",
        ])
        .output()
        .expect("spawn");
    assert!(resized.status.success(), "{resized:?}");
    let layout = fs::read_to_string(out.join("layout.json")).expect("layout");
    let json: serde_json::Value = serde_json::from_str(&layout).expect("json");
    assert_eq!(json["canvas"]["width"], 64);
    assert!(json["canvas"]["width"].is_u64());
    let stderr = String::from_utf8_lossy(&resized.stderr);
    assert!(stderr.contains("resized face"), "stderr: {stderr}");
}

#[test]
fn image_size_flag_prints_in_dry_run_and_rejects_invalid_preset() {
    let dir = tmp("image_size");
    let input = dir.join("base.png");
    write_rgba(&input, &peel_image());
    let out_dir = dir.join("out");

    let ok = run_dry(
        &[
            "peel",
            "--input",
            input.to_str().expect("path"),
            "--prompt",
            "peel mouth",
            "--out-dir",
            out_dir.to_str().expect("path"),
            "--image-size",
            "2K",
            "--dry-run",
        ],
        &[],
    );
    assert!(ok.status.success(), "{ok:?}");
    let out = stdout(&ok);
    assert!(out.contains("image_size: 2K"), "stdout: {out}");

    let bad = run_dry(
        &[
            "peel",
            "--input",
            input.to_str().expect("path"),
            "--prompt",
            "peel mouth",
            "--out-dir",
            out_dir.to_str().expect("path"),
            "--image-size",
            "3K",
            "--dry-run",
        ],
        &[],
    );
    assert!(!bad.status.success(), "invalid image_size must fail closed");
}
