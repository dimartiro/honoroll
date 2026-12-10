//! Amounts, multipliers and the one pricing rule. This is the only module that
//! multiplies amounts: all arithmetic is integer, checked, and rounds down
//! (never in the player's favour).

#![deny(clippy::arithmetic_side_effects, clippy::as_conversions)]

use core::fmt;

/// Basis points in one: a house edge of 1% is 100 bps.
const BPS: u64 = 10_000;

/// An amount of the casino's currency, in minor units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(transparent)
)]
pub struct Amount(u64);

impl Amount {
    /// Zero.
    pub const ZERO: Self = Self(0);

    /// An amount of `minor_units`.
    #[must_use]
    pub const fn new(minor_units: u64) -> Self {
        Self(minor_units)
    }

    /// The amount in minor units.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl From<u64> for Amount {
    fn from(minor_units: u64) -> Self {
        Self(minor_units)
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The price of one bet: the probability of winning, `wins / outcomes` for
/// equally likely outcomes, and the house edge.
///
/// The multiplier follows from them as `(1 − edge) / p`, so every bet returns
/// exactly `1 − edge` of the wager on average, before rounding down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Odds {
    wins: u8,
    outcomes: u8,
    edge_bps: u16,
}

impl Odds {
    /// The odds of winning on `wins` of `outcomes` equally likely outcomes,
    /// with a house edge of `edge_bps` basis points.
    ///
    /// `None` unless `0 < wins < outcomes` (a bet that cannot lose or cannot
    /// win has no price) and `edge_bps < 10_000`.
    #[must_use]
    pub const fn new(wins: u8, outcomes: u8, edge_bps: u16) -> Option<Self> {
        if wins == 0 || wins >= outcomes || edge_bps >= 10_000 {
            return None;
        }
        Some(Self {
            wins,
            outcomes,
            edge_bps,
        })
    }

    /// The probability of winning, as `(wins, outcomes)`.
    #[must_use]
    pub const fn win_probability(self) -> (u8, u8) {
        (self.wins, self.outcomes)
    }

    /// The house edge in basis points.
    #[must_use]
    pub const fn house_edge_bps(self) -> u16 {
        self.edge_bps
    }

    /// The multiplier of a single bet at these odds, `(1 − edge) / p`,
    /// rounded down to the multiplier's precision.
    #[must_use]
    pub fn multiplier(self) -> Multiplier {
        // From ONE the product is at most 10^8 × 10^4 × 255 < 2^48, so the
        // fallback is unreachable.
        Multiplier::ONE
            .checked_compound(self)
            .unwrap_or(Multiplier::ONE)
    }

    /// `(1 − edge) / p` as the exact fraction `(numerator, denominator)`.
    fn ratio(self) -> (u64, u64) {
        let outcomes = u64::from(self.outcomes);
        let wins = u64::from(self.wins);
        // edge_bps < 10_000, so neither product can overflow or be zero.
        let keep = BPS.saturating_sub(u64::from(self.edge_bps));
        (keep.saturating_mul(outcomes), BPS.saturating_mul(wins))
    }
}

/// A payout multiplier in fixed point with 8 decimals: the value is
/// `raw / 10^8`.
///
/// Displayed with all 8 decimals, truncated (e.g. `1.98000000`, `2.13416666`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Multiplier(u128);

impl Multiplier {
    /// The scale: `raw` units per 1×.
    pub const SCALE: u128 = 100_000_000;

    /// 1×: the wager comes back unchanged.
    pub const ONE: Self = Self(Self::SCALE);

    /// A multiplier of `raw / 10^8`.
    #[must_use]
    pub const fn from_raw(raw: u128) -> Self {
        Self(raw)
    }

    /// The fixed-point value: the multiplier times `10^8`.
    #[must_use]
    pub const fn raw(self) -> u128 {
        self.0
    }

    /// The multiplier after one more winning bet at `odds`:
    /// `floor(raw × (10_000 − edge_bps) × outcomes / (10_000 × wins))`, with
    /// the full integer product computed before the single division.
    ///
    /// The running multiplier is rounded down once per step, so it never
    /// exceeds the exact product of the step prices. Multiplying the
    /// already-rounded single-step multipliers gives a different (wrong)
    /// result.
    ///
    /// `None` if the product does not fit in 128 bits.
    #[must_use]
    pub fn checked_compound(self, odds: Odds) -> Option<Self> {
        let (numerator, denominator) = odds.ratio();
        let product = self.0.checked_mul(u128::from(numerator))?;
        product.checked_div(u128::from(denominator)).map(Self)
    }

    /// `floor(wager × self)`: what the player gets back, stake included.
    ///
    /// `None` if the payout does not fit in an [`Amount`].
    #[must_use]
    pub fn payout(self, wager: Amount) -> Option<Amount> {
        let product = u128::from(wager.0).checked_mul(self.0)?;
        let payout = product.checked_div(Self::SCALE)?;
        u64::try_from(payout).ok().map(Amount)
    }
}

impl fmt::Display for Multiplier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.0.checked_div(Self::SCALE).unwrap_or_default();
        let fraction = self.0.checked_rem(Self::SCALE).unwrap_or_default();
        write!(f, "{whole}.{fraction:08}")
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::arithmetic_side_effects, clippy::as_conversions)]

    use super::*;

    /// Coinflip: 1 of 2 outcomes, 1% edge.
    fn coin() -> Odds {
        Odds::new(1, 2, 100).unwrap()
    }

    /// HiLo with `wins` winning ranks of 13, 1.5% edge.
    fn hilo(wins: u8) -> Odds {
        Odds::new(wins, 13, 150).unwrap()
    }

    #[test]
    fn odds_reject_bets_without_a_price() {
        assert_eq!(Odds::new(0, 2, 100), None, "cannot win");
        assert_eq!(Odds::new(2, 2, 100), None, "cannot lose");
        assert_eq!(Odds::new(3, 2, 100), None);
        assert_eq!(Odds::new(0, 0, 100), None);
        assert_eq!(Odds::new(1, 2, 10_000), None, "100% edge");
        assert!(Odds::new(1, 2, 9_999).is_some());
        assert!(Odds::new(1, 2, 0).is_some());
        assert_eq!(coin().win_probability(), (1, 2));
        assert_eq!(coin().house_edge_bps(), 100);
    }

    #[test]
    fn coinflip_multiplier_is_exactly_1_98() {
        assert_eq!(coin().multiplier(), Multiplier::from_raw(198_000_000));
        assert_eq!(coin().multiplier().to_string(), "1.98000000");
    }

    #[test]
    fn coinflip_payouts_round_down() {
        let m = coin().multiplier();
        for (wager, payout) in [
            (0, 0),
            (1, 1),
            (2, 3),
            (25, 49),
            (101, 199),
            (777, 1538),
            (10_000, 19_800),
        ] {
            assert_eq!(
                m.payout(Amount::new(wager)),
                Some(Amount::new(payout)),
                "wager {wager}"
            );
        }
    }

    #[test]
    fn return_to_player_is_exact_before_rounding_and_never_above_after() {
        // p × m = (wins / outcomes) × (numerator / denominator) is exactly
        // (BPS − edge) / BPS, and the rounded multiplier is the largest one
        // not above numerator / denominator.
        let mut all = vec![coin()];
        all.extend((1..=12).map(hilo));
        for odds in all {
            let (wins, outcomes) = odds.win_probability();
            let (numerator, denominator) = odds.ratio();
            assert_eq!(
                u64::from(wins) * numerator * BPS,
                u64::from(outcomes) * denominator * (BPS - u64::from(odds.house_edge_bps())),
                "{odds:?}"
            );
            let raw = odds.multiplier().raw();
            assert!(raw * u128::from(denominator) <= Multiplier::SCALE * u128::from(numerator));
            assert!(
                (raw + 1) * u128::from(denominator) > Multiplier::SCALE * u128::from(numerator)
            );
        }
    }

    #[test]
    fn hilo_single_step_multipliers() {
        let expected = [
            1_280_500_000,
            640_250_000,
            426_833_333,
            320_125_000,
            256_100_000,
            213_416_666,
            182_928_571,
            160_062_500,
            142_277_777,
            128_050_000,
            116_409_090,
            106_708_333,
        ];
        for (wins, raw) in (1..=12).zip(expected) {
            assert_eq!(hilo(wins).multiplier().raw(), raw, "w={wins}");
        }
    }

    #[test]
    fn compounding_rounds_once_per_step() {
        // Three wins at w = 12, 12, 11, then a payout on 10 000.
        let m = Multiplier::ONE.checked_compound(hilo(12)).unwrap();
        assert_eq!(m.raw(), 106_708_333);
        let m = m.checked_compound(hilo(12)).unwrap();
        assert_eq!(m.raw(), 113_866_683);
        let m = m.checked_compound(hilo(11)).unwrap();
        assert_eq!(m.raw(), 132_551_170);
        assert_eq!(m.payout(Amount::new(10_000)), Some(Amount::new(13_255)));

        // 25 wins at w = 12. Multiplying the rounded single-step multiplier
        // instead would give 506 942 105.
        let streak = (0..25).try_fold(Multiplier::ONE, |m, _| m.checked_compound(hilo(12)));
        assert_eq!(streak.unwrap().raw(), 506_942_137);
        let step = hilo(12).multiplier().raw();
        let naive = (0..25).fold(Multiplier::SCALE, |m, _| m * step / Multiplier::SCALE);
        assert_eq!(naive, 506_942_105);
    }

    #[test]
    fn payout_is_the_floor_of_the_exact_product() {
        let multipliers = [
            coin().multiplier(),
            hilo(6).multiplier(),
            hilo(7).multiplier(),
        ];
        for m in multipliers {
            for wager in (0..2_000).chain([u64::from(u32::MAX), 1 << 60]) {
                let payout = u128::from(m.payout(Amount::new(wager)).unwrap().get());
                let exact = u128::from(wager) * m.raw();
                assert!(
                    payout * Multiplier::SCALE <= exact && exact < (payout + 1) * Multiplier::SCALE
                );
            }
        }
    }

    #[test]
    fn overflow_is_reported_not_wrapped() {
        let max = Amount::new(u64::MAX);
        assert_eq!(Multiplier::ONE.payout(max), Some(max));
        assert_eq!(coin().multiplier().payout(max), None);
        assert_eq!(Multiplier::from_raw(u128::MAX).payout(Amount::new(2)), None);
        assert_eq!(
            Multiplier::from_raw(u128::MAX).checked_compound(coin()),
            None
        );
    }

    #[test]
    fn display_truncates_to_8_decimals() {
        assert_eq!(Multiplier::ONE.to_string(), "1.00000000");
        assert_eq!(hilo(6).multiplier().to_string(), "2.13416666");
        assert_eq!(hilo(1).multiplier().to_string(), "12.80500000");
        assert_eq!(Multiplier::from_raw(5).to_string(), "0.00000005");
        assert_eq!(Amount::new(19_800).to_string(), "19800");
    }
}
