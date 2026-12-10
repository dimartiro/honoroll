//! Provably fair casino games: rules, payouts, commit-reveal fairness and
//! verification.
//!
//! The normative fairness specification is `docs/FAIRNESS.md`.

mod bet;
pub mod coinflip;
mod error;
mod fairness;
mod money;

pub use bet::{Bet, BetRejected, Limits};
pub use error::{BetError, ClientSeedError, EntropyError, HexError, LimitsError, VerifyError};
pub use fairness::{ClientSeed, Commitment, Game, RevealedSeed, ServerSeed};
pub use money::{Amount, Multiplier, Odds};

/// The version of `docs/FAIRNESS.md` this crate implements. Every record
/// carries it, and verification rejects any other version.
pub const SPEC_VERSION: u16 = 1;
