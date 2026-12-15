use crate::error::PackError;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use image::{GrayImage, ImageFormat, RgbaImage};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const INTERACTIONS_ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/v1beta/interactions";
pub const API_REVISION: &str = "2026-05-20";
pub const MODEL_ID: &str = "gemini-nano-banana-3";
/// Environment variable overriding [`MODEL_ID`].
pub const MODEL_ID_ENV: &str = "IZUMI_NB_MODEL";
/// Environment variable overriding [`API_REVISION`].
pub const API_REVISION_ENV: &str = "IZUMI_NB_API_REVISION";
pub const MIN_TIMEOUT_SECS: u64 = 300;
/// File written next to the layer outputs, holding the interaction id of that run.
pub const INTERACTION_ID_FILE: &str = "interaction_id.txt";

/// Reads `name` from the environment, falling back to `default` when it is unset or blank.
pub fn resolve_env(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => value.trim().to_owned(),
        _ => default.to_owned(),
    }
}

/// Model id + `Api-Revision` header used for one request, resolved from the environment by
/// [`ApiSettings::from_env`] or set explicitly for tests and dry runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiSettings {
    pub model: String,
    pub api_revision: String,
}

impl ApiSettings {
    pub fn from_values(model: impl Into<String>, api_revision: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            api_revision: api_revision.into(),
        }
    }

    /// `IZUMI_NB_MODEL` / `IZUMI_NB_API_REVISION`, each falling back to its default when blank.
    pub fn from_env() -> Self {
        Self {
            model: resolve_env(MODEL_ID_ENV, MODEL_ID),
            api_revision: resolve_env(API_REVISION_ENV, API_REVISION),
        }
    }
}

impl Default for ApiSettings {
    fn default() -> Self {
        Self::from_env()
    }
}

/// Total attempts (first try + retries) for transient failures.
pub const MAX_ATTEMPTS: u32 = 3;
const BASE_BACKOFF: Duration = Duration::from_secs(2);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// HTTP statuses worth retrying: rate limit and transient server errors.
pub fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504)
}

/// Delay before retry number `attempt` (1-based). Exponential (2s, 4s, ...) with up to
/// 25% extra `jitter_permille` (0..=1000); a server `Retry-After` wins if longer. Capped at 60s.
pub fn retry_delay(attempt: u32, retry_after: Option<Duration>, jitter_permille: u32) -> Duration {
    let exp = BASE_BACKOFF.saturating_mul(1u32 << attempt.saturating_sub(1).min(5));
    let jitter = exp.mul_f64(0.25 * f64::from(jitter_permille.min(1000)) / 1000.0);
    let own = exp + jitter;
    retry_after.map_or(own, |ra| own.max(ra)).min(MAX_BACKOFF)
}

fn parse_retry_after(value: &str) -> Option<Duration> {
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

fn jitter_permille() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() % 1001)
}

const FORBIDDEN_KEYS: &[&str] = &[
    "temperature",
    "topP",
    "topK",
    "seed",
    "logprobs",
    "responseLogprobs",
    "max_output_tokens",
];

/// Supported `thinking_level` values for `gemini-nano-banana-3` (`low` is forbidden).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingLevel {
    Minimal,
    Medium,
    High,
}

impl ThinkingLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// Supported output `image_size` presets for Nano Banana (`response_format.image_size`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageSize {
    Px512,
    K1,
    K2,
    K4,
}

impl ImageSize {
    pub fn parse(raw: &str) -> Result<Self, PackError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "512px" => Ok(Self::Px512),
            "1k" => Ok(Self::K1),
            "2k" => Ok(Self::K2),
            "4k" => Ok(Self::K4),
            _ => Err(PackError::InvalidImageSize(raw.to_owned())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Px512 => "512px",
            Self::K1 => "1K",
            Self::K2 => "2K",
            Self::K4 => "4K",
        }
    }
}

/// Attaches `response_format.image_size` onto a built peel or hard-mask payload when specified.
pub fn apply_image_size(payload: &mut Value, image_size: Option<ImageSize>) {
    let Some(size) = image_size else {
        return;
    };
    if let Some(rf) = payload
        .get_mut("response_format")
        .and_then(Value::as_object_mut)
    {
        rf.insert("image_size".to_owned(), json!(size.as_str()));
    }
}

/// Validates a JSON payload recursively against Nano Banana 3 HTTP 400 constraints (RT-01).
pub fn validate_payload_json(payload: &Value) -> Result<(), PackError> {
    if let Some(obj) = payload.as_object() {
        for key in FORBIDDEN_KEYS {
            if obj.contains_key(*key) {
                return Err(PackError::ForbiddenPayloadKey((*key).to_owned()));
            }
        }
        if let Some(tl) = obj.get("thinking_level").and_then(Value::as_str) {
            if tl.eq_ignore_ascii_case("low") {
                return Err(PackError::ForbiddenPayloadKey(
                    "thinking_level: low".to_owned(),
                ));
            }
        }
        for val in obj.values() {
            validate_payload_json(val)?;
        }
    } else if let Some(arr) = payload.as_array() {
        for item in arr {
            validate_payload_json(item)?;
        }
    }
    Ok(())
}

/// Builds a validated Iterative Layer Peel payload using the environment-configured settings.
pub fn build_layer_peel_payload(
    image_png_bytes: &[u8],
    prompt: &str,
    previous_interaction_id: Option<&str>,
    thinking_level: ThinkingLevel,
    background: &str,
    system_instruction: Option<&str>,
) -> Result<Value, PackError> {
    build_layer_peel_payload_with(
        &ApiSettings::from_env(),
        image_png_bytes,
        prompt,
        previous_interaction_id,
        thinking_level,
        background,
        system_instruction,
    )
}

/// Builds a validated Iterative Layer Peel payload for `POST /v1beta/interactions`.
pub fn build_layer_peel_payload_with(
    settings: &ApiSettings,
    image_png_bytes: &[u8],
    prompt: &str,
    previous_interaction_id: Option<&str>,
    thinking_level: ThinkingLevel,
    background: &str,
    system_instruction: Option<&str>,
) -> Result<Value, PackError> {
    if background.eq_ignore_ascii_case("transparent") {
        return Err(PackError::InvalidPeelBackground(background.to_owned()));
    }

    let encoded = BASE64.encode(image_png_bytes);
    let mut payload = json!({
        "model": settings.model,
        "input": [
            { "type": "text", "text": prompt },
            { "type": "image", "data": encoded, "mime_type": "image/png" }
        ],
        "generation_config": {
            "thinking_level": thinking_level.as_str()
        },
        "response_format": {
            "type": "image",
            "mime_type": "image/png",
            "background": background
        }
    });

    if let Some(prev_id) = previous_interaction_id {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("previous_interaction_id".to_owned(), json!(prev_id));
        }
    }
    if let Some(instruction) = system_instruction {
        let trimmed = instruction.trim();
        if !trimmed.is_empty() {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("system_instruction".to_owned(), json!(trimmed));
            }
        }
    }

    validate_payload_json(&payload)?;
    Ok(payload)
}

/// Validates opaque `base_image` + lossless `mask` invariants and builds Hard Mask payload (RT-01).
pub fn build_hard_mask_payload(
    base_png_bytes: &[u8],
    mask_png_bytes: &[u8],
    hand_rest_ref_png: Option<&[u8]>,
    prompt: &str,
    thinking_level: ThinkingLevel,
) -> Result<Value, PackError> {
    build_hard_mask_payload_with(
        &ApiSettings::from_env(),
        base_png_bytes,
        mask_png_bytes,
        hand_rest_ref_png,
        prompt,
        thinking_level,
    )
}

/// Same as [`build_hard_mask_payload`] with explicit model/revision settings.
pub fn build_hard_mask_payload_with(
    settings: &ApiSettings,
    base_png_bytes: &[u8],
    mask_png_bytes: &[u8],
    hand_rest_ref_png: Option<&[u8]>,
    prompt: &str,
    thinking_level: ThinkingLevel,
) -> Result<Value, PackError> {
    let base_img =
        image::load_from_memory_with_format(base_png_bytes, ImageFormat::Png)?.to_rgba8();
    let (base_w, base_h) = base_img.dimensions();
    if !(512..=2048).contains(&base_w) || !(512..=2048).contains(&base_h) {
        return Err(PackError::InvalidBaseDimensions {
            width: base_w,
            height: base_h,
        });
    }
    for (x, y, px) in base_img.enumerate_pixels() {
        if px[3] != 255 {
            return Err(PackError::BaseImageNotOpaque { x, y, alpha: px[3] });
        }
    }

    let mask_img =
        image::load_from_memory_with_format(mask_png_bytes, ImageFormat::Png)?.to_luma8();
    let (mask_w, mask_h) = mask_img.dimensions();
    if mask_w != base_w || mask_h != base_h {
        return Err(PackError::MaskDimensionMismatch {
            base_w,
            base_h,
            mask_w,
            mask_h,
        });
    }
    if !mask_img.pixels().any(|p| p[0] > 127) {
        return Err(PackError::EmptyMask);
    }

    let mut inputs = vec![
        json!({ "type": "text", "text": prompt }),
        json!({
            "type": "image",
            "data": BASE64.encode(base_png_bytes),
            "mime_type": "image/png",
            "annotations": [{ "type": "image_metadata", "reference_type": "base_image" }]
        }),
        json!({
            "type": "image",
            "data": BASE64.encode(mask_png_bytes),
            "mime_type": "image/png",
            "annotations": [{ "type": "image_metadata", "reference_type": "mask" }]
        }),
    ];
    if let Some(ref_bytes) = hand_rest_ref_png {
        inputs.push(json!({
            "type": "image",
            "data": BASE64.encode(ref_bytes),
            "mime_type": "image/png"
        }));
    }

    let payload = json!({
        "model": settings.model,
        "input": inputs,
        "response_modalities": ["text", "image"],
        "generation_config": {
            "thinking_level": thinking_level.as_str()
        },
        "response_format": {
            "type": "image",
            "mime_type": "image/png"
        }
    });
    validate_payload_json(&payload)?;
    Ok(payload)
}

/// Renders a `--dry-run` summary of a built payload: endpoint, revision, model, thinking level,
/// previous interaction id and the input images (count + base64 length only, never the data).
pub fn dry_run_summary(payload: &Value, settings: &ApiSettings) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "dry-run: payload built and validated (RT-01); no network call"
    );
    let _ = writeln!(out, "endpoint: {INTERACTIONS_ENDPOINT}");
    let _ = writeln!(out, "api_revision: {}", settings.api_revision);
    let _ = writeln!(
        out,
        "model: {}",
        payload
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("(none)")
    );
    if let Some(level) = payload
        .get("generation_config")
        .and_then(|c| c.get("thinking_level"))
        .and_then(Value::as_str)
    {
        let _ = writeln!(out, "thinking_level: {level}");
    }
    if let Some(size) = payload
        .get("response_format")
        .and_then(|rf| rf.get("image_size"))
        .and_then(Value::as_str)
    {
        let _ = writeln!(out, "image_size: {size}");
    }
    match payload
        .get("previous_interaction_id")
        .and_then(Value::as_str)
    {
        Some(id) => {
            let _ = writeln!(out, "previous_interaction_id: {id}");
        }
        None => {
            let _ = writeln!(out, "previous_interaction_id: (none)");
        }
    }
    match payload.get("system_instruction").and_then(Value::as_str) {
        Some(text) => {
            let _ = writeln!(out, "system_instruction: {} chars", text.chars().count());
        }
        None => {
            let _ = writeln!(out, "system_instruction: (none)");
        }
    }
    if let Some(background) = payload
        .get("response_format")
        .and_then(|r| r.get("background"))
        .and_then(Value::as_str)
    {
        let _ = writeln!(out, "background: {background}");
    }

    let inputs = payload
        .get("input")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let images: Vec<(String, usize)> = inputs
        .iter()
        .filter_map(|item| {
            if item.get("type").and_then(Value::as_str) != Some("image") {
                return None;
            }
            let mime = item
                .get("mime_type")
                .and_then(Value::as_str)
                .unwrap_or("(none)")
                .to_owned();
            let chars = item
                .get("data")
                .and_then(Value::as_str)
                .map_or(0, |d| d.len());
            Some((mime, chars))
        })
        .collect();
    let _ = writeln!(out, "images: {}", images.len());
    for (i, (mime, chars)) in images.iter().enumerate() {
        let _ = writeln!(out, "  #{i} mime_type={mime} base64_chars={chars}");
    }
    let _ = writeln!(out, "total_input_items: {}", inputs.len());
    out
}

/// Copies original `base` pixels outside `mask` (`<= 127`) to eliminate `+-3 RGB` drift (EC-09).
pub fn preserve_mask_seam(generated: &mut RgbaImage, base: &RgbaImage, mask: &GrayImage) {
    let (w, h) = generated.dimensions();
    if base.dimensions() != (w, h) || mask.dimensions() != (w, h) {
        return;
    }
    for y in 0..h {
        for x in 0..w {
            if mask.get_pixel(x, y)[0] <= 127 {
                *generated.get_pixel_mut(x, y) = *base.get_pixel(x, y);
            }
        }
    }
}

/// Blocking client for Gemini Interactions API (`gemini-nano-banana-3`).
pub struct NanoBananaClient {
    http: Client,
    api_key: String,
    api_revision: String,
}

impl NanoBananaClient {
    pub fn new(api_key: impl Into<String>, timeout_secs: u64) -> Result<Self, PackError> {
        Self::with_settings(&ApiSettings::from_env(), api_key, timeout_secs)
    }

    /// Builds a client whose `Api-Revision` header comes from `settings` (`--dry-run` uses the
    /// same resolution path, so what the summary prints is what would be sent).
    pub fn with_settings(
        settings: &ApiSettings,
        api_key: impl Into<String>,
        timeout_secs: u64,
    ) -> Result<Self, PackError> {
        if timeout_secs < MIN_TIMEOUT_SECS {
            return Err(PackError::TimeoutTooLow(timeout_secs));
        }
        let http = Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .build()?;
        Ok(Self {
            http,
            api_key: api_key.into(),
            api_revision: settings.api_revision.clone(),
        })
    }

    /// Value sent in the `Api-Revision` header.
    pub fn api_revision(&self) -> &str {
        &self.api_revision
    }

    /// Sends an interaction request and writes decoded PNG outputs to `out_dir`.
    ///
    /// Fails (instead of reporting success) when the response has no `id`, no image
    /// output, or an output whose base64 payload cannot be decoded.
    pub fn run_and_save(
        &self,
        payload: &Value,
        out_dir: &Path,
    ) -> Result<SavedInteraction, PackError> {
        validate_payload_json(payload)?;
        let body_text = self.post_with_retry(payload)?;
        save_interaction_response(&body_text, out_dir)
    }
}

impl NanoBananaClient {
    /// POSTs the payload, retrying 429/5xx and connection failures up to `MAX_ATTEMPTS`.
    /// Read timeouts are *not* retried: the request may already have been processed (and billed).
    fn post_with_retry(&self, payload: &Value) -> Result<String, PackError> {
        let mut attempt = 1;
        loop {
            let sent = self
                .http
                .post(INTERACTIONS_ENDPOINT)
                .header("x-goog-api-key", &self.api_key)
                .header("Api-Revision", &self.api_revision)
                .json(payload)
                .send();
            let (retry_after, err) = match sent {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let retry_after = resp
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_retry_after);
                    let body = resp.text()?;
                    if (200..300).contains(&status) {
                        return Ok(body);
                    }
                    (retry_after, PackError::ApiStatus { status, body })
                }
                Err(e) if e.is_connect() => (None, PackError::Http(e)),
                Err(e) => return Err(e.into()),
            };
            let retryable = match &err {
                PackError::ApiStatus { status, .. } => is_retryable_status(*status),
                _ => true,
            };
            if !retryable || attempt >= MAX_ATTEMPTS {
                return Err(err);
            }
            let delay = retry_delay(attempt, retry_after, jitter_permille());
            eprintln!(
                "warning: attempt {attempt}/{MAX_ATTEMPTS} failed ({err}); retrying in {}s",
                delay.as_secs()
            );
            std::thread::sleep(delay);
            attempt += 1;
        }
    }
}

/// Result of a successful interaction: its id and the PNG files written for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedInteraction {
    pub id: String,
    pub files: Vec<PathBuf>,
}

fn extract_response_images(parsed: &Value) -> Result<Vec<Vec<u8>>, PackError> {
    let mut decoded: Vec<Vec<u8>> = Vec::new();
    if let Some(steps) = parsed.get("steps").and_then(Value::as_array) {
        for step in steps {
            if step.get("type").and_then(Value::as_str) != Some("model_output") {
                continue;
            }
            let Some(content) = step.get("content").and_then(Value::as_array) else {
                continue;
            };
            for item in content {
                if item.get("type").and_then(Value::as_str) != Some("image") {
                    continue;
                }
                let index = decoded.len();
                if let Some(mime) = item.get("mime_type").and_then(Value::as_str) {
                    if mime != "image/png" {
                        return Err(PackError::ApiBadImageData {
                            index,
                            reason: format!("unexpected image mime_type: {mime}"),
                        });
                    }
                }
                let b64 = item
                    .get("data")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| PackError::ApiBadImageData {
                        index,
                        reason: "missing or empty base64 image data".to_owned(),
                    })?;
                let bytes = BASE64.decode(b64).map_err(|e| PackError::ApiBadImageData {
                    index,
                    reason: e.to_string(),
                })?;
                decoded.push(bytes);
            }
        }
    }
    if decoded.is_empty() {
        if let Some(outputs) = parsed.get("outputs").and_then(Value::as_array) {
            for item in outputs {
                if item
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t != "image")
                {
                    continue;
                }
                if let Some(b64) = item.get("data").and_then(Value::as_str) {
                    let index = decoded.len();
                    if b64.is_empty() {
                        return Err(PackError::ApiBadImageData {
                            index,
                            reason: "empty base64 image data".to_owned(),
                        });
                    }
                    let bytes = BASE64.decode(b64).map_err(|e| PackError::ApiBadImageData {
                        index,
                        reason: e.to_string(),
                    })?;
                    decoded.push(bytes);
                }
            }
        }
    }
    Ok(decoded)
}

/// Parses an interactions response body and writes its image outputs to `out_dir`.
pub fn save_interaction_response(
    body_text: &str,
    out_dir: &Path,
) -> Result<SavedInteraction, PackError> {
    let parsed: Value = serde_json::from_str(body_text)?;
    let id = ["id", "response_id"]
        .into_iter()
        .find_map(|key| {
            parsed
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .ok_or(PackError::ApiMissingInteractionId)?
        .to_owned();

    let decoded = extract_response_images(&parsed)?;
    if decoded.is_empty() {
        return Err(PackError::ApiNoOutput);
    }

    fs::create_dir_all(out_dir).map_err(|source| PackError::Io {
        path: out_dir.to_path_buf(),
        source,
    })?;
    let mut files = Vec::with_capacity(decoded.len());
    for (layer_idx, bytes) in decoded.into_iter().enumerate() {
        let out_path = out_dir.join(format!("layer_{layer_idx:02}.png"));
        fs::write(&out_path, bytes).map_err(|source| PackError::Io {
            path: out_path.clone(),
            source,
        })?;
        files.push(out_path);
    }
    // Keep the interaction id next to the layers so a follow-up `--previous-interaction-id`
    // never has to be recovered by hand.
    let id_path = out_dir.join(INTERACTION_ID_FILE);
    fs::write(&id_path, id.as_bytes()).map_err(|source| PackError::Io {
        path: id_path,
        source,
    })?;
    Ok(SavedInteraction { id, files })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alpha::encode_png_rgba;
    use image::{DynamicImage, Luma, Rgba};
    use std::io::Cursor;

    fn solid_png(w: u32, h: u32, alpha: u8) -> Vec<u8> {
        let img = RgbaImage::from_pixel(w, h, Rgba([200, 180, 170, alpha]));
        encode_png_rgba(&img).expect("encode png")
    }

    fn mask_png(w: u32, h: u32, white_pixel: bool) -> Vec<u8> {
        let mut img = GrayImage::from_pixel(w, h, Luma([0]));
        if white_pixel {
            img.put_pixel(10, 10, Luma([255]));
        }
        let mut out = Vec::new();
        let mut cursor = Cursor::new(&mut out);
        DynamicImage::ImageLuma8(img)
            .write_to(&mut cursor, ImageFormat::Png)
            .expect("encode mask");
        out
    }

    #[test]
    fn rt01_rejects_forbidden_keys_and_low_thinking() {
        let bad = json!({ "model": MODEL_ID, "seed": 42 });
        assert!(matches!(
            validate_payload_json(&bad),
            Err(PackError::ForbiddenPayloadKey(_))
        ));

        let bad_low = json!({ "generation_config": { "thinking_level": "low" } });
        assert!(matches!(
            validate_payload_json(&bad_low),
            Err(PackError::ForbiddenPayloadKey(_))
        ));
    }

    #[test]
    fn rt01_rejects_transparent_peel_background() {
        let png = solid_png(512, 512, 255);
        let err = build_layer_peel_payload(
            &png,
            "peel hair",
            None,
            ThinkingLevel::High,
            "transparent",
            None,
        )
        .expect_err("expected Err");
        assert!(matches!(err, PackError::InvalidPeelBackground(_)));
    }

    #[test]
    fn rt01_hard_mask_requires_opaque_base_and_matching_mask() {
        let transparent_base = solid_png(512, 512, 0);
        let mask = mask_png(512, 512, true);
        let err =
            build_hard_mask_payload(&transparent_base, &mask, None, "hand", ThinkingLevel::High)
                .expect_err("expected Err");
        assert!(matches!(err, PackError::BaseImageNotOpaque { .. }));

        let opaque_base = solid_png(512, 512, 255);
        let wrong_mask = mask_png(256, 256, true);
        let err =
            build_hard_mask_payload(&opaque_base, &wrong_mask, None, "hand", ThinkingLevel::High)
                .expect_err("expected Err");
        assert!(matches!(err, PackError::MaskDimensionMismatch { .. }));

        let payload =
            build_hard_mask_payload(&opaque_base, &mask, None, "hand", ThinkingLevel::High)
                .expect("valid hard mask payload");
        assert_eq!(payload["model"], MODEL_ID);
        assert_eq!(payload["response_modalities"], json!(["text", "image"]));
        assert_eq!(payload["response_format"]["type"], "image");
        assert_eq!(payload["response_format"]["mime_type"], "image/png");
        assert!(payload["generation_config"]
            .get("response_format")
            .is_none());
        assert!(payload["generation_config"]
            .get("response_modalities")
            .is_none());
    }

    #[test]
    fn retry_policy_statuses_and_backoff() {
        for ok in [429, 500, 502, 503, 504] {
            assert!(is_retryable_status(ok));
        }
        for no in [200, 400, 401, 403, 404] {
            assert!(!is_retryable_status(no));
        }
        assert_eq!(retry_delay(1, None, 0), Duration::from_secs(2));
        assert_eq!(retry_delay(2, None, 0), Duration::from_secs(4));
        assert_eq!(retry_delay(1, None, 1000), Duration::from_millis(2500));
        // Server Retry-After wins when longer, and everything is capped at 60s.
        assert_eq!(
            retry_delay(1, Some(Duration::from_secs(10)), 0),
            Duration::from_secs(10)
        );
        assert_eq!(
            retry_delay(1, Some(Duration::from_secs(900)), 0),
            Duration::from_secs(60)
        );
        assert_eq!(retry_delay(30, None, 1000), Duration::from_secs(60));
        assert_eq!(parse_retry_after(" 7 "), Some(Duration::from_secs(7)));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
    }

    fn scratch(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("izumi_nb_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn response_without_images_or_id_is_an_error() {
        let dir = scratch("noout");
        let err =
            save_interaction_response(r#"{"id":"abc","outputs":[]}"#, &dir).expect_err("no output");
        assert!(matches!(err, PackError::ApiNoOutput));
        let err =
            save_interaction_response(r#"{"outputs":[{"data":"AA=="}]}"#, &dir).expect_err("no id");
        assert!(matches!(err, PackError::ApiMissingInteractionId));
        let err = save_interaction_response(r#"{"id":"","outputs":[{"data":"AA=="}]}"#, &dir)
            .expect_err("empty id");
        assert!(matches!(err, PackError::ApiMissingInteractionId));
    }

    #[test]
    fn invalid_base64_is_reported_not_skipped() {
        let dir = scratch("badb64");
        let err = save_interaction_response(r#"{"id":"abc","outputs":[{"data":"***"}]}"#, &dir)
            .expect_err("bad base64");
        assert!(matches!(err, PackError::ApiBadImageData { index: 0, .. }));
        assert!(!dir.exists());
    }

    #[test]
    fn valid_response_writes_files_and_returns_paths() {
        let dir = scratch("ok");
        let saved = save_interaction_response(
            r#"{"id":"abc","outputs":[{"data":"AAEC"},{"type":"text"},{"data":"AwQF"}]}"#,
            &dir,
        )
        .expect("ok");
        assert_eq!(saved.id, "abc");
        assert_eq!(saved.files.len(), 2);
        assert_eq!(fs::read(&saved.files[1]).expect("read"), vec![3, 4, 5]);
    }

    #[test]
    fn interaction_id_is_written_next_to_the_layers() {
        let dir = scratch("iid");
        let saved = save_interaction_response(
            r#"{"id":"interaction_0f9","outputs":[{"data":"AAEC"}]}"#,
            &dir,
        )
        .expect("ok");
        let id_path = dir.join(INTERACTION_ID_FILE);
        assert_eq!(
            fs::read_to_string(&id_path).expect("id file"),
            "interaction_0f9"
        );
        assert!(
            !saved.files.contains(&id_path),
            "only PNG outputs are reported as files"
        );
    }

    #[test]
    fn env_override_reaches_the_payload_and_the_client_header() {
        let png = solid_png(512, 512, 255);
        let settings = ApiSettings::from_values("gemini-nano-banana-3-rc", "2026-06-01");
        let payload = build_layer_peel_payload_with(
            &settings,
            &png,
            "peel hair",
            None,
            ThinkingLevel::High,
            "auto",
            None,
        )
        .expect("payload");
        assert_eq!(payload["model"], "gemini-nano-banana-3-rc");

        let client = NanoBananaClient::with_settings(&settings, "dummy-key", MIN_TIMEOUT_SECS)
            .expect("client");
        assert_eq!(client.api_revision(), "2026-06-01");
        assert_eq!(client.api_revision(), settings.api_revision);
    }

    #[test]
    fn resolve_env_falls_back_to_the_default_on_missing_or_blank() {
        let name = "IZUMI_NB_MODEL_TEST_ONLY";
        std::env::remove_var(name);
        assert_eq!(resolve_env(name, MODEL_ID), MODEL_ID);
        std::env::set_var(name, "   ");
        assert_eq!(resolve_env(name, MODEL_ID), MODEL_ID);
        std::env::set_var(name, "  custom-model  ");
        assert_eq!(resolve_env(name, MODEL_ID), "custom-model");
        std::env::remove_var(name);
    }

    #[test]
    fn system_instruction_is_attached_only_when_given() {
        let png = solid_png(512, 512, 255);
        let settings = ApiSettings::from_values(MODEL_ID, API_REVISION);
        let without = build_layer_peel_payload_with(
            &settings,
            &png,
            "peel hair",
            Some("prev_1"),
            ThinkingLevel::High,
            "auto",
            None,
        )
        .expect("payload");
        assert!(without.get("system_instruction").is_none());
        assert_eq!(without["previous_interaction_id"], "prev_1");

        let with = build_layer_peel_payload_with(
            &settings,
            &png,
            "peel hair",
            Some("prev_1"),
            ThinkingLevel::High,
            "auto",
            Some("  Keep the same character.  "),
        )
        .expect("payload");
        assert_eq!(with["system_instruction"], "Keep the same character.");

        let blank = build_layer_peel_payload_with(
            &settings,
            &png,
            "peel hair",
            None,
            ThinkingLevel::High,
            "auto",
            Some("   "),
        )
        .expect("payload");
        assert!(blank.get("system_instruction").is_none());
    }

    #[test]
    fn dry_run_summary_never_leaks_base64_and_reports_the_plan() {
        let png = solid_png(512, 512, 255);
        let settings = ApiSettings::from_values("model-x", "rev-y");
        let payload = build_hard_mask_payload_with(
            &settings,
            &png,
            &mask_png(512, 512, true),
            None,
            "hand",
            ThinkingLevel::High,
        )
        .expect("payload");
        let summary = dry_run_summary(&payload, &settings);
        assert!(summary.contains("model: model-x"));
        assert!(summary.contains("api_revision: rev-y"));
        assert!(summary.contains("thinking_level: high"));
        assert!(summary.contains("images: 2"));
        assert!(summary.contains("previous_interaction_id: (none)"));
        assert!(summary.contains("system_instruction: (none)"));
        assert!(
            summary.lines().all(|line| line.len() < 200),
            "no line may contain base64 payload data"
        );
        let encoded = BASE64.encode(&png);
        assert!(
            !summary.contains(&encoded[..64.min(encoded.len())]),
            "summary must not print image data"
        );
    }

    #[test]
    fn image_size_parses_presets_and_attaches_to_payload_and_summary() {
        assert_eq!(ImageSize::parse("2K").expect("2K"), ImageSize::K2);
        assert_eq!(ImageSize::parse("2k").expect("2k"), ImageSize::K2);
        assert_eq!(ImageSize::parse("512px").expect("512px"), ImageSize::Px512);
        assert!(ImageSize::parse("3K").is_err());

        let png = solid_png(64, 64, 255);
        let settings = ApiSettings::from_values("model-x", "rev-y");
        let mut payload = build_layer_peel_payload_with(
            &settings,
            &png,
            "peel",
            None,
            ThinkingLevel::High,
            "auto",
            None,
        )
        .expect("payload");
        apply_image_size(&mut payload, Some(ImageSize::K2));
        validate_payload_json(&payload).expect("valid payload");
        assert_eq!(payload["response_format"]["type"], "image");
        assert_eq!(payload["response_format"]["image_size"], "2K");
        assert!(payload["generation_config"]
            .get("response_format")
            .is_none());
        assert!(payload["generation_config"]
            .get("response_modalities")
            .is_none());
        let summary = dry_run_summary(&payload, &settings);
        assert!(summary.contains("image_size: 2K"), "summary: {summary}");
        assert!(summary.contains("background: auto"), "summary: {summary}");
    }

    #[test]
    fn steps_response_extracts_model_output_images_and_skips_thoughts() {
        let dir = scratch("steps_ok");
        let body = r#"{
            "id": "int_2026_05_20",
            "steps": [
                {
                    "type": "thought",
                    "summary": [
                        { "type": "text", "text": "planning layers" },
                        { "type": "image", "mime_type": "image/png", "data": "////" }
                    ]
                },
                {
                    "type": "model_output",
                    "content": [
                        { "type": "text", "text": "here are your layers" },
                        { "type": "image", "mime_type": "image/png", "data": "AAEC" },
                        { "type": "image", "mime_type": "image/png", "data": "AwQF" }
                    ]
                }
            ]
        }"#;
        let saved = save_interaction_response(body, &dir).expect("steps ok");
        assert_eq!(saved.id, "int_2026_05_20");
        assert_eq!(saved.files.len(), 2);
        assert_eq!(fs::read(&saved.files[0]).expect("read 0"), vec![0, 1, 2]);
        assert_eq!(fs::read(&saved.files[1]).expect("read 1"), vec![3, 4, 5]);
    }

    #[test]
    fn steps_response_without_model_output_image_or_bad_base64_fails_closed() {
        let dir = scratch("steps_err");
        let only_thought = r#"{
            "id": "int_thought_only",
            "steps": [
                { "type": "thought", "summary": [{ "type": "image", "data": "AAEC" }] },
                { "type": "model_output", "content": [{ "type": "text", "text": "done" }] }
            ]
        }"#;
        let err = save_interaction_response(only_thought, &dir).expect_err("no output");
        assert!(matches!(err, PackError::ApiNoOutput));

        let bad_b64 = r#"{
            "id": "int_bad_b64",
            "steps": [
                { "type": "model_output", "content": [{ "type": "image", "data": "***" }] }
            ]
        }"#;
        let err = save_interaction_response(bad_b64, &dir).expect_err("bad b64");
        assert!(matches!(err, PackError::ApiBadImageData { index: 0, .. }));
        assert!(!dir.exists());

        let empty_b64 = r#"{
            "id": "int_empty_b64",
            "steps": [
                { "type": "model_output", "content": [{ "type": "image", "data": "" }] }
            ]
        }"#;
        let err = save_interaction_response(empty_b64, &dir).expect_err("empty b64");
        assert!(matches!(err, PackError::ApiBadImageData { index: 0, .. }));

        let wrong_mime = r#"{
            "id": "int_wrong_mime",
            "steps": [
                { "type": "model_output", "content": [{ "type": "image", "mime_type": "image/jpeg", "data": "AAEC" }] }
            ]
        }"#;
        let err = save_interaction_response(wrong_mime, &dir).expect_err("wrong mime");
        assert!(matches!(err, PackError::ApiBadImageData { index: 0, .. }));

        let fallback_dir = scratch("steps_empty_fallback");
        let empty_steps_with_outputs = r#"{
            "id": "",
            "response_id": "resp_fallback_1",
            "steps": [],
            "outputs": [{ "type": "image", "data": "AAEC" }]
        }"#;
        let saved = save_interaction_response(empty_steps_with_outputs, &fallback_dir)
            .expect("fallback ok");
        assert_eq!(saved.id, "resp_fallback_1");
        assert_eq!(saved.files.len(), 1);
    }
}
