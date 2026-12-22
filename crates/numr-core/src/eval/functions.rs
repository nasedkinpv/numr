//! Built-in functions. Their names are listed in `catalog::BUILTIN_FUNCTIONS`.

use rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use rust_decimal::{Decimal, MathematicalOps};

use super::{checked, plain_decimal};
use crate::error::EvalError;
use crate::types::{unit, DecimalPlaces, Value};

pub(super) fn eval_function(name: &str, args: &[Value]) -> Result<Value, EvalError> {
    let error = |message: &str| EvalError::Message(format!("{name} {message}"));

    // NOTE: as_decimal() strips Currency/Unit types. Aggregates like sum($100, $200)
    // return a plain number, not a currency. Supporting typed aggregates would require
    // checking all args share the same type and preserving it in the result.
    let numbers = || args.iter().filter_map(Value::as_decimal);
    let sum = || {
        numbers().try_fold(Decimal::ZERO, |sum, value| {
            checked(sum.checked_add(value), "summing values")
        })
    };
    let single = || match args {
        [value] => Ok(value),
        _ => Err(error("requires exactly one argument")),
    };
    let number = || {
        single()?
            .as_decimal()
            .ok_or_else(|| error("requires a number"))
    };
    let from_f64 = |value| Decimal::from_f64(value).ok_or_else(|| error("failed"));
    let float = |f: fn(f64) -> f64| {
        let value = number()?.to_f64();
        from_f64(f(value.ok_or_else(|| error("requires a number"))?))
    };
    let plain_float = |f: fn(f64) -> f64| {
        let value = plain_decimal(single()?).and_then(|value| value.to_f64());
        from_f64(f(value.ok_or_else(|| error("requires a plain number"))?))
    };
    let angle = |f: fn(f64) -> f64| from_f64(f(angle_in_radians(single()?)?));

    let result = match name.to_lowercase().as_str() {
        // Aggregate functions
        "sum" | "total" | "avg" | "average" if numbers().next().is_none() => {
            Err(error("requires at least one value"))
        }
        "sum" | "total" => sum(),
        "avg" | "average" => checked(
            sum()?.checked_div(Decimal::from(numbers().count())),
            "averaging values",
        ),
        "min" => numbers().min().ok_or("No values for min".into()),
        "max" => numbers().max().ok_or("No values for max".into()),
        "median" => median(args),
        "clamp" => clamp(args),

        // Single-value math functions
        "abs" => number().map(|n| n.abs()),
        "round" => round(args),
        "floor" => number().map(|n| n.floor()),
        "ceil" => number().map(|n| n.ceil()),
        "sin" => angle(f64::sin),
        "cos" => angle(f64::cos),
        "tan" => angle(f64::tan),
        "rad" | "radians" => plain_float(f64::to_radians),
        "deg" | "degrees" => plain_float(f64::to_degrees),
        "sinh" => float(f64::sinh),
        "cosh" => float(f64::cosh),
        "tanh" => float(f64::tanh),
        "exp" => float(f64::exp),
        "ln" => float(f64::ln),
        "log" => float(f64::log10),
        "sqrt" => {
            let n = number()?;
            if n.is_sign_negative() {
                return Err("Cannot take sqrt of negative number".into());
            }
            n.sqrt()
                .ok_or_else(|| EvalError::Message(format!("sqrt({n}) failed")))
        }
        "factorial" => {
            let n = number()?;
            let n = n
                .to_u64()
                .filter(|_| n.fract().is_zero())
                .ok_or("factorial requires a non-negative integer")?;
            (1..=n).try_fold(Decimal::ONE, |product, value| {
                checked(
                    product.checked_mul(Decimal::from(value)),
                    "calculating factorial",
                )
            })
        }

        "mod" => {
            let (l, r) = two_numbers(name, args)?;
            if r.is_zero() {
                return Err(EvalError::DivisionByZero);
            }
            checked(l.checked_rem(r), "calculating a remainder")
        }
        "log_y" => {
            let (base, value) = two_numbers(name, args)?;
            let (base, value) = base
                .to_f64()
                .zip(value.to_f64())
                .ok_or("log_y requires numbers")?;
            from_f64(value.log(base))
        }

        _ => Err(EvalError::UnknownFunction(name.to_string())),
    };
    result.map(Value::Number)
}

fn two_numbers(name: &str, args: &[Value]) -> Result<(Decimal, Decimal), EvalError> {
    let name = name.to_lowercase();
    let [left, right] = args else {
        return Err(format!("{name} requires exactly two arguments").into());
    };
    left.as_decimal()
        .zip(right.as_decimal())
        .ok_or_else(|| format!("{name} requires numbers").into())
}

fn median(args: &[Value]) -> Result<Decimal, EvalError> {
    let mut values: Vec<_> = args.iter().filter_map(plain_decimal).collect();
    if values.is_empty() {
        return Err("median requires at least one value".into());
    }
    if values.len() != args.len() {
        return Err("median requires numbers".into());
    }
    values.sort_unstable();
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        return Ok(values[middle]);
    }
    checked(
        values[middle - 1]
            .checked_add(values[middle])
            .and_then(|sum| sum.checked_div(Decimal::TWO)),
        "calculating a median",
    )
}

fn clamp(args: &[Value]) -> Result<Decimal, EvalError> {
    let [value, min, max] = args else {
        return Err("clamp requires exactly three arguments".into());
    };
    match (plain_decimal(value), plain_decimal(min), plain_decimal(max)) {
        (Some(value), Some(min), Some(max)) if min <= max => Ok(value.clamp(min, max)),
        (Some(_), Some(_), Some(_)) => Err("clamp minimum cannot exceed maximum".into()),
        _ => Err("clamp requires numbers".into()),
    }
}

fn round(args: &[Value]) -> Result<Decimal, EvalError> {
    let (value, places) = match args {
        [value] => (value, 0),
        [value, places] => {
            let places = plain_decimal(places)
                .filter(|places| places.fract().is_zero())
                .and_then(|places| places.to_u32())
                .filter(|places| *places <= DecimalPlaces::MAX)
                .ok_or("round precision must be an integer between 0 and 28")?;
            (value, places)
        }
        _ => return Err("round requires one or two arguments".into()),
    };
    value
        .as_decimal()
        .map(|value| value.round_dp(places))
        .ok_or_else(|| "round requires a number".into())
}

fn angle_in_radians(value: &Value) -> Result<f64, EvalError> {
    match value {
        Value::Number(value) | Value::BaseNumber { amount: value, .. } => value
            .to_f64()
            .ok_or_else(|| EvalError::InvalidArgument("angle requires a number".to_string())),
        Value::WithCompoundUnit {
            amount,
            unit: angle_unit,
        } if angle_unit.dimensions == unit::Dimensions::angle(1) => checked(
            angle_unit
                .checked_to_si(*amount)
                .and_then(|value| value.to_f64()),
            "converting an angle to radians",
        ),
        _ => Err(EvalError::InvalidArgument(
            "trigonometric functions require a number or angle".to_string(),
        )),
    }
}
