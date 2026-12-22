pub mod highlight;
mod text;

#[cfg(feature = "wasm")]
pub mod wasm;

pub use highlight::{
    expression_prefix, separator_title, tokenize, tokenize_with_names, tokenize_with_variables,
    Names, Token, TokenType,
};
pub use text::char_to_byte_idx;
