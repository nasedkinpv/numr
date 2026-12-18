//! Currency definitions and handling
//!
//! # Registry
//!
//! The registry has three parts, in this order:
//!
//! 1. Built-in currencies (`CURRENCIES`), with symbols and lowercase aliases.
//! 2. ISO 4217 fiat codes without a built-in entry (`ISO_FIAT_CODES`),
//!    recognized only in uppercase.
//! 3. Cryptocurrencies registered at runtime from user configuration
//!    ([`Currency::register_crypto`]), priced through their CoinGecko id.
//!
//! # Adding a built-in currency
//!
//! 1. Add its name to `builtin_currencies!` (same position as in `CURRENCIES`)
//! 2. Add entry to `CURRENCIES` array with all metadata
//! 3. If it has a single-char Unicode symbol, add to `grammar.pest` currency_symbol rule
//!
//! Parsing, display, highlighting, and exchange rate fetching pick up every
//! currency from the registry.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::sync::{LazyLock, RwLock};

/// Currency metadata - single source of truth for each currency
pub struct CurrencyDef {
    /// The currency enum variant
    pub currency: Currency,
    /// Display symbol (e.g., "$", "€")
    pub symbol: &'static str,
    /// ISO 4217 code (e.g., "USD", "EUR")
    pub code: &'static str,
    /// All accepted aliases for parsing (lowercase)
    pub aliases: &'static [&'static str],
    /// Whether symbol appears after the number (e.g., "100₽" vs "$100")
    pub symbol_after: bool,
    /// Number of decimal places used when displaying values in this currency
    pub display_precision: u32,
    /// Whether this is a cryptocurrency (affects exchange rate handling)
    pub is_crypto: bool,
    /// CoinGecko API ID for fetching prices (crypto only)
    pub coingecko_id: Option<&'static str>,
}

const FIAT_DISPLAY_PRECISION: u32 = 2;
const CRYPTO_DISPLAY_PRECISION: u32 = 8;
const STABLECOIN_DISPLAY_PRECISION: u32 = 2;

/// Built-in currencies with symbols and aliases.
/// To add one: add its name to `builtin_currencies!` and an entry here.
pub static CURRENCIES: &[CurrencyDef] = &[
    // === Fiat Currencies ===
    CurrencyDef {
        currency: Currency::USD,
        symbol: "$",
        code: "USD",
        aliases: &["$", "usd", "dollars"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::EUR,
        symbol: "€",
        code: "EUR",
        aliases: &["€", "eur", "euros"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::GBP,
        symbol: "£",
        code: "GBP",
        aliases: &["£", "gbp", "pounds"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::JPY,
        symbol: "¥",
        code: "JPY",
        aliases: &["¥", "jpy", "yen"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::CHF,
        symbol: "CHF",
        code: "CHF",
        aliases: &["chf", "francs"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::CNY,
        symbol: "¥",
        code: "CNY",
        aliases: &["cny", "rmb", "yuan"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::CAD,
        symbol: "C$",
        code: "CAD",
        aliases: &["cad"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::AUD,
        symbol: "A$",
        code: "AUD",
        aliases: &["aud"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::INR,
        symbol: "₹",
        code: "INR",
        aliases: &["₹", "inr", "rupees"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::KRW,
        symbol: "₩",
        code: "KRW",
        aliases: &["₩", "krw", "won"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::RUB,
        symbol: "₽",
        code: "RUB",
        aliases: &["₽", "rub", "rubles"],
        symbol_after: true,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::ILS,
        symbol: "₪",
        code: "ILS",
        aliases: &["₪", "ils", "shekels"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::PLN,
        symbol: "zł",
        code: "PLN",
        aliases: &["zł", "pln", "zloty"],
        symbol_after: true,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::UAH,
        symbol: "₴",
        code: "UAH",
        aliases: &["₴", "uah", "hryvnia"],
        symbol_after: false,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    CurrencyDef {
        currency: Currency::KZT,
        symbol: "₸",
        code: "KZT",
        aliases: &["₸", "kzt", "tenge"],
        symbol_after: true,
        display_precision: FIAT_DISPLAY_PRECISION,
        is_crypto: false,
        coingecko_id: None,
    },
    // === Cryptocurrencies ===
    CurrencyDef {
        currency: Currency::BTC,
        symbol: "₿",
        code: "BTC",
        aliases: &["₿", "btc", "bitcoin"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("bitcoin"),
    },
    CurrencyDef {
        currency: Currency::ETH,
        symbol: "Ξ",
        code: "ETH",
        aliases: &["Ξ", "eth", "ethereum", "ether"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("ethereum"),
    },
    CurrencyDef {
        currency: Currency::SOL,
        symbol: "◎",
        code: "SOL",
        aliases: &["◎", "sol", "solana"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("solana"),
    },
    CurrencyDef {
        currency: Currency::USDT,
        symbol: "₮",
        code: "USDT",
        aliases: &["₮", "usdt", "tether"],
        symbol_after: false,
        display_precision: STABLECOIN_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("tether"),
    },
    CurrencyDef {
        currency: Currency::USDC,
        symbol: "USDC",
        code: "USDC",
        aliases: &["usdc"],
        symbol_after: false,
        display_precision: STABLECOIN_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("usd-coin"),
    },
    CurrencyDef {
        currency: Currency::BNB,
        symbol: "BNB",
        code: "BNB",
        aliases: &["bnb", "binance"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("binancecoin"),
    },
    CurrencyDef {
        currency: Currency::XRP,
        symbol: "XRP",
        code: "XRP",
        aliases: &["xrp", "ripple"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("ripple"),
    },
    CurrencyDef {
        currency: Currency::ADA,
        symbol: "₳",
        code: "ADA",
        aliases: &["₳", "ada", "cardano"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("cardano"),
    },
    CurrencyDef {
        currency: Currency::DOGE,
        symbol: "Ð",
        code: "DOGE",
        aliases: &["Ð", "doge", "dogecoin"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("dogecoin"),
    },
    CurrencyDef {
        currency: Currency::DOT,
        symbol: "DOT",
        code: "DOT",
        aliases: &["dot", "polkadot"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("polkadot"),
    },
    CurrencyDef {
        currency: Currency::LTC,
        symbol: "Ł",
        code: "LTC",
        aliases: &["Ł", "ltc", "litecoin"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("litecoin"),
    },
    CurrencyDef {
        currency: Currency::LINK,
        symbol: "LINK",
        code: "LINK",
        aliases: &["link", "chainlink"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("chainlink"),
    },
    CurrencyDef {
        currency: Currency::AVAX,
        symbol: "AVAX",
        code: "AVAX",
        aliases: &["avax", "avalanche"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("avalanche-2"),
    },
    CurrencyDef {
        currency: Currency::MATIC,
        symbol: "MATIC",
        code: "MATIC",
        aliases: &["matic", "polygon"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("polygon-ecosystem-token"),
    },
    CurrencyDef {
        currency: Currency::TON,
        symbol: "TON",
        code: "TON",
        aliases: &["ton", "toncoin"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("the-open-network"),
    },
];

/// ISO 4217 codes with live fiat rates that have no built-in definition.
///
/// They are recognized only when written in uppercase (`100 THB`), so a code
/// that is also a word or a unit (`CUP` and the `cup` volume unit, `ALL`,
/// `TOP`, `TRY`) never changes the meaning of existing lowercase input.
pub const ISO_FIAT_CODES: &[&str] = &[
    "AED", "AFN", "ALL", "AMD", "AOA", "ARS", "AWG", "AZN", "BAM", "BBD", "BDT", "BGN", "BHD",
    "BIF", "BMD", "BND", "BOB", "BRL", "BSD", "BTN", "BWP", "BYN", "BZD", "CDF", "CLP", "COP",
    "CRC", "CUP", "CVE", "CZK", "DJF", "DKK", "DOP", "DZD", "EGP", "ERN", "ETB", "FJD", "FKP",
    "GEL", "GHS", "GIP", "GMD", "GNF", "GTQ", "GYD", "HKD", "HNL", "HTG", "HUF", "IDR", "IQD",
    "IRR", "ISK", "JMD", "JOD", "KES", "KGS", "KHR", "KMF", "KWD", "KYD", "LAK", "LBP", "LKR",
    "LRD", "LSL", "LYD", "MAD", "MDL", "MGA", "MKD", "MMK", "MNT", "MOP", "MRU", "MUR", "MVR",
    "MWK", "MXN", "MYR", "MZN", "NAD", "NGN", "NIO", "NOK", "NPR", "NZD", "OMR", "PAB", "PEN",
    "PGK", "PHP", "PKR", "PYG", "QAR", "RON", "RSD", "RWF", "SAR", "SBD", "SCR", "SDG", "SEK",
    "SGD", "SHP", "SLE", "SOS", "SRD", "SSP", "STN", "SYP", "SZL", "THB", "TJS", "TMT", "TND",
    "TOP", "TRY", "TTD", "TWD", "TZS", "UGX", "UYU", "UZS", "VES", "VND", "VUV", "WST", "XAF",
    "XCD", "XCG", "XDR", "XOF", "XPF", "YER", "ZAR", "ZMW", "ZWG",
];

/// A supported currency: a built-in one, an ISO 4217 fiat code, or a
/// cryptocurrency registered at runtime with [`Currency::register_crypto`].
///
/// Built-in currencies are available as constants (`Currency::USD`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Currency(u16);

macro_rules! builtin_currencies {
    ($($name:ident),* $(,)?) => {
        builtin_currencies!(@consts 0u16; $($name,)*);
        const _: () = assert!(
            [$(stringify!($name)),*].len() == CURRENCIES.len(),
            "builtin_currencies! and CURRENCIES must list the same currencies"
        );
    };
    (@consts $index:expr; $name:ident, $($rest:ident,)*) => {
        impl Currency {
            pub const $name: Currency = Currency($index);
        }
        builtin_currencies!(@consts $index + 1u16; $($rest,)*);
    };
    (@consts $index:expr;) => {};
}

// Same order as `CURRENCIES`; a test checks it.
builtin_currencies!(
    USD, EUR, GBP, JPY, CHF, CNY, CAD, AUD, INR, KRW, RUB, ILS, PLN, UAH, KZT, BTC, ETH, SOL, USDT,
    USDC, BNB, XRP, ADA, DOGE, DOT, LTC, LINK, AVAX, MATIC, TON,
);

/// Why a cryptocurrency could not be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurrencyError {
    /// The code is not 2–10 ASCII letters or digits starting with a letter
    InvalidCode(String),
    /// The CoinGecko id is empty or contains characters other than `a-z0-9-`
    InvalidCoingeckoId(String),
    /// The code already names another currency
    CodeInUse(String),
    /// The registry is full
    TooMany,
}

impl fmt::Display for CurrencyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCode(code) => write!(
                f,
                "invalid currency code \"{code}\": use 2-10 letters or digits, starting with a letter"
            ),
            Self::InvalidCoingeckoId(id) => write!(f, "invalid CoinGecko id \"{id}\""),
            Self::CodeInUse(code) => write!(f, "currency code {code} is already in use"),
            Self::TooMany => write!(f, "too many currencies"),
        }
    }
}

impl std::error::Error for CurrencyError {}

/// Outcome of a successful registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    pub currency: Currency,
    /// Lowercase spellings left out because they already mean something else
    /// (a unit, keyword, function, constant or another currency). The
    /// uppercase code always works.
    pub skipped_words: Vec<String>,
}

struct Registry {
    defs: Vec<&'static CurrencyDef>,
    /// Exact spellings: symbols and uppercase codes
    exact: HashMap<&'static str, Currency>,
    /// Lowercase spellings matched case-insensitively
    folded: HashMap<String, Currency>,
}

impl Registry {
    fn new() -> Self {
        let mut registry = Self {
            defs: Vec::new(),
            exact: HashMap::new(),
            folded: HashMap::new(),
        };
        for def in CURRENCIES {
            let currency = registry.push(def);
            registry.exact.entry(def.symbol).or_insert(currency);
            registry.exact.entry(def.code).or_insert(currency);
            registry
                .folded
                .entry(def.code.to_lowercase())
                .or_insert(currency);
            for alias in def.aliases {
                registry.exact.entry(alias).or_insert(currency);
                registry
                    .folded
                    .entry(alias.to_lowercase())
                    .or_insert(currency);
            }
        }
        for code in ISO_FIAT_CODES {
            if registry.exact.contains_key(code) {
                continue;
            }
            let def: &'static CurrencyDef = Box::leak(Box::new(CurrencyDef {
                currency: Currency(registry.defs.len() as u16),
                symbol: code,
                code,
                aliases: &[],
                symbol_after: false,
                display_precision: FIAT_DISPLAY_PRECISION,
                is_crypto: false,
                coingecko_id: None,
            }));
            let currency = registry.push(def);
            registry.exact.insert(code, currency);
        }
        registry
    }

    fn push(&mut self, def: &'static CurrencyDef) -> Currency {
        let currency = Currency(self.defs.len() as u16);
        debug_assert_eq!(def.currency, currency);
        self.defs.push(def);
        currency
    }

    fn find(&self, s: &str) -> Option<Currency> {
        self.exact
            .get(s)
            .or_else(|| self.folded.get(&s.to_lowercase()))
            .copied()
    }
}

static REGISTRY: LazyLock<RwLock<Registry>> = LazyLock::new(|| RwLock::new(Registry::new()));

fn registry() -> std::sync::RwLockReadGuard<'static, Registry> {
    REGISTRY
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn is_valid_code(code: &str) -> bool {
    (2..=10).contains(&code.len())
        && code.starts_with(|c: char| c.is_ascii_alphabetic())
        && code.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Whether a lowercase word already means something in the language.
fn word_is_taken(word: &str, registry: &Registry) -> bool {
    registry.find(word).is_some()
        || crate::catalog::KEYWORDS.contains(&word)
        || crate::catalog::MATH_CONSTANTS.contains(&word)
        || crate::catalog::ANSWER_ALIASES
            .iter()
            .any(|alias| alias.eq_ignore_ascii_case(word))
        || crate::catalog::BUILTIN_FUNCTIONS.contains(&word)
        || crate::types::unit::parse_unit(word).is_some()
}

impl Currency {
    /// Get the currency definition
    pub fn def(&self) -> &'static CurrencyDef {
        registry().defs[self.0 as usize]
    }

    /// Register a cryptocurrency priced by CoinGecko, such as
    /// `register_crypto("HYPE", "hyperliquid", &[])`.
    ///
    /// The uppercase code always parses. Its lowercase form and each alias are
    /// also accepted unless they already mean something else; those are
    /// reported in [`Registered::skipped_words`]. Registering the same code with
    /// the same id again is a no-op, so adapters can apply their config freely.
    /// The registry is shared by every engine in the process.
    pub fn register_crypto(
        code: &str,
        coingecko_id: &str,
        aliases: &[&str],
    ) -> Result<Registered, CurrencyError> {
        let code = code.trim().to_ascii_uppercase();
        if !is_valid_code(&code) {
            return Err(CurrencyError::InvalidCode(code));
        }
        let id = coingecko_id.trim();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(CurrencyError::InvalidCoingeckoId(id.to_string()));
        }

        let mut registry = REGISTRY
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = registry.find(&code) {
            let def = registry.defs[existing.0 as usize];
            if def.code == code && def.coingecko_id == Some(id) {
                return Ok(Registered {
                    currency: existing,
                    skipped_words: Vec::new(),
                });
            }
            return Err(CurrencyError::CodeInUse(code));
        }
        if registry.defs.len() >= usize::from(u16::MAX) {
            return Err(CurrencyError::TooMany);
        }

        let mut words: Vec<String> = Vec::new();
        let mut skipped_words = Vec::new();
        let lower_code = code.to_lowercase();
        for word in std::iter::once(lower_code.as_str()).chain(aliases.iter().copied()) {
            let word = word.trim().to_lowercase();
            if word.is_empty() || words.contains(&word) || skipped_words.contains(&word) {
                continue;
            }
            let usable = word.starts_with(|c: char| c.is_alphabetic())
                && word.chars().all(|c| c.is_alphanumeric() || c == '_');
            if usable && !word_is_taken(&word, &registry) {
                words.push(word);
            } else {
                skipped_words.push(word);
            }
        }

        let code: &'static str = Box::leak(code.into_boxed_str());
        let currency = Currency(registry.defs.len() as u16);
        let leaked_aliases: Vec<&'static str> = words
            .iter()
            .map(|word| &*Box::leak(word.clone().into_boxed_str()))
            .collect();
        let def: &'static CurrencyDef = Box::leak(Box::new(CurrencyDef {
            currency,
            symbol: code,
            code,
            aliases: Box::leak(leaked_aliases.into_boxed_slice()),
            symbol_after: false,
            display_precision: CRYPTO_DISPLAY_PRECISION,
            is_crypto: true,
            coingecko_id: Some(Box::leak(id.to_string().into_boxed_str())),
        }));
        registry.push(def);
        registry.exact.insert(code, currency);
        for word in words {
            registry.folded.insert(word, currency);
        }
        Ok(Registered {
            currency,
            skipped_words,
        })
    }

    /// Get the currency symbol
    pub fn symbol(&self) -> &'static str {
        self.def().symbol
    }

    /// Get the ISO 4217 code
    pub fn code(&self) -> &'static str {
        self.def().code
    }

    /// Check if symbol appears after the number
    pub fn symbol_after(&self) -> bool {
        self.def().symbol_after
    }

    /// Get the number of decimal places used when displaying this currency
    pub fn display_precision(&self) -> u32 {
        self.def().display_precision
    }

    /// Check if this is a cryptocurrency (vs fiat)
    pub fn is_crypto(&self) -> bool {
        self.def().is_crypto
    }

    /// Get CoinGecko API ID (for crypto price fetching)
    pub fn coingecko_id(&self) -> Option<&'static str> {
        self.def().coingecko_id
    }

    /// All currency definitions, built-in first.
    pub fn all_defs() -> Vec<&'static CurrencyDef> {
        registry().defs.clone()
    }

    /// Get all currency symbols (for UI highlighting)
    pub fn all_symbols() -> impl Iterator<Item = &'static str> {
        Self::all_defs().into_iter().map(|d| d.symbol)
    }

    /// Get all currency codes (for UI highlighting)
    pub fn all_codes() -> impl Iterator<Item = &'static str> {
        Self::all_defs().into_iter().map(|d| d.code)
    }

    /// Get all lowercase currency aliases (for UI highlighting)
    pub fn all_aliases() -> impl Iterator<Item = &'static str> {
        Self::all_defs()
            .into_iter()
            .flat_map(|d| d.aliases.iter().copied())
    }

    /// Parse currency from a symbol, code or alias.
    ///
    /// Built-in currencies match their code and aliases in any case. ISO codes
    /// without a built-in definition match only in uppercase. Registered
    /// cryptocurrencies match their uppercase code and their accepted
    /// lowercase words in any case.
    pub fn parse(s: &str) -> Option<Currency> {
        registry().find(s)
    }

    /// Iterator over all currencies
    pub fn all() -> impl Iterator<Item = Currency> {
        (0..registry().defs.len()).map(|index| Currency(index as u16))
    }
}

/// A `[crypto]` entry of the native `config.toml`: either the CoinGecko id
/// (`HYPE = "hyperliquid"`) or a table with extra lowercase aliases
/// (`HYPE = { id = "hyperliquid", aliases = ["hyperliquid"] }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    pub fn id(&self) -> &str {
        match self {
            Self::Id(id) | Self::Table { id, .. } => id,
        }
    }

    pub fn aliases(&self) -> &[String] {
        match self {
            Self::Id(_) => &[],
            Self::Table { aliases, .. } => aliases,
        }
    }
}

/// Register every `[crypto]` entry and describe the problems, one per entry.
/// Valid entries are registered even when others fail.
pub fn register_configured_crypto<'a>(
    entries: impl IntoIterator<Item = (&'a String, &'a CryptoConfig)>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for (code, entry) in entries {
        let aliases: Vec<&str> = entry.aliases().iter().map(String::as_str).collect();
        match Currency::register_crypto(code, entry.id(), &aliases) {
            Ok(registered) if !registered.skipped_words.is_empty() => {
                let code = registered.currency.code();
                warnings.push(format!(
                    "crypto {code}: {} already used, write {code}",
                    registered.skipped_words.join(", ")
                ));
            }
            Ok(_) => {}
            Err(error) => warnings.push(format!("crypto {code}: {error}")),
        }
    }
    warnings
}

impl Serialize for Currency {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Currency {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Currency::parse(&code)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown currency: {code}")))
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code())
    }
}

impl std::str::FromStr for Currency {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Currency::parse(s).ok_or_else(|| format!("Unknown currency: {s}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_currencies() {
        assert_eq!(Currency::parse("$"), Some(Currency::USD));
        assert_eq!(Currency::parse("USD"), Some(Currency::USD));
        assert_eq!(Currency::parse("usd"), Some(Currency::USD));
        assert_eq!(Currency::parse("dollars"), Some(Currency::USD));
        assert_eq!(Currency::parse("€"), Some(Currency::EUR));
        assert_eq!(Currency::parse("₿"), Some(Currency::BTC));
        assert_eq!(Currency::parse("bitcoin"), Some(Currency::BTC));
    }

    #[test]
    fn builtin_constants_match_their_definitions() {
        for (index, def) in CURRENCIES.iter().enumerate() {
            assert_eq!(def.currency, Currency(index as u16), "{}", def.code);
            assert_eq!(Currency::parse(def.code), Some(def.currency));
        }
        assert_eq!(Currency::TON.code(), "TON");
    }

    #[test]
    fn iso_codes_parse_only_in_uppercase() {
        let thb = Currency::parse("THB").unwrap();
        assert_eq!(thb.code(), "THB");
        assert!(!thb.is_crypto());
        assert_eq!(Currency::parse("thb"), None);
        assert_eq!(Currency::parse("cup"), None);
        assert!(Currency::parse("CUP").is_some());
        assert!(ISO_FIAT_CODES
            .iter()
            .all(|code| Currency::parse(code).is_some()));
    }

    #[test]
    fn crypto_registration_validates_and_skips_taken_words() {
        let registered =
            Currency::register_crypto("zzqa", "zzqa-token", &["zzqacoin", "kg", "in"]).unwrap();
        let currency = registered.currency;
        assert_eq!(currency.code(), "ZZQA");
        assert!(currency.is_crypto());
        assert_eq!(currency.coingecko_id(), Some("zzqa-token"));
        assert_eq!(registered.skipped_words, ["kg", "in"]);
        assert_eq!(Currency::parse("zzqa"), Some(currency));
        assert_eq!(Currency::parse("ZzqaCoin"), Some(currency));
        assert_eq!(Currency::parse("kg"), None);

        // Same code and id: no-op. Different id or a taken code: refused.
        assert_eq!(
            Currency::register_crypto("ZZQA", "zzqa-token", &[])
                .unwrap()
                .currency,
            currency
        );
        assert!(matches!(
            Currency::register_crypto("ZZQA", "other", &[]),
            Err(CurrencyError::CodeInUse(_))
        ));
        assert!(matches!(
            Currency::register_crypto("btc", "wrapped-bitcoin", &[]),
            Err(CurrencyError::CodeInUse(_))
        ));
        assert!(matches!(
            Currency::register_crypto("THB", "thb-token", &[]),
            Err(CurrencyError::CodeInUse(_))
        ));
        assert!(matches!(
            Currency::register_crypto("1x", "x", &[]),
            Err(CurrencyError::InvalidCode(_))
        ));
        assert!(matches!(
            Currency::register_crypto("ZZQB", "Bad Id", &[]),
            Err(CurrencyError::InvalidCoingeckoId(_))
        ));
    }

    #[test]
    fn registered_crypto_whose_lowercase_code_is_a_unit_needs_uppercase() {
        let registered = Currency::register_crypto("KM", "km-token-test", &[]).unwrap();
        assert_eq!(registered.skipped_words, ["km"]);
        assert_eq!(Currency::parse("KM"), Some(registered.currency));
        assert_eq!(Currency::parse("km"), None);
    }

    #[test]
    fn currencies_serialize_as_codes() {
        assert_eq!(serde_json::to_string(&Currency::EUR).unwrap(), "\"EUR\"");
        let thb: Currency = serde_json::from_str("\"THB\"").unwrap();
        assert_eq!(thb.code(), "THB");
    }

    #[test]
    fn test_all_currencies_have_defs() {
        for currency in Currency::all() {
            let def = currency.def();
            assert!(!def.symbol.is_empty());
            assert!(!def.code.is_empty());
        }
        assert!(CURRENCIES.iter().all(|def| !def.aliases.is_empty()));
    }
}
