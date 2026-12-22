//! Names in any alphabet, next to currency symbols that are letters themselves.

use numr_core::Engine;

fn results(lines: &[&str]) -> Vec<String> {
    let mut engine = Engine::new();
    lines
        .iter()
        .map(|line| engine.eval(line).to_string())
        .collect()
}

#[test]
fn variables_use_letters_of_any_alphabet() {
    assert_eq!(
        results(&["håhå = 15", "hähä = 5", "höhö = håhå / hähä"]),
        ["15", "5", "3"]
    );
    assert_eq!(results(&["цена_1 = 100", "2 цена_1 + 20%"])[1], "240");
    // `in` and `to` inside a word are not conversions.
    assert_eq!(results(&["inå = 3", "5 inå"])[1], "15");
}

#[test]
fn letter_currency_symbols_are_not_cut_from_words() {
    assert_eq!(results(&["złoto = 7", "2 złoto"])[1], "14");
    assert_eq!(results(&["Łódź = 7", "2 Łódź"])[1], "14");
    for (line, expected) in [
        ("5 Ł", "Ł5.00"),
        ("Ł5", "Ł5.00"),
        ("5 zł + zł5", "10.00zł"),
        ("5 złotych", "5.00zł"),
        ("5 zł za kawę", "5.00zł"),
        ("10 PLN in zł", "10.00zł"),
    ] {
        assert_eq!(results(&[line]), [expected], "{line}");
    }
    assert!(
        results(&["Ł5 = 3"])[0].contains("Error"),
        "{:?}",
        results(&["Ł5 = 3"])
    );
}

#[test]
fn labels_in_any_alphabet_still_work() {
    for line in ["кофе 5", "åka 5", "Åre: 5", "аренда (март): 5"] {
        assert_eq!(results(&[line]), ["5"], "{line}");
    }
    assert_eq!(results(&["аренда: -5"]), ["-5"]);
}
