#!/usr/bin/env python3
"""
Simulaciones Monte Carlo y calculos analiticos - NLHE 6-max cash online.
Objetivo hipotetico: USD 1.300 NETOS por mes.

TODO es MODELO / HIPOTETICO. Los parametros son supuestos (ver README.md y
las notas generadas). Semilla fija => reproducible.

Uso:  python poker_income_sim.py [--quick] [--notes RUTA_NOTAS.md]
"""
import argparse
import csv
import json
import math
import os
import time

import numpy as np
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_NOTES = os.path.normpath(os.path.join(
    HERE, "..", "research_notes", "Viabilidad del póker online con IA",
    "simulaciones_rentabilidad.md"))
SEED = 20261219

# ----------------------------------------------------------------------------
# PARAMETROS (todos supuestos salvo indicacion)
# ----------------------------------------------------------------------------
STAKES = ["NL2", "NL5", "NL10", "NL25", "NL50", "NL100", "NL200"]
BB = {"NL2": 0.02, "NL5": 0.05, "NL10": 0.10, "NL25": 0.25,
      "NL50": 0.50, "NL100": 1.00, "NL200": 2.00}
# winrate neto de rake, antes de rakeback, bb/100: (pesimista, base, optimista)
WINRATE = {
    "NL2": (2, 5, 8), "NL5": (2, 5, 8), "NL10": (1.5, 4, 7),
    "NL25": (1, 3, 5), "NL50": (0.5, 2.5, 4), "NL100": (0, 2, 3.5),
    "NL200": (-0.5, 1.5, 3),
}
SCEN = ["pess", "base", "opt", "be"]          # be = break-even (0 bb/100)
SCEN_ES = {"pess": "Pesimista", "base": "Base", "opt": "Optimista",
           "be": "Break-even"}
# rake pagado por el jugador (bb/100) -> base del rakeback (supuesto, punto medio)
RAKE_PAID = {"NL2": 12.5, "NL5": 12.5, "NL10": 12.5, "NL25": 9.0,
             "NL50": 7.0, "NL100": 5.5, "NL200": 4.5}
RAKEBACKS = [0.0, 0.15, 0.30]
FORMATS = {   # sd bb/100, manos/hora/mesa, mesas tipicas
    "regular": {"sd": 95.0, "hph": 75.0, "tables": [2, 4, 6]},
    "fastfold": {"sd": 105.0, "hph": 220.0, "tables": [1, 2, 3]},
}
HOURS = [80, 120, 160]
DAYS = 22
MAX_H_DAY = 10.0
TARGET = 1300.0
COST = 100.0
COSTS = [50.0, 100.0, 250.0]
TAXES = [0.0, 0.15, 0.35]
BANKROLL_BI = [20, 30, 50, 75, 100]
SD_RANGE = (85.0, 95.0, 105.0)


def wr_of(stake, scen):
    if scen == "be":
        return 0.0
    return float(WINRATE[stake][SCEN.index(scen)])


def eff_wr(stake, scen, rb):
    """winrate efectivo bb/100 = winrate neto de rake + rakeback."""
    return wr_of(stake, scen) + rb * RAKE_PAID[stake]


def phi(x):
    return 0.5 * (1.0 + math.erf(x / math.sqrt(2.0)))


def ror_formula(wr, sd, bi):
    if wr <= 0:
        return 1.0
    return math.exp(-2.0 * wr * (bi * 100.0) / sd ** 2)


def bi_for_ror(wr, sd, p):
    if wr <= 0:
        return math.inf
    return -math.log(p) * sd ** 2 / (2.0 * wr) / 100.0


def apply_tax(net, tax):
    return np.where(net > 0, net * (1.0 - tax), net)


# ----------------------------------------------------------------------------
# 1. Manos requeridas
# ----------------------------------------------------------------------------
def required_hands(stake, scen, rb, cost=COST, tax=0.0, target=TARGET):
    e = eff_wr(stake, scen, rb)
    per100 = e * BB[stake]
    if per100 <= 0:
        return math.inf
    return (target / (1.0 - tax) + cost) / per100 * 100.0


def build_required():
    rows = []
    for fmt, fp in FORMATS.items():
        for st in STAKES:
            for sc in SCEN:
                for rb in RAKEBACKS:
                    for cost in COSTS:
                        for tax in TAXES:
                            h = required_hands(st, sc, rb, cost, tax)
                            r = dict(format=fmt, stake=st, scenario=sc,
                                     wr=wr_of(st, sc), rakeback=rb,
                                     rake_paid=RAKE_PAID[st],
                                     eff_wr=round(eff_wr(st, sc, rb), 3),
                                     cost=cost, tax=tax,
                                     req_hands=(None if math.isinf(h) else round(h)))
                            for T in (1, 2, 3, 4, 6):
                                hd = (math.inf if math.isinf(h)
                                      else h / (T * fp["hph"]) / DAYS)
                                r[f"hday_{T}t"] = None if math.isinf(hd) else round(hd, 2)
                            rows.append(r)
    return rows


# ----------------------------------------------------------------------------
# 2. Distribucion mensual
# ----------------------------------------------------------------------------
def monthly_dist(stake, scen, rb, hands, sd, cost, z):
    e = eff_wr(stake, scen, rb)
    mu = hands / 100.0 * e * BB[stake]
    s = math.sqrt(hands / 100.0) * sd * BB[stake]
    gross = mu + s * z
    out = {"mean_gross": mu, "sd": s}
    for tax in TAXES:
        net = apply_tax(gross - cost, tax)
        out[f"tax{int(tax*100)}"] = dict(
            mean=float(net.mean()), sd=float(net.std()),
            p10=float(np.percentile(net, 10)), p50=float(np.percentile(net, 50)),
            p90=float(np.percentile(net, 90)),
            p_ge_target=float((net >= TARGET).mean()),
            p_neg=float((net < 0).mean()))
    return out


VOLUMES = [(4, 120), (6, 160)]   # (mesas, horas/mes) regular


def build_monthly(rng):
    z = rng.standard_normal(400_000)
    rows = []
    sd = FORMATS["regular"]["sd"]
    hph = FORMATS["regular"]["hph"]
    for st in ["NL10", "NL25", "NL50", "NL100"]:
        for sc in ["pess", "base", "opt"]:
            for rb in (0.0, 0.30):
                for T, H in VOLUMES:
                    hands = T * hph * H
                    d = monthly_dist(st, sc, rb, hands, sd, COST, z)
                    r = dict(stake=st, scenario=sc, rakeback=rb, tables=T,
                             hours=H, hands=int(hands),
                             eff_wr=round(eff_wr(st, sc, rb), 2))
                    for tax in TAXES:
                        for k, v in d[f"tax{int(tax*100)}"].items():
                            r[f"tax{int(tax*100)}_{k}"] = round(v, 4)
                    rows.append(r)
    return rows


# ----------------------------------------------------------------------------
# 3. Simulacion 12 meses
# ----------------------------------------------------------------------------
def sim_year(stake, scen, rb, hands_month, sd, cost, tax, npaths, rng,
             keep_paths=0, chunk=500):
    e = eff_wr(stake, scen, rb)
    bpm = int(round(hands_month / 100.0))
    L = 12 * bpm
    ar = np.arange(L + 1)
    annual, worst, dd, stretch, nneg, months_all = [], [], [], [], [], []
    sample = None
    done = 0
    while done < npaths:
        c = min(chunk, npaths - done)
        x = rng.normal(e, sd, size=(c, L))                 # bb por bloque
        cum = np.zeros((c, L + 1))
        np.cumsum(x, axis=1, out=cum[:, 1:])
        rm = np.maximum.accumulate(cum, axis=1)
        dd.append((rm - cum).max(axis=1) / 100.0)          # en buy-ins (100bb)
        pos = np.where(cum >= rm, ar, 0)
        last = np.maximum.accumulate(pos, axis=1)
        stretch.append((ar - last).max(axis=1) * 100)      # manos
        monthly = x.reshape(c, 12, bpm).sum(axis=2) * BB[stake] - cost
        monthly = apply_tax(monthly, tax)
        annual.append(monthly.sum(axis=1))
        worst.append(monthly.min(axis=1))
        nneg.append((monthly < 0).sum(axis=1))
        months_all.append(monthly)
        if keep_paths and sample is None:
            sample = np.cumsum(monthly[:keep_paths], axis=1)
        done += c
    annual = np.concatenate(annual); worst = np.concatenate(worst)
    dd = np.concatenate(dd); stretch = np.concatenate(stretch)
    nneg = np.concatenate(nneg); months_all = np.concatenate(months_all)
    q = lambda a, p: float(np.percentile(a, p))
    res = dict(
        stake=stake, scenario=scen, rakeback=rb, hands_month=int(hands_month),
        eff_wr=round(e, 2), tax=tax, cost=cost, npaths=npaths,
        annual_mean=float(annual.mean()), annual_p10=q(annual, 10),
        annual_p50=q(annual, 50), annual_p90=q(annual, 90),
        p_annual_ge_target=float((annual >= 12 * TARGET).mean()),
        p_annual_neg=float((annual < 0).mean()),
        p_month_ge_target=float((months_all >= TARGET).mean()),
        worst_month_mean=float(worst.mean()), worst_month_p10=q(worst, 10),
        worst_month_p50=q(worst, 50), worst_month_p90=q(worst, 90),
        p_any_neg_month=float((nneg > 0).mean()),
        dd_bi_p50=q(dd, 50), dd_bi_p90=q(dd, 90), dd_bi_p99=q(dd, 99),
        stretch_hands_p50=q(stretch, 50), stretch_hands_p90=q(stretch, 90),
        stretch_hands_p99=q(stretch, 99),
        stretch_months_p90=q(stretch, 90) / hands_month,
    )
    return res, sample, annual


# ----------------------------------------------------------------------------
# 4. Riesgo de ruina
# ----------------------------------------------------------------------------
def sim_ror(stake, scen, rb, sd, horizon_hands, npaths, rng, chunk=1000):
    e = eff_wr(stake, scen, rb)
    L = horizon_hands // 100
    mins = []
    done = 0
    while done < npaths:
        c = min(chunk, npaths - done)
        x = rng.normal(e, sd, size=(c, L))
        mins.append(np.minimum(np.cumsum(x, axis=1).min(axis=1), 0.0))
        done += c
    mins = np.concatenate(mins)
    return {bi: float((mins <= -bi * 100.0).mean()) for bi in BANKROLL_BI}


def build_ror(rng, npaths, horizon):
    sd = FORMATS["regular"]["sd"]
    rows = []
    for st in STAKES:
        for sc in ["pess", "base", "opt"]:
            for rb in (0.0, 0.30):
                e = eff_wr(st, sc, rb)
                sim = sim_ror(st, sc, rb, sd, horizon, npaths, rng)
                for bi in BANKROLL_BI:
                    rows.append(dict(
                        stake=st, scenario=sc, rakeback=rb, eff_wr=round(e, 2),
                        buyins=bi, bankroll_usd=round(bi * 100 * BB[st], 2),
                        ror_formula=round(ror_formula(e, sd, bi), 5),
                        ror_sim=round(sim[bi], 5), horizon_hands=horizon))
    return rows


def build_bankroll_reco():
    sd = FORMATS["regular"]["sd"]
    rows = []
    for st in STAKES:
        for sc in ["pess", "base", "opt"]:
            for rb in (0.0, 0.30):
                e = eff_wr(st, sc, rb)
                b5, b1 = bi_for_ror(e, sd, 0.05), bi_for_ror(e, sd, 0.01)
                rows.append(dict(
                    stake=st, scenario=sc, rakeback=rb, eff_wr=round(e, 2),
                    bi_ror5=None if math.isinf(b5) else round(b5, 1),
                    bi_ror1=None if math.isinf(b1) else round(b1, 1),
                    usd_ror5=None if math.isinf(b5) else round(b5 * 100 * BB[st]),
                    usd_ror1=None if math.isinf(b1) else round(b1 * 100 * BB[st])))
    return rows


# ----------------------------------------------------------------------------
# 4b. Regla de bajar de limite (move-down) con/sin retiros
# ----------------------------------------------------------------------------
def sim_manage(start_stake, max_stake, scen, rb, start_bi, hands_month, sd,
               npaths, rng, down_bi=25, up_bi=75, withdraw=0.0,
               keep_bi_at_withdraw=30, movedown=True, months=12):
    idx0 = STAKES.index(start_stake)
    idxmax = STAKES.index(max_stake)
    eff = np.array([eff_wr(s, scen, rb) for s in STAKES])
    bbs = np.array([BB[s] for s in STAKES])
    bpm = int(round(hands_month / 100.0))
    bank = np.full(npaths, start_bi * 100 * bbs[idx0])
    lvl = np.full(npaths, idx0)
    minlvl = lvl.copy()
    ruined = np.zeros(npaths, bool)
    wd = np.zeros(npaths)
    ruin_level = 100 * BB["NL2"]      # < 1 buy-in de NL2 => ruina
    for m in range(months):
        for b in range(bpm):
            z = rng.standard_normal(npaths)
            res = (eff[lvl] + sd * z) * bbs[lvl]
            bank = np.where(ruined, bank, bank + res)
            ruined |= bank < ruin_level
            if movedown:
                bi = bank / (100 * bbs[lvl])
                dn = (bi < down_bi) & (lvl > 0) & ~ruined
                upm = (bi >= up_bi) & (lvl < idxmax) & ~ruined & ~dn
                lvl = lvl - dn + upm
                minlvl = np.minimum(minlvl, lvl)
        bank = np.where(ruined, bank, bank - COST)
        if withdraw > 0:
            floor = keep_bi_at_withdraw * 100 * bbs[lvl]
            w = np.clip(np.minimum(withdraw, bank - floor), 0, None)
            w = np.where(ruined, 0, w)
            bank -= w
            wd += w
        ruined |= bank < ruin_level
    return dict(
        p_ruin=float(ruined.mean()),
        p_ever_moved_down=float((minlvl < idx0).mean()),
        p_end_below_start=float((lvl < idx0).mean()),
        final_bankroll_p10=float(np.percentile(bank, 10)),
        final_bankroll_p50=float(np.percentile(bank, 50)),
        final_bankroll_p90=float(np.percentile(bank, 90)),
        withdrawn_mean=float(wd.mean()),
        withdrawn_p10=float(np.percentile(wd, 10)),
        withdrawn_p50=float(np.percentile(wd, 50)),
        p_withdrawn_ge_annual=float((wd >= 12 * TARGET - 1e-9).mean()),
    )


def build_manage(rng, npaths):
    sd = FORMATS["regular"]["sd"]
    hm = 72_000
    rows = []
    for st in ["NL25", "NL50"]:
        for sc in ["pess", "base"]:
            for bi in (30, 50):
                for name, md, w in [("fijo, sin retiros", False, 0.0),
                                    ("move-down, sin retiros", True, 0.0),
                                    ("fijo, retiro USD1300/mes", False, TARGET),
                                    ("move-down, retiro USD1300/mes", True, TARGET)]:
                    r = sim_manage(st, st, sc, 0.30, bi, hm, sd, npaths, rng,
                                   movedown=md, withdraw=w)
                    r.update(stake=st, scenario=sc, start_bi=bi,
                             start_bankroll=bi * 100 * BB[st], variant=name,
                             rakeback=0.30, hands_month=hm)
                    rows.append(r)
    return rows


# ----------------------------------------------------------------------------
# 5. Identificacion estadistica
# ----------------------------------------------------------------------------
def build_ident():
    rows = []
    for wr in (1, 2, 3, 4, 5, 6, 8, 10):
        r = {"observed_wr": wr}
        for sd in SD_RANGE:
            r[f"hands_95_sd{int(sd)}"] = round((1.96 * sd / wr) ** 2 * 100)
            r[f"hands_90onesided_sd{int(sd)}"] = round((1.645 * sd / wr) ** 2 * 100)
        rows.append(r)
    ci = []
    for n in (10_000, 25_000, 50_000, 100_000, 250_000, 500_000, 1_000_000):
        row = {"hands": n}
        for sd in SD_RANGE:
            row[f"ci95_halfwidth_sd{int(sd)}"] = round(1.96 * sd / math.sqrt(n / 100), 2)
        ci.append(row)
    return rows, ci


# ----------------------------------------------------------------------------
# 6. Incertidumbre en el winrate verdadero
# ----------------------------------------------------------------------------
def build_uncertainty(rng, n=200_000, believed=4.0, mu0=2.0, sd0=2.0):
    sd = FORMATS["regular"]["sd"]
    out = {"believed_wr": believed, "true_wr_prior": {"mean": mu0, "sd": sd0},
           "p_true_lt_0": 1 - phi((0 - mu0) / sd0) if False else phi((0 - mu0) / sd0),
           "p_true_lt_1": phi((1 - mu0) / sd0),
           "p_true_lt_2": phi((2 - mu0) / sd0),
           "p_true_lt_believed": phi((believed - mu0) / sd0),
           "configs": []}
    hm = 72_000
    H = hm * 12
    for st, rb in [("NL25", 0.30), ("NL50", 0.30), ("NL25", 0.0), ("NL50", 0.0)]:
        bb = BB[st]
        def annual(wr_net):
            e = wr_net + rb * RAKE_PAID[st]
            mu = H / 100 * e * bb - 12 * COST
            s = math.sqrt(H / 100) * sd * bb
            return mu + s * rng.standard_normal(wr_net.shape)
        wr_true = rng.normal(mu0, sd0, n)
        a_bel = annual(np.full(n, believed))
        a_true = annual(wr_true)
        # mensual
        e_t = wr_true + rb * RAKE_PAID[st]
        m_mu = hm / 100 * e_t * bb - COST
        m_s = math.sqrt(hm / 100) * sd * bb
        m_true = m_mu + m_s * rng.standard_normal(n)
        e_b = believed + rb * RAKE_PAID[st]
        m_bel = hm / 100 * e_b * bb - COST + m_s * rng.standard_normal(n)
        out["configs"].append(dict(
            stake=st, rakeback=rb, hands_month=hm,
            exp_annual_believed=float(a_bel.mean()),
            exp_annual_uncertain=float(a_true.mean()),
            median_annual_uncertain=float(np.median(a_true)),
            p10_annual_uncertain=float(np.percentile(a_true, 10)),
            p90_annual_uncertain=float(np.percentile(a_true, 90)),
            p_annual_ge_target_believed=float((a_bel >= 12 * TARGET).mean()),
            p_annual_ge_target_uncertain=float((a_true >= 12 * TARGET).mean()),
            p_annual_neg_believed=float((a_bel < 0).mean()),
            p_annual_neg_uncertain=float((a_true < 0).mean()),
            p_month_ge_target_believed=float((m_bel >= TARGET).mean()),
            p_month_ge_target_uncertain=float((m_true >= TARGET).mean()),
            p_month_neg_believed=float((m_bel < 0).mean()),
            p_month_neg_uncertain=float((m_true < 0).mean()),
            _a_true=a_true, _wr_true=wr_true))
    # Bayes: prior N(mu0, sd0), observado 'believed' tras N manos
    post = []
    for N in (10_000, 25_000, 50_000, 100_000, 250_000, 500_000, 1_000_000):
        prec_data = (N / 100) / sd ** 2
        prec_prior = 1 / sd0 ** 2
        pm = (mu0 * prec_prior + believed * prec_data) / (prec_prior + prec_data)
        ps = math.sqrt(1 / (prec_prior + prec_data))
        post.append(dict(hands=N, se_observed=round(sd / math.sqrt(N / 100), 2),
                         post_mean=round(pm, 2), post_sd=round(ps, 2),
                         p_true_gt_0=round(1 - phi((0 - pm) / ps), 3),
                         p_true_ge_2=round(1 - phi((2 - pm) / ps), 3),
                         p_true_ge_believed=round(1 - phi((believed - pm) / ps), 3)))
    out["posterior_after_observing_believed"] = post
    return out


# ----------------------------------------------------------------------------
# 7. Configuraciones minimas viables
# ----------------------------------------------------------------------------
def build_min_viable():
    fp = FORMATS["regular"]
    sd = fp["sd"]
    rows, allrows = [], []
    for st in STAKES:
        for sc in ["pess", "base", "opt", "be"]:
            for rb in RAKEBACKS:
                e = eff_wr(st, sc, rb)
                cands = []
                for T in fp["tables"]:
                    for H in HOURS:
                        hands = T * fp["hph"] * H
                        mu = hands / 100 * e * BB[st] - COST
                        s = math.sqrt(hands / 100) * sd * BB[st]
                        p_pos = 1 - phi((0 - mu) / s)
                        p_t = 1 - phi((TARGET - mu) / s)
                        b5 = bi_for_ror(e, sd, 0.05)
                        ok = (mu >= TARGET and p_pos >= 0.60 and e > 0
                              and H / DAYS <= MAX_H_DAY and b5 < math.inf)
                        rec = dict(stake=st, scenario=sc, wr=wr_of(st, sc),
                                   rakeback=rb, eff_wr=round(e, 2), tables=T,
                                   hours_month=H, hours_day=round(H / DAYS, 2),
                                   hands_month=int(hands), exp_net=round(mu),
                                   p_month_pos=round(p_pos, 3),
                                   p_month_ge_target=round(p_t, 3),
                                   bi_ror5=None if b5 == math.inf else round(b5, 1),
                                   bankroll_usd_ror5=None if b5 == math.inf else round(b5 * 100 * BB[st]),
                                   bankroll_usd_ror1=None if b5 == math.inf else round(bi_for_ror(e, sd, 0.01) * 100 * BB[st]),
                                   viable=bool(ok))
                        allrows.append(rec)
                        if ok:
                            cands.append(rec)
                if cands:
                    cands.sort(key=lambda r: (r["hands_month"], r["tables"]))
                    rows.append(cands[0])
    return rows, allrows


# ----------------------------------------------------------------------------
# utilidades de salida
# ----------------------------------------------------------------------------
def write_csv(path, rows):
    if not rows:
        return
    keys = list(rows[0].keys())
    with open(path, "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=keys)
        w.writeheader()
        w.writerows(rows)


def md_table(headers, rows):
    s = "| " + " | ".join(headers) + " |\n"
    s += "|" + "|".join(["---"] * len(headers)) + "|\n"
    for r in rows:
        s += "| " + " | ".join(str(c) for c in r) + " |\n"
    return s


def money(x):
    return "n/a" if x is None else f"{x:,.0f}"


def pc(x, d=0):
    return f"{100 * x:.{d}f}%"


def hday(h):
    if h is None:
        return "inf."
    return f"{h:.1f}" + (" X" if h > MAX_H_DAY else "")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--quick", action="store_true", help="menos trayectorias (prueba)")
    ap.add_argument("--notes", default=DEFAULT_NOTES)
    args = ap.parse_args()
    t0 = time.time()
    rng = np.random.default_rng(SEED)
    NY = 2000 if args.quick else 10_000
    NR = 1000 if args.quick else 5_000
    NM = 1000 if args.quick else 5_000
    RH = 1_000_000
    outd = HERE
    pdir = os.path.join(outd, "plots")
    os.makedirs(pdir, exist_ok=True)

    params = dict(seed=SEED, stakes=STAKES, bb=BB, winrate=WINRATE,
                  rake_paid_bb100=RAKE_PAID, rakebacks=RAKEBACKS,
                  formats=FORMATS, hours=HOURS, days=DAYS, target=TARGET,
                  cost=COST, costs=COSTS, taxes=TAXES, max_h_day=MAX_H_DAY,
                  annual_paths=NY, ror_paths=NR, ror_horizon_hands=RH,
                  manage_paths=NM)
    json.dump(params, open(os.path.join(outd, "params.json"), "w"), indent=1)

    # 1
    req = build_required()
    write_csv(os.path.join(outd, "required_hands.csv"), req)
    print("1 ok", round(time.time() - t0))
    # 2
    mon = build_monthly(rng)
    write_csv(os.path.join(outd, "monthly_distribution.csv"), mon)
    print("2 ok", round(time.time() - t0))
    # 3
    ann, samples = [], {}
    sd = FORMATS["regular"]["sd"]
    hph = FORMATS["regular"]["hph"]
    annual_arrays = {}
    for st in ["NL10", "NL25", "NL50", "NL100"]:
        for sc in ["pess", "base", "opt"]:
            for rb in (0.0, 0.30):
                if rb == 0.0 and sc != "base":
                    continue
                for T, H in VOLUMES:
                    key = (st, sc, rb, T, H)
                    r, smp, a = sim_year(st, sc, rb, T * hph * H, sd, COST, 0.0,
                                         NY, rng, keep_paths=30)
                    r.update(tables=T, hours=H)
                    ann.append(r)
                    samples[key] = smp
                    annual_arrays[key] = a
                    print("  year", key, round(time.time() - t0))
    write_csv(os.path.join(outd, "annual_sim.csv"), ann)
    # sensibilidad impuestos (un caso)
    tax_rows = []
    for tax in TAXES:
        r, _, _ = sim_year("NL50", "base", 0.30, 6 * hph * 160, sd, COST, tax, NY, rng)
        r.update(tables=6, hours=160)
        tax_rows.append(r)
    write_csv(os.path.join(outd, "annual_sim_tax.csv"), tax_rows)
    print("3 ok", round(time.time() - t0))
    # 4
    reco = build_bankroll_reco()
    write_csv(os.path.join(outd, "bankroll_reco.csv"), reco)
    rorr = build_ror(rng, NR, RH)
    write_csv(os.path.join(outd, "ror.csv"), rorr)
    print("4 ok", round(time.time() - t0))
    man = build_manage(rng, NM)
    write_csv(os.path.join(outd, "movedown_sim.csv"), man)
    print("4b ok", round(time.time() - t0))
    # 5
    ident, ci = build_ident()
    write_csv(os.path.join(outd, "identification.csv"), ident)
    write_csv(os.path.join(outd, "identification_ci.csv"), ci)
    # 6
    unc = build_uncertainty(rng)
    unc_json = json.loads(json.dumps(
        {k: ([{kk: vv for kk, vv in c.items() if not kk.startswith("_")}
              for c in v] if k == "configs" else v) for k, v in unc.items()}))
    json.dump(unc_json, open(os.path.join(outd, "uncertainty.json"), "w"), indent=1)
    # 7
    mv, mv_all = build_min_viable()
    write_csv(os.path.join(outd, "min_viable.csv"), mv)
    write_csv(os.path.join(outd, "min_viable_all_grid.csv"), mv_all)
    print("5-7 ok", round(time.time() - t0))

    # ------------------------------------------------------------------ plots
    # sample paths
    fig, axs = plt.subplots(1, 3, figsize=(15, 4.2), sharey=False)
    for ax, key in zip(axs, [("NL25", "base", 0.3, 6, 160),
                             ("NL50", "base", 0.3, 6, 160),
                             ("NL100", "base", 0.3, 6, 160)]):
        smp = samples[key]
        for p in smp:
            ax.plot(range(1, 13), p, lw=0.8, alpha=0.6)
        ax.plot(range(1, 13), [np.median(smp[:, i]) for i in range(12)], "k--", lw=1.5,
                label="mediana de la muestra")
        ax.axline((0, 0), slope=12 * 0 + TARGET, color="r", ls=":", label="objetivo 1.300/mes")
        ax.set_title(f"{key[0]} base, RB30%, 6 mesas x 160 h (HIPOTETICO)", fontsize=9)
        ax.set_xlabel("mes"); ax.set_ylabel("USD neto acumulado")
        ax.legend(fontsize=7)
    fig.tight_layout(); fig.savefig(os.path.join(pdir, "sample_paths.png"), dpi=120); plt.close(fig)

    # distribucion mensual
    z = np.random.default_rng(1).standard_normal(200_000)
    fig, ax = plt.subplots(figsize=(8, 4.5))
    for st, T, H in [("NL25", 6, 160), ("NL50", 4, 120), ("NL50", 6, 160), ("NL100", 6, 160)]:
        h = T * hph * H
        mu = h / 100 * eff_wr(st, "base", 0.3) * BB[st] - COST
        s = math.sqrt(h / 100) * sd * BB[st]
        ax.hist(mu + s * z, bins=120, histtype="step", density=True,
                label=f"{st} {T}x{H}h (media {mu:,.0f})")
    ax.axvline(TARGET, color="r", ls=":"); ax.axvline(0, color="k", lw=0.6)
    ax.set_xlabel("USD neto mensual"); ax.set_title("Distribucion mensual (base, RB 30%) - HIPOTETICO")
    ax.legend(fontsize=8); fig.tight_layout()
    fig.savefig(os.path.join(pdir, "monthly_distribution.png"), dpi=120); plt.close(fig)

    # RoR
    fig, ax = plt.subplots(figsize=(7, 4.5))
    xs = np.arange(10, 121)
    for st in ["NL10", "NL25", "NL50", "NL100"]:
        e = eff_wr(st, "base", 0.0)
        ax.plot(xs, [ror_formula(e, sd, b) for b in xs], label=f"{st} base wr={e:g}")
    ax.axhline(0.05, color="k", ls=":"); ax.axhline(0.01, color="k", ls=":")
    ax.set_yscale("log"); ax.set_xlabel("buy-ins"); ax.set_ylabel("RoR (formula)")
    ax.set_title("Riesgo de ruina, sd=95, sin rakeback"); ax.legend(fontsize=8)
    fig.tight_layout(); fig.savefig(os.path.join(pdir, "ror_curves.png"), dpi=120); plt.close(fig)

    # incertidumbre
    fig, ax = plt.subplots(1, 2, figsize=(11, 4.2))
    c0 = unc["configs"][0]
    ax[0].hist(c0["_wr_true"], bins=100, density=True, color="C0", alpha=.7)
    ax[0].axvline(4, color="r", ls="--", label="creencia 4 bb/100")
    ax[0].axvline(0, color="k", lw=.6)
    ax[0].set_title("winrate verdadero ~ N(2,2)"); ax[0].set_xlabel("bb/100 neto de rake"); ax[0].legend()
    ax[1].hist(c0["_a_true"], bins=100, density=True, color="C1", alpha=.7)
    ax[1].axvline(12 * TARGET, color="r", ls=":", label="objetivo anual 15.600")
    ax[1].axvline(c0["exp_annual_believed"], color="g", ls="--", label="esperado si wr=4")
    ax[1].set_title("NL25, RB30%, 72k manos/mes: ingreso anual"); ax[1].set_xlabel("USD neto anual")
    ax[1].legend(fontsize=8)
    fig.tight_layout(); fig.savefig(os.path.join(pdir, "uncertainty.png"), dpi=120); plt.close(fig)

    # identificacion
    fig, ax = plt.subplots(figsize=(7, 4.2))
    w = np.linspace(0.5, 10, 100)
    for s_ in SD_RANGE:
        ax.plot(w, (1.96 * s_ / w) ** 2 * 100, label=f"sd={int(s_)}")
    ax.set_yscale("log"); ax.set_xlabel("winrate observado (bb/100)")
    ax.set_ylabel("manos para IC95% > 0"); ax.legend(); ax.grid(alpha=.3)
    fig.tight_layout(); fig.savefig(os.path.join(pdir, "identification.png"), dpi=120); plt.close(fig)

    # ------------------------------------------------------------------ notas
    notes = build_notes(req, mon, ann, tax_rows, reco, rorr, man, ident, ci,
                        unc, mv, params)
    os.makedirs(os.path.dirname(args.notes), exist_ok=True)
    with open(args.notes, "w", encoding="utf-8") as f:
        f.write(notes)
    print("done", round(time.time() - t0), "s ->", args.notes)


# ----------------------------------------------------------------------------
def build_notes(req, mon, ann, tax_rows, reco, rorr, man, ident, ci, unc, mv, params):
    L = []
    A = L.append
    A("# Simulaciones de rentabilidad - NLHE 6-max cash online (objetivo USD 1.300 netos/mes)\n")
    A("> **AVISO: todos los resultados son HIPOTETICOS.** Salen de un modelo con supuestos "
      "explicitos (no de datos propios ni de resultados demostrados). Los winrates, el rake "
      "pagado y el rakeback son supuestos informados por datos de comunidad que se afinaran. "
      "Reproducible: `simulations/poker_income_sim.py` (semilla fija 20261219). "
      "Salidas numericas: CSV/JSON en `simulations/`; graficos en `simulations/plots/`.\n")

    A("## 0. Supuestos y tipo de fuente\n")
    rows = [
        ("Resultado por bloque de 100 manos", "Normal(media = winrate efectivo, sd)", "Supuesto de modelado (aproximacion habitual en literatura; ignora curtosis y colas pesadas)"),
        ("Desviacion estandar", "regular 6-max 95 bb/100 (rango 85-105); fast-fold 105", "Literatura/comunidad (rangos tipicos); valor puntual = supuesto"),
        ("Bloques independientes", "Sin autocorrelacion, sin tilt, sin cambios de nivel", "Supuesto"),
        ("Winrates (neto de rake, antes de RB)", "NL2-5: 2/5/8; NL10: 1.5/4/7; NL25: 1/3/5; NL50: 0.5/2.5/4; NL100: 0/2/3.5; NL200: -0.5/1.5/3 (pes/base/opt) + break-even 0", "Supuesto informado por datos de comunidad, a refinar"),
        ("Rake pagado (bb/100)", "NL2-NL10 12.5; NL25 9; NL50 7; NL100 5.5; NL200 4.5", "Supuesto (puntos medios de los rangos indicados; sitios con rake pesado)"),
        ("Rakeback", "0%, 15%, 30% del rake pagado; winrate efectivo = winrate + RB x rake pagado", "Supuesto (depende del sitio/programa; no verificado)"),
        ("Volumen", "regular 75 manos/h/mesa; fast-fold 220 manos/h/mesa-equivalente; 2/4/6 mesas (fast-fold 1/2/3); 80/120/160 h/mes; 22 dias", "Supuesto (rangos habituales)"),
        ("Costos fijos", "USD 100/mes base (rango 50-250)", "Supuesto"),
        ("Impuestos", "0% / 15% / 35% sobre el beneficio mensual positivo (sin compensar perdidas entre meses)", "Supuesto simplificado; NO es asesoramiento fiscal"),
        ("Objetivo", "USD 1.300 netos/mes (despues de costos, e impuestos si aplica) = USD 15.600/ano", "Dado"),
        ("Bloque de simulacion / semilla", "100 manos; numpy default_rng(20261219)", "Tecnico"),
        ("Riesgo de ruina", "RoR = exp(-2 * wr * B / sd^2), wr y sd por 100 manos, B en bb (1 buy-in = 100bb); sin costos ni retiros", "Literatura (formula estandar de movimiento browniano con deriva)"),
        ("Horas necesarias para identificar winrate", "manos = (1,96 * sd / wr)^2 * 100", "Literatura (IC normal)"),
        ("Move-down", "baja un limite si < 25 buy-ins del limite actual; sube si >= 75; ruina = bankroll < USD 2; retiro opcional del excedente sobre 30 BI", "Supuesto (regla de ejemplo)"),
        ("Winrate al cambiar de limite", "se usan los winrates del escenario para cada limite (en bb/100)", "Supuesto"),
        ("No modelado", "bonos/promos, variacion de rake por sitio, comisiones de retiro/FX, mejora o deterioro de habilidad, game selection, dias sin jugar, riesgo de plataforma/cuenta", "Limitacion"),
    ]
    A(md_table(["Parametro", "Valor", "Tipo de fuente"], rows))

    # ---------------------------------------------------------------- 1
    A("\n## 1. Manos mensuales requeridas para USD 1.300 netos ESPERADOS\n")
    A("Formula: manos = (1.300/(1-impuesto) + costos) / (winrate efectivo x bb) x 100. "
      "Costos USD 100, impuesto 0%, formato regular (75 manos/h/mesa). "
      "Horas/dia = manos / (mesas x 75) / 22. **X** = inviable (> 10 h/dia). "
      "`inf.` = sin esperanza positiva. wr ef. = winrate + RB x rake pagado (bb/100).\n")
    rr = [r for r in req if r["format"] == "regular" and r["cost"] == COST and r["tax"] == 0.0]
    rows = []
    for r in rr:
        rows.append((r["stake"], SCEN_ES[r["scenario"]], r["wr"], pc(r["rakeback"]),
                     r["eff_wr"], money(r["req_hands"]) if r["req_hands"] else "inf.",
                     hday(r["hday_2t"]), hday(r["hday_4t"]), hday(r["hday_6t"])))
    A(md_table(["Limite", "Escenario", "wr", "RB", "wr ef.", "Manos/mes", "h/dia 2 mesas", "h/dia 4", "h/dia 6"], rows))
    A("\nSensibilidad a costos e impuestos (escenario **base**, RB 30%, manos/mes requeridas):\n")
    rows = []
    for st in STAKES:
        row = [st]
        for cost in COSTS:
            for tax in TAXES:
                r = [x for x in req if x["format"] == "regular" and x["stake"] == st
                     and x["scenario"] == "base" and x["rakeback"] == 0.30
                     and x["cost"] == cost and x["tax"] == tax][0]
                row.append(money(r["req_hands"]) if r["req_hands"] else "inf.")
        rows.append(row)
    hd = ["Limite"] + [f"c{int(c)}/t{int(t*100)}%" for c in COSTS for t in TAXES]
    A(md_table(hd, rows))
    A("\nFast-fold (sd 105, 220 manos/h por mesa-equivalente): ver `required_hands.csv` "
      "(columnas `hday_1t`, `hday_2t`, `hday_3t` con format=fastfold). Las manos requeridas "
      "no cambian con el formato; cambia el tiempo y la varianza.\n")

    # ---------------------------------------------------------------- 2
    A("\n## 2. Distribucion del ingreso mensual (neto, tras costos USD 100; impuesto 0%)\n")
    A("Media/sd/percentiles de 400.000 meses simulados. P(>=1.300) y P(<0) = probabilidad de un mes dado. "
      "Volumen A = 4 mesas x 120 h (36.000 manos); B = 6 mesas x 160 h (72.000 manos).\n")
    rows = []
    for r in mon:
        rows.append((r["stake"], SCEN_ES[r["scenario"]], pc(r["rakeback"]),
                     "A" if r["tables"] == 4 else "B", f"{r['hands']:,}",
                     money(r["tax0_mean"]), money(r["tax0_sd"]), money(r["tax0_p10"]),
                     money(r["tax0_p50"]), money(r["tax0_p90"]),
                     pc(r["tax0_p_ge_target"]), pc(r["tax0_p_neg"]),
                     pc(r["tax15_p_ge_target"])))
    A(md_table(["Limite", "Esc.", "RB", "Vol.", "Manos", "Media", "SD", "P10", "P50", "P90",
                "P(>=1300)", "P(<0)", "P(>=1300) con imp. 15%"], rows))

    # ---------------------------------------------------------------- 3
    A("\n## 3. Simulacion de 12 meses (%s trayectorias por caso)\n" % f"{params['annual_paths']:,}")
    A("Meta anual = USD 15.600. Drawdown en buy-ins (100 bb) sobre la serie de resultados "
      "en bb (con RB). Racha sin maximos = mayor tramo (manos) sin superar el maximo previo "
      "del bankroll. Peor mes = minimo de los 12 meses netos de costos.\n")
    rows = []
    for r in ann:
        rows.append((r["stake"], SCEN_ES[r["scenario"]], pc(r["rakeback"]),
                     f"{r['tables']}x{r['hours']}h", money(r["annual_mean"]),
                     money(r["annual_p10"]), money(r["annual_p90"]),
                     pc(r["p_annual_ge_target"]), pc(r["p_annual_neg"]),
                     money(r["worst_month_p50"]), money(r["worst_month_p10"]),
                     pc(r["p_any_neg_month"]),
                     f"{r['dd_bi_p50']:.0f} / {r['dd_bi_p90']:.0f}",
                     f"{r['stretch_hands_p50']/1000:.0f}k / {r['stretch_hands_p90']/1000:.0f}k"))
    A(md_table(["Limite", "Esc.", "RB", "Vol.", "Anual medio", "P10", "P90",
                "P(anual>=15.6k)", "P(anual<0)", "Peor mes P50", "Peor mes P10",
                "P(>=1 mes<0)", "DD max BI (P50/P90)", "Racha s/ maximo manos (P50/P90)"], rows))
    A("\nEfecto de impuestos (NL50 base, RB 30%, 6x160h):\n")
    rows = [(pc(r["tax"]), money(r["annual_mean"]), money(r["annual_p10"]),
             pc(r["p_annual_ge_target"]), pc(r["p_any_neg_month"])) for r in tax_rows]
    A(md_table(["Impuesto", "Anual medio", "P10", "P(anual>=15.6k)", "P(>=1 mes<0)"], rows))

    # ---------------------------------------------------------------- 4
    A("\n## 4. Bankroll y riesgo de ruina\n")
    A("### 4.1 Buy-ins recomendados (formula, sd = 95, infinito horizonte, sin retiros)\n")
    rows = []
    for r in reco:
        rows.append((r["stake"], SCEN_ES[r["scenario"]], pc(r["rakeback"]), r["eff_wr"],
                     "inf." if r["bi_ror5"] is None else r["bi_ror5"],
                     "inf." if r["bi_ror1"] is None else r["bi_ror1"],
                     money(r["usd_ror5"]), money(r["usd_ror1"])))
    A(md_table(["Limite", "Esc.", "RB", "wr ef.", "BI RoR<5%", "BI RoR<1%", "USD RoR<5%", "USD RoR<1%"], rows))
    A("\n### 4.2 RoR por bankroll: formula vs simulacion (horizonte 1.000.000 manos, %s trayectorias)\n" % f"{params['ror_paths']:,}")
    A("La simulacion (horizonte finito de 1M manos) coincide con la formula (horizonte infinito) salvo ruido Monte Carlo y diferencias menores en casos de bajo winrate.\n")
    rows = []
    keyed = {}
    for r in rorr:
        keyed.setdefault((r["stake"], r["scenario"], r["rakeback"]), []).append(r)
    for (st, sc, rb), lst in keyed.items():
        if sc != "base" and not (sc == "pess" and st in ("NL25", "NL50")):
            continue
        row = [st, SCEN_ES[sc], pc(rb), lst[0]["eff_wr"]]
        for r in lst:
            row.append(f"{r['ror_formula']*100:.1f} / {r['ror_sim']*100:.1f}")
        rows.append(row)
    A(md_table(["Limite", "Esc.", "RB", "wr ef."] + [f"{b} BI (f/s %)" for b in BANKROLL_BI], rows))
    A("\n(Formato 'formula / simulacion' en %. Tabla completa en `ror.csv`.)\n")
    A("\n### 4.3 Regla move-down y retiros (NL25/NL50, RB 30%%, 72.000 manos/mes, 12 meses, %s trayectorias)\n" % f"{params['manage_paths']:,}")
    A("Move-down: baja un limite si el bankroll < 25 BI del limite actual; sube (hasta el limite inicial) si >= 75 BI. "
      "Ruina = bankroll < USD 2. 'Retiro' = se retira hasta USD 1.300/mes solo del excedente sobre 30 BI del limite actual "
      "(tras pagar costos USD 100/mes del bankroll).\n")
    rows = []
    for r in man:
        rows.append((r["stake"], SCEN_ES[r["scenario"]], f"{r['start_bi']} BI (${r['start_bankroll']:,.0f})",
                     r["variant"], pc(r["p_ruin"], 1), pc(r["p_ever_moved_down"]),
                     money(r["final_bankroll_p10"]), money(r["final_bankroll_p50"]),
                     money(r["withdrawn_mean"]), money(r["withdrawn_p10"]),
                     pc(r["p_withdrawn_ge_annual"])))
    A(md_table(["Limite", "Esc.", "Bankroll inicial", "Variante", "P(ruina 12m)", "P(bajo alguna vez)",
                "Bankroll final P10", "P50", "Retirado medio", "Retirado P10", "P(retirar>=15.6k)"], rows))

    # ---------------------------------------------------------------- 5
    A("\n## 5. Identificacion estadistica del winrate\n")
    A("Manos necesarias para que el IC95% (bilateral) del winrate observado excluya 0, tomando el winrate "
      "observado como verdadero: n = (1,96 sd / wr)^2 x 100. Tambien se muestra la version unilateral 90% (z=1,645).\n")
    rows = []
    for r in ident:
        rows.append((r["observed_wr"],
                     *[f"{r[f'hands_95_sd{int(s)}']:,}" for s in SD_RANGE],
                     *[f"{r[f'hands_90onesided_sd{int(s)}']:,}" for s in SD_RANGE]))
    A(md_table(["wr obs. (bb/100)", "n sd85", "n sd95", "n sd105",
                "n uni 90% sd85", "sd95", "sd105"], rows))
    A("\nSemiancho del IC95% del winrate segun manos jugadas (bb/100):\n")
    rows = [(f"{r['hands']:,}", *[r[f"ci95_halfwidth_sd{int(s)}"] for s in SD_RANGE]) for r in ci]
    A(md_table(["Manos", "sd 85", "sd 95", "sd 105"], rows))

    # ---------------------------------------------------------------- 6
    A("\n## 6. Incertidumbre en el winrate verdadero (sobreestimar la habilidad)\n")
    A(f"Escenario: el jugador cree que es un ganador de {unc['believed_wr']:g} bb/100 (neto de rake), pero el winrate "
      f"verdadero ~ Normal(media {unc['true_wr_prior']['mean']:g}, sd {unc['true_wr_prior']['sd']:g}). "
      f"P(verdadero<0) = {pc(unc['p_true_lt_0'],1)}; P(<1) = {pc(unc['p_true_lt_1'],1)}; "
      f"P(<2) = {pc(unc['p_true_lt_2'],1)}; P(< 4) = {pc(unc['p_true_lt_believed'],1)}. "
      "Volumen 72.000 manos/mes, 12 meses, costos USD 100.\n")
    rows = []
    for c in unc["configs"]:
        rows.append((c["stake"], pc(c["rakeback"]), money(c["exp_annual_believed"]),
                     money(c["exp_annual_uncertain"]), money(c["p10_annual_uncertain"]),
                     money(c["p90_annual_uncertain"]),
                     pc(c["p_annual_ge_target_believed"]), pc(c["p_annual_ge_target_uncertain"]),
                     pc(c["p_annual_neg_believed"]), pc(c["p_annual_neg_uncertain"]),
                     pc(c["p_month_ge_target_believed"]), pc(c["p_month_ge_target_uncertain"])))
    A(md_table(["Limite", "RB", "Anual esp. (cree 4)", "Anual esp. (incierto)", "P10 inc.", "P90 inc.",
                "P(anual>=15.6k) cree", "inc.", "P(anual<0) cree", "inc.",
                "P(mes>=1300) cree", "inc."], rows))
    A("\nActualizacion bayesiana: prior Normal(2, 2) y observado 4 bb/100 tras N manos "
      "(sd 95):\n")
    rows = [(f"{p['hands']:,}", p["se_observed"], p["post_mean"], p["post_sd"], p["p_true_gt_0"],
             p["p_true_ge_2"], p["p_true_ge_believed"])
            for p in unc["posterior_after_observing_believed"]]
    A(md_table(["Manos", "Error est. observado", "Media posterior", "SD posterior",
                "P(wr>0)", "P(wr>=2)", "P(wr>=4)"], rows))

    # ---------------------------------------------------------------- 7
    A("\n## 7. Configuraciones minimas viables\n")
    A("Criterios: esperado >= USD 1.300 netos (costos 100, impuesto 0%), P(mes>0) >= 60%, "
      "<= 10 h/dia, y bankroll con RoR < 5% (formula, usando wr efectivo con RB; "
      "columna de RoR<1% como referencia). Para cada (limite, escenario, RB) se elige la "
      "combinacion mesas x horas con menos manos. Solo aparecen las combinaciones que cumplen.\n")
    rows = []
    for r in mv:
        rows.append((r["stake"], SCEN_ES[r["scenario"]], r["wr"], pc(r["rakeback"]), r["tables"],
                     f"{r['hours_month']} ({r['hours_day']})", f"{r['hands_month']:,}",
                     money(r["exp_net"]), pc(r["p_month_pos"]), pc(r["p_month_ge_target"]),
                     r["bi_ror5"], money(r["bankroll_usd_ror5"]), money(r["bankroll_usd_ror1"])))
    A(md_table(["Limite", "Esc.", "wr", "RB", "Mesas", "h/mes (h/dia)", "Manos/mes", "Esperado neto",
                "P(mes>0)", "P(mes>=1300)", "BI RoR<5%", "Bankroll USD RoR<5%", "USD RoR<1%"], rows))
    A("\nNinguna combinacion de NL2-NL25 ni del escenario pesimista cumple los criterios en la grilla (2/4/6 mesas x 80/120/160 h). "
      "Lista completa de la grilla evaluada: `min_viable_all_grid.csv`. Nota: el bankroll usa el winrate efectivo con RB, por lo que depende del supuesto de rakeback.\n")

    A("\n## 8. Graficos\n")
    for f_, d in [("sample_paths.png", "trayectorias de ejemplo"), ("monthly_distribution.png", "distribucion mensual"),
                  ("ror_curves.png", "curvas de RoR"), ("uncertainty.png", "incertidumbre del winrate"),
                  ("identification.png", "manos para identificar el winrate")]:
        A(f"- `simulations/plots/{f_}`: {d}")
    cf = os.path.join(HERE, "conclusiones_es.md")
    if os.path.exists(cf):
        A("\n" + open(cf, encoding="utf-8").read() + "\n")
    A("\n## Limitaciones\n")
    A("- Modelo normal con bloques independientes: subestima colas y rachas reales (tilt, cambios de nivel, varianza de rake, bonos).\n"
      "- Los winrates y el rake pagado son supuestos; los resultados cambian de forma casi proporcional con ellos. "
      "Cualquier conclusion debe re-evaluarse con datos propios reales (muestra grande, ver seccion 5).\n"
      "- RoR por formula ignora costos fijos, retiros y que el winrate puede variar con el limite.\n"
      "- Impuestos: modelo simplificado, no asesoramiento fiscal.\n")
    return "\n".join(L)


if __name__ == "__main__":
    main()
