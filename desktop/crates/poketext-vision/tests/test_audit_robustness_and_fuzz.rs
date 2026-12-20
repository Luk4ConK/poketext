//! Deep robustness, edge-case, policy, and fuzz audit suite for `poketext-vision`.
//!
//! Covers:
//! - Strict policy audit: verifies zero folder watcher / polling / background threads.
//! - Adversarial JSON extraction payloads: duplicate cards across hero/board/revealed seats,
//!   villain-before-hero card collision priority, 3-card villain hole cards, invalid card strings,
//!   missing stacks/blinds, unreadable stack with bet > 100bb, negative/NaN/Infinity/huge/tiny
//!   numbers (`1e307`, `1e-309`), >9 seats, <2 seats, duplicate names (including 32-char prefix &
//!   case collisions), missing button/hero seat, non-poker-table refusals, non-object JSON.
//! - Deterministic randomized fuzzing of 5,000 adversarial vision JSON payloads (zero panics +
//!   strict simulator draft invariants on every `Ok` output).
//! - Backend edge cases (`ClaudeCodeBackend`, `AnthropicApiBackend`, `ScreenshotReader::decode_image`).
//! - Folder import edge cases: empty folder, subfolders (non-recursive), hidden dotfiles,
//!   mixed-case extensions (`.PNG`, `.JPG`, `.JPEG`, `.WEBP`), unsupported extensions, Unicode
//!   filenames, symlinks (broken / directory / file), timestamp ordering stability, corrupt &
//!   truncated image files, renamed JPEG with `.png` extension, huge (>5 MiB) image files.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use poketext_vision::folder::{list_images, read_image_file, sniff_image_media_type};
use poketext_vision::{
    build_builder_draft, normalize_card, read_screenshot_payload, read_screenshot_with_backend,
    AnthropicApiBackend, ClaudeCodeBackend, CommandRunner, ScreenshotReader, SubprocessResult,
    VisionBackend, VisionReadOutput, VisionReadRequest, VisionUsage, MAX_IMAGE_BYTES,
};
use serde_json::{json, Value};

const PNG_1PX_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn png_1px() -> Vec<u8> {
    BASE64_STANDARD.decode(PNG_1PX_B64).unwrap()
}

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

    fn gen_bool(&mut self, num: usize, den: usize) -> bool {
        self.gen_range(den) < num
    }
}

// ------------------------------------------------------------------ draft invariant checker

fn split_2char_cards(s: &str) -> Vec<String> {
    assert_eq!(s.len() % 2, 0, "card string must have even byte length: {s:?}");
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let c = &s[i..i + 2];
        assert!(
            normalize_card(c).as_deref() == Some(c),
            "non-canonical card {c:?} in {s:?}"
        );
        out.push(c.to_string());
    }
    out
}

fn assert_draft_invariants(out: &Value) {
    let d = out.get("draft").expect("draft key");
    assert!(out["warnings"].is_array());
    assert!(out["uncertain_fields"].is_array());
    assert!(out["notes"].is_string());

    let seats = d["seats"].as_array().expect("seats array");
    let n = seats.len();
    assert!((2..=9).contains(&n), "invalid seat count: {n}");

    let btn = d["button_seat"].as_u64().expect("button_seat u64") as usize;
    let hero = d["hero_seat"].as_u64().expect("hero_seat u64") as usize;
    assert!(btn < n, "button_seat {btn} >= {n}");
    assert!(hero < n, "hero_seat {hero} >= {n}");

    let sb = d["small_blind"].as_f64().expect("finite small_blind");
    let bb = d["big_blind"].as_f64().expect("finite big_blind");
    let ante = d["ante"].as_f64().expect("finite ante");
    assert!(sb.is_finite() && sb > 0.0, "bad sb: {sb}");
    assert!(bb.is_finite() && bb > 0.0, "bad bb: {bb}");
    assert!(ante.is_finite() && ante >= 0.0, "bad ante: {ante}");

    if !d["initial_pot_bb"].is_null() {
        let pot = d["initial_pot_bb"].as_f64().expect("finite initial_pot_bb");
        assert!(pot.is_finite() && pot >= 0.0, "bad pot: {pot}");
    }
    if !d["call_amount_bb"].is_null() {
        let call = d["call_amount_bb"].as_f64().expect("finite call_amount_bb");
        assert!(call.is_finite() && call >= 0.0, "bad call: {call}");
    }

    let street = d["street"].as_str().expect("street str");
    let board_str = d["initial_board"].as_str().expect("board str");
    let board_cards = split_2char_cards(board_str);
    let expected_street = match board_cards.len() {
        0 => "preflop",
        3 => "flop",
        4 => "turn",
        5 => "river",
        other => panic!("invalid board len {other}"),
    };
    assert_eq!(street, expected_street);

    let mut used_cards: HashSet<String> = HashSet::new();
    for c in &board_cards {
        assert!(used_cards.insert(c.clone()), "duplicate board card {c}");
    }

    let mut seen_names: HashSet<String> = HashSet::new();
    for (idx, s) in seats.iter().enumerate() {
        let name = s["player_id"].as_str().expect("player_id str");
        assert!(!name.trim().is_empty(), "empty player_id at seat {idx}");
        assert!(name.chars().count() <= 32, "player_id too long: {name:?}");
        assert!(
            seen_names.insert(name.to_lowercase()),
            "duplicate player_id {name:?}"
        );

        let stack = s["stack_bb"].as_f64().expect("finite stack_bb");
        let bet = s["street_bet_bb"].as_f64().expect("finite street_bet_bb");
        assert!(stack.is_finite() && stack >= 1.0, "bad stack_bb {stack} at seat {idx}");
        assert!(bet.is_finite() && bet >= 0.0, "bad street_bet_bb {bet} at seat {idx}");
        assert!(
            bet <= stack + 0.01,
            "street_bet_bb ({bet}) exceeds stack_bb ({stack}) at seat {idx}"
        );

        let hole = s["hole_cards"].as_str().expect("hole_cards str");
        let shown = s["shown_cards"].as_str().expect("shown_cards str");
        if idx == hero {
            assert_eq!(s["controller"], "human");
            assert!(shown.is_empty());
            if !hole.is_empty() {
                let hc = split_2char_cards(hole);
                assert_eq!(hc.len(), 2);
                for c in hc {
                    assert!(
                        used_cards.insert(c.clone()),
                        "duplicate card {c} between hero and board/other seats"
                    );
                }
            }
        } else {
            assert_eq!(s["controller"], "manual");
            assert!(hole.is_empty());
            if !shown.is_empty() {
                let sc = split_2char_cards(shown);
                assert_eq!(sc.len(), 2);
                for c in sc {
                    assert!(
                        used_cards.insert(c.clone()),
                        "duplicate card {c} in shown_cards"
                    );
                }
            }
        }
    }
}

// ------------------------------------------------------------------ policy check

#[test]
fn test_strict_policy_no_watcher_or_polling_in_folder_module() {
    // Source-level audit: verify `poketext-vision` Cargo.toml and folder.rs have zero watcher/polling deps or threads.
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cargo_toml = fs::read_to_string(manifest_dir.join("Cargo.toml")).unwrap();
    for forbidden in ["notify", "watchexec", "hotwatch", "tokio"] {
        assert!(
            !cargo_toml.to_lowercase().contains(forbidden),
            "forbidden watcher/async dependency {forbidden:?} found in Cargo.toml"
        );
    }
    let folder_rs = fs::read_to_string(manifest_dir.join("src/folder.rs")).unwrap();
    for forbidden in ["thread::spawn", "thread::sleep", "watch", "poll", "loop {"] {
        // Ignore doc comments
        let code_lines: String = folder_rs
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code_lines.to_lowercase().contains(forbidden),
            "forbidden watcher/polling construct {forbidden:?} found in src/folder.rs"
        );
    }
}

// ------------------------------------------------------------------ adversarial draft edge cases

#[test]
fn test_villain_before_hero_cannot_steal_hero_cards_and_3card_villain_rejected() {
    let extraction = json!({
        "is_poker_table": true,
        "game": {"variant": "nlhe", "format": "cash", "small_blind": 0.5, "big_blind": 1.0, "stack_units": "big_blinds"},
        "street": "flop",
        "board": ["Kh", "7d", "2c"],
        "pot": 10.0,
        "pot_includes_current_bets": false,
        "hero_to_act": true,
        "seats": [
            // Villain appears BEFORE Hero and hallucinates Hero's As!
            {"name": "Villain1", "stack": 80, "bet": 0, "status": "active", "is_hero": false, "is_button": true, "hole_cards": ["As", "Qc"]},
            // Villain with 3 cards (PLO/hallucination)
            {"name": "Villain2", "stack": 80, "bet": 0, "status": "active", "is_hero": false, "is_button": false, "hole_cards": ["Js", "Jd", "Jh"]},
            // Hero at seat 2
            {"name": "Hero", "stack": 100, "bet": 0, "status": "active", "is_hero": true, "is_button": false, "hole_cards": ["As", "Kd"]},
        ],
    });
    let out = build_builder_draft(&extraction, None).unwrap();
    assert_draft_invariants(&out);
    // Hero keeps AsKd; both villains' colliding / 3-card hole_cards are dropped with warnings.
    assert_eq!(out["draft"]["seats"][2]["hole_cards"], "AsKd");
    assert_eq!(out["draft"]["seats"][0]["shown_cards"], "");
    assert_eq!(out["draft"]["seats"][1]["shown_cards"], "");
    let warnings = out["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("Villain1")));
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("Villain2")));
}

#[test]
fn test_extreme_numbers_tiny_bb_huge_stack_nan_inf_negative_never_produce_null_or_nan() {
    // Tiny big_blind (1e-309 -> 1/bb overflows to inf)
    let tiny_bb = json!({
        "is_poker_table": true,
        "game": {"variant": "nlhe", "format": "cash", "small_blind": 1e-310, "big_blind": 1e-309, "stack_units": "currency"},
        "street": "preflop",
        "board": [],
        "pot": 0.0,
        "seats": [
            {"name": "A", "stack": 0.0, "bet": 0.0, "status": "active", "is_hero": true, "is_button": true, "hole_cards": ["As", "Ks"]},
            {"name": "B", "stack": 1e10, "bet": 0.0, "status": "active", "is_hero": false, "is_button": false, "hole_cards": []},
        ]
    });
    let out_tiny = build_builder_draft(&tiny_bb, None).unwrap();
    assert_draft_invariants(&out_tiny);

    // Huge finite stack (1e307) in big_blinds mode (previously overflowed round_bb to Inf -> null!)
    let huge_stack = json!({
        "is_poker_table": true,
        "game": {"variant": "nlhe", "format": "cash", "small_blind": 1e306, "big_blind": 1e307, "stack_units": "big_blinds"},
        "street": "flop",
        "board": ["Ah", "7d", "2c"],
        "pot": 1e307,
        "pot_includes_current_bets": true,
        "seats": [
            {"name": "A", "stack": 1e307, "bet": 1e307, "status": "active", "is_hero": true, "is_button": true, "hole_cards": ["As", "Ks"]},
            {"name": "B", "stack": 1e307, "bet": 1e307, "status": "active", "is_hero": false, "is_button": false, "hole_cards": []},
        ]
    });
    let out_huge = build_builder_draft(&huge_stack, None).unwrap();
    assert_draft_invariants(&out_huge);

    // Negative / NaN / Infinity strings + unreadable stack with bet > 100bb
    let weird = json!({
        "is_poker_table": true,
        "game": {"variant": "plo", "format": "tournament", "small_blind": -1, "big_blind": "NaN", "ante": "-5", "stack_units": "big_blinds"},
        "street": "turn",
        "board": ["Ah", "Ah", "7d", "2c", "Qs", "bad"],
        "pot": "-10",
        "call_amount": "inf",
        "seats": [
            {"name": "  ", "stack": null, "bet": 150, "status": "active", "is_hero": true, "hole_cards": ["As", "Ks"]},
            {"name": "Hero", "stack": "NaN", "bet": "-3", "status": "active", "hole_cards": []},
            {"name": "hero", "stack": 0.2, "bet": "inf", "status": "all_in", "hole_cards": []},
        ]
    });
    let out_weird = build_builder_draft(&weird, Some(&json!({"big_blind": "NaN", "ante": "inf"}))).unwrap();
    assert_draft_invariants(&out_weird);
    // Seat 0 had unreadable stack + 150bb bet -> stack_bb must be >= 150.0
    assert!(out_weird["draft"]["seats"][0]["stack_bb"].as_f64().unwrap() >= 150.0);
}

#[test]
fn test_more_than_9_seats_missing_hero_button_and_non_object_inputs() {
    // 12 seats with hero and button at indices 10 and 11 (truncated to 9 -> fallback to 0 with warnings)
    let mut seats = Vec::new();
    for i in 0..12 {
        seats.push(json!({
            "name": "VeryLongPlayerNameThatExceeds32CharactersEasily",
            "stack": 100,
            "bet": 0,
            "status": "active",
            "is_hero": i == 10,
            "is_button": i == 11,
            "hole_cards": if i == 10 { json!(["As", "Ad"]) } else { json!([]) }
        }));
    }
    let ext = json!({
        "is_poker_table": true,
        "game": {"stack_units": "big_blinds"},
        "street": "preflop",
        "board": [],
        "seats": seats,
    });
    let out = build_builder_draft(&ext, None).unwrap();
    assert_draft_invariants(&out);
    assert_eq!(out["draft"]["seats"].as_array().unwrap().len(), 9);
    let warnings = out["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("más de 9")));
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("Hero")));
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("botón")));

    // Non-object / empty / <2 seats -> 422 cleanly, zero panics
    for bad in [Value::Null, json!([]), json!("str"), json!(42), json!({}), json!({"is_poker_table": true, "seats": [{"status": "active"}]})] {
        let err = build_builder_draft(&bad, None).unwrap_err();
        assert_eq!(err.status, 422);
    }
}

// ------------------------------------------------------------------ deterministic vision JSON fuzzing

fn rand_json_num(rng: &mut SplitMix64) -> Value {
    match rng.gen_range(14) {
        0 => Value::Null,
        1 => json!(0),
        2 => json!(0.5),
        3 => json!(1.0),
        4 => json!(2.5),
        5 => json!(100.0),
        6 => json!(-10.0),
        7 => json!("NaN"),
        8 => json!("inf"),
        9 => json!("-inf"),
        10 => json!(1e307),
        11 => json!(1e-309),
        12 => json!("not_a_number"),
        _ => json!((rng.next_u64() % 5000) as f64 / 10.0),
    }
}

fn rand_card_token(rng: &mut SplitMix64) -> Value {
    let tokens = [
        "As", "Kd", "Qh", "Jc", "Ts", "10h", "9♠", "2♣", "A♥", "7♦", "1x", "", "Ah", "??", "10",
    ];
    match rng.gen_range(18) {
        0 => Value::Null,
        1 => json!(123),
        2 => json!({}),
        _ => json!(tokens[rng.gen_range(tokens.len())]),
    }
}

fn rand_extraction(rng: &mut SplitMix64) -> Value {
    let variants = ["nlhe", "plo", "other", "unknown", ""];
    let formats = ["cash", "tournament", "unknown"];
    let units = ["currency", "chips", "big_blinds", "unknown", ""];
    let streets = ["preflop", "flop", "turn", "river", "unknown", "garbage"];
    let statuses = ["active", "folded", "all_in", "sitting_out", "empty", "weird"];
    let names = [
        Value::Null,
        json!(""),
        json!("   "),
        json!("Hero"),
        json!("hero"),
        json!("José ♠♥"),
        json!("VeryLongPlayerNameThatExceeds32CharactersEasily"),
        json!(12345),
    ];

    let board_len = rng.gen_range(8);
    let board: Vec<Value> = (0..board_len).map(|_| rand_card_token(rng)).collect();

    let seat_count = rng.gen_range(13);
    let mut seats = Vec::with_capacity(seat_count);
    for _ in 0..seat_count {
        if rng.gen_bool(1, 20) {
            seats.push(json!("not_an_object"));
            continue;
        }
        let hc_len = rng.gen_range(5);
        let hole_cards: Vec<Value> = (0..hc_len).map(|_| rand_card_token(rng)).collect();
        seats.push(json!({
            "screen_position": "bottom",
            "name": names[rng.gen_range(names.len())],
            "stack": rand_json_num(rng),
            "bet": rand_json_num(rng),
            "status": statuses[rng.gen_range(statuses.len())],
            "is_hero": rng.gen_bool(1, 4),
            "is_button": rng.gen_bool(1, 4),
            "is_to_act": rng.gen_bool(1, 4),
            "hole_cards": hole_cards,
        }));
    }

    json!({
        "is_poker_table": rng.gen_bool(9, 10),
        "game": {
            "variant": variants[rng.gen_range(variants.len())],
            "format": formats[rng.gen_range(formats.len())],
            "small_blind": rand_json_num(rng),
            "big_blind": rand_json_num(rng),
            "ante": rand_json_num(rng),
            "stack_units": units[rng.gen_range(units.len())],
            "table_name": names[rng.gen_range(names.len())],
            "straddle": match rng.gen_range(3) { 0 => Value::Null, 1 => json!(true), _ => json!(false) },
        },
        "street": streets[rng.gen_range(streets.len())],
        "board": board,
        "pot": rand_json_num(rng),
        "pot_includes_current_bets": match rng.gen_range(3) { 0 => Value::Null, 1 => json!(true), _ => json!(false) },
        "hero_to_act": rng.gen_bool(1, 2),
        "call_amount": rand_json_num(rng),
        "action_buttons": ["Fold", "Call 2", "Raise to 6"],
        "seats": seats,
        "uncertain_fields": if rng.gen_bool(1, 3) { json!(["seats[0].stack"]) } else { Value::Null },
        "notes": if rng.gen_bool(1, 2) { json!("nota") } else { Value::Null },
    })
}

#[test]
fn fuzz_vision_5000_adversarial_json_payloads_zero_panics_and_invariants() {
    // Seed documented in desktop/reports/track_g_study_vision_audit.md
    let mut rng = SplitMix64::new(0x7151_0AF0_2026_u64);
    let mut ok_count = 0usize;
    let mut err_count = 0usize;

    for _ in 0..5_000 {
        let ext = rand_extraction(&mut rng);
        let hints = if rng.gen_bool(1, 2) {
            Some(json!({
                "big_blind": rand_json_num(&mut rng),
                "small_blind": rand_json_num(&mut rng),
                "ante": rand_json_num(&mut rng),
                "straddle": rng.gen_bool(1, 3),
                "stack_units": if rng.gen_bool(1, 3) { json!("big_blinds") } else { Value::Null },
            }))
        } else {
            None
        };
        match build_builder_draft(&ext, hints.as_ref()) {
            Ok(out) => {
                assert_draft_invariants(&out);
                ok_count += 1;
            }
            Err(e) => {
                assert_eq!(e.status, 422);
                err_count += 1;
            }
        }
    }
    assert!(ok_count > 500 && err_count > 100, "unexpected fuzz split: ok={ok_count} err={err_count}");
}

// ------------------------------------------------------------------ backend edge cases

struct StaticRunner(String, i32);

impl CommandRunner for StaticRunner {
    fn run(
        &self,
        _program: &str,
        _args: &[String],
        _stdin_data: &str,
        _cwd: &Path,
        _env: &[(std::ffi::OsString, std::ffi::OsString)],
        _timeout: Duration,
    ) -> poketext_vision::Result<SubprocessResult> {
        Ok(SubprocessResult {
            stdout: self.0.clone(),
            stderr: String::new(),
            exit_code: self.1,
        })
    }
}

struct StubBackend(Value);

impl VisionBackend for StubBackend {
    fn kind(&self) -> &str {
        "api"
    }
    fn read_table(&self, req: &VisionReadRequest) -> poketext_vision::Result<VisionReadOutput> {
        Ok(VisionReadOutput {
            extraction: self.0.clone(),
            model: req.model.clone(),
            backend: "api".into(),
            usage: VisionUsage::default(),
        })
    }
}

#[test]
fn test_backend_malformed_outputs_and_payload_validation() {
    // Non-object structured_output from ClaudeCodeBackend -> 502
    let bad_cli = serde_json::to_string(&json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "structured_output": [1, 2, 3],
    }))
    .unwrap();
    let backend = Arc::new(ClaudeCodeBackend::with_runner(
        Some("claude".into()),
        Duration::from_secs(5),
        Arc::new(StaticRunner(bad_cli, 0)),
    ));
    let reader = ScreenshotReader::with_backend(backend, None, None, Some("claude_code"));
    assert_eq!(reader.read(&png_1px(), "image/png", None).unwrap_err().status, 502);

    // Refusal from ClaudeCodeBackend -> 422
    let refusal_cli = serde_json::to_string(&json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "stop_reason": "refusal",
    }))
    .unwrap();
    let backend_ref = Arc::new(ClaudeCodeBackend::with_runner(
        Some("claude".into()),
        Duration::from_secs(5),
        Arc::new(StaticRunner(refusal_cli, 0)),
    ));
    let reader_ref = ScreenshotReader::with_backend(backend_ref, None, None, Some("claude_code"));
    assert_eq!(reader_ref.read(&png_1px(), "image/png", None).unwrap_err().status, 422);

    // Rate limit message from ClaudeCodeBackend -> 429
    let rl_cli = serde_json::to_string(&json!({
        "type": "result",
        "subtype": "error",
        "is_error": true,
        "result": "Rate limit reached (429)",
    }))
    .unwrap();
    let backend_rl = Arc::new(ClaudeCodeBackend::with_runner(
        Some("claude".into()),
        Duration::from_secs(5),
        Arc::new(StaticRunner(rl_cli, 1)),
    ));
    let reader_rl = ScreenshotReader::with_backend(backend_rl, None, None, Some("claude_code"));
    assert_eq!(reader_rl.read(&png_1px(), "image/png", None).unwrap_err().status, 429);

    // AnthropicApiBackend: max_tokens -> 502, non-object JSON -> 502, invalid JSON -> 502
    assert_eq!(
        AnthropicApiBackend::parse_response_body(&json!({"stop_reason": "max_tokens"}), "m")
            .unwrap_err()
            .status,
        502
    );
    assert_eq!(
        AnthropicApiBackend::parse_response_body(
            &json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "[1,2]"}]}),
            "m"
        )
        .unwrap_err()
        .status,
        502
    );
    assert_eq!(
        AnthropicApiBackend::parse_response_body(
            &json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "{broken"}]}),
            "m"
        )
        .unwrap_err()
        .status,
        502
    );

    // read_screenshot_payload rejects non-object JSON with 400
    assert_eq!(read_screenshot_payload(&json!([])).unwrap_err().status, 400);
    assert_eq!(read_screenshot_payload(&json!({})).unwrap_err().status, 400);

    // Non-poker table refusal propagated through read_screenshot_with_backend as 422
    let non_poker = Arc::new(StubBackend(json!({"is_poker_table": false})));
    let err = read_screenshot_with_backend(&png_1px(), "image/png", &json!({}), non_poker).unwrap_err();
    assert_eq!(err.status, 422);
}

// ------------------------------------------------------------------ folder & image file edge cases

fn write_mtime(path: &Path, data: &[u8], mtime_ms: u64) {
    let mut f = File::create(path).unwrap();
    f.write_all(data).unwrap();
    f.flush().unwrap();
    f.set_modified(UNIX_EPOCH + Duration::from_millis(mtime_ms))
        .unwrap();
}

#[test]
fn test_folder_empty_hidden_unicode_mixed_case_timestamp_ties_and_corrupt_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    // 1. Empty folder returns empty Vec cleanly
    assert!(list_images(dir).unwrap().is_empty());

    // 2. Passing a file path to list_images returns 400
    let regular_file = dir.join("single.png");
    fs::write(&regular_file, png_1px()).unwrap();
    assert_eq!(list_images(&regular_file).unwrap_err().status, 400);
    fs::remove_file(&regular_file).unwrap();

    // 3. Populate mixed-case extensions, Unicode filenames, hidden dotfiles, equal timestamps, subfolders
    let png = png_1px();
    let jpg = b"\xff\xd8\xff\xe0\x00\x10JFIF";
    let webp = b"RIFF\x10\x00\x00\x00WEBPVP8 ";

    // Equal timestamps: must tie-break deterministically ascending by filename
    write_mtime(&dir.join("beta_mesa_♠.PNG"), &png, 1_700_000_005_000);
    write_mtime(&dir.join("alpha_日本語.JPG"), jpg, 1_700_000_005_000);
    write_mtime(&dir.join("gamma_español.JPEG"), jpg, 1_700_000_005_000);
    write_mtime(&dir.join("newest_table.WEBP"), webp, 1_700_000_010_000);

    // Hidden dotfiles MUST be skipped (macOS AppleDouble `._*` / hidden `.dot.png`)
    write_mtime(&dir.join(".hidden.png"), &png, 1_700_000_099_000);
    write_mtime(&dir.join("._appledouble.png"), b"not a png", 1_700_000_099_000);

    // Unsupported extensions and subfolders MUST be skipped
    write_mtime(&dir.join("no_ext"), &png, 1_700_000_099_000);
    write_mtime(&dir.join("table.svg"), b"<svg/>", 1_700_000_099_000);
    write_mtime(&dir.join("table.gif"), b"GIF89a", 1_700_000_099_000);
    let sub = dir.join("sub_folder");
    fs::create_dir(&sub).unwrap();
    write_mtime(&sub.join("inside.png"), &png, 1_700_000_099_000);

    // Symlink tests (best-effort on Windows where SeCreateSymbolicLinkPrivilege may be restricted)
    #[cfg(windows)]
    {
        let _ = std::os::windows::fs::symlink_file(
            dir.join("does_not_exist.png"),
            dir.join("broken_link.png"),
        );
        let _ = std::os::windows::fs::symlink_dir(&sub, dir.join("dir_link.png"));
    }
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink(
            dir.join("does_not_exist.png"),
            dir.join("broken_link.png"),
        );
        let _ = std::os::unix::fs::symlink(&sub, dir.join("dir_link.png"));
    }

    let entries = list_images(dir).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "newest_table.WEBP",
            "alpha_日本語.JPG",
            "beta_mesa_♠.PNG",
            "gamma_español.JPEG",
        ]
    );

    // 4. Corrupt / truncated image files rejected with 400
    let corrupt_txt = dir.join("corrupt.png");
    fs::write(&corrupt_txt, b"<html>not an image</html>").unwrap();
    assert_eq!(read_image_file(&corrupt_txt).unwrap_err().status, 400);

    let truncated_jpg = dir.join("trunc.jpg");
    fs::write(&truncated_jpg, [0xFF, 0xD8]).unwrap();
    assert_eq!(read_image_file(&truncated_jpg).unwrap_err().status, 400);

    let truncated_webp = dir.join("trunc.webp");
    fs::write(&truncated_webp, b"RIFF1234XXXX").unwrap();
    assert_eq!(read_image_file(&truncated_webp).unwrap_err().status, 400);

    // 5. Misnamed valid JPEG saved with .png extension gets sniffed as image/jpeg
    let renamed = dir.join("actually_jpeg.png");
    fs::write(&renamed, jpg).unwrap();
    let (_, mt) = read_image_file(&renamed).unwrap();
    assert_eq!(mt, "image/jpeg");
    assert_eq!(sniff_image_media_type(b"GIF89a1234"), Some("image/gif"));
    assert_eq!(sniff_image_media_type(b"random garbage"), None);

    // 6. Oversized valid-header PNG (> 5 MiB) -> 413
    let huge = dir.join("huge_valid_hdr.png");
    let mut big = Vec::with_capacity(MAX_IMAGE_BYTES + 1);
    big.extend_from_slice(&png);
    big.resize(MAX_IMAGE_BYTES + 1, 0);
    fs::write(&huge, big).unwrap();
    assert_eq!(read_image_file(&huge).unwrap_err().status, 413);
}
