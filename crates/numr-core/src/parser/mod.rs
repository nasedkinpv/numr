//! Expression parser using pest

mod ast;

pub use ast::{Ast, BinaryOp, Expr};

use pest::Parser;
use pest_derive::Parser;

use crate::ParseError;

#[derive(Parser)]
#[grammar = "parser/grammar.pest"]
pub struct NumrParser;

const MAX_INPUT_BYTES: usize = 16 * 1024;
const MAX_OPERATIONS: usize = 256;
const MAX_NESTING: usize = 128;
const MAX_LABEL_CHARS: usize = 128;

fn validate_limits(input: &str) -> Result<(), ParseError> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(ParseError::InputTooLong {
            actual: input.len(),
            max: MAX_INPUT_BYTES,
        });
    }

    let trimmed = input.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return Ok(());
    }

    let mut nesting = 0usize;
    let mut max_nesting = 0usize;
    let mut operations = 0usize;
    for ch in input.chars() {
        match ch {
            '(' => {
                nesting = nesting.saturating_add(1);
                max_nesting = max_nesting.max(nesting);
            }
            ')' => nesting = nesting.saturating_sub(1),
            '+' | '-' | '*' | '/' | '÷' | '×' | '^' | ',' | '=' => {
                operations = operations.saturating_add(1);
            }
            _ => {}
        }
    }
    if max_nesting > MAX_NESTING {
        return Err(ParseError::TooDeep {
            actual: max_nesting,
            max: MAX_NESTING,
        });
    }
    if operations > MAX_OPERATIONS {
        return Err(ParseError::TooComplex {
            actual: operations,
            max: MAX_OPERATIONS,
        });
    }
    Ok(())
}

/// Parse the whole line first, then without its leading label. A label is either
/// complete words (`coffee 5`) or any text closed by `:` or `=` (`Item 1: 5`);
/// never restart inside a number, after an operator, or inside an assignment.
pub fn parse_line(input: &str) -> Result<Ast, ParseError> {
    validate_limits(input)?;
    match parse_after_words(input) {
        Err(ParseError::InvalidSyntax) => parse_after_delimiter(input),
        result => result,
    }
}

/// Parse the calculation after a label such as `Rent (march):` or `Q1 revenue =`.
pub(crate) fn parse_after_delimiter(input: &str) -> Result<Ast, ParseError> {
    // A delimiter inside a comment does not start a calculation.
    let code = &input[..input
        .find('#')
        .into_iter()
        .chain(input.find("//"))
        .min()
        .unwrap_or(input.len())];
    let (label, rest) = code
        .split_once([':', '='])
        .ok_or(ParseError::InvalidSyntax)?;
    let label = label.trim();
    // Operators continue the previous line, and `12:30` or `5 + 3 = 8` has no label.
    let is_label = label.starts_with(|c: char| c.is_alphanumeric() || c == '(')
        && label.contains(char::is_alphabetic)
        && label.chars().count() <= MAX_LABEL_CHARS
        && !label.split_whitespace().any(is_malformed_number);
    if !is_label || rest.trim().is_empty() {
        return Err(ParseError::InvalidSyntax);
    }
    parse_after_words(rest)
}

/// `1.5.2` or `1__000`: numeric characters that the grammar does not read as one number.
fn is_malformed_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
        && word
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '_'))
        && !NumrParser::parse(Rule::number, word)
            .is_ok_and(|mut pairs| pairs.next().is_some_and(|p| p.as_str() == word))
}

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

/// Parse without stripping leading labels (used for continuation detection).
pub fn try_parse_exact(input: &str) -> Result<Ast, ParseError> {
    validate_limits(input)?;
    parse_statement(input)
}

fn parse_statement(input: &str) -> Result<Ast, ParseError> {
    let line = NumrParser::parse(Rule::line, input)
        .map_err(|_| ParseError::InvalidSyntax)?
        .next()
        .ok_or(ParseError::InvalidSyntax)?;
    let mut pairs = line.into_inner();
    let ast = ast::build_ast(pairs.clone()).map_err(ParseError::InvalidExpression)?;
    // A single word followed by prose may be a label before a calculation.
    if matches!(ast, Ast::Expression(Expr::Variable(_)))
        && pairs.any(|p| p.as_rule() == Rule::trailing_text)
    {
        return Err(ParseError::InvalidSyntax);
    }
    Ok(ast)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_number() {
        let result = parse_line("42");
        assert!(result.is_ok());
    }

    #[test]
    fn test_parse_expression() {
        let result = parse_line("10 + 20");
        assert!(result.is_ok());
    }

    #[test]
    fn test_parse_assignment() {
        let result = parse_line("tax = 15%");
        assert!(result.is_ok());
    }

    #[test]
    fn comments_only_consume_the_input_size_budget() {
        let comment = format!("# {}", "+".repeat(MAX_OPERATIONS + 1));
        assert!(parse_line(&comment).is_ok());
        assert!(try_parse_exact(&comment).is_ok());
    }

    /// Verify grammar.pest currency_symbol rule matches CURRENCIES registry.
    /// If this test fails, you need to sync grammar.pest with types/currency.rs
    #[test]
    fn test_grammar_currency_symbols_match_registry() {
        use crate::types::CURRENCIES;
        use std::collections::HashSet;

        // Read grammar.pest
        let grammar = include_str!("grammar.pest");

        // Extract symbols from: currency_symbol = { "$" | "€" | ... }
        let grammar_symbols: HashSet<&str> = grammar
            .lines()
            .find(|line| line.starts_with("currency_symbol"))
            .expect("currency_symbol rule not found in grammar.pest")
            .split(['"', '|', '{', '}'])
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.contains("currency_symbol") && !s.contains("="))
            .collect();

        // Get unique symbols from CURRENCIES registry
        // Only single-char Unicode symbols go in grammar (multi-char like "C$" use code parsing)
        let registry_symbols: HashSet<&str> = CURRENCIES
            .iter()
            .map(|def| def.symbol)
            .filter(|s| {
                let chars: Vec<char> = s.chars().collect();
                // Single Unicode symbol OR "zł" (Polish złoty is 2-char but in grammar)
                chars.len() == 1 || *s == "zł"
            })
            .collect();

        // Check for symbols in grammar but not in registry
        let extra_in_grammar: Vec<_> = grammar_symbols.difference(&registry_symbols).collect();
        assert!(
            extra_in_grammar.is_empty(),
            "Symbols in grammar.pest but not in CURRENCIES: {:?}\n\
             Remove from grammar.pest or add to types/currency.rs",
            extra_in_grammar
        );

        // Check for symbols in registry but not in grammar
        let missing_from_grammar: Vec<_> = registry_symbols.difference(&grammar_symbols).collect();
        assert!(
            missing_from_grammar.is_empty(),
            "Symbols in CURRENCIES but not in grammar.pest: {:?}\n\
             Add to grammar.pest currency_symbol rule",
            missing_from_grammar
        );
    }
}
