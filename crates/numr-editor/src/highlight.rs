//! Syntax highlighting for numr expressions.
//!
//! This module provides tokenization of calculator input with semantic token types,
//! enabling syntax highlighting in the TUI and web interfaces.
//!
//! # Token Types
//!
//! The tokenizer recognizes several semantic categories:
//!
//! - **Numbers**: Numeric literals including decimals and percentages
//! - **Operators**: Arithmetic operators (+, -, *, /, ^, =)
//! - **Variables**: User-defined variable names (in assignment context)
//! - **Units**: Physical units (km, kg, m, etc.)
//! - **Currencies**: Currency symbols ($, €) and codes (USD, EUR)
//! - **Keywords**: Conversion keywords (in, to, of)
//! - **Functions**: Built-in functions (sum, avg, sqrt, etc.)
//! - **Comments**: Lines or inline text starting with # or //
//! - **Labels**: Text closed by `:` before a calculation
//!
//! # Example
//!
//! ```
//! use numr_editor::{tokenize, TokenType};
//!
//! let tokens = tokenize("$100 + 20%");
//! assert!(tokens.iter().any(|t| t.token_type == TokenType::Currency));
//! assert!(tokens.iter().any(|t| t.token_type == TokenType::Number));
//! ```

use numr_core::{
    catalog::{is_builtin_function, ANSWER_ALIASES, KEYWORDS, MATH_CONSTANTS},
    parser::label_len,
    types::unit::{all_aliases, all_symbols},
    Currency,
};
use std::collections::HashSet;
use std::sync::LazyLock;

/// Semantic token types (UI-agnostic)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum TokenType {
    Number,
    Operator,
    Variable,
    Unit,
    Currency,
    Keyword,  // "in", "of", "to"
    Function, // "sum", "avg", etc.
    Comment,
    Label, // "Rent (march):"
    Text,  // Unrecognized prose
    Whitespace,
    Punctuation,
}

/// A token with its text and semantic type
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Token {
    pub text: String,
    pub token_type: TokenType,
}

/// Cached sets for syntax highlighting - built from registries
static CURRENCY_SYMBOLS: LazyLock<HashSet<char>> = LazyLock::new(|| {
    Currency::all_symbols()
        // Only single-char Unicode symbols (e.g., $, €, ₿), not codes like "CHF", "C$"
        .filter(|s| s.chars().count() == 1)
        .filter_map(|s| s.chars().next())
        .collect()
});

static CURRENCY_WORDS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    Currency::all_aliases()
        .map(|s| s.to_lowercase())
        .chain(Currency::all_codes().map(|s| s.to_lowercase()))
        .collect()
});

static UNIT_WORDS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    all_aliases()
        .map(|s| s.to_lowercase())
        .chain(all_symbols().map(|s| s.to_lowercase()))
        .collect()
});

/// Check if a character is a currency symbol
fn is_currency_symbol(c: char) -> bool {
    CURRENCY_SYMBOLS.contains(&c)
}

/// Check if a word is a unit
fn is_unit_word(word: &str) -> bool {
    UNIT_WORDS.contains(&word.to_lowercase())
}

fn starts_number(chars: &[char]) -> bool {
    let digits = chars.strip_prefix(&['.']).unwrap_or(chars);
    digits.first().is_some_and(char::is_ascii_digit)
}

/// Tokenize input and apply syntax highlighting
pub fn tokenize(input: &str) -> Vec<Token> {
    let trimmed = input.trim_start();

    // Comment lines (starting with # or //)
    if trimmed.starts_with('#') || trimmed.starts_with("//") {
        return vec![Token {
            text: input.to_string(),
            token_type: TokenType::Comment,
        }];
    }

    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    // A label is one token, whatever words and numbers it contains.
    if let Some(len) = label_len(input) {
        let start = input.len() - trimmed.len();
        for (text, token_type) in [
            (&input[..start], TokenType::Whitespace),
            (&input[start..len], TokenType::Label),
        ] {
            if !text.is_empty() {
                tokens.push(Token {
                    text: text.to_string(),
                    token_type,
                });
            }
        }
        i = input[..len].chars().count();
    }

    // Check if line has assignment (word = ...) to identify variable definition
    let assignment_var = find_assignment_variable(input);

    while i < chars.len() {
        let c = chars[i];

        // Inline comments: # or //
        if c == '#' || (c == '/' && i + 1 < chars.len() && chars[i + 1] == '/') {
            let comment: String = chars[i..].iter().collect();
            tokens.push(Token {
                text: comment,
                token_type: TokenType::Comment,
            });
            break;
        }

        if starts_number(&chars[i..]) || (c == '-' && starts_number(&chars[i + 1..])) {
            // Numbers (including negative and percentages)
            let start = i;
            if c == '-' {
                i += 1;
            }
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || chars[i] == '.'
                    || (chars[i] == '_'
                        && i > start
                        && chars[i - 1].is_ascii_digit()
                        && chars.get(i + 1).is_some_and(char::is_ascii_digit)))
            {
                i += 1;
            }
            if i < chars.len() && chars[i] == '%' {
                i += 1;
            }
            let num: String = chars[start..i].iter().collect();
            tokens.push(Token {
                text: num,
                token_type: TokenType::Number,
            });
        } else if is_currency_symbol(c)
            // `Ł` is a symbol in `5 Ł`, but a letter in `Łódź`.
            && !(c.is_alphabetic()
                && chars.get(i + 1).is_some_and(|c| c.is_alphabetic() || *c == '_'))
        {
            // Currency symbols (from registry)
            tokens.push(Token {
                text: c.to_string(),
                token_type: TokenType::Currency,
            });
            i += 1;
        } else if !c.is_alphanumeric() && is_unit_word(&c.to_string()) {
            // Non-alphabetic unit symbols such as the plane-angle degree sign.
            tokens.push(Token {
                text: c.to_string(),
                token_type: TokenType::Unit,
            });
            i += 1;
        } else if matches!(c, '+' | '*' | '/' | '^' | '×' | '÷' | '-' | '=') {
            tokens.push(Token {
                text: c.to_string(),
                token_type: TokenType::Operator,
            });
            i += 1;
        } else if c == 'x' && is_multiply_context(&chars, i) {
            // 'x' as multiplication operator (e.g., "2x3")
            tokens.push(Token {
                text: "x".to_string(),
                token_type: TokenType::Operator,
            });
            i += 1;
        } else if c.is_alphabetic() || c == '_' {
            // Words: check against registries
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let lower = word.to_lowercase();
            let is_function_call = chars[i..]
                .iter()
                .find(|c| !c.is_whitespace())
                .is_some_and(|c| *c == '(');

            let token_type = if KEYWORDS.contains(&lower.as_str()) {
                TokenType::Keyword
            } else if is_builtin_function(&lower) && is_function_call {
                TokenType::Function
            } else if MATH_CONSTANTS.contains(&lower.as_str())
                || ANSWER_ALIASES
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(&word))
            {
                TokenType::Variable
            } else if UNIT_WORDS.contains(&lower) {
                TokenType::Unit
            } else if CURRENCY_WORDS.contains(&lower) {
                TokenType::Currency
            } else if assignment_var != Some(word.as_str())
                && Currency::from_iso_code(&word).is_some()
            {
                // Exact uppercase ISO code that is not a unit; a variable of the
                // same name takes over in `tokenize_with_variables`.
                TokenType::Currency
            } else if assignment_var == Some(word.as_str()) {
                // Variable being defined
                TokenType::Variable
            } else {
                // Unknown word - plain text
                TokenType::Text
            };

            tokens.push(Token {
                text: word,
                token_type,
            });
        } else if c == '(' || c == ')' || c == ',' {
            tokens.push(Token {
                text: c.to_string(),
                token_type: TokenType::Punctuation,
            });
            i += 1;
        } else if c == ' ' || c == '\t' {
            let start = i;
            while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
                i += 1;
            }
            let ws: String = chars[start..i].iter().collect();
            tokens.push(Token {
                text: ws,
                token_type: TokenType::Whitespace,
            });
        } else {
            // Unknown characters (punctuation, etc.)
            tokens.push(Token {
                text: c.to_string(),
                token_type: TokenType::Punctuation,
            });
            i += 1;
        }
    }

    tokens
}

/// Tokenize input and promote known variable references.
pub fn tokenize_with_variables(input: &str, variables: &HashSet<String>) -> Vec<Token> {
    tokenize(input)
        .into_iter()
        .map(|mut token| {
            let shadowed_iso = token.token_type == TokenType::Currency
                && Currency::from_iso_code(&token.text).is_some();
            if (token.token_type == TokenType::Text || shadowed_iso)
                && variables.contains(&token.text)
            {
                token.token_type = TokenType::Variable;
            }
            token
        })
        .collect()
}

/// Names a document defines beyond the built-in language: its variables, and
/// the spellings of the cryptocurrencies configured on its engine (lowercase,
/// see `Engine::configured_crypto_words`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    pub variables: HashSet<String>,
    pub currencies: HashSet<String>,
}

impl Names {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.variables.is_empty() && self.currencies.is_empty()
    }
}

/// Tokenize with a document's variables and configured cryptocurrencies.
/// Variables win over configured cryptocurrencies, as in evaluation.
pub fn tokenize_with_names(input: &str, names: &Names) -> Vec<Token> {
    let mut tokens = tokenize_with_variables(input, &names.variables);
    if !names.currencies.is_empty() {
        for token in &mut tokens {
            if token.token_type == TokenType::Text
                && names.currencies.contains(&token.text.to_lowercase())
            {
                token.token_type = TokenType::Currency;
            }
        }
    }
    tokens
}

/// Return the executable prefix of a line, excluding trailing whitespace and comments.
///
/// UI surfaces use this as the semantic anchor for results when a logical line wraps.
pub fn expression_prefix(input: &str) -> &str {
    let comment_start = [input.find('#'), input.find("//")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(input.len());
    input[..comment_start].trim_end()
}

/// The title of a separator line, a comment that starts with a rule: `# --- Home`
/// gives `Home`, a bare `# ---` gives an empty title.
pub fn separator_title(input: &str) -> Option<&str> {
    let input = input.trim();
    let comment = input
        .strip_prefix('#')
        .or_else(|| input.strip_prefix("//"))?
        .trim_start();
    let title = comment.trim_start_matches('-');
    let is_rule = comment.len() - title.len() >= 3;
    (is_rule && (title.is_empty() || title.starts_with(char::is_whitespace)))
        .then(|| title.trim_end_matches('-').trim())
}

/// Find variable name if line is an assignment (e.g., "tax = 20%" returns Some("tax"))
fn find_assignment_variable(input: &str) -> Option<&str> {
    if let Some((var_part, _)) = input.split_once('=') {
        let var_part = var_part.trim();
        // Check it's a valid identifier
        if !var_part.is_empty()
            && var_part
                .chars()
                .next()
                .map(|c| c.is_alphabetic() || c == '_')
                .unwrap_or(false)
            && var_part.chars().all(|c| c.is_alphanumeric() || c == '_')
        {
            return Some(var_part);
        }
    }
    None
}

/// Check if 'x' at position i is likely a multiplication operator.
/// True if preceded by digit/)/% and followed by digit/(/currency symbol.
/// Skips whitespace when checking context.
fn is_multiply_context(chars: &[char], i: usize) -> bool {
    let prev_ok = chars[..i]
        .iter()
        .rev()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| c.is_ascii_digit() || matches!(c, ')' | '%'));
    let next_ok = chars[i + 1..]
        .iter()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| c.is_ascii_digit() || matches!(c, '(' | '.') || is_currency_symbol(*c));
    prev_ok && next_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_currency_symbol_does_not_split_a_word() {
        let tokens = tokenize("Łódź = 5 Ł");
        assert!(has_token(&tokens, "Łódź", TokenType::Variable));
        assert!(has_token(&tokens, "Ł", TokenType::Currency));
        assert!(has_token(&tokenize("Ł5"), "Ł", TokenType::Currency));
    }

    #[test]
    fn a_label_is_one_token_and_keeps_the_text() {
        for (input, label) in [
            ("Item 1: 500", "Item 1:"),
            ("Rent (march): €850", "Rent (march):"),
            ("  Hotel, 3 nights: 3 * €95", "Hotel, 3 nights:"),
            ("km: 5", "km:"),
        ] {
            let tokens = tokenize(input);
            assert!(has_token(&tokens, label, TokenType::Label), "{input}");
            let text: String = tokens.iter().map(|t| t.text.as_str()).collect();
            assert_eq!(text, input);
        }
        for input in ["x + 2: 7", "12:30", "5 # note: 7", "1.5.2kg: 5"] {
            let tokens = tokenize(input);
            assert!(
                tokens.iter().all(|t| t.token_type != TokenType::Label),
                "{input}"
            );
        }
    }

    #[test]
    fn separators_are_comments_that_start_with_a_rule() {
        for (input, title) in [
            ("# ---", Some("")),
            ("#--------", Some("")),
            ("  // --- Home ---", Some("Home")),
            ("# --- Q1 2026", Some("Q1 2026")),
            ("# Home", None),
            ("# -- Home", None),
            ("# ---> Home", None),
            ("---", None),
            ("5 # ---", None),
        ] {
            assert_eq!(separator_title(input), title, "{input}");
        }
    }

    #[test]
    fn leading_dot_belongs_to_the_number() {
        let tokens = tokenize("-.5 + .25%");
        for literal in ["-.5", ".25%"] {
            assert!(has_token(&tokens, literal, TokenType::Number));
        }
    }

    #[test]
    fn configured_crypto_names_highlight_as_currencies_unless_shadowed() {
        let mut names = Names {
            currencies: HashSet::from(["hype".to_string(), "hyperliquid".to_string()]),
            ..Names::default()
        };
        let tokens = tokenize_with_names("2 HYPE in usd", &names);
        assert!(has_token(&tokens, "HYPE", TokenType::Currency));
        assert!(!has_token(&tokenize("2 hype"), "hype", TokenType::Currency));
        names.variables.insert("hype".to_string());
        let tokens = tokenize_with_names("2 hype", &names);
        assert!(has_token(&tokens, "hype", TokenType::Variable));
    }

    #[test]
    fn iso_codes_highlight_like_they_evaluate() {
        let tokens = tokenize("500 THB in EUR");
        assert!(has_token(&tokens, "THB", TokenType::Currency));
        assert!(!has_token(&tokenize("1 thb"), "thb", TokenType::Currency));
        assert!(has_token(&tokenize("1 CUP in L"), "CUP", TokenType::Unit));
        let variables = HashSet::from(["MAD".to_string()]);
        let tokens = tokenize_with_variables("2 MAD", &variables);
        assert!(has_token(&tokens, "MAD", TokenType::Variable));
        assert!(has_token(&tokenize("MAD = 7"), "MAD", TokenType::Variable));
    }

    /// Helper to find a token by text
    fn find_token<'a>(tokens: &'a [Token], text: &str) -> Option<&'a Token> {
        tokens.iter().find(|t| t.text == text)
    }

    /// Helper to check token type
    fn has_token(tokens: &[Token], text: &str, expected: TokenType) -> bool {
        find_token(tokens, text)
            .map(|t| t.token_type == expected)
            .unwrap_or(false)
    }

    #[test]
    fn test_simple_number() {
        let tokens = tokenize("42");
        assert!(has_token(&tokens, "42", TokenType::Number));
    }

    #[test]
    fn test_negative_number() {
        let tokens = tokenize("-5");
        assert!(has_token(&tokens, "-5", TokenType::Number));
    }

    #[test]
    fn test_percentage() {
        let tokens = tokenize("20%");
        assert!(has_token(&tokens, "20%", TokenType::Number));
    }

    #[test]
    fn test_operators() {
        let tokens = tokenize("1 + 2 - 3 * 4 / 5");
        assert!(has_token(&tokens, "+", TokenType::Operator));
        assert!(has_token(&tokens, "-", TokenType::Operator));
        assert!(has_token(&tokens, "*", TokenType::Operator));
        assert!(has_token(&tokens, "/", TokenType::Operator));
    }

    #[test]
    fn test_multiply_x_between_numbers() {
        let tokens = tokenize("2x3");
        assert!(has_token(&tokens, "x", TokenType::Operator));
    }

    #[test]
    fn test_multiply_x_with_spaces() {
        let tokens = tokenize("2 x 3");
        assert!(has_token(&tokens, "x", TokenType::Operator));
    }

    #[test]
    fn test_word_not_multiply() {
        // "tax" alone is plain text
        let tokens = tokenize("tax");
        assert!(has_token(&tokens, "tax", TokenType::Text));
    }

    #[test]
    fn test_variable_assignment() {
        let tokens = tokenize("tax = 20%");
        assert!(has_token(&tokens, "tax", TokenType::Variable));
        assert!(has_token(&tokens, "=", TokenType::Operator));
        assert!(has_token(&tokens, "20%", TokenType::Number));
    }

    #[test]
    fn test_known_variable_reference() {
        let variables = HashSet::from(["tax".to_string()]);
        let tokens = tokenize_with_variables("100 + tax", &variables);
        assert!(has_token(&tokens, "tax", TokenType::Variable));
    }

    #[test]
    fn test_language_catalog_constants_and_answer_aliases() {
        for input in ["pi", "e", "phi", "_", "ANS", "ans"] {
            let tokens = tokenize(input);
            assert!(has_token(&tokens, input, TokenType::Variable), "{input}");
        }
    }

    #[test]
    fn tokenization_preserves_input_exactly() {
        for input in [
            "total = €12.50 + tax // café 🧮",
            "2×3 in km",
            "π is prose, but 42% isn't",
            "aé🧮z",
            "",
        ] {
            let reconstructed = tokenize(input)
                .into_iter()
                .map(|token| token.text)
                .collect::<String>();
            assert_eq!(reconstructed, input);
        }
    }

    #[test]
    fn test_comment() {
        let tokens = tokenize("# this is a comment");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].token_type, TokenType::Comment);
    }

    #[test]
    fn test_comment_double_slash() {
        let tokens = tokenize("// this is also a comment");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].token_type, TokenType::Comment);
    }

    #[test]
    fn test_inline_comment_hash() {
        let tokens = tokenize("100 + 50 # note");
        assert!(has_token(&tokens, "100", TokenType::Number));
        assert!(has_token(&tokens, "# note", TokenType::Comment));
    }

    #[test]
    fn test_inline_comment_double_slash() {
        let tokens = tokenize("100 + 50 // note");
        assert!(has_token(&tokens, "100", TokenType::Number));
        assert!(has_token(&tokens, "// note", TokenType::Comment));
    }

    #[test]
    fn expression_prefix_excludes_comments_and_trailing_whitespace() {
        for (input, expected) in [
            ("100 + 50 // note", "100 + 50"),
            ("90° to rad   # angle", "90° to rad"),
            ("# comment", ""),
            ("1 + 2", "1 + 2"),
        ] {
            assert_eq!(expression_prefix(input), expected, "{input}");
        }
    }

    #[test]
    fn test_currency_symbol() {
        let tokens = tokenize("$100");
        assert!(has_token(&tokens, "$", TokenType::Currency));
        assert!(has_token(&tokens, "100", TokenType::Number));
    }

    #[test]
    fn test_currency_code() {
        let tokens = tokenize("100 USD");
        assert!(has_token(&tokens, "100", TokenType::Number));
        assert!(has_token(&tokens, "USD", TokenType::Currency));
    }

    #[test]
    fn test_unit() {
        let tokens = tokenize("5 km");
        assert!(has_token(&tokens, "5", TokenType::Number));
        assert!(has_token(&tokens, "km", TokenType::Unit));

        let tokens = tokenize("sin(90°) + 1 rad");
        assert!(has_token(&tokens, "sin", TokenType::Function));
        assert!(has_token(&tokens, "°", TokenType::Unit));
        assert!(has_token(&tokens, "rad", TokenType::Unit));
    }

    #[test]
    fn test_keywords() {
        let tokens = tokenize("$100 in EUR");
        assert!(has_token(&tokens, "in", TokenType::Keyword));

        let tokens = tokenize("20% of 100");
        assert!(has_token(&tokens, "of", TokenType::Keyword));

        let tokens = tokenize("5 km to miles");
        assert!(has_token(&tokens, "to", TokenType::Keyword));
    }

    #[test]
    fn test_functions() {
        let tokens = tokenize("sum(1, 2)");
        assert!(has_token(&tokens, "sum", TokenType::Function));
    }

    #[test]
    fn test_prose_with_numbers() {
        let tokens = tokenize("i put 10 usd here");
        assert!(has_token(&tokens, "i", TokenType::Text));
        assert!(has_token(&tokens, "put", TokenType::Text));
        assert!(has_token(&tokens, "10", TokenType::Number));
        assert!(has_token(&tokens, "usd", TokenType::Currency));
        assert!(has_token(&tokens, "here", TokenType::Text));
    }
}
