//! Core viseme schema shared by every lip-sync source.
//!
//! Two independent producers fill the same [`LipSyncFrame`]:
//! - offline: `izumi-studio-adapter` reads mora timings from a VOICEVOX-compatible `/audio_query`;
//! - real-time: [`crate::lipsync::PcmLipSyncAnalyzer`] classifies vowels from live PCM.

/// Japanese vowel viseme or silence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viseme {
    A,
    I,
    U,
    E,
    O,
    /// Closed mouth: silence, pause, `N` (ん), geminate (っ).
    Sil,
}

impl Viseme {
    /// The five vowels in the fixed order used by weight arrays.
    pub const VOWELS: [Self; 5] = [Self::A, Self::I, Self::U, Self::E, Self::O];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::I => "i",
            Self::U => "u",
            Self::E => "e",
            Self::O => "o",
            Self::Sil => "sil",
        }
    }

    /// Maps a VOICEVOX phoneme label to a viseme (`a/i/u/e/o`; uppercase = devoiced vowel).
    /// `N`, `cl`, `pau`, `sil` and anything unknown close the mouth.
    pub fn from_phoneme(label: &str) -> Self {
        match label {
            "a" | "A" => Self::A,
            "i" | "I" => Self::I,
            "u" | "U" => Self::U,
            "e" | "E" => Self::E,
            "o" | "O" => Self::O,
            _ => Self::Sil,
        }
    }

    /// Mouth width: `-1.0` rounded/narrow (u, o) .. `+1.0` spread (i, e). Matches `ParamMouthForm`.
    pub fn form(self) -> f32 {
        match self {
            Self::A | Self::Sil => 0.0,
            Self::I => 1.0,
            Self::U => -0.9,
            Self::E => 0.6,
            Self::O => -0.6,
        }
    }

    /// Relative jaw opening (`1.0` = fully open `a`), i.e. the `mouth_open_y` ceiling.
    pub fn openness(self) -> f32 {
        match self {
            Self::A => 1.0,
            Self::E => 0.65,
            Self::O => 0.7,
            Self::U => 0.45,
            Self::I => 0.4,
            Self::Sil => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phoneme_mapping_covers_voicevox_labels() {
        assert_eq!(Viseme::from_phoneme("a"), Viseme::A);
        assert_eq!(Viseme::from_phoneme("U"), Viseme::U); // devoiced
        for closed in ["N", "cl", "pau", "sil", "", "zz"] {
            assert_eq!(Viseme::from_phoneme(closed), Viseme::Sil);
        }
        assert!(Viseme::Sil.openness().abs() < f32::EPSILON);
    }
}
