//! Python's own rules where pytts's answers depend on them.
//!
//! The Python original turns values into text and text into values with Python's built-ins and with
//! PyYAML. Its answers (config files, JSON, error messages) show those rules, so the Rust port follows
//! them here once: Python values ([`Py`]), `repr()` and `str()`, `int()` and `float()` of text, the
//! whitespace and digits Python's str methods know (tables made from Python itself), and YAML as
//! PyYAML's `safe_load` reads it and `safe_dump` writes it (rust/research/yaml.md).

#![forbid(unsafe_code)]

pub mod argparse;
pub mod datetime;
pub mod difflib;
pub mod hash;
mod json;
mod num;
mod pyjson;
pub mod random;
pub mod re;
mod tables;
mod text;
pub mod textwrap;
mod value;
mod yaml_dump;
mod yaml_load;

pub use json::{from_json, to_json};
pub use num::{
    float_divmod, float_from_str, float_repr, format_g, int_from_float, int_from_str, int_to_f64,
    ratio_pow10, round_float,
};
pub use pyjson::{
    Opts as JsonOpts, dumps as json_dumps, dumps_opts as json_dumps_opts, loads as json_loads,
    loads_strict as json_loads_strict, raw_decode as json_raw_decode,
};
pub use text::{
    bytes_repr, capitalize, casefold, combining, decimal_value, fromhex, html_escape, is_alnum,
    is_alpha, is_decimal, is_digit, is_mark_nonspacing, is_printable, is_space, is_titlecase,
    is_upper_str, is_word, lower, nfc, nfd, nfkc, nfkd, other_spelling, split_words, splitlines,
    str_is_digit, str_repr, strip, title, title_char, upper,
};
pub use value::{Date, DateTime, Dict, Py};
pub use yaml_dump::{DumpOptions, safe_dump};
pub use yaml_load::{YamlError, YamlErrorKind, safe_load};
