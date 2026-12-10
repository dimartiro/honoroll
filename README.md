# honoroll-games

Provably fair casino games as a Rust library: game rules, bet validation,
payouts, commit-reveal fairness and verification of finished games. Players
don't have to trust the server: every finished game carries what is needed to
recompute it.

**Status:** Coinflip is complete. HiLo is in progress.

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

In Rust: `coinflip::verify(&record, &sent_bet, sent_pick)`. It returns the
first failing check as a `VerifyError`.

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
- **Strict parsing:** with the `serde` feature, a record that breaks the JSON
  format of `docs/FAIRNESS.md` §10.1 fails to parse: an array instead of an
  object, missing, unknown or repeated fields, bad hex or client seed, invalid
  limits, or numbers that are not unsigned integers in range. `verify` then
  checks the game itself. Parse records from their JSON text, not from a
  `serde_json::Value`, which drops repeated fields before the record sees them.

## Crate layout

| Module | Responsibility |
|---|---|
| `fairness` | Server seeds, commitments, client seeds, the HMAC byte stream and the unbiased sampler. The only module with cryptography. |
| `money` | `Amount`, the fixed-point `Multiplier`, and `Odds`, the one pricing rule. The only module that multiplies amounts. |
| `bet` | The player's `Bet` and the house `Limits`. |
| `coinflip` | Rules, `play`, `CoinflipRecord` and `verify`. |

Feature `serde`: (de)serialization of bets and records in the JSON format of
the specification. Deserialization rejects malformed records; `verify` checks
the rest.

## Testing

```sh
cargo test --all-features
```

- Unit tests, including exhaustive ones for the sampler and the client seed
  charset.
- Known-answer vectors in `tests/vectors/v1.json`, generated by an independent
  implementation of the specification (`tests/reference/gen_vectors.py`,
  Python standard library only). CI checks that it reproduces them. They cover
  valid records, each verification failure (also two at a time, to pin the
  order of the checks) and records that must fail to parse, some given as raw
  JSON text.
- Property tests over random seeds, wagers, picks and limits.

## Out of scope

Per the assignment: persistent storage, an HTTP server, a CLI, bet settlement
and balance management, and user authentication and authorization. Bet
validation checks the house limits, not whether the player can afford the bet.
[`docs/DESIGN.md`](docs/DESIGN.md) designs the service that provides them
around this crate, as a ROFL app settling through Privana.
