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
        ("(2 + 3) hello!", "5"),
        ("кофе: .5 * 4", "2"),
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
fn separators_only_join_digits_and_leave_answer_references_alone() {
    for (input, expected) in [
        ("1_000", "1000"),
        ("1_000.2_5", "1000.25"),
        (".0_5", "0.05"),
        ("1_0e0_2", "1000"),
        ("1_000 kg in g", "1000000"),
        ("sum(1_000, 2_000)", "3000"),
        ("$1_000.50", "1000.50"),
    ] {
        assert_eq!(
            Engine::new().eval(input).as_decimal(),
            Some(d(expected)),
            "{input}"
        );
    }
    let mut engine = Engine::new();
    engine.eval("unit_price = 7");
    assert_eq!(engine.eval("2 _").as_decimal(), Some(d("14")));
    assert_eq!(engine.eval("2 unit_price").as_decimal(), Some(d("14")));
    for input in [
        "1_",
        "_1",
        "1__000",
        "1_.5",
        "1._5",
        "1.2_",
        "1e2_",
        "1_000.5.2",
        "price: 1__0 + 5",
    ] {
        assert!(
            matches!(engine.eval(input), Value::Error(EvalError::Parse(_))),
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
        "(1 + 2) notes 1.5.2",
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
fn incomplete_operators_cannot_be_read_as_prose() {
    let mut engine = Engine::new();
    engine.eval("price = 7");
    for input in [
        "price = .5 kg to",
        ".5 kg in",
        ".5% of",
        ".5% of # note",
        "(2) x",
    ] {
        assert!(
            matches!(engine.eval(input), Value::Error(EvalError::Parse(_))),
            "{input}"
        );
    }
    assert_eq!(engine.eval("price").as_decimal(), Some(d("7")));
    assert_eq!(engine.eval("10 in").to_string(), "10 in");
    engine.eval("2 kg");
    assert!(matches!(
        engine.eval("to 1_000"),
        Value::Error(EvalError::Parse(_))
    ));
    assert_eq!(engine.eval("to g").as_decimal(), Some(d("2000")));
    assert_eq!(engine.eval("x = .5").as_decimal(), Some(d("0.5")));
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

#[test]
fn labels_may_contain_numbers_and_punctuation() {
    let mut engine = Engine::new();
    engine.eval("1");
    for (input, expected) in [
        ("Item 1: 500", "500"),
        ("Rent (march): 500", "500"),
        ("Q1 revenue = 1200", "1200"),
        ("2024 budget: 500", "500"),
        ("food & drinks: 40 + 2", "42"),
        ("Phase 1-2: 500", "500"),
        ("v1.2.3 release: 50", "50"),
        ("in Q1: 500", "500"),
        ("to pay 2: 500", "500"),
        ("Item 2: .5 # note: 7", "0.5"),
        ("24/7 support: 50", "50"),
        ("Rent - march: 500", "500"),
        ("1. Rent: 500", "500"),
        ("2nd floor: 5", "5"),
        ("Item .5: 7", "7"),
        ("Item...: 7", "7"),
    ] {
        assert_eq!(
            Engine::new().eval(input).as_decimal(),
            Some(d(expected)),
            "{input}"
        );
        assert_eq!(
            engine.eval(input).as_decimal(),
            Some(d(expected)),
            "{input}"
        );
    }
    for input in [
        "Item 1: 1.5.2",
        "Item 1.5.2: 5",
        "Item 1__0: 5",
        "Item .5.2: 7",
        "Item .5__0: 7",
        "Item ..5: 7",
        "Q1 revenue = 1__000",
        "5 + 3 = 8",
        "12:30",
        "2 + * 3 # note: 5",
        "2 + * 3 // note: 5",
        "* rent 1: 500",
        "Item 1:",
        // Text around a calculation is not a label.
        "2 kg + * 3 = 8",
        "2 kg + * 3: 8",
        "1.5.2kg: 5",
        "($1.5.2): 5",
        "x + 2 = 7",
        "x + 2: 7",
        "x - 2: 7",
        "x -2: 7",
        "2 x = 8",
        "2 kg = 8",
        "Item 1 = 500",
    ] {
        assert!(
            matches!(engine.eval(input), Value::Error(EvalError::Parse(_))),
            "{input}"
        );
    }
}

#[test]
fn an_equals_sign_always_assigns() {
    let mut engine = Engine::new();
    engine.eval("price = 7");
    for input in [
        "price = coffee 5",
        "price = coffee: 5",
        "Q1 price = coffee 5",
        "Item 1: price = coffee 5",
        "x = coffee 5",
    ] {
        assert!(
            matches!(engine.eval(input), Value::Error(EvalError::Parse(_))),
            "{input}"
        );
        assert_eq!(engine.eval("price").as_decimal(), Some(d("7")), "{input}");
    }
    engine.eval("Q1 revenue = 1200");
    assert_eq!(engine.eval("revenue * 2").as_decimal(), Some(d("2400")));
    engine.eval("Item 1: price = 8");
    assert_eq!(engine.eval("price").as_decimal(), Some(d("8")));
}
