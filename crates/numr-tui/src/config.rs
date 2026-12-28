//! Configuration file handling for numr TUI

use directories::ProjectDirs;
use numr_core::crypto::CryptoConfig;
use numr_core::{ApiConfig, DecimalPlaces};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use numr_core::persistence::atomic_write;

/// Main configuration struct
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub preferences: Preferences,
    pub files: FilesConfig,
    pub api: ApiConfig,
    /// Extra cryptocurrencies priced by CoinGecko: code -> id, or a table with id and aliases
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub crypto: BTreeMap<String, CryptoConfig>,
    /// The file exists but could not be read: these are defaults and must not replace it.
    #[serde(skip)]
    unreadable: bool,
}

/// Keybinding mode for the editor
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeybindingMode {
    #[default]
    Vim,
    Standard,
}

/// User preferences
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub keybinding_mode: KeybindingMode,
    /// Maximum decimal places for displayed results; omitted preserves legacy formatting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<DecimalPlaces>,
    pub wrap_mode: bool,
    pub show_line_numbers: bool,
    pub show_header: bool,
    /// On a wide terminal, center the interface in a column instead of filling the width.
    pub centered: bool,
    pub debug_mode: bool,
    /// Save a modified document on quit instead of asking for confirmation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub autosave_on_quit: bool,
    /// Delete documents from the documents popup without asking first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete_without_confirmation: bool,
    /// Open a saved document on an empty line after its last calculation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_at_end: bool,
    /// Two characters that, typed quickly one after the other, leave Vim Insert mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insert_escape: Option<EscapePair>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EscapePair(pub char, pub char);

impl TryFrom<String> for EscapePair {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let mut chars = value.chars();
        match (chars.next(), chars.next(), chars.next()) {
            (Some(first), Some(second), None) => Ok(Self(first, second)),
            _ => Err("insert_escape must be two characters, such as \"jk\""),
        }
    }
}

impl From<EscapePair> for String {
    fn from(EscapePair(first, second): EscapePair) -> Self {
        [first, second].iter().collect()
    }
}

/// File path configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FilesConfig {
    /// Override default .numr file location
    pub default_path: Option<String>,
}

impl Config {
    /// Get the config file path
    pub fn path() -> Option<PathBuf> {
        // Tests toggle preferences, which saves them: never into the developer's own config.
        if cfg!(test) {
            return None;
        }
        ProjectDirs::from("", "", "numr").map(|dirs| dirs.config_dir().join("config.toml"))
    }

    /// Load config from file, or return defaults if not found.
    /// Returns (Config, Option<warning_message>).
    /// Warning is set if config file exists but has read/parse errors.
    pub fn load() -> (Self, Option<String>) {
        match Self::path() {
            Some(path) => Self::load_from(&path),
            None => (Self::default(), None),
        }
    }

    fn load_from(path: &Path) -> (Self, Option<String>) {
        let unreadable = Self {
            unreadable: true,
            ..Self::default()
        };
        let content = match fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return (Self::default(), None); // File doesn't exist - normal case
            }
            Err(e) => {
                let warning = format!("Could not read config: {e}");
                return (unreadable, Some(warning));
            }
        };

        match toml::from_str(&content) {
            Ok(config) => (config, None),
            Err(e) => {
                let warning = format!("Config parse error, using defaults: {e}");
                (unreadable, Some(warning))
            }
        }
    }

    /// Save config to file
    pub fn save(&self) -> io::Result<()> {
        let path = Self::path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Could not determine config directory",
            )
        })?;

        self.save_to(&path)
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        if self.unreadable {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not saved, fix config.toml first",
            ));
        }
        let content = toml::to_string_pretty(self).map_err(io::Error::other)?;
        atomic_write(path, content.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use numr_core::{ApiKeys, FetchConfig, DEFAULT_CRYPTO_RATES_URL, DEFAULT_FIAT_RATES_URL};

    #[test]
    fn decimal_preference_is_optional_validated_and_preserved() {
        for value in [0, 4, 28] {
            let config: Config =
                toml::from_str(&format!("[preferences]\ndecimals = {value}")).unwrap();
            assert_eq!(
                config.preferences.decimals,
                Some(DecimalPlaces::new(value).unwrap())
            );
            let saved = toml::to_string(&config).unwrap();
            let restored: Config = toml::from_str(&saved).unwrap();
            assert_eq!(
                restored.preferences.decimals,
                Some(DecimalPlaces::new(value).unwrap())
            );
        }
        assert_eq!(Config::default().preferences.decimals, None);
        assert!(!toml::to_string(&Config::default())
            .unwrap()
            .contains("decimals"));
        for value in ["-1", "29", "1.5", "\"4\""] {
            assert!(
                toml::from_str::<Config>(&format!("[preferences]\ndecimals = {value}")).is_err()
            );
        }
    }

    #[test]
    fn insert_escape_is_exactly_two_characters() {
        let parse = |value: &str| {
            toml::from_str::<Config>(&format!("[preferences]\ninsert_escape = \"{value}\""))
                .map(|config| config.preferences.insert_escape)
        };
        assert_eq!(parse("оа").unwrap(), Some(EscapePair('о', 'а')));
        for value in ["", "j", "jkl"] {
            assert!(parse(value).is_err(), "{value:?}");
        }
    }

    #[test]
    fn test_serialization_roundtrip() {
        let config = Config {
            preferences: Preferences {
                keybinding_mode: KeybindingMode::Standard,
                wrap_mode: true,
                show_line_numbers: true,
                show_header: true,
                centered: true,
                debug_mode: true,
                decimals: Some(DecimalPlaces::new(4).unwrap()),
                autosave_on_quit: true,
                delete_without_confirmation: true,
                open_at_end: true,
                insert_escape: Some(EscapePair('j', 'k')),
            },
            files: FilesConfig {
                default_path: Some("~/custom/path.numr".to_string()),
            },
            api: ApiConfig {
                fiat_rates_url: "https://example.com/fiat".to_string(),
                fiat_rates_fallback_url: Some("https://example.com/fiat-fallback".to_string()),
                crypto_rates_url: "https://example.com/crypto".to_string(),
                keys: ApiKeys {
                    coingecko_api_key: Some("test-key".to_string()),
                },
            },
            crypto: BTreeMap::from([
                (
                    "HYPE".to_string(),
                    CryptoConfig::Id("hyperliquid".to_string()),
                ),
                (
                    "XEQM".to_string(),
                    CryptoConfig::Table {
                        id: "xeqm-labs".to_string(),
                        aliases: vec!["exiom".to_string()],
                    },
                ),
            ]),
            unreadable: false,
        };

        let toml_str = toml::to_string_pretty(&config).unwrap();
        assert!(toml_str.contains("[crypto]"), "{toml_str}");
        let parsed: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(config, parsed);
    }

    #[test]
    fn test_partial_config_loading() {
        // Only preferences section - files and api should get defaults
        let toml_str = r#"
[preferences]
keybinding_mode = "standard"
wrap_mode = true
"#;
        let config: Config = toml::from_str(toml_str).unwrap();

        assert_eq!(config.preferences.keybinding_mode, KeybindingMode::Standard);
        assert!(config.preferences.wrap_mode);
        // Other preferences should be defaults
        assert!(!config.preferences.show_line_numbers);
        assert!(!config.preferences.show_header);
        assert!(!config.preferences.centered);
        assert!(!config.preferences.debug_mode);
        // Files should be default
        assert!(config.files.default_path.is_none());
        // Api should be default
        assert_eq!(config.api.fiat_rates_url, DEFAULT_FIAT_RATES_URL);
    }

    #[test]
    fn test_empty_config_uses_defaults() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn test_default_values() {
        let config = Config::default();

        // Preferences defaults
        assert_eq!(config.preferences.keybinding_mode, KeybindingMode::Vim);
        assert!(!config.preferences.wrap_mode);
        assert!(!config.preferences.show_line_numbers);
        assert!(!config.preferences.show_header);
        assert!(!config.preferences.centered);
        assert!(!config.preferences.debug_mode);
        assert!(!config.preferences.autosave_on_quit);
        assert!(!config.preferences.open_at_end);

        // Files defaults
        assert!(config.files.default_path.is_none());

        // Api defaults
        assert_eq!(config.api.fiat_rates_url, DEFAULT_FIAT_RATES_URL);
        assert!(config.api.fiat_rates_fallback_url.is_none());
        assert_eq!(config.api.crypto_rates_url, DEFAULT_CRYPTO_RATES_URL);
        assert!(config.api.keys.coingecko_api_key.is_none());
    }

    #[test]
    fn test_api_config_converts_to_core_fetch_config() {
        let api = ApiConfig {
            fiat_rates_url: "https://example.com/fiat".to_string(),
            fiat_rates_fallback_url: None,
            crypto_rates_url: "https://pro-api.coingecko.com/api/v3/simple/price".to_string(),
            keys: ApiKeys {
                coingecko_api_key: Some("test-key".to_string()),
            },
        };

        let fetch: FetchConfig = api.into();
        assert_eq!(fetch.fiat_rates_url, "https://example.com/fiat");
        assert!(fetch.fiat_rates_fallback_url.is_none());
        assert_eq!(
            fetch.crypto_rates_url,
            "https://pro-api.coingecko.com/api/v3/simple/price"
        );
        assert_eq!(fetch.coingecko_api_key.as_deref(), Some("test-key"));
    }

    #[test]
    fn fiat_fallback_is_off_by_default_and_not_written_to_config() {
        let config = Config::default();
        assert!(config.api.fiat_rates_fallback_url.is_none());
        let fetch: FetchConfig = config.api.clone().into();
        assert!(fetch.fiat_rates_fallback_url.is_none());

        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(!saved.contains("fiat_rates_fallback_url"), "{saved}");

        // A config written before this setting existed stays fallback-free.
        let parsed: Config =
            toml::from_str("[api]\nfiat_rates_url = \"https://example.com/fiat\"\n").unwrap();
        assert!(parsed.api.fiat_rates_fallback_url.is_none());
    }

    #[test]
    fn fiat_fallback_is_enabled_only_by_an_explicit_url() {
        let parsed: Config = toml::from_str(
            "[api]\nfiat_rates_fallback_url = \"https://example.com/fiat-fallback\"\n",
        )
        .unwrap();
        let fetch: FetchConfig = parsed.api.clone().into();
        assert_eq!(
            fetch.fiat_rates_fallback_url.as_deref(),
            Some("https://example.com/fiat-fallback")
        );
        let saved = toml::to_string_pretty(&parsed).unwrap();
        assert!(saved.contains("fiat_rates_fallback_url = \"https://example.com/fiat-fallback\""));

        // Empty or blank values disable it rather than producing a bogus request.
        for value in ["\"\"", "\"   \""] {
            let parsed: Config =
                toml::from_str(&format!("[api]\nfiat_rates_fallback_url = {value}\n")).unwrap();
            let fetch: FetchConfig = parsed.api.into();
            assert!(fetch.fiat_rates_fallback_url.is_none(), "{value}");
        }
    }

    #[test]
    fn blank_api_settings_mean_not_set() {
        let parsed: Config = toml::from_str(
            "[api]\nfiat_rates_url = \"\"\ncrypto_rates_url = \" \"\n[api.keys]\ncoingecko_api_key = \"\"\n",
        )
        .unwrap();
        assert_eq!(FetchConfig::from(parsed.api), FetchConfig::default());
    }

    #[test]
    fn test_keybinding_mode_serialization() {
        // Test via Preferences struct (TOML requires struct wrapper)
        let prefs_vim = Preferences {
            keybinding_mode: KeybindingMode::Vim,
            ..Default::default()
        };
        let toml_str = toml::to_string(&prefs_vim).unwrap();
        assert!(toml_str.contains("keybinding_mode = \"vim\""));

        let prefs_standard = Preferences {
            keybinding_mode: KeybindingMode::Standard,
            ..Default::default()
        };
        let toml_str = toml::to_string(&prefs_standard).unwrap();
        assert!(toml_str.contains("keybinding_mode = \"standard\""));

        // Parse back
        let parsed: Preferences = toml::from_str("keybinding_mode = \"vim\"").unwrap();
        assert_eq!(parsed.keybinding_mode, KeybindingMode::Vim);

        let parsed: Preferences = toml::from_str("keybinding_mode = \"standard\"").unwrap();
        assert_eq!(parsed.keybinding_mode, KeybindingMode::Standard);
    }

    #[test]
    fn test_unknown_keybinding_mode_fails() {
        // Unknown mode should fail to parse (type safety)
        let result: Result<Preferences, _> = toml::from_str("keybinding_mode = \"emacs\"");
        assert!(result.is_err());
    }

    #[test]
    fn a_config_that_cannot_be_read_is_never_overwritten() {
        let path = std::env::temp_dir().join(format!("numr-config-{}.toml", std::process::id()));
        for broken in ["[preferences]\ndecimals = 99 # mine\n", "[[["] {
            fs::write(&path, broken).unwrap();
            let (config, warning) = Config::load_from(&path);
            assert!(warning.is_some());
            assert!(config.save_to(&path).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), broken);
        }
        fs::write(&path, "[preferences]\nwrap_mode = true\n").unwrap();
        let (config, warning) = Config::load_from(&path);
        assert!(warning.is_none() && config.save_to(&path).is_ok());
        fs::remove_file(&path).unwrap();
        assert!(
            Config::load_from(&path).0.save_to(&path).is_ok(),
            "new file"
        );
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn test_malformed_toml_returns_error() {
        let bad_toml = "this is not valid toml [[[";
        let result: Result<Config, _> = toml::from_str(bad_toml);
        assert!(result.is_err());
    }
}
