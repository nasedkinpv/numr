//! Cryptocurrencies configured on one engine.
//!
//! The built-in currency registry is immutable. An adapter that reads a
//! `[crypto]` config (or a web page) adds cryptocurrencies to its own
//! [`Engine`](crate::Engine) with [`Engine::register_crypto`](crate::Engine::register_crypto),
//! so independent engines never share state. The engine knows only the code and
//! the spellings; which provider prices it (for example a CoinGecko id) is the
//! adapter's business, see `FetchConfig::extra_coingecko_ids`.

use crate::catalog::{is_builtin_function, ANSWER_ALIASES, KEYWORDS, MATH_CONSTANTS};
use crate::types::currency::CryptoCode;
use crate::types::unit;
use crate::Currency;
use std::collections::HashMap;
use std::fmt;

/// Why a cryptocurrency could not be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryptoError {
    /// Not 2 to 12 ASCII letters or digits starting with a letter
    InvalidCode(String),
    /// The code already names a built-in or ISO currency, a unit, or a word of the language
    Taken(String),
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CryptoError::InvalidCode(code) => write!(
                f,
                "invalid crypto code {code:?}: use 2 to {} letters or digits, starting with a letter",
                CryptoCode::MAX_LEN
            ),
            CryptoError::Taken(code) => write!(f, "{code} already means something in numr"),
        }
    }
}

impl std::error::Error for CryptoError {}

/// Result of a successful registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredCrypto {
    pub currency: Currency,
    /// Aliases ignored because they already mean something else
    pub skipped_aliases: Vec<String>,
}

/// Spellings of the configured cryptocurrencies of one engine, lowercase.
#[derive(Debug, Clone, Default)]
pub(crate) struct CryptoNames {
    names: HashMap<String, Currency>,
}

impl CryptoNames {
    /// The configured cryptocurrency spelled `word`, in any case.
    pub(crate) fn get(&self, word: &str) -> Option<Currency> {
        self.names.get(&word.to_lowercase()).copied()
    }

    pub(crate) fn register(
        &mut self,
        code: &str,
        aliases: &[&str],
    ) -> Result<RegisteredCrypto, CryptoError> {
        let crypto_code =
            CryptoCode::new(code).ok_or_else(|| CryptoError::InvalidCode(code.to_string()))?;
        let currency = Currency::Configured(crypto_code);
        let code_word = crypto_code.as_str().to_lowercase();
        if self.names.get(&code_word).is_some_and(|c| *c != currency)
            || Currency::from_code(crypto_code.as_str()).is_some()
            || has_other_meaning(&code_word)
        {
            return Err(CryptoError::Taken(crypto_code.as_str().to_string()));
        }
        self.names.insert(code_word, currency);

        let mut skipped_aliases = Vec::new();
        for alias in aliases {
            let word = alias.trim().to_lowercase();
            let usable = !word.is_empty()
                && word.chars().all(|c| c.is_alphanumeric() || c == '_')
                && word.starts_with(char::is_alphabetic)
                && self.names.get(&word).is_none_or(|c| *c == currency)
                && !has_other_meaning(&word);
            if usable {
                self.names.insert(word, currency);
            } else {
                skipped_aliases.push(alias.to_string());
            }
        }
        Ok(RegisteredCrypto {
            currency,
            skipped_aliases,
        })
    }

    /// Every spelling, lowercase, for highlighting.
    pub(crate) fn words(&self) -> impl Iterator<Item = &str> {
        self.names.keys().map(String::as_str)
    }

    /// The registered currencies, each once.
    pub(crate) fn currencies(&self) -> Vec<Currency> {
        let mut currencies: Vec<Currency> = self.names.values().copied().collect();
        currencies.sort_by(|a, b| a.code().cmp(b.code()));
        currencies.dedup();
        currencies
    }
}

/// Whether a lowercase word already means something: a built-in currency
/// spelling, an ISO code, a unit, a function, a keyword, or a constant.
fn has_other_meaning(word: &str) -> bool {
    Currency::parse(word).is_some()
        || Currency::from_iso_code(&word.to_uppercase()).is_some()
        || unit::parse_unit(word).is_some()
        || is_builtin_function(word)
        || KEYWORDS.contains(&word)
        || MATH_CONSTANTS.contains(&word)
        || ANSWER_ALIASES.contains(&word)
}

/// One entry of the native `[crypto]` config: a CoinGecko id, or a table with
/// the id and extra aliases.
///
/// ```toml
/// [crypto]
/// HYPE = "hyperliquid"
/// XEQM = { id = "xeqm-labs", aliases = ["exiom"] }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum CryptoConfig {
    Id(String),
    Table {
        id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        aliases: Vec<String>,
    },
}

impl CryptoConfig {
    /// The CoinGecko id
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            CryptoConfig::Id(id) | CryptoConfig::Table { id, .. } => id.trim(),
        }
    }

    #[must_use]
    pub fn aliases(&self) -> &[String] {
        match self {
            CryptoConfig::Id(_) => &[],
            CryptoConfig::Table { aliases, .. } => aliases,
        }
    }
}

/// What registering a `[crypto]` config produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CryptoSetup {
    /// CoinGecko ids of the registered entries by code, for `FetchConfig::extra_coingecko_ids`
    pub coingecko_ids: std::collections::BTreeMap<String, String>,
    /// Entries and aliases that were skipped, ready to show
    pub warnings: Vec<String>,
}

/// Register the entries of a `[crypto]` config on `engine`, and return the
/// provider mapping the adapter passes to its rate fetcher.
pub fn apply_crypto_config<'a>(
    engine: &mut crate::Engine,
    entries: impl IntoIterator<Item = (&'a String, &'a CryptoConfig)>,
) -> CryptoSetup {
    let mut setup = CryptoSetup::default();
    for (code, entry) in entries {
        if entry.id().is_empty() {
            setup
                .warnings
                .push(format!("[crypto] {code}: missing CoinGecko id, skipped"));
            continue;
        }
        let aliases: Vec<&str> = entry.aliases().iter().map(String::as_str).collect();
        match engine.register_crypto(code, &aliases) {
            Ok(registered) => {
                setup.coingecko_ids.insert(
                    registered.currency.code().to_string(),
                    entry.id().to_string(),
                );
                for alias in registered.skipped_aliases {
                    setup.warnings.push(format!(
                        "[crypto] {code}: alias {alias:?} already means something, skipped"
                    ));
                }
            }
            Err(error) => setup
                .warnings
                .push(format!("[crypto] {code}: {error}, skipped")),
        }
    }
    setup
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use rust_decimal::Decimal;
    use std::collections::{BTreeMap, HashMap};

    fn rates(entries: &[(&str, i64)]) -> HashMap<String, Decimal> {
        entries
            .iter()
            .map(|(code, rate)| ((*code).to_string(), Decimal::from(*rate)))
            .collect()
    }

    #[test]
    fn configured_crypto_lives_on_one_engine() {
        let mut engine = Engine::new();
        let registered = engine.register_crypto("hype", &["hyperliquid"]).unwrap();
        assert_eq!(registered.currency.code(), "HYPE");
        engine.apply_raw_rates(&rates(&[("HYPE", 40)])).unwrap();
        assert_eq!(engine.eval("2 hype in usd").to_string(), "$80.00");
        assert_eq!(engine.eval("2 HYPE in usd").to_string(), "$80.00");
        assert_eq!(engine.eval("80 usd in hyperliquid").to_string(), "HYPE2.00");

        // Another engine knows nothing about it.
        let mut other = Engine::new();
        assert!(other.eval("2 hype in usd").is_error());
        assert!(other.apply_raw_rates(&rates(&[("HYPE", 40)])).is_err());
    }

    #[test]
    fn configured_crypto_needs_rates_like_built_in_crypto() {
        let mut engine = Engine::new();
        engine.register_crypto("HYPE", &[]).unwrap();
        for input in ["2 hype", "100 usd in hype"] {
            assert!(engine.line_rate_needs(input).crypto, "{input}");
        }
        engine.eval("hype = 3");
        assert!(!engine.line_rate_needs("2 hype").crypto);
    }

    #[test]
    fn a_cache_fetched_before_a_coin_was_configured_is_incomplete() {
        let path = std::env::temp_dir().join(format!("numr-new-coin-{}.json", std::process::id()));
        let mut configured = crate::cache::RateCache::new();
        let hype = Engine::new().register_crypto("HYPE", &[]).unwrap().currency;
        configured.add_configured_currency(hype);
        let table = rates(&[("EUR", 1), ("HYPE", 40)]);

        crate::cache::RateCache::new()
            .save_to_path(&path, &table)
            .unwrap();
        assert!(configured.load_from_path(&path).unwrap().is_none());

        // Fetched with the coin configured: complete, also for engines without it.
        configured.save_to_path(&path, &table).unwrap();
        assert!(configured.load_from_path(&path).unwrap().is_some());
        assert_eq!(
            configured.get_rate(hype, Currency::USD),
            Some(Decimal::from(40))
        );
        let mut plain = crate::cache::RateCache::new();
        assert!(plain.load_from_path(&path).unwrap().is_some());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn configured_crypto_never_changes_existing_meanings() {
        let mut engine = Engine::new();
        for taken in [
            "btc", "USD", "THB", "km", "cup", "sqrt", "pi", "in", "ans", "total",
        ] {
            assert!(
                matches!(
                    engine.register_crypto(taken, &[]),
                    Err(CryptoError::Taken(_))
                ),
                "{taken}"
            );
        }
        assert!(matches!(
            engine.register_crypto("1inch", &[]),
            Err(CryptoError::InvalidCode(_))
        ));
        let registered = engine
            .register_crypto("xeqm", &["exiom", "bitcoin", "m", ""])
            .unwrap();
        assert_eq!(registered.skipped_aliases, ["bitcoin", "m", ""]);

        // Variables shadow configured crypto.
        engine.apply_raw_rates(&rates(&[("XEQM", 2)])).unwrap();
        engine.eval("xeqm = 7");
        assert_eq!(engine.eval("2 xeqm").to_string(), "14");
        assert_eq!(engine.eval("1 exiom in usd").to_string(), "$2.00");
    }

    #[test]
    fn crypto_config_registers_entries_and_maps_provider_ids() {
        let entries = BTreeMap::from([
            (
                "HYPE".to_string(),
                CryptoConfig::Id("hyperliquid".to_string()),
            ),
            (
                "xeqm".to_string(),
                CryptoConfig::Table {
                    id: "xeqm-labs".to_string(),
                    aliases: vec!["exiom".to_string(), "km".to_string()],
                },
            ),
            ("BTC".to_string(), CryptoConfig::Id("bitcoin".to_string())),
            ("NOID".to_string(), CryptoConfig::Id(" ".to_string())),
        ]);
        let mut engine = Engine::new();
        let setup = apply_crypto_config(&mut engine, &entries);
        assert_eq!(
            setup.coingecko_ids,
            BTreeMap::from([
                ("HYPE".to_string(), "hyperliquid".to_string()),
                ("XEQM".to_string(), "xeqm-labs".to_string()),
            ])
        );
        assert_eq!(setup.warnings.len(), 3, "{:?}", setup.warnings);
        assert_eq!(engine.configured_crypto_words(), ["exiom", "hype", "xeqm"]);

        let json = r#"{"HYPE": "hyperliquid", "XEQM": {"id": "xeqm-labs", "aliases": ["exiom"]}}"#;
        let parsed: BTreeMap<String, CryptoConfig> = serde_json::from_str(json).unwrap();
        assert_eq!(parsed["XEQM"].aliases(), ["exiom"]);
        assert_eq!(parsed["HYPE"].id(), "hyperliquid");
    }
}
