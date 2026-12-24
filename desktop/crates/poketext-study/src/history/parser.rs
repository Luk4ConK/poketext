//! Pure parser for user-exported No-Limit Hold'em cash hand histories.
//!
//! Port of `src/poketext/history/parser.py`.
//!
//! Supported dialects: PokerStars and GGPoker (PokerStars-like) text exports, plus
//! tolerant handling of close variants (chips without currency, `$`/`€`/`£`,
//! thousands separators, dead blinds, antes, straddles, run-it-twice, ...).
//!
//! The regexes below define the accepted syntax. Lines written exactly the way the sites print
//! them are recognised first by the scanners in [`super::scan`], which either return precisely
//! what the regex would capture or decline, in which case the regex decides.
//! [`parse_hand_with_regexes_only`] keeps the scanners out for differential tests.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use once_cell::sync::Lazy;
use poketext_core::PoketextError;
use rayon::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

use super::scan;

/// Raised when a single hand cannot be parsed or is not supported.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct HandHistoryParseError(pub String);

impl HandHistoryParseError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl From<HandHistoryParseError> for PoketextError {
    fn from(err: HandHistoryParseError) -> Self {
        PoketextError::InvalidInput(err.0)
    }
}

// --------------------------------------------------------------------------- data

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HHSeat {
    pub seat_no: i64,
    pub name: String,
    pub stack: f64,
    pub sitting_out: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HHPost {
    pub player: String,
    /// `"sb" | "bb" | "ante" | "straddle" | "dead"`
    pub kind: String,
    pub amount: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HHAction {
    /// `"preflop" | "flop" | "turn" | "river"`
    pub street: String,
    pub player: String,
    /// `"fold" | "check" | "call" | "bet" | "raise"`
    pub action: String,
    pub amount_to: f64,
    pub added: f64,
    pub all_in: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedHand {
    pub site: String,
    pub hand_id: String,
    pub started_at: Option<String>,
    pub table_name: String,
    pub max_seats: Option<i64>,
    pub currency: Option<String>,
    pub small_blind: f64,
    pub big_blind: f64,
    pub ante: f64,
    pub straddle: f64,
    pub button_seat_no: i64,
    pub seats: Vec<HHSeat>,
    pub hero: Option<String>,
    pub hero_cards: Vec<String>,
    pub posts: Vec<HHPost>,
    pub actions: Vec<HHAction>,
    pub board: Vec<String>,
    pub shown_cards: BTreeMap<String, Vec<String>>,
    pub collected: BTreeMap<String, f64>,
    pub uncalled_returned: BTreeMap<String, f64>,
    pub total_pot: Option<f64>,
    pub rake: Option<f64>,
    pub warnings: Vec<String>,
}

// ------------------------------------------------------------------ small helpers

const CURRENCY_SYMBOLS: [char; 3] = ['$', '€', '£'];

const AMT: &str = r"[$€£]?\s?(?:\d[\d.,]*|\.\d+)";

const BETTING_STREETS: [&str; 4] = ["preflop", "flop", "turn", "river"];

fn round6(value: f64) -> f64 {
    if !value.is_finite() || value == 0.0 {
        return 0.0;
    }
    if value.abs() >= 1e15 {
        return value;
    }
    let v = (value * 1_000_000.0).round() / 1_000_000.0;
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

fn site_prefix(site: &str) -> &'static str {
    match site {
        "pokerstars" => "PS",
        "ggpoker" => "GG",
        _ => "UNK",
    }
}

fn code_to_symbol(code: &str) -> Option<&'static str> {
    match code {
        "USD" => Some("$"),
        "EUR" => Some("€"),
        "GBP" => Some("£"),
        _ => None,
    }
}

static RE_THOUSANDS_COMMA: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[0-9]{1,3}(?:,[0-9]{3})+$").unwrap());
static RE_THOUSANDS_DOT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[0-9]{1,3}(?:\.[0-9]{3})+$").unwrap());

/// Parse `$1,234.50` / `€0.25` / `1000` / `1.234,50` into an `f64`.
///
/// Currency symbols and thousands separators are stripped before conversion.
pub fn parse_amount(raw: &str) -> Result<f64, HandHistoryParseError> {
    // Fast path: optional single leading currency symbol + ASCII digits with at most one '.'.
    let mut fast = raw.trim();
    if let Some(rest) = fast
        .strip_prefix('$')
        .or_else(|| fast.strip_prefix('€'))
        .or_else(|| fast.strip_prefix('£'))
    {
        fast = rest.trim_start();
    }
    if !fast.is_empty() && fast.len() <= 24 {
        let mut dots = 0u8;
        let mut digits = false;
        let mut simple = true;
        for &b in fast.as_bytes() {
            if b.is_ascii_digit() {
                digits = true;
            } else if b == b'.' {
                dots += 1;
                if dots > 1 {
                    simple = false;
                    break;
                }
            } else {
                simple = false;
                break;
            }
        }
        if simple && digits && !fast.ends_with('.') {
            if let Ok(val) = fast.parse::<f64>() {
                if val.is_finite() && val <= 1e100 {
                    return Ok(round6(val));
                }
            }
        }
    }

    let mut s: String = raw
        .trim()
        .chars()
        .filter(|ch| !CURRENCY_SYMBOLS.contains(ch) && !ch.is_whitespace())
        .collect();
    while s.ends_with('.') || s.ends_with(',') {
        s.pop();
    }
    if s.is_empty()
        || !s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        || !s.chars().any(|c| c.is_ascii_digit())
    {
        return Err(HandHistoryParseError::new(format!("invalid amount {raw:?}")));
    }
    let last_dot = s.rfind('.');
    let last_comma = s.rfind(',');
    match (last_dot, last_comma) {
        (Some(d), Some(c)) => {
            if d > c {
                s = s.replace(',', "");
            } else {
                s = s.replace('.', "").replace(',', ".");
            }
        }
        (None, Some(_)) => {
            if RE_THOUSANDS_COMMA.is_match(&s) {
                s = s.replace(',', "");
            } else if s.matches(',').count() == 1 {
                s = s.replace(',', ".");
            } else {
                return Err(HandHistoryParseError::new(format!("invalid amount {raw:?}")));
            }
        }
        (Some(_), None) if s.matches('.').count() > 1 => {
            if RE_THOUSANDS_DOT.is_match(&s) {
                s = s.replace('.', "");
            } else {
                return Err(HandHistoryParseError::new(format!("invalid amount {raw:?}")));
            }
        }
        _ => {}
    }
    let val: f64 = s
        .parse()
        .map_err(|_| HandHistoryParseError::new(format!("invalid amount {raw:?}")))?;
    if !val.is_finite() || val > 1e100 {
        return Err(HandHistoryParseError::new(format!("invalid amount {raw:?}")));
    }
    Ok(round6(val))
}

/// Normalize a card token to rank (`AKQJT98765432`) + lowercase suit (`shdc`).
pub fn normalize_card(token: &str) -> Result<String, HandHistoryParseError> {
    let invalid = || HandHistoryParseError::new(format!("invalid card {token:?}"));
    let card = token.trim();
    let (rank, suit) = match card.strip_prefix("10") {
        Some(suit) => ('T', suit),
        None => {
            let mut chars = card.chars();
            let rank = chars.next().ok_or_else(invalid)?.to_ascii_uppercase();
            (rank, chars.as_str())
        }
    };
    let suit = match suit {
        "s" | "S" | "♠" => 's',
        "h" | "H" | "♥" => 'h',
        "d" | "D" | "♦" => 'd',
        "c" | "C" | "♣" => 'c',
        _ => return Err(invalid()),
    };
    if !matches!(rank, '2'..='9' | 'T' | 'J' | 'Q' | 'K' | 'A') {
        return Err(invalid());
    }
    let mut out = String::with_capacity(2);
    out.push(rank);
    out.push(suit);
    Ok(out)
}

fn parse_cards(text: &str) -> Result<Vec<String>, HandHistoryParseError> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .map(normalize_card)
        .collect()
}

fn currency_of(token: &str) -> Option<String> {
    token
        .chars()
        .find(|ch| CURRENCY_SYMBOLS.contains(ch))
        .map(|ch| ch.to_string())
}

fn normalize_text(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') && !text.contains('\u{feff}') {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(
            text.replace('\u{feff}', "")
                .replace("\r\n", "\n")
                .replace('\r', "\n"),
        )
    }
}

// ------------------------------------------------------------------------ regexes

static RE_HEADER_LINE_MULTI: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?m)^[ \t]*[A-Za-z][A-Za-z0-9' .-]*?\s+Hand\s+#[A-Za-z0-9_-]+\s*:").unwrap()
});
static RE_BLANK_SPLIT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\n[ \t]*\n(?:[ \t]*\n)+").unwrap());
static RE_HEADER: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"^\s*(?P<label>[A-Za-z][A-Za-z0-9' .-]*?)\s+Hand\s+#(?P<id>[A-Za-z0-9_-]+)\s*:\s*(?P<rest>.*)$",
    )
    .unwrap()
});
static RE_TOURNAMENT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\bTourn(?:ament|ey)\b\s*#?|\bSit\s*&\s*Go\b").unwrap());
static RE_GAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^\s*(?P<game>.+?)\s+(?P<limit>No[- ]Limit|Pot[- ]Limit|Fixed[- ]Limit|Limit)\b")
        .unwrap()
});
static RE_HOLDEM: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(?:texas\s+)?hold'?em$").unwrap());
static RE_LIMIT_SEP: Lazy<Regex> = Lazy::new(|| Regex::new(r"[- ]+").unwrap());
static RE_BLINDS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"\(\s*(?P<c1>[$€£]?)\s?(?P<sb>\d[\d.,]*|\.\d+)\s*/\s*(?P<c2>[$€£]?)\s?(?P<bb>\d[\d.,]*|\.\d+)(?P<extra>[^)]*)\)",
    )
    .unwrap()
});
static RE_CURRENCY_CODE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b(USD|EUR|GBP)\b").unwrap());
static RE_HEADER_ANTE: Lazy<Regex> =
    Lazy::new(|| Regex::new(&format!(r"(?i)\bAnte\s+(?P<a>{AMT})")).unwrap());
static RE_DATE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(\d{4})[/-](\d{2})[/-](\d{2})\s+(\d{1,2}):(\d{2}):(\d{2})").unwrap());
static RE_MAX: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)(\d+)-max").unwrap());
static RE_BUTTON: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)Seat\s+#(\d+)\s+is\s+the\s+button").unwrap());
static RE_SEAT_IN_CHIPS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"^Seat\s+(?P<no>\d+):\s+(?P<name>.+)\s+\((?P<stack>{AMT})\s+in\s+chips[^)]*\)(?P<tail>.*)$"
    ))
    .unwrap()
});
static RE_SEAT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"^Seat\s+(?P<no>\d+):\s+(?P<name>.+)\s+\((?P<stack>{AMT})(?:\s*in chips)?[^)]*\)(?P<tail>.*)$"
    ))
    .unwrap()
});
static RE_SITTING_OUT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)sitting out|out of hand|sits out").unwrap());
static RE_SEAT_BUTTON: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\(button\)").unwrap());
static RE_DEALT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^Dealt to\s+(?P<name>.+?)\s*\[(?P<cards>[^\]]*)\]\s*$").unwrap());
static RE_CHAT: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^.+?\s+said,\s+""#).unwrap());
static RE_UNCALLED: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"(?i)^Uncalled bet\s*\(\s*(?P<a>{AMT})\s*\)\s*returned to\s+(?P<name>.+?)\s*$"
    ))
    .unwrap()
});
static RE_COLLECTED: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(r"(?i)^(?P<name>.+?)\s+collected\s+(?P<a>{AMT})\s+from\b")).unwrap()
});
static RE_ACTION: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?P<name>.+?):\s+(?P<verb>folds|checks|calls|bets|raises|posts|straddles|shows|mucks)\b(?P<rest>.*)$",
    )
    .unwrap()
});
static RE_ACTION_GREEDY: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?P<name>.+):\s+(?P<verb>folds|checks|calls|bets|raises|posts|straddles|shows|mucks)\b(?P<rest>.*)$",
    )
    .unwrap()
});
static RE_ALLIN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\band\s+is\s+all[- ]?in\b").unwrap());
static RE_CALL: Lazy<Regex> = Lazy::new(|| Regex::new(&format!(r"(?i)^(?P<a>{AMT})")).unwrap());
static RE_RAISE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(r"(?i)^(?:(?P<inc>{AMT})\s+)?to\s+(?P<to>{AMT})")).unwrap()
});
static RE_POST_DEAD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:the\s+|a\s+)?small\s*(?:&|and)\s*big\s+blinds?\s+(?P<a>{AMT})"
    ))
    .unwrap()
});
static RE_POST_DEAD_SINGLE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:the\s+|a\s+)?dead\s+(?:(?:small|big)\s+)?blind\s+(?P<a>{AMT})"
    ))
    .unwrap()
});
static RE_POST_SB: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(r"(?i)^(?:the\s+|a\s+)?small\s+blind\s+(?P<a>{AMT})")).unwrap()
});
static RE_POST_BB: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(r"(?i)^(?:the\s+|a\s+)?big\s+blind\s+(?P<a>{AMT})")).unwrap()
});
static RE_POST_ANTE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:the\s+|an?\s+)?(?:big\s+blind\s+)?ante\s+(?P<a>{AMT})"
    ))
    .unwrap()
});
static RE_POST_STRADDLE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:the\s+|an?\s+)?(?:live\s+|mandatory\s+)?straddle(?:\s+bet)?\s+(?P<a>{AMT})"
    ))
    .unwrap()
});
static RE_TOTAL_POT: Lazy<Regex> =
    Lazy::new(|| Regex::new(&format!(r"(?i)\bTotal\s+pot\s+(?P<a>{AMT})")).unwrap());
static RE_RAKE: Lazy<Regex> =
    Lazy::new(|| Regex::new(&format!(r"(?i)\bRake\s+(?P<a>{AMT})")).unwrap());
static RE_SUMMARY_BOARD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?:(?P<ord>FIRST|SECOND|THIRD)\s+)?Board\s*\[(?P<c>[^\]]*)\]").unwrap()
});
static RE_SUMMARY_SHOWED: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^Seat\s+\d+:\s+(?P<name>.+?)\s+(?:\((?:button|small blind|big blind)\)\s+)*showed\s+\[(?P<c>[^\]]+)\]",
    )
    .unwrap()
});
static RE_CASHOUT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)cash(?:ed)?[\s-]*out").unwrap());

// ------------------------------------------------------------------- splitting

/// Split a hand-history file into one string per hand.
///
/// Strips UTF-8 BOMs, normalizes `\r\n` / `\r` to `\n` and splits at every
/// `<Site> Hand #<id>:` header line. If no header is found at all, the text is
/// split on runs of two or more blank lines so callers still get per-chunk errors.
pub fn split_hands(text: &str) -> Vec<String> {
    let norm = normalize_text(text);
    if norm.trim().is_empty() {
        return Vec::new();
    }
    hand_chunks(&norm).into_iter().map(ToString::to_string).collect()
}

/// The trimmed, non-empty chunks of [`split_hands`] as slices of the normalized text.
fn hand_chunks(norm: &str) -> Vec<&str> {
    let mut starts = scan::header_line_starts(norm)
        .unwrap_or_else(|| RE_HEADER_LINE_MULTI.find_iter(norm).map(|m| m.start()).collect());
    if starts.is_empty() {
        return RE_BLANK_SPLIT.split(norm).map(str::trim).filter(|c| !c.is_empty()).collect();
    }
    starts.push(norm.len());
    starts.windows(2).map(|w| norm[w[0]..w[1]].trim()).filter(|h| !h.is_empty()).collect()
}

// -------------------------------------------------------------------- header

struct Header {
    site: String,
    hand_id: String,
    started_at: Option<String>,
    currency: Option<String>,
    small_blind: f64,
    big_blind: f64,
    ante: f64,
}

fn site_of(label: &str) -> &'static str {
    let low = label.trim().to_ascii_lowercase();
    if low.starts_with("pokerstars") {
        "pokerstars"
    } else if low == "poker" || low.starts_with("ggpoker") {
        "ggpoker"
    } else {
        "unknown"
    }
}

fn peek_hand_id_normalized(chunk: &str) -> Option<String> {
    chunk.split('\n').find_map(|line| {
        let (label, id, _) = split_header(line, true)?;
        Some(format!("{}-{}", site_prefix(site_of(label)), id))
    })
}

/// `(label, id, rest)` of a `<Site> Hand #<id>: ...` line.
fn split_header(line: &str, fast: bool) -> Option<(&str, &str, &str)> {
    if fast {
        if let Some(parts) = scan::header_line(line) {
            return Some(parts);
        }
    }
    let caps = RE_HEADER.captures(line)?;
    let group = |name| caps.name(name).map_or("", |m| m.as_str());
    Some((group("label"), group("id"), group("rest")))
}

fn parse_header(
    (label, id, rest): (&str, &str, &str),
    fast: bool,
) -> Result<Header, HandHistoryParseError> {
    let site = site_of(label);
    let hand_id = format!("{}-{}", site_prefix(site), id);

    if let Some(g) = fast.then(|| scan::game_info(rest)).flatten() {
        let currency = [g.sb_symbol, g.bb_symbol]
            .into_iter()
            .find(|c| !c.is_empty())
            .or_else(|| code_to_symbol(g.code))
            .map(ToString::to_string);
        return Ok(Header {
            site: site.to_string(),
            hand_id,
            started_at: Some(g.started_at),
            currency,
            small_blind: parse_amount(g.sb)?,
            big_blind: parse_amount(g.bb)?,
            ante: 0.0,
        });
    }

    if RE_TOURNAMENT.is_match(rest) {
        return Err(HandHistoryParseError::new(
            "tournament hands are not supported (cash NLHE only)",
        ));
    }
    let Some(mg) = RE_GAME.captures(rest) else {
        return Err(HandHistoryParseError::new(format!(
            "could not identify the game type in header {rest:?}"
        )));
    };
    let game = mg["game"].trim();
    let limit_raw = &mg["limit"];
    let limit = RE_LIMIT_SEP.replace_all(limit_raw, " ").to_ascii_lowercase();
    if !RE_HOLDEM.is_match(game) || limit != "no limit" {
        return Err(HandHistoryParseError::new(format!(
            "unsupported game '{game} {limit_raw}' (only Hold'em No Limit cash games are supported)"
        )));
    }

    let started_at = RE_DATE.captures(rest).map(|md| {
        let hour: u32 = md[4].parse().unwrap_or(0);
        format!("{}-{}-{} {:02}:{}:{}", &md[1], &md[2], &md[3], hour, &md[5], &md[6])
    });

    let mut currency: Option<String> = None;
    let mut sb = 0.0;
    let mut bb = 0.0;
    let mut ante = 0.0;

    if let Some(mb) = RE_BLINDS.captures(rest) {
        sb = parse_amount(&mb["sb"])?;
        bb = parse_amount(&mb["bb"])?;
        let c1 = &mb["c1"];
        let c2 = &mb["c2"];
        if !c1.is_empty() {
            currency = Some(c1.to_string());
        } else if !c2.is_empty() {
            currency = Some(c2.to_string());
        }
        let extra = &mb["extra"];
        if currency.is_none() {
            if let Some(code) = RE_CURRENCY_CODE.captures(extra) {
                currency = code_to_symbol(&code[1]).map(ToString::to_string);
            }
        }
        if let Some(ma) = RE_HEADER_ANTE.captures(extra) {
            let a_raw = &ma["a"];
            ante = parse_amount(a_raw)?;
            if currency.is_none() {
                currency = currency_of(a_raw);
            }
        }
    }

    Ok(Header {
        site: site.to_string(),
        hand_id,
        started_at,
        currency,
        small_blind: sb,
        big_blind: bb,
        ante,
    })
}

// ----------------------------------------------------------------------- parser

struct HandParser<'a> {
    h: Header,
    body: &'a str,
    /// `"setup" | "preflop" | "flop" | "turn" | "river" | "showdown" | "summary" | "ignored"`
    street: &'static str,
    table_name: String,
    max_seats: Option<i64>,
    button: Option<i64>,
    button_from_seat: Option<i64>,
    seat_currency: Option<String>,
    seats: Vec<HHSeat>,
    hero: Option<String>,
    hero_cards: Vec<String>,
    posts: Vec<HHPost>,
    actions: Vec<HHAction>,
    board: Vec<String>,
    summary_board: Vec<String>,
    shown: BTreeMap<String, Vec<String>>,
    collected: BTreeMap<String, f64>,
    uncalled: BTreeMap<String, f64>,
    total_pot: Option<f64>,
    rake: Option<f64>,
    warnings: Vec<String>,
    /// Chips each player has put in on the current street.
    committed: Vec<(&'a str, f64)>,
    warned: Vec<&'static str>,
    /// Try the [`scan`] functions before the regexes.
    fast: bool,
}

/// `totals[name] += amount`, rounded to micro-units.
fn add_amount(
    totals: &mut BTreeMap<String, f64>,
    name: &str,
    amount: &str,
) -> Result<(), HandHistoryParseError> {
    let amount = parse_amount(amount)?;
    let entry = totals.entry(name.to_string()).or_insert(0.0);
    *entry = round6(*entry + amount);
    Ok(())
}

/// Trimmed `(name, verb, rest)` groups of [`RE_ACTION`] / [`RE_ACTION_GREEDY`].
fn action_groups<'t>(caps: &regex::Captures<'t>) -> (&'t str, &'static str, &'t str) {
    let group = |name| caps.name(name).map_or("", |m| m.as_str());
    (group("name").trim(), scan::verb(group("verb")), group("rest").trim())
}

impl<'a> HandParser<'a> {
    fn new(header: Header, body: &'a str, fast: bool) -> Self {
        Self {
            h: header,
            body,
            street: "setup",
            table_name: String::new(),
            max_seats: None,
            button: None,
            button_from_seat: None,
            seat_currency: None,
            seats: Vec::new(),
            hero: None,
            hero_cards: Vec::new(),
            posts: Vec::new(),
            actions: Vec::new(),
            board: Vec::new(),
            summary_board: Vec::new(),
            shown: BTreeMap::new(),
            collected: BTreeMap::new(),
            uncalled: BTreeMap::new(),
            total_pot: None,
            rake: None,
            warnings: Vec::new(),
            committed: Vec::new(),
            warned: Vec::new(),
            fast,
        }
    }

    fn has_seat(&self, name: &str) -> bool {
        self.seats.iter().any(|s| s.name == name)
    }

    fn warn(&mut self, msg: impl Into<String>, once_key: Option<&'static str>) {
        if let Some(key) = once_key {
            if self.warned.contains(&key) {
                return;
            }
            self.warned.push(key);
        }
        self.warnings.push(msg.into());
    }

    fn run(mut self) -> Result<ParsedHand, HandHistoryParseError> {
        for raw_line in self.body.split('\n') {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            self.line(line)?;
        }
        self.finish()
    }

    fn line(&mut self, line: &'a str) -> Result<(), HandHistoryParseError> {
        let bytes = line.as_bytes();
        let fast = self.fast;
        if let Some((title, rest)) = scan::marker(line) {
            return self.marker(title, rest);
        }
        if self.street == "summary" {
            return self.summary_line(line);
        }
        if self.street == "setup" && bytes.starts_with(b"Seat ") {
            if let Some((no, name, stack, tail)) = fast.then(|| scan::seat(line)).flatten() {
                return self.seat(no, name, stack, tail);
            }
            if let Some(ms) = RE_SEAT_IN_CHIPS.captures(line).or_else(|| RE_SEAT.captures(line)) {
                return self.seat(&ms["no"], &ms["name"], &ms["stack"], &ms["tail"]);
            }
        }
        if bytes.starts_with(b"Dealt to ") {
            if let Some((name, cards)) = fast.then(|| scan::dealt(line)).flatten() {
                return self.dealt(name, cards);
            }
            // The pattern ends with the closing bracket of the cards.
            if !fast || bytes.ends_with(b"]") {
                if let Some(md) = RE_DEALT.captures(line) {
                    return self.dealt(&md["name"], &md["cards"]);
                }
            }
            return Ok(());
        }
        if let Some((name, rest)) = scan::table(line) {
            self.table(name, rest);
            return Ok(());
        }
        if bytes.contains(&b'"') && line.contains("said, \"") && RE_CHAT.is_match(line) {
            return Ok(());
        }
        // Fast path for the two most common lines in hand histories: "<name>: folds" / "<name>: checks".
        if let Some(name) = line.strip_suffix(": folds") {
            let name = name.trim();
            if !name.is_empty() {
                return self.betting(name, "folds", "", line);
            }
        }
        if let Some(name) = line.strip_suffix(": checks") {
            let name = name.trim();
            if !name.is_empty() {
                return self.betting(name, "checks", "", line);
            }
        }
        if bytes[0].eq_ignore_ascii_case(&b'u') {
            if let Some((amount, name)) = fast.then(|| scan::uncalled(line)).flatten() {
                return add_amount(&mut self.uncalled, name, amount);
            }
            if let Some(mu) = RE_UNCALLED.captures(line) {
                return add_amount(&mut self.uncalled, &mu["name"], &mu["a"]);
            }
        }
        if bytes.contains(&b':') {
            let found = match if fast { scan::action(line) } else { scan::Scan::Unsure } {
                scan::Scan::Found(m) => Some(m),
                scan::Scan::Absent => None,
                scan::Scan::Unsure => RE_ACTION.captures(line).map(|c| action_groups(&c)),
            };
            if let Some((mut name, mut verb, mut rest)) = found {
                if !self.has_seat(name) {
                    if let Some(c) = RE_ACTION_GREEDY.captures(line) {
                        let greedy = action_groups(&c);
                        if self.has_seat(greedy.0) {
                            (name, verb, rest) = greedy;
                        }
                    }
                }
                return self.action(name, verb, rest, line);
            }
        }
        if !fast || scan::contains_ignore_case(line, "collected") {
            if let Some((name, amount)) = fast.then(|| scan::collected(line)).flatten() {
                return add_amount(&mut self.collected, name, amount);
            }
            if let Some(mc) = RE_COLLECTED.captures(line) {
                return add_amount(&mut self.collected, &mc["name"], &mc["a"]);
            }
        }
        if scan::contains_ignore_case(line, "cash") && RE_CASHOUT.is_match(line) {
            self.warn(
                "Cash Out / EV Cashout detected: collected amounts may differ from the showdown result",
                Some("cashout"),
            );
        }
        Ok(())
    }

    fn marker(&mut self, title: &str, rest: &str) -> Result<(), HandHistoryParseError> {
        let title = title.to_ascii_uppercase();
        if title == "HOLE CARDS" || title == "DEALING" {
            self.street = "preflop";
            return Ok(());
        }
        if title == "SUMMARY" {
            self.street = "summary";
            return Ok(());
        }
        if scan::is_showdown_title(&title) {
            self.street = "showdown";
            return Ok(());
        }
        let Some((ordinal, raw_street)) = scan::street_title(&title) else {
            return Ok(());
        };
        if ordinal.is_some() {
            self.warn(
                "Run-it-twice detected: only the first board was kept (later boards are ignored)",
                Some("rit"),
            );
        }
        if matches!(ordinal, Some("SECOND" | "THIRD")) {
            self.street = "ignored";
            return Ok(());
        }
        let groups = scan::bracket_groups(rest);
        let mut cards = Vec::new();
        for g in &groups {
            cards.extend(parse_cards(g)?);
        }
        if raw_street == "BOARD" {
            self.board = cards;
            if !matches!(self.board.len(), 3..=5) {
                self.warn(
                    format!("unexpected board size {} on the board", self.board.len()),
                    None,
                );
            }
            self.street = "river";
            self.committed.clear();
            return Ok(());
        }
        let street: &'static str = match raw_street {
            "FLOP" => "flop",
            "TURN" => "turn",
            "RIVER" => "river",
            _ => return Ok(()),
        };
        let expected = match street {
            "flop" => 3,
            "turn" => 4,
            "river" => 5,
            _ => 0,
        };
        if street != "flop"
            && groups.len() == 1
            && cards.len() == 1
            && self.board.len() == expected - 1
        {
            self.board.extend(cards);
        } else {
            self.board = cards;
        }
        if self.board.len() != expected {
            self.warn(
                format!("unexpected board size {} on the {street}", self.board.len()),
                None,
            );
        }
        self.street = street;
        self.committed.clear();
        Ok(())
    }

    fn table(&mut self, name: &str, rest: &str) {
        self.table_name = name.to_string();
        let (max, button) = match self.fast.then(|| scan::table_info(rest)).flatten() {
            Some((max, button)) => (Some(max.to_string()), Some(button.to_string())),
            None => (
                RE_MAX.captures(rest).map(|m| m[1].to_string()),
                RE_BUTTON.captures(rest).map(|m| m[1].to_string()),
            ),
        };
        if let Some(v) = max.and_then(|v| v.parse::<i64>().ok()) {
            self.max_seats = Some(v);
        }
        if let Some(v) = button.and_then(|v| v.parse::<i64>().ok()) {
            self.button = Some(v);
        }
    }

    fn seat(
        &mut self,
        no: &str,
        name: &str,
        stack: &str,
        tail: &str,
    ) -> Result<(), HandHistoryParseError> {
        if self.seat_currency.is_none() {
            self.seat_currency = currency_of(stack);
        }
        let sitting_out = !tail.is_empty() && RE_SITTING_OUT.is_match(tail);
        let no: i64 = no
            .parse()
            .map_err(|_| HandHistoryParseError::new(format!("invalid seat number {no:?}")))?;
        if !tail.is_empty() && RE_SEAT_BUTTON.is_match(tail) {
            self.button_from_seat = Some(no);
        }
        self.seats.push(HHSeat {
            seat_no: no,
            name: name.trim().to_string(),
            stack: parse_amount(stack)?,
            sitting_out,
        });
        Ok(())
    }

    fn dealt(&mut self, name: &str, cards_raw: &str) -> Result<(), HandHistoryParseError> {
        let cards = parse_cards(cards_raw)?;
        if self.hero.is_some() {
            return Ok(());
        }
        if cards.len() != 2 {
            return Err(HandHistoryParseError::new(format!(
                "expected 2 hole cards for Hold'em, got {} ({cards_raw:?})",
                cards.len()
            )));
        }
        self.hero = Some(name.trim().to_string());
        self.hero_cards = cards;
        Ok(())
    }

    fn summary_line(&mut self, line: &str) -> Result<(), HandHistoryParseError> {
        let fast = self.fast;
        if self.total_pot.is_none() && (!fast || scan::contains_ignore_case(line, "pot")) {
            if let Some(a) = fast.then(|| scan::total_pot(line)).flatten() {
                self.total_pot = Some(parse_amount(a)?);
            } else if let Some(mt) = RE_TOTAL_POT.captures(line) {
                self.total_pot = Some(parse_amount(&mt["a"])?);
            }
        }
        if self.rake.is_none() && (!fast || scan::contains_ignore_case(line, "ra")) {
            if let Some(a) = fast.then(|| scan::rake(line)).flatten() {
                self.rake = Some(parse_amount(a)?);
            } else if let Some(mr) = RE_RAKE.captures(line) {
                self.rake = Some(parse_amount(&mr["a"])?);
            }
        }
        // A "Seat N: ..." line cannot be a board line.
        if !fast || !line.starts_with("Seat ") {
            if let Some(cards) = fast.then(|| scan::summary_board(line)).flatten() {
                return self.summary_cards(false, cards);
            }
            if let Some(mb) = RE_SUMMARY_BOARD.captures(line) {
                return self.summary_cards(mb.name("ord").is_some(), &mb["c"]);
            }
        }
        // "howed" without the "s": case-insensitive matching also accepts U+017F for it.
        if !fast || scan::contains_ignore_case(line, "howed") {
            if let Some((name, cards)) = fast.then(|| scan::showed(line)).flatten() {
                return self.summary_showed(name, cards);
            }
            if let Some(msh) = RE_SUMMARY_SHOWED.captures(line) {
                return self.summary_showed(&msh["name"], &msh["c"]);
            }
        }
        Ok(())
    }

    fn summary_cards(&mut self, ordinal: bool, cards: &str) -> Result<(), HandHistoryParseError> {
        if ordinal {
            self.warn(
                "Run-it-twice detected: only the first board was kept (later boards are ignored)",
                Some("rit"),
            );
        }
        if self.summary_board.is_empty() {
            self.summary_board = parse_cards(cards)?;
        }
        Ok(())
    }

    fn summary_showed(&mut self, name: &str, cards: &str) -> Result<(), HandHistoryParseError> {
        let cards = parse_cards(cards)?;
        self.shown.entry(name.trim().to_string()).or_insert(cards);
        Ok(())
    }

    fn action(
        &mut self,
        name: &'a str,
        verb: &'static str,
        rest: &str,
        line: &str,
    ) -> Result<(), HandHistoryParseError> {
        match verb {
            "posts" | "straddles" => self.post(name, verb, rest, line),
            "shows" => {
                if let Some(cards) = scan::shown_cards(rest) {
                    let cards = parse_cards(cards)?;
                    self.shown.insert(name.to_string(), cards);
                } else {
                    self.warn(format!("could not parse showdown line: {line:?}"), None);
                }
                Ok(())
            }
            "folds" | "checks" | "calls" | "bets" | "raises" => {
                self.betting(name, verb, rest, line)
            }
            _ => Ok(()), // "mucks": nothing to record
        }
    }

    fn post(
        &mut self,
        name: &'a str,
        verb: &'static str,
        rest: &str,
        line: &str,
    ) -> Result<(), HandHistoryParseError> {
        let mut kind: Option<&'static str> = None;
        let mut amount = 0.0;

        if verb == "straddles" {
            if let Some(mm) = RE_CALL.captures(rest) {
                kind = Some("straddle");
                amount = parse_amount(&mm["a"])?;
            }
        } else if let Some((k, a)) = self.fast.then(|| scan::post(rest)).flatten() {
            kind = Some(k);
            amount = parse_amount(a)?;
        } else {
            let patterns: [(&Lazy<Regex>, &'static str); 6] = [
                (&RE_POST_DEAD, "dead"),
                (&RE_POST_DEAD_SINGLE, "dead_single"),
                (&RE_POST_SB, "sb"),
                (&RE_POST_BB, "bb"),
                (&RE_POST_ANTE, "ante"),
                (&RE_POST_STRADDLE, "straddle"),
            ];
            for (rx, k) in patterns {
                if let Some(mm) = rx.captures(rest) {
                    kind = Some(k);
                    amount = parse_amount(&mm["a"])?;
                    break;
                }
            }
        }

        let Some(kind) = kind else {
            self.warn(format!("could not parse post line: {line:?}"), None);
            return Ok(());
        };

        if kind == "dead_single" {
            self.posts.push(HHPost {
                player: name.to_string(),
                kind: "dead".to_string(),
                amount,
            });
            let rhs = if rest.is_empty() {
                verb.to_string()
            } else {
                format!("{verb} {rest}")
            };
            self.warn(format!("dead blind posted by {name} ({rhs})"), None);
            return Ok(());
        }

        if kind == "dead" {
            let bb = self.h.big_blind;
            if bb > 0.0 && amount > bb {
                let dead = round6(amount - bb);
                self.posts.push(HHPost {
                    player: name.to_string(),
                    kind: "dead".to_string(),
                    amount: dead,
                });
                self.posts.push(HHPost {
                    player: name.to_string(),
                    kind: "bb".to_string(),
                    amount: bb,
                });
                self.commit(name, bb);
            } else {
                self.posts.push(HHPost {
                    player: name.to_string(),
                    kind: "bb".to_string(),
                    amount,
                });
                self.commit(name, amount);
            }
            let rhs = if rest.is_empty() {
                verb.to_string()
            } else {
                format!("{verb} {rest}")
            };
            self.warn(format!("dead blind posted by {name} ({rhs})"), None);
            return Ok(());
        }

        self.posts.push(HHPost {
            player: name.to_string(),
            kind: kind.to_string(),
            amount,
        });
        if matches!(kind, "sb" | "bb" | "straddle") {
            self.commit(name, amount);
        }
        Ok(())
    }

    fn committed_by(&self, name: &str) -> f64 {
        self.committed.iter().find(|(n, _)| *n == name).map_or(0.0, |(_, a)| *a)
    }

    fn set_committed(&mut self, name: &'a str, amount: f64) {
        match self.committed.iter_mut().find(|(n, _)| *n == name) {
            Some((_, a)) => *a = amount,
            None => self.committed.push((name, amount)),
        }
    }

    fn commit(&mut self, name: &'a str, amount: f64) {
        self.set_committed(name, round6(self.committed_by(name) + amount));
    }

    fn betting(
        &mut self,
        name: &'a str,
        verb: &'static str,
        rest: &str,
        line: &str,
    ) -> Result<(), HandHistoryParseError> {
        if self.street == "setup" {
            self.street = "preflop";
        }
        let street = self.street;
        if !BETTING_STREETS.contains(&street) {
            if street != "ignored" {
                self.warn(
                    format!("ignored action outside a betting round: {line:?}"),
                    None,
                );
            }
            return Ok(());
        }
        if verb == "folds" || verb == "checks" {
            self.actions.push(HHAction {
                street: street.to_string(),
                player: name.to_string(),
                action: if verb == "folds" { "fold" } else { "check" }.to_string(),
                amount_to: 0.0,
                added: 0.0,
                all_in: false,
            });
            return Ok(());
        }

        let fast = self.fast;
        // Every spelling of "and is all-in" has a double "l".
        let all_in = (fast && rest.ends_with(" and is all-in"))
            || ((!fast || scan::contains_ignore_case(rest, "ll")) && RE_ALLIN.is_match(rest));
        let committed = self.committed_by(name);

        if verb == "calls" || verb == "bets" {
            let added = match fast.then(|| scan::amount(rest)).flatten() {
                Some((a, _)) => parse_amount(a)?,
                None => match RE_CALL.captures(rest) {
                    Some(mm) => parse_amount(&mm["a"])?,
                    None => {
                        self.warn(format!("could not parse action line: {line:?}"), None);
                        return Ok(());
                    }
                },
            };
            let amount_to = round6(committed + added);
            self.actions.push(HHAction {
                street: street.to_string(),
                player: name.to_string(),
                action: if verb == "calls" { "call" } else { "bet" }.to_string(),
                amount_to,
                added,
                all_in,
            });
            self.set_committed(name, amount_to);
            return Ok(());
        }

        // raises
        let amount_to = match fast.then(|| scan::raise_to(rest)).flatten() {
            Some(a) => parse_amount(a)?,
            None => match RE_RAISE.captures(rest) {
                Some(mm) => parse_amount(&mm["to"])?,
                None => {
                    self.warn(format!("could not parse action line: {line:?}"), None);
                    return Ok(());
                }
            },
        };
        let mut added = round6(amount_to - committed);
        if added < 0.0 {
            self.warn(
                format!("raise to {amount_to} is below {name}'s committed {committed}: {line:?}"),
                None,
            );
            added = 0.0;
        }
        self.actions.push(HHAction {
            street: street.to_string(),
            player: name.to_string(),
            action: "raise".to_string(),
            amount_to,
            added,
            all_in,
        });
        self.set_committed(name, amount_to);
        Ok(())
    }

    fn finish(mut self) -> Result<ParsedHand, HandHistoryParseError> {
        let mut seats = std::mem::take(&mut self.seats);
        seats.sort_by_key(|s| s.seat_no);
        if seats.is_empty() {
            return Err(HandHistoryParseError::new("no seats found"));
        }
        let seated = |name: &str| seats.iter().any(|s| s.name == name);

        let mut small = self.h.small_blind;
        let mut big = self.h.big_blind;
        if big <= 0.0 {
            let bb_posts: Vec<f64> = self
                .posts
                .iter()
                .filter(|p| p.kind == "bb")
                .map(|p| p.amount)
                .collect();
            let sb_posts: Vec<f64> = self
                .posts
                .iter()
                .filter(|p| p.kind == "sb")
                .map(|p| p.amount)
                .collect();
            if let Some(max_bb) = bb_posts.into_iter().reduce(f64::max) {
                big = max_bb;
                if let Some(max_sb) = sb_posts.into_iter().reduce(f64::max) {
                    small = max_sb;
                }
                self.warn(
                    "blinds missing from the header; inferred from the posted blinds",
                    None,
                );
            }
        }
        if big <= 0.0 {
            return Err(HandHistoryParseError::new(
                "big blind could not be determined (must be > 0)",
            ));
        }

        let button = self
            .button
            .or(self.button_from_seat)
            .ok_or_else(|| HandHistoryParseError::new("button seat not found"))?;
        if !seats.iter().any(|s| s.seat_no == button) {
            self.warn(
                format!("button seat #{button} has no player (dead button)"),
                None,
            );
        }

        let board = if !self.board.is_empty() {
            std::mem::take(&mut self.board)
        } else {
            std::mem::take(&mut self.summary_board)
        };
        if !matches!(board.len(), 0 | 3 | 4 | 5) {
            return Err(HandHistoryParseError::new(format!(
                "invalid board size {}: {board:?}",
                board.len()
            )));
        }
        let known: Vec<&String> = board.iter().chain(&self.hero_cards).collect();
        let has_dup = known.iter().enumerate().any(|(i, c)| known[..i].contains(c));
        if has_dup {
            self.warn(
                "duplicate cards between the board and the hero's hole cards",
                None,
            );
        }

        for a in &self.actions {
            if !seated(&a.player) {
                return Err(HandHistoryParseError::new(format!(
                    "action by unknown player {:?} (not seated)",
                    a.player
                )));
            }
        }
        for p in &self.posts {
            if !seated(&p.player) {
                return Err(HandHistoryParseError::new(format!(
                    "post by unknown player {:?} (not seated)",
                    p.player
                )));
            }
        }
        if let Some(ref hero) = self.hero {
            if !seated(hero) {
                self.warn(format!("hero {hero:?} is not in the seat list"), None);
            }
        }
        let collected_unknown: Vec<String> = self
            .collected
            .keys()
            .filter(|p| !seated(p))
            .cloned()
            .collect();
        for player in collected_unknown {
            self.warn(
                format!("collected entry for unknown player {player:?}"),
                None,
            );
        }
        let uncalled_unknown: Vec<String> = self
            .uncalled
            .keys()
            .filter(|p| !seated(p))
            .cloned()
            .collect();
        for player in uncalled_unknown {
            self.warn(
                format!("uncalled bet entry for unknown player {player:?}"),
                None,
            );
        }
        let shown_unknown: Vec<String> = self
            .shown
            .keys()
            .filter(|p| !seated(p))
            .cloned()
            .collect();
        for player in shown_unknown {
            self.warn(
                format!("shown cards entry for unknown player {player:?}"),
                None,
            );
        }

        let sitting: HashSet<&str> = seats
            .iter()
            .filter(|s| s.sitting_out)
            .map(|s| s.name.as_str())
            .collect();
        let acted_sitting: BTreeSet<String> = self
            .actions
            .iter()
            .filter(|a| sitting.contains(a.player.as_str()))
            .map(|a| a.player.clone())
            .collect();
        for who in acted_sitting {
            self.warn(
                format!("player {who:?} is marked sitting out but acted in the hand"),
                None,
            );
        }

        let antes: Vec<f64> = self
            .posts
            .iter()
            .filter(|p| p.kind == "ante")
            .map(|p| p.amount)
            .collect();
        let straddles: Vec<f64> = self
            .posts
            .iter()
            .filter(|p| p.kind == "straddle")
            .map(|p| p.amount)
            .collect();
        if straddles.len() > 1 {
            self.warn(
                format!(
                    "{} straddles posted; straddle set to the largest",
                    straddles.len()
                ),
                None,
            );
        }

        let ante = antes.into_iter().reduce(f64::max).unwrap_or(self.h.ante);
        let straddle = straddles.into_iter().reduce(f64::max).unwrap_or(0.0);

        Ok(ParsedHand {
            site: self.h.site,
            hand_id: self.h.hand_id,
            started_at: self.h.started_at,
            table_name: self.table_name,
            max_seats: self.max_seats,
            currency: self.h.currency.or(self.seat_currency),
            small_blind: small,
            big_blind: big,
            ante,
            straddle,
            button_seat_no: button,
            seats,
            hero: self.hero,
            hero_cards: self.hero_cards,
            posts: self.posts,
            actions: self.actions,
            board,
            shown_cards: self.shown,
            collected: self.collected,
            uncalled_returned: self.uncalled,
            total_pot: self.total_pot,
            rake: self.rake,
            warnings: self.warnings,
        })
    }
}

// ----------------------------------------------------------------------- public

fn parse_hand_normalized(norm: &str, fast: bool) -> Result<ParsedHand, HandHistoryParseError> {
    let mut header: Option<((&str, &str, &str), usize)> = None;
    // Header lines contain "Hand" + "#"; `line_end` skips further hits on an inspected line.
    let mut line_end = 0usize;
    for hit in memchr::memmem::find_iter(norm.as_bytes(), "Hand #") {
        if hit < line_end {
            continue;
        }
        let start = norm[..hit].rfind('\n').map_or(0, |i| i + 1);
        line_end = norm[hit..].find('\n').map_or(norm.len(), |i| hit + i);
        if let Some(parts) = split_header(&norm[start..line_end], fast) {
            if header.is_some() {
                return Err(HandHistoryParseError::new(
                    "text contains more than one hand; use split_hands() / parse_hand_histories()",
                ));
            }
            header = Some((parts, (line_end + 1).min(norm.len())));
        }
    }
    let Some((parts, body_start)) = header else {
        return Err(HandHistoryParseError::new(
            "no hand header found (expected e.g. 'PokerStars Hand #123: ...')",
        ));
    };
    parse_header(parts, fast)
        .and_then(|header| HandParser::new(header, &norm[body_start..], fast).run())
        .map_err(|exc| {
            let (label, id, _) = parts;
            HandHistoryParseError::new(format!("{}-{id}: {exc}", site_prefix(site_of(label))))
        })
}

/// Parse exactly one hand. Returns [`HandHistoryParseError`] with a clear message on failure.
pub fn parse_hand(text: &str) -> Result<ParsedHand, HandHistoryParseError> {
    parse_hand_normalized(&normalize_text(text), true)
}

/// [`parse_hand`] without the line scanners: the reference for differential tests.
#[doc(hidden)]
pub fn parse_hand_with_regexes_only(text: &str) -> Result<ParsedHand, HandHistoryParseError> {
    parse_hand_normalized(&normalize_text(text), false)
}

/// Below this many hands, handing work to other threads costs more than it saves.
const MIN_PARALLEL_HANDS: usize = 32;

/// Parse a whole export. Returns `(parsed_hands, errors)`; one bad hand never aborts the rest.
/// Large exports are parsed on all cores; both lists always follow the order of the file.
///
/// Each error entry has JSON shape `{"index": usize, "hand_id": string | null, "error": string}`.
pub fn parse_hand_histories(text: &str) -> (Vec<ParsedHand>, Vec<Value>) {
    let norm = normalize_text(text);
    if norm.trim().is_empty() {
        return (Vec::new(), Vec::new());
    }
    let chunks = hand_chunks(&norm);
    let parse = |chunk: &&str| parse_hand_normalized(chunk, true);
    let results: Vec<_> = if chunks.len() >= MIN_PARALLEL_HANDS {
        chunks.par_iter().with_min_len(8).map(parse).collect()
    } else {
        chunks.iter().map(parse).collect()
    };

    let mut parsed = Vec::with_capacity(chunks.len());
    let mut errors = Vec::new();
    for (index, (chunk, result)) in chunks.iter().zip(results).enumerate() {
        match result {
            Ok(hand) => parsed.push(hand),
            Err(exc) => errors.push(json!({
                "index": index,
                "hand_id": peek_hand_id_normalized(chunk),
                "error": exc.to_string(),
            })),
        }
    }
    (parsed, errors)
}
