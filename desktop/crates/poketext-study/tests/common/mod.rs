//! Hand-history fixtures shared by the parser and importer tests (ported from test_hand_history_parser.py).
#![allow(dead_code)]

pub const PS_SHOWDOWN: &str = "PokerStars Hand #254123456789:  Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/18 21:30:00 CET [2026/12/18 15:30:00 ET]
Table 'Aldebaran III' 6-max Seat #3 is the button
Seat 1: Alice ($100 in chips)
Seat 2: Bob ($98.50 in chips)
Seat 3: Hero ($120 in chips)
Seat 4: Dave ($1,234.50 in chips)
Seat 5: Eve ($80 in chips)
Seat 6: Frank ($100 in chips)
Dave: posts small blind $0.50
Eve: posts big blind $1
*** HOLE CARDS ***
Dealt to Hero [Ah Kd]
Frank: folds
Alice: raises $2 to $3
Bob: folds
Hero: calls $3
Dave: raises $12 to $15
Eve: folds
Alice: raises $25 to $40
Hero: calls $37
Dave: folds
*** FLOP *** [Ks 7d 2c]
Alice: checks
Hero: bets $30
Alice: calls $30
*** TURN *** [Ks 7d 2c] [Jh]
Alice: checks
Hero: bets $20
Alice: calls $20
*** RIVER *** [Ks 7d 2c Jh] [3s]
Alice: checks
Hero: bets $30
Alice: calls $10 and is all-in
Uncalled bet ($20) returned to Hero
*** SHOW DOWN ***
Alice: shows [Qs Qd] (a pair of Queens)
Hero: shows [Ah Kd] (a pair of Kings)
Hero collected $212 from pot
*** SUMMARY ***
Total pot $216 | Rake $4
Board [Ks 7d 2c Jh 3s]
Seat 1: Alice showed [Qs Qd] and lost with a pair of Queens
Seat 2: Bob folded before Flop (didn't bet)
Seat 3: Hero (button) showed [Ah Kd] and won ($212) with a pair of Kings
Seat 4: Dave (small blind) folded before Flop
Seat 5: Eve (big blind) folded before Flop
Seat 6: Frank folded before Flop (didn't bet)";

pub const GG_ANTE_STRADDLE: &str = "Poker Hand #RC1234567890: Hold'em No Limit ($0.01/$0.02) - 2026/12/18 21:30:00
Table 'RushAndCash12345' 6-max Seat #1 is the button
Seat 1: 1a2b3c4d ($2 in chips)
Seat 2: 5e6f7a8b ($2.50 in chips)
Seat 3: Hero ($5 in chips)
Seat 4: 9c0d1e2f ($1.80 in chips)
Seat 5: 3a4b5c6d ($2 in chips)
1a2b3c4d: posts the ante $0.01
5e6f7a8b: posts the ante $0.01
Hero: posts the ante $0.01
9c0d1e2f: posts the ante $0.01
3a4b5c6d: posts the ante $0.01
5e6f7a8b: posts small blind $0.01
Hero: posts big blind $0.02
9c0d1e2f: posts straddle $0.04
*** HOLE CARDS ***
Dealt to 1a2b3c4d 
Dealt to 5e6f7a8b 
Dealt to Hero [Ah Kd]
Dealt to 9c0d1e2f 
Dealt to 3a4b5c6d 
3a4b5c6d: folds
1a2b3c4d: calls $0.04
5e6f7a8b: folds
Hero: raises $0.08 to $0.12
9c0d1e2f: calls $0.08
1a2b3c4d: calls $0.08
*** FLOP *** [Kc 8h 3d]
Hero: bets $0.20
9c0d1e2f: folds
1a2b3c4d: folds
Uncalled bet ($0.20) returned to Hero
Hero collected $0.40 from pot
*** SUMMARY ***
Total pot $0.42 | Rake $0.02 | Jackpot $0 | Bingo $0 | Fortune $0 | Tax $0
Board [Kc 8h 3d]
Seat 1: 1a2b3c4d (button) folded on the Flop
Seat 2: 5e6f7a8b (small blind) folded before Flop
Seat 3: Hero (big blind) collected ($0.40)
Seat 4: 9c0d1e2f folded on the Flop
Seat 5: 3a4b5c6d folded before Flop (didn't bet)";

pub const GG_SHOWDOWN: &str = "Poker Hand #RC2234567891: Hold'em No Limit ($0.05/$0.10) - 2026/12/18 22:05:10
Table 'RushAndCash777' 6-max Seat #2 is the button
Seat 1: Hero ($10 in chips)
Seat 2: a1b2c3d4 ($12.35 in chips)
Seat 3: e5f6a7b8 ($9 in chips)
e5f6a7b8: posts small blind $0.05
Hero: posts big blind $0.10
*** HOLE CARDS ***
Dealt to Hero [Qh Qc]
Dealt to a1b2c3d4 
Dealt to e5f6a7b8 
a1b2c3d4: raises $0.20 to $0.30
e5f6a7b8: folds
Hero: raises $0.90 to $1.20
a1b2c3d4: calls $0.90
*** FLOP *** [Qd 7s 2h]
Hero: bets $1.50
a1b2c3d4: raises $4 to $5.50
Hero: raises $3.30 to $8.80 and is all-in
a1b2c3d4: calls $3.30
*** TURN *** [Qd 7s 2h] [3c]
*** RIVER *** [Qd 7s 2h 3c] [9s]
*** SHOWDOWN ***
Hero: shows [Qh Qc] (three of a kind, Queens)
a1b2c3d4: shows [Kh Kd] (a pair of Kings)
Hero collected $19.10 from pot
*** SUMMARY ***
Total pot $20.05 | Rake $0.95 | Jackpot $0 | Bingo $0 | Fortune $0 | Tax $0
Board [Qd 7s 2h 3c 9s]
Seat 1: Hero (big blind) showed [Qh Qc] and won ($19.10) with three of a kind, Queens";

pub const PS_SIDE_POT: &str = "PokerStars Hand #254999000111:  Hold'em No Limit (€0.25/€0.50 EUR) - 2026/12/19 20:15:42 CET [2026/12/19 14:15:42 ET]
Table 'Procyon' 6-max Seat #2 is the button
Seat 1: Hero (€25 in chips)
Seat 2: Ann (€10 in chips)
Seat 4: Bob (€50 in chips)
Seat 6: Cat (€40 in chips)
Bob: posts small blind €0.25
Cat: posts big blind €0.50
*** HOLE CARDS ***
Dealt to Hero [Ah Ad]
Hero: raises €1.50 to €2
Ann: calls €2
Bob: folds
Cat: calls €1.50
*** FLOP *** [9c 9d 4h]
Cat: checks
Hero: bets €5
Ann: raises €3 to €8 and is all-in
Cat: calls €8
Hero: calls €3
*** TURN *** [9c 9d 4h] [Qs]
Cat: checks
Hero: bets €15 and is all-in
Cat: calls €15
*** RIVER *** [9c 9d 4h Qs] [2h]
*** SHOW DOWN ***
Cat: shows [Ks Kd] (two pair, Kings and Nines)
Hero: shows [Ah Ad] (two pair, Aces and Nines)
Ann: shows [9h 9s] (four of a kind, Nines)
Ann collected €29.25 from main pot
Hero collected €29 from side pot
*** SUMMARY ***
Total pot €60.25 Main pot €30.25. Side pot €30. | Rake €2
Board [9c 9d 4h Qs 2h]
Seat 1: Hero showed [Ah Ad] and won (€29)
Seat 2: Ann (button) showed [9h 9s] and won (€29.25)
Seat 4: Bob (small blind) folded before Flop
Seat 6: Cat (big blind) showed [Ks Kd] and lost";

pub const PS_SITTING_OUT: &str = "PokerStars Hand #254333000777:  Hold'em No Limit (10/20) - 2026/12/18 23:10:05 ET
Table 'Castor' 6-max (Play Money) Seat #1 is the button
Seat 1: Hero (2000 in chips)
Seat 2: Ann (1500 in chips)
Seat 3: Gina (3,000 in chips) is sitting out
Seat 5: Bob (1800 in chips) out of hand (moved from another table into small blind)
Hero: posts small blind 10
Ann: posts big blind 20
*** HOLE CARDS ***
Dealt to Hero [Ah Td]
Hero: raises 20 to 40
Ann: folds
Uncalled bet (20) returned to Hero
Hero collected 40 from pot
Hero: doesn't show hand
*** SUMMARY ***
Total pot 40 | Rake 0
Seat 1: Hero (button) (small blind) collected (40)
Seat 2: Ann (big blind) folded before Flop
Seat 3: Gina is sitting out
Seat 5: Bob is sitting out";

pub const PS_DEAD_BLIND: &str = "PokerStars Hand #254444000555:  Hold'em No Limit ($1/$2 USD) - 2026/12/19 09:45:00 ET
Table 'Vega' 6-max Seat #1 is the button
Seat 1: Dan ($200 in chips)
Seat 2: Ann ($200 in chips)
Seat 3: Bob ($200 in chips)
Seat 4: Newbie ($200 in chips)
Seat 5: Hero ($200 in chips)
Ann: posts small blind $1
Bob: posts big blind $2
Newbie: posts small & big blinds $3
*** HOLE CARDS ***
Dealt to Hero [7c 2d]
Newbie: raises $4 to $6
Hero: folds
Dan: folds
Ann: folds
Bob: folds
Uncalled bet ($4) returned to Newbie
Newbie collected $6 from pot
*** SUMMARY ***
Total pot $6 | Rake $0
Seat 4: Newbie collected ($6)";

pub const PS_RUN_IT_TWICE: &str = "PokerStars Hand #254555000123:  Hold'em No Limit ($1/$2 USD) - 2026/12/20 10:00:00 ET
Table 'Rhea' 6-max Seat #1 is the button
Seat 1: Hero ($100 in chips)
Seat 2: Vil ($100 in chips)
Hero: posts small blind $1
Vil: posts big blind $2
*** HOLE CARDS ***
Dealt to Hero [Ah Ad]
Hero: raises $98 to $100 and is all-in
Vil: calls $98 and is all-in
*** FIRST FLOP *** [Ks 7d 2c]
*** FIRST TURN *** [Ks 7d 2c] [Jh]
*** FIRST RIVER *** [Ks 7d 2c Jh] [3s]
*** SECOND FLOP *** [9s 9d 4c]
*** SECOND TURN *** [9s 9d 4c] [Qh]
*** SECOND RIVER *** [9s 9d 4c Qh] [As]
*** SHOW DOWN ***
Hero: shows [Ah Ad] (a pair of Aces)
Vil: shows [Kh Kd] (three of a kind, Kings)
Vil collected $98 from pot
Hero collected $98 from pot
*** SUMMARY ***
Total pot $200 | Rake $4
Board [Ks 7d 2c Jh 3s]
Seat 1: Hero (button) (small blind) showed [Ah Ad]
Seat 2: Vil (big blind) showed [Kh Kd]";

pub const PS_TOURNAMENT: &str = "PokerStars Hand #254777000999: Tournament #3000111222, $1.00+$0.10 USD Hold'em No Limit - Level I (10/20) - 2026/12/18 22:00:00 ET
Table '3000111222 1' 9-max Seat #1 is the button
Seat 1: Hero (1500 in chips)
Seat 2: Vil (1500 in chips)
Hero: posts small blind 10
Vil: posts big blind 20
*** HOLE CARDS ***
Dealt to Hero [Ah Kd]
Hero: folds
Vil collected 30 from pot";

pub const PS_OMAHA: &str = "PokerStars Hand #254888000222:  Omaha Pot Limit ($0.50/$1.00 USD) - 2026/12/18 22:30:00 ET
Table 'Lyra' 6-max Seat #1 is the button
Seat 1: Hero ($100 in chips)
Seat 2: Vil ($100 in chips)
Hero: posts small blind $0.50
Vil: posts big blind $1
*** HOLE CARDS ***
Dealt to Hero [Ah Kd Qs Jc]
Hero: folds
Vil collected $1 from pot";

// ------------------------------------------------------------------ service test harness

use std::sync::Arc;

use poketext_core::schema::{ActionType, DecisionResponse, GameState};
use poketext_core::{Decider, Result as CoreResult};
use poketext_storage::db::PoketextDb;
use poketext_study::study::service::StudyService;
use serde_json::Map;

/// Deterministic stand-in for the RTA: always recommends check/call and publishes a fixed
/// mixed strategy using the same key families as the real engine (`bet_33p`, `raise_60p`, ...).
type Table = Vec<(&'static str, f64)>;

pub struct StubDecider;

pub const STUB_TIER: &str = "stub";

impl Decider for StubDecider {
    fn decide(&self, state: &GameState) -> CoreResult<DecisionResponse> {
        let can_check = state.legal_actions.iter().any(|l| l.action == ActionType::Check);
        let (action, strategy, evs): (ActionType, Table, Table) = if can_check {
            (
                ActionType::Check,
                vec![("check", 0.6), ("bet_33p", 0.3), ("bet_75p", 0.1)],
                vec![("check", 1.0), ("bet_33p", 1.4), ("bet_75p", 0.8)],
            )
        } else {
            (
                ActionType::Call,
                vec![("fold", 0.1), ("call", 0.6), ("raise_60p", 0.3)],
                vec![("fold", 0.0), ("call", 1.0), ("raise_60p", 1.2)],
            )
        };
        let own = |v: Vec<(&str, f64)>| v.into_iter().map(|(k, x)| (k.to_string(), x)).collect();
        Ok(DecisionResponse {
            hand_id: state.hand_id.clone(),
            recommended_action: action,
            amount: 0.0,
            strategy: own(strategy),
            action_evs: own(evs),
            engine_tier: STUB_TIER.into(),
            exploitability_pct_pot: None,
            iterations: 0,
            latency_ms: 0.0,
            metadata: Map::new(),
        })
    }
}

pub struct Env {
    pub _tmp: tempfile::TempDir,
    pub db: Arc<PoketextDb>,
    pub svc: StudyService,
}

impl Env {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(PoketextDb::open(tmp.path().join("study.db")).unwrap());
        let svc = StudyService::with_decider(Arc::new(StubDecider), None, None, Some(db.clone()));
        Self { _tmp: tmp, db, svc }
    }
}
