"""Pure, dependency-free parser for user-exported No-Limit Hold'em cash hand histories.

Supported dialects: PokerStars and GGPoker (PokerStars-like) text exports, plus
tolerant handling of close variants (chips without currency, ``$``/``€``/``£``,
thousands separators, dead blinds, antes, straddles, run-it-twice, ...).

Public API:

* :func:`split_hands`            – split a file's text into one string per hand
* :func:`parse_hand`             – parse a single hand into a :class:`ParsedHand`
* :func:`parse_hand_histories`   – parse a whole file, collecting per-hand errors
* :func:`parse_amount`, :func:`normalize_card` – small reusable helpers

Anything that is not cash NLHE (tournaments, PLO, stud, ...) raises
:class:`HandHistoryParseError` for that hand only; it never crashes a batch.
"""

from __future__ import annotations

import re
from dataclasses import dataclass

__all__ = [
    "HandHistoryParseError",
    "HHSeat",
    "HHPost",
    "HHAction",
    "ParsedHand",
    "split_hands",
    "parse_hand",
    "parse_hand_histories",
    "parse_amount",
    "normalize_card",
]


class HandHistoryParseError(ValueError):
    """Raised when a single hand cannot be parsed or is not supported."""


# --------------------------------------------------------------------------- data


@dataclass
class HHSeat:
    seat_no: int
    name: str
    stack: float
    sitting_out: bool


@dataclass
class HHPost:
    player: str
    kind: str  # "sb" | "bb" | "ante" | "straddle" | "dead"
    amount: float


@dataclass
class HHAction:
    street: str  # "preflop" | "flop" | "turn" | "river"
    player: str
    action: str  # "fold" | "check" | "call" | "bet" | "raise"
    amount_to: float
    added: float
    all_in: bool


@dataclass
class ParsedHand:
    site: str
    hand_id: str
    started_at: str | None
    table_name: str
    max_seats: int | None
    currency: str | None
    small_blind: float
    big_blind: float
    ante: float
    straddle: float
    button_seat_no: int
    seats: list[HHSeat]
    hero: str | None
    hero_cards: list[str]
    posts: list[HHPost]
    actions: list[HHAction]
    board: list[str]
    shown_cards: dict[str, list[str]]
    collected: dict[str, float]
    uncalled_returned: dict[str, float]
    total_pot: float | None
    rake: float | None
    warnings: list[str]


# ------------------------------------------------------------------ small helpers

_CURRENCY_SYMBOLS = "$€£"
_CODE_TO_SYMBOL = {"USD": "$", "EUR": "€", "GBP": "£"}

# An amount token as printed by the sites: optional currency, digits with , or . separators.
_AMT = r"[$€£]?\s?(?:\d[\d.,]*|\.\d+)"

_SITE_PREFIX = {"pokerstars": "PS", "ggpoker": "GG", "unknown": "UNK"}
_BETTING_STREETS = ("preflop", "flop", "turn", "river")


def _r(value: float) -> float:
    """Round away binary float noise from sums of money amounts."""
    return round(value, 6)


def parse_amount(raw: str) -> float:
    """Parse ``$1,234.50`` / ``€0.25`` / ``1000`` / ``1.234,50`` into a float.

    Currency symbols and thousands separators are stripped *before* conversion; the
    raw string is never handed to ``float`` directly.
    """
    s = raw.strip()
    for sym in _CURRENCY_SYMBOLS:
        s = s.replace(sym, "")
    s = re.sub(r"\s+", "", s).rstrip(".,")
    if not s or not re.fullmatch(r"[\d.,]+", s) or not re.search(r"\d", s):
        raise HandHistoryParseError(f"invalid amount {raw!r}")
    last_dot, last_comma = s.rfind("."), s.rfind(",")
    if last_dot != -1 and last_comma != -1:
        # The right-most separator is the decimal one; the other is thousands.
        if last_dot > last_comma:
            s = s.replace(",", "")
        else:
            s = s.replace(".", "").replace(",", ".")
    elif last_comma != -1:
        if re.fullmatch(r"\d{1,3}(?:,\d{3})+", s):
            s = s.replace(",", "")
        elif s.count(",") == 1:
            s = s.replace(",", ".")  # decimal comma
        else:
            raise HandHistoryParseError(f"invalid amount {raw!r}")
    elif s.count(".") > 1:
        if re.fullmatch(r"\d{1,3}(?:\.\d{3})+", s):
            s = s.replace(".", "")
        else:
            raise HandHistoryParseError(f"invalid amount {raw!r}")
    try:
        return _r(float(s))
    except ValueError as exc:  # pragma: no cover - guarded by the checks above
        raise HandHistoryParseError(f"invalid amount {raw!r}") from exc


_CARD_RE = re.compile(r"^(10|[2-9TJQKAtjqka])([shdcSHDC♠♥♦♣])$")
_UNICODE_SUITS = {"♠": "s", "♥": "h", "♦": "d", "♣": "c"}


def normalize_card(token: str) -> str:
    """Normalize a card token to rank (``AKQJT98765432``) + lowercase suit (``shdc``)."""
    m = _CARD_RE.match(token.strip())
    if not m:
        raise HandHistoryParseError(f"invalid card {token!r}")
    rank, suit = m.group(1), m.group(2)
    rank = "T" if rank == "10" else rank.upper()
    suit = _UNICODE_SUITS.get(suit, suit.lower())
    return rank + suit


def _parse_cards(text: str) -> list[str]:
    return [normalize_card(tok) for tok in text.replace(",", " ").split()]


def _currency_of(token: str) -> str | None:
    for ch in token:
        if ch in _CURRENCY_SYMBOLS:
            return ch
    return None


def _normalize_text(text: str) -> str:
    return text.replace("\ufeff", "").replace("\r\n", "\n").replace("\r", "\n")


# ------------------------------------------------------------------------ regexes

_HEADER_BODY = r"[A-Za-z][A-Za-z0-9' ]*?\s+Hand\s+#[A-Za-z0-9]+\s*:"
_RE_HEADER_LINE_MULTI = re.compile(rf"^[ \t]*{_HEADER_BODY}", re.M)
_RE_HEADER = re.compile(
    r"^\s*(?P<label>[A-Za-z][A-Za-z0-9' ]*?)\s+Hand\s+#(?P<id>[A-Za-z0-9]+)\s*:\s*(?P<rest>.*)$"
)
_RE_TOURNAMENT = re.compile(r"\bTourn(?:ament|ey)\b\s*#?|\bSit\s*&\s*Go\b", re.I)
_RE_GAME = re.compile(
    r"\s*(?P<game>.+?)\s+(?P<limit>No[- ]Limit|Pot[- ]Limit|Fixed[- ]Limit|Limit)\b", re.I
)
_RE_BLINDS = re.compile(
    rf"\(\s*(?P<c1>[$€£]?)\s?(?P<sb>\d[\d.,]*)\s*/\s*(?P<c2>[$€£]?)\s?(?P<bb>\d[\d.,]*)(?P<extra>[^)]*)\)"
)
_RE_HEADER_ANTE = re.compile(rf"\bAnte\s+(?P<a>{_AMT})", re.I)
_RE_DATE = re.compile(r"(\d{4})[/-](\d{2})[/-](\d{2})\s+(\d{1,2}):(\d{2}):(\d{2})")
_RE_TABLE = re.compile(r"^Table\s+'(?P<name>.*)'(?P<rest>.*)$")
_RE_MAX = re.compile(r"(\d+)-max", re.I)
_RE_BUTTON = re.compile(r"Seat\s+#(\d+)\s+is\s+the\s+button", re.I)
_RE_SEAT = re.compile(
    rf"^Seat\s+(?P<no>\d+):\s+(?P<name>.+?)\s+\((?P<stack>{_AMT})(?:\s*in chips)?[^)]*\)(?P<tail>.*)$"
)
_RE_MARKER = re.compile(r"^\*{3}\s*(?P<title>[^*]*?)\s*\*{3}(?P<rest>.*)$")
_RE_STREET_TITLE = re.compile(r"^(?:(?P<ord>FIRST|SECOND|THIRD)\s+)?(?P<street>FLOP|TURN|RIVER)$")
_RE_DEALT = re.compile(r"^Dealt to\s+(?P<name>.+?)\s*\[(?P<cards>[^\]]*)\]")
_RE_UNCALLED = re.compile(
    rf"^Uncalled bet\s*\(\s*(?P<a>{_AMT})\s*\)\s*returned to\s+(?P<name>.+?)\s*$", re.I
)
_RE_COLLECTED = re.compile(rf"^(?P<name>.+?)\s+collected\s+(?P<a>{_AMT})\s+from\b", re.I)
_RE_ACTION = re.compile(
    r"^(?P<name>.+?):\s+(?P<verb>folds|checks|calls|bets|raises|posts|straddles|shows|mucks)\b(?P<rest>.*)$",
    re.I,
)
_RE_ALLIN = re.compile(r"\band\s+is\s+all[- ]?in\b", re.I)
_RE_CALL = re.compile(rf"^(?P<a>{_AMT})", re.I)
_RE_RAISE = re.compile(rf"^(?:(?P<inc>{_AMT})\s+)?to\s+(?P<to>{_AMT})", re.I)
_RE_POST_DEAD = re.compile(
    rf"^(?:the\s+|a\s+)?small\s*(?:&|and)\s*big\s+blinds?\s+(?P<a>{_AMT})", re.I
)
_RE_POST_SB = re.compile(rf"^(?:the\s+|a\s+)?small\s+blind\s+(?P<a>{_AMT})", re.I)
_RE_POST_BB = re.compile(rf"^(?:the\s+|a\s+)?big\s+blind\s+(?P<a>{_AMT})", re.I)
_RE_POST_ANTE = re.compile(rf"^(?:the\s+|an?\s+)?ante\s+(?P<a>{_AMT})", re.I)
_RE_POST_STRADDLE = re.compile(
    rf"^(?:the\s+|an?\s+)?(?:live\s+|mandatory\s+)?straddle(?:\s+bet)?\s+(?P<a>{_AMT})", re.I
)
_RE_SHOWS = re.compile(r"^\[(?P<c>[^\]]+)\]")
_RE_TOTAL_POT = re.compile(rf"\bTotal\s+pot\s+(?P<a>{_AMT})", re.I)
_RE_RAKE = re.compile(rf"\bRake\s+(?P<a>{_AMT})", re.I)
_RE_SUMMARY_BOARD = re.compile(r"^(?:(?:FIRST|SECOND|THIRD)\s+)?Board\s*\[(?P<c>[^\]]*)\]", re.I)
_RE_SUMMARY_SHOWED = re.compile(
    r"^Seat\s+\d+:\s+(?P<name>.+?)\s+(?:\([^)]*\)\s+)*showed\s+\[(?P<c>[^\]]+)\]"
)
_RE_CASHOUT = re.compile(r"cash(?:ed)?[\s-]*out", re.I)
_RE_SHOWDOWN_TITLE = re.compile(r"SHOW\s?DOWN")


# ------------------------------------------------------------------- splitting


def split_hands(text: str) -> list[str]:
    """Split a hand-history file into one string per hand.

    Strips UTF-8 BOMs, normalizes ``\\r\\n`` / ``\\r`` to ``\\n`` and splits at every
    ``<Site> Hand #<id>:`` header line. If no header is found at all, the text is
    split on runs of two or more blank lines so callers still get per-chunk errors.
    """
    norm = _normalize_text(text)
    if not norm.strip():
        return []
    starts = [m.start() for m in _RE_HEADER_LINE_MULTI.finditer(norm)]
    if not starts:
        chunks = re.split(r"\n[ \t]*\n(?:[ \t]*\n)+", norm)
        return [c.strip() for c in chunks if c.strip()]
    starts.append(len(norm))
    hands = [norm[a:b].strip() for a, b in zip(starts, starts[1:])]
    return [h for h in hands if h]


# -------------------------------------------------------------------- header


@dataclass
class _Header:
    site: str
    hand_id: str
    started_at: str | None
    currency: str | None
    small_blind: float
    big_blind: float
    ante: float


def _site_of(label: str) -> str:
    low = label.strip().lower()
    if low.startswith("pokerstars"):
        return "pokerstars"
    if low == "poker":
        return "ggpoker"
    return "unknown"


def _peek_hand_id(chunk: str) -> str | None:
    for line in _normalize_text(chunk).split("\n"):
        m = _RE_HEADER.match(line)
        if m:
            return f"{_SITE_PREFIX[_site_of(m.group('label'))]}-{m.group('id')}"
    return None


def _parse_header(m: re.Match[str]) -> _Header:
    site = _site_of(m.group("label"))
    hand_id = f"{_SITE_PREFIX[site]}-{m.group('id')}"
    rest = m.group("rest")

    if _RE_TOURNAMENT.search(rest):
        raise HandHistoryParseError("tournament hands are not supported (cash NLHE only)")
    mg = _RE_GAME.match(rest)
    if not mg:
        raise HandHistoryParseError(f"could not identify the game type in header {rest!r}")
    game, limit = mg.group("game").strip(), re.sub(r"[- ]+", " ", mg.group("limit")).lower()
    if not re.fullmatch(r"(?:texas\s+)?hold'?em", game, re.I) or limit != "no limit":
        raise HandHistoryParseError(
            f"unsupported game '{game} {mg.group('limit')}' (only Hold'em No Limit cash games are supported)"
        )

    started_at = None
    md = _RE_DATE.search(rest)
    if md:
        y, mo, d, h, mi, s = md.groups()
        started_at = f"{y}-{mo}-{d} {int(h):02d}:{mi}:{s}"

    currency: str | None = None
    sb = bb = 0.0
    ante = 0.0
    mb = _RE_BLINDS.search(rest)
    if mb:
        sb, bb = parse_amount(mb.group("sb")), parse_amount(mb.group("bb"))
        currency = mb.group("c1") or mb.group("c2") or None
        extra = mb.group("extra")
        if currency is None:
            code = re.search(r"\b(USD|EUR|GBP)\b", extra)
            if code:
                currency = _CODE_TO_SYMBOL[code.group(1)]
        ma = _RE_HEADER_ANTE.search(extra)
        if ma:
            ante = parse_amount(ma.group("a"))
            currency = currency or _currency_of(ma.group("a"))
    return _Header(site, hand_id, started_at, currency, sb, bb, ante)


# ----------------------------------------------------------------------- parser


class _HandParser:
    def __init__(self, header: _Header, lines: list[str]) -> None:
        self.h = header
        self.lines = lines
        self.street = "setup"  # setup | preflop | flop | turn | river | showdown | summary | ignored
        self.table_name = ""
        self.max_seats: int | None = None
        self.button: int | None = None
        self.button_from_seat: int | None = None
        self.seat_currency: str | None = None
        self.seats: list[HHSeat] = []
        self.hero: str | None = None
        self.hero_cards: list[str] = []
        self.posts: list[HHPost] = []
        self.actions: list[HHAction] = []
        self.board: list[str] = []
        self.summary_board: list[str] = []
        self.shown: dict[str, list[str]] = {}
        self.collected: dict[str, float] = {}
        self.uncalled: dict[str, float] = {}
        self.total_pot: float | None = None
        self.rake: float | None = None
        self.warnings: list[str] = []
        self.committed: dict[str, float] = {}
        self._warned: set[str] = set()

    # -- utilities
    def warn(self, msg: str, once_key: str | None = None) -> None:
        if once_key is not None:
            if once_key in self._warned:
                return
            self._warned.add(once_key)
        self.warnings.append(msg)

    # -- main loop
    def run(self) -> ParsedHand:
        for line in self.lines:
            line = line.strip()
            if not line:
                continue
            self._line(line)
        return self._finish()

    def _line(self, line: str) -> None:
        mk = _RE_MARKER.match(line)
        if mk:
            self._marker(mk.group("title").strip().upper(), mk.group("rest"))
            return
        if self.street == "summary":
            self._summary_line(line)
            return
        mt = _RE_TABLE.match(line)
        if mt:
            self._table(mt)
            return
        if self.street == "setup":
            ms = _RE_SEAT.match(line)
            if ms:
                self._seat(ms)
                return
        md = _RE_DEALT.match(line)
        if md:
            self._dealt(md)
            return
        mu = _RE_UNCALLED.match(line)
        if mu:
            name = mu.group("name")
            self.uncalled[name] = _r(self.uncalled.get(name, 0.0) + parse_amount(mu.group("a")))
            return
        mc = _RE_COLLECTED.match(line)
        if mc:
            name = mc.group("name")
            self.collected[name] = _r(self.collected.get(name, 0.0) + parse_amount(mc.group("a")))
            return
        ma = _RE_ACTION.match(line)
        if ma:
            self._action(ma.group("name").strip(), ma.group("verb").lower(), ma.group("rest").strip(), line)
            return
        if _RE_CASHOUT.search(line):
            self.warn(
                "Cash Out / EV Cashout detected: collected amounts may differ from the showdown result",
                "cashout",
            )

    # -- sections
    def _marker(self, title: str, rest: str) -> None:
        if title in ("HOLE CARDS", "DEALING"):
            self.street = "preflop"
            return
        if title == "SUMMARY":
            self.street = "summary"
            return
        if _RE_SHOWDOWN_TITLE.search(title):
            self.street = "showdown"
            return
        ms = _RE_STREET_TITLE.match(title)
        if not ms:
            return
        ordinal, street = ms.group("ord"), ms.group("street").lower()
        if ordinal:
            self.warn(
                "Run-it-twice detected: only the first board was kept (later boards are ignored)",
                "rit",
            )
        if ordinal in ("SECOND", "THIRD"):
            self.street = "ignored"
            return
        groups = re.findall(r"\[([^\]]*)\]", rest)
        cards = [c for g in groups for c in _parse_cards(g)]
        expected = {"flop": 3, "turn": 4, "river": 5}[street]
        if street != "flop" and len(groups) == 1 and len(self.board) == expected - 1:
            self.board = self.board + cards  # only the new card was printed
        else:
            self.board = cards
        if len(self.board) != expected:
            self.warn(f"unexpected board size {len(self.board)} on the {street}")
        self.street = street
        self.committed = {}

    def _table(self, mt: re.Match[str]) -> None:
        self.table_name = mt.group("name")
        rest = mt.group("rest")
        mm = _RE_MAX.search(rest)
        if mm:
            self.max_seats = int(mm.group(1))
        mb = _RE_BUTTON.search(rest)
        if mb:
            self.button = int(mb.group(1))

    def _seat(self, ms: re.Match[str]) -> None:
        tail = ms.group("tail")
        stack_tok = ms.group("stack")
        self.seat_currency = self.seat_currency or _currency_of(stack_tok)
        sitting_out = bool(re.search(r"sitting out|out of hand|sits out", tail, re.I))
        no = int(ms.group("no"))
        if re.search(r"\(button\)", tail, re.I):
            self.button_from_seat = no
        self.seats.append(HHSeat(no, ms.group("name").strip(), parse_amount(stack_tok), sitting_out))

    def _dealt(self, md: re.Match[str]) -> None:
        cards = _parse_cards(md.group("cards"))
        if self.hero is not None:
            return  # only the first player with visible cards is the hero
        if len(cards) != 2:
            raise HandHistoryParseError(
                f"expected 2 hole cards for Hold'em, got {len(cards)} ({md.group('cards')!r})"
            )
        self.hero = md.group("name").strip()
        self.hero_cards = cards

    def _summary_line(self, line: str) -> None:
        if self.total_pot is None:
            mt = _RE_TOTAL_POT.search(line)
            if mt:
                self.total_pot = parse_amount(mt.group("a"))
        if self.rake is None:
            mr = _RE_RAKE.search(line)
            if mr:
                self.rake = parse_amount(mr.group("a"))
        mb = _RE_SUMMARY_BOARD.match(line)
        if mb and not self.summary_board:
            self.summary_board = _parse_cards(mb.group("c"))
            return
        msh = _RE_SUMMARY_SHOWED.match(line)
        if msh:
            self.shown.setdefault(msh.group("name").strip(), _parse_cards(msh.group("c")))

    # -- actions
    def _action(self, name: str, verb: str, rest: str, line: str) -> None:
        if verb in ("posts", "straddles"):
            self._post(name, verb, rest, line)
        elif verb == "shows":
            ms = _RE_SHOWS.match(rest)
            if ms:
                self.shown[name] = _parse_cards(ms.group("c"))
            else:
                self.warn(f"could not parse showdown line: {line!r}")
        elif verb in ("folds", "checks", "calls", "bets", "raises"):
            self._betting(name, verb, rest, line)
        # "mucks": nothing to record

    def _post(self, name: str, verb: str, rest: str, line: str) -> None:
        if verb == "straddles":
            mm = _RE_CALL.match(rest)
            kind, amount = ("straddle", parse_amount(mm.group("a"))) if mm else (None, 0.0)
        else:
            kind, amount = None, 0.0
            for rx, k in (
                (_RE_POST_DEAD, "dead"),
                (_RE_POST_SB, "sb"),
                (_RE_POST_BB, "bb"),
                (_RE_POST_ANTE, "ante"),
                (_RE_POST_STRADDLE, "straddle"),
            ):
                mm = rx.match(rest)
                if mm:
                    kind, amount = k, parse_amount(mm.group("a"))
                    break
        if kind is None:
            self.warn(f"could not parse post line: {line!r}")
            return
        if kind == "dead":
            # "posts small & big blinds $X": X = dead small blind + live big blind.
            bb = self.h.big_blind
            if bb > 0 and amount > bb:
                dead = _r(amount - bb)
                self.posts.append(HHPost(name, "dead", dead))
                self.posts.append(HHPost(name, "bb", bb))
                self._commit(name, bb)
            else:
                self.posts.append(HHPost(name, "bb", amount))
                self._commit(name, amount)
            self.warn(f"dead blind posted by {name} ({line.split(':', 1)[1].strip()})")
            return
        self.posts.append(HHPost(name, kind, amount))
        if kind in ("sb", "bb", "straddle"):
            self._commit(name, amount)

    def _commit(self, name: str, amount: float) -> None:
        self.committed[name] = _r(self.committed.get(name, 0.0) + amount)

    def _betting(self, name: str, verb: str, rest: str, line: str) -> None:
        if self.street == "setup":
            self.street = "preflop"  # site without an explicit HOLE CARDS marker
        street = self.street
        if street not in _BETTING_STREETS:
            if street != "ignored":
                self.warn(f"ignored action outside a betting round: {line!r}")
            return
        all_in = bool(_RE_ALLIN.search(rest))
        committed = self.committed.get(name, 0.0)
        if verb in ("folds", "checks"):
            self.actions.append(
                HHAction(street, name, "fold" if verb == "folds" else "check", 0.0, 0.0, False)
            )
            return
        if verb in ("calls", "bets"):
            mm = _RE_CALL.match(rest)
            if not mm:
                self.warn(f"could not parse action line: {line!r}")
                return
            added = parse_amount(mm.group("a"))
            amount_to = _r(committed + added)
            self.actions.append(
                HHAction(street, name, "call" if verb == "calls" else "bet", amount_to, added, all_in)
            )
            self.committed[name] = amount_to
            return
        # raises
        mm = _RE_RAISE.match(rest)
        if not mm:
            self.warn(f"could not parse action line: {line!r}")
            return
        amount_to = parse_amount(mm.group("to"))
        added = _r(amount_to - committed)
        if added < 0:
            self.warn(f"raise to {amount_to} is below {name}'s committed {committed}: {line!r}")
            added = 0.0
        self.actions.append(HHAction(street, name, "raise", amount_to, added, all_in))
        self.committed[name] = amount_to

    # -- finalize / validate
    def _finish(self) -> ParsedHand:
        h = self.h
        seats = sorted(self.seats, key=lambda s: s.seat_no)
        if not seats:
            raise HandHistoryParseError("no seats found")
        names = {s.name for s in seats}

        small, big = h.small_blind, h.big_blind
        if big <= 0:
            bb_posts = [p.amount for p in self.posts if p.kind == "bb"]
            sb_posts = [p.amount for p in self.posts if p.kind == "sb"]
            if bb_posts:
                big = max(bb_posts)
                small = max(sb_posts) if sb_posts else small
                self.warn("blinds missing from the header; inferred from the posted blinds")
        if big <= 0:
            raise HandHistoryParseError("big blind could not be determined (must be > 0)")

        button = self.button if self.button is not None else self.button_from_seat
        if button is None:
            raise HandHistoryParseError("button seat not found")
        if button not in {s.seat_no for s in seats}:
            self.warn(f"button seat #{button} has no player (dead button)")

        board = self.board or self.summary_board
        if len(board) not in (0, 3, 4, 5):
            raise HandHistoryParseError(f"invalid board size {len(board)}: {board}")
        known = board + self.hero_cards
        if len(set(known)) != len(known):
            self.warn("duplicate cards between the board and the hero's hole cards")

        for a in self.actions:
            if a.player not in names:
                raise HandHistoryParseError(f"action by unknown player {a.player!r} (not seated)")
        for p in self.posts:
            if p.player not in names:
                raise HandHistoryParseError(f"post by unknown player {p.player!r} (not seated)")
        if self.hero is not None and self.hero not in names:
            self.warn(f"hero {self.hero!r} is not in the seat list")
        for label, group in (
            ("collected", self.collected),
            ("uncalled bet", self.uncalled),
            ("shown cards", self.shown),
        ):
            for player in group:
                if player not in names:
                    self.warn(f"{label} entry for unknown player {player!r}")
        sitting = {s.name for s in seats if s.sitting_out}
        for who in sorted({a.player for a in self.actions} & sitting):
            self.warn(f"player {who!r} is marked sitting out but acted in the hand")

        antes = [p.amount for p in self.posts if p.kind == "ante"]
        straddles = [p.amount for p in self.posts if p.kind == "straddle"]
        if len(straddles) > 1:
            self.warn(f"{len(straddles)} straddles posted; straddle set to the largest")

        return ParsedHand(
            site=h.site,
            hand_id=h.hand_id,
            started_at=h.started_at,
            table_name=self.table_name,
            max_seats=self.max_seats,
            currency=h.currency or self.seat_currency,
            small_blind=small,
            big_blind=big,
            ante=max(antes) if antes else h.ante,
            straddle=max(straddles) if straddles else 0.0,
            button_seat_no=button,
            seats=seats,
            hero=self.hero,
            hero_cards=list(self.hero_cards),
            posts=self.posts,
            actions=self.actions,
            board=list(board),
            shown_cards=self.shown,
            collected=self.collected,
            uncalled_returned=self.uncalled,
            total_pot=self.total_pot,
            rake=self.rake,
            warnings=self.warnings,
        )


# ----------------------------------------------------------------------- public


def parse_hand(text: str) -> ParsedHand:
    """Parse exactly one hand. Raises :class:`HandHistoryParseError` with a clear message."""
    lines = _normalize_text(text).split("\n")
    header_idx: int | None = None
    for i, line in enumerate(lines):
        if _RE_HEADER.match(line):
            if header_idx is None:
                header_idx = i
            else:
                raise HandHistoryParseError(
                    "text contains more than one hand; use split_hands() / parse_hand_histories()"
                )
    if header_idx is None:
        raise HandHistoryParseError("no hand header found (expected e.g. 'PokerStars Hand #123: ...')")
    m = _RE_HEADER.match(lines[header_idx])
    assert m is not None
    hand_id = f"{_SITE_PREFIX[_site_of(m.group('label'))]}-{m.group('id')}"
    try:
        header = _parse_header(m)
        return _HandParser(header, lines[header_idx + 1 :]).run()
    except HandHistoryParseError as exc:
        raise HandHistoryParseError(f"{hand_id}: {exc}") from exc


def parse_hand_histories(text: str) -> tuple[list[ParsedHand], list[dict]]:
    """Parse a whole export. Returns ``(parsed_hands, errors)``; one bad hand never aborts the rest."""
    parsed: list[ParsedHand] = []
    errors: list[dict] = []
    for index, chunk in enumerate(split_hands(text)):
        try:
            parsed.append(parse_hand(chunk))
        except HandHistoryParseError as exc:
            errors.append({"index": index, "hand_id": _peek_hand_id(chunk), "error": str(exc)})
        except Exception as exc:  # defensive: malformed input must never crash a batch
            errors.append(
                {
                    "index": index,
                    "hand_id": _peek_hand_id(chunk),
                    "error": f"internal parser error: {exc!r}",
                }
            )
    return parsed, errors
