// SPDX-License-Identifier: MIT OR Apache-2.0
//! English is the source; Spanish is complete. A test fails if a string is missing.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    Es,
}

impl Lang {
    /// Finder and the Windows shell need not set LANG. Ask the platform for
    /// its preferred UI languages, in order, only when no override is set.
    pub fn system() -> Self {
        Self::preferred(sys_locale::get_locales())
    }

    fn preferred(locales: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        for locale in locales {
            let code = locale.as_ref().trim();
            let base = code.split(['-', '_', '.', '@']).next().unwrap_or_default();
            if base.eq_ignore_ascii_case("es") {
                return Self::Es;
            }
            if base.eq_ignore_ascii_case("en") {
                return Self::En;
            }
        }
        Self::default()
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }

    pub fn tr(self, english: &'static str) -> &'static str {
        match self {
            Self::En => english,
            Self::Es => SPANISH
                .binary_search_by_key(&english, |p| p.0)
                .ok()
                .and_then(|i| SPANISH.get(i))
                .map_or(english, |p| p.1),
        }
    }
}

include!("spanish.rs");

#[cfg(test)]
mod tests {
    use super::{Lang, SPANISH};

    #[test]
    fn follows_the_first_supported_system_language() {
        for code in ["es", "es-ES", "ES-419", "es_MX.UTF-8", " es_ES@euro "] {
            assert_eq!(Lang::preferred([code, "en"]), Lang::Es);
        }
        assert_eq!(Lang::preferred(["ca-ES", "es-ES", "en"]), Lang::Es);
        assert_eq!(Lang::preferred(["en-GB", "es"]), Lang::En);
        assert_eq!(Lang::preferred(["", "est", "C.UTF-8", "fr"]), Lang::En);
        assert_eq!(Lang::preferred(std::iter::empty::<&str>()), Lang::En);
    }

    /// Every literal given to `tr` in this crate.
    fn literals() -> Vec<String> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with("spanish.rs") || path.ends_with("i18n.rs") {
                continue;
            }
            let text = std::fs::read_to_string(path).unwrap();
            for part in text.split(".tr(").skip(1) {
                let Some(rest) = part.trim_start().strip_prefix('"') else {
                    continue;
                };
                let end = rest.find('"').unwrap();
                out.push(rest[..end].to_owned());
            }
        }
        out
    }

    #[test]
    fn spanish_is_complete_and_sorted() {
        assert!(SPANISH.windows(2).all(|w| w[0].0 < w[1].0));
        let found = literals();
        assert!(found.len() > 100, "the scan found only {}", found.len());
        let missing: Vec<&String> = found
            .iter()
            .filter(|s| !SPANISH.iter().any(|p| p.0 == s.as_str()))
            .collect();
        assert!(missing.is_empty(), "no Spanish for {missing:?}");
        assert_eq!(Lang::Es.tr("Save"), "Guardar");
    }

    #[test]
    fn every_parameter_has_a_translated_name() {
        use onda_dsp::EffectKind;
        use onda_engine::instrument_params;
        use onda_project::InstrumentKind;

        let effects = EffectKind::ALL.iter().flat_map(|k| k.params());
        let instruments = [
            InstrumentKind::Synth,
            InstrumentKind::Sampler,
            InstrumentKind::Drums,
            InstrumentKind::Fm,
        ]
        .into_iter()
        .flat_map(|k| instrument_params(k));
        for info in effects.chain(instruments) {
            let name = crate::inspector::param_name(Lang::En, info.id, "");
            assert!(!name.is_empty(), "no name for {}", info.id);
        }
    }
}
