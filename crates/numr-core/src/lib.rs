//! numr-core: Core calculation engine for numr
//!
//! This crate provides the pure logic for parsing and evaluating
//! natural language calculator expressions. It has no UI dependencies
//! and can be used in CLI, TUI, GUI, or WASM contexts.
//!
//! # Example
//!
//! ```
//! use numr_core::{Engine, Value};
//!
//! let mut engine = Engine::new();
//!
//! // Basic arithmetic
//! let result = engine.eval("10 + 20");
//! assert_eq!(result.as_f64(), Some(30.0));
//!
//! // Variables
//! engine.eval("tax = 15%");
//! let result = engine.eval("100 + tax");
//! // Result: 115.0
//!
//! // Percentage operations
//! let result = engine.eval("20% of 150");
//! assert_eq!(result.as_f64(), Some(30.0));
//! ```

use serde::Serialize;
use std::str::FromStr;

pub mod cache;
pub mod catalog;
pub mod error;
pub mod eval;
pub mod parser;
#[cfg(not(target_arch = "wasm32"))]
pub mod persistence;
pub mod refresh;
pub mod types;

#[cfg(all(feature = "fetch", not(target_arch = "wasm32")))]
pub mod fetch;

#[cfg(feature = "wasm")]
pub mod wasm;

pub use cache::RateCache;
pub use error::{EvalError, ParseError, RateError};
pub use eval::EvalContext;
pub use parser::{parse_line, try_parse_exact, Ast, BinaryOp, Expr};
use refresh::RateNeeds;
pub use types::{
    format_currency_value, format_number, CompoundUnit, Currency, CurrencyDef, DecimalPlaces,
    Dimensions, DisplayOptions, InvalidDecimalPlaces, IsoFiat, NumberBase, RuntimeUnitDef, Value,
    CURRENCIES, ISO_FIAT_CODES, UNITS,
};

// Re-export Decimal for tests and external use
pub use rust_decimal::Decimal;

/// Parse a string into a Decimal. Convenience for tests.
///
/// # Panics
/// Panics if the string is not a valid decimal number.
///
/// # Example
/// ```
/// use numr_core::decimal;
/// let d = decimal("123.45");
/// assert_eq!(d.to_string(), "123.45");
/// ```
pub fn decimal(s: &str) -> Decimal {
    Decimal::from_str(s).expect("Invalid decimal string")
}

#[cfg(all(feature = "fetch", not(target_arch = "wasm32")))]
pub use fetch::{
    fetch_rates, fetch_rates_with_config, FetchConfig, FetchResult, DEFAULT_CRYPTO_RATES_URL,
    DEFAULT_FIAT_RATES_URL,
};

/// Main engine for evaluating expressions
pub struct Engine {
    context: EvalContext,
    lines: Vec<LineResult>,
    rate_needs: RateNeeds,
}

/// Result of evaluating a single line
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LineResult {
    pub input: String,
    pub value: Value,
    /// True if this line's value was consumed by a continuation (next line used it as `_`)
    pub is_continuation_source: bool,
    /// Aggregate query results are display-only and never feed another aggregate.
    pub is_aggregate: bool,
}

/// Serializable result shared by CLI, TUI, and WASM document adapters.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocumentResult {
    pub lines: Vec<LineResult>,
    pub totals: Vec<Value>,
    pub variables: Vec<(String, Value)>,
}

/// The selected syntax and its implicit inputs are shared by evaluation and preview.
struct PreparedLine {
    ast: Result<Ast, ParseError>,
    rates: RateNeeds,
    previous: Option<Value>,
    total: Option<Value>,
    continuation_source: Option<usize>,
    is_aggregate: bool,
}

impl PreparedLine {
    fn evaluate(&self, context: &mut EvalContext) -> Value {
        if let Some(previous) = &self.previous {
            for alias in catalog::ANSWER_ALIASES {
                context.set_variable((*alias).to_string(), previous.clone());
            }
        }
        if let Some(total) = &self.total {
            context.set_variable("total".to_string(), total.clone());
        }
        match &self.ast {
            Ok(ast) => eval::evaluate(ast, context),
            Err(error) => Value::Error(EvalError::Parse(error.clone())),
        }
    }
}

/// Only value expressions read variables. Assignment names, function names,
/// conversion targets, and text discarded by the parser are not references.
#[derive(Default)]
struct References {
    previous: bool,
    total: bool,
    rates: RateNeeds,
}

impl References {
    fn visit(&mut self, expr: &Expr, ctx: &EvalContext) {
        match expr {
            Expr::Variable(name) => {
                if catalog::ANSWER_ALIASES.contains(&name.as_str()) {
                    self.previous = true;
                    return;
                }
                if name == "total" {
                    self.total = true;
                    return;
                }
                match ctx.get_variable(name) {
                    Some(Value::Currency { currency, .. }) => self.rates.include(*currency),
                    None => {
                        if let Some(currency) = Currency::iso_identifier(name) {
                            self.rates.include(currency);
                        }
                    }
                    _ => {}
                }
            }
            Expr::BinaryOp { left, right, .. } => {
                self.visit(left, ctx);
                self.visit(right, ctx);
            }
            Expr::Currency { currency, .. } => self.rates.include(*currency),
            Expr::PercentageOf { value, .. } => self.visit(value, ctx),
            Expr::Conversion { value, target_unit } => {
                self.visit(value, ctx);
                if let Some(currency) = Currency::conversion_target(target_unit) {
                    self.rates.include(currency);
                }
            }
            Expr::FunctionCall { args, .. } => {
                for arg in args {
                    self.visit(arg, ctx);
                }
            }
            Expr::Number(_) | Expr::Percentage(_) | Expr::WithCompoundUnit { .. } => {}
        }
    }
}

impl Engine {
    /// Create a new engine instance
    #[must_use]
    pub fn new() -> Self {
        Self {
            context: EvalContext::new(),
            lines: Vec::new(),
            rate_needs: RateNeeds::NONE,
        }
    }

    /// Currencies referenced by the current document, even if a rate is missing.
    #[must_use]
    pub fn rate_needs(&self) -> RateNeeds {
        self.rate_needs
    }

    /// Inspect the next line in the current variable and continuation scope without committing it.
    #[must_use]
    pub fn line_rate_needs(&self, input: &str) -> RateNeeds {
        self.prepare_line(input).rates
    }

    /// Evaluate a single line and store the result
    pub fn eval(&mut self, input: &str) -> Value {
        let prepared = self.prepare_line(input);
        self.rate_needs = self.rate_needs.union(prepared.rates);
        let result = prepared.evaluate(&mut self.context);

        if !result.is_error() {
            if let Some(source) = prepared.continuation_source {
                self.lines[source].is_continuation_source = true;
            }
        }

        self.lines.push(LineResult {
            input: input.to_string(),
            value: result.clone(),
            is_continuation_source: false,
            is_aggregate: prepared.is_aggregate,
        });

        result
    }

    fn prepare_line(&self, input: &str) -> PreparedLine {
        let previous_index = self
            .lines
            .iter()
            .rposition(|line| !line.value.is_empty() && !line.value.is_error());
        let previous = previous_index.map(|index| self.lines[index].value.clone());
        let trimmed = input.trim();
        // A possible continuation may be a standalone statement (e.g. x = 3).
        // Never strip the operator as prose or retry an invalid conversion.
        let ast = if previous.is_some()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with("//")
            && Self::looks_like_continuation_static(trimmed)
        {
            match try_parse_exact(&format!("_ {input}")) {
                Err(ParseError::InvalidSyntax) => match try_parse_exact(input) {
                    // `in Q1: 500` is a label, not a conversion.
                    Err(ParseError::InvalidSyntax) => parser::parse_after_delimiter(input),
                    result => result,
                },
                result => result,
            }
        } else {
            parse_line(input)
        };

        let mut references = References::default();
        let mut is_aggregate = false;
        match &ast {
            Ok(Ast::Expression(expr)) => {
                references.visit(expr, &self.context);
                is_aggregate = matches!(expr, Expr::Variable(name) if name == "total");
            }
            Ok(Ast::Assignment { expr, .. }) => references.visit(expr, &self.context),
            Ok(Ast::Empty) | Err(_) => {}
        }

        // Implicit inputs are installed only during evaluation, so the context
        // may still contain aliases from the previous expression.
        let total = references.total.then(|| self.sum());
        if references.previous {
            if let Some(Value::Currency { currency, .. }) = &previous {
                references.rates.include(*currency);
            }
        }
        if let Some(Value::Currency { currency, .. }) = &total {
            references.rates.include(*currency);
        }
        PreparedLine {
            ast,
            rates: references.rates,
            previous,
            total,
            // Keep the selected source so committing a successful evaluation does
            // not search history again. Preview never commits this index.
            continuation_source: previous_index.filter(|_| references.previous),
            is_aggregate,
        }
    }

    /// Check if input looks like it's continuing a previous expression
    /// (e.g., starts with an operator or "in"/"to")
    fn looks_like_continuation_static(trimmed: &str) -> bool {
        if trimmed.is_empty() {
            return false;
        }

        // Starts with a single-character operator
        let first = trimmed.chars().next().expect("checked non-empty above");
        if "+-*/÷^".contains(first) {
            return true;
        }

        // Special handling for 'x' and '×' to avoid matching variable names
        if first == 'x' || first == '×' {
            let next = trimmed.chars().nth(1);
            if next.is_none_or(|c| c.is_whitespace() || c.is_ascii_digit() || c == '.') {
                return true;
            }
        }

        // Starts with "in" or "to" (multi-character operators)
        // Check for boundary to avoid matching "interest" as "in"
        if trimmed.starts_with("in") {
            let next = trimmed.chars().nth(2);
            if next.is_none() || next.unwrap().is_whitespace() {
                return true;
            }
        }
        if trimmed.starts_with("to") {
            let next = trimmed.chars().nth(2);
            if next.is_none() || next.unwrap().is_whitespace() {
                return true;
            }
        }

        false
    }

    /// Evaluate without storing the result or changing variables (for previews).
    #[must_use]
    pub fn eval_preview(&self, input: &str) -> Value {
        self.prepare_line(input).evaluate(&mut self.context.clone())
    }

    /// Get the sum of all computed values (as plain number)
    /// Excludes lines that were consumed by continuations
    #[must_use]
    pub fn sum(&self) -> Value {
        self.try_sum()
            .map(Value::Number)
            .unwrap_or_else(Value::Error)
    }

    /// Checked variant of [`Engine::sum`].
    pub fn try_sum(&self) -> Result<Decimal, EvalError> {
        self.lines
            .iter()
            .filter(|lr| !lr.is_continuation_source && !lr.is_aggregate)
            .filter_map(|lr| lr.value.as_decimal())
            .try_fold(Decimal::ZERO, |total, value| {
                total.checked_add(value).ok_or(EvalError::Overflow {
                    operation: "summing document lines",
                })
            })
    }

    /// Get totals grouped by currency and physical dimension.
    /// - Currencies are converted and summed to the last used currency
    /// - Compatible units are converted to the last used unit
    /// - Plain numbers and percentages are intentionally omitted
    /// - Excludes lines that were consumed by continuations
    #[must_use]
    pub fn grouped_totals(&self) -> Vec<Value> {
        self.try_grouped_totals()
            .unwrap_or_else(|error| vec![Value::Error(error)])
    }

    /// Checked variant of [`Engine::grouped_totals`].
    pub fn try_grouped_totals(&self) -> Result<Vec<Value>, EvalError> {
        use std::collections::HashMap;

        let mut currency_amounts: Vec<(Currency, Decimal)> = Vec::new();
        let mut unit_amounts: HashMap<_, Vec<(Decimal, &types::CompoundUnit)>> = HashMap::new();

        // Collect all values, tracking last used currency/unit
        // Skip lines that were consumed by continuations
        for lr in self
            .lines
            .iter()
            .filter(|lr| !lr.is_continuation_source && !lr.is_aggregate)
        {
            match &lr.value {
                Value::Currency { amount, currency } => {
                    currency_amounts.push((*currency, *amount));
                }
                Value::WithCompoundUnit { amount, unit } => {
                    unit_amounts
                        .entry(unit.dimensions)
                        .or_default()
                        .push((*amount, unit));
                }
                Value::Number(_)
                | Value::BaseNumber { .. }
                | Value::Percentage(_)
                | Value::Empty
                | Value::Error(_) => {}
            }
        }

        let mut result = Vec::new();

        // Sum all currencies, converting to the last used currency
        // Currencies that can't be converted are kept separate
        if let Some(&(target_currency, _)) = currency_amounts.last() {
            let mut total_in_target = Decimal::ZERO;
            let mut unconverted: HashMap<Currency, Decimal> = HashMap::new();

            for (currency, amount) in &currency_amounts {
                if *currency == target_currency {
                    total_in_target =
                        total_in_target
                            .checked_add(*amount)
                            .ok_or(EvalError::Overflow {
                                operation: "summing currency values",
                            })?;
                } else if let Some(rate) = self
                    .context
                    .rate_cache
                    .try_get_rate(*currency, target_currency)?
                {
                    let converted = amount.checked_mul(rate).ok_or(EvalError::Overflow {
                        operation: "converting currency totals",
                    })?;
                    total_in_target =
                        total_in_target
                            .checked_add(converted)
                            .ok_or(EvalError::Overflow {
                                operation: "summing currency values",
                            })?;
                } else {
                    // Can't convert - keep this currency separate instead of corrupting totals
                    let total = unconverted.entry(*currency).or_default();
                    *total = total.checked_add(*amount).ok_or(EvalError::Overflow {
                        operation: "summing unconverted currencies",
                    })?;
                }
            }

            if !total_in_target.is_zero() {
                result.push(Value::Currency {
                    amount: total_in_target,
                    currency: target_currency,
                });
            }

            // Add unconverted currencies as separate totals
            for (currency, amount) in unconverted {
                if !amount.is_zero() {
                    result.push(Value::Currency { amount, currency });
                }
            }
        }

        // Convert each value to the last unit before summing. This is required for
        // affine units such as Celsius and Fahrenheit, whose offsets are not additive.
        for amounts in unit_amounts.into_values() {
            let target_unit = amounts
                .last()
                .map(|(_, unit)| (*unit).clone())
                .expect("unit groups are never empty");
            let total = amounts
                .into_iter()
                .try_fold(Decimal::ZERO, |total, (amount, unit)| {
                    let converted = types::unit::try_convert(amount, unit, &target_unit)?
                        .ok_or_else(|| {
                            EvalError::InvalidOperands(format!(
                                "cannot convert {} to {}",
                                unit.symbol, target_unit.symbol
                            ))
                        })?;
                    total.checked_add(converted).ok_or(EvalError::Overflow {
                        operation: "summing unit values",
                    })
                })?;
            if !total.is_zero() {
                result.push(Value::WithCompoundUnit {
                    amount: total,
                    unit: target_unit,
                });
            }
        }

        // Sort results for consistent display order:
        // 1. Currencies first (by code)
        // 2. Units by dimensions, then symbol
        result.sort_by(|a, b| match (a, b) {
            // Currencies come first
            (Value::Currency { currency: c1, .. }, Value::Currency { currency: c2, .. }) => {
                c1.code().cmp(c2.code())
            }
            (Value::Currency { .. }, _) => std::cmp::Ordering::Less,
            (_, Value::Currency { .. }) => std::cmp::Ordering::Greater,

            // Units sorted by dimensions (length, mass, time, temperature, data, angle)
            (
                Value::WithCompoundUnit { unit: u1, .. },
                Value::WithCompoundUnit { unit: u2, .. },
            ) => {
                let d1 = &u1.dimensions;
                let d2 = &u2.dimensions;
                d1.length
                    .cmp(&d2.length)
                    .then(d1.mass.cmp(&d2.mass))
                    .then(d1.time.cmp(&d2.time))
                    .then(d1.temperature.cmp(&d2.temperature))
                    .then(d1.data.cmp(&d2.data))
                    .then(d1.angle.cmp(&d2.angle))
                    .then(u1.symbol.cmp(&u2.symbol)) // Final tiebreaker
            }

            _ => std::cmp::Ordering::Equal,
        });

        Ok(result)
    }

    /// Get all line results
    #[must_use]
    pub fn lines(&self) -> &[LineResult] {
        &self.lines
    }

    /// Replace engine state by evaluating a full document.
    pub fn evaluate_document(&mut self, content: &str) -> DocumentResult {
        self.clear();
        for line in content.lines() {
            self.eval(line);
        }
        DocumentResult {
            lines: self.lines.clone(),
            totals: self.grouped_totals(),
            variables: self.variables(),
        }
    }

    /// Append independent lines without clearing existing state.
    pub fn append_lines<'a>(
        &mut self,
        lines: impl IntoIterator<Item = &'a str>,
    ) -> Vec<LineResult> {
        let start = self.lines.len();
        for line in lines {
            self.eval(line);
        }
        self.lines[start..].to_vec()
    }

    /// Clear all lines and variables
    pub fn clear(&mut self) {
        self.lines.clear();
        self.rate_needs = RateNeeds::NONE;
        self.context.clear_variables();
    }

    /// Get all user-defined variables sorted by name (excludes 'total', '_', 'ANS', and 'ans')
    #[must_use]
    pub fn variables(&self) -> Vec<(String, Value)> {
        let mut variables: Vec<_> = self
            .context
            .variables
            .iter()
            .filter(|(name, _)| {
                *name != "total" && *name != "_" && *name != "ANS" && *name != "ans"
            })
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        variables.sort_by(|left, right| left.0.cmp(&right.0));
        variables
    }

    /// Set an exchange rate
    pub fn set_exchange_rate(&mut self, from: Currency, to: Currency, rate: Decimal) {
        self.context.set_exchange_rate(from, to, rate);
    }

    pub fn try_set_exchange_rate(
        &mut self,
        from: Currency,
        to: Currency,
        rate: Decimal,
    ) -> Result<(), EvalError> {
        self.context.try_set_exchange_rate(from, to, rate)
    }

    /// Rate families supplied by the last accepted response or cache file.
    pub fn rate_snapshot(&self) -> RateNeeds {
        self.context.rate_cache.snapshot
    }

    /// Apply raw rates from API response (delegates to rate cache)
    pub fn apply_raw_rates(
        &mut self,
        raw_rates: &std::collections::HashMap<String, Decimal>,
    ) -> Result<usize, RateError> {
        self.context.rate_cache.apply_raw_rates(raw_rates)
    }

    /// Save rates to file cache (delegates to rate cache)
    pub fn save_rates_to_cache(
        &self,
        raw_rates: &std::collections::HashMap<String, Decimal>,
    ) -> Result<(), RateError> {
        self.context.rate_cache.save_to_file(raw_rates)
    }

    /// Explicitly load a non-expired filesystem cache over deterministic defaults.
    pub fn load_rates_from_cache(&mut self) -> Result<bool, RateError> {
        self.context.rate_cache.load_from_file()
    }

    /// Like `load_rates_from_cache`, returning the age in seconds of the loaded rates.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_rates_from_cache_with_age(&mut self) -> Result<Option<u64>, RateError> {
        self.context.rate_cache.load_from_file_with_age()
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn rate_needs_follow_evaluation_not_spelling() {
        let mut engine = Engine::new();
        let fiat = RateNeeds {
            fiat: true,
            crypto: false,
        };
        for input in ["100 THB in MAD", "€50", "100 usd in eur", "2 + 2\n500 THB"] {
            engine.evaluate_document(input);
            assert_eq!(engine.rate_needs(), fiat, "{input}");
        }
        for input in [
            "1 CUP in L",
            "CUP",
            "1 * CUP",
            "1 L in CUP",
            "# 5 USD\n2 + 2 // BTC",
            "5 km in miles",
            "MAD = 7\n2 MAD",
        ] {
            engine.evaluate_document(input);
            assert_eq!(engine.rate_needs(), RateNeeds::NONE, "{input}");
        }
        assert_eq!(engine.line_rate_needs("2 MAD"), RateNeeds::NONE);
        assert!(matches!(engine.eval_preview("CUP"), Value::Error(_)));
        assert!(matches!(engine.eval_preview("1 * CUP"), Value::Error(_)));
        assert_eq!(engine.line_rate_needs("100 THB in MAD"), fiat);
        let _ = engine.eval_preview("1 btc in usd");
        assert_eq!(engine.rate_needs(), RateNeeds::NONE);
        engine.clear();
        assert_eq!(engine.line_rate_needs("2 MAD"), fiat);
        engine.eval("1 BTC");
        assert_eq!(
            engine.line_rate_needs("in USD"),
            RateNeeds {
                fiat: true,
                crypto: true
            }
        );
        assert!(engine.line_rate_needs("ANS").crypto);
        engine.eval("in USD");
        assert_eq!(engine.line_rate_needs("_"), fiat);
        assert_eq!(
            engine.rate_needs(),
            RateNeeds {
                fiat: true,
                crypto: true
            }
        );
    }

    #[test]
    fn preparation_only_materializes_actual_variable_reads() {
        let mut engine = Engine::new();
        engine.eval("100");
        for input in [
            "200 # total ANS",
            "(200 + 0) prose total ANS",
            "total = 200",
            "ANS = 200",
            "5 in total",
            "5 in ANS",
            "total(200)",
            "ANS(200)",
        ] {
            let prepared = engine.prepare_line(input);
            assert!(prepared.ast.is_ok(), "{input}");
            assert!(prepared.total.is_none(), "{input}");
            assert!(prepared.continuation_source.is_none(), "{input}");
            assert!(!prepared.is_aggregate, "{input}");
        }
        for input in ["sum(total)", "20% of total", "subtotal = total", "+ total"] {
            assert_eq!(
                engine.prepare_line(input).total,
                Some(Value::Number(decimal("100"))),
                "{input}"
            );
        }
    }

    #[test]
    fn test_engine_basic() {
        let mut engine = Engine::new();
        let result = engine.eval("10 + 20");
        assert_eq!(result.as_f64(), Some(30.0));
    }

    #[test]
    fn test_engine_variables() {
        let mut engine = Engine::new();
        engine.eval("x = 100");
        let result = engine.eval("x + 50");
        assert_eq!(result.as_f64(), Some(150.0));
    }

    #[test]
    fn test_engine_sum() {
        let mut engine = Engine::new();
        engine.eval("10");
        engine.eval("20");
        engine.eval("30");
        assert_eq!(engine.sum().as_f64(), Some(60.0));
    }

    #[test]
    fn test_grouped_totals() {
        let mut engine = Engine::new();
        // Set explicit rate for test: 1 USD = 0.92 EUR, so 1 EUR = 1.087 USD
        engine.set_exchange_rate(
            Currency::USD,
            Currency::EUR,
            Decimal::from_str("0.92").unwrap(),
        );

        engine.eval("$100");
        engine.eval("$50");
        engine.eval("€200"); // Last currency is EUR, so total should be in EUR
        engine.eval("1000 m");
        engine.eval("5 km"); // Last unit is km, so total should be in km
        engine.eval("42"); // Plain numbers are ignored in totals

        let totals = engine.grouped_totals();
        assert_eq!(totals.len(), 2); // EUR (all currencies), km (all lengths) - no plain numbers

        // All currencies converted to EUR (last used)
        // $150 = €138 (150 * 0.92) + €200 = €338
        let expected_eur = Decimal::from(338);
        assert!(totals.iter().any(|v| matches!(v,
            Value::Currency { amount, currency }
            if *currency == Currency::EUR && (*amount - expected_eur).abs() < Decimal::ONE
        )));

        // Length: 1000 m + 5 km = 1 km + 5 km = 6 km (last unit is km)
        let expected_km = Decimal::from(6);
        let tolerance = Decimal::from_str("0.01").unwrap();
        assert!(totals.iter().any(|v| matches!(v,
            Value::WithCompoundUnit { amount, unit }
            if unit.symbol == "km" && (*amount - expected_km).abs() < tolerance
        )));
    }

    #[test]
    fn test_grouped_totals_last_currency() {
        let mut engine = Engine::new();
        engine.set_exchange_rate(
            Currency::USD,
            Currency::EUR,
            Decimal::from_str("0.92").unwrap(),
        );

        engine.eval("€100");
        engine.eval("$50"); // Last is USD, so total in USD

        let totals = engine.grouped_totals();

        // €100 = $108.70 (100 / 0.92) + $50 = $158.70
        let expected_usd = Decimal::from_str("158.70").unwrap();
        assert!(totals.iter().any(|v| matches!(v,
            Value::Currency { amount, currency }
            if *currency == Currency::USD && (*amount - expected_usd).abs() < Decimal::ONE
        )));
    }

    #[test]
    fn test_continuation_basic() {
        let mut engine = Engine::new();
        assert_eq!(engine.eval("10").as_f64(), Some(10.0));
        assert_eq!(engine.eval("+ 5").as_f64(), Some(15.0));
        assert_eq!(engine.eval("* 2").as_f64(), Some(30.0));
        assert_eq!(engine.eval("/ 3").as_f64(), Some(10.0));
        assert_eq!(engine.eval("- 2").as_f64(), Some(8.0));
    }

    #[test]
    fn test_continuation_with_currency() {
        let mut engine = Engine::new();
        let result = engine.eval("$100");
        assert!(matches!(result, Value::Currency { .. }));

        let result = engine.eval("- 10");
        assert!(matches!(result, Value::Currency { amount, currency }
            if currency == Currency::USD && (amount - Decimal::from(90)).abs() < Decimal::ONE
        ));

        let result = engine.eval("+ $20");
        assert!(matches!(result, Value::Currency { amount, currency }
            if currency == Currency::USD && (amount - Decimal::from(110)).abs() < Decimal::ONE
        ));
    }

    #[test]
    fn test_continuation_conversion() {
        let mut engine = Engine::new();
        engine.set_exchange_rate(
            Currency::USD,
            Currency::EUR,
            Decimal::from_str("0.92").unwrap(),
        );

        engine.eval("$100");
        let result = engine.eval("in EUR");
        assert!(matches!(result, Value::Currency { amount, currency }
            if currency == Currency::EUR && (amount - Decimal::from(92)).abs() < Decimal::ONE
        ));
    }

    #[test]
    fn test_continuation_unit_conversion() {
        let mut engine = Engine::new();
        engine.eval("5 km");
        let result = engine.eval("to m");
        assert!(matches!(result, Value::WithCompoundUnit { amount, unit }
            if unit.symbol == "m" && (amount - Decimal::from(5000)).abs() < Decimal::ONE
        ));
    }

    #[test]
    fn test_underscore_variable() {
        let mut engine = Engine::new();
        engine.eval("42");
        assert_eq!(engine.eval("_ + 8").as_f64(), Some(50.0));
        assert_eq!(engine.eval("_ * 2").as_f64(), Some(100.0));
    }

    #[test]
    fn test_ans_alias() {
        let mut engine = Engine::new();
        engine.eval("42");
        // ANS works same as _
        assert_eq!(engine.eval("ANS + 8").as_f64(), Some(50.0));
        // case insensitive
        assert_eq!(engine.eval("ans * 2").as_f64(), Some(100.0));
        // Can assign from ANS
        engine.eval("result = ANS");
        assert_eq!(engine.eval("result").as_f64(), Some(100.0));
    }

    #[test]
    fn test_continuation_negative_vs_subtract() {
        let mut engine = Engine::new();

        // Negative number (no previous result)
        assert_eq!(engine.eval("-5").as_f64(), Some(-5.0));

        // With previous result, continuation wins (subtraction)
        engine.clear();
        engine.eval("100");
        assert_eq!(engine.eval("-5").as_f64(), Some(95.0)); // 100 - 5

        // Same with space: no distinction
        engine.clear();
        engine.eval("100");
        assert_eq!(engine.eval("- 5").as_f64(), Some(95.0)); // 100 - 5
    }

    #[test]
    fn test_continuation_skips_empty() {
        let mut engine = Engine::new();
        engine.eval("100");
        engine.eval(""); // Empty line
        engine.eval("# comment"); // Comment (evaluates to Empty)
        assert_eq!(engine.eval("+ 50").as_f64(), Some(150.0));
    }

    #[test]
    fn test_empty_line_returns_empty() {
        let mut engine = Engine::new();
        engine.eval("100");
        let result = engine.eval(""); // Empty line should return Empty, not 100
        assert!(
            result.is_empty(),
            "Empty line should return Value::Empty, got {:?}",
            result
        );

        let result2 = engine.eval("   "); // Whitespace-only line
        assert!(
            result2.is_empty(),
            "Whitespace line should return Value::Empty, got {:?}",
            result2
        );
    }

    #[test]
    fn test_continuation_power() {
        let mut engine = Engine::new();
        engine.eval("2");
        assert_eq!(engine.eval("^ 10").as_f64(), Some(1024.0));
    }

    #[test]
    fn test_continuation_totals_not_double_counted() {
        let mut engine = Engine::new();
        engine.eval("100");
        engine.eval("- 5"); // Marks 100 as consumed, result is 95

        // Sum should be 95, not 195
        assert_eq!(engine.sum().as_f64(), Some(95.0));
    }

    #[test]
    fn test_continuation_chain_totals() {
        let mut engine = Engine::new();
        engine.eval("$100");
        engine.eval("+ $50"); // 150, marks 100 as consumed
        engine.eval("* 2"); // 300, marks 150 as consumed

        let totals = engine.grouped_totals();
        assert_eq!(totals.len(), 1);

        // Should only have $300, not $100 + $150 + $300 = $550
        assert!(matches!(&totals[0],
            Value::Currency { amount, currency }
            if *currency == Currency::USD && (*amount - Decimal::from(300)).abs() < Decimal::ONE
        ));
    }

    #[test]
    fn test_continuation_source_flag() {
        let mut engine = Engine::new();
        engine.eval("100");
        engine.eval("+ 50");

        let lines = engine.lines();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].is_continuation_source); // 100 was consumed
        assert!(!lines[1].is_continuation_source); // 150 is final
    }

    #[test]
    fn test_standalone_values_not_consumed() {
        let mut engine = Engine::new();
        engine.eval("100");
        engine.eval("200"); // Standalone number, not continuation

        let lines = engine.lines();
        // "_ 200" doesn't parse as valid expression, so falls back to "200"
        // 100 should NOT be marked as consumed
        assert!(!lines[0].is_continuation_source);
        assert!(!lines[1].is_continuation_source);

        // Sum should be 300
        assert_eq!(engine.sum().as_f64(), Some(300.0));
    }

    // =========================================================================
    // REAL-WORLD CONTINUATION TOTALS TESTS
    // These mirror actual usage patterns from example.numr
    // =========================================================================

    /// Freelance calculation: hours * rate, then subtract tax
    /// Pattern: techcorp_hours * techcorp_rate, then - 25%
    #[test]
    fn test_freelance_calculation_totals() {
        let mut engine = Engine::new();

        // techcorp: 45h * $85 = $3825 gross
        engine.eval("techcorp_hours = 45"); // Plain number, not in currency totals
        engine.eval("techcorp_rate = 85 usd"); // $85 - standalone, counted
        engine.eval("techcorp_gross = techcorp_hours * techcorp_rate"); // $3825
        engine.eval("- 25%"); // Tax deduction: $3825 - 25% = $2868.75, consumes gross
        engine.eval("techcorp_net = _"); // $2868.75, consumes previous

        let totals = engine.grouped_totals();

        // Totals include:
        // - techcorp_rate ($85) - standalone rate definition, used via variable
        // - techcorp_net ($2868.75) - final result after continuation chain
        // NOT included:
        // - techcorp_gross ($3825) - consumed by "- 25%"
        // - "- 25%" intermediate ($2868.75) - consumed by "techcorp_net = _"
        assert_eq!(totals.len(), 1);
        let amount = totals[0].as_decimal().unwrap();
        let expected = Decimal::from(85) + Decimal::from_str("2868.75").unwrap();
        assert!(
            (amount - expected).abs() < Decimal::ONE,
            "Expected ~$2953.75, got {amount}"
        );
    }

    /// Simple addition chain: $2200 + $400
    /// Pattern from example.numr: startup income
    #[test]
    fn test_simple_addition_chain_totals() {
        let mut engine = Engine::new();

        engine.eval("$2200");
        engine.eval("+ $400");
        engine.eval("startup_total = _");

        let totals = engine.grouped_totals();

        // Should only count startup_total ($2600)
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].as_decimal(), Some(Decimal::from(2600)));
    }

    /// SaaS annual calculation: monthly * 12
    #[test]
    fn test_multiply_chain_totals() {
        let mut engine = Engine::new();

        engine.eval("saas_mrr = 340 usd");
        engine.eval("* 12");
        engine.eval("saas_annual = _");

        let totals = engine.grouped_totals();

        // Should only count saas_annual ($4080)
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].as_decimal(), Some(Decimal::from(4080)));
    }

    /// Hosting costs: multiple additions then multiply
    /// Pattern: 127 usd + 48 usd * 12
    #[test]
    fn test_multi_step_chain_totals() {
        let mut engine = Engine::new();

        engine.eval("127 usd");
        engine.eval("+ 48 usd"); // = 175
        engine.eval("* 12"); // = 2100
        engine.eval("hosting_annual = _");

        let totals = engine.grouped_totals();

        // Should only count hosting_annual ($2100)
        // Not: 127 + 175 + 2100 + 2100 = 4502
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].as_decimal(), Some(Decimal::from(2100)));
    }

    /// Multiple independent values plus one chain
    /// Some lines are standalone, some are continuations
    #[test]
    fn test_mixed_standalone_and_continuation() {
        let mut engine = Engine::new();

        // Standalone values
        engine.eval("rent = 1850 usd");
        engine.eval("gym = 50 usd");

        // Chain
        engine.eval("$100");
        engine.eval("+ $50"); // = 150
        engine.eval("bonus = _");

        // Another standalone
        engine.eval("groceries = 200 usd");

        let totals = engine.grouped_totals();

        // Total should be: rent(1850) + gym(50) + bonus(150) + groceries(200) = 2250
        // NOT: 1850 + 50 + 100 + 150 + 150 + 200 = 2500
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].as_decimal(), Some(Decimal::from(2250)));
    }

    /// Job offer calculation: base + bonus - tax
    /// Pattern from example.numr
    #[test]
    fn test_job_offer_calculation() {
        let mut engine = Engine::new();
        engine.set_exchange_rate(Currency::USD, Currency::RUB, Decimal::from(92));

        engine.eval("85000 rub"); // Base salary
        engine.eval("+ 15%"); // Plus 15% bonus = 97750
        engine.eval("- 13%"); // Minus 13% tax = 85042.5
        engine.eval("take_home = _");

        let totals = engine.grouped_totals();

        // Should only count take_home
        assert_eq!(totals.len(), 1);
        let amount = totals[0].as_decimal().unwrap();
        assert!(
            (amount - Decimal::from_str("85042.5").unwrap()).abs() < Decimal::ONE,
            "Expected ~85042.5 RUB, got {amount}"
        );
    }

    /// Unit conversion continuation: 5 km, to miles
    #[test]
    fn test_unit_conversion_continuation_totals() {
        let mut engine = Engine::new();

        engine.eval("flight = 9500 km");
        engine.eval("to miles");

        let totals = engine.grouped_totals();

        // Should only count the miles result, not km + miles
        assert_eq!(totals.len(), 1);
        let amount = totals[0].as_decimal().unwrap();
        // 9500 km ≈ 5903 miles
        assert!(
            (amount - Decimal::from_str("5903.4").unwrap()).abs() < Decimal::from(1),
            "Expected ~5903 miles, got {amount}"
        );
    }

    /// Currency conversion continuation: $100 in EUR
    #[test]
    fn test_currency_conversion_continuation_totals() {
        let mut engine = Engine::new();
        engine.set_exchange_rate(
            Currency::USD,
            Currency::EUR,
            Decimal::from_str("0.92").unwrap(),
        );

        engine.eval("$100");
        engine.eval("in EUR");

        let totals = engine.grouped_totals();

        // Should only count EUR result, not $100 + €92
        assert_eq!(totals.len(), 1);
        assert!(matches!(&totals[0],
            Value::Currency { amount, currency }
            if *currency == Currency::EUR && (*amount - Decimal::from(92)).abs() < Decimal::ONE
        ));
    }

    /// Multiple separate chains don't interfere
    #[test]
    fn test_multiple_separate_chains() {
        let mut engine = Engine::new();

        // First chain
        engine.eval("$100");
        engine.eval("+ $50");
        engine.eval("first = _"); // = 150

        // Second chain (separate)
        engine.eval("$200");
        engine.eval("* 2");
        engine.eval("second = _"); // = 400

        let totals = engine.grouped_totals();

        // Should be first(150) + second(400) = 550
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].as_decimal(), Some(Decimal::from(550)));
    }

    /// Percentage operations in chain
    #[test]
    fn test_percentage_chain_totals() {
        let mut engine = Engine::new();

        engine.eval("$1000");
        engine.eval("+ 10%"); // = 1100
        engine.eval("- 5%"); // = 1045
        engine.eval("final = _");

        let totals = engine.grouped_totals();

        // Should only count final ($1045)
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].as_decimal(), Some(Decimal::from(1045)));
    }
}
