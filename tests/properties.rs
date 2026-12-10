//! Property tests: for random seeds, client seeds, wagers, limits, and picks
//! or HiLo actions, every game follows the rules, every finished game
//! verifies, every rejection leaves the seed (or the round) unchanged, and
//! every tampered record fails with its error.

#![allow(
    clippy::unwrap_used,
    reason = "test helpers: a failure is a test failure"
)]

use honoroll_games::coinflip::{self, CoinflipRecord, Side};
use honoroll_games::hilo::{self, Action, HiLoRecord, HiLoRound, Prediction, Status, Step};
use honoroll_games::{
    ActionError, Amount, Bet, BetError, Card, ClientSeed, Limits, Multiplier, RevealedSeed,
    ServerSeed, VerifyError,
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

// --- HiLo -------------------------------------------------------------------

/// A move of the player: an action, or the prediction more likely to win on
/// the current card, which makes long rounds, and the payout cap, likely.
#[derive(Clone, Copy, Debug)]
enum Move {
    Skip,
    Higher,
    Lower,
    Likelier,
    CashOut,
}

/// Mostly mixed moves; sometimes mostly skips, to reach the skip limit.
fn moves() -> impl Strategy<Value = Vec<Move>> {
    let mixed = prop_oneof![
        2 => Just(Move::Skip),
        2 => Just(Move::Higher),
        2 => Just(Move::Lower),
        5 => Just(Move::Likelier),
        1 => Just(Move::CashOut),
    ];
    let skips = prop_oneof![
        30 => Just(Move::Skip),
        1 => Just(Move::Likelier),
        1 => Just(Move::CashOut),
    ];
    prop_oneof![
        3 => prop::collection::vec(mixed, 0..48),
        1 => prop::collection::vec(skips, 40..80),
    ]
}

fn to_action(m: Move, current: Card) -> Action {
    // Ranks up to 7 have at least as many higher ranks as lower ones.
    let likelier = if current.rank.value() <= 7 {
        Prediction::Higher
    } else {
        Prediction::Lower
    };
    match m {
        Move::Skip => Action::Skip,
        Move::Higher => Action::Predict(Prediction::Higher),
        Move::Lower => Action::Predict(Prediction::Lower),
        Move::Likelier => Action::Predict(likelier),
        Move::CashOut => Action::CashOut,
    }
}

/// The rules of `docs/FAIRNESS.md` §9, written out independently: a win with
/// `w` winning ranks sets `M ← floor(M × 9850 × 13 / (10000 × w))`, and the
/// payout at `M` is `floor(wager × M / 10^8)`.
const S: u128 = 100_000_000;

fn next_multiplier(m: u128, w: u8) -> u128 {
    m * 9850 * 13 / (10_000 * u128::from(w))
}

fn payout_at(wager: u64, m: u128) -> u128 {
    u128::from(wager) * m / S
}

fn winning_ranks(rank: u8, prediction: Prediction) -> u8 {
    match prediction {
        Prediction::Higher => 13 - rank,
        Prediction::Lower => rank - 1,
    }
}

/// §7 with the HiLo cap check (§9.4): one win with `w = 6`.
fn expected_hilo_rejection(wager: u64, limits: &Limits) -> Option<BetError> {
    if wager < limits.min_wager().get() {
        Some(BetError::WagerBelowMin)
    } else if wager > limits.max_wager().get() {
        Some(BetError::WagerAboveMax)
    } else if payout_at(wager, next_multiplier(S, 6)) > u128::from(limits.max_payout().get()) {
        Some(BetError::PayoutCapExceeded)
    } else {
        None
    }
}

/// A round played with `moves` (rejected actions are ignored), then cashed
/// out if still open. Limits that accept every wager drawn.
fn finished_round() -> impl Strategy<Value = (HiLoRecord, Bet)> {
    (any::<[u8; 32]>(), client_seed(), 1..=10_000_u64, moves()).prop_map(
        |(bytes, client_seed, wager, moves)| {
            let limits =
                Limits::new(Amount::new(1), Amount::new(10_000), Amount::new(1_000_000)).unwrap();
            let seed = ServerSeed::from_secret_bytes(bytes);
            let bet = bet(&seed, client_seed, wager);
            let mut round = hilo::start(seed, bet.clone(), limits).unwrap();
            for m in moves {
                round.act(to_action(m, round.current_card())).ok();
            }
            if round.status() == Status::Open {
                round.act(Action::CashOut).unwrap();
            }
            (round.into_record().unwrap(), bet)
        },
    )
}

fn snapshot(round: &HiLoRound) -> (Vec<Card>, Vec<Action>, Multiplier, Amount, u8, Status) {
    (
        round.cards().to_vec(),
        round.actions().to_vec(),
        round.multiplier(),
        round.cash_out_value(),
        round.skips_left(),
        round.status(),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn hilo_rounds_follow_the_rules(
        bytes in any::<[u8; 32]>(),
        client_seed in client_seed(),
        (limits, wager) in limits_and_wager(),
        moves in moves(),
    ) {
        let seed = ServerSeed::from_secret_bytes(bytes);
        let bet = bet(&seed, client_seed.clone(), wager);
        let mut round = match hilo::start(seed, bet.clone(), limits) {
            Ok(round) => round,
            Err(rejected) => {
                prop_assert_eq!(Some(rejected.reason), expected_hilo_rejection(wager, &limits));
                // The seed comes back unused.
                prop_assert_eq!(rejected.seed.commitment(), bet.commitment);
                return Ok(());
            }
        };
        prop_assert_eq!(expected_hilo_rejection(wager, &limits), None);

        let revealed = RevealedSeed::from_bytes(bytes);
        let card = |k: usize| hilo::card(&revealed, &client_seed, u32::try_from(k).unwrap());
        let cap = u128::from(limits.max_payout().get());
        let (mut m, mut skips, mut status) = (S, 0_u8, Status::Open);
        let mut cards = vec![card(0)];
        let mut accepted = Vec::new();
        prop_assert_eq!(round.cards(), &cards[..]);

        for mv in moves {
            let current = *cards.last().unwrap();
            let action = to_action(mv, current);
            let rank = current.rank.value();
            // What the rules say, before acting.
            let rejection = if status == Status::Open {
                match action {
                    Action::Skip if skips == 52 => Some(ActionError::SkipLimitReached),
                    Action::Predict(p) => match winning_ranks(rank, p) {
                        0 => Some(ActionError::ImpossiblePrediction),
                        w if payout_at(wager, next_multiplier(m, w)) > cap => {
                            Some(ActionError::PayoutCapExceeded)
                        }
                        _ => None,
                    },
                    Action::Skip | Action::CashOut => None,
                }
            } else {
                Some(ActionError::RoundOver)
            };
            if let Action::Predict(p) = action {
                prop_assert_eq!(round.quote(p).err(), rejection);
            }

            let before = snapshot(&round);
            let step = round.act(action);
            if let Some(error) = rejection {
                prop_assert_eq!(step, Err(error));
                prop_assert_eq!(snapshot(&round), before);
                continue;
            }
            accepted.push(action);
            let expected = match action {
                Action::Skip => {
                    skips += 1;
                    cards.push(card(cards.len()));
                    Step::Skipped { card: *cards.last().unwrap() }
                }
                Action::Predict(p) => {
                    let next = card(cards.len());
                    cards.push(next);
                    let won = match p {
                        Prediction::Higher => next.rank.value() > rank,
                        Prediction::Lower => next.rank.value() < rank,
                    };
                    if won {
                        m = next_multiplier(m, winning_ranks(rank, p));
                        Step::Won { card: next, multiplier: Multiplier::from_raw(m) }
                    } else {
                        status = Status::Lost;
                        Step::Lost { card: next }
                    }
                }
                Action::CashOut => {
                    status = Status::CashedOut;
                    Step::CashedOut { payout: Amount::new(u64::try_from(payout_at(wager, m)).unwrap()) }
                }
            };
            prop_assert_eq!(step, Ok(expected));
            prop_assert_eq!(round.cards(), &cards[..]);
            prop_assert_eq!(round.multiplier().raw(), m);
            prop_assert_eq!(round.status(), status);
            // Cashing out never pays above the cap.
            prop_assert!(round.cash_out_value() <= limits.max_payout());
        }

        if status == Status::Open {
            prop_assert_eq!(round.payout(), None);
            round.act(Action::CashOut).unwrap();
            accepted.push(Action::CashOut);
            status = Status::CashedOut;
        }
        let payout = if status == Status::Lost { 0 } else { payout_at(wager, m) };
        let record = round.into_record().unwrap();
        prop_assert_eq!(u128::from(record.payout.get()), payout);
        prop_assert_eq!(&record.cards, &cards);
        prop_assert_eq!(&record.actions, &accepted);
        prop_assert_eq!(record.server_seed, revealed);
        prop_assert_eq!(hilo::verify(&record, &bet, &accepted), Ok(()));

        // The same bet and actions with the same seed give the same record.
        let mut again = hilo::start(ServerSeed::from_secret_bytes(bytes), bet, limits).unwrap();
        for &action in &accepted {
            again.act(action).unwrap();
        }
        prop_assert_eq!(again.into_record().unwrap(), record);
    }

    #[test]
    fn a_tampered_hilo_seed_breaks_the_commitment((record, bet) in finished_round(), bit in 0..256_usize) {
        let mut bytes = *record.server_seed.as_bytes();
        bytes[bit / 8] ^= 1 << (bit % 8);
        let mut tampered = record.clone();
        tampered.server_seed = RevealedSeed::from_bytes(bytes);
        prop_assert_eq!(hilo::verify(&tampered, &bet, &record.actions), Err(VerifyError::CommitmentMismatch));
    }

    #[test]
    fn tampered_hilo_cards_or_payouts_are_caught(
        (record, bet) in finished_round(),
        index in any::<prop::sample::Index>(),
        other in 0..52_u8,
        delta in 1..=u64::MAX,
    ) {
        let mut tampered = record.clone();
        tampered.payout = Amount::new(record.payout.get().wrapping_add(delta));
        prop_assert_eq!(hilo::verify(&tampered, &bet, &record.actions), Err(VerifyError::PayoutMismatch));

        let other = Card::from_index(other).unwrap();
        let mut tampered = record.clone();
        let card = index.get_mut(&mut tampered.cards);
        prop_assume!(*card != other);
        *card = other;
        prop_assert_eq!(hilo::verify(&tampered, &bet, &record.actions), Err(VerifyError::CardMismatch));
    }

    #[test]
    fn a_hilo_record_cut_short_or_played_on_is_caught((record, bet) in finished_round(), extra in 0..4_usize) {
        // Without its last action, the round is open: NotFinished (with the
        // card that action drew removed too, so that the cards still match).
        let mut cut = record.clone();
        let last = cut.actions.pop().unwrap();
        if last != Action::CashOut {
            cut.cards.pop();
        }
        prop_assert_eq!(hilo::verify(&cut, &bet, &cut.actions), Err(VerifyError::NotFinished));

        // Any action after the end is illegal.
        let action = [Action::Skip, Action::Predict(Prediction::Higher), Action::Predict(Prediction::Lower), Action::CashOut][extra];
        let mut longer = record.clone();
        longer.actions.push(action);
        prop_assert_eq!(
            hilo::verify(&longer, &bet, &longer.actions),
            Err(VerifyError::IllegalAction { index: record.actions.len(), error: ActionError::RoundOver })
        );
    }

    #[test]
    fn a_hilo_record_for_other_actions_or_another_bet_is_caught(
        (record, bet) in finished_round(),
        wager in any::<u64>(),
        spec in any::<u16>(),
    ) {
        let mut sent = record.actions.clone();
        sent.pop();
        prop_assert_eq!(hilo::verify(&record, &bet, &sent), Err(VerifyError::ActionMismatch));

        prop_assume!(wager != bet.wager.get() && spec != honoroll_games::SPEC_VERSION);
        let mut other_bet = bet.clone();
        other_bet.wager = Amount::new(wager);
        prop_assert_eq!(hilo::verify(&record, &other_bet, &record.actions), Err(VerifyError::BetMismatch));

        let mut tampered = record.clone();
        tampered.spec = spec;
        prop_assert_eq!(hilo::verify(&tampered, &bet, &record.actions), Err(VerifyError::UnsupportedSpec(spec)));
    }
}

#[cfg(feature = "serde")]
proptest! {
    #[test]
    fn hilo_records_round_trip_through_json((record, bet) in finished_round()) {
        let json = serde_json::to_string(&record).unwrap();
        let parsed: HiLoRecord = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(&parsed, &record);
        prop_assert_eq!(hilo::verify(&parsed, &bet, &parsed.actions), Ok(()));
    }
}
