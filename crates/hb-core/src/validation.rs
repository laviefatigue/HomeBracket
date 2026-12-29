//! Input validation owned by hb-core (06 section 3.4): display-name normalization with a
//! case-folded name key for case-insensitive active-name uniqueness (C4), and the tournament
//! configuration bounds (task t1-rust-core: name 1..=80, series tag 1..=32, tables 1..=128,
//! swiss rounds 1..=16, top cut 0/2/4/8).

use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// Display name bounds: 1..=32 grapheme clusters after normalization.
pub const DISPLAY_NAME_MAX_GRAPHEMES: usize = 32;
/// Tournament name bound: 1..=80 characters (graphemes).
pub const TOURNAMENT_NAME_MAX_CHARS: usize = 80;
/// Series tag bound: 1..=32 characters (graphemes).
pub const SERIES_TAG_MAX_CHARS: usize = 32;
/// Preset name bound: 1..=32 characters (graphemes).
pub const PRESET_NAME_MAX_CHARS: usize = 32;
/// Organizer override reason bound: 1..=200 characters (graphemes).
pub const REASON_MAX_CHARS: usize = 200;
/// tables_count legal range.
pub const TABLES_COUNT_RANGE: (u32, u32) = (1, 128);
/// swiss_rounds legal range when configured.
/// Spec Engine section: Swiss rounds are configured 1..16 (B13).
pub const SWISS_ROUNDS_RANGE: (u32, u32) = (1, 16);
/// Reserved anonymized-name prefix; user input may never claim it.
pub const RESERVED_ANON_PREFIX: &str = "anonymous player #";

/// Validation refusals. hb-server maps these onto 422 VALIDATION_FAILED / 400 BAD_REQUEST.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("{field} must not be empty")]
    Empty { field: &'static str },
    #[error("{field} must be at most {max} graphemes, got {actual}")]
    TooLong { field: &'static str, max: usize, actual: usize },
    #[error("{field} must be between {min} and {max}, got {actual}")]
    OutOfRange { field: &'static str, min: u64, max: u64, actual: u64 },
    #[error("{field} contains the forbidden character {character:?}")]
    ForbiddenCharacter { field: &'static str, character: char },
    #[error("{field} contains a control, zero-width or bidi character")]
    InvisibleCharacter { field: &'static str },
    #[error("{field} uses the reserved prefix {prefix:?}")]
    ReservedPrefix { field: &'static str, prefix: String },
    #[error("{field} is not a strict lowercase UUIDv7")]
    InvalidUuid { field: &'static str },
}

/// A validated display name plus its case-folded uniqueness key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedName {
    /// The stored display name (user casing preserved).
    pub display_name: String,
    /// Lowercased normalized form used only for active-name uniqueness (C4); never serialized.
    pub name_key: String,
}

/// Zero-width, bidi and invisible format characters are always rejected (06 section 3.4).
fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}' |
            '\u{200B}'..='\u{200F}' |
            '\u{2060}'..='\u{2064}' |
            '\u{206A}'..='\u{206F}' |
            '\u{202A}'..='\u{202E}' |
            '\u{2066}'..='\u{2069}' |
            '\u{FEFF}' |
            '\u{FFF9}'..='\u{FFFB}' |
            '\u{E0001}' |
            '\u{E0020}'..='\u{E007F}'
    )
}

/// Characters with markup, template or injection meaning are rejected outright (T7).
fn is_forbidden(ch: char) -> bool {
    matches!(ch, '<' | '>' | '"' | '\\' | '/' | '{' | '}' | '$' | '@')
}

fn scan_chars(field: &'static str, text: &str) -> Result<(), ValidationError> {
    for ch in text.chars() {
        if ch.is_control() || is_invisible(ch) {
            return Err(ValidationError::InvisibleCharacter { field });
        }
        if is_forbidden(ch) {
            return Err(ValidationError::ForbiddenCharacter { field, character: ch });
        }
    }
    Ok(())
}

fn grapheme_count(text: &str) -> usize {
    text.graphemes(true).count()
}

/// Canonical normalization shared by name_key and alias_key: NFC, trim, collapse internal
/// whitespace runs to single spaces, lowercase. Tombstone keys (merged:/anon:) pass through
/// unchanged in shape; length validation is the caller's policy.
pub fn normalize_key(raw: &str) -> String {
    let nfc: String = raw.nfc().collect();
    let trimmed = nfc.trim();
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut last_was_whitespace = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !last_was_whitespace {
                collapsed.push(' ');
            }
            last_was_whitespace = true;
        } else {
            collapsed.push(ch);
            last_was_whitespace = false;
        }
    }
    collapsed.to_lowercase()
}

/// Display-name validation (06 section 3.4 with the t1 bounds): trim, NFC, collapse internal
/// whitespace, reject control/zero-width/bidi characters, markup characters and the reserved
/// anonymized prefix; 1..=32 grapheme clusters; case-folded name_key for case-insensitive
/// uniqueness among ACTIVE participants (C4).
pub fn validate_display_name(raw: &str) -> Result<ValidatedName, ValidationError> {
    const FIELD: &str = "display_name";
    let nfc: String = raw.nfc().collect();
    let trimmed = nfc.trim();
    if trimmed.is_empty() {
        return Err(ValidationError::Empty { field: FIELD });
    }
    // Collapse internal whitespace runs to single spaces.
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut last_was_whitespace = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !last_was_whitespace {
                collapsed.push(' ');
            }
            last_was_whitespace = true;
        } else {
            collapsed.push(ch);
            last_was_whitespace = false;
        }
    }
    if collapsed.is_empty() {
        return Err(ValidationError::Empty { field: FIELD });
    }
    scan_chars(FIELD, &collapsed)?;
    let count = grapheme_count(&collapsed);
    if count > DISPLAY_NAME_MAX_GRAPHEMES {
        return Err(ValidationError::TooLong {
            field: FIELD,
            max: DISPLAY_NAME_MAX_GRAPHEMES,
            actual: count,
        });
    }
    if collapsed.to_lowercase().starts_with(RESERVED_ANON_PREFIX) {
        return Err(ValidationError::ReservedPrefix {
            field: FIELD,
            prefix: RESERVED_ANON_PREFIX.to_string(),
        });
    }
    Ok(ValidatedName {
        name_key: normalize_key(&collapsed),
        display_name: collapsed,
    })
}

fn validated_text(
    field: &'static str,
    raw: &str,
    max: usize,
) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ValidationError::Empty { field });
    }
    scan_chars(field, trimmed)?;
    let count = grapheme_count(trimmed);
    if count > max {
        return Err(ValidationError::TooLong { field, max, actual: count });
    }
    Ok(trimmed.to_string())
}

/// Tournament name: 1..=80 characters after trimming (task t1-rust-core).
pub fn validate_tournament_name(raw: &str) -> Result<String, ValidationError> {
    validated_text("tournament_name", raw, TOURNAMENT_NAME_MAX_CHARS)
}

/// Preset name: 1..=32 characters after trimming.
pub fn validate_preset_name(raw: &str) -> Result<String, ValidationError> {
    validated_text("preset_name", raw, PRESET_NAME_MAX_CHARS)
}

/// Organizer override reason: 1..=200 characters.
pub fn validate_reason(raw: &str) -> Result<String, ValidationError> {
    validated_text("reason", raw, REASON_MAX_CHARS)
}

/// Series tag: optional; empty or whitespace-only normalizes to None; otherwise 1..=32.
pub fn validate_series_tag(raw: Option<&str>) -> Result<Option<String>, ValidationError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(trimmed) => Ok(Some(validated_text(
            "series_tag",
            trimmed,
            SERIES_TAG_MAX_CHARS,
        )?)),
    }
}

fn in_range(field: &'static str, value: u32, range: (u32, u32)) -> Result<u32, ValidationError> {
    if value < range.0 || value > range.1 {
        return Err(ValidationError::OutOfRange {
            field,
            min: range.0 as u64,
            max: range.1 as u64,
            actual: value as u64,
        });
    }
    Ok(value)
}

/// tables_count: optional; when present 1..=128.
pub fn validate_tables_count(raw: Option<u32>) -> Result<Option<u32>, ValidationError> {
    match raw {
        None => Ok(None),
        Some(n) => in_range("tables_count", n, TABLES_COUNT_RANGE).map(Some),
    }
}

/// swiss_rounds: optional; when present 1..=16 (the engine defaults otherwise).
pub fn validate_swiss_rounds(raw: Option<u32>) -> Result<Option<u32>, ValidationError> {
    match raw {
        None => Ok(None),
        Some(n) => in_range("swiss_rounds", n, SWISS_ROUNDS_RANGE).map(Some),
    }
}

/// top_cut_size: 0 means no top cut; 2, 4 or 8 select a real cut. Anything else is refused.
pub fn validate_top_cut_size(raw: u32) -> Result<Option<u32>, ValidationError> {
    match raw {
        0 => Ok(None),
        2 | 4 | 8 => Ok(Some(raw)),
        other => Err(ValidationError::OutOfRange {
            field: "top_cut_size",
            min: 2,
            max: 8,
            actual: other as u64,
        }),
    }
}

/// Strict lowercase UUIDv7 (05 section 1.4): 36 chars, hyphens at the canonical positions,
/// hex only, version nibble 7. The store's DB CHECK mirrors this rule.
pub fn validate_uuid_v7(raw: &str) -> Result<(), ValidationError> {
    const FIELD: &str = "id";
    let bytes = raw.as_bytes();
    if bytes.len() != 36 {
        return Err(ValidationError::InvalidUuid { field: FIELD });
    }
    for (i, b) in bytes.iter().enumerate() {
        let hyphen_position = i == 8 || i == 13 || i == 18 || i == 23;
        if hyphen_position {
            if *b != b'-' {
                return Err(ValidationError::InvalidUuid { field: FIELD });
            }
            continue;
        }
        let ok = b.is_ascii_digit() || (b'a'..=b'f').contains(b);
        if !ok {
            return Err(ValidationError::InvalidUuid { field: FIELD });
        }
    }
    if bytes[14] != b'7' {
        return Err(ValidationError::InvalidUuid { field: FIELD });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_normalizes_trim_nfc_and_collapses_whitespace() {
        // Trim + collapse internal whitespace runs.
        let name = validate_display_name("  Zelda    Champion  ").unwrap();
        assert_eq!(name.display_name, "Zelda Champion");
        assert_eq!(name.name_key, "zelda champion");
        // NFC composes combining marks before counting graphemes.
        let composed = validate_display_name("Cafe\u{301} Racer").unwrap();
        let nfc: String = "Cafe\u{301}".nfc().collect();
        assert_eq!(composed.display_name, format!("{nfc} Racer"));
        assert_eq!(composed.name_key, format!("{} racer", nfc.to_lowercase()));
        // 32 emoji graphemes are accepted.
        let emoji: String = "\u{1F600}".repeat(32);
        assert_eq!(validate_display_name(&emoji).unwrap().display_name, emoji);
        // Casing is preserved for display and folded for the key.
        let mixed = validate_display_name("MiXeDcAsE_01").unwrap();
        assert_eq!(mixed.display_name, "MiXeDcAsE_01");
        assert_eq!(mixed.name_key, "mixedcase_01");
    }

    #[test]
    fn display_name_rejects_hostile_and_invalid_input() {
        // Empty and whitespace-only.
        assert_eq!(
            validate_display_name(""),
            Err(ValidationError::Empty { field: "display_name" }),
        );
        assert!(matches!(
            validate_display_name("   \t "),
            Err(ValidationError::Empty { field: "display_name" }),
        ));
        // 33 graphemes are too long; 32 are fine.
        let long = "a".repeat(33);
        assert!(matches!(
            validate_display_name(&long),
            Err(ValidationError::TooLong { field: "display_name", max: 32, actual: 33 }),
        ));
        // Control characters.
        assert!(matches!(
            validate_display_name("bad\u{7}name"),
            Err(ValidationError::InvisibleCharacter { field: "display_name" }),
        ));
        // Zero-width and bidi are invisible-character refusals.
        assert!(matches!(
            validate_display_name("zero\u{200B}width"),
            Err(ValidationError::InvisibleCharacter { field: "display_name" }),
        ));
        assert!(matches!(
            validate_display_name("\u{202E}reversed"),
            Err(ValidationError::InvisibleCharacter { field: "display_name" }),
        ));
        assert!(matches!(
            validate_display_name("bom\u{FEFF}lead"),
            Err(ValidationError::InvisibleCharacter { field: "display_name" }),
        ));
        // Markup and injection characters (T7 XSS payloads).
        for hostile in ["<script>", "a>bold", "say \"hi\"", "back\\slash", "a/b",
            "{template}", "$shell", "@handle"] {
            assert!(
                validate_display_name(hostile).is_err(),
                "hostile name must be refused: {hostile}",
            );
        }
        // The reserved anonymized prefix is refused in any casing.
        assert!(matches!(
            validate_display_name("Anonymous Player #7"),
            Err(ValidationError::ReservedPrefix { field: "display_name", .. }),
        ));
        assert!(validate_display_name("anonymous player #42").is_err());
        assert!(validate_display_name("ANONYMOUS PLAYER #1").is_err());
    }

    #[test]
    fn name_key_case_folds_for_case_insensitive_uniqueness() {
        // C4: the same name in different casings maps to one name_key, so the store's partial
        // unique index sees exactly one key for active participants.
        let a = validate_display_name("PixelWizard").unwrap();
        let b = validate_display_name("pixelwizard").unwrap();
        let c = validate_display_name("PIXELWIZARD").unwrap();
        assert_eq!(a.name_key, "pixelwizard");
        assert_eq!(b.name_key, a.name_key);
        assert_eq!(c.name_key, a.name_key);
        // Distinct names keep distinct keys; internal whitespace normalizes identically.
        let d = validate_display_name("Pixel Wizard").unwrap();
        assert_ne!(d.name_key, a.name_key);
        let e = validate_display_name("PIXEL    wizard").unwrap();
        assert_eq!(e.name_key, "pixel wizard");
        assert_eq!(normalize_key("  Merged   Alias "), "merged alias");
    }

    #[test]
    fn tournament_config_bounds_are_enforced() {
        // Tournament name 1..=80.
        assert!(validate_tournament_name("Friday Night").is_ok());
        assert_eq!(validate_tournament_name("  Friday Night  ").unwrap(), "Friday Night");
        assert_eq!(validate_tournament_name(""), Err(ValidationError::Empty { field: "tournament_name" }));
        assert_eq!(validate_tournament_name("   "), Err(ValidationError::Empty { field: "tournament_name" }));
        let name81 = "x".repeat(81);
        assert!(matches!(
            validate_tournament_name(&name81),
            Err(ValidationError::TooLong { field: "tournament_name", max: 80, actual: 81 }),
        ));
        assert!(validate_tournament_name(&"x".repeat(80)).is_ok());
        // Series tag: optional, empty -> None, 1..=32.
        assert_eq!(validate_series_tag(None).unwrap(), None);
        assert_eq!(validate_series_tag(Some("  ")).unwrap(), None);
        assert_eq!(validate_series_tag(Some("Dice Throne")).unwrap().as_deref(), Some("Dice Throne"));
        assert!(validate_series_tag(Some(&"s".repeat(32))).is_ok());
        assert!(validate_series_tag(Some(&"s".repeat(33))).is_err());
        // tables_count: optional, 1..=128.
        assert_eq!(validate_tables_count(None).unwrap(), None);
        assert_eq!(validate_tables_count(Some(1)).unwrap(), Some(1));
        assert_eq!(validate_tables_count(Some(128)).unwrap(), Some(128));
        assert!(matches!(
            validate_tables_count(Some(0)),
            Err(ValidationError::OutOfRange { field: "tables_count", min: 1, max: 128, actual: 0 }),
        ));
        assert!(validate_tables_count(Some(129)).is_err());
        // swiss_rounds: optional, 1..=16 (B13: 13..16 are legal).
        assert_eq!(validate_swiss_rounds(None).unwrap(), None);
        assert_eq!(validate_swiss_rounds(Some(1)).unwrap(), Some(1));
        assert_eq!(validate_swiss_rounds(Some(16)).unwrap(), Some(16));
        assert!(matches!(
            validate_swiss_rounds(Some(0)),
            Err(ValidationError::OutOfRange { field: "swiss_rounds", min: 1, max: 16, actual: 0 }),
        ));
        assert!(validate_swiss_rounds(Some(17)).is_err());
        // top_cut_size: 0 = none, 2/4/8 legal, everything else refused.
        assert_eq!(validate_top_cut_size(0).unwrap(), None);
        assert_eq!(validate_top_cut_size(2).unwrap(), Some(2));
        assert_eq!(validate_top_cut_size(4).unwrap(), Some(4));
        assert_eq!(validate_top_cut_size(8).unwrap(), Some(8));
        for bad in [1u32, 3, 5, 6, 7, 16, 32] {
            assert!(validate_top_cut_size(bad).is_err(), "top cut {bad} must be refused");
        }
        // Preset name and reason bounds.
        assert!(validate_preset_name(&"p".repeat(32)).is_ok());
        assert!(validate_preset_name(&"p".repeat(33)).is_err());
        assert!(validate_reason(&"r".repeat(200)).is_ok());
        assert!(validate_reason(&"r".repeat(201)).is_err());
        assert!(validate_reason("").is_err());
        // Strict lowercase UUIDv7.
        assert!(validate_uuid_v7("01900000-0000-7000-8000-000000000001").is_ok());
        assert!(validate_uuid_v7("01900000-0000-8000-8000-000000000001").is_err()); // version 8
        assert!(validate_uuid_v7("01900000-0000-7000-8000-000000000001").is_ok());
        assert!(validate_uuid_v7("01900000-0000-7000-8000-00000000000G").is_err()); // non-hex
        assert!(validate_uuid_v7("0190000000007000800000000000001").is_err()); // no hyphens
        assert!(validate_uuid_v7("01900000-0000-7000-8000-000000000001x").is_err()); // length
        assert!(validate_uuid_v7("01900000-0000-7000-8000-00000000000A").is_err()); // uppercase
    }
}
