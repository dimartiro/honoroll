//! Provably fair casino games: rules, payouts, commit-reveal fairness and
//! verification.
//!
//! The normative fairness specification is `docs/FAIRNESS.md`.

mod bet;
mod error;
mod fairness;
mod money;

pub use bet::{Bet, BetRejected, Limits};
pub use error::{BetError, ClientSeedError, EntropyError, HexError, LimitsError};
pub use fairness::{ClientSeed, Commitment, Game, RevealedSeed, ServerSeed};
pub use money::{Amount, Multiplier, Odds};
