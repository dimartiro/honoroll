//! Provably fair casino games: rules, payouts, commit-reveal fairness and
//! verification.
//!
//! The normative fairness specification is `docs/FAIRNESS.md`.

mod error;
mod fairness;
mod money;

pub use error::{ClientSeedError, EntropyError, HexError};
pub use fairness::{ClientSeed, Commitment, Game, RevealedSeed, ServerSeed};
pub use money::{Amount, Multiplier, Odds};
