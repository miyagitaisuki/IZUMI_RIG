use std::path::PathBuf;
use thiserror::Error;

/// Domain errors for `izumi-peel-pack`.
#[derive(Debug, Error)]
pub enum PackError {
    #[error("forbidden payload key `{0}` for gemini-nano-banana-3")]
    ForbiddenPayloadKey(String),

    #[error("invalid background `{0}` for layer peel; must not be `transparent`")]
    InvalidPeelBackground(String),

    #[error("invalid image_size `{0}`; expected one of: 512px, 1K, 2K, 4K")]
    InvalidImageSize(String),

    #[error("http timeout `{0}s` is below required minimum of 300s")]
    TimeoutTooLow(u64),

    #[error("hard mask base_image must be opaque (pixel at ({x}, {y}) has alpha {alpha})")]
    BaseImageNotOpaque { x: u32, y: u32, alpha: u8 },

    #[error("base_image dimensions {width}x{height} out of 512..=2048 bounds")]
    InvalidBaseDimensions { width: u32, height: u32 },

    #[error("mask dimensions {mask_w}x{mask_h} do not match base_image {base_w}x{base_h}")]
    MaskDimensionMismatch {
        base_w: u32,
        base_h: u32,
        mask_w: u32,
        mask_h: u32,
    },

    #[error("hard mask must contain at least one white pixel (> 127)")]
    EmptyMask,

    #[error("layer image contains no visible pixels with alpha >= 16")]
    EmptyLayerPixels,

    #[error("stray low-alpha pixel (1..=15) at ({x}, {y}) with alpha {alpha}")]
    StrayLowAlpha { x: u32, y: u32, alpha: u8 },

    #[error("manifest validation failed: {0}")]
    ManifestValidation(String),

    #[error("two input layers map to the same name `{stem}` after sanitizing (`{path}`)")]
    DuplicateLayerName { stem: String, path: PathBuf },

    #[error("api response contained no decodable image output")]
    ApiNoOutput,

    #[error("api response output #{index} has invalid base64 image data: {reason}")]
    ApiBadImageData { index: usize, reason: String },

    #[error("api response is missing a non-empty interaction `id`")]
    ApiMissingInteractionId,

    #[error("environment variable `{0}` is not set (API keys are read from the environment only)")]
    MissingApiKey(String),

    #[error("layer `{path}` is {actual_w}x{actual_h} but the canvas is {canvas_w}x{canvas_h} (`--resize-to-canvas` renormalizes it)")]
    LayerDimensionMismatch {
        path: PathBuf,
        actual_w: u32,
        actual_h: u32,
        canvas_w: u32,
        canvas_h: u32,
    },

    #[error("alpha gate `RT-02` failed for layer `{stem}`: {detail}")]
    AlphaGateFailed { stem: String, detail: String },

    #[error("mask dimensions differ from generated image `{path}`")]
    SeamDimensionMismatch { path: PathBuf },

    #[error("api request failed with status {status}: {body}")]
    ApiStatus { status: u16, body: String },

    #[error("io error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("image error: {0}")]
    Image(#[from] image::ImageError),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
}
