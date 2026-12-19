//! Appearance-mode persistence for the CPUI shell (issue #1097).
//!
//! Mirrors `crates/herdr-ui/src/chrome/palette.rs`'s `AppearanceMode`
//! and the `src/lib/prefs/theme.ts` storage contract: the persisted
//! value is the plain string `"system" | "light" | "dark" | "ghostty"`
//! under `herdr-t3:appearance`, and unknown/absent values fall back to
//! `System`. The terminal host consumes the mode each frame; the shell
//! reads it from the shared [`LocalStorage`] so settings writes apply
//! live (the `toast_position` pattern).

use crate::local_storage::LocalStorage;

/// `STORAGE_KEY` in `src/lib/prefs/theme.ts`.
pub const APPEARANCE_KEY: &str = "herdr-t3:appearance";

/// Appearance override — the `setAppearanceMode` quartet. `Ghostty`
/// syncs terminal colors from the user's Ghostty configuration
/// (issue #807 upstream); it falls back to the system-resolved theme
/// while no Ghostty palette resolves, exactly like `isGhosttyActive()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
    /// `"ghostty"` — terminal palette, cursor and window background
    /// follow the resolved Ghostty config.
    Ghostty,
}

impl AppearanceMode {
    /// The `localStorage`/persisted spelling (`theme.ts`
    /// `AppearanceMode` values).
    pub fn as_storage(self) -> &'static str {
        match self {
            AppearanceMode::System => "system",
            AppearanceMode::Light => "light",
            AppearanceMode::Dark => "dark",
            AppearanceMode::Ghostty => "ghostty",
        }
    }

    /// Parse a persisted appearance value; unknown spellings return
    /// `None` — the caller falls back to `System`, the same fallback
    /// an absent value gets.
    pub fn from_storage(value: &str) -> Option<AppearanceMode> {
        match value {
            "system" => Some(AppearanceMode::System),
            "light" => Some(AppearanceMode::Light),
            "dark" => Some(AppearanceMode::Dark),
            "ghostty" => Some(AppearanceMode::Ghostty),
            _ => None,
        }
    }
}

/// Read the persisted appearance mode. The TS writer stores a plain
/// string (`localStorage.setItem(KEY, next)`); this store keeps JSON
/// values, so accept a JSON string and tolerate anything else by
/// falling back to `System`.
pub fn mode_from_storage(storage: &LocalStorage) -> AppearanceMode {
    storage
        .get_json(APPEARANCE_KEY)
        .and_then(|v| v.as_str().map(str::to_string))
        .and_then(|s| AppearanceMode::from_storage(&s))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn from_storage_accepts_the_four_spellings() {
        assert_eq!(
            AppearanceMode::from_storage("system"),
            Some(AppearanceMode::System)
        );
        assert_eq!(
            AppearanceMode::from_storage("light"),
            Some(AppearanceMode::Light)
        );
        assert_eq!(
            AppearanceMode::from_storage("dark"),
            Some(AppearanceMode::Dark)
        );
        assert_eq!(
            AppearanceMode::from_storage("ghostty"),
            Some(AppearanceMode::Ghostty)
        );
        assert_eq!(AppearanceMode::from_storage("sepia"), None);
        assert_eq!(AppearanceMode::from_storage(""), None);
        assert_eq!(AppearanceMode::from_storage("Ghostty"), None);
    }

    #[test]
    fn as_storage_roundtrips() {
        for mode in [
            AppearanceMode::System,
            AppearanceMode::Light,
            AppearanceMode::Dark,
            AppearanceMode::Ghostty,
        ] {
            assert_eq!(AppearanceMode::from_storage(mode.as_storage()), Some(mode));
        }
    }

    #[test]
    fn mode_from_storage_defaults_and_reads_json_string() {
        let mut s = LocalStorage::in_memory();
        assert_eq!(mode_from_storage(&s), AppearanceMode::System);
        s.set_json(APPEARANCE_KEY, json!("ghostty"));
        assert_eq!(mode_from_storage(&s), AppearanceMode::Ghostty);
        s.set_json(APPEARANCE_KEY, json!("nonsense"));
        assert_eq!(mode_from_storage(&s), AppearanceMode::System);
        // A non-string JSON value also falls back.
        s.set_json(APPEARANCE_KEY, json!(42));
        assert_eq!(mode_from_storage(&s), AppearanceMode::System);
    }
}
