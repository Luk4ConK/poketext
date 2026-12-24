//! Full Rust port of `tests/test_screenshot_reader.py` plus `folder` batch listing tests.
//! Zero network or external CLI calls: backends and subprocesses are mocked via traits.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use poketext_vision::folder::{list_images, read_image_file};
use poketext_vision::{
    build_builder_draft, filtered_claude_code_env, normalize_card, normalize_card_value,
    read_screenshot_with_backend, AnthropicApiBackend, ClaudeCodeBackend, CommandRunner,
    ScreenshotReader, ScreenshotReaderError, SubprocessResult, VisionBackend, VisionReadOutput,
    VisionReadRequest, DEFAULT_EFFORT, DEFAULT_MODEL, EXTRACTION_SCHEMA, MAX_IMAGE_BYTES,
};
use serde_json::{json, Map, Value};

const PNG_1PX_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn png_1px() -> Vec<u8> {
    BASE64_STANDARD.decode(PNG_1PX_B64).unwrap()
}

fn seat(overrides: Value) -> Value {
    let mut base = json!({
        "screen_position": "",
        "name": null,
        "stack": null,
        "bet": null,
        "status": "active",
        "is_hero": false,
        "is_button": false,
        "is_to_act": false,
        "hole_cards": [],
    });
    if let (Some(dst), Some(src)) = (base.as_object_mut(), overrides.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    base
}

/// $0.25/$0.50, flop, button already folded; only Hero and Villa4 remain.
fn flop_6max_extraction() -> Value {
    json!({
        "is_poker_table": true,
        "game": {
            "variant": "nlhe",
            "format": "cash",
            "small_blind": 0.25,
            "big_blind": 0.5,
            "ante": null,
            "stack_units": "currency",
            "table_name": "Andromeda II",
        },
        "street": "flop",
        "board": ["A♥", "7d", "2c"],
        "pot": 7.5,
        "pot_includes_current_bets": true,
        "seats": [
            seat(json!({"name": "HeroNick", "stack": 48.5, "is_hero": true, "hole_cards": ["A♠", "10h"]})),
            seat(json!({"name": "Villa1", "stack": 50, "status": "folded"})),
            seat(json!({"name": "Villa2", "stack": 51, "status": "folded", "is_button": true})),
            seat(json!({"name": "Villa3", "stack": 40, "status": "folded"})),
            seat(json!({"name": "Villa4", "stack": 60, "bet": 3.0, "is_to_act": false})),
            seat(json!({"name": null, "status": "empty"})),
            seat(json!({"name": "Villa5", "stack": 22, "status": "sitting_out"})),
        ],
        "uncertain_fields": ["seats[4].stack: digits blurred"],
        "notes": "Revisar el stack de Villa4.",
    })
}

// --------------------------------------------------------------------------------------
// TestNormalizeCard
// --------------------------------------------------------------------------------------

#[test]
fn test_normalize_card_variants() {
    assert_eq!(normalize_card("As").as_deref(), Some("As"));
    assert_eq!(normalize_card("a♠").as_deref(), Some("As"));
    assert_eq!(normalize_card("10h").as_deref(), Some("Th"));
    assert_eq!(normalize_card(" t D ").as_deref(), Some("Td"));
    assert_eq!(normalize_card("9♣").as_deref(), Some("9c"));
    assert_eq!(normalize_card("1x"), None);
    assert_eq!(normalize_card(""), None);
    assert_eq!(normalize_card_value(&Value::Null), None);
    assert_eq!(normalize_card("Ahh"), None);
}

// --------------------------------------------------------------------------------------
// TestBuildBuilderDraft
// --------------------------------------------------------------------------------------

#[test]
fn test_flop_spot_drops_folded_and_keeps_action_order() {
    let out = build_builder_draft(&flop_6max_extraction(), None).unwrap();
    let d = &out["draft"];
    assert_eq!(d["street"], "flop");
    assert_eq!(d["initial_board"], "Ah7d2c");

    let ids: Vec<&str> = d["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["player_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["HeroNick", "Villa4"]);

    // Real button folded: Hero becomes the button so Villa4 still acts first postflop.
    assert_eq!(d["button_seat"], 0);
    assert_eq!(d["hero_seat"], 0);
    assert_eq!(d["seats"][0]["controller"], "human");
    assert_eq!(d["seats"][1]["controller"], "manual");
    assert_eq!(d["seats"][0]["hole_cards"], "AsTh");

    // Stacks rebuilt to the start of the street, in bb.
    assert_eq!(d["seats"][0]["stack_bb"], 97.0);
    assert_eq!(d["seats"][1]["stack_bb"], 126.0);

    // Displayed pot included Villa4's 6 bb bet -> 9 bb at the start of the flop.
    assert_eq!(d["initial_pot_bb"], 9.0);
    assert_eq!(
        d["pending_actions"],
        json!([{"seat": 1, "player_id": "Villa4", "amount_bb": 6.0, "all_in": false}])
    );
    assert_eq!(d["deck_mode"], "manual");
    assert_eq!(d["dynamic_ecosystem"], false);

    let excluded: Vec<&str> = d["excluded_players"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(excluded.contains(&"Villa5"));
    assert!(excluded.contains(&"Villa2"));
    assert_eq!(
        out["uncertain_fields"],
        json!(["seats[4].stack: digits blurred"])
    );
    let warnings = out["warnings"].as_array().unwrap();
    assert!(warnings
        .iter()
        .any(|w| w.as_str().unwrap().contains("foldearon")));
}

#[test]
fn test_preflop_in_big_blinds_keeps_everyone_and_skips_blinds() {
    let extraction = json!({
        "is_poker_table": true,
        "game": {
            "variant": "nlhe",
            "format": "cash",
            "small_blind": null,
            "big_blind": null,
            "ante": null,
            "stack_units": "big_blinds",
            "table_name": null,
        },
        "street": "preflop",
        "board": [],
        "pot": 3.5,
        "pot_includes_current_bets": true,
        "seats": [
            seat(json!({"name": "Me", "stack": 99, "bet": 1, "is_hero": true, "hole_cards": ["Qs", "Qd"]})),
            seat(json!({"name": "Btn", "stack": 100, "is_button": true, "status": "folded"})),
            seat(json!({"name": "Sb", "stack": 97.5, "bet": 2.5})),
        ],
        "uncertain_fields": [],
        "notes": "",
    });
    let out = build_builder_draft(&extraction, None).unwrap();
    let d = &out["draft"];
    assert_eq!(d["street"], "preflop");
    assert_eq!(d["seats"].as_array().unwrap().len(), 3);
    assert_eq!(d["button_seat"], 1);
    let stacks: Vec<f64> = d["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["stack_bb"].as_f64().unwrap())
        .collect();
    assert_eq!(stacks, vec![100.0, 100.0, 100.0]);
    assert!(d["initial_pot_bb"].is_null());
    assert_eq!(
        d["pending_actions"],
        json!([{"seat": 2, "player_id": "Sb", "amount_bb": 2.5, "all_in": false}])
    );
    assert_eq!(d["small_blind"], 0.5);
    assert_eq!(d["big_blind"], 1.0);
}

#[test]
fn test_missing_big_blind_falls_back_to_100bb_with_warning() {
    let mut ex = flop_6max_extraction();
    ex["game"]["big_blind"] = Value::Null;
    ex["game"]["small_blind"] = Value::Null;
    let out = build_builder_draft(&ex, None).unwrap();
    assert!(out["draft"]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["stack_bb"] == 100.0));
    assert!(out["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("ciega grande")));

    // A hint from the user fixes it.
    let hints = json!({"big_blind": 0.5});
    let out2 = build_builder_draft(&ex, Some(&hints)).unwrap();
    assert_eq!(out2["draft"]["seats"][0]["stack_bb"], 97.0);
}

#[test]
fn test_hero_cards_colliding_with_board_are_dropped() {
    let mut ex = flop_6max_extraction();
    ex["seats"][0]["hole_cards"] = json!(["Ah", "Kd"]);
    let out = build_builder_draft(&ex, None).unwrap();
    assert_eq!(out["draft"]["seats"][0]["hole_cards"], "");
    assert!(out["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("Hero")));
}

#[test]
fn test_invalid_board_length_is_cleared() {
    let mut ex = flop_6max_extraction();
    ex["board"] = json!(["Ah", "7d"]);
    let out = build_builder_draft(&ex, None).unwrap();
    assert_eq!(out["draft"]["initial_board"], "");
    assert_eq!(out["draft"]["street"], "preflop");
}

#[test]
fn test_not_a_poker_table_raises() {
    let err = build_builder_draft(&json!({"is_poker_table": false}), None).unwrap_err();
    assert_eq!(err.status, 422);
}

#[test]
fn test_decision_point_fields_and_call_button_check() {
    let mut ex = flop_6max_extraction();
    ex["hero_to_act"] = json!(true);
    ex["call_amount"] = json!(3.0);
    ex["action_buttons"] = json!(["Fold", "Call 3", "Raise to 9"]);
    let out = build_builder_draft(&ex, None).unwrap();
    let d = &out["draft"];
    assert_eq!(d["hero_to_act"], true);
    assert_eq!(d["call_amount_bb"], 6.0);
    let statuses: Vec<&str> = d["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, vec!["active", "active"]);
    let bets: Vec<f64> = d["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["street_bet_bb"].as_f64().unwrap())
        .collect();
    assert_eq!(bets, vec![0.0, 6.0]);
    assert!(!out["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("Call indica")));

    // A call button that disagrees with the bets read is flagged.
    ex["call_amount"] = json!(1.0);
    let out_bad_call = build_builder_draft(&ex, None).unwrap();
    assert!(out_bad_call["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("Call indica")));

    // Not the hero's turn -> warning for the study flow.
    ex["hero_to_act"] = json!(false);
    let out_not_turn = build_builder_draft(&ex, None).unwrap();
    assert!(out_not_turn["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("no parece tomada en tu turno")));
}

#[test]
fn test_straddle_and_shown_cards() {
    let extraction = json!({
        "is_poker_table": true,
        "game": {
            "variant": "nlhe",
            "format": "cash",
            "small_blind": 1,
            "big_blind": 2,
            "ante": null,
            "stack_units": "currency",
            "table_name": null,
            "straddle": true,
        },
        "street": "preflop",
        "board": [],
        "pot": null,
        "pot_includes_current_bets": null,
        "hero_to_act": true,
        "call_amount": 4,
        "action_buttons": [],
        "seats": [
            seat(json!({"name": "Btn", "stack": 200, "is_button": true})),
            seat(json!({"name": "Sb", "stack": 199, "bet": 1})),
            seat(json!({"name": "Bb", "stack": 198, "bet": 2})),
            seat(json!({"name": "Str", "stack": 196, "bet": 4, "hole_cards": ["Kc", "Kd"]})),
            seat(json!({"name": "Me", "stack": 200, "is_hero": true, "hole_cards": ["Ah", "Ad"]})),
        ],
        "uncertain_fields": [],
        "notes": "",
    });
    let out = build_builder_draft(&extraction, None).unwrap();
    let d = &out["draft"];
    assert_eq!(d["straddle"], true);
    assert_eq!(d["pending_actions"], json!([])); // blinds and straddle are posted by the engine
    assert_eq!(d["seats"][3]["shown_cards"], "KcKd");
    assert_eq!(d["seats"][3]["hole_cards"], "");
}

#[test]
fn test_duplicate_names_get_suffix() {
    let mut ex = flop_6max_extraction();
    ex["seats"][4]["name"] = json!("HeroNick");
    let out = build_builder_draft(&ex, None).unwrap();
    let ids: Vec<&str> = out["draft"]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["player_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["HeroNick", "HeroNick_2"]);
}

#[test]
fn test_dead_money_from_folded_player_on_postflop_street() {
    let mut ex = flop_6max_extraction();
    // Villa1 bet $1.00 (2 bb) on the flop and then folded to Villa4's raise to $3.00 (6 bb).
    // Displayed total pot is $8.50 (17 bb) = 9 bb pre-flop pot + 2 bb dead + 6 bb live.
    ex["seats"][1]["bet"] = json!(1.0);
    ex["pot"] = json!(8.5);
    ex["pot_includes_current_bets"] = json!(true);
    let out = build_builder_draft(&ex, None).unwrap();
    // Start of street pot (9 bb) + folded dead money on this street (2 bb) = 11 bb.
    assert_eq!(out["draft"]["initial_pot_bb"], 11.0);
    assert!(out["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("dinero muerto")));
}

// --------------------------------------------------------------------------------------
// Mock VisionBackend & TestScreenshotReader
// --------------------------------------------------------------------------------------

struct MockVisionBackend {
    payload: Option<Value>,
    stop_reason: String,
    calls: Mutex<Vec<VisionReadRequest>>,
}

impl MockVisionBackend {
    fn new(payload: Option<Value>, stop_reason: &str) -> Arc<Self> {
        Arc::new(Self {
            payload,
            stop_reason: stop_reason.to_string(),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<VisionReadRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl VisionBackend for MockVisionBackend {
    fn kind(&self) -> &str {
        "api"
    }

    fn read_table(&self, req: &VisionReadRequest) -> poketext_vision::Result<VisionReadOutput> {
        self.calls.lock().unwrap().push(req.clone());
        let content = match &self.payload {
            Some(p) => json!([{"type": "text", "text": serde_json::to_string(p).unwrap()}]),
            None => json!([]),
        };
        let api_response = json!({
            "stop_reason": self.stop_reason,
            "content": content,
            "model": req.model,
            "usage": {"input_tokens": 1200, "output_tokens": 300},
        });
        AnthropicApiBackend::parse_response_body(&api_response, &req.model)
    }
}

#[test]
fn test_read_sends_image_and_schema() {
    let mock = MockVisionBackend::new(Some(flop_6max_extraction()), "end_turn");
    let reader = ScreenshotReader::with_backend(
        mock.clone(),
        Some("claude-opus-5-5"),
        Some("high"),
        None,
    );
    let hints = json!({"big_blind": 0.5});
    let out = reader
        .digitize(PNG_1PX_B64, "image/png", Some(&hints))
        .unwrap();

    assert_eq!(out["draft"]["initial_pot_bb"], 9.0);
    assert_eq!(out["usage"]["input_tokens"], 1200);
    assert_eq!(out["usage"]["output_tokens"], 300);
    assert_eq!(out["backend"], "api");

    let calls = mock.calls();
    assert_eq!(calls.len(), 1);
    let req = &calls[0];
    assert_eq!(req.model, "claude-opus-5-5");
    assert_eq!(req.schema, *EXTRACTION_SCHEMA);
    assert_eq!(req.effort, "high");
    assert_eq!(req.media_type, "image/png");
    assert!(req.user_text.contains("0.5"));

    // Verify exact Anthropic HTTPS wire body matches Python SDK call.
    let wire_body = AnthropicApiBackend::build_request_body(req);
    assert_eq!(wire_body["model"], "claude-opus-5-5");
    assert_eq!(wire_body["output_config"]["format"]["schema"], *EXTRACTION_SCHEMA);
    assert_eq!(wire_body["output_config"]["effort"], "high");
    assert_eq!(wire_body["fallbacks"], "default");
    let blocks = wire_body["messages"][0]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["type"], "image");
    assert_eq!(blocks[0]["source"]["media_type"], "image/png");
    assert!(blocks[1]["text"].as_str().unwrap().contains("0.5"));
}

#[test]
fn test_read_screenshot_entry_point_mirrors_api_endpoint() {
    let mock = MockVisionBackend::new(Some(flop_6max_extraction()), "end_turn");
    let raw = png_1px();
    let opts = json!({
        "hints": {"big_blind": 0.5, "hero_name": "HeroNick"},
        "model": "claude-opus-5-5",
        "effort": "high"
    });
    let res = read_screenshot_with_backend(&raw, "image/png", &opts, mock.clone()).unwrap();

    // Exact top-level keys returned by POST /v1/vision/screenshot in src/poketext/server/api.py.
    let obj = res.as_object().unwrap();
    for expected_key in [
        "draft",
        "warnings",
        "uncertain_fields",
        "notes",
        "extraction",
        "model",
        "usage",
        "backend",
    ] {
        assert!(
            obj.contains_key(expected_key),
            "missing top-level key {expected_key}"
        );
    }
    assert_eq!(res["draft"]["street"], "flop");
    assert_eq!(res["draft"]["initial_board"], "Ah7d2c");
    assert_eq!(res["draft"]["initial_pot_bb"], 9.0);
    assert_eq!(res["model"], "claude-opus-5-5");
    assert_eq!(res["backend"], "api");

    // Bad media_type surfaces a readable 400 error just like /v1/vision/screenshot.
    let bad = read_screenshot_with_backend(b"", "image/bmp", &json!({}), mock).unwrap_err();
    assert_eq!(bad.status, 400);
}

#[test]
fn test_refusal_is_reported() {
    let mock = MockVisionBackend::new(None, "refusal");
    let reader = ScreenshotReader::with_backend(mock, None, None, None);
    let err = reader.read(&png_1px(), "image/png", None).unwrap_err();
    assert_eq!(err.status, 422);
}

#[test]
fn test_decode_image_validation() {
    assert!(ScreenshotReader::decode_image(PNG_1PX_B64, "image/bmp").is_err());
    assert!(ScreenshotReader::decode_image("not base64!!", "image/png").is_err());

    let big = BASE64_STANDARD.encode(vec![0u8; MAX_IMAGE_BYTES + 1]);
    let err = ScreenshotReader::decode_image(&big, "image/png").unwrap_err();
    assert_eq!(err.status, 413);

    let data_url = format!("data:image/png;base64,{PNG_1PX_B64}");
    assert_eq!(
        ScreenshotReader::decode_image(&data_url, "image/png").unwrap(),
        png_1px()
    );
}

#[test]
fn test_schema_is_strict() {
    fn check(node: &Value) {
        let Some(obj) = node.as_object() else {
            return;
        };
        if obj.get("type").and_then(Value::as_str) == Some("object") {
            assert_eq!(
                obj.get("additionalProperties"),
                Some(&Value::Bool(false)),
                "object node missing additionalProperties: false"
            );
            let req_set: std::collections::HashSet<&str> = obj["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let prop_map: &Map<String, Value> = obj["properties"].as_object().unwrap();
            let prop_set: std::collections::HashSet<&str> =
                prop_map.keys().map(String::as_str).collect();
            assert_eq!(req_set, prop_set);
            for child in prop_map.values() {
                check(child);
            }
        }
        if obj.get("type").and_then(Value::as_str) == Some("array") {
            check(&obj["items"]);
        }
    }

    check(&EXTRACTION_SCHEMA);
}

// --------------------------------------------------------------------------------------
// TestClaudeCodeBackend & AnthropicApiBackend error mappings
// --------------------------------------------------------------------------------------

#[derive(Default)]
struct CapturedSubprocess {
    program: String,
    args: Vec<String>,
    stdin_data: String,
    env: Vec<(OsString, OsString)>,
}

struct FakeCommandRunner {
    stdout: String,
    exit_code: i32,
    captured: Mutex<Option<CapturedSubprocess>>,
}

impl FakeCommandRunner {
    fn new(stdout: impl Into<String>, exit_code: i32) -> Arc<Self> {
        Arc::new(Self {
            stdout: stdout.into(),
            exit_code,
            captured: Mutex::new(None),
        })
    }
}

impl CommandRunner for FakeCommandRunner {
    fn run(
        &self,
        program: &str,
        args: &[String],
        stdin_data: &str,
        _cwd: &Path,
        env: &[(OsString, OsString)],
        _timeout: Duration,
    ) -> poketext_vision::Result<SubprocessResult> {
        let filtered = filtered_claude_code_env(
            env.iter()
                .cloned()
                .chain([
                    (OsString::from("ANTHROPIC_API_KEY"), OsString::from("sk-test")),
                    (
                        OsString::from("ANTHROPIC_AUTH_TOKEN"),
                        OsString::from("tok-test"),
                    ),
                ]),
        );
        *self.captured.lock().unwrap() = Some(CapturedSubprocess {
            program: program.to_string(),
            args: args.to_vec(),
            stdin_data: stdin_data.to_string(),
            env: filtered,
        });
        Ok(SubprocessResult {
            stdout: self.stdout.clone(),
            stderr: String::new(),
            exit_code: self.exit_code,
        })
    }
}

#[test]
fn test_structured_output_and_subscription_env() {
    let lines = [
        serde_json::to_string(&json!({"type": "system", "subtype": "init", "model": DEFAULT_MODEL}))
            .unwrap(),
        serde_json::to_string(&json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "structured_output": {"is_poker_table": true},
            "usage": {"input_tokens": 10, "output_tokens": 20},
        }))
        .unwrap(),
    ]
    .join("\n");

    let runner = FakeCommandRunner::new(lines, 0);
    let backend = Arc::new(ClaudeCodeBackend::with_runner(
        Some("claude".into()),
        Duration::from_secs(30),
        runner.clone(),
    ));
    let reader = ScreenshotReader::with_backend(backend, None, None, Some("claude_code"));
    let out = reader.read(b"\x89PNG", "image/png", None).unwrap();

    assert_eq!(out["extraction"], json!({"is_poker_table": true}));
    assert_eq!(out["backend"], "claude_code");
    assert_eq!(out["usage"]["input_tokens"], 10);
    assert_eq!(out["usage"]["output_tokens"], 20);

    let cap = runner.captured.lock().unwrap();
    let cap = cap.as_ref().unwrap();
    assert_eq!(cap.program, "claude");
    assert!(
        !cap.env.iter().any(|(k, _)| {
            let k = k.to_string_lossy();
            k.eq_ignore_ascii_case("ANTHROPIC_API_KEY")
                || k.eq_ignore_ascii_case("ANTHROPIC_AUTH_TOKEN")
        }),
        "API credentials must be stripped so Claude Code uses claude.ai login"
    );
    assert!(cap.args.contains(&"--json-schema".to_string()));
    let tools_idx = cap.args.iter().position(|a| a == "--tools").unwrap();
    assert_eq!(cap.args[tools_idx + 1], "");
    assert_eq!(DEFAULT_MODEL, "claude-sonnet-5-6");
    assert_eq!(DEFAULT_EFFORT, "medium");
    if std::env::var("POKETEXT_VISION_MODEL").is_err() {
        let model_idx = cap.args.iter().position(|a| a == "--model").unwrap();
        assert_eq!(cap.args[model_idx + 1], "claude-sonnet-5-6");
    }
    if std::env::var("POKETEXT_VISION_EFFORT").is_err() {
        let effort_idx = cap.args.iter().position(|a| a == "--effort").unwrap();
        assert_eq!(cap.args[effort_idx + 1], "medium");
    }

    let msg: Value = serde_json::from_str(cap.stdin_data.trim()).unwrap();
    assert_eq!(msg["message"]["content"][0]["type"], "image");
}

#[test]
fn test_login_error_maps_to_503() {
    let line = serde_json::to_string(&json!({
        "type": "result",
        "subtype": "success",
        "is_error": true,
        "result": "Not logged in · Please run /login"
    }))
    .unwrap();

    let runner = FakeCommandRunner::new(line, 1);
    let backend = Arc::new(ClaudeCodeBackend::with_runner(
        Some("claude".into()),
        Duration::from_secs(30),
        runner,
    ));
    let reader = ScreenshotReader::with_backend(backend, None, None, Some("claude_code"));
    let err: ScreenshotReaderError = reader.read(b"\x89PNG", "image/png", None).unwrap_err();
    assert_eq!(err.status, 503);
    assert!(err.to_string().contains("/login"));
}

#[test]
fn test_injected_client_keeps_api_backend() {
    let mock = MockVisionBackend::new(None, "end_turn");
    let reader = ScreenshotReader::with_backend(mock, None, None, None);
    assert_eq!(reader.backend, "api");
}

#[test]
fn test_api_http_error_mappings() {
    assert_eq!(
        AnthropicApiBackend::map_http_status_error(401, r#"{"error":{"message":"invalid x-api-key"}}"#)
            .status,
        503
    );
    assert_eq!(
        AnthropicApiBackend::map_http_status_error(403, r#"{"error":{"message":"forbidden"}}"#)
            .status,
        503
    );
    assert_eq!(
        AnthropicApiBackend::map_http_status_error(429, r#"{"error":{"message":"rate limit"}}"#)
            .status,
        429
    );
    assert_eq!(
        AnthropicApiBackend::map_http_status_error(400, r#"{"error":{"message":"bad image"}}"#)
            .status,
        400
    );
    assert_eq!(
        AnthropicApiBackend::map_http_status_error(529, "overloaded").status,
        502
    );
}

// --------------------------------------------------------------------------------------
// Folder batch listing & reading tests (temp dir, newest first, non-recursive)
// --------------------------------------------------------------------------------------

fn write_file_with_mtime(path: &Path, data: &[u8], mtime_ms: u64) {
    let mut f = File::create(path).unwrap();
    f.write_all(data).unwrap();
    f.flush().unwrap();
    f.set_modified(UNIX_EPOCH + Duration::from_millis(mtime_ms))
        .unwrap();
}

#[test]
fn test_folder_list_images_newest_first_and_non_recursive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let png_bytes = png_1px();
    write_file_with_mtime(&dir.join("older_hand.png"), &png_bytes, 1_700_000_001_000);
    write_file_with_mtime(&dir.join("mid_hand.JPG"), b"\xff\xd8\xff\xe0jpeg", 1_700_000_005_000);
    write_file_with_mtime(&dir.join("newest_hand.webp"), b"RIFFxxxxWEBP", 1_700_000_010_000);
    write_file_with_mtime(&dir.join("second_newest.jpeg"), b"\xff\xd8\xff\xe0jpg2", 1_700_000_008_000);

    // Files that MUST be ignored: unsupported extensions, directories, and nested files.
    write_file_with_mtime(&dir.join("notes.txt"), b"hand notes", 1_700_000_020_000);
    write_file_with_mtime(&dir.join("legacy.bmp"), b"BM...", 1_700_000_021_000);
    write_file_with_mtime(&dir.join("anim.gif"), b"GIF89a", 1_700_000_022_000);

    let subdir = dir.join("nested_session");
    fs::create_dir(&subdir).unwrap();
    write_file_with_mtime(&subdir.join("nested.png"), &png_bytes, 1_700_000_099_000);

    // A directory whose name ends with `.png` must not be listed as an image file.
    fs::create_dir(dir.join("not_a_file.png")).unwrap();

    let entries = list_images(dir).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "newest_hand.webp",
            "second_newest.jpeg",
            "mid_hand.JPG",
            "older_hand.png"
        ]
    );
    assert_eq!(entries[0].modified_ms, 1_700_000_010_000);
    assert_eq!(entries[0].size, 12);
    assert_eq!(entries[3].size, png_bytes.len() as u64);

    // Verify read_image_file returns exact bytes and canonical MIME media_type.
    let (read_webp, mt_webp) = read_image_file(&entries[0].path).unwrap();
    assert_eq!(mt_webp, "image/webp");
    assert_eq!(read_webp, b"RIFFxxxxWEBP");

    let (_, mt_jpeg) = read_image_file(&entries[1].path).unwrap();
    assert_eq!(mt_jpeg, "image/jpeg");

    let (_, mt_jpg_upper) = read_image_file(&entries[2].path).unwrap();
    assert_eq!(mt_jpg_upper, "image/jpeg");

    let (read_png, mt_png) = read_image_file(&entries[3].path).unwrap();
    assert_eq!(mt_png, "image/png");
    assert_eq!(read_png, png_bytes);
}

#[test]
fn test_folder_errors_and_read_image_file_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    // Missing folder -> 404.
    let missing_err = list_images(dir.join("does_not_exist")).unwrap_err();
    assert_eq!(missing_err.status, 404);

    // Empty image file -> 400.
    let empty_png = dir.join("empty.png");
    File::create(&empty_png).unwrap();
    assert_eq!(read_image_file(&empty_png).unwrap_err().status, 400);

    // Unsupported format -> 400.
    let bmp = dir.join("table.bmp");
    fs::write(&bmp, b"BM1234").unwrap();
    assert_eq!(read_image_file(&bmp).unwrap_err().status, 400);

    // Oversized image (> 5 MiB) -> 413.
    let huge = dir.join("huge.png");
    fs::write(&huge, vec![0u8; MAX_IMAGE_BYTES + 1]).unwrap();
    assert_eq!(read_image_file(&huge).unwrap_err().status, 413);
}
