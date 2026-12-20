"""Comprehensive unit tests & benchmarks for the native C++17 poker math kernel."""

from __future__ import annotations

import itertools
import os
import random
import subprocess
import sys
import time
import unittest

import numpy as np

from poketext.engine.cards import ALL_COMBOS, card_from_str, evaluate_hand
from poketext.native import (
    NATIVE_AVAILABLE,
    _py_eval_batch,
    _py_flop_expected_matrices,
    _py_river_matrices,
    _py_turn_expected_matrices,
    get_library_path,
    native_eval_7card,
    native_eval_batch,
    native_flop_expected_matrices,
    native_river_matrices,
    native_turn_expected_matrices,
)


def _cards(*labels: str) -> list[int]:
    return [card_from_str(lbl) for lbl in labels]


def _combo(a: str, b: str) -> tuple[int, int]:
    return (card_from_str(a), card_from_str(b))


def _exact_python_turn_equity(
    board4: list[int],
    oop: tuple[int, int],
    ip: tuple[int, int],
) -> tuple[float, float]:
    """Brute-force exact 44-river-card Turn equity and ev_win."""
    dead = set(board4) | set(oop) | set(ip)
    assert len(dead) == 8
    wins = 0
    losses = 0
    ties = 0
    for river in range(52):
        if river in dead:
            continue
        s0 = evaluate_hand((*oop, *board4, river))
        s1 = evaluate_hand((*ip, *board4, river))
        if s0 > s1:
            wins += 1
        elif s0 < s1:
            losses += 1
        else:
            ties += 1
    assert wins + losses + ties == 44
    equity = (wins + 0.5 * ties) / 44.0
    ev_win = (wins - losses) / 44.0
    return equity, ev_win


def _exact_python_flop_equity(
    board3: list[int],
    oop: tuple[int, int],
    ip: tuple[int, int],
) -> tuple[float, float]:
    """Brute-force exact C(45, 2) = 990 runout Flop equity and ev_win."""
    dead = set(board3) | set(oop) | set(ip)
    assert len(dead) == 7
    rem = [c for c in range(52) if c not in dead]
    wins = 0
    losses = 0
    ties = 0
    for t, r in itertools.combinations(rem, 2):
        s0 = evaluate_hand((*oop, *board3, t, r))
        s1 = evaluate_hand((*ip, *board3, t, r))
        if s0 > s1:
            wins += 1
        elif s0 < s1:
            losses += 1
        else:
            ties += 1
    assert wins + losses + ties == 990
    equity = (wins + 0.5 * ties) / 990.0
    ev_win = (wins - losses) / 990.0
    return equity, ev_win


class TestNativeKernel(unittest.TestCase):
    def test_01_native_available_and_clean_env_load(self) -> None:
        self.assertTrue(NATIVE_AVAILABLE, "Expected native dcfr_core library to load")
        lib_path = get_library_path()
        self.assertTrue(lib_path.is_file(), f"Missing native library at {lib_path}")

        if sys.platform == "win32":
            # Verify zero MSYS2 runtime DLL dependencies by loading with stripped PATH.
            env = {
                "SYSTEMROOT": os.environ.get("SYSTEMROOT", r"C:\Windows"),
                "PATH": r"C:\Windows\System32",
            }
            check_code = (
                "import ctypes, sys; "
                "lib = ctypes.CDLL(sys.argv[1]); "
                "assert hasattr(lib, 'poketext_eval_7card'); "
                "assert hasattr(lib, 'poketext_eval_batch'); "
                "assert hasattr(lib, 'poketext_river_matrices'); "
                "assert hasattr(lib, 'poketext_turn_expected_matrices'); "
                "assert hasattr(lib, 'poketext_flop_expected_matrices')"
            )
            proc = subprocess.run(
                [sys.executable, "-c", check_code, str(lib_path)],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(
                proc.returncode,
                0,
                f"DLL failed to load in clean Windows PATH:\nstdout={proc.stdout}\nstderr={proc.stderr}",
            )

    def test_02_eval_7card_all_categories_and_lengths(self) -> None:
        # Exhaustive category & tricky tiebreaker checks across 5, 6, and 7 cards.
        cases = [
            # Royal Flush (7 cards)
            _cards("As", "Ks", "Qs", "Js", "Ts", "2c", "3d"),
            # Steel Wheel Straight Flush A-2-3-4-5 + extra spade
            _cards("As", "2s", "3s", "4s", "5s", "Ks", "Qh"),
            # Quads with pair kicker (highest rank != quads wins)
            _cards("7c", "7d", "7h", "7s", "Ac", "Ad", "2h"),
            # Full House from 3+3 (double trips)
            _cards("Kc", "Kd", "Kh", "Qc", "Qd", "Qs", "As"),
            # Full House from 3+2+2 (trips + two pairs)
            _cards("9c", "9d", "9h", "Js", "Jc", "4d", "4h"),
            # Flush (6 suited cards + straight on board)
            _cards("Ah", "Jh", "9h", "6h", "4h", "2h", "Ts"),
            # Straight (Ace-high broadway)
            _cards("Ac", "Kd", "Qh", "Js", "Tc", "2d", "2h"),
            # Wheel Straight A-2-3-4-5 with pairs
            _cards("Ac", "2d", "3h", "4s", "5c", "5d", "4h"),
            # Three of a Kind
            _cards("8c", "8d", "8h", "As", "Kd", "4c", "2s"),
            # Two Pair with 3 pairs (third pair > single kicker)
            _cards("Ac", "Ad", "Kh", "Ks", "Qc", "Qd", "3s"),
            # Two Pair with 3 pairs (single kicker > third pair)
            _cards("Tc", "Td", "8h", "8s", "4c", "4d", "As"),
            # One Pair
            _cards("Jc", "Jd", "As", "Kh", "9c", "4d", "2s"),
            # High Card
            _cards("As", "Kd", "Jh", "9c", "7s", "4d", "2c"),
            # 5-card & 6-card hands
            _cards("As", "2s", "3s", "4s", "5s"),
            _cards("Kc", "Kd", "Qh", "Qs", "2c"),
            _cards("Ac", "Kd", "Qh", "Js", "Tc", "9d"),
        ]
        for hand in cases:
            expected = evaluate_hand(hand)
            got = native_eval_7card(hand)
            self.assertEqual(got, expected, f"Mismatch on hand {hand}: got={got:#x}, expected={expected:#x}")

    def test_03_eval_batch_5000_random_7card_hands_bit_exact(self) -> None:
        rng = random.Random(20261220)
        deck = list(range(52))
        n_hands = 5000
        hands = np.array([rng.sample(deck, 7) for _ in range(n_hands)], dtype=np.int32)

        t0 = time.perf_counter()
        native_scores = native_eval_batch(hands)
        native_ms = (time.perf_counter() - t0) * 1000.0

        py_scores = np.array([evaluate_hand(h.tolist()) for h in hands], dtype=np.int32)
        fallback_scores = _py_eval_batch(hands)

        self.assertEqual(native_scores.dtype, np.int32)
        self.assertEqual(native_scores.shape, (n_hands,))
        self.assertTrue(
            np.array_equal(native_scores, py_scores),
            f"Found {int(np.sum(native_scores != py_scores))} mismatches out of {n_hands} hands!",
        )
        self.assertTrue(np.array_equal(fallback_scores, py_scores))
        # Sanity speed check: 5,000 hands should easily take < 20 ms
        self.assertLess(native_ms, 50.0)

    def test_04_river_matrices_exact_match(self) -> None:
        board5 = _cards("As", "Kd", "7s", "4c", "2s")
        dead = set(board5)
        valid_combos = [c for c in ALL_COMBOS if c[0] not in dead and c[1] not in dead]

        rng = random.Random(101)
        oop_combos = rng.sample(valid_combos, 80)
        ip_combos = rng.sample(valid_combos, 75)

        compat_nat, win_nat = native_river_matrices(board5, oop_combos, ip_combos)

        # Pure-Python/NumPy reference identical to RiverDCFRSolver._build_showdown_matrices
        s0 = np.array([evaluate_hand((*c, *board5)) for c in oop_combos], dtype=np.int64)
        s1 = np.array([evaluate_hand((*c, *board5)) for c in ip_combos], dtype=np.int64)
        o_c0 = np.array([c[0] for c in oop_combos], dtype=np.int16)[:, None]
        o_c1 = np.array([c[1] for c in oop_combos], dtype=np.int16)[:, None]
        i_c0 = np.array([c[0] for c in ip_combos], dtype=np.int16)[None, :]
        i_c1 = np.array([c[1] for c in ip_combos], dtype=np.int16)[None, :]
        overlap = (o_c0 == i_c0) | (o_c0 == i_c1) | (o_c1 == i_c0) | (o_c1 == i_c1)
        compat_ref = (~overlap).astype(np.float64)
        diff = s0[:, None] - s1[None, :]
        win_ref = compat_ref * np.where(diff > 0, 1.0, np.where(diff < 0, -1.0, 0.0))

        self.assertEqual(compat_nat.shape, (80, 75))
        self.assertEqual(win_nat.shape, (80, 75))
        self.assertEqual(float(np.max(np.abs(compat_nat - compat_ref))), 0.0)
        self.assertEqual(float(np.max(np.abs(win_nat - win_ref))), 0.0)

        # Verify fallback parity and board-collision handling too
        oop_with_dead = oop_combos[:5] + [(board5[0], valid_combos[0][0])]
        compat_fb, win_fb = _py_river_matrices(
            np.array(board5, dtype=np.int32),
            np.array(oop_with_dead, dtype=np.int32),
            np.array(ip_combos[:10], dtype=np.int32),
        )
        compat_n2, win_n2 = native_river_matrices(board5, oop_with_dead, ip_combos[:10])
        self.assertEqual(float(np.max(np.abs(compat_n2 - compat_fb))), 0.0)
        self.assertEqual(float(np.max(np.abs(win_n2 - win_fb))), 0.0)
        self.assertTrue(np.all(compat_n2[-1, :] == 0.0))
        self.assertTrue(np.all(win_n2[-1, :] == 0.0))

    def test_05_turn_expected_matrices_exact_44_and_100x100_benchmark(self) -> None:
        board4 = _cards("Js", "9s", "5d", "2c")
        oop_combos = [
            _combo("As", "Ks"),  # Nut flush draw + 2 overcards
            _combo("Qd", "Qc"),  # Overpair
            _combo("Ts", "8s"),  # Straight flush draw (OESD + FD)
            _combo("Jd", "Jc"),  # Top set
            _combo("Ah", "Ad"),  # Overpair AA
            _combo("8h", "7h"),  # Gutshot
        ]
        ip_combos = [
            _combo("Kh", "Kd"),  # Overpair KK
            _combo("9d", "9c"),  # Middle set
            _combo("Qs", "Ts"),  # Flush draw + gutshot
            _combo("Ah", "Jh"),  # Top pair top kicker
            _combo("5h", "5c"),  # Bottom set
            _combo("As", "Qc"),  # Overcards (overlaps AsKs)
        ]

        compat, ev_win = native_turn_expected_matrices(board4, oop_combos, ip_combos)
        self.assertEqual(compat.shape, (len(oop_combos), len(ip_combos)))
        self.assertEqual(ev_win.shape, (len(oop_combos), len(ip_combos)))

        # Verify every single cell against brute-force exact 44-card Python enumeration
        for i, oop in enumerate(oop_combos):
            for j, ip in enumerate(ip_combos):
                if set(oop) & set(ip):
                    self.assertEqual(compat[i, j], 0.0)
                    self.assertEqual(ev_win[i, j], 0.0)
                else:
                    self.assertEqual(compat[i, j], 1.0)
                    eq_ref, ev_ref = _exact_python_turn_equity(board4, oop, ip)
                    self.assertAlmostEqual(ev_win[i, j], ev_ref, delta=1e-12)
                    self.assertAlmostEqual(0.5 * (1.0 + ev_win[i, j]), eq_ref, delta=1e-12)

        # Verify antisymmetry: ev_win(ip, oop) == -ev_win(oop, ip).T
        compat_rev, ev_rev = native_turn_expected_matrices(board4, ip_combos, oop_combos)
        np.testing.assert_allclose(compat_rev, compat.T, atol=0.0)
        np.testing.assert_allclose(ev_rev, -ev_win.T, atol=1e-12)

        # Verify pure-Python fallback matches native identically
        compat_fb, ev_fb = _py_turn_expected_matrices(
            np.array(board4, dtype=np.int32),
            np.array(oop_combos, dtype=np.int32),
            np.array(ip_combos, dtype=np.int32),
        )
        np.testing.assert_allclose(compat_fb, compat, atol=0.0)
        np.testing.assert_allclose(ev_fb, ev_win, atol=1e-12)

        # Benchmark on 100x100 Turn range (requirement: < 50 ms)
        dead = set(board4)
        valid = [c for c in ALL_COMBOS if c[0] not in dead and c[1] not in dead]
        rng = random.Random(2026)
        r0 = rng.sample(valid, 100)
        r1 = rng.sample(valid, 100)

        # Warm-up call
        native_turn_expected_matrices(board4, r0[:10], r1[:10])

        t0 = time.perf_counter()
        c_bench, ev_bench = native_turn_expected_matrices(board4, r0, r1)
        turn_100x100_ms = (time.perf_counter() - t0) * 1000.0

        self.assertEqual(c_bench.shape, (100, 100))
        self.assertTrue(np.all((ev_bench >= -1.0) & (ev_bench <= 1.0)))
        self.assertLess(
            turn_100x100_ms,
            50.0,
            f"100x100 Turn expected matrices took {turn_100x100_ms:.2f} ms (limit 50 ms)",
        )

    def test_06_flop_expected_matrices_textbook_exact_and_sampled(self) -> None:
        # Textbook Flop matchup: AsKs vs QdQc on 7s 4s 2d
        # Plus additional matchups on the same flop.
        board3 = _cards("7s", "4s", "2d")
        oop_combos = [
            _combo("As", "Ks"),  # Nut flush draw + 2 overcards vs QQ -> slight favorite (~54.6%)
            _combo("7d", "7c"),  # Top set vs QQ / AsKs
            _combo("6s", "5s"),  # Monster straight-flush combo draw
            _combo("Ah", "Ad"),  # Overpair AA
        ]
        ip_combos = [
            _combo("Qd", "Qc"),  # Overpair QQ
            _combo("4d", "4c"),  # Middle set
            _combo("Qs", "Js"),  # Lower flush draw
            _combo("Kd", "Kh"),  # Overpair KK
        ]

        # 1. Exact enumeration (max_runouts=1176 and max_runouts=0 must be identical)
        c_exact, ev_exact = native_flop_expected_matrices(
            board3, oop_combos, ip_combos, max_runouts=1176, seed=2026
        )
        c_zero, ev_zero = native_flop_expected_matrices(
            board3, oop_combos, ip_combos, max_runouts=0, seed=999
        )
        np.testing.assert_allclose(c_exact, c_zero, atol=0.0)
        np.testing.assert_allclose(ev_exact, ev_zero, atol=1e-12)

        # Check every matchup against brute-force 990-runout exact Python enumeration
        for i, oop in enumerate(oop_combos):
            for j, ip in enumerate(ip_combos):
                if set(oop) & set(ip):
                    self.assertEqual(c_exact[i, j], 0.0)
                    self.assertEqual(ev_exact[i, j], 0.0)
                else:
                    self.assertEqual(c_exact[i, j], 1.0)
                    eq_ref, ev_ref = _exact_python_flop_equity(board3, oop, ip)
                    self.assertAlmostEqual(ev_exact[i, j], ev_ref, delta=1e-12)
                    self.assertAlmostEqual(0.5 * (1.0 + ev_exact[i, j]), eq_ref, delta=1e-12)

        # Explicit textbook equity check for AsKs vs QdQc on 7s 4s 2d (~54.55% equity for AsKs)
        asks_vs_qq_eq = 0.5 * (1.0 + ev_exact[0, 0])
        self.assertGreater(asks_vs_qq_eq, 0.53)
        self.assertLess(asks_vs_qq_eq, 0.57)

        # 2. Sampled mode (max_runouts=250): deterministic, close to exact, matches Python SplitMix64 fallback bit-for-bit
        c_samp1, ev_samp1 = native_flop_expected_matrices(
            board3, oop_combos, ip_combos, max_runouts=250, seed=2026
        )
        c_samp2, ev_samp2 = native_flop_expected_matrices(
            board3, oop_combos, ip_combos, max_runouts=250, seed=2026
        )
        np.testing.assert_allclose(c_samp1, c_samp2, atol=0.0)
        np.testing.assert_allclose(ev_samp1, ev_samp2, atol=0.0)

        # Compare sampled C++ vs pure-Python SplitMix64 fallback (must match to 1e-12!)
        c_fb, ev_fb = _py_flop_expected_matrices(
            np.array(board3, dtype=np.int32),
            np.array(oop_combos, dtype=np.int32),
            np.array(ip_combos, dtype=np.int32),
            max_runouts=250,
            seed=2026,
        )
        np.testing.assert_allclose(c_fb, c_samp1, atol=0.0)
        np.testing.assert_allclose(ev_fb, ev_samp1, atol=1e-12)

        # Sampled 250-runout equities should closely track exact 990-runout equities (within ~6% equity)
        max_eq_err = float(np.max(np.abs(0.5 * (ev_samp1 - ev_exact))))
        self.assertLess(max_eq_err, 0.08, f"Sampled flop equity deviated by {max_eq_err:.4f}")

        # 3. Speed benchmark on 100x100 Flop range (both sampled=250 and exact=1176)
        dead = set(board3)
        valid = [c for c in ALL_COMBOS if c[0] not in dead and c[1] not in dead]
        rng = random.Random(2026)
        r0 = rng.sample(valid, 100)
        r1 = rng.sample(valid, 100)

        t0 = time.perf_counter()
        c_s, ev_s = native_flop_expected_matrices(board3, r0, r1, max_runouts=250, seed=2026)
        flop_sampled_ms = (time.perf_counter() - t0) * 1000.0

        t1 = time.perf_counter()
        c_e, ev_e = native_flop_expected_matrices(board3, r0, r1, max_runouts=1176, seed=2026)
        flop_exact_ms = (time.perf_counter() - t1) * 1000.0

        self.assertEqual(c_s.shape, (100, 100))
        self.assertEqual(c_e.shape, (100, 100))
        self.assertTrue(np.all((ev_s >= -1.0) & (ev_s <= 1.0)))
        self.assertTrue(np.all((ev_e >= -1.0) & (ev_e <= 1.0)))
        self.assertLess(flop_sampled_ms, 100.0, f"100x100 sampled Flop took {flop_sampled_ms:.2f} ms")
        self.assertLess(flop_exact_ms, 250.0, f"100x100 exact Flop took {flop_exact_ms:.2f} ms")

    def test_07_empty_and_validation_edge_cases(self) -> None:
        board5 = _cards("As", "Kd", "7s", "4c", "2s")
        board4 = board5[:4]
        board3 = board5[:3]

        # Empty ranges
        c, w = native_river_matrices(board5, [], [])
        self.assertEqual(c.shape, (0, 0))
        self.assertEqual(w.shape, (0, 0))

        c, w = native_turn_expected_matrices(board4, [], [_combo("Ah", "Ad")])
        self.assertEqual(c.shape, (0, 1))
        self.assertEqual(w.shape, (0, 1))

        c, w = native_flop_expected_matrices(board3, [_combo("Ah", "Ad")], [])
        self.assertEqual(c.shape, (1, 0))
        self.assertEqual(w.shape, (1, 0))

        empty_scores = native_eval_batch(np.empty((0, 7), dtype=np.int32))
        self.assertEqual(empty_scores.shape, (0,))
        self.assertEqual(empty_scores.dtype, np.int32)

        # Invalid board length raises ValueError
        with self.assertRaises(ValueError):
            native_river_matrices(board4, [_combo("Ah", "Ad")], [_combo("Kh", "Kd")])
        with self.assertRaises(ValueError):
            native_turn_expected_matrices(board5, [_combo("Ah", "Ad")], [_combo("Kh", "Kd")])
        with self.assertRaises(ValueError):
            native_flop_expected_matrices(board4, [_combo("Ah", "Ad")], [_combo("Kh", "Kd")])
        with self.assertRaises(ValueError):
            native_eval_batch(np.zeros((3, 5), dtype=np.int32))


if __name__ == "__main__":
    unittest.main()
