# Quality campaign: large-scale hand testing against poker fundamentals

Goal: run as many hands as practical through the Rust engine and tables, check the results against
poker fundamentals and game-theory invariants, and fix what fails. Every claim in a report must come
from a run whose command and seed are recorded in `desktop/reports/`.

Read `desktop/PORTING.md` first (toolchain, GNU Rust, own CARGO_TARGET_DIR, no git commits,
don't edit `src/` or `tests/`).

## Tracks (in parallel, each owns its files)

### A — Rules engine invariants (owner edits `crates/poketext-tables`)
Fuzz millions of random hands/actions through `CustomTableManager` (2–9 players, uneven stacks,
antes, straddles, rake with cap and no-flop-no-drop, all-ins, sit-outs, undo) and the HU match runner:
- chip conservation every hand: sum(stacks) + pot + rake is constant; no negative stacks;
- side pots: every player wins at most what they were eligible for; split pots and odd chips correct;
- legal actions: min-raise rules (incl. incomplete all-in raises not reopening action), bet caps = stack;
- showdown: winner matches `evaluate_hand`; folded players never win;
- rake: never above cap, zero when no flop under no-flop-no-drop;
- undo restores the exact previous state.
Turn invariants into property tests (fixed seeds) + a long-run fuzz binary in `poketext-bench`.

### B — Strategy fundamentals (owner edits `crates/poketext-engine`)
Audit solver/router outputs against fundamentals, with tests:
- river: nuts never fold; pure air never calls; defense vs a bet of size b into pot p is close to
  MDF = p/(p+b) in balanced toy spots; bluff:value ratio for a polar bettor ≈ b/(p+2b) in toy games
  with known closed-form solutions (e.g. [0,1] / clairvoyance games); exploitability decreases
  with iterations and ends below the configured target;
- rake: higher rake → fewer marginal calls/opens, never more;
- preflop: opening frequency increases UTG→BTN; tighter with more players behind; 3-bet ranges
  contain the premiums; short stacks push/fold sanity; RNR with p=0 equals GTO;
- router: recommended amounts are always legal; sizes map to legal ranges; no NaN/inf anywhere.
Fix real bugs found; document any behaviour that is a deliberate approximation.

### C — Benchmark campaign (owner edits only `crates/poketext-bench` and `desktop/reports/`)
A release-mode binary that runs duplicate HU matches (with AIVAT) of the GTO router and the
adaptive-RNR router against all 6 baselines plus self-play, using rayon to parallelise seeds, as
many hands as fit in the time budget (target ≥ 20k hands per opponent). Output JSON + a Markdown
report with bb/100, 95% CIs (raw / duplicate / AIVAT), variance reduction, decision latency
p50/p95, RNR activations. Self-play must be ≈ 0 within CI (sanity). Flag every result that
contradicts expectations (e.g. losing to CallingStation) for tracks A/B.
