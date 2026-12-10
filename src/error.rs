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

/// House limits that violate `1 ≤ min_wager ≤ max_wager ≤ max_payout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum LimitsError {
    /// `min_wager` is zero.
    #[error("min_wager must be at least 1")]
    MinWagerIsZero,
    /// `min_wager` is above `max_wager`.
    #[error("min_wager is above max_wager")]
    MinWagerAboveMaxWager,
    /// `max_wager` is above `max_payout`.
    #[error("max_wager is above max_payout")]
    MaxWagerAboveMaxPayout,
}

/// Why a bet was rejected (`docs/FAIRNESS.md` §7). Checks run in the order
/// of the variants; the first failure is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BetError {
    /// The bet does not echo the commitment of the server seed.
    #[error("bet does not echo the current commitment")]
    CommitmentMismatch,
    /// The wager is below `min_wager`.
    #[error("wager is below the minimum")]
    WagerBelowMin,
    /// The wager is above `max_wager`.
    #[error("wager is above the maximum")]
    WagerAboveMax,
    /// The most the game could pay for this wager is above `max_payout`.
    #[error("the best possible payout for this wager is above the cap")]
    PayoutCapExceeded,
}
