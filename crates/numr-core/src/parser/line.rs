//! Line-level syntax around a statement: leading labels and continuations.
//!
//! Dropped text must never be part of a calculation, so there are three label forms:
//! - whole words: `coffee 5`;
//! - any text closed by `:`, unless it contains a calculation: `Rent (march): 500`;
//! - words before an assignment: `Q1 revenue = 1200` assigns `revenue`. `=` always
//!   assigns, so an invalid right-hand side is an error, never a value of its own.

use super::{parse_statement, try_parse_exact, validate_limits, Ast};
use crate::ParseError;

const MAX_LABEL_CHARS: usize = 128;

/// Parse the whole line first, then without its leading label.
pub fn parse_line(input: &str) -> Result<Ast, ParseError> {
    validate_limits(input)?;
    or_unrecognized(parse_after_words(input), || parse_after_label(input))
}

/// Parse a line that follows a result, which it may continue (`+ 5`, `in EUR`).
///
/// A possible continuation may still be a statement (`x = 3`) or have a label
/// (`in Q1: 500`), but its leading operator is never dropped as a word.
pub(crate) fn parse_next_line(input: &str) -> Result<Ast, ParseError> {
    if !looks_like_continuation(input.trim()) {
        return parse_line(input);
    }
    let continuation = try_parse_exact(&format!("_ {input}"));
    let statement = or_unrecognized(continuation, || try_parse_exact(input));
    or_unrecognized(statement, || parse_after_label(input))
}

/// Try another reading only if the text was not recognized at all.
fn or_unrecognized(
    result: Result<Ast, ParseError>,
    next: impl FnOnce() -> Result<Ast, ParseError>,
) -> Result<Ast, ParseError> {
    match result {
        Err(ParseError::InvalidSyntax) => next(),
        result => result,
    }
}

/// Whether the line starts with an operator, including the words `x`, `in` and `to`.
fn looks_like_continuation(line: &str) -> bool {
    if line.starts_with("//") {
        return false;
    }
    let ends_word = |rest: &str| rest.chars().next().is_none_or(char::is_whitespace);
    line.starts_with(['+', '-', '*', '/', '÷', '^'])
        || line.strip_prefix(['x', '×']).is_some_and(|rest| {
            ends_word(rest) || rest.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        })
        || ["in", "to"]
            .iter()
            .any(|word| line.strip_prefix(word).is_some_and(ends_word))
}

/// Parse the longest suffix left after dropping whole leading words, each optionally
/// closed by `:`. Never restarts inside a number or after an operator.
fn parse_after_words(input: &str) -> Result<Ast, ParseError> {
    let mut candidate = input.trim_start();
    loop {
        match parse_statement(candidate) {
            Err(ParseError::InvalidSyntax) => {}
            result => return result,
        }
        let rest = candidate.trim_start_matches(char::is_alphabetic);
        if rest == candidate || !rest.starts_with([' ', '\t', ':']) {
            return Err(ParseError::InvalidSyntax);
        }
        let rest = rest.trim_start();
        candidate = rest.strip_prefix(':').unwrap_or(rest).trim_start();
        if candidate.is_empty()
            || input[..input.len() - candidate.len()].chars().count() > MAX_LABEL_CHARS
        {
            return Err(ParseError::InvalidSyntax);
        }
    }
}

/// Parse the calculation after a label closed by `:` or before an assignment.
fn parse_after_label(input: &str) -> Result<Ast, ParseError> {
    let code = strip_comment(input).trim_start();
    let (label, rest) = code
        .split_once(':')
        .or_else(|| split_before_assignment(code))
        .ok_or(ParseError::InvalidSyntax)?;
    if !is_label(label) || rest.trim().is_empty() {
        return Err(ParseError::InvalidSyntax);
    }
    parse_after_words(rest)
}

/// Byte length of a leading label closed by `:`, including the colon, for highlighting:
/// `Rent (march): 500` gives the length of `Rent (march):`.
#[must_use]
pub fn label_len(input: &str) -> Option<usize> {
    let (label, _) = strip_comment(input).split_once(':')?;
    is_label(label.trim_start()).then_some(label.len() + 1)
}

/// Delimiters inside a comment are prose.
fn strip_comment(input: &str) -> &str {
    let code = input.split('#').next().unwrap_or_default();
    code.split("//").next().unwrap_or_default()
}

/// Split `Q1 revenue = 1200` into `Q1` and ` revenue = 1200`.
fn split_before_assignment(code: &str) -> Option<(&str, &str)> {
    let (target, _) = code.split_once('=')?;
    let (label, _) = target.trim_end().rsplit_once(char::is_whitespace)?;
    // `2 x = 8` is an equation, not a label.
    label
        .starts_with(char::is_alphabetic)
        .then(|| (label, &code[label.len()..]))
}

/// Text with a letter, without operators or malformed numbers. `12:30` has no label.
fn is_label(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphanumeric() || c == '(')
        && text.contains(char::is_alphabetic)
        && text.chars().count() <= MAX_LABEL_CHARS
        && !text.char_indices().any(|(i, c)| is_operator(text, i, c))
        && text
            .split(|c: char| !c.is_alphanumeric() && !matches!(c, '.' | '_'))
            .all(has_valid_number)
}

/// `-` and `/` also join words and numbers: `Phase 1-2`, `24/7`, `Rent - march`.
fn is_operator(text: &str, index: usize, c: char) -> bool {
    match c {
        '+' | '*' | '^' | '×' | '÷' | '=' => true,
        '-' | '/' => {
            let (before, after) = (&text[..index], &text[index + 1..]);
            let tight =
                before.ends_with(char::is_alphanumeric) && after.starts_with(char::is_alphanumeric);
            !tight && !after.trim_start().starts_with(char::is_alphabetic)
        }
        _ => false,
    }
}

/// Reject words starting with a malformed number, such as `1.5.2kg`, `1__000` or `.5.2`.
fn has_valid_number(word: &str) -> bool {
    // `1. Rent` is a numbered list item.
    let word = word.strip_suffix('.').unwrap_or(word);
    let end = word
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '_'))
        .unwrap_or(word.len());
    let number = &word[..end];
    !number
        .trim_start_matches('.')
        .starts_with(|c: char| c.is_ascii_digit())
        || is_number(number)
}

/// The grammar's `number` rule for text made of digits, `.` and `_`. Written out so that
/// the editor's WASM, which only needs labels, doesn't carry the whole parser.
fn is_number(text: &str) -> bool {
    let digits = |part: &str| part.split('_').all(|group| !group.is_empty());
    match text.split_once('.') {
        Some((whole, fraction)) => {
            (whole.is_empty() || digits(whole)) && !fraction.contains('.') && digits(fraction)
        }
        None => digits(text),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{NumrParser, Rule};
    use super::*;
    use pest::Parser;

    #[test]
    fn is_number_agrees_with_the_grammar() {
        let mut texts = vec![String::new()];
        for _ in 0..7 {
            texts = texts
                .iter()
                .flat_map(|text| ["1", ".", "_"].map(|c| format!("{text}{c}")))
                .collect();
            for text in &texts {
                let parsed = NumrParser::parse(Rule::number, text)
                    .is_ok_and(|mut pairs| pairs.next().is_some_and(|p| p.as_str() == text));
                assert_eq!(is_number(text), parsed, "{text}");
            }
        }
    }
}
