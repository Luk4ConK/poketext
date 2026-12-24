//! Release benchmark for the hand-history pipeline: parser throughput, disk SQLite ingest,
//! chunked end-to-end import (exactly the request loop of `app.js`), opponent roster and study replay.
//!
//! Run with: `cargo run -p poketext-study --example bench_ingest --release [-- <label filter>]`

#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::Instant;

use common::{StubDecider, GG_ANTE_STRADDLE, GG_SHOWDOWN, PS_SHOWDOWN, PS_SIDE_POT, PS_SITTING_OUT};
use parking_lot::Mutex;
use poketext_core::{HandRecord, HandStore, OpponentModel, Result, TableRecord};
use poketext_storage::{default_table_record, OpponentModeler, PoketextDb};
use poketext_study::history::importer::{import_hand_histories, replay_hand, ImportOptions};
use poketext_study::history::parser::{parse_hand, parse_hand_histories, split_hands};
use poketext_study::study::replay::reconstruct_street_actions;
use poketext_study::study::service_helpers::{build_create_payload, evaluate_decision, review_record};
use poketext_study::study::service::{StudyService, STUDY_SEED};
use poketext_tables::CustomTableManager;
use serde_json::{json, Value};

const REPS: usize = 7;

fn export(n: usize) -> String {
    let templates = [
        (PS_SHOWDOWN, "254123456789"),
        (GG_ANTE_STRADDLE, "RC1234567890"),
        (GG_SHOWDOWN, "RC2234567891"),
        (PS_SIDE_POT, "254999000111"),
        (PS_SITTING_OUT, "254333000777"),
    ];
    (0..n)
        .map(|i| {
            let (t, id) = templates[i % 5];
            t.replace(id, &format!("{}{:09}", i % 5 + 1, i))
        })
        .collect::<Vec<_>>()
        .join("\n\n\n")
}

/// Median and minimum milliseconds of the runs (`setup` is not timed).
fn bench<S, T>(label: &str, units: usize, mut setup: impl FnMut() -> S, mut f: impl FnMut(&mut S) -> T) {
    if std::env::args().nth(1).is_some_and(|flt| !label.contains(&flt)) {
        return;
    }
    // The end-to-end sections are seconds long: fewer repetitions are enough.
    let reps = if label.starts_with("e2e") { 3 } else { REPS };
    let mut ms: Vec<f64> = (0..reps)
        .map(|_| {
            let mut s = setup();
            let t = Instant::now();
            std::hint::black_box(f(&mut s));
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    let med = ms[reps / 2];
    println!(
        "{label:<46} median={med:9.2} ms  min={:9.2} ms  {:9.2} us/unit  {:10.0} units/s",
        ms[0],
        med * 1e3 / units as f64,
        units as f64 / med * 1e3
    );
}

/// Collects the exact `HandRecord`s the simulator persists.
#[derive(Default)]
struct Capture(Mutex<Vec<HandRecord>>);

impl HandStore for Capture {
    fn upsert_table(&self, _: &TableRecord) -> Result<()> {
        Ok(())
    }
    fn record_hand(&self, rec: &HandRecord) -> Result<()> {
        self.0.lock().push(rec.clone());
        Ok(())
    }
}

fn captured_records(text: &str) -> Vec<HandRecord> {
    let cap = Arc::new(Capture::default());
    let mgr = CustomTableManager::new(Arc::new(StubDecider), None, None, Some(cap.clone()), STUDY_SEED);
    let svc = StudyService::new(mgr, Some(Arc::new(PoketextDb::open_memory().unwrap())));
    for h in &parse_hand_histories(text).0 {
        assert_eq!(replay_hand(&svc, h, &ImportOptions::default()).unwrap()["status"], "imported");
    }
    let v = std::mem::take(&mut *cap.0.lock());
    v
}

struct DiskDb {
    db: Option<Arc<PoketextDb>>,
    dir: tempfile::TempDir,
}

fn disk() -> DiskDb {
    let dir = tempfile::tempdir().unwrap();
    let db = Some(Arc::new(PoketextDb::open(dir.path().join("bench.db")).unwrap()));
    DiskDb { db, dir }
}

impl DiskDb {
    fn db(&self) -> &Arc<PoketextDb> {
        self.db.as_ref().unwrap()
    }
    /// Close (checkpointing the WAL) so a run pays for getting the data into the main file.
    fn close(&mut self) {
        self.db = None;
        assert!(self.dir.path().join("bench.db").exists());
    }
}

fn import_all(svc: &StudyService, text: &str, limit: usize) -> usize {
    let (mut offset, mut imported) = (0u64, 0usize);
    loop {
        let r = import_hand_histories(svc, &json!({"text": text, "offset": offset, "limit": limit})).unwrap();
        imported += r["imported"].as_u64().unwrap() as usize;
        match r["next_offset"].as_u64() {
            Some(n) => offset = n,
            None => return imported,
        }
    }
}

fn draft() -> Value {
    json!({
        "street": "flop", "initial_board": ["Ks", "7d", "2c"], "initial_pot_bb": 6.5,
        "small_blind": 0.5, "big_blind": 1.0, "button_seat": 2, "hero_seat": 2,
        "seats": [
            {"player_id": "A", "status": "active", "stack_bb": 97.0, "street_bet_bb": 4.0},
            {"player_id": "B", "status": "folded", "stack_bb": 97.0, "street_bet_bb": 0.0},
            {"player_id": "H", "status": "active", "stack_bb": 97.0, "street_bet_bb": 0.0, "hole_cards": ["Ah", "Kd"]},
        ],
    })
}

fn main() {
    let text5k = export(5_000);
    let text2k = export(2_000);
    let _ = parse_hand(PS_SHOWDOWN);

    println!("=== bench_ingest ({REPS} runs, 3 for e2e, {} threads) ===", std::thread::available_parallelism().map_or(1, usize::from));
    bench("split_hands 5000", 5_000, || (), |_| split_hands(&text5k).len());
    let chunks = split_hands(&text5k);
    bench("parse_hand x5000 (one thread)", 5_000, || (), |_| {
        chunks.iter().map(|c| parse_hand(c).unwrap().actions.len()).sum::<usize>()
    });
    bench("parse_hand_histories 5000", 5_000, || (), |_| parse_hand_histories(&text5k).0.len());

    let recs = captured_records(&text2k);
    assert_eq!(recs.len(), 2_000);
    bench("disk record_hand loop 2000 (+close)", 2_000, disk, |d| {
        for r in &recs {
            d.db().record_hand(r).unwrap();
        }
        d.close();
    });

    bench("disk record_hands_batch 2000, 40/batch (+close)", 2_000, disk, |d| {
        for chunk in recs.chunks(40) {
            d.db().record_hands_batch(chunk).unwrap();
        }
        d.close();
    });
    bench("disk record_hands_batch 2000 at once (+close)", 2_000, disk, |d| {
        assert_eq!(d.db().record_hands_batch(&recs).unwrap(), 2_000);
        d.close();
    });

    let svc_on = |d: &DiskDb| StudyService::with_decider(Arc::new(StubDecider), None, None, Some(d.db().clone()));
    bench("e2e import 2000 hands, 40/chunk (disk)", 2_000, || { let d = disk(); (svc_on(&d), d) }, |(s, _)| {
        assert_eq!(import_all(s, &text2k, 40), 2_000);
    });
    // Same wiring as `app/src/api.rs`: the simulator asks the modeler for every seat's profile.
    let text400 = export(400);
    bench("e2e app-wired import 400 hands, 40/chunk", 400, || {
        let d = disk();
        let model = Arc::new(OpponentModeler::new(d.db().clone()));
        (StudyService::with_decider(Arc::new(StubDecider), None, Some(model), Some(d.db().clone())), d)
    }, |(s, _)| assert_eq!(import_all(s, &text400, 40), 400));
    let d = disk();
    let svc = svc_on(&d);
    import_all(&svc, &text2k, 40);
    bench("e2e re-import 2000 duplicates, 40/chunk", 2_000, || (), |_| import_all(&svc, &text2k, 40));

    // Roster: 50 tracked players built from the captured records.
    let d = disk();
    for i in 0..50 {
        d.db().upsert_table(&default_table_record(format!("t{i}"))).unwrap();
        for (j, r) in recs.iter().take(100).enumerate() {
            let (hero, villain) = (format!("{}_{i}", r.hero_id), format!("v{i}"));
            let rename = |p: &str| if p == r.hero_id { hero.clone() } else { villain.clone() };
            let mut r2 = r.clone();
            r2.hand_id = format!("r{i}_{j}");
            r2.table_id = format!("t{i}");
            r2.hero_id = "hero".into();
            r2.villain_id = villain.clone();
            for a in r2.actions.iter_mut().chain(r2.showdowns.iter_mut().flatten()) {
                a["player_id"] = json!(if a["player_id"] == json!(r.hero_id) { "hero".into() } else { rename(a["player_id"].as_str().unwrap()) });
            }
            r2.saw_flop_players = None;
            r2.won_showdown_players = None;
            d.db().record_hand(&r2).unwrap();
        }
    }
    let modeler = OpponentModeler::new(d.db().clone());
    let roster_path = d.dir.path().join("bench.db");
    bench("roster: list_players x100", 100, || (), |_| {
        (0..100).map(|_| d.db().list_players().unwrap().as_array().unwrap().len()).sum::<usize>()
    });
    bench("roster: list_players + 51 get_profile, x20", 20, || (), |_| {
        for _ in 0..20 {
            for p in d.db().list_players().unwrap().as_array().unwrap() {
                std::hint::black_box(OpponentModel::get_profile(&modeler, p["player_id"].as_str().unwrap()));
            }
        }
    });
    bench("roster: bulk_player_profiles x20 (warm, typed)", 20, || (), |_| {
        for _ in 0..20 {
            std::hint::black_box(modeler.bulk_player_profiles().unwrap());
        }
    });
    bench("roster: bulk_player_profiles_json x20 (warm)", 20, || (), |_| {
        for _ in 0..20 {
            std::hint::black_box(modeler.bulk_player_profiles_json().unwrap());
        }
    });
    bench("roster: 51 per-player profiles (cold reopen)", 51, || {
        let cold_db = Arc::new(PoketextDb::open(&roster_path).unwrap());
        let cold_m = OpponentModeler::new(cold_db.clone());
        (cold_db, cold_m)
    }, |(cold_db, cold_m)| {
        for p in cold_db.list_players().unwrap().as_array().unwrap() {
            std::hint::black_box(cold_m.profile(p["player_id"].as_str().unwrap()).unwrap());
        }
    });
    bench("roster: bulk_player_profiles (cold reopen)", 51, || {
        let cold_db = Arc::new(PoketextDb::open(&roster_path).unwrap());
        OpponentModeler::new(cold_db)
    }, |cold_m| {
        std::hint::black_box(cold_m.bulk_player_profiles().unwrap().len())
    });

    let mut n = 0;
    bench("live table: 200 x (record_hand + 2 get_profile)", 200, || (), |_| {
        for r in &recs[..200] {
            n += 1;
            let r2 = HandRecord { hand_id: format!("live{n}"), ..r.clone() };
            d.db().record_hand(&r2).unwrap();
            std::hint::black_box(OpponentModel::get_profile(&modeler, &r.hero_id));
            std::hint::black_box(OpponentModel::get_profile(&modeler, &r.villain_id));
        }
    });

    let d = disk();
    let svc = StudyService::with_decider(Arc::new(StubDecider), Some(Arc::new(StubDecider)), None, Some(d.db().clone()));
    let dr = draft();
    bench("replay_to_decision x1000", 1_000, || (), |_| {
        for _ in 0..1_000 {
            let (s, _) = svc.replay_to_decision(&dr).unwrap();
            svc.manager.remove_session(s["session_id"].as_str().unwrap());
        }
    });
    bench("review_spot x1000 (disk journal)", 1_000, || (), |_| {
        for _ in 0..1_000 {
            svc.review_spot(&dr, &json!({"action": "call"}), "screenshot", "", "").unwrap();
        }
    });
    let seats = dr["seats"].as_array().unwrap();
    bench("pure: build payload + reconstruct x1000", 1_000, || (), |_| {
        for _ in 0..1_000 {
            std::hint::black_box(build_create_payload(&dr, "s").unwrap());
            std::hint::black_box(reconstruct_street_actions(seats, 2, 2, "flop", 0.5, false).unwrap());
        }
    });
    let (sess, _) = svc.replay_to_decision(&dr).unwrap();
    let act = json!({"action": "call"});
    bench("pure: evaluate_decision + review_record x1000", 1_000, || (), |_| {
        for _ in 0..1_000 {
            let (spot, adv, cmp) = evaluate_decision(&sess, &act).unwrap();
            std::hint::black_box(review_record("s", "r", &spot, &adv, &cmp, &act, ""));
        }
    });
    bench("list_study_reviews(500) x10", 10, || (), |_| {
        for _ in 0..10 {
            std::hint::black_box(d.db().list_study_reviews(500, None).unwrap());
        }
    });
    bench("study_summary x10", 10, || (), |_| {
        for _ in 0..10 {
            std::hint::black_box(d.db().study_summary().unwrap());
        }
    });
    bench("list_reviews(500) x10", 10, || (), |_| {
        for _ in 0..10 {
            std::hint::black_box(svc.list_reviews(500, None).unwrap());
        }
    });
    let journal_path = d.dir.path().join("bench.db");
    bench("journal: cold study_summary", 1, || PoketextDb::open(&journal_path).unwrap(), |cold| {
        std::hint::black_box(cold.study_summary().unwrap())
    });
    bench("journal: cold list_study_reviews(500)", 1, || PoketextDb::open(&journal_path).unwrap(), |cold| {
        std::hint::black_box(cold.list_study_reviews(500, None).unwrap())
    });
    bench("journal: cold list_reviews(500)", 1, || {
        let cold = Arc::new(PoketextDb::open(&journal_path).unwrap());
        StudyService::with_decider(Arc::new(StubDecider), None, None, Some(cold))
    }, |cold_svc| {
        std::hint::black_box(cold_svc.list_reviews(500, None).unwrap())
    });
}
