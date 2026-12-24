# Track H — Rake-Aware Opponent Modeler & RNR Calibration (`crates/poketext-storage`)

## 1. Executive Summary

In the 336,000-hand **5% rake / 2bb cap** HU benchmark (`track_c_benchmarks_rake5.md`), the balanced GTO engine tightened for the rake as it should. `OpponentModeler` still compared it against the 0%-rake `ARCHETYPES_HU["GTO_Reg"]`, so `self_play / rnr` fired RNR on **13.2%** of decisions (`6,571 / 49,830`). Re-running those exact matches showed that **6,488 of the 6,571 false activations (98.7%) were on `preflop_vs_open`**: at 5% rake the engine's BB defence is 37.5 / 46.2 / 16.3 (fold / call / 3-bet), against the 0%-rake prior of 30 / 55 / 15.

Track H makes the modeler rake-aware inside `crates/poketext-storage`, with no SQLite schema change, no extra hot-path query and no change to JSON keys:

| Result | Before | After |
|---|---:|---:|
| HU GTO self-play RNR false positives, 5%/2bb, same 16 seeds as Track C (end-to-end, real engine) | **13.19%** (6,571 / 49,830) | **0.56%** (279 / 49,824) |
| Same, **out-of-sample** seeds `100026 + k*1000` | 11.85% | **0.43%** |
| 5% / 3bb (the rake stored in `data/poketext.db`) | 12.95% | **0.06%** |
| 2.5% / 1bb | 3.03% | **0.38%** |
| 10% uncapped (**held out** from calibration; extrapolation) | 20.54% | **0.38%** |
| Pooled over the 4 capped configs above | 10.13% (20,454 / 201,822) | **0.36%** (728 / 201,884) |
| 0% rake | 0.33% (186 / 56,334) | **byte-identical probe output** (186 / 56,334) |
| GTO self-play classified `GTO_Reg` | 16/16 in every config | 16/16 in every config |
| `profile` / `rnr_guidance` latency (min p50, 10 interleaved runs) | 28.50 / 25.40 µs | **27.90 / 24.80 µs** (parity; raked path 27.30 / 25.40 µs) |

- `cargo test -p poketext-storage --release`: **20 passed, 0 failed**. All 15 existing tests pass unmodified (including `matches_python_modeler_output` and `opens_existing_python_database_copy`), plus 5 new tests.
- `cargo clippy -p poketext-storage --all-targets -- -D warnings`: **0 warnings**.
- Two findings outside the scope of this fix are reported in §7: (a) the Python-spec KL budget is anti-monotone, which costs the RNR arm 23 bb/100 against `calling_station`; (b) the HU 0%-rake `river_vs_bet` prior has a 6pp calibration gap.

---

## 2. Table Rake Metadata (`db.rs`): No Schema Change, No Extra Queries

`tables` already stored `rake_pct` (fraction of the pot) and `rake_cap_bb` (big blinds; `<= 0` means uncapped, matching `match_runner.rs`). Changes:

- New `pub struct TableMeta { game_type: Option<String>, rake_pct: f64, rake_cap_bb: f64 }`.
- `DbCache.table_game_types: HashMap<String, Option<String>>` became `DbCache.table_meta: HashMap<String, Option<TableMeta>>`, still inside the existing connection mutex.
  - `upsert_table` writes the full `TableMeta` into the cache, so a live rake change takes effect immediately.
  - The lazy lookup is still **one** cached prepared statement, now `SELECT game_type, rake_pct, rake_cap_bb FROM tables WHERE table_id = ?` (previously `SELECT game_type ...`), so the hot path issues zero extra queries.
  - SQL `NULL` rake columns load as `0.0` (no rake).
- `PlayerModelData.game_type` became `PlayerModelData.table: Option<TableMeta>` (crate-private).
- `PoketextDb::player_game_type` keeps its signature and behaviour. New `PoketextDb::player_table_meta(player_id) -> Result<Option<TableMeta>>`.
- The modeler resolves `(TableFormat, TableRake)` from the player's most recent table. With no `tables` row it falls back to `(default_format, default_rake) = (SixMax, 0.0 / 0.0)`.

Verified by `cold_cache_reopen_preserves_table_rake_inference`:
- Warm inference works for HU 5%/2bb and 6-max 5%/3bb.
- A live upsert to 0% gives a profile identical to explicit 0%-rake priors.
- A cold reopen from disk reproduces the identical `profile().to_value()` and `RnrGuidance`.
- A legacy row with `NULL` rake columns gives no rake.
- An untabled player uses `with_default_rake`.

---

## 3. Rake Model (`opponent.rs`)

### 3.1 Effective rake `r_eff` (smooth, monotone, exactly 0 at 0%)

The rake actually taken is `min(r * P, c)` for pot `P`. With pot sizes of raked (flop-seen) pots modelled as `P ~ Exponential(mean = mu)`, `mu = RAKE_REFERENCE_POT_BB = 20bb`:

$$r_{\text{eff}} = \frac{E[\min(rP, c)]}{E[P]} = r\left(1 - e^{-c/(r\mu)}\right) \quad (c > 0), \qquad r_{\text{eff}} = r \quad (c \le 0,\ \text{uncapped}).$$

| Rake | 2.5% / 1bb | 5% / 1bb | 5% / 2bb | 5% / 3bb | 10% / uncapped |
|---|---:|---:|---:|---:|---:|
| `r_eff` | 0.0216 | 0.0316 | **0.0432** | 0.0475 | 0.1000 |

Properties:
- `r_eff = 0.0` whenever `rake_pct <= 0` or is non-finite, so the 0%-rake path is bit-for-bit unchanged.
- Strictly increasing in `rake_pct` and in `rake_cap_bb`, and `-> rake_pct` as the cap grows. Computed as `-r * expm1(-x)`.
- Clamped to `MAX_EFFECTIVE_RAKE = 0.20`, so corrupt rows (for example `rake_pct = 5.0`) still give valid, monotone priors.

These properties are unit-tested on 400-point grids.

### 3.2 Per-node rake response

The rake response for each archetype and node:
- Every non-fold or bet action `a` is scaled by `m_a(r_eff)`.
- `fold` (or `check` on unopened nodes) absorbs the remainder, so each row stays on the simplex. A renormalising fallback exists but is unreachable for `r_eff <= 0.20`.

| Node | Rake response | Fundamentals rationale |
|---|---|---|
| `preflop_rfi` | raise `x e^{-1.20 r}`, limp `x e^{-3.45 r}` | An open must now overcome rake in every called pot |
| `preflop_vs_open` | call `x e^{-3.45 r}`, 3-bet `x e^{+1.50 r}` | A flat pays rake without winning the pot preflop: "3-bet or fold" |
| `preflop_vs_3bet` | call `x e^{-1.50 r}`, 4-bet unchanged | 3-bet pots sit closer to the cap, so the marginal rake is smaller |
| `flop_cbet`, `turn_barrel`, `river_bet` (unopened) | bet `x e^{-0.50 r}` | Rake taxes called bets, so thin value bets and bluffs shrink slightly |
| `flop_vs_cbet`, `turn_vs_bet`, `river_vs_bet` | call and raise `x M(r,b)^1.6` | Raked MDF, below |

The facing-bet rule comes from the bluff indifference with rake: a bluff of `b` into pot `p` wins `p(1-r)`, so the defender continues with `p(1-r) / (p(1-r) + b)` instead of `p / (p + b)`. The continue mass is therefore scaled by

$$M(r, b) = \frac{(1-r)(1+b)}{1-r+b}, \qquad -\frac{d\ln M}{dr}\Big|_{r=0} = \frac{b}{1+b},$$

with reference bet fractions `b = 0.55 / 0.75 / 1.0` for flop / turn / river and one fitted exponent `kappa = 1.6`.

**Archetype sensitivity** (`ARCHETYPE_RAKE_SENSITIVITY`):
- Rational regulars (`GTO_Reg`, `TAG`, `LAG`, `Nit`) respond fully (`1.0`).
- The recreational archetypes (`Loose_Passive`, `Maniac`) are defined by ignoring fundamentals, so they keep their 0%-rake play (`0.0`).

### 3.3 Calibration: measured GTO-engine equilibrium shifts

Measurement setup:
- A Track D probe copy, built in an isolated scratch checkout of the committed crates so Track I's parallel engine edits could not leak in, was given `--rake-pct` / `--rake-cap-bb` flags (diff in §8).
- It re-ran the exact Track C RNR self-play matches (16 seeds × 1,500 hands per config, same router settings) and dumped the GTO villain's per-node counts.
- It reproduces the Track C numbers exactly: 0% gives 186 / 56,334, and 5%/2bb gives 6,571 / 49,830.

Pooled engine frequencies, 0% vs 5%/2bb:

| Node (f/c/r or chk/bet) | Engine 0% | Engine 5%/2bb | HU prior 0% (unchanged) | **HU prior 5%/2bb (new)** |
|---|---|---|---|---|
| `preflop_rfi` | .171/.001/.828 | .214/.000/.786 | .170/.010/.820 | **.213/.009/.779** |
| `preflop_vs_open` | .307/.540/.153 | .375/.462/.163 | .300/.550/.150 | **.366/.474/.160** |
| `preflop_vs_3bet` | .467/.453/.080 | .493/.419/.089 | .470/.440/.090 | **.498/.412/.090** |
| `flop_cbet` | .712/.288 | .715/.285 | .710/.290 | **.716/.284** |
| `flop_vs_cbet` | .354/.474/.172 | .363/.477/.160 | .360/.470/.170 | **.376/.458/.166** |
| `turn_barrel` | .796/.204 | .802/.198 | .810/.190 | **.814/.186** |
| `turn_vs_bet` | .521/.361/.119 | .530/.356/.113 | .520/.360/.120 | **.535/.349/.116** |
| `river_bet` | .818/.182 | .828/.172 | .810/.190 | **.814/.186** |
| `river_vs_bet` | .639/.288/.073 | .684/.247/.069 | .580/.340/.080 | **.595/.328/.077** |

Elasticities `eps = -ln(p_r / p_0) / r_eff` were estimated with seed-level standard errors at four rake levels.

**Calibration rule, fixed before the final fit.** Fit on the realistic capped rakes (2.5%/1bb, 5%/2bb, 5%/3bb). The 10%-uncapped run and the unseen seeds `100026+` are held out for validation.
- The preflop fits use only 2.5%/1bb and 5%/2bb. The engine's preflop rake penalty is `clamp(3 * rake_pct, 0, 0.25)`: it ignores the cap and clamps at 10%, and only those two configs keep it proportional to `r_eff`.
- An earlier single-point fit (5%/2bb only) gave river `eps = 3.04 +- 1.25`. The four-level analysis shows that this was a +2σ noise outlier (all-rake WLS `0.74 +- 0.43`), so it was not used.

| Parameter | Fit (± SE) | Used |
|---|---:|---:|
| RFI raise | 1.18 ± 0.12 | 1.20 |
| vs-open flat call (also open-limp) | 3.44 ± 0.27 | 3.45 |
| vs-open 3-bet | −1.46 ± 0.77 | −1.50 |
| vs-3bet call | 1.50 ± 0.72 | 1.50 |
| unopened bet (3 streets pooled) | 0.50 ± 0.24 | 0.50 |
| facing-bet `kappa` (per-street `eps`: flop 0.44 ± 0.29, turn 0.89 ± 0.51, river 1.00 ± 0.80) | 1.58 ± 0.62 | 1.6 |

Resulting 5%/2bb shifts (`GTO_Reg`):

| Change | HU | 6-max | Full Ring |
|---|---|---|---|
| RFI raise | 82.0% → 77.9% | 28.0% → 26.6% | 21.0% → 19.9% |
| vs open (f/c/r) | 30/55/15 → 36.6/47.4/16.0 | 56/32/12 → 59.6/27.6/12.8 | 64/27/9 → 67.1/23.3/9.6 |
| Fold vs 3-bet | 47.0% → 49.8% | 52.0% → 54.1% | 56.0% → 58.0% |
| Fold facing a bet (flop / turn / river) | +1.6 / +1.5 / +1.5pp | +1.6 / +1.8 / +2.0pp | +1.5 / +1.7 / +1.9pp |
| Unopened bet (flop / turn / river) | −0.6 / −0.4 / −0.4pp | −1.2 / −1.1 / −0.9pp | −1.2 / −1.1 / −0.9pp |

### 3.4 Bit-for-bit 0% compatibility and the hot path

- The three calibrated tables are converted at **compile time** (`const fn numeric_table`) into `static [[[f64; 3]; 9]; 6]` arrays.
- At `r_eff == 0` the modeler borrows the static, so there is no per-call work. A raked table is built on the stack: a 1,296-byte copy plus a few `exp` / `powf` calls, with no allocation.
- `compute_archetype_posteriors` and `compute_node_posterior` read the same values in the same summation order as before.

Proof of bit-for-bit identity:
- `effective_rake_and_zero_rake_bit_identity` compares `to_bits()` on every entry for all formats, and for rakes `0`, `0/2bb`, `−0.01` and `NaN`.
- The **end-to-end 0%-rake probe output (56,334 router decisions with RNR live, full per-node JSON) is byte-identical to HEAD**. This was checked after each of the three final code revisions.

---

## 4. Unit & Monte Carlo Verification (`src/tests.rs`)

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"; $env:CARGO_TARGET_DIR = "target-qd"
Set-Location C:\Users\pluka\.t3\projects\poketext\desktop
cargo test -p poketext-storage --release -- --nocapture     # 20 passed, 0 failed (44 s)
cargo clippy -p poketext-storage --all-targets -- -D warnings   # 0 warnings
```

All 15 pre-existing tests pass unmodified. Their printed outputs are identical to Track D: `[RNR GTO FP HU] 7/5760`, 6-max and FR `0/2880`, drift `0/480`, `Nit_Baseline` 16/16, and so on.

The 5 new tests:

1. **`effective_rake_and_zero_rake_bit_identity`**: closed form; strict monotonicity in rake and in cap; clamp; NaN/negative handling; `to_bits()` identity at 0 rake; continuity (`|Δ| < 1e-8` at `rake = 1e-9`); explicit and inferred 0% profiles and guidance are identical.

2. **`rake_monotonicity_and_valid_distributions`** (c): 3 formats × 5 caps (0.5 / 1 / 2 / 3 / uncapped) × 61 rakes (0–15%).
   - Every row of every archetype is non-negative and sums to 1 within `1e-12`.
   - `GTO_Reg` RFI raise, flat calls and facing-bet calls/raises are non-increasing; folds are non-decreasing; unopened bets are non-increasing.
   - Extreme inputs (`rake_pct = 1, 5, 100, inf`) stay valid.
   - The 5%/2bb magnitudes are pinned to the measured windows.
   - `Loose_Passive` and `Maniac` are unchanged; the regulars tighten.
   - The minimum `GTO_Reg`-vs-other per-node TV separation shrinks by under 10%: HU 0.1822 → 0.1748, 6-max 0.0856 → 0.0821, FR 0.0744 → 0.0715.

3. **`monte_carlo_rake5_gto_rnr_false_positives_classification_and_drift`** (a): 16 seeds (`70000 + k*1000`) × 1,500 hands at 5%/2bb, with periodic 35bb coolers. **All 9 nodes** are queried every 25 hands (8,640 queries). Each query is compared against the 0%-rake priors on the same data.

   | Policy | Rake-aware FP | 0%-rake priors FP | `GTO_Reg` | Drift (periodic / end) |
   |---|---:|---:|---:|---:|
   | Modeler's own raked `GTO_Reg` | **24 / 8,640 (0.28%)** | 880 (10.19%) | 16/16 | 1/480 / 0/16 |
   | Engine's measured 5%/2bb equilibrium (all nodes except `river_vs_bet`) | **43 / 7,680 (0.56%)** | 969 (12.6%) | 16/16 | 0/480 / 0/16 |
   | Engine's measured 5%/2bb equilibrium, `river_vs_bet` only | 445 / 960 | 505 / 960 | — | — |
   | Control: engine's measured 0% equilibrium at a 0% table | 224 (2.59%), of which `river_vs_bet` = 186 / 960 | identical (same model) | 16/16 | 0/480 / 0/16 |

   The `river_vs_bet` residual is the pre-existing 0%-rake prior gap (§7.2), not a rake effect:
   - The 0% control shows it on a 0% table.
   - On the same raked data, the rake-aware model fires *less* on the river than the 0%-rake priors (445 ≤ 505, asserted).
   - It does not appear in real-engine play: the end-to-end runs (§5) show 0 `river_vs_bet` activations at 5%/2bb, against 5 at 0%.

4. **`rake5_exploitable_archetypes_activate_rnr_and_classify`** (b):
   - At 5%/2bb, `Loose_Passive` (`flop_vs_cbet`), `Nit` (`preflop_rfi`), `LAG` (`flop_cbet`) and `Maniac` (`flop_cbet`) activate RNR (`rnr_p > 0.08`) in **8/8** seeds × 300 hands and classify **8/8**, whether they adapt to the rake or ignore it (play 0%-rake frequencies at a raked table).
   - Classification uses 48 seeds × 250 hands for every (format, archetype) cell at 0% and at 5%/2bb:
     - HU: 48/48 for every archetype at both rakes.
     - Overall: **853/864 (0%) vs 848/864 (5%/2bb)**.
     - Largest drop: FR `TAG` 45 → 42 /48 (Fisher p ≈ 0.5, not significant). FR `GTO_Reg` and `TAG` are the closest pair at any rake.
     - Asserted: each cell at most 5/48 below 0%, HU perfect, overall ≥ 97%.

5. **`cold_cache_reopen_preserves_table_rake_inference`** (d): see §2.

---

## 5. End-to-End Verification with the Real GTO Engine (probe, 16 seeds × 1,500 hands each)

All numbers come from the same router configuration as `poketext-bench`. "Before" is HEAD storage and "after" is Track H; the engine is the same committed snapshot in both. `dEV` is the paired per-seed (same deals) AIVAT+duplicate change of the RNR arm.

| Config (self-play) | RNR before | RNR after | After: `GTO_Reg` | Drift checks before → after (end-of-session) | Paired dEV bb/100 (95% CI) |
|---|---:|---:|---:|---|---:|
| 5%/2bb, seeds `2026+` | 6,571 / 49,830 (13.19%) | **279 / 49,824 (0.56%)** | 16/16 | 6 → 4 / 21.4k (0 → 0) | +2.61 [−4.12, +9.35] |
| 5%/2bb, seeds `100026+` (OOS) | 5,839 / 49,289 (11.85%) | **214 / 49,342 (0.43%)** | 16/16 | 32 → 28 (0 → 0) | +1.27 [−5.34, +7.87] |
| 5%/3bb | 6,435 / 49,673 (12.95%) | **32 / 49,708 (0.06%)** | 16/16 | 77 → 78 (0 → 0) | +0.17 [−3.56, +3.90] |
| 2.5%/1bb | 1,609 / 53,030 (3.03%) | **203 / 53,010 (0.38%)** | 16/16 | 11 → 11 (0 → 0) | −1.78 [−5.11, +1.55] |
| 10%/uncapped (held out) | 9,418 / 45,856 (20.54%) | **172 / 45,761 (0.38%)** | 16/16 | 3 → 9 (0 → 0) | +2.66 [−2.71, +8.04] |
| 0% | 186 / 56,334 (0.33%) | 186 / 56,334 (0.33%), **byte-identical** | 16/16 | 6 → 6 | 0.00 |

The remaining activations after the change, by node, for 5%/2bb seeds `2026+`: `flop_vs_cbet` 252, `preflop_vs_open` 19, `turn_barrel` 6, `flop_cbet` 2. Before, `preflop_vs_open` alone accounted for 6,488.

Exploitable opponents at 5%/2bb (RNR arm, seeds `2026+`):

| Opponent | RNR rate | Classification before → after | AIVAT+dup bb/100 | Paired dEV (95% CI) |
|---|---:|---|---:|---:|
| `calling_station` | 93.3% → 94.1% | `Loose_Passive` 16 → 16 | +200.4 → +177.1 | **−23.3 [−34.0, −12.5]** (§7.1) |
| `nit` | 67.8% → 68.2% | `Nit` 16 → 16 | +28.5 → +28.1 | −0.4 [−5.6, +4.8] |
| `random` | 55.3% → 52.1% | `TAG` 16 → 16 | +649.2 → +670.8 | +21.7 [−34.2, +77.5] |
| `tag` | 77.7% → 54.8% | `TAG` 12 / `LP` 4 → `TAG` 10 / `LP` 5 / `LAG` 1 | +137.8 → +148.1 | **+10.4 [+2.5, +18.2]** |
| `lag` | 89.5% → 91.5% | `LAG` 16 → 16 | +318.0 → +329.9 | +11.9 [−9.4, +33.3] |
| `tilt` | 91.9% → 92.3% | `Maniac` 16 → 16 | +489.7 → +491.4 | +1.7 [−27.0, +30.4] |

`tag`'s `preflop_vs_open` activations fell from 12,190 to 74. That bot's vs-open play (about 37 / 46 / 17) is almost exactly the **raked** equilibrium (37 / 47 / 16), so those activations were false positives, and the RNR arm's EV against `tag` rose significantly.

---

## 6. Release Latency Benchmark (zero regression)

```powershell
cargo run -p poketext-storage --example bench_modeler --release   # CARGO_TARGET_DIR=target-qd
```

Method:
- "Before" is the HEAD `bench_modeler` built from a clean `git archive HEAD` snapshot with the same workspace release profile (`lto = "fat"`, `codegen-units = 1`).
- "Before" and "after" were run **10 times interleaved**, because other agents were compiling on the machine. The table reports min / median over the 10 runs (1,500-hand DB, 5,000 iterations, 200 warmup).
- The two new lines exercise the same workload at a 5%/2bb table. Existing output lines are unchanged.

| Operation | Before p50 (min / med) | After p50 (min / med) | Before mean (min) | After mean (min) |
|---|---:|---:|---:|---:|
| `record_hand` (µs/hand) | — | — | 47.08 | 45.74 |
| `profile` (typed) | 28.50 / 29.65 µs | **27.90 / 29.70 µs** | 28.99 | 28.19 |
| `rnr_guidance` (typed) | 25.40 / 26.05 µs | **24.80 / 26.05 µs** | 25.56 | 24.98 |
| `get_rnr_guidance` (trait JSON) | 28.10 / 29.20 µs | **27.60 / 29.15 µs** | 28.38 | 27.89 |
| `get_profile` (trait JSON) | 122.20 / 126.30 µs | **120.00 / 127.15 µs** | 124.81 | 120.98 |
| `profile` at 5%/2bb (new) | — | 27.30 / 28.60 µs | — | 27.55 |
| `rnr_guidance` at 5%/2bb (new) | — | 25.40 / 26.40 µs | — | 25.59 |

All differences are inside run-to-run noise (about ±1 µs between median and min), and the raked path costs the same as the 0% path.

A first version rebuilt the numeric table from the string-keyed `ARCHETYPES*` constants on every call. Moving the 0%-rake tables to compile-time statics removed that per-call work.

---

## 7. Findings & Recommendations (outside Track H's scope; not changed)

### 7.1 The KL budget is anti-monotone (costs about 23 bb/100 against `calling_station`)

`build_rnr_guidance` (Python spec) scales `rnr_p *= kl_budget / KL(posterior || gto)` when `KL > 0.25`, so a *more* deviant villain gets *less* exploitation. The raked reference is correct, but it makes the station look more deviant:
- The activation-weighted budget scale falls from 0.520 to 0.442. That predicts mean `rnr_p` of 0.352 × 0.851 = 0.30; the measured value is 0.352 → 0.303.

Changing the budget would change 0%-rake behaviour, which is forbidden here. **Recommendation:** in a future track, bound the KL of the *hero's exploitative strategy* from GTO, or use a deviation-monotone schedule, instead of scaling by the villain-model KL.

Across the six exploitable bots the paired dEVs sum to +22 bb/100; only `tag` (+10.4) and `calling_station` (−23.3) are individually significant.

### 7.2 HU 0%-rake `river_vs_bet` prior gap

`ARCHETYPES_HU["GTO_Reg"]["river_vs_bet"] = .58 / .34 / .08`, while the engine's 0%-rake play is `.639 / .288 / .073`. In real-engine play the gap barely shows (5 `river_vs_bet` activations in 56,334 decisions at 0%), but it dominates the synthetic simulation: 186 of 960 river queries fire in the 0% control above. Fixing it requires breaking 0%-rake bit-identity, so it is left for an explicit decision.

### 7.3 Engine observation (for Track I)

The engine's preflop rake penalty `clamp(3 * rake_pct, 0, 0.25)` ignores `rake_cap_bb`, so 5%/2bb and 5%/3bb play identical preflop strategies. The modeler models the cap fundamentally through `r_eff`.

---

## 8. Reproducibility

- Probe: `reports/track_d/probe` (unchanged in the repo), copied to a scratch directory and built against `git archive HEAD desktop/crates` (with the `app` member removed from the scratch workspace). Only the run arguments were added:
  ```diff
  -fn run_one(opponent: &str, seed: u64, deals: usize) -> Value {
  +fn run_one(opponent: &str, seed: u64, deals: usize, rake_pct: f64, rake_cap_bb: f64) -> Value {
  -        rake_pct: 0.0,
  -        rake_cap_bb: 0.0,
  +        rake_pct,
  +        rake_cap_bb,
  +            "--rake-pct" => rake_pct = v.parse().unwrap(),
  +            "--rake-cap-bb" => rake_cap_bb = v.parse().unwrap(),
  ```
- Runs (750 duplicated deals = 1,500 hands per seed): `track-d-probe --opponents self_play --seeds 16 --deals 750 [--seed-base 2026|100026] --rake-pct {0, 0.025, 0.05, 0.10} --rake-cap-bb {0, 1, 2, 3}`, plus `--opponents calling_station,nit,random,tag,lag,tilt` at 5%/2bb. Seed stride is 1,000. The outputs are deterministic: the reruns were byte-identical.
- "After" storage is `crates/poketext-storage` at the end of Track H. The other crates come from the HEAD snapshot, so Track I's parallel engine edits are not included.

## 9. Files Changed (`crates/poketext-storage` only)

- `src/db.rs`: `TableMeta`, the `table_meta` cache, `lookup_table_meta` / `lookup_player_table_meta`, `player_table_meta`, `PlayerModelData.table`.
- `src/opponent.rs`: `TableRake`, `effective_rake`, `RAKE_REFERENCE_POT_BB`, `MAX_EFFECTIVE_RAKE`, `ARCHETYPE_RAKE_SENSITIVITY`, `ArchetypeProbs`, `rake_adjusted_archetypes`, `archetype_node_for_table`, `gto_baseline_for_table`, compile-time zero-rake statics, `OpponentModeler::{default_rake, with_default_rake, profile_for_table, rnr_guidance_for_table}`, `OpponentProfile.table_rake`. The existing `*_for_format` methods override only the format; rake still comes from the `tables` row.
- `src/lib.rs`: re-exports (`TableMeta`, `TableRake`, `effective_rake`) and the "Rake-Aware Priors (Track H)" documentation section.
- `src/tests.rs`: 5 new tests (existing tests untouched).
- `examples/bench_modeler.rs`: two additive 5%/2bb benchmark lines.
- JSON outputs (`get_profile`, `get_rnr_guidance`) keep identical keys and order. All public signatures, constants (`ARCHETYPES*`) and trait impls are unchanged.
