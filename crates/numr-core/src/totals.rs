//! Document totals: one per currency that can't be converted and per physical dimension.

use std::cmp::Ordering;
use std::collections::HashMap;

use rust_decimal::Decimal;

use crate::cache::RateCache;
use crate::error::EvalError;
use crate::eval::checked;
use crate::types::{unit, CompoundUnit, Currency, Value};

/// Currencies first (by code), then units (by dimension, then symbol).
pub(crate) fn grouped<'a>(
    values: impl Iterator<Item = &'a Value>,
    rates: &RateCache,
) -> Result<Vec<Value>, EvalError> {
    let mut currencies: Vec<(Currency, Decimal)> = Vec::new();
    let mut units: HashMap<_, Vec<(Decimal, &CompoundUnit)>> = HashMap::new();
    for value in values {
        match value {
            Value::Currency { amount, currency } => currencies.push((*currency, *amount)),
            Value::WithCompoundUnit { amount, unit } => units
                .entry(unit.dimensions)
                .or_default()
                .push((*amount, unit)),
            _ => {}
        }
    }

    let mut totals = currency_totals(&currencies, rates)?;
    for amounts in units.values() {
        totals.extend(unit_total(amounts)?);
    }
    totals.retain(|total| total.as_decimal().is_some_and(|amount| !amount.is_zero()));
    totals.sort_by(display_order);
    Ok(totals)
}

/// Everything in the last used currency; what can't be converted keeps its own total.
fn currency_totals(
    amounts: &[(Currency, Decimal)],
    rates: &RateCache,
) -> Result<Vec<Value>, EvalError> {
    let Some(&(target, _)) = amounts.last() else {
        return Ok(Vec::new());
    };
    let mut totals: HashMap<Currency, Decimal> = HashMap::new();
    for &(currency, amount) in amounts {
        let (currency, amount, operation) = if currency == target {
            (target, amount, "summing currency values")
        } else if let Some(rate) = rates.try_get_rate(currency, target)? {
            let converted = checked(amount.checked_mul(rate), "converting currency totals")?;
            (target, converted, "summing currency values")
        } else {
            (currency, amount, "summing unconverted currencies")
        };
        let total = totals.entry(currency).or_default();
        *total = checked(total.checked_add(amount), operation)?;
    }
    Ok(totals
        .into_iter()
        .map(|(currency, amount)| Value::currency(amount, currency))
        .collect())
}

/// The sum in the last used unit. Each value is converted before summing: the offsets
/// of units such as Celsius and Fahrenheit are not additive.
fn unit_total(amounts: &[(Decimal, &CompoundUnit)]) -> Result<Option<Value>, EvalError> {
    let Some(&(_, target)) = amounts.last() else {
        return Ok(None);
    };
    let mut total = Decimal::ZERO;
    for (amount, unit) in amounts {
        let converted = unit::try_convert(*amount, unit, target)?.ok_or_else(|| {
            EvalError::InvalidOperands(format!(
                "cannot convert {} to {}",
                unit.symbol, target.symbol
            ))
        })?;
        total = checked(total.checked_add(converted), "summing unit values")?;
    }
    Ok(Some(Value::with_compound_unit(total, target.clone())))
}

fn display_order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Currency { currency: a, .. }, Value::Currency { currency: b, .. }) => {
            a.code().cmp(b.code())
        }
        (Value::Currency { .. }, _) => Ordering::Less,
        (_, Value::Currency { .. }) => Ordering::Greater,
        (Value::WithCompoundUnit { unit: a, .. }, Value::WithCompoundUnit { unit: b, .. }) => {
            let key = |unit: &CompoundUnit| {
                let d = unit.dimensions;
                (d.length, d.mass, d.time, d.temperature, d.data, d.angle)
            };
            key(a).cmp(&key(b)).then_with(|| a.symbol.cmp(&b.symbol))
        }
        _ => Ordering::Equal,
    }
}
