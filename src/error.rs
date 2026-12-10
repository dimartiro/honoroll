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

/// A string is not a card written as in `docs/FAIRNESS.md` §9.1, such as `QH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("expected a card such as \"QH\": a rank from A23456789TJQK, then a suit from CDHS")]
pub struct CardError;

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

/// Why an action on a HiLo round was rejected (`docs/FAIRNESS.md` §9.3). A
/// rejected action changes nothing and draws no card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ActionError {
    /// The round is already lost or cashed out.
    #[error("the round is over")]
    RoundOver,
    /// The round has already skipped 52 cards.
    #[error("the round has already skipped 52 cards")]
    SkipLimitReached,
    /// No rank wins the prediction: lower on an ace, or higher on a king.
    #[error("no rank wins this prediction")]
    ImpossiblePrediction,
    /// A win would take the payout above `max_payout`.
    #[error("a win would pay more than the cap")]
    PayoutCapExceeded,
}

/// Why a finished game's record does not verify (`docs/FAIRNESS.md` §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum VerifyError {
    /// The record follows a specification version this crate does not know.
    #[error("unsupported spec version {0}")]
    UnsupportedSpec(u16),
    /// The record's bet differs from the bet the player sent.
    #[error("the record's bet differs from the bet the player sent")]
    BetMismatch,
    /// Coinflip: the record's pick differs from the pick the player sent.
    #[error("the record's pick differs from the pick the player sent")]
    PickMismatch,
    /// HiLo: the record's actions differ from the actions the player sent.
    #[error("the record's actions differ from the actions the player sent")]
    ActionMismatch,
    /// The revealed server seed does not hash to the bet's commitment.
    #[error("the revealed server seed does not match the commitment")]
    CommitmentMismatch,
    /// The bet should have been rejected under the record's limits.
    #[error("the bet should have been rejected: {0}")]
    InvalidBet(BetError),
    /// Coinflip: the recorded outcome differs from the one the seeds produce.
    #[error("the recorded outcome differs from the one the seeds produce")]
    OutcomeMismatch,
    /// HiLo: the rules reject one of the record's actions.
    #[error("action {index} should have been rejected: {error}")]
    IllegalAction {
        /// The position of the action in the record, from 0.
        index: usize,
        /// Why the rules reject it.
        error: ActionError,
    },
    /// HiLo: the recorded cards differ from the ones the seeds produce.
    #[error("the recorded cards differ from the ones the seeds produce")]
    CardMismatch,
    /// HiLo: the record's actions leave the round open.
    #[error("the record's actions leave the round open")]
    NotFinished,
    /// The recorded payout differs from the one the rules give.
    #[error("the recorded payout differs from the one the rules give")]
    PayoutMismatch,
}
