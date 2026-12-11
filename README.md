# honoroll-games

Provably fair casino games as a Rust library: game rules, bet validation,
payouts, commit-reveal fairness and verification of finished games. Players
don't have to trust the server: every finished game carries what is needed to
recompute it.

The repository holds both parts of the assignment:

- this crate, specified in [`docs/FAIRNESS.md`](docs/FAIRNESS.md), with its
  decisions in [`docs/DECISIONS.md`](docs/DECISIONS.md);
- the design of the casino backend around it, a ROFL app settling through
  Privana: [`docs/DESIGN.md`](docs/DESIGN.md).

**Status:** Coinflip and HiLo are complete.

> **Note:** the assignment titles the single-step game *Dice*, but its rules
> are heads or tails. It is implemented as **Coinflip**, the game the rules
> describe.

## Quick start

```rust
use honoroll_games::coinflip::{self, Side};
use honoroll_games::{Amount, Bet, Limits, ServerSeed};

// Server: commit to a fresh secret seed and show the commitment.
let seed = ServerSeed::generate()?;
let commitment = seed.commitment();

// Player: after seeing the commitment, pick a fresh client seed and bet.
let bet = Bet {
    commitment,
    client_seed: "f3Kq9-x2Lm".parse()?,
    wager: Amount::new(10_000),
};

// Server: validate the bet, flip and reveal the seed in the record.
// A rejected bet returns `BetRejected`, which hands the seed back unused.
let limits = Limits::new(Amount::new(10_000), Amount::new(1_000_000), Amount::new(10_000_000))?;
let record = coinflip::play(seed, bet.clone(), Side::Heads, limits)?;
assert!(record.payout == Amount::ZERO || record.payout == Amount::new(19_800));

// Player: check the game against what they sent.
coinflip::verify(&record, &bet, Side::Heads)?;
Ok::<(), Box<dyn std::error::Error>>(())
```

A HiLo round takes the same bet, then one action at a time:

```rust
use honoroll_games::hilo::{self, Action, Prediction, Status};
use honoroll_games::{Amount, Bet, Limits, ServerSeed};

let seed = ServerSeed::generate()?;
let bet = Bet {
    commitment: seed.commitment(),
    client_seed: "f3Kq9-x2Lm".parse()?,
    wager: Amount::new(10_000),
};

// Server: validate the bet and deal the first card.
let limits = Limits::new(Amount::new(10_000), Amount::new(1_000_000), Amount::new(10_000_000))?;
let mut round = hilo::start(seed, bet.clone(), limits)?;

// Player: predict the likelier side and cash out if it wins. The server
// applies each action, and the player keeps what they sent.
let prediction = if round.current_card().rank.value() <= 7 {
    Prediction::Higher
} else {
    Prediction::Lower
};
let quote = round.quote(prediction)?; // what a win would pay
let mut sent = Vec::new();
for action in [Action::Predict(prediction), Action::CashOut] {
    if round.status() == Status::Open {
        round.act(action)?;
        sent.push(action);
    }
}
assert!(round.payout() == Some(Amount::ZERO) || round.payout() == Some(quote.payout));

// Server: the finished round reveals its seed in the record.
let record = round.into_record().map_err(|_| "the round is still open")?;

// Player: check the round against what they sent.
hilo::verify(&record, &bet, &sent)?;
Ok::<(), Box<dyn std::error::Error>>(())
```

## Rules

**Coinflip.** The player wagers on heads or tails. The win probability is 1/2
and the house edge 1%, so the multiplier is `(1 − 0.01) / (1/2) = 1.98`.

- **Payout** is the total returned to the player, stake included:
  `floor(wager × 1.98)` on a win, `0` on a loss.
- **Bet validation:** `min_wager ≤ wager ≤ max_wager`, and the win payout must
  not exceed `max_payout`. The bet must also echo the current commitment.
- All amounts are integers in minor units. Every rounding is down, never in the
  player's favour.
- In the API, `coinflip::ODDS` gives the win probability (`win_probability()`)
  and the multiplier (`multiplier()`), derived from `coinflip::HOUSE_EDGE_BPS`.

**HiLo.** A round starts with a card face up. Every card is an independent
draw from all 52 cards, with replacement, and cards compare by rank only, aces
low. On each card the player can:

* **predict higher or lower**: it wins if the next rank is strictly higher (or
  lower). With `w` of the 13 ranks winning, its multiplier is
  `(1 − 0.015) / (w/13) = 12.805 / w`, from `1.06708333` (`w = 12`) to
  `12.805` (`w = 1`). A win multiplies the round's multiplier; a wrong
  prediction, **a tie included**, loses the round. Lower on an ace and higher
  on a king are rejected.
* **skip**: draw the next card, with the multiplier unchanged. At most 52 per
  round.
* **cash out**: take `floor(wager × multiplier)`, stake included. Allowed at
  any time, also before the first win, when it returns the wager.

- The **house edge** is 1.5% on every prediction: playing for `k` wins
  returns `0.985^k` of the wager on average. The multiplier is rounded down
  after each win.
- **Bet validation** is that of Coinflip, with the cap checked against one win
  with `w = 6` (`2.13416666×`), which every card allows. During the round, a
  prediction whose win would pay above `max_payout` is rejected; cashing out is
  always possible.
- In the API, `round.quote(prediction)` gives a prediction's odds, multiplier
  and payout before it is made.

## How fairness works

1. The server commits to a random 32-byte **server seed** by showing
   `SHA-256(seed)` before it sees anything from the player.
2. The player sends a fresh **client seed** with the bet, echoing the
   commitment it saw.
3. Random bytes are `HMAC-SHA256(server_seed, "game:client_seed:step:counter")`.
   The game tag keeps games apart, and the step gives each draw its own bytes.
4. Bytes map to outcomes by rejection sampling: exactly uniform, no floats.
5. Each seed serves exactly one game and is revealed in its record.
6. Anyone can recompute the game from the record and the bet that was sent.

The normative specification, precise enough to write an independent verifier,
is [`docs/FAIRNESS.md`](docs/FAIRNESS.md).

## Verify a game

In Rust: `coinflip::verify(&record, &sent_bet, sent_pick)` and
`hilo::verify(&record, &sent_bet, &sent_actions)`. Each returns the first
failing check as a `VerifyError`.

By hand, with the record's `server_seed` and `client_seed` (here, the example
of the specification):

```sh
SERVER_SEED=000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
CLIENT_SEED=player-seed

# 1. The revealed seed hashes to the commitment you were shown.
printf '%s' "$SERVER_SEED" | xxd -r -p | shasum -a 256
# 630dcd2966c4336691125448bbb25b4ff412a49c732db2c8abc1b8581bd710dd  -

# 2. The first byte of this HMAC decides the side: even is heads, odd is tails.
printf 'coinflip:%s:0:0' "$CLIENT_SEED" \
  | openssl dgst -sha256 -mac HMAC -macopt hexkey:"$SERVER_SEED"
# 18df8b3cedd1bd8b67597e0c1f32f86ebd6602cf446f34bfce7dd76371a6079a
# (some OpenSSL versions prefix it with "SHA2-256(stdin)= ")
# The first byte, 0x18, is even: heads.

# HiLo: card k is the first byte below 208 of the HMAC of "hilo:<client
# seed>:k:<counter>", for counter 0, 1, ... Card 0:
printf 'hilo:%s:0:0' "$CLIENT_SEED" \
  | openssl dgst -sha256 -mac HMAC -macopt hexkey:"$SERVER_SEED"
# 4186cd606ca6187b7afe7f54e6d7d468ffc59c8f352a631df78d5f817c5bd062
# 0x41 = 65, and 65 mod 52 = 13: rank 13 mod 13 + 1 = 1 (an ace) of suit
# "CDHS"[13 div 13] = D. The ace of diamonds, written AD.
```

## Design decisions

The full list, with reasons, is in [`docs/DECISIONS.md`](docs/DECISIONS.md).
The most important:

- **One server seed per game**, revealed in its record: no seed pairs, nonces
  or rotation, so every game is verifiable as soon as it ends.
- **The bet echoes the commitment**, and a rejected bet hands the seed back
  unused, so the commitment the player saw stays valid.
- **Seeds are single-use by type:** a `ServerSeed` cannot be cloned, and both
  playing and revealing consume it. A service that keeps the raw seed bytes
  must keep them single-use itself.
- **Integer money with fixed-point multipliers**, always rounded down.
- **HiLo, where the assignment is silent:** a tie loses, the 1.5% edge applies
  to every prediction, a round can cash out before its first win (at 1×, an
  extension of the assignment), and it skips at most 52 cards.
- **Parsing:** a record with missing or unknown fields, bad hex or client
  seed, invalid limits, or amounts that are not unsigned integers in range
  fails to parse (`docs/FAIRNESS.md` §10.1). `verify` then checks the game
  itself.

## Crate layout

| Module | Responsibility |
|---|---|
| `fairness` | Server seeds, commitments, client seeds, the HMAC byte stream and the unbiased sampler. The only module with cryptography. |
| `money` | `Amount`, the fixed-point `Multiplier`, and `Odds`, the one pricing rule. The only module that multiplies amounts. |
| `bet` | The player's `Bet` and the house `Limits`. |
| `card` | `Card`, `Rank` and `Suit`, and their text form (`QH`). |
| `coinflip` | Rules, `play`, `CoinflipRecord` and `verify`. |
| `hilo` | Rules, `start`, the `HiLoRound` being played, `HiLoRecord` and `verify`. |
| `error` | The error types: `BetError`, `ActionError`, `VerifyError` and those of parsing. |

Bets and records (de)serialize with serde in the JSON format of the
specification. Deserialization rejects malformed records; `verify` checks the
rest.

## Testing

```sh
cargo test
# The vectors: regenerate them with the reference implementation and compare.
python3 -I tests/reference/gen_vectors.py | diff - tests/vectors/v1.json
```

- Unit tests, including exhaustive ones for the sampler and the client seed
  charset.
- Known-answer vectors in `tests/vectors/v1.json`, checked by
  `tests/vectors.rs`. They come from an independent implementation of the
  specification (`tests/reference/gen_vectors.py`, Python standard library
  only), written from `docs/FAIRNESS.md` alone, which verifies every vector
  before writing it; CI checks that it reproduces the committed file. They
  cover HiLo's card draws, valid records of both games, each verification
  failure (also two at a time, to pin the order of the checks) and records
  that must fail to parse.

## Out of scope

Per the assignment: persistent storage, an HTTP server, a CLI, bet settlement
and balance management, and user authentication and authorization. Bet
validation checks the house limits, not whether the player can afford the bet.
[`docs/DESIGN.md`](docs/DESIGN.md) designs the service that provides them
around this crate, as a ROFL app settling through Privana.
