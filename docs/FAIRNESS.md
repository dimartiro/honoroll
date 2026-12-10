# Provable fairness specification — v1

This document is **normative**. It is precise enough to re-implement a verifier
without reading the Rust code (the reference vectors in `tests/vectors/v1.json`
are produced by an independent implementation written from this document
alone). The key words MUST, MUST NOT and SHOULD are used as in RFC 2119.

It covers the shared primitives, **Coinflip** and **HiLo**.

## 1. Goals and threat model

Players must be able to check every finished game themselves:

* The server cannot choose or change the outcome after seeing the player's
  input: it commits to a secret **server seed** before the player sends their
  **client seed** and wager.
* The player cannot predict the outcome: the server seed stays secret until the
  game is finished.
* Outcomes are derived deterministically from the two seeds and are exactly
  uniform (no modulo or floating-point bias).
* A finished game is verifiable from its record plus what the player sent: the
  bet and the player's choices.

Out of scope for the protocol (handled by the service, see `DESIGN.md`): that a
server refuses to serve a player at all ("selective abort") and the
confidentiality of records.

## 2. Server seed and commitment

* A server seed is **32 bytes** from a cryptographically secure RNG.
* Each server seed MUST be used for **exactly one game** (a HiLo round is one
  game). There is no seed pair, no nonce and no rotation.
* The commitment is `SHA-256(server_seed)` computed over the **32 raw bytes**
  (not over a hex string), written as 64 lowercase hex characters.

Example: seed `000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f`
has commitment `630dcd2966c4336691125448bbb25b4ff412a49c732db2c8abc1b8581bd710dd`.

```sh
printf '%s' 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f | xxd -r -p | shasum -a 256
```

## 3. Client seed

* A client seed is a string of 1 to 64 characters, each an ASCII letter, a
  digit, `_` or `-`: the **entire** string matches `[A-Za-z0-9_-]{1,64}`, with
  nothing before or after it (not even a trailing newline).
* The player's client SHOULD generate a fresh random client seed for every game
  (e.g. 16+ characters of base64url), **after** receiving the commitment. A
  client seed known to the server before it commits would allow it to search
  for favourable server seeds.

## 4. Game protocol

1. The server shows the commitment `C` of a fresh server seed.
2. The player sends a **bet**: `{ commitment: C, client_seed, wager }`, plus the
   side for Coinflip. Echoing `C` binds the client seed to the commitment the
   player actually saw.
3. The server validates the bet (§7). If it is rejected, the server seed is
   **not** consumed and `C` stays valid.
4. Coinflip: the server resolves the game. HiLo: the server shows the initial
   card and the player acts (§9.3) until the round ends. The server seed is
   never revealed while a round is open.
5. The server returns the **record** of the finished game, which contains the
   revealed server seed.
6. The player verifies the record **against the bet and choices they sent**
   (§10).

## 5. Random bytes

For game tag `game`, step index `step` and block counter `counter`:

```
block(game, step, counter) = HMAC-SHA256(key = server_seed (32 raw bytes),
                                         msg = ASCII(game ":" client_seed ":" dec(step) ":" dec(counter)))
```

* `game` is `coinflip` or `hilo`.
* `dec(x)` is the base-10 representation without sign or leading zeros (`0` for
  zero). `step` and `counter` are integers in `[0, 2^32)`.
* The message is unambiguous: no field can contain `:`.
* The byte stream of a step is `block(game, step, 0) ‖ block(game, step, 1) ‖ …`,
  consumed from the first byte, in order. A new block is computed only when all
  32 bytes of the previous one have been consumed.

Coinflip uses only `step = 0`. HiLo draws card `k` from `step = k` (§9.1).

```sh
printf 'coinflip:player-seed:0:0' | openssl dgst -sha256 -mac HMAC \
  -macopt hexkey:000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
# 18df8b3cedd1bd8b67597e0c1f32f86ebd6602cf446f34bfce7dd76371a6079a
```

## 6. Unbiased sampling

`uniform_below(n)` for an integer `1 ≤ n ≤ 255` returns a uniform integer in
`[0, n)`:

```
t = 256 − (256 mod n)
repeat: b = next byte of the stream
        if b < t: return b mod n
```

Every value in `[0, n)` has exactly `t / n` accepting byte values, so the result
is exactly uniform. Floating point MUST NOT be used.

## 7. Bet validation

A bet is validated against the house **limits** `{ min_wager, max_wager,
max_payout }` (integers, minor units, with `1 ≤ min_wager ≤ max_wager ≤
max_payout`). Checks are applied in this order; the first failure rejects the
bet:

1. `bet.commitment` equals the commitment of the server seed → else `CommitmentMismatch`.
2. `wager ≥ min_wager` → else `WagerBelowMin`.
3. `wager ≤ max_wager` → else `WagerAboveMax`.
4. The game's payout cap check (Coinflip §8, HiLo §9.4) → else
   `PayoutCapExceeded`.

## 8. Coinflip

* Side: `uniform_below(2)` over the stream of `("coinflip", step 0)`.
  `0` → **heads**, `1` → **tails**. (With `n = 2`, `t = 256`: no byte is ever
  rejected, so the side is the parity of the first byte.)
* Win probability `1/2`, house edge `1%` (100 basis points).
* Multiplier `(1 − 0.01) / (1/2) = 1.98`.
* **Payout** is the total amount returned to the player, stake included:
  * win (side == pick): `payout = floor(wager × 99 / 50)`;
  * loss: `payout = 0`.
* Cap check (§7): the win payout is `≤ max_payout`.

All arithmetic is on integers; `floor` is integer division (it never rounds in
the player's favour).

Example: seed `000102…1f`, client seed `player-seed`. The first byte of
`block("coinflip", 0, 0)` is `0x18` (24, even) → **heads**. A wager of `10000`
on heads pays `19800`; on tails it pays `0`.

## 9. HiLo

### 9.1 Cards

* Card `k` of a round (`k = 0` is the initial card) is `i = uniform_below(52)`
  over the stream of `("hilo", step k)`. Every card is an independent draw from
  all 52 cards, with replacement.
* `rank = (i mod 13) + 1`: ace `1` (aces are low), `2` to `10`, jack `11`, queen
  `12`, king `13`. `suit = "CDHS"[i div 13]`: clubs, diamonds, hearts, spades.
* A card is written as its rank letter from `A23456789TJQK` followed by its
  suit letter: `QH` is the queen of hearts, `TC` the ten of clubs.
* Cards are compared **by rank only**. Suits are shown, never compared.

Example: seed `000102…1f`, client seed `player-seed`. Cards 0 to 15 are
`AD KD QH QH 8D 9S 3C AH TC 2D 8C 8C TH 2C 9H KD`. With `n = 52`, bytes from
`208` up are rejected: the stream of card 2 starts with `243`, and that of
card 11 with `252`. Card 0 is the first byte, `65 mod 52 = 13`: the ace of
diamonds.

```sh
printf 'hilo:player-seed:0:0' | openssl dgst -sha256 -mac HMAC \
  -macopt hexkey:000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
# 4186cd606ca6187b7afe7f54e6d7d468ffc59c8f352a631df78d5f817c5bd062
```

### 9.2 Predictions and multipliers

On a card of rank `r`, the player can predict that the next card is:

* **higher**: it wins if the next rank is strictly greater, so `w = 13 − r`
  ranks win;
* **lower**: it wins if the next rank is strictly smaller, so `w = r − 1`.

A tie loses. A prediction with `w = 0` (lower on an ace, higher on a king) is
**impossible**.

A prediction wins with probability `w / 13`. The house edge is `1.5%` (150
basis points) **on every prediction**, so its multiplier is
`(1 − 0.015) / (w / 13) = 12.805 / w`, and the multipliers of a round's winning
predictions multiply.

Multipliers are integers in units of `10⁻⁸`: `S = 10^8` stands for `1×`. A
round starts at `M = S`, and a winning prediction with `w` winning ranks sets

```
M ← floor(M × 9850 × 13 / (10000 × w))
```

computing the whole product before dividing. Implementations MUST NOT round
each prediction's multiplier first and multiply those: in the example of §9.4
that gives `132551169` instead of `132551170`.

| `w` | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| one win from `1×` | 12.805 | 6.4025 | 4.26833333 | 3.20125 | 2.561 | 2.13416666 | 1.82928571 | 1.600625 | 1.42277777 | 1.2805 | 1.16409090 | 1.06708333 |

The **payout** at multiplier `M` is `floor(wager × M / S)`, stake included.

### 9.3 The round

A round is **open**, **lost** or **cashed out**. It starts open, once the bet
passes validation (§7), with card 0 drawn and `M = S`. On an open round the
player can:

* **skip**: draws the next card; `M` does not change. Rejected with
  `SkipLimitReached` if the round already has 52 skips.
* **higher** or **lower**: rejected with `ImpossiblePrediction` if `w = 0`, and
  with `PayoutCapExceeded` if the payout at the multiplier it would reach,
  `M′`, exceeds `max_payout`. Otherwise it draws the next card: if the
  prediction wins, `M ← M′` and the round stays open; if not (a tie included),
  the round is **lost**.
* **cash_out**: the round is **cashed out**. It is allowed at any time, also
  before the first win, when it returns the wager.

Every accepted skip, higher or lower draws the next card: card `k + 1` after
card `k`. A rejected action changes nothing and draws no card. Any action on a
finished round is rejected with `RoundOver`.

The payout of a lost round is `0`; that of a cashed-out round is the payout at
its multiplier `M` (§9.2).

### 9.4 Cap check

For §7, a HiLo bet passes the cap check if the payout at `2.13416666` (one win
with `w = 6`) is `≤ max_payout`. On every card one of the two predictions has
`w ≥ 6` (on a seven, both have `6`), so a new round always admits a
prediction. After that, §9.3 keeps every payout within `max_payout`.

Example: seed `000102…1f`, client seed `player-seed`, wager `10000`, limits
`{ 1, 1000000, 100000000 }`:

| Card | Action | Next card | `M` after |
|---|---|---|---|
| `AD` | higher (`w = 12`) | `KD`, won | `106708333` |
| `KD` | lower (`w = 12`) | `QH`, won | `113866683` |
| `QH` | skip | `QH` | `113866683` |
| `QH` | lower (`w = 11`) | `8D`, won | `132551170` |
| `8D` | cash_out | | payout `floor(10000 × 132551170 / 10^8) = 13255` |

## 10. Records and verification

### 10.1 JSON format

Records are JSON. A record is valid only if all of the following hold;
otherwise it is **not a valid record** and MUST be rejected when it is parsed,
before any verification step. The same rules apply to the bet and choices the
player sent.

* The record, `bet` and `limits` are JSON **objects** (not arrays) with exactly
  the fields listed: none missing, none added, and no member name repeated.
* Integers are written as `0` or as a digit `1`–`9` followed by digits: no sign
  (not even `-0`), no fraction and no exponent. `spec` is in `[0, 2^16)`; the
  amounts (`wager`, `min_wager`, `max_wager`, `max_payout`, `payout`) are in
  `[0, 2^64)`.
* Strings that name a choice or an outcome are exactly the ones listed for
  each field.
* `commitment` and `server_seed` are 64 lowercase hex characters; `client_seed`
  follows §3.
* `limits` satisfy `1 ≤ min_wager ≤ max_wager ≤ max_payout`.

Amounts can exceed `2^53`, so a verifier in a language whose JSON numbers are
doubles (JavaScript's `JSON.parse`) MUST read them as exact integers (for
example as `BigInt`).

### 10.2 Coinflip record

| Field | Type | Meaning |
|---|---|---|
| `spec` | integer | Specification version, `1` for this document |
| `bet` | object | `{ commitment, client_seed, wager }` as sent by the player |
| `limits` | object | `{ min_wager, max_wager, max_payout }` in force for the game |
| `pick` | `"heads"` \| `"tails"` | The player's choice |
| `outcome` | `"heads"` \| `"tails"` | The derived side |
| `payout` | integer | Total returned to the player (0 on a loss) |
| `server_seed` | hex string | The revealed 32-byte server seed (64 lowercase hex characters) |

Example (vector #1):

```json
{
  "spec": 1,
  "bet": {
    "commitment": "630dcd2966c4336691125448bbb25b4ff412a49c732db2c8abc1b8581bd710dd",
    "client_seed": "player-seed",
    "wager": 10000
  },
  "limits": { "min_wager": 1, "max_wager": 1000000, "max_payout": 100000000 },
  "pick": "heads",
  "outcome": "heads",
  "payout": 19800,
  "server_seed": "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
}
```

### 10.3 Coinflip verification

Inputs: the record, and the bet and pick **the player sent**. Steps, in order;
the first failure is the result:

1. `spec == 1` → else `UnsupportedSpec`.
2. `record.bet` equals the sent bet → else `BetMismatch`.
3. `record.pick` equals the sent pick → else `PickMismatch`.
4. `SHA-256(record.server_seed) == record.bet.commitment` → else `CommitmentMismatch`.
5. The bet passes validation (§7) against `record.limits` → else `InvalidBet`
   (with the §7 reason).
6. The derived side (§8) equals `record.outcome` → else `OutcomeMismatch`.
7. The payout recomputed from §8 equals `record.payout` → else `PayoutMismatch`.

### 10.4 HiLo record

| Field | Type | Meaning |
|---|---|---|
| `spec` | integer | Specification version, `1` for this document |
| `bet` | object | `{ commitment, client_seed, wager }` as sent by the player |
| `limits` | object | `{ min_wager, max_wager, max_payout }` in force for the round |
| `cards` | array of strings | The cards drawn, card `k` at index `k`, each written as in §9.1 |
| `actions` | array of strings | The accepted actions in order, each `"skip"`, `"higher"`, `"lower"` or `"cash_out"` |
| `payout` | integer | Total returned to the player (0 if the round was lost) |
| `server_seed` | hex string | The revealed 32-byte server seed (64 lowercase hex characters) |

Example (the round of §9.4):

```json
{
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
}
```

### 10.5 HiLo verification

Inputs: the record, and the bet and actions **the player sent**. Steps, in
order; the first failure is the result:

1. `spec == 1` → else `UnsupportedSpec`.
2. `record.bet` equals the sent bet → else `BetMismatch`.
3. `record.actions` equals the sent actions → else `ActionMismatch`.
4. `SHA-256(record.server_seed) == record.bet.commitment` → else `CommitmentMismatch`.
5. The bet passes validation (§7) against `record.limits` → else `InvalidBet`
   (with the §7 reason).
6. A round started from the record's seed, bet and limits accepts each of
   `record.actions` in turn (§9.3) → else `IllegalAction` (with the §9.3
   reason and the index of the action, from 0).
7. The cards that round drew, card 0 included, equal `record.cards` → else
   `CardMismatch`.
8. The round is lost or cashed out → else `NotFinished`.
9. Its payout (§9.3) equals `record.payout` → else `PayoutMismatch`.

### 10.6 What verification cannot prove

* From the record alone, that its commitment is the one the player was shown.
  This is why verification takes the bet the player sent, which carries the
  commitment the player saw (step 2).
* That the server never refused to serve the player (see `DESIGN.md`).
* For a HiLo round the server closed itself by cashing it out (for example an
  idle one), that the last `cash_out` was not the player's: the record is the
  same, so the server has to say so outside it (see `DESIGN.md`).

## 11. Versioning

Any change to seed handling, byte derivation, sampling, mapping, pricing or the
record format requires a new `spec` value; the v1 rules and vectors are frozen.

Records are kept forever. A verifier that supports several versions reads
`spec` first and then parses the record with that version's format. A v1-only
verifier parses with §10, so a record in another version's format fails to
parse; a record that parses but has `spec ≠ 1` fails step 1 with
`UnsupportedSpec`.

## 12. Deliberate differences from common practice (Stake and others)

* **One seed per game** instead of a seed pair with a nonce, revealed on
  rotation: every game is verifiable as soon as it ends, and there is no
  "rotate while a game is open" race.
* **Commitment over raw bytes**, not over a hex string: no encoding ambiguity.
* **Rejection sampling on bytes** instead of `floor(float × n)` from 4 bytes:
  exactly uniform rather than biased by ~10⁻⁸, for the coin and for cards.
* **Coin side from `uniform_below(2)`**, i.e. the parity of one byte: exactly
  1/2, with the same integer sampler as every other outcome and no floating
  point.
* **Game tag in the HMAC message**: domain separation between games.
* **One stream per HiLo card**, indexed by its position in the round: a card
  depends only on the seeds and its index, never on the player's actions.
