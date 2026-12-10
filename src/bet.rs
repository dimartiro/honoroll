//! The player's bet and the house limits it is validated against
//! (`docs/FAIRNESS.md` §4 and §7).

#[cfg(feature = "serde")]
use crate::de::Object;
use crate::error::{BetError, LimitsError};
use crate::fairness::{ClientSeed, Commitment, ServerSeed};
use crate::money::Amount;

/// What the player sends to place a bet, on top of the game-specific choice.
///
/// `commitment` echoes the commitment the player was shown. A game only
/// accepts the bet if it matches its server seed, which binds the player's
/// client seed to a commitment the server made before seeing it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(from = "Object<BetFields>")
)]
pub struct Bet {
    /// The commitment the player was shown.
    pub commitment: Commitment,
    /// The player's seed, chosen after seeing the commitment.
    pub client_seed: ClientSeed,
    /// The amount wagered.
    pub wager: Amount,
}

/// The house limits for a game: `1 ≤ min_wager ≤ max_wager ≤ max_payout`.
///
/// They are part of every record, so a record can be verified on its own.
///
/// With the `serde` feature, deserialization enforces the same invariant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "Object<LimitsFields>")
)]
pub struct Limits {
    min_wager: Amount,
    max_wager: Amount,
    max_payout: Amount,
}

impl Limits {
    /// Validates the limits.
    ///
    /// # Errors
    ///
    /// [`LimitsError`] unless `1 ≤ min_wager ≤ max_wager ≤ max_payout`.
    pub fn new(
        min_wager: Amount,
        max_wager: Amount,
        max_payout: Amount,
    ) -> Result<Self, LimitsError> {
        if min_wager == Amount::ZERO {
            return Err(LimitsError::MinWagerIsZero);
        }
        if min_wager > max_wager {
            return Err(LimitsError::MinWagerAboveMaxWager);
        }
        if max_wager > max_payout {
            return Err(LimitsError::MaxWagerAboveMaxPayout);
        }
        Ok(Self {
            min_wager,
            max_wager,
            max_payout,
        })
    }

    /// The smallest wager accepted.
    #[must_use]
    pub const fn min_wager(&self) -> Amount {
        self.min_wager
    }

    /// The largest wager accepted.
    #[must_use]
    pub const fn max_wager(&self) -> Amount {
        self.max_wager
    }

    /// The largest payout the house allows for one game.
    #[must_use]
    pub const fn max_payout(&self) -> Amount {
        self.max_payout
    }

    /// The game-independent checks of `docs/FAIRNESS.md` §7, in order: the
    /// wager is within `[min_wager, max_wager]` and `best_payout`, the most
    /// the game can pay for this wager, is within `max_payout`. `None` means
    /// the best payout does not even fit in an [`Amount`].
    ///
    /// # Errors
    ///
    /// The first failing check, as a [`BetError`].
    pub(crate) fn check(&self, wager: Amount, best_payout: Option<Amount>) -> Result<(), BetError> {
        if wager < self.min_wager {
            return Err(BetError::WagerBelowMin);
        }
        if wager > self.max_wager {
            return Err(BetError::WagerAboveMax);
        }
        match best_payout {
            Some(payout) if payout <= self.max_payout => Ok(()),
            _ => Err(BetError::PayoutCapExceeded),
        }
    }
}

/// The fields of [`Bet`], as read from an object.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BetFields {
    commitment: Commitment,
    client_seed: ClientSeed,
    wager: Amount,
}

#[cfg(feature = "serde")]
impl From<Object<BetFields>> for Bet {
    fn from(Object(fields): Object<BetFields>) -> Self {
        let BetFields {
            commitment,
            client_seed,
            wager,
        } = fields;
        Self {
            commitment,
            client_seed,
            wager,
        }
    }
}

/// The fields of [`Limits`], as read from an object, before the invariant is
/// checked.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitsFields {
    min_wager: Amount,
    max_wager: Amount,
    max_payout: Amount,
}

#[cfg(feature = "serde")]
impl TryFrom<Object<LimitsFields>> for Limits {
    type Error = LimitsError;

    fn try_from(Object(fields): Object<LimitsFields>) -> Result<Self, Self::Error> {
        Self::new(fields.min_wager, fields.max_wager, fields.max_payout)
    }
}

/// A rejected bet. It hands the server seed back unused, so its commitment
/// stays valid for the player's next attempt.
#[derive(Debug, thiserror::Error)]
#[error("bet rejected: {reason}")]
pub struct BetRejected {
    /// Why the bet was rejected.
    pub reason: BetError,
    /// The server seed, unused.
    pub seed: ServerSeed,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(n: u64) -> Amount {
        Amount::new(n)
    }

    fn limits(min: u64, max: u64, cap: u64) -> Result<Limits, LimitsError> {
        Limits::new(amount(min), amount(max), amount(cap))
    }

    #[test]
    fn limits_invariant() {
        assert_eq!(limits(0, 10, 20), Err(LimitsError::MinWagerIsZero));
        assert_eq!(limits(11, 10, 20), Err(LimitsError::MinWagerAboveMaxWager));
        assert_eq!(limits(1, 21, 20), Err(LimitsError::MaxWagerAboveMaxPayout));
        let l = limits(1, 1, 1).unwrap();
        assert_eq!(
            (l.min_wager(), l.max_wager(), l.max_payout()),
            (amount(1), amount(1), amount(1))
        );
        assert!(limits(1, u64::MAX, u64::MAX).is_ok());
    }

    #[test]
    fn check_applies_the_spec_order() {
        let l = limits(10, 100, 198).unwrap();
        // Below the minimum wins over an overflowing payout.
        assert_eq!(l.check(amount(9), None), Err(BetError::WagerBelowMin));
        assert_eq!(
            l.check(amount(0), Some(amount(0))),
            Err(BetError::WagerBelowMin)
        );
        assert_eq!(
            l.check(amount(101), Some(amount(1))),
            Err(BetError::WagerAboveMax)
        );
        assert_eq!(
            l.check(amount(100), Some(amount(199))),
            Err(BetError::PayoutCapExceeded)
        );
        assert_eq!(l.check(amount(100), None), Err(BetError::PayoutCapExceeded));
        // Every bound is inclusive.
        assert_eq!(l.check(amount(10), Some(amount(19))), Ok(()));
        assert_eq!(l.check(amount(100), Some(amount(198))), Ok(()));
    }

    #[test]
    fn rejection_message_names_the_reason() {
        // That a game hands the seed back unused is tested where games reject
        // bets (`coinflip::play`), not here.
        let rejected = BetRejected {
            reason: BetError::WagerBelowMin,
            seed: ServerSeed::from_secret_bytes([9; 32]),
        };
        assert_eq!(
            rejected.to_string(),
            "bet rejected: wager is below the minimum"
        );
    }
}
