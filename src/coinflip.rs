//! Coinflip: the single-step game (`docs/FAIRNESS.md` §8 and §10).
//!
//! The assignment titles this game "Dice", but its rules are heads or tails;
//! it is implemented as the coinflip the rules describe.
//!
//! The player wagers on heads or tails. A correct pick pays
//! `floor(wager × 1.98)`, stake included; a wrong one pays nothing. The
//! multiplier follows from the win probability `1/2` and the 1% house edge.

use core::fmt;
use core::num::NonZeroU8;

use crate::SPEC_VERSION;
use crate::bet::{Bet, BetRejected, Limits};
#[cfg(feature = "serde")]
use crate::de::Object;
use crate::error::{BetError, VerifyError};
use crate::fairness::{ClientSeed, Commitment, Game, RevealedSeed, ServerSeed};
use crate::money::{Amount, Odds};

/// The house edge, in basis points: 1%.
pub const HOUSE_EDGE_BPS: u16 = 100;

/// The odds of every coinflip bet: 1 winning side of 2, 1% house edge.
// Both constants are evaluated at compile time: `None` would fail the build,
// so the `panic!` arms can never run.
pub const ODDS: Odds = match Odds::new(1, 2, HOUSE_EDGE_BPS) {
    Some(odds) => odds,
    None => panic!("invalid coinflip odds"),
};

const SIDES: NonZeroU8 = match NonZeroU8::new(2) {
    Some(n) => n,
    None => panic!("two sides"),
};

/// A side of the coin.
///
/// With the `serde` feature it is the string `"heads"` or `"tails"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "lowercase")
)]
pub enum Side {
    /// Heads, drawn as `0`.
    Heads,
    /// Tails, drawn as `1`.
    Tails,
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Heads => "heads",
            Self::Tails => "tails",
        })
    }
}

/// Only the strings: serde's derived impl would also read a side from
/// `{"heads": null}`.
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Side {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let side = String::deserialize(deserializer)?;
        match side.as_str() {
            "heads" => Ok(Self::Heads),
            "tails" => Ok(Self::Tails),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["heads", "tails"],
            )),
        }
    }
}

/// The finished game: everything needed to verify it.
///
/// With the `serde` feature it uses the JSON format of `docs/FAIRNESS.md`
/// §10.2, and a record that is not valid under §10.1 fails to deserialize.
/// Deserialize it from the JSON text (`serde_json::from_str`, `from_slice` or
/// `from_reader`), not from a `serde_json::Value`: a `Value` keeps only the
/// last of a repeated member name, so the record could not reject it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(from = "Object<RecordFields>")
)]
pub struct CoinflipRecord {
    /// The version of `docs/FAIRNESS.md` the game follows.
    pub spec: u16,
    /// The bet as the player sent it.
    pub bet: Bet,
    /// The house limits in force.
    pub limits: Limits,
    /// The side the player picked.
    pub pick: Side,
    /// The side drawn.
    pub outcome: Side,
    /// What the player got back, stake included: 0 on a loss.
    pub payout: Amount,
    /// The server seed, revealed.
    pub server_seed: RevealedSeed,
}

impl CoinflipRecord {
    /// Whether the player won.
    #[must_use]
    pub fn won(&self) -> bool {
        self.pick == self.outcome
    }
}

/// The fields of [`CoinflipRecord`], as read from an object.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordFields {
    spec: u16,
    bet: Bet,
    limits: Limits,
    pick: Side,
    outcome: Side,
    payout: Amount,
    server_seed: RevealedSeed,
}

#[cfg(feature = "serde")]
impl From<Object<RecordFields>> for CoinflipRecord {
    fn from(Object(fields): Object<RecordFields>) -> Self {
        let RecordFields {
            spec,
            bet,
            limits,
            pick,
            outcome,
            payout,
            server_seed,
        } = fields;
        Self {
            spec,
            bet,
            limits,
            pick,
            outcome,
            payout,
            server_seed,
        }
    }
}

/// The side drawn for a seed pair: `uniform_below(2)` on the stream of
/// `("coinflip", step 0)`, `0` is heads.
///
/// Only a revealed seed can be used, and revealing consumes the
/// [`ServerSeed`], so the side of a `ServerSeed` value cannot be computed
/// while it can still be played.
///
/// ```compile_fail,E0308
/// use honoroll_games::{ClientSeed, ServerSeed, coinflip};
/// let seed = ServerSeed::from_secret_bytes([7; 32]);
/// let client_seed: ClientSeed = "abc".parse().unwrap();
/// let side = coinflip::outcome(&seed, &client_seed); // needs a RevealedSeed
/// ```
#[must_use]
pub fn outcome(server_seed: &RevealedSeed, client_seed: &ClientSeed) -> Side {
    match server_seed.draw(Game::Coinflip, client_seed, 0, SIDES) {
        0 => Side::Heads,
        _ => Side::Tails,
    }
}

/// Plays one coinflip: validates the bet, reveals the seed and computes the
/// payout.
///
/// # Errors
///
/// [`BetRejected`] if the bet fails validation (`docs/FAIRNESS.md` §7). It
/// returns the seed unused, so its commitment stays valid.
pub fn play(
    seed: ServerSeed,
    bet: Bet,
    pick: Side,
    limits: Limits,
) -> Result<CoinflipRecord, BetRejected> {
    let win_payout = match check(seed.commitment(), &bet, &limits) {
        Ok(payout) => payout,
        Err(reason) => return Err(BetRejected { reason, seed }),
    };
    let server_seed = seed.reveal();
    let outcome = outcome(&server_seed, &bet.client_seed);
    Ok(CoinflipRecord {
        spec: SPEC_VERSION,
        payout: if outcome == pick {
            win_payout
        } else {
            Amount::ZERO
        },
        bet,
        limits,
        pick,
        outcome,
        server_seed,
    })
}

/// Verifies a finished coinflip against the bet and pick the player sent
/// (`docs/FAIRNESS.md` §10.3). Checks run in the order of the spec; the first
/// failure is returned.
///
/// # Errors
///
/// The first failing check, as a [`VerifyError`].
pub fn verify(record: &CoinflipRecord, sent_bet: &Bet, sent_pick: Side) -> Result<(), VerifyError> {
    if record.spec != SPEC_VERSION {
        return Err(VerifyError::UnsupportedSpec(record.spec));
    }
    if record.bet != *sent_bet {
        return Err(VerifyError::BetMismatch);
    }
    if record.pick != sent_pick {
        return Err(VerifyError::PickMismatch);
    }
    let commitment = record.server_seed.commitment();
    if commitment != record.bet.commitment {
        return Err(VerifyError::CommitmentMismatch);
    }
    let win_payout =
        check(commitment, &record.bet, &record.limits).map_err(VerifyError::InvalidBet)?;
    let outcome = outcome(&record.server_seed, &record.bet.client_seed);
    if outcome != record.outcome {
        return Err(VerifyError::OutcomeMismatch);
    }
    let payout = if outcome == record.pick {
        win_payout
    } else {
        Amount::ZERO
    };
    if payout != record.payout {
        return Err(VerifyError::PayoutMismatch);
    }
    Ok(())
}

/// Bet validation (`docs/FAIRNESS.md` §7). Returns the win payout, which is
/// then known to be within the cap.
fn check(commitment: Commitment, bet: &Bet, limits: &Limits) -> Result<Amount, BetError> {
    if bet.commitment != commitment {
        return Err(BetError::CommitmentMismatch);
    }
    let win_payout = ODDS.multiplier().payout(bet.wager);
    limits.check(bet.wager, win_payout)?;
    win_payout.ok_or(BetError::PayoutCapExceeded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example_bytes() -> [u8; 32] {
        core::array::from_fn(|i| u8::try_from(i).unwrap())
    }

    fn standard_limits() -> Limits {
        Limits::new(
            Amount::new(1),
            Amount::new(1_000_000),
            Amount::new(100_000_000),
        )
        .unwrap()
    }

    fn bet_for(seed: &ServerSeed, client_seed: &str, wager: u64) -> Bet {
        Bet {
            commitment: seed.commitment(),
            client_seed: client_seed.parse().unwrap(),
            wager: Amount::new(wager),
        }
    }

    /// The example of `docs/FAIRNESS.md` §8 and §10.2, played with `pick`.
    fn example(pick: Side) -> (CoinflipRecord, Bet) {
        let seed = ServerSeed::from_secret_bytes(example_bytes());
        let bet = bet_for(&seed, "player-seed", 10_000);
        (
            play(seed, bet.clone(), pick, standard_limits()).unwrap(),
            bet,
        )
    }

    #[test]
    fn odds_give_1_98() {
        assert_eq!(ODDS.win_probability(), (1, 2));
        assert_eq!(ODDS.house_edge_bps(), 100);
        assert_eq!(ODDS.multiplier().to_string(), "1.98000000");
    }

    #[test]
    fn spec_example_heads_wins() {
        let (record, bet) = example(Side::Heads);
        assert_eq!(record.outcome, Side::Heads);
        assert!(record.won());
        assert_eq!(record.payout, Amount::new(19_800));
        assert_eq!(record.spec, 1);
        assert_eq!(record.bet, bet);
        assert_eq!(
            record.server_seed,
            RevealedSeed::from_bytes(example_bytes())
        );
        assert_eq!(verify(&record, &bet, Side::Heads), Ok(()));
    }

    #[test]
    fn spec_example_tails_loses() {
        let (record, bet) = example(Side::Tails);
        assert_eq!(record.outcome, Side::Heads);
        assert!(!record.won());
        assert_eq!(record.payout, Amount::ZERO);
        assert_eq!(verify(&record, &bet, Side::Tails), Ok(()));
    }

    #[test]
    fn rejection_keeps_the_seed_usable() {
        let seed = ServerSeed::from_secret_bytes(example_bytes());
        let mut bet = bet_for(&seed, "player-seed", 10_000);
        let stale = ServerSeed::from_secret_bytes([0; 32]).commitment();
        let good = core::mem::replace(&mut bet.commitment, stale);

        let rejected = play(seed, bet.clone(), Side::Heads, standard_limits()).unwrap_err();
        assert_eq!(rejected.reason, BetError::CommitmentMismatch);
        assert_eq!(rejected.seed.commitment(), good);

        bet.commitment = good;
        let record = play(rejected.seed, bet, Side::Heads, standard_limits()).unwrap();
        assert_eq!(record.payout, Amount::new(19_800));
    }

    #[test]
    fn rejections_follow_the_spec_order() {
        let limits = |min, max, cap| {
            Limits::new(Amount::new(min), Amount::new(max), Amount::new(cap)).unwrap()
        };
        let cases = [
            // Commitment first, even when the wager is also out of bounds.
            (
                true,
                0,
                limits(10, 100, 1_000),
                BetError::CommitmentMismatch,
            ),
            (false, 9, limits(10, 100, 1_000), BetError::WagerBelowMin),
            (false, 101, limits(10, 100, 1_000), BetError::WagerAboveMax),
            // 100 × 1.98 = 198 > 197.
            (
                false,
                100,
                limits(10, 100, 197),
                BetError::PayoutCapExceeded,
            ),
            // The cap applies whatever the pick and outcome.
            (
                false,
                u64::MAX,
                limits(1, u64::MAX, u64::MAX),
                BetError::PayoutCapExceeded,
            ),
        ];
        for (stale, wager, limits, reason) in cases {
            let seed = ServerSeed::from_secret_bytes(example_bytes());
            let mut bet = bet_for(&seed, "player-seed", wager);
            if stale {
                bet.commitment = ServerSeed::from_secret_bytes([0; 32]).commitment();
            }
            let rejected = play(seed, bet, Side::Tails, limits).unwrap_err();
            assert_eq!(rejected.reason, reason, "wager {wager}");
        }
        // Exactly at the cap is accepted.
        let seed = ServerSeed::from_secret_bytes(example_bytes());
        let bet = bet_for(&seed, "player-seed", 100);
        assert!(play(seed, bet, Side::Tails, limits(10, 100, 198)).is_ok());
    }

    #[test]
    fn verify_reports_each_failing_check() {
        let (record, bet) = example(Side::Heads);
        let check = |record: &CoinflipRecord, bet: &Bet, pick| verify(record, bet, pick);

        let mut r = record.clone();
        r.spec = 2;
        r.payout = Amount::ZERO;
        assert_eq!(
            check(&r, &bet, Side::Heads),
            Err(VerifyError::UnsupportedSpec(2))
        );

        let mut other = bet.clone();
        other.wager = Amount::new(10_001);
        assert_eq!(
            check(&record, &other, Side::Heads),
            Err(VerifyError::BetMismatch)
        );

        assert_eq!(
            check(&record, &bet, Side::Tails),
            Err(VerifyError::PickMismatch)
        );

        let mut r = record.clone();
        let mut bytes = example_bytes();
        bytes[31] ^= 1;
        r.server_seed = RevealedSeed::from_bytes(bytes);
        assert_eq!(
            check(&r, &bet, Side::Heads),
            Err(VerifyError::CommitmentMismatch)
        );

        let mut r = record.clone();
        r.limits = Limits::new(Amount::new(1), Amount::new(10_000), Amount::new(19_799)).unwrap();
        assert_eq!(
            check(&r, &bet, Side::Heads),
            Err(VerifyError::InvalidBet(BetError::PayoutCapExceeded))
        );

        let mut r = record.clone();
        r.outcome = Side::Tails;
        assert_eq!(
            check(&r, &bet, Side::Heads),
            Err(VerifyError::OutcomeMismatch)
        );

        for payout in [19_799, 19_801, 0] {
            let mut r = record.clone();
            r.payout = Amount::new(payout);
            assert_eq!(
                check(&r, &bet, Side::Heads),
                Err(VerifyError::PayoutMismatch)
            );
        }
    }

    #[test]
    fn verify_reports_the_first_failure_in_spec_order() {
        // One fault per check, in the order of the spec. Each alone fails its
        // own check; with two faults the earlier check must be reported. Any
        // other order inverts some pair of consecutive checks, so testing the
        // consecutive pairs catches every reordering.
        type Game = (CoinflipRecord, Bet, Side);
        type Fault<'a> = &'a dyn Fn(&mut Game);
        let other = |side| match side {
            Side::Heads => Side::Tails,
            Side::Tails => Side::Heads,
        };
        let faults: [(VerifyError, Fault); 7] = [
            (VerifyError::UnsupportedSpec(2), &|(r, _, _)| r.spec = 2),
            (VerifyError::BetMismatch, &|(_, b, _)| {
                b.wager = Amount::new(b.wager.get() + 1);
            }),
            (VerifyError::PickMismatch, &|(_, _, p)| *p = other(*p)),
            (VerifyError::CommitmentMismatch, &|(r, _, _)| {
                let mut bytes = *r.server_seed.as_bytes();
                bytes[0] ^= 1;
                r.server_seed = RevealedSeed::from_bytes(bytes);
            }),
            (
                VerifyError::InvalidBet(BetError::WagerBelowMin),
                &|(r, _, _)| {
                    let min = Amount::new(r.bet.wager.get() + 1);
                    r.limits =
                        Limits::new(min, r.limits.max_wager(), r.limits.max_payout()).unwrap();
                },
            ),
            (VerifyError::OutcomeMismatch, &|(r, _, _)| {
                r.outcome = other(r.outcome);
            }),
            (VerifyError::PayoutMismatch, &|(r, _, _)| {
                r.payout = Amount::new(r.payout.get() + 1);
            }),
        ];
        let (record, bet) = example(Side::Heads);
        let with = |chosen: &[Fault]| {
            let mut game = (record.clone(), bet.clone(), Side::Heads);
            for fault in chosen {
                fault(&mut game);
            }
            verify(&game.0, &game.1, game.2)
        };

        for (error, fault) in &faults {
            assert_eq!(with(&[*fault]), Err(*error));
        }
        for pair in faults.windows(2) {
            assert_eq!(
                with(&[pair[0].1, pair[1].1]),
                Err(pair[0].0),
                "{:?} first",
                pair[0].0
            );
        }
        let all: Vec<_> = faults.iter().map(|(_, fault)| *fault).collect();
        assert_eq!(with(&all), Err(VerifyError::UnsupportedSpec(2)));
    }

    #[test]
    fn side_display() {
        assert_eq!(Side::Heads.to_string(), "heads");
        assert_eq!(Side::Tails.to_string(), "tails");
    }
}
