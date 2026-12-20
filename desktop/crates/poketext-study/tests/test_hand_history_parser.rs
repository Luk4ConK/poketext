//! Full port of `tests/test_hand_history_parser.py`.

use std::collections::{BTreeMap, BTreeSet};

use poketext_study::history::parser::{
    normalize_card, parse_amount, parse_hand, parse_hand_histories, split_hands, ParsedHand,
};

// --------------------------------------------------------------------- fixtures
mod common;
use common::*;


fn action_tuples<'a>(
    hand: &'a ParsedHand,
    street: Option<&str>,
) -> Vec<(&'a str, &'a str, &'a str, f64, f64, bool)> {
    hand.actions
        .iter()
        .filter(|a| street.is_none_or(|st| a.street == st))
        .map(|a| {
            (
                a.street.as_str(),
                a.player.as_str(),
                a.action.as_str(),
                a.amount_to,
                a.added,
                a.all_in,
            )
        })
        .collect()
}

fn assert_close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-7, "expected {a} ~= {b}");
}

// ------------------------------------------------------------------------ HelpersTests

#[test]
fn test_parse_amount_handles_currency_and_separators() {
    assert_eq!(parse_amount("$1,234.50").unwrap(), 1234.5);
    assert_eq!(parse_amount("€0.25").unwrap(), 0.25);
    assert_eq!(parse_amount("£10").unwrap(), 10.0);
    assert_eq!(parse_amount("1,000").unwrap(), 1000.0);
    assert_eq!(parse_amount("3,000").unwrap(), 3000.0);
    assert_eq!(parse_amount("$1,234,567").unwrap(), 1234567.0);
    assert_eq!(parse_amount("1.234,50").unwrap(), 1234.5);
    assert_eq!(parse_amount("$.5").unwrap(), 0.5);
    assert_eq!(parse_amount("$2.").unwrap(), 2.0);
    assert!(parse_amount("abc").is_err());
}

#[test]
fn test_card_normalization() {
    assert_eq!(normalize_card("10h").unwrap(), "Th");
    assert_eq!(normalize_card("AS").unwrap(), "As");
    assert_eq!(normalize_card("td").unwrap(), "Td");
    assert_eq!(normalize_card("9C").unwrap(), "9c");
    assert_eq!(normalize_card("K♥").unwrap(), "Kh");
    assert!(normalize_card("1h").is_err());
    assert!(normalize_card("Ax").is_err());
}

#[test]
fn test_normalization_in_a_parsed_hand() {
    let text = PS_SITTING_OUT.replace("[Ah Td]", "[AH 10d]");
    let hand = parse_hand(&text).unwrap();
    assert_eq!(hand.hero_cards, vec!["Ah", "Td"]);
}

// ------------------------------------------------------------------------ PokerStarsShowdownTests

#[test]
fn test_ps_showdown_header_and_table() {
    let h = parse_hand(PS_SHOWDOWN).unwrap();
    assert_eq!(h.site, "pokerstars");
    assert_eq!(h.hand_id, "PS-254123456789");
    assert_eq!(h.started_at.as_deref(), Some("2026-12-18 21:30:00"));
    assert_eq!(h.table_name, "Aldebaran III");
    assert_eq!(h.max_seats, Some(6));
    assert_eq!(h.currency.as_deref(), Some("$"));
    assert_eq!((h.small_blind, h.big_blind), (0.5, 1.0));
    assert_eq!((h.ante, h.straddle), (0.0, 0.0));
    assert_eq!(h.button_seat_no, 3);
    assert!(h.warnings.is_empty());
}

#[test]
fn test_ps_showdown_seats() {
    let h = parse_hand(PS_SHOWDOWN).unwrap();
    let seat_nos: Vec<i64> = h.seats.iter().map(|s| s.seat_no).collect();
    assert_eq!(seat_nos, vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(h.seats[3].name, "Dave");
    assert_eq!(h.seats[3].stack, 1234.5);
    assert!(!h.seats.iter().any(|s| s.sitting_out));
}

#[test]
fn test_ps_showdown_hero_and_posts() {
    let h = parse_hand(PS_SHOWDOWN).unwrap();
    assert_eq!(h.hero.as_deref(), Some("Hero"));
    assert_eq!(h.hero_cards, vec!["Ah", "Kd"]);
    let posts: Vec<(&str, &str, f64)> = h
        .posts
        .iter()
        .map(|p| (p.player.as_str(), p.kind.as_str(), p.amount))
        .collect();
    assert_eq!(posts, vec![("Dave", "sb", 0.5), ("Eve", "bb", 1.0)]);
}

#[test]
fn test_ps_showdown_preflop_amount_to_across_multiple_raises() {
    let h = parse_hand(PS_SHOWDOWN).unwrap();
    let pre = action_tuples(&h, Some("preflop"));
    assert_eq!(
        pre,
        vec![
            ("preflop", "Frank", "fold", 0.0, 0.0, false),
            ("preflop", "Alice", "raise", 3.0, 3.0, false),
            ("preflop", "Bob", "fold", 0.0, 0.0, false),
            ("preflop", "Hero", "call", 3.0, 3.0, false),
            ("preflop", "Dave", "raise", 15.0, 14.5, false),
            ("preflop", "Eve", "fold", 0.0, 0.0, false),
            ("preflop", "Alice", "raise", 40.0, 37.0, false),
            ("preflop", "Hero", "call", 40.0, 37.0, false),
            ("preflop", "Dave", "fold", 0.0, 0.0, false),
        ]
    );
}

#[test]
fn test_ps_showdown_postflop_commitments_reset_each_street() {
    let h = parse_hand(PS_SHOWDOWN).unwrap();
    assert_eq!(
        action_tuples(&h, Some("flop")),
        vec![
            ("flop", "Alice", "check", 0.0, 0.0, false),
            ("flop", "Hero", "bet", 30.0, 30.0, false),
            ("flop", "Alice", "call", 30.0, 30.0, false),
        ]
    );
    let turn: Vec<(&str, f64)> = h
        .actions
        .iter()
        .filter(|a| a.street == "turn")
        .map(|a| (a.action.as_str(), a.amount_to))
        .collect();
    assert_eq!(turn, vec![("check", 0.0), ("bet", 20.0), ("call", 20.0)]);
}

#[test]
fn test_ps_showdown_river_all_in_call_and_uncalled_bet() {
    let h = parse_hand(PS_SHOWDOWN).unwrap();
    let river = action_tuples(&h, Some("river"));
    assert_eq!(
        *river.last().unwrap(),
        ("river", "Alice", "call", 10.0, 10.0, true)
    );
    assert_eq!(river[1], ("river", "Hero", "bet", 30.0, 30.0, false));
    assert_eq!(
        h.uncalled_returned,
        BTreeMap::from([("Hero".to_string(), 20.0)])
    );
    assert_eq!(h.actions.iter().filter(|a| a.all_in).count(), 1);
}

#[test]
fn test_ps_showdown_board_showdown_and_results() {
    let h = parse_hand(PS_SHOWDOWN).unwrap();
    assert_eq!(h.board, vec!["Ks", "7d", "2c", "Jh", "3s"]);
    assert_eq!(
        h.shown_cards,
        BTreeMap::from([
            ("Alice".to_string(), vec!["Qs".to_string(), "Qd".to_string()]),
            ("Hero".to_string(), vec!["Ah".to_string(), "Kd".to_string()]),
        ])
    );
    assert_eq!(h.collected, BTreeMap::from([("Hero".to_string(), 212.0)]));
    assert_eq!(h.total_pot, Some(216.0));
    assert_eq!(h.rake, Some(4.0));
}

// ------------------------------------------------------------------------ GGPokerTests

#[test]
fn test_gg_ante_and_straddle() {
    let h = parse_hand(GG_ANTE_STRADDLE).unwrap();
    assert_eq!(h.site, "ggpoker");
    assert_eq!(h.hand_id, "GG-RC1234567890");
    assert_eq!(h.started_at.as_deref(), Some("2026-12-18 21:30:00"));
    assert_eq!(h.currency.as_deref(), Some("$"));
    assert_eq!((h.small_blind, h.big_blind), (0.01, 0.02));
    assert_eq!(h.ante, 0.01);
    assert_eq!(h.straddle, 0.04);
    assert_eq!(h.button_seat_no, 1);
    assert_eq!(h.hero.as_deref(), Some("Hero"));
    assert_eq!(h.hero_cards, vec!["Ah", "Kd"]);
    let kinds: Vec<&str> = h.posts.iter().map(|p| p.kind.as_str()).collect();
    assert_eq!(
        kinds,
        vec!["ante", "ante", "ante", "ante", "ante", "sb", "bb", "straddle"]
    );
    assert_eq!(h.posts.last().unwrap().player, "9c0d1e2f");
    assert!(h.warnings.is_empty());
}

#[test]
fn test_gg_ante_does_not_count_but_blinds_and_straddle_do() {
    let h = parse_hand(GG_ANTE_STRADDLE).unwrap();
    let mut pre = BTreeMap::new();
    for a in h.actions.iter().filter(|a| a.street == "preflop") {
        pre.insert((a.player.as_str(), a.action.as_str()), (a.amount_to, a.added));
    }
    assert_close(pre[&("Hero", "raise")].0, 0.12);
    assert_close(pre[&("Hero", "raise")].1, 0.10);
    assert_close(pre[&("9c0d1e2f", "call")].0, 0.12);
    assert_close(pre[&("9c0d1e2f", "call")].1, 0.08);
    let calls: Vec<_> = h
        .actions
        .iter()
        .filter(|a| a.player == "1a2b3c4d" && a.action == "call")
        .collect();
    assert_close(calls[0].amount_to, 0.04);
    assert_close(calls[1].amount_to, 0.12);
}

#[test]
fn test_gg_flop_uncalled_bet_and_summary() {
    let h = parse_hand(GG_ANTE_STRADDLE).unwrap();
    assert_eq!(h.board, vec!["Kc", "8h", "3d"]);
    assert_close(h.uncalled_returned["Hero"], 0.20);
    assert_close(h.collected["Hero"], 0.40);
    assert_close(h.total_pot.unwrap_or(0.0), 0.42);
    assert_close(h.rake.unwrap_or(0.0), 0.02);
    assert!(h.shown_cards.is_empty());
}

#[test]
fn test_gg_showdown_all_in_and_hero_only_dealt_cards() {
    let h = parse_hand(GG_SHOWDOWN).unwrap();
    assert_eq!(h.hero.as_deref(), Some("Hero"));
    assert_eq!(h.hero_cards, vec!["Qh", "Qc"]);
    let flop = action_tuples(&h, Some("flop"));
    assert_eq!((flop[0].2, flop[0].3), ("bet", 1.5));
    assert_eq!((flop[1].2, flop[1].3), ("raise", 5.5));
    assert_eq!((flop[2].0, flop[2].1, flop[2].2), ("flop", "Hero", "raise"));
    assert_close(flop[2].3, 8.8);
    assert_close(flop[2].4, 7.3);
    assert!(flop[2].5);
    assert_close(flop[3].3, 8.8);
    assert!(!flop[3].5);
    assert_eq!(h.shown_cards["a1b2c3d4"], vec!["Kh", "Kd"]);
    assert_eq!(h.shown_cards["Hero"], vec!["Qh", "Qc"]);
    assert_close(h.collected["Hero"], 19.10);
    assert_close(h.rake.unwrap_or(0.0), 0.95);
    assert_eq!(h.board, vec!["Qd", "7s", "2h", "3c", "9s"]);
}

#[test]
fn test_gg_cashout_line_adds_warning() {
    let text = GG_SHOWDOWN.replace(
        "Hero collected $19.10 from pot",
        "Hero collected $19.10 from pot\nHero cashed out the hand for $19.00 | Cash Out Fee $0.10",
    );
    let h = parse_hand(&text).unwrap();
    assert!(h.warnings.iter().any(|w| w.to_lowercase().contains("cash")));
}

// ------------------------------------------------------------------------ SidePotAndAllInTests

#[test]
fn test_side_pot_euro_currency_and_sparse_seats() {
    let h = parse_hand(PS_SIDE_POT).unwrap();
    assert_eq!(h.currency.as_deref(), Some("€"));
    let seat_nos: Vec<i64> = h.seats.iter().map(|s| s.seat_no).collect();
    assert_eq!(seat_nos, vec![1, 2, 4, 6]);
    assert_eq!(h.seats[0].stack, 25.0);
    assert_eq!(h.button_seat_no, 2);
}

#[test]
fn test_side_pot_all_in_flags() {
    let h = parse_hand(PS_SIDE_POT).unwrap();
    let all_in: Vec<(&str, &str, &str)> = h
        .actions
        .iter()
        .filter(|a| a.all_in)
        .map(|a| (a.street.as_str(), a.player.as_str(), a.action.as_str()))
        .collect();
    assert_eq!(all_in, vec![("flop", "Ann", "raise"), ("turn", "Hero", "bet")]);
}

#[test]
fn test_side_pot_amounts_on_flop() {
    let h = parse_hand(PS_SIDE_POT).unwrap();
    assert_eq!(
        action_tuples(&h, Some("flop")),
        vec![
            ("flop", "Cat", "check", 0.0, 0.0, false),
            ("flop", "Hero", "bet", 5.0, 5.0, false),
            ("flop", "Ann", "raise", 8.0, 8.0, true),
            ("flop", "Cat", "call", 8.0, 8.0, false),
            ("flop", "Hero", "call", 8.0, 3.0, false),
        ]
    );
    assert_eq!(
        *action_tuples(&h, Some("preflop")).last().unwrap(),
        ("preflop", "Cat", "call", 2.0, 1.5, false)
    );
}

#[test]
fn test_side_pot_main_and_side_pot_collection() {
    let h = parse_hand(PS_SIDE_POT).unwrap();
    assert_eq!(
        h.collected,
        BTreeMap::from([("Ann".to_string(), 29.25), ("Hero".to_string(), 29.0)])
    );
    assert_eq!(h.total_pot, Some(60.25));
    assert_eq!(h.rake, Some(2.0));
    assert_close(
        h.collected.values().sum::<f64>() + h.rake.unwrap_or(0.0),
        h.total_pot.unwrap_or(0.0),
    );
    let shown_names: BTreeSet<&str> = h.shown_cards.keys().map(String::as_str).collect();
    assert_eq!(shown_names, BTreeSet::from(["Cat", "Hero", "Ann"]));
    assert_eq!(h.board, vec!["9c", "9d", "4h", "Qs", "2h"]);
    assert!(h.uncalled_returned.is_empty());
}

// ------------------------------------------------------------------------ SittingOutAndBlindTests

#[test]
fn test_sitting_out_and_out_of_hand_seats() {
    let h = parse_hand(PS_SITTING_OUT).unwrap();
    let by_name: BTreeMap<&str, _> = h.seats.iter().map(|s| (s.name.as_str(), s)).collect();
    assert!(by_name["Gina"].sitting_out);
    assert_eq!(by_name["Gina"].stack, 3000.0);
    assert!(by_name["Bob"].sitting_out);
    assert!(!by_name["Hero"].sitting_out);
    assert!(!by_name["Ann"].sitting_out);
    let seat_nos: Vec<i64> = h.seats.iter().map(|s| s.seat_no).collect();
    assert_eq!(seat_nos, vec![1, 2, 3, 5]);
}

#[test]
fn test_chips_without_currency_and_play_money_table() {
    let h = parse_hand(PS_SITTING_OUT).unwrap();
    assert!(h.currency.is_none());
    assert_eq!(h.max_seats, Some(6));
    assert_eq!(h.table_name, "Castor");
    assert_eq!((h.small_blind, h.big_blind), (10.0, 20.0));
    assert_eq!(h.seats[0].stack, 2000.0);
}

#[test]
fn test_heads_up_raise_uncalled_and_pot() {
    let h = parse_hand(PS_SITTING_OUT).unwrap();
    assert_eq!(
        action_tuples(&h, None)[0],
        ("preflop", "Hero", "raise", 40.0, 30.0, false)
    );
    assert_eq!(
        h.uncalled_returned,
        BTreeMap::from([("Hero".to_string(), 20.0)])
    );
    assert_eq!(h.collected, BTreeMap::from([("Hero".to_string(), 40.0)]));
    assert!(h.board.is_empty());
    assert_eq!((h.total_pot, h.rake), (Some(40.0), Some(0.0)));
}

#[test]
fn test_dead_blind_split_and_commitment() {
    let h = parse_hand(PS_DEAD_BLIND).unwrap();
    let posts: Vec<(&str, &str, f64)> = h
        .posts
        .iter()
        .map(|p| (p.player.as_str(), p.kind.as_str(), p.amount))
        .collect();
    assert_eq!(
        posts,
        vec![
            ("Ann", "sb", 1.0),
            ("Bob", "bb", 2.0),
            ("Newbie", "dead", 1.0),
            ("Newbie", "bb", 2.0),
        ]
    );
    assert!(h
        .warnings
        .iter()
        .any(|w| w.to_lowercase().contains("dead blind")));
    assert_eq!(
        action_tuples(&h, None)[0],
        ("preflop", "Newbie", "raise", 6.0, 4.0, false)
    );
    assert_eq!(
        h.uncalled_returned,
        BTreeMap::from([("Newbie".to_string(), 4.0)])
    );
    assert_eq!(h.collected, BTreeMap::from([("Newbie".to_string(), 6.0)]));
}

// ------------------------------------------------------------------------ RunItTwiceTests

#[test]
fn test_first_board_kept_with_warning() {
    let h = parse_hand(PS_RUN_IT_TWICE).unwrap();
    assert_eq!(h.board, vec!["Ks", "7d", "2c", "Jh", "3s"]);
    let rit_count = h
        .warnings
        .iter()
        .filter(|w| w.to_lowercase().contains("run-it-twice"))
        .count();
    assert_eq!(rit_count, 1);
    assert_eq!(
        h.collected,
        BTreeMap::from([("Vil".to_string(), 98.0), ("Hero".to_string(), 98.0)])
    );
    let flags: Vec<bool> = h.actions.iter().map(|a| a.all_in).collect();
    assert_eq!(flags, vec![true, true]);
    assert_eq!(
        action_tuples(&h, None)[0],
        ("preflop", "Hero", "raise", 100.0, 99.0, true)
    );
    assert_eq!(
        action_tuples(&h, None)[1],
        ("preflop", "Vil", "call", 100.0, 98.0, true)
    );
}

// ------------------------------------------------------------------------ ValidationTests

#[test]
fn test_tournament_is_rejected() {
    let err = parse_hand(PS_TOURNAMENT).unwrap_err();
    assert!(err.to_string().to_lowercase().contains("tournament"));
}

#[test]
fn test_omaha_is_rejected() {
    let err = parse_hand(PS_OMAHA).unwrap_err();
    assert!(err.to_string().to_lowercase().contains("omaha"));
}

#[test]
fn test_unknown_acting_player() {
    let text = PS_SIDE_POT.replace("Bob: folds", "Ghost: folds");
    let err = parse_hand(&text).unwrap_err();
    assert!(err.to_string().contains("Ghost"));
}

#[test]
fn test_bad_board_length() {
    let text = PS_SIDE_POT.replace("[9c 9d 4h Qs] [2h]", "[9c 9d 4h Qs] [2h 3h]");
    assert!(parse_hand(&text).is_err());
}

#[test]
fn test_missing_header_and_empty_text() {
    assert!(parse_hand("this is not a hand history").is_err());
    assert!(split_hands("").is_empty());
    assert!(split_hands("  \r\n\r\n").is_empty());
    assert_eq!(parse_hand_histories(""), (vec![], vec![]));
}

#[test]
fn test_unparseable_action_line_warns_but_does_not_fail() {
    let text = PS_SIDE_POT.replace("Hero: bets €5", "Hero: bets lots");
    let h = parse_hand(&text).unwrap();
    assert!(h.warnings.iter().any(|w| w.contains("Hero: bets lots")));
}

#[test]
fn test_unknown_lines_are_ignored() {
    let text = PS_SIDE_POT.replace(
        "*** HOLE CARDS ***",
        "*** HOLE CARDS ***\nBob said, \"gl\"\nCat is connected",
    );
    let h = parse_hand(&text).unwrap();
    assert!(h.warnings.is_empty());
}

// ------------------------------------------------------------------------ FileSplittingTests

fn multi_hand_file() -> String {
    let hands = [
        PS_SHOWDOWN,
        GG_ANTE_STRADDLE,
        PS_TOURNAMENT,
        PS_SITTING_OUT,
        PS_OMAHA,
        PS_SIDE_POT,
    ];
    let body = hands
        .iter()
        .map(|h| h.replace('\n', "\r\n"))
        .collect::<Vec<_>>()
        .join("\r\n\r\n\r\n");
    format!("\u{feff}{body}\r\n\r\n\r\n")
}

#[test]
fn test_split_hands_handles_bom_and_crlf() {
    let chunks = split_hands(&multi_hand_file());
    assert_eq!(chunks.len(), 6);
    for chunk in &chunks {
        assert!(!chunk.contains('\r'));
        assert!(!chunk.contains('\u{feff}'));
        assert!(chunk.lines().next().unwrap().contains("Hand #"));
    }
    assert!(chunks[0].starts_with("PokerStars Hand #254123456789"));
    assert!(chunks[1].starts_with("Poker Hand #RC1234567890"));
    assert_eq!(chunks[0], PS_SHOWDOWN);
}

#[test]
fn test_parse_hand_histories_collects_errors_and_continues() {
    let (hands, errors) = parse_hand_histories(&multi_hand_file());
    let hand_ids: Vec<&str> = hands.iter().map(|h| h.hand_id.as_str()).collect();
    assert_eq!(
        hand_ids,
        vec![
            "PS-254123456789",
            "GG-RC1234567890",
            "PS-254333000777",
            "PS-254999000111",
        ]
    );
    let indices: Vec<u64> = errors
        .iter()
        .map(|e| e["index"].as_u64().unwrap())
        .collect();
    assert_eq!(indices, vec![2, 4]);
    assert_eq!(errors[0]["hand_id"], "PS-254777000999");
    assert!(errors[0]["error"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("tournament"));
    assert_eq!(errors[1]["hand_id"], "PS-254888000222");
    assert!(errors[1]["error"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("omaha"));
}

#[test]
fn test_parse_hand_rejects_multiple_hands() {
    let combined = format!("{PS_SHOWDOWN}\n\n\n{GG_ANTE_STRADDLE}");
    assert!(parse_hand(&combined).is_err());
}

#[test]
fn test_parse_hand_accepts_bom_and_crlf() {
    let text = format!("\u{feff}{}", PS_SIDE_POT.replace('\n', "\r\n"));
    let h = parse_hand(&text).unwrap();
    assert_eq!(h.hand_id, "PS-254999000111");
}

#[test]
fn test_crashing_hand_becomes_error_entry() {
    let broken = "PokerStars Hand #1:  Hold'em No Limit ($1/$2 USD) - 2026/12/18 21:30:00 ET\nTable 'X' 6-max Seat #1 is the button\n";
    let (hands, errors) = parse_hand_histories(&format!("{broken}\n\n\n{PS_SIDE_POT}"));
    assert_eq!(hands.len(), 1);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["hand_id"], "PS-1");
}

#[test]
fn test_parsed_hand_json_keys_match_python_dataclass() {
    let h = parse_hand(PS_SHOWDOWN).unwrap();
    let v = serde_json::to_value(&h).unwrap();
    let obj = v.as_object().unwrap();
    for key in [
        "site",
        "hand_id",
        "started_at",
        "table_name",
        "max_seats",
        "currency",
        "small_blind",
        "big_blind",
        "ante",
        "straddle",
        "button_seat_no",
        "seats",
        "hero",
        "hero_cards",
        "posts",
        "actions",
        "board",
        "shown_cards",
        "collected",
        "uncalled_returned",
        "total_pot",
        "rake",
        "warnings",
    ] {
        assert!(obj.contains_key(key), "missing key {key}");
    }
    let roundtrip: ParsedHand = serde_json::from_value(v).unwrap();
    assert_eq!(roundtrip, h);
}
