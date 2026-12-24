use poketext_core::cards::{card_from_str, ALL_COMBOS};
use poketext_engine::native::{
    evaluate_batch, flop_expected_matrices, river_matrices, turn_expected_matrices,
};
use poketext_engine::postflop_solver::{DepthLimitedPostflopSolver, PostflopDepthLimitedConfig};
use poketext_engine::ranges::HandRange;
use poketext_engine::subgame_cfr::{RiverDCFRSolver, RiverSolverConfig};
use poketext_core::cards::card_to_str;
use poketext_core::schema::{ActionEvent, ActionType, GameState, LegalAction, SeatState, Street};
use poketext_core::Decider;
use poketext_engine::preflop::PreflopEngine;
use poketext_engine::router::HybridDecisionRouter;
use rand::{rngs::StdRng, seq::SliceRandom, SeedableRng};
use std::hint::black_box;
use std::time::Instant;
/// Process CPU time (user + kernel, all threads) in seconds. Under machine contention wall time
/// mostly measures waiting; CPU time measures the work (use RAYON_NUM_THREADS=1 for A/B runs).
#[cfg(windows)]
fn cpu_seconds() -> f64 {
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        lo: u32,
        hi: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(
            process: isize,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    let (mut c, mut e, mut k, mut u) = Default::default();
    // SAFETY: plain Win32 call writing four FILETIME out-parameters we own.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) };
    if ok == 0 {
        return f64::NAN;
    }
    let t = |f: FileTime| ((f.hi as u64) << 32 | f.lo as u64) as f64 * 1e-7;
    t(k) + t(u)
}
#[cfg(not(windows))]
fn cpu_seconds() -> f64 {
    f64::NAN
}
/// Print average wall / CPU time and the best single run, which is the robust number on a busy
/// host. `engine-bench <substring>` runs only the matching rows.
fn measure(name: &str, mut work: impl FnMut()) {
    if std::env::args().nth(1).is_some_and(|f| !name.contains(&f)) {
        return;
    }
    work();
    let start = Instant::now();
    let cpu0 = cpu_seconds();
    // At least 5 runs and 0.5 s of CPU, so the 15.6 ms CPU-clock tick stays below ~3%.
    let mut runs = 0u32;
    let mut best = f64::INFINITY;
    while runs < 5 || (cpu_seconds() - cpu0 < 0.5 && runs < 100_000) {
        let t = Instant::now();
        work();
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
        runs += 1;
    }
    let n = f64::from(runs);
    let cpu = (cpu_seconds() - cpu0) * 1000.0 / n;
    println!(
        "{name}: {:.3} ms avg ({runs} warmed runs), cpu {cpu:.3} ms, best {best:.3} ms",
        start.elapsed().as_secs_f64() * 1000.0 / n
    );
}
fn main() {
    let hand = [
        card_from_str("As").unwrap(),
        card_from_str("Ks").unwrap(),
        card_from_str("Qs").unwrap(),
        card_from_str("Js").unwrap(),
        card_from_str("Ts").unwrap(),
        card_from_str("2c").unwrap(),
        card_from_str("3d").unwrap(),
    ];
    let hands = vec![hand; 50_000];
    black_box(evaluate_batch(black_box(&hands)));
    let start = Instant::now();
    let cpu0 = cpu_seconds();
    let mut runs = 0usize;
    while runs < 5 || (cpu_seconds() - cpu0 < 0.5 && runs < 100_000) {
        black_box(evaluate_batch(black_box(&hands)));
        runs += 1;
    }
    let hands_per_second = (hands.len() * runs) as f64 / start.elapsed().as_secs_f64();
    let per_cpu_second = (hands.len() * runs) as f64 / (cpu_seconds() - cpu0);
    println!(
        "7-card evaluation: {:.2}M hands/s, cpu {:.2}M hands/cpu-s",
        hands_per_second / 1_000_000.0,
        per_cpu_second / 1_000_000.0
    );

    let b5 = ["As", "Kd", "7s", "4c", "2s"].map(|s| card_from_str(s).unwrap());
    let b4 = ["Js", "9s", "5d", "2c"].map(|s| card_from_str(s).unwrap());
    let b3 = ["As", "Ks", "2d"].map(|s| card_from_str(s).unwrap());
    let combos = |board: &[u8]| -> Vec<_> {
        ALL_COMBOS
            .iter()
            .copied()
            .filter(|c| !board.contains(&c.0) && !board.contains(&c.1))
            .take(100)
            .collect()
    };
    let c5 = combos(&b5);
    let c4 = combos(&b4);
    let c3 = combos(&b3);
    measure("river 100x100", || {
        black_box(river_matrices(&b5, &c5, &c5).unwrap());
    });
    measure("turn 100x100", || {
        black_box(turn_expected_matrices(&b4, &c4, &c4).unwrap());
    });
    measure("flop 100x100 sampled/180", || {
        black_box(flop_expected_matrices(&b3, &c3, &c3, 180, 2026).unwrap());
    });
    measure("flop 100x100 exact", || {
        black_box(flop_expected_matrices(&b3, &c3, &c3, 0, 2026).unwrap());
    });

    // Full DCFR solves with a fixed iteration count (target 0, generous budget) so the
    // timing measures a constant amount of work.
    let river_solver = RiverDCFRSolver::new(RiverSolverConfig {
        iterations: 200,
        target_exploitability_pct: 0.0,
        check_every: 50,
        time_budget_ms: 60_000,
        max_combos_per_side: 120,
        ..Default::default()
    });
    let oop_r = HandRange::from_notation("22+,A2s+,K9s+,QTs+,JTs,T9s,98s,ATo+,KJo+", b5).unwrap();
    let ip_r = HandRange::from_notation("55+,A8s+,KTs+,QJs,AJo+,KQo", b5).unwrap();
    measure("river solve 120x120 200it", || {
        black_box(
            river_solver
                .solve(
                    &b5, &oop_r, &ip_r, 20.0, 80.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None,
                    None,
                )
                .unwrap(),
        );
    });
    let pf = DepthLimitedPostflopSolver::new(PostflopDepthLimitedConfig {
        turn_iterations: 120,
        flop_iterations: 80,
        flop_runouts: 180,
        target_exploitability_pct: 0.0,
        time_budget_ms: 60_000,
        cache_capacity: 0,
        enable_two_street_turn: false,
        ..Default::default()
    });
    let oop_t = HandRange::from_notation("22+,A2s+,K9s+,QTs+,JTs,T9s,98s,ATo+,KJo+", b4).unwrap();
    let ip_t = HandRange::from_notation("55+,A8s+,KTs+,QJs,AJo+,KQo", b4).unwrap();
    measure("turn solve 100x100 120it (1-street)", || {
        black_box(
            pf.solve_turn(
                &b4, &oop_t, &ip_t, 20.0, 80.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None,
                None, None,
            )
            .unwrap(),
        );
    });
    let pf_2s_12 = DepthLimitedPostflopSolver::new(PostflopDepthLimitedConfig {
        turn_iterations: 80,
        target_exploitability_pct: 0.0,
        time_budget_ms: 60_000,
        cache_capacity: 0,
        enable_two_street_turn: true,
        turn_river_runouts: 12,
        turn_two_street_max_combos: 50,
        ..Default::default()
    });
    measure("turn 2-street (12 runouts, 50x50, 80it)", || {
        black_box(
            pf_2s_12
                .solve_turn(
                    &b4, &oop_t, &ip_t, 20.0, 80.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None,
                    None, None,
                )
                .unwrap(),
        );
    });
    let pf_2s_44 = DepthLimitedPostflopSolver::new(PostflopDepthLimitedConfig {
        turn_iterations: 100,
        target_exploitability_pct: 0.0,
        time_budget_ms: 60_000,
        cache_capacity: 0,
        enable_two_street_turn: true,
        turn_river_runouts: 44,
        turn_two_street_max_combos: 40,
        ..Default::default()
    });
    measure("turn 2-street (exact 44 runouts, 40x40, 100it)", || {
        black_box(
            pf_2s_44
                .solve_turn(
                    &b4, &oop_t, &ip_t, 20.0, 80.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None,
                    None, None,
                )
                .unwrap(),
        );
    });
    let oop_f = HandRange::from_notation("22+,A2s+,K9s+,QTs+,JTs,T9s,98s,ATo+,KJo+", b3).unwrap();
    let ip_f = HandRange::from_notation("55+,A8s+,KTs+,QJs,AJo+,KQo", b3).unwrap();
    measure("flop solve 100x100 80it (no cache)", || {
        black_box(
            pf.solve_flop(
                &b3, &oop_f, &ip_f, 20.0, 80.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None,
                None, None, "bench",
            )
            .unwrap(),
        );
    });
    let pf_flop_default = DepthLimitedPostflopSolver::new(PostflopDepthLimitedConfig {
        time_budget_ms: 60_000,
        cache_capacity: 0,
        ..Default::default()
    });
    measure("flop solve default (200it, 240r, no cache)", || {
        black_box(
            pf_flop_default
                .solve_flop(
                    &b3, &oop_f, &ip_f, 20.0, 80.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None,
                    None, None, "bench",
                )
                .unwrap(),
        );
    });

    // Preflop lookups: 6-max BTN open after three folds, and BB facing a UTG open, for one combo
    // of every canonical hand (338 decisions per run).
    let mut classes: Vec<(u8, u8)> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for c in ALL_COMBOS.iter() {
        if seen.insert(poketext_core::cards::canonical_hand_name(c.0, c.1)) {
            classes.push(*c);
        }
    }
    let six = |hero: i64, actions: Vec<ActionEvent>, legal: Vec<LegalAction>, hole: (u8, u8)| {
        let mut seats: Vec<SeatState> = (0..6).map(|i| SeatState::new(i, format!("p{i}"), 100.0)).collect();
        for (id, amt) in [(1usize, 0.5), (2, 1.0)] {
            seats[id].stack -= amt;
            seats[id].committed_street = amt;
            seats[id].committed_total = amt;
        }
        for a in &actions {
            if a.action == ActionType::Fold {
                seats[a.seat as usize].in_hand = false;
            } else {
                let s = &mut seats[a.seat as usize];
                let add = a.amount - s.committed_street;
                s.stack -= add;
                s.committed_street = a.amount;
                s.committed_total += add;
            }
        }
        let mut g = GameState::new(
            "bench",
            Street::Preflop,
            hero,
            0,
            [card_to_str(hole.0).unwrap(), card_to_str(hole.1).unwrap()],
            vec![],
            seats,
        );
        g.actions = actions;
        g.legal_actions = legal;
        g.rake_pct = 0.05;
        g
    };
    let fold = |seat| ActionEvent { street: Street::Preflop, seat, action: ActionType::Fold, amount: 0.0 };
    let rfi_states: Vec<GameState> = classes
        .iter()
        .map(|h| {
            six(
                0,
                vec![fold(3), fold(4), fold(5)],
                vec![
                    LegalAction::new(ActionType::Fold, 0.0, 0.0),
                    LegalAction::new(ActionType::Call, 1.0, 1.0),
                    LegalAction::new(ActionType::Raise, 2.0, 100.0),
                ],
                *h,
            )
        })
        .collect();
    let vs_open_states: Vec<GameState> = classes
        .iter()
        .map(|h| {
            six(
                2,
                vec![
                    ActionEvent { street: Street::Preflop, seat: 3, action: ActionType::Raise, amount: 2.5 },
                    fold(4),
                    fold(5),
                    fold(0),
                    fold(1),
                ],
                vec![
                    LegalAction::new(ActionType::Fold, 0.0, 0.0),
                    LegalAction::new(ActionType::Call, 2.5, 2.5),
                    LegalAction::new(ActionType::Raise, 4.0, 100.0),
                ],
                *h,
            )
        })
        .collect();
    let mut engine = PreflopEngine::default();
    measure("preflop evaluate 338 decisions", || {
        for s in rfi_states.iter().chain(&vs_open_states) {
            black_box(engine.evaluate(black_box(s), 0.0, None).unwrap());
        }
    });
    // The same decisions without building the owned maps and strings of `PreflopDecision`.
    measure("preflop lookup 338 decisions (no allocation)", || {
        for s in rfi_states.iter().chain(&vs_open_states) {
            black_box(engine.lookup(black_box(s), 0.0, None).unwrap());
        }
    });
    // The headline evaluator row repeats one hand; these are 50,000 different ones.
    let mut rng = StdRng::seed_from_u64(7);
    let mut deck: [u8; 52] = std::array::from_fn(|i| i as u8);
    let random_hands: Vec<[u8; 7]> = (0..50_000)
        .map(|_| {
            let (hand, _) = deck.partial_shuffle(&mut rng, 7);
            std::array::from_fn(|i| hand[i])
        })
        .collect();
    measure("7-card evaluation, 50k random hands", || {
        black_box(evaluate_batch(black_box(&random_hands)));
    });
    // Full router decisions (default configuration, solve caches off so every run solves).
    for (name, line) in [
        ("flop", "MATCHSTATE:0:12:r300c/:QhQd|/AsKd7c"),
        ("turn", "MATCHSTATE:0:12:r300c/cc/:QhQd|/AsKd7c/2s"),
        ("river", "MATCHSTATE:0:12:r300c/cc/cc/:QhQd|/AsKd7c/2s/9h"),
    ] {
        let mut state = poketext_engine::acpc::parse_acpc_matchstate_default(line).unwrap();
        // Iteration-bound, not time-bound: the solve stops on its target or iteration count.
        state.time_budget_ms = 600_000;
        let router = HybridDecisionRouter::with_config(
            RiverSolverConfig {
                time_budget_ms: 60_000,
                ..Default::default()
            },
            PostflopDepthLimitedConfig {
                cache_capacity: 0,
                ..Default::default()
            },
            "argmax",
            7,
            60,
        );
        measure(&format!("router decide {name} (default config)"), || {
            black_box(router.decide(black_box(&state)).unwrap());
        });
    }
}
