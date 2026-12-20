//! Large-scale fundamentals sweep (Track B). Run in release/fuzz profile, e.g.
//!
//! ```text
//! cargo run -p poketext-engine --profile fuzz --bin fundamentals-sweep -- \
//!     --seed 20261220 --river 4000 --turn 2000 --flop 1000 --router 2000 --preflop \
//!     --max-combos 80 --extra-every 4 --out reports/track_b_sweep.json
//! ```
//!
//! Every spot `i` of a street uses `StdRng::seed_from_u64(seed ^ street_tag << 40 ^ i)`, so any
//! single violating spot can be replayed in isolation with `--only <street>:<i>`.
use poketext_core::schema::Street;
use poketext_engine::audit::{
    audit_preflop_grid, audit_router, audit_router_instance, audit_spot, random_spot, AuditReport,
    AuditSolverConfig,
};
use rand::rngs::StdRng;
use rand::SeedableRng;
use rayon::prelude::*;
use serde_json::json;
use std::time::Instant;

struct Args {
    seed: u64,
    river: usize,
    turn: usize,
    flop: usize,
    router: usize,
    preflop: bool,
    max_combos: usize,
    extra_every: usize,
    out: Option<String>,
    only: Option<(Street, usize)>,
}

fn parse() -> Args {
    let mut a = Args {
        seed: 20_261_220,
        river: 0,
        turn: 0,
        flop: 0,
        router: 0,
        preflop: false,
        max_combos: 80,
        extra_every: 4,
        out: None,
        only: None,
    };
    let v: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    let num = |s: &str| s.parse::<usize>().expect("numeric argument");
    while i < v.len() {
        let next = v.get(i + 1).cloned().unwrap_or_default();
        match v[i].as_str() {
            "--seed" => a.seed = next.parse().expect("seed"),
            "--river" => a.river = num(&next),
            "--turn" => a.turn = num(&next),
            "--flop" => a.flop = num(&next),
            "--router" => a.router = num(&next),
            "--max-combos" => a.max_combos = num(&next),
            "--extra-every" => a.extra_every = num(&next).max(1),
            "--out" => a.out = Some(next),
            "--only" => {
                let (s, n) = next.split_once(':').expect("--only street:index");
                a.only = Some((Street::parse(s).expect("street"), num(n)));
            }
            "--preflop" => {
                a.preflop = true;
                i += 1;
                continue;
            }
            other => panic!("unknown argument {other}"),
        }
        i += 2;
    }
    a
}

fn street_tag(s: Street) -> u64 {
    match s {
        Street::Preflop => 0,
        Street::Flop => 1,
        Street::Turn => 2,
        Street::River => 3,
    }
}

fn spot_rng(seed: u64, street: Street, i: usize) -> StdRng {
    StdRng::seed_from_u64(seed ^ (street_tag(street) << 40) ^ i as u64)
}

fn run_street(a: &Args, street: Street, count: usize) -> AuditReport {
    let cfg = AuditSolverConfig::new(a.max_combos);
    let t = Instant::now();
    let report = (0..count)
        .into_par_iter()
        .map(|i| {
            let mut rng = spot_rng(a.seed, street, i);
            let spot = random_spot(&mut rng, street);
            let mut r = AuditReport::default();
            audit_spot(&cfg, &spot, &mut rng, i % a.extra_every == 0, &mut r);
            // Tag examples with the replay index.
            for c in r.checks.values_mut() {
                for e in &mut c.examples {
                    *e = format!("[{}:{i}] {e}", street.as_str());
                }
            }
            r
        })
        .reduce(AuditReport::default, AuditReport::merge);
    eprintln!(
        "{}: {count} spots in {:.1}s, {} violations",
        street.as_str(),
        t.elapsed().as_secs_f64(),
        report.total_violations()
    );
    report
}

fn main() {
    let a = parse();
    let t0 = Instant::now();
    if let Some((street, i)) = a.only {
        let cfg = AuditSolverConfig::new(a.max_combos);
        let mut rng = spot_rng(a.seed, street, i);
        let spot = random_spot(&mut rng, street);
        println!("{}", spot.describe());
        println!("oop: {:?}", spot.oop.weights);
        println!("ip: {:?}", spot.ip.weights);
        let mut r = AuditReport::default();
        audit_spot(&cfg, &spot, &mut rng, i % a.extra_every == 0, &mut r);
        println!("{}", serde_json::to_string_pretty(&r.to_json()).unwrap());
        return;
    }
    let mut total = AuditReport::default();
    let mut sections = serde_json::Map::new();
    for (street, count) in [
        (Street::River, a.river),
        (Street::Turn, a.turn),
        (Street::Flop, a.flop),
    ] {
        if count > 0 {
            let r = run_street(&a, street, count);
            sections.insert(street.as_str().into(), r.to_json());
            total = total.merge(r);
        }
    }
    if a.router > 0 {
        let t = Instant::now();
        // Per-street chunks of 50 decisions, one router (own RNG/metrics) per chunk.
        let jobs: Vec<(Street, usize)> = [Street::Flop, Street::Turn, Street::River]
            .into_iter()
            .flat_map(|s| (0..a.router.div_ceil(50)).map(move |c| (s, c)))
            .collect();
        let r = jobs
            .into_par_iter()
            .map(|(street, chunk)| {
                let sampling = if chunk % 2 == 0 { "mixed" } else { "argmax" };
                let router = audit_router_instance(a.max_combos, a.seed ^ chunk as u64, sampling);
                let mut r = AuditReport::default();
                let n = 50.min(a.router - chunk * 50);
                audit_router(
                    &router,
                    street,
                    a.seed ^ (street_tag(street) << 40) ^ (chunk as u64 * 1_000_003),
                    n,
                    &mut r,
                );
                r
            })
            .reduce(AuditReport::default, AuditReport::merge);
        eprintln!(
            "router: {} decisions/street in {:.1}s, {} violations",
            a.router,
            t.elapsed().as_secs_f64(),
            r.total_violations()
        );
        sections.insert("router".into(), r.to_json());
        total = total.merge(r);
    }
    if a.preflop {
        let t = Instant::now();
        let (r, opens) = audit_preflop_grid(&[2, 3, 4, 5, 6, 7, 8, 9]);
        eprintln!(
            "preflop grid in {:.1}s, {} violations",
            t.elapsed().as_secs_f64(),
            r.total_violations()
        );
        let mut j = r.to_json();
        j["open_frequency"] = json!(opens);
        sections.insert("preflop".into(), j);
        total = total.merge(r);
    }
    let out = json!({
        "seed": a.seed,
        "max_combos": a.max_combos,
        "extra_every": a.extra_every,
        "counts": {"river": a.river, "turn": a.turn, "flop": a.flop, "router_per_street": a.router, "preflop_grid": a.preflop},
        "elapsed_s": t0.elapsed().as_secs_f64(),
        "total_violations": total.total_violations(),
        "sections": sections,
    });
    let text = serde_json::to_string_pretty(&out).unwrap();
    if let Some(path) = &a.out {
        std::fs::write(path, &text).expect("write report");
        eprintln!("wrote {path}");
    }
    println!("total violations: {}", total.total_violations());
    for (k, c) in &total.checks {
        println!(
            "{k:55} {:>9} evaluated {:>6} violations worst {:.5}",
            c.evaluated, c.violations, c.worst
        );
        for e in c.examples.iter().take(2) {
            println!("    e.g. {e}");
        }
    }
}
