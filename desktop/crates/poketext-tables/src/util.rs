//! Small Python-compatibility helpers shared by the table managers and the match runner:
//! dynamic JSON coercion (`float()`, `int()`, `bool()`, `str()`), Python-style rounding and
//! `%g` formatting, card-list parsing and the showdown strength bucket.

use poketext_core::cards::{card_from_str, evaluate_hand, Card};
use poketext_core::{PoketextError, Result};
use rand::seq::SliceRandom;
use rand::Rng;
use serde_json::{Map, Value};

/// Python `round(x, n)` (round-half-even on the scaled value).
pub fn py_round(x: f64, n: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    // Decimal formatting is exact on the binary value with ties-to-even, like CPython's round().
    let out = if (0..=17).contains(&n) {
        format!("{:.*}", n as usize, x).parse::<f64>().unwrap_or(x)
    } else {
        let p = 10f64.powi(n);
        (x * p).round() / p
    };
    if out == 0.0 {
        0.0 * x.signum()
    } else {
        out
    }
}

/// JSON number (non-finite -> null).
pub fn jf(x: f64) -> Value {
    poketext_core::schema::json_f64(x)
}

/// JSON number rounded like Python `round(x, n)`.
pub fn jr(x: f64, n: i32) -> Value {
    jf(py_round(x, n))
}

/// Python truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|x| x != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Truthiness of an optional value (missing -> false).
pub fn truthy_opt(v: Option<&Value>) -> bool {
    v.map(truthy).unwrap_or(false)
}

/// Python `float(v)`.
pub fn py_float(v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => n.as_f64().ok_or_else(|| PoketextError::invalid(format!("could not convert to float: {v}"))),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => {
            let t = s.trim();
            let low = t.to_ascii_lowercase();
            match low.as_str() {
                "inf" | "+inf" | "infinity" | "+infinity" => Ok(f64::INFINITY),
                "-inf" | "-infinity" => Ok(f64::NEG_INFINITY),
                "nan" | "+nan" | "-nan" => Ok(f64::NAN),
                _ => t
                    .replace('_', "")
                    .parse::<f64>()
                    .map_err(|_| PoketextError::invalid(format!("could not convert string to float: '{s}'"))),
            }
        }
        Value::Null => Err(PoketextError::invalid(
            "float() argument must be a string or a real number, not 'NoneType'",
        )),
        Value::Array(_) => Err(PoketextError::invalid("float() argument must be a string or a real number, not 'list'")),
        Value::Object(_) => Err(PoketextError::invalid("float() argument must be a string or a real number, not 'dict'")),
    }
}

/// Python `int(v)`.
pub fn py_int(v: &Value) -> Result<i64> {
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i)
            } else {
                let f = n.as_f64().unwrap_or(f64::NAN);
                if f.is_finite() {
                    Ok(f.trunc() as i64)
                } else {
                    Err(PoketextError::invalid(format!("cannot convert float {f} to integer")))
                }
            }
        }
        Value::Bool(b) => Ok(*b as i64),
        Value::String(s) => s
            .trim()
            .replace('_', "")
            .parse::<i64>()
            .map_err(|_| PoketextError::invalid(format!("invalid literal for int() with base 10: '{s}'"))),
        Value::Null => Err(PoketextError::invalid(
            "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'",
        )),
        _ => Err(PoketextError::invalid(format!("invalid int value: {v}"))),
    }
}

/// Python `repr(float)` approximation (`2.0`, `0.25`, `1e-07`).
pub fn py_float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if x.fract() == 0.0 && x.abs() < 1e16 {
        return format!("{x:.1}");
    }
    if x.abs() < 1e-4 || x.abs() >= 1e16 {
        let sci = format!("{x:e}");
        let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
        let exp: i32 = exp.parse().unwrap_or(0);
        let sign = if exp < 0 { '-' } else { '+' };
        return format!("{mant}e{sign}{:02}", exp.abs());
    }
    format!("{x}")
}

/// Python `str(v)` for a JSON value.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => py_bool(*b).into(),
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                n.to_string()
            } else {
                py_float_repr(n.as_f64().unwrap_or(0.0))
            }
        }
        other => other.to_string(),
    }
}

pub fn py_bool(b: bool) -> &'static str {
    if b {
        "True"
    } else {
        "False"
    }
}

/// Python `format(x, f".{prec}g")`.
pub fn fmt_g(x: f64, prec: usize) -> String {
    let prec = prec.max(1);
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    if !x.is_finite() {
        return py_float_repr(x);
    }
    // Exponent after rounding to `prec` significant digits.
    let sci = format!("{:.*e}", prec - 1, x);
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if exp >= -4 && exp < prec as i32 {
        let decimals = (prec as i32 - 1 - exp).max(0) as usize;
        let s = format!("{:.*}", decimals, x);
        strip_zeros(&s)
    } else {
        let m = strip_zeros(mant);
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{m}e{sign}{:02}", exp.abs())
    }
}

fn strip_zeros(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// `dict.get(key, default)` keeping an explicit `null` (Python returns `None` then).
pub fn get_or<'a>(m: &'a Map<String, Value>, key: &str, default: &'a Value) -> &'a Value {
    m.get(key).unwrap_or(default)
}

/// `dict.get(key)` treating JSON null as missing.
pub fn get_nn<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    m.get(key).filter(|v| !v.is_null())
}

pub fn as_obj<'a>(v: &'a Value, what: &str) -> Result<&'a Map<String, Value>> {
    v.as_object().ok_or_else(|| PoketextError::invalid(format!("{what} must be a JSON object")))
}

/// Port of `_parse_card_list`: accepts None, a compact string ("AsKd", "As Kd", "As,Kd") or a list.
pub fn parse_card_list(cards: Option<&Value>) -> Result<Vec<Card>> {
    let Some(v) = cards else { return Ok(Vec::new()) };
    if !truthy(v) {
        return Ok(Vec::new());
    }
    match v {
        Value::String(s) => {
            let cleaned: String = s.chars().filter(|c| *c != ' ' && *c != ',' && *c != '/').collect();
            if cleaned.is_empty() {
                return Ok(Vec::new());
            }
            let chars: Vec<char> = cleaned.chars().collect();
            if !chars.len().is_multiple_of(2) {
                return Err(PoketextError::invalid(format!("Invalid card string: '{s}'")));
            }
            chars
                .chunks(2)
                .map(|c| card_from_str(&c.iter().collect::<String>()))
                .collect()
        }
        Value::Array(items) => items
            .iter()
            .map(py_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| card_from_str(&s))
            .collect(),
        other => Err(PoketextError::invalid(format!("Invalid card list: {other}"))),
    }
}

/// Showdown strength bucket used for opponent-model persistence (two pair or better = nuts).
pub fn strength_bucket(hole: (Card, Card), board: &[Card]) -> &'static str {
    if board.len() < 3 {
        return "medium_value";
    }
    let mut cards = vec![hole.0, hole.1];
    cards.extend_from_slice(board);
    let score = evaluate_hand(&cards);
    let cat = score >> 20;
    if cat >= 2 {
        return "strong_nuts";
    }
    if cat == 1 {
        let pair_rank = (score >> 16) & 0xF;
        let top_board = board.iter().map(|c| (c >> 2) as u32).max().unwrap_or(0);
        return if pair_rank >= top_board { "medium_value" } else { "bluff_catcher" };
    }
    "air"
}

/// Python `rng.sample(population, k)` (distinct picks, random order).
pub fn sample<R: Rng + ?Sized, T: Copy>(rng: &mut R, population: &[T], k: usize) -> Result<Vec<T>> {
    if k > population.len() {
        return Err(PoketextError::invalid("Sample larger than population or is negative"));
    }
    let mut v = population.to_vec();
    let (picked, _) = v.partial_shuffle(rng, k);
    Ok(picked.to_vec())
}

/// Python `rng.choice(seq)`.
pub fn choice<'a, R: Rng + ?Sized, T>(rng: &mut R, seq: &'a [T]) -> Result<&'a T> {
    seq.choose(rng)
        .ok_or_else(|| PoketextError::invalid("Cannot choose from an empty sequence"))
}

/// `uuid.uuid4().hex[:n]` equivalent (non-seeded, like Python's uuid).
pub fn short_hex(n: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..n).map(|_| char::from_digit(rng.gen_range(0..16), 16).unwrap()).collect()
}

pub fn cards_str(cards: &[Card]) -> Vec<String> {
    cards.iter().map(|&c| poketext_core::cards::card_to_str(c).unwrap_or_else(|_| "??".into())).collect()
}

pub fn card_str(c: Card) -> String {
    poketext_core::cards::card_to_str(c).unwrap_or_else(|_| "??".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g_format_matches_python() {
        assert_eq!(fmt_g(0.5, 2), "0.5");
        assert_eq!(fmt_g(1.0, 2), "1");
        assert_eq!(fmt_g(2.0, 2), "2");
        assert_eq!(fmt_g(100.0, 2), "1e+02");
        assert_eq!(fmt_g(0.25, 6), "0.25");
        assert_eq!(fmt_g(0.125, 2), "0.12");
        assert_eq!(fmt_g(1.0, 6), "1");
        assert_eq!(fmt_g(0.00001, 6), "1e-05");
    }

    #[test]
    fn rounding_and_repr() {
        assert_eq!(py_round(2.675, 2), 2.67); // binary value below .675
        assert_eq!(py_round(0.5, 0), 0.0);
        assert_eq!(py_round(1.5, 0), 2.0);
        assert_eq!(py_float_repr(2.0), "2.0");
        assert_eq!(py_float_repr(0.2), "0.2");
        assert_eq!(py_str(&serde_json::json!(160)), "160");
    }

    #[test]
    fn parse_cards() {
        let v = serde_json::json!("As Kd");
        assert_eq!(parse_card_list(Some(&v)).unwrap().len(), 2);
        let v = serde_json::json!(["Ah", " ", "7d"]);
        assert_eq!(parse_card_list(Some(&v)).unwrap().len(), 2);
        let v = serde_json::json!("AsK");
        assert!(parse_card_list(Some(&v)).is_err());
        assert!(parse_card_list(Some(&Value::Null)).unwrap().is_empty());
    }
}
