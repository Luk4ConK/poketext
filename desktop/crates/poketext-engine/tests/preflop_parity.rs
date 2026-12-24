//! Every preflop decision must equal the original string-keyed implementation bit for bit.
mod preflop_reference;

use poketext_core::schema::GameState;
use poketext_engine::audit::{hand_classes, preflop_state, PreflopScenario};
use poketext_engine::preflop::{default_range_tables, PreflopDecision, PreflopEngine, RangeTables};
use preflop_reference::ReferenceEngine;
use rayon::prelude::*;
use std::collections::BTreeMap;

/// Exact comparison (`-0.0` and `0.0` differ), including map keys and JSON key order.
fn fingerprint(d: &PreflopDecision) -> String {
    let bits = |m: &BTreeMap<String, f64>| {
        let items = m.iter().map(|(k, v)| (k.clone(), v.to_bits()));
        items.collect::<Vec<_>>()
    };
    let (strategy, evs) = (bits(&d.strategy), bits(&d.action_evs));
    let target = d.bet_target_bb.to_bits();
    format!("{strategy:?} {evs:?} {target} {} {}", d.spot_label, d.adjustments)
}

/// Compare both engines on every seat, scenario, stack depth, rake and starting hand; returns the
/// number of decisions.
fn compare(tables: &RangeTables, players: &[usize], stacks: &[f64], rakes: &[f64]) -> usize {
    let hands = hand_classes();
    let biases = [None, Some(0.1), Some(0.45), Some(0.7), Some(0.95)];
    let seats: Vec<_> = players.iter().flat_map(|&n| (0..n).map(move |h| (n, h))).collect();
    let check = |new: &mut PreflopEngine, old: &mut ReferenceEngine, s: &GameState, i: usize| {
        let bias = biases[i % 5].map(|x| BTreeMap::from([("fold".to_string(), x)]));
        let rnr_p = [0.0, 0.3, 1.0, 0.7][i % 4];
        let got = new.evaluate(s, rnr_p, bias.as_ref()).unwrap();
        let want = old.evaluate(s, rnr_p, bias.as_ref()).unwrap();
        assert_eq!(fingerprint(&got), fingerprint(&want), "{s:?} p={rnr_p} {bias:?}");
        let lookup = new.lookup(s, rnr_p, bias.as_ref()).unwrap();
        assert_eq!(fingerprint(&lookup.into()), fingerprint(&want), "lookup of {s:?}");
    };
    seats
        .par_iter()
        .map(|&(n, hero)| {
            let mut new = PreflopEngine::new(Some(tables.clone()));
            let mut old = ReferenceEngine::new(tables.clone());
            let mut decisions = 0;
            for scenario in PreflopScenario::ALL {
                for &stack in stacks {
                    for &rake in rakes {
                        for (i, hand) in hands.iter().enumerate() {
                            let state = preflop_state(n, hero, scenario, stack, rake, hand.1);
                            let Some(mut s) = state else { continue };
                            s.rake_cap = [0.0, 0.5, 3.0][i % 3];
                            if i % 7 == 0 {
                                // No raise (or no option at all) is legal.
                                s.legal_actions.pop();
                            }
                            check(&mut new, &mut old, &s, decisions);
                            decisions += 1;
                        }
                    }
                }
            }
            decisions
        })
        .sum()
}

#[test]
fn default_tables_match_the_reference() {
    let players = [2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    let stacks = [5.0, 12.0, 40.0, 55.0, 80.0, 100.0, 151.0, 250.0];
    let n = compare(&default_range_tables(), &players, &stacks, &[0.0, 0.03, 0.1]);
    assert!(n > 1_000_000, "only {n} decisions compared");
}

#[test]
fn custom_tables_match_the_reference() {
    let players = [2, 6, 9];
    let (stacks, rakes) = ([30.0, 100.0], [0.0, 0.05]);
    let base = default_range_tables();
    // Missing groups and tables, unparsable notation, and mixed weights.
    let mut cases = vec![];
    let mut only_hu = base.clone();
    only_hu.remove("nlhe_6max");
    cases.push(only_hu);
    for key in ["CO_open", "default_5bet", "default_call_3bet", "BB_3bet", "UTG_open"] {
        let mut t = base.clone();
        t.get_mut("nlhe_6max").unwrap().remove(key);
        cases.push(t);
    }
    let mut odd = base;
    let six = odd.get_mut("nlhe_6max").unwrap();
    six.insert("BTN_open".into(), "22+,nonsense".into());
    six.insert("HJ_open".into(), "AKs:0.3,AhKh,A2s+:0.7,TT:0.0".into());
    six.insert("extra_open".into(), "AA".into());
    cases.push(odd);
    for tables in &cases {
        assert!(compare(tables, &players, &stacks, &rakes) > 10_000);
    }
}
