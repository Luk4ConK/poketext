"""Python ctypes interface to the native C++17 poker math & equity matrix kernel.

Automatically loads the compiled ``dcfr_core`` shared library when present and
falls back transparently to bit-identical pure-Python/NumPy implementations if
the native binary is unavailable.
"""

from __future__ import annotations

import ctypes
from pathlib import Path
from typing import Sequence

import numpy as np

from poketext.engine.cards import evaluate_hand
from poketext.native.build_native import (
    REQUIRED_EXPORTS,
    build_native_library,
    get_library_path,
)

_INT32_PTR = ctypes.POINTER(ctypes.c_int32)
_DOUBLE_PTR = ctypes.POINTER(ctypes.c_double)

_LIB: ctypes.CDLL | None = None
NATIVE_AVAILABLE: bool = False


def _configure_signatures(lib: ctypes.CDLL) -> None:
    lib.poketext_eval_7card.argtypes = (_INT32_PTR, ctypes.c_int32)
    lib.poketext_eval_7card.restype = ctypes.c_int32

    lib.poketext_eval_batch.argtypes = (_INT32_PTR, ctypes.c_int32, _INT32_PTR)
    lib.poketext_eval_batch.restype = None

    lib.poketext_river_matrices.argtypes = (
        _INT32_PTR,
        _INT32_PTR,
        ctypes.c_int32,
        _INT32_PTR,
        ctypes.c_int32,
        _DOUBLE_PTR,
        _DOUBLE_PTR,
    )
    lib.poketext_river_matrices.restype = None

    lib.poketext_turn_expected_matrices.argtypes = (
        _INT32_PTR,
        _INT32_PTR,
        ctypes.c_int32,
        _INT32_PTR,
        ctypes.c_int32,
        _DOUBLE_PTR,
        _DOUBLE_PTR,
    )
    lib.poketext_turn_expected_matrices.restype = None

    lib.poketext_flop_expected_matrices.argtypes = (
        _INT32_PTR,
        _INT32_PTR,
        ctypes.c_int32,
        _INT32_PTR,
        ctypes.c_int32,
        ctypes.c_int32,
        ctypes.c_uint64,
        _DOUBLE_PTR,
        _DOUBLE_PTR,
    )
    lib.poketext_flop_expected_matrices.restype = None


def _try_load_library(lib_path: Path | None = None) -> ctypes.CDLL | None:
    path = lib_path or get_library_path()
    if not path.is_file():
        return None
    try:
        lib = ctypes.CDLL(str(path))
        for sym in REQUIRED_EXPORTS:
            if not hasattr(lib, sym):
                return None
        _configure_signatures(lib)
        return lib
    except OSError:
        return None


def reload_native_library(lib_path: Path | None = None) -> bool:
    """Attempt to load (or reload) the compiled native library."""
    global _LIB, NATIVE_AVAILABLE
    _LIB = _try_load_library(lib_path)
    NATIVE_AVAILABLE = _LIB is not None
    return NATIVE_AVAILABLE


reload_native_library()


def _as_board(board: Sequence[int] | np.ndarray, expected_len: int) -> np.ndarray:
    arr = np.ascontiguousarray(board, dtype=np.int32)
    if arr.ndim != 1 or arr.shape[0] != expected_len:
        raise ValueError(
            f"Expected 1D board of length {expected_len}, got shape {arr.shape}"
        )
    return arr


def _as_combos(
    combos: Sequence[tuple[int, int]] | np.ndarray,
) -> np.ndarray:
    if isinstance(combos, np.ndarray):
        if combos.size == 0:
            if combos.ndim == 2 and combos.shape[1] == 2:
                return np.empty((0, 2), dtype=np.int32)
            if combos.ndim == 1 and combos.shape[0] == 0:
                return np.empty((0, 2), dtype=np.int32)
            raise ValueError(f"Expected combos of shape (N, 2), got {combos.shape}")
        arr = np.ascontiguousarray(combos, dtype=np.int32)
    else:
        if len(combos) == 0:
            return np.empty((0, 2), dtype=np.int32)
        arr = np.ascontiguousarray(combos, dtype=np.int32)

    if arr.ndim != 2 or arr.shape[1] != 2:
        raise ValueError(f"Expected combos of shape (N, 2), got {arr.shape}")
    return arr


def _splitmix64_next(state: int) -> tuple[int, int]:
    state = (state + 0x9E3779B97F4A7C15) & 0xFFFFFFFFFFFFFFFF
    z = state
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & 0xFFFFFFFFFFFFFFFF
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & 0xFFFFFFFFFFFFFFFF
    z = (z ^ (z >> 31)) & 0xFFFFFFFFFFFFFFFF
    return state, z


# ---------------------------------------------------------------------------
# Pure-Python / NumPy exact fallbacks
# ---------------------------------------------------------------------------


def _py_eval_batch(hands7: np.ndarray) -> np.ndarray:
    n = hands7.shape[0]
    out = np.empty((n,), dtype=np.int32)
    for i in range(n):
        out[i] = evaluate_hand(hands7[i].tolist())
    return out


def _py_river_matrices(
    board5: np.ndarray,
    oop_arr: np.ndarray,
    ip_arr: np.ndarray,
) -> tuple[np.ndarray, np.ndarray]:
    n0 = oop_arr.shape[0]
    n1 = ip_arr.shape[0]
    board_list = [int(c) for c in board5]
    board_set = set(board_list)
    if len(board_set) != 5 or any(c < 0 or c >= 52 for c in board_list):
        return np.zeros((n0, n1), dtype=np.float64), np.zeros((n0, n1), dtype=np.float64)

    s0 = np.zeros(n0, dtype=np.int64)
    v0 = np.zeros(n0, dtype=bool)
    for i in range(n0):
        c0, c1 = int(oop_arr[i, 0]), int(oop_arr[i, 1])
        if 0 <= c0 < 52 and 0 <= c1 < 52 and c0 != c1 and c0 not in board_set and c1 not in board_set:
            v0[i] = True
            s0[i] = evaluate_hand((c0, c1, *board_list))

    s1 = np.zeros(n1, dtype=np.int64)
    v1 = np.zeros(n1, dtype=bool)
    for j in range(n1):
        d0, d1 = int(ip_arr[j, 0]), int(ip_arr[j, 1])
        if 0 <= d0 < 52 and 0 <= d1 < 52 and d0 != d1 and d0 not in board_set and d1 not in board_set:
            v1[j] = True
            s1[j] = evaluate_hand((d0, d1, *board_list))

    o_c0 = oop_arr[:, 0:1]
    o_c1 = oop_arr[:, 1:2]
    i_c0 = ip_arr[None, :, 0]
    i_c1 = ip_arr[None, :, 1]
    overlap = (o_c0 == i_c0) | (o_c0 == i_c1) | (o_c1 == i_c0) | (o_c1 == i_c1)
    valid_pair = v0[:, None] & v1[None, :] & (~overlap)
    compat = valid_pair.astype(np.float64)

    diff = s0[:, None] - s1[None, :]
    win = np.where(diff > 0, 1.0, np.where(diff < 0, -1.0, 0.0))
    return compat, compat * win


def _py_turn_expected_matrices(
    board4: np.ndarray,
    oop_arr: np.ndarray,
    ip_arr: np.ndarray,
) -> tuple[np.ndarray, np.ndarray]:
    n0 = oop_arr.shape[0]
    n1 = ip_arr.shape[0]
    board_list = [int(c) for c in board4]
    board_set = set(board_list)
    if len(board_set) != 4 or any(c < 0 or c >= 52 for c in board_list):
        return np.zeros((n0, n1), dtype=np.float64), np.zeros((n0, n1), dtype=np.float64)

    rem = [c for c in range(52) if c not in board_set]
    card_to_ridx = {c: idx for idx, c in enumerate(rem)}

    s0 = np.zeros((n0, 48), dtype=np.int32)
    v0 = np.zeros(n0, dtype=bool)
    for i in range(n0):
        c0, c1 = int(oop_arr[i, 0]), int(oop_arr[i, 1])
        if 0 <= c0 < 52 and 0 <= c1 < 52 and c0 != c1 and c0 not in board_set and c1 not in board_set:
            v0[i] = True
            for r_idx, rc in enumerate(rem):
                if rc != c0 and rc != c1:
                    s0[i, r_idx] = evaluate_hand((c0, c1, *board_list, rc))

    s1 = np.zeros((n1, 48), dtype=np.int32)
    v1 = np.zeros(n1, dtype=bool)
    for j in range(n1):
        d0, d1 = int(ip_arr[j, 0]), int(ip_arr[j, 1])
        if 0 <= d0 < 52 and 0 <= d1 < 52 and d0 != d1 and d0 not in board_set and d1 not in board_set:
            v1[j] = True
            for r_idx, rc in enumerate(rem):
                if rc != d0 and rc != d1:
                    s1[j, r_idx] = evaluate_hand((d0, d1, *board_list, rc))

    compat = np.zeros((n0, n1), dtype=np.float64)
    ev_win = np.zeros((n0, n1), dtype=np.float64)
    for i in range(n0):
        if not v0[i]:
            continue
        c0, c1 = int(oop_arr[i, 0]), int(oop_arr[i, 1])
        ea0, ea1 = card_to_ridx[c0], card_to_ridx[c1]
        row_i = s0[i]
        for j in range(n1):
            if not v1[j]:
                continue
            d0, d1 = int(ip_arr[j, 0]), int(ip_arr[j, 1])
            if c0 == d0 or c0 == d1 or c1 == d0 or c1 == d1:
                continue
            compat[i, j] = 1.0
            row_j = s1[j]
            diff = (row_i > row_j).astype(np.int32) - (row_i < row_j).astype(np.int32)
            eb0, eb1 = card_to_ridx[d0], card_to_ridx[d1]
            total = int(diff.sum()) - int(diff[ea0]) - int(diff[ea1]) - int(diff[eb0]) - int(diff[eb1])
            ev_win[i, j] = total / 44.0

    return compat, ev_win


def _py_flop_expected_matrices(
    board3: np.ndarray,
    oop_arr: np.ndarray,
    ip_arr: np.ndarray,
    max_runouts: int,
    seed: int,
) -> tuple[np.ndarray, np.ndarray]:
    n0 = oop_arr.shape[0]
    n1 = ip_arr.shape[0]
    board_list = [int(c) for c in board3]
    board_set = set(board_list)
    if len(board_set) != 3 or any(c < 0 or c >= 52 for c in board_list):
        return np.zeros((n0, n1), dtype=np.float64), np.zeros((n0, n1), dtype=np.float64)

    rem = [c for c in range(52) if c not in board_set]
    pairs = [(rem[a], rem[b]) for a in range(49) for b in range(a + 1, 49)]
    total_pairs = len(pairs)  # 1176

    exact_mode = max_runouts <= 0 or max_runouts >= total_pairs
    k_count = total_pairs if exact_mode else max_runouts

    if not exact_mode:
        rng = seed & 0xFFFFFFFFFFFFFFFF
        for k in range(k_count):
            rng, val = _splitmix64_next(rng)
            pick = k + (val % (total_pairs - k))
            pairs[k], pairs[pick] = pairs[pick], pairs[k]
        pairs = pairs[:k_count]

    t_cards = np.array([p[0] for p in pairs], dtype=np.int32)
    r_cards = np.array([p[1] for p in pairs], dtype=np.int32)

    s0 = np.zeros((n0, k_count), dtype=np.int32)
    blk0 = np.zeros((n0, k_count), dtype=bool)
    v0 = np.zeros(n0, dtype=bool)
    for i in range(n0):
        c0, c1 = int(oop_arr[i, 0]), int(oop_arr[i, 1])
        if 0 <= c0 < 52 and 0 <= c1 < 52 and c0 != c1 and c0 not in board_set and c1 not in board_set:
            v0[i] = True
            blocked = (t_cards == c0) | (t_cards == c1) | (r_cards == c0) | (r_cards == c1)
            blk0[i] = blocked
            for k in range(k_count):
                if not blocked[k]:
                    tc, rc = pairs[k]
                    s0[i, k] = evaluate_hand((c0, c1, *board_list, tc, rc))

    s1 = np.zeros((n1, k_count), dtype=np.int32)
    blk1 = np.zeros((n1, k_count), dtype=bool)
    v1 = np.zeros(n1, dtype=bool)
    for j in range(n1):
        d0, d1 = int(ip_arr[j, 0]), int(ip_arr[j, 1])
        if 0 <= d0 < 52 and 0 <= d1 < 52 and d0 != d1 and d0 not in board_set and d1 not in board_set:
            v1[j] = True
            blocked = (t_cards == d0) | (t_cards == d1) | (r_cards == d0) | (r_cards == d1)
            blk1[j] = blocked
            for k in range(k_count):
                if not blocked[k]:
                    tc, rc = pairs[k]
                    s1[j, k] = evaluate_hand((d0, d1, *board_list, tc, rc))

    compat = np.zeros((n0, n1), dtype=np.float64)
    ev_win = np.zeros((n0, n1), dtype=np.float64)
    for i in range(n0):
        if not v0[i]:
            continue
        c0, c1 = int(oop_arr[i, 0]), int(oop_arr[i, 1])
        row_i = s0[i]
        b_i = blk0[i]
        for j in range(n1):
            if not v1[j]:
                continue
            d0, d1 = int(ip_arr[j, 0]), int(ip_arr[j, 1])
            if c0 == d0 or c0 == d1 or c1 == d0 or c1 == d1:
                continue
            compat[i, j] = 1.0
            valid_mask = ~(b_i | blk1[j])
            valid_cnt = int(valid_mask.sum())
            if valid_cnt > 0:
                ri = row_i[valid_mask]
                rj = s1[j, valid_mask]
                total = int((ri > rj).sum()) - int((ri < rj).sum())
                ev_win[i, j] = total / valid_cnt

    return compat, ev_win


# ---------------------------------------------------------------------------
# Public API
# ---------------------------------------------------------------------------


def native_eval_7card(cards: Sequence[int] | np.ndarray) -> int:
    """Evaluate a 5..7 card hand using the native kernel (or exact fallback)."""
    arr = np.ascontiguousarray(cards, dtype=np.int32)
    if arr.ndim != 1 or not (5 <= arr.shape[0] <= 7):
        raise ValueError(f"Expected 5..7 cards, got shape {arr.shape}")
    if _LIB is not None:
        score = int(
            _LIB.poketext_eval_7card(
                arr.ctypes.data_as(_INT32_PTR),
                ctypes.c_int32(arr.shape[0]),
            )
        )
        if score < 0:
            raise ValueError(f"Invalid card id in hand: {arr.tolist()}")
        return score
    return evaluate_hand(arr.tolist())


def native_eval_batch(hands7: np.ndarray | Sequence[Sequence[int]]) -> np.ndarray:
    """Evaluate a batch of 7-card hands of shape ``(N, 7)`` -> ``int32[N]`` scores."""
    if isinstance(hands7, np.ndarray):
        if hands7.size == 0:
            if (hands7.ndim == 2 and hands7.shape[1] == 7) or (
                hands7.ndim == 1 and hands7.shape[0] == 0
            ):
                return np.empty((0,), dtype=np.int32)
            raise ValueError(f"Expected hands7 of shape (N, 7), got {hands7.shape}")
        arr = np.ascontiguousarray(hands7, dtype=np.int32)
    else:
        if len(hands7) == 0:
            return np.empty((0,), dtype=np.int32)
        arr = np.ascontiguousarray(hands7, dtype=np.int32)

    if arr.ndim != 2 or arr.shape[1] != 7:
        raise ValueError(f"Expected hands7 of shape (N, 7), got {arr.shape}")

    if _LIB is not None:
        n_hands = arr.shape[0]
        out = np.empty((n_hands,), dtype=np.int32)
        _LIB.poketext_eval_batch(
            arr.ctypes.data_as(_INT32_PTR),
            ctypes.c_int32(n_hands),
            out.ctypes.data_as(_INT32_PTR),
        )
        return out

    return _py_eval_batch(arr)


def native_river_matrices(
    board5: Sequence[int] | np.ndarray,
    oop_combos: Sequence[tuple[int, int]] | np.ndarray,
    ip_combos: Sequence[tuple[int, int]] | np.ndarray,
) -> tuple[np.ndarray, np.ndarray]:
    """Compute exact ``(compat, win)`` float64 matrices of shape ``(n0, n1)`` on a 5-card River."""
    b_arr = _as_board(board5, 5)
    o_arr = _as_combos(oop_combos)
    i_arr = _as_combos(ip_combos)
    n0, n1 = o_arr.shape[0], i_arr.shape[0]
    if n0 == 0 or n1 == 0:
        return np.empty((n0, n1), dtype=np.float64), np.empty((n0, n1), dtype=np.float64)

    if _LIB is not None:
        compat = np.empty((n0, n1), dtype=np.float64)
        win = np.empty((n0, n1), dtype=np.float64)
        _LIB.poketext_river_matrices(
            b_arr.ctypes.data_as(_INT32_PTR),
            o_arr.ctypes.data_as(_INT32_PTR),
            ctypes.c_int32(n0),
            i_arr.ctypes.data_as(_INT32_PTR),
            ctypes.c_int32(n1),
            compat.ctypes.data_as(_DOUBLE_PTR),
            win.ctypes.data_as(_DOUBLE_PTR),
        )
        return compat, win

    return _py_river_matrices(b_arr, o_arr, i_arr)


def native_turn_expected_matrices(
    board4: Sequence[int] | np.ndarray,
    oop_combos: Sequence[tuple[int, int]] | np.ndarray,
    ip_combos: Sequence[tuple[int, int]] | np.ndarray,
) -> tuple[np.ndarray, np.ndarray]:
    """Compute exact 44-river-card ``(compat, ev_win)`` matrices of shape ``(n0, n1)`` on a Turn."""
    b_arr = _as_board(board4, 4)
    o_arr = _as_combos(oop_combos)
    i_arr = _as_combos(ip_combos)
    n0, n1 = o_arr.shape[0], i_arr.shape[0]
    if n0 == 0 or n1 == 0:
        return np.empty((n0, n1), dtype=np.float64), np.empty((n0, n1), dtype=np.float64)

    if _LIB is not None:
        compat = np.empty((n0, n1), dtype=np.float64)
        ev_win = np.empty((n0, n1), dtype=np.float64)
        _LIB.poketext_turn_expected_matrices(
            b_arr.ctypes.data_as(_INT32_PTR),
            o_arr.ctypes.data_as(_INT32_PTR),
            ctypes.c_int32(n0),
            i_arr.ctypes.data_as(_INT32_PTR),
            ctypes.c_int32(n1),
            compat.ctypes.data_as(_DOUBLE_PTR),
            ev_win.ctypes.data_as(_DOUBLE_PTR),
        )
        return compat, ev_win

    return _py_turn_expected_matrices(b_arr, o_arr, i_arr)


def native_flop_expected_matrices(
    board3: Sequence[int] | np.ndarray,
    oop_combos: Sequence[tuple[int, int]] | np.ndarray,
    ip_combos: Sequence[tuple[int, int]] | np.ndarray,
    max_runouts: int = 250,
    seed: int = 2026,
) -> tuple[np.ndarray, np.ndarray]:
    """Compute exact or SplitMix64-sampled ``(compat, ev_win)`` matrices on a 3-card Flop.

    Args:
        board3: 3 distinct flop card ints.
        oop_combos: OOP 2-card combos, shape ``(n0, 2)``.
        ip_combos: IP 2-card combos, shape ``(n1, 2)``.
        max_runouts: If ``<= 0`` or ``>= 1176``, enumerates all ``C(49, 2) = 1176``
            board pairs (exact 990-runout equity per valid matchup). Otherwise samples
            ``max_runouts`` distinct ``(turn, river)`` pairs deterministically via SplitMix64.
        seed: 64-bit unsigned seed for SplitMix64 sampling.
    """
    b_arr = _as_board(board3, 3)
    o_arr = _as_combos(oop_combos)
    i_arr = _as_combos(ip_combos)
    n0, n1 = o_arr.shape[0], i_arr.shape[0]
    if n0 == 0 or n1 == 0:
        return np.empty((n0, n1), dtype=np.float64), np.empty((n0, n1), dtype=np.float64)

    seed_u64 = int(seed) & 0xFFFFFFFFFFFFFFFF
    if _LIB is not None:
        compat = np.empty((n0, n1), dtype=np.float64)
        ev_win = np.empty((n0, n1), dtype=np.float64)
        _LIB.poketext_flop_expected_matrices(
            b_arr.ctypes.data_as(_INT32_PTR),
            o_arr.ctypes.data_as(_INT32_PTR),
            ctypes.c_int32(n0),
            i_arr.ctypes.data_as(_INT32_PTR),
            ctypes.c_int32(n1),
            ctypes.c_int32(int(max_runouts)),
            ctypes.c_uint64(seed_u64),
            compat.ctypes.data_as(_DOUBLE_PTR),
            ev_win.ctypes.data_as(_DOUBLE_PTR),
        )
        return compat, ev_win

    return _py_flop_expected_matrices(b_arr, o_arr, i_arr, int(max_runouts), seed_u64)


__all__ = [
    "NATIVE_AVAILABLE",
    "build_native_library",
    "get_library_path",
    "reload_native_library",
    "native_eval_7card",
    "native_eval_batch",
    "native_river_matrices",
    "native_turn_expected_matrices",
    "native_flop_expected_matrices",
]
