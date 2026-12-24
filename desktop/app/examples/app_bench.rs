//! Wall-clock benchmark of the desktop route table (developer tool, not shipped).
//!
//! Drives `api::route_raw`, the same entry point as `main.rs`, for the Arena A/B benchmark, the
//! Solver Lab GTO-vs-RNR comparison and the read-only GET routes. Every response is also written,
//! without its timing fields, to `<out.json>`, so two builds can be diffed for identical results.
//!
//! Usage: `cargo run -p poketext-desktop --release --example app_bench -- <out.json> [reps] [filter]`
#[allow(dead_code)]
#[path = "../src/api.rs"]
mod api;
#[allow(dead_code)]
#[path = "../src/heavy.rs"]
mod heavy;
#[allow(dead_code)]
#[path = "../src/quick_session.rs"]
mod quick_session;
#[allow(dead_code)]
#[path = "../src/updater.rs"]
mod updater;

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

const PLAYERS: usize = 60;

fn open(dir: &Path, name: &str) -> api::AppState {
    let db_path = dir.join(format!("{name}.db"));
    let services: Arc<dyn api::Services> = Arc::new(api::NativeServices::open(&db_path));
    api::AppState {
        services: Arc::new(RwLock::new(services)),
        settings_path: dir.join("settings.json"),
        screenshot_folder: Arc::new(Mutex::new(None)),
        database_path: Arc::new(Mutex::new(db_path)),
    }
}

fn call(state: &api::AppState, method: &str, path: &str, body: &Value) -> Value {
    let raw = if method == "POST" { body.to_string() } else { String::new() };
    let reply = api::route_raw(state, method, path, "", raw.as_bytes());
    assert_eq!(reply.status, 200, "{method} {path}: {}", reply.body);
    reply.body
}

/// Drop everything that is a measurement and not a result.
fn strip_timing(v: &mut Value) {
    match v {
        Value::Object(o) => {
            o.retain(|k, _| !k.contains("latency") && k != "avg_decision_ms" && k != "created_at");
            o.values_mut().for_each(strip_timing);
        }
        Value::Array(a) => a.iter_mut().for_each(strip_timing),
        _ => {}
    }
}

struct Report {
    filter: String,
    results: Map<String, Value>,
}

impl Report {
    /// `setup` runs untimed before each repetition.
    fn time<S>(&mut self, name: &str, reps: usize, mut setup: impl FnMut(usize) -> S, mut run: impl FnMut(&S) -> Value) {
        if !name.contains(&self.filter) {
            return;
        }
        let mut ms = Vec::with_capacity(reps);
        for rep in 0..reps {
            let s = setup(rep);
            let t = Instant::now();
            let mut last = run(&s);
            ms.push(t.elapsed().as_secs_f64() * 1000.0);
            strip_timing(&mut last);
            if let Some(first) = self.results.get(name) {
                assert!(*first == last, "{name}: repetition {rep} gave a different result");
            }
            self.results.insert(name.into(), last);
        }
        ms.sort_by(f64::total_cmp);
        println!("{name:<44} median {:>10.3} ms   best {:>10.3} ms   n={reps}", ms[reps / 2], ms[0]);
    }
}

fn hands(villains: usize) -> String {
    let mut out = String::new();
    for i in 0..villains * 2 {
        let v = i % villains;
        out.push_str(&format!(
            "PokerStars Hand #{}: Hold'em No Limit ($0.50/$1.00 USD) - 2026/01/01 12:00:00 ET\n\
             Table 'Bench' 2-max Seat #1 is the button\nSeat 1: Hero ($100 in chips)\nSeat 2: Villain{v:03} ($100 in chips)\n\
             Hero: posts small blind $0.50\nVillain{v:03}: posts big blind $1\n*** HOLE CARDS ***\nDealt to Hero [As Kd]\n\
             Hero: raises $2 to $3\nVillain{v:03}: calls $2\n*** FLOP *** [2c 7d Jh]\nVillain{v:03}: checks\nHero: bets $4\n\
             Villain{v:03}: folds\nUncalled bet ($4) returned to Hero\nHero collected $6 from pot\n*** SUMMARY ***\n\
             Total pot $6 | Rake $0\nBoard [2c 7d Jh]\n\n\n",
            1000 + i
        ));
    }
    out
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("usage: app_bench <out.json> [reps] [filter]"));
    let reps: usize = args.next().map_or(5, |s| s.parse().expect("reps"));
    let filter = args.next().unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("poketext_app_bench_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create bench dir");
    let mut report = Report { filter, results: Map::new() };

    // Warm-up: static tables, thread pool, page cache.
    let warm = open(&dir, "warm");
    call(&warm, "POST", "/v1/benchmarks/run", &json!({"opponent": "tag", "deals": 10}));

    for (opponent, deals) in [("calling_station", 40), ("calling_station", 80), ("tag", 40), ("tag", 80), ("lag", 80)] {
        for ab in [true, false] {
            let name = format!("arena {} {opponent} deals={deals}", if ab { "A/B" } else { "A only" });
            let body = json!({"opponent": opponent, "deals": deals, "seed": 2026, "ab_compare_rnr": ab});
            let tag = name.replace([' ', '/', '='], "_");
            report.time(&name, reps, |rep| open(&dir, &format!("{tag}{rep}")), |s| call(s, "POST", "/v1/benchmarks/run", &body));
        }
    }

    let bias = json!({"fold": 0.8, "call": 0.2, "raise": 0.0});
    let spots = [
        ("flop", json!({"board": "AsKd7c", "oop_range": "AA,KK,77,AKs,AQs,KQs,QJs,JTs,T9s,98s", "ip_range": "QQ,JJ,TT,99,AKo,AQo,AJs,KJs,QTs",
            "pot": 12, "effective_stack": 60, "bet_sizes": [0.33, 0.75], "rake_pct": 0.05, "rake_cap": 3, "iterations": 180})),
        ("turn", json!({"board": "KsQh7d3c", "oop_range": "KK,QQ,77,KQs,AKs,AQs,JTs,T9s,98s", "ip_range": "AA,JJ,TT,AKo,AQo,KJs,QJs,A7s",
            "pot": 18, "effective_stack": 54, "bet_sizes": [0.5, 1.0], "rake_pct": 0.05, "rake_cap": 3, "iterations": 200})),
        ("river", json!({"board": "QhJd8c4s2d", "oop_range": "QQ,JJ,88,44,AQs,KQs,T9s,76s,65s", "ip_range": "AA,KK,AQo,KQo,QJs,JTs,TT,99",
            "pot": 24, "effective_stack": 60, "bet_sizes": [0.5, 1.0], "rake_pct": 0.05, "rake_cap": 3, "iterations": 250})),
    ];
    // The presets above solve in a few ms; a wide range at the UI's iteration cap is the slow case.
    let wide = "22+,A2s+,K5s+,Q7s+,J7s+,T7s+,97s+,86s+,75s+,64s+,54s,A5o+,K9o+,Q9o+,J9o+,T9o";
    let wide_spots = spots.clone().map(|(street, mut body)| {
        body["oop_range"] = json!(wide);
        body["ip_range"] = json!(wide);
        body["iterations"] = json!(1000);
        (street, "wide", body)
    });
    for (street, kind, base) in spots.map(|(s, b)| (s, "preset", b)).into_iter().chain(wide_spots) {
        for compare in [true, false] {
            let mut body = base.clone();
            body["rnr_p"] = json!(0.5);
            body["villain_bias"] = bias.clone();
            body["compare_gto_vs_rnr"] = json!(compare);
            let name = format!("solver {street} {kind} RNR{}", if compare { " + GTO comparison" } else { "" });
            report.time(&name, reps * 8, |_| (), |_| call(&warm, "POST", "/v1/solve/spot", &body));
        }
    }

    let seed = |tag: &str| {
        let s = open(&dir, tag);
        let text = hands(PLAYERS);
        let mut offset = json!(0);
        while !offset.is_null() {
            let r = call(&s, "POST", "/v1/history/import", &json!({"text": text, "offset": offset, "limit": 40, "review_hero_decisions": false}));
            assert_eq!(r["failed"], 0, "{r}");
            offset = r["next_offset"].clone();
        }
        s
    };
    let roster = seed("roster");
    let n = call(&roster, "GET", "/v1/players", &Value::Null)["players"].as_array().map_or(0, Vec::len);
    assert_eq!(n, PLAYERS + 1);
    report.time(&format!("GET /v1/players ({n}) cold profiles"), reps * 4, |rep| {
        if rep == 0 {
            drop(open(&dir, "roster"));
        }
        open(&dir, "roster")
    }, |s| call(s, "GET", "/v1/players", &Value::Null));
    let encoded = |s: &api::AppState, path: &str| {
        let body = call(s, "GET", path, &Value::Null);
        std::hint::black_box(serde_json::to_vec(&body).expect("encode"));
        body
    };
    for path in ["/v1/players", "/v1/pool", "/v1/metrics", "/v1/health", "/v1/benchmarks", "/v1/vision/status"] {
        report.time(&format!("GET {path} warm, encoded"), reps * 40, |_| (), |_| encoded(&roster, path));
    }

    std::fs::write(&out, serde_json::to_vec_pretty(&Value::Object(report.results)).expect("encode")).expect("write results");
    let _ = std::fs::remove_dir_all(&dir);
}
