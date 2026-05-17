// Locale handling for SFSpeechRecognizer.
// macOS downloads on-device speech models lazily; we check availability and
// fall back through a per-locale chain if the requested locale isn't ready.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Locale {
    EsAR,
    EsES,
    EnUS,
}

impl Locale {
    pub fn identifier(&self) -> &'static str {
        match self {
            Locale::EsAR => "es-AR",
            Locale::EsES => "es-ES",
            Locale::EnUS => "en-US",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "es-ar" | "es_ar" => Some(Locale::EsAR),
            "es-es" | "es_es" => Some(Locale::EsES),
            "en-us" | "en_us" => Some(Locale::EnUS),
            _ => None,
        }
    }

    pub fn fallback_chain(&self) -> Vec<Locale> {
        match self {
            Locale::EsAR => vec![Locale::EsAR, Locale::EsES, Locale::EnUS],
            Locale::EsES => vec![Locale::EsES, Locale::EsAR, Locale::EnUS],
            Locale::EnUS => vec![Locale::EnUS, Locale::EsES, Locale::EsAR],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalePrefs {
    pub me: Locale,
    pub them: Locale,
}

impl Default for LocalePrefs {
    fn default() -> Self {
        Self {
            me: Locale::EsAR,
            them: Locale::EnUS,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocaleStatus {
    pub locale: String,
    pub available: bool,
    #[serde(rename = "fell_back_to")]
    pub fell_back_to: Option<String>,
}
