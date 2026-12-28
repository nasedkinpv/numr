//! Nano (XNO) must work through the shared currency catalog and rate adapter.
use numr_core::{catalog::currency_catalog, decimal, Currency, Engine};
use std::collections::HashMap;

#[test]
fn nano_symbol_code_and_aliases_share_one_currency() {
    let mut engine = Engine::new();
    for expression in ["Ӿ150", "150 XNO", "150 xno", "150 nano", "150 Nano"] {
        let result = engine.eval(expression);
        assert_eq!(result.as_decimal(), Some(decimal("150")), "{expression}");
        assert_eq!(result.to_string(), "Ӿ150.00", "{expression}");
    }
    let catalog = currency_catalog();
    let xno = catalog.iter().find(|entry| entry.code == "XNO").unwrap();
    assert_eq!(xno.symbol, "Ӿ");
    assert!(xno.is_crypto);
    assert_eq!(xno.coingecko_id, Some("nano"));
    assert_eq!("nano".parse::<Currency>().unwrap(), Currency::XNO);
    assert_eq!(Currency::from_code("XNO"), Some(Currency::XNO));
}

#[test]
fn nano_symbol_does_not_swallow_words_that_start_with_it() {
    let mut engine = Engine::new();
    engine.eval("Ӿx = 4");
    assert_eq!(engine.eval("2 * Ӿx").as_decimal(), Some(decimal("8")));
}

#[test]
fn nano_conversions_use_updated_rates_in_both_directions() {
    let mut engine = Engine::new();
    engine
        .apply_raw_rates(&HashMap::from([
            ("XNO".into(), decimal("0.25")),
            ("EUR".into(), decimal("0.8")),
        ]))
        .unwrap();
    for (expression, expected) in [
        ("4 XNO in USD", "1"),
        ("$1 in nano", "4"),
        ("Ӿ10 in EUR", "2"),
        ("€2 to XNO", "10"),
        ("Ӿ2 + Ӿ0.5", "2.5"),
    ] {
        assert_eq!(
            engine.eval(expression).as_decimal(),
            Some(decimal(expected)),
            "{expression}"
        );
    }
}
