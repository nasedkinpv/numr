//! Expression evaluation: variables, conversions and the walk over the syntax tree.
//! Operators live in `ops`, built-in functions in `functions`.

mod functions;
mod ops;

use std::collections::HashMap;

use rust_decimal::prelude::FromPrimitive;
use rust_decimal::Decimal;

use crate::cache::RateCache;
use crate::crypto::CryptoNames;
use crate::error::EvalError;
use crate::parser::{Ast, Expr};
use crate::types::{unit, Currency, NumberBase, Value};

/// Evaluation context with variables and rates
#[derive(Clone)]
pub struct EvalContext {
    pub(crate) variables: HashMap<String, Value>,
    pub(crate) rate_cache: RateCache,
    pub(crate) crypto: CryptoNames,
}

impl EvalContext {
    #[must_use]
    pub fn new() -> Self {
        Self {
            variables: HashMap::new(),
            rate_cache: RateCache::default(),
            crypto: CryptoNames::default(),
        }
    }

    /// The currency a bare word names when no variable or constant shadows it.
    pub(crate) fn currency_identifier(&self, name: &str) -> Option<Currency> {
        Currency::iso_identifier(name).or_else(|| self.crypto.get(name))
    }

    /// The currency a conversion target names; registered crypto never shares a unit name.
    pub(crate) fn conversion_target(&self, target: &str) -> Option<Currency> {
        Currency::conversion_target(target).or_else(|| self.crypto.get(target))
    }

    /// Set exchange rates (for testing or offline mode)
    pub fn set_exchange_rate(&mut self, from: Currency, to: Currency, rate: Decimal) {
        self.rate_cache.set_rate(from, to, rate);
    }

    pub fn try_set_exchange_rate(
        &mut self,
        from: Currency,
        to: Currency,
        rate: Decimal,
    ) -> Result<(), EvalError> {
        self.rate_cache.try_set_rate(from, to, rate)
    }

    /// Get a variable value
    #[must_use]
    pub fn get_variable(&self, name: &str) -> Option<&Value> {
        self.variables.get(name)
    }

    /// Set a variable
    pub fn set_variable(&mut self, name: String, value: Value) {
        self.variables.insert(name, value);
    }

    /// Clear all variables
    pub fn clear_variables(&mut self) {
        self.variables.clear();
    }
}

impl Default for EvalContext {
    fn default() -> Self {
        Self::new()
    }
}

/// Evaluate an AST node
pub fn evaluate(ast: &Ast, ctx: &mut EvalContext) -> Value {
    let result = match ast {
        Ast::Empty => Ok(Value::Empty),
        Ast::Assignment { name, expr } => eval_expr(expr, ctx).inspect(|value| {
            ctx.set_variable(name.clone(), value.clone());
        }),
        Ast::Expression(expr) => eval_expr(expr, ctx),
    };
    result.unwrap_or_else(Value::Error)
}

/// The first error in evaluation order is the result of the whole expression.
fn eval_expr(expr: &Expr, ctx: &EvalContext) -> Result<Value, EvalError> {
    match expr {
        Expr::Number(n) => Ok(Value::Number(*n)),
        Expr::Percentage(p) => Ok(Value::Percentage(*p)),
        Expr::Currency { amount, currency } => Ok(Value::currency(*amount, *currency)),
        Expr::WithCompoundUnit { amount, unit } => {
            Ok(Value::with_compound_unit(*amount, unit.clone()))
        }

        Expr::Variable(name) => eval_variable(name, ctx),

        Expr::BinaryOp { op, left, right } => {
            let left = eval_expr(left, ctx)?;
            let right = eval_expr(right, ctx)?;
            ops::eval_binary_op(*op, &left, &right, ctx)
        }

        Expr::PercentageOf { percentage, value } => {
            let value = eval_expr(value, ctx)?;
            let amount = match value {
                Value::Number(amount)
                | Value::Currency { amount, .. }
                | Value::WithCompoundUnit { amount, .. } => amount,
                _ => return Err("Cannot calculate percentage of this value".into()),
            };
            checked(amount.checked_mul(*percentage), "calculating a percentage")
                .map(|amount| value.with_scaled_amount(amount))
        }

        Expr::Conversion { value, target_unit } => {
            eval_conversion(eval_expr(value, ctx)?, target_unit, ctx)
        }

        Expr::FunctionCall { name, args } => {
            let args = args
                .iter()
                .map(|arg| eval_expr(arg, ctx))
                .collect::<Result<Vec<_>, _>>()?;
            functions::eval_function(name, &args)
        }
    }
}

/// The result of a checked operation, or an overflow error naming the operation.
pub(crate) fn checked<T>(result: Option<T>, operation: &'static str) -> Result<T, EvalError> {
    result.ok_or(EvalError::Overflow { operation })
}

fn eval_variable(name: &str, ctx: &EvalContext) -> Result<Value, EvalError> {
    if let Some(value) = ctx.get_variable(name) {
        return match value {
            Value::Error(error) => Err(error.clone()),
            value => Ok(value.clone()),
        };
    }
    math_constant(name)
        // An uppercase ISO code that is not a variable or constant: `500 THB`
        // parses as 500 × THB, and THB stands for one unit of the currency.
        // The same goes for a cryptocurrency configured on this engine.
        .or_else(|| {
            ctx.currency_identifier(name)
                .map(|currency| Value::currency(Decimal::ONE, currency))
        })
        .ok_or_else(|| EvalError::UnknownVariable(name.to_string()))
}

fn math_constant(name: &str) -> Option<Value> {
    let value = match name.to_lowercase().as_str() {
        "pi" => std::f64::consts::PI,
        "e" => std::f64::consts::E,
        "phi" => 1.618_033_988_749_895,
        _ => return None,
    };
    Decimal::from_f64(value).map(Value::Number)
}

fn convert_currency(
    amount: Decimal,
    currency: Currency,
    target: Currency,
    ctx: &EvalContext,
) -> Result<Value, EvalError> {
    if currency == target {
        return Ok(Value::currency(amount, target));
    }
    let rate = ctx
        .rate_cache
        .try_get_rate(currency, target)?
        .ok_or_else(|| {
            EvalError::Message(format!("No exchange rate for {currency} to {target}"))
        })?;
    checked(amount.checked_mul(rate), "converting currency")
        .map(|amount| Value::currency(amount, target))
}

fn eval_conversion(value: Value, target: &str, ctx: &EvalContext) -> Result<Value, EvalError> {
    if let Some(base) = NumberBase::parse(target) {
        return eval_number_base_conversion(&value, base);
    }

    if let Some(target_currency) = ctx.conversion_target(target) {
        if let Value::Currency { amount, currency } = value {
            return convert_currency(amount, currency, target_currency, ctx);
        }
    }

    // Try as unit (simple or compound)
    if let Some(target_unit) = unit::parse_unit(target) {
        match value {
            Value::WithCompoundUnit { amount, unit } => {
                let converted =
                    unit::try_convert(amount, &unit, &target_unit)?.ok_or_else(|| {
                        EvalError::Message(format!(
                            "Cannot convert {} to {}",
                            unit.symbol, target_unit.symbol
                        ))
                    })?;
                return Ok(Value::with_compound_unit(converted, target_unit));
            }
            // Plain number → attach unit (e.g., "18.39 in months" → "18.39 months")
            // Currency ratio → attach unit (e.g., "usd/usd in months")
            Value::Number(amount) | Value::Currency { amount, .. } => {
                return Ok(Value::with_compound_unit(amount, target_unit))
            }
            _ => {}
        }
    }

    Err(EvalError::UnknownTarget(target.to_string()))
}

fn eval_number_base_conversion(value: &Value, base: NumberBase) -> Result<Value, EvalError> {
    let amount = plain_decimal(value).ok_or("Base conversion requires a plain integer number")?;
    if !amount.fract().is_zero() {
        return Err("Base conversion requires an integer".into());
    }
    Ok(Value::with_base(amount, base))
}

/// The amount of a value without a currency, unit or percent sign.
fn plain_decimal(value: &Value) -> Option<Decimal> {
    match value {
        Value::Number(value) | Value::BaseNumber { amount: value, .. } => Some(*value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_line;

    fn eval_str(input: &str) -> Value {
        let mut ctx = EvalContext::new();
        let ast = parse_line(input).unwrap();
        evaluate(&ast, &mut ctx)
    }

    fn eval_with_ctx(input: &str, ctx: &mut EvalContext) -> Value {
        let ast = parse_line(input).unwrap();
        evaluate(&ast, ctx)
    }

    fn assert_close(input: &str, expected: f64) {
        let actual = eval_str(input).as_f64().unwrap();
        assert!(
            (actual - expected).abs() < 1e-10,
            "{input}: {actual} != {expected}"
        );
    }

    // ========================================
    // Basic Arithmetic Operations
    // ========================================

    #[test]
    fn test_basic_arithmetic() {
        assert_eq!(eval_str("10 + 20").as_f64(), Some(30.0));
        assert_eq!(eval_str("100 - 25").as_f64(), Some(75.0));
        assert_eq!(eval_str("6 * 7").as_f64(), Some(42.0));
        assert_eq!(eval_str("100 / 4").as_f64(), Some(25.0));
    }

    #[test]
    fn test_division_by_zero() {
        let result = eval_str("10 / 0");
        assert!(result.is_error());
    }

    #[test]
    fn test_negative_numbers() {
        assert_eq!(eval_str("-5 + 10").as_f64(), Some(5.0));
        assert_eq!(eval_str("10 + -5").as_f64(), Some(5.0));
        assert_eq!(eval_str("-5 * -3").as_f64(), Some(15.0));
    }

    #[test]
    fn test_decimal_arithmetic() {
        assert_eq!(eval_str("1.5 + 2.5").as_f64(), Some(4.0));
        assert_eq!(eval_str("10.5 / 2").as_f64(), Some(5.25));
    }

    // ========================================
    // Percentage Operations
    // ========================================

    #[test]
    fn test_percentage_of() {
        assert_eq!(eval_str("20% of 150").as_f64(), Some(30.0));
    }

    #[test]
    fn test_percentage_addition() {
        // 100 + 20% = 120 (add 20% of the base)
        assert_eq!(eval_str("100 + 20%").as_f64(), Some(120.0));
    }

    #[test]
    fn test_percentage_subtraction() {
        // 100 - 20% = 80 (subtract 20% of the base)
        assert_eq!(eval_str("100 - 20%").as_f64(), Some(80.0));
    }

    #[test]
    fn test_percentage_multiplication() {
        // 100 * 50% = 50 (multiply by 0.5)
        assert_eq!(eval_str("100 * 50%").as_f64(), Some(50.0));
    }

    #[test]
    fn test_percentage_division() {
        // 100 / 50% = 200 (divide by 0.5)
        assert_eq!(eval_str("100 / 50%").as_f64(), Some(200.0));
    }

    // ========================================
    // Power Operations
    // ========================================

    #[test]
    fn test_power_basic() {
        assert_eq!(eval_str("2 ^ 3").as_f64(), Some(8.0));
        assert_eq!(eval_str("3 ^ 2").as_f64(), Some(9.0));
    }

    #[test]
    fn test_power_right_associativity() {
        // 2^3^2 should be 2^(3^2) = 2^9 = 512, not (2^3)^2 = 64
        assert_eq!(eval_str("2 ^ 3 ^ 2").as_f64(), Some(512.0));
    }

    // ========================================
    // Currency Operations
    // ========================================

    #[test]
    fn test_currency_addition() {
        let result = eval_str("$100 + $50");
        assert!(matches!(result, Value::Currency { .. }));
        assert_eq!(result.as_f64(), Some(150.0));
    }

    #[test]
    fn test_currency_subtraction() {
        let result = eval_str("$100 - $30");
        assert!(matches!(result, Value::Currency { .. }));
        assert_eq!(result.as_f64(), Some(70.0));
    }

    #[test]
    fn test_currency_multiply_by_number() {
        let result = eval_str("$50 * 3");
        assert!(matches!(result, Value::Currency { .. }));
        assert_eq!(result.as_f64(), Some(150.0));
    }

    #[test]
    fn test_number_multiply_currency() {
        let result = eval_str("3 * $50");
        assert!(matches!(result, Value::Currency { .. }));
        assert_eq!(result.as_f64(), Some(150.0));
    }

    #[test]
    fn test_currency_percentage_of() {
        let result = eval_str("20% of $100");
        assert!(matches!(result, Value::Currency { .. }));
        assert_eq!(result.as_f64(), Some(20.0));
    }

    #[test]
    fn test_currency_add_percentage() {
        // $100 + 10% = $110
        let result = eval_str("$100 + 10%");
        assert!(matches!(result, Value::Currency { .. }));
        assert_eq!(result.as_f64(), Some(110.0));
    }

    // ========================================
    // Unit Operations
    // ========================================

    #[test]
    fn test_unit_addition() {
        let result = eval_str("5 km + 3 km");
        assert!(
            matches!(result, Value::WithCompoundUnit { .. }),
            "Expected unit value, got {:?}",
            result
        );
        assert_eq!(result.as_f64(), Some(8.0));
    }

    #[test]
    fn test_unit_subtraction() {
        let result = eval_str("10 kg - 3 kg");
        assert!(
            matches!(result, Value::WithCompoundUnit { .. }),
            "Expected unit value, got {:?}",
            result
        );
        assert_eq!(result.as_f64(), Some(7.0));
    }

    #[test]
    fn test_unit_multiply_by_number() {
        let result = eval_str("5 km * 2");
        assert!(matches!(result, Value::WithCompoundUnit { .. }));
        assert_eq!(result.as_f64(), Some(10.0));
    }

    #[test]
    fn test_unit_divide_by_number() {
        let result = eval_str("10 km / 2");
        assert!(matches!(result, Value::WithCompoundUnit { .. }));
        assert_eq!(result.as_f64(), Some(5.0));
    }

    #[test]
    fn test_unit_division_to_number() {
        // 10 km / 5 km = 2 (dimensionless)
        let result = eval_str("10 km / 5 km");
        assert!(matches!(result, Value::Number(_)));
        assert_eq!(result.as_f64(), Some(2.0));
    }

    #[test]
    fn test_unit_times_currency() {
        // 8h * $50 = $400 (hours times hourly rate)
        let result = eval_str("8h * $50");
        assert!(matches!(result, Value::Currency { .. }));
        assert_eq!(result.as_f64(), Some(400.0));
    }

    // ========================================
    // Variable Operations
    // ========================================

    #[test]
    fn test_variable_assignment() {
        let mut ctx = EvalContext::new();
        eval_with_ctx("x = 10", &mut ctx);
        let result = eval_with_ctx("x + 5", &mut ctx);
        assert_eq!(result.as_f64(), Some(15.0));
    }

    #[test]
    fn test_variable_undefined() {
        let result = eval_str("undefined_var + 5");
        assert!(result.is_error());
    }

    #[test]
    fn test_variable_with_currency() {
        let mut ctx = EvalContext::new();
        eval_with_ctx("price = $100", &mut ctx);
        let result = eval_with_ctx("price + $50", &mut ctx);
        assert!(matches!(result, Value::Currency { .. }));
        assert_eq!(result.as_f64(), Some(150.0));
    }

    // ========================================
    // Function Calls
    // ========================================

    #[test]
    fn test_function_sum() {
        assert_eq!(eval_str("sum(1, 2, 3)").as_f64(), Some(6.0));
    }

    #[test]
    fn test_function_avg() {
        assert_eq!(eval_str("avg(10, 20, 30)").as_f64(), Some(20.0));
    }

    #[test]
    fn test_function_min() {
        assert_eq!(eval_str("min(5, 2, 8)").as_f64(), Some(2.0));
    }

    #[test]
    fn test_function_max() {
        assert_eq!(eval_str("max(5, 2, 8)").as_f64(), Some(8.0));
    }

    #[test]
    fn test_function_abs() {
        assert_eq!(eval_str("abs(-5)").as_f64(), Some(5.0));
        assert_eq!(eval_str("abs(5)").as_f64(), Some(5.0));
    }

    #[test]
    fn test_function_round() {
        assert_eq!(eval_str("round(3.7)").as_f64(), Some(4.0));
        assert_eq!(eval_str("round(3.2)").as_f64(), Some(3.0));
    }

    #[test]
    fn test_function_floor() {
        assert_eq!(eval_str("floor(3.9)").as_f64(), Some(3.0));
    }

    #[test]
    fn test_function_ceil() {
        assert_eq!(eval_str("ceil(3.1)").as_f64(), Some(4.0));
    }

    #[test]
    fn test_function_sqrt() {
        assert_eq!(eval_str("sqrt(16)").as_f64(), Some(4.0));
        assert_eq!(eval_str("sqrt(9)").as_f64(), Some(3.0));
    }

    #[test]
    fn test_function_sqrt_negative() {
        let result = eval_str("sqrt(-4)");
        assert!(result.is_error());
    }

    #[test]
    fn test_more_math_functions() {
        assert_close("sin(pi / 2)", 1.0);
        assert_close("cos(0)", 1.0);
        assert_close("tan(pi / 4)", 1.0);
        assert_close("sinh(0)", 0.0);
        assert_close("cosh(0)", 1.0);
        assert_close("tanh(0)", 0.0);
        assert_close("exp(1)", std::f64::consts::E);
        assert_close("ln(e)", 1.0);
        assert_close("log(100)", 2.0);
        assert_close("log_y(2, 8)", 3.0);
        assert_eq!(eval_str("factorial(5)").as_f64(), Some(120.0));
        assert_eq!(eval_str("mod(10, 3)").as_f64(), Some(1.0));
    }

    #[test]
    fn test_median_and_clamp_functions() {
        assert_eq!(eval_str("median(3, 1, 2)").as_f64(), Some(2.0));
        assert_eq!(eval_str("median(1, 4, 2, 3)").as_f64(), Some(2.5));
        assert_eq!(eval_str("clamp(120, 0, 100)").as_f64(), Some(100.0));
        assert_eq!(eval_str("clamp(-5, 0, 100)").as_f64(), Some(0.0));
        assert_eq!(eval_str("clamp(40, 0, 100)").as_f64(), Some(40.0));

        assert!(eval_str("median()").is_error());
        assert!(eval_str("clamp(1, 10, 0)").is_error());
        assert!(eval_str("clamp(1, 2)").is_error());
    }

    #[test]
    fn test_degree_radian_conversion_composes_with_trigonometry() {
        assert_close("deg(pi)", 180.0);
        assert_close("rad(180)", std::f64::consts::PI);
        assert_close("sin(rad(90))", 1.0);
        assert_close("cos(rad(180))", -1.0);

        assert!(eval_str("rad()").is_error());
        assert!(eval_str("deg(1, 2)").is_error());
    }

    #[test]
    fn test_angle_units_convert_and_work_with_trigonometry() {
        assert_close("90 deg to rad", std::f64::consts::FRAC_PI_2);
        assert_close("3.141592653589793 rad to deg", 180.0);
        assert_close("sin(90deg)", 1.0);
        assert_close("cos(180 deg)", -1.0);
        assert_eq!(eval_str("180 degrees").to_string(), "180°");
        assert_eq!(eval_str("1 radian").to_string(), "1 rad");
    }

    #[test]
    fn test_new_math_functions_do_not_strip_unrelated_types() {
        assert!(eval_str("90 deg to m").is_error());
        assert!(eval_str("sin(1 m)").is_error());
        assert!(eval_str("deg(1 m)").is_error());
        assert!(eval_str("median(1, 2 m)").is_error());
        assert!(eval_str("clamp($5, 0, 10)").is_error());
    }

    #[test]
    fn test_math_constants() {
        assert_close("pi", std::f64::consts::PI);
        assert_close("e", std::f64::consts::E);
        assert_close("phi", 1.618033988749895);
    }

    #[test]
    fn test_math_functions_with_existing_parser_features() {
        assert_close("sin(pi / 2) + 20% of 100", 21.0);
        assert_eq!(eval_str("round(2 km in m)").as_f64(), Some(2000.0));
        assert_eq!(
            eval_str("sum(1, mod(10, 3), factorial(3))").as_f64(),
            Some(8.0)
        );

        let mut ctx = EvalContext::new();
        assert_eq!(eval_with_ctx("pi = 3", &mut ctx).as_f64(), Some(3.0));
        assert_eq!(eval_with_ctx("pi", &mut ctx).as_f64(), Some(3.0));
    }

    #[test]
    fn test_function_unknown() {
        let result = eval_str("unknown_func(1, 2)");
        assert!(result.is_error());
    }

    // ========================================
    // Complex Expressions
    // ========================================

    #[test]
    fn test_mixed_operations() {
        // Test operator precedence: 2 + 3 * 4 = 2 + 12 = 14
        assert_eq!(eval_str("2 + 3 * 4").as_f64(), Some(14.0));
    }

    #[test]
    fn test_parentheses() {
        // (2 + 3) * 4 = 5 * 4 = 20
        assert_eq!(eval_str("(2 + 3) * 4").as_f64(), Some(20.0));
    }

    #[test]
    fn test_nested_parentheses() {
        // ((1 + 2) * (3 + 4)) = 3 * 7 = 21
        assert_eq!(eval_str("((1 + 2) * (3 + 4))").as_f64(), Some(21.0));
    }

    #[test]
    fn test_chained_operations() {
        // 100 / 4 / 5 = 25 / 5 = 5 (left-to-right for same precedence)
        assert_eq!(eval_str("100 / 4 / 5").as_f64(), Some(5.0));
    }
}
