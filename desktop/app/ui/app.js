/* ==========================================================================
   Poketext RTA — Interactive Web MVP Dashboard Controller (Zero-CDN)
   ========================================================================== */

(() => {
  "use strict";

  // --------------------------------------------------------------------------
  // Constants & Domain Dictionaries
  // --------------------------------------------------------------------------
  const RANKS_DESC = ["A", "K", "Q", "J", "T", "9", "8", "7", "6", "5", "4", "3", "2"];

  const SUIT_META = {
    s: { sym: "♠", cls: "suit-s" },
    h: { sym: "♥", cls: "suit-h" },
    d: { sym: "♦", cls: "suit-d" },
    c: { sym: "♣", cls: "suit-c" },
  };

  const ARCHETYPE_ORDER = ["GTO_Reg", "TAG", "LAG", "Nit", "Loose_Passive", "Maniac"];

  const ARCHETYPE_STYLE = {
    GTO_Reg: { label: "GTO Reg", color: "#38bdf8", pill: "pill-cyan" },
    TAG: { label: "TAG", color: "#10b981", pill: "pill-emerald" },
    LAG: { label: "LAG", color: "#f59e0b", pill: "pill-amber" },
    Nit: { label: "Nit", color: "#94a3b8", pill: "pill-neutral" },
    Loose_Passive: { label: "Loose Passive", color: "#2dd4bf", pill: "pill-emerald" },
    Maniac: { label: "Maniac", color: "#ef4444", pill: "pill-crimson" },
  };

  const TABLE_FORMAT_META = {
    heads_up: { label: "HU", cls: "pill-cyan", title: "Formato de mesa: Heads-Up (2J)" },
    hu: { label: "HU", cls: "pill-cyan", title: "Formato de mesa: Heads-Up (2J)" },
    nlhe_hu: { label: "HU", cls: "pill-cyan", title: "Formato de mesa: Heads-Up (2J)" },
    "6max": { label: "6-Max", cls: "pill-emerald", title: "Formato de mesa: 6-Max (3–6J)" },
    "6-max": { label: "6-Max", cls: "pill-emerald", title: "Formato de mesa: 6-Max (3–6J)" },
    nlhe_6max: { label: "6-Max", cls: "pill-emerald", title: "Formato de mesa: 6-Max (3–6J)" },
    full_ring: { label: "Full Ring", cls: "pill-amber", title: "Formato de mesa: Full Ring (7–9J)" },
    "9max": { label: "Full Ring", cls: "pill-amber", title: "Formato de mesa: Full Ring (7–9J)" },
    nlhe_9max: { label: "Full Ring", cls: "pill-amber", title: "Formato de mesa: Full Ring (7–9J)" },
  };

  const CANONICAL_NODE_LABELS = {
    preflop_rfi: "Preflop RFI",
    preflop_vs_open: "Preflop vs Open",
    preflop_vs_3bet: "Preflop vs 3-Bet",
    flop_cbet: "Flop C-Bet",
    flop_vs_cbet: "Flop vs C-Bet",
    turn_barrel: "Turn Barrel",
    turn_vs_bet: "Turn vs Bet",
    river_bet: "River Bet",
    river_vs_bet: "River vs Bet",
  };

  const SIZING_BUCKET_LABELS = {
    small: "Small (<35% pot)",
    medium: "Medium (35–65% pot)",
    large: "Large (65–110% pot)",
    overbet: "Overbet (>110% pot)",
  };

  const ENGINE_TIER_LABELS = {
    preflop_lookup: "Preflop Lookup",
    flop_depth_limited_dcfr: "Flop DCFR+ Iso",
    turn_depth_limited_dcfr: "Turn DCFR+ 4-Card",
    // Tier ids the Rust engine currently emits for the same solvers (see reports/track_f_app_e2e.md).
    dcfr_flop_solver: "Flop DCFR+ Iso",
    dcfr_turn_solver: "Turn DCFR+ 4-Card",
    equity_fallback: "Equity Fallback",
    dcfr_river_solver: "River DCFR+ Exacto",
    external_postflop_solver: "Solver Externo",
    multiway_fallback: "Multiway Equity",
    baseline_fallback: "Equity Fallback",
  };

  const SPOT_PRESETS = {
    clairvoyance: {
      board: "AsKd7c2s9h",
      oop: "AA,KK,99,77,76s,65s,54s",
      ip: "QQ,JJ,TT,AKs,AQs,AQo,KQs",
      pot: 20,
      stack: 40,
      acting: 0,
      bets: "0.5, 1.0",
      rakePct: 0,
      rakeCap: 0,
      iters: 250,
    },
    river_rake: {
      board: "QhJd8c4s2d",
      oop: "QQ,JJ,88,44,AQs,KQs,T9s,76s,65s",
      ip: "AA,KK,AQo,KQo,QJs,JTs,TT,99",
      pot: 24,
      stack: 60,
      acting: 0,
      bets: "0.5, 1.0",
      rakePct: 5,
      rakeCap: 3,
      iters: 250,
    },
    turn_exact: {
      board: "KsQh7d3c",
      oop: "KK,QQ,77,KQs,AKs,AQs,JTs,T9s,98s",
      ip: "AA,JJ,TT,AKo,AQo,KJs,QJs,A7s",
      pot: 18,
      stack: 54,
      acting: 0,
      bets: "0.5, 1.0",
      rakePct: 5,
      rakeCap: 3,
      iters: 200,
    },
    flop_iso: {
      board: "AsKd7c",
      oop: "AA,KK,77,AKs,AQs,KQs,QJs,JTs,T9s,98s",
      ip: "QQ,JJ,TT,99,AKo,AQo,AJs,KJs,QTs",
      pot: 12,
      stack: 60,
      acting: 0,
      bets: "0.33, 0.75",
      rakePct: 5,
      rakeCap: 3,
      iters: 180,
    },
  };

  const BIAS_PRESETS = {
    neutral: { fold: 0.40, call: 0.45, raise: 0.15, p: 0.0 },
    nit: { fold: 0.80, call: 0.20, raise: 0.00, p: 0.50 },
    station: { fold: 0.15, call: 0.80, raise: 0.05, p: 0.50 },
    maniac: { fold: 0.10, call: 0.40, raise: 0.50, p: 0.50 },
  };

  const SUITS_ORDER = ["s", "h", "d", "c"];

  const CONTROLLER_META = {
    human: { label: "Humano", short: "HUM", cls: "ctrl-hero" },
    manual: { label: "Manual (Mesa Real)", short: "MAN", cls: "ctrl-manual" },
    ai_rta: { label: "IA Poketext RTA", short: "RTA", cls: "ctrl-rta" },
    bot_tag: { label: "Bot TAG", short: "TAG", cls: "ctrl-bot" },
    bot_lag: { label: "Bot LAG", short: "LAG", cls: "ctrl-bot" },
    bot_calling_station: { label: "Bot Calling Station", short: "CS", cls: "ctrl-bot" },
    bot_nit: { label: "Bot Nit", short: "NIT", cls: "ctrl-bot" },
    bot_tilt: { label: "Bot Tilt / Drift", short: "TILT", cls: "ctrl-bot" },
  };

  const CONTROLLER_OPTIONS_ORDER = [
    "human",
    "manual",
    "ai_rta",
    "bot_tag",
    "bot_lag",
    "bot_calling_station",
    "bot_nit",
    "bot_tilt",
  ];

  const POSITION_TABLES = {
    2: ["BTN", "BB"],
    3: ["BTN", "SB", "BB"],
    4: ["BTN", "SB", "BB", "CO"],
    5: ["BTN", "SB", "BB", "HJ", "CO"],
    6: ["BTN", "SB", "BB", "UTG", "HJ", "CO"],
    7: ["BTN", "SB", "BB", "UTG", "LJ", "HJ", "CO"],
    8: ["BTN", "SB", "BB", "UTG", "UTG+1", "LJ", "HJ", "CO"],
    9: ["BTN", "SB", "BB", "UTG", "UTG+1", "MP", "LJ", "HJ", "CO"],
  };

  // Clockwise ellipse coordinates [x%, y%] starting at Hero (rel = 0, bottom-center)
  const OVAL_SEAT_COORDS = {
    2: [[50, 88], [50, 12]],
    3: [[50, 88], [14, 24], [86, 24]],
    4: [[50, 88], [11, 50], [50, 12], [89, 50]],
    5: [[50, 89], [12, 62], [26, 14], [74, 14], [88, 62]],
    6: [[50, 89], [11, 68], [11, 28], [50, 11], [89, 28], [89, 68]],
    7: [[50, 89], [14, 76], [10, 38], [32, 11], [68, 11], [90, 38], [86, 76]],
    8: [[50, 90], [17, 81], [9, 50], [17, 19], [50, 10], [83, 19], [91, 50], [83, 81]],
    9: [[50, 90], [18, 83], [9, 56], [13, 24], [35, 10], [65, 10], [87, 24], [91, 56], [82, 83]],
  };

  const CUSTOM_FALLBACK_PRESETS = {
    live_6max_autopilot: {
      name: "6-Max En Vivo (Bot Simulador Continuo + RTA)",
      small_blind: 0.5,
      big_blind: 1.0,
      ante: 0.0,
      straddle: false,
      rake_pct: 0.05,
      rake_cap_bb: 3.0,
      deck_mode: "auto",
      step_mode: true,
      advisor_enabled: true,
      auto_top_up: false,
      button_seat: 0,
      hero_seat: 0,
      seats: [
        { player_id: "Human_Hero", controller: "human", stack_bb: 100.0 },
        { player_id: "Poketext_RTA", controller: "ai_rta", stack_bb: 120.0 },
        { player_id: "LAG_Baseline", controller: "bot_lag", stack_bb: 150.0 },
        { player_id: "CallingStation_Baseline", controller: "bot_calling_station", stack_bb: 75.0 },
        { player_id: "TAG_Baseline", controller: "bot_tag", stack_bb: 105.0 },
        { player_id: "Nit_Baseline", controller: "bot_nit", stack_bb: 90.0 },
      ],
    },
    hu_100bb: {
      name: "Heads-Up 100bb (Humano vs Poketext RTA)",
      small_blind: 0.5,
      big_blind: 1.0,
      ante: 0.0,
      straddle: false,
      rake_pct: 0.05,
      rake_cap_bb: 3.0,
      deck_mode: "auto",
      advisor_enabled: true,
      auto_top_up: false,
      button_seat: 0,
      hero_seat: 0,
      seats: [
        { player_id: "Human_Hero", controller: "human", stack_bb: 100.0 },
        { player_id: "Poketext_RTA", controller: "ai_rta", stack_bb: 100.0 },
      ],
    },
    sixmax_mixed: {
      name: "6-Max Cash Mixto (Stacks Variados + 5% Rake)",
      small_blind: 0.5,
      big_blind: 1.0,
      ante: 0.0,
      straddle: false,
      rake_pct: 0.05,
      rake_cap_bb: 3.0,
      deck_mode: "auto",
      advisor_enabled: true,
      auto_top_up: false,
      button_seat: 0,
      hero_seat: 0,
      seats: [
        { player_id: "Human_Hero", controller: "human", stack_bb: 100.0 },
        { player_id: "Poketext_RTA", controller: "ai_rta", stack_bb: 120.0 },
        { player_id: "LAG_Baseline", controller: "bot_lag", stack_bb: 150.0 },
        { player_id: "CallingStation_Baseline", controller: "bot_calling_station", stack_bb: 65.0 },
        { player_id: "TAG_Baseline", controller: "bot_tag", stack_bb: 100.0 },
        { player_id: "Nit_Baseline", controller: "bot_nit", stack_bb: 85.0 },
      ],
    },
    sixmax_manual: {
      name: "6-Max 100% Manual (Simulador de Mesa Real)",
      small_blind: 0.5,
      big_blind: 1.0,
      ante: 0.0,
      straddle: false,
      rake_pct: 0.05,
      rake_cap_bb: 3.0,
      deck_mode: "manual",
      advisor_enabled: true,
      auto_top_up: false,
      button_seat: 0,
      hero_seat: 0,
      seats: [
        { player_id: "Hero_MesaReal", controller: "human", stack_bb: 100.0 },
        { player_id: "Jugador_SB", controller: "manual", stack_bb: 100.0 },
        { player_id: "Jugador_BB", controller: "manual", stack_bb: 115.0 },
        { player_id: "Jugador_UTG", controller: "manual", stack_bb: 95.0 },
        { player_id: "Jugador_HJ", controller: "manual", stack_bb: 140.0 },
        { player_id: "Jugador_CO", controller: "manual", stack_bb: 80.0 },
      ],
    },
    ninemax_fullring: {
      name: "9-Max Full Ring (100bb + Ante 0.1bb)",
      small_blind: 0.5,
      big_blind: 1.0,
      ante: 0.1,
      straddle: false,
      rake_pct: 0.05,
      rake_cap_bb: 3.0,
      deck_mode: "auto",
      advisor_enabled: true,
      auto_top_up: false,
      button_seat: 0,
      hero_seat: 0,
      seats: [
        { player_id: "Human_Hero", controller: "human", stack_bb: 100.0 },
        { player_id: "Poketext_RTA", controller: "ai_rta", stack_bb: 100.0 },
        { player_id: "TAG_Baseline", controller: "bot_tag", stack_bb: 110.0 },
        { player_id: "Nit_Baseline", controller: "bot_nit", stack_bb: 90.0 },
        { player_id: "CallingStation_Baseline", controller: "bot_calling_station", stack_bb: 55.0 },
        { player_id: "LAG_Baseline", controller: "bot_lag", stack_bb: 160.0 },
        { player_id: "Reg_MP", controller: "bot_tag", stack_bb: 100.0 },
        { player_id: "Loose_LJ", controller: "bot_calling_station", stack_bb: 75.0 },
        { player_id: "Agro_CO", controller: "bot_lag", stack_bb: 125.0 },
      ],
    },
  };

  // --------------------------------------------------------------------------
  // Application State
  // --------------------------------------------------------------------------
  const state = {
    activeTab: "table",
    metrics: null,
    study: {
      dirty: true, // the journal changed since it was last rendered
      reviews: [],
      source: "",
      importing: false,
    },
    table: {
      session: null,
      sessionId: null,
      lastHumanId: "Human_Pro",
      sessionNetBb: 0,
      handsCompleted: 0,
      countedHandKey: null,
      busy: false,
      betAction: null,
    },
    custom: {
      studySourceRef: "",
      initialized: false,
      busy: false,
      stepping: false,
      presets: null,
      knownPlayers: [],
      session: null,
      betAction: null,
      sim: {
        running: false,
        timerId: null,
        speedMs: 750,
        autoNext: true,
        generation: 0,
      },
      sync: {
        enabled: false,
        timerId: null,
        inFlight: false,
        lastVersion: -1,
      },
      sessionsList: [],
      builderOpen: false,
      builderSeats: [
        { player_id: "Human_Hero", controller: "human", stack_bb: 100, hole_cards: "" },
        { player_id: "Poketext_RTA", controller: "ai_rta", stack_bb: 120, hole_cards: "" },
        { player_id: "LAG_Baseline", controller: "bot_lag", stack_bb: 150, hole_cards: "" },
        { player_id: "CallingStation_Baseline", controller: "bot_calling_station", stack_bb: 75, hole_cards: "" },
        { player_id: "TAG_Baseline", controller: "bot_tag", stack_bb: 105, hole_cards: "" },
        { player_id: "Nit_Baseline", controller: "bot_nit", stack_bb: 90, hole_cards: "" },
      ],
      builderBtnSeat: 0,
      builderHeroSeat: 0,
      inlinePicker: {
        key: null,
        selected: [],
        sdActiveSeat: null,
        sdSeatCards: {},
      },
      seatModal: {
        open: false,
        seatIdx: null,
        cards: [],
        cardsDirty: false,
      },
      pickerModal: {
        open: false,
        title: "",
        subtitle: "",
        allowedCounts: [2],
        maxCards: 2,
        disabledCards: new Set(),
        selected: [],
        onConfirm: null,
      },
    },
    solver: {
      busy: false,
      initialized: false,
      lastResult: null,
      pinnedKey: null,
      hoveredKey: null,
      cellMap: new Map(),
      activeBias: "neutral",
    },
    players: {
      roster: [],
      selectedId: null,
      detail: null,
      pool: null,
    },
    bench: {
      busy: false,
      history: [],
      selectedRunId: null,
      timerHandle: null,
      startedAt: 0,
    },
  };

  // --------------------------------------------------------------------------
  // DOM & Formatting Helpers
  // --------------------------------------------------------------------------
  const $ = (id) => document.getElementById(id);

  function escapeHtml(val) {
    return String(val ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }
  const esc = escapeHtml;

  // Markup last written by patchHtml / patchList. Only for elements nothing else writes to.
  const writtenHtml = new WeakMap();

  /** Set innerHTML unless the element already shows exactly this markup. */
  function patchHtml(el, html) {
    if (writtenHtml.get(el) === html) return;
    el.innerHTML = html;
    writtenHtml.set(el, html);
  }

  /** Like patchHtml for a list of items with one root element each: only changed items are replaced. */
  function patchList(el, items) {
    let prev = writtenHtml.get(el);
    if (!Array.isArray(prev) || prev.length !== el.children.length) {
      el.innerHTML = items.join("");
    } else {
      // Newest-first lists grow at the top: insert there instead of rewriting every row below.
      const added = prev.length ? items.indexOf(prev[0]) : 0;
      if (added > 0) {
        el.insertAdjacentHTML("afterbegin", items.slice(0, added).join(""));
        prev = [...items.slice(0, added), ...prev];
      }
      const common = Math.min(prev.length, items.length);
      for (let i = 0; i < common; i += 1) {
        if (prev[i] !== items[i]) el.children[i].outerHTML = items[i];
      }
      while (el.children.length > items.length) el.lastElementChild.remove();
      if (items.length > common) el.insertAdjacentHTML("beforeend", items.slice(common).join(""));
    }
    writtenHtml.set(el, items);
  }

  function parseCardCodes(raw) {
    if (Array.isArray(raw)) {
      return raw
        .map((c) => parseCard(c))
        .filter(Boolean)
        .map((c) => `${c.rank}${c.suit}`);
    }
    const cleaned = String(raw || "").replace(/[\s,/]/g, "");
    if (!cleaned || cleaned.length % 2 !== 0) return [];
    const out = [];
    const seen = new Set();
    for (let i = 0; i < cleaned.length; i += 2) {
      const p = parseCard(cleaned.slice(i, i + 2));
      if (!p) return [];
      const code = `${p.rank}${p.suit}`;
      if (!seen.has(code)) {
        seen.add(code);
        out.push(code);
      }
    }
    return out;
  }

  function fmt(num, digits = 2) {
    if (num === null || num === undefined || !Number.isFinite(Number(num))) {
      return "—";
    }
    return Number(num).toFixed(digits);
  }

  function fmtSigned(num, digits = 2) {
    if (num === null || num === undefined || !Number.isFinite(Number(num))) {
      return "—";
    }
    const n = Number(num);
    const sign = n > 0 ? "+" : "";
    return `${sign}${n.toFixed(digits)}`;
  }

  function fmtPct(frac, digits = 1) {
    if (frac === null || frac === undefined || !Number.isFinite(Number(frac))) {
      return "—";
    }
    return `${(Number(frac) * 100).toFixed(digits)}%`;
  }

  function signClass(num) {
    const n = Number(num);
    if (!Number.isFinite(n) || Math.abs(n) < 1e-9) return "";
    return n > 0 ? "text-emerald" : "text-crimson";
  }

  function showError(msg) {
    const banner = $("global-error");
    const text = $("global-error-text");
    if (!banner || !text) return;
    text.textContent = msg;
    banner.classList.remove("hidden");
  }

  function clearError() {
    const banner = $("global-error");
    if (banner) banner.classList.add("hidden");
  }

  async function apiFetch(url, options = {}) {
    clearError();
    const fetchOpts = { ...options };
    if (fetchOpts.body && typeof fetchOpts.body !== "string") {
      fetchOpts.body = JSON.stringify(fetchOpts.body);
      fetchOpts.headers = {
        "Content-Type": "application/json",
        ...(fetchOpts.headers || {}),
      };
    }
    let res;
    try {
      res = await fetch(url, fetchOpts);
    } catch (err) {
      const msg = `Error de red al conectar con ${url}: ${err.message || err}`;
      showError(msg);
      throw new Error(msg);
    }

    let data = null;
    try {
      data = await res.json();
    } catch (_) {
      data = null;
    }

    if (!res.ok) {
      const detail = (data && data.error) ? data.error : `HTTP ${res.status} (${res.statusText})`;
      showError(detail);
      throw new Error(detail);
    }
    return data;
  }

  function parseCard(code) {
    const s = String(code || "").trim();
    if (s.length !== 2) return null;
    const rank = s[0].toUpperCase();
    const suit = s[1].toLowerCase();
    const meta = SUIT_META[suit];
    if (!meta || !RANKS_DESC.includes(rank)) return null;
    return { rank, suit, sym: meta.sym, cls: meta.cls };
  }

  function renderPlayingCardHtml(code) {
    if (!code || code === "??") {
      return '<div class="playing-card card-back"><span>PT</span></div>';
    }
    const c = parseCard(code);
    if (!c) {
      return `<div class="card-slot">${escapeHtml(code)}</div>`;
    }
    return `
      <div class="playing-card ${c.cls}">
        <div class="card-corner">
          <span class="card-rank">${c.rank}</span>
          <span class="card-suit-sm">${c.sym}</span>
        </div>
        <span class="card-suit-center">${c.sym}</span>
      </div>
    `;
  }

  function renderMiniCardsHtml(cards) {
    if (!Array.isArray(cards) || !cards.length) {
      return '<span class="muted">—</span>';
    }
    return cards
      .map((code) => {
        const c = parseCard(code);
        if (!c) return `<span class="mini-card">${escapeHtml(code)}</span>`;
        return `<span class="mini-card ${c.cls}">${c.rank}${c.sym}</span>`;
      })
      .join(" ");
  }

  function getActionColor(label) {
    const l = String(label || "").toLowerCase();
    if (l === "fold") return "#3b82f6";
    if (l === "check" || l === "call") return "#10b981";
    if (l === "all_in" || l === "allin" || l === "shove" || l === "jam") return "#a78bfa";
    if (l.startsWith("bet")) {
      const m = l.match(/(\d+)/);
      if (m) {
        const pct = Number(m[1]);
        if (pct <= 60) return "#f59e0b";
        if (pct <= 115) return "#ef4444";
        return "#a78bfa";
      }
      return "#f59e0b";
    }
    if (l.startsWith("raise")) return "#ef4444";
    return "#64748b";
  }

  function formatActionLabel(label) {
    const l = String(label || "").toLowerCase();
    if (l === "fold") return "Fold";
    if (l === "check") return "Check";
    if (l === "call") return "Call";
    if (l === "all_in" || l === "allin") return "All-In";
    if (l.startsWith("bet_")) {
      const suffix = l.slice(4).replace(/p$/i, "%");
      return `Bet ${suffix}`;
    }
    if (l.startsWith("raise_")) {
      const suffix = l.slice(6).replace(/p$/i, "%");
      return `Raise ${suffix}`;
    }
    if (l === "bet") return "Bet";
    if (l === "raise") return "Raise";
    return label;
  }

  function formatTier(tier) {
    return ENGINE_TIER_LABELS[tier] || tier || "—";
  }

  function renderTableFormatBadge(tableFormat, compact = false) {
    if (!tableFormat) return "";
    const key = String(tableFormat).trim().toLowerCase();
    const meta = TABLE_FORMAT_META[key];
    if (!meta) return "";
    const extra = compact ? " pill-compact" : "";
    return `<span class="pill ${meta.cls}${extra} mono" title="${escapeHtml(meta.title)}">${escapeHtml(meta.label)}</span>`;
  }

  function formatSpanishActionLabel(label) {
    const l = String(label || "").toLowerCase();
    if (l === "fold") return "Retirarse";
    if (l === "check") return "Pasar";
    if (l === "call") return "Pagar";
    if (l === "all_in" || l === "allin") return "All-In";
    if (l.startsWith("bet_")) {
      const suffix = l.slice(4).replace(/p$/i, "%");
      return `Apostar ${suffix}`;
    }
    if (l.startsWith("raise_")) {
      const suffix = l.slice(6).replace(/p$/i, "%");
      return `Subir ${suffix}`;
    }
    if (l === "bet") return "Apostar";
    if (l === "raise") return "Subir";
    return formatActionLabel(label);
  }

  function formatStreetEs(street) {
    const s = String(street || "").toLowerCase();
    if (s === "preflop") return "Preflop";
    if (s === "flop") return "Flop";
    if (s === "turn") return "Turn";
    if (s === "river") return "River";
    return street || "—";
  }

  function formatExploitabilitySummary(metrics) {
    if (!metrics) return null;
    const flop = metrics.avg_flop_exploitability_pct_pot;
    const turn = metrics.avg_turn_exploitability_pct_pot;
    const river = metrics.avg_river_exploitability_pct_pot;
    const post = metrics.avg_postflop_exploitability_pct_pot;
    const hasFlop = flop != null && Number.isFinite(Number(flop));
    const hasTurn = turn != null && Number.isFinite(Number(turn));
    const hasRiver = river != null && Number.isFinite(Number(river));
    if (!hasFlop && !hasTurn && !hasRiver) return null;
    const parts = [];
    if (hasFlop) parts.push(`F ${fmt(flop, 2)}%`);
    if (hasTurn) parts.push(`T ${fmt(turn, 2)}%`);
    if (hasRiver) parts.push(`R ${fmt(river, 2)}%`);
    const tipParts = [
      hasFlop ? `Flop: ${fmt(flop, 3)}% pot` : "Flop: sin muestras",
      hasTurn ? `Turn: ${fmt(turn, 3)}% pot` : "Turn: sin muestras",
      hasRiver ? `River: ${fmt(river, 3)}% pot` : "River: sin muestras",
    ];
    if (post != null && Number.isFinite(Number(post))) {
      tipParts.push(`Postflop global: ${fmt(post, 3)}% pot`);
    }
    return { text: parts.join(" · "), tooltip: `Exploitability media (% pozo) — ${tipParts.join(" · ")}` };
  }

  // --------------------------------------------------------------------------
  // Header Telemetry (/v1/health & /v1/metrics)
  // --------------------------------------------------------------------------
  async function refreshServerStatus() {
    try {
      const [health, metrics] = await Promise.all([
        apiFetch("/v1/health"),
        apiFetch("/v1/metrics"),
      ]);

      const verEl = $("hdr-version");
      if (verEl && health.version) verEl.textContent = `v${health.version}`;
      if (health.version) $("btn-update-version").textContent = `v${health.version}`;

      const kernelBadge = $("badge-kernel");
      if (kernelBadge) {
        const isNative = Boolean(health.native_cpp_available);
        kernelBadge.className = `status-pill ${isNative ? "status-ok" : "status-warn"}`;
        kernelBadge.querySelector(".status-label").textContent = isNative
          ? "Kernel Rust"
          : "NumPy Fallback";
      }

      const dbBadge = $("badge-db");
      if (dbBadge) {
        const ok = Boolean(health.db_connected);
        dbBadge.className = `status-pill ${ok ? "status-ok" : "status-warn"}`;
        dbBadge.querySelector(".status-label").textContent = ok ? "SQLite WAL" : "Sin SQLite";
      }

      const rnrBadge = $("badge-rnr");
      if (rnrBadge) {
        const on = Boolean(health.rnr_enabled);
        rnrBadge.className = `status-pill ${on ? "status-violet" : "status-cyan"}`;
        const acts = metrics.rnr_activations || 0;
        rnrBadge.querySelector(".status-label").textContent = on
          ? `RNR Seguro (${acts})`
          : "Solo GTO";
      }

      const hits = metrics.flop_cache_hits ?? health.flop_cache_hits ?? 0;
      const misses = metrics.flop_cache_misses ?? health.flop_cache_misses ?? 0;
      const cacheVal = $("hdr-cache-val");
      if (cacheVal) cacheVal.textContent = `${hits} / ${misses}`;

      const latVal = $("hdr-latency-val");
      if (latVal) {
        latVal.textContent = `${fmt(metrics.latency_p50_ms, 1)} / ${fmt(metrics.latency_p95_ms, 1)} ms`;
      }

      state.metrics = metrics;
      const explBadge = $("badge-exploit");
      const explVal = $("hdr-exploit-val");
      if (explBadge && explVal) {
        const summary = formatExploitabilitySummary(metrics);
        if (summary) {
          explVal.textContent = summary.text;
          explBadge.title = summary.tooltip;
          explBadge.classList.remove("hidden");
        } else {
          explBadge.classList.add("hidden");
        }
      }
      if (state.table.session && state.activeTab === "table") {
        renderTableRnrMeta(state.table.session);
      }
    } catch (_) {
      // Error already surfaced via global banner
    }
  }

  // --------------------------------------------------------------------------
  // Tab Navigation
  // --------------------------------------------------------------------------
  function switchTab(tabName) {
    const prevTab = state.activeTab;
    state.activeTab = tabName;
    if (prevTab === "custom" && tabName !== "custom") {
      clearCustomSimTimer();
      stopCustomSyncPolling();
    }
    document.querySelectorAll(".tab-btn").forEach((btn) => {
      const isActive = btn.dataset.tab === tabName;
      btn.classList.toggle("active", isActive);
      btn.setAttribute("aria-selected", isActive ? "true" : "false");
    });
    document.querySelectorAll(".tab-panel").forEach((panel) => {
      panel.classList.toggle("active", panel.id === `tab-${tabName}`);
    });

    if (tabName === "table") {
      // Header refreshes skip this panel while it is hidden.
      if (state.table.session) renderTableRnrMeta(state.table.session);
    } else if (tabName === "custom") {
      initCustomTabIfNeeded();
    } else if (tabName === "solver" && !state.solver.initialized) {
      state.solver.initialized = true;
      solveSpot();
    } else if (tabName === "players") {
      loadPlayersAndPool();
    } else if (tabName === "bench") {
      loadBenchmarkHistory();
    } else if (tabName === "study") {
      if (state.study.dirty) loadStudyJournal();
    } else if (tabName === "quick-capture") {
      refreshQuickSessionStatus();
    }
  }

  // --------------------------------------------------------------------------
  // TAB 1: MESA PRIVADA EN VIVO (Humano vs Poketext_RTA + Asesor)
  // --------------------------------------------------------------------------
  function updateSessionBanner() {
    const el = $("tbl-session-summary");
    if (!el) return;
    const net = state.table.sessionNetBb;
    const cls = signClass(net);
    el.innerHTML = `Mano #${state.table.handsCompleted} · Sesión: <span class="${cls}">${fmtSigned(net, 2)} bb</span>`;
  }

  async function startNewHand(forceReset = false) {
    if (state.table.busy) return;
    const humanId = ($("tbl-player-id").value || "").trim() || "Human_Pro";
    const stackBb = Number($("tbl-stack").value || 100);
    const rakePct = Number($("tbl-rake").value || 0);
    const rakeCapBb = rakePct > 0 ? 3.0 : 0.0;
    const advisorEnabled = Boolean($("tbl-advisor-toggle").checked);

    if (forceReset || humanId !== state.table.lastHumanId) {
      state.table.sessionId = null;
      state.table.lastHumanId = humanId;
      state.table.sessionNetBb = 0;
      state.table.handsCompleted = 0;
      state.table.countedHandKey = null;
      updateSessionBanner();
    }

    state.table.busy = true;
    setTableBusyUi(true);
    try {
      const data = await apiFetch("/v1/table/new", {
        method: "POST",
        body: {
          human_id: humanId,
          starting_stack_bb: stackBb,
          rake_pct: rakePct,
          rake_cap_bb: rakeCapBb,
          advisor_enabled: advisorEnabled,
          session_id: state.table.sessionId,
        },
      });
      state.table.session = data;
      state.table.sessionId = data.session_id;
      recordFinishedHandIfNeeded(data);
      renderTableSession(data);
      refreshServerStatus();
    } catch (_) {
      // handled
    } finally {
      state.table.busy = false;
      setTableBusyUi(false);
    }
  }

  async function sendTableAction(action, amount = 0) {
    const sess = state.table.session;
    if (!sess || sess.finished || state.table.busy) return;
    const advisorEnabled = Boolean($("tbl-advisor-toggle").checked);

    state.table.busy = true;
    setTableBusyUi(true);
    try {
      const data = await apiFetch("/v1/table/action", {
        method: "POST",
        body: {
          session_id: sess.session_id,
          action,
          amount: Number(amount) || 0,
          advisor_enabled: advisorEnabled,
        },
      });
      state.table.session = data;
      recordFinishedHandIfNeeded(data);
      renderTableSession(data);
      refreshServerStatus();
    } catch (_) {
      // handled
    } finally {
      state.table.busy = false;
      setTableBusyUi(false);
    }
  }

  function recordFinishedHandIfNeeded(s) {
    if (!s || !s.finished) return;
    const key = `${s.session_id}_${s.hand_number}`;
    if (state.table.countedHandKey === key) return;
    state.table.countedHandKey = key;
    state.table.handsCompleted += 1;
    state.table.sessionNetBb += Number(s.human_net_bb || 0);
    updateSessionBanner();
  }

  function setTableBusyUi(busy) {
    $("btn-new-hand").disabled = busy;
    const nextBtn = $("btn-next-hand");
    if (nextBtn) nextBtn.disabled = busy;
    if (busy) {
      $("act-fold").disabled = true;
      $("act-check-call").disabled = true;
      $("act-bet-raise").disabled = true;
    }
  }

  function renderTableSession(s) {
    if (!s) return;

    // Opponent seat
    $("tbl-ai-name").textContent = s.ai_id || "Poketext_RTA";
    const aiPos = $("tbl-ai-pos");
    aiPos.textContent = s.ai_position;
    aiPos.className = `pos-badge ${s.ai_position === "BTN/SB" ? "pos-btn" : ""}`;
    $("tbl-ai-stack").textContent = `${fmt(s.ai_stack_bb, 2)} bb`;
    $("tbl-ai-cards").innerHTML = (s.ai_cards || ["??", "??"]).map(renderPlayingCardHtml).join("");

    const aiBetEl = $("tbl-ai-bet");
    if (Number(s.ai_committed_street_bb) > 0) {
      aiBetEl.textContent = `Apuesta: ${fmt(s.ai_committed_street_bb, 2)} bb`;
      aiBetEl.classList.remove("hidden");
    } else {
      aiBetEl.classList.add("hidden");
    }

    // AI telemetry pill
    const aiTelEl = $("tbl-ai-telemetry");
    const tel = s.ai_last_telemetry;
    if (tel) {
      const rnrOn = Boolean(tel.metadata && tel.metadata.rnr_active);
      const rnrP = tel.metadata && tel.metadata.rnr_p != null ? fmt(tel.metadata.rnr_p, 2) : null;
      const rnrPill = rnrOn
        ? `<span class="pill pill-violet mono">RNR p=${rnrP}</span>`
        : '<span class="pill pill-cyan">GTO</span>';
      aiTelEl.innerHTML = `
        <span class="pill pill-neutral">${escapeHtml(formatTier(tel.engine_tier))}</span>
        <span class="pill pill-neutral mono">${fmt(tel.latency_ms, 1)} ms</span>
        ${rnrPill}
      `;
    } else {
      aiTelEl.innerHTML = '<span class="muted">Sin decisión de IA en esta mano</span>';
    }

    // Center pot & board
    $("tbl-street").textContent = `${String(s.street || "preflop").toUpperCase()} · MANO #${s.hand_number}`;
    $("tbl-pot").textContent = `${fmt(s.pot_bb, 2)} bb`;
    const rakePctDisplay = fmt((s.rake_pct || 0) * 100, 1);
    $("tbl-rake-pill").textContent = `Rake ${rakePctDisplay}% · ${fmt(s.rake_bb, 2)} bb`;

    const slotLabels = ["FLOP", "FLOP", "FLOP", "TURN", "RIVER"];
    const board = Array.isArray(s.board) ? s.board : [];
    $("tbl-board").innerHTML = slotLabels
      .map((lbl, idx) => (idx < board.length ? renderPlayingCardHtml(board[idx]) : `<div class="card-slot">${lbl}</div>`))
      .join("");

    // Hand finish banner
    const banner = $("tbl-result-banner");
    if (s.finished) {
      $("tbl-result-summary").textContent = s.winner_summary || "Mano finalizada";
      const netEl = $("tbl-result-net");
      netEl.textContent = `Resultado Humano: ${fmtSigned(s.human_net_bb, 2)} bb`;
      netEl.className = `result-net mono ${signClass(s.human_net_bb)}`;
      banner.classList.remove("hidden");
    } else {
      banner.classList.add("hidden");
    }

    // Hero seat
    $("tbl-hero-name").textContent = s.human_id || "Human_Pro";
    const heroPos = $("tbl-hero-pos");
    heroPos.textContent = s.human_position;
    heroPos.className = `pos-badge ${s.human_position === "BTN/SB" ? "pos-btn" : ""}`;
    $("tbl-hero-stack").textContent = `${fmt(s.human_stack_bb, 2)} bb`;
    $("tbl-hero-cards").innerHTML = (s.human_cards || []).map(renderPlayingCardHtml).join("");

    const heroBetEl = $("tbl-hero-bet");
    if (Number(s.human_committed_street_bb) > 0) {
      heroBetEl.textContent = `Apuesta: ${fmt(s.human_committed_street_bb, 2)} bb`;
      heroBetEl.classList.remove("hidden");
    } else {
      heroBetEl.classList.add("hidden");
    }

    const legal = Array.isArray(s.legal_actions) ? s.legal_actions : [];
    const heroTurn = !s.finished && legal.length > 0;
    $("tbl-turn-pill").classList.toggle("hidden", !heroTurn);

    // Action dock wiring
    configureActionDock(s, legal);
    renderTableAdvisor(s);
    renderTableRnrMeta(s);
    renderTableHistory(s);
  }

  function configureActionDock(s, legal) {
    const byType = {};
    legal.forEach((la) => {
      byType[String(la.action).toLowerCase()] = la;
    });

    const foldBtn = $("act-fold");
    const callBtn = $("act-check-call");
    const callLbl = $("act-check-call-label");
    const raiseBtn = $("act-bet-raise");
    const raiseLbl = $("act-bet-raise-label");
    const slider = $("tbl-bet-slider");
    const input = $("tbl-bet-input");
    const presets = document.querySelectorAll("#tbl-sizing-controls .preset-chip");

    foldBtn.disabled = !byType.fold;

    if (byType.call) {
      callBtn.disabled = false;
      callBtn.dataset.action = "call";
      callBtn.dataset.amount = String(byType.call.min_amount);
      callLbl.textContent = `Call ${fmt(s.to_call_bb, 2)} bb`;
    } else if (byType.check) {
      callBtn.disabled = false;
      callBtn.dataset.action = "check";
      callBtn.dataset.amount = "0";
      callLbl.textContent = "Check";
    } else {
      callBtn.disabled = true;
      callBtn.dataset.action = "";
      callLbl.textContent = "Check / Call";
    }

    const aggAction = byType.raise || byType.bet || byType.all_in || null;
    state.table.betAction = aggAction;

    if (aggAction) {
      const minAmt = Number(aggAction.min_amount);
      const maxAmt = Number(aggAction.max_amount);
      const actWord = aggAction.action === "raise" ? "Raise a" : (aggAction.action === "bet" ? "Bet" : "All-In");

      // Choose smart initial bet target (advisor target if legal, else 50% pot)
      let initAmt = computePotTarget(s, 0.5, minAmt, maxAmt);
      if (
        s.advisor &&
        ["bet", "raise", "all_in"].includes(String(s.advisor.recommended_action).toLowerCase()) &&
        Number.isFinite(Number(s.advisor.amount))
      ) {
        const advAmt = Number(s.advisor.amount);
        if (advAmt >= minAmt - 1e-6 && advAmt <= maxAmt + 1e-6) {
          initAmt = Math.min(maxAmt, Math.max(minAmt, advAmt));
        }
      }

      slider.min = String(minAmt);
      slider.max = String(maxAmt);
      slider.step = maxAmt - minAmt < 2 ? "0.1" : "0.5";
      slider.value = String(initAmt);
      slider.disabled = false;

      input.min = String(minAmt);
      input.max = String(maxAmt);
      input.value = fmt(initAmt, 2);
      input.disabled = false;

      raiseBtn.disabled = false;
      raiseLbl.textContent = `${actWord} ${fmt(initAmt, 2)} bb`;
      presets.forEach((p) => {
        p.disabled = false;
      });
    } else {
      slider.disabled = true;
      input.disabled = true;
      raiseBtn.disabled = true;
      raiseLbl.textContent = "Bet / Raise";
      presets.forEach((p) => {
        p.disabled = true;
      });
    }
  }

  function computePotTarget(s, frac, minAmt, maxAmt) {
    if (frac === "allin") return maxAmt;
    const pot = Number(s.pot_bb || 0);
    const toCall = Number(s.to_call_bb || 0);
    let raw;
    if (toCall > 1e-9) {
      raw = Number(s.ai_committed_street_bb || 0) + Number(frac) * (pot + toCall);
    } else {
      raw = Number(s.human_committed_street_bb || 0) + Number(frac) * pot;
    }
    const clamped = Math.min(maxAmt, Math.max(minAmt, raw));
    if (Math.abs(clamped - minAmt) < 0.05) return minAmt;
    if (Math.abs(clamped - maxAmt) < 0.05) return maxAmt;
    return Math.round(clamped * 2) / 2;
  }

  function syncBetRaiseButtonLabel() {
    const agg = state.table.betAction;
    if (!agg) return;
    const val = Number($("tbl-bet-input").value);
    const minAmt = Number(agg.min_amount);
    const maxAmt = Number(agg.max_amount);
    const clamped = Number.isFinite(val) ? Math.min(maxAmt, Math.max(minAmt, val)) : minAmt;
    const actWord = agg.action === "raise" ? "Raise a" : (agg.action === "bet" ? "Bet" : "All-In");
    const isAllIn = Math.abs(clamped - maxAmt) < 1e-4;
    $("act-bet-raise-label").textContent = isAllIn
      ? `All-In ${fmt(clamped, 2)} bb`
      : `${actWord} ${fmt(clamped, 2)} bb`;
  }

  function renderTableAdvisor(s) {
    const body = $("tbl-advisor-body");
    const pill = $("adv-status-pill");

    if (!s.advisor_enabled) {
      pill.className = "pill pill-neutral";
      pill.textContent = "Desactivado";
      body.innerHTML =
        '<div class="empty-state-compact">Modo Asesor desactivado. Activa la casilla superior para ver la estrategia óptima en tiempo real.</div>';
      return;
    }

    if (s.finished) {
      pill.className = "pill pill-cyan";
      pill.textContent = "Mano Cerrada";
      body.innerHTML = `
        <div class="empty-state-compact">
          <strong>${escapeHtml(s.winner_summary || "Mano completada")}</strong><br>
          La mano fue persistida en SQLite para actualizar el modelo Bayesiano de <code>${escapeHtml(s.human_id)}</code>.
        </div>
      `;
      return;
    }

    const adv = s.advisor;
    if (!adv) {
      pill.className = "pill pill-neutral";
      pill.textContent = "Sin datos";
      body.innerHTML = '<div class="empty-state-compact">Esperando decisión del asesor...</div>';
      return;
    }

    pill.className = "pill pill-emerald";
    pill.textContent = "En Vivo";

    const recoAct = formatActionLabel(adv.recommended_action);
    const showAmt = ["bet", "raise", "all_in"].includes(String(adv.recommended_action).toLowerCase()) && Number(adv.amount) > 0;
    const recoText = showAmt ? `${recoAct} ${fmt(adv.amount, 2)} bb` : recoAct;
    const recoColor = getActionColor(adv.recommended_action);

    const stratEntries = Object.entries(adv.strategy || {}).sort((a, b) => b[1] - a[1]);
    const evs = adv.action_evs || {};

    const stackedSegs = stratEntries
      .filter(([, p]) => p > 0.001)
      .map(
        ([lbl, p]) =>
          `<div class="stacked-seg" style="width:${(p * 100).toFixed(2)}%;background:${getActionColor(lbl)}" title="${escapeHtml(formatActionLabel(lbl))}: ${fmtPct(p, 1)}"></div>`
      )
      .join("");

    const rowsHtml = stratEntries
      .map(([lbl, p]) => {
        const ev = evs[lbl];
        const color = getActionColor(lbl);
        return `
          <tr>
            <td>
              <span class="legend-item">
                <span class="legend-swatch" style="background:${color}"></span>
                <strong>${escapeHtml(formatActionLabel(lbl))}</strong>
              </span>
            </td>
            <td style="width:36%">
              <div class="inline-bar-track">
                <div class="inline-bar-fill" style="width:${Math.max(2, p * 100).toFixed(1)}%;background:${color}"></div>
              </div>
            </td>
            <td class="num mono">${fmtPct(p, 1)}</td>
            <td class="num mono ${signClass(ev)}">${ev === undefined ? "—" : `${fmtSigned(ev, 2)} bb`}</td>
          </tr>
        `;
      })
      .join("");

    const expPill =
      adv.exploitability_pct_pot != null
        ? `<span class="pill pill-emerald mono">Exploit. ${fmt(adv.exploitability_pct_pot, 3)}% pot</span>`
        : "";

    body.innerHTML = `
      <div class="adv-hero-reco">
        <div>
          <div class="adv-reco-label">Acción Recomendada</div>
          <div class="adv-reco-action mono" style="color:${recoColor}">${escapeHtml(recoText)}</div>
        </div>
        <div class="adv-meta-pills">
          <span class="pill pill-cyan">${escapeHtml(formatTier(adv.engine_tier))}</span>
          <span class="pill pill-neutral mono">${fmt(adv.latency_ms, 1)} ms</span>
          ${adv.iterations ? `<span class="pill pill-neutral mono">${adv.iterations} iters</span>` : ""}
          ${expPill}
        </div>
      </div>

      <div>
        <div class="field-label" style="margin-bottom:5px">Distribución de Estrategia Mixta</div>
        <div class="stacked-bar-sm">${stackedSegs || '<div class="stacked-placeholder">—</div>'}</div>
      </div>

      <table class="strat-ev-table">
        <thead>
          <tr>
            <th>Acción</th>
            <th>Peso</th>
            <th class="num">Frec.</th>
            <th class="num">EV (bb)</th>
          </tr>
        </thead>
        <tbody>${rowsHtml}</tbody>
      </table>
    `;
  }

  function renderTableRnrMeta(s) {
    const el = $("tbl-rnr-meta");
    const aiTel = s.ai_last_telemetry;
    const adv = s.advisor;
    const items = [];

    if (aiTel && aiTel.metadata) {
      const m = aiTel.metadata;
      items.push({
        k: "Compuerta RNR (IA)",
        v: m.rnr_active
          ? `<span class="text-violet">Activa (p = ${fmt(m.rnr_p, 3)})</span>`
          : '<span class="text-cyan">Bloqueada (GTO Puro)</span>',
      });
      if (m.villain_archetype) {
        items.push({ k: "Arquetipo Detectado", v: escapeHtml(m.villain_archetype) });
      }
      if (m.rnr_reason) {
        items.push({ k: "Motivo RNR", v: `<span class="mono">${escapeHtml(m.rnr_reason)}</span>` });
      }
      if (m.gto_safety_exploitability_pct != null) {
        items.push({
          k: "Certificado GTO IA",
          v: `<span class="mono text-emerald">${fmt(m.gto_safety_exploitability_pct, 3)}% pot</span>`,
        });
      }
      if (m.isomorphic_flop) {
        items.push({
          k: "Flop Isomórfico",
          v: `<span class="mono">${escapeHtml(m.isomorphic_flop)}</span> (${m.cache_hit ? "HIT" : "MISS"})`,
        });
      }
      if (m.drift_alert) {
        items.push({
          k: "Alerta Deriva",
          v: `<span class="text-crimson">${escapeHtml(m.drift_alert)}</span>`,
        });
      }
    }

    if (adv && adv.metadata) {
      const am = adv.metadata;
      if (am.spot_label) {
        items.push({ k: "Spot Asesor", v: escapeHtml(am.spot_label) });
      }
      if (am.oop_combos != null && am.ip_combos != null) {
        items.push({ k: "Combos Subjuego", v: `<span class="mono">OOP ${am.oop_combos} vs IP ${am.ip_combos}</span>` });
      }
    }

    const explSummary = formatExploitabilitySummary(state.metrics);
    if (explSummary) {
      items.push({
        k: "Exploit. Media (F / T / R)",
        v: `<span class="mono text-emerald" title="${escapeHtml(explSummary.tooltip)}">${escapeHtml(explSummary.text)}</span>`,
      });
    }

    if (!items.length) {
      el.innerHTML = '<div class="empty-state-compact" style="grid-column:1/-1">Juega una acción para inspeccionar el perfilado RNR en vivo.</div>';
      return;
    }

    el.innerHTML = items
      .map(
        (it) => `
        <div class="meta-kv">
          <div class="meta-kv-k">${it.k}</div>
          <div class="meta-kv-v">${it.v}</div>
        </div>
      `
      )
      .join("");
  }

  function renderTableHistory(s) {
    const list = $("tbl-history-list");
    const countEl = $("tbl-action-count");
    const actions = Array.isArray(s.actions) ? s.actions : [];
    countEl.textContent = `${actions.length} eventos`;

    if (!actions.length) {
      list.innerHTML = '<div class="empty-state-compact">Sin acciones registradas aún en esta mano.</div>';
      return;
    }

    const humanSeat = s.human_position === "BTN/SB" ? 1 : 0;
    let lastStreet = "";
    const parts = [];

    actions.forEach((a) => {
      const st = String(a.street || "").toUpperCase();
      if (st !== lastStreet) {
        lastStreet = st;
        parts.push(`<div class="hist-street-divider">${escapeHtml(st)}</div>`);
      }
      const isHuman = Number(a.seat) === humanSeat;
      const posLbl = Number(a.seat) === 1 ? "BTN/SB" : "BB";
      const actorName = isHuman ? `${s.human_id} (${posLbl})` : `${s.ai_id} (${posLbl})`;
      const actColor = getActionColor(a.action);
      const amtStr = Number(a.amount) > 0 ? ` ${fmt(a.amount, 2)} bb` : "";
      parts.push(`
        <div class="hist-row">
          <span class="hist-actor ${isHuman ? "is-human" : ""}">${escapeHtml(actorName)}</span>
          <span class="hist-act" style="color:${actColor}">${escapeHtml(formatActionLabel(a.action))}${amtStr}</span>
        </div>
      `);
    });

    list.innerHTML = parts.join("");
    list.scrollTop = list.scrollHeight;
  }

  // --------------------------------------------------------------------------
  // TAB 2: LABORATORIO DCFR+ / RNR / RAKE + MATRIZ 13x13
  // --------------------------------------------------------------------------
  function updateSolverBoardPreview() {
    const raw = ($("slv-board").value || "").replace(/[\s,/]/g, "");
    const preview = $("slv-board-preview");
    if (!preview) return;
    if (raw.length < 2 || raw.length % 2 !== 0) {
      preview.innerHTML = '<span class="muted" style="font-size:11.5px">Introduce 3 (Flop), 4 (Turn) o 5 (River) cartas ej. AsKd7c2s9h</span>';
      return;
    }
    const cards = [];
    for (let i = 0; i < raw.length; i += 2) {
      cards.push(raw.slice(i, i + 2));
    }
    const streetTag =
      cards.length === 5
        ? '<span class="pill pill-emerald">River Exacto</span>'
        : cards.length === 4
          ? '<span class="pill pill-cyan">Turn 4-Card</span>'
          : cards.length === 3
            ? '<span class="pill pill-violet">Flop Isomórfico</span>'
            : '<span class="pill pill-crimson">Requiere 3, 4 o 5 cartas</span>';
    preview.innerHTML = `${renderMiniCardsHtml(cards)} ${streetTag}`;
  }

  function updateRnrSliderBadge() {
    const p = Number($("slv-rnr-p").value || 0);
    const badge = $("slv-rnr-p-badge");
    if (!badge) return;
    if (p <= 0.0001) {
      badge.className = "pill pill-cyan mono";
      badge.textContent = "p = 0.00 · GTO Puro";
    } else {
      badge.className = "pill pill-violet mono";
      badge.textContent = `p = ${p.toFixed(2)} · RNR Activo`;
    }
  }

  function applySpotPreset(key) {
    const p = SPOT_PRESETS[key];
    if (!p) return;
    $("slv-board").value = p.board;
    $("slv-oop").value = p.oop;
    $("slv-ip").value = p.ip;
    $("slv-pot").value = String(p.pot);
    $("slv-stack").value = String(p.stack);
    $("slv-acting").value = String(p.acting);
    $("slv-bets").value = p.bets;
    $("slv-rake-pct").value = String(p.rakePct);
    $("slv-rake-cap").value = String(p.rakeCap);
    $("slv-iters").value = String(p.iters);
    updateSolverBoardPreview();
    solveSpot();
  }

  function applyBiasPreset(key) {
    const preset = BIAS_PRESETS[key];
    if (!preset) return;
    state.solver.activeBias = key;
    document.querySelectorAll(".bias-btn").forEach((b) => {
      b.classList.toggle("active", b.dataset.bias === key);
    });
    $("slv-bias-fold").value = preset.fold.toFixed(2);
    $("slv-bias-call").value = preset.call.toFixed(2);
    $("slv-bias-raise").value = preset.raise.toFixed(2);
    if (key === "neutral") {
      $("slv-rnr-p").value = "0";
    } else if (Number($("slv-rnr-p").value) <= 0.001) {
      $("slv-rnr-p").value = String(preset.p);
    }
    updateRnrSliderBadge();
  }

  function renderEmptyMatrix13x13() {
    const gridEl = $("slv-matrix");
    if (!gridEl) return;
    const html = [];
    for (let r = 0; r < 13; r += 1) {
      for (let c = 0; c < 13; c += 1) {
        const hand =
          r === c
            ? `${RANKS_DESC[r]}${RANKS_DESC[c]}`
            : r < c
              ? `${RANKS_DESC[r]}${RANKS_DESC[c]}s`
              : `${RANKS_DESC[c]}${RANKS_DESC[r]}o`;
        html.push(`<div class="mx-cell"><span class="mx-label">${hand}</span></div>`);
      }
    }
    gridEl.innerHTML = html.join("");
  }

  async function solveSpot() {
    if (state.solver.busy) return;
    const board = ($("slv-board").value || "").trim();
    const oopRange = ($("slv-oop").value || "").trim();
    const ipRange = ($("slv-ip").value || "").trim();
    const pot = Number($("slv-pot").value || 20);
    const stack = Number($("slv-stack").value || 40);
    const acting = Number($("slv-acting").value || 0);
    const betSizes = ($("slv-bets").value || "0.5, 1.0")
      .split(",")
      .map((s) => Number(s.trim()))
      .filter((x) => Number.isFinite(x) && x > 0);
    const rakePct = Number($("slv-rake-pct").value || 0) / 100.0;
    const rakeCap = Number($("slv-rake-cap").value || 0);
    const iterations = Number($("slv-iters").value || 250);
    const rnrP = Number($("slv-rnr-p").value || 0);
    const compareGto = Boolean($("slv-compare-gto").checked);

    let villainBias = null;
    if (rnrP > 1e-6) {
      villainBias = {
        fold: Math.max(0, Number($("slv-bias-fold").value || 0)),
        call: Math.max(0, Number($("slv-bias-call").value || 0)),
        raise: Math.max(0, Number($("slv-bias-raise").value || 0)),
      };
    }

    state.solver.busy = true;
    $("btn-solve-spot").disabled = true;
    $("slv-spinner").classList.remove("hidden");
    $("slv-btn-label").textContent = "Resolviendo DCFR+...";

    try {
      const res = await apiFetch("/v1/solve/spot", {
        method: "POST",
        body: {
          board,
          oop_range: oopRange,
          ip_range: ipRange,
          pot,
          effective_stack: stack,
          acting_player: acting,
          bet_sizes: betSizes.length ? betSizes : [0.5, 1.0],
          rake_pct: rakePct,
          rake_cap: rakeCap,
          rnr_p: rnrP,
          villain_bias: villainBias,
          iterations,
          compare_gto_vs_rnr: compareGto,
        },
      });
      state.solver.lastResult = res;
      state.solver.pinnedKey = null;
      state.solver.hoveredKey = null;
      renderSolverResult(res);
      refreshServerStatus();
    } catch (_) {
      // error shown globally
    } finally {
      state.solver.busy = false;
      $("btn-solve-spot").disabled = false;
      $("slv-spinner").classList.add("hidden");
      $("slv-btn-label").textContent = "Resolver Subjuego";
    }
  }

  function renderSolverResult(res) {
    // KPI Strip
    $("kpi-street").textContent = String(res.street || "").toUpperCase();
    if (res.isomorphic_flop) {
      const hitTag = res.cache_hit
        ? '<span class="text-emerald">CACHE HIT</span>'
        : '<span class="text-amber">CACHE MISS</span>';
      $("kpi-iso").innerHTML = `Iso <span class="mono">${escapeHtml(res.isomorphic_flop)}</span> · ${hitTag}`;
    } else {
      $("kpi-iso").innerHTML = renderMiniCardsHtml(res.board || []);
    }

    $("kpi-oop-ev").textContent = `${fmt(res.oop_ev, 3)} bb`;
    $("kpi-oop-combos").textContent = `${res.oop_combos} combos OOP`;
    $("kpi-ip-ev").textContent = `${fmt(res.ip_ev, 3)} bb`;
    $("kpi-ip-combos").textContent = `${res.ip_combos} combos IP`;

    $("kpi-exploit").textContent = `${fmt(res.exploitability_pct_pot, 3)}% pot`;
    $("kpi-iters").textContent = `${res.iterations_run} iteraciones`;

    if (res.gto_safety_exploitability_pct != null) {
      $("kpi-safety").textContent = `${fmt(res.gto_safety_exploitability_pct, 3)}% pot`;
      $("kpi-safety").className = "kpi-value mono text-violet";
      $("kpi-safety-sub").textContent = `RNR p=${fmt(res.rnr_p, 2)} · cota peor caso`;
    } else {
      $("kpi-safety").textContent = "GTO Puro";
      $("kpi-safety").className = "kpi-value mono text-emerald";
      $("kpi-safety-sub").textContent = "Sin desvío RNR (p = 0.00)";
    }

    $("kpi-latency").textContent = `${fmt(res.latency_ms, 1)} ms`;
    $("kpi-rake").textContent = `Rake ${fmt((res.rake_pct || 0) * 100, 1)}%`;

    // RNR vs GTO Comparison Banner
    const deltaCard = $("slv-gto-delta-card");
    if (res.gto_comparison) {
      const cmp = res.gto_comparison;
      const dCls = signClass(cmp.rnr_ev_delta_chips);
      const actorTag = res.acting_player === 0 ? "OOP" : "IP";
      const gtoStrats = Object.entries(cmp.gto_aggregate_strategy || {})
        .map(([k, v]) => `${formatActionLabel(k)} ${fmtPct(v, 1)}`)
        .join(" · ");
      const rnrStrats = Object.entries(res.aggregate_strategy || {})
        .map(([k, v]) => `${formatActionLabel(k)} ${fmtPct(v, 1)}`)
        .join(" · ");

      deltaCard.innerHTML = `
        <div class="delta-grid">
          <div>
            <div class="field-label">Ganancia Explotativa · Delta EV RNR vs GTO (${actorTag})</div>
            <div class="delta-main-val mono ${dCls}">
              ${fmtSigned(cmp.rnr_ev_delta_chips, 3)} bb
              <span style="font-size:14px;font-weight:700">(${fmtSigned(cmp.rnr_ev_delta_pct_pot, 2)}% pot)</span>
            </div>
            <div class="card-sub">
              GTO puro OOP ${fmt(cmp.gto_oop_ev, 3)} / IP ${fmt(cmp.gto_ip_ev, 3)} bb · Exploit. GTO ${fmt(cmp.gto_exploitability_pct_pot, 3)}% pot
            </div>
          </div>
          <div class="delta-shift-cols">
            <div>
              <div class="field-label">Frecuencia Agregada GTO (p=0)</div>
              <div class="mono" style="font-size:12px;color:var(--text-dim);margin-top:3px">${escapeHtml(gtoStrats)}</div>
            </div>
            <div>
              <div class="field-label">Frecuencia Agregada RNR (p=${fmt(res.rnr_p, 2)})</div>
              <div class="mono" style="font-size:12px;color:#ddd6fe;margin-top:3px">${escapeHtml(rnrStrats)}</div>
            </div>
          </div>
        </div>
      `;
      deltaCard.classList.remove("hidden");
    } else {
      deltaCard.classList.add("hidden");
    }

    // Legend & Aggregate Strategy Bar
    const actionsOrder = Array.isArray(res.root_actions) ? res.root_actions : Object.keys(res.aggregate_strategy || {});
    $("slv-agg-sub").textContent = `Jugador activo: ${res.acting_player === 0 ? "OOP (0)" : "IP (1)"} · Bote ${fmt(res.pot, 1)} bb · Stack ${fmt(res.effective_stack, 1)} bb`;

    $("slv-legend").innerHTML = actionsOrder
      .map(
        (act) => `
        <span class="legend-item">
          <span class="legend-swatch" style="background:${getActionColor(act)}"></span>
          <span>${escapeHtml(formatActionLabel(act))}</span>
        </span>
      `
      )
      .join("");

    const agg = res.aggregate_strategy || {};
    $("slv-agg-bar").innerHTML = actionsOrder
      .map((act) => {
        const p = Number(agg[act] || 0);
        if (p <= 0.001) return "";
        const label = p >= 0.09 ? `${formatActionLabel(act)} ${fmtPct(p, 1)}` : "";
        return `<div class="stacked-seg" style="width:${(p * 100).toFixed(2)}%;background:${getActionColor(act)}" title="${escapeHtml(formatActionLabel(act))}: ${fmtPct(p, 1)}">${escapeHtml(label)}</div>`;
      })
      .join("");

    // Interactive 13x13 Matrix
    state.solver.cellMap.clear();
    const grid = Array.isArray(res.grid_13x13) ? res.grid_13x13 : [];
    const cellsHtml = [];
    let firstInRange = null;

    grid.forEach((row) => {
      row.forEach((cell) => {
        state.solver.cellMap.set(cell.hand, cell);
        if (cell.in_range && !firstInRange) firstInRange = cell;

        if (!cell.in_range) {
          cellsHtml.push(
            `<div class="mx-cell" data-hand="${cell.hand}"><span class="mx-label">${cell.hand}</span></div>`
          );
        } else {
          const segs = actionsOrder
            .map((act) => {
              const p = Number((cell.strategy || {})[act] || 0);
              if (p <= 0.001) return "";
              return `<div class="mx-bar-seg" style="width:${(p * 100).toFixed(2)}%;background:${getActionColor(act)}"></div>`;
            })
            .join("");
          cellsHtml.push(`
            <div class="mx-cell in-range" data-hand="${cell.hand}" title="${cell.hand} (${cell.combos} combos) · EV ${fmt(cell.ev, 2)} bb">
              <div class="mx-bars">${segs}</div>
              <span class="mx-label">${cell.hand}</span>
              <span class="mx-combos-dot">${cell.combos}</span>
            </div>
          `);
        }
      });
    });

    $("slv-matrix").innerHTML = cellsHtml.join("");
    $("slv-unpin-btn").classList.add("hidden");
    $("slv-pin-hint").textContent = "Hover o clic para fijar celda";

    if (firstInRange) {
      renderCellInspector(firstInRange, actionsOrder);
    } else {
      $("slv-cell-inspector").innerHTML =
        '<div class="empty-state-compact">Ninguna mano en rango tras filtrar bloqueadores del board.</div>';
    }
  }

  function renderCellInspector(cell, actionsOrder) {
    const el = $("slv-cell-inspector");
    if (!cell || !cell.in_range) return;
    const order =
      actionsOrder ||
      (state.solver.lastResult && state.solver.lastResult.root_actions) ||
      Object.keys(cell.strategy || {});

    const rows = order
      .map((act) => {
        const p = Number((cell.strategy || {})[act] || 0);
        const color = getActionColor(act);
        return `
          <tr>
            <td>
              <span class="legend-item">
                <span class="legend-swatch" style="background:${color}"></span>
                <strong>${escapeHtml(formatActionLabel(act))}</strong>
              </span>
            </td>
            <td style="width:40%">
              <div class="inline-bar-track">
                <div class="inline-bar-fill" style="width:${Math.max(p > 0 ? 2 : 0, p * 100).toFixed(1)}%;background:${color}"></div>
              </div>
            </td>
            <td class="num mono">${fmtPct(p, 1)}</td>
          </tr>
        `;
      })
      .join("");

    const bestColor = getActionColor(cell.best_action);
    el.innerHTML = `
      <div class="insp-hand-header">
        <div>
          <div class="insp-hand-name">${escapeHtml(cell.hand)}</div>
          <span class="pill pill-neutral mono">${cell.combos} combos en rango</span>
        </div>
        <div class="insp-ev-box">
          <div class="field-label">EV Condicional</div>
          <div class="mono text-emerald" style="font-size:20px;font-weight:800">${fmt(cell.ev, 3)} bb</div>
          <div style="font-size:11px;color:${bestColor};font-weight:700;margin-top:2px">
            Dominante: ${escapeHtml(formatActionLabel(cell.best_action))}
          </div>
        </div>
      </div>
      <table class="strat-ev-table">
        <thead>
          <tr>
            <th>Acción</th>
            <th>Frecuencia</th>
            <th class="num">%</th>
          </tr>
        </thead>
        <tbody>${rows}</tbody>
      </table>
    `;
  }

  // --------------------------------------------------------------------------
  // TAB 3: INTELIGENCIA DE JUGADORES (SQLite + Modelo Bayesiano 3 Niveles)
  // --------------------------------------------------------------------------
  async function loadPlayersAndPool() {
    try {
      const [playersRes, poolRes] = await Promise.all([
        apiFetch("/v1/players"),
        apiFetch("/v1/pool"),
      ]);
      state.players.roster = Array.isArray(playersRes.players) ? playersRes.players : [];
      state.players.pool = poolRes || { pool_priors: {}, recent_hands: [] };

      const recentCount = (state.players.pool.recent_hands || []).length;
      $("ply-pool-summary").textContent =
        `Pool: ${state.players.roster.length} jugadores · ${recentCount} manos recientes`;

      // Keep selected player or pick first available
      const exists = state.players.roster.some((p) => p.player_id === state.players.selectedId);
      if (!exists) state.players.selectedId = state.players.roster.length ? state.players.roster[0].player_id : null;

      renderPlayerRoster();
      renderRecentHandsTable(state.players.pool.recent_hands || []);
      if (state.players.selectedId !== null) {
        await loadPlayerDetail(state.players.selectedId);
      } else {
        renderEmptyPlayerDetail();
      }
    } catch (_) {
      // error shown globally
    }
  }

  function renderPlayerRoster() {
    const tbody = $("ply-roster-body");
    const q = ($("ply-search").value || "").trim().toLowerCase();
    const list = state.players.roster.filter((p) =>
      !q || String(p.player_id || "").toLowerCase().includes(q)
    );

    if (!list.length) {
      tbody.innerHTML =
        '<tr><td colspan="5" class="empty-cell">No hay jugadores registrados aún. Juega en la Mesa Privada o lanza un Benchmark A/B.</td></tr>';
      return;
    }

    tbody.innerHTML = list
      .map((p) => {
        const hands = p.hands_played ?? p.hands_observed ?? 0;
        const arch = ARCHETYPE_STYLE[p.dominant_archetype] || {
          label: p.dominant_archetype || "—",
          pill: "pill-neutral",
        };
        const hud = p.hud_stats || {};
        const vpip = hud.vpip != null ? `${Math.round(hud.vpip * 100)}` : "—";
        const pfr = hud.pfr != null ? `${Math.round(hud.pfr * 100)}` : "—";
        const net = Number(p.session_net_bb || 0);
        const selected = p.player_id === state.players.selectedId ? "selected-row" : "";
        const driftBadge = p.drift_alert
          ? `<span class="pill pill-crimson" style="margin-left:4px;padding:1px 5px;font-size:9.5px" title="${escapeHtml(p.drift_alert)}">DRIFT</span>`
          : "";
        const fmtBadge = renderTableFormatBadge(p.table_format, true);
        return `
          <tr class="${selected}" data-player-id="${escapeHtml(p.player_id)}">
            <td><strong>${escapeHtml(p.player_id)}</strong> ${fmtBadge}${driftBadge}</td>
            <td class="num mono">${hands}</td>
            <td><span class="pill ${arch.pill}">${escapeHtml(arch.label)}</span></td>
            <td class="num mono">${vpip}/${pfr}</td>
            <td class="num mono ${signClass(net)}">${fmtSigned(net, 1)}</td>
          </tr>
        `;
      })
      .join("");
  }

  async function loadPlayerDetail(playerId) {
    state.players.selectedId = playerId;
    $("ply-roster-body").querySelectorAll("tr[data-player-id]").forEach((row) => {
      row.classList.toggle("selected-row", row.dataset.playerId === playerId);
    });
    try {
      const prof = await apiFetch(`/v1/players/${encodeURIComponent(playerId)}`);
      if (state.players.selectedId !== playerId) return; // another player was picked meanwhile
      state.players.detail = prof;
      renderPlayerDetail(prof);
    } catch (_) {
      // handled
    }
  }

  function renderEmptyPlayerDetail() {
    $("ply-detail-pane").innerHTML = `
      <div class="card empty-detail-card">
        <div class="empty-state-lg">
          <div class="empty-icon">◉</div>
          <h3>Base de Datos Sin Jugadores Todavía</h3>
          <p>Juega algunas manos en <strong>Mesa Privada en Vivo</strong> o ejecuta un <strong>Benchmark A/B</strong> para poblar perfiles Bayesianos en SQLite.</p>
          <div style="margin-top:14px;display:flex;gap:8px;justify-content:center">
            <button type="button" class="btn btn-primary btn-sm" id="ply-jump-table">Ir a Mesa Privada</button>
            <button type="button" class="btn btn-secondary btn-sm" id="ply-jump-bench">Ir a Benchmark A/B</button>
          </div>
        </div>
      </div>
    `;
    const jt = $("ply-jump-table");
    const jb = $("ply-jump-bench");
    if (jt) jt.addEventListener("click", () => switchTab("table"));
    if (jb) jb.addEventListener("click", () => switchTab("bench"));
  }

  // Exact Level-3 CS-RNR Gate mirrors OpponentModeler.get_rnr_guidance()
  function computeNodeRnrGate(node, driftAlert) {
    if (node && node.rnr_p != null && Number.isFinite(Number(node.rnr_p))) {
      return Number(node.rnr_p);
    }
    const pMax = 0.65;
    const klBudget = 0.25;
    const nTotal = Number(node.n_total || 0);
    const tv = Number(node.tv_distance || 0);
    const ci = Number(node.ci95_radius ?? 1.0);
    const kl = Number(node.kl_divergence || 0);
    if (nTotal <= 0 || tv <= ci) return 0.0;
    let p = Math.min(pMax, Math.max(0, ((tv - ci) / 0.25) * pMax));
    if (driftAlert === "gear_shift") p *= 0.5;
    if (kl > klBudget && kl > 1e-9) p *= klBudget / kl;
    return Math.max(0, Math.min(pMax, p));
  }

  function describeDriftAlert(alert, maxDrift) {
    if (!alert) {
      return {
        cls: "drift-ok",
        text: `✓ Régimen Estacionario — sin alertas de Tilt ni cambio de marcha (Drift L1 máx = ${fmt(maxDrift, 3)})`,
      };
    }
    if (alert === "tilt_aggression_spike") {
      return {
        cls: "drift-danger",
        text: `⚡ ALERTA TILT / PICO DE AGRESIÓN DETECTADO — EWMA diverge fuertemente del histórico (Drift L1 = ${fmt(maxDrift, 3)})`,
      };
    }
    if (alert === "tightening_down") {
      return {
        cls: "drift-warn",
        text: `🛡 CONTRACCIÓN DETECTADA (Tightening Down) — incremento reciente de fold / reducción de agresión (Drift L1 = ${fmt(maxDrift, 3)})`,
      };
    }
    return {
      cls: "drift-warn",
      text: `⚙ GEAR SHIFT DETECTADO (${alert}) — peso RNR amortiguado al 50% por seguridad (Drift L1 = ${fmt(maxDrift, 3)})`,
    };
  }

  function formatDistInline(dist) {
    if (!dist) return "—";
    const abbr = { fold: "F", check: "X", call: "C", bet: "B", raise: "R" };
    return Object.entries(dist)
      .map(([k, v]) => `${abbr[k] || k}:${Math.round(Number(v) * 100)}%`)
      .join(" · ");
  }

  function renderPlayerDetail(prof) {
    const pane = $("ply-detail-pane");
    const hands = prof.hands_played ?? prof.hands_observed ?? 0;
    const arch = ARCHETYPE_STYLE[prof.dominant_archetype] || {
      label: prof.dominant_archetype,
      color: "#38bdf8",
      pill: "pill-neutral",
    };
    const drift = describeDriftAlert(prof.drift_alert, prof.max_drift_score);
    const hud = prof.hud_stats || {};

    const hudItems = [
      { k: "VPIP", v: hud.vpip, c: "#38bdf8" },
      { k: "PFR", v: hud.pfr, c: "#10b981" },
      { k: "Gap", v: hud.vpip_pfr_gap, c: "#f59e0b" },
      { k: "3-Bet", v: hud.three_bet, c: "#a78bfa" },
      { k: "F vs 3B", v: hud.fold_to_3bet, c: "#64748b" },
      { k: "Flop CB", v: hud.flop_cbet, c: "#10b981" },
      { k: "F vs CB", v: hud.fold_to_flop_cbet, c: "#f59e0b" },
      { k: "WTSD", v: hud.wtsd, c: "#38bdf8" },
      { k: "Agg Freq", v: hud.agg_freq, c: "#ef4444" },
    ];

    const hudHtml = hudItems
      .map(
        (h) => `
        <div class="hud-tile">
          <span class="hud-k">${h.k}</span>
          <span class="hud-v mono">${fmtPct(h.v, 1)}</span>
          <div class="hud-bar"><span style="width:${Math.min(100, Math.max(0, (h.v || 0) * 100)).toFixed(1)}%;background:${h.c}"></span></div>
        </div>
      `
      )
      .join("");

    // 6-Archetype Dirichlet Posterior Bars
    const archProbs = prof.archetype_probs || {};
    const archBarsHtml = ARCHETYPE_ORDER.map((key) => {
      const p = Number(archProbs[key] || 0);
      const st = ARCHETYPE_STYLE[key] || { label: key, color: "#38bdf8" };
      const isDom = key === prof.dominant_archetype;
      return `
        <div class="arch-row">
          <div class="arch-row-head">
            <span style="font-weight:${isDom ? 700 : 500};color:${isDom ? "#f8fafc" : "var(--text-dim)"}">
              ${escapeHtml(st.label)} ${isDom ? "★" : ""}
            </span>
            <span class="mono" style="font-weight:700;color:${st.color}">${fmtPct(p, 1)}</span>
          </div>
          <div class="arch-track">
            <div class="arch-fill" style="width:${(p * 100).toFixed(1)}%;background:${st.color}"></div>
          </div>
        </div>
      `;
    }).join("");

    // 9 Canonical Nodes & Safe RNR Gate p(I)
    const nodes = prof.node_posteriors || {};
    const nodeRowsHtml = Object.keys(CANONICAL_NODE_LABELS)
      .map((nk) => {
        const n = nodes[nk];
        if (!n) return "";
        const rnrP = computeNodeRnrGate(n, prof.drift_alert);
        const unlocked = rnrP > 1e-4;
        const barPct = Math.min(100, (rnrP / 0.65) * 100);
        const statusTag = unlocked
          ? `<span class="text-violet mono" style="font-weight:700">🔓 p=${fmt(rnrP, 2)}</span>`
          : '<span class="muted mono">🔒 GTO 0.00</span>';
        const sepStatus =
          Number(n.n_total) <= 0
            ? "Sin muestra"
            : Number(n.tv_distance) > Number(n.ci95_radius)
              ? "Separación certif."
              : "Dentro de IC95%";

        return `
          <tr>
            <td>
              <strong>${escapeHtml(CANONICAL_NODE_LABELS[nk])}</strong>
              <div class="node-gto-ref mono">${nk}</div>
            </td>
            <td>
              <div class="node-dist-text mono">${escapeHtml(formatDistInline(n.posterior))}</div>
              <div class="node-gto-ref mono">GTO: ${escapeHtml(formatDistInline(n.gto_reference))}</div>
            </td>
            <td class="num mono">${fmt(n.n_total, 0)} / ${fmt(n.n_ewma, 1)}</td>
            <td class="num mono">±${fmtPct(n.ci95_radius, 1)}</td>
            <td class="num mono">
              <div>KL ${fmt(n.kl_divergence, 3)}</div>
              <div class="node-gto-ref">TV ${fmt(n.tv_distance, 3)}</div>
            </td>
            <td class="num mono ${Number(n.drift_score) >= 0.25 ? "text-amber" : ""}">${fmt(n.drift_score, 2)}</td>
            <td class="rnr-gate-cell">
              <div class="rnr-gate-head">
                ${statusTag}
                <span class="node-gto-ref">${sepStatus}</span>
              </div>
              <div class="rnr-gate-track">
                <div class="rnr-gate-fill" style="width:${barPct.toFixed(1)}%"></div>
              </div>
            </td>
          </tr>
        `;
      })
      .join("");

    // Sizing Tells & Showdown Censoring Table
    const tells = prof.sizing_tells || {};
    const sizingRowsHtml = ["small", "medium", "large", "overbet"]
      .map((bucket) => {
        const t = tells[bucket] || {
          total_bets: 0,
          shown_count: 0,
          censored_count: 0,
          censoring_rate: 0,
          avg_shown_strength: null,
          censoring_adjusted_strength: null,
          tell_flag: null,
        };
        const flagHtml =
          t.tell_flag === "value_heavy"
            ? '<span class="pill pill-crimson">Value-Heavy</span>'
            : t.tell_flag === "bluff_heavy"
              ? '<span class="pill pill-violet">Bluff-Heavy</span>'
              : t.shown_count < 5
                ? '<span class="pill pill-neutral">Protegido (&lt;5 SD)</span>'
                : '<span class="pill pill-emerald">Balanceado</span>';

        const strHtml =
          t.avg_shown_strength != null
            ? `<div class="mono">${fmt(t.avg_shown_strength, 3)}</div><div class="node-gto-ref mono">Adj: ${fmt(t.censoring_adjusted_strength, 3)}</div>`
            : '<span class="muted">—</span>';

        return `
          <tr>
            <td><strong>${escapeHtml(SIZING_BUCKET_LABELS[bucket])}</strong></td>
            <td class="num mono">${t.total_bets}</td>
            <td class="num mono">${t.shown_count}</td>
            <td class="num mono">${t.censored_count}</td>
            <td class="num mono" style="min-width:110px">
              <div>${fmtPct(t.censoring_rate, 1)}</div>
              <div class="inline-bar-track" style="margin-top:3px">
                <div class="inline-bar-fill" style="width:${(Number(t.censoring_rate || 0) * 100).toFixed(1)}%;background:#f59e0b"></div>
              </div>
            </td>
            <td class="num">${strHtml}</td>
            <td>${flagHtml}</td>
          </tr>
        `;
      })
      .join("");

    pane.innerHTML = `
      <div class="card">
        <div class="profile-header-bar">
          <div>
            <div class="profile-id-title">
              <h2>${escapeHtml(prof.player_id)}</h2>
              <span class="pill ${arch.pill}">${escapeHtml(arch.label)} · ${fmtPct(prof.archetype_confidence, 1)}</span>
              ${renderTableFormatBadge(prof.table_format)}
              <span class="pill pill-neutral mono">${hands} manos</span>
            </div>
            <div class="profile-sub-stats mono">
              <span>Neto Sesión: <strong class="${signClass(prof.session_net_bb)}">${fmtSigned(prof.session_net_bb, 2)} bb</strong></span>
              <span>PnL EWMA: <strong class="${signClass(prof.recent_net_bb_ewma)}">${fmtSigned(prof.recent_net_bb_ewma, 2)} bb</strong></span>
              <span>Botes Grandes Perdidos: <strong>${prof.big_pots_lost ?? 0}</strong></span>
              <span>Tiempo Decisión: <strong>${fmt(prof.avg_decision_ms, 0)} ms</strong></span>
            </div>
          </div>
        </div>

        <div class="drift-alert-box ${drift.cls}">
          <span>${escapeHtml(drift.text)}</span>
        </div>

        <div style="margin-top:14px">
          <div class="field-label" style="margin-bottom:7px">Estadísticas HUD</div>
          <div class="hud-grid">${hudHtml}</div>
        </div>
      </div>

      <div class="card">
        <div class="card-header">
          <div>
            <h3>Nivel 1 — Distribución Posterior Bayesiana de Arquetipos (Dirichlet-Multinomial)</h3>
            <p class="card-sub">Mezcla jerárquica que define el prior informativo para cada nodo con baja muestra</p>
          </div>
        </div>
        <div class="arch-bars-grid">${archBarsHtml}</div>
      </div>

      <div class="card">
        <div class="card-header">
          <div>
            <h3>Niveles 2 y 3 — Nodos Canónicos y Compuerta Segura RNR p(I)</h3>
            <p class="card-sub">El peso RNR permanece bloqueado en 0.00 (GTO) hasta certificar separación estadística TV &gt; Radio IC95%</p>
          </div>
        </div>
        <div class="table-scroll">
          <table class="data-table">
            <thead>
              <tr>
                <th>Nodo</th>
                <th>Posterior vs GTO</th>
                <th class="num">n / EWMA</th>
                <th class="num">Radio IC95%</th>
                <th class="num">KL / TV</th>
                <th class="num">Drift</th>
                <th>Compuerta RNR p(I)</th>
              </tr>
            </thead>
            <tbody>${nodeRowsHtml}</tbody>
          </table>
        </div>
      </div>

      <div class="card">
        <div class="card-header">
          <div>
            <h3>Sizing Tells y Control de Censura de Showdown</h3>
            <p class="card-sub">Corrige el sesgo de selección cuando las apuestas provocan fold (censuradas) y bloquea tells con &lt;5 showdowns</p>
          </div>
        </div>
        <div class="table-scroll">
          <table class="data-table">
            <thead>
              <tr>
                <th>Bucket de Sizing</th>
                <th class="num">Apuestas</th>
                <th class="num">Showdowns</th>
                <th class="num">Censuradas</th>
                <th class="num">Tasa Censura</th>
                <th class="num">Fuerza Media</th>
                <th>Tell Flag</th>
              </tr>
            </thead>
            <tbody>${sizingRowsHtml}</tbody>
          </table>
        </div>
      </div>
    `;
  }

  function renderRecentHandsTable(hands) {
    const tbody = $("ply-recent-hands-body");
    $("ply-recent-count").textContent = `${hands.length} manos`;
    if (!hands.length) {
      tbody.innerHTML = '<tr><td colspan="8" class="empty-cell">Sin manos persistidas todavía en SQLite.</td></tr>';
      return;
    }

    tbody.innerHTML = hands
      .map(
        (h) => `
        <tr>
          <td class="mono" style="font-size:11px">${escapeHtml(h.hand_id)}</td>
          <td><strong>${escapeHtml(h.hero_id)}</strong> <span class="muted">vs</span> ${escapeHtml(h.villain_id)}</td>
          <td>${renderMiniCardsHtml(h.board || [])}</td>
          <td class="mono">${escapeHtml(String(h.final_street || "").toUpperCase())}</td>
          <td class="num mono">${fmt(h.pot_bb, 1)} bb</td>
          <td class="num mono ${signClass(h.hero_net_bb)}">${fmtSigned(h.hero_net_bb, 2)} bb</td>
          <td class="num mono ${signClass(h.aivat_net_bb)}">${fmtSigned(h.aivat_net_bb, 2)} bb</td>
          <td>${h.went_to_showdown ? '<span class="pill pill-emerald">SD</span>' : '<span class="pill pill-neutral">Fold</span>'}</td>
        </tr>
      `
      )
      .join("");
  }

  // --------------------------------------------------------------------------
  // TAB 4: ARENA BENCHMARK A/B (Duplicate Match + AIVAT)
  // --------------------------------------------------------------------------
  async function loadBenchmarkHistory() {
    try {
      const data = await apiFetch("/v1/benchmarks");
      state.bench.history = Array.isArray(data.benchmarks) ? data.benchmarks : [];
      renderBenchmarkHistoryTable();
    } catch (_) {
      // handled
    }
  }

  function renderBenchmarkHistoryTable() {
    const tbody = $("bnc-history-body");
    const list = state.bench.history;
    if (!list.length) {
      tbody.innerHTML =
        '<tr><td colspan="8" class="empty-cell">No hay benchmarks guardados todavía. Ejecuta tu primer experimento A/B arriba.</td></tr>';
      return;
    }

    tbody.innerHTML = list
      .map((run) => {
        const s = run.summary || {};
        const raw = s.raw || {};
        const aivatDup = s.aivat_duplicate_paired || s.aivat || {};
        const vr = s.variance_reduction_aivat_vs_raw;
        const selected = run.id === state.bench.selectedRunId ? "selected-row" : "";
        return `
          <tr class="${selected}" data-bench-id="${run.id}">
            <td class="mono">#${run.id}</td>
            <td><strong>${escapeHtml(run.name)}</strong></td>
            <td>${escapeHtml(run.hero_name)} <span class="muted">vs</span> ${escapeHtml(run.villain_name)}</td>
            <td class="num mono">${run.hands}</td>
            <td class="num mono ${signClass(raw.bb_per_100)}">${fmtSigned(raw.bb_per_100, 1)}</td>
            <td class="num mono ${signClass(aivatDup.bb_per_100)}"><strong>${fmtSigned(aivatDup.bb_per_100, 1)}</strong></td>
            <td class="num mono text-cyan">${vr != null ? `${fmt(vr, 2)}×` : "—"}</td>
            <td class="num mono">${fmt(s.latency_p50_ms, 1)} / ${fmt(s.latency_p95_ms, 1)} ms</td>
          </tr>
        `;
      })
      .join("");
  }

  async function runBenchmark() {
    if (state.bench.busy) return;
    const opponent = $("bnc-opponent").value;
    const deals = Number($("bnc-deals").value || 40);
    const rakePct = Number($("bnc-rake").value || 0.05);
    const rakeCapBb = rakePct > 0 ? 3.0 : 0.0;
    const seed = Number($("bnc-seed").value || 2026);
    const abCompare = Boolean($("bnc-ab-mode").checked);

    state.bench.busy = true;
    state.bench.startedAt = performance.now();
    $("btn-run-bench").disabled = true;
    $("bnc-spinner").classList.remove("hidden");
    $("bnc-btn-label").textContent = "Ejecutando...";
    $("bnc-progress").classList.remove("hidden");
    $("bnc-progress-text").textContent = `Ejecutando ${deals * 2} manos espejadas ${abCompare ? "× 2 brazos (GTO vs RNR)" : "(GTO)"}... 0.0s`;

    clearInterval(state.bench.timerHandle);
    state.bench.timerHandle = setInterval(() => {
      const sec = ((performance.now() - state.bench.startedAt) / 1000).toFixed(1);
      $("bnc-progress-text").textContent = `Ejecutando Duplicate Match + AIVAT (${deals * 2} manos${abCompare ? " × 2 brazos" : ""})... ${sec}s`;
    }, 200);

    try {
      const res = await apiFetch("/v1/benchmarks/run", {
        method: "POST",
        body: {
          opponent,
          deals,
          rake_pct: rakePct,
          rake_cap_bb: rakeCapBb,
          seed,
          ab_compare_rnr: abCompare,
        },
      });
      state.bench.selectedRunId = null;
      renderBenchmarkResults(res.arm_a_gto, res.arm_b_rnr || null, res.villain_profile_after_match || null);
      await loadBenchmarkHistory();
      refreshServerStatus();
    } catch (_) {
      // handled
    } finally {
      clearInterval(state.bench.timerHandle);
      state.bench.busy = false;
      $("btn-run-bench").disabled = false;
      $("bnc-spinner").classList.add("hidden");
      $("bnc-btn-label").textContent = "Ejecutar Benchmark A/B";
      $("bnc-progress").classList.add("hidden");
    }
  }

  function renderArmCardHtml(arm, role, label, accentClass) {
    const raw = arm.raw || {};
    const aiev = arm.all_in_ev || {};
    const dup = arm.duplicate_paired;
    const aivatDup = arm.aivat_duplicate_paired || arm.aivat || {};
    const aivatLabel = arm.aivat_duplicate_paired ? "AIVAT + Duplicate bb/100" : "AIVAT bb/100";

    const fmtCi = (m) => (m ? `IC95% [${fmtSigned(m.ci95_low, 1)}, ${fmtSigned(m.ci95_high, 1)}]` : "No disponible");

    return `
      <div class="card arm-card ${accentClass}">
        <div class="card-header">
          <div>
            <h2>${escapeHtml(label)}</h2>
            <p class="card-sub">${escapeHtml(arm.hero_name)} vs ${escapeHtml(arm.villain_name)} · ${arm.hands} manos (${arm.duplicate_pairs} pares dup.)</p>
          </div>
          <span class="pill ${role === "B" ? "pill-violet" : "pill-cyan"}">${role === "B" ? "RNR Adaptativo" : "GTO Base"}</span>
        </div>

        <div class="arm-metrics-grid">
          <div class="arm-metric-tile">
            <div class="arm-m-label">Raw bb/100</div>
            <div class="arm-m-val mono ${signClass(raw.bb_per_100)}">${fmtSigned(raw.bb_per_100, 2)}</div>
            <div class="arm-m-ci mono">${fmtCi(raw)}</div>
          </div>
          <div class="arm-metric-tile">
            <div class="arm-m-label">Duplicate Paired bb/100</div>
            <div class="arm-m-val mono ${dup ? signClass(dup.bb_per_100) : ""}">${dup ? fmtSigned(dup.bb_per_100, 2) : "—"}</div>
            <div class="arm-m-ci mono">${fmtCi(dup)}</div>
          </div>
          <div class="arm-metric-tile">
            <div class="arm-m-label">All-In EV bb/100</div>
            <div class="arm-m-val mono ${signClass(aiev.bb_per_100)}">${fmtSigned(aiev.bb_per_100, 2)}</div>
            <div class="arm-m-ci mono">${fmtCi(aiev)}</div>
          </div>
          <div class="arm-metric-tile featured">
            <div class="arm-m-label">${aivatLabel}</div>
            <div class="arm-m-val mono ${signClass(aivatDup.bb_per_100)}">${fmtSigned(aivatDup.bb_per_100, 2)}</div>
            <div class="arm-m-ci mono">${fmtCi(aivatDup)}</div>
          </div>
        </div>

        <div class="arm-footer-pills">
          <span class="pill pill-emerald mono">Var. Red. AIVAT: ${fmt(arm.variance_reduction_aivat_vs_raw, 2)}×</span>
          ${arm.variance_reduction_dup_vs_raw != null ? `<span class="pill pill-cyan mono">Var. Red. Dup: ${fmt(arm.variance_reduction_dup_vs_raw, 2)}×</span>` : ""}
          ${arm.rnr_activations != null ? `<span class="pill pill-violet mono">Activaciones RNR: ${arm.rnr_activations}</span>` : ""}
          <span class="pill pill-neutral mono">Latencia p50/p95: ${fmt(arm.latency_p50_ms, 1)} / ${fmt(arm.latency_p95_ms, 1)} ms</span>
        </div>
      </div>
    `;
  }

  function renderBenchmarkResults(armA, armB, villainProfileAfter) {
    if (!armA) return;

    // A/B Delta Banner
    const deltaBanner = $("bnc-delta-banner");
    if (armB) {
      const estA = armA.aivat_duplicate_paired || armA.aivat || armA.raw;
      const estB = armB.aivat_duplicate_paired || armB.aivat || armB.raw;
      const deltaBb100 = Number(estB.bb_per_100 || 0) - Number(estA.bb_per_100 || 0);
      deltaBanner.innerHTML = `
        <div>
          <div class="field-label">Diferencia A/B Estimada (AIVAT + Duplicate)</div>
          <div class="mono ${signClass(deltaBb100)}" style="font-size:21px;font-weight:800;margin-top:2px">
            Δ (RNR − GTO): ${fmtSigned(deltaBb100, 2)} bb/100
          </div>
        </div>
        <div class="arm-footer-pills">
          <span class="pill pill-cyan mono">GTO: ${fmtSigned(estA.bb_per_100, 1)} bb/100</span>
          <span class="pill pill-violet mono">RNR: ${fmtSigned(estB.bb_per_100, 1)} bb/100</span>
          <span class="pill pill-violet mono">RNR Activaciones: ${armB.rnr_activations ?? 0}</span>
        </div>
      `;
      deltaBanner.classList.remove("hidden");
    } else {
      deltaBanner.classList.add("hidden");
    }

    // Side-by-side Arm Cards
    const grid = $("bnc-arms-grid");
    if (armB) {
      grid.innerHTML =
        renderArmCardHtml(armA, "A", "Brazo A — GTO Puro (DCFR+)", "arm-card-a") +
        renderArmCardHtml(armB, "B", "Brazo B — RNR Adaptativo (Bayesiano)", "arm-card-b");
    } else {
      grid.innerHTML = `<div class="bench-empty-span">${renderArmCardHtml(
        armA,
        "A",
        `Resultado Seleccionado — ${armA.hero_name}`,
        "arm-card-a"
      )}</div>`;
    }

    // Charts Row
    $("bnc-charts-grid").classList.remove("hidden");
    renderForestPlotSvg(armA, armB);
    renderStreetEvChart(armA, armB);

    // Post-match Villain Profile Summary
    const vpCard = $("bnc-villain-after");
    if (villainProfileAfter) {
      const arch = ARCHETYPE_STYLE[villainProfileAfter.dominant_archetype] || {
        label: villainProfileAfter.dominant_archetype,
        pill: "pill-neutral",
      };
      vpCard.innerHTML = `
        <div class="profile-header-bar" style="align-items:center">
          <div>
            <div class="field-label">Perfil Bayesiano Aprendido Tras el Match (Brazo B)</div>
            <div style="display:flex;align-items:center;gap:10px;margin-top:5px;flex-wrap:wrap">
              <strong>${escapeHtml(villainProfileAfter.player_id)}</strong>
              <span class="pill ${arch.pill}">${escapeHtml(arch.label)} · ${fmtPct(villainProfileAfter.archetype_confidence, 1)}</span>
              ${renderTableFormatBadge(villainProfileAfter.table_format)}
              <span class="pill pill-neutral mono">${villainProfileAfter.hands_played} manos en DB</span>
              ${villainProfileAfter.drift_alert ? `<span class="pill pill-crimson">Alerta: ${escapeHtml(villainProfileAfter.drift_alert)}</span>` : '<span class="pill pill-emerald">Sin deriva</span>'}
            </div>
          </div>
          <button type="button" class="btn btn-secondary btn-sm" id="btn-inspect-bench-villain">
            Inspeccionar Perfil Completo →
          </button>
        </div>
      `;
      vpCard.classList.remove("hidden");
      $("btn-inspect-bench-villain").addEventListener("click", () => {
        state.players.selectedId = villainProfileAfter.player_id;
        switchTab("players");
      });
    } else {
      vpCard.classList.add("hidden");
    }
  }

  function renderForestPlotSvg(armA, armB) {
    const legendEl = $("bnc-forest-legend");
    legendEl.innerHTML = `
      <span class="legend-item"><span class="legend-swatch" style="background:#38bdf8"></span>${escapeHtml(armA.hero_name || "Brazo A")}</span>
      ${armB ? `<span class="legend-item"><span class="legend-swatch" style="background:#a78bfa"></span>${escapeHtml(armB.hero_name || "Brazo B")}</span>` : ""}
    `;

    const rows = [];
    const pushEstimator = (label, keyA, keyB) => {
      const mA = armA[keyA];
      const mB = armB ? armB[keyB] : null;
      if (mA) rows.push({ label: armB ? `${label} (A)` : label, est: mA, color: "#38bdf8" });
      if (mB) rows.push({ label: `${label} (B)`, est: mB, color: "#a78bfa" });
    };

    pushEstimator("Raw", "raw", "raw");
    pushEstimator("Duplicate", "duplicate_paired", "duplicate_paired");
    pushEstimator("AIVAT", "aivat", "aivat");
    pushEstimator("AIVAT+Dup", "aivat_duplicate_paired", "aivat_duplicate_paired");

    if (!rows.length) {
      $("bnc-forest-svg").innerHTML = '<div class="empty-state-compact">Sin estimadores disponibles.</div>';
      return;
    }

    let minX = 0;
    let maxX = 0;
    rows.forEach((r) => {
      minX = Math.min(minX, Number(r.est.ci95_low || 0), Number(r.est.bb_per_100 || 0));
      maxX = Math.max(maxX, Number(r.est.ci95_high || 0), Number(r.est.bb_per_100 || 0));
    });
    const span = Math.max(20, maxX - minX);
    const pad = span * 0.14;
    const domMin = minX - pad;
    const domMax = maxX + pad;

    const width = 620;
    const leftM = 112;
    const rightM = 90;
    const topM = 18;
    const rowH = 34;
    const botM = 34;
    const plotW = width - leftM - rightM;
    const height = topM + rows.length * rowH + botM;

    const sx = (v) => leftM + ((v - domMin) / (domMax - domMin)) * plotW;
    const zeroX = sx(0);

    // 5 clean axis ticks
    const tickCount = 5;
    const ticksHtml = [];
    for (let i = 0; i <= tickCount; i += 1) {
      const val = domMin + (i / tickCount) * (domMax - domMin);
      const x = sx(val);
      ticksHtml.push(`
        <line x1="${x.toFixed(1)}" y1="${topM}" x2="${x.toFixed(1)}" y2="${height - botM}" stroke="#1f2937" stroke-width="1" />
        <text x="${x.toFixed(1)}" y="${height - 12}" text-anchor="middle" fill="#64748b" font-size="10.5" font-family="ui-monospace, monospace">${Math.round(val)}</text>
      `);
    }

    const rowsSvg = rows
      .map((r, idx) => {
        const y = topM + idx * rowH + rowH / 2;
        const xLo = sx(Number(r.est.ci95_low || 0));
        const xHi = sx(Number(r.est.ci95_high || 0));
        const xMid = sx(Number(r.est.bb_per_100 || 0));
        const valText = `${fmtSigned(r.est.bb_per_100, 1)}`;
        const seText = `±${fmt(1.96 * Number(r.est.se_bb_per_100 || 0), 1)}`;
        return `
          <g>
            <text x="${leftM - 10}" y="${y + 4}" text-anchor="end" fill="#cbd5e1" font-size="11.5" font-weight="600">${escapeHtml(r.label)}</text>
            <line x1="${xLo.toFixed(1)}" y1="${y}" x2="${xHi.toFixed(1)}" y2="${y}" stroke="${r.color}" stroke-width="3" stroke-linecap="round" opacity="0.9" />
            <line x1="${xLo.toFixed(1)}" y1="${y - 6}" x2="${xLo.toFixed(1)}" y2="${y + 6}" stroke="${r.color}" stroke-width="2" />
            <line x1="${xHi.toFixed(1)}" y1="${y - 6}" x2="${xHi.toFixed(1)}" y2="${y + 6}" stroke="${r.color}" stroke-width="2" />
            <polygon points="${xMid.toFixed(1)},${y - 6} ${(xMid + 6).toFixed(1)},${y} ${xMid.toFixed(1)},${y + 6} ${(xMid - 6).toFixed(1)},${y}" fill="${r.color}" stroke="#0b0f17" stroke-width="1.5" />
            <text x="${width - rightM + 10}" y="${y + 4}" text-anchor="start" fill="#f1f5f9" font-size="11" font-family="ui-monospace, monospace" font-weight="700">${valText} <tspan fill="#64748b" font-weight="500">${seText}</tspan></text>
          </g>
        `;
      })
      .join("");

    $("bnc-forest-svg").innerHTML = `
      <svg viewBox="0 0 ${width} ${height}" role="img" aria-label="Forest Plot de intervalos de confianza al 95%">
        ${ticksHtml.join("")}
        <line x1="${zeroX.toFixed(1)}" y1="${topM - 4}" x2="${zeroX.toFixed(1)}" y2="${height - botM + 4}" stroke="#94a3b8" stroke-width="1.5" stroke-dasharray="4 3" />
        ${rowsSvg}
        <text x="${(leftM + plotW / 2).toFixed(1)}" y="${height - 1}" text-anchor="middle" fill="#64748b" font-size="10">Winrate (bb/100) con Intervalo de Confianza 95%</text>
      </svg>
    `;
  }

  function renderStreetEvChart(armA, armB) {
    const container = $("bnc-street-chart");
    const streets = [
      { key: "preflop", label: "Preflop" },
      { key: "flop", label: "Flop" },
      { key: "turn", label: "Turn" },
      { key: "river", label: "River" },
    ];

    const mapA = armA.ev_by_final_street || {};
    const mapB = armB ? armB.ev_by_final_street || {} : {};

    let maxAbs = 10;
    streets.forEach(({ key }) => {
      if (mapA[key] != null) maxAbs = Math.max(maxAbs, Math.abs(Number(mapA[key])));
      if (mapB[key] != null) maxAbs = Math.max(maxAbs, Math.abs(Number(mapB[key])));
    });

    const buildBarRow = (tag, val, colorPos, colorNeg) => {
      if (val === undefined || val === null) {
        return `
          <div class="diverge-row">
            <span class="muted mono">${tag}</span>
            <div class="diverge-track"><div class="diverge-zero"></div></div>
            <span class="num mono muted">—</span>
          </div>
        `;
      }
      const n = Number(val);
      const pct = Math.min(50, (Math.abs(n) / maxAbs) * 50);
      const left = n >= 0 ? 50 : 50 - pct;
      const bg = n >= 0 ? colorPos : colorNeg;
      return `
        <div class="diverge-row">
          <span class="mono" style="color:var(--text-dim)">${tag}</span>
          <div class="diverge-track">
            <div class="diverge-zero"></div>
            <div class="diverge-fill" style="left:${left.toFixed(2)}%;width:${Math.max(1.5, pct).toFixed(2)}%;background:${bg}"></div>
          </div>
          <span class="num mono ${signClass(n)}" style="text-align:right;font-weight:700">${fmtSigned(n, 1)}</span>
        </div>
      `;
    };

    container.innerHTML = streets
      .map(
        ({ key, label }) => `
        <div class="street-group">
          <div class="street-group-label">
            <span>${label}</span>
            <span class="muted mono" style="font-weight:500;font-size:11px">bb/100</span>
          </div>
          ${buildBarRow(armB ? "GTO (A)" : "AIVAT", mapA[key], "#38bdf8", "#ef4444")}
          ${armB ? buildBarRow("RNR (B)", mapB[key], "#a78bfa", "#f59e0b") : ""}
        </div>
      `
      )
      .join("");
  }

  // --------------------------------------------------------------------------
  // TAB CUSTOM: SIMULADOR CUSTOM (2–9 JUGADORES · 100% MANUAL / MIXTO)
  // --------------------------------------------------------------------------
  function clearCustomSimTimer() {
    if (state.custom.sim.timerId !== null) {
      clearTimeout(state.custom.sim.timerId);
      state.custom.sim.timerId = null;
    }
  }

  function cancelCustomSimPending() {
    clearCustomSimTimer();
    state.custom.sim.generation += 1;
  }

  function scheduleCustomSimTick(overrideDelayMs = null) {
    clearCustomSimTimer();
    const sim = state.custom.sim;
    const s = state.custom.session;
    if (
      !sim.running ||
      state.activeTab !== "custom" ||
      state.custom.stepping ||
      state.custom.busy ||
      state.custom.seatModal.open ||
      state.custom.pickerModal.open ||
      !s ||
      s.awaiting_cards
    ) {
      return;
    }

    let delay = null;
    if (s.finished) {
      if (!sim.autoNext) return;
      delay = overrideDelayMs !== null ? overrideDelayMs : 2200;
    } else if (s.pending_bot_step) {
      delay = overrideDelayMs !== null ? overrideDelayMs : sim.speedMs;
    } else {
      // Human Hero's turn or manual seat: cleanly pause until user acts
      return;
    }

    const gen = sim.generation;
    sim.timerId = setTimeout(() => {
      sim.timerId = null;
      if (gen !== state.custom.sim.generation) return;
      runCustomSimStep({ fromTicker: true });
    }, delay);
  }

  async function runCustomSimStep({ fromTicker = false } = {}) {
    if (state.custom.stepping || state.custom.busy) return;
    const s = state.custom.session;
    if (!s || s.awaiting_cards) return;
    if (fromTicker && (!state.custom.sim.running || state.activeTab !== "custom")) return;

    let payload = null;
    if (s.finished) {
      if (fromTicker && !state.custom.sim.autoNext) return;
      payload = { session_id: s.session_id, auto_next_hand: true };
    } else if (s.pending_bot_step) {
      payload = { session_id: s.session_id, auto_next_hand: false };
    } else if (!fromTicker && s.actor_controller === "manual") {
      payload = { session_id: s.session_id, auto_next_hand: false, simulate_manual: true };
    } else {
      return;
    }

    const gen = state.custom.sim.generation;
    const sid = s.session_id;
    state.custom.stepping = true;
    renderCustomSimBar(s);

    try {
      const data = await apiFetch("/v1/custom-table/step", {
        method: "POST",
        body: payload,
      });
      if (
        gen === state.custom.sim.generation &&
        state.custom.session &&
        state.custom.session.session_id === sid
      ) {
        state.custom.session = data;
        renderCustomSession(data);
        if (data.finished) {
          refreshCustomKnownPlayers();
          refreshServerStatus();
        }
      }
    } catch (_) {
      if (fromTicker) {
        state.custom.sim.running = false;
      }
    } finally {
      state.custom.stepping = false;
      renderCustomSimBar(state.custom.session);
      scheduleCustomSimTick();
    }
  }

  function stopCustomSyncPolling() {
    if (state.custom.sync.timerId !== null) {
      clearInterval(state.custom.sync.timerId);
      state.custom.sync.timerId = null;
    }
  }

  function startCustomSyncPolling() {
    stopCustomSyncPolling();
    if (!state.custom.sync.enabled || state.activeTab !== "custom") return;
    state.custom.sync.timerId = setInterval(() => {
      pollCustomSessionOnce();
    }, 600);
  }

  async function refreshCustomSessionsList() {
    const sel = $("ct-session-select");
    if (!sel) return;
    try {
      const res = await apiFetch("/v1/custom-table/sessions");
      const list = Array.isArray(res && res.sessions) ? res.sessions : [];
      state.custom.sessionsList = list;
      const curSid = state.custom.session ? state.custom.session.session_id : "";
      if (!list.length) {
        sel.innerHTML = '<option value="">(sin sesiones activas)</option>';
        return;
      }
      sel.innerHTML = list
        .map(
          (item) =>
            `<option value="${esc(item.session_id)}" ${item.session_id === curSid ? "selected" : ""}>${esc(item.session_id)} · ${esc(item.name)} (${item.num_seats}J · M#${item.hand_number})</option>`
        )
        .join("");
      if (curSid) sel.value = curSid;
    } catch (_) {
      // Non-fatal
    }
  }

  async function attachCustomSession(sessionId) {
    if (!sessionId) return;
    cancelCustomSimPending();
    try {
      const data = await apiFetch(`/v1/custom-table/${encodeURIComponent(sessionId)}`);
      state.custom.session = data;
      state.custom.sync.lastVersion = Number(data.state_version || 0);
      renderCustomSession(data);
      refreshCustomSessionsList();
      scheduleCustomSimTick();
    } catch (_) {
      // handled by apiFetch
    }
  }

  async function pollCustomSessionOnce() {
    if (
      !state.custom.sync.enabled ||
      state.activeTab !== "custom" ||
      state.custom.sync.inFlight ||
      state.custom.busy ||
      state.custom.stepping ||
      state.custom.seatModal.open ||
      state.custom.pickerModal.open
    ) {
      return;
    }
    const s = state.custom.session;
    if (!s || !s.session_id) return;
    state.custom.sync.inFlight = true;
    try {
      const res = await fetch(`/v1/custom-table/${encodeURIComponent(s.session_id)}`);
      if (!res.ok) return;
      const data = await res.json();
      const ver = Number(data && data.state_version ? data.state_version : 0);
      if (ver !== state.custom.sync.lastVersion) {
        state.custom.sync.lastVersion = ver;
        state.custom.session = data;
        renderCustomSession(data);
      }
    } catch (_) {
      // Ignore transient poll errors
    } finally {
      state.custom.sync.inFlight = false;
    }
  }

  async function updateCustomOptions(opts) {
    const s = state.custom.session;
    if (!s) return null;
    return customApiPost("/v1/custom-table/options", {
      session_id: s.session_id,
      ...opts,
    });
  }

  function renderCustomSimBar(s) {
    const bar = $("ct-sim-bar");
    const statusPill = $("ct-sim-status-pill");
    const toggleBtn = $("btn-ct-sim-toggle");
    const stepBtn = $("btn-ct-sim-step");
    const speedSel = $("ct-sim-speed");
    const ecoCb = $("ct-sim-eco");
    const autoNextCb = $("ct-sim-autonext");
    const heroAutoCb = $("ct-sim-hero-auto");
    const syncCb = $("ct-sim-sync");
    const verEl = $("ct-state-version");
    if (!bar || !statusPill || !toggleBtn || !stepBtn) return;

    const sim = state.custom.sim;
    const isHeroHumanTurn = Boolean(
      s && !s.finished && !s.awaiting_cards && !s.pending_bot_step && s.actor_seat === s.hero_seat
    );
    const isLiveActive = Boolean(
      s && sim.running && !s.finished && !s.awaiting_cards && s.pending_bot_step
    );

    if (!s) {
      statusPill.className = "ct-sim-status-pill is-paused";
      statusPill.textContent = "⏸ PAUSADO";
    } else if (s.finished) {
      statusPill.className = "ct-sim-status-pill is-showdown";
      statusPill.textContent = "✓ SHOWDOWN";
    } else if (isHeroHumanTurn) {
      statusPill.className = "ct-sim-status-pill is-turn";
      statusPill.textContent = "★ TU TURNO";
    } else if (isLiveActive) {
      statusPill.className = "ct-sim-status-pill is-live";
      statusPill.textContent = "● EN VIVO";
    } else {
      statusPill.className = "ct-sim-status-pill is-paused";
      statusPill.textContent = "⏸ PAUSADO";
    }

    bar.classList.toggle("is-live", Boolean(s && (sim.running || state.custom.sync.enabled)));

    toggleBtn.disabled = !s;
    if (sim.running) {
      toggleBtn.textContent = "⏸ Pausar Bot";
      toggleBtn.className = "btn btn-secondary btn-sm";
    } else {
      toggleBtn.textContent = "▶ Iniciar Bot";
      toggleBtn.className = "btn btn-primary btn-sm";
    }

    const canManualStep = Boolean(
      s && !s.awaiting_cards && (s.pending_bot_step || s.finished || s.actor_controller === "manual")
    );
    stepBtn.disabled = !canManualStep || state.custom.busy || state.custom.stepping;
    stepBtn.title = isHeroHumanTurn
      ? "Es tu turno: actúa abajo o activa Hero Autopilot"
      : "Avanzar exactamente 1 acción en la mesa";

    if (speedSel && Number(speedSel.value) !== sim.speedMs) {
      speedSel.value = String(sim.speedMs);
    }
    if (ecoCb) {
      ecoCb.checked = Boolean(s && s.dynamic_ecosystem);
      ecoCb.disabled = !s || state.custom.busy;
    }
    if (autoNextCb) autoNextCb.checked = Boolean(sim.autoNext);
    if (heroAutoCb) {
      heroAutoCb.checked = Boolean(s && s.hero_autopilot);
      heroAutoCb.disabled = !s || state.custom.busy;
    }
    if (syncCb) syncCb.checked = Boolean(state.custom.sync.enabled);
    if (verEl) {
      verEl.textContent = `v${Number(s && s.state_version ? s.state_version : 0)}`;
    }
  }

  async function initCustomTabIfNeeded() {
    if (!state.custom.initialized) {
      state.custom.initialized = true;
      const knownPlayers = refreshCustomKnownPlayers();
      try {
        const res = await apiFetch("/v1/custom-table/presets");
        if (res && res.presets) {
          state.custom.presets = res.presets;
        }
      } catch (_) {
        state.custom.presets = CUSTOM_FALLBACK_PRESETS;
      }
      populateBuilderFromPreset("live_6max_autopilot");
      setCustomBuilderOpen(false);
      await knownPlayers;
      await launchCustomPreset("live_6max_autopilot");
      // Creating a table already refreshes the session list.
      if (!state.custom.session) await refreshCustomSessionsList();
      return;
    }
    await Promise.all([refreshCustomKnownPlayers(), refreshCustomSessionsList()]);
    scheduleCustomSimTick();
    if (state.custom.sync.enabled) startCustomSyncPolling();
  }

  async function refreshCustomKnownPlayers() {
    try {
      const res = await apiFetch("/v1/players");
      const list = Array.isArray(res && res.players) ? res.players : [];
      state.custom.knownPlayers = list;
      const dl = $("ct-known-players");
      if (dl) {
        dl.innerHTML = list
          .map((p) => {
            const arch = ARCHETYPE_STYLE[p.dominant_archetype]
              ? ARCHETYPE_STYLE[p.dominant_archetype].label
              : (p.dominant_archetype || "");
            return `<option value="${esc(p.player_id)}">${esc(arch)} (${Number(p.hands_played || 0)}h)</option>`;
          })
          .join("");
      }
    } catch (_) {
      // Non-fatal autocomplete refresh failure
    }
  }

  function getCustomPresetData(key) {
    const src = state.custom.presets || CUSTOM_FALLBACK_PRESETS;
    return src[key] || CUSTOM_FALLBACK_PRESETS[key] || null;
  }

  function setCustomBuilderOpen(open) {
    state.custom.builderOpen = Boolean(open);
    const drawer = $("ct-builder-drawer");
    if (drawer) drawer.classList.toggle("hidden", !state.custom.builderOpen);
  }

  function populateBuilderFromPreset(presetKey) {
    const p = getCustomPresetData(presetKey);
    if (!p) return;
    $("ctb-name").value = p.name || "";
    $("ctb-sb").value = String(p.small_blind ?? 0.5);
    $("ctb-bb").value = String(p.big_blind ?? 1.0);
    $("ctb-ante").value = String(p.ante ?? 0.0);
    $("ctb-rake-pct").value = String(Number(((p.rake_pct ?? 0.05) * 100).toFixed(2)));
    $("ctb-rake-cap").value = String(p.rake_cap_bb ?? 3.0);
    $("ctb-deck-mode").value = p.deck_mode === "manual" ? "manual" : "auto";
    if ($("ctb-step-mode")) {
      $("ctb-step-mode").checked = p.step_mode !== undefined ? Boolean(p.step_mode) : true;
    }
    if ($("ctb-dynamic-eco")) {
      $("ctb-dynamic-eco").checked = Boolean(p.dynamic_ecosystem);
    }
    $("ctb-straddle").checked = Boolean(p.straddle);
    $("ctb-advisor").checked = p.advisor_enabled !== false;
    $("ctb-autotopup").checked = Boolean(p.auto_top_up);
    $("ctb-init-board").value = "";
    $("ctb-init-pot").value = "";
    const seatCount = Math.max(1, (p.seats || []).length);
    const heroIdx = Number(p.hero_seat || 0) % seatCount;
    state.custom.builderSeats = (p.seats || []).map((s, idx) => ({
      player_id: s.player_id || `Jugador_${idx + 1}`,
      controller: s.controller || "manual",
      stack_bb: Number(s.stack_bb || 100),
      hole_cards:
        idx === heroIdx
          ? (Array.isArray(s.hole_cards) ? s.hole_cards.join("") : String(s.hole_cards || ""))
          : "",
    }));
    state.custom.builderBtnSeat = Number(p.button_seat || 0) % seatCount;
    state.custom.builderHeroSeat = heroIdx;
    updateBuilderBoardPreview();
    renderBuilderRoster();
  }

  function updateBuilderBoardPreview() {
    const input = $("ctb-init-board");
    const preview = $("ctb-init-board-preview");
    if (!input || !preview) return;
    const raw = input.value.trim();
    if (!raw) {
      preview.innerHTML = '<span class="muted" style="font-size:11px">Vacío = inicio estándar en Preflop</span>';
      return;
    }
    const cards = parseCardCodes(raw);
    if (!cards.length) {
      preview.innerHTML = '<span class="text-crimson" style="font-size:11px">Formato inválido (ej. Ah7d2c)</span>';
      return;
    }
    const validLen = [3, 4, 5].includes(cards.length);
    const tag = validLen
      ? `<span class="pill pill-emerald">${cards.length === 3 ? "Flop" : cards.length === 4 ? "Turn" : "River"}</span>`
      : '<span class="pill pill-crimson">Requiere 0, 3, 4 o 5 cartas</span>';
    preview.innerHTML = `${renderMiniCardsHtml(cards)} ${tag}`;
  }

  function computePositionLabel(seatIdx, btnSeat, totalSeats) {
    const labels = POSITION_TABLES[totalSeats] || ["BTN", "SB", "BB"];
    const rel = (seatIdx - btnSeat + totalSeats) % totalSeats;
    return labels[rel] || `S${seatIdx + 1}`;
  }

  function renderBuilderRoster() {
    const seats = state.custom.builderSeats;
    const n = seats.length;
    if (state.custom.builderBtnSeat >= n) state.custom.builderBtnSeat = 0;
    if (state.custom.builderHeroSeat >= n) state.custom.builderHeroSeat = 0;

    const btnSel = $("ctb-btn-seat");
    const heroSel = $("ctb-hero-seat");
    if (btnSel && heroSel) {
      const opts = seats
        .map((s, idx) => `<option value="${idx}">#${idx} — ${esc(s.player_id || `Jugador_${idx + 1}`)}</option>`)
        .join("");
      btnSel.innerHTML = opts;
      heroSel.innerHTML = opts;
      btnSel.value = String(state.custom.builderBtnSeat);
      heroSel.value = String(state.custom.builderHeroSeat);
    }

    const countEl = $("ctb-seat-count");
    if (countEl) countEl.textContent = `${n} / 9 asientos`;
    const addBtn = $("btn-ctb-add-seat");
    if (addBtn) addBtn.disabled = n >= 9;

    const tbody = $("ctb-roster-body");
    if (!tbody) return;
    tbody.innerHTML = seats
      .map((s, idx) => {
        const pos = computePositionLabel(idx, state.custom.builderBtnSeat, n);
        const isBtn = idx === state.custom.builderBtnSeat;
        const isHero = idx === state.custom.builderHeroSeat;
        const ctrlOpts = CONTROLLER_OPTIONS_ORDER.map(
          (k) => `<option value="${k}" ${s.controller === k ? "selected" : ""}>${esc(CONTROLLER_META[k].label)}</option>`
        ).join("");
        return `
          <tr data-row-idx="${idx}">
            <td style="white-space:nowrap">
              <span class="mono muted">#${idx}</span>
              <span class="pos-badge ${isBtn ? "pos-btn" : ""}">${esc(pos)}</span>
            </td>
            <td>
              <input type="radio" name="ctb-hero-radio" class="ctb-hero-radio" value="${idx}" ${isHero ? "checked" : ""} title="Establecer Asiento ${idx} como Hero">
            </td>
            <td>
              <input type="text" class="ctb-pid-in" list="ct-known-players" value="${esc(s.player_id)}" maxlength="32" placeholder="Jugador_${idx + 1}">
            </td>
            <td>
              <select class="ctb-ctrl-in">${ctrlOpts}</select>
            </td>
            <td>
              <input type="number" class="ctb-stack-in mono" value="${Number(s.stack_bb || 100)}" min="1" step="5">
            </td>
            <td>
              ${
                isHero
                  ? `<div class="ctb-cards-wrap">
                      <input type="text" class="ctb-cards-in mono" value="${esc(s.hole_cards || "")}" placeholder="Auto" maxlength="5">
                      <button type="button" class="btn btn-secondary btn-sm" data-pick-builder-seat="${idx}" title="Elegir tus 2 cartas exactas (Hero)">🃏</button>
                    </div>`
                  : '<span class="ct-hidden-cards-badge" title="En una partida real las cartas de rivales están ocultas">Ocultas (real)</span>'
              }
            </td>
            <td>
              <select class="ctb-status-in" title="Estado en la calle actual (para estudiar una decisión)">
                <option value="active" ${(s.status || "active") === "active" ? "selected" : ""}>En mano</option>
                <option value="folded" ${s.status === "folded" ? "selected" : ""}>Foldeó</option>
                <option value="all_in" ${s.status === "all_in" ? "selected" : ""}>All-in</option>
              </select>
            </td>
            <td>
              <input type="number" class="ctb-bet-in mono" value="${Number(s.street_bet_bb || 0)}" min="0" step="0.5" title="Apuesta total en frente en la calle actual (bb)">
            </td>
            <td class="num">
              <button type="button" class="btn btn-ghost btn-sm" data-remove-builder-seat="${idx}" ${n <= 2 ? "disabled" : ""} title="Quitar asiento">✕</button>
            </td>
          </tr>
        `;
      })
      .join("");
  }

  function collectBuilderUsedCards(exclude) {
    const used = new Set();
    if (exclude !== "board") {
      parseCardCodes($("ctb-init-board").value).forEach((c) => used.add(c));
    }
    const heroIdx = state.custom.builderHeroSeat;
    const heroSeat = state.custom.builderSeats[heroIdx];
    if (heroSeat && exclude !== heroIdx) {
      parseCardCodes(heroSeat.hole_cards).forEach((c) => used.add(c));
    }
    return used;
  }

  function setCustomBusyUi(busy) {
    state.custom.busy = busy;
    document.querySelectorAll(".ct-preset-btn").forEach((b) => { b.disabled = busy; });
    const createBtn = $("btn-ctb-create");
    if (createBtn) createBtn.disabled = busy;
    const nextBtn = $("btn-ct-next-hand");
    if (nextBtn) nextBtn.disabled = busy || !state.custom.session;
    const bannerNext = $("btn-ct-banner-next");
    if (bannerNext) bannerNext.disabled = busy;
    const addToggle = $("btn-ct-toggle-add-player");
    if (addToggle) {
      addToggle.disabled = busy || !state.custom.session || state.custom.session.num_seats >= 9;
    }
    const rulesToggle = $("btn-ct-toggle-rules");
    if (rulesToggle) {
      rulesToggle.disabled = busy || !state.custom.session;
    }
    const pickAuto = $("btn-ct-picker-autodeal");
    if (pickAuto) pickAuto.disabled = busy;
    const pickConfirm = $("btn-ct-picker-confirm");
    if (pickConfirm && busy) pickConfirm.disabled = true;
    if (busy) {
      $("ct-act-fold").disabled = true;
      $("ct-act-check-call").disabled = true;
      $("ct-act-bet-raise").disabled = true;
      $("btn-ct-undo").disabled = true;
      $("btn-ct-apply-rta").disabled = true;
    }
    renderCustomSimBar(state.custom.session);
  }

  async function customApiPost(endpoint, body, opts = {}) {
    if (state.custom.busy) return null;
    cancelCustomSimPending();
    setCustomBusyUi(true);
    let data = null;
    try {
      data = await apiFetch(endpoint, { method: "POST", body });
      state.custom.session = data;
      state.custom.sync.lastVersion = Number(data && data.state_version ? data.state_version : 0);
      if (opts.collapseBuilder) {
        setCustomBuilderOpen(false);
      }
    } catch (_) {
      data = null;
    } finally {
      setCustomBusyUi(false);
    }
    if (state.custom.session) {
      renderCustomSession(state.custom.session);
    }
    if (data) {
      refreshServerStatus();
      if (endpoint === "/v1/custom-table/create") {
        refreshCustomSessionsList();
      }
      if (data.finished) {
        refreshCustomKnownPlayers();
      }
    }
    scheduleCustomSimTick();
    return data;
  }

  async function launchCustomPreset(presetKey) {
    cancelCustomSimPending();
    const isLivePreset = presetKey === "live_6max_autopilot";
    const isManualPreset = presetKey === "sixmax_manual";
    const stepToggleOn = Boolean($("ctb-step-mode") ? $("ctb-step-mode").checked : true);
    const stepMode = isLivePreset ? true : Boolean(state.custom.sim.running || stepToggleOn);

    if (isLivePreset) {
      state.custom.sim.running = true;
    } else if (isManualPreset) {
      state.custom.sim.running = false;
    }

    await customApiPost(
      "/v1/custom-table/create",
      { preset: presetKey, step_mode: stepMode },
      { collapseBuilder: true }
    );
  }

  // ------------------------------------------------------------------
  // Post-session screenshot import -> builder draft (review before create)
  // ------------------------------------------------------------------
  const IMPORT_MAX_EDGE = 2000;
  const IMPORT_KEEP_BYTES = 3.5 * 1024 * 1024;
  const IMPORT_TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"];
  // Screenshots of one explicit batch that are read or analyzed at the same time.
  const IMPORT_WORKERS = 3;
  const importState = { queue: [], selectedId: null, busy: false, folderBusy: false, seq: 0 };

  function setCustomImportOpen(open) {
    const drawer = $("ct-import-drawer");
    if (drawer) drawer.classList.toggle("hidden", !open);
  }

  function setImportStatus(text, tone) {
    const el = $("cti-status");
    if (!el) return;
    el.textContent = text || "";
    el.classList.toggle("text-crimson", tone === "error");
    el.classList.toggle("muted", tone !== "error");
  }

  function readFileAsDataUrl(file) {
    return new Promise((resolve, reject) => {
      const fr = new FileReader();
      fr.onload = () => resolve(String(fr.result || ""));
      fr.onerror = () => reject(fr.error || new Error("No se pudo leer el archivo"));
      fr.readAsDataURL(file);
    });
  }

  function loadImageElement(url) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error("No se pudo abrir la imagen"));
      img.src = url;
    });
  }

  async function prepareImportImage(file) {
    const objectUrl = URL.createObjectURL(file);
    const img = await loadImageElement(objectUrl);
    const longEdge = Math.max(img.naturalWidth, img.naturalHeight);
    let dataUrl;
    let mediaType = file.type;
    if (longEdge <= IMPORT_MAX_EDGE && file.size <= IMPORT_KEEP_BYTES) {
      dataUrl = await readFileAsDataUrl(file);
    } else {
      const scale = Math.min(1, IMPORT_MAX_EDGE / longEdge);
      const canvas = document.createElement("canvas");
      canvas.width = Math.round(img.naturalWidth * scale);
      canvas.height = Math.round(img.naturalHeight * scale);
      canvas.getContext("2d").drawImage(img, 0, 0, canvas.width, canvas.height);
      dataUrl = canvas.toDataURL("image/jpeg", 0.92);
      mediaType = "image/jpeg";
    }
    return {
      objectUrl,
      mediaType,
      base64: dataUrl.slice(dataUrl.indexOf(",") + 1),
      width: img.naturalWidth,
      height: img.naturalHeight,
    };
  }

  const IMPORT_STATUS_LABEL = {
    pending: "Pendiente",
    analyzing: "Analizando…",
    done: "Lista",
    error: "Error",
  };

  function selectedImportItem() {
    return importState.queue.find((q) => q.id === importState.selectedId) || null;
  }

  /** Run `worker(item, index)` for every item, in order, with at most `limit` running at once. */
  async function runBounded(items, limit, worker) {
    let next = 0;
    const lane = async () => {
      while (next < items.length) {
        const i = next;
        next += 1;
        await worker(items[i], i);
      }
    };
    await Promise.all(Array.from({ length: Math.min(limit, items.length) }, lane));
  }

  function importStatusPillHtml(q) {
    const tone = q.status === "done" ? "pill-emerald" : q.status === "error" ? "pill-crimson" : q.status === "analyzing" ? "pill-cyan" : "pill-neutral";
    return `<span class="pill ${tone}">${esc(IMPORT_STATUS_LABEL[q.status] || q.status)}</span>`;
  }

  /** Show a new status of one item without rebuilding the list, which would decode every image again. */
  function renderImportItemStatus(item) {
    const btn = $("cti-queue").querySelector(`[data-cti-select="${item.id}"]`);
    if (btn) btn.lastElementChild.outerHTML = importStatusPillHtml(item);
    renderImportControls();
  }

  function renderImportQueue() {
    const list = $("cti-queue");
    if (!list) return;
    list.innerHTML = importState.queue
      .map((q) => {
        return `<li class="cti-queue-item ${q.id === importState.selectedId ? "is-selected" : ""}">
            <button type="button" class="cti-queue-btn" data-cti-select="${q.id}" title="${esc(q.name)}">
              <img src="${q.image.objectUrl}" alt="" decoding="async">
              <span class="cti-queue-name">${esc(q.name)}</span>
              ${importStatusPillHtml(q)}
            </button>
            <button type="button" class="btn-icon" data-cti-remove="${q.id}" title="Quitar de la lista">✕</button>
          </li>`;
      })
      .join("");
    renderImportControls();
  }

  function renderImportControls() {
    const pending = importState.queue.filter((q) => q.status === "pending" || q.status === "error").length;
    $("btn-cti-analyze-all").disabled = importState.busy || pending === 0;
    $("btn-cti-analyze-all").textContent = pending > 1 ? `Analizar todas (${pending})` : "Analizar todas";
    const sel = selectedImportItem();
    $("btn-cti-analyze").disabled = importState.busy || !sel || sel.status === "analyzing";
    $("cti-queue-wrap").classList.toggle("hidden", importState.queue.length === 0);
  }

  function showImportItem(item) {
    importState.selectedId = item ? item.id : null;
    const preview = $("cti-preview");
    if (item) {
      preview.src = item.image.objectUrl;
      preview.classList.remove("hidden");
      $("cti-drop-hint").classList.add("hidden");
    } else {
      preview.classList.add("hidden");
      $("cti-drop-hint").classList.remove("hidden");
    }
    if (item && item.status === "done" && item.result) {
      renderImportReview(item.result);
    } else {
      $("cti-review").classList.add("hidden");
      $("cti-empty").classList.remove("hidden");
      $("cti-empty").textContent =
        item && item.status === "error"
          ? `No se pudo analizar: ${item.error || "error desconocido"}`
          : "Acá vas a ver qué conviene revisar después del análisis.";
    }
    renderImportQueue();
  }

  async function addImportFiles(fileList) {
    const files = Array.from(fileList || []);
    if (!files.length) return;
    let firstNew = null;
    for (const file of files) {
      if (!IMPORT_TYPES.includes(file.type)) {
        setImportStatus(`${file.name}: formato no soportado (usá PNG, JPEG, WEBP o GIF).`, "error");
        continue;
      }
      try {
        const image = await prepareImportImage(file);
        importState.seq += 1;
        const item = {
          id: `cti${importState.seq}`,
          name: file.name || `captura-${importState.seq}`,
          image,
          status: "pending",
          result: null,
          error: "",
        };
        importState.queue.push(item);
        if (!firstNew) firstNew = item;
      } catch (err) {
        setImportStatus(`${file.name}: ${err.message || err}`, "error");
      }
    }
    if (firstNew) {
      showImportItem(firstNew);
      setImportStatus(`${importState.queue.length} captura(s) en la lista.`);
    }
  }

  function applyImportDraft(draft, sourceRef) {
    $("ctb-name").value = draft.name || "Captura";
    $("ctb-sb").value = String(draft.small_blind ?? 0.5);
    $("ctb-bb").value = String(draft.big_blind ?? 1);
    $("ctb-ante").value = String(draft.ante ?? 0);
    $("ctb-deck-mode").value = "manual";
    if ($("ctb-step-mode")) $("ctb-step-mode").checked = false;
    if ($("ctb-dynamic-eco")) $("ctb-dynamic-eco").checked = false;
    $("ctb-advisor").checked = draft.advisor_enabled !== false;
    $("ctb-autotopup").checked = false;
    $("ctb-init-board").value = draft.initial_board || "";
    $("ctb-init-pot").value =
      draft.initial_pot_bb === null || draft.initial_pot_bb === undefined ? "" : String(draft.initial_pot_bb);
    state.custom.builderSeats = (draft.seats || []).map((s, idx) => ({
      player_id: s.player_id || `Jugador_${idx + 1}`,
      controller: s.controller || "manual",
      stack_bb: Number(s.stack_bb || 100),
      hole_cards: s.hole_cards || "",
      status: s.status || "active",
      street_bet_bb: Number(s.street_bet_bb || 0),
    }));
    $("ctb-straddle").checked = Boolean(draft.straddle);
    state.custom.builderBtnSeat = Number(draft.button_seat || 0);
    state.custom.builderHeroSeat = Number(draft.hero_seat || 0);
    state.custom.studySourceRef = sourceRef || "";
    $("cts-result").classList.add("hidden");
    $("cts-amount").value = "";
    $("cts-notes").value = "";
    updateBuilderBoardPreview();
    renderBuilderRoster();
    setCustomBuilderOpen(true);
  }

  function renderImportReview(res) {
    const d = res.draft || {};
    const seats = d.seats || [];
    const hero = seats[d.hero_seat] || {};
    const btn = seats[d.button_seat] || {};
    const streetLabel = { preflop: "Preflop", flop: "Flop", turn: "Turn", river: "River" }[d.street] || d.street;
    const potTxt =
      d.street === "preflop"
        ? "ciegas automáticas"
        : d.initial_pot_bb === null || d.initial_pot_bb === undefined
          ? "pozo sin leer"
          : `pozo al iniciar la calle ${Number(d.initial_pot_bb).toFixed(2)} bb`;
    const heroCards = hero.hole_cards ? renderMiniCardsHtml(parseCardCodes(hero.hole_cards)) : '<span class="muted">sin cartas</span>';
    const boardHtml = d.initial_board ? renderMiniCardsHtml(parseCardCodes(d.initial_board)) : "";
    const turnTxt = d.hero_to_act
      ? `<span class="pill pill-cyan">Tu turno</span>${d.call_amount_bb !== null && d.call_amount_bb !== undefined ? ` <span class="muted">Call ${Number(d.call_amount_bb).toFixed(2)} bb</span>` : ""}`
      : '<span class="pill pill-amber">No es tu turno</span>';
    $("cti-summary").innerHTML = `
      <div class="cti-summary-row">
        <span class="pill pill-emerald">${esc(streetLabel)}</span>
        <span>${seats.length} jugadores · ${esc(potTxt)}</span>
      </div>
      <div class="cti-summary-row">${turnTxt}</div>
      <div class="cti-summary-row"><span class="field-label">Hero</span> ${esc(hero.player_id || "?")} ${heroCards}</div>
      <div class="cti-summary-row"><span class="field-label">Botón</span> ${esc(btn.player_id || "?")}</div>
      ${boardHtml ? `<div class="cti-summary-row"><span class="field-label">Board</span> ${boardHtml}</div>` : ""}`;

    const pending = d.pending_actions || [];
    $("cti-pending").innerHTML = pending
      .map((a) => `<li>${esc(a.player_id)} → ${Number(a.amount_bb).toFixed(2)} bb${a.all_in ? " (all-in)" : ""}</li>`)
      .join("");
    $("cti-pending-wrap").classList.toggle("hidden", pending.length === 0);

    const issues = [...(res.warnings || []), ...(res.uncertain_fields || []).map((u) => `Lectura dudosa: ${u}`)];
    $("cti-warnings").innerHTML = issues.map((w) => `<li>${esc(w)}</li>`).join("");
    $("cti-warnings-wrap").classList.toggle("hidden", issues.length === 0);

    $("cti-notes").textContent = res.notes || "";
    $("cti-notes-wrap").classList.toggle("hidden", !res.notes);

    $("cti-empty").classList.add("hidden");
    $("cti-review").classList.remove("hidden");
  }

  function importHints() {
    const hints = {};
    const bbHint = Number($("cti-hint-bb").value);
    if ($("cti-hint-bb").value !== "" && Number.isFinite(bbHint) && bbHint > 0) hints.big_blind = bbHint;
    if ($("cti-hint-units").value) hints.stack_units = $("cti-hint-units").value;
    const heroHint = ($("cti-hint-hero").value || "").trim();
    if (heroHint) hints.hero_name = heroHint;
    return hints;
  }

  async function analyzeImportItem(item) {
    item.status = "analyzing";
    item.error = "";
    renderImportItemStatus(item);
    try {
      const res = await apiFetch("/v1/vision/screenshot", {
        method: "POST",
        body: { image_base64: item.image.base64, media_type: item.image.mediaType, hints: importHints() },
      });
      item.result = res;
      item.status = "done";
      return true;
    } catch (err) {
      item.status = "error";
      item.error = err.message || String(err);
      return false;
    } finally {
      renderImportItemStatus(item);
    }
  }

  function loadImportItemIntoBuilder(item) {
    if (!item || !item.result) return;
    applyImportDraft(item.result.draft || {}, item.name);
  }

  async function analyzeImportImage() {
    const item = selectedImportItem();
    if (!item || importState.busy) return;
    importState.busy = true;
    setImportStatus("Analizando con Claude… suele tardar entre 15 y 60 segundos.");
    try {
      const ok = await analyzeImportItem(item);
      if (ok) {
        showImportItem(item);
        loadImportItemIntoBuilder(item);
        const r = item.result;
        const nIssues = (r.warnings || []).length + (r.uncertain_fields || []).length;
        setImportStatus(nIssues ? `Lista. Hay ${nIssues} punto(s) para revisar.` : "Lista. Revisá el builder.");
      } else {
        showImportItem(item);
        setImportStatus(item.error, "error");
      }
    } finally {
      importState.busy = false;
      renderImportQueue();
    }
  }

  async function analyzeAllImportItems() {
    if (importState.busy) return;
    const todo = importState.queue.filter((q) => q.status === "pending" || q.status === "error");
    if (!todo.length) return;
    importState.busy = true;
    let ok = 0;
    let started = 0;
    let finished = 0;
    const showProgress = () => setImportStatus(`Analizando ${started}/${todo.length}… (${finished} terminadas)`);
    try {
      await runBounded(todo, IMPORT_WORKERS, async (item) => {
        started += 1;
        showProgress();
        // Skip what the user took off the list while it was waiting.
        if (importState.queue.includes(item) && (await analyzeImportItem(item))) ok += 1;
        finished += 1;
        showProgress();
      });
    } finally {
      importState.busy = false;
    }
    const first = todo.find((q) => q.status === "done");
    if (first) {
      showImportItem(first);
      loadImportItemIntoBuilder(first);
    } else {
      renderImportQueue();
    }
    setImportStatus(`${ok} de ${todo.length} capturas analizadas. Elegí una de la lista para revisarla y comparar tu decisión.`, ok ? "" : "error");
  }

  async function refreshScreenshotFolder() {
    const list = $("cti-folder-list");
    if (!list) return { images: [] };
    try {
      const result = await apiFetch("/v1/vision/folder/list");
      $("cti-folder-name").textContent = result.folder || "Ninguna carpeta seleccionada";
      list.innerHTML = (result.images || []).map((image) => `<li class="cti-queue-item"><span class="cti-queue-name">${esc(image.name)}</span><span class="muted">${new Date(Number(image.modified) * 1000).toLocaleString()}</span></li>`).join("");
      $("btn-cti-folder-analyze").disabled = !(result.images || []).length || importState.busy || importState.folderBusy;
      return result;
    } catch (err) {
      $("cti-folder-name").textContent = err.message || String(err);
      $("btn-cti-folder-analyze").disabled = true;
      return { images: [] };
    }
  }

  async function chooseScreenshotFolder() {
    const dialog = window.__TAURI__?.dialog;
    if (!dialog?.open) { setImportStatus("El selector de carpetas solo está disponible en la aplicación de escritorio.", "error"); return; }
    const folder = await dialog.open({ directory: true, multiple: false, title: "Elegir carpeta de capturas" });
    if (!folder) return;
    try {
      await apiFetch("/v1/vision/folder/select", { method: "POST", body: { folder: String(folder) } });
      await refreshScreenshotFolder();
      setImportStatus("Carpeta guardada. Usa Analizar carpeta cuando quieras revisar estas capturas.");
    } catch (err) { setImportStatus(err.message || String(err), "error"); }
  }

  function resetSessionsAfterDatabaseSwitch() {
    state.table.session = null;
    state.table.sessionId = null;
    state.table.countedHandKey = null;
    state.table.sessionNetBb = 0;
    state.table.handsCompleted = 0;
    updateSessionBanner();
    $("act-fold").disabled = true;
    $("act-check-call").disabled = true;
    $("act-bet-raise").disabled = true;
    cancelCustomSimPending();
    stopCustomSyncPolling();
    state.custom.session = null;
    state.custom.sync.lastVersion = -1;
  }

  async function chooseDatabaseFile() {
    const dialog = window.__TAURI__?.dialog;
    if (!dialog?.open) return;
    const path = await dialog.open({ directory: false, multiple: false, title: "Elegir base Poketext existente", filters: [{ name: "SQLite", extensions: ["db", "sqlite", "sqlite3"] }] });
    if (!path) return;
    try {
      const result = await apiFetch("/v1/settings/database", { method: "POST", body: { path: String(path) } });
      $("cti-db-path").textContent = result.database_path;
      state.study.dirty = true;
      // The backend reopens every service on the new database, so in-memory tables from the
      // previous one are gone: drop their stale ids instead of polling/acting on 404s.
      resetSessionsAfterDatabaseSwitch();
      refreshServerStatus();
      setImportStatus("Base de datos cambiada. Las mesas abiertas se reiniciaron sobre la nueva base.");
      await refreshCustomKnownPlayers();
      if (state.custom.initialized) {
        // Same fresh live table the tab opens with; the builder (and any draft in it) is untouched.
        await launchCustomPreset("live_6max_autopilot");
        await refreshCustomSessionsList();
        if (state.custom.sync.enabled) startCustomSyncPolling();
      }
    } catch (err) { setImportStatus(err.message || String(err), "error"); }
  }

  async function analyzeScreenshotFolder() {
    // Explicit, user-initiated batch only (no watcher/polling). The flag stops a double click
    // from queueing the same files twice while they are still being read.
    if (importState.busy || importState.folderBusy) return;
    importState.folderBusy = true;
    $("btn-cti-folder-analyze").disabled = true;
    try {
      await queueAndAnalyzeFolderImages();
    } finally {
      importState.folderBusy = false;
      $("btn-cti-folder-analyze").disabled = !$("cti-folder-list").children.length || importState.busy;
    }
  }

  async function queueAndAnalyzeFolderImages() {
    const result = await refreshScreenshotFolder();
    const images = result.images || [];
    if (!images.length) { setImportStatus("No hay imágenes compatibles en la carpeta."); return; }
    const entries = images.filter((entry) => !importState.queue.some((item) => item.fromFolder && item.folderName === entry.name));
    const loaded = new Array(entries.length).fill(null);
    const failures = [];
    let read = 0;
    await runBounded(entries, IMPORT_WORKERS, async (entry, i) => {
      try {
        const data = await apiFetch("/v1/vision/folder/read", { method: "POST", body: { name: entry.name } });
        const raw = atob(data.image_base64);
        const blob = new Blob([Uint8Array.from(raw, (c) => c.charCodeAt(0))], { type: data.media_type });
        const image = await prepareImportImage(new File([blob], data.name, { type: data.media_type }));
        loaded[i] = { name: data.name, folderName: data.name, fromFolder: true, image, status: "pending", result: null, error: "" };
      } catch (err) { failures.push(`${entry.name}: ${err.message || err}`); }
      read += 1;
      setImportStatus(`Leyendo ${read}/${entries.length}…`);
    });
    // Queued in folder order, whichever file was read first.
    const added = loaded.filter(Boolean);
    added.forEach((item) => {
      importState.seq += 1;
      item.id = `cti${importState.seq}`;
      importState.queue.push(item);
    });
    if (added.length) showImportItem(added[0]);
    await analyzeAllImportItems();
    if (failures.length) {
      const analyzed = added.length ? `${$("cti-status").textContent} ` : "";
      setImportStatus(`${analyzed}No se pudieron leer: ${failures.join(" · ")}`, "error");
    }
  }

  function bindCustomImportUi() {
    const drop = $("cti-dropzone");
    const fileInput = $("cti-file");
    if (!drop || !fileInput) return;
    $("btn-ct-toggle-import").addEventListener("click", () => {
      setCustomImportOpen($("ct-import-drawer").classList.contains("hidden"));
    });
    $("btn-cti-close").addEventListener("click", () => setCustomImportOpen(false));
    $("btn-cti-analyze").addEventListener("click", analyzeImportImage);
    $("btn-cti-analyze-all").addEventListener("click", analyzeAllImportItems);
    $("btn-cti-folder-pick").addEventListener("click", chooseScreenshotFolder);
    $("btn-cti-folder-analyze").addEventListener("click", analyzeScreenshotFolder);
    $("btn-cti-db-import").addEventListener("click", chooseDatabaseFile);
    apiFetch("/v1/settings/database").then((data) => { $("cti-db-path").textContent = data.database_path || ""; }).catch(() => {});
    refreshScreenshotFolder();
    $("btn-cti-open-builder").addEventListener("click", () => {
      loadImportItemIntoBuilder(selectedImportItem());
      setCustomBuilderOpen(true);
      $("ct-builder-drawer").scrollIntoView({ behavior: "smooth", block: "start" });
    });
    $("btn-cti-compare").addEventListener("click", () => {
      loadImportItemIntoBuilder(selectedImportItem());
      setCustomBuilderOpen(true);
      $("ct-study-box").scrollIntoView({ behavior: "smooth", block: "center" });
      $("cts-action").focus();
    });
    $("cti-queue").addEventListener("click", (e) => {
      const rm = e.target.closest("[data-cti-remove]");
      if (rm) {
        const id = rm.dataset.ctiRemove;
        const idx = importState.queue.findIndex((q) => q.id === id);
        if (idx >= 0 && importState.queue[idx].status !== "analyzing") {
          URL.revokeObjectURL(importState.queue[idx].image.objectUrl);
          importState.queue.splice(idx, 1);
          if (importState.selectedId === id) showImportItem(importState.queue[0] || null);
          else renderImportQueue();
        }
        return;
      }
      const sel = e.target.closest("[data-cti-select]");
      if (sel) {
        const item = importState.queue.find((q) => q.id === sel.dataset.ctiSelect);
        showImportItem(item);
        if (item && item.status === "done") loadImportItemIntoBuilder(item);
      }
    });
    fileInput.addEventListener("change", () => {
      addImportFiles(fileInput.files);
      fileInput.value = "";
    });
    drop.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        fileInput.click();
      }
    });
    ["dragenter", "dragover"].forEach((ev) =>
      drop.addEventListener(ev, (e) => {
        e.preventDefault();
        drop.classList.add("is-dragover");
      })
    );
    ["dragleave", "drop"].forEach((ev) =>
      drop.addEventListener(ev, () => drop.classList.remove("is-dragover"))
    );
    drop.addEventListener("drop", (e) => {
      e.preventDefault();
      addImportFiles(e.dataTransfer && e.dataTransfer.files);
    });
    document.addEventListener("paste", (e) => {
      if (state.activeTab !== "custom" || $("ct-import-drawer").classList.contains("hidden")) return;
      const items = (e.clipboardData && e.clipboardData.items) || [];
      const files = [];
      for (const it of items) {
        if (it.kind === "file" && it.type.startsWith("image/")) files.push(it.getAsFile());
      }
      if (files.length) {
        e.preventDefault();
        addImportFiles(files);
      }
    });
  }

  // ------------------------------------------------------------------
  // Study: compare the hero's real decision with the RTA (post-session)
  // ------------------------------------------------------------------
  const STUDY_VERDICT_STYLE = {
    principal: { cls: "pill-emerald", label: "Coincide" },
    mixta: { cls: "pill-cyan", label: "Mixta válida" },
    poco_frecuente: { cls: "pill-amber", label: "Poco frecuente" },
    desvio: { cls: "pill-crimson", label: "Desvío" },
  };

  function strategyKeyLabel(key) {
    if (!key) return "—";
    const m = /^(bet|raise)_(\d+)p$/.exec(key);
    if (m) return `${m[1] === "bet" ? "Bet" : "Raise"} ${m[2]}% pozo`;
    return { fold: "Fold", check: "Check", call: "Call", bet: "Bet", raise: "Raise", all_in: "All-in" }[key] || key;
  }

  function renderStrategyBarsHtml(strategy, heroKey, bestKey) {
    const entries = Object.entries(strategy || {}).sort((a, b) => b[1] - a[1]);
    return `<div class="study-bars">${entries
      .map(([k, v]) => {
        const pct = Math.max(0, Math.min(100, Number(v) * 100));
        const tags = [
          k === heroKey ? '<span class="study-tag study-tag-hero">vos</span>' : "",
          k === bestKey ? '<span class="study-tag">RTA</span>' : "",
        ].join("");
        return `<div class="study-bar-row ${k === heroKey ? "is-hero" : ""}">
            <span class="study-bar-label">${esc(strategyKeyLabel(k))} ${tags}</span>
            <span class="study-bar-track"><span class="study-bar-fill" style="width:${pct.toFixed(1)}%"></span></span>
            <span class="study-bar-pct mono">${pct.toFixed(1)}%</span>
          </div>`;
      })
      .join("")}</div>`;
  }

  function renderStudyVerdictHtml(cmp) {
    const st = STUDY_VERDICT_STYLE[cmp.verdict] || { cls: "pill-neutral", label: cmp.verdict };
    const ev =
      cmp.ev_loss_bb === null || cmp.ev_loss_bb === undefined
        ? ""
        : `<span class="muted">EV estimado cedido: <span class="mono">${Number(cmp.ev_loss_bb).toFixed(2)} bb</span></span>`;
    return `<div class="study-verdict">
        <span class="pill ${st.cls}">${esc(st.label)}</span>
        <span>${esc(cmp.verdict_label || "")}</span>
        ${ev}
      </div>`;
  }

  function buildStudyDraftFromBuilder() {
    const seats = state.custom.builderSeats;
    const board = parseCardCodes($("ctb-init-board").value || "");
    if (![0, 3, 4, 5].includes(board.length)) {
      throw new Error("El board debe tener 0, 3, 4 o 5 cartas.");
    }
    const street = { 0: "preflop", 3: "flop", 4: "turn", 5: "river" }[board.length];
    const potRaw = ($("ctb-init-pot").value || "").trim();
    return {
      name: ($("ctb-name").value || "").trim() || "Estudio",
      small_blind: Math.max(0, Number($("ctb-sb").value || 0.5)),
      big_blind: Math.max(0.01, Number($("ctb-bb").value || 1)),
      ante: Math.max(0, Number($("ctb-ante").value || 0)),
      straddle: Boolean($("ctb-straddle").checked),
      rake_pct: Math.max(0, Math.min(25, Number($("ctb-rake-pct").value || 0))) / 100.0,
      rake_cap_bb: Math.max(0, Number($("ctb-rake-cap").value || 0)),
      button_seat: Number($("ctb-btn-seat").value || 0),
      hero_seat: Number($("ctb-hero-seat").value || 0),
      street,
      initial_board: board.join(""),
      initial_pot_bb: potRaw !== "" && Number.isFinite(Number(potRaw)) ? Number(potRaw) : null,
      seats: seats.map((st, i) => ({
        player_id: (st.player_id || "").trim() || `Jugador_${i + 1}`,
        stack_bb: Math.max(1, Number(st.stack_bb || 100)),
        hole_cards: i === Number($("ctb-hero-seat").value || 0) ? parseCardCodes(st.hole_cards || "").join("") : "",
        status: st.status || "active",
        street_bet_bb: Math.max(0, Number(st.street_bet_bb || 0)),
      })),
    };
  }

  function renderStudyResult(res, el) {
    const cmp = res.comparison || {};
    const spot = res.spot || {};
    const adv = res.advisor || {};
    const replay = (res.replayed_actions || [])
      .map((a) => {
        const who = (spot.seats && spot.seats[a.seat] && spot.seats[a.seat].player_id) || `#${a.seat}`;
        const amt = ["bet", "raise", "call"].includes(a.action) ? ` ${Number(a.amount_bb).toFixed(2)} bb` : "";
        return `${esc(who)}: ${esc(a.action)}${amt}`;
      })
      .join(" → ");
    const meta = adv.metadata || {};
    el.innerHTML = `
      ${renderStudyVerdictHtml(cmp)}
      <div class="study-cols">
        <div>
          <div class="study-line"><span class="field-label">Tu jugada</span> ${esc(strategyKeyLabel(cmp.hero_key))} <span class="muted">(${(Number(cmp.hero_freq || 0) * 100).toFixed(1)}% en la estrategia del RTA)</span></div>
          <div class="study-line"><span class="field-label">Jugada principal del RTA</span> ${esc(strategyKeyLabel(cmp.best_key))} <span class="muted">(${(Number(cmp.best_freq || 0) * 100).toFixed(1)}%)</span></div>
          <div class="study-line"><span class="field-label">Spot</span> ${esc(spot.position || "")} · ${esc(spot.street || "")} · pozo ${Number(spot.pot_bb || 0).toFixed(2)} bb · a pagar ${Number(spot.to_call_bb || 0).toFixed(2)} bb · efectivo ${Number(spot.effective_stack_bb || 0).toFixed(1)} bb</div>
          ${replay ? `<div class="study-line"><span class="field-label">Calle reconstruida</span> <span class="mono">${replay}</span></div>` : ""}
          <div class="study-line muted">Motor: ${esc(formatTier(adv.engine_tier))}${meta.rnr_active ? ` · RNR activo (p=${Number(meta.rnr_p || 0).toFixed(2)})` : ""}${meta.drift_alert ? " · alerta de deriva del rival" : ""}</div>
        </div>
        <div>${renderStrategyBarsHtml(adv.strategy, cmp.hero_key, cmp.best_key)}</div>
      </div>
      ${(res.warnings || []).length ? `<ul class="cti-list cti-warn-list">${res.warnings.map((w) => `<li>${esc(w)}</li>`).join("")}</ul>` : ""}`;
    el.classList.remove("hidden");
  }

  async function compareStudyDecision() {
    const out = $("cts-result");
    const btn = $("btn-cts-compare");
    let draft;
    try {
      draft = buildStudyDraftFromBuilder();
    } catch (err) {
      showError(err.message || String(err));
      return;
    }
    const action = $("cts-action").value;
    const amountRaw = ($("cts-amount").value || "").trim();
    if ((action === "bet" || action === "raise") && amountRaw === "") {
      showError("Para bet o raise indicá el monto total que pusiste en la calle (en bb).");
      return;
    }
    btn.disabled = true;
    out.classList.remove("hidden");
    out.innerHTML = '<span class="muted">Reconstruyendo la calle y consultando al RTA…</span>';
    try {
      const res = await apiFetch("/v1/study/review", {
        method: "POST",
        body: {
          draft,
          hero_action: { action, amount_bb: amountRaw === "" ? null : Number(amountRaw) },
          source: state.custom.studySourceRef ? "screenshot" : "manual",
          source_ref: state.custom.studySourceRef || "",
          notes: ($("cts-notes").value || "").trim(),
        },
      });
      renderStudyResult(res, out);
      state.study.dirty = true;
    } catch (err) {
      out.innerHTML = `<span class="text-crimson">${esc(err.message || String(err))}</span>`;
    } finally {
      btn.disabled = false;
    }
  }

  // ------------------------------------------------------------------
  // TAB ESTUDIO: hand-history import + study journal
  // ------------------------------------------------------------------
  const STUDY_SOURCE_LABEL = { screenshot: "Captura", hand_history: "Historial", manual: "Builder" };
  const STREET_LABEL = { preflop: "Preflop", flop: "Flop", turn: "Turn", river: "River" };
  const historyImport = { cancel: false };

  function fmtDate(ts) {
    try {
      return new Date(Number(ts) * 1000).toLocaleString("es-AR", { dateStyle: "short", timeStyle: "short" });
    } catch (_) {
      return "";
    }
  }

  function renderStudySummary(summary) {
    const total = Number(summary.total || 0);
    const v = summary.by_verdict || {};
    const ok = Number(v.principal || 0) + Number(v.mixta || 0);
    const dev = Number(v.desvio || 0);
    const evs = (summary.by_street || []).filter((r) => r.avg_ev_loss_bb !== null && r.avg_ev_loss_bb !== undefined);
    const evAvg = evs.length
      ? evs.reduce((a, r) => a + r.avg_ev_loss_bb * r.n, 0) / Math.max(1, evs.reduce((a, r) => a + r.n, 0))
      : null;
    $("std-kpis").innerHTML = `
      <div class="kpi-card"><span class="kpi-label">Decisiones</span><span class="kpi-value mono">${total}</span><span class="kpi-sub">revisadas</span></div>
      <div class="kpi-card"><span class="kpi-label">Coinciden o son mixtas</span><span class="kpi-value mono text-emerald">${total ? ((100 * ok) / total).toFixed(0) : 0}%</span><span class="kpi-sub">${ok} de ${total}</span></div>
      <div class="kpi-card"><span class="kpi-label">Desvíos</span><span class="kpi-value mono text-crimson">${dev}</span><span class="kpi-sub">el RTA casi nunca las elige</span></div>
      <div class="kpi-card"><span class="kpi-label">EV cedido promedio</span><span class="kpi-value mono">${evAvg === null ? "—" : evAvg.toFixed(2)}</span><span class="kpi-sub">bb por decisión (estimado)</span></div>`;
    const rows = (list, keyFn) =>
      list
        .map(
          (r) => `<tr><td>${esc(keyFn(r))}</td><td class="num mono">${r.n}</td><td class="num mono">${Number(r.agree_pct).toFixed(0)}%</td><td class="num mono">${(Number(r.avg_hero_freq) * 100).toFixed(0)}%</td></tr>`
        )
        .join("");
    const order = ["preflop", "flop", "turn", "river"];
    const byStreet = [...(summary.by_street || [])].sort((a, b) => order.indexOf(a.street) - order.indexOf(b.street));
    $("std-breakdown").innerHTML = total
      ? `<table class="data-table std-mini"><thead><tr><th>Calle</th><th class="num">N</th><th class="num">Acierto</th><th class="num">Frec. media</th></tr></thead><tbody>${rows(byStreet, (r) => STREET_LABEL[r.street] || r.street)}</tbody></table>
         <table class="data-table std-mini"><thead><tr><th>Tu acción</th><th class="num">N</th><th class="num">Acierto</th><th class="num">Frec. media</th></tr></thead><tbody>${rows(summary.by_action || [], (r) => strategyKeyLabel(r.hero_action))}</tbody></table>`
      : '<p class="muted">Cuando compares decisiones vas a ver acá en qué calles y acciones te alejás más del RTA.</p>';
  }

  function renderStudyDetailHtml(r) {
    return `
            <div class="study-cols">
              <div>
                <div class="study-line"><span class="field-label">Pozo</span> ${Number(r.pot_bb || 0).toFixed(2)} bb · <span class="field-label">a pagar</span> ${Number(r.to_call_bb || 0).toFixed(2)} bb · <span class="field-label">efectivo</span> ${Number(r.effective_stack_bb || 0).toFixed(1)} bb · ${Number(r.players_in_hand || 0)} jugadores</div>
                ${r.source_ref ? `<div class="study-line muted">Ref: <span class="mono">${esc(r.source_ref)}</span></div>` : ""}
                ${r.notes ? `<div class="study-line">Nota: ${esc(r.notes)}</div>` : ""}
              </div>
              <div>${renderStrategyBarsHtml(r.strategy || {}, r.hero_key, r.best_key)}</div>
            </div>`;
  }

  function renderStudyRows(reviews) {
    state.study.reviews = reviews;
    const body = $("std-body");
    if (!reviews.length) {
      body.innerHTML = '<tr><td colspan="11" class="empty-cell">Todavía no hay decisiones revisadas.</td></tr>';
      return;
    }
    body.innerHTML = reviews
      .map((r) => {
        const st = STUDY_VERDICT_STYLE[r.verdict] || { cls: "pill-neutral", label: r.verdict };
        const amt = r.hero_amount_bb !== null && r.hero_amount_bb !== undefined && ["bet", "raise", "all_in"].includes(r.hero_action) ? ` ${Number(r.hero_amount_bb).toFixed(1)}` : "";
        return `<tr class="std-row" data-std-id="${r.id}">
            <td class="mono">${esc(fmtDate(r.created_at))}</td>
            <td>${esc(STUDY_SOURCE_LABEL[r.source] || r.source || "")}</td>
            <td>${esc(r.position || "")} · ${esc(STREET_LABEL[r.street] || r.street || "")}</td>
            <td>${r.hero_cards ? renderMiniCardsHtml(parseCardCodes(r.hero_cards)) : ""}</td>
            <td>${r.board ? renderMiniCardsHtml(parseCardCodes(r.board)) : '<span class="muted">—</span>'}</td>
            <td>${esc(strategyKeyLabel(r.hero_key))}<span class="muted mono">${amt}</span></td>
            <td>${esc(strategyKeyLabel(r.best_key))}</td>
            <td class="num mono">${(Number(r.hero_freq || 0) * 100).toFixed(1)}%</td>
            <td><span class="pill ${st.cls}">${esc(st.label)}</span></td>
            <td class="num mono">${r.ev_loss_bb === null || r.ev_loss_bb === undefined ? "—" : Number(r.ev_loss_bb).toFixed(2)}</td>
            <td class="num"><button type="button" class="btn btn-ghost btn-sm" data-std-delete="${r.id}" title="Borrar del diario">✕</button></td>
          </tr>
          <tr class="std-detail hidden" data-std-detail="${r.id}"><td colspan="11"></td></tr>`;
      })
      .join("");
  }

  async function loadStudyJournal() {
    const src = $("std-source").value;
    state.study.dirty = false; // before the request, so a change made meanwhile is not lost
    try {
      const res = await apiFetch(`/v1/study/reviews?limit=200${src ? `&source=${encodeURIComponent(src)}` : ""}`);
      renderStudySummary(res.summary || {});
      renderStudyRows(res.reviews || []);
    } catch (_) {
      state.study.dirty = true;
      // error banner already shown
    }
  }

  async function readHistoryInput() {
    const files = Array.from($("sth-files").files || []);
    const parts = [];
    for (const f of files) parts.push(await f.text());
    const pasted = ($("sth-text").value || "").trim();
    if (pasted) parts.push(pasted);
    return parts.join("\n\n\n");
  }

  async function runHistoryImport() {
    if (state.study.importing) return;
    const text = await readHistoryInput();
    if (!text.trim()) {
      showError("Elegí uno o más archivos de historial o pegá el texto.");
      return;
    }
    state.study.importing = true;
    historyImport.cancel = false;
    $("btn-sth-import").disabled = true;
    $("btn-sth-cancel").disabled = false;
    const bar = $("sth-progress");
    const fill = $("sth-progress-fill");
    bar.classList.remove("hidden");
    fill.style.width = "0%";
    const review = $("sth-review").checked;
    const totals = { imported: 0, duplicates: 0, failed: 0, reviews: 0, total: 0, failures: [], parseErrors: [], heroes: [] };
    let offset = 0;
    try {
      while (offset !== null && !historyImport.cancel) {
        $("sth-status").textContent = totals.total ? `Procesando ${offset} de ${totals.total} manos…` : "Leyendo manos…";
        const res = await apiFetch("/v1/history/import", {
          method: "POST",
          body: {
            text,
            offset,
            limit: review ? 8 : 40,
            review_hero_decisions: review,
            rake_pct: Math.max(0, Number($("sth-rake-pct").value || 0)) / 100,
            rake_cap_bb: Math.max(0, Number($("sth-rake-cap").value || 0)),
          },
        });
        totals.total = res.total_hands;
        totals.imported += res.imported;
        totals.duplicates += res.duplicates;
        totals.failed += res.failed;
        totals.reviews += res.reviews_created;
        if (offset === 0) {
          totals.parseErrors = res.parse_errors || [];
          totals.heroes = res.heroes || [];
        }
        (res.results || []).forEach((r) => {
          if (r.status === "failed") totals.failures.push(r);
        });
        offset = res.next_offset;
        const done = offset === null ? totals.total : offset;
        fill.style.width = `${totals.total ? (100 * done) / totals.total : 100}%`;
        if (!totals.total) break;
      }
      const stopped = historyImport.cancel && offset !== null;
      $("sth-status").textContent = stopped ? "Importación detenida." : "Importación terminada.";
      const fails = totals.failures
        .slice(0, 30)
        .map((f) => `<li><span class="mono">${esc(f.hand_id)}</span>: ${esc(f.error || "error")}</li>`)
        .join("");
      const perr = totals.parseErrors
        .slice(0, 30)
        .map((e) => `<li><span class="mono">${esc(e.hand_id || `#${e.index}`)}</span>: ${esc(e.error)}</li>`)
        .join("");
      const out = $("sth-result");
      out.innerHTML = `
        <div class="cti-summary-row">
          <span class="pill pill-emerald">${totals.imported} importadas</span>
          <span class="pill pill-neutral">${totals.duplicates} ya estaban</span>
          <span class="pill ${totals.failed ? "pill-amber" : "pill-neutral"}">${totals.failed} no reproducibles</span>
          <span class="pill ${totals.parseErrors.length ? "pill-amber" : "pill-neutral"}">${totals.parseErrors.length} no leídas</span>
          ${review ? `<span class="pill pill-cyan">${totals.reviews} decisiones comparadas</span>` : ""}
        </div>
        ${totals.heroes.length ? `<p class="muted">Hero detectado: ${esc(totals.heroes.join(", "))}</p>` : ""}
        ${fails ? `<details><summary>Manos que no se pudieron reproducir</summary><ul class="cti-list">${fails}</ul></details>` : ""}
        ${perr ? `<details><summary>Manos que no se pudieron leer</summary><ul class="cti-list">${perr}</ul></details>` : ""}`;
      out.classList.remove("hidden");
      loadStudyJournal();
      refreshCustomKnownPlayers();
    } catch (err) {
      $("sth-status").textContent = err.message || String(err);
    } finally {
      state.study.importing = false;
      $("btn-sth-import").disabled = false;
      $("btn-sth-cancel").disabled = true;
    }
  }

  function bindStudyTab() {
    $("btn-sth-import").addEventListener("click", runHistoryImport);
    $("btn-sth-cancel").addEventListener("click", () => {
      historyImport.cancel = true;
      $("sth-status").textContent = "Deteniendo después del bloque actual…";
    });
    $("btn-std-refresh").addEventListener("click", loadStudyJournal);
    $("std-source").addEventListener("change", loadStudyJournal);
    $("std-body").addEventListener("click", async (e) => {
      const del = e.target.closest("[data-std-delete]");
      if (del) {
        e.stopPropagation();
        try {
          await apiFetch("/v1/study/reviews/delete", { method: "POST", body: { id: Number(del.dataset.stdDelete) } });
          loadStudyJournal();
        } catch (_) {
          // banner shown
        }
        return;
      }
      const row = e.target.closest("[data-std-id]");
      if (row) {
        const det = document.querySelector(`[data-std-detail="${row.dataset.stdId}"]`);
        if (!det) return;
        const cell = det.firstElementChild;
        if (!cell.hasChildNodes()) {
          // Built on first use: the journal shows up to 200 rows and few of them get opened.
          const review = state.study.reviews.find((r) => String(r.id) === row.dataset.stdId);
          if (review) cell.innerHTML = renderStudyDetailHtml(review);
        }
        det.classList.toggle("hidden");
      }
    });
  }

  async function createCustomTableFromBuilder() {
    const seats = state.custom.builderSeats;
    if (seats.length < 2 || seats.length > 9) {
      showError("Una mesa Custom requiere entre 2 y 9 jugadores.");
      return;
    }

    const initBoardRaw = ($("ctb-init-board").value || "").trim();
    let initBoard = [];
    if (initBoardRaw) {
      initBoard = parseCardCodes(initBoardRaw);
      if (![3, 4, 5].includes(initBoard.length)) {
        showError("El Board Inicial debe estar vacío o tener exactamente 3, 4 o 5 cartas válidas (ej. Ah7d2c).");
        return;
      }
    }

    const seatPayloads = [];
    for (let i = 0; i < seats.length; i += 1) {
      const s = seats[i];
      const isHero = i === state.custom.builderHeroSeat;
      const item = {
        player_id: (s.player_id || "").trim() || `Jugador_${i + 1}`,
        controller: s.controller || "manual",
        stack_bb: Math.max(1, Number(s.stack_bb || 100)),
        is_hero: isHero,
      };
      if (isHero) {
        const hcRaw = String(s.hole_cards || "").trim();
        if (hcRaw) {
          const parsed = parseCardCodes(hcRaw);
          if (parsed.length !== 2) {
            showError(`Asiento Hero #${i} (${item.player_id}): cartas exactas inválidas. Usa 2 cartas distintas (ej. AsKs) o déjalo vacío.`);
            return;
          }
          item.hole_cards = parsed;
        }
      }
      seatPayloads.push(item);
    }

    const stepMode = Boolean($("ctb-step-mode") ? $("ctb-step-mode").checked : true);
    const hasBotSeat = seatPayloads.some(
      (sp) => sp.controller !== "human" && sp.controller !== "manual"
    );

    const payload = {
      name: ($("ctb-name").value || "").trim() || `Mesa Custom ${seats.length}-Max`,
      small_blind: Math.max(0, Number($("ctb-sb").value || 0.5)),
      big_blind: Math.max(0.01, Number($("ctb-bb").value || 1.0)),
      ante: Math.max(0, Number($("ctb-ante").value || 0)),
      straddle: Boolean($("ctb-straddle").checked),
      rake_pct: Math.max(0, Math.min(25, Number($("ctb-rake-pct").value || 0))) / 100.0,
      rake_cap_bb: Math.max(0, Number($("ctb-rake-cap").value || 0)),
      deck_mode: $("ctb-deck-mode").value === "manual" ? "manual" : "auto",
      step_mode: stepMode,
      dynamic_ecosystem: Boolean($("ctb-dynamic-eco") ? $("ctb-dynamic-eco").checked : false),
      advisor_enabled: Boolean($("ctb-advisor").checked),
      auto_top_up: Boolean($("ctb-autotopup").checked),
      button_seat: Number($("ctb-btn-seat").value || 0),
      hero_seat: Number($("ctb-hero-seat").value || 0),
      seats: seatPayloads,
    };

    if (initBoard.length) {
      payload.initial_board = initBoard;
    }
    const initPotRaw = ($("ctb-init-pot").value || "").trim();
    if (initPotRaw !== "" && Number.isFinite(Number(initPotRaw))) {
      payload.initial_pot_bb = Math.max(0, Number(initPotRaw));
    }

    cancelCustomSimPending();
    state.custom.sim.running = Boolean(stepMode && hasBotSeat);
    await customApiPost("/v1/custom-table/create", payload, { collapseBuilder: true });
  }

  async function nextCustomHand() {
    const s = state.custom.session;
    if (!s) return;
    const advEnabled = Boolean($("ct-live-advisor-toggle").checked);
    await customApiPost("/v1/custom-table/next-hand", {
      session_id: s.session_id,
      rotate_button: true,
      advisor_enabled: advEnabled,
    });
  }

  async function sendCustomAction(action, amountChips = 0) {
    const s = state.custom.session;
    if (!s || s.finished || s.awaiting_cards) return;
    const advEnabled = Boolean($("ct-live-advisor-toggle").checked);
    await customApiPost("/v1/custom-table/action", {
      session_id: s.session_id,
      action,
      amount: Number(amountChips) || 0,
      advisor_enabled: advEnabled,
    });
  }

  async function undoCustomAction() {
    const s = state.custom.session;
    if (!s || !s.can_undo) return;
    await customApiPost("/v1/custom-table/undo", { session_id: s.session_id });
  }

  async function applyCustomRtaSuggestion() {
    const s = state.custom.session;
    if (!s || s.finished || s.awaiting_cards || !s.advisor) return;
    const adv = s.advisor;
    const reco = String(adv.recommended_action || "").toLowerCase();
    const byType = {};
    (s.legal_actions || []).forEach((la) => {
      byType[String(la.action).toLowerCase()] = la;
    });

    if (reco === "fold") {
      if (byType.fold) return sendCustomAction("fold", 0);
      if (byType.check) return sendCustomAction("check", 0);
    } else if (reco === "check") {
      if (byType.check) return sendCustomAction("check", 0);
      if (byType.call) return sendCustomAction("call", byType.call.min_amount);
    } else if (reco === "call") {
      if (byType.call) return sendCustomAction("call", byType.call.min_amount);
      if (byType.check) return sendCustomAction("check", 0);
    } else if (["bet", "raise", "all_in"].includes(reco)) {
      const agg = byType[reco] || byType.raise || byType.bet || byType.all_in;
      if (agg) {
        const minA = Number(agg.min_amount);
        const maxA = Number(agg.max_amount);
        const raw = reco === "all_in" ? maxA : Number(adv.amount);
        const clamped = Number.isFinite(raw) ? Math.min(maxA, Math.max(minA, raw)) : minA;
        return sendCustomAction(reco === "all_in" ? "all_in" : agg.action, clamped);
      }
      if (byType.call) return sendCustomAction("call", byType.call.min_amount);
      if (byType.check) return sendCustomAction("check", 0);
    }
  }

  // --------------------------------------------------------------------------
  // Custom Table Rendering (Oval 2..9 Table, Picker, Action Dock, Sidebar)
  // --------------------------------------------------------------------------
  function renderCustomSession(s) {
    if (!s) return;

    const badge = $("ct-table-badge");
    if (badge) {
      const modeStr = s.deck_mode === "manual" ? "Manual" : "Auto";
      badge.textContent = `${s.num_seats}-Max · Mano #${s.hand_number} · Mazo ${modeStr}`;
      badge.title = s.name || "";
    }
    const advToggle = $("ct-live-advisor-toggle");
    if (advToggle) advToggle.checked = Boolean(s.advisor_enabled);

    $("btn-ct-next-hand").disabled = state.custom.busy;
    $("btn-ct-toggle-add-player").disabled = state.custom.busy || s.num_seats >= 9;
    if ($("btn-ct-toggle-rules")) $("btn-ct-toggle-rules").disabled = state.custom.busy;
    $("btn-ct-undo").disabled = state.custom.busy || !s.can_undo;
    state.custom.sync.lastVersion = Number(s.state_version || 0);

    renderCustomSimBar(s);
    renderCustomOvalTable(s);
    renderCustomInlinePicker(s);
    configureCustomActionDock(s);
    renderCustomAdvisor(s);
    renderCustomEventFeed(s);
    renderCustomRivals(s);
    renderCustomHistory(s);
  }

  function renderCustomOvalTable(s) {
    const stage = $("ct-table-stage");
    stage.classList.toggle("ct-stage-dense", s.num_seats >= 8);
    $("ct-empty-felt").classList.add("hidden");
    $("ct-active-center").classList.remove("hidden");

    $("ct-street").textContent = `${String(s.street || "preflop").toUpperCase()} · MANO #${s.hand_number}`;
    $("ct-pot").textContent = `${fmt(s.pot_bb, 2)} bb`;

    // Rules & live street telemetry pills
    const pills = [];
    pills.push(`<span class="rake-pill mono">${esc(s.name || `${s.num_seats}-Max`)}</span>`);
    pills.push(`<span class="rake-pill mono">Blinds ${fmt(s.small_blind, 2)}/${fmt(s.big_blind, 2)}</span>`);
    if (Number(s.current_bet_bb) > 0) {
      pills.push(`<span class="pill pill-amber mono">Bet ${fmt(s.current_bet_bb, 2)} bb</span>`);
    }
    if (Number(s.ante) > 0) {
      pills.push(`<span class="pill pill-cyan mono">Ante ${fmt(s.ante, 2)}</span>`);
    }
    if (s.straddle_active ?? (s.straddle && Number(s.num_seats) >= 4)) {
      pills.push('<span class="pill pill-violet mono">Straddle 2×</span>');
    }
    const rakePctTxt = fmt((s.rake_pct || 0) * 100, 1);
    pills.push(
      `<span class="rake-pill mono">Rake ${rakePctTxt}%${Number(s.rake_bb) > 0 ? ` · ${fmt(s.rake_bb, 2)} bb` : ""}</span>`
    );
    if (s.pending_rules && Object.keys(s.pending_rules).length > 0) {
      pills.push('<span class="pill pill-amber mono">⏳ Reglas próx. mano</span>');
    }
    patchHtml($("ct-rules-pills"), pills.join(""));

    // 5 Community Card Slots
    const slotLabels = ["FLOP", "FLOP", "FLOP", "TURN", "RIVER"];
    const board = Array.isArray(s.board) ? s.board : [];
    patchList(
      $("ct-board"),
      slotLabels.map((lbl, idx) =>
        idx < board.length ? renderPlayingCardHtml(board[idx]) : `<div class="card-slot">${lbl}</div>`
      )
    );

    // Finished hand banner + Main Pot / Side Pots
    const resBanner = $("ct-result-banner");
    if (s.finished) {
      $("ct-result-summary").textContent = s.winner_summary || "Mano finalizada";
      const spList = Array.isArray(s.side_pots) ? s.side_pots : [];
      $("ct-side-pots").innerHTML = spList
        .map(
          (sp) => `
          <span class="ct-side-pot-pill mono">
            <strong>${esc(sp.name)}</strong> ${fmt(sp.amount_bb, 2)} bb · ${esc((sp.winners || []).join(", "))} (${esc(sp.hand)})
          </span>
        `
        )
        .join("");
      resBanner.classList.remove("hidden");
    } else {
      resBanner.classList.add("hidden");
    }

    // Dynamic 2..9 Seats positioned cleanly around ellipse
    const seats = Array.isArray(s.seats) ? s.seats : [];
    const n = seats.length;
    const coords = OVAL_SEAT_COORDS[n] || OVAL_SEAT_COORDS[6];
    const heroSeat = Number(s.hero_seat || 0);

    const seatsHtml = seats.map((st) => {
        const rel = (st.seat - heroSeat + n) % n;
        const [xPct, yPct] = coords[rel] || [50, 50];
        const ctrl = CONTROLLER_META[st.controller] || { short: st.controller, cls: "" };

        const classes = ["ct-seat-card"];
        if (st.is_hero) classes.push("is-hero");
        if (st.is_actor) classes.push("is-actor");
        if (st.just_acted) classes.push("just-acted");
        if (!st.in_hand) classes.push("is-folded");
        if (st.all_in) classes.push("is-allin");
        if (st.sitting_out) classes.push("is-sitout");
        if (st.waiting_for_next_hand) classes.push("is-waiting");
        if (st.leave_after_hand) classes.push("is-leaving");

        // Strict Real-Game Fog-of-War: NEVER show/edit opponent hole cards during active hand!
        // Only flip opponent cards face-up when hand is finished AND showdown cards are known.
        let cardsHtml = "";
        if (st.waiting_for_next_hand) {
          cardsHtml = '<span class="ct-lc-pill lc-wait">⏳ Próx. mano</span>';
        } else if (st.sitting_out && !st.in_hand) {
          cardsHtml = '<span class="ct-lc-pill lc-sitout">⏸ Sit-Out</span>';
        } else if (st.is_hero) {
          if (Array.isArray(st.cards) && st.cards.length === 2 && st.cards[0] !== "??") {
            cardsHtml = renderMiniCardsHtml(st.cards);
          } else {
            cardsHtml = `<button type="button" class="ct-add-cards-chip" data-quick-cards-seat="${st.seat}" title="Asignar tus 2 cartas exactas (Hero)">+ Cartas</button>`;
          }
        } else if (
          s.finished &&
          st.has_known_cards &&
          Array.isArray(st.cards) &&
          st.cards.length === 2 &&
          st.cards[0] !== "??"
        ) {
          cardsHtml = renderMiniCardsHtml(st.cards);
        } else {
          cardsHtml = '<span class="ct-seat-card-back">??</span><span class="ct-seat-card-back">??</span>';
        }

        // Non-blocking pending lifecycle pills
        const lcPills = [];
        if (st.sitting_out && st.in_hand) lcPills.push('<span class="ct-lc-pill lc-sitout">⏸ Sit-Out próx.</span>');
        if (st.leave_after_hand) lcPills.push('<span class="ct-lc-pill lc-leave">🚪 Sale al cerrar</span>');
        if (st.pending_set_stack_bb != null) {
          lcPills.push(`<span class="ct-lc-pill lc-rebuy">💵 → ${fmt(st.pending_set_stack_bb, 0)}bb</span>`);
        } else if (Math.abs(Number(st.pending_rebuy_bb || 0)) > 1e-4) {
          lcPills.push(`<span class="ct-lc-pill lc-rebuy">💵 ${fmtSigned(st.pending_rebuy_bb, 0)}bb</span>`);
        }
        if (st.pending_replacement && st.pending_replacement.player_id) {
          lcPills.push(`<span class="ct-lc-pill lc-swap">🔄 → ${esc(st.pending_replacement.player_id)}</span>`);
        }
        const lifecycleHtml = lcPills.length ? `<div class="ct-lifecycle-badges">${lcPills.join("")}</div>` : "";

        // Bet chip pill
        const betHtml =
          Number(st.committed_street_bb) > 0
            ? `<span class="ct-seat-bet-pill">${fmt(st.committed_street_bb, 1)} bb</span>`
            : "";

        // Stack delta pill right next to stack
        const stackDelta = Number(st.last_stack_delta_bb || 0);
        const stackDeltaHtml =
          Math.abs(stackDelta) > 1e-4
            ? `<span class="ct-stack-delta ${stackDelta > 0 ? "is-pos" : "is-neg"} mono">${fmtSigned(stackDelta, 1)} bb</span>`
            : "";

        // Animated Thinking badge / last action / finished net delta
        const isBotThinking = st.is_actor && st.controller !== "human" && st.controller !== "manual";
        let footLeftHtml = "";
        if (isBotThinking) {
          footLeftHtml = '<span class="ct-thinking-badge"><span class="ct-thinking-dot"></span>Pensando…</span>';
        } else if (s.finished && Math.abs(Number(st.net_bb_last_hand || 0)) > 1e-4) {
          footLeftHtml = `<span class="ct-seat-action-lbl ${signClass(st.net_bb_last_hand)}">${fmtSigned(st.net_bb_last_hand, 1)} bb</span>`;
        } else if (st.last_action_label) {
          footLeftHtml = `<span class="ct-seat-action-lbl">${esc(st.last_action_label)}</span>`;
        } else if (st.is_actor) {
          footLeftHtml = '<span class="ct-seat-action-lbl text-emerald">● TURNO</span>';
        }

        // Live Bayesian archetype pill + drift dot
        let hudHtml = "";
        const prof = st.profile;
        if (prof && Number(prof.hands_played) > 0) {
          const archStyle = ARCHETYPE_STYLE[prof.dominant_archetype] || {
            label: prof.dominant_archetype || "—",
          };
          const vpip = Math.round(Number(prof.vpip || 0) * 100);
          const pfr = Math.round(Number(prof.pfr || 0) * 100);
          const driftDot = prof.drift_alert
            ? `<span class="ct-drift-dot" title="Alerta deriva: ${esc(prof.drift_alert)}"></span>`
            : "";
          hudHtml = `<span class="ct-seat-hud-pill" title="${esc(archStyle.label)} · VPIP ${vpip}% / PFR ${pfr}% (${prof.hands_played}h)">${driftDot}${esc(archStyle.label)} · ${vpip}/${pfr}</span>`;
        }

        return `
          <div class="${classes.join(" ")}" data-seat-idx="${st.seat}" style="left:${xPct}%;top:${yPct}%" title="Clic para editar asiento #${st.seat} (${esc(st.player_id)})">
            <div class="ct-seat-top">
              <div class="ct-seat-badges">
                <span class="pos-badge ${st.is_button ? "pos-btn" : ""}">${esc(st.position)}</span>
                ${st.is_button ? '<span class="ct-dealer-puck" title="Dealer Button">D</span>' : ""}
                ${st.is_hero ? '<span class="ct-ctrl-tag ctrl-hero">HERO</span>' : ""}
              </div>
              <span class="ct-ctrl-tag ${ctrl.cls}" title="${esc(ctrl.label || st.controller)}">${esc(ctrl.short)}</span>
            </div>
            <div class="ct-seat-id-row">
              <span class="ct-seat-name" title="${esc(st.player_id)}">${esc(st.player_id)}</span>
              <span class="ct-seat-stack-wrap">
                <span class="ct-seat-stack mono">${fmt(st.stack_bb, 1)} bb</span>
                ${stackDeltaHtml}
              </span>
            </div>
            <div class="ct-seat-mid">
              <div class="ct-seat-cards">${cardsHtml}</div>
              ${betHtml}
            </div>
            ${lifecycleHtml}
            <div class="ct-seat-foot">
              ${footLeftHtml}
              ${hudHtml}
            </div>
          </div>
        `;
    });
    patchList($("ct-seats-layer"), seatsHtml);
  }

  // --------------------------------------------------------------------------
  // Reusable 4-Color 52-Card Visual Deck Grid
  // --------------------------------------------------------------------------
  function renderDeckGridHtml(disabledSet, selectedSet) {
    return SUITS_ORDER.map((suit) => {
      const meta = SUIT_META[suit];
      const btns = RANKS_DESC.map((rank) => {
        const code = `${rank}${suit}`;
        const isSel = selectedSet.has(code);
        const isUsed = !isSel && disabledSet.has(code);
        const cls = ["ct-card-btn", meta.cls];
        if (isSel) cls.push("is-selected");
        if (isUsed) cls.push("is-used");
        return `<button type="button" class="${cls.join(" ")}" data-card="${code}" ${isUsed ? "disabled" : ""}>${rank}${meta.sym}</button>`;
      }).join("");
      return `
        <div class="ct-deck-row">
          <span class="ct-deck-suit-label ${meta.cls}">${meta.sym}</span>
          ${btns}
        </div>
      `;
    }).join("");
  }

  function renderCustomInlinePicker(s) {
    const panel = $("ct-card-picker-panel");
    if (!s || !s.awaiting_cards) {
      panel.classList.add("hidden");
      state.custom.inlinePicker.key = null;
      return;
    }

    const target = String(s.awaiting_cards).toLowerCase();
    const pickerKey = `${s.session_id}_${s.hand_number}_${target}`;
    const ip = state.custom.inlinePicker;
    if (ip.key !== pickerKey) {
      ip.key = pickerKey;
      ip.selected = [];
      ip.sdSeatCards = {};
      if (target === "showdown") {
        const firstMissing = (s.seats || []).find((st) => st.in_hand && !st.has_known_cards);
        ip.sdActiveSeat = firstMissing ? firstMissing.seat : null;
      } else {
        ip.sdActiveSeat = null;
      }
    }

    panel.classList.remove("hidden");
    const sdBar = $("ct-showdown-bar");
    const titleEl = $("ct-picker-title");
    const subEl = $("ct-picker-subtitle");
    const previewEl = $("ct-picker-preview");
    const autoBtn = $("btn-ct-picker-autodeal");
    const confirmBtn = $("btn-ct-picker-confirm");

    if (target === "showdown") {
      sdBar.classList.remove("hidden");
      const activeSeats = (s.seats || []).filter((st) => st.in_hand);
      const missingSeats = activeSeats.filter((st) => !st.has_known_cards);

      if (ip.sdActiveSeat === null || !missingSeats.some((st) => st.seat === ip.sdActiveSeat)) {
        ip.sdActiveSeat = missingSeats.length ? missingSeats[0].seat : null;
      }

      const filledCount = missingSeats.filter((st) => (ip.sdSeatCards[st.seat] || []).length === 2).length;
      titleEl.textContent = `Showdown — Revelar cartas de rivales (${filledCount}/${missingSeats.length} asientos)`;
      subEl.textContent =
        "Selecciona cada asiento sin cartas y elige sus 2 cartas para registrar el showdown exacto en SQLite, o resuelve al azar / elige ganador manual.";

      // Showdown seat target chips
      $("ct-sd-seats-row").innerHTML = missingSeats
        .map((st) => {
          const cards = ip.sdSeatCards[st.seat] || [];
          const isAct = ip.sdActiveSeat === st.seat;
          const isDone = cards.length === 2;
          const cardsPreview = cards.length
            ? renderMiniCardsHtml(cards)
            : '<span class="muted mono">(0/2)</span>';
          return `
            <button type="button" class="ct-sd-seat-chip ${isAct ? "active" : ""} ${isDone ? "complete" : ""}" data-sd-target-seat="${st.seat}">
              <span class="pos-badge">${esc(st.position)}</span>
              <span>${esc(st.player_id)}</span>
              ${cardsPreview}
            </button>
          `;
        })
        .join("");

      // Manual winner buttons
      $("ct-sd-winner-btns").innerHTML = activeSeats
        .map(
          (st) => `
          <button type="button" class="btn btn-secondary btn-sm" data-sd-winner-seat="${st.seat}">
            🏆 ${esc(st.player_id)} (${esc(st.position)})
          </button>
        `
        )
        .join("");

      const activeCards = ip.sdActiveSeat !== null ? (ip.sdSeatCards[ip.sdActiveSeat] || []) : [];
      const activeSeatObj = missingSeats.find((st) => st.seat === ip.sdActiveSeat);
      previewEl.innerHTML = activeSeatObj
        ? `<span class="field-label">Asignando a ${esc(activeSeatObj.player_id)}:</span> ${
            activeCards.length ? renderMiniCardsHtml(activeCards) : '<span class="muted mono">0/2</span>'
          }`
        : '<span class="pill pill-emerald">Todos los asientos completos</span>';

      // Disabled = session.used_cards + cards drafted in OTHER showdown seats
      const disabledSet = new Set(s.used_cards || []);
      Object.entries(ip.sdSeatCards).forEach(([seatKey, arr]) => {
        if (Number(seatKey) !== ip.sdActiveSeat) {
          (arr || []).forEach((c) => disabledSet.add(c));
        }
      });
      const selectedSet = new Set(activeCards);
      $("ct-inline-deck-grid").innerHTML = renderDeckGridHtml(disabledSet, selectedSet);

      autoBtn.textContent = "🎲 Revelar / Resolver al azar";
      confirmBtn.textContent = "Confirmar Showdown";
      confirmBtn.disabled = state.custom.busy || filledCount < missingSeats.length;
      return;
    }

    // Standard awaiting_cards: hero_cards / flop / turn / river
    sdBar.classList.add("hidden");
    const needed = target === "hero_cards" ? 2 : target === "flop" ? 3 : 1;
    const heroSeat = (s.seats || [])[s.hero_seat] || { player_id: "Hero" };
    const targetNames = {
      hero_cards: `Hero (${heroSeat.player_id})`,
      flop: "el Flop",
      turn: "el Turn",
      river: "el River",
    };
    titleEl.textContent = `Elegí ${needed} ${needed === 1 ? "carta" : "cartas"} para ${targetNames[target] || target} (${ip.selected.length}/${needed})`;
    subEl.textContent =
      "Las cartas ya repartidas en la mesa aparecen bloqueadas para garantizar cero duplicados.";

    previewEl.innerHTML = ip.selected.length
      ? renderMiniCardsHtml(ip.selected)
      : `<span class="muted mono">0/${needed} seleccionadas</span>`;

    const disabledSet = new Set(s.used_cards || []);
    const selectedSet = new Set(ip.selected);
    $("ct-inline-deck-grid").innerHTML = renderDeckGridHtml(disabledSet, selectedSet);

    autoBtn.textContent = "🎲 Repartir al azar";
    confirmBtn.textContent = `Confirmar (${ip.selected.length}/${needed})`;
    confirmBtn.disabled = state.custom.busy || ip.selected.length !== needed;
  }

  function handleInlineDeckCardClick(code) {
    const s = state.custom.session;
    if (!s || !s.awaiting_cards) return;
    const target = String(s.awaiting_cards).toLowerCase();
    const ip = state.custom.inlinePicker;

    if (target === "showdown") {
      if (ip.sdActiveSeat === null) return;
      const cur = Array.isArray(ip.sdSeatCards[ip.sdActiveSeat]) ? [...ip.sdSeatCards[ip.sdActiveSeat]] : [];
      const idx = cur.indexOf(code);
      if (idx >= 0) {
        cur.splice(idx, 1);
      } else if (cur.length < 2) {
        cur.push(code);
      } else {
        cur[1] = code;
      }
      ip.sdSeatCards[ip.sdActiveSeat] = cur;
      // Auto-advance to next incomplete seat when 2 cards chosen
      if (cur.length === 2) {
        const missingSeats = (s.seats || []).filter((st) => st.in_hand && !st.has_known_cards);
        const nextIncomplete = missingSeats.find((st) => (ip.sdSeatCards[st.seat] || []).length < 2);
        if (nextIncomplete) ip.sdActiveSeat = nextIncomplete.seat;
      }
      renderCustomInlinePicker(s);
      return;
    }

    const needed = target === "hero_cards" ? 2 : target === "flop" ? 3 : 1;
    const idx = ip.selected.indexOf(code);
    if (idx >= 0) {
      ip.selected.splice(idx, 1);
    } else if (ip.selected.length < needed) {
      ip.selected.push(code);
    } else if (needed === 1) {
      ip.selected = [code];
    }
    renderCustomInlinePicker(s);
  }

  async function submitInlineCards(autoDeal = false) {
    const s = state.custom.session;
    if (!s || !s.awaiting_cards) return;
    const target = String(s.awaiting_cards).toLowerCase();
    const ip = state.custom.inlinePicker;

    if (target === "showdown") {
      const cleanMap = {};
      Object.entries(ip.sdSeatCards).forEach(([k, v]) => {
        if (Array.isArray(v) && v.length === 2) {
          cleanMap[String(k)] = v;
        }
      });
      await customApiPost("/v1/custom-table/showdown", {
        session_id: s.session_id,
        seat_cards: cleanMap,
        auto_fill: Boolean(autoDeal),
      });
      return;
    }

    if (autoDeal) {
      await customApiPost("/v1/custom-table/cards", {
        session_id: s.session_id,
        target,
        auto_deal: true,
      });
      return;
    }

    const needed = target === "hero_cards" ? 2 : target === "flop" ? 3 : 1;
    if (ip.selected.length !== needed) {
      showError(`Selecciona exactamente ${needed} carta(s).`);
      return;
    }
    await customApiPost("/v1/custom-table/cards", {
      session_id: s.session_id,
      target,
      cards: ip.selected,
    });
  }

  async function resolveManualShowdownWinner(winnerSeatIdx) {
    const s = state.custom.session;
    if (!s || s.awaiting_cards !== "showdown") return;
    const cleanMap = {};
    Object.entries(state.custom.inlinePicker.sdSeatCards || {}).forEach(([k, v]) => {
      if (Array.isArray(v) && v.length === 2) cleanMap[String(k)] = v;
    });
    await customApiPost("/v1/custom-table/showdown", {
      session_id: s.session_id,
      seat_cards: cleanMap,
      winner_seat: Number(winnerSeatIdx),
    });
  }

  // --------------------------------------------------------------------------
  // Action Dock + Sizing Controls (Strictly clamped to [min_amount, max_amount])
  // --------------------------------------------------------------------------
  function computeCustomPotTargetBb(s, frac, minChips, maxChips) {
    const bb = Math.max(0.01, Number(s.big_blind || 1));
    if (frac === "allin") return maxChips / bb;
    const potChips = Number(s.pot_bb || 0) * bb;
    const toCallChips = Number(s.to_call_bb || 0) * bb;
    const curBetChips = Number(s.current_bet_bb || 0) * bb;
    const actor = (s.seats || [])[s.actor_seat];
    const actorCommittedChips = actor ? Number(actor.committed_street_bb || 0) * bb : 0;

    let rawChips;
    if (toCallChips > 1e-9) {
      rawChips = curBetChips + Number(frac) * (potChips + toCallChips);
    } else {
      rawChips = actorCommittedChips + Number(frac) * potChips;
    }
    const clampedChips = Math.min(maxChips, Math.max(minChips, rawChips));
    const bbVal = clampedChips / bb;
    if (Math.abs(clampedChips - minChips) < 0.05 * bb) return minChips / bb;
    if (Math.abs(clampedChips - maxChips) < 0.05 * bb) return maxChips / bb;
    return Math.round(bbVal * 2) / 2;
  }

  function syncCustomBetButtonLabel() {
    const s = state.custom.session;
    const agg = state.custom.betAction;
    if (!s || !agg) return;
    const bb = Math.max(0.01, Number(s.big_blind || 1));
    const minBb = Number(agg.min_amount) / bb;
    const maxBb = Number(agg.max_amount) / bb;
    const rawBb = Number($("ct-bet-input").value);
    const clampedBb = Number.isFinite(rawBb) ? Math.min(maxBb, Math.max(minBb, rawBb)) : minBb;
    const actWord = agg.action === "raise" ? "Raise a" : agg.action === "bet" ? "Bet" : "All-In";
    const isAllIn = Math.abs(clampedBb - maxBb) < 1e-4;
    $("ct-act-bet-raise-label").textContent = isAllIn
      ? `All-In ${fmt(clampedBb, 2)} bb`
      : `${actWord} ${fmt(clampedBb, 2)} bb`;
  }

  function configureCustomActionDock(s) {
    const turnBanner = $("ct-turn-banner");
    const applyRtaBtn = $("btn-ct-apply-rta");
    const foldBtn = $("ct-act-fold");
    const callBtn = $("ct-act-check-call");
    const callLbl = $("ct-act-check-call-label");
    const raiseBtn = $("ct-act-bet-raise");
    const raiseLbl = $("ct-act-bet-raise-label");
    const slider = $("ct-bet-slider");
    const input = $("ct-bet-input");
    const presets = document.querySelectorAll("#ct-sizing-controls .preset-chip");

    const disableAll = () => {
      foldBtn.disabled = true;
      callBtn.disabled = true;
      callBtn.dataset.action = "";
      callLbl.textContent = "Check / Call";
      raiseBtn.disabled = true;
      raiseLbl.textContent = "Bet / Raise";
      slider.disabled = true;
      input.disabled = true;
      presets.forEach((p) => { p.disabled = true; });
      applyRtaBtn.classList.add("hidden");
      state.custom.betAction = null;
    };

    if (!s) {
      turnBanner.innerHTML = '<span class="muted">Crea o selecciona una mesa para comenzar.</span>';
      disableAll();
      return;
    }

    if (s.finished) {
      turnBanner.innerHTML = `<span class="pill pill-emerald">MANO FINALIZADA</span><span>${esc(s.winner_summary || "Pulsa Siguiente Mano para rotar el botón.")}</span>`;
      disableAll();
      return;
    }

    if (s.awaiting_cards) {
      const waitLabels = {
        hero_cards: "Cartas de Hero",
        flop: "Flop (3 cartas)",
        turn: "Turn (1 carta)",
        river: "River (1 carta)",
        showdown: "Revelación Showdown",
      };
      turnBanner.innerHTML = `<span class="pill pill-amber">ESPERANDO CARTAS</span><span>Selecciona ${esc(waitLabels[s.awaiting_cards] || s.awaiting_cards)} en el mazo superior.</span>`;
      disableAll();
      return;
    }

    const actor = (s.seats || [])[s.actor_seat];
    const legal = Array.isArray(s.legal_actions) ? s.legal_actions : [];
    const bb = Math.max(0.01, Number(s.big_blind || 1));

    if (!actor || !legal.length) {
      turnBanner.innerHTML = '<span class="muted">Procesando turnos de mesa...</span>';
      disableAll();
      return;
    }

    const ctrlMeta = CONTROLLER_META[actor.controller] || { label: actor.controller };
    if (s.pending_bot_step) {
      if (actor.is_hero && s.hero_autopilot) {
        turnBanner.innerHTML = `<span class="pill pill-violet">⚡ HERO AUTOPILOT</span><span>${esc(actor.player_id)} <span class="muted mono">(${esc(actor.position)} · IA RTA pensando…)</span></span>`;
      } else {
        const hint = state.custom.sim.running
          ? "Simulador en vivo activo…"
          : "Pulsa ▶ Iniciar Bot o ⏭ +1 Acción";
        turnBanner.innerHTML = `<span class="pill pill-amber">🤖 TURNO RIVAL</span><span>${esc(actor.player_id)} <span class="muted mono">(${esc(actor.position)} · ${esc(ctrlMeta.label)})</span> · <span class="muted">${esc(hint)}</span></span>`;
      }
      disableAll();
      return;
    }

    if (actor.is_hero) {
      turnBanner.innerHTML = `<span class="pill pill-emerald">★ TU TURNO</span><span>${esc(actor.player_id)} <span class="muted mono">(${esc(actor.position)} · Hero)</span></span>`;
    } else {
      turnBanner.innerHTML = `<span class="pill pill-cyan">▸ TURNO MANUAL</span><span>${esc(actor.player_id)} <span class="muted mono">(${esc(actor.position)} · ${esc(ctrlMeta.label)})</span></span>`;
    }

    // Apply RTA button (ONLY on Hero's own human turn!)
    if (actor.is_hero && s.advisor && !state.custom.busy) {
      const adv = s.advisor;
      const recoAct = formatActionLabel(adv.recommended_action);
      const isAgg = ["bet", "raise", "all_in"].includes(String(adv.recommended_action).toLowerCase());
      const amtStr = isAgg && Number(adv.amount) > 0 ? ` ${fmt(Number(adv.amount) / bb, 2)} bb` : "";
      applyRtaBtn.textContent = `⚡ Aplicar RTA: ${recoAct}${amtStr}`;
      applyRtaBtn.classList.remove("hidden");
      applyRtaBtn.disabled = false;
    } else {
      applyRtaBtn.classList.add("hidden");
    }

    const byType = {};
    legal.forEach((la) => {
      byType[String(la.action).toLowerCase()] = la;
    });

    foldBtn.disabled = state.custom.busy || !byType.fold;

    if (byType.call) {
      callBtn.disabled = state.custom.busy;
      callBtn.dataset.action = "call";
      callBtn.dataset.amountChips = String(byType.call.min_amount);
      callLbl.textContent = `Call ${fmt(s.to_call_bb, 2)} bb`;
    } else if (byType.check) {
      callBtn.disabled = state.custom.busy;
      callBtn.dataset.action = "check";
      callBtn.dataset.amountChips = "0";
      callLbl.textContent = "Check";
    } else {
      callBtn.disabled = true;
      callBtn.dataset.action = "";
      callLbl.textContent = "Check / Call";
    }

    const aggAction = byType.raise || byType.bet || byType.all_in || null;
    state.custom.betAction = aggAction;

    if (aggAction) {
      const minChips = Number(aggAction.min_amount);
      const maxChips = Number(aggAction.max_amount);
      const minBb = minChips / bb;
      const maxBb = maxChips / bb;

      let initBb = computeCustomPotTargetBb(s, 0.5, minChips, maxChips);
      if (
        s.advisor &&
        ["bet", "raise", "all_in"].includes(String(s.advisor.recommended_action).toLowerCase()) &&
        Number.isFinite(Number(s.advisor.amount))
      ) {
        const advChips = Number(s.advisor.amount);
        if (advChips >= minChips - 1e-6 && advChips <= maxChips + 1e-6) {
          initBb = Math.min(maxChips, Math.max(minChips, advChips)) / bb;
        }
      }

      slider.min = String(minBb);
      slider.max = String(maxBb);
      slider.step = maxBb - minBb < 2 ? "0.1" : "0.5";
      slider.value = String(initBb);
      slider.disabled = state.custom.busy;

      input.min = String(minBb);
      input.max = String(maxBb);
      input.value = fmt(initBb, 2);
      input.disabled = state.custom.busy;

      raiseBtn.disabled = state.custom.busy;
      syncCustomBetButtonLabel();
      presets.forEach((p) => { p.disabled = state.custom.busy; });
    } else {
      slider.disabled = true;
      input.disabled = true;
      raiseBtn.disabled = true;
      raiseLbl.textContent = "Bet / Raise";
      presets.forEach((p) => { p.disabled = true; });
    }
  }

  // --------------------------------------------------------------------------
  // Right Sidebar: Live RTA Advisor, Active Rivals & Street-Grouped Log
  // --------------------------------------------------------------------------
  function renderCustomAdvisor(s) {
    const body = $("ct-advisor-body");
    const pill = $("ct-adv-status-pill");
    const sub = $("ct-adv-sub");
    const bb = Math.max(0.01, Number(s.big_blind || 1));

    if (!s.advisor_enabled) {
      pill.className = "pill pill-neutral";
      pill.textContent = "Desactivado";
      sub.textContent = "Activa el interruptor Asesor RTA para ver la estrategia";
      body.innerHTML =
        '<div class="empty-state-compact">Asesor RTA desactivado para esta mesa.</div>';
      return;
    }

    if (s.finished) {
      pill.className = "pill pill-cyan";
      pill.textContent = "Mano Cerrada";
      sub.textContent = "Resultados y showdowns guardados en SQLite";
      body.innerHTML = `
        <div class="empty-state-compact">
          <strong>${esc(s.winner_summary || "Mano completada")}</strong><br>
          Todos los jugadores de la mesa actualizaron su perfil Bayesiano en SQLite.
        </div>
      `;
      return;
    }

    if (s.awaiting_cards) {
      pill.className = "pill pill-amber";
      pill.textContent = "Esperando Cartas";
      sub.textContent = "Selecciona las cartas pendientes en el mazo";
      body.innerHTML =
        '<div class="empty-state-compact">Asigna las cartas pendientes para calcular la estrategia RTA.</div>';
      return;
    }

    const actor = (s.seats || [])[s.actor_seat];
    const heroSeatObj = (s.seats || [])[s.hero_seat];
    const adv = s.advisor;
    if (!adv) {
      if (actor && !actor.is_hero) {
        pill.className = "pill pill-neutral";
        pill.textContent = "Turno Rival";
        sub.textContent = `Actuando: ${actor.player_id} (${actor.position})`;
        body.innerHTML = `
          <div class="empty-state-compact">
            <strong>${esc(actor.player_id)}</strong> está actuando (cartas ocultas). El Asesor RTA mostrará la estrategia óptima en cuanto llegue el turno de <strong>${esc(heroSeatObj ? heroSeatObj.player_id : "Hero")}</strong>.
          </div>
        `;
      } else {
        pill.className = "pill pill-neutral";
        pill.textContent = "Sin Cartas";
        sub.textContent = heroSeatObj
          ? `Hero: ${heroSeatObj.player_id} (${heroSeatObj.position}) — sin cartas asignadas`
          : "Esperando turno de Hero";
        body.innerHTML = `
          <div class="empty-state-compact">
            ${
              heroSeatObj
                ? `<strong>${esc(heroSeatObj.player_id)}</strong> no tiene cartas asignadas todavía. Haz clic en <code>+ Cartas</code> en tu asiento para recibir consejo RTA.`
                : "Esperando turno activo."
            }
          </div>
        `;
      }
      return;
    }

    if (s.hero_autopilot) {
      pill.className = "pill pill-violet";
      pill.textContent = "Autopilot RTA";
      sub.textContent = heroSeatObj
        ? `Hero Autopilot · ${heroSeatObj.player_id} (${heroSeatObj.position})`
        : "Hero Autopilot (DCFR+ / RNR)";
    } else {
      pill.className = "pill pill-emerald";
      pill.textContent = "En Vivo";
      sub.textContent = heroSeatObj
        ? `Resolviendo para Hero: ${heroSeatObj.player_id} (${heroSeatObj.position})`
        : "Estrategia mixta DCFR+ y EV condicional";
    }

    const recoAct = formatActionLabel(adv.recommended_action);
    const isAgg = ["bet", "raise", "all_in"].includes(String(adv.recommended_action).toLowerCase());
    const recoText = isAgg && Number(adv.amount) > 0 ? `${recoAct} ${fmt(Number(adv.amount) / bb, 2)} bb` : recoAct;
    const recoColor = getActionColor(adv.recommended_action);

    const stratEntries = Object.entries(adv.strategy || {}).sort((a, b) => b[1] - a[1]);
    const evs = adv.action_evs || {};

    const stackedSegs = stratEntries
      .filter(([, p]) => p > 0.001)
      .map(
        ([lbl, p]) =>
          `<div class="stacked-seg" style="width:${(p * 100).toFixed(2)}%;background:${getActionColor(lbl)}" title="${esc(formatActionLabel(lbl))}: ${fmtPct(p, 1)}"></div>`
      )
      .join("");

    const rowsHtml = stratEntries
      .map(([lbl, p]) => {
        const rawEv = evs[lbl];
        const evBb = rawEv === undefined ? undefined : Number(rawEv) / bb;
        const color = getActionColor(lbl);
        return `
          <tr>
            <td>
              <span class="legend-item">
                <span class="legend-swatch" style="background:${color}"></span>
                <strong>${esc(formatActionLabel(lbl))}</strong>
              </span>
            </td>
            <td style="width:34%">
              <div class="inline-bar-track">
                <div class="inline-bar-fill" style="width:${Math.max(2, p * 100).toFixed(1)}%;background:${color}"></div>
              </div>
            </td>
            <td class="num mono">${fmtPct(p, 1)}</td>
            <td class="num mono ${signClass(evBb)}">${evBb === undefined ? "—" : `${fmtSigned(evBb, 2)} bb`}</td>
          </tr>
        `;
      })
      .join("");

    const meta = adv.metadata || {};
    const rnrOn = Boolean(meta.rnr_active);
    const rnrPill = rnrOn
      ? `<span class="pill pill-violet mono">RNR p=${fmt(meta.rnr_p, 2)}</span>`
      : '<span class="pill pill-cyan">GTO Puro</span>';
    const expPill =
      adv.exploitability_pct_pot != null
        ? `<span class="pill pill-emerald mono">Exploit. ${fmt(adv.exploitability_pct_pot, 3)}% pot</span>`
        : "";

    const metaKvs = [];
    if (meta.villain_archetype) {
      metaKvs.push({ k: "Rival Detectado", v: esc(meta.villain_archetype) });
    }
    if (meta.rnr_reason) {
      metaKvs.push({ k: "Compuerta RNR", v: `<span class="mono">${esc(meta.rnr_reason)}</span>` });
    }
    if (meta.gto_safety_exploitability_pct != null) {
      metaKvs.push({
        k: "Seguridad GTO",
        v: `<span class="mono text-emerald">${fmt(meta.gto_safety_exploitability_pct, 3)}% pot</span>`,
      });
    }
    if (meta.isomorphic_flop) {
      metaKvs.push({
        k: "Flop Iso",
        v: `<span class="mono">${esc(meta.isomorphic_flop)}</span> (${meta.cache_hit ? "HIT" : "MISS"})`,
      });
    }
    if (meta.drift_alert) {
      metaKvs.push({
        k: "Alerta Deriva",
        v: `<span class="text-crimson">${esc(meta.drift_alert)}</span>`,
      });
    }
    if (meta.spot_label) {
      metaKvs.push({ k: "Spot", v: esc(meta.spot_label) });
    }

    const metaHtml = metaKvs.length
      ? `<div class="meta-kv-grid">${metaKvs
          .map((it) => `<div class="meta-kv"><div class="meta-kv-k">${it.k}</div><div class="meta-kv-v">${it.v}</div></div>`)
          .join("")}</div>`
      : "";

    body.innerHTML = `
      <div class="adv-hero-reco">
        <div>
          <div class="adv-reco-label">Acción Recomendada</div>
          <div class="adv-reco-action mono" style="color:${recoColor}">${esc(recoText)}</div>
        </div>
        <div class="adv-meta-pills">
          <span class="pill pill-cyan">${esc(formatTier(adv.engine_tier))}</span>
          <span class="pill pill-neutral mono">${fmt(adv.latency_ms, 1)} ms</span>
          ${rnrPill}
          ${adv.iterations ? `<span class="pill pill-neutral mono">${adv.iterations} iters</span>` : ""}
          ${expPill}
        </div>
      </div>

      <div>
        <div class="field-label" style="margin-bottom:5px">Distribución de Estrategia Mixta</div>
        <div class="stacked-bar-sm">${stackedSegs || '<div class="stacked-placeholder">—</div>'}</div>
      </div>

      <table class="strat-ev-table">
        <thead>
          <tr>
            <th>Acción</th>
            <th>Peso</th>
            <th class="num">Frec.</th>
            <th class="num">EV (bb)</th>
          </tr>
        </thead>
        <tbody>${rowsHtml}</tbody>
      </table>
      ${metaHtml}
    `;
  }

  function renderCustomEventFeed(s) {
    const feedEl = $("ct-event-feed");
    const countEl = $("ct-feed-count");
    if (!feedEl || !countEl) return;

    const rawFeed = Array.isArray(s && s.event_feed) ? s.event_feed : [];
    countEl.textContent = `${rawFeed.length} eventos`;

    if (!rawFeed.length) {
      patchHtml(feedEl, '<div class="empty-state-compact">Los eventos en vivo de la mesa aparecerán aquí.</div>');
      return;
    }

    const kindLabels = {
      hand_start: "MANO",
      action: "ACCIÓN",
      street: "BOARD",
      rebuy: "REBUY",
      rebuy_queued: "REBUY ⏳",
      hand_end: "RESULTADO",
      seat_join: "ENTRA",
      seat_leave: "SALE",
      seat_leave_queued: "SALE ⏳",
      seat_swap: "SWAP",
      seat_swap_queued: "SWAP ⏳",
      sit_out: "SIT-OUT",
      sit_in: "VUELVE",
      table_rule: "REGLAS",
      table_rule_queued: "REGLAS ⏳",
      table_pause: "PAUSA",
    };

    const newestFirst = [...rawFeed].reverse();
    const rows = newestFirst.map((ev) => {
        const rawKind = String(ev.kind || "action").toLowerCase();
        const kind = Object.prototype.hasOwnProperty.call(kindLabels, rawKind) ? rawKind : "action";
        const tag =
          kind === "hand_start"
            ? `MANO #${ev.hand_number ?? ""}`
            : kind === "action" && ev.street
              ? String(ev.street).toUpperCase()
              : (kindLabels[kind] || "EVENTO");

        const deltaBb = Number(ev.delta_bb || 0);
        const deltaHtml =
          Math.abs(deltaBb) > 1e-4
            ? `<span class="ct-stack-delta ${deltaBb > 0 ? "is-pos" : "is-neg"} mono">${fmtSigned(deltaBb, 1)} bb</span>`
            : "";
        const potHtml =
          ev.pot_bb != null && Number(ev.pot_bb) > 0
            ? `<span class="mono">Bote ${fmt(ev.pot_bb, 1)} bb</span>`
            : "";

        return `
          <div class="ct-feed-item ct-feed-${kind}">
            <div class="ct-feed-top">
              <span class="ct-feed-tag">${esc(tag)}</span>
              <span class="ct-feed-meta">${deltaHtml}${potHtml}</span>
            </div>
            <div class="ct-feed-text">${esc(ev.text || "")}</div>
          </div>
        `;
    });
    patchList(feedEl, rows);
    const newest = feedEl.firstElementChild;
    if (!newest.classList.contains("ct-feed-latest")) {
      feedEl.querySelectorAll(".ct-feed-latest").forEach((el) => el.classList.remove("ct-feed-latest"));
      newest.classList.add("ct-feed-latest");
    }
  }

  function renderCustomRivals(s) {
    const listEl = $("ct-rivals-list");
    const countEl = $("ct-rivals-count");
    const rivals = (s.seats || []).filter((st) => !st.is_hero);
    const activeCount = rivals.filter((st) => st.in_hand).length;
    countEl.textContent = `${activeCount} / ${rivals.length} activos`;

    if (!rivals.length) {
      patchHtml(listEl, '<div class="empty-state-compact">Sin rivales en la mesa.</div>');
      return;
    }

    // Active opponents first
    const sorted = [...rivals].sort((a, b) => Number(b.in_hand) - Number(a.in_hand));
    const rows = sorted.map((st) => {
        const prof = st.profile;
        const arch =
          prof && ARCHETYPE_STYLE[prof.dominant_archetype]
            ? ARCHETYPE_STYLE[prof.dominant_archetype]
            : { label: prof ? prof.dominant_archetype : "Sin muestra", pill: "pill-neutral" };
        const vpip = prof && prof.hands_played > 0 ? Math.round(Number(prof.vpip || 0) * 100) : null;
        const pfr = prof && prof.hands_played > 0 ? Math.round(Number(prof.pfr || 0) * 100) : null;
        const hudTxt =
          vpip !== null ? `VPIP ${vpip}% · PFR ${pfr}% · ${prof.hands_played}h` : "0 manos en SQLite";
        const driftHtml =
          prof && prof.drift_alert
            ? `<span class="pill pill-crimson" title="${esc(prof.drift_alert)}">⚡ DRIFT</span>`
            : "";
        const knownPlayer = state.custom.knownPlayers.find((kp) => kp.player_id === st.player_id);
        const fmtBadge = renderTableFormatBadge(
          (prof && prof.table_format) || (knownPlayer && knownPlayer.table_format),
          true
        );

        return `
          <div class="ct-rival-row ${st.in_hand ? "" : "is-folded"}">
            <div class="ct-rival-left">
              <div class="ct-rival-id-line">
                <span class="pos-badge">${esc(st.position)}</span>
                <strong>${esc(st.player_id)}</strong>
                ${fmtBadge}
                ${st.all_in ? '<span class="pill pill-violet">ALL-IN</span>' : ""}
                ${!st.in_hand ? '<span class="muted" style="font-size:10.5px">(Fold)</span>' : ""}
              </div>
              <div class="ct-rival-meta mono">
                <span class="pill ${arch.pill}">${esc(arch.label)}</span>
                <span>${esc(hudTxt)}</span>
                ${driftHtml}
              </div>
            </div>
            <div class="ct-rival-right">
              <button type="button" class="btn-icon" data-inspect-player="${esc(st.player_id)}" title="Ver perfil Bayesiano completo en Inteligencia de Jugadores">◉</button>
            </div>
          </div>
        `;
    });
    patchList(listEl, rows);
  }

  function renderCustomHistory(s) {
    const list = $("ct-history-list");
    const countEl = $("ct-action-count");
    const actions = Array.isArray(s.actions) ? s.actions : [];
    const seats = Array.isArray(s.seats) ? s.seats : [];
    const bb = Math.max(0.01, Number(s.big_blind || 1));
    countEl.textContent = `${actions.length} eventos`;

    if (!actions.length) {
      patchHtml(list, '<div class="empty-state-compact">Sin acciones registradas aún en esta mano.</div>');
      return;
    }

    let lastStreet = "";
    const parts = [];
    actions.forEach((a) => {
      const stName = String(a.street || "").toUpperCase();
      if (stName !== lastStreet) {
        lastStreet = stName;
        parts.push(`<div class="hist-street-divider">${esc(stName)}</div>`);
      }
      const seatObj = seats[Number(a.seat)];
      const actorName = seatObj
        ? `${seatObj.player_id} (${seatObj.position})`
        : `Asiento #${a.seat}`;
      const isHero = Boolean(seatObj && seatObj.is_hero);
      const actColor = getActionColor(a.action);
      const amtBb = Number(a.amount || 0) / bb;
      const amtStr = amtBb > 1e-4 ? ` ${fmt(amtBb, 2)} bb` : "";
      parts.push(`
        <div class="hist-row">
          <span class="hist-actor ${isHero ? "is-human" : ""}">${esc(actorName)}</span>
          <span class="hist-act" style="color:${actColor}">${esc(formatActionLabel(a.action))}${amtStr}</span>
        </div>
      `);
    });

    patchList(list, parts);
    list.scrollTop = list.scrollHeight;
  }

  // --------------------------------------------------------------------------
  // Seat Editor Modal & On-Demand 52-Card Picker Modal
  // --------------------------------------------------------------------------
  function openSeatEditorModal(seatIdx) {
    const s = state.custom.session;
    if (!s || !s.seats || !s.seats[seatIdx]) return;
    clearCustomSimTimer();
    const seat = s.seats[seatIdx];
    const isHeroSeat = Boolean(seat.is_hero);
    const sm = state.custom.seatModal;
    sm.open = true;
    sm.seatIdx = seatIdx;
    sm.cards =
      isHeroSeat && Array.isArray(seat.cards) && seat.cards[0] !== "??" ? [...seat.cards] : [];
    sm.cardsDirty = false;

    $("ct-sm-title").textContent = `Editor de Asiento #${seat.seat} (${seat.position})`;
    $("ct-sm-subtitle").textContent = `Mesa: ${s.name} · Stack actual ${fmt(seat.stack_bb, 2)} bb`;
    $("ct-sm-pid").value = seat.player_id || "";
    $("ct-sm-ctrl").value = seat.controller || "manual";
    $("ct-sm-stack").value = String(seat.stack_bb);
    $("ct-sm-apply-mode").value = s.finished ? "immediate" : "next_hand";
    $("ct-sm-add-bb").value = "50";
    $("ct-sm-sitout").checked = Boolean(seat.sitting_out);
    $("ct-sm-hero").checked = isHeroSeat;
    $("btn-ct-sm-remove").disabled = s.num_seats <= 2;
    $("btn-ct-sm-remove").textContent = s.finished ? "🚪 Eliminar Asiento" : "🚪 Salir al Cerrar Mano";

    $("ct-sm-cards-controls").classList.toggle("hidden", !isHeroSeat);
    $("ct-sm-cards-hidden-note").classList.toggle("hidden", isHeroSeat);
    if (isHeroSeat) {
      renderSeatModalCardsPreview(seat);
    }
    $("ct-seat-modal").classList.remove("hidden");
  }

  function renderSeatModalCardsPreview(seatObj) {
    const sm = state.custom.seatModal;
    const prev = $("ct-sm-cards-preview");
    if (sm.cards.length === 2) {
      prev.innerHTML = renderMiniCardsHtml(sm.cards);
    } else if (!sm.cardsDirty && seatObj && Array.isArray(seatObj.cards) && seatObj.cards[0] === "??") {
      prev.innerHTML = '<span class="muted" style="font-size:12px">Reparto automático</span>';
    } else {
      prev.innerHTML = '<span class="muted" style="font-size:12px">Sin cartas asignadas</span>';
    }
  }

  function closeSeatEditorModal() {
    state.custom.seatModal.open = false;
    $("ct-seat-modal").classList.add("hidden");
    scheduleCustomSimTick();
  }

  async function saveSeatEditorModal() {
    const s = state.custom.session;
    const sm = state.custom.seatModal;
    if (!s || sm.seatIdx === null) return;
    const origSeat = s.seats && s.seats[sm.seatIdx];
    const applyMode = $("ct-sm-apply-mode").value || "next_hand";

    const payload = {
      session_id: s.session_id,
      seat: sm.seatIdx,
      player_id: ($("ct-sm-pid").value || "").trim() || `Jugador_${sm.seatIdx + 1}`,
      controller: $("ct-sm-ctrl").value,
      stack_bb: Math.max(1, Number($("ct-sm-stack").value || 100)),
      sitting_out: Boolean($("ct-sm-sitout").checked),
      is_hero: Boolean($("ct-sm-hero").checked),
      apply_mode: applyMode,
    };
    if (origSeat && origSeat.is_hero && sm.cardsDirty) {
      payload.hole_cards = sm.cards;
    }
    closeSeatEditorModal();
    await customApiPost("/v1/custom-table/players/update", payload);
  }

  async function rebuySeatFromEditorModal() {
    const s = state.custom.session;
    const sm = state.custom.seatModal;
    if (!s || sm.seatIdx === null) return;
    const addBb = Number($("ct-sm-add-bb").value || 0);
    if (!Number.isFinite(addBb) || Math.abs(addBb) < 0.01) return;
    const applyMode = $("ct-sm-apply-mode").value || "next_hand";
    const seatIdx = sm.seatIdx;
    closeSeatEditorModal();
    await customApiPost("/v1/custom-table/players/rebuy", {
      session_id: s.session_id,
      seat: seatIdx,
      add_bb: addBb,
      apply_mode: applyMode,
    });
  }

  async function swapSeatFromEditorModal() {
    const s = state.custom.session;
    const sm = state.custom.seatModal;
    if (!s || sm.seatIdx === null) return;
    const newPid = ($("ct-sm-pid").value || "").trim() || `Nuevo_${sm.seatIdx + 1}`;
    const newCtrl = $("ct-sm-ctrl").value || "bot_tag";
    const newStack = Math.max(1, Number($("ct-sm-stack").value || 100));
    const applyMode = $("ct-sm-apply-mode").value || "next_hand";
    const seatIdx = sm.seatIdx;
    closeSeatEditorModal();
    await customApiPost("/v1/custom-table/players/swap", {
      session_id: s.session_id,
      seat: seatIdx,
      player_id: newPid,
      controller: newCtrl,
      stack_bb: newStack,
      apply_mode: applyMode,
    });
  }

  async function removeSeatFromEditorModal() {
    const s = state.custom.session;
    const sm = state.custom.seatModal;
    if (!s || sm.seatIdx === null || s.num_seats <= 2) return;
    const seatToRemove = sm.seatIdx;
    closeSeatEditorModal();
    await customApiPost("/v1/custom-table/players/remove", {
      session_id: s.session_id,
      seat: seatToRemove,
      redeal: false,
    });
  }

  function openLiveRulesBar() {
    const s = state.custom.session;
    if (!s) return;
    const bar = $("ct-live-rules-bar");
    const willOpen = bar.classList.contains("hidden");
    bar.classList.toggle("hidden", !willOpen);
    if (willOpen) {
      $("ct-lr-sb").value = String(s.small_blind ?? 0.5);
      $("ct-lr-bb").value = String(s.big_blind ?? 1.0);
      $("ct-lr-ante").value = String(s.ante ?? 0.0);
      $("ct-lr-rake-pct").value = String(Number(((s.rake_pct ?? 0.05) * 100).toFixed(2)));
      $("ct-lr-rake-cap").value = String(s.rake_cap_bb ?? 3.0);
      $("ct-lr-straddle").checked = Boolean(s.straddle);
      $("ct-lr-mode").value = s.finished ? "immediate" : "next_hand";
    }
  }

  async function submitLiveRulesPatch() {
    const s = state.custom.session;
    if (!s) return;
    const applyMode = $("ct-lr-mode").value || "next_hand";
    const res = await customApiPost("/v1/custom-table/live-patch", {
      session_id: s.session_id,
      apply_mode: applyMode,
      rules: {
        small_blind: Math.max(0, Number($("ct-lr-sb").value || 0.5)),
        big_blind: Math.max(0.01, Number($("ct-lr-bb").value || 1.0)),
        ante: Math.max(0, Number($("ct-lr-ante").value || 0)),
        rake_pct: Math.max(0, Math.min(25, Number($("ct-lr-rake-pct").value || 0))) / 100.0,
        rake_cap_bb: Math.max(0, Number($("ct-lr-rake-cap").value || 0)),
        straddle: Boolean($("ct-lr-straddle").checked),
      },
    });
    if (res) {
      $("ct-live-rules-bar").classList.add("hidden");
    }
  }

  function openCardPickerModal({ title, subtitle, allowedCounts, maxCards, disabledCards, initialSelected, onConfirm }) {
    clearCustomSimTimer();
    const pm = state.custom.pickerModal;
    pm.open = true;
    pm.title = title;
    pm.subtitle = subtitle || "Selecciona cartas únicas; las ocupadas aparecen bloqueadas.";
    pm.allowedCounts = Array.isArray(allowedCounts) ? allowedCounts : [maxCards];
    pm.maxCards = maxCards;
    pm.disabledCards = new Set(disabledCards || []);
    pm.selected = (initialSelected || []).filter((c) => !pm.disabledCards.has(c));
    pm.onConfirm = onConfirm;

    $("ct-pm-title").textContent = pm.title;
    $("ct-pm-subtitle").textContent = pm.subtitle;
    renderCardPickerModalBody();
    $("ct-picker-modal").classList.remove("hidden");
  }

  function renderCardPickerModalBody() {
    const pm = state.custom.pickerModal;
    const selSet = new Set(pm.selected);
    $("ct-modal-deck-grid").innerHTML = renderDeckGridHtml(pm.disabledCards, selSet);
    $("ct-pm-preview").innerHTML = pm.selected.length
      ? `${renderMiniCardsHtml(pm.selected)} <span class="pill pill-emerald mono">${pm.selected.length}/${pm.maxCards}</span>`
      : `<span class="muted mono">0/${pm.maxCards} seleccionadas</span>`;
    const isValid = pm.allowedCounts.includes(pm.selected.length);
    const confirmBtn = $("btn-ct-pm-confirm");
    confirmBtn.disabled = !isValid;
    confirmBtn.textContent = `Confirmar (${pm.selected.length})`;
  }

  function closeCardPickerModal() {
    state.custom.pickerModal.open = false;
    state.custom.pickerModal.onConfirm = null;
    $("ct-picker-modal").classList.add("hidden");
    scheduleCustomSimTick();
  }

  function openQuickCardsForLiveSeat(seatIdx) {
    const s = state.custom.session;
    if (!s || !s.seats || !s.seats[seatIdx]) return;
    const seat = s.seats[seatIdx];
    // Strict real-game fog-of-war: only Hero can assign hole cards during play!
    if (!seat.is_hero) return;
    const ownCards = Array.isArray(seat.cards) && seat.cards[0] !== "??" ? seat.cards : [];
    const disabled = new Set(s.used_cards || []);
    ownCards.forEach((c) => disabled.delete(c));

    openCardPickerModal({
      title: `Asignar Tus Cartas (Hero) — ${seat.player_id} (${seat.position})`,
      subtitle: "Elegí exactamente 2 cartas (o 0 para limpiar).",
      allowedCounts: [0, 2],
      maxCards: 2,
      disabledCards: disabled,
      initialSelected: ownCards,
      onConfirm: async (cards) => {
        await customApiPost("/v1/custom-table/players/update", {
          session_id: s.session_id,
          seat: seatIdx,
          hole_cards: cards,
        });
      },
    });
  }

  async function submitInlineAddPlayer() {
    const s = state.custom.session;
    if (!s || s.num_seats >= 9) return;
    const pid = ($("ct-add-pid").value || "").trim() || `Jugador_${s.num_seats + 1}`;
    const ctrl = $("ct-add-ctrl").value || "manual";
    const stackBb = Math.max(1, Number($("ct-add-stack").value || 100));
    const redeal = Boolean($("ct-add-redeal").checked);

    const payload = {
      session_id: s.session_id,
      player_id: pid,
      controller: ctrl,
      stack_bb: stackBb,
      redeal,
    };

    const res = await customApiPost("/v1/custom-table/players/add", payload);
    if (res) {
      $("ct-add-pid").value = "";
      $("ct-add-player-bar").classList.add("hidden");
    }
  }

  // --------------------------------------------------------------------------
  // App update from GitHub Releases (only on explicit clicks: no startup check, no timers)
  // --------------------------------------------------------------------------
  const appUpdate = { info: null, installing: false, seq: 0 };

  function updateStatusHtml(cls, text) {
    return `<span class="status-pill update-status ${cls}"><span class="status-dot"></span><span>${esc(text)}</span></span>`;
  }

  function renderUpdateInfo(info) {
    const latest = info.latest_version ? `v${info.latest_version}` : info.no_releases_yet ? "Sin publicar" : "—";
    let html = `
      <div class="update-versions">
        <div><span class="field-label">Instalada</span><span class="mono">v${esc(info.current_version)}</span></div>
        <div><span class="field-label">Última en GitHub</span><span class="mono">${esc(latest)}</span></div>
      </div>`;
    if (info.check_failed) {
      html += updateStatusHtml("status-warn", info.offline ? "No se pudo consultar GitHub. Revisá la conexión y probá de nuevo." : "No se pudo completar la consulta");
      if (info.error_detail) html += `<div class="muted">${esc(info.error_detail)}</div>`;
    } else if (!info.update_available) {
      html += updateStatusHtml("status-ok", "Ya tenés la última versión instalada");
      if (info.no_releases_yet) html += '<div class="muted">Todavía no hay ninguna release publicada en GitHub.</div>';
    } else {
      const size = Number(info.asset_size) > 0 ? ` · ${(info.asset_size / 1048576).toFixed(1)} MB` : "";
      const date = String(info.published_at || "").slice(0, 10).split("-").reverse().join("/");
      html += `
        <div>
          <strong>${esc(info.release_name || latest)}</strong>
          <div class="muted">${esc(date)}${size}</div>
        </div>
        <pre class="update-notes" tabindex="0" aria-label="Notas de la versión">${esc(info.release_notes || "Esta versión no tiene notas.")}</pre>`;
      if (!info.download_url) {
        html += updateStatusHtml("status-warn", "Esta release no incluye el instalador de Windows. Revisala en GitHub.");
      }
    }
    html += '<div id="update-progress"></div>';
    $("update-body").innerHTML = html;
    const btn = $("btn-update-install");
    btn.textContent = `⬇ Descargar e instalar ${latest}`;
    btn.classList.toggle("hidden", !(info.update_available && info.download_url));
  }

  function closeUpdateModal() {
    $("update-modal").classList.add("hidden");
    $("btn-check-update").focus();
  }

  async function openUpdateModal() {
    $("update-modal").classList.remove("hidden");
    $("update-dialog").focus();
    if (appUpdate.installing) return; // reopened mid-download: keep showing its progress
    const seq = ++appUpdate.seq;
    appUpdate.info = null;
    $("btn-update-install").classList.add("hidden");
    $("update-body").innerHTML = '<div class="muted">Consultando GitHub Releases…</div>';
    let info;
    try {
      info = await apiFetch("/v1/app/update-check");
    } catch (err) {
      clearError(); // shown inside the modal instead of the global banner
      info = { current_version: "—", check_failed: true, error_detail: err.message };
    }
    if (seq !== appUpdate.seq) return;
    appUpdate.info = info;
    renderUpdateInfo(info);
  }

  async function installUpdate() {
    const info = appUpdate.info;
    if (appUpdate.installing || !info?.download_url) return;
    appUpdate.installing = true;
    const btn = $("btn-update-install");
    btn.disabled = true;
    btn.innerHTML = '<span class="btn-spinner"></span> Descargando…';
    $("update-progress").innerHTML = '<div class="muted">Descargando el instalador. Puede tardar unos minutos según tu conexión.</div>';
    try {
      const res = await apiFetch("/v1/app/update-install", {
        method: "POST",
        body: { download_url: info.download_url, version: info.latest_version, silent: false },
      });
      btn.classList.add("hidden");
      $("update-progress").innerHTML = `
        ${updateStatusHtml("status-ok", "Se abrió el instalador")}
        <p>Seguí los pasos del instalador. Si te pide cerrar Poketext, aceptá: al terminar vas a tener la v${esc(info.latest_version)}.</p>
        <div class="muted">Si no lo ves, abrilo a mano: <span class="mono">${esc(res.installer_path)}</span></div>`;
    } catch (err) {
      clearError();
      $("update-progress").innerHTML = `${updateStatusHtml("status-warn", "No se pudo actualizar")}<div class="muted">${esc(err.message)}</div>`;
      btn.textContent = "Reintentar descarga";
    } finally {
      btn.disabled = false;
      appUpdate.installing = false;
    }
  }

  // --------------------------------------------------------------------------
  // Event Binding & Bootstrapping
  // --------------------------------------------------------------------------
  function bindEvents() {
    // Global error dismiss & status refresh
    $("global-error-close").addEventListener("click", clearError);
    $("btn-refresh-status").addEventListener("click", refreshServerStatus);

    // App update (manual only)
    $("btn-check-update").addEventListener("click", openUpdateModal);
    $("btn-update-install").addEventListener("click", installUpdate);
    $("btn-update-close").addEventListener("click", closeUpdateModal);
    $("update-modal").addEventListener("click", (e) => {
      if (e.target === $("update-modal")) closeUpdateModal();
    });

    // Tab navigation
    document.querySelectorAll(".tab-btn").forEach((btn) => {
      btn.addEventListener("click", () => switchTab(btn.dataset.tab));
    });

    // TAB 1: Mesa Privada
    $("btn-new-hand").addEventListener("click", () => startNewHand(false));
    $("btn-reset-session").addEventListener("click", () => startNewHand(true));
    $("btn-next-hand").addEventListener("click", () => startNewHand(false));
    $("btn-jump-custom").addEventListener("click", () => switchTab("custom"));
    $("tbl-advisor-toggle").addEventListener("change", () => {
      if (state.table.session) {
        state.table.session.advisor_enabled = Boolean($("tbl-advisor-toggle").checked);
        renderTableAdvisor(state.table.session);
      }
    });

    $("act-fold").addEventListener("click", () => sendTableAction("fold", 0));
    $("act-check-call").addEventListener("click", () => {
      const btn = $("act-check-call");
      const act = btn.dataset.action;
      if (act) sendTableAction(act, Number(btn.dataset.amount || 0));
    });
    $("act-bet-raise").addEventListener("click", () => {
      const agg = state.table.betAction;
      if (!agg) return;
      const minA = Number(agg.min_amount);
      const maxA = Number(agg.max_amount);
      const rawVal = Number($("tbl-bet-input").value);
      const amt = Number.isFinite(rawVal) ? Math.min(maxA, Math.max(minA, rawVal)) : minA;
      $("tbl-bet-input").value = fmt(amt, 2);
      $("tbl-bet-slider").value = String(amt);
      sendTableAction(agg.action, amt);
    });

    $("tbl-bet-slider").addEventListener("input", (e) => {
      $("tbl-bet-input").value = fmt(e.target.value, 2);
      syncBetRaiseButtonLabel();
    });
    $("tbl-bet-input").addEventListener("input", (e) => {
      const val = Number(e.target.value);
      if (Number.isFinite(val)) {
        $("tbl-bet-slider").value = String(val);
        syncBetRaiseButtonLabel();
      }
    });

    document.querySelectorAll("#tbl-sizing-controls .preset-chip").forEach((chip) => {
      chip.addEventListener("click", () => {
        const s = state.table.session;
        const agg = state.table.betAction;
        if (!s || !agg) return;
        const frac = chip.dataset.potFrac === "allin" ? "allin" : Number(chip.dataset.potFrac);
        const target = computePotTarget(s, frac, Number(agg.min_amount), Number(agg.max_amount));
        $("tbl-bet-slider").value = String(target);
        $("tbl-bet-input").value = fmt(target, 2);
        syncBetRaiseButtonLabel();
      });
    });

    // Keyboard shortcuts for Tab 1 & Tab Custom + ESC modal dismiss
    document.addEventListener("keydown", (e) => {
      if (!$("update-modal").classList.contains("hidden")) {
        if (e.key === "Escape") closeUpdateModal();
        return; // no table shortcuts behind the modal
      }
      if (e.key === "Escape") {
        if (state.custom.pickerModal.open) {
          closeCardPickerModal();
          return;
        }
        if (state.custom.seatModal.open) {
          closeSeatEditorModal();
          return;
        }
      }
      const tag = ((e.target && e.target.tagName) || "").toLowerCase();
      if (tag === "input" || tag === "textarea" || tag === "select") return;
      const key = e.key.toLowerCase();

      if (state.activeTab === "table") {
        if (key === "f" && !$("act-fold").disabled) {
          e.preventDefault();
          $("act-fold").click();
        } else if (key === "c" && !$("act-check-call").disabled) {
          e.preventDefault();
          $("act-check-call").click();
        } else if (e.key === "Enter" && !$("act-bet-raise").disabled) {
          e.preventDefault();
          $("act-bet-raise").click();
        } else if (key === "n" && state.table.session && state.table.session.finished) {
          e.preventDefault();
          startNewHand(false);
        }
      } else if (state.activeTab === "custom" && !state.custom.seatModal.open && !state.custom.pickerModal.open) {
        if (key === "f" && !$("ct-act-fold").disabled) {
          e.preventDefault();
          $("ct-act-fold").click();
        } else if (key === "c" && !$("ct-act-check-call").disabled) {
          e.preventDefault();
          $("ct-act-check-call").click();
        } else if (e.key === "Enter" && !$("ct-act-bet-raise").disabled) {
          e.preventDefault();
          $("ct-act-bet-raise").click();
        } else if (key === "z" && !$("btn-ct-undo").disabled) {
          e.preventDefault();
          $("btn-ct-undo").click();
        } else if (key === "n" && state.custom.session && state.custom.session.finished) {
          e.preventDefault();
          nextCustomHand();
        }
      }
    });

    // TAB CUSTOM: Presets, Builder, Live Players, 52-Card Picker & Action Dock
    document.querySelectorAll(".ct-preset-btn").forEach((btn) => {
      btn.addEventListener("click", () => launchCustomPreset(btn.dataset.ctPreset));
    });
    document.querySelectorAll(".ct-load-tpl-btn").forEach((btn) => {
      btn.addEventListener("click", () => populateBuilderFromPreset(btn.dataset.ctTpl));
    });

    $("btn-ct-toggle-builder").addEventListener("click", () => {
      setCustomBuilderOpen(!state.custom.builderOpen);
    });
    bindCustomImportUi();
    $("btn-cts-compare").addEventListener("click", compareStudyDecision);
    bindStudyTab();
    $("btn-ctb-close").addEventListener("click", () => setCustomBuilderOpen(false));
    $("btn-ctb-cancel").addEventListener("click", () => setCustomBuilderOpen(false));
    $("btn-ctb-create").addEventListener("click", createCustomTableFromBuilder);
    $("btn-ct-next-hand").addEventListener("click", nextCustomHand);
    $("btn-ct-banner-next").addEventListener("click", nextCustomHand);

    $("ct-live-advisor-toggle").addEventListener("change", () => {
      const s = state.custom.session;
      if (s) {
        updateCustomOptions({ advisor_enabled: Boolean($("ct-live-advisor-toggle").checked) });
      }
    });

    // Live Continuous Simulator Control Strip bindings
    $("btn-ct-sim-toggle").addEventListener("click", async () => {
      const s = state.custom.session;
      if (!s) return;
      if (state.custom.sim.running) {
        state.custom.sim.running = false;
        clearCustomSimTimer();
        renderCustomSimBar(s);
        configureCustomActionDock(s);
      } else {
        state.custom.sim.running = true;
        if (!s.step_mode) {
          await updateCustomOptions({ step_mode: true });
        } else {
          renderCustomSimBar(s);
          configureCustomActionDock(s);
          scheduleCustomSimTick(120);
        }
      }
    });

    $("btn-ct-sim-step").addEventListener("click", () => {
      clearCustomSimTimer();
      runCustomSimStep({ fromTicker: false });
    });

    $("ct-sim-speed").addEventListener("change", (e) => {
      const ms = Number(e.target.value || 750);
      state.custom.sim.speedMs = Number.isFinite(ms) ? Math.max(150, ms) : 750;
      if (state.custom.sim.running) {
        scheduleCustomSimTick();
      }
    });

    $("ct-sim-autonext").addEventListener("change", (e) => {
      state.custom.sim.autoNext = Boolean(e.target.checked);
      if (
        state.custom.sim.running &&
        state.custom.sim.autoNext &&
        state.custom.session &&
        state.custom.session.finished
      ) {
        scheduleCustomSimTick(400);
      }
    });

    $("ct-sim-hero-auto").addEventListener("change", async (e) => {
      const s = state.custom.session;
      if (!s) return;
      const enabled = Boolean(e.target.checked);
      if (enabled) {
        state.custom.sim.running = true;
        await updateCustomOptions({ hero_autopilot: true, step_mode: true });
      } else {
        await updateCustomOptions({ hero_autopilot: false });
      }
    });

    $("ct-sim-eco").addEventListener("change", async (e) => {
      const s = state.custom.session;
      if (!s) return;
      await updateCustomOptions({ dynamic_ecosystem: Boolean(e.target.checked) });
    });

    $("btn-ct-sessions-refresh").addEventListener("click", refreshCustomSessionsList);
    $("ct-session-select").addEventListener("change", (e) => {
      const sid = e.target.value;
      if (sid && (!state.custom.session || state.custom.session.session_id !== sid)) {
        attachCustomSession(sid);
      }
    });
    $("ct-sim-sync").addEventListener("change", (e) => {
      state.custom.sync.enabled = Boolean(e.target.checked);
      if (state.custom.sync.enabled) {
        startCustomSyncPolling();
        pollCustomSessionOnce();
      } else {
        stopCustomSyncPolling();
      }
      renderCustomSimBar(state.custom.session);
    });

    // Inline Live Rules Bar bindings
    $("btn-ct-toggle-rules").addEventListener("click", openLiveRulesBar);
    $("btn-ct-lr-cancel").addEventListener("click", () => {
      $("ct-live-rules-bar").classList.add("hidden");
    });
    $("btn-ct-lr-apply").addEventListener("click", submitLiveRulesPatch);

    $("ctb-btn-seat").addEventListener("change", (e) => {
      state.custom.builderBtnSeat = Number(e.target.value || 0);
      renderBuilderRoster();
    });
    $("ctb-hero-seat").addEventListener("change", (e) => {
      const heroIdx = Number(e.target.value || 0);
      state.custom.builderHeroSeat = heroIdx;
      state.custom.builderSeats.forEach((bs, bi) => {
        if (bi !== heroIdx) bs.hole_cards = "";
      });
      renderBuilderRoster();
    });
    $("ctb-init-board").addEventListener("input", updateBuilderBoardPreview);
    $("btn-ctb-clear-board").addEventListener("click", () => {
      $("ctb-init-board").value = "";
      updateBuilderBoardPreview();
    });
    $("btn-ctb-pick-board").addEventListener("click", () => {
      openCardPickerModal({
        title: "Board Inicial Opcional (0, 3, 4 o 5 cartas)",
        subtitle: "Elige 3 (Flop), 4 (Turn), 5 (River) o 0 cartas para empezar en Preflop.",
        allowedCounts: [0, 3, 4, 5],
        maxCards: 5,
        disabledCards: collectBuilderUsedCards("board"),
        initialSelected: parseCardCodes($("ctb-init-board").value),
        onConfirm: (cards) => {
          $("ctb-init-board").value = cards.join("");
          updateBuilderBoardPreview();
        },
      });
    });

    $("btn-ctb-add-seat").addEventListener("click", () => {
      if (state.custom.builderSeats.length >= 9) return;
      const idx = state.custom.builderSeats.length;
      state.custom.builderSeats.push({
        player_id: `Jugador_${idx + 1}`,
        controller: $("ctb-deck-mode").value === "manual" ? "manual" : "bot_tag",
        stack_bb: 100,
        hole_cards: "",
      });
      renderBuilderRoster();
    });

    $("ctb-roster-body").addEventListener("input", (e) => {
      const tr = e.target.closest("tr[data-row-idx]");
      if (!tr) return;
      const idx = Number(tr.dataset.rowIdx);
      const seat = state.custom.builderSeats[idx];
      if (!seat) return;
      if (e.target.classList.contains("ctb-pid-in")) {
        seat.player_id = e.target.value;
        // Update BTN / Hero select option text live without rebuilding table focus
        const btnOpt = $("ctb-btn-seat").options[idx];
        const heroOpt = $("ctb-hero-seat").options[idx];
        const lbl = `#${idx} — ${seat.player_id || `Jugador_${idx + 1}`}`;
        if (btnOpt) btnOpt.textContent = lbl;
        if (heroOpt) heroOpt.textContent = lbl;
      } else if (e.target.classList.contains("ctb-stack-in")) {
        seat.stack_bb = Number(e.target.value || 100);
      } else if (e.target.classList.contains("ctb-cards-in")) {
        seat.hole_cards = e.target.value;
      } else if (e.target.classList.contains("ctb-bet-in")) {
        seat.street_bet_bb = Math.max(0, Number(e.target.value || 0));
      }
    });

    $("ctb-roster-body").addEventListener("change", (e) => {
      const tr = e.target.closest("tr[data-row-idx]");
      if (!tr) return;
      const idx = Number(tr.dataset.rowIdx);
      const seat = state.custom.builderSeats[idx];
      if (!seat) return;
      if (e.target.classList.contains("ctb-ctrl-in")) {
        seat.controller = e.target.value;
      } else if (e.target.classList.contains("ctb-status-in")) {
        seat.status = e.target.value;
      } else if (e.target.classList.contains("ctb-hero-radio")) {
        state.custom.builderHeroSeat = idx;
        $("ctb-hero-seat").value = String(idx);
        state.custom.builderSeats.forEach((bs, bi) => {
          if (bi !== idx) bs.hole_cards = "";
        });
        renderBuilderRoster();
      }
    });

    $("ctb-roster-body").addEventListener("click", (e) => {
      const rmBtn = e.target.closest("[data-remove-builder-seat]");
      if (rmBtn && !rmBtn.disabled) {
        const idx = Number(rmBtn.dataset.removeBuilderSeat);
        if (state.custom.builderSeats.length <= 2) return;
        state.custom.builderSeats.splice(idx, 1);
        if (state.custom.builderBtnSeat >= state.custom.builderSeats.length) state.custom.builderBtnSeat = 0;
        if (state.custom.builderHeroSeat === idx) state.custom.builderHeroSeat = 0;
        else if (state.custom.builderHeroSeat > idx) state.custom.builderHeroSeat -= 1;
        state.custom.builderSeats.forEach((bs, bi) => {
          if (bi !== state.custom.builderHeroSeat) bs.hole_cards = "";
        });
        renderBuilderRoster();
        return;
      }
      const pickBtn = e.target.closest("[data-pick-builder-seat]");
      if (pickBtn) {
        const idx = Number(pickBtn.dataset.pickBuilderSeat);
        if (idx !== state.custom.builderHeroSeat) return;
        const seat = state.custom.builderSeats[idx];
        if (!seat) return;
        openCardPickerModal({
          title: `Tus Cartas (Hero) — Asiento #${idx} (${seat.player_id || `Jugador_${idx + 1}`})`,
          subtitle: "Elige 2 cartas exactas o 0 para reparto automático.",
          allowedCounts: [0, 2],
          maxCards: 2,
          disabledCards: collectBuilderUsedCards(idx),
          initialSelected: parseCardCodes(seat.hole_cards),
          onConfirm: (cards) => {
            seat.hole_cards = cards.join("");
            renderBuilderRoster();
          },
        });
      }
    });

    // Inline "+ Agregar Jugador a la Mesa" controls
    $("btn-ct-toggle-add-player").addEventListener("click", () => {
      const bar = $("ct-add-player-bar");
      bar.classList.toggle("hidden");
      if (!bar.classList.contains("hidden")) {
        const s = state.custom.session;
        if (s && !$("ct-add-pid").value.trim()) {
          $("ct-add-pid").placeholder = `Jugador_${s.num_seats + 1}`;
        }
        $("ct-add-pid").focus();
      }
    });
    $("btn-ct-add-cancel").addEventListener("click", () => {
      $("ct-add-player-bar").classList.add("hidden");
    });
    $("btn-ct-add-submit").addEventListener("click", submitInlineAddPlayer);

    // Oval Table seat click (Edit seat or quick "+ Cartas")
    $("ct-seats-layer").addEventListener("click", (e) => {
      const quickCardsBtn = e.target.closest("[data-quick-cards-seat]");
      if (quickCardsBtn) {
        e.stopPropagation();
        openQuickCardsForLiveSeat(Number(quickCardsBtn.dataset.quickCardsSeat));
        return;
      }
      const seatCard = e.target.closest(".ct-seat-card[data-seat-idx]");
      if (seatCard) {
        openSeatEditorModal(Number(seatCard.dataset.seatIdx));
      }
    });

    // Inline 52-card Picker (awaiting_cards & showdown)
    $("ct-inline-deck-grid").addEventListener("click", (e) => {
      const btn = e.target.closest(".ct-card-btn[data-card]");
      if (!btn || btn.disabled) return;
      handleInlineDeckCardClick(btn.dataset.card);
    });
    $("ct-sd-seats-row").addEventListener("click", (e) => {
      const chip = e.target.closest("[data-sd-target-seat]");
      if (!chip || !state.custom.session) return;
      state.custom.inlinePicker.sdActiveSeat = Number(chip.dataset.sdTargetSeat);
      renderCustomInlinePicker(state.custom.session);
    });
    $("ct-sd-winner-btns").addEventListener("click", (e) => {
      const btn = e.target.closest("[data-sd-winner-seat]");
      if (!btn) return;
      resolveManualShowdownWinner(Number(btn.dataset.sdWinnerSeat));
    });
    $("btn-ct-picker-clear").addEventListener("click", () => {
      const s = state.custom.session;
      if (!s) return;
      if (s.awaiting_cards === "showdown") {
        if (state.custom.inlinePicker.sdActiveSeat !== null) {
          state.custom.inlinePicker.sdSeatCards[state.custom.inlinePicker.sdActiveSeat] = [];
        }
      } else {
        state.custom.inlinePicker.selected = [];
      }
      renderCustomInlinePicker(s);
    });
    $("btn-ct-picker-autodeal").addEventListener("click", () => submitInlineCards(true));
    $("btn-ct-picker-confirm").addEventListener("click", () => submitInlineCards(false));

    // Custom Action Dock controls + Undo + Apply RTA
    $("btn-ct-undo").addEventListener("click", undoCustomAction);
    $("btn-ct-apply-rta").addEventListener("click", applyCustomRtaSuggestion);
    $("ct-act-fold").addEventListener("click", () => sendCustomAction("fold", 0));
    $("ct-act-check-call").addEventListener("click", () => {
      const btn = $("ct-act-check-call");
      const act = btn.dataset.action;
      if (act) sendCustomAction(act, Number(btn.dataset.amountChips || 0));
    });
    $("ct-act-bet-raise").addEventListener("click", () => {
      const s = state.custom.session;
      const agg = state.custom.betAction;
      if (!s || !agg) return;
      const bb = Math.max(0.01, Number(s.big_blind || 1));
      const minChips = Number(agg.min_amount);
      const maxChips = Number(agg.max_amount);
      const rawBb = Number($("ct-bet-input").value);
      const rawChips = Number.isFinite(rawBb) ? rawBb * bb : minChips;
      const clampedChips = Math.min(maxChips, Math.max(minChips, rawChips));
      const clampedBb = clampedChips / bb;
      $("ct-bet-input").value = fmt(clampedBb, 2);
      $("ct-bet-slider").value = String(clampedBb);
      const actionToSend = Math.abs(clampedChips - maxChips) < 1e-4 && agg.action === "all_in" ? "all_in" : agg.action;
      sendCustomAction(actionToSend, clampedChips);
    });

    $("ct-bet-slider").addEventListener("input", (e) => {
      $("ct-bet-input").value = fmt(e.target.value, 2);
      syncCustomBetButtonLabel();
    });
    $("ct-bet-input").addEventListener("input", (e) => {
      const val = Number(e.target.value);
      if (Number.isFinite(val)) {
        $("ct-bet-slider").value = String(val);
        syncCustomBetButtonLabel();
      }
    });
    document.querySelectorAll("#ct-sizing-controls .preset-chip").forEach((chip) => {
      chip.addEventListener("click", () => {
        const s = state.custom.session;
        const agg = state.custom.betAction;
        if (!s || !agg) return;
        const frac = chip.dataset.ctFrac === "allin" ? "allin" : Number(chip.dataset.ctFrac);
        const targetBb = computeCustomPotTargetBb(s, frac, Number(agg.min_amount), Number(agg.max_amount));
        $("ct-bet-slider").value = String(targetBb);
        $("ct-bet-input").value = fmt(targetBb, 2);
        syncCustomBetButtonLabel();
      });
    });

    // Rivals sidebar -> jump to player intelligence tab
    $("ct-rivals-list").addEventListener("click", (e) => {
      const btn = e.target.closest("[data-inspect-player]");
      if (!btn) return;
      state.players.selectedId = btn.dataset.inspectPlayer;
      switchTab("players");
    });

    // Seat Editor Modal bindings
    $("btn-ct-sm-close").addEventListener("click", closeSeatEditorModal);
    $("btn-ct-sm-cancel").addEventListener("click", closeSeatEditorModal);
    $("btn-ct-sm-save").addEventListener("click", saveSeatEditorModal);
    $("btn-ct-sm-rebuy").addEventListener("click", rebuySeatFromEditorModal);
    $("btn-ct-sm-swap").addEventListener("click", swapSeatFromEditorModal);
    $("btn-ct-sm-remove").addEventListener("click", removeSeatFromEditorModal);
    $("ct-seat-modal").addEventListener("click", (e) => {
      if (e.target === $("ct-seat-modal")) closeSeatEditorModal();
    });
    $("btn-ct-sm-clear-cards").addEventListener("click", () => {
      state.custom.seatModal.cards = [];
      state.custom.seatModal.cardsDirty = true;
      renderSeatModalCardsPreview(null);
    });
    $("btn-ct-sm-pick-cards").addEventListener("click", () => {
      const s = state.custom.session;
      const sm = state.custom.seatModal;
      if (!s || sm.seatIdx === null) return;
      const seat = s.seats[sm.seatIdx];
      if (!seat || !seat.is_hero) return;
      const ownCards = Array.isArray(seat.cards) && seat.cards[0] !== "??" ? seat.cards : [];
      const disabled = new Set(s.used_cards || []);
      ownCards.forEach((c) => disabled.delete(c));
      openCardPickerModal({
        title: `Tus Cartas (Hero) — ${seat.player_id} (${seat.position})`,
        subtitle: "Elige 2 cartas exactas o 0 para limpiar.",
        allowedCounts: [0, 2],
        maxCards: 2,
        disabledCards: disabled,
        initialSelected: sm.cards,
        onConfirm: (cards) => {
          sm.cards = cards;
          sm.cardsDirty = true;
          renderSeatModalCardsPreview(seat);
        },
      });
    });

    // On-Demand Card Picker Modal bindings
    $("btn-ct-pm-close").addEventListener("click", closeCardPickerModal);
    $("btn-ct-pm-cancel").addEventListener("click", closeCardPickerModal);
    $("ct-picker-modal").addEventListener("click", (e) => {
      if (e.target === $("ct-picker-modal")) closeCardPickerModal();
    });
    $("btn-ct-pm-clear").addEventListener("click", () => {
      state.custom.pickerModal.selected = [];
      renderCardPickerModalBody();
    });
    $("btn-ct-pm-confirm").addEventListener("click", () => {
      const pm = state.custom.pickerModal;
      if (!pm.allowedCounts.includes(pm.selected.length)) return;
      const cb = pm.onConfirm;
      const picked = [...pm.selected];
      closeCardPickerModal();
      if (typeof cb === "function") cb(picked);
    });
    $("ct-modal-deck-grid").addEventListener("click", (e) => {
      const btn = e.target.closest(".ct-card-btn[data-card]");
      if (!btn || btn.disabled) return;
      const code = btn.dataset.card;
      const pm = state.custom.pickerModal;
      const idx = pm.selected.indexOf(code);
      if (idx >= 0) {
        pm.selected.splice(idx, 1);
      } else if (pm.selected.length < pm.maxCards) {
        pm.selected.push(code);
      } else if (pm.maxCards === 1) {
        pm.selected = [code];
      }
      renderCardPickerModalBody();
    });

    // TAB 2: Solver & 13x13 Matrix
    document.querySelectorAll(".spot-preset-btn").forEach((btn) => {
      btn.addEventListener("click", () => applySpotPreset(btn.dataset.spot));
    });
    document.querySelectorAll(".bias-btn").forEach((btn) => {
      btn.addEventListener("click", () => applyBiasPreset(btn.dataset.bias));
    });
    $("slv-board").addEventListener("input", updateSolverBoardPreview);
    $("slv-rnr-p").addEventListener("input", updateRnrSliderBadge);
    $("btn-solve-spot").addEventListener("click", solveSpot);

    $("slv-matrix").addEventListener("mouseover", (e) => {
      if (state.solver.pinnedKey) return;
      const cellEl = e.target.closest(".mx-cell.in-range");
      if (!cellEl) return;
      const hand = cellEl.dataset.hand;
      if (hand === state.solver.hoveredKey) return;
      state.solver.hoveredKey = hand;
      const data = state.solver.cellMap.get(hand);
      if (data) renderCellInspector(data);
    });

    $("slv-matrix").addEventListener("click", (e) => {
      const cellEl = e.target.closest(".mx-cell.in-range");
      if (!cellEl) return;
      const hand = cellEl.dataset.hand;
      const wasPinned = state.solver.pinnedKey === hand;
      document.querySelectorAll(".mx-cell.pinned").forEach((el) => el.classList.remove("pinned"));
      if (wasPinned) {
        state.solver.pinnedKey = null;
        $("slv-unpin-btn").classList.add("hidden");
        $("slv-pin-hint").textContent = "Hover o clic para fijar celda";
      } else {
        state.solver.pinnedKey = hand;
        cellEl.classList.add("pinned");
        $("slv-unpin-btn").classList.remove("hidden");
        $("slv-pin-hint").textContent = `Fijada: ${hand}`;
        const data = state.solver.cellMap.get(hand);
        if (data) renderCellInspector(data);
      }
    });

    $("slv-unpin-btn").addEventListener("click", () => {
      state.solver.pinnedKey = null;
      document.querySelectorAll(".mx-cell.pinned").forEach((el) => el.classList.remove("pinned"));
      $("slv-unpin-btn").classList.add("hidden");
      $("slv-pin-hint").textContent = "Hover o clic para fijar celda";
    });

    // TAB 3: Players
    $("btn-refresh-players").addEventListener("click", loadPlayersAndPool);
    $("ply-search").addEventListener("input", renderPlayerRoster);
    $("ply-roster-body").addEventListener("click", (e) => {
      const row = e.target.closest("tr[data-player-id]");
      if (!row) return;
      loadPlayerDetail(row.dataset.playerId);
    });

    // TAB 4: Benchmark Arena
    $("btn-run-bench").addEventListener("click", runBenchmark);
    $("btn-refresh-bench").addEventListener("click", loadBenchmarkHistory);
    $("bnc-history-body").addEventListener("click", (e) => {
      const row = e.target.closest("tr[data-bench-id]");
      if (!row) return;
      const id = Number(row.dataset.benchId);
      const found = state.bench.history.find((r) => r.id === id);
      if (!found || !found.summary) return;
      state.bench.selectedRunId = id;
      renderBenchmarkHistoryTable();
      renderBenchmarkResults(found.summary, null, null);
    });
  }

  // --------------------------------------------------------------------------
  // TAB: CAPTURA -> RTA (SESIÓN MANUAL CONSECUTIVA, SIN WATCHERS NI TIMERS)
  // --------------------------------------------------------------------------
  const quickCapture = {
    active: false,
    sessionId: null,
    image: null,
    busy: false,
    outcomeBusy: false,
    history: [],
    currentHand: null,
    selectedHandNumber: null,
    lastSession: null,
  };

  function formatQcOutcomeMeta(oc) {
    if (!oc || !oc.outcome) {
      return { label: "En curso", pill: "pill-neutral", cls: "" };
    }
    const k = String(oc.outcome).toLowerCase();
    const net = Number(oc.net_bb || 0);
    const netStr = Math.abs(net) > 1e-6 ? ` ${fmtSigned(net, 1)} bb` : "";
    const sdTag = oc.went_to_showdown ? " · SD" : "";
    if (k === "won") return { label: `✓ Ganamos${netStr}${sdTag}`, pill: "pill-emerald", cls: "outcome-won" };
    if (k === "lost") return { label: `✕ Perdimos${netStr}${sdTag}`, pill: "pill-crimson", cls: "outcome-lost" };
    if (k === "folded") return { label: `↩ Foldeamos${netStr}`, pill: "pill-cyan", cls: "outcome-folded" };
    return { label: `= Empate${netStr}${sdTag}`, pill: "pill-neutral", cls: "outcome-split" };
  }

  function setQcStatus(msg, kind = "") {
    const el = $("qc-status-msg");
    if (!el) return;
    el.textContent = msg;
    el.className = kind === "error" ? "qc-status-msg error" : "qc-status-msg muted";
  }

  function syncQcRakePresetHighlight() {
    const pctVal = Number($("qc-rake-pct")?.value ?? 0);
    const capVal = Number($("qc-rake-cap")?.value ?? 0);
    document.querySelectorAll("#qc-rake-presets .qc-rake-chip").forEach((btn) => {
      const bp = Number(btn.dataset.qcRakePct);
      const bc = Number(btn.dataset.qcRakeCap);
      const match = Math.abs(pctVal - bp) < 1e-6 && Math.abs(capVal - bc) < 1e-6;
      btn.classList.toggle("active", match);
    });
  }

  function formatQcRakeSummary(rakePctFrac, rakeCapBb) {
    const pct = Number(rakePctFrac || 0) * 100;
    const cap = Number(rakeCapBb || 0);
    if (pct <= 1e-6) return "Sin rake (0%)";
    const pctStr = Number.isInteger(pct) ? String(pct) : pct.toFixed(1);
    const capStr = Number.isInteger(cap) ? String(cap) : cap.toFixed(1);
    return cap > 0 ? `Rake ${pctStr}% / ${capStr}bb` : `Rake ${pctStr}%`;
  }

  function updateQcControls() {
    const startBtn = $("btn-qc-start");
    const endBtn = $("btn-qc-end");
    const analyzeBtn = $("btn-qc-analyze");
    const clearBtn = $("btn-qc-clear-img");
    if (!startBtn) return;
    startBtn.classList.toggle("hidden", quickCapture.active);
    endBtn.classList.toggle("hidden", !quickCapture.active);
    analyzeBtn.disabled = !quickCapture.active || !quickCapture.image || quickCapture.busy;
    clearBtn.disabled = !quickCapture.image || quickCapture.busy;

    const lockStartFields = quickCapture.active || quickCapture.busy;
    const nameEl = $("qc-session-name");
    const pctEl = $("qc-rake-pct");
    const capEl = $("qc-rake-cap");
    if (nameEl) nameEl.disabled = lockStartFields;
    if (pctEl) pctEl.disabled = lockStartFields;
    if (capEl) capEl.disabled = lockStartFields;
    document.querySelectorAll("#qc-rake-presets .qc-rake-chip").forEach((btn) => {
      btn.disabled = lockStartFields;
    });
    const outcomeDisabled = !quickCapture.active || quickCapture.busy || quickCapture.outcomeBusy || !quickCapture.selectedHandNumber;
    document.querySelectorAll("#qc-outcome-box .qc-outcome-btn").forEach((btn) => {
      btn.disabled = outcomeDisabled;
    });
  }

  function renderQcSessionBadge(sess) {
    const badge = $("qc-session-badge");
    const text = $("qc-session-badge-text");
    const rakePill = $("qc-active-rake-pill");
    const resultsPill = $("qc-results-pill");
    if (!badge || !text) return;
    quickCapture.lastSession = sess && sess.active ? sess : null;
    if (sess && sess.active) {
      quickCapture.active = true;
      quickCapture.sessionId = sess.session_id;
      quickCapture.currentHand = sess.current_hand || null;
      if (!quickCapture.selectedHandNumber && sess.current_hand && sess.current_hand.hand_number) {
        quickCapture.selectedHandNumber = sess.current_hand.hand_number;
      }
      badge.className = "status-pill status-ok";
      const nPlayers = (sess.players || []).length;
      const fmtCode = sess.table_format || (sess.table && sess.table.table_format) || "";
      const fmtMeta = TABLE_FORMAT_META[String(fmtCode).toLowerCase()];
      const fmtTag = fmtMeta ? ` · ${fmtMeta.label}` : "";
      text.textContent = `${sess.name || "Sesión"}${fmtTag} · ${sess.captures_count || 0} capturas · ${sess.hands_count || 0} manos · ${nPlayers} jugadores`;
      if (resultsPill) {
        const rs = sess.results_summary || {};
        if (Number(rs.resolved_hands || 0) > 0) {
          const net = Number(rs.net_bb || 0);
          resultsPill.textContent = `G:${rs.won || 0} · F:${rs.folded || 0} · P:${rs.lost || 0} · ${fmtSigned(net, 1)} bb`;
          resultsPill.className = `pill mono ${net > 1e-6 ? "pill-emerald" : net < -1e-6 ? "pill-crimson" : "pill-neutral"}`;
          resultsPill.classList.remove("hidden");
        } else {
          resultsPill.classList.add("hidden");
        }
      }
      if (rakePill) {
        const rPct = sess.rake_pct != null ? sess.rake_pct : (sess.table && sess.table.rake_pct) || 0;
        const rCap = sess.rake_cap_bb != null ? sess.rake_cap_bb : (sess.table && sess.table.rake_cap_bb) || 0;
        rakePill.textContent = formatQcRakeSummary(rPct, rCap);
        rakePill.classList.remove("hidden");
      }
      if ($("qc-rake-pct") && sess.rake_pct != null) {
        $("qc-rake-pct").value = String(Number((Number(sess.rake_pct) * 100).toFixed(2)));
      }
      if ($("qc-rake-cap") && sess.rake_cap_bb != null) {
        $("qc-rake-cap").value = String(Number(Number(sess.rake_cap_bb).toFixed(2)));
      }
      syncQcRakePresetHighlight();
    } else {
      quickCapture.active = false;
      quickCapture.sessionId = null;
      quickCapture.currentHand = null;
      quickCapture.selectedHandNumber = null;
      badge.className = "status-pill status-neutral";
      text.textContent = "Sin sesión activa";
      if (rakePill) rakePill.classList.add("hidden");
      if (resultsPill) resultsPill.classList.add("hidden");
    }
    updateQcControls();
  }

  function renderQcOutcomePanel(sess, feedbackMsg = null, isError = false) {
    const box = $("qc-outcome-box");
    const titleEl = $("qc-outcome-title");
    const badgeEl = $("qc-outcome-badge");
    const netEl = $("qc-outcome-net");
    const sdEl = $("qc-outcome-showdown");
    const villainWrap = $("qc-outcome-villain-wrap");
    const villainSel = $("qc-outcome-villain");
    const fbEl = $("qc-outcome-feedback");
    if (!box) return;

    const handsCount = Number((sess && sess.hands_count) || 0);
    if (!sess || !sess.active || handsCount <= 0) {
      box.classList.add("hidden");
      return;
    }

    const cur = sess.current_hand || null;
    const handNum = quickCapture.selectedHandNumber && quickCapture.selectedHandNumber <= handsCount
      ? quickCapture.selectedHandNumber
      : (cur && cur.hand_number) || handsCount;
    quickCapture.selectedHandNumber = handNum;

    // Resolve outcome for selected hand (either current_hand or from history list).
    let handOutcome = null;
    let estPot = cur ? Number(cur.pot_bb || 0) : 0;
    let handVillain = cur ? cur.villain_id : "";
    let activeOpps = cur && Array.isArray(cur.active_opponents) ? cur.active_opponents : [];
    if (cur && cur.hand_number === handNum) {
      handOutcome = cur.outcome || null;
    } else {
      const match = (sess.history || []).find((e) => Number(e.hand_number) === handNum);
      if (match) {
        handOutcome = match.outcome || null;
        estPot = Number(match.pot_bb || 0);
        handVillain = match.villain_id || "";
      }
    }

    box.classList.remove("hidden");
    const meta = formatQcOutcomeMeta(handOutcome);
    box.className = `qc-outcome-box${handOutcome ? ` has-outcome ${meta.cls}` : ""}`;
    if (titleEl) {
      titleEl.textContent = handOutcome
        ? `Resultado registrado · Mano #${handNum}`
        : `¿Cómo terminó la mano #${handNum}?`;
    }
    if (badgeEl) {
      badgeEl.textContent = handOutcome ? meta.label : "Pendiente";
      badgeEl.className = `pill ${handOutcome ? meta.pill : "pill-neutral"} mono`;
    }
    if (netEl) {
      netEl.placeholder = estPot > 0 ? `Auto (~${fmt(estPot, 1)})` : "Auto";
    }
    if (sdEl && handOutcome) {
      sdEl.checked = Boolean(handOutcome.went_to_showdown);
    }
    if (villainWrap && villainSel) {
      const oppList = activeOpps.length > 1
        ? activeOpps
        : (sess.players || [])
            .map((p) => p.player_id)
            .filter((pid) => pid && pid !== (cur && cur.hero_id));
      const uniqueOpps = [...new Set(oppList.filter(Boolean))];
      if (uniqueOpps.length > 1) {
        const chosen = (handOutcome && handOutcome.villain_id) || handVillain || uniqueOpps[0];
        villainSel.innerHTML = uniqueOpps
          .map((pid) => `<option value="${esc(pid)}"${pid === chosen ? " selected" : ""}>${esc(pid)}</option>`)
          .join("");
        villainWrap.classList.remove("hidden");
      } else {
        villainWrap.classList.add("hidden");
      }
    }

    const activeKey = handOutcome ? String(handOutcome.outcome).toLowerCase() : "";
    document.querySelectorAll("#qc-outcome-box .qc-outcome-btn").forEach((btn) => {
      btn.classList.toggle("is-selected", btn.dataset.qcOutcome === activeKey);
    });

    if (fbEl) {
      if (feedbackMsg) {
        fbEl.textContent = feedbackMsg;
        fbEl.className = `qc-outcome-feedback ${isError ? "error" : "muted"}`;
        fbEl.classList.remove("hidden");
      } else if (!handOutcome) {
        fbEl.classList.add("hidden");
      }
    }
    updateQcControls();
  }

  async function submitQcOutcome(outcomeKind) {
    if (!quickCapture.active || !quickCapture.sessionId || quickCapture.outcomeBusy) return;
    const handNum = quickCapture.selectedHandNumber || (quickCapture.currentHand && quickCapture.currentHand.hand_number);
    if (!handNum) return;

    quickCapture.outcomeBusy = true;
    updateQcControls();
    try {
      const payload = {
        session_id: quickCapture.sessionId,
        hand_number: handNum,
        outcome: outcomeKind,
      };
      const rawNet = ($("qc-outcome-net")?.value || "").trim();
      if (rawNet !== "") {
        const parsedNet = Number(rawNet);
        if (!Number.isFinite(parsedNet)) {
          throw new Error("El monto neto en BB debe ser un número válido.");
        }
        payload.net_bb = parsedNet;
      }
      const sdEl = $("qc-outcome-showdown");
      if (outcomeKind === "folded") {
        payload.went_to_showdown = false;
      } else if (outcomeKind === "won") {
        payload.went_to_showdown = Boolean(sdEl && sdEl.checked);
      } else if (outcomeKind === "lost") {
        payload.went_to_showdown = sdEl ? (sdEl.dataset.touched === "1" ? sdEl.checked : true) : true;
      } else if (outcomeKind === "split") {
        payload.went_to_showdown = true;
      }
      const villainWrap = $("qc-outcome-villain-wrap");
      const villainSel = $("qc-outcome-villain");
      if (villainWrap && !villainWrap.classList.contains("hidden") && villainSel && villainSel.value) {
        payload.villain_id = villainSel.value;
      }

      const res = await apiFetch("/v1/quick-session/outcome", {
        method: "POST",
        body: payload,
      });
      if ($("qc-outcome-net")) $("qc-outcome-net").value = "";
      if (sdEl) delete sdEl.dataset.touched;

      const sess = res.session || {};
      renderQcSessionBadge(sess);
      renderQcPlayers(sess.players || []);
      renderQcHistory(sess.history || []);
      if (res.active_villain) {
        renderQcActiveVillain(res.active_villain, null, sess);
      }

      const oc = res.outcome || {};
      const meta = formatQcOutcomeMeta(oc);
      const vName = oc.villain_id || (res.active_villain && res.active_villain.player_id) || "el rival";
      const detail = outcomeKind === "folded"
        ? `Mano #${res.hand_number} cerrada (${meta.label}). Se registró el fold y la próxima captura iniciará una mano nueva.`
        : `Mano #${res.hand_number} cerrada (${meta.label}). Perfil de ${vName} actualizado (WTSD, balance y detección de tilt).`;
      renderQcOutcomePanel(sess, detail, false);
      setQcStatus(detail);
    } catch (err) {
      renderQcOutcomePanel(quickCapture.lastSession, err.message || String(err), true);
      setQcStatus(err.message || String(err), "error");
    } finally {
      quickCapture.outcomeBusy = false;
      updateQcControls();
    }
  }

  function renderQcHistory(entries) {
    const card = $("qc-history-card");
    const body = $("qc-history-body");
    const countEl = $("qc-history-count");
    quickCapture.history = Array.isArray(entries) ? entries.slice(0, 10) : [];
    if (!card || !body) return;
    if (!quickCapture.history.length) {
      card.classList.add("hidden");
      body.innerHTML = "";
      if (countEl) countEl.textContent = "0 capturas";
      return;
    }
    card.classList.remove("hidden");
    if (countEl) {
      const n = quickCapture.history.length;
      countEl.textContent = `${n} ${n === 1 ? "captura" : "capturas"}`;
    }
    body.innerHTML = quickCapture.history
      .map((entry) => {
        const handTag = entry.continued_same_hand
          ? `#${entry.hand_number} <span class="muted" title="Continuación de la misma mano">↳</span>`
          : `#${entry.hand_number}`;
        const heroHtml = renderMiniCardsHtml(entry.hero_cards || []);
        const boardHtml = Array.isArray(entry.board) && entry.board.length
          ? renderMiniCardsHtml(entry.board)
          : '<span class="muted">Preflop</span>';
        const recKey = String(entry.recommended_action || "check").toLowerCase();
        const amt = Number(entry.recommended_amount_bb || 0);
        const recEs = formatSpanishActionLabel(recKey);
        const recLabel = (recKey === "bet" || recKey === "raise" || recKey === "all_in" || recKey === "call") && amt > 0
          ? `${recEs} ${fmt(amt, 1)}bb`
          : recEs;
        const actColor = getActionColor(recKey);
        const ocMeta = formatQcOutcomeMeta(entry.outcome);
        const isSel = Number(entry.hand_number) === Number(quickCapture.selectedHandNumber);
        return `
          <tr data-qc-hand="${entry.hand_number}" class="${isSel ? "is-selected-hand" : ""}" title="Clic para seleccionar la mano #${entry.hand_number} y cargar o editar su resultado">
            <td class="mono">${handTag}</td>
            <td class="mono">${esc(formatStreetEs(entry.street))}</td>
            <td>${heroHtml}</td>
            <td>${boardHtml}</td>
            <td>
              <span class="pill pill-compact mono" style="border-color:${actColor};color:${actColor};background:rgba(15,23,42,0.75)">${esc(recLabel)}</span>
            </td>
            <td>
              <span class="pill ${ocMeta.pill} pill-compact mono">${esc(ocMeta.label)}</span>
            </td>
          </tr>
        `;
      })
      .join("");
    body.querySelectorAll("tr[data-qc-hand]").forEach((tr) => {
      tr.addEventListener("click", () => {
        const hn = Number(tr.dataset.qcHand);
        if (!Number.isFinite(hn) || hn < 1) return;
        quickCapture.selectedHandNumber = hn;
        renderQcHistory(quickCapture.history);
        renderQcOutcomePanel(quickCapture.lastSession);
      });
    });
  }

  function renderQcPlayers(players) {
    const box = $("qc-players-list");
    const countEl = $("qc-players-count");
    const list = Array.isArray(players) ? players : [];
    if (countEl) {
      countEl.textContent = `${list.length} ${list.length === 1 ? "rival" : "rivales"}`;
    }
    if (!box) return;
    if (!list.length) {
      box.innerHTML = `<div class="muted" style="font-size:12px">Todavía no hay acciones registradas en esta sesión.</div>`;
      return;
    }
    box.innerHTML = list
      .map((p) => {
        const hud = p.hud_stats || {};
        const vpip = hud.vpip != null ? `${Math.round(hud.vpip * 100)}%` : "—";
        const pfr = hud.pfr != null ? `${Math.round(hud.pfr * 100)}%` : "—";
        const threeBet = hud.three_bet != null ? `${Math.round(hud.three_bet * 100)}%` : "—";
        const arch = ARCHETYPE_STYLE[p.dominant_archetype] || {
          label: p.dominant_archetype || "GTO Reg",
          pill: "pill-neutral",
        };
        const fmtBadge = renderTableFormatBadge(p.table_format, true);
        const rnrVal = Number(p.rnr_p || 0);
        const rnrBadge = rnrVal > 1e-4
          ? `<span class="pill pill-violet pill-compact mono">RNR p=${fmt(rnrVal, 2)}</span>`
          : `<span class="pill pill-neutral pill-compact mono">RNR 0.00</span>`;
        const driftBadge = p.drift_alert
          ? `<span class="pill pill-crimson pill-compact" title="${esc(p.drift_alert)}">⚡ DRIFT</span>`
          : "";
        const wtsd = hud.wtsd != null ? `${Math.round(hud.wtsd * 100)}%` : "—";
        const pnl = Number(p.session_net_bb || 0);
        const pnlHtml = Math.abs(pnl) > 1e-6
          ? ` · <span class="${signClass(pnl)}">${fmtSigned(pnl, 1)}bb</span>`
          : "";
        return `<div class="qc-player-row">
          <div class="qc-player-left">
            <strong>${esc(p.player_id)}</strong>
            <span class="muted mono">(${p.hands_played || 0}m)</span>
            <span class="pill ${arch.pill} pill-compact">${esc(arch.label)}</span>
            ${fmtBadge}
            ${driftBadge}
          </div>
          <div class="qc-player-right mono">
            <span>VPIP ${vpip} · PFR ${pfr} · 3B ${threeBet} · WTSD ${wtsd}${pnlHtml}</span>
            ${rnrBadge}
          </div>
        </div>`;
      })
      .join("");
  }

  function renderQcActiveVillain(villain, meta, sess) {
    const card = $("qc-villain-card");
    if (!card) return;
    const v = villain && villain.player_id ? villain : null;
    if (!v) {
      card.classList.add("hidden");
      card.innerHTML = "";
      return;
    }
    const hud = v.hud_stats || {};
    const vpip = hud.vpip != null ? `${Math.round(hud.vpip * 100)}%` : "—";
    const pfr = hud.pfr != null ? `${Math.round(hud.pfr * 100)}%` : "—";
    const threeBet = hud.three_bet != null ? `${Math.round(hud.three_bet * 100)}%` : "—";
    const archKey = v.dominant_archetype || (meta && meta.villain_archetype) || "GTO_Reg";
    const arch = ARCHETYPE_STYLE[archKey] || { label: archKey, pill: "pill-neutral" };
    const fmtBadge = renderTableFormatBadge(v.table_format || (sess && sess.table_format));
    const rnrActive = Boolean(v.rnr_active || (meta && meta.rnr_active));
    const rnrP = Number(v.rnr_p != null ? v.rnr_p : (meta && meta.rnr_p) || 0);
    const rnrPill = rnrActive || rnrP > 1e-4
      ? `<span class="pill pill-violet mono" title="${esc(v.rnr_reason || (meta && meta.rnr_reason) || "RNR activo")}">RNR p=${fmt(rnrP, 2)}</span>`
      : `<span class="pill pill-neutral mono" title="${esc(v.rnr_reason || "GTO puro hasta certificar separación estadística")}">RNR p=0.00 · GTO</span>`;
    const driftBadge = v.drift_alert
      ? `<span class="pill pill-crimson" title="${esc(v.drift_alert)}">⚡ ${esc(v.drift_alert === "tilt_aggression_spike" ? "TILT" : "DRIFT")}</span>`
      : "";
    const wtsd = hud.wtsd != null ? `${Math.round(hud.wtsd * 100)}%` : "—";
    const vPnl = Number(v.session_net_bb || 0);
    const vPnlPart = Math.abs(vPnl) > 1e-6
      ? ` · PnL <strong class="${signClass(vPnl)}">${fmtSigned(vPnl, 1)} bb</strong>`
      : "";

    card.className = `qc-villain-card${rnrActive ? " is-rnr-active" : ""}`;
    card.innerHTML = `
      <div class="qc-villain-top">
        <div class="qc-villain-identity">
          <span class="qc-ctx-label">Rival activo</span>
          <strong>${esc(v.player_id)}</strong>
          <span class="pill ${arch.pill}">${esc(arch.label)}</span>
          <span class="pill pill-neutral mono">${v.hands_played || 0} manos</span>
          ${fmtBadge}
          ${driftBadge}
        </div>
        <div class="qc-villain-pills">
          ${rnrPill}
        </div>
      </div>
      <div class="qc-villain-hud-row mono">
        <span>HUD · VPIP <strong>${vpip}</strong> · PFR <strong>${pfr}</strong> · 3B <strong>${threeBet}</strong> · WTSD <strong>${wtsd}</strong>${vPnlPart}</span>
        ${v.rnr_reason ? `<span class="muted">${esc(v.rnr_reason)}</span>` : ""}
      </div>
    `;
    card.classList.remove("hidden");
  }

  function findRecommendedStrategyKey(adv, spot) {
    const strat = (adv && adv.strategy) || {};
    const entries = Object.entries(strat);
    if (!entries.length) return null;
    const rec = String((adv && adv.recommended_action) || "").toLowerCase();
    const amt = Number((adv && adv.amount) || 0);
    const pot = Math.max(0.01, Number((spot && spot.pot_bb) || 0));

    if (Object.prototype.hasOwnProperty.call(strat, rec)) return rec;

    const matching = entries.filter(([k]) => {
      const kl = k.toLowerCase();
      if (rec === "all_in") return kl === "all_in" || kl === "allin" || kl === "shove" || kl === "jam";
      return kl === rec || kl.startsWith(`${rec}_`);
    });
    if (matching.length === 1) return matching[0][0];
    if (matching.length > 1 && amt > 0 && pot > 0) {
      const targetPct = (amt / pot) * 100;
      let bestKey = matching[0][0];
      let bestScore = Infinity;
      for (const [k] of matching) {
        const m = k.match(/(\d+(?:\.\d+)?)/);
        if (m) {
          const diff = Math.abs(Number(m[1]) - targetPct);
          if (diff < bestScore) {
            bestScore = diff;
            bestKey = k;
          }
        }
      }
      return bestKey;
    }
    if (matching.length > 1) {
      matching.sort((a, b) => Number(b[1]) - Number(a[1]));
      return matching[0][0];
    }
    entries.sort((a, b) => Number(b[1]) - Number(a[1]));
    return entries[0][0];
  }

  function clearQcImage() {
    quickCapture.image = null;
    const img = $("qc-preview-img");
    const empty = $("qc-drop-empty");
    const input = $("qc-file-input");
    if (img) { img.src = ""; img.classList.add("hidden"); }
    if (empty) empty.classList.remove("hidden");
    if (input) input.value = "";
    updateQcControls();
  }

  async function setQcImageFile(file) {
    if (!file || !file.type || !file.type.startsWith("image/")) {
      setQcStatus("Elegí una imagen PNG, JPG o WebP válida.", "error");
      return;
    }
    try {
      const prepared = await prepareImportImage(file);
      quickCapture.image = prepared;
      const img = $("qc-preview-img");
      const empty = $("qc-drop-empty");
      if (img) { img.src = prepared.dataUrl; img.classList.remove("hidden"); }
      if (empty) empty.classList.add("hidden");
      setQcStatus(
        quickCapture.active
          ? `Imagen lista (${file.name || "portapapeles"}). Tocá Analizar captura.`
          : "Imagen cargada. Tocá Iniciar sesión para analizarla."
      );
      updateQcControls();
    } catch (err) {
      setQcStatus(err.message || String(err), "error");
    }
  }

  async function refreshQuickSessionStatus() {
    try {
      const data = await apiFetch("/v1/quick-session/status");
      renderQcSessionBadge(data);
      renderQcPlayers(data.players || []);
      renderQcHistory(data.history || []);
      renderQcOutcomePanel(data);
    } catch (_) {
      renderQcSessionBadge(null);
      renderQcHistory([]);
      renderQcOutcomePanel(null);
    }
  }

  async function startQuickSession() {
    const name = ($("qc-session-name")?.value || "").trim() || "Sesión de mesa";
    const rakePct = Number($("qc-rake-pct")?.value || 0) / 100.0;
    const rakeCap = Number($("qc-rake-cap")?.value || 0);
    try {
      const sess = await apiFetch("/v1/quick-session/start", {
        method: "POST",
        body: { name, rake_pct: Number.isFinite(rakePct) ? rakePct : 0, rake_cap_bb: Number.isFinite(rakeCap) ? rakeCap : 0 },
      });
      renderQcSessionBadge(sess);
      renderQcPlayers([]);
      renderQcHistory([]);
      renderQcOutcomePanel(sess);
      $("qc-decision-empty")?.classList.remove("hidden");
      $("qc-decision-body")?.classList.add("hidden");
      $("qc-tier-pill")?.classList.add("hidden");
      $("qc-latency-pill")?.classList.add("hidden");
      if ($("qc-spot-subtitle")) $("qc-spot-subtitle").textContent = "Sesión iniciada · Esperando captura…";
      setQcStatus("Sesión iniciada desde cero. Arrastrá, elegí o pegá (Ctrl+V) una captura y tocá Analizar captura.");
    } catch (err) {
      setQcStatus(err.message || String(err), "error");
    }
  }

  async function endQuickSession() {
    try {
      await apiFetch("/v1/quick-session/end", { method: "POST", body: {} });
      renderQcSessionBadge(null);
      renderQcPlayers([]);
      renderQcHistory([]);
      renderQcOutcomePanel(null);
      clearQcImage();
      $("qc-decision-empty")?.classList.remove("hidden");
      $("qc-decision-body")?.classList.add("hidden");
      $("qc-tier-pill")?.classList.add("hidden");
      $("qc-latency-pill")?.classList.add("hidden");
      if ($("qc-villain-card")) {
        $("qc-villain-card").classList.add("hidden");
        $("qc-villain-card").innerHTML = "";
      }
      if ($("qc-spot-subtitle")) $("qc-spot-subtitle").textContent = "Sesión finalizada.";
      setQcStatus("Sesión finalizada y reiniciada. Podés iniciar una nueva desde cero.");
    } catch (err) {
      setQcStatus(err.message || String(err), "error");
    }
  }

  function renderQcDecision(adviseRes, visionRes) {
    const adv = adviseRes.advisor || {};
    const spot = adviseRes.spot || {};
    const sess = adviseRes.session || {};
    const meta = adv.metadata || {};

    $("qc-decision-empty")?.classList.add("hidden");
    $("qc-decision-body")?.classList.remove("hidden");

    const rec = String(adv.recommended_action || "check").toLowerCase();
    const amt = Number(adv.amount || 0);
    const potBb = Number(spot.pot_bb || 0);
    const toCallBb = Number(spot.to_call_bb || 0);
    const effStackBb = Number(spot.effective_stack_bb ?? spot.hero_stack_bb ?? 0);

    const spanishActionMap = {
      fold: "RETIRARSE",
      check: "PASAR",
      call: "PAGAR",
      bet: "APOSTAR",
      raise: "SUBIR",
      all_in: "ALL-IN",
    };
    const actionHead = spanishActionMap[rec] || rec.toUpperCase();
    const hasSizing = (rec === "bet" || rec === "raise" || rec === "all_in" || rec === "call") && amt > 0;
    const recText = hasSizing ? `${actionHead} ${fmt(amt, 2)} bb` : actionHead;

    const heroBox = $("qc-hero-decision");
    if (heroBox) {
      const toneCls =
        rec === "fold"
          ? "act-fold"
          : rec === "all_in"
            ? "act-allin"
            : rec === "call" || rec === "check"
              ? "act-call"
              : "act-raise";
      heroBox.className = `qc-hero-decision ${toneCls}`;
    }
    const recActionEl = $("qc-rec-action");
    if (recActionEl) {
      recActionEl.textContent = recText;
      recActionEl.style.color = getActionColor(rec);
    }

    const sizingEl = $("qc-rec-sizing");
    if (sizingEl) {
      if (hasSizing) {
        const pctPotStr = potBb > 0 ? ` · ${Math.round((amt / potBb) * 100)}% del pozo` : "";
        sizingEl.textContent = `Tamaño: ${fmt(amt, 2)} bb${pctPotStr}`;
        sizingEl.classList.remove("hidden");
      } else {
        sizingEl.textContent = "";
        sizingEl.classList.add("hidden");
      }
    }

    const stratObj = adv.strategy || {};
    const evObj = adv.action_evs || {};
    const recStratKey = findRecommendedStrategyKey(adv, spot);
    const recProb = recStratKey != null && stratObj[recStratKey] != null ? Number(stratObj[recStratKey]) : null;
    const recEv = recStratKey != null && evObj[recStratKey] != null ? Number(evObj[recStratKey]) : null;

    const freqEl = $("qc-rec-freq");
    if (freqEl) freqEl.textContent = recProb != null ? fmtPct(recProb, 1) : "—";
    const evEl = $("qc-rec-ev");
    const evChip = $("qc-rec-ev-chip");
    if (evEl && evChip) {
      if (recEv != null && Number.isFinite(recEv)) {
        evEl.textContent = `${fmtSigned(recEv, 2)} bb`;
        evEl.className = `qc-kpi-val mono ${signClass(recEv)}`;
        evChip.classList.remove("hidden");
      } else {
        evEl.textContent = "—";
        evEl.className = "qc-kpi-val mono muted";
        evChip.classList.remove("hidden");
      }
    }

    const expl = adv.exploitability_pct_pot != null
      ? `Exploitability ${fmt(adv.exploitability_pct_pot, 3)}% pot`
      : "Tabla Preflop GTO";
    const lat = adv.latency_ms != null ? `${fmt(adv.latency_ms, 1)} ms` : "";
    const iters = adv.iterations ? `${adv.iterations} iters` : "";
    const rPct = sess.rake_pct != null ? sess.rake_pct : (sess.table && sess.table.rake_pct) || 0;
    const rCap = sess.rake_cap_bb != null ? sess.rake_cap_bb : (sess.table && sess.table.rake_cap_bb) || 0;
    $("qc-rec-meta").textContent = [expl, iters, lat, formatQcRakeSummary(rPct, rCap)].filter(Boolean).join(" · ");

    const tier = adv.engine_tier || "";
    const tierPill = $("qc-tier-pill");
    if (tierPill) {
      tierPill.textContent = formatTier(tier);
      tierPill.classList.remove("hidden");
    }
    const latPill = $("qc-latency-pill");
    if (latPill && lat) {
      latPill.textContent = lat;
      latPill.classList.remove("hidden");
    }

    const heroPos = spot.position || spot.hero_position || "";
    const contTag = adviseRes.continued_same_hand
      ? `Mano #${sess.hands_count || 1} (calle siguiente)`
      : `Mano #${sess.hands_count || 1} de la sesión`;
    $("qc-spot-subtitle").textContent = [contTag, formatStreetEs(spot.street), heroPos].filter(Boolean).join(" · ");

    // Context strip with 4-color mini-cards
    const heroCardsEl = $("qc-ctx-hero-cards");
    if (heroCardsEl) heroCardsEl.innerHTML = renderMiniCardsHtml(spot.hero_cards || []);
    const boardCardsEl = $("qc-ctx-board-cards");
    if (boardCardsEl) {
      const board = Array.isArray(spot.board) ? spot.board : [];
      boardCardsEl.innerHTML = board.length
        ? renderMiniCardsHtml(board)
        : '<span class="pill pill-neutral pill-compact">Preflop</span>';
    }
    if ($("qc-ctx-street")) {
      $("qc-ctx-street").textContent = [formatStreetEs(spot.street), heroPos].filter(Boolean).join(" · ");
    }
    if ($("qc-ctx-pot")) $("qc-ctx-pot").textContent = `${fmt(potBb, 2)} bb`;
    if ($("qc-ctx-stack")) $("qc-ctx-stack").textContent = `${fmt(effStackBb, 1)} bb`;
    const toCallWrap = $("qc-ctx-tocall-wrap");
    if (toCallWrap && $("qc-ctx-tocall")) {
      if (toCallBb > 1e-4) {
        $("qc-ctx-tocall").textContent = `${fmt(toCallBb, 2)} bb`;
        toCallWrap.classList.remove("hidden");
      } else {
        toCallWrap.classList.add("hidden");
      }
    }

    // Active villain HUD card
    renderQcActiveVillain(adviseRes.active_villain, meta, sess);

    // Stacked bar + full action distribution rows
    const entries = Object.entries(stratObj).sort((a, b) => Number(b[1]) - Number(a[1]));
    const stackedEl = $("qc-stacked-bar");
    if (stackedEl) {
      const segs = entries
        .filter(([, p]) => Number(p) > 0.001)
        .map(
          ([k, p]) =>
            `<div class="stacked-seg" style="width:${(Number(p) * 100).toFixed(2)}%;background:${getActionColor(k)}" title="${esc(formatSpanishActionLabel(k))}: ${fmtPct(p, 1)}"></div>`
        )
        .join("");
      stackedEl.innerHTML = segs || '<div class="stacked-placeholder">—</div>';
    }

    $("qc-strategy-bars").innerHTML = entries
      .map(([k, prob]) => {
        const pct = Math.max(0, Math.min(100, Number(prob) * 100));
        const ev = evObj[k];
        const hasEv = ev != null && Number.isFinite(Number(ev));
        const evStr = hasEv ? `${fmtSigned(ev, 2)} bb` : "—";
        const color = getActionColor(k);
        const isRec = k === recStratKey;
        return `<div class="qc-bar-row${isRec ? " is-recommended" : ""}">
          <span class="qc-bar-label" title="${esc(k)}">
            <span class="legend-swatch" style="background:${color}"></span>
            <span>${esc(formatSpanishActionLabel(k))}</span>
          </span>
          <div class="qc-bar-track"><div class="qc-bar-fill" style="width:${pct.toFixed(1)}%;background:${color}"></div></div>
          <span class="mono" style="text-align:right;font-weight:${isRec ? 700 : 500}">${pct.toFixed(1)}%</span>
          <span class="mono ${hasEv ? signClass(ev) : "muted"}" style="text-align:right">${esc(evStr)}</span>
        </div>`;
      })
      .join("");

    const allWarnings = [...(visionRes?.warnings || []), ...(adviseRes?.warnings || [])];
    const warnBox = $("qc-warnings-box");
    if (warnBox) {
      if (allWarnings.length) {
        warnBox.innerHTML = `<strong>Avisos de lectura:</strong> ${allWarnings.map((w) => esc(String(w))).join(" · ")}`;
        warnBox.classList.remove("hidden");
      } else {
        warnBox.classList.add("hidden");
      }
    }

    if (sess.current_hand && sess.current_hand.hand_number) {
      quickCapture.selectedHandNumber = sess.current_hand.hand_number;
    }
    if ($("qc-outcome-net")) $("qc-outcome-net").value = "";
    const sdEl = $("qc-outcome-showdown");
    if (sdEl) {
      sdEl.checked = false;
      delete sdEl.dataset.touched;
    }
    renderQcSessionBadge(sess);
    renderQcPlayers(sess.players || []);
    renderQcHistory(sess.history || []);
    renderQcOutcomePanel(sess);
  }

  async function analyzeQuickCapture() {
    if (!quickCapture.active || !quickCapture.image || quickCapture.busy) return;
    quickCapture.busy = true;
    updateQcControls();
    setQcStatus("Leyendo captura con visión y consultando al RTA…");
    try {
      const hints = {};
      const bbVal = Number($("qc-hint-bb")?.value);
      if ($("qc-hint-bb")?.value && Number.isFinite(bbVal) && bbVal > 0) hints.big_blind = bbVal;
      if ($("qc-hint-units")?.value) hints.stack_units = $("qc-hint-units").value;
      const heroName = ($("qc-hint-hero")?.value || "").trim();
      if (heroName) hints.hero_name = heroName;

      const visionRes = await apiFetch("/v1/vision/screenshot", {
        method: "POST",
        body: { image_base64: quickCapture.image.base64, media_type: quickCapture.image.mediaType, hints },
      });
      const adviseRes = await apiFetch("/v1/quick-session/analyze-draft", {
        method: "POST",
        body: { session_id: quickCapture.sessionId, draft: visionRes.draft || {} },
      });
      renderQcDecision(adviseRes, visionRes);
      setQcStatus("Listo. Subí o pegá (Ctrl+V) la próxima captura de la sesión cuando quieras.");
    } catch (err) {
      setQcStatus(err.message || String(err), "error");
    } finally {
      quickCapture.busy = false;
      updateQcControls();
    }
  }

  function extractPastedImageFile(clipboardData) {
    if (!clipboardData) return null;
    const items = clipboardData.items || [];
    for (const it of items) {
      if (it.type && it.type.startsWith("image/")) {
        const f = it.getAsFile();
        if (f) return f;
      }
    }
    const files = clipboardData.files || [];
    for (const f of files) {
      if (f && f.type && f.type.startsWith("image/")) return f;
    }
    return null;
  }

  function bindQuickCaptureUi() {
    const drop = $("qc-dropzone");
    const fileInput = $("qc-file-input");
    if (!drop || !fileInput) return;

    $("btn-qc-start")?.addEventListener("click", startQuickSession);
    $("btn-qc-end")?.addEventListener("click", endQuickSession);
    $("btn-qc-analyze")?.addEventListener("click", analyzeQuickCapture);
    $("btn-qc-clear-img")?.addEventListener("click", () => { clearQcImage(); setQcStatus("Imagen limpiada."); });
    document.querySelectorAll("#qc-outcome-box .qc-outcome-btn").forEach((btn) => {
      btn.addEventListener("click", () => {
        const kind = btn.dataset.qcOutcome;
        if (kind) submitQcOutcome(kind);
      });
    });
    $("qc-outcome-showdown")?.addEventListener("change", (e) => {
      e.target.dataset.touched = "1";
    });

    // Rake quick presets synced with custom numeric inputs
    document.querySelectorAll("#qc-rake-presets .qc-rake-chip").forEach((btn) => {
      btn.addEventListener("click", () => {
        if (quickCapture.active) return;
        if ($("qc-rake-pct")) $("qc-rake-pct").value = btn.dataset.qcRakePct || "0";
        if ($("qc-rake-cap")) $("qc-rake-cap").value = btn.dataset.qcRakeCap || "0";
        syncQcRakePresetHighlight();
      });
    });
    $("qc-rake-pct")?.addEventListener("input", syncQcRakePresetHighlight);
    $("qc-rake-cap")?.addEventListener("input", syncQcRakePresetHighlight);
    syncQcRakePresetHighlight();

    drop.addEventListener("click", () => fileInput.click());
    drop.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); fileInput.click(); } });
    fileInput.addEventListener("change", () => { if (fileInput.files?.[0]) setQcImageFile(fileInput.files[0]); });
    drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("drag-over"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("drag-over"));
    drop.addEventListener("drop", (e) => {
      e.preventDefault();
      drop.classList.remove("drag-over");
      if (e.dataTransfer?.files?.[0]) setQcImageFile(e.dataTransfer.files[0]);
    });

    // Strict manual clipboard paste (Ctrl+V): loads into preview box ONLY when user presses Ctrl+V
    // while Captura -> RTA tab is active and a session is running; never auto-analyzes.
    document.addEventListener("paste", (e) => {
      if (state.activeTab !== "quick-capture") return;
      const imgFile = extractPastedImageFile(e.clipboardData);
      if (!imgFile) return;
      e.preventDefault();
      if (!quickCapture.active) {
        setQcStatus("Iniciá una sesión primero para pegar una captura con Ctrl+V.", "error");
        return;
      }
      if (quickCapture.busy) return;
      setQcImageFile(imgFile);
    });
  }

  function init() {
    bindEvents();
    bindQuickCaptureUi();
    renderEmptyMatrix13x13();
    updateSolverBoardPreview();
    updateRnrSliderBadge();
    updateSessionBanner();
    renderBuilderRoster();
    updateBuilderBoardPreview();
    renderCustomSimBar(null);
    refreshServerStatus();
  }

  document.addEventListener("DOMContentLoaded", init);
})();
