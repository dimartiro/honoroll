# Decisions

Where the assignment is ambiguous or silent, these are the decisions taken and
why. The normative rules are in [`FAIRNESS.md`](FAIRNESS.md).

## Game rules

| # | Question | Decision | Why |
|---|---|---|---|
| R1 | The single-step game is titled "Dice", but its rules say "The player wagers an amount and picks Heads or Tails". | Implement **Coinflip**. | It is the only reading consistent with the rules, and with the assignment's title, "Provably Coinflip & HiLo". |
| R2 | How the house edge applies. | Multiplier `m = (1 − edge) / p`. Coinflip: `0.99 / 0.5 = 1.98`. | Before rounding, every bet then returns exactly `1 − edge` of the wager on average, which is the industry convention. |
| R3 | What "payout" means. | The total returned to the player, stake included. A loss pays `0`. | One number to settle, with no "net win" ambiguity. |
| R4 | Rounding. | Integers in minor units, fixed-point multipliers (8 decimals). Every rounding is **down**. | Exact and reproducible on any platform. Never rounds in the player's favour, so the house edge is a floor. |
| R5 | Bet limits. | `Limits { min_wager, max_wager, max_payout }`, with `1 ≤ min_wager ≤ max_wager ≤ max_payout`, set by the caller and stored in every record. | They are house policy, not game rules. Storing them makes a record verifiable on its own. |
| R6 | The payout cap. | Reject the bet if its **best possible** payout exceeds `max_payout`, whatever the pick. | No accepted bet can ever owe more than the cap. |
| R7 | Small wagers. | Allowed down to `min_wager`. A `min_wager` of at least `10_000` minor units is recommended. | Rounding down costs up to one minor unit per win: a wager of 1 pays 1 (50% edge), while from `10_000` up the effective edge is at most 1.005%. |

## Provable fairness

| # | Question | Decision | Why |
|---|---|---|---|
| F1 | Seed lifecycle. | **One server seed per game**, revealed in its record. No seed pair, nonce or rotation. | Every game is verifiable as soon as it ends, and there is no "rotate while a game is open" race. This deliberately differs from the seed-pair model of Stake and others. |
| F2 | The client seed. | Sent by the player with every bet, after seeing the commitment. 1 to 64 characters from `A-Z a-z 0-9 _ -`. | A client seed the server knows before committing would let it search for a favourable server seed. Without `:` the HMAC message is unambiguous. |
| F3 | Binding the bet to the commitment. | The bet echoes the commitment. A mismatch rejects the bet and hands the seed back unused. `verify` takes the bet and pick the player sent. | The server cannot pair a client seed with a seed it committed to later, and a rejected bet does not burn the commitment. |
| F4 | Commitment encoding. | `SHA-256` of the 32 raw seed bytes, shown as lowercase hex. | No hex, case or `0x` ambiguity, and checkable with `shasum`. |
| F5 | Random bytes. | `HMAC-SHA256(key = seed, msg = "game:client_seed:step:counter")`, one stream per step. | HMAC is a PRF keyed by the secret. The game tag separates games, and the step gives each draw its own bytes. |
| F6 | Mapping bytes to outcomes. | Rejection sampling on single bytes: accept `b < 256 − (256 mod n)`, return `b mod n`. The coin side is `uniform_below(2)`. | Exactly uniform, no floats, and small enough to test exhaustively. |
| F7 | Misuse resistance. | A `ServerSeed` cannot be cloned and has no byte accessor; playing and revealing consume it. Outcomes are only computed from a `RevealedSeed`. | One seed serves one game, and the crate never derives the outcome of a seed that can still be played. These guarantees hold at the crate boundary; a service that stores seed bytes (`from_secret_bytes`) must keep the same rule. |
| F8 | Parsing records. | Strict: objects with exact fields and no repeated names, lowercase hex, valid client seed, valid limits, unsigned integers in range (no `-0`, fraction or exponent). | An invalid record fails to parse, before verification, so no check can be skipped by malformed input, and every conforming verifier reads the same text the same way: a parser that kept the first of two `payout` fields would see a different game. |
