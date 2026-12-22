//! Currency definitions and handling
//!
//! # Adding a new currency
//!
//! 1. Add enum variant to `Currency`
//! 2. Add entry to `CURRENCIES` array with all metadata
//! 3. If it has a single-char Unicode symbol, add to `grammar.pest` currency_symbol rule
//!
//! That's it! Parsing, display, highlighting, and exchange rate fetching
//! will automatically pick up the new currency from the registry.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::LazyLock;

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

/// Complete registry of all supported currencies.
/// To add a new currency: add enum variant and add entry here.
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
        aliases: &["zł", "pln", "zloty", "złoty", "złote", "złotych"],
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
    CurrencyDef {
        currency: Currency::XNO,
        symbol: "Ӿ",
        code: "XNO",
        aliases: &["Ӿ", "xno", "nano"],
        symbol_after: false,
        display_precision: CRYPTO_DISPLAY_PRECISION,
        is_crypto: true,
        coingecko_id: Some("nano"),
    },
];

/// ISO 4217 codes with live fiat rates and no built-in definition.
///
/// They have no symbol, alias or default rate, and are resolved only where a
/// word has no other meaning: an exact uppercase code that is not a variable,
/// constant, or unit (`500 THB in EUR`). `cup` and `CUP` therefore stay the
/// volume unit, and a variable named `MAD` keeps shadowing the Moroccan dirham.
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

/// Immutable definitions of `ISO_FIAT_CODES`, built once on first use.
static ISO_FIAT_DEFS: LazyLock<Vec<CurrencyDef>> = LazyLock::new(|| {
    ISO_FIAT_CODES
        .iter()
        .enumerate()
        .map(|(index, code)| CurrencyDef {
            currency: Currency::Iso(IsoFiat(index as u8)),
            symbol: code,
            code,
            aliases: &[],
            symbol_after: false,
            display_precision: FIAT_DISPLAY_PRECISION,
            is_crypto: false,
            coingecko_id: None,
        })
        .collect()
});

/// Index of an ISO 4217 code in `ISO_FIAT_CODES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IsoFiat(u8);

/// Supported currencies: the built-in ones, plus the ISO 4217 fiat codes in
/// `ISO_FIAT_CODES`. Serialized as the currency code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Currency {
    // Fiat
    USD,
    EUR,
    GBP,
    JPY,
    CHF,
    CNY,
    CAD,
    AUD,
    INR,
    KRW,
    RUB,
    ILS,
    PLN,
    UAH,
    KZT,
    // Crypto
    BTC,
    ETH,
    SOL,
    USDT,
    USDC,
    BNB,
    XRP,
    ADA,
    DOGE,
    DOT,
    LTC,
    LINK,
    AVAX,
    MATIC,
    TON,
    XNO,
    /// An ISO 4217 fiat currency without a built-in definition
    Iso(IsoFiat),
    /// A cryptocurrency configured on one engine (`Engine::register_crypto`)
    Configured(CryptoCode),
}

/// Code of a cryptocurrency configured on an engine, stored inline so that
/// `Currency` stays `Copy` and needs no global registry: 2 to 12 uppercase
/// ASCII letters or digits, starting with a letter.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CryptoCode {
    len: u8,
    bytes: [u8; CryptoCode::MAX_LEN],
}

impl CryptoCode {
    pub const MAX_LEN: usize = 12;

    /// Normalize `code` to uppercase; None if it is not a valid code.
    #[must_use]
    pub fn new(code: &str) -> Option<Self> {
        let valid = (2..=Self::MAX_LEN).contains(&code.len())
            && code.starts_with(|c: char| c.is_ascii_alphabetic())
            && code.chars().all(|c| c.is_ascii_alphanumeric());
        if !valid {
            return None;
        }
        let mut bytes = [0; Self::MAX_LEN];
        bytes[..code.len()].copy_from_slice(code.to_ascii_uppercase().as_bytes());
        Some(Self {
            len: code.len() as u8,
            bytes,
        })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl fmt::Debug for CryptoCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl Currency {
    /// The static definition of a built-in or ISO currency; None for a
    /// configured cryptocurrency, whose metadata is fixed (see the accessors).
    pub fn def(&self) -> Option<&'static CurrencyDef> {
        match self {
            Currency::Iso(IsoFiat(index)) => ISO_FIAT_DEFS.get(usize::from(*index)),
            Currency::Configured(_) => None,
            _ => CURRENCIES.iter().find(|d| d.currency == *self),
        }
    }

    /// The ISO 4217 currency with this exact uppercase code, if it has no
    /// built-in definition. Evaluation uses it only for words that are not a
    /// variable, constant, or unit.
    pub fn from_iso_code(code: &str) -> Option<Currency> {
        ISO_FIAT_CODES
            .binary_search(&code)
            .ok()
            .map(|index| Currency::Iso(IsoFiat(index as u8)))
    }

    /// A built-in currency by symbol, code or alias, or an ISO currency by its
    /// exact code. Used for rate tables and caches keyed by currency code.
    pub fn from_code(code: &str) -> Option<Currency> {
        Currency::parse(code).or_else(|| Currency::from_iso_code(code))
    }

    /// Existing unit names such as CUP take precedence over new ISO codes.
    pub(crate) fn conversion_target(target: &str) -> Option<Self> {
        Self::parse(target).or_else(|| Self::iso_identifier(target))
    }

    pub(crate) fn iso_identifier(name: &str) -> Option<Self> {
        Self::from_iso_code(name).filter(|_| super::unit::parse_unit(name).is_none())
    }

    /// Get the currency symbol
    pub fn symbol(&self) -> &str {
        match self {
            Currency::Configured(code) => code.as_str(),
            _ => self.def().map_or("", |d| d.symbol),
        }
    }

    /// Get the currency code (ISO 4217 for fiat)
    pub fn code(&self) -> &str {
        match self {
            Currency::Configured(code) => code.as_str(),
            _ => self.def().map_or("", |d| d.code),
        }
    }

    /// Check if symbol appears after the number
    pub fn symbol_after(&self) -> bool {
        self.def().is_some_and(|d| d.symbol_after)
    }

    /// Get the number of decimal places used when displaying this currency
    pub fn display_precision(&self) -> u32 {
        self.def()
            .map_or(CRYPTO_DISPLAY_PRECISION, |d| d.display_precision)
    }

    /// Check if this is a cryptocurrency (vs fiat)
    pub fn is_crypto(&self) -> bool {
        self.def().is_none_or(|d| d.is_crypto)
    }

    /// CoinGecko API id of a built-in cryptocurrency. Configured ones have no
    /// id here: the adapter that registers them maps them to a provider.
    pub fn coingecko_id(&self) -> Option<&'static str> {
        self.def().and_then(|d| d.coingecko_id)
    }

    /// Get all currency symbols (for UI highlighting)
    pub fn all_symbols() -> impl Iterator<Item = &'static str> {
        CURRENCIES.iter().map(|d| d.symbol)
    }

    /// Get all currency codes (for UI highlighting)
    pub fn all_codes() -> impl Iterator<Item = &'static str> {
        CURRENCIES.iter().map(|d| d.code)
    }

    /// Get all currency aliases (for UI highlighting)
    pub fn all_aliases() -> impl Iterator<Item = &'static str> {
        CURRENCIES.iter().flat_map(|d| d.aliases.iter().copied())
    }

    /// Parse currency from string (symbol or code)
    pub fn parse(s: &str) -> Option<Currency> {
        let lower = s.to_lowercase();
        CURRENCIES
            .iter()
            .find(|d| {
                d.symbol == s
                    || d.code.eq_ignore_ascii_case(s)
                    || d.aliases.iter().any(|a| *a == lower || *a == s)
            })
            .map(|d| d.currency)
    }

    /// Iterator over all currencies: built-in first, then ISO codes
    pub fn all() -> impl Iterator<Item = Currency> {
        CURRENCIES
            .iter()
            .map(|d| d.currency)
            .chain((0..ISO_FIAT_CODES.len()).map(|index| Currency::Iso(IsoFiat(index as u8))))
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code())
    }
}

impl Serialize for Currency {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Currency {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Currency::from_code(&code)
            .or_else(|| CryptoCode::new(&code).map(Currency::Configured))
            .ok_or_else(|| serde::de::Error::custom(format!("unknown currency: {code}")))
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
    fn test_all_currencies_have_defs() {
        for currency in Currency::all() {
            let def = currency.def().unwrap();
            assert_eq!(def.currency, currency);
            assert!(!def.symbol.is_empty());
            assert!(!def.code.is_empty());
        }
        assert!(CURRENCIES.iter().all(|def| !def.aliases.is_empty()));
    }

    #[test]
    fn iso_codes_are_exact_uppercase_and_distinct_from_builtins() {
        assert!(ISO_FIAT_CODES.len() < usize::from(u8::MAX));
        assert!(ISO_FIAT_CODES.windows(2).all(|pair| pair[0] < pair[1]));
        for code in ISO_FIAT_CODES {
            assert!(Currency::parse(code).is_none(), "{code} is built in");
            let currency = Currency::from_iso_code(code).unwrap();
            assert_eq!(currency.code(), *code);
            assert!(!currency.is_crypto());
            assert_eq!(Currency::from_code(code), Some(currency));
        }
        assert_eq!(Currency::from_iso_code("thb"), None);
        assert_eq!(Currency::from_iso_code("USD"), None);
        assert_eq!(Currency::from_code("usd"), Some(Currency::USD));
    }

    #[test]
    fn currencies_serialize_as_codes() {
        let thb = Currency::from_iso_code("THB").unwrap();
        assert_eq!(serde_json::to_string(&Currency::EUR).unwrap(), "\"EUR\"");
        assert_eq!(serde_json::to_string(&thb).unwrap(), "\"THB\"");
        assert_eq!(serde_json::from_str::<Currency>("\"THB\"").unwrap(), thb);
        let hype = Currency::Configured(CryptoCode::new("hype").unwrap());
        assert_eq!(serde_json::to_string(&hype).unwrap(), "\"HYPE\"");
        assert_eq!(serde_json::from_str::<Currency>("\"HYPE\"").unwrap(), hype);
    }

    #[test]
    fn configured_crypto_codes_are_inline_and_validated() {
        let code = CryptoCode::new("xeqm").unwrap();
        assert_eq!(code.as_str(), "XEQM");
        let currency = Currency::Configured(code);
        assert_eq!(currency.code(), "XEQM");
        assert_eq!(currency.symbol(), "XEQM");
        assert!(currency.is_crypto());
        assert_eq!(currency.coingecko_id(), None);
        assert!(currency.def().is_none());
        for bad in ["", "x", "1INCH", "HY-PE", "ABCDEFGHIJKLM", "ÉTH"] {
            assert!(CryptoCode::new(bad).is_none(), "{bad}");
        }
    }
}
