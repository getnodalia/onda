// SPDX-License-Identifier: MIT OR Apache-2.0
//! The preferences, kept as JSON in the user's configuration folder.

use std::path::PathBuf;

use onda_media::write_atomic;
use serde_json::{Value, json};

use crate::i18n::Lang;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

pub(crate) const SCALES: [u16; 5] = [90, 100, 110, 125, 150];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Prefs {
    /// Percentage relative to the desktop. None follows the desktop unchanged.
    pub scale: Option<u16>,
    pub theme: Theme,
    /// `None` follows the system.
    pub language: Option<Lang>,
    /// Keep the desktop's own title bar instead of the NDL window controls (Linux).
    pub native_controls: bool,
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// Where Onda keeps its settings.
pub(crate) fn config_dir() -> PathBuf {
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        Some(home().join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    base.unwrap_or_else(|| home().join(".config")).join("onda")
}

/// Where autosaves of projects that have no file yet go.
pub(crate) fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    match base {
        Some(base) => base.join("onda"),
        None if cfg!(target_os = "linux") => home().join(".local/state/onda"),
        None => config_dir(),
    }
}

impl Prefs {
    fn from_json(value: &Value) -> Self {
        Self {
            scale: value
                .get("interface_scale")
                .and_then(Value::as_u64)
                .and_then(|n| u16::try_from(n).ok())
                .filter(|n| *n != 100 && SCALES.contains(n)),
            theme: match value.get("theme").and_then(Value::as_str) {
                Some("light") => Theme::Light,
                Some("dark") => Theme::Dark,
                _ => Theme::System,
            },
            language: match value.get("language").and_then(Value::as_str) {
                Some("en") => Some(Lang::En),
                Some("es") => Some(Lang::Es),
                _ => None,
            },
            native_controls: value
                .get("native_controls")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    fn to_json(self) -> Value {
        json!({
            "interface_scale": self.scale.unwrap_or(100),
            "theme": match self.theme {
                Theme::System => "system",
                Theme::Light => "light",
                Theme::Dark => "dark",
            },
            "language": self.language.map_or("system", Lang::id),
            "native_controls": self.native_controls,
        })
    }

    pub fn load() -> Self {
        let path = config_dir().join("prefs.json");
        let small = std::fs::metadata(&path).is_ok_and(|m| m.len() < 64 * 1024);
        small
            .then(|| std::fs::read_to_string(&path).ok())
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .map_or_else(Self::default, |v| Self::from_json(&v))
    }

    pub fn save(self) -> std::io::Result<()> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir)?;
        write_atomic(
            &dir.join("prefs.json"),
            self.to_json().to_string().as_bytes(),
        )
        .map_err(|e| std::io::Error::other(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::{Prefs, Theme};
    use crate::i18n::Lang;

    #[test]
    fn scale_is_optional_and_bounded() {
        for n in [0, 100, 144, 99999] {
            let value = serde_json::json!({"interface_scale": n});
            assert_eq!(Prefs::from_json(&value).scale, None);
        }
    }

    #[test]
    fn preferences_go_both_ways_and_junk_is_the_default() {
        let prefs = Prefs {
            scale: Some(125),
            theme: Theme::Dark,
            language: Some(Lang::Es),
            native_controls: true,
        };
        assert_eq!(Prefs::from_json(&prefs.to_json()), prefs);
        for junk in [r#"{"theme": 3, "language": null}"#, "[]", "{}"] {
            let value = serde_json::from_str(junk).unwrap();
            assert_eq!(Prefs::from_json(&value), Prefs::default());
        }
    }
}
