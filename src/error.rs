//! Error types, one per kind of failure.

use thiserror::Error;

/// A string is not a valid client seed (`docs/FAIRNESS.md` §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ClientSeedError {
    /// The client seed is empty.
    #[error("client seed is empty")]
    Empty,
    /// The client seed is longer than 64 characters.
    #[error("client seed has {0} characters, at most 64 are allowed")]
    TooLong(usize),
    /// The client seed has a character outside `A-Z`, `a-z`, `0-9`, `_` and `-`.
    #[error("client seed may only contain A-Z, a-z, 0-9, '_' and '-'")]
    InvalidCharacter,
}

/// A string is not 32 bytes written as 64 lowercase hex characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum HexError {
    /// The string does not have exactly 64 characters.
    #[error("expected 64 hex characters, got {0}")]
    Length(usize),
    /// The string has a character other than `0-9` and `a-f`.
    #[error("expected lowercase hex digits (0-9, a-f)")]
    InvalidDigit,
}

/// The operating system's random number generator failed.
#[derive(Debug, Error)]
#[error("the operating system's random number generator failed: {0}")]
pub struct EntropyError(pub(crate) getrandom::Error);
