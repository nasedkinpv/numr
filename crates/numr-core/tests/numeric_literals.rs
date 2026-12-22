use numr_core::{decimal as d, Engine, EvalError, Value};

#[test]
fn leading_dot_is_part_of_the_number() {
    for (input, expected) in [
        (".5", "0.5"),
        (".25 * 4", "1"),
        ("-.5", "-0.5"),
        (".5e2", "50"),
        ("1 + .25", "1.25"),
        ("sum(.25, .75)", "1"),
        ("coffee: .5 * 4", "2"),
        ("coffee: 20 + 3", "23"),
        ("string here before 1 + 2", "3"),
        ("1,000 + 2,000", "3000"),
        ("1 000.5", "1000.5"),
        ("$.5", "0.5"),
        (".5 kg in g", "500"),
        (".5% of 200", "1"),
        (".5 # 1..2", "0.5"),
    ] {
        assert_eq!(
            Engine::new().eval(input).as_decimal(),
            Some(d(expected)),
            "{input}"
        );
    }
}

#[test]
fn malformed_math_cannot_be_skipped_as_a_label() {
    for input in [
        "1.5.2",
        "1.5.2 + 7",
        "1..2",
        "1,00",
        "1,23,456",
        "2 + * 3",
        "5.",
        "5. # note",
        "1 + 2..3",
        "coffee: 1.5.2",
        "abc 1..2 + 4",
        "sum(1..2, 3)",
        "1.2.3 USD",
        "1 + 2..3 // .5",
        "2 +",
        "x + * 3",
        "2.3.4: 5",
    ] {
        assert!(
            matches!(Engine::new().eval(input), Value::Error(EvalError::Parse(_))),
            "{input}"
        );
    }
}

#[test]
fn malformed_assignment_does_not_replace_the_variable_or_count_a_suffix() {
    let mut engine = Engine::new();
    engine.eval("price = .5");
    assert!(matches!(
        engine.eval("price = 1.5.2"),
        Value::Error(EvalError::Parse(_))
    ));
    assert_eq!(engine.eval("price * 4").as_decimal(), Some(d("2")));
    assert_eq!(engine.eval("+ .5").as_decimal(), Some(d("2.5")));
}
