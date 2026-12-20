from __future__ import annotations

import unittest

from poketext.history.parser import (
    HandHistoryParseError,
    ParsedHand,
    normalize_card,
    parse_amount,
    parse_hand,
    parse_hand_histories,
    split_hands,
)

# --------------------------------------------------------------------- fixtures

PS_SHOWDOWN = """PokerStars Hand #254123456789:  Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/18 21:30:00 CET [2026/12/18 15:30:00 ET]
Table 'Aldebaran III' 6-max Seat #3 is the button
Seat 1: Alice ($100 in chips)
Seat 2: Bob ($98.50 in chips)
Seat 3: Hero ($120 in chips)
Seat 4: Dave ($1,234.50 in chips)
Seat 5: Eve ($80 in chips)
Seat 6: Frank ($100 in chips)
Dave: posts small blind $0.50
Eve: posts big blind $1
*** HOLE CARDS ***
Dealt to Hero [Ah Kd]
Frank: folds
Alice: raises $2 to $3
Bob: folds
Hero: calls $3
Dave: raises $12 to $15
Eve: folds
Alice: raises $25 to $40
Hero: calls $37
Dave: folds
*** FLOP *** [Ks 7d 2c]
Alice: checks
Hero: bets $30
Alice: calls $30
*** TURN *** [Ks 7d 2c] [Jh]
Alice: checks
Hero: bets $20
Alice: calls $20
*** RIVER *** [Ks 7d 2c Jh] [3s]
Alice: checks
Hero: bets $30
Alice: calls $10 and is all-in
Uncalled bet ($20) returned to Hero
*** SHOW DOWN ***
Alice: shows [Qs Qd] (a pair of Queens)
Hero: shows [Ah Kd] (a pair of Kings)
Hero collected $212 from pot
*** SUMMARY ***
Total pot $216 | Rake $4
Board [Ks 7d 2c Jh 3s]
Seat 1: Alice showed [Qs Qd] and lost with a pair of Queens
Seat 2: Bob folded before Flop (didn't bet)
Seat 3: Hero (button) showed [Ah Kd] and won ($212) with a pair of Kings
Seat 4: Dave (small blind) folded before Flop
Seat 5: Eve (big blind) folded before Flop
Seat 6: Frank folded before Flop (didn't bet)"""

GG_ANTE_STRADDLE = """Poker Hand #RC1234567890: Hold'em No Limit ($0.01/$0.02) - 2026/12/18 21:30:00
Table 'RushAndCash12345' 6-max Seat #1 is the button
Seat 1: 1a2b3c4d ($2 in chips)
Seat 2: 5e6f7a8b ($2.50 in chips)
Seat 3: Hero ($5 in chips)
Seat 4: 9c0d1e2f ($1.80 in chips)
Seat 5: 3a4b5c6d ($2 in chips)
1a2b3c4d: posts the ante $0.01
5e6f7a8b: posts the ante $0.01
Hero: posts the ante $0.01
9c0d1e2f: posts the ante $0.01
3a4b5c6d: posts the ante $0.01
5e6f7a8b: posts small blind $0.01
Hero: posts big blind $0.02
9c0d1e2f: posts straddle $0.04
*** HOLE CARDS ***
Dealt to 1a2b3c4d 
Dealt to 5e6f7a8b 
Dealt to Hero [Ah Kd]
Dealt to 9c0d1e2f 
Dealt to 3a4b5c6d 
3a4b5c6d: folds
1a2b3c4d: calls $0.04
5e6f7a8b: folds
Hero: raises $0.08 to $0.12
9c0d1e2f: calls $0.08
1a2b3c4d: calls $0.08
*** FLOP *** [Kc 8h 3d]
Hero: bets $0.20
9c0d1e2f: folds
1a2b3c4d: folds
Uncalled bet ($0.20) returned to Hero
Hero collected $0.40 from pot
*** SUMMARY ***
Total pot $0.42 | Rake $0.02 | Jackpot $0 | Bingo $0 | Fortune $0 | Tax $0
Board [Kc 8h 3d]
Seat 1: 1a2b3c4d (button) folded on the Flop
Seat 2: 5e6f7a8b (small blind) folded before Flop
Seat 3: Hero (big blind) collected ($0.40)
Seat 4: 9c0d1e2f folded on the Flop
Seat 5: 3a4b5c6d folded before Flop (didn't bet)"""

GG_SHOWDOWN = """Poker Hand #RC2234567891: Hold'em No Limit ($0.05/$0.10) - 2026/12/18 22:05:10
Table 'RushAndCash777' 6-max Seat #2 is the button
Seat 1: Hero ($10 in chips)
Seat 2: a1b2c3d4 ($12.35 in chips)
Seat 3: e5f6a7b8 ($9 in chips)
e5f6a7b8: posts small blind $0.05
Hero: posts big blind $0.10
*** HOLE CARDS ***
Dealt to Hero [Qh Qc]
Dealt to a1b2c3d4 
Dealt to e5f6a7b8 
a1b2c3d4: raises $0.20 to $0.30
e5f6a7b8: folds
Hero: raises $0.90 to $1.20
a1b2c3d4: calls $0.90
*** FLOP *** [Qd 7s 2h]
Hero: bets $1.50
a1b2c3d4: raises $4 to $5.50
Hero: raises $3.30 to $8.80 and is all-in
a1b2c3d4: calls $3.30
*** TURN *** [Qd 7s 2h] [3c]
*** RIVER *** [Qd 7s 2h 3c] [9s]
*** SHOWDOWN ***
Hero: shows [Qh Qc] (three of a kind, Queens)
a1b2c3d4: shows [Kh Kd] (a pair of Kings)
Hero collected $19.10 from pot
*** SUMMARY ***
Total pot $20.05 | Rake $0.95 | Jackpot $0 | Bingo $0 | Fortune $0 | Tax $0
Board [Qd 7s 2h 3c 9s]
Seat 1: Hero (big blind) showed [Qh Qc] and won ($19.10) with three of a kind, Queens"""

PS_SIDE_POT = """PokerStars Hand #254999000111:  Hold'em No Limit (€0.25/€0.50 EUR) - 2026/12/19 20:15:42 CET [2026/12/19 14:15:42 ET]
Table 'Procyon' 6-max Seat #2 is the button
Seat 1: Hero (€25 in chips)
Seat 2: Ann (€10 in chips)
Seat 4: Bob (€50 in chips)
Seat 6: Cat (€40 in chips)
Bob: posts small blind €0.25
Cat: posts big blind €0.50
*** HOLE CARDS ***
Dealt to Hero [Ah Ad]
Hero: raises €1.50 to €2
Ann: calls €2
Bob: folds
Cat: calls €1.50
*** FLOP *** [9c 9d 4h]
Cat: checks
Hero: bets €5
Ann: raises €3 to €8 and is all-in
Cat: calls €8
Hero: calls €3
*** TURN *** [9c 9d 4h] [Qs]
Cat: checks
Hero: bets €15 and is all-in
Cat: calls €15
*** RIVER *** [9c 9d 4h Qs] [2h]
*** SHOW DOWN ***
Cat: shows [Ks Kd] (two pair, Kings and Nines)
Hero: shows [Ah Ad] (two pair, Aces and Nines)
Ann: shows [9h 9s] (four of a kind, Nines)
Ann collected €29.25 from main pot
Hero collected €29 from side pot
*** SUMMARY ***
Total pot €60.25 Main pot €30.25. Side pot €30. | Rake €2
Board [9c 9d 4h Qs 2h]
Seat 1: Hero showed [Ah Ad] and won (€29)
Seat 2: Ann (button) showed [9h 9s] and won (€29.25)
Seat 4: Bob (small blind) folded before Flop
Seat 6: Cat (big blind) showed [Ks Kd] and lost"""

PS_SITTING_OUT = """PokerStars Hand #254333000777:  Hold'em No Limit (10/20) - 2026/12/18 23:10:05 ET
Table 'Castor' 6-max (Play Money) Seat #1 is the button
Seat 1: Hero (2000 in chips)
Seat 2: Ann (1500 in chips)
Seat 3: Gina (3,000 in chips) is sitting out
Seat 5: Bob (1800 in chips) out of hand (moved from another table into small blind)
Hero: posts small blind 10
Ann: posts big blind 20
*** HOLE CARDS ***
Dealt to Hero [Ah Td]
Hero: raises 20 to 40
Ann: folds
Uncalled bet (20) returned to Hero
Hero collected 40 from pot
Hero: doesn't show hand
*** SUMMARY ***
Total pot 40 | Rake 0
Seat 1: Hero (button) (small blind) collected (40)
Seat 2: Ann (big blind) folded before Flop
Seat 3: Gina is sitting out
Seat 5: Bob is sitting out"""

PS_DEAD_BLIND = """PokerStars Hand #254444000555:  Hold'em No Limit ($1/$2 USD) - 2026/12/19 09:45:00 ET
Table 'Vega' 6-max Seat #1 is the button
Seat 1: Dan ($200 in chips)
Seat 2: Ann ($200 in chips)
Seat 3: Bob ($200 in chips)
Seat 4: Newbie ($200 in chips)
Seat 5: Hero ($200 in chips)
Ann: posts small blind $1
Bob: posts big blind $2
Newbie: posts small & big blinds $3
*** HOLE CARDS ***
Dealt to Hero [7c 2d]
Newbie: raises $4 to $6
Hero: folds
Dan: folds
Ann: folds
Bob: folds
Uncalled bet ($4) returned to Newbie
Newbie collected $6 from pot
*** SUMMARY ***
Total pot $6 | Rake $0
Seat 4: Newbie collected ($6)"""

PS_RUN_IT_TWICE = """PokerStars Hand #254555000123:  Hold'em No Limit ($1/$2 USD) - 2026/12/20 10:00:00 ET
Table 'Rhea' 6-max Seat #1 is the button
Seat 1: Hero ($100 in chips)
Seat 2: Vil ($100 in chips)
Hero: posts small blind $1
Vil: posts big blind $2
*** HOLE CARDS ***
Dealt to Hero [Ah Ad]
Hero: raises $98 to $100 and is all-in
Vil: calls $98 and is all-in
*** FIRST FLOP *** [Ks 7d 2c]
*** FIRST TURN *** [Ks 7d 2c] [Jh]
*** FIRST RIVER *** [Ks 7d 2c Jh] [3s]
*** SECOND FLOP *** [9s 9d 4c]
*** SECOND TURN *** [9s 9d 4c] [Qh]
*** SECOND RIVER *** [9s 9d 4c Qh] [As]
*** SHOW DOWN ***
Hero: shows [Ah Ad] (a pair of Aces)
Vil: shows [Kh Kd] (three of a kind, Kings)
Vil collected $98 from pot
Hero collected $98 from pot
*** SUMMARY ***
Total pot $200 | Rake $4
Board [Ks 7d 2c Jh 3s]
Seat 1: Hero (button) (small blind) showed [Ah Ad]
Seat 2: Vil (big blind) showed [Kh Kd]"""

PS_TOURNAMENT = """PokerStars Hand #254777000999: Tournament #3000111222, $1.00+$0.10 USD Hold'em No Limit - Level I (10/20) - 2026/12/18 22:00:00 ET
Table '3000111222 1' 9-max Seat #1 is the button
Seat 1: Hero (1500 in chips)
Seat 2: Vil (1500 in chips)
Hero: posts small blind 10
Vil: posts big blind 20
*** HOLE CARDS ***
Dealt to Hero [Ah Kd]
Hero: folds
Vil collected 30 from pot"""

PS_OMAHA = """PokerStars Hand #254888000222:  Omaha Pot Limit ($0.50/$1.00 USD) - 2026/12/18 22:30:00 ET
Table 'Lyra' 6-max Seat #1 is the button
Seat 1: Hero ($100 in chips)
Seat 2: Vil ($100 in chips)
Hero: posts small blind $0.50
Vil: posts big blind $1
*** HOLE CARDS ***
Dealt to Hero [Ah Kd Qs Jc]
Hero: folds
Vil collected $1 from pot"""


def _action_tuples(hand: ParsedHand, street: str | None = None) -> list[tuple]:
    return [
        (a.street, a.player, a.action, a.amount_to, a.added, a.all_in)
        for a in hand.actions
        if street is None or a.street == street
    ]


# ------------------------------------------------------------------------ tests


class HelpersTests(unittest.TestCase):
    def test_parse_amount_handles_currency_and_separators(self) -> None:
        self.assertEqual(parse_amount("$1,234.50"), 1234.5)
        self.assertEqual(parse_amount("€0.25"), 0.25)
        self.assertEqual(parse_amount("£10"), 10.0)
        self.assertEqual(parse_amount("1,000"), 1000.0)
        self.assertEqual(parse_amount("3,000"), 3000.0)
        self.assertEqual(parse_amount("$1,234,567"), 1234567.0)
        self.assertEqual(parse_amount("1.234,50"), 1234.5)
        self.assertEqual(parse_amount("$.5"), 0.5)
        self.assertEqual(parse_amount("$2."), 2.0)
        with self.assertRaises(HandHistoryParseError):
            parse_amount("abc")

    def test_card_normalization(self) -> None:
        self.assertEqual(normalize_card("10h"), "Th")
        self.assertEqual(normalize_card("AS"), "As")
        self.assertEqual(normalize_card("td"), "Td")
        self.assertEqual(normalize_card("9C"), "9c")
        self.assertEqual(normalize_card("K♥"), "Kh")
        with self.assertRaises(HandHistoryParseError):
            normalize_card("1h")
        with self.assertRaises(HandHistoryParseError):
            normalize_card("Ax")

    def test_normalization_in_a_parsed_hand(self) -> None:
        text = PS_SITTING_OUT.replace("[Ah Td]", "[AH 10d]")
        hand = parse_hand(text)
        self.assertEqual(hand.hero_cards, ["Ah", "Td"])


class PokerStarsShowdownTests(unittest.TestCase):
    def setUp(self) -> None:
        self.hand = parse_hand(PS_SHOWDOWN)

    def test_header_and_table(self) -> None:
        h = self.hand
        self.assertEqual(h.site, "pokerstars")
        self.assertEqual(h.hand_id, "PS-254123456789")
        self.assertEqual(h.started_at, "2026-12-18 21:30:00")
        self.assertEqual(h.table_name, "Aldebaran III")
        self.assertEqual(h.max_seats, 6)
        self.assertEqual(h.currency, "$")
        self.assertEqual((h.small_blind, h.big_blind), (0.5, 1.0))
        self.assertEqual((h.ante, h.straddle), (0.0, 0.0))
        self.assertEqual(h.button_seat_no, 3)
        self.assertEqual(h.warnings, [])

    def test_seats(self) -> None:
        h = self.hand
        self.assertEqual([s.seat_no for s in h.seats], [1, 2, 3, 4, 5, 6])
        self.assertEqual(h.seats[3].name, "Dave")
        self.assertEqual(h.seats[3].stack, 1234.5)  # thousands separator
        self.assertFalse(any(s.sitting_out for s in h.seats))

    def test_hero_and_posts(self) -> None:
        h = self.hand
        self.assertEqual(h.hero, "Hero")
        self.assertEqual(h.hero_cards, ["Ah", "Kd"])
        self.assertEqual(
            [(p.player, p.kind, p.amount) for p in h.posts],
            [("Dave", "sb", 0.5), ("Eve", "bb", 1.0)],
        )

    def test_preflop_amount_to_across_multiple_raises(self) -> None:
        pre = _action_tuples(self.hand, "preflop")
        self.assertEqual(
            pre,
            [
                ("preflop", "Frank", "fold", 0.0, 0.0, False),
                ("preflop", "Alice", "raise", 3.0, 3.0, False),
                ("preflop", "Bob", "fold", 0.0, 0.0, False),
                ("preflop", "Hero", "call", 3.0, 3.0, False),
                # SB had 0.5 committed: raising to 15 adds 14.5
                ("preflop", "Dave", "raise", 15.0, 14.5, False),
                ("preflop", "Eve", "fold", 0.0, 0.0, False),
                ("preflop", "Alice", "raise", 40.0, 37.0, False),
                ("preflop", "Hero", "call", 40.0, 37.0, False),
                ("preflop", "Dave", "fold", 0.0, 0.0, False),
            ],
        )

    def test_postflop_commitments_reset_each_street(self) -> None:
        self.assertEqual(
            _action_tuples(self.hand, "flop"),
            [
                ("flop", "Alice", "check", 0.0, 0.0, False),
                ("flop", "Hero", "bet", 30.0, 30.0, False),
                ("flop", "Alice", "call", 30.0, 30.0, False),
            ],
        )
        self.assertEqual(
            [(a.action, a.amount_to) for a in self.hand.actions if a.street == "turn"],
            [("check", 0.0), ("bet", 20.0), ("call", 20.0)],
        )

    def test_river_all_in_call_and_uncalled_bet(self) -> None:
        river = _action_tuples(self.hand, "river")
        self.assertEqual(river[-1], ("river", "Alice", "call", 10.0, 10.0, True))
        self.assertEqual(river[1], ("river", "Hero", "bet", 30.0, 30.0, False))
        self.assertEqual(self.hand.uncalled_returned, {"Hero": 20.0})
        self.assertEqual(sum(a.all_in for a in self.hand.actions), 1)

    def test_board_showdown_and_results(self) -> None:
        h = self.hand
        self.assertEqual(h.board, ["Ks", "7d", "2c", "Jh", "3s"])
        self.assertEqual(h.shown_cards, {"Alice": ["Qs", "Qd"], "Hero": ["Ah", "Kd"]})
        self.assertEqual(h.collected, {"Hero": 212.0})
        self.assertEqual(h.total_pot, 216.0)
        self.assertEqual(h.rake, 4.0)


class GGPokerTests(unittest.TestCase):
    def test_ante_and_straddle(self) -> None:
        h = parse_hand(GG_ANTE_STRADDLE)
        self.assertEqual(h.site, "ggpoker")
        self.assertEqual(h.hand_id, "GG-RC1234567890")
        self.assertEqual(h.started_at, "2026-12-18 21:30:00")
        self.assertEqual(h.currency, "$")
        self.assertEqual((h.small_blind, h.big_blind), (0.01, 0.02))
        self.assertEqual(h.ante, 0.01)
        self.assertEqual(h.straddle, 0.04)
        self.assertEqual(h.button_seat_no, 1)
        self.assertEqual(h.hero, "Hero")
        self.assertEqual(h.hero_cards, ["Ah", "Kd"])
        self.assertEqual(
            [p.kind for p in h.posts], ["ante"] * 5 + ["sb", "bb", "straddle"]
        )
        self.assertEqual(h.posts[-1].player, "9c0d1e2f")
        self.assertEqual(h.warnings, [])

    def test_ante_does_not_count_but_blinds_and_straddle_do(self) -> None:
        h = parse_hand(GG_ANTE_STRADDLE)
        pre = {(a.player, a.action): (a.amount_to, a.added) for a in h.actions if a.street == "preflop"}
        # BB posted 0.02, raise to 0.12 => adds 0.10 (ante ignored)
        self.assertAlmostEqual(pre[("Hero", "raise")][0], 0.12)
        self.assertAlmostEqual(pre[("Hero", "raise")][1], 0.10)
        # straddler had 0.04 committed; calls 0.08 => total 0.12
        self.assertAlmostEqual(pre[("9c0d1e2f", "call")][0], 0.12)
        self.assertAlmostEqual(pre[("9c0d1e2f", "call")][1], 0.08)
        calls = [a for a in h.actions if a.player == "1a2b3c4d" and a.action == "call"]
        self.assertAlmostEqual(calls[0].amount_to, 0.04)
        self.assertAlmostEqual(calls[1].amount_to, 0.12)

    def test_flop_uncalled_bet_and_summary(self) -> None:
        h = parse_hand(GG_ANTE_STRADDLE)
        self.assertEqual(h.board, ["Kc", "8h", "3d"])
        self.assertAlmostEqual(h.uncalled_returned["Hero"], 0.20)
        self.assertAlmostEqual(h.collected["Hero"], 0.40)
        self.assertAlmostEqual(h.total_pot or 0.0, 0.42)
        self.assertAlmostEqual(h.rake or 0.0, 0.02)
        self.assertEqual(h.shown_cards, {})

    def test_showdown_all_in_and_hero_only_dealt_cards(self) -> None:
        h = parse_hand(GG_SHOWDOWN)
        self.assertEqual(h.hero, "Hero")
        self.assertEqual(h.hero_cards, ["Qh", "Qc"])
        flop = _action_tuples(h, "flop")
        self.assertEqual(flop[0][2:4], ("bet", 1.5))
        self.assertEqual(flop[1][2:4], ("raise", 5.5))
        self.assertEqual(flop[2][:3], ("flop", "Hero", "raise"))
        self.assertAlmostEqual(flop[2][3], 8.8)
        self.assertAlmostEqual(flop[2][4], 7.3)
        self.assertTrue(flop[2][5])
        self.assertAlmostEqual(flop[3][3], 8.8)
        self.assertFalse(flop[3][5])
        self.assertEqual(h.shown_cards["a1b2c3d4"], ["Kh", "Kd"])
        self.assertEqual(h.shown_cards["Hero"], ["Qh", "Qc"])
        self.assertAlmostEqual(h.collected["Hero"], 19.10)
        self.assertAlmostEqual(h.rake or 0.0, 0.95)
        self.assertEqual(h.board, ["Qd", "7s", "2h", "3c", "9s"])

    def test_cashout_line_adds_warning(self) -> None:
        text = GG_SHOWDOWN.replace(
            "Hero collected $19.10 from pot",
            "Hero collected $19.10 from pot\nHero cashed out the hand for $19.00 | Cash Out Fee $0.10",
        )
        h = parse_hand(text)
        self.assertTrue(any("cash" in w.lower() for w in h.warnings))


class SidePotAndAllInTests(unittest.TestCase):
    def setUp(self) -> None:
        self.hand = parse_hand(PS_SIDE_POT)

    def test_euro_currency_and_sparse_seats(self) -> None:
        h = self.hand
        self.assertEqual(h.currency, "€")
        self.assertEqual([s.seat_no for s in h.seats], [1, 2, 4, 6])
        self.assertEqual(h.seats[0].stack, 25.0)
        self.assertEqual(h.button_seat_no, 2)

    def test_all_in_flags(self) -> None:
        all_in = [(a.street, a.player, a.action) for a in self.hand.actions if a.all_in]
        self.assertEqual(all_in, [("flop", "Ann", "raise"), ("turn", "Hero", "bet")])

    def test_amounts_on_flop(self) -> None:
        self.assertEqual(
            _action_tuples(self.hand, "flop"),
            [
                ("flop", "Cat", "check", 0.0, 0.0, False),
                ("flop", "Hero", "bet", 5.0, 5.0, False),
                ("flop", "Ann", "raise", 8.0, 8.0, True),
                ("flop", "Cat", "call", 8.0, 8.0, False),
                ("flop", "Hero", "call", 8.0, 3.0, False),
            ],
        )
        self.assertEqual(
            _action_tuples(self.hand, "preflop")[-1], ("preflop", "Cat", "call", 2.0, 1.5, False)
        )

    def test_main_and_side_pot_collection(self) -> None:
        h = self.hand
        self.assertEqual(h.collected, {"Ann": 29.25, "Hero": 29.0})
        self.assertEqual(h.total_pot, 60.25)
        self.assertEqual(h.rake, 2.0)
        self.assertAlmostEqual(sum(h.collected.values()) + (h.rake or 0.0), h.total_pot or 0.0)
        self.assertEqual(set(h.shown_cards), {"Cat", "Hero", "Ann"})
        self.assertEqual(h.board, ["9c", "9d", "4h", "Qs", "2h"])
        self.assertEqual(h.uncalled_returned, {})


class SittingOutAndBlindTests(unittest.TestCase):
    def test_sitting_out_and_out_of_hand_seats(self) -> None:
        h = parse_hand(PS_SITTING_OUT)
        by_name = {s.name: s for s in h.seats}
        self.assertTrue(by_name["Gina"].sitting_out)
        self.assertEqual(by_name["Gina"].stack, 3000.0)
        self.assertTrue(by_name["Bob"].sitting_out)
        self.assertFalse(by_name["Hero"].sitting_out)
        self.assertFalse(by_name["Ann"].sitting_out)
        self.assertEqual([s.seat_no for s in h.seats], [1, 2, 3, 5])

    def test_chips_without_currency_and_play_money_table(self) -> None:
        h = parse_hand(PS_SITTING_OUT)
        self.assertIsNone(h.currency)
        self.assertEqual(h.max_seats, 6)
        self.assertEqual(h.table_name, "Castor")
        self.assertEqual((h.small_blind, h.big_blind), (10.0, 20.0))
        self.assertEqual(h.seats[0].stack, 2000.0)

    def test_heads_up_raise_uncalled_and_pot(self) -> None:
        h = parse_hand(PS_SITTING_OUT)
        self.assertEqual(_action_tuples(h)[0], ("preflop", "Hero", "raise", 40.0, 30.0, False))
        self.assertEqual(h.uncalled_returned, {"Hero": 20.0})
        self.assertEqual(h.collected, {"Hero": 40.0})
        self.assertEqual(h.board, [])
        self.assertEqual((h.total_pot, h.rake), (40.0, 0.0))

    def test_dead_blind_split_and_commitment(self) -> None:
        h = parse_hand(PS_DEAD_BLIND)
        self.assertEqual(
            [(p.player, p.kind, p.amount) for p in h.posts],
            [("Ann", "sb", 1.0), ("Bob", "bb", 2.0), ("Newbie", "dead", 1.0), ("Newbie", "bb", 2.0)],
        )
        self.assertTrue(any("dead blind" in w.lower() for w in h.warnings))
        # Only the BB part counts: raising to 6 adds 4, not 3.
        self.assertEqual(
            _action_tuples(h)[0], ("preflop", "Newbie", "raise", 6.0, 4.0, False)
        )
        self.assertEqual(h.uncalled_returned, {"Newbie": 4.0})
        self.assertEqual(h.collected, {"Newbie": 6.0})


class RunItTwiceTests(unittest.TestCase):
    def test_first_board_kept_with_warning(self) -> None:
        h = parse_hand(PS_RUN_IT_TWICE)
        self.assertEqual(h.board, ["Ks", "7d", "2c", "Jh", "3s"])
        self.assertTrue(any("run-it-twice" in w.lower() for w in h.warnings))
        self.assertEqual(sum("run-it-twice" in w.lower() for w in h.warnings), 1)
        self.assertEqual(h.collected, {"Vil": 98.0, "Hero": 98.0})
        self.assertEqual([a.all_in for a in h.actions], [True, True])
        self.assertEqual(_action_tuples(h)[0], ("preflop", "Hero", "raise", 100.0, 99.0, True))
        self.assertEqual(_action_tuples(h)[1], ("preflop", "Vil", "call", 100.0, 98.0, True))


class ValidationTests(unittest.TestCase):
    def test_tournament_is_rejected(self) -> None:
        with self.assertRaises(HandHistoryParseError) as ctx:
            parse_hand(PS_TOURNAMENT)
        self.assertIn("tournament", str(ctx.exception).lower())

    def test_omaha_is_rejected(self) -> None:
        with self.assertRaises(HandHistoryParseError) as ctx:
            parse_hand(PS_OMAHA)
        self.assertIn("omaha", str(ctx.exception).lower())

    def test_unknown_acting_player(self) -> None:
        text = PS_SIDE_POT.replace("Bob: folds", "Ghost: folds")
        with self.assertRaises(HandHistoryParseError) as ctx:
            parse_hand(text)
        self.assertIn("Ghost", str(ctx.exception))

    def test_bad_board_length(self) -> None:
        text = PS_SIDE_POT.replace("[9c 9d 4h Qs] [2h]", "[9c 9d 4h Qs] [2h 3h]")
        with self.assertRaises(HandHistoryParseError):
            parse_hand(text)

    def test_missing_header_and_empty_text(self) -> None:
        with self.assertRaises(HandHistoryParseError):
            parse_hand("this is not a hand history")
        self.assertEqual(split_hands(""), [])
        self.assertEqual(split_hands("  \r\n\r\n"), [])
        self.assertEqual(parse_hand_histories(""), ([], []))

    def test_unparseable_action_line_warns_but_does_not_fail(self) -> None:
        text = PS_SIDE_POT.replace("Hero: bets €5", "Hero: bets lots")
        h = parse_hand(text)
        self.assertTrue(any("Hero: bets lots" in w for w in h.warnings))

    def test_unknown_lines_are_ignored(self) -> None:
        text = PS_SIDE_POT.replace(
            "*** HOLE CARDS ***",
            "*** HOLE CARDS ***\nBob said, \"gl\"\nCat is connected",
        )
        h = parse_hand(text)
        self.assertEqual(h.warnings, [])


class FileSplittingTests(unittest.TestCase):
    def _file(self) -> str:
        hands = [PS_SHOWDOWN, GG_ANTE_STRADDLE, PS_TOURNAMENT, PS_SITTING_OUT, PS_OMAHA, PS_SIDE_POT]
        body = "\r\n\r\n\r\n".join(h.replace("\n", "\r\n") for h in hands)
        return "\ufeff" + body + "\r\n\r\n\r\n"

    def test_split_hands_handles_bom_and_crlf(self) -> None:
        chunks = split_hands(self._file())
        self.assertEqual(len(chunks), 6)
        for chunk in chunks:
            self.assertNotIn("\r", chunk)
            self.assertNotIn("\ufeff", chunk)
            self.assertIn("Hand #", chunk.splitlines()[0])
        self.assertTrue(chunks[0].startswith("PokerStars Hand #254123456789"))
        self.assertTrue(chunks[1].startswith("Poker Hand #RC1234567890"))
        self.assertEqual(chunks[0], PS_SHOWDOWN)

    def test_parse_hand_histories_collects_errors_and_continues(self) -> None:
        hands, errors = parse_hand_histories(self._file())
        self.assertEqual(
            [h.hand_id for h in hands],
            ["PS-254123456789", "GG-RC1234567890", "PS-254333000777", "PS-254999000111"],
        )
        self.assertEqual([e["index"] for e in errors], [2, 4])
        self.assertEqual(errors[0]["hand_id"], "PS-254777000999")
        self.assertIn("tournament", errors[0]["error"].lower())
        self.assertEqual(errors[1]["hand_id"], "PS-254888000222")
        self.assertIn("omaha", errors[1]["error"].lower())

    def test_parse_hand_rejects_multiple_hands(self) -> None:
        with self.assertRaises(HandHistoryParseError):
            parse_hand(PS_SHOWDOWN + "\n\n\n" + GG_ANTE_STRADDLE)

    def test_parse_hand_accepts_bom_and_crlf(self) -> None:
        h = parse_hand("\ufeff" + PS_SIDE_POT.replace("\n", "\r\n"))
        self.assertEqual(h.hand_id, "PS-254999000111")

    def test_crashing_hand_becomes_error_entry(self) -> None:
        broken = "PokerStars Hand #1:  Hold'em No Limit ($1/$2 USD) - 2026/12/18 21:30:00 ET\nTable 'X' 6-max Seat #1 is the button\n"
        hands, errors = parse_hand_histories(broken + "\n\n\n" + PS_SIDE_POT)
        self.assertEqual(len(hands), 1)
        self.assertEqual(len(errors), 1)
        self.assertEqual(errors[0]["hand_id"], "PS-1")


if __name__ == "__main__":
    unittest.main()
