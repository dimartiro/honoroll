#!/usr/bin/env python3
"""Reference vectors for the provable fairness specification, v1.

This file is an independent implementation of docs/FAIRNESS.md, written from
that document alone, and serves as a test oracle for the Rust crate. It is a
fixture, not a tool: it takes no arguments, uses no randomness, needs only the
Python 3 standard library, and prints the vectors to stdout:

    python3 -I tests/reference/gen_vectors.py > tests/vectors/v1.json

Before anything is printed, every valid vector is verified with the verifier
below and every invalid vector must fail with exactly its expected error, so a
wrong expectation makes the generator crash instead of emitting a bad vector.
Every vector is checked as JSON text, parsed under the rules of section 10.1.

Vector groups, for each game:
  valid         records that verify against what the player sent (the bet,
                and the pick or the actions);
  invalid       records that fail with the given error;
  invalid_json  records as JSON text that must be rejected when parsed: shapes
                that only exist as text (such as a repeated member name) or
                that a lenient parser would read as a valid record.
HiLo also has `cards`: the card drawn at a step (section 9.1).

Error names used in the vectors:
  UnsupportedSpec, BetMismatch, PickMismatch, ActionMismatch,
  CommitmentMismatch, InvalidBet:<WagerBelowMin|WagerAboveMax|PayoutCapExceeded>,
  OutcomeMismatch,
  IllegalAction:<index>:<RoundOver|SkipLimitReached|ImpossiblePrediction|PayoutCapExceeded>,
  CardMismatch, NotFinished, PayoutMismatch, and Parse for records that are
  not valid records at all (section 10.1) and must be rejected when parsed.
"""

import copy
import hashlib
import hmac
import json
import re
import sys

SPEC_VERSION = 1
GENERATOR = "tests/reference/gen_vectors.py"

HEADS = "heads"
TAILS = "tails"
SIDES = (HEADS, TAILS)  # uniform_below(2): 0 -> heads, 1 -> tails (section 8)
GAMES = ("coinflip", "hilo")  # section 5
COINFLIP = "coinflip"
HILO = "hilo"
RANKS = "A23456789TJQK"  # rank r is RANKS[r - 1] (section 9.1)
SUITS = "CDHS"
ACTIONS = ("skip", "higher", "lower", "cash_out")  # section 10.4
SKIP, HIGHER, LOWER, CASH_OUT = ACTIONS
S = 10**8  # a multiplier of 1x (section 9.2)
HILO_EDGE_BPS = 150
MAX_SKIPS = 52
OPEN, LOST, CASHED_OUT = "open", "lost", "cashed out"
U16 = 1 << 16
U32 = 1 << 32
U64 = 1 << 64


class VerifyError(Exception):
    """A verification failure. `name` is the error name used in the vectors."""

    def __init__(self, name, detail=""):
        super().__init__("%s: %s" % (name, detail) if detail else name)
        self.name = name


class ParseError(VerifyError):
    """The input is not a valid record (section 10.1)."""

    def __init__(self, detail):
        super().__init__("Parse", detail)


# ---------------------------------------------------------------------------
# Section 2: server seed and commitment
# ---------------------------------------------------------------------------


def commitment(server_seed):
    """SHA-256 over the 32 raw seed bytes, as 64 lowercase hex characters."""
    if not isinstance(server_seed, bytes) or len(server_seed) != 32:
        raise ValueError("a server seed is exactly 32 bytes")
    return hashlib.sha256(server_seed).hexdigest()


# ---------------------------------------------------------------------------
# Section 3: client seed
# ---------------------------------------------------------------------------

# `^[A-Za-z0-9_-]{1,64}$`. fullmatch is used so that `$` cannot match before a
# trailing newline (as it would with re.match / re.search in Python).
_CLIENT_SEED = re.compile(r"[A-Za-z0-9_-]{1,64}")


def is_valid_client_seed(value):
    return isinstance(value, str) and _CLIENT_SEED.fullmatch(value) is not None


# ---------------------------------------------------------------------------
# Section 5: random bytes
# ---------------------------------------------------------------------------


def dec(x):
    """Base-10, no sign, no leading zeros ("0" for zero); x in [0, 2^32)."""
    if type(x) is not int or not 0 <= x < U32:
        raise ValueError("step and counter are integers in [0, 2^32)")
    return str(x)


def hmac_message(game, client_seed, step, counter):
    if game not in GAMES:
        raise ValueError("unknown game tag %r" % (game,))
    if not is_valid_client_seed(client_seed):
        raise ValueError("invalid client seed %r" % (client_seed,))
    return game + ":" + client_seed + ":" + dec(step) + ":" + dec(counter)


def block(server_seed, game, client_seed, step, counter):
    """block(game, step, counter) = HMAC-SHA256(server_seed, ASCII(message))."""
    if not isinstance(server_seed, bytes) or len(server_seed) != 32:
        raise ValueError("the HMAC key is the 32 raw server seed bytes")
    message = hmac_message(game, client_seed, step, counter).encode("ascii")
    return hmac.new(server_seed, message, hashlib.sha256).digest()


class ByteStream:
    """block(game, step, 0) || block(game, step, 1) || ..., consumed in order.

    A new block is computed only once all 32 bytes of the previous one have
    been consumed.
    """

    def __init__(self, server_seed, game, client_seed, step):
        self._args = (server_seed, game, client_seed, step)
        self._counter = 0
        self._block = b""
        self._pos = 0
        self.blocks_computed = 0

    def next_byte(self):
        if self._pos == len(self._block):
            self._block = block(*self._args, self._counter)
            self._counter += 1
            self._pos = 0
            self.blocks_computed += 1
        byte = self._block[self._pos]
        self._pos += 1
        return byte


# ---------------------------------------------------------------------------
# Section 6: unbiased sampling
# ---------------------------------------------------------------------------


def uniform_below(stream, n):
    """Uniform integer in [0, n) for 1 <= n <= 255, by rejection on bytes."""
    if type(n) is not int or not 1 <= n <= 255:
        raise ValueError("uniform_below requires 1 <= n <= 255")
    t = 256 - (256 % n)
    while True:
        b = stream.next_byte()
        if b < t:
            return b % n


# ---------------------------------------------------------------------------
# Section 8: Coinflip
# ---------------------------------------------------------------------------


def coinflip_side(server_seed, client_seed):
    stream = ByteStream(server_seed, COINFLIP, client_seed, 0)
    return SIDES[uniform_below(stream, 2)]


def coinflip_win_payout(wager):
    """floor(wager * 99 / 50), integer arithmetic only."""
    return wager * 99 // 50


def coinflip_payout(wager, side, pick):
    return coinflip_win_payout(wager) if side == pick else 0


# ---------------------------------------------------------------------------
# Section 9: HiLo
# ---------------------------------------------------------------------------


def hilo_card(server_seed, client_seed, k):
    """Card k of a round: uniform_below(52) over the stream of ("hilo", k)."""
    i = uniform_below(ByteStream(server_seed, HILO, client_seed, k), 52)
    return RANKS[i % 13] + SUITS[i // 13]


def card_rank(card):
    """1 (ace) to 13 (king)."""
    return RANKS.index(card[0]) + 1


def winning_ranks(rank, prediction):
    """w: how many of the 13 ranks win (section 9.2). A tie loses."""
    return 13 - rank if prediction == HIGHER else rank - 1


def next_multiplier(m, w):
    """M <- floor(M * 9850 * 13 / (10000 * w)): the whole product, then divide."""
    return m * (10000 - HILO_EDGE_BPS) * 13 // (10000 * w)


def payout_at(wager, m):
    return wager * m // S


# Section 9.4: the cap check uses one win with w = 6.
HILO_CAP_MULTIPLIER = next_multiplier(S, 6)


class ActionRejected(Exception):
    def __init__(self, reason):
        super().__init__(reason)
        self.reason = reason


class HiLoRound:
    """Section 9.3, for a bet that has passed validation."""

    def __init__(self, server_seed, client_seed, wager, max_payout):
        self._seed = server_seed
        self._client_seed = client_seed
        self.wager = wager
        self.max_payout = max_payout
        self.cards = [hilo_card(server_seed, client_seed, 0)]
        self.multiplier = S
        self.skips = 0
        self.wins = 0
        self.status = OPEN

    def _draw(self):
        card = hilo_card(self._seed, self._client_seed, len(self.cards))
        self.cards.append(card)
        return card

    def act(self, action):
        """Applies an action, or raises ActionRejected and changes nothing."""
        if self.status != OPEN:
            raise ActionRejected("RoundOver")
        if action == SKIP:
            if self.skips == MAX_SKIPS:
                raise ActionRejected("SkipLimitReached")
            self.skips += 1
            self._draw()
        elif action in (HIGHER, LOWER):
            rank = card_rank(self.cards[-1])
            w = winning_ranks(rank, action)
            if w == 0:
                raise ActionRejected("ImpossiblePrediction")
            m = next_multiplier(self.multiplier, w)
            if payout_at(self.wager, m) > self.max_payout:
                raise ActionRejected("PayoutCapExceeded")
            drawn = card_rank(self._draw())
            if drawn > rank if action == HIGHER else drawn < rank:
                self.multiplier = m
                self.wins += 1
            else:
                self.status = LOST
        elif action == CASH_OUT:
            self.status = CASHED_OUT
        else:
            raise ValueError("unknown action %r" % (action,))

    def payout(self):
        """0 if lost, the payout at M if cashed out, None while open."""
        if self.status == LOST:
            return 0
        if self.status == CASHED_OUT:
            return payout_at(self.wager, self.multiplier)
        return None


# ---------------------------------------------------------------------------
# Section 7: bet validation
# ---------------------------------------------------------------------------


def validate_bet(bet, limits, server_seed, cap_payout):
    """Returns None if the bet is valid, else the first failing reason.

    `cap_payout` is the payout the game's cap check compares with max_payout."""
    if bet["commitment"] != commitment(server_seed):
        return "CommitmentMismatch"
    if not bet["wager"] >= limits["min_wager"]:
        return "WagerBelowMin"
    if not bet["wager"] <= limits["max_wager"]:
        return "WagerAboveMax"
    if not cap_payout <= limits["max_payout"]:
        return "PayoutCapExceeded"
    return None


def validate_coinflip_bet(bet, limits, server_seed):
    # Section 8: the win payout, whatever the pick and outcome.
    return validate_bet(bet, limits, server_seed, coinflip_win_payout(bet["wager"]))


def validate_hilo_bet(bet, limits, server_seed):
    # Section 9.4: the payout of one win with w = 6.
    return validate_bet(bet, limits, server_seed, payout_at(bet["wager"], HILO_CAP_MULTIPLIER))


# ---------------------------------------------------------------------------
# Section 10.1 and 10.2: record parsing (strict)
# ---------------------------------------------------------------------------

_HEX32 = re.compile(r"[0-9a-f]{64}")


def _object(value, fields, what):
    if not isinstance(value, dict):
        raise ParseError("%s must be an object" % what)
    if set(value) != set(fields):
        raise ParseError("%s must have exactly the fields %s" % (what, list(fields)))
    return value


def _integer(value, what, limit):
    # JSON integers only: no booleans, no floats (not even integral ones).
    if type(value) is not int:
        raise ParseError("%s must be a JSON integer" % what)
    if not 0 <= value < limit:
        raise ParseError("%s must be in [0, %d)" % (what, limit))
    return value


def _amount(value, what):
    return _integer(value, what, U64)


def _hex32(value, what):
    if not isinstance(value, str) or _HEX32.fullmatch(value) is None:
        raise ParseError("%s must be 64 lowercase hex characters" % what)
    return value


def _client_seed(value, what):
    if not is_valid_client_seed(value):
        raise ParseError("%s violates section 3" % what)
    return value


def _side(value, what):
    if not isinstance(value, str) or value not in SIDES:
        raise ParseError('%s must be "heads" or "tails"' % what)
    return value


def parse_bet(value, what="bet"):
    _object(value, ("commitment", "client_seed", "wager"), what)
    return {
        "commitment": _hex32(value["commitment"], what + ".commitment"),
        "client_seed": _client_seed(value["client_seed"], what + ".client_seed"),
        "wager": _amount(value["wager"], what + ".wager"),
    }


def parse_limits(value):
    _object(value, ("min_wager", "max_wager", "max_payout"), "limits")
    limits = {
        "min_wager": _amount(value["min_wager"], "limits.min_wager"),
        "max_wager": _amount(value["max_wager"], "limits.max_wager"),
        "max_payout": _amount(value["max_payout"], "limits.max_payout"),
    }
    if not 1 <= limits["min_wager"] <= limits["max_wager"] <= limits["max_payout"]:
        raise ParseError("limits violate 1 <= min_wager <= max_wager <= max_payout")
    return limits


def parse_coinflip_record(value):
    _object(
        value,
        ("spec", "bet", "limits", "pick", "outcome", "payout", "server_seed"),
        "record",
    )
    return {
        "spec": _integer(value["spec"], "spec", U16),
        "bet": parse_bet(value["bet"], "bet"),
        "limits": parse_limits(value["limits"]),
        "pick": _side(value["pick"], "pick"),
        "outcome": _side(value["outcome"], "outcome"),
        "payout": _amount(value["payout"], "payout"),
        "server_seed": bytes.fromhex(_hex32(value["server_seed"], "server_seed")),
    }


_CARD = re.compile(r"[A23456789TJQK][CDHS]")


def _array(value, what):
    if type(value) is not list:
        raise ParseError("%s must be an array" % what)
    return value


def _card(value, what):
    if not isinstance(value, str) or _CARD.fullmatch(value) is None:
        raise ParseError('%s must be a card such as "QH"' % what)
    return value


def _action(value, what):
    if not isinstance(value, str) or value not in ACTIONS:
        raise ParseError("%s must be one of %s" % (what, list(ACTIONS)))
    return value


def parse_actions(value, what="actions"):
    return [_action(a, "%s[%d]" % (what, i)) for i, a in enumerate(_array(value, what))]


def parse_hilo_record(value):
    """Section 10.4."""
    _object(
        value,
        ("spec", "bet", "limits", "cards", "actions", "payout", "server_seed"),
        "record",
    )
    cards = _array(value["cards"], "cards")
    return {
        "spec": _integer(value["spec"], "spec", U16),
        "bet": parse_bet(value["bet"], "bet"),
        "limits": parse_limits(value["limits"]),
        "cards": [_card(c, "cards[%d]" % i) for i, c in enumerate(cards)],
        "actions": parse_actions(value["actions"]),
        "payout": _amount(value["payout"], "payout"),
        "server_seed": bytes.fromhex(_hex32(value["server_seed"], "server_seed")),
    }


def _reject_repeated_names(pairs):
    names = [name for name, _ in pairs]
    if len(names) != len(set(names)):
        raise ParseError("a member name is repeated")
    return dict(pairs)


def _unsigned_integer(literal):
    # Only called for integer literals. The JSON grammar already rules out a
    # leading '+' and leading zeros, so a '-' (including "-0") is what is left.
    if literal.startswith("-"):
        raise ParseError("integers have no sign: %s" % literal)
    return int(literal)


def _no_fraction_or_exponent(literal):
    raise ParseError("numbers have no fraction or exponent: %s" % literal)


def _not_json(literal):
    raise ParseError("%s is not JSON" % literal)


def load_json(text):
    """JSON text, with the number and member-name rules of section 10.1."""
    try:
        return json.loads(
            text,
            object_pairs_hook=_reject_repeated_names,
            parse_int=_unsigned_integer,
            parse_float=_no_fraction_or_exponent,
            parse_constant=_not_json,
        )
    except json.JSONDecodeError as e:
        raise ParseError("not JSON: %s" % e)


# ---------------------------------------------------------------------------
# Section 10.3: Coinflip verification
# ---------------------------------------------------------------------------


def verify_coinflip(record_json, sent_bet, sent_pick):
    """Returns None if the record verifies, else raises VerifyError.

    Takes parsed JSON values; the record, and the bet and pick the player sent,
    must all be valid (section 10.1)."""
    record = parse_coinflip_record(record_json)
    sent_bet = parse_bet(sent_bet, "sent_bet")
    sent_pick = _side(sent_pick, "sent_pick")
    # 1.
    if record["spec"] != SPEC_VERSION:
        raise VerifyError("UnsupportedSpec")
    # 2.
    if record["bet"] != sent_bet:
        raise VerifyError("BetMismatch")
    # 3.
    if record["pick"] != sent_pick:
        raise VerifyError("PickMismatch")
    # 4.
    if commitment(record["server_seed"]) != record["bet"]["commitment"]:
        raise VerifyError("CommitmentMismatch")
    # 5.
    reason = validate_coinflip_bet(record["bet"], record["limits"], record["server_seed"])
    if reason is not None:
        raise VerifyError("InvalidBet:" + reason)
    # 6.
    side = coinflip_side(record["server_seed"], record["bet"]["client_seed"])
    if side != record["outcome"]:
        raise VerifyError("OutcomeMismatch")
    # 7.
    if coinflip_payout(record["bet"]["wager"], side, record["pick"]) != record["payout"]:
        raise VerifyError("PayoutMismatch")
    return None


def verify_coinflip_text(record_text, sent_bet_text, sent_pick_text):
    """verify_coinflip on JSON text, parsed with load_json."""
    return verify_coinflip(load_json(record_text), load_json(sent_bet_text), load_json(sent_pick_text))


# ---------------------------------------------------------------------------
# Section 10.5: HiLo verification
# ---------------------------------------------------------------------------


def verify_hilo(record_json, sent_bet, sent_actions):
    """Returns None if the record verifies, else raises VerifyError.

    Takes parsed JSON values; the record, and the bet and actions the player
    sent, must all be valid (section 10.1)."""
    record = parse_hilo_record(record_json)
    sent_bet = parse_bet(sent_bet, "sent_bet")
    sent_actions = parse_actions(sent_actions, "sent_actions")
    # 1.
    if record["spec"] != SPEC_VERSION:
        raise VerifyError("UnsupportedSpec")
    # 2.
    if record["bet"] != sent_bet:
        raise VerifyError("BetMismatch")
    # 3.
    if record["actions"] != sent_actions:
        raise VerifyError("ActionMismatch")
    # 4.
    if commitment(record["server_seed"]) != record["bet"]["commitment"]:
        raise VerifyError("CommitmentMismatch")
    # 5.
    reason = validate_hilo_bet(record["bet"], record["limits"], record["server_seed"])
    if reason is not None:
        raise VerifyError("InvalidBet:" + reason)
    # 6.
    hilo_round = HiLoRound(
        record["server_seed"],
        record["bet"]["client_seed"],
        record["bet"]["wager"],
        record["limits"]["max_payout"],
    )
    for index, action in enumerate(record["actions"]):
        try:
            hilo_round.act(action)
        except ActionRejected as e:
            raise VerifyError("IllegalAction:%d:%s" % (index, e.reason))
    # 7.
    if hilo_round.cards != record["cards"]:
        raise VerifyError("CardMismatch")
    # 8.
    if hilo_round.status == OPEN:
        raise VerifyError("NotFinished")
    # 9.
    if hilo_round.payout() != record["payout"]:
        raise VerifyError("PayoutMismatch")
    return None


def verify_hilo_text(record_text, sent_bet_text, sent_actions_text):
    """verify_hilo on JSON text, parsed with load_json."""
    return verify_hilo(
        load_json(record_text), load_json(sent_bet_text), load_json(sent_actions_text)
    )


# ---------------------------------------------------------------------------
# Self-checks against the examples written in the spec
# ---------------------------------------------------------------------------

EXAMPLE_SEED = bytes(range(32))
ZERO_SEED = bytes(32)
EXAMPLE_CLIENT_SEED = "player-seed"

# Section 10.2, "Example (vector #1)", copied verbatim.
SPEC_EXAMPLE_RECORD = """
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
"""


# Section 10.4, the HiLo example, copied verbatim.
SPEC_HILO_EXAMPLE_RECORD = """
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
"""


def _rejected(hilo_round, action):
    """The reason `action` is rejected; asserts that it changed nothing."""
    before = (list(hilo_round.cards), hilo_round.multiplier, hilo_round.skips, hilo_round.status)
    try:
        hilo_round.act(action)
    except ActionRejected as e:
        after = (hilo_round.cards, hilo_round.multiplier, hilo_round.skips, hilo_round.status)
        assert after == before, "a rejected action changed the round"
        return e.reason
    raise AssertionError("%s was accepted" % (action,))


class _ListStream:
    def __init__(self, data):
        self._data = list(data)
        self.consumed = 0

    def next_byte(self):
        b = self._data[self.consumed]
        self.consumed += 1
        return b


def self_check():
    # Section 2 example.
    assert EXAMPLE_SEED.hex() == (
        "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
    )
    assert commitment(EXAMPLE_SEED) == (
        "630dcd2966c4336691125448bbb25b4ff412a49c732db2c8abc1b8581bd710dd"
    )

    # Section 5 example.
    assert hmac_message(COINFLIP, EXAMPLE_CLIENT_SEED, 0, 0) == "coinflip:player-seed:0:0"
    block0 = block(EXAMPLE_SEED, COINFLIP, EXAMPLE_CLIENT_SEED, 0, 0)
    assert block0.hex() == (
        "18df8b3cedd1bd8b67597e0c1f32f86ebd6602cf446f34bfce7dd76371a6079a"
    )
    assert hmac_message(COINFLIP, "a", 10, 4294967295) == "coinflip:a:10:4294967295"
    for bad in (-1, U32, True, 1.0, "0"):
        try:
            dec(bad)
        except ValueError:
            pass
        else:
            raise AssertionError("dec accepted %r" % (bad,))

    # Byte stream: block 1 is computed only after all 32 bytes of block 0.
    stream = ByteStream(EXAMPLE_SEED, COINFLIP, EXAMPLE_CLIENT_SEED, 0)
    first = bytes(stream.next_byte() for _ in range(32))
    assert first == block0 and stream.blocks_computed == 1
    b32 = stream.next_byte()
    assert stream.blocks_computed == 2
    assert b32 == block(EXAMPLE_SEED, COINFLIP, EXAMPLE_CLIENT_SEED, 0, 1)[0]

    # Section 6.
    s = _ListStream([7])
    assert uniform_below(s, 1) == 0 and s.consumed == 1
    s = _ListStream([255, 0])
    assert uniform_below(s, 2) == 1 and s.consumed == 1  # t = 256: never rejects
    s = _ListStream([255, 254])
    assert uniform_below(s, 3) == 254 % 3 and s.consumed == 2  # t = 255
    s = _ListStream([200, 255, 199])
    assert uniform_below(s, 200) == 199 and s.consumed == 3  # t = 200
    s = _ListStream([255, 254])
    assert uniform_below(s, 255) == 254 and s.consumed == 2  # t = 255
    s = _ListStream([129, 128])
    assert uniform_below(s, 129) == 128 and s.consumed == 2  # t = 129
    for n in range(1, 256):
        t = 256 - (256 % n)
        assert t % n == 0  # every value has exactly t / n accepting bytes
    for bad in (0, 256, -1):
        try:
            uniform_below(_ListStream([0]), bad)
        except ValueError:
            pass
        else:
            raise AssertionError("uniform_below accepted n=%r" % (bad,))

    # Section 8 example.
    assert block0[0] == 0x18
    assert coinflip_side(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED) == HEADS
    assert coinflip_payout(10000, HEADS, HEADS) == 19800
    assert coinflip_payout(10000, HEADS, TAILS) == 0

    # Section 9.1 example.
    assert hmac_message(HILO, EXAMPLE_CLIENT_SEED, 0, 0) == "hilo:player-seed:0:0"
    hilo_block0 = block(EXAMPLE_SEED, HILO, EXAMPLE_CLIENT_SEED, 0, 0)
    assert hilo_block0.hex() == (
        "4186cd606ca6187b7afe7f54e6d7d468ffc59c8f352a631df78d5f817c5bd062"
    )
    assert hilo_block0[0] == 65 and 65 % 52 == 13 and RANKS[0] + SUITS[1] == "AD"
    cards = [hilo_card(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, k) for k in range(16)]
    assert " ".join(cards) == "AD KD QH QH 8D 9S 3C AH TC 2D 8C 8C TH 2C 9H KD"
    assert block(EXAMPLE_SEED, HILO, EXAMPLE_CLIENT_SEED, 2, 0)[0] == 243
    assert block(EXAMPLE_SEED, HILO, EXAMPLE_CLIENT_SEED, 11, 0)[0] == 252
    assert 256 - 256 % 52 == 208
    assert len({RANKS[i % 13] + SUITS[i // 13] for i in range(52)}) == 52
    assert [card_rank(r + "C") for r in RANKS] == list(range(1, 14))

    # Section 9.2: the table, and the floor never favours the player.
    assert [next_multiplier(S, w) for w in range(1, 13)] == [
        1280500000, 640250000, 426833333, 320125000, 256100000, 213416666,
        182928571, 160062500, 142277777, 128050000, 116409090, 106708333,
    ]
    for w in range(1, 13):
        m = next_multiplier(S, w)
        assert m * w * 10000 <= S * 9850 * 13 < (m + 1) * w * 10000
    for rank in range(1, 14):
        # The 13th rank is the tie, which loses.
        assert winning_ranks(rank, HIGHER) + winning_ranks(rank, LOWER) == 12
    assert winning_ranks(1, LOWER) == 0 and winning_ranks(13, HIGHER) == 0

    # Section 9.4: every rank admits a prediction with w >= 6.
    assert HILO_CAP_MULTIPLIER == 213416666
    for rank in range(1, 14):
        assert max(winning_ranks(rank, HIGHER), winning_ranks(rank, LOWER)) >= 6

    # Section 9.4 example, and the rounding the spec forbids.
    r = HiLoRound(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, 100000000)
    for action, m in zip(
        (HIGHER, LOWER, SKIP, LOWER), (106708333, 113866683, 113866683, 132551170)
    ):
        r.act(action)
        assert r.multiplier == m
    assert r.payout() is None
    r.act(CASH_OUT)
    assert r.payout() == 13255 and r.cards == ["AD", "KD", "QH", "QH", "8D"]
    m12, m11 = next_multiplier(S, 12), next_multiplier(S, 11)
    assert m12 * m12 // S * m11 // S == 132551169

    # Section 9.3: each rejection, and that a tie loses.
    r = HiLoRound(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, 100000000)
    assert _rejected(r, LOWER) == "ImpossiblePrediction"  # lower on an ace
    r.act(HIGHER)  # AD -> KD
    assert _rejected(r, HIGHER) == "ImpossiblePrediction"  # higher on a king
    r.act(LOWER)  # KD -> QH
    r.act(LOWER)  # QH -> QH: a tie
    assert r.status == LOST and r.payout() == 0
    for action in ACTIONS:
        assert _rejected(r, action) == "RoundOver"
    r = HiLoRound(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, 100000000)
    for _ in range(10):
        r.act(SKIP)
    r.act(HIGHER)  # 8C -> 8C: a tie on higher loses too
    assert r.cards[-2:] == ["8C", "8C"] and r.status == LOST and r.payout() == 0
    r = HiLoRound(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, 100000000)
    for _ in range(MAX_SKIPS):
        r.act(SKIP)
    assert _rejected(r, SKIP) == "SkipLimitReached" and len(r.cards) == 53
    r.act(CASH_OUT)
    assert r.payout() == 10000  # cashing out before any win returns the wager
    # Higher on the ace would pay 10670.
    r = HiLoRound(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, 10669)
    assert _rejected(r, HIGHER) == "PayoutCapExceeded"
    r = HiLoRound(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, 10670)
    r.act(HIGHER)
    assert r.multiplier == 106708333

    # Section 10.1: JSON text rules.
    assert load_json('{"a": 0, "b": [18446744073709551615]}') == {"a": 0, "b": [U64 - 1]}
    for bad in ('{"a": 1, "a": 1}', "-0", "-1", "1e4", "1.0", "NaN", "-Infinity", "{", ""):
        try:
            load_json(bad)
        except ParseError:
            pass
        else:
            raise AssertionError("load_json accepted %r" % (bad,))
    assert _amount(U64 - 1, "x") == U64 - 1 and _integer(U16 - 1, "x", U16) == U16 - 1
    for value, limit in ((U64, U64), (U16, U16), (-1, U64), (True, U64), (1.0, U64)):
        try:
            _integer(value, "x", limit)
        except ParseError:
            pass
        else:
            raise AssertionError("_integer accepted %r" % (value,))

    # Section 3.
    for good in ("a", "-", "_", "Z9", "x" * 64, "player-seed"):
        assert is_valid_client_seed(good), good
    for bad in ("", "x" * 65, "a:b", "a b", "pläyer", "abc\n", "a.b", "a+b", "a/b", None, 1):
        assert not is_valid_client_seed(bad), bad


# ---------------------------------------------------------------------------
# Vector construction
# ---------------------------------------------------------------------------


def derived_seed(i):
    return hashlib.sha256(("honoroll/vector-seed/" + str(i)).encode("ascii")).digest()


class SeedAllocator:
    """Hands out derived seeds in index order so each game gets a fresh seed."""

    def __init__(self, first_index):
        self._next = first_index

    def take(self, client_seed=None, side=None):
        """The next unused seed; if `side` is given, the next one giving `side`."""
        while True:
            seed = derived_seed(self._next)
            self._next += 1
            if side is None or coinflip_side(seed, client_seed) == side:
                return seed


def limits_obj(min_wager, max_wager, max_payout):
    return {"min_wager": min_wager, "max_wager": max_wager, "max_payout": max_payout}


STANDARD_LIMITS = (1, 1000000, 100000000)


def coinflip_record(server_seed, client_seed, wager, limits, pick):
    """A record exactly as an honest server would produce it."""
    side = coinflip_side(server_seed, client_seed)
    return {
        "spec": SPEC_VERSION,
        "bet": {
            "commitment": commitment(server_seed),
            "client_seed": client_seed,
            "wager": wager,
        },
        "limits": limits_obj(*limits),
        "pick": pick,
        "outcome": side,
        "payout": coinflip_payout(wager, side, pick),
        "server_seed": server_seed.hex(),
    }


def lax_coinflip_record(server_seed, client_seed, wager, limits, pick):
    """Like coinflip_record, but for a client seed that violates section 3.

    The side is derived as a lax implementation would (UTF-8 message, no
    validation), so that the record is internally consistent and a verifier
    that skips client-seed validation would accept it.
    """
    message = ("coinflip:" + client_seed + ":0:0").encode("utf-8")
    side = SIDES[hmac.new(server_seed, message, hashlib.sha256).digest()[0] % 2]
    return {
        "spec": SPEC_VERSION,
        "bet": {
            "commitment": commitment(server_seed),
            "client_seed": client_seed,
            "wager": wager,
        },
        "limits": limits_obj(*limits),
        "pick": pick,
        "outcome": side,
        "payout": coinflip_payout(wager, side, pick),
        "server_seed": server_seed.hex(),
    }


def tampered(base, **changes):
    """A copy of a record with top-level fields, or bet fields (bet_*), replaced."""
    record = copy.deepcopy(base)
    for key, value in changes.items():
        if key.startswith("bet_"):
            record["bet"][key[4:]] = value
        else:
            record[key] = value
    return record


def edit(text, old, new):
    """`text` with its only occurrence of `old` replaced."""
    assert text.count(old) == 1, old
    return text.replace(old, new)


def roundtrip(value):
    """What a consumer of the emitted JSON will see."""
    return json.loads(json.dumps(value))


def valid_case(name, record):
    record = roundtrip(record)
    sent_bet = copy.deepcopy(record["bet"])
    sent_pick = record["pick"]
    # The sent bet is a well-formed bet, and the record verifies against it.
    assert parse_bet(sent_bet, "sent_bet") == sent_bet
    try:
        verify_coinflip_text(json.dumps(record), json.dumps(sent_bet), json.dumps(sent_pick))
    except VerifyError as e:
        raise AssertionError("valid vector %r failed: %s" % (name, e))
    return {"name": name, "sent_bet": sent_bet, "sent_pick": sent_pick, "record": record}


def invalid_case(name, record, error, sent_bet=None, sent_pick=None):
    record = roundtrip(record)
    sent_bet = copy.deepcopy(record["bet"]) if sent_bet is None else roundtrip(sent_bet)
    sent_pick = record["pick"] if sent_pick is None else sent_pick
    if error != "Parse":
        # Only the record is tampered with: the record parses, and the sent
        # bet and pick are themselves well-formed.
        parse_coinflip_record(record)
        assert parse_bet(sent_bet, "sent_bet") == sent_bet
        assert sent_pick in SIDES
    try:
        verify_coinflip_text(json.dumps(record), json.dumps(sent_bet), json.dumps(sent_pick))
    except VerifyError as e:
        if e.name != error:
            raise AssertionError(
                "invalid vector %r: expected %s, got %s" % (name, error, e)
            )
    else:
        raise AssertionError("invalid vector %r unexpectedly verified" % (name,))
    return {
        "name": name,
        "sent_bet": sent_bet,
        "sent_pick": sent_pick,
        "record": record,
        "error": error,
    }


def build_commitments():
    seeds = [EXAMPLE_SEED, ZERO_SEED, derived_seed(1), derived_seed(2), derived_seed(3)]
    return [{"server_seed": s.hex(), "commitment": commitment(s)} for s in seeds]


def build_hmac_blocks():
    cases = [
        (EXAMPLE_SEED, COINFLIP, EXAMPLE_CLIENT_SEED, 0, 0),
        (EXAMPLE_SEED, COINFLIP, EXAMPLE_CLIENT_SEED, 0, 1),
        (derived_seed(1), COINFLIP, "a", 0, 2),
        (
            derived_seed(2),
            COINFLIP,
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-",
            1,
            10,
        ),
        (EXAMPLE_SEED, HILO, EXAMPLE_CLIENT_SEED, 0, 0),
        (EXAMPLE_SEED, HILO, EXAMPLE_CLIENT_SEED, 2, 0),
    ]
    out = []
    for seed, game, client_seed, step, counter in cases:
        out.append(
            {
                "server_seed": seed.hex(),
                "game": game,
                "client_seed": client_seed,
                "step": step,
                "counter": counter,
                "message": hmac_message(game, client_seed, step, counter),
                "block": block(seed, game, client_seed, step, counter).hex(),
            }
        )
    assert out[0]["message"] == "coinflip:player-seed:0:0"
    assert out[0]["block"] == (
        "18df8b3cedd1bd8b67597e0c1f32f86ebd6602cf446f34bfce7dd76371a6079a"
    )
    return out


ALPHABET_64 = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-"
assert len(ALPHABET_64) == 64


def build_coinflip_valid():
    seeds = SeedAllocator(10)
    cases = []

    def win(name, client_seed, wager, limits, expected_payout):
        seed = seeds.take()
        side = coinflip_side(seed, client_seed)
        record = coinflip_record(seed, client_seed, wager, limits, side)
        assert record["payout"] == expected_payout, (name, record["payout"])
        cases.append(valid_case(name, record))

    # Vector #1, exactly the example of section 10.2.
    v1 = coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, HEADS)
    expected = json.loads(SPEC_EXAMPLE_RECORD)
    assert v1 == expected
    assert list(v1) == list(expected)
    assert list(v1["bet"]) == list(expected["bet"])
    assert list(v1["limits"]) == list(expected["limits"])
    cases.append(valid_case("spec-example-heads-win", v1))

    # Same game, pick tails: a loss.
    loss = coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, TAILS)
    assert loss["outcome"] == HEADS and loss["payout"] == 0
    cases.append(valid_case("spec-example-tails-loss", loss))

    # Outcome tails, picked tails: a win.
    cs = "tails-win"
    rec = coinflip_record(seeds.take(cs, TAILS), cs, 10000, STANDARD_LIMITS, TAILS)
    assert rec["outcome"] == TAILS and rec["payout"] == 19800
    cases.append(valid_case("tails-outcome-tails-win", rec))

    # Outcome tails, picked heads: a loss.
    cs = "tails-loss"
    rec = coinflip_record(seeds.take(cs, TAILS), cs, 10000, STANDARD_LIMITS, HEADS)
    assert rec["outcome"] == TAILS and rec["payout"] == 0
    cases.append(valid_case("tails-outcome-heads-loss", rec))

    # Small wagers: floor(w * 99 / 50).
    win("wager-1-win", "wager-1", 1, STANDARD_LIMITS, 1)
    win("wager-2-win", "wager-2", 2, STANDARD_LIMITS, 3)
    win("wager-25-win", "wager-25", 25, STANDARD_LIMITS, 49)
    win("wager-101-win", "wager-101", 101, STANDARD_LIMITS, 199)

    # Win payout exactly at the cap, wager exactly at max_wager.
    # 777 * 99 / 50 = 1538.46, floored to 1538 (a non-integer product).
    assert coinflip_win_payout(777) == 1538
    win("payout-cap-boundary-win", "cap-boundary", 777, (1, 777, 1538), 1538)

    # min_wager == max_wager == wager and win payout == max_payout.
    win("wager-equals-min-and-max-win", "min-max-equal", 250, (250, 250, 495), 495)

    # Largest wager allowed by the standard limits.
    win("max-wager-win", "max-wager", 1000000, STANDARD_LIMITS, 1980000)

    # Client seed length boundaries, using '-' and '_'.
    win("client-seed-1-char", "-", 500, STANDARD_LIMITS, 990)
    win("client-seed-64-chars", ALPHABET_64, 500, STANDARD_LIMITS, 990)

    return cases


def build_coinflip_invalid():
    cases = []
    v1 = coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, HEADS)
    v1_loss = coinflip_record(
        EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, TAILS
    )

    # --- Commitment -------------------------------------------------------
    # Flip the first bit (in byte/bit order) whose flip also changes the derived
    # side, so a verifier that checks the outcome before the commitment would
    # report the wrong error.
    flipped = None
    for byte_index in range(32):
        for bit in range(8):
            candidate = bytearray(EXAMPLE_SEED)
            candidate[byte_index] ^= 1 << bit
            candidate = bytes(candidate)
            if coinflip_side(candidate, EXAMPLE_CLIENT_SEED) != v1["outcome"]:
                flipped = candidate
                break
        if flipped is not None:
            break
    assert flipped is not None
    cases.append(
        invalid_case(
            "server-seed-bit-flip",
            tampered(v1, server_seed=flipped.hex()),
            "CommitmentMismatch",
        )
    )
    cases.append(
        invalid_case(
            "commitment-of-other-seed",
            tampered(v1, bet_commitment=commitment(ZERO_SEED)),
            "CommitmentMismatch",
        )
    )

    # --- Outcome / payout ---------------------------------------------------
    cases.append(
        invalid_case("outcome-flipped", tampered(v1, outcome=TAILS), "OutcomeMismatch")
    )
    cases.append(
        invalid_case("payout-plus-one-on-win", tampered(v1, payout=19801), "PayoutMismatch")
    )
    cases.append(
        invalid_case("payout-minus-one-on-win", tampered(v1, payout=19799), "PayoutMismatch")
    )
    cases.append(
        invalid_case("payout-on-loss", tampered(v1_loss, payout=19800), "PayoutMismatch")
    )

    # --- Spec version -------------------------------------------------------
    cases.append(invalid_case("spec-2", tampered(v1, spec=2), "UnsupportedSpec"))
    cases.append(invalid_case("spec-0", tampered(v1, spec=0), "UnsupportedSpec"))

    # --- Sent bet / pick differ from the record ----------------------------
    sent = copy.deepcopy(v1["bet"])
    sent["wager"] = 10001
    cases.append(invalid_case("sent-wager-differs", v1, "BetMismatch", sent_bet=sent))
    sent = copy.deepcopy(v1["bet"])
    sent["client_seed"] = "Player-seed"
    cases.append(invalid_case("sent-client-seed-differs", v1, "BetMismatch", sent_bet=sent))
    sent = copy.deepcopy(v1["bet"])
    c = sent["commitment"]
    sent["commitment"] = c[:-1] + ("c" if c[-1] != "c" else "d")
    cases.append(invalid_case("sent-commitment-differs", v1, "BetMismatch", sent_bet=sent))
    cases.append(invalid_case("sent-pick-differs", v1, "PickMismatch", sent_pick=TAILS))

    # --- Bet validation against record.limits (records otherwise honest) ---
    cases.append(
        invalid_case(
            "wager-below-min",
            coinflip_record(
                EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, (20000, 1000000, 100000000), HEADS
            ),
            "InvalidBet:WagerBelowMin",
        )
    )
    cases.append(
        invalid_case(
            "wager-zero",
            coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 0, STANDARD_LIMITS, HEADS),
            "InvalidBet:WagerBelowMin",
        )
    )
    cases.append(
        invalid_case(
            "wager-above-max",
            coinflip_record(
                EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, (1, 5000, 100000000), HEADS
            ),
            "InvalidBet:WagerAboveMax",
        )
    )
    cases.append(
        invalid_case(
            "payout-cap-exceeded-by-one",
            coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, (1, 10000, 19799), HEADS),
            "InvalidBet:PayoutCapExceeded",
        )
    )
    # The cap applies to the maximum possible payout, even when the game lost.
    cases.append(
        invalid_case(
            "payout-cap-exceeded-on-loss",
            coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, (1, 10000, 19799), TAILS),
            "InvalidBet:PayoutCapExceeded",
        )
    )
    # 777 * 99 / 50 = 1538.46: a cap of 1538 is enough (boundary win vector),
    # 1537 is not.
    cases.append(
        invalid_case(
            "payout-cap-exceeded-fractional",
            coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 777, (1, 777, 1537), HEADS),
            "InvalidBet:PayoutCapExceeded",
        )
    )

    # --- Parse: limits invariant -------------------------------------------
    cases.append(
        invalid_case(
            "limits-min-wager-zero",
            coinflip_record(
                EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, (0, 1000000, 100000000), HEADS
            ),
            "Parse",
        )
    )
    cases.append(
        invalid_case(
            "limits-min-wager-above-max-wager",
            coinflip_record(
                EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, (20000, 10000, 100000000), HEADS
            ),
            "Parse",
        )
    )
    # A verifier that skips the invariant would accept this record.
    cases.append(
        invalid_case(
            "limits-max-wager-above-max-payout",
            coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, (1, 20000, 19800), HEADS),
            "Parse",
        )
    )

    # --- Parse: client seed (records otherwise self-consistent) ------------
    for name, client_seed in (
        ("client-seed-colon", "player:seed"),
        ("client-seed-empty", ""),
        ("client-seed-65-chars", ALPHABET_64 + "x"),
        ("client-seed-non-ascii", "pläyer-seed"),
        ("client-seed-trailing-newline", "player-seed\n"),
    ):
        assert not is_valid_client_seed(client_seed)
        cases.append(
            invalid_case(
                name,
                lax_coinflip_record(
                    EXAMPLE_SEED, client_seed, 10000, STANDARD_LIMITS, HEADS
                ),
                "Parse",
            )
        )

    # --- Parse: hex fields ---------------------------------------------------
    seed_hex = v1["server_seed"]
    cases.append(
        invalid_case("server-seed-63-hex", tampered(v1, server_seed=seed_hex[:-1]), "Parse")
    )
    cases.append(
        invalid_case(
            "server-seed-uppercase-hex", tampered(v1, server_seed=seed_hex.upper()), "Parse"
        )
    )
    cases.append(
        invalid_case(
            "server-seed-non-hex", tampered(v1, server_seed="g" + seed_hex[1:]), "Parse"
        )
    )
    cases.append(
        invalid_case(
            "commitment-uppercase-hex",
            tampered(v1, bet_commitment=v1["bet"]["commitment"].upper()),
            "Parse",
        )
    )

    # --- Parse: amounts ------------------------------------------------------
    cases.append(invalid_case("wager-negative", tampered(v1, bet_wager=-1), "Parse"))
    cases.append(invalid_case("wager-fractional", tampered(v1, bet_wager=10000.5), "Parse"))
    cases.append(invalid_case("payout-negative", tampered(v1_loss, payout=-1), "Parse"))

    # --- Parse: sides --------------------------------------------------------
    cases.append(invalid_case("pick-capitalized", tampered(v1, pick="Heads"), "Parse"))

    # --- Order of the checks (section 10.3) ---------------------------------
    # One fault per check, in spec order. Each acts on (record, sent bet,
    # sent pick) and, alone, fails exactly its own check. With two faults the
    # earlier check must be reported. Any implementation that runs the seven
    # checks in another order inverts at least one pair of consecutive checks,
    # so the six consecutive pairs catch every reordering.
    def other_side(side):
        return TAILS if side == HEADS else HEADS

    faults = [
        ("spec", "UnsupportedSpec", lambda r, b, p: (tampered(r, spec=2), b, p)),
        ("bet", "BetMismatch", lambda r, b, p: (r, dict(b, wager=b["wager"] + 1), p)),
        ("pick", "PickMismatch", lambda r, b, p: (r, b, other_side(p))),
        (
            "commitment",
            "CommitmentMismatch",
            lambda r, b, p: (tampered(r, server_seed=flipped.hex()), b, p),
        ),
        (
            "invalid-bet",
            "InvalidBet:WagerBelowMin",
            lambda r, b, p: (
                tampered(r, limits=limits_obj(r["bet"]["wager"] + 1, 1000000, 100000000)),
                b,
                p,
            ),
        ),
        (
            "outcome",
            "OutcomeMismatch",
            lambda r, b, p: (tampered(r, outcome=other_side(r["outcome"])), b, p),
        ),
        ("payout", "PayoutMismatch", lambda r, b, p: (tampered(r, payout=r["payout"] + 1), b, p)),
    ]

    def with_faults(*chosen):
        state = (copy.deepcopy(v1), copy.deepcopy(v1["bet"]), v1["pick"])
        for _, _, apply in chosen:
            state = apply(*state)
        return state

    def first_error(record, sent_bet, sent_pick):
        try:
            verify_coinflip(roundtrip(record), roundtrip(sent_bet), sent_pick)
        except VerifyError as e:
            return e.name
        raise AssertionError("faulty record verified")

    # Each fault alone fails its own check.
    for fault in faults:
        assert first_error(*with_faults(fault)) == fault[1], fault[0]

    for earlier, later in zip(faults, faults[1:]):
        record, sent_bet, sent_pick = with_faults(earlier, later)
        cases.append(
            invalid_case(
                "order-%s-before-%s" % (earlier[0], later[0]),
                record,
                earlier[1],
                sent_bet=sent_bet,
                sent_pick=sent_pick,
            )
        )
    record, sent_bet, sent_pick = with_faults(*faults)
    cases.append(
        invalid_case(
            "order-all-faults", record, "UnsupportedSpec", sent_bet=sent_bet, sent_pick=sent_pick
        )
    )

    names = [c["name"] for c in cases]
    assert len(names) == len(set(names)), "duplicate invalid vector names"
    return cases


def build_coinflip_invalid_json():
    win = coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, HEADS)
    loss = coinflip_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, TAILS)
    win_text, loss_text = json.dumps(win), json.dumps(loss)
    # Both are valid records as text.
    verify_coinflip_text(win_text, json.dumps(win["bet"]), json.dumps(HEADS))
    verify_coinflip_text(loss_text, json.dumps(loss["bet"]), json.dumps(TAILS))

    cases = [
        # The field values in order: what serde reads as a struct.
        ("record-not-object", json.dumps(list(win.values()))),
        ("bet-not-object", edit(win_text, json.dumps(win["bet"]), json.dumps(list(win["bet"].values())))),
        (
            "limits-not-object",
            edit(win_text, json.dumps(win["limits"]), json.dumps(list(win["limits"].values()))),
        ),
        ("pick-not-string", edit(win_text, '"pick": "heads"', '"pick": {"heads": null}')),
        # A loss with two payouts: a parser keeping the first would pay 19800.
        ("payout-repeated", edit(loss_text, '"payout": 0', '"payout": 19800, "payout": 0')),
        ("wager-repeated", edit(win_text, '"wager": 10000', '"wager": 10000, "wager": 10000')),
        ("payout-minus-zero", edit(loss_text, '"payout": 0', '"payout": -0')),
        ("wager-exponent", edit(win_text, '"wager": 10000', '"wager": 1e4')),
        ("wager-fraction", edit(win_text, '"wager": 10000', '"wager": 10000.0')),
        (
            "max-payout-2-64",
            edit(win_text, '"max_payout": 100000000', '"max_payout": 18446744073709551616'),
        ),
        ("spec-2-16", edit(win_text, '"spec": 1', '"spec": 65536')),
        ("spec-negative", edit(win_text, '"spec": 1', '"spec": -1')),
        ("spec-string", edit(win_text, '"spec": 1', '"spec": "1"')),
    ]
    out = []
    for name, text in cases:
        try:
            parse_coinflip_record(load_json(text))
        except ParseError:
            pass
        else:
            raise AssertionError("invalid_json vector %r parsed" % (name,))
        out.append({"name": name, "json": text, "error": "Parse"})
    names = [c["name"] for c in out]
    assert len(names) == len(set(names)), "duplicate invalid_json vector names"
    return out


# ---------------------------------------------------------------------------
# HiLo vectors
# ---------------------------------------------------------------------------

TRANSCRIPT_A = (HIGHER, LOWER, SKIP, LOWER, CASH_OUT)  # section 9.4
HILO_SEEDS_FROM = 1000  # derived seeds for HiLo start here


def hilo_record(server_seed, client_seed, wager, limits, actions):
    """A finished round exactly as an honest server would record it."""
    hilo_round = HiLoRound(server_seed, client_seed, wager, limits[2])
    for action in actions:
        hilo_round.act(action)
    assert hilo_round.status != OPEN, "an honest record is of a finished round"
    return {
        "spec": SPEC_VERSION,
        "bet": {
            "commitment": commitment(server_seed),
            "client_seed": client_seed,
            "wager": wager,
        },
        "limits": limits_obj(*limits),
        "cards": list(hilo_round.cards),
        "actions": list(actions),
        "payout": hilo_round.payout(),
        "server_seed": server_seed.hex(),
    }


def likelier(hilo_round):
    """The prediction with more winning ranks (higher on a seven)."""
    rank = card_rank(hilo_round.cards[-1])
    return HIGHER if winning_ranks(rank, HIGHER) >= winning_ranks(rank, LOWER) else LOWER


def play_likelier(server_seed, client_seed, wager, limits, wins, skips=0):
    """Skips `skips` times, then predicts the likelier side until it has won
    `wins` times (and cashes out) or loses. Returns the actions and the round."""
    hilo_round = HiLoRound(server_seed, client_seed, wager, limits[2])
    actions = []
    while hilo_round.status == OPEN:
        if hilo_round.skips < skips:
            action = SKIP
        elif hilo_round.wins == wins:
            action = CASH_OUT
        else:
            action = likelier(hilo_round)
        hilo_round.act(action)
        actions.append(action)
    return actions, hilo_round


def first_derived_seed(predicate):
    """The first HiLo derived seed for which predicate(seed) holds."""
    for i in range(HILO_SEEDS_FROM, HILO_SEEDS_FROM + 100000):
        seed = derived_seed(i)
        if predicate(seed):
            return seed
    raise AssertionError("no derived seed found")


def hilo_valid_case(name, record):
    record = roundtrip(record)
    sent_bet = copy.deepcopy(record["bet"])
    sent_actions = list(record["actions"])
    assert parse_bet(sent_bet, "sent_bet") == sent_bet
    try:
        verify_hilo_text(json.dumps(record), json.dumps(sent_bet), json.dumps(sent_actions))
    except VerifyError as e:
        raise AssertionError("valid vector %r failed: %s" % (name, e))
    return {"name": name, "sent_bet": sent_bet, "sent_actions": sent_actions, "record": record}


def hilo_invalid_case(name, record, error, sent_bet=None, sent_actions=None):
    record = roundtrip(record)
    sent_bet = copy.deepcopy(record["bet"]) if sent_bet is None else roundtrip(sent_bet)
    sent_actions = list(record["actions"]) if sent_actions is None else list(sent_actions)
    if error != "Parse":
        # The record parses, and what the player sent is well-formed.
        parse_hilo_record(record)
        assert parse_bet(sent_bet, "sent_bet") == sent_bet
        assert parse_actions(sent_actions, "sent_actions") == sent_actions
    try:
        verify_hilo_text(json.dumps(record), json.dumps(sent_bet), json.dumps(sent_actions))
    except VerifyError as e:
        if e.name != error:
            raise AssertionError("invalid vector %r: expected %s, got %s" % (name, error, e))
    else:
        raise AssertionError("invalid vector %r unexpectedly verified" % (name,))
    return {
        "name": name,
        "sent_bet": sent_bet,
        "sent_actions": sent_actions,
        "record": record,
        "error": error,
    }


def build_hilo_cards():
    cases = [(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, k) for k in range(16)]

    # Streams whose first two and first three bytes are rejected (>= 208).
    def leading_rejections(n):
        def predicate(seed):
            first = block(seed, HILO, "rejections", 0, 0)
            return all(b >= 208 for b in first[:n]) and first[n] < 208

        return predicate

    for n in (2, 3):
        cases.append((first_derived_seed(leading_rejections(n)), "rejections", 0))
    cases.append((derived_seed(4), ALPHABET_64, U32 - 1))  # the largest step
    cases.append((ZERO_SEED, "a", 1000))
    return [
        {
            "server_seed": seed.hex(),
            "client_seed": client_seed,
            "step": step,
            "card": hilo_card(seed, client_seed, step),
        }
        for seed, client_seed, step in cases
    ]


def cap_round():
    """A winning round of 10000 cut at its first win paying P > 21342, then
    cashed out. Returns the seed, the actions, the index of that win and P.

    With max_payout = P the round is legal; with P - 1 that prediction is
    rejected. Both caps pass the start check, which needs 21341."""
    seed = first_derived_seed(
        lambda seed: play_likelier(seed, "cap", 10000, STANDARD_LIMITS, 12)[1].status
        == CASHED_OUT
    )
    actions, _ = play_likelier(seed, "cap", 10000, STANDARD_LIMITS, 12)
    hilo_round = HiLoRound(seed, "cap", 10000, STANDARD_LIMITS[2])
    for index, action in enumerate(actions):
        hilo_round.act(action)
        payout = payout_at(10000, hilo_round.multiplier)
        if action in (HIGHER, LOWER) and payout > 21342:
            return seed, list(actions[: index + 1]) + [CASH_OUT], index, payout
    raise AssertionError("no win reached the cap")


def build_hilo_valid():
    cases = []

    # The example of section 10.4, exactly.
    a = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, TRANSCRIPT_A)
    expected = json.loads(SPEC_HILO_EXAMPLE_RECORD)
    assert a == expected and list(a) == list(expected)
    assert list(a["bet"]) == list(expected["bet"])
    assert list(a["limits"]) == list(expected["limits"])
    cases.append(hilo_valid_case("spec-example-cash-out", a))

    # Lower on the queen draws another queen: a tie loses.
    tie = hilo_record(
        EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, (HIGHER, LOWER, LOWER)
    )
    assert tie["cards"] == ["AD", "KD", "QH", "QH"] and tie["payout"] == 0
    cases.append(hilo_valid_case("lower-tie-loses", tie))

    # Higher on 8C, card 10, draws another 8C: a tie on higher loses too.
    rec = hilo_record(
        EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, (SKIP,) * 10 + (HIGHER,)
    )
    assert rec["cards"][-2:] == ["8C", "8C"] and rec["payout"] == 0
    cases.append(hilo_valid_case("higher-tie-loses", rec))

    # Cashing out before any win returns the wager.
    rec = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, (CASH_OUT,))
    assert rec["payout"] == 10000 and rec["cards"] == ["AD"]
    cases.append(hilo_valid_case("cash-out-at-start", rec))
    rec = hilo_record(
        EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, (SKIP, SKIP, SKIP, CASH_OUT)
    )
    assert rec["payout"] == 10000 and len(rec["cards"]) == 4
    cases.append(hilo_valid_case("skips-then-cash-out", rec))

    # The skip limit, then a prediction.
    rec = hilo_record(
        EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, (SKIP,) * 52 + (CASH_OUT,)
    )
    assert len(rec["cards"]) == 53 and rec["payout"] == 10000
    cases.append(hilo_valid_case("fifty-two-skips", rec))
    actions, _ = play_likelier(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, 1, 52)
    rec = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, actions)
    assert rec["actions"][:52] == [SKIP] * 52 and rec["actions"][52] in (HIGHER, LOWER)
    cases.append(hilo_valid_case("predict-after-fifty-two-skips", rec))

    # The likelier prediction loses at once.
    seed = first_derived_seed(
        lambda seed: play_likelier(seed, "first-loss", 10000, STANDARD_LIMITS, 1)[1].status
        == LOST
    )
    actions, _ = play_likelier(seed, "first-loss", 10000, STANDARD_LIMITS, 1)
    rec = hilo_record(seed, "first-loss", 10000, STANDARD_LIMITS, actions)
    assert len(actions) == 1 and rec["payout"] == 0
    cases.append(hilo_valid_case("first-prediction-loses", rec))

    # Ten wins in a row, then a cash-out.
    seed = first_derived_seed(
        lambda seed: play_likelier(seed, "streak", 10000, STANDARD_LIMITS, 10)[1].status
        == CASHED_OUT
    )
    actions, _ = play_likelier(seed, "streak", 10000, STANDARD_LIMITS, 10)
    rec = hilo_record(seed, "streak", 10000, STANDARD_LIMITS, actions)
    assert actions.count(CASH_OUT) == 1 and len(actions) == 11
    cases.append(hilo_valid_case("ten-wins-then-cash-out", rec))

    # A prediction whose payout is exactly max_payout is allowed.
    seed, actions, _, cap = cap_round()
    rec = hilo_record(seed, "cap", 10000, (1, 10000, cap), actions)
    assert rec["payout"] == cap
    cases.append(hilo_valid_case("prediction-payout-equals-cap", rec))

    # The start check exactly at its boundary: 10000 x 2.13416666 = 21341.
    assert payout_at(10000, HILO_CAP_MULTIPLIER) == 21341
    rec = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, (1, 10000, 21341), TRANSCRIPT_A)
    cases.append(hilo_valid_case("start-cap-boundary", rec))

    # Wager extremes: floor(1 x 1.3255117) = 1, floor(1000000 x 1.3255117).
    rec = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 1, STANDARD_LIMITS, TRANSCRIPT_A)
    assert rec["payout"] == 1
    cases.append(hilo_valid_case("wager-1-cash-out", rec))
    rec = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 1000000, STANDARD_LIMITS, TRANSCRIPT_A)
    assert rec["payout"] == 1325511
    cases.append(hilo_valid_case("max-wager-cash-out", rec))

    # The longest client seed.
    seed = derived_seed(HILO_SEEDS_FROM)
    actions, _ = play_likelier(seed, ALPHABET_64, 500, STANDARD_LIMITS, 2)
    cases.append(
        hilo_valid_case(
            "client-seed-64-chars", hilo_record(seed, ALPHABET_64, 500, STANDARD_LIMITS, actions)
        )
    )

    names = [c["name"] for c in cases]
    assert len(names) == len(set(names)), "duplicate valid vector names"
    return cases


def build_hilo_invalid():
    cases = []
    a = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, TRANSCRIPT_A)
    tie = hilo_record(
        EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, (HIGHER, LOWER, LOWER)
    )

    def with_actions(base, actions, **changes):
        """The record and sent actions both changed to `actions`."""
        return tampered(base, actions=list(actions), **changes), list(actions)

    def illegal(base, actions, max_payout=None):
        """`actions` in the record and sent, with the cards the round draws
        before rejecting one, so that the illegal action is the only fault."""
        limits = base["limits"] if max_payout is None else limits_obj(
            base["limits"]["min_wager"], base["limits"]["max_wager"], max_payout
        )
        hilo_round = HiLoRound(
            bytes.fromhex(base["server_seed"]),
            base["bet"]["client_seed"],
            base["bet"]["wager"],
            limits["max_payout"],
        )
        for action in actions:
            try:
                hilo_round.act(action)
            except ActionRejected:
                break
        else:
            raise AssertionError("no action was rejected")
        return with_actions(base, actions, limits=limits, cards=list(hilo_round.cards))

    # --- Commitment ---------------------------------------------------------
    # The first bit flip that changes card 0, so a verifier that replays
    # before checking the commitment would report another error.
    flipped = None
    for byte_index in range(32):
        for bit in range(8):
            candidate = bytearray(EXAMPLE_SEED)
            candidate[byte_index] ^= 1 << bit
            if hilo_card(bytes(candidate), EXAMPLE_CLIENT_SEED, 0) != a["cards"][0]:
                flipped = bytes(candidate)
                break
        if flipped is not None:
            break
    assert flipped is not None
    cases.append(
        hilo_invalid_case(
            "server-seed-bit-flip", tampered(a, server_seed=flipped.hex()), "CommitmentMismatch"
        )
    )
    cases.append(
        hilo_invalid_case(
            "commitment-of-other-seed",
            tampered(a, bet_commitment=commitment(ZERO_SEED)),
            "CommitmentMismatch",
        )
    )

    # --- Cards ----------------------------------------------------------------
    for name, cards in (
        ("initial-card-changed", ["2D"] + a["cards"][1:]),
        ("card-rank-changed", a["cards"][:1] + ["QD"] + a["cards"][2:]),
        ("card-suit-changed", a["cards"][:1] + ["KS"] + a["cards"][2:]),
        ("card-missing", a["cards"][:-1]),
        ("card-extra", a["cards"] + ["2C"]),
        ("cards-empty", []),
    ):
        cases.append(hilo_invalid_case(name, tampered(a, cards=cards), "CardMismatch"))

    # --- Payout ---------------------------------------------------------------
    cases.append(hilo_invalid_case("payout-plus-one", tampered(a, payout=13256), "PayoutMismatch"))
    cases.append(hilo_invalid_case("payout-minus-one", tampered(a, payout=13254), "PayoutMismatch"))
    cases.append(
        hilo_invalid_case("payout-on-lost-round", tampered(tie, payout=10000), "PayoutMismatch")
    )

    # --- Illegal actions (the player sent them too) --------------------------
    # The round of the valid vector prediction-payout-equals-cap, whose
    # prediction at `index` pays the cap exactly, with a cap one unit lower.
    seed, actions, index, cap = cap_round()
    honest = hilo_record(seed, "cap", 10000, (1, 10000, cap), actions)
    for name, base, actions, max_payout, error in (
        ("action-after-cash-out", a, TRANSCRIPT_A + (SKIP,), None, "5:RoundOver"),
        ("action-after-loss", tie, (HIGHER, LOWER, LOWER, CASH_OUT), None, "3:RoundOver"),
        ("lower-on-ace", a, (LOWER, CASH_OUT), None, "0:ImpossiblePrediction"),
        ("higher-on-king", a, (HIGHER, HIGHER, CASH_OUT), None, "1:ImpossiblePrediction"),
        ("fifty-three-skips", a, (SKIP,) * 53 + (CASH_OUT,), None, "52:SkipLimitReached"),
        (
            "prediction-over-cap",
            honest,
            actions,
            cap - 1,
            "%d:PayoutCapExceeded" % index,
        ),
    ):
        record, sent = illegal(base, actions, max_payout)
        cases.append(
            hilo_invalid_case(name, record, "IllegalAction:" + error, sent_actions=sent)
        )

    # --- Unfinished rounds --------------------------------------------------
    record, sent = with_actions(a, TRANSCRIPT_A[:-1], payout=0)
    cases.append(hilo_invalid_case("no-cash-out", record, "NotFinished", sent_actions=sent))
    record, sent = with_actions(a, (), cards=["AD"], payout=0)
    cases.append(hilo_invalid_case("no-actions", record, "NotFinished", sent_actions=sent))

    # --- Spec version -------------------------------------------------------
    cases.append(hilo_invalid_case("spec-2", tampered(a, spec=2), "UnsupportedSpec"))
    cases.append(hilo_invalid_case("spec-0", tampered(a, spec=0), "UnsupportedSpec"))

    # --- Sent bet / actions differ from the record -------------------------
    sent_bet = copy.deepcopy(a["bet"])
    sent_bet["wager"] = 10001
    cases.append(hilo_invalid_case("sent-wager-differs", a, "BetMismatch", sent_bet=sent_bet))
    sent = list(TRANSCRIPT_A)
    sent[3] = HIGHER
    cases.append(hilo_invalid_case("sent-action-differs", a, "ActionMismatch", sent_actions=sent))
    cases.append(
        hilo_invalid_case(
            "sent-actions-shorter", a, "ActionMismatch", sent_actions=TRANSCRIPT_A[:-1]
        )
    )

    # --- Bet validation against record.limits -------------------------------
    for name, limits, error in (
        ("wager-below-min", (20000, 1000000, 100000000), "InvalidBet:WagerBelowMin"),
        ("wager-above-max", (1, 5000, 100000000), "InvalidBet:WagerAboveMax"),
        ("start-cap-exceeded-by-one", (1, 10000, 21340), "InvalidBet:PayoutCapExceeded"),
    ):
        record = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, limits, TRANSCRIPT_A)
        cases.append(hilo_invalid_case(name, record, error))

    # --- Parse: cards and actions --------------------------------------------
    for name, field, index, value in (
        ("card-lowercase", "cards", 0, "ad"),
        ("card-ten-as-digits", "cards", 0, "10D"),
        ("card-unknown-suit", "cards", 0, "AX"),
        ("card-with-space", "cards", 0, "A D"),
        ("action-capitalized", "actions", 0, "Higher"),
        ("action-unknown", "actions", 0, "double"),
        ("action-cashout", "actions", 4, "cashout"),
    ):
        values = list(a[field])
        values[index] = value
        cases.append(hilo_invalid_case(name, tampered(a, **{field: values}), "Parse"))

    # --- Order of the checks (section 10.5) ---------------------------------
    # As for Coinflip: one fault per check, in spec order, each failing only
    # its own check; with two faults the earlier check must be reported.
    def drop_cash_out(actions):
        return [x for x in actions if x != CASH_OUT]

    faults = [
        ("spec", "UnsupportedSpec", lambda r, b, x: (tampered(r, spec=2), b, x)),
        ("bet", "BetMismatch", lambda r, b, x: (r, dict(b, wager=b["wager"] + 1), x)),
        ("actions", "ActionMismatch", lambda r, b, x: (r, b, x[:3] + [HIGHER] + x[4:])),
        (
            "commitment",
            "CommitmentMismatch",
            lambda r, b, x: (tampered(r, server_seed=flipped.hex()), b, x),
        ),
        (
            "invalid-bet",
            "InvalidBet:WagerBelowMin",
            lambda r, b, x: (
                tampered(r, limits=limits_obj(r["bet"]["wager"] + 1, 1000000, 100000000)),
                b,
                x,
            ),
        ),
        (
            "illegal-action",
            "IllegalAction:5:RoundOver",
            lambda r, b, x: (tampered(r, actions=r["actions"] + [SKIP]), b, x + [SKIP]),
        ),
        (
            "card",
            "CardMismatch",
            lambda r, b, x: (tampered(r, cards=r["cards"][:1] + ["QD"] + r["cards"][2:]), b, x),
        ),
        (
            "not-finished",
            "NotFinished",
            lambda r, b, x: (
                tampered(r, actions=drop_cash_out(r["actions"])),
                b,
                drop_cash_out(x),
            ),
        ),
        ("payout", "PayoutMismatch", lambda r, b, x: (tampered(r, payout=r["payout"] + 1), b, x)),
    ]

    def with_faults(*chosen):
        state = (copy.deepcopy(a), copy.deepcopy(a["bet"]), list(a["actions"]))
        for _, _, apply in chosen:
            state = apply(*state)
        return state

    def first_error(record, sent_bet, sent_actions):
        try:
            verify_hilo(roundtrip(record), roundtrip(sent_bet), list(sent_actions))
        except VerifyError as e:
            return e.name
        raise AssertionError("faulty record verified")

    for fault in faults:
        assert first_error(*with_faults(fault)) == fault[1], fault[0]
    for earlier, later in zip(faults, faults[1:]):
        record, sent_bet, sent_actions = with_faults(earlier, later)
        cases.append(
            hilo_invalid_case(
                "order-%s-before-%s" % (earlier[0], later[0]),
                record,
                earlier[1],
                sent_bet=sent_bet,
                sent_actions=sent_actions,
            )
        )
    record, sent_bet, sent_actions = with_faults(*faults)
    cases.append(
        hilo_invalid_case(
            "order-all-faults",
            record,
            "UnsupportedSpec",
            sent_bet=sent_bet,
            sent_actions=sent_actions,
        )
    )

    names = [c["name"] for c in cases]
    assert len(names) == len(set(names)), "duplicate invalid vector names"
    return cases


def build_hilo_invalid_json():
    a = hilo_record(EXAMPLE_SEED, EXAMPLE_CLIENT_SEED, 10000, STANDARD_LIMITS, TRANSCRIPT_A)
    text = json.dumps(a)
    verify_hilo_text(text, json.dumps(a["bet"]), json.dumps(a["actions"]))
    cases = [
        ("record-not-object", json.dumps(list(a.values()))),
        ("cards-not-array", edit(text, json.dumps(a["cards"]), json.dumps(" ".join(a["cards"])))),
        (
            "actions-not-array",
            edit(text, json.dumps(a["actions"]), json.dumps(" ".join(a["actions"]))),
        ),
        ("card-not-string", edit(text, '"AD"', "13")),
        ("card-object", edit(text, '"KD"', '{"rank": "K", "suit": "D"}')),
        ("action-not-string", edit(text, '"higher"', '{"higher": null}')),
        ("action-null", edit(text, '"skip"', "null")),
        # A parser keeping the first value would see other cards or actions.
        ("cards-repeated", edit(text, '"cards": ', '"cards": ["AD"], "cards": ')),
        ("actions-repeated", edit(text, '"actions": ', '"actions": ["cash_out"], "actions": ')),
    ]
    out = []
    for name, json_text in cases:
        try:
            parse_hilo_record(load_json(json_text))
        except ParseError:
            pass
        else:
            raise AssertionError("invalid_json vector %r parsed" % (name,))
        out.append({"name": name, "json": json_text, "error": "Parse"})
    names = [c["name"] for c in out]
    assert len(names) == len(set(names)), "duplicate invalid_json vector names"
    return out


def main():
    self_check()
    valid = build_coinflip_valid()
    invalid = build_coinflip_invalid()
    names = [c["name"] for c in valid]
    assert len(names) == len(set(names)), "duplicate valid vector names"
    vectors = {
        "spec": SPEC_VERSION,
        "generator": GENERATOR,
        "commitments": build_commitments(),
        "hmac_blocks": build_hmac_blocks(),
        "coinflip": {
            "valid": valid,
            "invalid": invalid,
            "invalid_json": build_coinflip_invalid_json(),
        },
        "hilo": {
            "cards": build_hilo_cards(),
            "valid": build_hilo_valid(),
            "invalid": build_hilo_invalid(),
            "invalid_json": build_hilo_invalid_json(),
        },
    }
    sys.stdout.write(json.dumps(vectors, indent=2) + "\n")


if __name__ == "__main__":
    main()
