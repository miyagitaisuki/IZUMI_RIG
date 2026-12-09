use thiserror::Error;

/// Domain errors for `izumi-avatar-core`.
#[derive(Debug, Error)]
pub enum AvatarError {
    #[error("expression manifest missing required code `{0}`")]
    MissingExpression(String),

    #[error("expression manifest JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("backend failure: {0}")]
    Backend(String),
}
