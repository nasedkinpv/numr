//! WebAssembly bindings for numr-editor
//!
//! This module provides wasm-bindgen bindings for syntax highlighting.
//! Enable the "wasm" feature to use these bindings.

#![cfg(feature = "wasm")]

use wasm_bindgen::prelude::*;

use crate::highlight::{
    expression_prefix, separator_title as line_separator_title, tokenize as tokenize_line,
    tokenize_with_names as tokenize_line_with_names,
    tokenize_with_variables as tokenize_line_with_variables, Names,
};
use std::collections::HashSet;

/// Initialize panic hook for better error messages in the browser console
#[wasm_bindgen(start)]
pub fn init() {
    console_error_panic_hook::set_once();
}

/// Tokenize a line and return JSON array of tokens
#[wasm_bindgen]
pub fn tokenize(input: &str) -> String {
    tokens_to_json(tokenize_line(input))
}

/// Tokenize a line and promote known variable references.
#[wasm_bindgen(js_name = tokenizeWithVariables)]
pub fn tokenize_with_variables(input: &str, variable_names: &str) -> String {
    let variables: HashSet<String> = variable_names.lines().map(str::to_owned).collect();
    tokens_to_json(tokenize_line_with_variables(input, &variables))
}

/// Tokenize a line with known variables and the spellings of the
/// cryptocurrencies configured on the engine, both newline-separated.
#[wasm_bindgen(js_name = tokenizeWithNames)]
pub fn tokenize_with_names(input: &str, variable_names: &str, currency_names: &str) -> String {
    let names = Names {
        variables: variable_names.lines().map(str::to_owned).collect(),
        currencies: currency_names.lines().map(str::to_lowercase).collect(),
    };
    tokens_to_json(tokenize_line_with_names(input, &names))
}

/// Return the UTF-16 offset where the executable expression ends.
#[wasm_bindgen(js_name = expressionPrefixUtf16Len)]
pub fn expression_prefix_utf16_len(input: &str) -> usize {
    expression_prefix(input).encode_utf16().count()
}

/// Title of a separator line such as `# --- Home`; undefined for any other line.
#[wasm_bindgen(js_name = separatorTitle)]
pub fn separator_title(input: &str) -> Option<String> {
    line_separator_title(input).map(str::to_owned)
}

fn tokens_to_json(tokens: impl serde::Serialize) -> String {
    serde_json::to_string(&tokens).unwrap_or_else(|_| "[]".to_string())
}
