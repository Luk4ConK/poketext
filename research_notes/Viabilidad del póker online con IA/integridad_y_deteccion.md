# Online poker integrity: RTA, bots, collusion, superusers/ghosting, detection and enforcement (focus 2022-2026)

Research date: 2026-12-19. Method: web search plus page fetches. Many search summaries were secondary, so only items I fetched or that appeared in search snippets are listed. Anything unverified is flagged. No evasion methods are documented here. Detection is described only at the level platforms or media disclose.

## 1. Notable RTA cases and enforcement (GGPoker, PokerStars, ACR/WPN, WPT Global, 888, iPoker, Winamax, CoinPoker)

### Takeaway
RTA enforcement is now routine and public at GGPoker, PokerStars, WPT Global, 888 and iPoker. The standard sanction is a permanent ban plus confiscation of balance and winnings, redistributed to affected players. Documented cases are mostly software RTA on the same device or a connected one, or human coaching over private channels. I found no public case that specifically describes an "external camera + AI + human clicks" setup. The closest analogues are second-computer RTA and voice or human-in-the-loop advice. GGPoker admitted in Oct 2025 that "real-time assistance through private communication channels remains challenging to prevent."

### Cited Findings
- **GGPoker, Sept 2020 (pre-window baseline):** 40 accounts banned for RTA and 40 warned. Funds were confiscated from 13 accounts, totalling $1,175,305 (about $1.2M). 4,329 players were later compensated, averaging about $272 each, with reported payouts from about $40 to over $1,500. The Fedor Kruse accusation was never confirmed as a ban. — [PokerNews 2020](https://www.pokernews.com/news/2020/09/ggpoker-responds-cheating-scandal-38050.htm); [Pokerfuse refunds](https://pokerfuse.com/news/poker-room-news/211765-ggpoker-reimburses-over-4000-players-following-recent-rta/); [search summary of the figures](https://www.pokernews.com/news/2020/09/ggpoker-responds-cheating-scandal-38050.htm)
- **PokerStars, 2019 and 2022-2023:** 2019 redistribution of $1.87M to affected customers. Pokerfuse (Oct 6, 2023) reports a "more than 95%" proactive in-client detection rate, with about 5% of closed accounts first spotted by players. — [Pokerfuse Oct 2023](https://pokerfuse.com/news/poker-room-news/219952-inside-pokerstars-arsenal-how-it-combats-rta/). The 95% figure is a company claim, not independently verified.
- **PokerStars, July 2022:** Anyone expelled for game integrity reasons is automatically barred from PokerStars live events. — [PokerNews 2022](https://www.pokernews.com/news/2022/07/pokerstars-online-poker-cheaters-ban-41542.htm)
- **888poker, 2023 (reported Jan 2024, updated Jul 2025):** 161 accounts blocked for RTA or AI bots. Over $100K was recovered from cheaters and about $250K was added from 888's own funds, for $362,893 refunded to 4,068 players. 888 cited "increased investment in detection" and player reports. — [PokerListings](https://www.pokerlistings.com/news/888poker-catches-161-rta-users-refunds-over-360-000)
- **GGPoker, Mar 2025:** 31 accounts banned, identified in cooperation with GTO Wizard. GTO Wizard launched a "Fair Play Check" that shows whether a board was solved on its tool within a time frame. GGPoker's stated principle is "individual vs. individual, not individual vs. machine." Integrity Ambassador Fedor Holz said banned players would also be barred from WSOP live events. — [PokerNews Mar 2025](https://www.pokernews.com/news/2025/03/ggpoker-and-gto-wizard-team-up-to-keep-poker-fair-48110.htm); [PokerNews Holz](https://www.pokernews.com/news/2025/03/fedor-holz-hints-at-wsop-bans-for-ggpoker-rule-breakers-48061.htm)
- **WPT Global, Jan-May 2025:** $166,885.07 seized and all redistributed. WPT Global has an integrity team of more than 50 people and an AI tool called "AceGuardian" for bots, collusion and prohibited software. It runs a reward program for reporters ("Rewarding Integrity in Poker", RIP), which has paid "six-figure rewards" in some cases. It banned streamer Alan Finn in May 2025 for apparently using charts on stream; an internal review of his account is mentioned. Pokerfuse reported the PartyPoker figures in the same article: 291 accounts banned in 2024 with over $70K returned, and 40 accounts with $2,700 in Q1 2025. — [Pokerfuse Jun 26 2025](https://pokerfuse.com/news/poker-room-news/222292-wpt-global-shares-first-ever-cheating-report/); [PokerNews May 2025](https://www.pokernews.com/news/2025/05/wpt-global-bans-poker-streamer-48544.htm)
- **WPT Global, Apr 9 2026:** Says it uses big-data analytics and neural-network risk controls to monitor play in real time for hand sharing, AI-assisted play and abnormal collaboration. Violators' accounts are frozen, funds are returned to affected players, reporters are rewarded, and banned-account lists will be published regularly. No names or amounts were given. — [Pokerfuse Rail wk 15 2026](https://pokerfuse.com/the-rail/2026/15/?post=4534)
- **GGPoker GGMillion$ coaching case (Oct 14-22, 2025):** At a GGMillion$ final table ($10,300 buy-in), China-based player "RealOA" received live advice from GGPoker ambassador Ren "Tony" Lin. Third-place finisher "Buzzcut" ($213,273) posted screenshots and chat logs on Oct 18. On Oct 22 GGPoker permanently banned RealOA across GGPoker, WSOP and partners and seized $250,523. Lin was indefinitely suspended and paid $96,380. The $346,903 first-place prize was redistributed to affected players, including Adrian Mateos and Kelvin Kerber. Lin said he gave advice without realising it broke the rules and denied profiting. GGPoker stated: "real-time assistance through private communication channels remains challenging to prevent." Lin was disqualified from WSOP Super Circuit Cyprus before Day 2. — [PokerNews Oct 2025](https://www.pokernews.com/news/2025/10/bans-handed-out-after-real-time-poker-coaching-scandal-49905.htm)
  - The same case drew boycott and anti-Chinese-bias allegations from some Chinese players. Those claims rest on anonymous sources and are unverified allegations. — [SoMuchPoker](https://somuchpoker.com/news/ggpoker-faces-massive-backlash-boycotts-and-uninstalls-in-china-over-controversial-penalties)
  - Lin later returned to the WSOP, with reports of "no longer suspended" in Feb 2026. — [PokerStrategy](https://www.pokerstrategy.com/news/world-of-poker/Ren-Lin-no-longer-suspended-by-the-WSOP_138518/) (title only; not fetched)
- **GGPoker "Olive Branch Initiative" (Sept 2025):** Banned players, including those who say they were wrongly accused, could apply before Oct 1, 2025, with decisions by Nov 1. Reinstatement is case by case. The number of reinstatements is not public. — [PokerListings](https://www.pokerlistings.com/news/ggpoker-started-an-olive-branch-amnesty-process-players-can-apply-before-october-1st-2025)
- **ACR/WPN RTA-chart controversies:** Ambassadors Nacho Barbero (Jan 2025) and Ebony Kenney (Feb 2025) were shown playing with a GTO Wizard chart or window on screen. ACR investigated and cleared both of rule violations. — [PokerListings](https://www.pokerlistings.com/news/third-times-a-charm-acr-poker-handles-yet-another-rta-controversy); [PokerNews Kenney](https://www.pokernews.com/news/2025/02/acr-poker-ebony-kenney-rta-chart-48000.htm)
- **ACR "TrenirusGTO" case:** PokerListings dates a video of a WPN-site player using RTA software to Sept 16, 2026. The account was allegedly promoting the tool for sale. ACR named the account "UGLYRETD" (created 8/2/2026, deposits $14.13, 111 hands total, net loss $13.12), banned it and refunded seven players within 24 hours. WPN CEO Phil Nagy said RTA users are banned. Critics said ACR shifted security work to players and that this was a marketing move. — [PokerListings](https://www.pokerlistings.com/news/third-times-a-charm-acr-poker-handles-yet-another-rta-controversy); [Gambling911](https://www.gambling911.com/acr-poker-rta-trenirusgto). Note: a search-engine summary placed the same account in 2025; the PokerListings page dates it Sept 2026. Treat the date as 2026 per the primary article, but verify.
- **iPoker network (Playtech):** Does not disclose bans or numbers ("no value in doing so"). Describes fingerprinting play styles, GTO-adherence analysis (GTO Wizard partnership "in its infancy"), audits of all accounts, CAPTCHAs and "real-time Turing tests," requests for videos of play, and anonymised nicknames until the big blind to limit data mining. It says cross-operator bans are not automatic, but it can pair accounts in other ways. — [PokerStrategy (updated Feb 2026)](https://www.pokerstrategy.com/news/world-of-poker/How-iPoker-is-dealing-with-RTA-Bots-and-Mass-Data-Analysis_131143/)
- **WSOP Online (Oct 2024):** Called integrity a "critical issue" in a public statement on RTA. — [PokerNews Oct 2024](https://www.pokernews.com/news/2024/10/wsop-online-rta-statement-47222.htm) (title only; not fetched)
- **Live-event analogues:** WSOP Rule 64 bans electronic assistance in the tournament room. Chih Fan was penalised in summer 2025 for allegedly watching a video containing a GTO chart. WSOP Europe banned electronic devices at tables in late stages (Apr 2026). — [PokerNews top stories 2025](https://www.pokernews.com/news/2025/12/top-stories-of-2025-cheating-technology-fears-rise-50115.htm); [Pokerfuse Rail wk 15 2026](https://pokerfuse.com/the-rail/2026/15/?post=4534)
- **Human-in-the-loop evidence:** On Mar 13, 2025 Mike Holtz posted photos of a player who stayed silent until the person being watched faced a decision, then spoke into headphones and the player acted (live setting; a single allegation with 63 chat members said to be able to confirm). The same piece argues voice-based RTA is hard to prove because it needs video, a persistent change in play, or a confession. — [PokerListings, "Voice RTA"](https://www.pokerlistings.com/blog/voice-rta-pokers-untraceable-evil) (opinion piece, updated Jul 24 2026)
- **Second-computer RTA:** One reported case had the poker client on one computer and RTA software on a second computer and monitor. A security-focused source says room software cannot access other tools that could be used for RTA. — search summary of [PokerNews, "What is RTA?"](https://www.pokernews.com/news/2020/10/what-is-meant-by-real-time-assistance-rta-38054.htm) and [PokerListings](https://www.pokerlistings.com/blog/voice-rta-pokers-untraceable-evil). I did not read the PokerNews page directly.
- **Winamax:** I found no public Winamax RTA ban report. The only item was a multi-accounting case (pro Ivan Deyra, €83,300 withdrawn from the winning account, prize redistributed; date unclear). — [PokerTube](https://www.pokertube.com/article/winamax-team-pro-ivan-deyra-banned-over-multi-accounting)
- **CoinPoker:** No source found.

### Inferences
- Enforcement is heavily reactive: the most visible cases came from player or streamer evidence (Buzzcut, livestream charts, an ACR video, bot hunters). Platforms hold the statistical data but most public disclosures were prompted by outside pressure.
- Confiscation and redistribution sizes scale with stakes. $1.2M in 2020 and $346,903 in 2025 show that high-stakes accounts carry the largest exposure.
- A camera-based design would sit in the gap GGPoker itself acknowledges (off-device assistance), so its detection would likely rely on play-pattern statistics rather than device scanning. That is an inference; no platform said this.

### Gaps
- No public case that specifically involves a phone/camera pointed at the screen feeding AI advice to a human who then clicks.
- No Winamax, CoinPoker or partypoker-specific RTA case figures found beyond the WPT Global/PartyPoker figures above.
- PokerStars 2024-2026 ban counts not found (the "2026 anti-cheating measures" article is promotional, low reliability; see section 4).

## 2. Bot rings and bot farms (2022-2026)

### Takeaway
Bot problems are most visible on smaller, weakly policed networks (ACR/WPN, QQPK). Community "bot hunters" drove the discoveries. Operators responded with mass bans, usually after public exposure.

### Cited Findings
- **ACR/WPN, Jan-May 2024:** In Jan 2024 a Two Plus Two poster reported hundreds of bot accounts. ACR's $100K bot challenge was announced around Jan 5 and cancelled within days after a user claimed a working bot; ACR called the offer a "mistake." In late April 2024, during ACR's "The Venom" tournament, four bot accounts were banned mid-event (their stacks represented about $230,000 in buy-ins). Bot hunter Vojtech Cervinka then documented 50+ banned accounts that had reportedly profited about $240,000 before rakeback. ACR-sponsored pros publicly denied that bots existed on the network. — [VegasSlotsOnline May 3 2024](https://www.vegasslotsonline.com/news/2024/05/03/bots-caught-banned-in-the-middle-of-acrs-the-venom-tournament/)
- **WPN earlier history:** PokerNews reported in Oct 2019 that WPN was reportedly overrun with bots. — [PokerNews 2019](https://www.pokernews.com/news/2019/10/wpn-overrun-bots-not-paying-rakeback-35618.htm) (outside window)
- **QQPK, Sept-Oct 2026:** A Two Plus Two community investigation flagged about 2,587 suspicious accounts. On Oct 13, 2026 QQPK said it permanently banned 724 for unauthorised automated play and restricted their balances. It later reported checking 2,913 accounts and identifying 893 bots, with $64,627 confiscated, and said MTT players would be compensated. Cervinka separately named 11,469 accounts and estimated about 12,000 bots on the platform. An analyst claimed over 70% of reviewed hands were bot-played. The researchers said they did not establish operator involvement or RNG manipulation. The 11,469 and 70% figures are unverified claims. — [SoMuchPoker](https://somuchpoker.com/news/qqpk-bot-investigation); [Gambling.com](https://www.gambling.com/news/qqpk-poker-bot-claims-11-469-accounts-named); [PokerListings](https://www.pokerlistings.com/news/over-800-bots-or-more-the-madness-surrounding-qqpk) (search snippets, not fetched)
- **888poker:** Said it is implementing technology to disable bots in 2024 (no details). — [PokerListings](https://www.pokerlistings.com/news/888poker-catches-161-rta-users-refunds-over-360-000)
- **App-based clubs (PPPoker, ClubGG, etc.):** I found no verified, dated bot-ring or collusion case in club apps in 2022-2026. Search turned up only app-store listings and an unverified user review.

### Inferences
- Bot detection by operators tends to follow community statistical work, not the reverse, on smaller networks.

### Gaps
- No documented large bot farm case for GGPoker or PokerStars in 2022-2026.
- No data on club-app collusion rings (private-club software offers little public reporting).

## 3. Superuser / ghosting / "god mode" / collusion

### Takeaway
Superuser cases in 2023 and 2026 were driven by client-side flaws or compromised third-party tools, not insiders. Ghosting (someone else playing a registered account) was caught by GGPoker in Nov 2025 before a final table resumed.

### Cited Findings
- **GGPoker "MoneyTaker69," Dec 2023:** A "Thumbs Up/Down" table-reaction feature leaked client-side data. The player modified the client and intercepted packets to estimate all-in equity. GGPoker issued an emergency update Dec 16. A 2+2 user alleged superusing on Dec 28, and GGPoker announced the ban Dec 29 (about 15 hours later). $29,795 was confiscated; GGPoker said hole cards were not accessed. SoMuchPoker reports an estimated $230,000 in illicit winnings, of which $85,000 was seized; this contradicts the $29,795 figure and is unreconciled. — [PokerNews Dec 2023](https://www.pokernews.com/news/2023/12/ggpoker-bans-superuser-moneytaker69-45174.htm); [SoMuchPoker](https://somuchpoker.com/news/ggpoker-faces-massive-backlash-boycotts-and-uninstalls-in-china-over-controversial-penalties)
- **GGPoker ghosting, Nov 2025:** Chip leader "Hinaru" was blinded out at a GGMillion$ final table after GGPoker's security found the account was operated by someone other than the registered holder. $115,752 (5th place) was cancelled and redistributed, and the account and the unidentified operator were permanently banned. The trigger signal was not disclosed. — [Pokerfuse Nov 14 2025](https://pokerfuse.com/latest-news/2025/11/another-ghosting-scandal-hits-ggpoker-115k/)
- **Jurojin / IntuitiveTables compromise, Sept-Oct 2026:** A remote-access tool ("MeshAgent") was reportedly hidden in compromised versions of Jurojin and IntuitiveTables, letting a controller watch some high-stakes players' screens and see hole cards. Around 30 high-stakes players were reportedly targeted. Named victim Ignacio Moron estimated losses of $100K-$200K, including $60K in 15 minutes. The account "Paul Gregg" is alleged (unverified; no direct evidence of installation or control) to have used this. An unnamed unregulated site reportedly confiscated $100,000 from the account and refunded players. About 100 players reportedly raised suspicions with sites over the years. GGPoker received a report from Patrick Howard in Sept 2026 and said it would investigate. Jurojin said the operation was targeted and by a known cheater. — [PokerNews Oct 2026](https://pokernews.com/news/2026/10/poker-sites-warned-about-superuser-account-52532.htm); [PokerNews Jurojin statement](https://pokernews.com/news/2026/10/jurojin-speaks-after-superuser-scandal-52575.htm) (snippet only); [RG.org](https://rg.org/news/gambling-industry/poker-malware-jurojin-intuitivetables-hole-cards-superuser) (snippet only)
- **Collusion/ hand sharing:** WPT Global lists collusion detection in its AceGuardian and 2026 neural-network controls; no named collusion ring case with amounts was found for 2022-2026 beyond QQPK (collusion confirmed per a PlayUSA headline I did not read).
- **Live, outside scope but notable:** Mike Postle / Stones Gambling Hall (2019 stream cheating allegation). The federal suit was dismissed in June 2020 (judge said poker losses were not recoverable under California law). 60 of the plaintiffs settled with Stones and manager Kuraitis in Sept 2020 for an undisclosed amount. No criminal conviction. — [PokerNews 2020 dismissal](https://www.pokernews.com/news/2020/06/plaintiffs-case-against-mike-postle-dismissed-by-judge-37385.htm); [PokerNews settlement](https://www.pokernews.com/news/2020/09/settlement-finalized-60-plaintiffs-stones-kuraitis-37936.htm)
- **Live 2025:** RFID marked cards at a Houston card room (summer 2025); Carlito banned for life, $2,700 confiscated; shuffler hack demo by WIRED (Oct 2025). — [PokerNews top stories 2025](https://www.pokernews.com/news/2025/12/top-stories-of-2025-cheating-technology-fears-rise-50115.htm)
- **Hustler Casino Live "jack-four" hand:** Tom Dwan said "the hand wasn't clean" (Apr 10, 2026), no specifics. — [Pokerfuse Rail wk 15 2026](https://pokerfuse.com/the-rail/2026/15/?post=4534)

### Inferences
- The attack surface is shifting from the poker server to the player's machine. That is why GGPoker is now policing the client environment (section 4).

### Gaps
- Final outcome of the Paul Gregg/Jurojin investigation not found; GGPoker's conclusions not located.
- No verified club-app superuser case found.

## 4. Detection: what platforms publicly say

### Takeaway
Publicly disclosed detection is mostly statistical (decision quality versus solver lines, win-rate anomalies, behavioural patterns), plus client environment monitoring on the PC, plus human review and player reports. Operators say little about separate-device RTA, and GGPoker's own anti-capture feature targets software capture, not a physical camera.

### Cited Findings
- **PokerStars (Oct 2023):** Real-time monitoring of decisions and actions such as mouse clicks, multi-source data, GTO-line frequency, what programs run concurrently, how the player's setup interacts with the client, and in-house tools integrated into the OS. Hand histories remain analysable after the client closes. Alerts go to an experienced agent, then a second agent. Follow-up can include temporary suspension, requests for information, and phone or video calls asking the player to record a typical session. The article has no statement on second-device RTA. — [Pokerfuse](https://pokerfuse.com/news/poker-room-news/219952-inside-pokerstars-arsenal-how-it-combats-rta/); [PokerNews Oct 2023](https://www.pokernews.com/news/2023/10/pokerstars-battle-against-real-time-assistance-44628.htm) (snippet)
- **GGPoker, Oct 18 2026 security update:** "Screen Guard" keeps tables out of screenshots, recordings and remote-viewing apps. "Connection Monitor" warns about suspicious remote-control connections; "DNS Check" monitors for hijacking. A new "Abnormally High Win Rate" (WAD) detector flags unusually high win rates over a sample, aimed at superusers. GGPoker also bans running third-party poker tools (Jurojin, PokerTracker 4, Hand2Note, HM3, DriveHUD2, Equilab) alongside the client. OS support will drop Windows 7/8/8.1 and macOS 11 in 2027. — [Pokerfuse Oct 2026](https://pokerfuse.com/latest-news/2026/10/ggpoker-takes-security-next-level-five-new/); [PokerStrategy Oct 20 2026](https://www.pokerstrategy.com/news/world-of-poker/will-more-sites-ban-third-party-tools/)
- **GGPoker + GTO Wizard (Mar 2025):** Third-party solver vendor data used to flag suspicious solver use. — [PokerNews](https://www.pokernews.com/news/2025/03/ggpoker-and-gto-wizard-team-up-to-keep-poker-fair-48110.htm)
- **GGPoker (Oct 2025):** Says it relies on "monitoring and hand analysis." — [PokerNews](https://www.pokernews.com/news/2025/10/bans-handed-out-after-real-time-poker-coaching-scandal-49905.htm)
- **WPT Global:** AceGuardian AI, GTO Wizard data, reporter rewards, livestream observation, 50+ staff. April 2026: neural-network risk control. — [Pokerfuse](https://pokerfuse.com/news/poker-room-news/222292-wpt-global-shares-first-ever-cheating-report/)
- **iPoker:** Play-style fingerprinting, GTO adherence, CAPTCHAs, video requests, anonymised nicknames. — [PokerStrategy](https://www.pokerstrategy.com/news/world-of-poker/How-iPoker-is-dealing-with-RTA-Bots-and-Mass-Data-Analysis_131143/)
- **ACR/WPN:** Phil Nagy said ACR shows all hole cards at final tables (a hand-review tool) and bans RTA. — [PokerListings](https://www.pokerlistings.com/news/third-times-a-charm-acr-poker-handles-yet-another-rta-controversy)
- **Third-party integrity vendors:** GeoComply markets a "Poker Integrity" product (page not fetched; details unknown). — [GeoComply](https://www.geocomply.com/poker-integrity/)
- **Limits stated by commentators:** Rooms cannot monitor other devices or audio in most countries; a room must show the advice was accurate and followed. — [PokerListings Voice RTA](https://www.pokerlistings.com/blog/voice-rta-pokers-untraceable-evil) (opinion)
- **Mandatory webcam/selfie verification:** I found no confirmed public example of mandatory webcam monitoring during play. The 2026 DeucesCracked article claims periodic biometric checks at PokerStars, but it is low reliability (see below).
- **Low-reliability claim:** DeucesCracked says PokerStars rolled out 2026 measures (solver/chart ban, behavioural algorithm, biometrics, quantum-secure RNG, 85% drop in collusion, etc.). The page has unsourced statistics, internal inconsistencies, vague technical claims and affiliate incentives. A second search found no official PokerStars confirmation. Do not rely on it. — [DeucesCracked](https://www.deucescracked.com/blog/pokerstars-introduces-revolutionary-anti-cheating-measures-for-2026)

### Inferences
- A statistical approach (accuracy versus solver baselines, timing, win rate) does not depend on where the advice comes from, so it is the main publicly described control that would apply to a camera-based setup. Whether it catches a well-calibrated human-clicked system is unknown from public sources.
- Platform disclosure is deliberately limited (iPoker states this explicitly).

### Gaps
- No platform publicly says how it detects advice delivered through a separate device.
- No public false-positive/false-negative rates from an independent party. The only error-adjacent evidence is the Olive Branch amnesty and the ACR ambassador clearances.

## 5. Legal exposure

### Takeaway
Criminal prosecution for online poker cheating is rare and the record is mixed. Most consequences are contractual (ban, confiscation). No RTA-specific prosecution found.

### Cited Findings
- **UK, Jan 2015:** Gambling Commission announced an online poker player jailed for fraud and ordered to repay £1M, described as the first such prosecution (defendant unnamed on the page, sentence length not stated). Outside the 2022-2026 window. — [Gambling Commission](https://www.gamblingcommission.gov.uk/news/article/prison-for-online-poker-cheat-ordered-to-pay-back-gbp1m)
- **Sweden:** Five people convicted of aggravated fraud for running a poker bot on Svenska Spel were acquitted on appeal because harm or gain was not proven; about $450K was returned to over 25,000 players. Date not confirmed in my search snippet. — [Card Player](https://cardplayer.com/poker-news/20039-swedish-court-overturns-poker-bot-convictions)
- **South Korea:** Police arrested 33 bot operators (2009-era). — [search snippet](https://www.darkreading.com/risk/hackers-busted-in-online-poker-cheats)
- **US civil:** Postle suit dismissed in 2020 (losses not recoverable under California law); settlement for 60 plaintiffs (undisclosed amount). — see section 3.
- No 2022-2026 criminal case for RTA, bot rings or superusers found.

### Inferences
- Realistic exposure for an RTA user on a regulated or offshore site is account loss, balance confiscation, cross-network and live-event bans (GGPoker/WSOP, PokerStars live), and reputational harm. Criminal liability would depend on jurisdiction and site terms, and I found no precedent in the window.

### Gaps
- No jurisdiction-by-jurisdiction analysis; I did not find law-firm analyses of RTA under fraud statutes.

## 6. Market for RTA and bots

### Takeaway
RTA products exist and are advertised, often as "training" tools. I found no documented case of a commercial RTA vendor being shut down, only user bans.

### Cited Findings
- Discord and social media were reported flooded with RTA ads; "ZeroSolver" advertised as "the most powerful RTA tool on the market" (outcome unknown). — [PlayUSA](https://www.playusa.com/news/cheating-software-sparks-new-outcry-online-poker/) (fetch failed 403; relied on search summary)
- The TrenirusGTO video (Sept 2026) allegedly showed a tool being promoted for sale; ACR banned the user account. — [PokerListings](https://www.pokerlistings.com/news/third-times-a-charm-acr-poker-handles-yet-another-rta-controversy)
- ACR's bot bounty ($100K) was cancelled after a claim of a working bot. — [VegasSlotsOnline](https://www.vegasslotsonline.com/news/2024/05/03/bots-caught-banned-in-the-middle-of-acrs-the-venom-tournament/)
- GTO Wizard (a legitimate solver vendor) cooperates with GGPoker and iPoker on detection. — see sections 1 and 4.

### Gaps
- No evidence on vendor shutdowns, legal actions against vendors, or sales volumes.

## 7. Industry trends 2025-2026 and player sentiment

### Takeaway
Detection capability is rising but the focus is moving to client security, win-rate anomaly detection, solver-vendor partnerships and rewards for reporters, while off-device assistance is openly called hard to prevent. Trust is strained by both cheating events and inconsistent enforcement.

### Cited Findings
- PokerNews called "Cheating Technology Fears Rise" its #10 story of 2025, describing a shift to technology-based cheating and warning that private games and unmaintained shufflers are the main risk. — [PokerNews Dec 2025](https://www.pokernews.com/news/2025/12/top-stories-of-2025-cheating-technology-fears-rise-50115.htm)
- Players criticised the refund system and enforcement consistency. — [PokerListings](https://www.pokerlistings.com/news/why-players-are-unhappy-when-poker-rooms-refund-money-after-banning-cheaters) (headline only)
- GGPoker's Oct 2026 client lockdown (third-party tool ban, Screen Guard) responds directly to the Jurojin/IntuitiveTables compromise. — see section 4.
- Survey evidence on recreational trust: one blog cites a 2023 survey (20% suspect bots) with no verified source. I found no reliable 2026 survey. — search summary only, unreliable.
- The Olive Branch amnesty, the reinstatement of Ren Lin and the ACR ambassador clearances show enforcement is contested.

### Inferences
- The industry trend points to stricter, more intrusive client controls and more public enforcement reporting, so detection capability for software-based RTA is rising. The detection of off-device advice appears to depend mostly on statistical play analysis.

### Gaps
- No reliable quantitative data on recreational player attrition or trust.
- No official PokerStars 2026 integrity announcement found.
- Several sources were search snippets rather than fully read pages; those are marked above.
