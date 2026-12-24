//! Allocation-free scanners for the lines PokerStars and GGPoker actually print.
//!
//! Contract: a scanner returns exactly the groups the corresponding regex in [`super::parser`]
//! would capture, or `None` when the text deviates from the canonical spelling in any way that
//! could matter (extra spaces, other casing, non-ASCII digits...). `None` never means "no match":
//! the caller then runs the regex. The exceptions, which are complete replacements of a pattern,
//! say so in their documentation.

/// Result of a scanner that can also prove the absence of a match.
pub(super) enum Scan<T> {
    Found(T),
    Absent,
    Unsure,
}

/// ASCII case-insensitive substring search. `needle` must be lowercase ASCII.
pub(super) fn contains_ignore_case(hay: &str, needle: &str) -> bool {
    let (lower, needle) = (needle.as_bytes()[0], needle.as_bytes());
    let hay = hay.as_bytes();
    memchr::memchr2_iter(lower, lower.to_ascii_uppercase(), hay)
        .any(|i| hay.get(i..i + needle.len()).is_some_and(|w| w.eq_ignore_ascii_case(needle)))
}

/// Split `s` after its leading ASCII digits (at least one; no other digit may follow).
fn digits(s: &str) -> Option<(&str, &str)> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    let ambiguous = s.as_bytes().get(n).is_some_and(|b| !b.is_ascii());
    (n > 0 && !ambiguous).then(|| s.split_at(n))
}

/// `(symbol, number, rest)` for `[$€£]?` immediately followed by `\d[\d.,]*`.
fn symbol_and_number(s: &str) -> Option<(&str, &str, &str)> {
    let skip = match s.as_bytes().first()? {
        b'$' => 1,
        b'0'..=b'9' => 0,
        _ if s.starts_with('€') || s.starts_with('£') => s.chars().next()?.len_utf8(),
        _ => return None,
    };
    let (symbol, number) = s.split_at(skip);
    if !number.as_bytes().first()?.is_ascii_digit() {
        return None;
    }
    let n = number.bytes().take_while(|b| b.is_ascii_digit() || matches!(b, b'.' | b',')).count();
    if number.as_bytes().get(n).is_some_and(|b| !b.is_ascii()) {
        return None;
    }
    let (number, rest) = number.split_at(n);
    Some((symbol, number, rest))
}

/// Leading amount (with its currency symbol) and the remaining text.
pub(super) fn amount(s: &str) -> Option<(&str, &str)> {
    let (_, _, rest) = symbol_and_number(s)?;
    Some((&s[..s.len() - rest.len()], rest))
}

// ------------------------------------------------------------------------- header

/// Byte offsets of the lines matched by `RE_HEADER_LINE_MULTI`.
pub(super) fn header_line_starts(text: &str) -> Option<Vec<usize>> {
    let bytes = text.as_bytes();
    let mut starts = Vec::new();
    for hit in memchr::memmem::find_iter(bytes, "Hand") {
        // The pattern needs `\s+Hand\s+#`.
        let (before, after) = (&text[..hit], &text[hit + 4..]);
        if !before.ends_with(char::is_whitespace) || !after.starts_with(char::is_whitespace) {
            continue;
        }
        if !after.trim_start().starts_with('#') {
            continue;
        }
        let id = after.strip_prefix(" #")?;
        let label_end = before.strip_suffix(' ')?;
        let line_start = memchr::memrchr(b'\n', label_end.as_bytes()).map_or(0, |i| i + 1);
        let label = label_end[line_start..].trim_start_matches([' ', '\t']);
        if label.is_empty() || label.ends_with(char::is_whitespace) {
            return None; // several blanks (or a line break) before "Hand"
        }
        let is_label = label.as_bytes()[0].is_ascii_alphabetic()
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'\'' | b' ' | b'.' | b'-'));
        if !is_label {
            continue;
        }
        let id_len = id.bytes().take_while(|&b| is_id_byte(b)).count();
        match id[id_len..].chars().next() {
            _ if id_len == 0 => continue,
            Some(':') => starts.push(line_start),
            Some(c) if c.is_whitespace() => return None,
            _ => continue,
        }
    }
    Some(starts)
}

fn is_id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

/// `RE_HEADER`: `(label, id, rest)`.
pub(super) fn header_line(line: &str) -> Option<(&str, &str, &str)> {
    let label = ["PokerStars", "Poker"].into_iter().find(|l| {
        line.strip_prefix(l).is_some_and(|r| r.starts_with(" Hand #"))
    })?;
    let tail = &line[label.len() + " Hand #".len()..];
    let n = tail.bytes().take_while(|&b| is_id_byte(b)).count();
    let rest = tail[n..].strip_prefix(':')?;
    (n > 0).then(|| (&line[..label.len()], &tail[..n], rest.trim_start()))
}

/// Header facts of a standard cash game: `Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/18 21:30:00 ...`.
pub(super) struct GameInfo<'a> {
    pub sb_symbol: &'a str,
    pub sb: &'a str,
    pub bb_symbol: &'a str,
    pub bb: &'a str,
    /// `"USD"`, `"EUR"`, `"GBP"` or empty.
    pub code: &'a str,
    pub started_at: String,
}

/// `RE_TOURNAMENT` (absent), `RE_GAME`, `RE_BLINDS`, `RE_CURRENCY_CODE`, `RE_HEADER_ANTE` (absent)
/// and `RE_DATE` of a header, all at once.
pub(super) fn game_info(rest: &str) -> Option<GameInfo<'_>> {
    let s = rest.strip_prefix("Hold'em No Limit (")?;
    let (sb_symbol, sb, s) = symbol_and_number(s)?;
    let (bb_symbol, bb, s) = symbol_and_number(s.strip_prefix('/')?)?;
    let (code, s) = match s.strip_prefix(' ') {
        Some(t) => (t.get(..3).filter(|c| matches!(*c, "USD" | "EUR" | "GBP"))?, &t[3..]),
        None => ("", s),
    };
    let when = s.strip_prefix(") - ")?;
    if !when.is_ascii() || contains_ignore_case(when, "tourn") || contains_ignore_case(when, "sit") {
        return None;
    }
    let field = |s: &str, sep: &[u8], width: usize| -> Option<usize> {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        (n == width && s.as_bytes().get(n).is_some_and(|b| sep.contains(b))).then_some(n + 1)
    };
    let mut at = field(when, b"/-", 4)?;
    at += field(&when[at..], b"/-", 2)?;
    at += field(&when[at..], b" ", 2)?;
    let clock = &when[at..];
    let hour_len = field(clock, b":", 2).or_else(|| field(clock, b":", 1))? - 1;
    let min_sec = &clock[hour_len + 1..];
    let sec = &min_sec[field(min_sec, b":", 2)?..];
    if sec.len() < 2 || !sec.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut started_at = String::with_capacity(19);
    started_at.push_str(&when[..4]);
    started_at.push('-');
    started_at.push_str(&when[5..7]);
    started_at.push('-');
    started_at.push_str(&when[8..10]);
    started_at.push(' ');
    if hour_len == 1 {
        started_at.push('0');
    }
    started_at.push_str(&clock[..hour_len]);
    started_at.push(':');
    started_at.push_str(&min_sec[..2]);
    started_at.push(':');
    started_at.push_str(&sec[..2]);
    Some(GameInfo { sb_symbol, sb, bb_symbol, bb, code, started_at })
}

// ------------------------------------------------------------------- setup lines

/// `(title, rest)` of `*** TITLE *** rest`. Complete replacement of
/// `^\*{3}\s*([^*]*?)\s*\*{3}(.*)$`: the first star after the opening three must close the title.
pub(super) fn marker(line: &str) -> Option<(&str, &str)> {
    let s = line.strip_prefix("***")?;
    let end = s.find('*')?;
    Some((s[..end].trim(), s[end..].strip_prefix("***")?))
}

/// `(name, rest)` of a `Table '...'` line. Complete replacement of `^Table '(.*)'(.*)$`.
pub(super) fn table(line: &str) -> Option<(&str, &str)> {
    line.strip_prefix("Table '")?.rsplit_once('\'')
}

/// `(max seats, button seat)` digits of ` 6-max Seat #3 is the button`.
pub(super) fn table_info(rest: &str) -> Option<(&str, &str)> {
    let (max, s) = digits(rest.strip_prefix(' ')?)?;
    let s = s.strip_prefix("-max ")?;
    let s = s.strip_prefix("(Play Money) ").unwrap_or(s);
    let (button, s) = digits(s.strip_prefix("Seat #")?)?;
    s.starts_with(" is the button").then_some((max, button))
}

/// `RE_SEAT_IN_CHIPS`: `(seat number, name, stack, tail)`.
pub(super) fn seat(line: &str) -> Option<(&str, &str, &str, &str)> {
    let (no, s) = digits(line.strip_prefix("Seat ")?)?;
    let s = s.strip_prefix(": ")?;
    // The name is greedy, so the last "(<amount> in chips" of the line counts.
    let mut end = s.len();
    loop {
        let open = s[..end].rfind('(')?;
        let inner = &s[open + 1..];
        if let Some((stack, after)) = amount(inner) {
            let after = after.strip_prefix(" in chips")?;
            let name = s[..open].strip_suffix(' ')?;
            let close = after.find(')')?;
            return (!name.trim().is_empty()).then(|| (no, name, stack, &after[close + 1..]));
        }
        // Text such as "(button)" cannot hold a stack; anything else is left to the regex.
        if !inner.as_bytes().first()?.is_ascii_alphabetic() {
            return None;
        }
        end = open;
    }
}

/// `RE_DEALT`: `(name, cards)`.
pub(super) fn dealt(line: &str) -> Option<(&str, &str)> {
    let s = line.strip_prefix("Dealt to ")?.strip_suffix(']')?;
    let (name, cards) = s.split_once('[')?;
    let name = name.trim();
    (!name.is_empty() && !cards.contains(['[', ']']) && !name.contains(']')).then_some((name, cards))
}

// ----------------------------------------------------------------- betting lines

const VERBS: [&str; 9] =
    ["folds", "checks", "calls", "bets", "raises", "posts", "straddles", "shows", "mucks"];

/// Lowercase spelling of a verb captured by the action regexes. Those also accept U+017F for `s`
/// and U+212A for `k`; such a line has no known action and is ignored just like "mucks".
pub(super) fn verb(raw: &str) -> &'static str {
    VERBS.into_iter().find(|v| v.eq_ignore_ascii_case(raw)).unwrap_or("mucks")
}

/// `RE_ACTION`: `(name, verb, rest)`, name and rest trimmed.
pub(super) fn action(line: &str) -> Scan<(&str, &'static str, &str)> {
    for colon in memchr::memchr_iter(b':', line.as_bytes()) {
        let (name, after) = (&line[..colon], &line[colon + 1..]);
        let word = after.trim_start();
        if name.is_empty() || word.len() == after.len() {
            continue;
        }
        let n = word.bytes().take_while(u8::is_ascii_alphabetic).count();
        let next = word.as_bytes().get(n);
        if next.is_some_and(|b| !b.is_ascii()) {
            return Scan::Unsure;
        }
        if next.is_some_and(|&b| b.is_ascii_digit() || b == b'_') {
            continue;
        }
        if let Some(verb) = VERBS.into_iter().find(|v| v.eq_ignore_ascii_case(&word[..n])) {
            return Scan::Found((name.trim(), verb, word[n..].trim()));
        }
    }
    Scan::Absent
}

/// `RE_RAISE`: the `to` amount of `$2 to $3`.
pub(super) fn raise_to(rest: &str) -> Option<&str> {
    let (_, s) = amount(rest)?;
    Some(amount(s.strip_prefix(" to ")?)?.0)
}

/// `(kind, amount)` of the text after `posts` for plain blinds, antes and straddles.
pub(super) fn post(rest: &str) -> Option<(&'static str, &str)> {
    let s = rest.strip_prefix("the ").unwrap_or(rest);
    let (kind, s) = [
        ("small blind ", "sb"),
        ("big blind ", "bb"),
        ("ante ", "ante"),
        ("straddle ", "straddle"),
    ]
    .into_iter()
    .find_map(|(prefix, kind)| Some((kind, s.strip_prefix(prefix)?)))?;
    Some((kind, amount(s)?.0))
}

/// `RE_UNCALLED`: `(amount, name)`.
pub(super) fn uncalled(line: &str) -> Option<(&str, &str)> {
    let (a, s) = amount(line.strip_prefix("Uncalled bet (")?)?;
    let name = s.strip_prefix(") returned to ")?.trim();
    (!name.is_empty()).then_some((a, name))
}

/// `RE_COLLECTED`: `(name, amount)`.
pub(super) fn collected(line: &str) -> Option<(&str, &str)> {
    let at = line.find(" collected ")?;
    let name = line[..at].trim_end();
    let (a, s) = amount(&line[at + " collected ".len()..])?;
    let s = s.strip_prefix(" from")?;
    let boundary = s.is_empty() || s.starts_with(' ');
    (boundary && !name.is_empty() && !contains_ignore_case(name, "collected")).then_some((name, a))
}

// ------------------------------------------------------------ showdown and summary

/// Complete replacement of `SHOW\s?DOWN` (on an uppercased title).
pub(super) fn is_showdown_title(title: &str) -> bool {
    title.match_indices("SHOW").any(|(i, m)| {
        let after = &title[i + m.len()..];
        after.strip_prefix(char::is_whitespace).unwrap_or(after).starts_with("DOWN")
    })
}

/// `(ordinal, street)`; complete replacement of
/// `^(?:(FIRST|SECOND|THIRD)\s+)?(FLOP|TURN|RIVER|BOARD)$`.
pub(super) fn street_title(title: &str) -> Option<(Option<&str>, &str)> {
    let (ordinal, street) = match title.split_once(char::is_whitespace) {
        Some((first, rest)) => (Some(first), rest.trim_start()),
        None => (None, title),
    };
    let ok = matches!(street, "FLOP" | "TURN" | "RIVER" | "BOARD")
        && matches!(ordinal, None | Some("FIRST" | "SECOND" | "THIRD"));
    ok.then_some((ordinal, street))
}

/// Complete replacement of all matches of `\[([^\]]*)\]`.
pub(super) fn bracket_groups(mut s: &str) -> Vec<&str> {
    let mut out = Vec::with_capacity(2);
    while let Some((_, after)) = s.split_once('[') {
        let Some((group, rest)) = after.split_once(']') else { break };
        out.push(group);
        s = rest;
    }
    out
}

/// Complete replacement of `^\[([^\]]+)\]`.
pub(super) fn shown_cards(rest: &str) -> Option<&str> {
    let (cards, _) = rest.strip_prefix('[')?.split_once(']')?;
    (!cards.is_empty()).then_some(cards)
}

/// `RE_TOTAL_POT` at the start of the line.
pub(super) fn total_pot(line: &str) -> Option<&str> {
    Some(amount(line.strip_prefix("Total pot ")?)?.0)
}

/// `RE_RAKE` for `... | Rake $4`.
pub(super) fn rake(line: &str) -> Option<&str> {
    let at = line.find("| Rake ")?;
    let (a, _) = amount(&line[at + "| Rake ".len()..])?;
    (!contains_ignore_case(&line[..at], "ra")).then_some(a)
}

/// `RE_SUMMARY_BOARD` without ordinal.
pub(super) fn summary_board(line: &str) -> Option<&str> {
    Some(line.strip_prefix("Board [")?.split_once(']')?.0)
}

/// `RE_SUMMARY_SHOWED`: `(name, cards)`.
pub(super) fn showed(line: &str) -> Option<(&str, &str)> {
    let (_, s) = digits(line.strip_prefix("Seat ")?)?;
    let s = s.strip_prefix(": ")?;
    let (who, after) = s.split_once(" showed [")?;
    let (cards, _) = after.split_once(']')?;
    if cards.is_empty() || contains_ignore_case(who, "howed") {
        return None;
    }
    let mut name = who.trim();
    while let Some(shorter) = ["(button)", "(small blind)", "(big blind)"]
        .into_iter()
        .find_map(|role| name.strip_suffix(role)?.strip_suffix(' '))
    {
        name = shorter.trim_end();
    }
    // An unusual role spelling is left to the regex.
    (!name.is_empty() && !name.ends_with(')')).then_some((name, cards))
}
