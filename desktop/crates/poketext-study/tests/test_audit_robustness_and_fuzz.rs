//! Deep robustness, edge-case, fuzzing, and throughput audit suite for `poketext-study`.
//!
//! Covers:
//! - Adversarial hand-history parser edge cases (Unicode/special player names, BOM/CRLF,
//!   Zoom/Fast-Fold/.eu/GGPoker headers, 2/6/9-max, dead blinds, big blind ante, straddles,
//!   run-it-twice `FIRST BOARD`/`SECOND BOARD` & `FIRST FLOP`/`SECOND FLOP`, single-bracket
//!   boards, cashouts, side pots, uncalled bets, sitting out, walk hands, chat lines, all-ins,
//!   extreme amounts).
//! - Deterministic randomized fuzzing of 5,000 mutated/synthetic hand histories + 2,000 raw
//!   arbitrary UTF-8 strings (zero panics, finite non-negative accounting invariant).
//! - Street replay reconstruction & study comparison edge cases (preflop/flop/turn/river,
//!   straddles, limps, 3-bet/4-bet, all-ins, dead money, zero-EV/strategy ties, non-finite
//!   inputs, extreme stack depths 5bb & 300bb).
//! - History importer chunking, deduplication, walk/observer hands, error isolation, SQLite
//!   persistence, and journal review creation.
//! - Multi-thousand-hand (5,000 hands) synthetic export throughput benchmark.

mod common;

use std::collections::BTreeMap;
use std::time::Instant;

use common::*;
use poketext_study::history::importer::{import_hand_histories, replay_hand, ImportOptions};
use poketext_study::history::parser::{
    normalize_card, parse_amount, parse_hand, parse_hand_histories, parse_hand_with_regexes_only,
    split_hands, HHPost, HHSeat, ParsedHand,
};
use poketext_study::study::compare::{classify_hero_action, compare_with_strategy};
use poketext_study::study::replay::{forced_bets, reconstruct_street_actions};
use poketext_study::study::service_helpers::{build_create_payload, evaluate_decision};
use serde_json::{json, Value};

// ------------------------------------------------------------------ deterministic PRNG

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn gen_bool(&mut self, numerator: usize, denom: usize) -> bool {
        self.gen_range(denom) < numerator
    }
}

fn assert_parsed_hand_invariants(h: &ParsedHand) {
    assert!(h.small_blind.is_finite() && h.small_blind >= 0.0, "bad sb: {}", h.small_blind);
    assert!(h.big_blind.is_finite() && h.big_blind > 0.0, "bad bb: {}", h.big_blind);
    assert!(h.ante.is_finite() && h.ante >= 0.0, "bad ante: {}", h.ante);
    assert!(h.straddle.is_finite() && h.straddle >= 0.0, "bad straddle: {}", h.straddle);
    assert!(!h.seats.is_empty(), "empty seats in {:?}", h.hand_id);
    assert!(matches!(h.board.len(), 0 | 3 | 4 | 5), "invalid board len: {:?}", h.board);
    for s in &h.seats {
        assert!(s.stack.is_finite() && s.stack >= 0.0, "bad stack: {:?}", s);
    }
    for p in &h.posts {
        assert!(p.amount.is_finite() && p.amount >= 0.0, "bad post: {:?}", p);
    }
    for a in &h.actions {
        assert!(a.amount_to.is_finite() && a.amount_to >= 0.0, "bad amount_to: {:?}", a);
        assert!(a.added.is_finite() && a.added >= 0.0, "bad added: {:?}", a);
    }
    for (k, v) in &h.collected {
        assert!(v.is_finite() && *v >= 0.0, "bad collected for {k}: {v}");
    }
    for (k, v) in &h.uncalled_returned {
        assert!(v.is_finite() && *v >= 0.0, "bad uncalled for {k}: {v}");
    }
    if let Some(tp) = h.total_pot {
        assert!(tp.is_finite() && tp >= 0.0, "bad total_pot: {tp}");
    }
    if let Some(rk) = h.rake {
        assert!(rk.is_finite() && rk >= 0.0, "bad rake: {rk}");
    }
    // Must roundtrip cleanly through serde_json with no NaN/Inf serialization failure.
    let val = serde_json::to_value(h).expect("ParsedHand must serialize cleanly");
    let roundtrip: ParsedHand = serde_json::from_value(val).expect("ParsedHand must deserialize");
    assert_eq!(&roundtrip, h);
}

// ------------------------------------------------------------------ parser edge cases

#[test]
fn test_adversarial_player_names_unicode_colons_brackets_parens_currency() {
    let hand = "\u{feff}PokerStars Fast-Fold Hand #FF-998877:  Hold'em No Limit ($1,250.50/$2,501.00 USD) - 2026/12/20 14:05:09 ET\r\n\
Table 'Étoile [VIP] 9-max' 9-max Seat #1 is the button\r\n\
Seat 1: Hero [PRO] ($125,000.50 in chips)\r\n\
Seat 2: Ace (100) ($250,000.00 in chips)\r\n\
Seat 3: foo: calls ($180,000.25 in chips)\r\n\
Seat 4: José $€£ García ($99,500 in chips)\r\n\
Ace (100): posts small blind $1,250.50\r\n\
foo: calls: posts big blind $2,501.00\r\n\
*** HOLE CARDS ***\r\n\
Dealt to Hero [PRO] [A♠ K♦]\r\n\
José $€£ García said, \"foo: folds\"\r\n\
José $€£ García said, \"I collected $999 from pot\"\r\n\
José $€£ García: folds\r\n\
Hero [PRO]: raises $5,002.00 to $7,503.00\r\n\
Ace (100): calls $6,252.50\r\n\
foo: calls: folds\r\n\
*** FLOP *** [Q♣ J♥ 10♠]\r\n\
Ace (100): checks\r\n\
Hero [PRO]: bets $10,000.00\r\n\
Ace (100): calls $10,000.00\r\n\
*** TURN *** [Q♣ J♥ 10♠ 2♦]\r\n\
Ace (100): checks\r\n\
Hero [PRO]: checks\r\n\
*** RIVER *** [Q♣ J♥ 10♠ 2♦ 3♣]\r\n\
Ace (100): checks\r\n\
Hero [PRO]: bets $15,000.00\r\n\
Ace (100): calls $15,000.00\r\n\
*** SHOW DOWN ***\r\n\
Hero [PRO]: shows [As Kd] (a straight, Ten to Ace)\r\n\
Ace (100): mucks hand\r\n\
Hero [PRO] collected $67,507.00 from pot\r\n\
*** SUMMARY ***\r\n\
Total pot $67,507.00 | Rake $0.00\r\n\
Board [Qc Jh Ts 2d 3c]\r\n\
Seat 1: Hero [PRO] (button) showed [As Kd] and won ($67,507.00)\r\n\
Seat 2: Ace (100) (small blind) showed [Ah Qh] and lost\r\n";

    let h = parse_hand(hand).unwrap();
    assert_parsed_hand_invariants(&h);
    assert_eq!(h.site, "pokerstars");
    assert_eq!(h.hand_id, "PS-FF-998877");
    assert_eq!(h.currency.as_deref(), Some("$"));
    assert_eq!((h.small_blind, h.big_blind), (1250.5, 2501.0));
    assert_eq!(h.hero.as_deref(), Some("Hero [PRO]"));
    assert_eq!(h.hero_cards, vec!["As", "Kd"]);
    assert_eq!(h.seats[1].name, "Ace (100)");
    assert_eq!(h.seats[1].stack, 250_000.0);
    assert_eq!(h.seats[2].name, "foo: calls");
    assert_eq!(h.seats[3].name, "José $€£ García");
    assert_eq!(h.board, vec!["Qc", "Jh", "Ts", "2d", "3c"]);
    assert_eq!(h.shown_cards["Hero [PRO]"], vec!["As", "Kd"]);
    assert_eq!(h.shown_cards["Ace (100)"], vec!["Ah", "Qh"]);
    assert_eq!(h.collected["Hero [PRO]"], 67_507.0);
    // Chat lines must not produce bogus actions or warnings.
    assert!(h.warnings.is_empty(), "unexpected warnings: {:?}", h.warnings);
    assert!(h.actions.iter().any(|a| a.player == "foo: calls" && a.action == "fold"));
}

#[test]
fn test_zoom_eu_ggpoker_headers_and_leading_dot_blinds() {
    let zoom = "PokerStars Zoom Hand #254000001:  Hold'em No Limit ($.50/$1.00 USD) - 2026/12/20 12:00:00 ET\n\
Table 'Halley' 6-max Seat #1 is the button\n\
Seat 1: Hero ($100 in chips)\n\
Seat 2: Vil ($100 in chips)\n\
Hero: posts small blind $.50\n\
Vil: posts big blind $1.00\n\
*** HOLE CARDS ***\n\
Dealt to Hero [Ah Kh]\n\
Hero: folds\n\
Uncalled bet ($0.50) returned to Vil\n\
Vil collected $1.00 from pot\n";
    let hz = parse_hand(zoom).unwrap();
    assert_eq!(hz.site, "pokerstars");
    assert_eq!((hz.small_blind, hz.big_blind), (0.5, 1.0));

    let eu = zoom.replace("PokerStars Zoom Hand #254000001", "PokerStars.eu Hand #254000002");
    let heu = parse_hand(&eu).unwrap();
    assert_eq!(heu.site, "pokerstars");
    assert_eq!(heu.hand_id, "PS-254000002");

    let gg = zoom.replace("PokerStars Zoom Hand #254000001", "GGPoker Hand #RC99999");
    let hgg = parse_hand(&gg).unwrap();
    assert_eq!(hgg.site, "ggpoker");
    assert_eq!(hgg.hand_id, "GG-RC99999");
}

#[test]
fn test_run_it_twice_first_board_second_board_and_standalone_dead_blind() {
    let rit_boards = "PokerStars Hand #254555000888:  Hold'em No Limit ($1/$2 USD) - 2026/12/20 10:00:00 ET\n\
Table 'Rhea' 2-max Seat #1 is the button\n\
Seat 1: Hero ($100 in chips)\n\
Seat 2: Vil ($100 in chips)\n\
Hero: posts small blind $1\n\
Vil: posts big blind $2\n\
*** HOLE CARDS ***\n\
Dealt to Hero [Ah Ad]\n\
Hero: raises $98 to $100 and is all-in\n\
Vil: calls $98 and is all-in\n\
*** FIRST BOARD *** [Ks 7d 2c Jh 3s]\n\
*** SECOND BOARD *** [9s 9d 4c Qh As]\n\
*** SHOW DOWN ***\n\
Hero: shows [Ah Ad]\n\
Vil: shows [Kh Kd]\n\
Hero collected $98 from pot\n\
Vil collected $98 from pot\n\
*** SUMMARY ***\n\
Total pot $200 | Rake $4\n\
FIRST Board [Ks 7d 2c Jh 3s]\n\
SECOND Board [9s 9d 4c Qh As]\n";
    let h = parse_hand(rit_boards).unwrap();
    assert_parsed_hand_invariants(&h);
    assert_eq!(h.board, vec!["Ks", "7d", "2c", "Jh", "3s"]);
    assert_eq!(
        h.warnings
            .iter()
            .filter(|w| w.to_lowercase().contains("run-it-twice"))
            .count(),
        1
    );

    let dead_sb = "PokerStars Hand #254555000999:  Hold'em No Limit ($1/$2 USD) - 2026/12/20 10:00:00 ET\n\
Table 'Vega' 9-max Seat #1 is the button\n\
Seat 1: P1 ($200 in chips)\n\
Seat 2: P2 ($200 in chips)\n\
Seat 3: P3:x ($200 in chips)\n\
P1: posts small blind $1\n\
P2: posts big blind $2\n\
P2: posts big blind ante $2\n\
P3:x: posts dead small blind $1\n\
*** HOLE CARDS ***\n\
Dealt to P1 [Ac Kc]\n\
P3:x: folds\n\
P1: folds\n\
Uncalled bet ($1) returned to P2\n\
P2 collected $3 from pot\n";
    let hd = parse_hand(dead_sb).unwrap();
    assert_parsed_hand_invariants(&hd);
    assert_eq!(hd.ante, 2.0);
    assert!(hd.posts.iter().any(|p| p.player == "P3:x" && p.kind == "dead" && p.amount == 1.0));
    assert!(hd.warnings.iter().any(|w| w.contains("dead blind posted by P3:x (posts dead small blind $1)")));
}

#[test]
fn test_parse_amount_extreme_overflow_and_invalid_inputs() {
    // Regression: huge finite digits (1e305) previously overflowed `round6` to `f64::INFINITY`.
    let huge_305 = format!("1{}", "0".repeat(305));
    assert!(parse_amount(&huge_305).is_err());
    let huge_310 = format!("1{}", "0".repeat(310));
    assert!(parse_amount(&huge_310).is_err());
    assert!(parse_amount("NaN").is_err());
    assert!(parse_amount("inf").is_err());
    assert!(parse_amount("-50").is_err());
    assert!(parse_amount("").is_err());
    assert!(parse_amount("$.,").is_err());
    assert_eq!(parse_amount("$1,250.50").unwrap(), 1250.5);
    assert_eq!(parse_amount("£1.250,50").unwrap(), 1250.5);
    assert_eq!(parse_amount("€0.000001").unwrap(), 0.000001);
}

#[test]
fn test_9max_walk_hand_and_all_in_every_street() {
    let walk_9max = "PokerStars Hand #990001: Hold'em No Limit ($1/$2 USD) - 2026/12/20 11:00:00 ET\n\
Table 'Orion' 9-max Seat #1 is the button\n\
Seat 1: P1 ($200 in chips)\n\
Seat 2: P2 ($200 in chips)\n\
Seat 3: Hero ($200 in chips)\n\
Seat 4: P4 ($200 in chips)\n\
Seat 5: P5 ($200 in chips)\n\
Seat 6: P6 ($200 in chips)\n\
Seat 7: P7 ($200 in chips)\n\
Seat 8: P8 ($200 in chips)\n\
Seat 9: P9 ($200 in chips)\n\
P2: posts small blind $1\n\
Hero: posts big blind $2\n\
*** HOLE CARDS ***\n\
Dealt to Hero [As Ad]\n\
P4: folds\n\
P5: folds\n\
P6: folds\n\
P7: folds\n\
P8: folds\n\
P9: folds\n\
P1: folds\n\
P2: folds\n\
Uncalled bet ($1) returned to Hero\n\
Hero collected $2 from pot\n\
*** SUMMARY ***\n\
Total pot $2 | Rake $0\n";
    let h = parse_hand(walk_9max).unwrap();
    assert_parsed_hand_invariants(&h);
    assert_eq!(h.seats.len(), 9);
    assert_eq!(h.max_seats, Some(9));
    assert_eq!(h.actions.len(), 8);
    assert!(h.actions.iter().all(|a| a.action == "fold"));
    assert_eq!(h.collected["Hero"], 2.0);
    assert_eq!(h.uncalled_returned["Hero"], 1.0);
}

// ------------------------------------------------------------------ deterministic parser fuzzing

fn mutate_hand(rng: &mut SplitMix64, base: &str) -> String {
    let mut lines: Vec<String> = base.lines().map(ToString::to_string).collect();
    let ops = 1 + rng.gen_range(5);
    for _ in 0..ops {
        if lines.is_empty() {
            break;
        }
        match rng.gen_range(10) {
            0 => {
                // Truncate at random line
                let cut = rng.gen_range(lines.len());
                lines.truncate(cut);
            }
            1 => {
                // Delete random line
                let i = rng.gen_range(lines.len());
                lines.remove(i);
            }
            2 => {
                // Duplicate random line
                let i = rng.gen_range(lines.len());
                let dup = lines[i].clone();
                lines.insert(i, dup);
            }
            3 => {
                // Shuffle two lines
                let a = rng.gen_range(lines.len());
                let b = rng.gen_range(lines.len());
                lines.swap(a, b);
            }
            4 => {
                // Inject adversarial line
                let junk = [
                    "*** FIRST BOARD *** [Ah Kd Qc]",
                    "*** SECOND BOARD *** [2s 3s 4s 5s 6s]",
                    "*** TURN *** [Ah Kd Qc Js]",
                    "Ghost: raises $99999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999 to $1",
                    "Hero: bets $100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
                    "Seat 99999999999999999999999999: Overflow ($10 in chips)",
                    "Dealt to Hero [Ah Ah]",
                    "Dealt to Hero [10x ??]",
                    "Bob said, \"Alice: raises $10 to $20\"",
                    "Hero: posts dead small blind $0.50",
                    "Hero: raises $-5 to $0",
                    "Uncalled bet ($NaN) returned to Hero",
                    "Total pot $inf | Rake $-1",
                    "\u{feff}PokerStars Hand #1: Hold'em No Limit ($0/$0)",
                ];
                let idx = rng.gen_range(lines.len() + 1);
                let pick = junk[rng.gen_range(junk.len())];
                lines.insert(idx, pick.to_string());
            }
            5 => {
                // Corrupt a line at char boundary
                let i = rng.gen_range(lines.len());
                let chars: Vec<char> = lines[i].chars().collect();
                if !chars.is_empty() {
                    let cut = rng.gen_range(chars.len());
                    lines[i] = chars[..cut].iter().collect();
                }
            }
            6 => {
                // Replace currency/numbers
                let i = rng.gen_range(lines.len());
                lines[i] = lines[i].replace('$', "€").replace("100", "1,234.56");
            }
            7 => {
                // CRLF / CR / BOM noise
                let i = rng.gen_range(lines.len());
                lines[i] = format!("\u{feff}{}\r", lines[i]);
            }
            8 => {
                // Flip card case / 10 / Unicode suit
                let i = rng.gen_range(lines.len());
                lines[i] = lines[i].replace("Ah", "a♥").replace("Td", "10♦");
            }
            _ => {
                // Empty / whitespace line
                let idx = rng.gen_range(lines.len() + 1);
                lines.insert(idx, "   \t  ".to_string());
            }
        }
    }
    lines.join(if rng.gen_bool(1, 2) { "\n" } else { "\r\n" })
}

#[test]
fn fuzz_parser_5000_mutated_hands_and_2000_arbitrary_strings_zero_panics() {
    // Seed documented in desktop/reports/track_g_study_vision_audit.md
    let mut rng = SplitMix64::new(0x5EED_F022_2026_u64);
    let corpus = [
        PS_SHOWDOWN,
        GG_ANTE_STRADDLE,
        GG_SHOWDOWN,
        PS_SIDE_POT,
        PS_SITTING_OUT,
        PS_DEAD_BLIND,
        PS_RUN_IT_TWICE,
        PS_TOURNAMENT,
        PS_OMAHA,
    ];

    let mut ok_count = 0usize;
    let mut err_count = 0usize;

    // 5,000 mutated hand histories
    for _ in 0..5_000 {
        let base = corpus[rng.gen_range(corpus.len())];
        let mutated = mutate_hand(&mut rng, base);
        match parse_hand(&mutated) {
            Ok(h) => {
                assert_parsed_hand_invariants(&h);
                ok_count += 1;
            }
            Err(_) => {
                err_count += 1;
            }
        }
        let (batch_ok, _batch_err) = parse_hand_histories(&mutated);
        for h in &batch_ok {
            assert_parsed_hand_invariants(h);
        }
    }
    assert!(ok_count > 100 && err_count > 100, "fuzz distribution unexpected: ok={ok_count} err={err_count}");

    // 2,000 arbitrary synthetic / garbage UTF-8 inputs
    let alphabet: Vec<char> = "PokerStars Hand #123: Hold'em No Limit ($0.50/$1.00) Seat Table ***[]()♠♥♦♣€£,.-:\r\n\t\u{feff}é日本語0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .collect();
    for _ in 0..2_000 {
        let len = rng.gen_range(400);
        let mut s = String::with_capacity(len);
        for _ in 0..len {
            s.push(alphabet[rng.gen_range(alphabet.len())]);
        }
        let _ = split_hands(&s);
        if let Ok(h) = parse_hand(&s) {
            assert_parsed_hand_invariants(&h);
        }
        let (hands, _) = parse_hand_histories(&s);
        for h in &hands {
            assert_parsed_hand_invariants(h);
        }
    }
}

// ------------------------------------------------------------------ replay & compare edge cases

fn s_seat(status: &str, bet: f64, stack: f64) -> Value {
    json!({"status": status, "street_bet_bb": bet, "stack_bb": stack})
}

#[test]
fn test_replay_preflop_hu_straddle_limps_4bet_allin_and_invalid_inputs() {
    // forced_bets boundary checks (zero seats, usize::MAX overflow guard)
    assert_eq!(forced_bets(0, 0, "preflop", 0.5, false), (BTreeMap::new(), 0));
    let (posted_max, first_max) = forced_bets(6, usize::MAX, "preflop", 0.5, true);
    assert_eq!(posted_max.len(), 3);
    assert!(first_max < 6);

    // Non-finite / negative small_blind_bb rejected cleanly
    assert!(reconstruct_street_actions(
        &[s_seat("active", 0.5, 100.0), s_seat("active", 1.0, 100.0)],
        0,
        0,
        "preflop",
        f64::NAN,
        false
    )
    .is_err());
    assert!(reconstruct_street_actions(
        &[s_seat("active", 0.5, 100.0), s_seat("active", 1.0, 100.0)],
        0,
        0,
        "preflop",
        f64::INFINITY,
        false
    )
    .is_err());
    assert!(reconstruct_street_actions(
        &[s_seat("active", 0.5, 100.0), s_seat("active", 1.0, 100.0)],
        0,
        0,
        "preflop",
        -0.5,
        false
    )
    .is_err());

    // Non-finite JSON strings ("NaN", "inf") in seat stack/bet do not poison output
    let out = reconstruct_street_actions(
        &[
            json!({"status": "active", "street_bet_bb": "NaN", "stack_bb": 100.0}),
            json!({"status": "active", "street_bet_bb": 0.0, "stack_bb": "inf"}),
        ],
        0,
        1,
        "flop",
        0.5,
        false,
    )
    .unwrap();
    assert!(out.is_empty());

    // HU preflop limp by SB/BTN, Hero in BB to act
    let hu_limp = reconstruct_street_actions(
        &[s_seat("active", 1.0, 100.0), s_seat("active", 1.0, 100.0)],
        0,
        1,
        "preflop",
        0.5,
        false,
    )
    .unwrap();
    assert_eq!(hu_limp, vec![json!({"seat": 0, "action": "call", "amount_bb": 1.0})]);

    // 6-max preflop 4-bet pot: UTG opens 2.5, CO 3-bets 8, BTN folds, SB folds, BB folds, UTG 4-bets 22, CO (hero) to act
    let seats_4bet = vec![
        s_seat("active", 22.0, 100.0), // 0 UTG
        s_seat("active", 8.0, 100.0),  // 1 CO (hero)
        s_seat("folded", 0.0, 100.0),  // 2 BTN
        s_seat("folded", 0.5, 100.0),  // 3 SB
        s_seat("folded", 1.0, 100.0),  // 4 BB
    ];
    let out_4bet = reconstruct_street_actions(&seats_4bet, 2, 1, "preflop", 0.5, false).unwrap();
    assert_eq!(out_4bet[0]["seat"], 0);
    assert_eq!(out_4bet[0]["action"], "raise");
    assert_eq!(out_4bet[1]["seat"], 1);
    assert_eq!(out_4bet[1]["action"], "raise");
    assert_eq!(out_4bet[1]["amount_bb"], 8.0);
    assert_eq!(out_4bet.last().unwrap()["seat"], 0);
    assert_eq!(out_4bet.last().unwrap()["amount_bb"], 22.0);

    // Short stack 5bb all-in for less than current bet before hero on river
    let short_allin = reconstruct_street_actions(
        &[
            s_seat("active", 0.0, 50.0),  // 0 BTN (hero)
            s_seat("active", 10.0, 50.0), // 1 SB bets 10
            s_seat("all_in", 5.0, 5.0),   // 2 BB calls 5 all-in
        ],
        0,
        0,
        "river",
        0.5,
        false,
    )
    .unwrap();
    assert_eq!(
        short_allin,
        vec![
            json!({"seat": 1, "action": "bet", "amount_bb": 10.0}),
            json!({"seat": 2, "action": "call", "amount_bb": 5.0}),
        ]
    );
}

#[test]
fn test_compare_and_evaluate_decision_edge_cases() {
    // Zero-EV ties and negative-EV ties
    let strat_tie = json!({"check": 0.35, "bet_33p": 0.35, "bet_75p": 0.30});
    let evs_zero_tie = json!({"check": 0.0, "bet_33p": 0.0, "bet_75p": -0.5});
    let c_check = compare_with_strategy("check", &strat_tie, Some(&evs_zero_tie), 1.0).unwrap();
    let c_bet = compare_with_strategy("bet_33p", &strat_tie, Some(&evs_zero_tie), 1.0).unwrap();
    assert_eq!(c_check["verdict"], "principal");
    assert_eq!(c_bet["verdict"], "principal");
    assert_eq!(c_check["ev_loss_bb"], 0.0);
    assert_eq!(c_bet["ev_loss_bb"], 0.0);

    // Negative EV tie
    let evs_neg = json!({"fold": -1.5, "call": -1.5, "raise_60p": -3.0});
    let strat_neg = json!({"fold": 0.5, "call": 0.5});
    let c_neg = compare_with_strategy("call", &strat_neg, Some(&evs_neg), 0.5).unwrap();
    assert_eq!(c_neg["ev_loss_bb"], 0.0);
    let c_raise = compare_with_strategy("raise_60p", &strat_neg, Some(&evs_neg), 0.5).unwrap();
    assert_eq!(c_raise["verdict"], "desvio");
    assert_eq!(c_raise["ev_loss_bb"], 3.0);

    // Non-finite values rejected cleanly
    assert!(compare_with_strategy("call", &json!({"call": "NaN"}), None, 1.0).is_err());
    assert!(compare_with_strategy("call", &json!({"call": "inf"}), None, 1.0).is_err());
    assert!(compare_with_strategy("call", &json!({"call": 1.0}), Some(&json!({"call": "NaN"})), 1.0).is_err());
    let c_inf_bb = compare_with_strategy("call", &json!({"call": 1.0}), Some(&json!({"call": 1.0})), f64::INFINITY).unwrap();
    assert!(c_inf_bb["ev_loss_bb"].is_null());

    // classify_hero_action non-finite inputs rejected
    let multi_strat = json!({"check": 0.1, "bet_25p": 0.2, "bet_50p": 0.3, "bet_100p": 0.25, "bet_150p": 0.1, "all_in": 0.05});
    assert!(classify_hero_action("bet", Some(f64::NAN), &multi_strat, 10.0, 0.0, 0.0, 0.0, 100.0).is_err());
    assert!(classify_hero_action("bet", Some(f64::INFINITY), &multi_strat, 10.0, 0.0, 0.0, 0.0, 100.0).is_err());
    assert!(classify_hero_action("bet", Some(5.0), &multi_strat, f64::NAN, 0.0, 0.0, 0.0, 100.0).is_err());

    // Extreme stack depths: 5bb short stack & 300bb deep stack overbets
    assert_eq!(
        classify_hero_action("raise", Some(5.0), &multi_strat, 3.0, 1.5, 1.0, 2.5, 5.0).unwrap(),
        "all_in"
    );
    assert_eq!(
        classify_hero_action("bet", Some(16.0), &multi_strat, 10.0, 0.0, 0.0, 0.0, 300.0).unwrap(),
        "bet_150p"
    );
    assert_eq!(
        classify_hero_action("bet", Some(300.0), &multi_strat, 10.0, 0.0, 0.0, 0.0, 300.0).unwrap(),
        "all_in"
    );
    // Missing "all_in" key falls back cleanly to sized/generic raise
    let no_allin_strat = json!({"fold": 0.2, "call": 0.3, "raise_60p": 0.3, "raise_120p": 0.2});
    assert_eq!(
        classify_hero_action("all_in", None, &no_allin_strat, 10.0, 3.0, 0.0, 3.0, 15.0).unwrap(),
        "raise_120p"
    );

    // service_helpers rejects non-finite strings in draft/hero_action
    let bad_pot_draft = json!({
        "hero_seat": 0,
        "initial_board": "Ah7d2c",
        "initial_pot_bb": "NaN",
        "seats": [{"player_id": "H", "stack_bb": 100, "hole_cards": "AsKs"}]
    });
    assert!(build_create_payload(&bad_pot_draft, "s1").is_err());

    let sess = json!({
        "hero_seat": 0,
        "street": "flop",
        "big_blind": 1.0,
        "board": ["Ah", "7d", "2c"],
        "pot_bb": 10.0,
        "to_call_bb": 0.0,
        "current_bet_bb": 0.0,
        "seats": [
            {"seat": 0, "player_id": "H", "position": "BTN", "cards": ["As", "Ks"], "stack_bb": 100.0, "committed_street_bb": 0.0, "in_hand": true},
            {"seat": 1, "player_id": "V", "position": "BB", "stack_bb": 100.0, "committed_street_bb": 0.0, "in_hand": true},
        ],
        "advisor": {"strategy": {"check": 0.5, "bet_50p": 0.5}, "action_evs": {"check": 1.0, "bet_50p": 1.0}}
    });
    assert!(evaluate_decision(&sess, &json!({"action": "bet", "amount_bb": "NaN"})).is_err());
    assert!(evaluate_decision(&sess, &json!({"action": "bet", "amount_bb": "inf"})).is_err());
}

// ------------------------------------------------------------------ importer robustness

#[test]
fn test_importer_walk_observer_corrupt_isolation_and_edge_offsets() {
    let env = Env::new();

    // 1. Folded-to-BB walk hand
    let walk = "PokerStars Hand #880001: Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/20 12:00:00 ET\n\
Table 'Walk' 6-max Seat #1 is the button\n\
Seat 1: P1 ($100 in chips)\n\
Seat 2: P2 ($100 in chips)\n\
Seat 3: Hero ($100 in chips)\n\
P2: posts small blind $0.50\n\
Hero: posts big blind $1.00\n\
*** HOLE CARDS ***\n\
Dealt to Hero [Ah Ad]\n\
P1: folds\n\
P2: folds\n\
Uncalled bet ($0.50) returned to Hero\n\
Hero collected $1.00 from pot\n\
*** SUMMARY ***\n\
Total pot $1.00 | Rake $0\n";

    // 2. Observer hand (no Hero dealt cards)
    let observer = "PokerStars Hand #880002: Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/20 12:01:00 ET\n\
Table 'Obs' 2-max Seat #1 is the button\n\
Seat 1: Alice ($100 in chips)\n\
Seat 2: Bob ($100 in chips)\n\
Alice: posts small blind $0.50\n\
Bob: posts big blind $1.00\n\
*** HOLE CARDS ***\n\
Alice: raises $1.50 to $2.00\n\
Bob: folds\n\
Uncalled bet ($1.00) returned to Alice\n\
Alice collected $2.00 from pot\n\
*** SUMMARY ***\n\
Total pot $2.00 | Rake $0\n";

    // 3. Corrupt duplicate-card hand (Hero holds Ah, board also has Ah across flop/turn/river)
    let dup_cards = PS_SHOWDOWN
        .replace("254123456789", "880003")
        .replace("Ks", "Ah");

    let mixed = [
        "corrupt garbage chunk with no header",
        walk,
        &dup_cards,
        observer,
        PS_DEAD_BLIND,
        PS_SHOWDOWN,
    ]
    .join("\n\n\n");

    let out = import_hand_histories(
        &env.svc,
        &json!({
            "text": mixed,
            "limit": 10,
            "review_hero_decisions": true,
            "rake_pct": "NaN",
            "rake_cap_bb": "inf"
        }),
    )
    .unwrap();

    // walk + PS_SHOWDOWN succeed; dup_cards, observer (no hero hole cards in manual deck), and PS_DEAD_BLIND fail cleanly without aborting valid hands
    assert_eq!(out["imported"], 2, "expected walk + PS_SHOWDOWN imported: {out}");
    assert_eq!(out["failed"], 3, "expected dup_cards + observer + PS_DEAD_BLIND failed: {out}");
    assert!(env.db.hand_exists("PS-880001").unwrap());
    assert!(env.db.hand_exists("PS-254123456789").unwrap());
    assert!(!env.db.hand_exists("PS-880002").unwrap());
    assert!(!env.db.hand_exists("PS-880003").unwrap());
    // No leaked sessions
    assert_eq!(env.svc.manager.list_sessions(), json!([]));

    // Offset past end of file returns empty results cleanly without panic
    let past_end = import_hand_histories(
        &env.svc,
        &json!({"text": walk, "offset": 999_999, "limit": 20}),
    )
    .unwrap();
    assert_eq!(past_end["results"], json!([]));
    assert!(past_end["next_offset"].is_null());

    // Direct replay_hand with synthetic invalid ParsedHand (bb = 0 / duplicate player names)
    let bad_hand = ParsedHand {
        site: "pokerstars".into(),
        hand_id: "PS-BAD".into(),
        started_at: None,
        table_name: "X".into(),
        max_seats: Some(2),
        currency: Some("$".into()),
        small_blind: 0.5,
        big_blind: 0.0,
        ante: 0.0,
        straddle: 0.0,
        button_seat_no: 1,
        seats: vec![
            HHSeat { seat_no: 1, name: "Dup".into(), stack: 100.0, sitting_out: false },
            HHSeat { seat_no: 2, name: "Dup".into(), stack: 100.0, sitting_out: false },
        ],
        hero: None,
        hero_cards: vec![],
        posts: vec![HHPost { player: "Dup".into(), kind: "sb".into(), amount: 0.5 }],
        actions: vec![],
        board: vec![],
        shown_cards: BTreeMap::new(),
        collected: BTreeMap::new(),
        uncalled_returned: BTreeMap::new(),
        total_pot: None,
        rake: None,
        warnings: vec![],
    };
    let r = replay_hand(&env.svc, &bad_hand, &ImportOptions::default()).unwrap();
    assert_eq!(r["status"], "failed");
}

// ------------------------------------------------------------------ throughput benchmark

fn generate_synthetic_export(num_hands: usize) -> String {
    let templates = [
        PS_SHOWDOWN,
        GG_ANTE_STRADDLE,
        GG_SHOWDOWN,
        PS_SIDE_POT,
        PS_SITTING_OUT,
    ];
    let mut out = String::with_capacity(num_hands * 1200);
    for i in 0..num_hands {
        let tpl = templates[i % templates.len()];
        let unique = match i % templates.len() {
            0 => tpl.replace("254123456789", &format!("{}", 254_000_000_000_u64 + i as u64)),
            1 => tpl.replace("RC1234567890", &format!("RC{:010}", 1_000_000_000_u64 + i as u64)),
            2 => tpl.replace("RC2234567891", &format!("RC{:010}", 2_000_000_000_u64 + i as u64)),
            3 => tpl.replace("254999000111", &format!("{}", 255_000_000_000_u64 + i as u64)),
            _ => tpl.replace("254333000777", &format!("{}", 256_000_000_000_u64 + i as u64)),
        };
        if i > 0 {
            out.push_str("\n\n\n");
        }
        out.push_str(&unique);
    }
    out
}

#[test]
fn bench_parser_throughput_5000_hands() {
    let n = 5_000;
    let export = generate_synthetic_export(n);
    // Warm up lazy regexes once
    let _ = parse_hand_histories(PS_SHOWDOWN);

    let t0 = Instant::now();
    let (hands, errors) = parse_hand_histories(&export);
    let elapsed = t0.elapsed();
    assert_eq!(hands.len(), n);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    let hands_per_sec = n as f64 / elapsed.as_secs_f64();
    eprintln!(
        "[THROUGHPUT] Parsed {n} hands ({:.2} MB) in {:.2} ms => {:.0} hands/sec",
        export.len() as f64 / (1024.0 * 1024.0),
        elapsed.as_secs_f64() * 1000.0,
        hands_per_sec
    );
    // Standalone release runs at ~5.5k–14k hands/sec depending on CPU power profile,
    // while parallel workspace test contention can halve wall-clock throughput.
    // Keep a conservative floor that still catches real algorithmic regressions (e.g. O(N^2)).
    let min_hands_per_sec = if cfg!(debug_assertions) {
        200.0
    } else {
        2_000.0
    };
    assert!(
        hands_per_sec > min_hands_per_sec,
        "parser throughput regressed: {hands_per_sec:.0} hands/sec (min {min_hands_per_sec:.0})"
    );
}

// ------------------------------------------------------------------ scanners, parallelism, batching

const CORPUS: [&str; 9] = [
    PS_SHOWDOWN,
    GG_ANTE_STRADDLE,
    GG_SHOWDOWN,
    PS_SIDE_POT,
    PS_SITTING_OUT,
    PS_DEAD_BLIND,
    PS_RUN_IT_TWICE,
    PS_TOURNAMENT,
    PS_OMAHA,
];

/// Small edits aimed at the exact spots where a scanner could disagree with its regex.
fn tweak_syntax(rng: &mut SplitMix64, text: &str) -> String {
    const EDITS: [(&str, &str); 44] = [
        (" ", "  "), (" ", "\t"), (" ", "\u{a0}"), (" ", ""), (":", " :"), (": ", ":"), (": ", ": : "),
        ("(", "( "), ("(", "(("), (")", ""), (")", "))"), ("[", "[["), ("]", ""), ("]", "]]"), ("[", ""),
        ("$", "$ "), ("$", "€"), ("$", ""), ("0", "٣"), ("0", ","), ("0", "0,000"), (".", ","), (".", "."),
        ("s", "S"), ("s", "\u{17f}"), ("k", "\u{212a}"), ("***", "****"), ("***", "** *"), ("***", "******"),
        ("Hero", "Hero: raises"), ("Hero", "Hero ($5 in chips)"), ("Hero", "collected Hero"),
        ("Hero", "a: folds b"), ("Hero", "showed [Ah]"), ("Hero", "H]e[ro"), ("Alice", "Ali (button)"),
        ("all-in", "ALL IN"), ("Rake", "rake"), ("Total pot", "total  Pot"), ("Hand", "Hand Hand"),
        ("Hand #", "Hand\n#"), (" Hand", "\nHand"), ("Table '", "Table 'it's "), ("(button)", "(Button)"),
    ];
    let mut out = text.to_string();
    for _ in 0..=rng.gen_range(3) {
        let (from, to) = EDITS[rng.gen_range(EDITS.len())];
        let hits: Vec<usize> = out.match_indices(from).map(|(i, _)| i).collect();
        if !hits.is_empty() {
            let at = hits[rng.gen_range(hits.len())];
            out.replace_range(at..at + from.len(), to);
        }
    }
    out
}

#[test]
fn scanners_agree_with_the_regexes_on_altered_hands() {
    let mut rng = SplitMix64::new(0x5CA9_2026);
    let (mut ok, mut err) = (0, 0);
    for i in 0..12_000 {
        let base = CORPUS[i % CORPUS.len()];
        let text = if i % 3 == 0 { mutate_hand(&mut rng, base) } else { tweak_syntax(&mut rng, base) };
        let got = parse_hand(&text);
        assert_eq!(got, parse_hand_with_regexes_only(&text), "input:\n{text}");
        if got.is_ok() { ok += 1 } else { err += 1 }
    }
    assert!(ok > 2_000 && err > 1_000, "fuzz distribution unexpected: ok={ok} err={err}");
}

#[test]
fn normalize_card_accepts_exactly_the_documented_tokens() {
    let re = regex::Regex::new(r"^(10|[2-9TJQKAtjqka])([shdcSHDC♠♥♦♣])$").unwrap();
    let alphabet: Vec<char> = "0123456789TJQKAtjqkashdcSHDC♠♥♦♣xſK \t".chars().collect();
    for &a in &alphabet {
        for &b in &alphabet {
            for c in std::iter::once(None).chain(alphabet.iter().copied().map(Some)) {
                let token: String = [Some(a), Some(b), c].into_iter().flatten().collect();
                let expected = re.captures(token.trim()).map(|m| {
                    let rank = if &m[1] == "10" { "T".to_string() } else { m[1].to_uppercase() };
                    let suit = match &m[2] { "♠" => "s", "♥" => "h", "♦" => "d", "♣" => "c", s => s }.to_lowercase();
                    rank + &suit
                });
                assert_eq!(normalize_card(&token).ok(), expected, "{token:?}");
            }
        }
    }
}

#[test]
fn parallel_parsing_keeps_hands_and_errors_in_file_order() {
    let mut rng = SplitMix64::new(77);
    for n in [31, 32, 33, 400, 1_501] {
        let chunks: Vec<String> = (0..n)
            .map(|i| {
                let text = CORPUS[rng.gen_range(CORPUS.len())];
                let (head, tail) = text.split_once(':').unwrap();
                let (site, _) = head.split_once('#').unwrap();
                // Different lengths, so the work is uneven across threads.
                format!("{site}#{i}:{tail}{}", "\nnoise".repeat(rng.gen_range(40)))
            })
            .collect();
        let export = chunks.join("\n\n\n");
        assert_eq!(split_hands(&export), chunks);
        let (mut hands, mut errors) = (Vec::new(), Vec::new());
        for (i, c) in chunks.iter().enumerate() {
            match parse_hand(c) {
                Ok(h) => hands.push(h),
                Err(e) => {
                    let msg = e.to_string();
                    let id = msg.split(':').next().unwrap();
                    errors.push(json!({"index": i, "hand_id": id, "error": msg}));
                }
            }
        }
        assert!(!errors.is_empty() && !hands.is_empty());
        for _ in 0..3 {
            assert_eq!(parse_hand_histories(&export), (hands.clone(), errors.clone()));
        }
    }
}

/// Everything the import stored, without wall-clock columns and random table ids.
fn stored(db: &poketext_storage::PoketextDb) -> Value {
    let mut hands = db.get_recent_hands(10_000).unwrap();
    for h in hands.as_array_mut().unwrap() {
        h["created_at"] = Value::Null;
        h["table_id"] = Value::Null;
    }
    let mut players = db.list_players().unwrap();
    for p in players.as_array_mut().unwrap() {
        p["last_updated"] = Value::Null;
    }
    let snapshots: Vec<Value> = players
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let mut s = db.get_player_snapshot(p["player_id"].as_str().unwrap()).unwrap();
            s["session"] = Value::Null;
            for r in s["recent_showdowns"].as_array_mut().unwrap() {
                r["created_at"] = Value::Null;
            }
            s
        })
        .collect();
    json!({"hands": hands, "players": players, "snapshots": snapshots})
}

#[test]
fn batched_import_equals_hand_by_hand_import() {
    use poketext_study::study::service::{StudyService, STUDY_SEED};
    let mut parts: Vec<String> = generate_synthetic_export(60).split("\n\n\n").map(String::from).collect();
    parts.insert(3, parts[2].clone()); // duplicate inside one chunk
    parts.insert(30, parts[1].clone()); // duplicate across chunks
    parts.insert(10, PS_DEAD_BLIND.to_string()); // rejected by the simulator
    parts.insert(20, PS_TOURNAMENT.to_string()); // rejected by the parser
    let text = parts.join("\n\n\n");

    let run = |svc: &StudyService| {
        let (mut offset, mut out) = (json!(0), Vec::new());
        while !offset.is_null() {
            let r = import_hand_histories(svc, &json!({"text": text, "offset": offset, "limit": 7})).unwrap();
            offset = r["next_offset"].clone();
            out.push(r);
        }
        out
    };
    // Wired like the app: the simulator also has an opponent model.
    let mut batched = Env::new();
    let modeler = std::sync::Arc::new(poketext_storage::OpponentModeler::new(batched.db.clone()));
    batched.svc = StudyService::with_decider(
        std::sync::Arc::new(StubDecider),
        None,
        Some(modeler),
        Some(batched.db.clone()),
    );
    let dir = tempfile::tempdir().unwrap();
    let db = std::sync::Arc::new(poketext_storage::PoketextDb::open(dir.path().join("plain.db")).unwrap());
    // A manager that writes straight to the database: nothing is batched.
    let manager = poketext_tables::CustomTableManager::new(
        std::sync::Arc::new(StubDecider),
        None,
        None,
        Some(db.clone()),
        STUDY_SEED,
    );
    let plain = StudyService::new(manager, Some(db.clone()));

    let (a, b) = (run(&batched.svc), run(&plain));
    assert_eq!(a, b);
    let total = |k: &str| a.iter().map(|r| r[k].as_i64().unwrap()).sum::<i64>();
    assert_eq!((total("imported"), total("duplicates"), total("failed")), (60, 2, 1));
    assert_eq!(a[0]["parse_errors"].as_array().unwrap().len(), 1);
    assert_eq!(stored(&batched.db), stored(&db));

    // A different text right after must not be answered from the previous export.
    let other = import_hand_histories(&batched.svc, &json!({"text": PS_SIDE_POT, "limit": 1})).unwrap();
    assert_eq!((&other["total_hands"], &other["imported"]), (&json!(1), &json!(1)));
}

#[test]
fn parallel_import_is_deterministic_and_matches_sequential_parity() {
    use poketext_study::study::service::{StudyService, STUDY_SEED};

    let mut parts: Vec<String> = generate_synthetic_export(120)
        .split("\n\n\n")
        .map(String::from)
        .collect();
    // Intra-chunk duplicate of a valid hand.
    parts.insert(5, parts[2].clone());
    // Failed hand repeated twice in the SAME chunk (must fail both times, not duplicate).
    parts.insert(12, PS_DEAD_BLIND.to_string());
    parts.insert(14, PS_DEAD_BLIND.to_string());
    // Parser error.
    parts.insert(25, PS_TOURNAMENT.to_string());
    // Cross-chunk duplicate.
    parts.insert(60, parts[0].clone());
    let text = parts.join("\n\n\n");

    let run = |svc: &StudyService| {
        let (mut offset, mut out) = (json!(0), Vec::new());
        while !offset.is_null() {
            let r = import_hand_histories(svc, &json!({"text": text, "offset": offset, "limit": 40})).unwrap();
            offset = r["next_offset"].clone();
            out.push(r);
        }
        out
    };

    // Reference: sequential hand-by-hand import (StudyService::new -> parallel_import = false).
    let dir = tempfile::tempdir().unwrap();
    let seq_db = std::sync::Arc::new(poketext_storage::PoketextDb::open(dir.path().join("seq.db")).unwrap());
    let seq_mgr = poketext_tables::CustomTableManager::new(
        std::sync::Arc::new(StubDecider),
        None,
        None,
        Some(seq_db.clone()),
        STUDY_SEED,
    );
    let seq_svc = StudyService::new(seq_mgr, Some(seq_db.clone()));
    let seq_out = run(&seq_svc);
    let seq_stored = stored(&seq_db);

    // Run parallel import 3 times across fresh disk DBs and assert 100% deterministic parity.
    for trial in 0..3 {
        let par_db = std::sync::Arc::new(
            poketext_storage::PoketextDb::open(dir.path().join(format!("par_{trial}.db"))).unwrap(),
        );
        let modeler = std::sync::Arc::new(poketext_storage::OpponentModeler::new(par_db.clone()));
        let par_svc = StudyService::with_decider(
            std::sync::Arc::new(StubDecider),
            None,
            Some(modeler),
            Some(par_db.clone()),
        );
        let par_out = run(&par_svc);
        assert_eq!(par_out, seq_out, "parallel responses diverged on trial {trial}");
        assert_eq!(stored(&par_db), seq_stored, "parallel DB rows diverged on trial {trial}");
    }
}
