//! Provably fair casino games: rules, payouts, commit-reveal fairness and
//! verification.
//!
//! The normative fairness specification is `docs/FAIRNESS.md`.
//!
//! Feature `serde`: (de)serialization of bets and records in the JSON format
//! of the specification. Deserialization validates every invariant, so a
//! parsed record is well-formed before it is verified.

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
