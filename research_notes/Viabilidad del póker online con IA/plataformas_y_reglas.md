# Online poker platforms for NLHE cash games, third-party tool / RTA policies, and Argentina availability (as of Dec 2026)

Scope note: this document records policy and market facts only. Nothing here covers how to evade detection. Official policy text and community or press interpretation are labeled separately. Many operator terms pages could not be fetched directly, so several rows rest on press coverage. Those rows are flagged.

## 1. Liquidity / traffic ranking for cash games

### Takeaway
GGPoker is far ahead on cash traffic (about 10,000 average concurrent seats), roughly 4.6x PokerStars. The rest of the field is small. ACR/WPN, PPPoker, ClubGG, PokerBros and Upoker are not reliably measured. PokerScout no longer appears to be the live benchmark. The 2026 figures come from SharkScope via Poker Industry PRO, republished by VIP-Grinders.

### Cited Findings
- Nov 2026 edition (data to 14 Nov 2026; metric is average concurrent real-money cash seats over 24h; "seats are not people"). Top ranks, 30-day average: GGPoker 10,058 (-0.8% MoM); PokerStars 2,181 (+1.2%); CoinPoker 1,767 (-14.1%); WPT Global 1,734; Winamax 1,359 (+13.8%); iPoker 1,266 (+7.4%); IDNPoker 1,216; JackPoker 801; PokerStars Italy 746; iPoker Italy 549; PokerStars Europe 520; WPN 499 ("first full month"); GGPoker Ontario 438; 888 Poker 182; PartyPoker 67. — [VIP-Grinders cash rankings Nov 2026](https://www.vip-grinders.com/research/online-poker-traffic-report/)
- Same report lists South American networks: LatPoker 247 (new), BetPlay Poker 222 (new). — [VIP-Grinders](https://www.vip-grinders.com/research/online-poker-traffic-report/)
- GGPoker's 10,058 seats exceed the next four networks combined (7,041). Playtech's four iPoker networks total about 2,536. 888 variants (888 Poker 182, 888 Italy 72, 888 Europe 47, etc.) are tiny. PPPoker and ACR are not in the cash table. — [VIP-Grinders](https://www.vip-grinders.com/research/online-poker-traffic-report/)
- Methodology caveats: source is SharkScope Analytics via Poker Industry PRO. Changes under about 100 players are direction only. Networks that do not report to SharkScope (e.g., BCPoker) are excluded. 13 of the 42 networks are new this month, and some have under 30 days of data. — [VIP-Grinders](https://www.vip-grinders.com/research/online-poker-traffic-report/)
- Oct 2026 (DeucesCracked, an affiliate site citing the same VIP-Grinders data): GGPoker 10,143 vs PokerStars 2,156. Sept 2026 (Pokerfuse PRO Score, blended cash and tournament): GGPoker first, then Winamax, PokerStars, WPT Global. — surfaced via search results, not independently verified; see [DeucesCracked Oct 2026](https://www.deucescracked.com/blog/online-poker-traffic-by-network-october-2026-data)
- Search found no 2026 PokerScout-branded cash ranking. Latest PokerScout-attributed pieces found were older, and the Semrush profile of pokerscout.com was last updated 12 Nov 2025. — [Semrush](https://www.semrush.com/website/pokerscout.com/overview/)

### Inferences
- For a player in Argentina, the realistic liquid cash pools are GGPoker and PokerStars (global). CoinPoker and WPT Global are a distant tier. Winamax and iPoker are mostly European (see geography).
- App-club liquidity (PPPoker, ClubGG, PokerBros, Upoker) is private and club-based. It cannot be compared with these network figures.

### Gaps
- No verified PokerScout 2026 data. No verified traffic figures for ACR as a standalone number (only WPN 499 appears). None for PPPoker, ClubGG, PokerBros or Upoker. I did not check cash stakes ladders per site (GG, Stars and ACR commonly span micro to high stakes, but I have no sourced figures).

---

## 2. Written third-party tool / RTA policy per platform

### Takeaway
All major networks prohibit real-time advice (solvers, RTA, bots, AI). The split is on HUDs and hand-history tools. GGPoker banned all third-party tools running alongside the client in Oct 2026 (HUDs included). CoinPoker banned HUDs and trackers effective June 2026. PokerStars still allows simple numerical HUDs and basic starting-hand charts. iPoker and 888 reportedly still allow HUDs, though I found no official text.

### Cited Findings

**PokerStars (official page fetched)**
- Real-time assistance is prohibited: "Any tool or service that offers real-time advice on what action to take through reading of the current game state." Also: "The use of any AI models to get advice on what action to take on a table" and "Any tool or service that plays without human intervention (a 'bot')." Also banned: tools that delay a decision by a fixed or random time. — [PokerStars prohibited software page](https://www.pokerstars.com/poker/room/prohibited/)
- HUDs permitted: "Tools or services that monitor and display numerical-based statistics in-game", limited to your own play data in the summary I retrieved, and not splittable "based on card values". Tournament filtering based on opponent stats or notes is prohibited. — [PokerStars](https://www.pokerstars.com/poker/room/prohibited/)
- Charts: "simple table-based starting hand charts advising on what hands to play or not in unopened pots" are permitted. "Reference material that provides advice that goes beyond a basic level" is prohibited while the software is open. — [PokerStars](https://www.pokerstars.com/poker/room/prohibited/)
- External devices: no separate "external device" wording in the page. The rule applies "whether one or more devices are being used." — [PokerStars](https://www.pokerstars.com/poker/room/prohibited/)
- Enforcement wording: "we will likely deny services and/or withhold funds" for malicious tools (bots), repeat violations after a warning, or attempts to bypass detection. For publicly available prohibited software, the stated goal is to "educate". Algorithmic detections are reviewed by an agent. — [PokerStars](https://www.pokerstars.com/poker/room/prohibited/)
- Press on Stars' RTA stance (Oct 2023, updated Jan 2024): "strict zero-tolerance policy"; permanent bans, balance confiscation, and Stars says it covers any shortfall to compensate affected players. Stars claims a proactive detection rate above 95%. Confirmed cases lead to suspension and an investigation that often includes video or phone calls. — [PokerNews 2023](https://www.pokernews.com/news/2023/10/pokerstars-battle-against-real-time-assistance-44628.htm)
- Earlier (2015-era) policy as summarized by PokerStrategy: HUDs numerical only, max three colours, no charts or graphics, hotkeys cannot update mid-hand, reference material roughly one A4 sheet. The page shows "Updated 22 Feb 26" but its assets are from Oct 2015, so treat these specifics as possibly superseded by the current official page. — [PokerStrategy](https://www.pokerstrategy.com/news/world-of-poker/Tracking-software-overhaul-at-PokerStars-and-PartyPoker_93761/)
- Aug 2024 Stars integrity rule coverage (tournament-room context): no GTO solver software, GTO charts or AI tools "at the table or anywhere in the tournament room area." That is a press report on live and tournament rooms, not cash. — [Gambling911](https://gambling911.com/poker/pokerstars-new-rules-game-integrity-082724.html)

**GGPoker (press only; GG's own policy text not retrieved)**
- 15 Oct 2026 announcement: "Third-party tools running alongside the GGPoker client may access game data"; "we are tightening this policy to better protect our players"; "Please fully close these applications before launching GGPoker." Named tools (non-exhaustive "include, but are not limited to"): Jurojin, PokerTracker 4, Hand2Note, Holdem Manager 3, StarsCaption, DriveHUD 2, Intuitive Tables, Lobbyze, Equilab, AutoHotkey. This extends to HUDs and trackers used for other sites. — [PokerListings](https://www.pokerlistings.com/news/ggpoker-has-tightened-its-policy-on-third-party-software)
- Before this change GG already prohibited tracking software, solvers and RTA on its platform. — [PokerListings](https://www.pokerlistings.com/news/ggpoker-has-tightened-its-policy-on-third-party-software)
- Context: a "superuser" scandal (attackers accessed some high-stakes players' screens). GG also announced a screen guard against screenshots and recording, win-rate anomaly detection aimed at RTA, and other client security features. — [PokerNews 18 Oct 2026](https://www.pokernews.com/news/2026/10/ggpoker-bans-huds-52622.htm)
- Mechanics: ban takes effect 1 December (2026), when an automated in-client warning system activates. A background tool scans for unauthorized tools, and players must close the flagged program. Ignoring warnings can lead to restrictions, temporary suspensions and permanent bans. OS-level window managers (PowerToys, Rectangle) are reportedly not classified as third-party tools. GG is adding built-in table swapping, layout locking and focus management. — [PokerStrategy, updated 20 Oct 2026](https://www.pokerstrategy.com/news/world-of-poker/ggpoker-reveal-how-their-third-party-tool-ban-will-work/)
- GG defines RTA (per press) as any external tool that provides unfair advantage or influences decisions in real time. Penalties reported: permanent ban and confiscation of funds. — [PokerNews 2020 RTA explainer](https://www.pokernews.com/news/2020/10/what-is-meant-by-real-time-assistance-rta-38054.htm) and search summary; wording not directly verified.
- March 2025: GG banned 31 players for RTA after partnering with GTO Wizard. The article gives no amounts or refunds. — [GamblingNews](https://www.gamblingnews.com/news/ggpoker-bans-31-players-for-illegal-rta-use/); partnership: [PokerNews Mar 2025](https://www.pokernews.com/news/2025/03/ggpoker-and-gto-wizard-team-up-to-keep-poker-fair-48110.htm)
- Human coaching: the Oct 2025 GGMillion$ case treated real-time coaching during play as a breach of GG's Poker Integrity Policy (see section 4). That is an example of "a human coach" being treated as prohibited assistance, in a tournament context. — [PokerNews Oct 2025](https://www.pokernews.com/news/2025/10/bans-handed-out-after-real-time-poker-coaching-scandal-49905.htm)

**CoinPoker (effective 9 June 2026; press summary of policy)**
- Only two types of tools allowed: table-management tools (for window arrangement only) and manual hotkey tools that do not automate. — [PokerListings](https://www.pokerlistings.com/news/hud-is-done-coinpoker-updated-policies-for-third-party-tools-software)
- Banned: HUDs and trackers (PokerTracker, Hold'em Manager, Hand2Note, DriveHUD), solvers and RTA (GTO Wizard, PioSolver, GTO+, Monker, DTO), equity calculators during hands, pre/post-flop recommendation tools, AI assistance, "live help from other people", training tools running alongside the client, mass data analysis, virtual machines and remote environments. Charts are not specifically mentioned. — [PokerListings](https://www.pokerlistings.com/news/hud-is-done-coinpoker-updated-policies-for-third-party-tools-software)
- Penalties: freezing, restrictions, suspension, permanent closure, and "confiscation of funds, distributed among affected players", at the room's discretion. — [PokerListings](https://www.pokerlistings.com/news/hud-is-done-coinpoker-updated-policies-for-third-party-tools-software)

**ACR / WPN (press only)**
- Quoted statement: "Real-Time Assistance is prohibited on ACR Poker." Permanent ban for accounts found using it. ACR will not publicly detail detection. — [PokerListings, Sept 2026](https://www.pokerlistings.com/news/third-times-a-charm-acr-poker-handles-yet-another-rta-controversy)
- Client restrictions reported: bans on virtual machines and remote-viewing tools (PR Newswire release). — [PR Newswire](https://prnewswire.com/news-releases/acr-poker-bans-the-use-of-virtual-machines-and-tools-that-facilitate-remote-viewing-as-part-of-security-upgrade-301892725.html). The date was not verified.
- ACR terms text (HUD/hand history stance) not retrieved.

**iPoker (Playtech) and 888poker (weak sourcing)**
- An iPoker help page, hosted on a third-party site (treat as a mirror), says iPoker Security monitors active processes while the client is open and lists RTA tools (e.g., Shanky Bot / Preflop Autofolder) as prohibited. — search summary; original not fetched.
- A CoinPoker-related article reportedly says iPoker and 888 still support external HUDs. Hand2Note support says HUD works on 888 Snap tables with 888Caption ("Both applications are allowed on 888poker"), but an 888 warning email reported on a Romanian forum suggests Snap-table assistance or HUDs can lead to suspension. — search summary; low-authority sources.
- PokerListings quotes 888 as defining RTA as tools that "help players make optimal decisions in real-time while at the tables", with solvers, equity calculators, dynamic HUDs and advanced charts in the banned category. — [PokerListings RTA explainer](https://pokerlistings.com/blog/what-is-rta-in-poker-and-why-is-it-prohibited) (not fully verified)
- 888 has an integrated HUD. — search summary.

**Winamax**
- Not found. A Slate piece says Winamax rules ban software that gives an unfair advantage, with bots explicitly named. Nothing on HUDs or RTA. An unofficial site claims HUDs are disabled on ANJ-licensed rooms, with no official support. — [Slate](https://www.slate.fr/story/168212/winamax-poker-jeux-argent-en-ligne-fraude-humains-robots)

**PPPoker / ClubGG / PokerBros / Upoker**
- No reliable official policy text found. A dev.to/SEO page on PPPoker penalties and a World Poker Deals post on a PPPoker "software ban" exist, but they are low authority (a 2021 post said no sanctions had precedent). Treat as unverified. — [worldpokerdeals](https://worldpokerdeals.com/blog/software-ban-and-other-new-features-from-the-pppoker-security-team)

### Inferences
- Policy has been tightening toward "nothing running alongside the client" (GG Oct 2026, CoinPoker June 2026). Stars is the outlier in explicitly allowing numeric HUDs and basic charts.
- Question "is a second device / camera / human coach allowed": Stars' official text states the RTA rules apply "whether one or more devices are being used", and CoinPoker explicitly bans "live help from other people". GG sanctioned human real-time coaching (tournament context). No platform I found permits real-time advice from any source during play. None of the pages I fetched contains the exact words "camera" or "second screen".
- Hand-history access: no site's text I retrieved addressed export in detail. Hand-history collation by third-party tools appears covered by GG's ban (press inference, PokerNews says "appears to be covered... not spelled out"). GG's own PokerCraft was not addressed in any fetched source.

### Gaps
- No primary-source text for GG, ACR, iPoker, 888, Winamax, PPPoker, ClubGG, PokerBros, Upoker (operator sites not fetched or not indexed). GG penalty wording under its terms was not retrieved. GG's treatment of PokerCraft and post-session hand-history analysis (solver study off-table) is not documented in what I found. Stars' policy on post-session solver use is only implied by "while the software is open".
- No info on 2025-2026 newcomers beyond the traffic table (LatPoker, BetPlay, 1Win Poker, JackPoker, Stake Poker, WePlay). Their policies were not researched.

---

## 3. Rake / rakeback, deposits, withdrawals, KYC (summary)

### Takeaway
Rake figures were not researched in detail. For Argentina, sources agree withdrawals generally return via the deposit method and that KYC (ID plus proof of address) is needed. Most Argentina-specific payment claims come from affiliate sites.

### Cited Findings
- DeucesCracked Argentina page (affiliate disclosure on page): lists PokerStars, GGPoker, WPT Global, CoinPoker as available. Claims: AstroPay most popular (instant deposits, 24-48h withdrawals); cards depend on issuing bank and BCRA rules, with claimed 30-35% surcharges (taxes); Skrill and Neteller accepted at the main rooms; GG accepts crypto directly while Stars and WPT need intermediary wallets; withdraw via the deposit method (AML); KYC with DNI and proof of address before first withdrawal; all deposits in USD. — [DeucesCracked AR](https://www.deucescracked.com/ar/poker)
- GG payments (aggregated summaries): crypto (BTC, USDT, USDC) is fastest; fee reports conflict ($1 per withdrawal vs 1% crypto); KYC reportedly stricter after about $3,000 in withdrawals. — [PokerListings GG payments](https://www.pokerlistings.com/poker-sites/ggpoker-review/ggpoker-payments) and [WorldPokerDeals](https://worldpokerdeals.com/blog/ggpoker-withdrawal-guide); details not verified.
- CoinPoker is crypto-only (BTC, ETH, USDT). — [DeucesCracked AR](https://www.deucescracked.com/ar/poker)
- A search summary says Argentine bills in 2025-2026 aimed to restrict crypto payments to online gambling. Status unclear. — [Sigma](https://sigma.world/news/argentina-igaming-trends-key-challenges/) (not fetched)

### Inferences
- Because the affiliate-sourced fee, tax and surcharge figures are unverified, anyone budgeting should check each cashier directly.

### Gaps
- No verified rake percentages, rake caps, or rakeback programs (GG Fish Buffet / Stars Rewards etc.) and no verified Stars or Argentine local bank withdrawal rules. No official operator KYC pages fetched.

---

## 4. Fund consequences: documented cases

### Takeaway
Confiscation plus redistribution to affected players is documented, with the largest recent figure being $346,903 in the GG coaching case (Oct 2025). Stars and 888 describe compensation, and ACR refunded victims within 24 hours in Sept 2026.

### Cited Findings
- GGPoker, Oct 2025: Ren "Tony" Lin indefinitely suspended; "RealOA" permanently banned. $250,523 taken from RealOA's wallet plus $96,380 contributed personally by Lin, total $346,903, redistributed to affected players (including Adrian Mateos and Kelvin Kerber) under GG's refund policy. Rule: unauthorized real-time coaching during the GGMillion$ final table on 14 Oct 2025 (Poker Integrity Policy). — [PokerNews, 22 Oct 2025](https://www.pokernews.com/news/2025/10/bans-handed-out-after-real-time-poker-coaching-scandal-49905.htm)
- ACR, Sept 2026: one account (UGLYRETD, 1 day old, $14.13 deposited, 111 hands at micro stakes) was banned after a video by TrenirusGTO. Seven affected players were refunded within 24h. ACR said future violators face permanent ban. — [PokerListings](https://www.pokerlistings.com/news/third-times-a-charm-acr-poker-handles-yet-another-rta-controversy)
- ACR, 2019: two bot accounts closed, $200,000 returned to users (per search summary). — [PokerTube](https://www.pokertube.com/article/acr-clamp-down-on-bots-and-reimburse-players), not fetched.
- 888poker: refunded $287,292 to 6,801 players in 2022 (+32% YoY). Largest: UK $50,379, Germany $38,997, Canada $38,614. — [PokerNews Mar 2023](https://www.pokernews.com/news/2023/03/888poker-steps-up-war-against-ai-in-poker-43180.htm)
- GG 2020: 40 players banned and 40 warned over RTA (per summary). — [PokerNews 2020](https://www.pokernews.com/news/2020/09/ggpoker-responds-cheating-scandal-38050.htm), not fetched.
- PokerStars: balance confiscation and shortfall coverage described, but no specific dollar totals found (see section 2).
- CoinPoker: written policy says confiscated funds are "distributed among affected players." No case amounts found.

### Inferences
- Penalty severity is discretionary. Press and operators describe a gradient (warning, restrictions, ban, confiscation). Stars' text ties withholding to malicious tools, repeat offence or bypass attempts.

### Gaps
- No dollar totals found for Stars confiscations, GG 2025 bulk bans (1,100 accounts claim came from a mirror site and is unreliable), or any PPPoker/ClubGG/PokerBros/Upoker confiscation.

---

## 5. Geographic availability: Argentina and Latin America

### Takeaway
Argentina has no national online gambling law (a national bill is advancing but not law as of 5 Nov 2026). Regulation is provincial, with CABA, Buenos Aires Province, Córdoba and Mendoza as the full-model jurisdictions. I found no confirmed licensed online poker operator in any province. International rooms (GG, Stars global) are described by affiliates as accessible, but this is not confirmed by an official source.

### Cited Findings
- Per ALEA via FocusGN (5 Nov 2026): CABA, Buenos Aires Province, Córdoba and Mendoza have complete regulated online models. Others with varying degrees: Catamarca, Corrientes, Chaco, Chubut, Entre Ríos, Formosa, Jujuy, La Pampa, La Rioja, Misiones, Neuquén, Río Negro, Salta, San Luis, Santa Cruz, Tucumán. San Juan approved (Ley 2724, up to five licences) but not operational. Santa Fe live under Ley 14.235 (two casino, four sports platforms). Tierra del Fuego and Santiago del Estero not regulated (bplay announced Santiago del Estero in June 2026). The article does not mention poker. National bill: Senate approved a preference motion 29 Oct 2026, not yet law. — [FocusGN](https://focusgn.com/latinoamerica/juego-online-argentina-provincias-regulacion)
- Buenos Aires Province: Ley 15.079 makes IPLyC the sole licensing and supervisory body, and per Yogonet the framework includes card games such as poker and blackjack. Legal operators use the .bet.ar domain. — [Yogonet, 25 Mar 2026](https://www.yogonet.com/latinoamerica/noticias/2026/03/25/108080-como-es-la-reglamentacion-de-los-casinos-online-en-caba-y-en-la-provincia-de-buenos-aires) (as summarized via search; article not fetched)
- Example of IPLyC licensee: Stake (stake.bet.ar), sports betting and casino, no poker mentioned. — [El Economista](https://eleconomista.com.ar/actualidad/stake-llega-buenos-aires-asi-plataforma-apuestas-online-licencia-pba-n97361)
- PokerStars was blocked in Córdoba by local courts after a Lotería de Córdoba complaint, citing Penal Code art. 301 bis; article dated 15 Nov 2018. That was before Córdoba regulated online gambling. — [FocusGN 2018](https://focusgn.com/latinoamerica/pokerstars-fue-bloqueado-en-cordoba)
- DeucesCracked (affiliate) says online poker is in a "zona gris" in Argentina with no specific provincial regulation, and that Argentines can use international rooms. — [DeucesCracked AR](https://www.deucescracked.com/ar/poker)
- Latin America in the traffic table: LatPoker (247) and BetPlay Poker (222) are labeled "South American". — [VIP-Grinders](https://www.vip-grinders.com/research/online-poker-traffic-report/)

### Inferences
- The conflict between Yogonet (poker allowed within the PBA framework) and the affiliate view (unregulated) is not resolved. Possibly the legal framework covers poker but no licensee offers a ring-fenced poker room, but no source confirms that.
- No evidence found of a ring-fenced Argentine poker pool, so liquidity for Argentine residents is the global pool (GG, Stars) unless geo-blocked.

### Gaps
- No official IPLyC, LOTBA, Lotería de Córdoba or Mendoza (Instituto de Juegos y Casinos) licensee lists were retrieved. No source confirms whether GG, Stars, ACR, Winamax, 888, iPoker or the app clubs accept or block Argentine registrations. Argentina-specific terms pages (e.g., GG's list of restricted countries) were not fetched. No data on LatAm availability beyond the two networks above. Tax treatment of winnings and a legal opinion on playing on unlicensed sites were not obtained (Córdoba's 2018 action cited criminal provisions against operators, not players).

---

## 6. Platform-by-platform quick summary (confidence tiers)

### Takeaway
Policy hierarchy from strictest to most permissive on assistive tools: CoinPoker and GG (no third-party tools running alongside), then ACR (RTA prohibited, other detail unknown), then Stars (numeric HUD and basic charts allowed), then iPoker/888 (reportedly HUDs allowed, low confidence).

### Cited Findings
- GGPoker: HUD, trackers, window tools and other alongside-client tools banned from 1 Dec 2026 with in-client scanning. — [PokerStrategy](https://www.pokerstrategy.com/news/world-of-poker/ggpoker-reveal-how-their-third-party-tool-ban-will-work/)
- PokerStars: numeric HUD allowed, simple unopened-pot charts allowed, RTA and AI advice banned. — [PokerStars](https://www.pokerstars.com/poker/room/prohibited/)
- CoinPoker: no HUDs, no trackers, no solvers, no VMs. — [PokerListings](https://www.pokerlistings.com/news/hud-is-done-coinpoker-updated-policies-for-third-party-tools-software)
- ACR: RTA prohibited, permanent bans, victims refunded. — [PokerListings](https://www.pokerlistings.com/news/third-times-a-charm-acr-poker-handles-yet-another-rta-controversy)
- PartyPoker (extra): PokerNews published a June 2026 piece on its HUD rules, not read. — [PokerNews](https://www.pokernews.com/news/promotions/2026/06/does-partypoker-allow-huds-in-2026-51434.htm)

### Inferences
- A tool that gives any in-hand recommendation is prohibited everywhere found. Post-session study tools (solvers used away from the table, hand-review) are not addressed explicitly by any fetched text except in the form "while the software is open" (Stars) or "alongside the client" (CoinPoker, GG).

### Gaps
- Winamax, iPoker, 888, ACR hand-history and HUD text; all app clubs; PartyPoker details.
