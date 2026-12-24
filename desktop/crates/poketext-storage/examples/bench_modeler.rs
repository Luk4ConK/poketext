//! Release-mode microbenchmark for `OpponentModeler` and `PoketextDb` hot paths.
//!
//! Run with:
//!   CARGO_TARGET_DIR=target-qd cargo run -p poketext-storage --example bench_modeler --release

use std::sync::Arc;
use std::time::Instant;

use poketext_core::{HandRecord, OpponentModel, TableRecord};
use poketext_storage::opponent::ARCHETYPES;
use poketext_storage::{default_table_record, OpponentModeler, PoketextDb};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde_json::{json, Value};

fn sample_action(probs: &[(&'static str, f64)], rng: &mut StdRng) -> &'static str {
    let r: f64 = rng.gen();
    let mut cum = 0.0;
    for (act, p) in &probs[..probs.len() - 1] {
        cum += p;
        if r <= cum {
            return act;
        }
    }
    probs[probs.len() - 1].0
}

fn populate_db(db: &PoketextDb, player_id: &str, num_hands: usize, seed: u64) -> f64 {
    populate_db_at_table(db, player_id, num_hands, seed, default_table_record("bench_tbl"))
}

fn populate_db_at_table(
    db: &PoketextDb,
    player_id: &str,
    num_hands: usize,
    seed: u64,
    table: TableRecord,
) -> f64 {
    db.upsert_table(&table).unwrap();
    let (_, nodes) = ARCHETYPES.iter().find(|(a, _)| *a == "GTO_Reg").unwrap();
    let pol = |nk: &str| nodes.iter().find(|(k, _)| *k == nk).unwrap().1;
    let mut rng = StdRng::seed_from_u64(seed);

    let t0 = Instant::now();
    for i in 0..num_hands {
        let mut actions: Vec<Value> = Vec::with_capacity(4);
        let pf_node = if i % 2 == 0 { "preflop_rfi" } else { "preflop_vs_open" };
        let pf_act = sample_action(pol(pf_node), &mut rng);
        actions.push(json!({
            "player_id": player_id,
            "street": "preflop",
            "node_key": pf_node,
            "action": pf_act,
            "bet_frac_pot": if pf_act == "raise" { 2.5 } else { 0.0 },
            "effective_spr": 20.0,
            "decision_time_ms": 650.0,
            "is_hero": false,
        }));
        let saw_flop = pf_act != "fold";
        let mut final_street = "preflop";
        let mut went_to_showdown = false;
        let mut board = Vec::new();
        if saw_flop {
            final_street = "flop";
            board = vec!["As".into(), "Kd".into(), "7c".into()];
            let fnk = if pf_act == "raise" { "flop_cbet" } else { "flop_vs_cbet" };
            let fa = sample_action(pol(fnk), &mut rng);
            actions.push(json!({
                "player_id": player_id,
                "street": "flop",
                "node_key": fnk,
                "action": fa,
                "bet_frac_pot": if fa == "bet" || fa == "raise" { 0.55 } else { 0.0 },
                "effective_spr": 6.0,
                "decision_time_ms": 700.0,
                "is_hero": false,
            }));
            if fa != "fold" {
                final_street = "turn";
                board.push("2s".into());
                let tnk = if fa == "bet" || fa == "raise" { "turn_barrel" } else { "turn_vs_bet" };
                let ta = sample_action(pol(tnk), &mut rng);
                actions.push(json!({
                    "player_id": player_id,
                    "street": "turn",
                    "node_key": tnk,
                    "action": ta,
                    "bet_frac_pot": if ta == "bet" || ta == "raise" { 0.75 } else { 0.0 },
                    "effective_spr": 3.0,
                    "decision_time_ms": 800.0,
                    "is_hero": false,
                }));
                if ta != "fold" {
                    final_street = "river";
                    board.push("9h".into());
                    let rnk = if ta == "bet" || ta == "raise" { "river_bet" } else { "river_vs_bet" };
                    let ra = sample_action(pol(rnk), &mut rng);
                    actions.push(json!({
                        "player_id": player_id,
                        "street": "river",
                        "node_key": rnk,
                        "action": ra,
                        "bet_frac_pot": if ra == "bet" || ra == "raise" { 0.85 } else { 0.0 },
                        "effective_spr": 1.5,
                        "decision_time_ms": 900.0,
                        "is_hero": false,
                    }));
                    if ra != "fold" {
                        went_to_showdown = true;
                    }
                }
            }
        }
        let net = rng.gen_range(-12.0..12.0);
        db.record_hand(&HandRecord {
            hand_id: format!("bh_{i}"),
            table_id: table.table_id.clone(),
            deal_id: i as i64,
            board,
            pot_bb: 12.0,
            rake_bb: 0.0,
            final_street: final_street.into(),
            went_to_showdown,
            hero_id: "hero".into(),
            villain_id: player_id.into(),
            hero_net_bb: net,
            all_in_ev_bb: net,
            aivat_net_bb: net,
            actions,
            showdowns: if went_to_showdown {
                Some(vec![json!({
                    "player_id": player_id,
                    "hole_cards": "QhQd",
                    "strength_bucket": "medium_value",
                    "final_bet_frac": 0.85,
                })])
            } else {
                None
            },
            saw_flop_players: Some(if saw_flop {
                vec!["hero".into(), player_id.into()]
            } else {
                vec![]
            }),
            won_showdown_players: Some(if went_to_showdown && i % 2 == 0 {
                vec![player_id.into()]
            } else {
                vec![]
            }),
        })
        .unwrap();
    }
    t0.elapsed().as_secs_f64() * 1e6 / num_hands as f64
}

fn bench_us(iters: usize, mut f: impl FnMut()) -> (f64, f64, f64) {
    // Warmup
    for _ in 0..200 {
        f();
    }
    let mut samples = Vec::with_capacity(iters);
    let t_all = Instant::now();
    for _ in 0..iters {
        let t = Instant::now();
        f();
        samples.push(t.elapsed().as_nanos() as f64 / 1000.0);
    }
    let total_us = t_all.elapsed().as_secs_f64() * 1e6 / iters as f64;
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = samples[samples.len() / 2];
    let p95 = samples[(samples.len() * 95) / 100];
    (total_us, p50, p95)
}

fn main() {
    let db = Arc::new(PoketextDb::open_memory().unwrap());
    let pid = "bench_villain";
    let record_us = populate_db(&db, pid, 1500, 2026);
    let modeler = OpponentModeler::new(db.clone());

    let iters = 5_000;
    let mut sink = 0.0f64;

    let (prof_mean, prof_p50, prof_p95) = bench_us(iters, || {
        let p = modeler.profile(pid).unwrap();
        sink += p.max_drift_score;
    });
    let (rnr_mean, rnr_p50, rnr_p95) = bench_us(iters, || {
        let g = modeler.rnr_guidance(pid, "flop_vs_cbet", None).unwrap();
        sink += g.rnr_p;
    });
    let (trait_rnr_mean, trait_rnr_p50, trait_rnr_p95) = bench_us(iters, || {
        let v = OpponentModel::get_rnr_guidance(&modeler, pid, "flop_vs_cbet");
        sink += v["rnr_p"].as_f64().unwrap_or(0.0);
    });
    let (trait_prof_mean, trait_prof_p50, trait_prof_p95) = bench_us(iters, || {
        let v = OpponentModel::get_profile(&modeler, pid);
        sink += v["max_drift_score"].as_f64().unwrap_or(0.0);
    });

    println!("=== poketext-storage OpponentModeler release benchmark (1500 hands in-memory DB, {iters} iters) ===");
    println!("record_hand       : mean={record_us:8.2} us/hand");
    println!("profile (typed)   : mean={prof_mean:8.2} us  p50={prof_p50:7.2} us  p95={prof_p95:7.2} us");
    println!("rnr_guidance      : mean={rnr_mean:8.2} us  p50={rnr_p50:7.2} us  p95={rnr_p95:7.2} us");
    println!("get_rnr_guidance  : mean={trait_rnr_mean:8.2} us  p50={trait_rnr_p50:7.2} us  p95={trait_rnr_p95:7.2} us");
    println!("get_profile (JSON): mean={trait_prof_mean:8.2} us  p50={trait_prof_p50:7.2} us  p95={trait_prof_p95:7.2} us");

    // Same workload at a 5% / 2bb raked table (rake-adjusted priors on every call).
    let db5 = Arc::new(PoketextDb::open_memory().unwrap());
    populate_db_at_table(
        &db5,
        pid,
        1500,
        2026,
        TableRecord { rake_pct: 0.05, rake_cap_bb: 2.0, ..default_table_record("bench_tbl") },
    );
    let modeler5 = OpponentModeler::new(db5.clone());
    let (prof5_mean, prof5_p50, prof5_p95) = bench_us(iters, || {
        let p = modeler5.profile(pid).unwrap();
        sink += p.max_drift_score;
    });
    let (rnr5_mean, rnr5_p50, rnr5_p95) = bench_us(iters, || {
        let g = modeler5.rnr_guidance(pid, "flop_vs_cbet", None).unwrap();
        sink += g.rnr_p;
    });
    println!("profile (5%/2bb)  : mean={prof5_mean:8.2} us  p50={prof5_p50:7.2} us  p95={prof5_p95:7.2} us");
    println!("rnr_guidance 5%   : mean={rnr5_mean:8.2} us  p50={rnr5_p50:7.2} us  p95={rnr5_p95:7.2} us");
    println!("(sink={sink:.4})");

    // The calls above repeat on unchanged data, so they can be answered from caches. These two cannot:
    // a fresh modeler computes the profile again, and a recorded hand changes the player's counters.
    let (fresh_mean, fresh_p50, fresh_p95) = bench_us(iters, || {
        let p = OpponentModeler::new(db.clone()).profile(pid).unwrap();
        std::hint::black_box(p.max_drift_score);
    });
    println!("profile, fresh modeler: mean={fresh_mean:8.2} us  p50={fresh_p50:7.2} us  p95={fresh_p95:7.2} us");
    let live = Arc::new(PoketextDb::open_memory().unwrap());
    populate_db(&live, pid, 1500, 2026);
    let live_modeler = OpponentModeler::new(live.clone());
    let mut n = 0u32;
    let (write_mean, write_p50, write_p95) = bench_us(iters, || {
        n += 1;
        live.record_hand(&HandRecord {
            hand_id: format!("live_{n}"),
            table_id: "bench_tbl".into(),
            hero_id: "hero".into(),
            villain_id: pid.into(),
            final_street: "preflop".into(),
            pot_bb: 1.5,
            actions: vec![json!({
                "player_id": pid, "street": "preflop", "node_key": "preflop_rfi", "action": "fold",
                "bet_frac_pot": 0.0, "effective_spr": 20.0, "decision_time_ms": 650.0, "is_hero": false,
            })],
            ..Default::default()
        })
        .unwrap();
        std::hint::black_box(live_modeler.profile(pid).unwrap().max_drift_score);
    });
    println!("record_hand + profile : mean={write_mean:8.2} us  p50={write_p50:7.2} us  p95={write_p95:7.2} us");
}
