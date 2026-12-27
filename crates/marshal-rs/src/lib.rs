//! Reads and writes Ruby's Marshal format (4.8), as used by RPG Maker VX Ace.
//!
//! Began as a copy of marshal-rs 2.0.0 and is maintained here. What matters
//! is that a save survives: `dump(&load(bytes)?)` gives the same bytes for
//! anything Ruby writes. Shared and cyclic references stay references
//! ([`ValueType::Link`]), and encodings, instance variables and unusual types
//! are kept. [`load_lossless`] checks that for the data at hand.
#![forbid(unsafe_code)]

mod constants;
mod dump;
mod load;
#[cfg(test)]
mod tests;
mod types;

pub use dump::{dump, DumpError};
pub use load::{load, load_lossless, load_prefix, LoadError, MAX_DEPTH};
pub use types::{Fields, Graph, HashMap, Value, ValueType};
