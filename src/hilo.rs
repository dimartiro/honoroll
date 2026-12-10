//! HiLo: the multi-step game (`docs/FAIRNESS.md` §9 and §10).
//!
//! A round starts with a card face up. On each card the player predicts that
//! the next one is higher or lower, skips it, or cashes out. A winning
//! prediction multiplies the round's multiplier by `12.805 / w`, where `w` is
//! the number of ranks that win it, out of 13: a 1.5% house edge on every
//! prediction. A wrong one, a tie included, loses the round. Cashing out pays
//! `floor(wager × multiplier)`, stake included, at any time.
//!
//! The round of the spec's example (§9.4), from start to verification:
//!
//! ```
//! use honoroll_games::hilo::{self, Action, Prediction, Step};
//! use honoroll_games::{Amount, Bet, Limits, ServerSeed};
//!
//! let seed = ServerSeed::from_secret_bytes(core::array::from_fn(|i| i as u8));
//! let bet = Bet {
//!     commitment: seed.commitment(),
//!     client_seed: "player-seed".parse()?,
//!     wager: Amount::new(10_000),
//! };
//! let limits = Limits::new(Amount::new(1), Amount::new(1_000_000), Amount::new(100_000_000))?;
//! let mut round = hilo::start(seed, bet.clone(), limits)?;
//! assert_eq!(round.current_card().to_string(), "AD");
//!
//! // What a win would reach, before predicting: 12 of 13 ranks are higher.
//! let quote = round.quote(Prediction::Higher)?;
//! assert_eq!(quote.multiplier.to_string(), "1.06708333");
//! let step = round.act(Action::Predict(Prediction::Higher))?;
//! assert!(matches!(step, Step::Won { .. }));
//!
//! round.act(Prediction::Lower.into())?;
//! round.act(Action::Skip)?;
//! round.act(Prediction::Lower.into())?;
//! assert_eq!(round.cash_out_value(), Amount::new(13_255));
//! round.act(Action::CashOut)?;
//!
//! let record = round.into_record().map_err(|_| "the round is still open")?;
//! assert_eq!(record.payout, Amount::new(13_255));
//! // The player checks it against what they sent.
//! hilo::verify(&record, &bet, &record.actions)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use core::fmt;
use core::num::NonZeroU8;

use crate::SPEC_VERSION;
use crate::bet::{Bet, BetRejected, Limits};
use crate::card::{Card, Rank, Suit};
#[cfg(feature = "serde")]
use crate::de::Object;
use crate::error::{ActionError, BetError, VerifyError};
use crate::fairness::{ClientSeed, Commitment, Game, RevealedSeed, ServerSeed};
use crate::money::{Amount, Multiplier, Odds};

/// The house edge on every prediction, in basis points: 1.5%.
pub const HOUSE_EDGE_BPS: u16 = 150;

/// The most cards a round can skip.
pub const MAX_SKIPS: u8 = 52;

/// The odds of the cap check (§9.4): one win with 6 of 13 winning ranks.
// Evaluated at compile time: `None` would fail the build, so the `panic!` arm
// can never run.
const CAP_CHECK_ODDS: Odds = match Odds::new(6, 13, HOUSE_EDGE_BPS) {
    Some(odds) => odds,
    None => panic!("invalid cap check odds"),
};

const DECK: NonZeroU8 = match NonZeroU8::new(52) {
    Some(n) => n,
    None => panic!("52 cards"),
};

/// A prediction about the next card's rank. Ties lose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Prediction {
    /// The next rank is strictly higher.
    Higher,
    /// The next rank is strictly lower.
    Lower,
}

impl Prediction {
    /// How many of the 13 ranks win this prediction on a card of `rank`:
    /// `13 − r` for higher, `r − 1` for lower. `0` makes it impossible.
    #[must_use]
    pub const fn winning_ranks(self, rank: Rank) -> u8 {
        match self {
            Self::Higher => 13_u8.saturating_sub(rank.value()),
            Self::Lower => rank.value().saturating_sub(1),
        }
    }

    /// Whether `next` wins this prediction made on `current`.
    const fn wins(self, current: Rank, next: Rank) -> bool {
        match self {
            Self::Higher => next.value() > current.value(),
            Self::Lower => next.value() < current.value(),
        }
    }
}

impl fmt::Display for Prediction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Action::Predict(*self).fmt(f)
    }
}

/// What the player can do on an open round (§9.3).
///
/// With the `serde` feature it is the string `"skip"`, `"higher"`, `"lower"`
/// or `"cash_out"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// Draw the next card without predicting.
    Skip,
    /// Predict the next card's rank.
    Predict(Prediction),
    /// End the round and take the payout at the current multiplier.
    CashOut,
}

impl Action {
    const fn name(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Predict(Prediction::Higher) => "higher",
            Self::Predict(Prediction::Lower) => "lower",
            Self::CashOut => "cash_out",
        }
    }
}

impl From<Prediction> for Action {
    fn from(prediction: Prediction) -> Self {
        Self::Predict(prediction)
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Action {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

/// Only the strings.
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Action {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let action = String::deserialize(deserializer)?;
        match action.as_str() {
            "skip" => Ok(Self::Skip),
            "higher" => Ok(Self::Predict(Prediction::Higher)),
            "lower" => Ok(Self::Predict(Prediction::Lower)),
            "cash_out" => Ok(Self::CashOut),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["skip", "higher", "lower", "cash_out"],
            )),
        }
    }
}

/// Where a round stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    /// The player can act.
    Open,
    /// A prediction lost: the payout is 0.
    Lost,
    /// The player cashed out.
    CashedOut,
}

/// What a prediction would reach if it won, before it is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Quote {
    /// Its odds: `w` winning ranks of 13, and the house edge.
    pub odds: Odds,
    /// The round's multiplier after the win.
    pub multiplier: Multiplier,
    /// The payout at that multiplier, within the cap.
    pub payout: Amount,
}

/// What an accepted action did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// The card was skipped: `card` is the new card.
    Skipped {
        /// The card drawn.
        card: Card,
    },
    /// The prediction won and the round goes on.
    Won {
        /// The card drawn.
        card: Card,
        /// The round's new multiplier.
        multiplier: Multiplier,
    },
    /// The prediction lost (a tie included) and the round is over.
    Lost {
        /// The card drawn.
        card: Card,
    },
    /// The player cashed out and the round is over.
    CashedOut {
        /// What the player gets back, stake included.
        payout: Amount,
    },
}

/// The round of §9.3, without its seed: what playing and verifying both run.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    wager: Amount,
    max_payout: Amount,
    cards: Vec<Card>,
    current: Card,
    actions: Vec<Action>,
    multiplier: Multiplier,
    /// The payout at `multiplier`, which the cap checks keep within
    /// `max_payout`.
    cash_out_value: Amount,
    skips: u8,
    status: Status,
}

impl State {
    fn new(first: Card, wager: Amount, max_payout: Amount) -> Self {
        Self {
            wager,
            max_payout,
            cards: vec![first],
            current: first,
            actions: Vec::new(),
            multiplier: Multiplier::ONE,
            cash_out_value: wager,
            skips: 0,
            status: Status::Open,
        }
    }

    fn ensure_open(&self) -> Result<(), ActionError> {
        match self.status {
            Status::Open => Ok(()),
            Status::Lost | Status::CashedOut => Err(ActionError::RoundOver),
        }
    }

    fn quote(&self, prediction: Prediction) -> Result<Quote, ActionError> {
        self.ensure_open()?;
        let wins = prediction.winning_ranks(self.current.rank);
        let odds = Odds::new(wins, 13, HOUSE_EDGE_BPS).ok_or(ActionError::ImpossiblePrediction)?;
        let multiplier = self
            .multiplier
            .checked_compound(odds)
            .ok_or(ActionError::PayoutCapExceeded)?;
        match multiplier.payout(self.wager) {
            Some(payout) if payout <= self.max_payout => Ok(Quote {
                odds,
                multiplier,
                payout,
            }),
            _ => Err(ActionError::PayoutCapExceeded),
        }
    }

    /// Applies `action`, drawing with `draw(step)`; a rejected action
    /// changes nothing and draws nothing.
    fn act(&mut self, action: Action, draw: impl FnOnce(u32) -> Card) -> Result<Step, ActionError> {
        let step = match action {
            Action::Skip => {
                self.ensure_open()?;
                if self.skips >= MAX_SKIPS {
                    return Err(ActionError::SkipLimitReached);
                }
                self.skips = self.skips.saturating_add(1);
                Step::Skipped {
                    card: self.draw(draw),
                }
            }
            Action::Predict(prediction) => {
                let quote = self.quote(prediction)?;
                let current = self.current.rank;
                let card = self.draw(draw);
                if prediction.wins(current, card.rank) {
                    self.multiplier = quote.multiplier;
                    self.cash_out_value = quote.payout;
                    Step::Won {
                        card,
                        multiplier: quote.multiplier,
                    }
                } else {
                    self.status = Status::Lost;
                    Step::Lost { card }
                }
            }
            Action::CashOut => {
                self.ensure_open()?;
                self.status = Status::CashedOut;
                Step::CashedOut {
                    payout: self.cash_out_value,
                }
            }
        };
        self.actions.push(action);
        Ok(step)
    }

    fn draw(&mut self, draw: impl FnOnce(u32) -> Card) -> Card {
        // A round has at most 52 skips, and every win multiplies the payout
        // by more than 1.06 within a cap that fits in a u64, so it never gets
        // near 2^32 cards: the fallback is unreachable.
        let step = u32::try_from(self.cards.len()).unwrap_or(u32::MAX);
        let card = draw(step);
        self.cards.push(card);
        self.current = card;
        card
    }

    /// `None` while the round is open.
    const fn payout(&self) -> Option<Amount> {
        match self.status {
            Status::Open => None,
            Status::Lost => Some(Amount::ZERO),
            Status::CashedOut => Some(self.cash_out_value),
        }
    }
}

/// A round being played. It holds the unrevealed server seed, which it
/// reveals in its record once the round is over.
///
/// It cannot be cloned, so it cannot be copied to try both predictions on one
/// card, and its `Debug` output shows the seed's commitment only.
///
/// ```compile_fail,E0599
/// use honoroll_games::{hilo, Amount, Bet, Limits, ServerSeed};
/// let seed = ServerSeed::from_secret_bytes([7; 32]);
/// let bet = Bet {
///     commitment: seed.commitment(),
///     client_seed: "abc".parse().unwrap(),
///     wager: Amount::new(1),
/// };
/// let limits = Limits::new(Amount::new(1), Amount::new(1), Amount::new(10)).unwrap();
/// let round = hilo::start(seed, bet, limits).unwrap();
/// let copy = round.clone(); // one round, one sequence of actions
/// ```
#[derive(Debug)]
pub struct HiLoRound {
    seed: ServerSeed,
    bet: Bet,
    limits: Limits,
    state: State,
}

impl HiLoRound {
    /// Applies an action (§9.3).
    ///
    /// # Errors
    ///
    /// [`ActionError`] if the rules reject it, in which case nothing changes
    /// and no card is drawn.
    pub fn act(&mut self, action: Action) -> Result<Step, ActionError> {
        let Self {
            seed, bet, state, ..
        } = self;
        state.act(action, |step| {
            card_at_index(seed.draw(Game::Hilo, &bet.client_seed, step, DECK))
        })
    }

    /// What `prediction` would reach if it won, without making it.
    ///
    /// # Errors
    ///
    /// The [`ActionError`] that [`act`](Self::act) would return for it.
    pub fn quote(&self, prediction: Prediction) -> Result<Quote, ActionError> {
        self.state.quote(prediction)
    }

    /// The bet the round was started with.
    #[must_use]
    pub const fn bet(&self) -> &Bet {
        &self.bet
    }

    /// The house limits in force.
    #[must_use]
    pub const fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The cards drawn so far, card 0 first.
    #[must_use]
    pub fn cards(&self) -> &[Card] {
        &self.state.cards
    }

    /// The last card drawn: the one the next prediction is about.
    #[must_use]
    pub const fn current_card(&self) -> Card {
        self.state.current
    }

    /// The accepted actions so far.
    #[must_use]
    pub fn actions(&self) -> &[Action] {
        &self.state.actions
    }

    /// The round's multiplier: `1×` times the multiplier of each win.
    #[must_use]
    pub const fn multiplier(&self) -> Multiplier {
        self.state.multiplier
    }

    /// What cashing out pays while the round is open: the payout at
    /// [`multiplier`](Self::multiplier), stake included.
    #[must_use]
    pub const fn cash_out_value(&self) -> Amount {
        self.state.cash_out_value
    }

    /// How many more cards the round can skip.
    #[must_use]
    pub const fn skips_left(&self) -> u8 {
        MAX_SKIPS.saturating_sub(self.state.skips)
    }

    /// Whether the round is open, lost or cashed out.
    #[must_use]
    pub const fn status(&self) -> Status {
        self.state.status
    }

    /// The payout once the round is over: 0 if lost. `None` while open.
    #[must_use]
    pub const fn payout(&self) -> Option<Amount> {
        self.state.payout()
    }

    /// The record of the finished round, which reveals its server seed.
    ///
    /// # Errors
    ///
    /// The round itself, unchanged, while it is still open.
    #[expect(
        clippy::result_large_err,
        reason = "the open round is handed back whole, as BetRejected hands back its seed"
    )]
    pub fn into_record(self) -> Result<HiLoRecord, Self> {
        let Some(payout) = self.state.payout() else {
            return Err(self);
        };
        Ok(HiLoRecord {
            spec: SPEC_VERSION,
            bet: self.bet,
            limits: self.limits,
            cards: self.state.cards,
            actions: self.state.actions,
            payout,
            server_seed: self.seed.reveal(),
        })
    }
}

/// The finished round: everything needed to verify it.
///
/// With the `serde` feature it uses the JSON format of `docs/FAIRNESS.md`
/// §10.4, and a record that is not valid under §10.1 fails to deserialize.
/// Deserialize it from the JSON text (`serde_json::from_str`, `from_slice` or
/// `from_reader`), not from a `serde_json::Value`: a `Value` keeps only the
/// last of a repeated member name, so the record could not reject it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(from = "Object<RecordFields>")
)]
pub struct HiLoRecord {
    /// The version of `docs/FAIRNESS.md` the round follows.
    pub spec: u16,
    /// The bet as the player sent it.
    pub bet: Bet,
    /// The house limits in force.
    pub limits: Limits,
    /// The cards drawn, card 0 first.
    pub cards: Vec<Card>,
    /// The accepted actions, in order.
    pub actions: Vec<Action>,
    /// What the player got back, stake included: 0 if the round was lost.
    pub payout: Amount,
    /// The server seed, revealed.
    pub server_seed: RevealedSeed,
}

/// The fields of [`HiLoRecord`], as read from an object.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordFields {
    spec: u16,
    bet: Bet,
    limits: Limits,
    cards: Vec<Card>,
    actions: Vec<Action>,
    payout: Amount,
    server_seed: RevealedSeed,
}

#[cfg(feature = "serde")]
impl From<Object<RecordFields>> for HiLoRecord {
    fn from(Object(fields): Object<RecordFields>) -> Self {
        let RecordFields {
            spec,
            bet,
            limits,
            cards,
            actions,
            payout,
            server_seed,
        } = fields;
        Self {
            spec,
            bet,
            limits,
            cards,
            actions,
            payout,
            server_seed,
        }
    }
}

/// Card `step` of a round (§9.1): `uniform_below(52)` on the stream of
/// `("hilo", step)`, card `i` being rank `(i mod 13) + 1` of suit
/// `"CDHS"[i div 13]`.
///
/// Only a revealed seed can be used, so the cards of a round cannot be
/// computed from its [`ServerSeed`] while it is being played.
///
/// ```compile_fail,E0308
/// use honoroll_games::{ClientSeed, ServerSeed, hilo};
/// let seed = ServerSeed::from_secret_bytes([7; 32]);
/// let client_seed: ClientSeed = "abc".parse().unwrap();
/// let next = hilo::card(&seed, &client_seed, 1); // needs a RevealedSeed
/// ```
#[must_use]
pub fn card(server_seed: &RevealedSeed, client_seed: &ClientSeed, step: u32) -> Card {
    card_at_index(server_seed.draw(Game::Hilo, client_seed, step, DECK))
}

/// Card `i` of the deck, for a draw below 52.
fn card_at_index(i: u8) -> Card {
    // A draw from `DECK` is below 52, which always has a card: the fallback is
    // unreachable.
    Card::from_index(i).unwrap_or(Card {
        rank: Rank::Ace,
        suit: Suit::Clubs,
    })
}

/// Starts a round: validates the bet and draws card 0.
///
/// # Errors
///
/// [`BetRejected`] if the bet fails validation (`docs/FAIRNESS.md` §7 and
/// §9.4). It returns the seed unused, so its commitment stays valid.
pub fn start(seed: ServerSeed, bet: Bet, limits: Limits) -> Result<HiLoRound, BetRejected> {
    if let Err(reason) = check(seed.commitment(), &bet, &limits) {
        return Err(BetRejected { reason, seed });
    }
    let first = card_at_index(seed.draw(Game::Hilo, &bet.client_seed, 0, DECK));
    Ok(HiLoRound {
        state: State::new(first, bet.wager, limits.max_payout()),
        seed,
        bet,
        limits,
    })
}

/// Verifies a finished round against the bet and actions the player sent
/// (`docs/FAIRNESS.md` §10.5). Checks run in the order of the spec; the first
/// failure is returned.
///
/// # Errors
///
/// The first failing check, as a [`VerifyError`].
pub fn verify(
    record: &HiLoRecord,
    sent_bet: &Bet,
    sent_actions: &[Action],
) -> Result<(), VerifyError> {
    if record.spec != SPEC_VERSION {
        return Err(VerifyError::UnsupportedSpec(record.spec));
    }
    if record.bet != *sent_bet {
        return Err(VerifyError::BetMismatch);
    }
    if record.actions != sent_actions {
        return Err(VerifyError::ActionMismatch);
    }
    let commitment = record.server_seed.commitment();
    if commitment != record.bet.commitment {
        return Err(VerifyError::CommitmentMismatch);
    }
    check(commitment, &record.bet, &record.limits).map_err(VerifyError::InvalidBet)?;
    let seed = &record.server_seed;
    let client_seed = &record.bet.client_seed;
    let mut state = State::new(
        card(seed, client_seed, 0),
        record.bet.wager,
        record.limits.max_payout(),
    );
    for (index, &action) in record.actions.iter().enumerate() {
        state
            .act(action, |step| card(seed, client_seed, step))
            .map_err(|error| VerifyError::IllegalAction { index, error })?;
    }
    if state.cards != record.cards {
        return Err(VerifyError::CardMismatch);
    }
    let payout = state.payout().ok_or(VerifyError::NotFinished)?;
    if payout != record.payout {
        return Err(VerifyError::PayoutMismatch);
    }
    Ok(())
}

/// Bet validation (`docs/FAIRNESS.md` §7), with the cap check of §9.4.
fn check(commitment: Commitment, bet: &Bet, limits: &Limits) -> Result<(), BetError> {
    if bet.commitment != commitment {
        return Err(BetError::CommitmentMismatch);
    }
    limits.check(bet.wager, CAP_CHECK_ODDS.multiplier().payout(bet.wager))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIGHER: Action = Action::Predict(Prediction::Higher);
    const LOWER: Action = Action::Predict(Prediction::Lower);
    /// The round of §9.4.
    const TRANSCRIPT_A: [Action; 5] = [HIGHER, LOWER, Action::Skip, LOWER, Action::CashOut];

    fn example_bytes() -> [u8; 32] {
        core::array::from_fn(|i| u8::try_from(i).unwrap())
    }

    fn limits(min: u64, max: u64, cap: u64) -> Limits {
        Limits::new(Amount::new(min), Amount::new(max), Amount::new(cap)).unwrap()
    }

    fn standard_limits() -> Limits {
        limits(1, 1_000_000, 100_000_000)
    }

    fn example_bet(seed: &ServerSeed, wager: u64) -> Bet {
        Bet {
            commitment: seed.commitment(),
            client_seed: "player-seed".parse().unwrap(),
            wager: Amount::new(wager),
        }
    }

    /// A round of the example seed and client seed.
    fn example_round(wager: u64, limits: Limits) -> HiLoRound {
        let seed = ServerSeed::from_secret_bytes(example_bytes());
        let bet = example_bet(&seed, wager);
        start(seed, bet, limits).unwrap()
    }

    fn play(round: &mut HiLoRound, actions: &[Action]) {
        for &action in actions {
            round.act(action).unwrap();
        }
    }

    /// The example of §9.4 and §10.4, and the bet the player sent.
    fn example() -> (HiLoRecord, Bet) {
        let mut round = example_round(10_000, standard_limits());
        play(&mut round, &TRANSCRIPT_A);
        let record = round.into_record().unwrap();
        let bet = record.bet.clone();
        (record, bet)
    }

    fn written(cards: &[Card]) -> String {
        cards
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `action` is rejected with `error`, and the round is unchanged.
    fn assert_rejected(round: &mut HiLoRound, action: Action, error: ActionError) {
        let before = round.state.clone();
        assert_eq!(round.act(action), Err(error), "{action}");
        assert_eq!(round.state, before, "{action} changed the round");
    }

    #[test]
    fn spec_example_cards() {
        let seed = RevealedSeed::from_bytes(example_bytes());
        let client_seed = "player-seed".parse().unwrap();
        let cards: Vec<Card> = (0..16).map(|k| card(&seed, &client_seed, k)).collect();
        assert_eq!(
            written(&cards),
            "AD KD QH QH 8D 9S 3C AH TC 2D 8C 8C TH 2C 9H KD"
        );
    }

    #[test]
    fn winning_ranks_leave_out_the_tie() {
        for rank in Rank::ALL {
            let higher = Prediction::Higher.winning_ranks(rank);
            let lower = Prediction::Lower.winning_ranks(rank);
            assert_eq!(higher + lower, 12, "{rank:?}");
            // §9.4: every card admits a prediction with w >= 6.
            assert!(higher.max(lower) >= 6, "{rank:?}");
        }
        assert_eq!(Prediction::Lower.winning_ranks(Rank::Ace), 0);
        assert_eq!(Prediction::Higher.winning_ranks(Rank::King), 0);
        assert_eq!(Prediction::Higher.winning_ranks(Rank::Seven), 6);
    }

    #[test]
    fn spec_example_round() {
        let mut round = example_round(10_000, standard_limits());
        assert_eq!(round.current_card().to_string(), "AD");
        assert_eq!(round.cash_out_value(), Amount::new(10_000));

        let mut multipliers = Vec::new();
        for action in &TRANSCRIPT_A[..4] {
            let quote = match action {
                Action::Predict(prediction) => Some(round.quote(*prediction).unwrap()),
                _ => None,
            };
            let step = round.act(*action).unwrap();
            if let Some(quote) = quote {
                assert_eq!(
                    step,
                    Step::Won {
                        card: round.current_card(),
                        multiplier: quote.multiplier
                    }
                );
                assert_eq!(round.cash_out_value(), quote.payout);
            }
            multipliers.push(round.multiplier().raw());
        }
        assert_eq!(
            multipliers,
            [106_708_333, 113_866_683, 113_866_683, 132_551_170]
        );
        assert_eq!(round.status(), Status::Open);
        assert_eq!(round.payout(), None);
        assert_eq!(round.skips_left(), 51);

        assert_eq!(
            round.act(Action::CashOut),
            Ok(Step::CashedOut {
                payout: Amount::new(13_255)
            })
        );
        assert_eq!(round.status(), Status::CashedOut);
        assert_eq!(round.payout(), Some(Amount::new(13_255)));

        let record = round.into_record().unwrap();
        assert_eq!(record.spec, 1);
        assert_eq!(written(&record.cards), "AD KD QH QH 8D");
        assert_eq!(record.actions, TRANSCRIPT_A);
        assert_eq!(record.payout, Amount::new(13_255));
        assert_eq!(
            record.server_seed,
            RevealedSeed::from_bytes(example_bytes())
        );
        assert_eq!(verify(&record, &record.bet, &TRANSCRIPT_A), Ok(()));
    }

    #[test]
    fn ties_lose() {
        let mut round = example_round(10_000, standard_limits());
        play(&mut round, &[HIGHER, LOWER]);
        assert_eq!(round.current_card().to_string(), "QH");
        assert_eq!(
            round.act(LOWER),
            Ok(Step::Lost {
                card: "QH".parse().unwrap()
            })
        );
        assert_eq!(round.status(), Status::Lost);
        assert_eq!(round.payout(), Some(Amount::ZERO));
        for action in [Action::Skip, HIGHER, LOWER, Action::CashOut] {
            assert_rejected(&mut round, action, ActionError::RoundOver);
        }
        let record = round.into_record().unwrap();
        assert_eq!(record.payout, Amount::ZERO);
        assert_eq!(
            verify(&record, &record.bet, &[HIGHER, LOWER, LOWER]),
            Ok(())
        );

        // Higher on 8C, card 10 of the example, draws another 8C.
        let mut round = example_round(10_000, standard_limits());
        play(&mut round, &[Action::Skip; 10]);
        assert_eq!(round.current_card().to_string(), "8C");
        assert_eq!(
            round.act(HIGHER),
            Ok(Step::Lost {
                card: "8C".parse().unwrap()
            })
        );
        assert_eq!(round.payout(), Some(Amount::ZERO));
    }

    #[test]
    fn impossible_predictions_are_rejected() {
        let mut round = example_round(10_000, standard_limits());
        assert_eq!(
            round.quote(Prediction::Lower),
            Err(ActionError::ImpossiblePrediction)
        );
        assert_rejected(&mut round, LOWER, ActionError::ImpossiblePrediction);
        play(&mut round, &[HIGHER]);
        assert_eq!(round.current_card().to_string(), "KD");
        assert_rejected(&mut round, HIGHER, ActionError::ImpossiblePrediction);
        assert_eq!(round.actions(), [HIGHER]);
    }

    #[test]
    fn skips_are_limited_to_52() {
        let mut round = example_round(10_000, standard_limits());
        play(&mut round, &[Action::Skip; 52]);
        assert_eq!(round.cards().len(), 53);
        assert_eq!(round.skips_left(), 0);
        assert_rejected(&mut round, Action::Skip, ActionError::SkipLimitReached);
        // Predicting is still allowed.
        assert!(round.quote(Prediction::Higher).is_ok());
    }

    #[test]
    fn cashing_out_before_a_win_returns_the_wager() {
        let mut round = example_round(10_000, standard_limits());
        assert_eq!(
            round.act(Action::CashOut),
            Ok(Step::CashedOut {
                payout: Amount::new(10_000)
            })
        );
        let record = round.into_record().unwrap();
        assert_eq!(written(&record.cards), "AD");
        assert_eq!(verify(&record, &record.bet, &[Action::CashOut]), Ok(()));
    }

    #[test]
    fn predictions_stay_within_the_cap() {
        // The start check only makes room for one win with w = 6 (10000 ×
        // 2.13416666 = 21341), so on the first card the cap can reject the
        // prediction with w < 6 while the other one (w >= 6) fits. Client seed
        // "first" starts on 9H: higher (w = 4) would pay 32012, lower (w = 8)
        // 16006.
        let on_first_card = |cap| {
            let seed = ServerSeed::from_secret_bytes(example_bytes());
            let mut bet = example_bet(&seed, 10_000);
            bet.client_seed = "first".parse().unwrap();
            let round = start(seed, bet, limits(1, 10_000, cap)).unwrap();
            assert_eq!(round.current_card().to_string(), "9H");
            round
        };
        let mut round = on_first_card(21_341);
        assert_rejected(&mut round, HIGHER, ActionError::PayoutCapExceeded);
        assert_eq!(
            round.quote(Prediction::Lower).map(|q| q.payout),
            Ok(Amount::new(16_006))
        );
        assert_eq!(
            on_first_card(32_012)
                .quote(Prediction::Higher)
                .map(|q| q.payout),
            Ok(Amount::new(32_012))
        );

        // After wins both can be over the cap. On 8D, after the first four
        // actions of the example (M = 1.32551170), lower (w = 7) would reach
        // 2.42473961, a payout of 24247, and higher (w = 5) 3.39463546, a
        // payout of 33946.
        let after_wins = |cap| {
            let mut round = example_round(10_000, limits(1, 10_000, cap));
            play(&mut round, &TRANSCRIPT_A[..4]);
            assert_eq!(round.current_card().to_string(), "8D");
            round
        };
        let mut round = after_wins(24_246);
        for (prediction, action) in [(Prediction::Lower, LOWER), (Prediction::Higher, HIGHER)] {
            assert_eq!(round.quote(prediction), Err(ActionError::PayoutCapExceeded));
            assert_rejected(&mut round, action, ActionError::PayoutCapExceeded);
        }
        // Cashing out is always within the cap.
        assert_eq!(round.cash_out_value(), Amount::new(13_255));

        let round = after_wins(24_247);
        let quote = round.quote(Prediction::Lower).unwrap();
        assert_eq!(quote.multiplier.raw(), 242_473_961);
        assert_eq!(quote.payout, Amount::new(24_247));
        assert_eq!(quote.odds.win_probability(), (7, 13));
        assert_eq!(
            round.quote(Prediction::Higher),
            Err(ActionError::PayoutCapExceeded)
        );
    }

    #[test]
    fn open_rounds_have_no_record() {
        let mut round = example_round(10_000, standard_limits());
        play(&mut round, &[HIGHER]);
        let mut round = round.into_record().unwrap_err();
        assert_eq!(round.actions(), [HIGHER]);
        play(&mut round, &[Action::CashOut]);
        assert!(round.into_record().is_ok());
    }

    #[test]
    fn debug_does_not_show_the_seed() {
        let round = example_round(10_000, standard_limits());
        let debug = format!("{round:?}");
        assert!(debug.contains("commitment"));
        assert!(!debug.contains("000102030405"));
        assert!(!debug.contains("0, 1, 2, 3, 4"));
    }

    #[test]
    fn start_rejections_follow_the_spec_order() {
        let cases = [
            (
                true,
                0,
                limits(10, 100, 1_000),
                BetError::CommitmentMismatch,
            ),
            (false, 9, limits(10, 100, 1_000), BetError::WagerBelowMin),
            (false, 101, limits(10, 100, 1_000), BetError::WagerAboveMax),
            // 10000 × 2.13416666 = 21341.
            (
                false,
                10_000,
                limits(1, 10_000, 21_340),
                BetError::PayoutCapExceeded,
            ),
            (
                false,
                u64::MAX,
                limits(1, u64::MAX, u64::MAX),
                BetError::PayoutCapExceeded,
            ),
        ];
        for (stale, wager, limits, reason) in cases {
            let seed = ServerSeed::from_secret_bytes(example_bytes());
            let mut bet = example_bet(&seed, wager);
            if stale {
                bet.commitment = ServerSeed::from_secret_bytes([0; 32]).commitment();
            }
            let good = seed.commitment();
            let rejected = start(seed, bet, limits).unwrap_err();
            assert_eq!(rejected.reason, reason, "wager {wager}");
            assert_eq!(rejected.seed.commitment(), good);
        }
        // Exactly at the cap is accepted.
        let round = example_round(10_000, limits(1, 10_000, 21_341));
        assert_eq!(round.status(), Status::Open);
    }

    #[test]
    fn verify_reports_each_failing_check() {
        let (record, bet) = example();
        let check =
            |record: &HiLoRecord, bet: &Bet, actions: &[Action]| verify(record, bet, actions);

        let mut r = record.clone();
        r.spec = 2;
        assert_eq!(
            check(&r, &bet, &TRANSCRIPT_A),
            Err(VerifyError::UnsupportedSpec(2))
        );

        let mut other = bet.clone();
        other.wager = Amount::new(10_001);
        assert_eq!(
            check(&record, &other, &TRANSCRIPT_A),
            Err(VerifyError::BetMismatch)
        );

        assert_eq!(
            check(&record, &bet, &TRANSCRIPT_A[..4]),
            Err(VerifyError::ActionMismatch)
        );

        let mut r = record.clone();
        let mut bytes = example_bytes();
        bytes[31] ^= 1;
        r.server_seed = RevealedSeed::from_bytes(bytes);
        assert_eq!(
            check(&r, &bet, &TRANSCRIPT_A),
            Err(VerifyError::CommitmentMismatch)
        );

        let mut r = record.clone();
        r.limits = limits(1, 10_000, 21_340);
        assert_eq!(
            check(&r, &bet, &TRANSCRIPT_A),
            Err(VerifyError::InvalidBet(BetError::PayoutCapExceeded))
        );

        let mut r = record.clone();
        r.actions = vec![LOWER, Action::CashOut];
        r.cards.truncate(1);
        assert_eq!(
            check(&r, &bet, &r.actions),
            Err(VerifyError::IllegalAction {
                index: 0,
                error: ActionError::ImpossiblePrediction
            })
        );

        for cards in ["AD KD QH QH 8C", "AD KD QH QH", "AD KD QH QH 8D 2C", ""] {
            let mut r = record.clone();
            r.cards = cards
                .split_whitespace()
                .map(|c| c.parse().unwrap())
                .collect();
            assert_eq!(
                check(&r, &bet, &TRANSCRIPT_A),
                Err(VerifyError::CardMismatch),
                "{cards}"
            );
        }

        let mut r = record.clone();
        r.actions.pop();
        assert_eq!(
            check(&r, &bet, &TRANSCRIPT_A[..4]),
            Err(VerifyError::NotFinished)
        );

        for payout in [13_254, 13_256, 0] {
            let mut r = record.clone();
            r.payout = Amount::new(payout);
            assert_eq!(
                check(&r, &bet, &TRANSCRIPT_A),
                Err(VerifyError::PayoutMismatch)
            );
        }
    }

    #[test]
    fn verify_reports_the_first_failure_in_spec_order() {
        // As for Coinflip: one fault per check, in the order of the spec. Each
        // alone fails its own check; with two faults the earlier check must be
        // reported, which catches every reordering.
        type Round = (HiLoRecord, Bet, Vec<Action>);
        type Fault<'a> = &'a dyn Fn(&mut Round);
        let illegal = VerifyError::IllegalAction {
            index: 5,
            error: ActionError::RoundOver,
        };
        let faults: [(VerifyError, Fault); 9] = [
            (VerifyError::UnsupportedSpec(2), &|(r, _, _)| r.spec = 2),
            (VerifyError::BetMismatch, &|(_, b, _)| {
                b.wager = Amount::new(b.wager.get() + 1);
            }),
            (VerifyError::ActionMismatch, &|(_, _, a)| a[3] = HIGHER),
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
            (illegal, &|(r, _, a)| {
                r.actions.push(Action::Skip);
                a.push(Action::Skip);
            }),
            (VerifyError::CardMismatch, &|(r, _, _)| {
                r.cards[1] = "QD".parse().unwrap();
            }),
            (VerifyError::NotFinished, &|(r, _, a)| {
                r.actions.retain(|&x| x != Action::CashOut);
                a.retain(|&x| x != Action::CashOut);
            }),
            (VerifyError::PayoutMismatch, &|(r, _, _)| {
                r.payout = Amount::new(r.payout.get() + 1);
            }),
        ];
        let (record, bet) = example();
        let with = |chosen: &[Fault]| {
            let mut round = (record.clone(), bet.clone(), TRANSCRIPT_A.to_vec());
            for fault in chosen {
                fault(&mut round);
            }
            verify(&round.0, &round.1, &round.2)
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
    fn action_names() {
        let names: Vec<String> = [Action::Skip, HIGHER, LOWER, Action::CashOut]
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(names, ["skip", "higher", "lower", "cash_out"]);
        assert_eq!(Prediction::Lower.to_string(), "lower");
    }

    #[cfg(feature = "serde")]
    #[test]
    fn spec_example_record_json() {
        // §10.4, verbatim.
        const EXAMPLE: &str = r#"{
          "spec": 1,
          "bet": {
            "commitment": "630dcd2966c4336691125448bbb25b4ff412a49c732db2c8abc1b8581bd710dd",
            "client_seed": "player-seed",
            "wager": 10000
          },
          "limits": { "min_wager": 1, "max_wager": 1000000, "max_payout": 100000000 },
          "cards": ["AD", "KD", "QH", "QH", "8D"],
          "actions": ["higher", "lower", "skip", "lower", "cash_out"],
          "payout": 13255,
          "server_seed": "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
        }"#;
        let (record, _) = example();
        let parsed: HiLoRecord = serde_json::from_str(EXAMPLE).unwrap();
        assert_eq!(parsed, record);
        let compact: String = EXAMPLE.split_whitespace().collect();
        assert_eq!(serde_json::to_string(&record).unwrap(), compact);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn actions_are_only_their_names() {
        let actions: Vec<Action> =
            serde_json::from_str(r#"["skip", "higher", "lower", "cash_out"]"#).unwrap();
        assert_eq!(actions, [Action::Skip, HIGHER, LOWER, Action::CashOut]);
        for bad in [
            r#""Higher""#,
            r#""cashout""#,
            r#""cash-out""#,
            r#"{"higher": null}"#,
            r#"{"Predict": "Higher"}"#,
            "null",
            "1",
        ] {
            assert!(serde_json::from_str::<Action>(bad).is_err(), "{bad}");
        }
    }
}
