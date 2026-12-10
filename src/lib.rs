#![doc = include_str!("../README.md")]

mod bet;
mod card;
pub mod coinflip;
#[cfg(feature = "serde")]
mod de;
mod error;
mod fairness;
pub mod hilo;
mod money;

pub use bet::{Bet, BetRejected, Limits};
pub use card::{Card, Rank, Suit};
pub use error::{
    ActionError, BetError, CardError, ClientSeedError, EntropyError, HexError, LimitsError,
    VerifyError,
};
pub use fairness::{ClientSeed, Commitment, Game, RevealedSeed, ServerSeed};
pub use money::{Amount, Multiplier, Odds};

/// The version of `docs/FAIRNESS.md` this crate implements. Every record
/// carries it, and verification rejects any other version.
pub const SPEC_VERSION: u16 = 1;
