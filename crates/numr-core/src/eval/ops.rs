//! Binary operators over numbers, percentages, currencies and units.

use rust_decimal::{Decimal, MathematicalOps};

use super::{checked, plain_decimal, EvalContext};
use crate::error::EvalError;
use crate::parser::BinaryOp;
use crate::types::{CompoundUnit, Currency, Value};

type OpResult = Result<Value, EvalError>;

/// Each step handles the operand types it knows and returns None for the rest.
pub(super) fn eval_binary_op(
    op: BinaryOp,
    left: &Value,
    right: &Value,
    ctx: &EvalContext,
) -> OpResult {
    percentage_op(op, left, right)
        .or_else(|| multiply_currency(op, left, right))
        .or_else(|| unit_op(op, left, right))
        .unwrap_or_else(|| {
            let (left, right, kind) = coerce_operands(left, right, op, ctx)?;
            let result = apply_op(op, left, right)?;
            Ok(match kind {
                ResultType::Currency(currency) => Value::currency(result, currency),
                ResultType::Percentage => Value::Percentage(result),
                ResultType::Number => Value::Number(result),
            })
        })
}

/// A percentage of the left operand: 100 + 20% = 120
fn percentage_op(op: BinaryOp, left: &Value, right: &Value) -> Option<OpResult> {
    let Value::Percentage(p) = right else {
        return None;
    };
    if matches!(left, Value::Percentage(_)) {
        return None; // let coerce_operands handle Percentage ± Percentage
    }
    let base = left.as_decimal()?;

    let amount = match op {
        BinaryOp::Add => base
            .checked_mul(*p)
            .and_then(|delta| base.checked_add(delta)),
        BinaryOp::Subtract => base
            .checked_mul(*p)
            .and_then(|delta| base.checked_sub(delta)),
        BinaryOp::Multiply => base.checked_mul(*p),
        BinaryOp::Divide if p.is_zero() => return Some(Err(EvalError::DivisionByZero)),
        BinaryOp::Divide => base.checked_div(*p),
        BinaryOp::Power => base.checked_powd(*p),
        BinaryOp::Conversion => return None,
    };
    Some(checked(amount, "applying a percentage").map(|amount| left.with_scaled_amount(amount)))
}

/// A currency times a unit or a plain number is a currency: 45h * $85 = $3825
fn multiply_currency(op: BinaryOp, left: &Value, right: &Value) -> Option<OpResult> {
    if op != BinaryOp::Multiply {
        return None;
    }
    let ((Value::Currency { amount, currency }, other)
    | (other, Value::Currency { amount, currency })) = (left, right)
    else {
        return None;
    };
    let (factor, operation) = match other {
        Value::WithCompoundUnit { amount, .. } => (*amount, "multiplying a unit and currency"),
        other => (plain_decimal(other)?, "multiplying currency"),
    };
    Some(
        checked(amount.checked_mul(factor), operation)
            .map(|amount| Value::currency(amount, *currency)),
    )
}

/// Operations with a unit: 5m * 10m = 50 m², 100km / 2h = 50 km/h, 12 m² + 15 m² = 27 m²
fn unit_op(op: BinaryOp, left: &Value, right: &Value) -> Option<OpResult> {
    match (left, right) {
        (
            Value::WithCompoundUnit { amount: l, unit },
            Value::WithCompoundUnit {
                amount: r,
                unit: r_unit,
            },
        ) => match op {
            BinaryOp::Conversion => None,
            _ => Some(unit_by_unit(op, (*l, unit), (*r, r_unit))),
        },
        (Value::WithCompoundUnit { amount, unit }, number) => {
            let n = plain_decimal(number)?;
            let amount = match op {
                BinaryOp::Multiply => checked(amount.checked_mul(n), "multiplying a unit"),
                BinaryOp::Divide if n.is_zero() => Err(EvalError::DivisionByZero),
                BinaryOp::Divide => checked(amount.checked_div(n), "dividing a unit"),
                BinaryOp::Power => Err("Power not supported for unit values".into()),
                _ => return None,
            };
            Some(amount.map(|amount| Value::with_compound_unit(amount, unit.clone())))
        }
        (number, Value::WithCompoundUnit { amount, unit }) if op == BinaryOp::Multiply => {
            let n = plain_decimal(number)?;
            Some(
                checked(n.checked_mul(*amount), "multiplying a unit")
                    .map(|amount| Value::with_compound_unit(amount, unit.clone())),
            )
        }
        _ => None,
    }
}

fn unit_by_unit(
    op: BinaryOp,
    (left, left_unit): (Decimal, &CompoundUnit),
    (right, right_unit): (Decimal, &CompoundUnit),
) -> OpResult {
    // Addition keeps the left unit; the right amount is converted to it first.
    let right_in_left_unit = |verb: &str| {
        if left_unit.dimensions != right_unit.dimensions {
            return Err(EvalError::Message(format!(
                "Cannot {verb} {} and {} (incompatible dimensions)",
                left_unit.symbol, right_unit.symbol
            )));
        }
        if left_unit.symbol == right_unit.symbol {
            return Ok(right);
        }
        right_unit
            .try_convert_to(right, left_unit)?
            .ok_or_else(|| "Incompatible unit scales".into())
    };

    let (amount, unit) = match op {
        BinaryOp::Add => (
            checked(
                left.checked_add(right_in_left_unit("add")?),
                "adding unit values",
            )?,
            left_unit.clone(),
        ),
        BinaryOp::Subtract => (
            checked(
                left.checked_sub(right_in_left_unit("subtract")?),
                "adding unit values",
            )?,
            left_unit.clone(),
        ),
        BinaryOp::Multiply => (
            checked(left.checked_mul(right), "multiplying unit values")?,
            left_unit.try_multiply(right_unit)?,
        ),
        BinaryOp::Divide if right.is_zero() => return Err(EvalError::DivisionByZero),
        BinaryOp::Divide => {
            let unit = left_unit.try_divide(right_unit)?;
            if unit.dimensions.is_dimensionless() {
                // The units cancel out: compare the amounts on the SI scale.
                let ratio = left_unit
                    .checked_to_si(left)
                    .zip(right_unit.checked_to_si(right))
                    .and_then(|(left, right)| left.checked_div(right));
                return checked(ratio, "dividing unit values").map(Value::Number);
            }
            (
                checked(left.checked_div(right), "dividing unit values")?,
                unit,
            )
        }
        BinaryOp::Power | BinaryOp::Conversion => {
            return Err("Power not supported for unit values".into())
        }
    };
    Ok(Value::with_compound_unit(amount, unit))
}

/// Result type for binary operations
enum ResultType {
    Currency(Currency),
    Number,
    Percentage,
}

/// Coerce operands to compatible decimal values, returning result type
fn coerce_operands(
    left: &Value,
    right: &Value,
    op: BinaryOp,
    ctx: &EvalContext,
) -> Result<(Decimal, Decimal, ResultType), EvalError> {
    let invalid = |message: &str| Err(EvalError::InvalidOperands(message.to_string()));
    // Dividing by a currency leaves a plain ratio.
    let currency_or_ratio = |currency| match op {
        BinaryOp::Divide => ResultType::Number,
        _ => ResultType::Currency(currency),
    };

    match (left, right) {
        (
            Value::Currency {
                amount: l,
                currency: lc,
            },
            Value::Currency {
                amount: r,
                currency: rc,
            },
        ) => {
            if op == BinaryOp::Multiply {
                return invalid("cannot multiply currency by currency");
            }
            let right = if lc == rc {
                *r
            } else if let Some(rate) = ctx.rate_cache.try_get_rate(*rc, *lc)? {
                checked(r.checked_mul(rate), "converting currency")?
            } else {
                return invalid(&format!("no exchange rate for {rc} to {lc}"));
            };
            Ok((*l, right, currency_or_ratio(*lc)))
        }

        (Value::WithCompoundUnit { .. }, Value::Currency { .. })
        | (Value::Currency { .. }, Value::WithCompoundUnit { .. }) => invalid("invalid operands"),

        // Currency with a plain number: propagate currency
        (Value::Currency { amount, currency }, number) if plain_decimal(number).is_some() => {
            if matches!(op, BinaryOp::Power | BinaryOp::Conversion) {
                return invalid("invalid currency operation");
            }
            let number = plain_decimal(number).unwrap_or_default();
            Ok((*amount, number, ResultType::Currency(*currency)))
        }
        (number, Value::Currency { amount, currency }) if plain_decimal(number).is_some() => {
            let number = plain_decimal(number).unwrap_or_default();
            Ok((number, *amount, currency_or_ratio(*currency)))
        }

        // Percentage + Percentage: preserve percentage type
        (Value::Percentage(l), Value::Percentage(r)) => Ok((*l, *r, ResultType::Percentage)),

        // Plain numbers
        _ => match (left.as_decimal(), right.as_decimal()) {
            (Some(l), Some(r)) => Ok((l, r, ResultType::Number)),
            _ => invalid("invalid operands"),
        },
    }
}

/// Apply arithmetic operation
fn apply_op(op: BinaryOp, l: Decimal, r: Decimal) -> Result<Decimal, EvalError> {
    match op {
        BinaryOp::Add => checked(l.checked_add(r), "adding values"),
        BinaryOp::Subtract => checked(l.checked_sub(r), "subtracting values"),
        BinaryOp::Multiply => checked(l.checked_mul(r), "multiplying values"),
        BinaryOp::Divide if r.is_zero() => Err(EvalError::DivisionByZero),
        BinaryOp::Divide => checked(l.checked_div(r), "dividing values"),
        BinaryOp::Power if l.is_sign_negative() && !r.fract().is_zero() => {
            Err(EvalError::InvalidOperands(
                "cannot raise negative number to a fractional power".to_string(),
            ))
        }
        BinaryOp::Power => checked(l.checked_powd(r), "raising a value to a power"),
        BinaryOp::Conversion => Err(EvalError::InvalidOperands(
            "conversion is not an arithmetic operation".to_string(),
        )),
    }
}
