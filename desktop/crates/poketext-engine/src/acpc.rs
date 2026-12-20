//! ACPC HUNL MATCHSTATE parsing and response formatting.
use poketext_core::cards::card_from_str;
use poketext_core::schema::{
    round6, ActionEvent, ActionType, DecisionResponse, GameState, LegalAction, SeatState, Street,
};

fn split_cards(s: &str) -> anyhow::Result<Vec<String>> {
    if s.is_empty() {
        return Ok(Vec::new());
    }
    if !s.len().is_multiple_of(2) {
        anyhow::bail!("Invalid card string length: {s:?}")
    }
    Ok((0..s.len())
        .step_by(2)
        .map(|i| s[i..i + 2].to_string())
        .collect())
}
fn tokens(s: &str) -> anyhow::Result<Vec<String>> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        match b[i] as char {
            'f' | 'c' => {
                out.push((b[i] as char).to_string());
                i += 1
            }
            'r' => {
                let start = i;
                i += 1;
                while i < b.len() && (b[i] as char).is_ascii_digit() {
                    i += 1
                }
                if i == start + 1 {
                    anyhow::bail!("Invalid betting token in {s:?}")
                }
                out.push(s[start..i].to_string())
            }
            _ => anyhow::bail!("Invalid betting token in {s:?}"),
        }
    }
    Ok(out)
}
pub fn parse_acpc_matchstate(
    line: &str,
    small_blind: f64,
    big_blind: f64,
    starting_stack: f64,
    time_budget_ms: i64,
) -> anyhow::Result<GameState> {
    let text = line.trim();
    let p: Vec<_> = text.split(':').collect();
    if p.len() != 5 || p[0] != "MATCHSTATE" {
        anyhow::bail!("Malformed MATCHSTATE line: {line:?}")
    }
    let hero: i64 = p[1].parse()?;
    if hero != 0 && hero != 1 {
        anyhow::bail!("HUNL ACPC position must be 0 or 1, got {hero}")
    }
    let streets: Vec<_> = p[4].split('/').collect();
    let private: Vec<_> = streets[0].split('|').collect();
    if private.len() != 2 {
        anyhow::bail!("Expected two players separated by '|': {:?}", streets[0])
    }
    let hc = split_cards(private[hero as usize])?;
    if hc.len() != 2 {
        anyhow::bail!("Hero seat {hero} hole cards missing or invalid: {:?}", p[4])
    }
    for c in &hc {
        card_from_str(c)?;
    }
    let mut board = Vec::new();
    for segment in streets.iter().skip(1) {
        board.extend(split_cards(segment)?)
    }
    let street = match board.len() {
        0 => Street::Preflop,
        3 => Street::Flop,
        4 => Street::Turn,
        5 => Street::River,
        n => anyhow::bail!("Unexpected board length {n} in {:?}", p[4]),
    };
    let mut total = [big_blind, small_blind];
    let mut committed = [big_blind, small_blind];
    let mut in_hand = [true, true];
    let mut acts = Vec::new();
    let bstr = p[3];
    let betting: Vec<_> = if bstr.is_empty() {
        vec![""]
    } else {
        bstr.split('/').collect()
    };
    if betting.len() > 4 {
        anyhow::bail!("Too many streets in betting string: {bstr:?}")
    }
    let mut last_raise = big_blind;
    for (si, part) in betting.iter().enumerate() {
        let st = [Street::Preflop, Street::Flop, Street::Turn, Street::River][si];
        if si > 0 {
            committed = [0.0, 0.0];
            last_raise = big_blind
        }
        let mut actor = if si == 0 { 1 } else { 0 };
        for tok in tokens(part)? {
            let opp = 1 - actor;
            if tok == "f" {
                in_hand[actor] = false;
                acts.push(ActionEvent {
                    street: st,
                    seat: actor as i64,
                    action: ActionType::Fold,
                    amount: 0.0,
                })
            } else if tok == "c" {
                let to = (total[opp] - total[actor]).max(0.0);
                if to == 0.0 {
                    acts.push(ActionEvent {
                        street: st,
                        seat: actor as i64,
                        action: ActionType::Check,
                        amount: 0.0,
                    })
                } else {
                    let amt = to.min(starting_stack - total[actor]);
                    total[actor] += amt;
                    committed[actor] += amt;
                    acts.push(ActionEvent {
                        street: st,
                        seat: actor as i64,
                        action: ActionType::Call,
                        amount: committed[actor],
                    })
                }
            } else {
                let target: f64 = tok[1..].parse::<u64>()? as f64;
                if target < total[actor] {
                    anyhow::bail!("Raise target {target} < committed {}", total[actor])
                }
                let prev = total[0].max(total[1]);
                let delta = target - total[actor];
                let inc = (target - prev).max(0.0);
                if inc > 0.0 {
                    last_raise = last_raise.max(inc)
                }
                total[actor] = target;
                committed[actor] += delta;
                let allin = target >= starting_stack;
                let ty = if allin {
                    ActionType::AllIn
                } else if (prev - (target - delta)).abs() < 1e-12 && committed[opp] == 0.0 {
                    ActionType::Bet
                } else {
                    ActionType::Raise
                };
                acts.push(ActionEvent {
                    street: st,
                    seat: actor as i64,
                    action: ty,
                    amount: committed[actor],
                })
            }
            actor = opp
        }
    }
    let seats = vec![
        SeatState {
            seat: 0,
            player_id: "acpc_p0".into(),
            stack: round6((starting_stack - total[0]).max(0.0)),
            committed_street: round6(committed[0]),
            committed_total: round6(total[0]),
            in_hand: in_hand[0],
            all_in: total[0] >= starting_stack,
        },
        SeatState {
            seat: 1,
            player_id: "acpc_p1".into(),
            stack: round6((starting_stack - total[1]).max(0.0)),
            committed_street: round6(committed[1]),
            committed_total: round6(total[1]),
            in_hand: in_hand[1],
            all_in: total[1] >= starting_stack,
        },
    ];
    let mut legal = Vec::new();
    if in_hand[0] && in_hand[1] && !seats.iter().all(|s| s.all_in) {
        let opp = 1 - hero as usize;
        let call = (seats[opp].committed_street - seats[hero as usize].committed_street).max(0.0);
        let hs = seats[hero as usize].stack;
        let max = seats[hero as usize].committed_street + hs;
        if call > 0.0 {
            legal.push(LegalAction::new(ActionType::Fold, 0.0, 0.0));
            let ct = seats[hero as usize].committed_street + call.min(hs);
            legal.push(LegalAction::new(ActionType::Call, ct, ct));
            if hs > call {
                let min = max.min(seats[opp].committed_street + big_blind.max(last_raise));
                legal.push(LegalAction::new(ActionType::Raise, min, max))
            }
        } else {
            legal.push(LegalAction::new(ActionType::Check, 0.0, 0.0));
            if hs > 0.0 {
                legal.push(LegalAction::new(ActionType::Bet, max.min(big_blind), max))
            }
        }
    }
    let mut s = GameState::new(
        format!("acpc_{}", p[2]),
        street,
        hero,
        1,
        [hc[0].clone(), hc[1].clone()],
        board,
        seats,
    );
    s.actions = acts;
    s.legal_actions = legal;
    s.small_blind = small_blind;
    s.big_blind = big_blind;
    s.time_budget_ms = time_budget_ms;
    s.validate()?;
    Ok(s)
}

pub fn parse_acpc_matchstate_default(line: &str) -> anyhow::Result<GameState> {
    parse_acpc_matchstate(line, 50.0, 100.0, 20_000.0, 5_000)
}
pub fn format_acpc_response(line: &str, state: &GameState, d: &DecisionResponse) -> String {
    let token = match d.recommended_action {
        ActionType::Fold => "f".to_string(),
        ActionType::Check | ActionType::Call => "c".into(),
        _ => {
            let h = state.hero();
            let prev = h.committed_total - h.committed_street;
            let target = (prev + d.amount).round() as i64;
            let max = (h.committed_total + h.stack).round() as i64;
            format!("r{}", target.max(h.committed_total.round() as i64).min(max))
        }
    };
    format!("{}:{token}", line.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matchstate() {
        let s = parse_acpc_matchstate("MATCHSTATE:1:7::|AsKd", 50.0, 100.0, 20000.0, 5000).unwrap();
        assert_eq!(s.street, Street::Preflop);
        assert_eq!(s.hero_seat, 1);
        assert_eq!(s.pot(), 150.0);
        assert_eq!(s.to_call(), 50.0);
        assert_eq!(s.hole_cards, ["As", "Kd"]);
        let r = parse_acpc_matchstate(
            "MATCHSTATE:0:12:r300c/cc/cc/:QhQd|/AsKd7c/2s/9h",
            50.0,
            100.0,
            20000.0,
            5000,
        )
        .unwrap();
        assert_eq!(r.street, Street::River);
        assert_eq!(r.pot(), 600.0);
        assert_eq!(r.to_call(), 0.0);
        assert_eq!(r.board, ["As", "Kd", "7c", "2s", "9h"]);
    }
}
