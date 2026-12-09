use crate::error::AvatarError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Canonical 10 expressions (`E01`..`E10`) required by `QUY-CHUAN-RIG-25D-CHIMERA.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ExpressionId {
    E01,
    E02,
    E03,
    E04,
    E05,
    E06,
    E07,
    E08,
    E09,
    E10,
}

impl ExpressionId {
    pub const ALL: [Self; 10] = [
        Self::E01,
        Self::E02,
        Self::E03,
        Self::E04,
        Self::E05,
        Self::E06,
        Self::E07,
        Self::E08,
        Self::E09,
        Self::E10,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::E01 => "E01",
            Self::E02 => "E02",
            Self::E03 => "E03",
            Self::E04 => "E04",
            Self::E05 => "E05",
            Self::E06 => "E06",
            Self::E07 => "E07",
            Self::E08 => "E08",
            Self::E09 => "E09",
            Self::E10 => "E10",
        }
    }

    pub fn canonical_name(self) -> &'static str {
        match self {
            Self::E01 => "neutral",
            Self::E02 => "smile",
            Self::E03 => "happy",
            Self::E04 => "angry",
            Self::E05 => "sad",
            Self::E06 => "shy",
            Self::E07 => "surprised",
            Self::E08 => "worried",
            Self::E09 => "thinking",
            Self::E10 => "wink",
        }
    }
}

/// Result of parsing an expression tag such as `[E02]` or `[E11]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedExpression {
    pub id: ExpressionId,
    pub fell_back_to_neutral: bool,
}

/// Parses `[E01]`..`[E10]` (or `E01`..`E10`); unknown or malformed tags fail-safe to `E01` (EC-08).
pub fn parse_expression_tag(raw: &str) -> ParsedExpression {
    let s = raw.trim();
    let inner = match (s.strip_prefix('['), s.ends_with(']')) {
        (Some(rest), true) => rest.strip_suffix(']').unwrap_or("").trim(),
        (None, false) => s,
        _ => "",
    };
    let normalized = inner.to_ascii_uppercase();
    let matched = match normalized.as_str() {
        "E01" => Some(ExpressionId::E01),
        "E02" => Some(ExpressionId::E02),
        "E03" => Some(ExpressionId::E03),
        "E04" => Some(ExpressionId::E04),
        "E05" => Some(ExpressionId::E05),
        "E06" => Some(ExpressionId::E06),
        "E07" => Some(ExpressionId::E07),
        "E08" => Some(ExpressionId::E08),
        "E09" => Some(ExpressionId::E09),
        "E10" => Some(ExpressionId::E10),
        _ => None,
    };
    match matched {
        Some(id) => ParsedExpression {
            id,
            fell_back_to_neutral: false,
        },
        None => ParsedExpression {
            id: ExpressionId::E01,
            fell_back_to_neutral: true,
        },
    }
}

/// SSOT `expressions_e01_e10.json` contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpressionSpec {
    pub name: String,
    #[serde(default)]
    pub parameters: BTreeMap<String, f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpressionManifest {
    pub expressions: BTreeMap<String, ExpressionSpec>,
}

impl ExpressionManifest {
    /// Parses and validates that all 10 codes `E01`..`E10` exist without extra/invalid entries (RT-09).
    pub fn from_json_str(raw: &str) -> Result<Self, AvatarError> {
        let parsed: Self = serde_json::from_str(raw)?;
        parsed.validate_all_ten()?;
        Ok(parsed)
    }

    pub fn validate_all_ten(&self) -> Result<(), AvatarError> {
        for id in ExpressionId::ALL {
            let spec = self
                .expressions
                .get(id.code())
                .ok_or_else(|| AvatarError::MissingExpression(id.code().to_owned()))?;
            if spec.name.trim().is_empty() {
                return Err(AvatarError::Backend(format!(
                    "expression `{}` has empty name",
                    id.code()
                )));
            }
            if spec.parameters.values().any(|v| !v.is_finite()) {
                return Err(AvatarError::Backend(format!(
                    "expression `{}` contains non-finite parameter",
                    id.code()
                )));
            }
        }
        if self.expressions.len() != ExpressionId::ALL.len() {
            return Err(AvatarError::Backend(
                "expression manifest contains unexpected extra keys".to_owned(),
            ));
        }
        Ok(())
    }
}
