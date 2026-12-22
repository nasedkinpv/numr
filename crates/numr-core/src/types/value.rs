//! Core value representation

use super::{CompoundUnit, Currency};
use crate::EvalError;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Number of decimal places for display formatting
const DISPLAY_PRECISION: u32 = 2;

/// Validated display precision, from zero through the Decimal scale limit.
/// All frontends share this type; invalid values are rejected rather than clamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct DecimalPlaces(u32);

/// A requested display precision outside the supported range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("decimal places must be between 0 and 28 (received {0})")]
pub struct InvalidDecimalPlaces(u32);

impl DecimalPlaces {
    pub const MAX: u32 = 28;

    pub const fn new(value: u32) -> Result<Self, InvalidDecimalPlaces> {
        if value <= Self::MAX {
            Ok(Self(value))
        } else {
            Err(InvalidDecimalPlaces(value))
        }
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for DecimalPlaces {
    type Error = InvalidDecimalPlaces;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<DecimalPlaces> for u32 {
    fn from(value: DecimalPlaces) -> Self {
        value.get()
    }
}

/// Presentation-only options; calculations always retain their full precision.
/// None preserves the default number and currency-specific display rules.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplayOptions {
    /// Requested, validated decimal places; None preserves the existing rules.
    pub decimals: Option<DecimalPlaces>,
}

impl DisplayOptions {
    fn precision(self) -> u32 {
        self.decimals.map_or(DISPLAY_PRECISION, DecimalPlaces::get)
    }

    fn number(self, n: Decimal) -> String {
        format_number_with_precision(n, self.precision(), self.decimals.is_none())
    }

    fn currency(self, n: Decimal, currency: Currency) -> String {
        match self.decimals {
            Some(places) => format_currency_with_precision(n, places.get()),
            // Presentation only: small amounts keep their significant digits.
            None => format_currency_with_precision(
                n,
                adaptive_currency_precision(n, currency.display_precision()),
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumberBase {
    Binary,
    Hexadecimal,
}

impl NumberBase {
    pub fn parse(target: &str) -> Option<Self> {
        match target.to_ascii_lowercase().as_str() {
            "bin" | "binary" => Some(Self::Binary),
            "hex" | "hexadecimal" => Some(Self::Hexadecimal),
            _ => None,
        }
    }
}

/// A computed value with optional unit/currency
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Value {
    /// Plain number
    Number(Decimal),
    /// Plain number displayed in a specific numeric base
    BaseNumber { amount: Decimal, base: NumberBase },
    /// Percentage (stored as decimal, e.g., 0.20 for 20%)
    Percentage(Decimal),
    /// Value with currency
    Currency { amount: Decimal, currency: Currency },
    /// Value with a physical unit (simple or compound, e.g., km, m², km/h)
    WithCompoundUnit { amount: Decimal, unit: CompoundUnit },
    /// No value (empty line or comment)
    Empty,
    /// Error during evaluation
    Error(EvalError),
}

impl Value {
    /// Create a new number value displayed in a specific numeric base
    pub fn with_base(amount: Decimal, base: NumberBase) -> Self {
        Value::BaseNumber { amount, base }
    }

    /// Create a currency value
    pub fn currency(amount: Decimal, currency: Currency) -> Self {
        Value::Currency { amount, currency }
    }

    /// Create a value with compound unit
    pub fn with_compound_unit(amount: Decimal, unit: CompoundUnit) -> Self {
        Value::WithCompoundUnit { amount, unit }
    }

    /// Create a typed evaluation error from a compatibility message.
    pub fn error(error: impl Into<EvalError>) -> Self {
        Value::Error(error.into())
    }

    /// Get the numeric value as Decimal, ignoring units
    pub fn as_decimal(&self) -> Option<Decimal> {
        match self {
            Value::Number(n) => Some(*n),
            Value::BaseNumber { amount, .. } => Some(*amount),
            Value::Percentage(p) => Some(*p),
            Value::Currency { amount, .. } => Some(*amount),
            Value::WithCompoundUnit { amount, .. } => Some(*amount),
            Value::Empty | Value::Error(_) => None,
        }
    }

    /// Get the numeric value as f64 (for backwards compatibility)
    pub fn as_f64(&self) -> Option<f64> {
        use rust_decimal::prelude::ToPrimitive;
        self.as_decimal().and_then(|d| d.to_f64())
    }

    /// Check if value is empty
    pub fn is_empty(&self) -> bool {
        matches!(self, Value::Empty)
    }

    /// Check if value is an error
    pub fn is_error(&self) -> bool {
        matches!(self, Value::Error(_))
    }

    /// Return the structured error, if this value represents one.
    #[must_use]
    pub fn as_error(&self) -> Option<&EvalError> {
        match self {
            Value::Error(error) => Some(error),
            _ => None,
        }
    }

    /// Return a new value with the same type but different amount
    /// Used for percentage operations that preserve the value type
    pub fn with_scaled_amount(&self, new_amount: Decimal) -> Value {
        match self {
            Value::Currency { currency, .. } => Value::currency(new_amount, *currency),
            Value::WithCompoundUnit { unit, .. } => {
                Value::with_compound_unit(new_amount, unit.clone())
            }
            _ => Value::Number(new_amount),
        }
    }
}

impl Value {
    /// Format a value without changing its stored amount or evaluation precision.
    pub fn format_with_options(&self, options: DisplayOptions) -> String {
        match self {
            Value::Number(n) => options.number(*n),
            Value::BaseNumber { amount, base } => format_number_base(*amount, *base),
            Value::Percentage(p) => match p.checked_mul(Decimal::from(100)) {
                Some(percent) => format!("{}%", options.number(percent)),
                // Programmatic percentages can exceed the displayable range.
                None => format!("{}×100%", options.number(*p)),
            },
            Value::Currency { amount, currency } => {
                let formatted = options.currency(*amount, *currency);
                if currency.symbol_after() {
                    format!("{}{}", formatted, currency.symbol())
                } else {
                    format!("{}{}", currency.symbol(), formatted)
                }
            }
            Value::WithCompoundUnit { amount, unit } => {
                if unit.symbol == "°" {
                    format!("{}°", options.number(*amount))
                } else {
                    format!("{} {}", options.number(*amount), unit)
                }
            }
            Value::Empty => String::new(),
            Value::Error(msg) => format!("Error: {msg}"),
        }
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.format_with_options(DisplayOptions::default()))
    }
}

/// Format a number nicely (max DISPLAY_PRECISION decimal places, unless that would hide a small non-zero value)
pub fn format_number(n: Decimal) -> String {
    format_number_with_precision(n, DISPLAY_PRECISION, true)
}

fn format_number_with_precision(n: Decimal, precision: u32, preserve_small: bool) -> String {
    let rounded = n.round_dp(precision);
    if preserve_small && rounded.is_zero() && !n.is_zero() {
        return n.normalize().to_string();
    }

    if rounded.fract().is_zero() {
        format!("{}", rounded.trunc())
    } else {
        to_fixed(rounded, precision)
    }
}

/// Exactly `precision` decimal places. `format!("{:.8}")` panics when the digits of a
/// large Decimal and the added zeros don't fit the fixed buffer of rust_decimal.
fn to_fixed(n: Decimal, precision: u32) -> String {
    let n = n.round_dp(precision);
    let mut text = n.to_string();
    let missing = precision.saturating_sub(n.scale());
    if missing > 0 {
        if n.scale() == 0 {
            text.push('.');
        }
        text.extend(std::iter::repeat_n('0', missing as usize));
    }
    text
}

fn format_number_base(n: Decimal, base: NumberBase) -> String {
    use rust_decimal::prelude::ToPrimitive;

    let Some(as_i128) = n.to_i128() else {
        return format_number(n);
    };

    let prefix = match base {
        NumberBase::Binary => "0b",
        NumberBase::Hexadecimal => "0x",
    };
    let magnitude = as_i128.unsigned_abs();
    let digits = match base {
        NumberBase::Binary => format!("{magnitude:b}"),
        NumberBase::Hexadecimal => format!("{magnitude:x}"),
    };

    if as_i128.is_negative() {
        format!("-{prefix}{digits}")
    } else {
        format!("{prefix}{digits}")
    }
}

/// Format currency amount using display rules from the currency registry.
/// This is the legacy wire format (JSON-RPC `value`); display strings use
/// `DisplayOptions`, which also keeps the significant digits of small amounts.
pub fn format_currency_value(n: Decimal, currency: Currency) -> String {
    format_currency_with_precision(n, currency.display_precision())
}

/// Display precision of a currency amount: amounts below 1 keep enough decimals
/// to show their significant digits, so a fiat price such as 0.01697 does not
/// collapse to 0.02.
const SMALL_AMOUNT_SIGNIFICANT_DIGITS: u32 = 4;
const SMALL_AMOUNT_MAX_PRECISION: u32 = 8;

fn adaptive_currency_precision(n: Decimal, base: u32) -> u32 {
    let abs = n.abs();
    if abs.is_zero() || abs >= Decimal::ONE || base >= SMALL_AMOUNT_MAX_PRECISION {
        return base;
    }
    // Count the zeros between the decimal point and the first significant digit.
    let mut leading_zeros = 0;
    let mut scaled = abs * Decimal::TEN;
    while scaled < Decimal::ONE && leading_zeros < SMALL_AMOUNT_MAX_PRECISION {
        leading_zeros += 1;
        scaled *= Decimal::TEN;
    }
    (leading_zeros + SMALL_AMOUNT_SIGNIFICANT_DIGITS).clamp(base, SMALL_AMOUNT_MAX_PRECISION)
}

/// Format currency amount using the requested precision.
/// Extra trailing zeros are trimmed for higher-precision currencies, but at least
/// two decimal places are preserved for readability.
fn format_currency_with_precision(n: Decimal, precision: u32) -> String {
    let mut formatted = to_fixed(n, precision);

    if precision > DISPLAY_PRECISION {
        if let Some(dot) = formatted.find('.') {
            while formatted.ends_with('0') && formatted.len() - dot - 1 > DISPLAY_PRECISION as usize
            {
                formatted.pop();
            }
        }
    }

    formatted
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn the_largest_amounts_can_be_displayed_at_any_precision() {
        for amount in [Decimal::MAX, Decimal::MIN] {
            for precision in 0..=DecimalPlaces::MAX {
                let options = DisplayOptions {
                    decimals: Some(DecimalPlaces::new(precision).unwrap()),
                };
                let text = Value::currency(amount, Currency::BTC).format_with_options(options);
                assert!(text.contains(&amount.to_string()), "{text}");
            }
            assert!(format_currency_value(amount, Currency::BTC).ends_with(".00"));
        }
        assert_eq!(to_fixed(Decimal::from_str("-0.5").unwrap(), 3), "-0.500");
        assert_eq!(to_fixed(Decimal::ZERO, 2), "0.00");
    }

    #[test]
    fn test_format_number() {
        assert_eq!(format_number(Decimal::from(42)), "42");
        assert_eq!(format_number(Decimal::from_str("3.14").unwrap()), "3.14");
        assert_eq!(format_number(Decimal::from_str("0.001").unwrap()), "0.001");
        assert_eq!(
            format_number(Decimal::from_str("100.500").unwrap()),
            "100.50"
        );
    }

    #[test]
    fn test_format_number_base() {
        assert_eq!(
            Value::with_base(Decimal::from(22), NumberBase::Hexadecimal).to_string(),
            "0x16"
        );
        assert_eq!(
            Value::with_base(Decimal::from(22), NumberBase::Binary).to_string(),
            "0b10110"
        );
        assert_eq!(
            Value::with_base(Decimal::from(-10), NumberBase::Hexadecimal).to_string(),
            "-0xa"
        );
    }

    #[test]
    fn test_small_fiat_amounts_keep_significant_digits() {
        let d = |s: &str| Decimal::from_str(s).unwrap();
        let shown = |amount: &str, currency| {
            Value::currency(d(amount), currency).format_with_options(DisplayOptions::default())
        };
        assert_eq!(shown("0.01697187", Currency::USD), "$0.01697");
        assert_eq!(shown("0.5", Currency::USD), "$0.50");
        assert_eq!(shown("0.123456", Currency::EUR), "€0.1235");
        assert_eq!(shown("0.000001234", Currency::USD), "$0.00000123");
        assert_eq!(shown("-0.0042", Currency::USD), "$-0.0042");
        assert_eq!(shown("17.0001", Currency::USD), "$17.00");
        assert_eq!(shown("0", Currency::USD), "$0.00");
        // Explicit decimals and the legacy formatter are unchanged.
        let four = DisplayOptions {
            decimals: Some(DecimalPlaces::new(4).unwrap()),
        };
        assert_eq!(
            Value::currency(d("0.01697187"), Currency::USD).format_with_options(four),
            "$0.017"
        );
        assert_eq!(
            format_currency_value(d("0.01697187"), Currency::USD),
            "0.02"
        );
    }

    #[test]
    fn test_format_currency_with_precision() {
        assert_eq!(format_currency_with_precision(Decimal::from(1), 8), "1.00");
        assert_eq!(
            format_currency_with_precision(Decimal::from_str("0.1").unwrap(), 8),
            "0.10"
        );
        assert_eq!(
            format_currency_with_precision(Decimal::from_str("0.04").unwrap(), 8),
            "0.04"
        );
        assert_eq!(
            format_currency_with_precision(Decimal::from_str("0.0042105263").unwrap(), 8),
            "0.00421053"
        );
    }

    #[test]
    fn percentage_formatting_never_overflows() {
        assert_eq!(
            Value::Percentage(Decimal::MAX).to_string(),
            format!("{}×100%", Decimal::MAX)
        );
    }
}
