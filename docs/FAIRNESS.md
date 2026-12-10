# Provable fairness specification — v1

This document is **normative**. It is precise enough to re-implement a verifier
without reading the Rust code (the reference vectors in `tests/vectors/v1.json`
are produced by an independent implementation written from this document
alone). The key words MUST, MUST NOT and SHOULD are used as in RFC 2119.

Status: covers the shared primitives and **Coinflip**. The HiLo sections will be
added with the HiLo implementation; nothing below changes when they are.

## 1. Goals and threat model

Players must be able to check every finished game themselves:

* The server cannot choose or change the outcome after seeing the player's
  input: it commits to a secret **server seed** before the player sends their
  **client seed** and wager.
* The player cannot predict the outcome: the server seed stays secret until the
  game is finished.
* Outcomes are derived deterministically from the two seeds and are exactly
  uniform (no modulo or floating-point bias).
* A finished game is verifiable from its record plus the bet the player sent.

Out of scope for the protocol (handled by the service, see `DESIGN.md`): that a
server refuses to serve a player at all ("selective abort") and the
confidentiality of records.

## 2. Server seed and commitment

* A server seed is **32 bytes** from a cryptographically secure RNG.
* Each server seed MUST be used for **exactly one game**. There is no seed pair,
  no nonce and no rotation.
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
2. The player sends a **bet**: `{ commitment: C, client_seed, wager }` plus the
   game-specific choice (Coinflip: the side). Echoing `C` binds the client seed
   to the commitment the player actually saw.
3. The server validates the bet (§7). If it is rejected, the server seed is
   **not** consumed and `C` stays valid.
4. The server resolves the game and returns the **record**, which contains the
   revealed server seed.
5. The player verifies the record **against the bet they sent** (§9).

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

Coinflip uses only `step = 0`.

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
4. The game's maximum possible payout for this wager is `≤ max_payout` → else
   `PayoutCapExceeded`. (Coinflip: the win payout, §8.)

## 8. Coinflip

* Side: `uniform_below(2)` over the stream of `("coinflip", step 0)`.
  `0` → **heads**, `1` → **tails**. (With `n = 2`, `t = 256`: no byte is ever
  rejected, so the side is the parity of the first byte.)
* Win probability `1/2`, house edge `1%` (100 basis points).
* Multiplier `(1 − 0.01) / (1/2) = 1.98`.
* **Payout** is the total amount returned to the player, stake included:
  * win (side == pick): `payout = floor(wager × 99 / 50)`;
  * loss: `payout = 0`.

All arithmetic is on integers; `floor` is integer division (it never rounds in
the player's favour).

Example: seed `000102…1f`, client seed `player-seed`. The first byte of
`block("coinflip", 0, 0)` is `0x18` (24, even) → **heads**. A wager of `10000`
on heads pays `19800`; on tails it pays `0`.

## 9. Records and verification

### 9.1 Coinflip record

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

JSON format. A record is valid only if all of the following hold; otherwise
it is **not a valid record** and MUST be rejected when it is parsed, before any
verification step. The same rules apply to the bet and pick the player sent.

* The record, `bet` and `limits` are JSON **objects** (not arrays) with exactly
  the fields listed: none missing, none added, and no member name repeated.
* Integers are written as `0` or as a digit `1`–`9` followed by digits: no sign
  (not even `-0`), no fraction and no exponent. `spec` is in `[0, 2^16)`; the
  amounts (`wager`, `min_wager`, `max_wager`, `max_payout`, `payout`) are in
  `[0, 2^64)`.
* `pick` and `outcome` are the strings `"heads"` or `"tails"`.
* `commitment` and `server_seed` are 64 lowercase hex characters; `client_seed`
  follows §3.
* `limits` satisfy `1 ≤ min_wager ≤ max_wager ≤ max_payout`.

Amounts can exceed `2^53`, so a verifier in a language whose JSON numbers are
doubles (JavaScript's `JSON.parse`) MUST read them as exact integers (for
example as `BigInt`).

### 9.2 Coinflip verification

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

### 9.3 What verification cannot prove

* From the record alone, that its commitment is the one the player was shown.
  This is why verification takes the bet the player sent, which carries the
  commitment the player saw (step 2).
* That the server never refused to serve the player (see `DESIGN.md`).

## 10. Versioning

Any change to seed handling, byte derivation, sampling, mapping, pricing or the
record format requires a new `spec` value; the v1 rules and vectors are frozen.

Records are kept forever. A verifier that supports several versions reads
`spec` first and then parses the record with that version's format. A v1-only
verifier parses with §9.1, so a record in another version's format fails to
parse; a record that parses but has `spec ≠ 1` fails step 1 with
`UnsupportedSpec`.

## 11. Deliberate differences from common practice (Stake and others)

* **One seed per game** instead of a seed pair with a nonce, revealed on
  rotation: every game is verifiable as soon as it ends, and there is no
  "rotate while a game is open" race.
* **Commitment over raw bytes**, not over a hex string: no encoding ambiguity.
* **Rejection sampling on bytes** instead of `floor(float × n)` from 4 bytes:
  exactly uniform rather than biased by ~10⁻⁸.
* **Coin side from `uniform_below(2)`**, i.e. the parity of one byte: exactly
  1/2, with the same integer sampler as every other outcome and no floating
  point.
* **Game tag in the HMAC message**: domain separation between games.
