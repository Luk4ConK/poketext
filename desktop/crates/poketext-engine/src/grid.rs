//! 13x13 strategy grid aggregation.
use crate::subgame_cfr::RiverSolveResult;
use poketext_core::cards::{canonical_hand_index, card_to_str, Card, HAND_LABELS};
use serde_json::{json, Value};
pub const RANKS_DESC: [u8; 13] = [12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0];
pub fn build_strategy_grid_13x13(res: &RiverSolveResult) -> Vec<Vec<Value>> {
    let combos = if res.acting_player == 0 {
        &res.oop_combos
    } else {
        &res.ip_combos
    };
    let actions = &res.root_actions;
    // Per canonical hand index: summed frequency per action, summed EV, number of combos.
    let mut freqs = vec![0.0; 169 * actions.len()];
    let mut evs = [0.0; 169];
    let mut counts = [0usize; 169];
    for (i, c) in combos.iter().enumerate() {
        let h = canonical_hand_index(c.0, c.1);
        let sums = &mut freqs[h * actions.len()..][..actions.len()];
        let row = res.root_strategy[i].iter().zip(&res.root_action_evs[i]);
        for (sum, (p, ev)) in sums.iter_mut().zip(row) {
            *sum += p;
            evs[h] += p * ev;
        }
        counts[h] += 1;
    }
    // Row = first rank of the suited hands, column = first rank of the offsuit ones, which is
    // exactly how `canonical_hand_index` lays the hands out.
    let cell = |h: usize| {
        let hand = HAND_LABELS[h];
        if counts[h] == 0 {
            return json!({"hand": hand, "in_range": false, "combos": 0, "strategy": {},
                "ev": Value::Null, "best_action": Value::Null});
        }
        let n = counts[h] as f64;
        let mut strategy = serde_json::Map::new();
        let mut best = ("", f64::NEG_INFINITY);
        for ((label, _), sum) in actions.iter().zip(&freqs[h * actions.len()..]) {
            let v = (sum / n * 10000.0).round() / 10000.0;
            if v > best.1 {
                best = (label, v);
            }
            strategy.insert(label.clone(), json!(v));
        }
        json!({"hand": hand, "in_range": true, "combos": counts[h], "strategy": strategy,
            "ev": (evs[h] / n * 1000.0).round() / 1000.0, "best_action": best.0})
    };
    let row = |hi: u8| RANKS_DESC.map(|lo| cell(13 * hi as usize + lo as usize)).into();
    RANKS_DESC.into_iter().map(row).collect()
}
/// Shape used by Python `server/api.py::_handle_solve_spot` for the UI solver panel.
#[allow(clippy::too_many_arguments)]
pub fn solve_spot_json(
    res: &RiverSolveResult,
    street: &str,
    board: &[Card],
    isomorphic_flop: Option<&str>,
    cache_hit: bool,
    pot: f64,
    effective_stack: f64,
    gto_comparison: Option<&RiverSolveResult>,
) -> Value {
    let round4 = |x: f64| (x * 10000.0).round() / 10000.0;
    let round2 = |x: f64| (x * 100.0).round() / 100.0;
    let aggregate: serde_json::Map<String, Value> = res
        .aggregate_strategy()
        .into_iter()
        .map(|(k, v)| (k, json!(round4(v))))
        .collect();
    let mut out = json!({"street":street,"board":board.iter().map(|c|card_to_str(*c).unwrap_or_default()).collect::<Vec<_>>(),"isomorphic_flop":isomorphic_flop,"cache_hit":cache_hit,"pot":pot,"effective_stack":effective_stack,"acting_player":res.acting_player,"oop_combos":res.oop_combos.len(),"ip_combos":res.ip_combos.len(),"oop_ev":round4(res.oop_ev),"ip_ev":round4(res.ip_ev),"exploitability_pct_pot":round4(res.exploitability_pct_pot),"gto_safety_exploitability_pct":res.gto_safety_exploitability_pct.map(round4),"rnr_p":round4(res.rnr_p),"rake_pct":res.rake_pct,"iterations_run":res.iterations_run,"latency_ms":round2(res.latency_ms),"root_actions":res.root_actions.iter().map(|(k,_)|k).collect::<Vec<_>>(),"aggregate_strategy":aggregate,"grid_13x13":build_strategy_grid_13x13(res)});
    if let Some(gto) = gto_comparison {
        let hero_rnr = if res.acting_player == 0 {
            res.oop_ev
        } else {
            res.ip_ev
        };
        let hero_gto = if res.acting_player == 0 {
            gto.oop_ev
        } else {
            gto.ip_ev
        };
        let gto_aggregate: serde_json::Map<String, Value> = gto
            .aggregate_strategy()
            .into_iter()
            .map(|(k, v)| (k, json!(round4(v))))
            .collect();
        out["gto_comparison"] = json!({"gto_oop_ev":round4(gto.oop_ev),"gto_ip_ev":round4(gto.ip_ev),"gto_exploitability_pct_pot":round4(gto.exploitability_pct_pot),"gto_aggregate_strategy":gto_aggregate,"rnr_ev_delta_chips":round4(hero_rnr-hero_gto),"rnr_ev_delta_pct_pot":if pot>0.0{((100.0*(hero_rnr-hero_gto)/pot)*1000.0).round()/1000.0}else{0.0}});
    }
    out
}
