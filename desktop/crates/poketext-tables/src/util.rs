//! Small Python-compatibility helpers shared by the table managers and the match runner:
//! dynamic JSON coercion (`float()`, `int()`, `bool()`, `str()`), Python-style rounding and
//! `%g` formatting, card-list parsing and the showdown strength bucket.

use std::fmt::Write as _;

use poketext_core::cards::{card_from_str, Card};
use poketext_core::{PoketextError, Result};
use rand::seq::SliceRandom;
use rand::Rng;
use serde_json::{Map, Value};

use crate::fast_eval::fast_eval_hole_board;

/// Precomputed two-character card strings indexed by `Card` (0..52).
pub const CARD_STRS: [&str; 52] = [
    "2c", "2d", "2h", "2s", "3c", "3d", "3h", "3s", "4c", "4d", "4h", "4s", "5c", "5d", "5h",
    "5s", "6c", "6d", "6h", "6s", "7c", "7d", "7h", "7s", "8c", "8d", "8h", "8s", "9c", "9d",
    "9h", "9s", "Tc", "Td", "Th", "Ts", "Jc", "Jd", "Jh", "Js", "Qc", "Qd", "Qh", "Qs", "Kc",
    "Kd", "Kh", "Ks", "Ac", "Ad", "Ah", "As",
];

const POW10: [f64; 16] = [
    1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
];

/// Stack-allocated UTF-8 formatting buffer (zero heap allocation).
struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    #[inline]
    fn new() -> Self {
        Self { buf: [0u8; N], len: 0 }
    }
    #[inline]
    fn as_str(&self) -> &str {
        // SAFETY: only written via `fmt::Write::write_str` with valid UTF-8.
        unsafe { std::str::from_utf8_unchecked(&self.buf[..self.len]) }
    }
}

impl<const N: usize> std::fmt::Write for StackBuf<N> {
    #[inline]
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let bytes = s.as_bytes();
        if self.len + bytes.len() > N {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

#[cold]
fn py_round_exact_fallback(x: f64, n: i32) -> f64 {
    let mut sb = StackBuf::<64>::new();
    let out = if write!(sb, "{:.*}", n as usize, x).is_ok() {
        sb.as_str().parse::<f64>().unwrap_or(x)
    } else {
        format!("{:.*}", n as usize, x).parse::<f64>().unwrap_or(x)
    };
    if out == 0.0 {
        0.0 * x.signum()
    } else {
        out
    }
}

/// Python `round(x, n)` (round-half-even on the exact binary value).
#[inline]
pub fn py_round(x: f64, n: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    if x == 0.0 {
        return 0.0 * x.signum();
    }
    if n == 0 {
        let out = x.round_ties_even();
        return if out == 0.0 { 0.0 * x.signum() } else { out };
    }
    if (1..=15).contains(&n) {
        let scale = POW10[n as usize];
        let ax = x.abs();
        // Fast path: 10^n is exact in IEEE-754 f64; when `x * 10^n` is well away from any
        // half-integer boundary, `(x * scale).round_ties_even() / scale` is bit-identical to
        // decimal formatting + parsing.
        if ax < 1e14 / scale {
            let y = x * scale;
            let frac = y.abs().fract();
            let tol = y.abs() * (8.0 * f64::EPSILON) + 1e-11;
            if (frac - 0.5).abs() > tol {
                let out = y.round_ties_even() / scale;
                return if out == 0.0 { 0.0 * x.signum() } else { out };
            }
        }
        return py_round_exact_fallback(x, n);
    }
    if (0..=17).contains(&n) {
        return py_round_exact_fallback(x, n);
    }
    let p = 10f64.powi(n);
    let out = (x * p).round() / p;
    if out == 0.0 {
        0.0 * x.signum()
    } else {
        out
    }
}

/// JSON number (non-finite -> null).
#[inline]
pub fn jf(x: f64) -> Value {
    poketext_core::schema::json_f64(x)
}

/// JSON number rounded like Python `round(x, n)`.
#[inline]
pub fn jr(x: f64, n: i32) -> Value {
    jf(py_round(x, n))
}

/// Python truthiness of a JSON value.
#[inline]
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
#[inline]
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
            if let Ok(x) = t.parse::<f64>() {
                return Ok(x);
            }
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
        Value::String(s) => {
            let t = s.trim();
            if let Ok(i) = t.parse::<i64>() {
                return Ok(i);
            }
            t.replace('_', "")
                .parse::<i64>()
                .map_err(|_| PoketextError::invalid(format!("invalid literal for int() with base 10: '{s}'")))
        }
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

#[inline]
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
    // Fast path for exact common blind values.
    if prec == 2 {
        if x == 0.5 {
            return "0.5".into();
        }
        if x == 1.0 {
            return "1".into();
        }
        if x == 2.0 {
            return "2".into();
        }
    }
    // Exponent after rounding to `prec` significant digits.
    let mut sci_buf = StackBuf::<48>::new();
    let _ = write!(sci_buf, "{:.*e}", prec - 1, x);
    let sci = sci_buf.as_str();
    let (mant, exp) = sci.split_once('e').unwrap_or((sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if exp >= -4 && exp < prec as i32 {
        let decimals = (prec as i32 - 1 - exp).max(0) as usize;
        let mut s_buf = StackBuf::<48>::new();
        if write!(s_buf, "{:.*}", decimals, x).is_ok() {
            strip_zeros(s_buf.as_str())
        } else {
            strip_zeros(&format!("{:.*}", decimals, x))
        }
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
#[inline]
pub fn get_or<'a>(m: &'a Map<String, Value>, key: &str, default: &'a Value) -> &'a Value {
    m.get(key).unwrap_or(default)
}

/// `dict.get(key)` treating JSON null as missing.
#[inline]
pub fn get_nn<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    m.get(key).filter(|v| !v.is_null())
}

#[inline]
pub fn as_obj<'a>(v: &'a Value, what: &str) -> Result<&'a Map<String, Value>> {
    v.as_object().ok_or_else(|| PoketextError::invalid(format!("{what} must be a JSON object")))
}

/// Zero-allocation fast ASCII card parser, falling back to `poketext_core::cards::card_from_str`
/// on invalid input to preserve exact error messages.
#[inline]
pub fn fast_card_from_str(s: &str) -> Result<Card> {
    let b = s.trim().as_bytes();
    if b.len() == 2 {
        let rank = match b[0] {
            b'2' => 0,
            b'3' => 1,
            b'4' => 2,
            b'5' => 3,
            b'6' => 4,
            b'7' => 5,
            b'8' => 6,
            b'9' => 7,
            b'T' | b't' => 8,
            b'J' | b'j' => 9,
            b'Q' | b'q' => 10,
            b'K' | b'k' => 11,
            b'A' | b'a' => 12,
            _ => return card_from_str(s),
        };
        let suit = match b[1] {
            b'c' | b'C' => 0,
            b'd' | b'D' => 1,
            b'h' | b'H' => 2,
            b's' | b'S' => 3,
            _ => return card_from_str(s),
        };
        return Ok(rank * 4 + suit);
    }
    card_from_str(s)
}

/// Port of `_parse_card_list`: accepts None, a compact string ("AsKd", "As Kd", "As,Kd") or a list.
pub fn parse_card_list(cards: Option<&Value>) -> Result<Vec<Card>> {
    let Some(v) = cards else { return Ok(Vec::new()) };
    if !truthy(v) {
        return Ok(Vec::new());
    }
    match v {
        Value::String(s) => {
            if s.is_ascii() {
                let mut buf = [0u8; 32];
                let mut len = 0usize;
                let mut overflow = false;
                for &b in s.as_bytes() {
                    if b != b' ' && b != b',' && b != b'/' {
                        if len < buf.len() {
                            buf[len] = b;
                            len += 1;
                        } else {
                            overflow = true;
                            break;
                        }
                    }
                }
                if !overflow {
                    if len == 0 {
                        return Ok(Vec::new());
                    }
                    if !len.is_multiple_of(2) {
                        return Err(PoketextError::invalid(format!("Invalid card string: '{s}'")));
                    }
                    let mut out = Vec::with_capacity(len / 2);
                    for pair in buf[..len].as_chunks::<2>().0 {
                        let pair_str = unsafe { std::str::from_utf8_unchecked(pair) };
                        out.push(fast_card_from_str(pair_str)?);
                    }
                    return Ok(out);
                }
            }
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
                .map(|c| fast_card_from_str(&c.iter().collect::<String>()))
                .collect()
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => {
                        if !s.trim().is_empty() {
                            out.push(fast_card_from_str(s)?);
                        }
                    }
                    other => {
                        let s = py_str(other);
                        if !s.trim().is_empty() {
                            out.push(fast_card_from_str(&s)?);
                        }
                    }
                }
            }
            Ok(out)
        }
        other => Err(PoketextError::invalid(format!("Invalid card list: {other}"))),
    }
}

/// Showdown strength bucket used for opponent-model persistence (two pair or better = nuts).
pub fn strength_bucket(hole: (Card, Card), board: &[Card]) -> &'static str {
    if board.len() < 3 {
        return "medium_value";
    }
    let score = fast_eval_hole_board(hole, board);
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
#[inline]
pub fn choice<'a, R: Rng + ?Sized, T>(rng: &mut R, seq: &'a [T]) -> Result<&'a T> {
    seq.choose(rng)
        .ok_or_else(|| PoketextError::invalid("Cannot choose from an empty sequence"))
}

/// `uuid.uuid4().hex[:n]` equivalent (non-seeded, like Python's uuid).
pub fn short_hex(n: usize) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rng = rand::thread_rng();
    let mut out = String::with_capacity(n);
    let mut rem = n;
    while rem > 0 {
        let mut r: u64 = rng.gen();
        let take = rem.min(16);
        for _ in 0..take {
            out.push(HEX[(r & 0xF) as usize] as char);
            r >>= 4;
        }
        rem -= take;
    }
    out
}

#[inline]
pub fn card_static(c: Card) -> &'static str {
    CARD_STRS.get(c as usize).copied().unwrap_or("??")
}

#[inline]
pub fn cards_str(cards: &[Card]) -> Vec<String> {
    let mut out = Vec::with_capacity(cards.len());
    for &c in cards {
        out.push(card_static(c).to_owned());
    }
    out
}

#[inline]
pub fn card_str(c: Card) -> String {
    card_static(c).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_py_round(x: f64, n: i32) -> f64 {
        if !x.is_finite() {
            return x;
        }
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

        // Exhaustive bit-level parity check against format+parse reference.
        let special = [
            0.0, -0.0, 0.5, -0.5, 1.5, -1.5, 2.5, 2.675, -2.675, 1.005, 0.005, 0.015, 0.025,
            0.035, 0.125, 0.375, 99.995, 100.0, 123456.789012, 1e-12, 1e14, 1e16, f64::NAN,
            f64::INFINITY, f64::NEG_INFINITY,
        ];
        for &x in &special {
            for n in [0, 1, 2, 3, 4, 6, 8, 12, 16] {
                let got = py_round(x, n);
                let exp = reference_py_round(x, n);
                if x.is_nan() {
                    assert!(got.is_nan());
                } else {
                    assert_eq!(got.to_bits(), exp.to_bits(), "x={x} n={n}: got={got} exp={exp}");
                }
            }
        }
        // Check thousands of fractional values across n=0..=6
        for i in -5000..=5000 {
            for denom in [1.0, 2.0, 3.0, 7.0, 10.0, 100.0, 1000.0] {
                let x = i as f64 / denom;
                for n in [0, 2, 3, 4, 6] {
                    let got = py_round(x, n);
                    let exp = reference_py_round(x, n);
                    assert_eq!(got.to_bits(), exp.to_bits(), "x={x} n={n}: got={got} exp={exp}");
                }
            }
        }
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
        for c in 0..52u8 {
            assert_eq!(fast_card_from_str(card_static(c)).unwrap(), c);
        }
    }
}
