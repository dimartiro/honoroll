//! Property tests: for random seeds, client seeds, wagers, picks and limits,
//! every game follows the rules, every finished game verifies, every rejection
//! leaves the seed usable, and every tampered record fails with its error.

#![allow(
    clippy::unwrap_used,
    reason = "test helpers: a failure is a test failure"
)]

use honoroll_games::coinflip::{self, CoinflipRecord, Side};
use honoroll_games::{
    Amount, Bet, BetError, ClientSeed, Limits, RevealedSeed, ServerSeed, VerifyError,
};
use proptest::prelude::*;

fn side() -> impl Strategy<Value = Side> {
    prop_oneof![Just(Side::Heads), Just(Side::Tails)]
}

fn client_seed() -> impl Strategy<Value = ClientSeed> {
    "[A-Za-z0-9_-]{1,64}".prop_map(|s| ClientSeed::new(s).unwrap())
}

/// Any valid limits: `1 ≤ min_wager ≤ max_wager ≤ max_payout`, mostly small.
fn limits() -> impl Strategy<Value = Limits> {
    prop_oneof![1..=6_000_u64, 1..=u64::MAX]
        .prop_flat_map(|cap| (1..=cap, Just(cap)))
        .prop_flat_map(|(max, cap)| (1..=max, Just(max), Just(cap)))
        .prop_map(|(min, max, cap)| {
            Limits::new(Amount::new(min), Amount::new(max), Amount::new(cap)).unwrap()
        })
}

/// Limits and a wager drawn relative to them: within the wager range (where
/// the payout cap can still reject it), below the minimum, above the maximum,
/// or anything. Weighted toward the wager range, so about a third of the bets
/// are accepted and a sixth hit the payout cap.
fn limits_and_wager() -> impl Strategy<Value = (Limits, u64)> {
    limits().prop_flat_map(|limits| {
        let (min, max) = (limits.min_wager().get(), limits.max_wager().get());
        (
            Just(limits),
            prop_oneof![
                3 => min..=max,
                1 => 0..=min,
                1 => max..=u64::MAX,
                1 => any::<u64>(),
            ],
        )
    })
}

/// The rules, written out independently: the win payout is
/// `floor(wager × 99 / 50)`, and the bet checks run in the order of the spec.
fn win_payout(wager: u64) -> u128 {
    u128::from(wager) * 99 / 50
}

fn expected_rejection(wager: u64, limits: &Limits) -> Option<BetError> {
    if wager < limits.min_wager().get() {
        Some(BetError::WagerBelowMin)
    } else if wager > limits.max_wager().get() {
        Some(BetError::WagerAboveMax)
    } else if win_payout(wager) > u128::from(limits.max_payout().get()) {
        Some(BetError::PayoutCapExceeded)
    } else {
        None
    }
}

fn bet(seed: &ServerSeed, client_seed: ClientSeed, wager: u64) -> Bet {
    Bet {
        commitment: seed.commitment(),
        client_seed,
        wager: Amount::new(wager),
    }
}

/// A finished game. Wagers are drawn within the limits so that it is accepted.
fn finished_game() -> impl Strategy<Value = (CoinflipRecord, Bet)> {
    (any::<[u8; 32]>(), client_seed(), side(), 1..=1_000_000_u64).prop_map(
        |(bytes, client_seed, pick, wager)| {
            let limits = Limits::new(
                Amount::new(1),
                Amount::new(1_000_000),
                Amount::new(1_980_000),
            )
            .unwrap();
            let seed = ServerSeed::from_secret_bytes(bytes);
            let bet = bet(&seed, client_seed, wager);
            (
                coinflip::play(seed, bet.clone(), pick, limits).unwrap(),
                bet,
            )
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn play_follows_the_rules(
        bytes in any::<[u8; 32]>(),
        client_seed in client_seed(),
        pick in side(),
        (limits, wager) in limits_and_wager(),
    ) {
        let seed = ServerSeed::from_secret_bytes(bytes);
        let bet = bet(&seed, client_seed, wager);
        match coinflip::play(seed, bet.clone(), pick, limits) {
            Ok(record) => {
                prop_assert_eq!(expected_rejection(wager, &limits), None);
                prop_assert_eq!(&record.bet, &bet);
                prop_assert_eq!(record.pick, pick);
                prop_assert_eq!(record.server_seed, RevealedSeed::from_bytes(bytes));
                prop_assert_eq!(record.outcome, coinflip::outcome(&record.server_seed, &bet.client_seed));
                let expected = if record.outcome == pick { win_payout(wager) } else { 0 };
                prop_assert_eq!(u128::from(record.payout.get()), expected);
                prop_assert!(record.payout <= limits.max_payout());
                prop_assert_eq!(coinflip::verify(&record, &bet, pick), Ok(()));
            }
            Err(rejected) => {
                prop_assert_eq!(Some(rejected.reason), expected_rejection(wager, &limits));
                // The seed comes back unused.
                prop_assert_eq!(rejected.seed.commitment(), bet.commitment);
            }
        }
    }

    #[test]
    fn play_is_deterministic_and_the_outcome_ignores_the_pick(
        bytes in any::<[u8; 32]>(),
        client_seed in client_seed(),
        wager in 1..=1_000_u64,
    ) {
        let limits = Limits::new(Amount::new(1), Amount::new(1_000), Amount::new(1_980)).unwrap();
        let play = |pick| {
            let seed = ServerSeed::from_secret_bytes(bytes);
            let bet = bet(&seed, client_seed.clone(), wager);
            coinflip::play(seed, bet, pick, limits).unwrap()
        };
        let heads = play(Side::Heads);
        prop_assert_eq!(&play(Side::Heads), &heads);
        let tails = play(Side::Tails);
        prop_assert_eq!(heads.outcome, tails.outcome);
        // Exactly one of the two picks wins.
        prop_assert_ne!(heads.payout == Amount::ZERO, tails.payout == Amount::ZERO);
    }

    #[test]
    fn a_stale_commitment_is_rejected_and_the_seed_stays_usable(
        bytes in any::<[u8; 32]>(),
        other in any::<[u8; 32]>(),
        client_seed in client_seed(),
        pick in side(),
    ) {
        prop_assume!(bytes != other);
        let limits = Limits::new(Amount::new(1), Amount::new(1_000), Amount::new(1_980)).unwrap();
        let seed = ServerSeed::from_secret_bytes(bytes);
        let mut bet = bet(&seed, client_seed, 500);
        let current = core::mem::replace(&mut bet.commitment, ServerSeed::from_secret_bytes(other).commitment());

        let rejected = coinflip::play(seed, bet.clone(), pick, limits).unwrap_err();
        prop_assert_eq!(rejected.reason, BetError::CommitmentMismatch);
        prop_assert_eq!(rejected.seed.commitment(), current);

        bet.commitment = current;
        let record = coinflip::play(rejected.seed, bet.clone(), pick, limits).unwrap();
        prop_assert_eq!(coinflip::verify(&record, &bet, pick), Ok(()));
    }

    #[test]
    fn a_tampered_seed_breaks_the_commitment((record, bet) in finished_game(), bit in 0..256_usize) {
        let mut bytes = *record.server_seed.as_bytes();
        bytes[bit / 8] ^= 1 << (bit % 8);
        let mut tampered = record.clone();
        tampered.server_seed = RevealedSeed::from_bytes(bytes);
        prop_assert_eq!(coinflip::verify(&tampered, &bet, record.pick), Err(VerifyError::CommitmentMismatch));
    }

    #[test]
    fn a_tampered_result_is_caught((record, bet) in finished_game(), delta in 1..=u64::MAX) {
        let mut tampered = record.clone();
        tampered.payout = Amount::new(record.payout.get().wrapping_add(delta));
        prop_assert_eq!(coinflip::verify(&tampered, &bet, record.pick), Err(VerifyError::PayoutMismatch));

        let mut tampered = record.clone();
        tampered.outcome = match record.outcome {
            Side::Heads => Side::Tails,
            Side::Tails => Side::Heads,
        };
        prop_assert_eq!(coinflip::verify(&tampered, &bet, record.pick), Err(VerifyError::OutcomeMismatch));
    }

    #[test]
    fn a_record_for_another_bet_or_pick_is_caught((record, bet) in finished_game(), wager in any::<u64>()) {
        let other_pick = match record.pick {
            Side::Heads => Side::Tails,
            Side::Tails => Side::Heads,
        };
        prop_assert_eq!(coinflip::verify(&record, &bet, other_pick), Err(VerifyError::PickMismatch));

        prop_assume!(wager != bet.wager.get());
        let mut other_bet = bet.clone();
        other_bet.wager = Amount::new(wager);
        prop_assert_eq!(coinflip::verify(&record, &other_bet, record.pick), Err(VerifyError::BetMismatch));
    }

    #[test]
    fn another_spec_version_is_rejected((record, bet) in finished_game(), spec in any::<u16>()) {
        prop_assume!(spec != honoroll_games::SPEC_VERSION);
        let mut tampered = record;
        tampered.spec = spec;
        prop_assert_eq!(coinflip::verify(&tampered, &bet, tampered.pick), Err(VerifyError::UnsupportedSpec(spec)));
    }
}

#[cfg(feature = "serde")]
proptest! {
    #[test]
    fn records_round_trip_through_json((record, bet) in finished_game()) {
        let json = serde_json::to_string(&record).unwrap();
        let parsed: CoinflipRecord = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(&parsed, &record);
        prop_assert_eq!(coinflip::verify(&parsed, &bet, parsed.pick), Ok(()));
    }
}
