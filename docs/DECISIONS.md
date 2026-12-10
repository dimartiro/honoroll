# Decisions

Where the assignment is ambiguous or silent, these are the decisions taken and
why. The normative rules are in [`FAIRNESS.md`](FAIRNESS.md).

## Game rules

| # | Question | Decision | Why |
|---|---|---|---|
| R1 | The single-step game is titled "Dice", but its rules say "The player wagers an amount and picks Heads or Tails". | Implement **Coinflip**. | It is the only reading consistent with the rules, and with the assignment's title, "Provably Coinflip & HiLo". |
| R2 | How the house edge applies. | Multiplier `m = (1 − edge) / p`. Coinflip: `0.99 / 0.5 = 1.98`. | Before rounding, every bet then returns exactly `1 − edge` of the wager on average, which is the industry convention. |
| R3 | What "payout" means. | The total returned to the player, stake included. A loss pays `0`. | One number to settle, with no "net win" ambiguity. |
| R4 | Rounding. | Integers in minor units, fixed-point multipliers (8 decimals). Every rounding is **down**. HiLo rounds its multiplier once per win, after computing the whole product. | Exact and reproducible on any platform. Never rounds in the player's favour, so the house edge is a floor. Each HiLo rounding costs less than `10⁻⁸` of the multiplier. |
| R5 | Bet limits. | `Limits { min_wager, max_wager, max_payout }`, with `1 ≤ min_wager ≤ max_wager ≤ max_payout`, set by the caller and stored in every record. | They are house policy, not game rules. Storing them makes a record verifiable on its own. |
| R6 | The payout cap. | Coinflip: reject the bet if its **best possible** payout exceeds `max_payout`, whatever the pick. HiLo: H5. | No accepted bet can ever owe more than the cap. |
| R7 | Small wagers. | Allowed down to `min_wager`. A `min_wager` of at least `10_000` minor units is recommended. | Rounding down costs up to one minor unit per win: a wager of 1 pays 1 (50% edge), while from `10_000` up the effective edge is at most 1.005%. |

## HiLo

| # | Question | Decision | Why |
|---|---|---|---|
| H1 | Ties, and predictions no card can win. | Only strictly **higher** or **lower**: a tie loses, and that is in the price (`w = 13 − r` or `r − 1` of the 13 ranks win). Lower on an ace and higher on a king are rejected. | The literal reading of "Higher or Lower in rank". "Higher or equal" on an ace could not lose and would pay `0.985×`: a certain loss offered as a bet. A prediction that cannot win has no price. |
| H2 | How the 1.5% edge applies. | **On every prediction**: its multiplier is `0.985 / (w/13) = 12.805 / w`, and a round's multipliers multiply. Playing for `k` wins returns `0.985^k` of the wager on average. | The assignment: "The multiplier for each prediction follows from its probability of winning and the house edge. Multipliers multiply with each successful prediction." Each prediction is then priced on its own, whatever the player does next. |
| H3 | Cash Out before the first win. | **Allowed**, at 1×: it returns the wager. This **extends** the assignment, which says "If correct the player can Cash Out" and does not forbid it before. | It gives the player nothing, since a prediction is worth at most 98.5% and seeing a card is worth nothing. In exchange there is no "void" state or liveness rule, and the service closes an idle round with an ordinary, verifiable cash out (`DESIGN.md`). Rounds at no cost are bounded by its per-player rate limits. |
| H4 | Skip. | Allowed on any card of an open round, the first included; the multiplier does not change. **At most 52 per round.** | Every card is an independent draw, so skipping never changes the odds. The limit bounds the size of a record. |
| H5 | The payout cap. | `start` rejects a bet if one win with `w = 6` (`2.13416666×`) would pay above `max_payout`. In the round, a prediction whose win would pay above `max_payout` is rejected and changes nothing; cashing out is always possible. | A round's best possible payout has no bound, so R6 cannot apply as is. Every card allows a prediction with `w ≥ 6` (on a seven, both), so every accepted round can be played, and every payout is exactly `floor(wager × M)` within the cap. |

## Provable fairness

| # | Question | Decision | Why |
|---|---|---|---|
| F1 | Seed lifecycle. | **One server seed per game**, revealed in its record. No seed pair, nonce or rotation. | Every game is verifiable as soon as it ends, and there is no "rotate while a game is open" race. This deliberately differs from the seed-pair model of Stake and others. |
| F2 | The client seed. | Sent by the player with every bet, after seeing the commitment. 1 to 64 characters from `A-Z a-z 0-9 _ -`. | A client seed the server knows before committing would let it search for a favourable server seed. Without `:` the HMAC message is unambiguous. |
| F3 | Binding the bet to the commitment. | The bet echoes the commitment. A mismatch rejects the bet and hands the seed back unused. `verify` takes the bet and pick the player sent. | The server cannot pair a client seed with a seed it committed to later, and a rejected bet does not burn the commitment. |
| F4 | Commitment encoding. | `SHA-256` of the 32 raw seed bytes, shown as lowercase hex. | No hex, case or `0x` ambiguity, and checkable with `shasum`. |
| F5 | Random bytes. | `HMAC-SHA256(key = seed, msg = "game:client_seed:step:counter")`, one stream per step. | HMAC is a PRF keyed by the secret. The game tag separates games, and the step gives each draw its own bytes. |
| F6 | Mapping bytes to outcomes. | Rejection sampling on single bytes: accept `b < 256 − (256 mod n)`, return `b mod n`. The coin side is `uniform_below(2)`; HiLo card `k` is `uniform_below(52)` on the stream of step `k`. | Exactly uniform, no floats, and small enough to test exhaustively. Card `k` depends only on the seeds and `k`, never on the actions. |
| F7 | Misuse resistance. | A `ServerSeed` cannot be cloned and has no byte accessor; playing and revealing consume it. The public API computes outcomes only from a `RevealedSeed`. A HiLo round draws from its unrevealed seed inside the crate, cannot be cloned, and reveals the seed in its record. | One seed serves one game, nothing outside the crate can derive the outcome of a seed that can still be played, and a round cannot be copied to try both predictions on one card. These guarantees hold at the crate boundary; a service that stores seed bytes (`from_secret_bytes`) must keep the same rule. |
| F8 | Parsing records. | Strict: objects with exact fields and no repeated names, lowercase hex, valid client seed, valid limits, unsigned integers in range (no `-0`, fraction or exponent). | An invalid record fails to parse, before verification, so no check can be skipped by malformed input, and every conforming verifier reads the same text the same way: a parser that kept the first of two `payout` fields would see a different game. |
