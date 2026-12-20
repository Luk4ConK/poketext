// Native C++17 zero-dependency 64-bit poker hand evaluator and equity/showdown matrix kernel.
//
// Card encoding (identical to poketext.engine.cards):
//   card_id in 0..51
//   rank = card_id >> 2  (0='2', 1='3', ..., 8='T', 9='J', 10='Q', 11='K', 12='A')
//   suit = card_id & 3   (0='c', 1='d', 2='h', 3='s')
//
// Hand score encoding (bit-for-bit identical to poketext.engine.cards.evaluate_hand):
//   (category << 20) | (r0 << 16) | (r1 << 12) | (r2 << 8) | (r3 << 4) | r4
//   categories:
//     0 = High Card, 1 = One Pair, 2 = Two Pair, 3 = Three of a Kind,
//     4 = Straight, 5 = Flush, 6 = Full House, 7 = Four of a Kind, 8 = Straight Flush

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <vector>

#if defined(_WIN32)
#define POKETEXT_API extern "C" __declspec(dllexport)
#else
#define POKETEXT_API extern "C" __attribute__((visibility("default")))
#endif

namespace {

struct EvalTables {
    int8_t straight_high[8192];
    int32_t top5[8192];

    constexpr EvalTables() : straight_high{}, top5{} {
        for (uint32_t mask = 0; mask < 8192u; ++mask) {
            int8_t best = -1;
            for (int top = 12; top >= 4; --top) {
                const uint32_t pattern = 0x1Fu << (top - 4);
                if ((mask & pattern) == pattern) {
                    best = static_cast<int8_t>(top);
                    break;
                }
            }
            if (best == -1 && (mask & 0x100Fu) == 0x100Fu) {
                best = 3;  // Wheel A-2-3-4-5 -> high card '5' (rank 3)
            }
            straight_high[mask] = best;

            int found[5] = {0, 0, 0, 0, 0};
            int cnt = 0;
            for (int r = 12; r >= 0; --r) {
                if (mask & (1u << r)) {
                    found[cnt++] = r;
                    if (cnt == 5) {
                        break;
                    }
                }
            }
            top5[mask] = (found[0] << 16)
                       | (found[1] << 12)
                       | (found[2] << 8)
                       | (found[3] << 4)
                       | found[4];
        }
    }
};

static constexpr EvalTables kTables{};

static inline int highest_bit(uint32_t mask) noexcept {
#if defined(__GNUC__) || defined(__clang__)
    return mask ? (31 - __builtin_clz(mask)) : 0;
#else
    int r = 12;
    while (r > 0 && !(mask & (1u << r))) {
        --r;
    }
    return r;
#endif
}

struct HandState {
    uint32_t suit_masks[4];
    uint32_t suit_counts;  // 4 nibbles initialized to 0x3333; bit 3 of nibble s is set iff count[s] >= 5
    uint32_t m1;
    uint32_t m2;
    uint32_t m3;
    uint32_t m4;
};

static inline HandState empty_state() noexcept {
    return HandState{{0u, 0u, 0u, 0u}, 0x3333u, 0u, 0u, 0u, 0u};
}

static inline void add_card(HandState& st, int32_t card) noexcept {
    const uint32_t bit = 1u << static_cast<uint32_t>(card >> 2);
    const uint32_t suit = static_cast<uint32_t>(card & 3);
    st.suit_masks[suit] |= bit;
    st.suit_counts += (1u << (suit << 2));
    st.m4 |= (st.m3 & bit);
    st.m3 |= (st.m2 & bit);
    st.m2 |= (st.m1 & bit);
    st.m1 |= bit;
}

static inline int32_t eval_state(const HandState& st) noexcept {
    // 1. Flush / Straight Flush (single-instruction flush detection via SWAR nibble overflow at 8)
    uint32_t flush_mask = 0u;
    const uint32_t fc = st.suit_counts & 0x8888u;
    if (fc) {
#if defined(__GNUC__) || defined(__clang__)
        const uint32_t fs = static_cast<uint32_t>(__builtin_ctz(fc)) >> 2;
#else
        const uint32_t fs = (fc & 0x0008u) ? 0u : ((fc & 0x0080u) ? 1u : ((fc & 0x0800u) ? 2u : 3u));
#endif
        flush_mask = st.suit_masks[fs];
        const int8_t sf_high = kTables.straight_high[flush_mask];
        if (sf_high >= 0) {
            return (8 << 20) | (static_cast<int32_t>(sf_high) << 16);
        }
    }

    // 2. Four of a kind
    if (st.m4) {
        const int quads = highest_bit(st.m4);
        const uint32_t rem = st.m1 ^ st.m4;
        const int kicker = highest_bit(rem);
        return (7 << 20) | (quads << 16) | (kicker << 12);
    }

    // 3. Full house (3+2 or 3+3)
    if (st.m3) {
        const int top_trip = highest_bit(st.m3);
        const uint32_t pair_or_trip2 = st.m2 ^ (1u << top_trip);
        if (pair_or_trip2) {
            const int second_rank = highest_bit(pair_or_trip2);
            return (6 << 20) | (top_trip << 16) | (second_rank << 12);
        }
    }

    // 4. Flush
    if (flush_mask) {
        return (5 << 20) | kTables.top5[flush_mask];
    }

    // 5. Straight
    const int8_t straight_high = kTables.straight_high[st.m1];
    if (straight_high >= 0) {
        return (4 << 20) | (static_cast<int32_t>(straight_high) << 16);
    }

    // 6. Three of a kind
    if (st.m3) {
        const int t = highest_bit(st.m3);
        uint32_t sm = st.m1 ^ st.m3;
        const int k1 = highest_bit(sm);
        sm ^= (1u << k1);
        const int k2 = highest_bit(sm);
        return (3 << 20) | (t << 16) | (k1 << 12) | (k2 << 8);
    }

    // 7 & 8. Two pair / One pair
    if (st.m2) {
        const int p1 = highest_bit(st.m2);
        const uint32_t rem_p = st.m2 ^ (1u << p1);
        if (rem_p) {
            const int p2 = highest_bit(rem_p);
            const uint32_t km = st.m1 ^ (1u << p1) ^ (1u << p2);
            const int kicker = highest_bit(km);
            return (2 << 20) | (p1 << 16) | (p2 << 12) | (kicker << 8);
        }
        uint32_t sm = st.m1 ^ st.m2;
        const int k1 = highest_bit(sm);
        sm ^= (1u << k1);
        const int k2 = highest_bit(sm);
        sm ^= (1u << k2);
        const int k3 = highest_bit(sm);
        return (1 << 20) | (p1 << 16) | (k1 << 12) | (k2 << 8) | (k3 << 4);
    }

    // 9. High card
    return kTables.top5[st.m1];
}

static inline int32_t eval_add1(HandState st, int32_t c0) noexcept {
    add_card(st, c0);
    return eval_state(st);
}

static inline int32_t eval_add2(HandState st, int32_t c0, int32_t c1) noexcept {
    add_card(st, c0);
    add_card(st, c1);
    return eval_state(st);
}

static inline bool valid_card(int32_t c) noexcept {
    return static_cast<uint32_t>(c) < 52u;
}

static inline uint64_t splitmix64(uint64_t& state) noexcept {
    uint64_t z = (state += 0x9E3779B97F4A7C15ULL);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    return z ^ (z >> 31);
}

static inline int32_t sign_diff(int32_t a, int32_t b) noexcept {
    return static_cast<int32_t>(a > b) - static_cast<int32_t>(a < b);
}

static inline int32_t sum_sign_diff(
    const int32_t* __restrict a,
    const int32_t* __restrict b,
    int32_t len) noexcept {
    int32_t wins = 0;
    int32_t losses = 0;
    for (int32_t k = 0; k < len; ++k) {
        wins += static_cast<int32_t>(a[k] > b[k]);
        losses += static_cast<int32_t>(a[k] < b[k]);
    }
    return wins - losses;
}

}  // namespace

POKETEXT_API int32_t poketext_eval_7card(const int32_t* cards, int32_t n_cards) {
    if (cards == nullptr || n_cards < 5 || n_cards > 7) {
        return -1;
    }
    HandState st = empty_state();
    for (int32_t i = 0; i < n_cards; ++i) {
        const int32_t c = cards[i];
        if (!valid_card(c)) {
            return -1;
        }
        add_card(st, c);
    }
    return eval_state(st);
}

POKETEXT_API void poketext_eval_batch(
    const int32_t* hands7,
    int32_t n_hands,
    int32_t* out_scores) {
    if (hands7 == nullptr || out_scores == nullptr || n_hands <= 0) {
        return;
    }
    for (int32_t i = 0; i < n_hands; ++i) {
        const int32_t* h = hands7 + static_cast<std::size_t>(i) * 7u;
        HandState st = empty_state();
        add_card(st, h[0]);
        add_card(st, h[1]);
        add_card(st, h[2]);
        add_card(st, h[3]);
        add_card(st, h[4]);
        add_card(st, h[5]);
        add_card(st, h[6]);
        out_scores[i] = eval_state(st);
    }
}

POKETEXT_API void poketext_river_matrices(
    const int32_t* board5,
    const int32_t* oop_combos,
    int32_t n0,
    const int32_t* ip_combos,
    int32_t n1,
    double* out_compat,
    double* out_win) {
    if (board5 == nullptr || oop_combos == nullptr || ip_combos == nullptr ||
        out_compat == nullptr || out_win == nullptr || n0 <= 0 || n1 <= 0) {
        return;
    }

    uint64_t board_mask = 0ULL;
    HandState board_state = empty_state();
    for (int k = 0; k < 5; ++k) {
        const int32_t c = board5[k];
        if (!valid_card(c)) {
            std::memset(out_compat, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
            std::memset(out_win, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
            return;
        }
        board_mask |= (1ULL << c);
        add_card(board_state, c);
    }

    std::vector<int32_t> s0(static_cast<std::size_t>(n0), 0);
    std::vector<uint64_t> m0(static_cast<std::size_t>(n0), 0ULL);
    std::vector<uint8_t> v0(static_cast<std::size_t>(n0), 0u);
    for (int32_t i = 0; i < n0; ++i) {
        const int32_t c0 = oop_combos[2 * i];
        const int32_t c1 = oop_combos[2 * i + 1];
        if (valid_card(c0) && valid_card(c1) && c0 != c1) {
            const uint64_t cm = (1ULL << c0) | (1ULL << c1);
            if ((cm & board_mask) == 0ULL) {
                m0[i] = cm;
                v0[i] = 1u;
                s0[i] = eval_add2(board_state, c0, c1);
            }
        }
    }

    std::vector<int32_t> s1(static_cast<std::size_t>(n1), 0);
    std::vector<uint64_t> m1(static_cast<std::size_t>(n1), 0ULL);
    std::vector<uint8_t> v1(static_cast<std::size_t>(n1), 0u);
    for (int32_t j = 0; j < n1; ++j) {
        const int32_t d0 = ip_combos[2 * j];
        const int32_t d1 = ip_combos[2 * j + 1];
        if (valid_card(d0) && valid_card(d1) && d0 != d1) {
            const uint64_t cm = (1ULL << d0) | (1ULL << d1);
            if ((cm & board_mask) == 0ULL) {
                m1[j] = cm;
                v1[j] = 1u;
                s1[j] = eval_add2(board_state, d0, d1);
            }
        }
    }

    for (int32_t i = 0; i < n0; ++i) {
        const std::size_t row_off = static_cast<std::size_t>(i) * static_cast<std::size_t>(n1);
        double* compat_row = out_compat + row_off;
        double* win_row = out_win + row_off;
        if (!v0[i]) {
            std::memset(compat_row, 0, static_cast<std::size_t>(n1) * sizeof(double));
            std::memset(win_row, 0, static_cast<std::size_t>(n1) * sizeof(double));
            continue;
        }
        const uint64_t mask_i = m0[i];
        const int32_t score_i = s0[i];
        for (int32_t j = 0; j < n1; ++j) {
            if (v1[j] && ((mask_i & m1[j]) == 0ULL)) {
                compat_row[j] = 1.0;
                const int32_t score_j = s1[j];
                win_row[j] = (score_i > score_j) ? 1.0 : ((score_i < score_j) ? -1.0 : 0.0);
            } else {
                compat_row[j] = 0.0;
                win_row[j] = 0.0;
            }
        }
    }
}

POKETEXT_API void poketext_turn_expected_matrices(
    const int32_t* board4,
    const int32_t* oop_combos,
    int32_t n0,
    const int32_t* ip_combos,
    int32_t n1,
    double* out_compat,
    double* out_ev_win) {
    if (board4 == nullptr || oop_combos == nullptr || ip_combos == nullptr ||
        out_compat == nullptr || out_ev_win == nullptr || n0 <= 0 || n1 <= 0) {
        return;
    }

    uint64_t board_mask = 0ULL;
    HandState board_state = empty_state();
    for (int k = 0; k < 4; ++k) {
        const int32_t c = board4[k];
        if (!valid_card(c) || (board_mask & (1ULL << c))) {
            std::memset(out_compat, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
            std::memset(out_ev_win, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
            return;
        }
        board_mask |= (1ULL << c);
        add_card(board_state, c);
    }

    int32_t rem[48];
    int32_t card_to_ridx[52];
    for (int c = 0; c < 52; ++c) {
        card_to_ridx[c] = -1;
    }
    int n_rem = 0;
    for (int32_t c = 0; c < 52; ++c) {
        if ((board_mask & (1ULL << c)) == 0ULL) {
            card_to_ridx[c] = n_rem;
            rem[n_rem++] = c;
        }
    }
    if (n_rem != 48) {
        std::memset(out_compat, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
        std::memset(out_ev_win, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
        return;
    }

    // Precompute s0[i * 48 + r] and s1[j * 48 + r] using incremental 6-card HandState.
    std::vector<int32_t> s0(static_cast<std::size_t>(n0) * 48u, 0);
    std::vector<uint64_t> m0(static_cast<std::size_t>(n0), 0ULL);
    std::vector<int32_t> ex0_a(static_cast<std::size_t>(n0), 0);
    std::vector<int32_t> ex0_b(static_cast<std::size_t>(n0), 0);
    std::vector<uint8_t> v0(static_cast<std::size_t>(n0), 0u);

    for (int32_t i = 0; i < n0; ++i) {
        const int32_t c0 = oop_combos[2 * i];
        const int32_t c1 = oop_combos[2 * i + 1];
        if (!valid_card(c0) || !valid_card(c1) || c0 == c1) {
            continue;
        }
        const uint64_t cm = (1ULL << c0) | (1ULL << c1);
        if ((cm & board_mask) != 0ULL) {
            continue;
        }
        m0[i] = cm;
        ex0_a[i] = card_to_ridx[c0];
        ex0_b[i] = card_to_ridx[c1];
        v0[i] = 1u;

        HandState st6 = board_state;
        add_card(st6, c0);
        add_card(st6, c1);
        int32_t* row = s0.data() + static_cast<std::size_t>(i) * 48u;
        for (int r = 0; r < 48; ++r) {
            const int32_t rc = rem[r];
            row[r] = (rc == c0 || rc == c1) ? 0 : eval_add1(st6, rc);
        }
    }

    std::vector<int32_t> s1(static_cast<std::size_t>(n1) * 48u, 0);
    std::vector<uint64_t> m1(static_cast<std::size_t>(n1), 0ULL);
    std::vector<int32_t> ex1_a(static_cast<std::size_t>(n1), 0);
    std::vector<int32_t> ex1_b(static_cast<std::size_t>(n1), 0);
    std::vector<uint8_t> v1(static_cast<std::size_t>(n1), 0u);

    for (int32_t j = 0; j < n1; ++j) {
        const int32_t d0 = ip_combos[2 * j];
        const int32_t d1 = ip_combos[2 * j + 1];
        if (!valid_card(d0) || !valid_card(d1) || d0 == d1) {
            continue;
        }
        const uint64_t cm = (1ULL << d0) | (1ULL << d1);
        if ((cm & board_mask) != 0ULL) {
            continue;
        }
        m1[j] = cm;
        ex1_a[j] = card_to_ridx[d0];
        ex1_b[j] = card_to_ridx[d1];
        v1[j] = 1u;

        HandState st6 = board_state;
        add_card(st6, d0);
        add_card(st6, d1);
        int32_t* row = s1.data() + static_cast<std::size_t>(j) * 48u;
        for (int r = 0; r < 48; ++r) {
            const int32_t rc = rem[r];
            row[r] = (rc == d0 || rc == d1) ? 0 : eval_add1(st6, rc);
        }
    }

    // Exact 44-river-card expectation via branchless 48-element sum minus the 4 distinct blocked cards.
    for (int32_t i = 0; i < n0; ++i) {
        const std::size_t out_off = static_cast<std::size_t>(i) * static_cast<std::size_t>(n1);
        double* compat_row = out_compat + out_off;
        double* ev_row = out_ev_win + out_off;
        if (!v0[i]) {
            std::memset(compat_row, 0, static_cast<std::size_t>(n1) * sizeof(double));
            std::memset(ev_row, 0, static_cast<std::size_t>(n1) * sizeof(double));
            continue;
        }
        const uint64_t mask_i = m0[i];
        const int32_t ea0 = ex0_a[i];
        const int32_t ea1 = ex0_b[i];
        const int32_t* row_i = s0.data() + static_cast<std::size_t>(i) * 48u;

        for (int32_t j = 0; j < n1; ++j) {
            if (!v1[j] || ((mask_i & m1[j]) != 0ULL)) {
                compat_row[j] = 0.0;
                ev_row[j] = 0.0;
                continue;
            }
            compat_row[j] = 1.0;
            const int32_t* row_j = s1.data() + static_cast<std::size_t>(j) * 48u;
            int32_t sum = sum_sign_diff(row_i, row_j, 48);
            const int32_t eb0 = ex1_a[j];
            const int32_t eb1 = ex1_b[j];
            sum -= sign_diff(row_i[ea0], row_j[ea0]);
            sum -= sign_diff(row_i[ea1], row_j[ea1]);
            sum -= sign_diff(row_i[eb0], row_j[eb0]);
            sum -= sign_diff(row_i[eb1], row_j[eb1]);
            ev_row[j] = static_cast<double>(sum) / 44.0;
        }
    }
}

POKETEXT_API void poketext_flop_expected_matrices(
    const int32_t* board3,
    const int32_t* oop_combos,
    int32_t n0,
    const int32_t* ip_combos,
    int32_t n1,
    int32_t max_runouts,
    uint64_t seed,
    double* out_compat,
    double* out_ev_win) {
    if (board3 == nullptr || oop_combos == nullptr || ip_combos == nullptr ||
        out_compat == nullptr || out_ev_win == nullptr || n0 <= 0 || n1 <= 0) {
        return;
    }

    uint64_t board_mask = 0ULL;
    HandState board_state = empty_state();
    for (int k = 0; k < 3; ++k) {
        const int32_t c = board3[k];
        if (!valid_card(c) || (board_mask & (1ULL << c))) {
            std::memset(out_compat, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
            std::memset(out_ev_win, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
            return;
        }
        board_mask |= (1ULL << c);
        add_card(board_state, c);
    }

    int32_t rem[49];
    int n_rem = 0;
    for (int32_t c = 0; c < 52; ++c) {
        if ((board_mask & (1ULL << c)) == 0ULL) {
            rem[n_rem++] = c;
        }
    }
    if (n_rem != 49) {
        std::memset(out_compat, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
        std::memset(out_ev_win, 0, static_cast<std::size_t>(n0) * n1 * sizeof(double));
        return;
    }

    // Build all C(49, 2) = 1176 unordered (turn, river) pairs.
    constexpr int32_t kTotalPairs = 1176;
    struct RunoutPair {
        int32_t t;
        int32_t r;
    };
    RunoutPair pairs[kTotalPairs];
    int32_t p_cnt = 0;
    for (int a = 0; a < 49; ++a) {
        for (int b = a + 1; b < 49; ++b) {
            pairs[p_cnt++] = RunoutPair{rem[a], rem[b]};
        }
    }

    const bool exact_mode = (max_runouts <= 0 || max_runouts >= kTotalPairs);
    const int32_t K = exact_mode ? kTotalPairs : max_runouts;

    if (!exact_mode) {
        uint64_t rng = seed;
        for (int32_t k = 0; k < K; ++k) {
            const uint64_t span = static_cast<uint64_t>(kTotalPairs - k);
            const int32_t pick = k + static_cast<int32_t>(splitmix64(rng) % span);
            std::swap(pairs[k], pairs[pick]);
        }
    }

    // Build card -> runout index lists (max 48 per card) and pair -> runout index lookup.
    // Used for exact O(1)-branch inclusion-exclusion over colliding runouts.
    std::array<std::array<int16_t, 48>, 52> card_runouts{};
    std::array<int32_t, 52> card_runout_len{};
    std::array<std::array<int16_t, 52>, 52> pair_to_k;
    for (int a = 0; a < 52; ++a) {
        pair_to_k[a].fill(-1);
    }
    for (int32_t k = 0; k < K; ++k) {
        const int32_t t = pairs[k].t;
        const int32_t r = pairs[k].r;
        card_runouts[t][card_runout_len[t]++] = static_cast<int16_t>(k);
        card_runouts[r][card_runout_len[r]++] = static_cast<int16_t>(k);
        pair_to_k[t][r] = static_cast<int16_t>(k);
        pair_to_k[r][t] = static_cast<int16_t>(k);
    }

    auto precompute_side = [&](
        const int32_t* combos,
        int32_t n_side,
        std::vector<int32_t>& scores,
        std::vector<uint64_t>& masks,
        std::vector<uint8_t>& valids) {
        scores.assign(static_cast<std::size_t>(n_side) * static_cast<std::size_t>(K), 0);
        masks.assign(static_cast<std::size_t>(n_side), 0ULL);
        valids.assign(static_cast<std::size_t>(n_side), 0u);

        for (int32_t idx = 0; idx < n_side; ++idx) {
            const int32_t c0 = combos[2 * idx];
            const int32_t c1 = combos[2 * idx + 1];
            if (!valid_card(c0) || !valid_card(c1) || c0 == c1) {
                continue;
            }
            const uint64_t cm = (1ULL << c0) | (1ULL << c1);
            if ((cm & board_mask) != 0ULL) {
                continue;
            }
            masks[idx] = cm;
            valids[idx] = 1u;

            HandState st5 = board_state;
            add_card(st5, c0);
            add_card(st5, c1);
            int32_t* row = scores.data() + static_cast<std::size_t>(idx) * static_cast<std::size_t>(K);

            if (exact_mode) {
                // Incremental turn-outer / river-inner evaluation matching pairs[0..1175] order.
                int32_t k = 0;
                for (int a = 0; a < 49; ++a) {
                    const int32_t tc = rem[a];
                    if (tc == c0 || tc == c1) {
                        k += (48 - a);
                        continue;
                    }
                    HandState st6 = st5;
                    add_card(st6, tc);
                    for (int b = a + 1; b < 49; ++b) {
                        const int32_t rc = rem[b];
                        row[k++] = (rc == c0 || rc == c1) ? 0 : eval_add1(st6, rc);
                    }
                }
            } else {
                for (int32_t k = 0; k < K; ++k) {
                    const int32_t tc = pairs[k].t;
                    const int32_t rc = pairs[k].r;
                    if (tc == c0 || tc == c1 || rc == c0 || rc == c1) {
                        row[k] = 0;
                    } else {
                        row[k] = eval_add2(st5, tc, rc);
                    }
                }
            }
        }
    };

    std::vector<int32_t> s0, s1;
    std::vector<uint64_t> m0, m1;
    std::vector<uint8_t> v0, v1;
    precompute_side(oop_combos, n0, s0, m0, v0);
    precompute_side(ip_combos, n1, s1, m1, v1);

    for (int32_t i = 0; i < n0; ++i) {
        const std::size_t out_off = static_cast<std::size_t>(i) * static_cast<std::size_t>(n1);
        double* compat_row = out_compat + out_off;
        double* ev_row = out_ev_win + out_off;
        if (!v0[i]) {
            std::memset(compat_row, 0, static_cast<std::size_t>(n1) * sizeof(double));
            std::memset(ev_row, 0, static_cast<std::size_t>(n1) * sizeof(double));
            continue;
        }

        const uint64_t mask_i = m0[i];
        const int32_t c0 = oop_combos[2 * i];
        const int32_t c1 = oop_combos[2 * i + 1];
        const int32_t* row_i = s0.data() + static_cast<std::size_t>(i) * static_cast<std::size_t>(K);

        const int16_t* list_c0 = card_runouts[c0].data();
        const int32_t len_c0 = card_runout_len[c0];
        const int16_t* list_c1 = card_runouts[c1].data();
        const int32_t len_c1 = card_runout_len[c1];
        const int16_t k_c0_c1 = pair_to_k[c0][c1];

        for (int32_t j = 0; j < n1; ++j) {
            if (!v1[j] || ((mask_i & m1[j]) != 0ULL)) {
                compat_row[j] = 0.0;
                ev_row[j] = 0.0;
                continue;
            }
            compat_row[j] = 1.0;

            const int32_t d0 = ip_combos[2 * j];
            const int32_t d1 = ip_combos[2 * j + 1];
            const int32_t* row_j = s1.data() + static_cast<std::size_t>(j) * static_cast<std::size_t>(K);

            // Exact inclusion-exclusion over the 4 distinct blocked cards {c0, c1, d0, d1}:
            // Since every runout has only 2 cards, all 3-way and 4-way intersections are empty.
            int32_t sum = sum_sign_diff(row_i, row_j, K);
            int32_t valid = K - len_c0 - len_c1 - card_runout_len[d0] - card_runout_len[d1];

            for (int32_t m = 0; m < len_c0; ++m) {
                const int32_t k = list_c0[m];
                sum -= sign_diff(row_i[k], row_j[k]);
            }
            for (int32_t m = 0; m < len_c1; ++m) {
                const int32_t k = list_c1[m];
                sum -= sign_diff(row_i[k], row_j[k]);
            }
            const int16_t* list_d0 = card_runouts[d0].data();
            const int32_t len_d0 = card_runout_len[d0];
            for (int32_t m = 0; m < len_d0; ++m) {
                const int32_t k = list_d0[m];
                sum -= sign_diff(row_i[k], row_j[k]);
            }
            const int16_t* list_d1 = card_runouts[d1].data();
            const int32_t len_d1 = card_runout_len[d1];
            for (int32_t m = 0; m < len_d1; ++m) {
                const int32_t k = list_d1[m];
                sum -= sign_diff(row_i[k], row_j[k]);
            }

            const int16_t inter[6] = {
                k_c0_c1,
                pair_to_k[c0][d0],
                pair_to_k[c0][d1],
                pair_to_k[c1][d0],
                pair_to_k[c1][d1],
                pair_to_k[d0][d1],
            };
            for (int m = 0; m < 6; ++m) {
                const int32_t k = inter[m];
                if (k >= 0) {
                    sum += sign_diff(row_i[k], row_j[k]);
                    ++valid;
                }
            }

            ev_row[j] = (valid > 0) ? (static_cast<double>(sum) / static_cast<double>(valid)) : 0.0;
        }
    }
}
