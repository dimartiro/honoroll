# Casino backend design

A high-level design for a casino backend that runs as a TDX ROFL app, uses
Privana for authentication, funding and settlement, and builds on the
`honoroll-games` crate in this repository, which implements both games,
Coinflip and HiLo.

## 0. Summary

- One service, `casino-node`, runs in the ROFL app as an active leader plus a
  hot standby on another machine.
- A single **sequencer** on the leader owns every balance and open game and
  runs commands one at a time, so "never spend money you don't have" is a plain
  check.
- Bets never wait on the chain. Each command is committed to an encrypted,
  replicated **journal** before its result is revealed, and the journal is
  anchored on Sapphire.
- Players fund play with a Privana **lock** to the casino. The casino settles
  each player's **net** result: losses out of the lock, winnings into it.
- Players verify every finished game from a signed record, with the crate or
  any implementation of `docs/FAIRNESS.md`.

## 1. Scope

Out of scope, per the assignment: ROFL deployment and operations; initial
casino funding (house liquidity sits in the casino's Privana balance and the
app has its keys); and a player-owned casino, for which this design only keeps
the history complete and versioned. Integrations are described by what they do,
not by endpoints; numbers marked "e.g." are placeholders.

## 2. Architecture

```mermaid
flowchart LR
    client["Player client<br/>wallet, verifier"]
    privapi["Privana service<br/>auth, gasless API"]
    subgraph rofl["ROFL app (TDX): leader and standby"]
        gw["Gateway<br/>TLS, sessions, rate limits"]
        seq["Sequencer<br/>ledger, games, honoroll-games"]
        jr["Journal writer"]
        st["Settlement worker"]
        lw["Lock watcher"]
        au["Auditor, on the standby"]
        appd["appd: keys and signing,<br/>used by every module"]
    end
    db[("Postgres, synchronous replica<br/>encrypted journal")]
    worm[("Immutable copy<br/>second provider")]
    subgraph sapphire["Sapphire"]
        acc["Privana Accounting"]
        anc["Anchor contract"]
    end
    client -- "sign in, create lock" --> privapi
    privapi --> acc
    client -- "bets, actions, history" --> gw
    gw --> seq
    seq --> jr
    jr --> db
    db -.-> worm
    jr -- "journal roots" --> anc
    st -- "net settlements" --> acc
    lw -- "read locks" --> acc
    au -- "replay, reconcile" --> db
```

The app runs one container, `casino-node`, with the appd socket mounted. No
container keeps state, by choice: ROFL's disk belongs to one machine and dies
with it, so it is only a cache.

- **Gateway:** terminates TLS inside the enclave, holds sessions and
  rate-limits each player.
- **Sequencer:** one actor that owns the ledger, pending seeds and open rounds.
  A command takes microseconds, so balance and solvency checks are atomic
  without locks.
- **Journal writer:** appends each command and its result, encrypted with an
  appd key; writes snapshots and anchors.
- **Settlement worker** and **lock watcher:** the only modules that talk to
  Privana's `Accounting` contract.
- **Auditor:** on the standby, replays the journal through the crate and
  reconciles it with the chain.

The code is a workspace: `honoroll-games` (rules, fairness, prices),
`casino-core` (pure `decide`/`apply` over the ledger and games, no I/O) and
`casino-node` (the I/O). Only the first exists today.

| Crate item | Used by | Role |
|---|---|---|
| `ServerSeed::from_secret_bytes`, `commitment` | sequencer, auditor | Seeds are CSPRNG bytes the service journals with their game (when a HiLo round starts) and replays from. |
| `Bet`, `ClientSeed`, `Limits` | gateway, sequencer | Parse the player's input. Limits are house policy and go into every record. |
| `coinflip::play`, `BetRejected` | sequencer | Resolve a bet in one command; a rejection hands the seed back, so the player's commitment stays valid. |
| `coinflip::ODDS`, `Multiplier`, `Amount` | sequencer | A bet's best payout, for the solvency check. |
| `CoinflipRecord`, `coinflip::verify` | history, auditor, player | The record the player receives, and its verification. |
| `hilo::start`, `HiLoRound::act`, `into_record` | sequencer | Start a round from a seed and bet, apply each action, close it into a record. A rejected action changes nothing, and a round is rebuilt by replaying its journaled actions. |
| `HiLoRound::quote`, `cash_out_value` | sequencer | What a prediction would pay if it won, for the solvency check, and what the open round pays now. |
| `HiLoRecord`, `hilo::verify` | history, auditor, player | The record of a round, verified against the bet and actions the player sent. |

The ledger has its own signed amount type and calls the crate only for outcomes
and prices.

## 3. Flows

**Authentication.** The player signs in with Privana's OAuth flow, using
Honoroll's registered client. The casino verifies the `id_token` (audience: the
casino) against Privana's published keys and issues its own session, signed
with an appd key. Sessions authorize play and reads, never money: only the
player's signature on a lock moves funds.

**Top-up.**

1. The player creates or extends a lock to the casino's service address, with
   an expiry inside the window the casino accepts (e.g. 6–72 h), through
   Privana's UI or gasless API.
2. The client tells the casino. Locks emit no events, so the lock watcher reads
   the player's locks and credits a new one once final (one Sapphire block,
   about 6 s).
3. Locks are re-read on every observation; one extended past the window stops
   accepting bets (see §9).

**A Coinflip bet.** Each player has at most one pending commitment and one bet
in flight.

```mermaid
sequenceDiagram
    participant P as Player client
    participant L as casino-node (leader)
    participant J as Journal
    Note over L: holds pending seed s, the player already has c = SHA-256(s)
    P->>L: bet (commitment c, fresh client seed, wager) and pick
    L->>L: crate checks, balance (I1), solvency (I2)
    L->>L: coinflip::play(seed, bet, pick, limits)
    L->>J: append command, record and ledger change, with the leader's epoch
    J-->>L: committed on the primary and a synchronous standby
    L-->>P: signed record (outcome, payout, seed s) and the next commitment
    P->>P: coinflip::verify(record, bet sent, pick sent)
    Note over L: the net result is settled later, off the bet's path
```

A bet that echoes a stale commitment is rejected with the current one.

**A HiLo round.** At most one open round per player. Starting it journals the
seed. Each action names the round and the step it expects, so a second tab or a
retry is rejected with the current state instead of playing blind. A card is
revealed only after its action commits. The service closes an idle round by
cashing it out, marked `initiator = service` in the signed envelope.

**Settlement** is net per player, over closed games only.

- Losses are spent from the player's lock to the house.
- Winnings are added to the player's lock from house funds, so they stay in
  escrow for the player even if the casino disappears; with no lock left, they
  go by internal transfer.
- When the player leaves, the exact remainder is released to them, which
  deletes the lock and frees one of their lock slots.
- Triggers: the player leaves, a lock nears expiry, or a pending result passes
  a threshold. Work is ordered by expiry.
- Exactly once: each signed call is journaled before it is sent, resent
  unchanged (never re-signed) while its nonce is unused, and reconciled against
  on-chain nonces. Sapphire blocks are final, so a landed call is final.

**Expiry.** Bets stop at a freeze before the lock expires, measured in Sapphire
block time and sized by the settlement backlog. Spending from a lock ignores
its expiry, but anyone may unlock an expired lock, so the casino settles and
releases at the freeze instead of racing. A player's betting also pauses while
their settlement is behind (for example during a Sapphire outage), so losses
cannot outgrow what can be collected.

**Verification.** Each record comes in an envelope (game id, times, who closed
the game) signed with the record key. The history query returns only the
player's own records. The client keeps the bet and pick it sent (and its HiLo
actions), verifies with the crate or an independent verifier, and checks the
signature against the key in the app's on-chain metadata.

## 4. Ledger and invariants

Amounts are integers in minimal units (e.g. 10⁻⁶ of the token), one token in
v1, converted only at the chain boundary.

- **Per player:** `L`, credited collateral; `u`, pending net result (signed);
  `can_wager`, true before the freeze, with no release under way and settlement
  up to date.
- **Lock reads:** the ledger knows what each lock should hold on-chain, and
  credits only an excess, read after the last settlement landed and with none
  in flight, so nothing is credited twice.
- **House:** `H`, the house's balance; `Λ = Σ max(0, u + C)`, pending
  obligations, where `C` is what the player's open HiLo round would pay now
  (`cash_out_value`).

Invariants:

- **I1, no overdraft:** `L + u ≥ 0`; a wager needs `wager ≤ L + u` and
  `can_wager`.
- **I2, solvency:** `Λ ≤ H − buffer`, checked with the best payout before any
  action that raises exposure (for a HiLo prediction, its `quote`). If it fails the action is rejected; an open
  round can still cash out.
- **I3, conservation:** `ΣL + H` equals the funds locked to the casino plus its
  on-chain balance once settlements land, up to rounding dust.
- **I4, exactly-once settlement:** each intent lands at most once, and each
  landed call matches one journaled intent.
- **I5, durability:** no result leaves the service before it is committed.

## 5. Fairness in the service

- **Seeds** are 32 CSPRNG bytes, kept in the leader's memory while pending and
  journaled, encrypted, with the game that uses them, which marks them used.
  KMS-derived seeds were rejected: after a restore they could repeat without an
  epoch kept on-chain.
- **A failover drops pending commitments;** the client gets a new one.
- **One seed per game, revealed in its record,** with a fresh client seed sent
  after the commitment: there is no seed rotation to race.
- **Last look,** refusing bets that would lose, is not prevented by
  commit-reveal but by the attested code: it plays every well-formed bet, and
  every rejection is journaled with its reason.

## 6. Durability, recovery and history

- **Commit rule:** a result is revealed only after the journal commits on the
  primary and a synchronous standby. If the database does not answer, the
  service fails closed.
- **Fencing:** leadership is a lease whose epoch is checked atomically on every
  journal insert, so a deposed leader cannot commit, and therefore cannot
  reveal.
- **Anchors:** every e.g. 30 s the leader posts the journal's root to a small
  Sapphire contract that accepts roots only from the app's ROFL instances and
  only if they extend the last root. A rollback or fork of the journal is
  detected and cannot be anchored.
- **Losses:**
  - Leader: none. Recovery takes the lease expiry plus a client retry; clients
    know both instances' endpoints.
  - Database region or account: under 1 s (what the ROFL standby replayed),
    at most e.g. 5 s from the immutable copy. Players' signed records cover
    their games in that window.
  - Both ROFL machines: none. Keys are re-derived and the journal replayed.
- **Recovery:** boot attested, derive keys, take the lease, check the journal
  against the latest anchor, load a snapshot and replay (rebuilding open HiLo
  rounds from their seeds and actions), reconcile settlements with Privana's
  nonces.
- **The keys are the catastrophic risk.** Only appd keys decrypt the history,
  and removing the ROFL app destroys them. The admin is therefore a multisig
  behind a timelock, so removal cannot be sudden, and signed records stay
  verifiable without any key. The residual risk is stated, not hidden.
- **History and statistics:** raw records go only to their player. Aggregates
  (volume, realized RTP, house P&L) leave the TEE only as totals per time
  window. History is kept indefinitely, each record carrying its spec version.

## 7. Throughput and latency

Targets: 50 operations per second sustained and 250 in bursts (a bet or a HiLo
action), p99 under 50 ms inside the service. No chain is on a bet's path, the
crate takes microseconds, and a group commit to a synchronous standby takes a
few milliseconds plus the round trip to the database.

Settlement is the real bottleneck. Privana's service nonces are strictly
sequential per operation and transactions can land out of order, so each lane
carries one call at a time: about one per Sapphire block. Netting, ordering by
expiry and a freeze sized by the backlog keep up; beyond that, several
pre-signed calls can share one transaction, or players can be spread over
several service keys.

## 8. Privacy

| Observer | Sees |
|---|---|
| Node operator | An encrypted VM and disk, and network metadata. TLS ends inside the enclave; logs never hold amounts, seeds or addresses. |
| Database operators | Ciphertext and its timing. |
| Chain observers | The casino's settlement nonce counters and the anchor cadence. Calldata is encrypted, `Accounting` emits no lock or transfer events, and locks go through Privana's shared relayer. |
| Privana | The casino's net settlements, not bets. |
| Other players | Nothing. |

Residual risks: access patterns are pseudonymous, not hidden, and timing can
link a player's public lock-nonce counter to the casino's settlements.

## 9. Keys and trust

The app derives four keys with appd, all global (the same in every instance
and across upgrades): the Privana **service key**, whose address receives
locks, holds house liquidity and signs settlements; the **journal** key; the
**session** key; and the **record signing** key, published in the app's
metadata.

- **Fair outcomes** rest on nobody: commit-reveal and an open specification
  let anyone check. Only last look needs the TEE.
- **Balances** rest on TDX, the reproducible code and Privana's contract, which
  its owner can upgrade.
- **History integrity** rests on the anchors.

**Governance.** Keys do not depend on the enclave identity, so the app admin
could approve code that exports them. The admin should be a multisig behind a
timelock longer than the longest lock, with reproducible builds so players can
inspect a pending upgrade. Because spending from a lock ignores its expiry, the
honest build releases every lock once an upgrade is pending, and a public
keeper unlocks expired ones.

## 10. Ensuring correctness

- **The crate:** vectors from an independent implementation of the
  specification, exhaustive sampler tests and property tests.
- **`casino-core` is pure,** so the journal stores commands and replay
  re-executes them. Property tests check I1–I5 after random command sequences,
  against a naive reference ledger.
- **Deterministic simulation** injects faults at every effect boundary: around
  each commit and submission, unknown outcomes, third-party unlocks, failover,
  a zombie leader.
- **Continuous reconciliation** on the standby: re-verify every game, compare
  roots with anchors, and locks, house balance and nonces with the chain.
- **RTP monitoring** per decision: Coinflip against 99/100 and each HiLo
  prediction against 197/200, with statistical alerts.

## 11. Assumptions, trade-offs and failure modes

**Assumptions:** one token; Privana's `Accounting` behaves as in the
footnote[^privana] and Honoroll is a registered OAuth client of Privana; house
liquidity and keys as the assignment states; TDX and Sapphire are trusted, and
the external database only for availability; clients send fresh client seeds
and keep what they sent; HiLo lets a round cash out at any step (`DECISIONS.md`
H3), so the service can always close one.

| Choice | Instead of | Why |
|---|---|---|
| External synchronous Postgres, encrypted | A database inside ROFL, an object-storage log, Sapphire per bet | ROFL disks die with their machine; per-bet transactions cannot reach the throughput. The operator sees ciphertext; anchors catch tampering. |
| Settle directly against `Accounting` | Privana's API | Independent of Privana's uptime, queue and rate limits; costs gas and couples the casino to contract internals. The API is the fallback. |
| One leader | Sharding players | Atomic checks without distributed transactions; the target is far below one core. |
| Net settlement | Per bet | Per-bet calls cap at about one per block per lane, and netting reveals less. |
| Winnings into the lock | Transfer to the free balance | Escrowed winnings reach the player at expiry even if the casino is gone. |

| Failure | Handling |
|---|---|
| Leader dies | The standby takes the lease when it expires; pending commitments are replaced. |
| Zombie leader | Its stale epoch fails every insert, so it reveals nothing; forks cannot be anchored. |
| Commit outcome unknown | Nothing is revealed until the journal is re-read. |
| Database rolled back or tampered | Encryption and chaining detect it, anchors bound it, the immutable copy restores it. |
| Settlement outcome unknown | The same signed call is resent and reconciled; never re-signed. |
| Expired lock unlocked by a third party | Prevented by the freeze; anything uncollectable is a house loss. |
| Sapphire degraded | Bets continue within credited collateral until settlement falls behind. |
| House liquidity low | Actions that raise exposure are rejected; cash-outs still work. |

**Open questions:** the gas cost of a settlement call, which sets batch sizes;
whether lock reads can be checked with a light client (meanwhile, two
independent RPC providers and a cap on unreconciled credit); the round trip
from ROFL to the database; the token's decimals and concrete limits.

[^privana]: From Privana's code and docs (`Accounting` version 3). A lock is
    created by the player's signature and returns no id, which is read back. A
    player has at most 10 active locks. A service can spend part of a lock to
    any address without an expiry check, and can add to a lock
    (`transferToLock`, in the code and OpenAPI but not the guides). Anyone can
    unlock an expired lock. Lock and transfer operations emit no events.
    Service nonces are strictly sequential per operation. The owner can upgrade
    the contract.
