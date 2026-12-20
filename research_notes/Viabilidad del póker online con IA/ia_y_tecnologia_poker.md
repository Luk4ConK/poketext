# IA y tecnología para póker (estado a dic-2026)

Etiquetas: **[D]** demostrado (publicado/medido), **[V]** reclamado por vendedor, **[T]** teórico/no verificado. Varias fuentes secundarias son sitios de afiliados/SEO; se marca cuando es así. Nota: no se pudo abrir el paper de Pluribus por web, pero se extrajo el PDF local (par.nsf.gov), por lo que esas cifras son primarias.

## 1. Hitos de IA de póker y resultados publicados

### Takeaway
La superioridad sobre humanos está demostrada en heads-up (HU) y, con muestras pequeñas, en 6-max (Pluribus, 2019). No hay evidencia publicada (revisada por pares) de un sistema superhumano multiway actual equivalente a Pluribus fuera de ese paper; los sistemas comerciales (GTO Wizard AI) se evalúan HU contra Slumbot y LLMs. Ningún resultado demuestra una IA ganando de forma sostenida en mesas online reales.

### Cited Findings
- [D] DeepStack: 44.852 manos HU, 33 profesionales (11 completaron 3.000 manos); ganó 492 mbb/g en bruto, 486 mbb/g con AIVAT; venció con significancia a 10 de 11; el mejor humano perdía ~70 mbb/g — [arXiv 1701.01724](https://arxiv.org/pdf/1701.01724) (resumen vía búsqueda, ver [Nature news](https://www.nature.com/news/how-rival-bots-battled-their-way-to-poker-supremacy-1.21580))
- [D] Libratus (ene-2017): 120.000 manos, 20 días, 4 especialistas HU top-10; ~147 mbb/mano, 99,98% significancia; no usa AIVAT; ganó 1.766.250 fichas — [CMU](https://www.cmu.edu/news/stories/archives/2017/december/ai-inner-workings.html), [vip-grinders](https://www.vip-grinders.com/news/ai-poker-bots/)
- [D] Cepheus (ene-2015) "esencialmente resolvió" HU limit; NLHE no está resuelto — [vip-grinders](https://www.vip-grinders.com/news/ai-poker-bots/) (fuente secundaria)
- [D] Pluribus (Science, jul-2019), 6 jugadores NLHE, AIVAT aplicado, t-test unilateral al 95%:
  - 5 humanos + 1 IA, 10.000 manos en 12 días: +48 mbb/game, error estándar 25, p=0,028. Los autores señalan que no se puede aplicar AIVAT a los humanos, por lo que no se puede medir el winrate individual humano.
  - 1 humano (Chris Ferguson, Darren Elias; 5.000 manos c/u) + 5 copias de IA: la IA ganó +32 mbb/game, EE 15, p=0,014 (Elias -40, p=0,033; Ferguson -25, p=0,107, no significativo).
  - Los humanos habían ganado >1 M$ en póker; 13 profesionales en el pool; incentivo de 50.000 $.
  - Cómputo: blueprint en 8 días en un servidor de 64 núcleos, 12.400 horas-núcleo, <512 GB RAM, ~144 $ a precios spot de nube; en juego, 2 CPUs Haswell E5-2695 v3 y <128 GB. La IA no se adapta ni modela a oponentes.
  - Fuente primaria: Brown & Sandholm, Science 365:885 ([PDF par.nsf.gov](https://par.nsf.gov/servlets/purl/10119653); [abstract](https://ui.adsabs.harvard.edu/abs/2019Sci...365..885B))
- [D] Student of Games (Science Advances, 15-nov-2023): algoritmo unificado (ajedrez, Go, póker, Scotland Yard); venció a Slumbot en HU; en Go/ajedrez no iguala a motores especializados — [PMC](https://pmc.ncbi.nlm.nih.gov/articles/PMC10651118), [LiveScience](https://www.livescience.com/technology/artificial-intelligence/student-of-games-is-the-1st-ai-master-different-games-like-chess-and-poker)
- [D] ReBeL (Meta, 2020): RL + búsqueda; superhumano en HU NLHE con poco conocimiento de dominio; compara contra Slumbot/BabyTartanian8 — [arXiv 2007.13544](https://arxiv.org/pdf/2007.13544) (cifras exactas no extraídas)
- [D, publicado por la propia empresa] GTO Wizard AI (antes Ruse AI, adquirida 2023): venció a Slumbot por 19,4 ± 4,1 bb/100 en 150.000 manos con AIVAT, stacks de 200 bb (el paper dice 2022; prensa dice 2023). Resuelve en tiempo real vs. Slumbot, que usa estrategia precomputada con abstracciones — [arXiv 2603.23660](https://arxiv.org/html/2603.23660), [PokerNews abr-2026](https://www.pokernews.com/news/2026/04/gto-wizard-ai-outperforms-gpt-5-and-grok-4-in-new-benchmark-51020.htm)
- [D] Referencia de humanos: los autores del GTO Wizard Benchmark citan que un profesional típico gana ~5 bb/100 — [arXiv 2603.23660](https://arxiv.org/html/2603.23660)
- [D, otra fuente] Otro paper (PokerSkill, 2026) cita a GTOWizard AI superando a Slumbot por 194 ± 41 mbb/mano (equivale a 19,4 bb/100) — [arXiv 2605.30094](https://arxiv.org/html/2605.30094v1)

### Inferences
- Pluribus es la única evidencia de superhumanidad 6-max; su p=0,028 con 10.000 manos es marginal y con 5 humanos distintos por día; Nash no está garantizado fuera de 2 jugadores zero-sum, es una demostración empírica.
- Un winrate "superhumano" de 20-50 bb/100 en HU contra bots/LLMs no se traduce a ganar rake-neto en mesas reales (rake, anonimato, formatos 6-max/torneos, oponentes que explotan).
- Cómputo de Pluribus (~144 $) muestra que construir una estrategia de blueprint ya no es la barrera; sí lo son el software de búsqueda, abstracción y calibración (tecnología no pública).

### Gaps
- No se encontró un sistema multiway NLHE superhumano posterior a Pluribus con resultados revisados por pares (2023-2026). GTO Wizard anuncia solver multiway (ver sección 2) pero sin benchmark independiente de precisión.
- Cifras exactas de ReBeL y SoG vs. Slumbot no extraídas.
- Sin datos de winrate de IA contra humanos en mesas online reales (solo casos de bots baneados, sección 6).

## 2. Solvers y herramientas; precios

### Takeaway
Ecosistema maduro: solvers de escritorio de pago único (Pio, GTO+, Monker, Simple Postflop) y suscripciones en la nube (GTO Wizard). Los precios varían mucho entre fuentes; verificar en el sitio del vendedor.

### Cited Findings
- [V] GTO Wizard, reestructuración de marzo 2026: planes cash y torneos fusionados; Premium y Elite suben 10-20 $/mes. Precios (mensual flexible / anual en tarifa mensual): Starter 49/39 $, Premium 99/79 $, Elite 169/139 $, Ultra (Early Bird) 279/229 $. Ultra incluye solver preflop multiway personalizado y postflop de 3 jugadores personalizado — [PokerNews mar-2026](https://www.pokernews.com/news/2026/03/gto-wizard-subscription-plans-new-features-pricing-50908.htm)
- [V] GTO Wizard: solver postflop personalizado 3-way (ago-2025), preflop multiway hasta 9 jugadores (feb-2026, Ultra), stacks hasta 250 bb; las afirmaciones de precisión son de la empresa, sin verificación independiente; un crítico dice que no difiere mucho de HRC — [PokerNews ago-2025](https://www.pokernews.com/news/2025/08/gto-wizard-becomes-even-more-powerful-3-way-postflop-spots-49408.htm), [PokerNews feb-2026](https://www.pokernews.com/news/2026/02/gto-wizard-launches-multiway-preflop-solver-50550.htm), [VegasSlotsOnline](https://www.vegasslotsonline.com/news/2026/02/06/what-are-the-consequences-of-gto-wizards-new-multi-way-pre-flop-solver/)
- [V] Solvers de escritorio (precios inconsistentes entre sitios de reseñas): PioSolver Pro ~249 $ / Edge ~475 $ (otra fuente: 249-1.099 $); GTO+ ~75 $; MonkerSolver ~449-599 $ (~499 €); Simple Postflop 159-299 $ según fuente — [expertbeacon](https://expertbeacon.com/how-much-does-a-poker-solver-cost/), [DeucesCracked](https://www.deucescracked.com/tools/gto-solvers), [vip-grinders](https://www.vip-grinders.com/?p=144391)
- [V] Entrenadores móviles: Postflop+ y Solver+ existen en la App Store — [Postflop+](https://apps.apple.com/app/id1488850006)
- [D] GTO Wizard Fair Play Check (sep-2023) y alianza GGPoker–GTO Wizard anti-RTA (mar-2025) — [vip-grinders](https://www.vip-grinders.com/news/ai-poker-bots/), [PokerNews](https://www.pokernews.com/news/2025/03/ggpoker-and-gto-wizard-team-up-to-keep-poker-fair-48110.htm)

### Inferences
- Para un sistema de estudio off-table, el coste razonable va de ~75 $ (GTO+) a ~40-230 $/mes (GTO Wizard) según necesidad de multiway.
- Los solvers de escritorio no tienen aún equivalentes fiables para multiway; esa es la zona más débil de toda la tecnología.

### Gaps
- Precios actuales de HRC, PokerTracker 4, Hand2Note, Hold'em Manager 3, Flopzilla, Equilab, DTO no encontrados.
- GG PokerCraft: no investigado (gratis para jugadores de GGPoker según conocimiento general, sin fuente aquí).
- Precios de desktop son de reseñas de afiliados y discrepan.

## 3. GTO vs. explotación; node-locking

### Takeaway
No se halló ningún estudio medido (bb/100) que cuantifique cuánto más gana la explotación frente a GTO en pools recreativos; solo teoría, opiniones y marketing.

### Cited Findings
- [T] Survey: GTO es inexplotable pero no maximiza contra errores; explotar desvía para aprovechar errores del rival — [arXiv 2401.06168](https://arxiv.org/pdf/2401.06168)
- [D como límite técnico] Con node-locking, fuera del nodo bloqueado el solver vuelve a jugar óptimo; los errores se suelen repetir en otros nodos — [PokerStrategy](https://www.pokerstrategy.com/news/content/The-limits-of-node-locking_128907/)
- [T/opinión] Sklansky: contra jugadores genuinamente no-GTO una contraestrategia puede ganar más, pero en la mayoría de juegos no conviene intentarlo — [Card Player](https://cardplayer.com/poker-news/28819-poker-strategy-with-david-sklansky-manipulating-for-a-bracelet-or-watch)
- [T] Asignar errores genéricos a todos los rivales (en vez de fugas observadas) reduce el winrate — [Card Player](https://www.cardplayer.com/?p=1039811)
- [D, indirecto] Pluribus y GTO Wizard AI no modelan oponentes y aun así vencen; PokerBench señala que mide cercanía a GTO pero no adaptación — [arXiv 2501.08328](https://arxiv.org/html/2501.08328v2)

### Inferences
- La ventaja explotativa existe en teoría, pero su magnitud depende de la fiabilidad de las lecturas (muestras pequeñas) y no está cuantificada públicamente.

### Gaps
- Sin datos empíricos de bb/100 GTO vs. explotativo; sin estudios de before/after de node-locking.

## 4. LLMs generalistas

### Takeaway
Los LLM de 2026 mejoran rápido pero siguen perdiendo claramente frente a un agente de solver en HU; son mejores como explicadores que como motores de decisión, y solo si se anclan a salida de solver/calculadoras.

### Cited Findings
- [D] GTO Wizard Benchmark (mar-2026; autores de GTO Wizard, conflicto de interés): LLMs zero-shot sin herramientas, 5.000 manos cada uno, AIVAT, HU 200 bb, contra GTO Wizard AI. Ninguno ganó. bb/100: GPT-5.3 XHigh -16 ± 3; GPT-5.4 XHigh -17,8; Claude Opus 4.6 -20,4 ± 8,6; Opus 4.5 -22,3; Gemini 3 Pro -30,1; Gemini 3.1 Pro -30,8; Gemini 2.5 Pro -39,2; Kimi K2.5 -41,4; Grok 4 High -60; GPT-4o -64,9; GPT-4 -136,2; Always Fold -64,6; Check/Call -241; All-In -381. ~2% de manos con lectura errónea (suited/offsuit). Mide solo errores de EV, no de frecuencia; tablas internas inconsistentes — [arXiv 2603.23660](https://arxiv.org/html/2603.23660)
- [D] Kaggle Game Arena poker (feb-2026, DeepMind/Kaggle; paper arXiv 2609.31473): 10 modelos, HU, 900.000 manos (round robin, 20.000 por emparejamiento), juego duplicado para reducir varianza (no AIVAT). bb/100: GPT-5.2 +46,6; o3 +29,7; Grok 4 +27,1; Opus 4.5 +17,6; Sonnet 4.5 +12,8; Gemini 3 Flash +5,5; DeepSeek V3.2 -10,1; Gemini 3 Pro -15,2; Grok 4.1 Fast -19,2; GPT-5 mini -94,9. Es un ranking relativo entre LLMs, no una medida contra solver ni humanos; IC se solapan en la zona media; las ganancias de Grok 4 vienen de pocos emparejamientos — [arXiv](https://arxiv.org/html/2609.31473v1), [pokersites.org](https://www.pokersites.org/blog/llm-poker-kaggle-game-arena-pokerskill-research-2026). Un sitio (pokergods) discrepa sobre el ganador de la final de exhibición; la clasificación de Kaggle en oct-2026 reporta modelos más recientes (GPT-5.6 Sol #1) según snippet no verificado — [Kaggle](https://www.kaggle.com/benchmarks/kaggle/poker-heads-up/versions/1)
- [D, muestra pequeña] PokerBattle.ai (oct/nov-2025): 9 LLM, dinero ficticio, $10/$20, 5 días, ~3.800 manos; o3 +36.691, Sonnet 4.5 +33.641, Grok 4 +28.796; Llama 4 quebró (VPIP >60%). El propio organizador advirtió que la muestra es pequeña — [PokerNews](https://www.pokernews.com/news/2025/11/poker-bot-battle-results-49971.htm)
- [D] PokerBench (AAAI 2025; arXiv 2501.08328): 11.000 spots (1.000 preflop, 10.000 postflop); GPT-4 el mejor entre los evaluados, pero débil; el fine-tuning sube mucho la precisión de coincidencia con GTO — [AAAI](https://ojs.aaai.org/index.php/AAAI/article/view/34814)
- [D] PokerSkill (2026, Tsinghua/CUHK-SZ): motor de contexto + habilidades basadas en reglas reduce pérdidas vs. GTOWizard en 49-61% (GPT-5.5 XHigh -132 → -57 mbb/mano; Opus 4.6 -204 → -80), aún negativo; coste ~0,30 $/mano (GPT-5.5) y ~0,07 $/mano (Claude); inconsistencias internas — [arXiv 2605.30094](https://arxiv.org/html/2605.30094v1)
- [D, dominio reducido] ToolPoker (ICLR 2026): Qwen2.5-7B con solver CFR + calculadora de equity como herramientas; gana a NFSP/DQN/DMC en Leduc y limit hold'em, pero queda ligeramente por debajo de CFR+/DeepCFR; solo juegos pequeños — [arXiv 2602.00528](https://arxiv.org/html/2602.00528v1)
- [D, otro eje] Poker Arena (jun-2026) puntúa también precisión de pot odds, outs y cartas inventadas — [arXiv 2606.13815](https://arxiv.org/pdf/2606.13815) (no leído en detalle)
- [V] Productos de coaching con IA que dicen evitar alucinaciones mediante motor determinista (p. ej. EdgeCore) — [PokerNews](https://www.pokernews.com/poker-tools/edge-core/)

### Inferences
- Tendencia clara: GPT-4 (-136) → GPT-5.3 (-16) bb/100 vs. un agente casi óptimo; aún lejos de >0. Perder 16 bb/100 contra un adversario de solver es peor que un humano medio ganador (+5).
- Para un sistema de estudio: LLM = capa de explicación/conversación sobre salidas de solver (grounding), nunca fuente de la "respuesta correcta". Esto es una inferencia respaldada por ToolPoker/PokerSkill (grounding mejora), no medido en usuarios.

### Gaps
- No hay estudio independiente que mida tasa de error de LLMs como coaches (explicaciones) ni efecto en el aprendizaje del usuario.
- Husky Hold'em Bench: no se encontró en las búsquedas.
- No hay benchmarks de LLMs en multiway/torneos con solver de referencia.

## 5. Agentes de información imperfecta y sistemas multiagente

### Takeaway
La base técnica sigue siendo CFR/CFR+ (abstracción + blueprint) más búsqueda en tiempo real (subgame solving, profundidad limitada en Pluribus, RL+búsqueda en ReBeL/SoG). Los "agentes" LLM añaden orquestación y explicación, no precisión de equilibrio.

### Cited Findings
- [D] CFR converge a Nash en 2 jugadores zero-sum; fuera de eso solo garantiza regret sublineal (Pluribus lo usa empíricamente) — [Science/Pluribus](https://par.nsf.gov/servlets/purl/10119653)
- [D] Pluribus: abstracción de acciones (1-14 tamaños de apuesta) y de información; búsqueda en tiempo real con profundidad limitada desde la segunda ronda — [Pluribus PDF](https://par.nsf.gov/servlets/purl/10119653)
- [D] ReBeL combina RL y búsqueda en estados públicos de creencia para juegos de info imperfecta; SoG lo generaliza — [arXiv 2007.13544](https://arxiv.org/pdf/2007.13544), [PMC](https://pmc.ncbi.nlm.nih.gov/articles/PMC10651118)
- [D] GTO Wizard AI resuelve en tiempo real, a diferencia de Slumbot precomputado — [arXiv 2603.23660](https://arxiv.org/html/2603.23660)
- [D] LLM + herramientas (ToolPoker, PokerSkill) como patrón de "agente" — ver sección 4.

### Inferences
- Un "agente" LLM útil para estudio sería un orquestador que llama a un solver/equity y redacta la explicación.

### Gaps
- No se investigaron variantes recientes (Deep CFR, DREAM, etc.) con fuentes.

## 6. Visión por computador y asistencia en tiempo real (nivel alto, sin guía de implementación)

### Takeaway
Técnicamente la lectura de cartas/estados de mesa es un problema resuelto a nivel académico (detección de objetos con ~98-99%+ en datasets propios, decenas de ms por imagen). Existen RTAs y bots comerciales y los operadores los prohíben y persiguen.

### Cited Findings
- [D, reportes de proyectos pequeños] YOLO para cartas: 99,5% (blackjack), 98,7% (tesis Brno), 99%+ en prueba pero con malas lecturas ocasionales que corrompen el estado en práctica (Stanford CS231n); ~45 ms/imagen local vs. ~4 s con API alojada; OCR genérico falló ~50% con cartas — [Dubach](https://philippdubach.com/posts/counting-cards-with-computer-vision/), [CS231n poker](https://cs231n.stanford.edu/2024/papers/poker-game-state-detection.pdf), [Brno](https://invenio.nusl.cz/record/619328?ln=en)
- [D] Existencia de bots/RTAs: 2015 PokerStars (~1,5 M$, estimación de jugadores); partypoker 2018-19, 277 cuentas, 734.852 $ devueltos; 888 (2023) 161 cuentas IA/RTA, 362.893 $ devueltos; CoinPoker ene-2026 98 cuentas, 156.446 $; QQPK oct-2026 724→893 cuentas — [vip-grinders](https://www.vip-grinders.com/news/ai-poker-bots/) (agregador, verificar con fuentes primarias)
- [D] Medidas anti-RTA: GGPoker prohíbe todo software de terceros (oct-2026) y compara decisiones contra manos reales; PokerStars vigila clics de ratón y precisión GTO, afirma >95% detectado proactivamente; ACR CAPTCHAs; CoinPoker prohíbe HUD/RTA/VM (jun-2026) — [vip-grinders](https://www.vip-grinders.com/news/ai-poker-bots/), [pokerfuse PokerStars](https://pokerfuse.com/news/poker-room-news/219952-inside-pokerstars-arsenal-how-it-combats-rta/), [PokerNews](https://www.pokernews.com/news/2025/03/ggpoker-and-gto-wizard-team-up-to-keep-poker-fair-48110.htm)
- Uso de RTA/bots en sitios regulados está prohibido por los términos de servicio, con confiscación de fondos y baneo.

### Inferences
- Aunque la visión funcione, la ventaja de un RTA queda limitada por: baneos y confiscación, ausencia de solver multiway fiable, y detección estadística por comparación con solver. El riesgo legal/de cuenta es el factor dominante; esto es una inferencia, no se encontró análisis económico publicado.

### Gaps
- Sin cifras de latencia de pipelines reales de RTA; fuentes de aplicación de normas en gran parte secundarias/afiliadas; sin tasas reales de detección verificadas independientemente.

## 7. Análisis de historiales y detección de fugas (post-sesión)

### Takeaway
Es el uso más legítimo y mejor respaldado: importar manos, compararlas con soluciones y obtener métricas de error y fugas por posición/street. La evidencia de mejora en winrate de estos productos es solo de vendedor.

### Cited Findings
- [V] GTO Wizard Hand History Analyzer 2.0 (dic-2024): análisis por acción preflop, posición, street, GTO Score; versión gratis con límite de análisis diarios — [PokerNews dic-2024](https://www.pokernews.com/news/promotions/2024/12/gto-wizard-unveils-upgraded-hand-history-analyzer-47632.htm), [PokerListings](https://www.pokerlistings.com/poker-tools/trackers/gto-wizard)
- [V] "Leak Finder" de GTO Wizard es un quiz que sugiere drills, no detección automática por mano — [vip-grinders](https://www.vip-grinders.com/poker-tools/gto-wizard-review/)
- [V] Trackers (PT4, H2N, HM3) y PokerCraft: no investigados con fuentes.
- [D] Limitación metodológica: AIVAT existe para IA pero no se puede aplicar a humanos, así que el winrate individual requiere muestras enormes (Pluribus paper) — [Pluribus PDF](https://par.nsf.gov/servlets/purl/10119653)

### Inferences
- Comparar contra solver mide cercanía a GTO, no EV real contra el pool; combinar con estadísticas de tracker. Con <50k manos, cualquier winrate medido tiene un IC amplio.

### Gaps
- No hay evidencia independiente de que el uso de estos analizadores mejore resultados.
- No se encontraron lanzamientos de "AI hand review" 2025-2026 distintos de los listados.

## 8. Ventaja realista: efecto del estudio con solver y ejecución humana

### Takeaway
No hay estudio publicado que cuantifique cuánto sube el winrate un humano al estudiar con solvers, ni la pérdida de EV al implementar estrategias desde memoria. Solo hay indicios cualitativos y afirmaciones de vendedores sin metodología.

### Cited Findings
- [T/opinión] Phil Galfond: practicar contra un solver puede mantener bajo el EV perdido pero seguir siendo explotable por un oponente atento — [Galfond](https://www.philgalfond.com/articles/a-pile-of-non-mistakes/)
- [D, otro contexto] Estudio citado por Scientific American: profesionales conocen la estrategia óptima pero no siempre la usan — [Scientific American](https://www.scientificamerican.com/article/the-nash-equilibrium-is-the-optimal-poker-strategy-expert-players-dont-always-use-it/) (no leído en detalle)
- [V sin verificar] Afirmaciones como "5-10% de mejora a 30 días", "42% más rápido" o "precisión 61%→78%" carecen de fuente o metodología verificable — [DeucesCracked](https://www.deucescracked.com/blog/gto-wizard-three-way-solver-cash-game-edge-2026), [vip-grinders](https://www.vip-grinders.com/poker-tools/gto-wizard-review/)
- [D] Referencia: un pro típico gana ~5 bb/100; GTO Wizard AI +19,4 bb/100 vs. Slumbot (sección 1)

### Inferences
- La brecha entre el humano y la IA se explica en parte por mezcla de frecuencias, tamaños y manejo de ramas de baja frecuencia que la memoria no cubre; los LLM (sección 4) y humanos comparten este problema de ejecución de frecuencias. Esto es una inferencia, no medida.
- Para el diseño del sistema de estudio, el valor esperable está en reducir errores grandes y en entender principios, no en replicar frecuencias exactas.

### Gaps
- Ningún dato de winrate antes/después; ningún dato de pérdida de EV por simplificación humana; todo lo cuantitativo anterior debe presentarse como no medido.
