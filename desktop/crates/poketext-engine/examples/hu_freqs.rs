use poketext_engine::audit::{hand_classes, preflop_state, PreflopScenario};
use poketext_engine::preflop::PreflopEngine;
use std::collections::BTreeMap;

fn main() {
    let mut e = PreflopEngine::default();
    let classes = hand_classes();
    for (label, n, ix, sc) in [
        ("HU BTN RFI", 2, 0, PreflopScenario::Rfi),
        ("HU BB vs 2.5x open", 2, 1, PreflopScenario::VsOpen),
        ("HU BTN vs 3-bet to 9", 2, 0, PreflopScenario::Vs3Bet),
        ("HU BB vs 4-bet to 22", 2, 1, PreflopScenario::Vs4Bet),
        ("6max BTN RFI", 6, 3, PreflopScenario::Rfi),
        ("6max BB vs UTG open", 6, 5, PreflopScenario::VsOpen),
    ] {
        for rake in [0.0, 0.05] {
            let mut acc = BTreeMap::<String, f64>::new();
            let mut tot = 0.0;
            for (_, c, cnt) in &classes {
                let s = preflop_state(n, ix, sc, 100.0, rake, *c).unwrap();
                let d = e.evaluate(&s, 0.0, None).unwrap();
                for (k, v) in d.strategy {
                    *acc.entry(k).or_default() += v * cnt;
                }
                tot += cnt;
            }
            let v: Vec<String> = acc
                .iter()
                .map(|(k, x)| format!("{k}={:.1}%", 100.0 * x / tot))
                .collect();
            println!("{label:24} rake {rake:.2}: {}", v.join(" "));
        }
    }
    // Also report conditional continuation frequencies on HU decision paths (e.g. BTN vs 3-bet
    // conditioned on BTN's opening range, and BB vs 4-bet conditioned on BB's 3-bet range).
    for rake in [0.0, 0.05] {
        let mut open_w = 0.0;
        let mut btn_cont_w = 0.0;
        let mut btn_4b_w = 0.0;
        let mut bb_3b_w = 0.0;
        let mut bb_cont_4b_w = 0.0;
        for (_, c, cnt) in &classes {
            let s_open = preflop_state(2, 0, PreflopScenario::Rfi, 100.0, rake, *c).unwrap();
            let p_open = *e.evaluate(&s_open, 0.0, None).unwrap().strategy.get("raise").unwrap_or(&0.0);
            let s_v3 = preflop_state(2, 0, PreflopScenario::Vs3Bet, 100.0, rake, *c).unwrap();
            let d_v3 = e.evaluate(&s_v3, 0.0, None).unwrap().strategy;
            let p_c3 = d_v3.get("call").copied().unwrap_or(0.0);
            let p_4b = d_v3.get("raise").copied().unwrap_or(0.0);
            open_w += cnt * p_open;
            btn_cont_w += cnt * p_open * (p_c3 + p_4b);
            btn_4b_w += cnt * p_open * p_4b;

            let s_vo = preflop_state(2, 1, PreflopScenario::VsOpen, 100.0, rake, *c).unwrap();
            let p_3b = *e.evaluate(&s_vo, 0.0, None).unwrap().strategy.get("raise").unwrap_or(&0.0);
            let s_v4 = preflop_state(2, 1, PreflopScenario::Vs4Bet, 100.0, rake, *c).unwrap();
            let d_v4 = e.evaluate(&s_v4, 0.0, None).unwrap().strategy;
            let p_c4 = d_v4.get("call").copied().unwrap_or(0.0) + d_v4.get("raise").copied().unwrap_or(0.0);
            bb_3b_w += cnt * p_3b;
            bb_cont_4b_w += cnt * p_3b * p_c4;
        }
        println!(
            "HU conditional           rake {rake:.2}: BTN_defend_vs_3bet={:.1}% (4bet={:.1}%) BB_defend_vs_4bet={:.1}%",
            100.0 * btn_cont_w / open_w,
            100.0 * btn_4b_w / open_w,
            100.0 * bb_cont_4b_w / bb_3b_w
        );
    }
}
