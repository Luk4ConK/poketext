# La IA gana fuera de la mesa, no dentro

*Informe de viabilidad. Fecha de corte: 19 de diciembre de 2026. No es asesoramiento legal, fiscal ni financiero.*

**Veredicto: el sistema propuesto (cámara externa, visión por computador, motor estratégico y humano que ejecuta) es técnicamente factible pero no es un modelo de negocio viable. Es asistencia en tiempo real (RTA), una práctica prohibida en todas las salas relevantes y sancionada con baneo y confiscación de fondos, que además le saca dinero por engaño a los otros jugadores.** Existen RTA comerciales y bots, y cada año se descubren y castigan casos. PokerStars prohíbe "el uso de cualquier modelo de IA para obtener consejo sobre qué acción tomar" y aclara que la regla vale "ya sea que se use uno o más dispositivos" ([PokerStars](https://www.pokerstars.com/poker/room/prohibited/)). Por eso este informe no ofrece arquitectura, guía de construcción ni métodos de evasión para asistencia durante el juego. Lo que sí es legítimo es usar IA lejos de la mesa: solvers, entrenadores, análisis de manos después de la sesión, detección de fugas y un LLM como explicador anclado en salidas de solver. Ese camino puede llegar a USD 1.300 netos por mes, pero solo bajo condiciones exigentes. Según las simulaciones de este proyecto, hay que ser un ganador comprobado en **NL50 o más alto**, jugar **unas 7 horas por día a 6 mesas** (~60.000-72.000 manos por mes), cobrar **~30% de rakeback** y tener un bankroll de **USD 2.500-3.750 más 3-6 meses de gastos de reserva**. Aun así, el objetivo se cumple solo en **~58% de los meses** y en **~76% de los años** del escenario base. Esos winrates son supuestos, no resultados demostrados, y en el único estudio grande (datos de 2009-10) solo **~32% de los jugadores ganaba después del rake** ([PLoS ONE 2015](https://pmc.ncbi.nlm.nih.gov/articles/PMC4346402)). Mi estimación es que la probabilidad de que alguien que arranca hoy llegue a ese nivel y lo sostenga es baja, del orden de 1 en 10. Es un juicio razonado, no una cifra medida (ver la sección de probabilidades).

### Veredicto en una tabla: posible, demostrado y permitido no son lo mismo

| Pregunta | Técnicamente posible | Demostrado | Permitido | Fuente / nivel de evidencia |
|---|---|---|---|---|
| ¿La visión por computador puede leer cartas y la mesa? | Sí | En proyectos chicos: 98,7-99,5% de precisión en datasets propios, con lecturas erróneas ocasionales que corrompen el estado de la mano | No aplica por sí sola | [CS231n](https://cs231n.stanford.edu/2024/papers/poker-game-state-detection.pdf), [Dubach](https://philippdubach.com/posts/counting-cards-with-computer-vision/) |
| ¿Una IA puede superar a humanos en NLHE? | Sí | En HU (DeepStack, Libratus) y en 6-max con muestra chica (Pluribus 2019: +48 mbb/mano, p=0,028) | No en mesa real con dinero | [Pluribus, Science](https://par.nsf.gov/servlets/purl/10119653) |
| ¿Un LLM generalista sirve como motor de decisión? | Parcialmente | No: los mejores LLM pierden 16-20 bb/100 contra GTO Wizard AI en HU | No en mesa | [arXiv 2603.23660](https://arxiv.org/html/2603.23660) |
| ¿RTA con cámara + humano que hace clic? | Sí | Hay RTA y coaching humano en vivo detectados; no se halló un caso público con cámara exactamente | **No, en ninguna sala** | [PokerNews oct-2025](https://www.pokernews.com/news/2025/10/bans-handed-out-after-real-time-poker-coaching-scandal-49905.htm) |
| ¿Estudio con solver y análisis post-sesión? | Sí | El uso está extendido; la mejora de winrate solo la afirman los vendedores | **Sí**, con la sala cerrada y según la política de cada sala | [PokerNews dic-2024](https://www.pokernews.com/news/promotions/2024/12/gto-wizard-unveils-upgraded-hand-history-analyzer-47632.htm) |
| ¿USD 1.300/mes con estudio legítimo? | Sí | **Simulado, no probado**: depende de winrates supuestos | Sí (con matices legales en Argentina) | Simulaciones del proyecto |

## La cámara con IA es RTA: factible, prohibida y económicamente frágil

La hipótesis original choca con tres límites independientes. El primero es la regla. PokerStars define como prohibida "cualquier herramienta o servicio que ofrezca consejo en tiempo real sobre qué acción tomar a través de la lectura del estado actual del juego" e incluye explícitamente los modelos de IA y el uso de varios dispositivos ([PokerStars](https://www.pokerstars.com/poker/room/prohibited/)). CoinPoker prohíbe incluso la "ayuda en vivo de otras personas" y prevé la "confiscación de fondos, distribuidos entre los jugadores afectados" ([PokerListings](https://www.pokerlistings.com/news/hud-is-done-coinpoker-updated-policies-for-third-party-tools-software)). GGPoker sancionó en octubre de 2025 a un jugador que recibía coaching humano por canales privados durante una mesa final: confiscó **USD 250.523** de su cuenta, sumó USD 96.380 aportados por el coach y redistribuyó **USD 346.903** a los perjudicados ([PokerNews](https://www.pokernews.com/news/2025/10/bans-handed-out-after-real-time-poker-coaching-scandal-49905.htm)). Que la ayuda venga de una cámara y no de un programa en la misma PC no cambia nada: ninguna de las políticas relevadas permite consejo en tiempo real de ninguna fuente.

El segundo límite es el riesgo económico, que es asimétrico. La sanción típica es baneo permanente más confiscación del saldo y de las ganancias, y en GG y PokerStars se extiende a eventos en vivo como la WSOP ([PokerNews mar-2025](https://www.pokernews.com/news/2025/03/fedor-holz-hints-at-wsop-bans-for-ggpoker-rule-breakers-48061.htm), [PokerNews 2022](https://www.pokernews.com/news/2022/07/pokerstars-online-poker-cheaters-ban-41542.htm)). Un modelo que necesita acumular bankroll durante meses para producir USD 1.300 mensuales pone en juego todo ese capital cada vez que se sienta. Hay que ser honesto con un punto: GGPoker admitió que la asistencia "a través de canales privados de comunicación sigue siendo difícil de prevenir" ([PokerNews](https://www.pokernews.com/news/2025/10/bans-handed-out-after-real-time-poker-coaching-scandal-49905.htm)), y no hay tasas públicas de detección verificadas por terceros. El ">95% de detección proactiva" de PokerStars es una afirmación de la propia empresa ([Pokerfuse](https://pokerfuse.com/news/poker-room-news/219952-inside-pokerstars-arsenal-how-it-combats-rta/)). Pero la detección que las salas describen en público es estadística (cercanía a líneas de solver, tasas de victoria anómalas, patrones de tiempo) y no depende de dónde sale el consejo. Además, el sistema de la hipótesis necesita una ventaja grande y sostenida para pagar USD 1.300, que es justamente la señal que esos detectores buscan. "Difícil de detectar" no equivale a "sostenible", y en ningún caso a "permitido".

El tercer límite es técnico. El motor estratégico multiway con calidad demostrada no está disponible: Pluribus sigue siendo la única evidencia revisada por pares de un sistema superhumano en 6-max, y su significancia es marginal (10.000 manos, p=0,028) ([Science](https://par.nsf.gov/servlets/purl/10119653)). Los solvers multiway comerciales de 2025-2026 no tienen verificación independiente de precisión ([PokerNews feb-2026](https://www.pokernews.com/news/2026/02/gto-wizard-launches-multiway-preflop-solver-50550.htm)). En la parte de visión, un trabajo de Stanford encontró que una precisión del 99% en prueba igual produce lecturas erróneas que corrompen el estado de la mano en la práctica ([CS231n](https://cs231n.stanford.edu/2024/papers/poker-game-state-detection.pdf)).

Hay también un contexto argentino. La **Ley 27.834** de prevención de la ludopatía y regulación del juego online se sancionó el 26/11/2026 con 72 votos y el Ejecutivo tiene 120 días para reglamentarla ([iProfesional](https://www.iprofesional.com/politica/470204-senado-aprobo-ley-de-ludopatia-que-cambia-para-las-apuestas-online)). No trata el RTA, pero sí endurece el circuito de pagos hacia plataformas no autorizadas (ver la sección de riesgos). Y está la dimensión ética, que no es un detalle: en el caso GG de 2020 los fondos confiscados se repartieron entre **4.329 jugadores**, un promedio de ~USD 272 cada uno ([Pokerfuse](https://pokerfuse.com/news/poker-room-news/211765-ggpoker-reimburses-over-4000-players-following-recent-rta/)). La ganancia de un RTA sale del bolsillo de personas concretas que creían estar jugando contra otra persona.

## La detección se endureció entre 2023 y 2026

El patrón de los últimos tres años es claro: más casos públicos, más redistribución a las víctimas y un giro del control hacia el equipo del propio jugador.

| Fecha | Evento | Cifras | Fuente (calidad) |
|---|---|---|---|
| dic-2023 | GG, superuser "MoneyTaker69": cliente modificado que filtraba datos | USD 29.795 confiscados según GG; SoMuchPoker dice USD 85.000 de ~230.000. **Conflicto sin resolver** | [PokerNews](https://www.pokernews.com/news/2023/12/ggpoker-bans-superuser-moneytaker69-45174.htm) |
| 2023 | 888poker bloquea cuentas por RTA y bots | 161 cuentas; USD 362.893 devueltos a 4.068 jugadores | [PokerListings](https://www.pokerlistings.com/news/888poker-catches-161-rta-users-refunds-over-360-000) |
| ene-may 2024 | Bots en ACR, descubiertos por cazadores de bots de la comunidad | 50+ cuentas, ~USD 240.000 ganados | [VegasSlotsOnline](https://www.vegasslotsonline.com/news/2024/05/03/bots-caught-banned-in-the-middle-of-acrs-the-venom-tournament/) |
| mar-2025 | GG y GTO Wizard se asocian; "Fair Play Check" | 31 cuentas baneadas | [PokerNews](https://www.pokernews.com/news/2025/03/ggpoker-and-gto-wizard-team-up-to-keep-poker-fair-48110.htm) |
| ene-may 2025 | WPT Global publica su informe; IA "AceGuardian" | USD 166.885 incautados y redistribuidos | [Pokerfuse](https://pokerfuse.com/news/poker-room-news/222292-wpt-global-shares-first-ever-cheating-report/) |
| oct-2025 | GG, coaching humano en tiempo real (GGMillion$) | USD 346.903 redistribuidos | [PokerNews](https://www.pokernews.com/news/2025/10/bans-handed-out-after-real-time-poker-coaching-scandal-49905.htm) |
| nov-2025 | GG, "ghosting" (otra persona jugando la cuenta) | USD 115.752 anulados | [Pokerfuse](https://pokerfuse.com/latest-news/2025/11/another-ghosting-scandal-hits-ggpoker-115k/) |
| jun-2026 | CoinPoker prohíbe HUD, trackers, solvers, VM y ayuda humana | — | [PokerListings](https://www.pokerlistings.com/news/hud-is-done-coinpoker-updated-policies-for-third-party-tools-software) |
| sep-2026 | ACR banea la cuenta "UGLYRETD" por RTA tras un video público | 7 jugadores reembolsados en 24 h (otra fuente fecha el caso en 2025) | [PokerListings](https://www.pokerlistings.com/news/third-times-a-charm-acr-poker-handles-yet-another-rta-controversy) |
| sep-oct 2026 | Versiones comprometidas de Jurojin/IntuitiveTables expusieron las pantallas de ~30 jugadores de stakes altos | Pérdidas de una víctima: USD 100-200k (acusación) | [PokerNews](https://pokernews.com/news/2026/10/poker-sites-warned-about-superuser-account-52532.htm) |
| oct-2026 | QQPK banea bots | 893 cuentas, USD 64.627 confiscados | [SoMuchPoker](https://somuchpoker.com/news/qqpk-bot-investigation) |
| oct-dic 2026 | GG prohíbe toda herramienta de terceros abierta junto al cliente (vigente desde el 1/12/2026), suma "Screen Guard" y un detector de winrate anómalo | — | [PokerStrategy](https://www.pokerstrategy.com/news/world-of-poker/ggpoker-reveal-how-their-third-party-tool-ban-will-work/), [Pokerfuse](https://pokerfuse.com/latest-news/2026/10/ggpoker-takes-security-next-level-five-new/) |

Dos lecturas de esta tabla importan para el plan. Muchas detecciones empezaron por la comunidad (videos, cazadores de bots, capturas), no por la sala, así que la exposición no depende solo de los algoritmos del operador. Y el caso Jurojin muestra un riesgo nuevo para el jugador honesto: las herramientas de terceros pueden ser un vector de ataque contra su propia cuenta. En lo legal, el procesamiento penal por trampas online es raro y tiene antecedentes mixtos: hubo prisión en Reino Unido en 2015 ([Gambling Commission](https://www.gamblingcommission.gov.uk/news/article/prison-for-online-poker-cheat-ordered-to-pay-back-gbp1m)) y una absolución en apelación en Suecia ([Card Player](https://cardplayer.com/poker-news/20039-swedish-court-overturns-poker-bot-convictions)). La consecuencia realista es contractual: baneo y pérdida de fondos.

## Cuatro familias de IA y para qué sirve cada una lejos de la mesa

| Familia | Qué hace | Mejor evidencia | Límite principal | Rol en un sistema legítimo |
|---|---|---|---|---|
| **IA generalista (LLM)** | Razona en lenguaje natural | Mejora rápida: de GPT-4 (-136 bb/100) a GPT-5.3 (-16 bb/100) contra GTO Wizard AI; ninguno gana. ~2% de manos mal leídas (suited/offsuit) ([arXiv 2603.23660](https://arxiv.org/html/2603.23660), benchmark de la propia GTO Wizard, con conflicto de interés) | Pierde más que un humano ganador medio; se equivoca con las cartas | **Explicador y tutor**, siempre anclado en salidas de solver |
| **Solvers GTO** (Pio, GTO+, Monker, GTO Wizard) | Calculan equilibrios en spots concretos | Ecosistema maduro; multiway (3-way postflop, preflop hasta 9) solo en GTO Wizard Ultra, sin verificación independiente ([PokerNews ago-2025](https://www.pokernews.com/news/2025/08/gto-wizard-becomes-even-more-powerful-3-way-postflop-spots-49408.htm)) | Multiway débil; el GTO no maximiza contra los errores del rival | **Fuente de verdad** del estudio |
| **Sistemas de póker especializados** (Pluribus, Libratus, GTO Wizard AI) | Juegan completos con blueprint y búsqueda en tiempo real | GTO Wizard AI vence a Slumbot por 19,4 ± 4,1 bb/100 en HU con 150.000 manos (dato de la empresa; el año del resultado difiere entre fuentes: 2022 o 2023) | No se venden para el uso del jugador; HU ≠ 6-max | Rival de práctica y referencia de calidad |
| **Agentes de información imperfecta** (CFR, ReBeL, Student of Games, LLM con herramientas) | Combinan teoría de juegos, aprendizaje por refuerzo y búsqueda, o le dan herramientas a un LLM | ToolPoker: un LLM de 7B con un solver CFR como herramienta queda cerca de CFR+ en juegos chicos ([arXiv 2602.00528](https://arxiv.org/html/2602.00528v1)); PokerSkill reduce las pérdidas de los LLM entre 49 y 61%, pero siguen en negativo ([arXiv 2605.30094](https://arxiv.org/html/2605.30094v1)) | Solo en juegos reducidos o con pérdidas | Patrón de diseño: **orquestador LLM que llama al solver** |

La conclusión práctica es que el motor de "la respuesta correcta" tiene que ser un solver y el LLM solo explica. No hay ningún estudio que mida cuánto sube el winrate un humano que estudia con solver. Cifras como "5-10% de mejora en 30 días" no tienen metodología verificable ([DeucesCracked](https://www.deucescracked.com/blog/gto-wizard-three-way-solver-cash-game-edge-2026), sitio afiliado). Tampoco está cuantificado cuánto más gana la explotación frente al GTO en pools recreativos ([PokerStrategy](https://www.pokerstrategy.com/news/content/The-limits-of-node-locking_128907/)).

## Arquitectura propuesta: un laboratorio de estudio, no un copiloto

El sistema legítimo invierte la hipótesis original: la IA trabaja **antes y después** de jugar, nunca durante. La regla de diseño que manda sobre todas las demás es una **separación temporal estricta**: nada del laboratorio corre mientras el cliente de póker está abierto, ni en la misma PC ni en otro dispositivo. GG exige cerrar del todo las herramientas de terceros antes de abrir el cliente y desde el 1/12/2026 las escanea ([PokerListings](https://www.pokerlistings.com/news/ggpoker-has-tightened-its-policy-on-third-party-software)). PokerStars prohíbe material de referencia "más allá de un nivel básico" con el software abierto ([PokerStars](https://www.pokerstars.com/poker/room/prohibited/)).

```
 [Sesión de juego]  sala oficial, sin herramientas (o solo HUD numérico donde está permitido)
        │  al cerrar el cliente
        ▼
 [1] Historiales de manos propios ──► [2] Base de datos personal (parser + métricas)
                                              │
            ┌─────────────────────────────────┼──────────────────────────────┐
            ▼                                 ▼                              ▼
 [3] Análisis contra solver         [4] Detección de fugas          [7] Panel de bankroll y
     (error de EV por spot)             (posición, street, tamaños)     varianza (winrate bayesiano,
            │                                 │                          drawdown, RoR, stop-loss)
            └──────────────┬──────────────────┘                              │
                           ▼                                                 ▼
 [5] Tutor LLM anclado en el solver ──► [6] Drills y repetición espaciada ──► reglas de subir/bajar de límite
```

| Componente | Función | Herramientas de ejemplo | Costo | Estado de evidencia | Compatibilidad con políticas |
|---|---|---|---|---|---|
| 1. Historiales | Capturar las manos propias después de la sesión | Exportación de la sala; replayer propio | 0 | Estándar | El trato de GG a la exportación y al análisis externo **no está documentado** en las fuentes: verificarlo antes de empezar |
| 2. Base de datos | Normalizar manos, calcular winrate, VPIP/PFR, resultado ajustado por all-in | PokerTracker 4 (~USD 99, pago único) o un parser propio | 0-99 | Demostrado | Tracker con HUD **prohibido** en GG y CoinPoker incluso para otras salas; HUD numérico permitido en Stars |
| 3. Análisis contra solver | Medir el error de EV por decisión | GTO Wizard Hand History Analyzer 2.0 | Incluido en la suscripción | Producto real; la mejora del winrate es solo afirmación del vendedor | Solo fuera de la sesión |
| 4. Fugas | Priorizar los 3-5 spots que más EV pierden | Agregación propia sobre [2] y [3] | 0 | Lógica estándar; su efecto no está medido | Solo con datos propios; el análisis masivo de manos de terceros está prohibido en CoinPoker y limitado en iPoker |
| 5. Tutor LLM | Explicar *por qué* el solver elige una línea; responder preguntas | API de LLM, con la salida del solver inyectada como contexto | ~USD 35-150/mes por 500 manos explicadas (inferencia a partir de USD 0,07-0,30 por mano en PokerSkill) | **Especulativo**: no hay estudios del error de LLMs como coaches | Solo fuera de la sesión |
| 6. Drills | Practicar los spots débiles con repetición espaciada | Trainer de GTO Wizard, GTO+, apps móviles (Postflop+) | 39-169/mes | Productos reales; efecto no medido | Solo fuera de la sesión |
| 7. Panel de riesgo | Winrate con intervalo de confianza, probabilidad posterior de que el winrate sea >0, drawdown, gatillos de stop-loss | Script propio (el `poker_income_sim.py` del proyecto como base) | 0 | Matemática estándar | Sin conflicto |

Tres decisiones de diseño salen directo de la evidencia. El LLM nunca produce la respuesta: lee la solución del solver y la explica, porque en el benchmark los modelos leen mal ~2% de las manos y pierden decenas de bb/100 si deciden solos ([arXiv 2603.23660](https://arxiv.org/html/2603.23660)). El panel tiene que mostrar el winrate con su intervalo y no como un número puntual, porque con 50.000 manos el IC95% es de **±8,3 bb/100** (simulaciones del proyecto). Y el análisis de "población" se limita a las manos propias: comprar o minar historiales de terceros está prohibido o restringido en varias salas ([PokerListings](https://www.pokerlistings.com/news/hud-is-done-coinpoker-updated-policies-for-third-party-tools-software), [PokerStrategy](https://www.pokerstrategy.com/news/world-of-poker/How-iPoker-is-dealing-with-RTA-Bots-and-Mass-Data-Analysis_131143/)).

**¿Qué hacer con la cámara y la visión por computador?** Sus usos legítimos son marginales. Sirven para el póker en vivo, filmando las propias sesiones o las mesas de estudio cuando el casino lo permita (hay que verificarlo), o para digitalizar manos de libros o streams con fines de estudio. Para el online no tiene sentido: la sala ya entrega los historiales en texto. Y una cámara apuntando a la pantalla mientras se juega, aunque solo grabe, sería indistinguible de un setup de RTA ante una revisión de integridad. Esto último es una inferencia propia, pero alcanza para descartarlo.

## GGPoker concentra la liquidez y prohíbe todo lo que corre a su lado

| Sala | Asientos de cash promedio (nov-2026) | HUD / tracker | RTA / IA en mesa | Disponible desde Argentina | Rakeback realista | Notas |
|---|---|---|---|---|---|---|
| **GGPoker** | **10.058** | **Prohibidos** (escaneo desde el 1/12/2026) | Prohibido; baneo y confiscación | Según afiliados, sí (sin confirmación oficial) | Ocean Rewards: ~16-30% en niveles alcanzables (valores aproximados) | Más tráfico que las 4 salas siguientes juntas |
| **PokerStars** | 2.181 | **HUD numérico permitido**; tablas simples de manos iniciales permitidas | Prohibido, incluida "IA en cualquier dispositivo" | Según afiliados, sí; bloqueada judicialmente en Córdoba (2018) | 15-25% base, más desafíos (hasta 65% nominal); retorno real 0,6-1,9 pp menor | Subió el rake en abril de 2024 |
| **CoinPoker** | 1.767 | **Prohibidos** desde jun-2026 | Prohibido, incluida la ayuda humana | Según afiliados, sí; solo cripto | No encontrado | Confisca y reparte entre los afectados |
| **WPT Global** | 1.734 | No relevado | Prohibido; IA AceGuardian y +50 personas de integridad | Según afiliados, sí | No relevado | Publica informes de trampas |
| **Winamax** | 1.359 | No hallado | Bots prohibidos | Orientada a Europa (inferencia) | — | Poco relevante para Argentina |
| **iPoker** | 1.266 | Según fuentes débiles, permitido | Prohibido; huella de estilo de juego, CAPTCHAs | Desconocido | — | No publica sus baneos |
| **ACR/WPN** | 499 (WPN) | Sin texto oficial | Prohibido; baneo permanente | Desconocido | 27% plano | Escándalos de bots en 2024; cambió los caps de rake el 12/11/2026 |
| **Apps de clubes** (PPPoker, ClubGG) | Sin medición | Sin política fiable | Sin política fiable | Sí (en general) | — | Opacas; no recomendables para un plan serio |
| **Salas con licencia argentina** | — | — | — | **No se confirmó ninguna sala de póker online con licencia**: los 7 operadores con licencia del IPLyC (PBA) no figuran como salas de póker | — | Una fuente secundaria menciona póker en CABA, sin verificar |

Fuentes: tráfico de SharkScope vía [VIP-Grinders](https://www.vip-grinders.com/research/online-poker-traffic-report/) ("los asientos no son personas"; otras mediciones difieren mucho, por ejemplo el escáner de PokerListings de 2025 daba GG ~5.800 en pico ([PokerListings](https://www.pokerlistings.com/news/poker-room-cash-game-traffic-analysis-ggpoker-and-pokerstars-lead-the-pack))). Políticas: [PokerStars](https://www.pokerstars.com/poker/room/prohibited/), [PokerStrategy sobre GG](https://www.pokerstrategy.com/news/world-of-poker/ggpoker-reveal-how-their-third-party-tool-ban-will-work/), [PokerListings sobre CoinPoker](https://www.pokerlistings.com/news/hud-is-done-coinpoker-updated-policies-for-third-party-tools-software), [Pokerfuse sobre WPT Global](https://pokerfuse.com/news/poker-room-news/222292-wpt-global-shares-first-ever-cheating-report/). Rakeback: [PokerNews sobre Ocean Rewards](https://www.pokernews.com/news/2026/01/ggpoker-ocean-rewards-new-loyalty-program-50498.htm), [PokerStrategy sobre Stars Rewards](https://www.pokerstrategy.com/news/world-of-poker/119843/), [PokerListings sobre ACR](https://www.pokerlistings.com/poker-sites/americas-cardroom/acr-rakeback). Argentina: [GamblingMaps](https://gamblingmaps.org/map/regulations/argentina/buenos-aires), [FocusGN](https://focusgn.com/latinoamerica/pokerstars-fue-bloqueado-en-cordoba). La disponibilidad desde Argentina proviene de una página afiliada ([DeucesCracked AR](https://www.deucescracked.com/ar/poker)), así que conviene confirmarla en la registración de cada sala.

Para este plan, la elección práctica está entre **GGPoker** (liquidez, todo el estudio fuera de la sesión, sin tracker) y **PokerStars** (menos tráfico, pero permite HUD numérico y tracker, lo que facilita el componente 2). El nivel de rake también pesa. En la media de todo el pool, en GG se pagan **~9 bb/100 desde NL2 hasta NL100** y ~6,8 bb/100 en NL200 ([Worldpokerdeals](https://worldpokerdeals.com/poker-rooms-rake-comparison), sitio afiliado, sin fecha de los datos). Los caps de rake medidos en big blinds bajan rápido al subir de límite, y por eso los micro-límites son tan duros como fuente de ingreso.

## Los números exigen NL50 o más, siete horas diarias y rakeback

### Los winrates realistas son chicos y casi ninguno está medido

No existe un estudio grande y reciente (2023-2026) de winrates por límite. Lo más sólido es el estudio de **456 millones de observaciones de 2009-10**: solo **32%** de las cuentas ganaba después del rake (37,5% antes del rake), y el decil superior con 1.000 manos o más promediaba ~+35 bb/100 en ciegas chicas ([PLoS ONE 2015](https://pmc.ncbi.nlm.nih.gov/articles/PMC4346402)). Ese campo tenía otro rake, no tenía solvers y era menos duro que el actual. Todo lo posterior es estimación de coaches o datos autoseleccionados:

| Límite | Supuesto de la simulación (pes / base / opt, bb/100 neto de rake) | DeucesCracked 2026, media / mediana (muestra sesgada, sitio afiliado) | Referencia de coaches | Rake medio del pool en GG (bb/100) |
|---|---|---|---|---|
| NL10 | 1,5 / 4 / 7 | +6,8 / +2,1 (bucket 5-10NL) | "Bueno" 3, "excelente" 5 (con rakeback, Stars) | ~9,1 |
| NL25 | 1 / 3 / 5 | +4,5 / +1,2 (10-25NL) | 3-5 | ~8,8 |
| NL50 | 0,5 / 2,5 / 4 | +3,2 / +0,5 (25-50NL) | 2-5 | ~9,0 |
| NL100 | 0 / 2 / 3,5 | +2,1 / **-0,3** (50-100NL) | "Bueno" 1, "excelente" 2 | ~8,6 |
| NL200 | -0,5 / 1,5 / 3 | +1,4 / **-1,2** (100-200NL) | 1-3 | ~6,8 |

Fuentes: [DeucesCracked](https://www.deucescracked.com/research/online-poker-win-rates) (12 millones de manos aportadas voluntariamente; que el "promedio" gane en todos los límites es inconsistente con un juego de suma cero menos rake, lo que indica sesgo), [BlackRain79](https://www.blackrain79.com/2024/06/pokerstars-winrate.html) (coach que vende cursos), [Worldpokerdeals](https://worldpokerdeals.com/poker-rooms-rake-comparison). Un dato de contraste: en 2025, el jugador con más ganancia registrada en NL25 sacó **~USD 1.250/mes** en mesas regulares, sin contar rakeback ([PokerListings](https://www.pokerlistings.com/news/top-online-cash-game-players-of-2025-profits-winrates-and-volume)). Llegar a USD 1.300 en NL25 equivale a estar en la cima de todos los jugadores rastreados.

### Los pools: el dinero viene de los perdedores, y escasean al subir

No se encontraron mediciones recientes del porcentaje de recreativos por límite. Lo que sí se sostiene es estructural. El pool en conjunto pierde (rake más pérdidas de los recreativos), así que la ganancia del ganador sale de los jugadores más débiles, y una mesa con mayoría de regulares tiene suma negativa después del rake. Los micro-límites tienen más recreativos pero el rake más alto en bb. Desde NL50, incluso la muestra sesgada de DeucesCracked muestra una **mediana negativa**. Los coaches coinciden en que el winrate se reduce más o menos a la mitad al subir de límite ([BlackRain79](https://www.blackrain79.com/2024/06/pokerstars-winrate.html)). Hay además indicios de que los regulares migran hacia CoinPoker, que no está rastreado ([PokerListings](https://www.pokerlistings.com/news/top-online-cash-game-players-of-2025-profits-winrates-and-volume)), pero la magnitud no está medida.

### Volumen necesario para USD 1.300 netos esperados

Supuestos: costos de USD 100/mes, sin impuestos, mesas regulares a 75 manos/h/mesa, 22 días por mes. "X" marca más de 10 h/día. Con 90 manos/h ([BlackRain79](https://www.blackrain79.com/2018/08/hands-per-hour-online-poker.html)), las horas bajan ~17%.

| Límite (escenario base) | Manos/mes sin RB | h/día a 6 mesas | Manos/mes con RB 30% | h/día a 6 mesas | Veredicto |
|---|---|---|---|---|---|
| NL10 | 350.000 | 35,4 X | 180.645 | 18,2 X | Inviable |
| NL25 | 186.667 | 18,9 X | 98.246 | 9,9 | En el límite físico |
| **NL50** | 112.000 | 11,3 X | **60.870** | **6,2** | Viable solo con rakeback |
| NL100 | 70.000 | 7,1 | 38.356 | 3,9 | Viable si el edge existe |
| NL200 | 46.667 | 4,7 | 24.561 | 2,5 | Viable si el edge existe (muy improbable para alguien nuevo) |

En el escenario pesimista, NL50 con RB 30% pide 107.692 manos (10,9 h/día) y NL100 con RB 30% pide 84.848 (8,6 h/día). **El margen depende en buena parte del rakeback, que es el parámetro menos verificado.** La simulación supone 30% sobre 7 bb/100 de rake pagado en NL50, unos +2,1 bb/100. Los niveles de GG alcanzables a este volumen rondan el 16-30%, y el rakeback efectivo de Stars para un regular chico probablemente queda en ~15-20% ([PokerStrategy](https://www.pokerstrategy.com/news/world-of-poker/119843/)). Rake y programas de fidelidad cambiaron en 2024, en febrero de 2026, en enero de 2026 y en noviembre de 2026.

## La varianza hace que uno de cada dos meses no llegue

Todos los resultados de esta sección son **simulados con supuestos explícitos**: Monte Carlo con semilla fija, desvío estándar de 95 bb/100, bloques independientes y sin tilt. El modelo normal subestima las colas reales.

| Configuración | Media mensual | P10 / P90 mensual | P(mes ≥ 1.300) | P(mes < 0) | P(año ≥ USD 15.600) | P(≥1 mes negativo en el año) |
|---|---|---|---|---|---|---|
| NL10 base, RB 30%, 6×160 h | 457 | 131 / 784 | 0% | 4% | 0% | 36% |
| NL25 base, RB 30%, 6×160 h | 925 | 110 / 1.740 | 28% | 7% | 2% | 59% |
| **NL50 base, RB 30%, 6×160 h** | **1.553** | -77 / 3.185 | **58%** | 11% | **76%** | **76%** |
| NL50 base, RB 30%, 4×120 h | 726 | -427 / 1.880 | 26% | 21% | **1%** | 94% |
| NL50 base, **RB 0%**, 6×160 h | 797 | -833 / 2.429 | 35% | 27% | **9%** | 98% |
| NL100 base, RB 30%, 4×120 h | 1.210 | -1.095 / 3.517 | 48% | 25% | 44% | 97% |
| NL100 pesimista, RB 30%, 6×160 h | 1.083 | -2.178 / 4.345 | 47% | 34% | 38% | 99% |

![Distribución mensual simulada](../simulations/plots/monthly_distribution.png)
![Trayectorias de ejemplo](../simulations/plots/sample_paths.png)

Aun en el mejor caso razonable (NL50 base, RB 30%, 7,3 h/día), el ingreso **no es mensual ni estable**. El drawdown máximo mediano del año es de ~40 buy-ins (P90 ~57), y la racha más larga sin nuevos máximos llega a ~186.000 manos en el P90, unos 2,6 meses de volumen. Los impuestos pesan mucho: con 15% sobre la ganancia, la probabilidad de cumplir la meta anual cae de 75% a 52%, y con 35% cae a **11%**.

**El riesgo más subestimado es sobreestimar el propio winrate.** Si alguien cree que gana 4 bb/100 en NL50 pero su winrate real se distribuye como Normal(2, 2), con RB 30% la probabilidad de la meta anual baja de **98% a 54%**, y sin rakeback baja de 54% a 20%, con 22% de probabilidad de cerrar el año en pérdida. Medir el edge lleva mucho más tiempo del que se suele creer:

| Winrate observado | Manos para que el IC95% excluya 0 (sd 95) | Lectura |
|---|---|---|
| 8 bb/100 | 54.173 | Posible en micro-límites |
| 4 bb/100 | 216.690 | ~3 meses a tiempo completo |
| 2 bb/100 | 866.761 | ~1 año de volumen máximo |
| 1 bb/100 | 3.467.044 | Prácticamente imposible de probar |

Con una actualización bayesiana (prior N(2, 2)), observar 4 bb/100 en 50.000 manos deja una media posterior de apenas **2,36 bb/100**, con P(wr > 0) = 90% y P(wr ≥ 4) = 18%.

![Manos necesarias para identificar el winrate](../simulations/plots/identification.png)
![Efecto de la incertidumbre del winrate](../simulations/plots/uncertainty.png)

### ¿Qué probabilidad hay de llegar a la meta y sostenerla?

| Probabilidad | Valor | Tipo |
|---|---|---|
| Ser ganador después del rake (todos los jugadores, 2009-10) | ~32% | **Medido**, datos viejos ([PLoS ONE](https://pmc.ncbi.nlm.nih.gov/articles/PMC4346402)) |
| Mediana de jugadores en NL50-NL100 de una comunidad que estudia | Negativa (-0,3 bb/100) | Medición sesgada, sitio afiliado |
| Año ≥ USD 15.600, *dado* un winrate verdadero de 2,5 bb/100 en NL50 con RB 30% y 7,3 h/día | 76% | **Simulado** |
| Lo mismo con incertidumbre realista sobre el winrate | ~54% | **Simulado** |
| Mes ≥ USD 1.300 en esa configuración | ~58% | **Simulado** |
| Que alguien que arranca hoy esté ganando ≥ USD 1.300/mes en promedio anual dentro de 24-30 meses, de forma legítima | **~5-20% (central ~10%)** | **Juicio del autor**, no medido: combina la tasa histórica de ganadores, la mediana negativa desde NL50, el techo del jugador #1 de NL25 en 2025 y las probabilidades condicionales simuladas |

## Bankroll y capital inicial: USD 6.000-11.000 para el escenario NL50

| Límite | Buy-ins para RoR < 5% (RB 0% / 30%) | USD (RB 0% / 30%) | Buy-ins para RoR < 1% (RB 0% / 30%) | Recomendación prudente (50-75 BI) |
|---|---|---|---|---|
| NL10 | 33,8 / 17,4 | 338 / 174 | 52 / 26,8 | USD 500-750 |
| NL25 | 45,1 / 23,7 | 1.127 / 593 | 69,3 / 36,5 | USD 1.250-1.875 |
| **NL50** | 54,1 / 29,4 | 2.704 / 1.469 | 83,1 / 45,2 | **USD 2.500-3.750** |
| NL100 | 67,6 / 37,0 | 6.759 / 3.704 | 103,9 / 56,9 | USD 5.000-7.500 |
| NL200 | 90,1 / 47,4 | 18.024 / 9.486 | 138,5 / 72,9 | USD 10.000-15.000 |

![Curvas de riesgo de ruina](../simulations/plots/ror_curves.png)

La fórmula de riesgo de ruina ignora los retiros, y el objetivo es justamente retirar. En la simulación a 12 meses en NL50 base, retirar USD 1.300/mes con un bankroll de 30 BI fijos lleva la ruina a **12,9%**, y con 50 BI a 6,4%. Una regla de bajar de límite (con menos de 25 BI se baja uno) deja la ruina en ~0%, pero obliga a bajar en 45-77% de las trayectorias. Es decir, protege el capital a costa del ingreso. Por eso el capital realista para intentar vivir de NL50 es **50-75 BI (USD 2.500-3.750) de bankroll más 3-6 meses de gastos de vida (USD 3.900-7.800 si el gasto es USD 1.300), separados del bankroll**: en total, unos **USD 6.400-11.550**. Antes de eso, las etapas de aprendizaje requieren poco dinero (USD 100-250 en NL2-NL5), pero mucho tiempo.

## Los costos operativos se comen entre 5% y 25% del objetivo

| Concepto | Costo | Notas y calidad de la fuente |
|---|---|---|
| GTO Wizard | Starter 39-49, Premium 79-99, Elite 139-169, Ultra 229-279 USD/mes (anual / mensual) | Precios de marzo de 2026 ([PokerNews](https://www.pokernews.com/news/2026/03/gto-wizard-subscription-plans-new-features-pricing-50908.htm)). Ultra solo hace falta para multiway |
| Solvers de escritorio | GTO+ ~75; PioSolver ~249-1.099; Monker ~449-599; Simple Postflop 159-299 (pago único) | Reseñas afiliadas con cifras inconsistentes ([expertbeacon](https://expertbeacon.com/how-much-does-a-poker-solver-cost/)); verificar en el sitio del vendedor |
| Tracker | PokerTracker 4 ~USD 99, pago único | Útil solo donde está permitido (Stars). Prohibido junto al cliente en GG y CoinPoker ([DeucesCracked](https://www.deucescracked.com/tools/best-poker-software)) |
| Tutor LLM (API) | ~USD 35-150/mes por ~500 manos explicadas | Inferencia a partir de USD 0,07-0,30 por mano en PokerSkill ([arXiv](https://arxiv.org/html/2605.30094v1)). Explicar las 60.000 manos del mes costaría miles: hay que elegir qué manos |
| Pagos y cambio | Recargos de 30-35% con tarjeta (según afiliados); comisiones cripto contradictorias (USD 1 contra 1%) | Sin fuentes fiables ([DeucesCracked AR](https://www.deucescracked.com/ar/poker)) |
| Impuesto indirecto a apuestas online | 10-15% sobre acreditaciones si el operador extranjero no está en las listas de ARCA (lo paga el apostador) | [ARCA](https://www.afip.gob.ar/juegosdeazar/impuesto-indirecto-apuestas-juegos-online/cuadro-resumen.asp). No está claro cómo se aplica al cash (depósitos o buy-ins); otra lectura menciona 2%. **Requiere un contador** |
| Ganancias | Hay una alícuota de 41,5% para "juegos de azar" (Ley 27.346) | Su aplicación al jugador es ambigua ([Ley 27.346](https://www.argentina.gob.ar/normativa/nacional/ley-27346-269773/texto)) |
| Hardware, internet, coaching | No relevados | — |

Un presupuesto razonable de software va de **USD 50 a 250/mes**. En NL50 base con RB 30%, subir los costos de USD 50 a 250 lleva las manos necesarias de 58.696 a 67.391. Un impuesto efectivo de 15% las lleva a 70.844 y uno de 35% a **91.304** (+50%). La cuestión fiscal tiene que resolverse antes de invertir tiempo, porque puede cambiar por sí sola la conclusión.

## Riesgos: el económico domina, el regulatorio crece

| Riesgo | Tipo | Probabilidad | Impacto | Mitigación |
|---|---|---|---|---|
| Sobreestimar el winrate por una muestra chica | Económico | **Alta** | Alto | Panel bayesiano; decidir con IC, no con medias |
| Ganar menos de lo necesario (edge insuficiente en NL50+) | Económico | **Alta** | Alto | Etapas con criterios de abandono |
| Recortes de rake o rakeback (4 cambios grandes entre 2024 y 2026) | Económico | Media-alta | Alto (el RB es ~45% del margen en NL50 base) | Modelar con RB 0-15%; no depender de él |
| Downswing de 40-60 BI | Económico | Casi segura en un año | Medio-alto | 50-75 BI más reserva de vida separada |
| Agotamiento por 7+ h/día durante años | Personal | Media-alta | Alto | Techo de horas; días de descanso; revisión mensual |
| Violar sin querer una política de herramientas (p. ej. tener PT4 abierto con GG) | Cuenta | Media | Alto (suspensión) | Separación temporal estricta; listas de verificación por sala |
| Software de terceros comprometido (caso Jurojin) | Técnico / seguridad | Baja-media | Alto | Mínimo software instalado; máquina de estudio separada |
| Errores del tutor LLM (alucinaciones, ~2% de lecturas erróneas) | Técnico | Media | Medio | Anclaje obligatorio en solver; nunca usar el LLM como fuente de verdad |
| Bloqueo de billeteras o pagos hacia salas no autorizadas por la reglamentación de la Ley 27.834 (en los 120 días posteriores al 26/11/2026) | Regulatorio | **Media-alta** | Alto | Seguir la reglamentación; no depender de un único medio de pago |
| Cláusula ambigua sobre quien aporte datos biométricos o bancarios para apostar en sitios ilegales | Regulatorio | Incierta | Potencialmente alto | Verificar el texto oficial con un abogado ([Marval](https://www.marval.com/Publicacion/apuestas-online-nuevo-marco-regulatorio-nacional-17768)) |
| Encuadre fiscal desfavorable (10-15% indirecto, Ganancias) | Regulatorio | Media | Alto | Consultar a un contador en la etapa 0 |
| Juego problemático | Salud | **Relevante** | Muy alto | Ver más abajo |
| Usar RTA o asistencia en vivo | Integridad | — | Pérdida total de fondos y cuenta; baneo cruzado | **Fuera del plan** |

**Juego responsable.** Una revisión estima que entre **8% y 30%** de los jugadores de póker online tienen juego problemático (14% en Quebec, 18% en Francia). Los predictores son exceder el presupuesto y jugar sesiones más largas y más frecuentes, y **la habilidad no protege** ([PMC5387767](https://pmc.ncbi.nlm.nih.gov/articles/PMC5387767)). Un plan que exige 7 h/día y vive de los resultados pone a la persona justo en la zona de esos predictores. La Ley 27.834 crea un registro nacional de autoexclusión, el ReNA ([Marval](https://www.marval.com/Publicacion/apuestas-online-nuevo-marco-regulatorio-nacional-17768)).

## Plan por etapas con criterios de avance y de abandono

Los umbrales combinan tres señales, porque ninguna alcanza sola con muestras realistas: el winrate observado, la probabilidad posterior de que el winrate sea mayor que 0 (prior N(2, 2), sd 95) y la tendencia del error medido contra el solver. Los stop-loss por sesión son **reglas propias de gestión, no derivadas de datos**. El umbral de bajar de límite con menos de 25 BI es el de la simulación.

| Etapa | Duración orientativa | Límite y capital en riesgo | Volumen | Para avanzar (go) | Para frenar o abandonar (no-go) |
|---|---|---|---|---|---|
| **0. Preparación** | Mes 0-2 | Sin juego real; USD 50-100/mes de software | — | Consulta con contador sobre impuesto indirecto y Ganancias; sala elegida con política de herramientas verificada por escrito; medios de depósito y retiro probados; laboratorio armado; tope de pérdida total del proyecto fijado por escrito | Que el encuadre fiscal o los pagos hagan inviable el neto, o que no se pueda verificar la política de la sala |
| **1. Micro** | Meses 2-8 | NL2-NL5; USD 100-250 (≥ 40 BI) | ≥ 100.000 manos; 1 h de estudio cada 4-5 de juego | Winrate observado ≥ +4 bb/100 antes del RB, error de EV contra solver en baja y bankroll ≥ 40 BI de NL10 | Winrate < 0 después de 100.000 manos: revisar el método. Winrate < +2 después de 200.000: **abandonar el objetivo de ingreso** (quedan el hobby o las alternativas) |
| **2. Bajos** | Meses 8-18 | NL10, luego NL25; USD 500-1.875 | ≥ 150.000 manos en NL25 | En NL25: winrate observado ≥ +3 bb/100 antes del RB, P(wr > 0) ≥ 90% y bankroll ≥ 50 BI de NL50 (USD 2.500) generado o aportado sin comprometer gastos | Más de 18 meses o 300.000 manos sin superar +2 bb/100 en NL25: **abandonar**. En esta etapa el ingreso esperado es de USD 400-900/mes como mucho |
| **3. Prueba de ingreso** | Meses 18-30 | NL50; USD 2.500-3.750 más reserva de vida | 60.000-72.000 manos/mes (6 mesas, ~7 h/día) | 6 meses seguidos con resultado acumulado ≥ USD 7.800, winrate con RB ≥ 3,5 bb/100 y bankroll ≥ 60 BI **sin haber retirado** | Bajar a NL25 si el bankroll cae por debajo de 25 BI (USD 1.250). Si se pierden más de 15 BI en un mes: una semana sin jugar y revisión. Si después de 12 meses el promedio anual proyectado es menor que USD 10.000: volver a un objetivo parcial |
| **4. Sostenimiento** | Desde el mes 30 | NL50-NL100 | Igual que la etapa 3 | Retirar solo el excedente por encima de 50-75 BI; reserva de 3-6 meses fuera del bankroll; revisión trimestral del rake y del RB | Últimos 12 meses < USD 10.000 o winrate en caída durante 2 trimestres; recorte de rakeback por debajo de 15%; bloqueo de pagos |

Además de los umbrales por etapa, hay tres gatillos de abandono inmediato que valen en cualquier momento. El primero son las señales de juego problemático: perseguir pérdidas, superar el presupuesto, sesiones cada vez más largas o mentir sobre el juego. El segundo es cualquier tentación o propuesta de usar asistencia durante el juego. El tercero es un cambio regulatorio que deje los fondos sin un canal legal de retiro. Siguiendo a los coaches, llegar a ser rentable en NL25 lleva 12-24 meses ([The Poker Bank](https://www.thepokerbank.com/articles/questions/how-long-winning-player/), sin base científica según el propio autor). El plan necesita ~450.000 manos antes de decidir sobre NL50, así que el horizonte realista para saber si el objetivo es alcanzable es de **18-30 meses**, no de semanas.

## Las alternativas legítimas llegan antes y con menos varianza

| Alternativa | Potencial | Evidencia | Evaluación |
|---|---|---|---|
| **Póker como ingreso parcial** (meta más baja) | NL25 base, RB 30%, 4×120 h: ~USD 4.960/año (~410/mes); NL10 a 6×160 h: ~USD 5.490/año | Simulado | Realista como complemento si se superan las etapas 1-2; mucho menos expuesto a ruina y agotamiento |
| **Construir software legítimo de entrenamiento** (p. ej. un tutor en español anclado en solver, o analítica de bankroll y varianza) | No cuantificado | El mercado existe y paga USD 39-279/mes (GTO Wizard); no hay estudios del LLM como coach, y ese hueco es una oportunidad; ya hay competidores (EdgeCore) ([PokerNews](https://www.pokernews.com/poker-tools/edge-core/)) | **La alternativa más alineada con la idea original**: usa las mismas habilidades de IA y visión, sin varianza de juego ni riesgo de cuenta. Hay que respetar las políticas: el producto no puede funcionar durante el juego |
| **Empleo o freelance técnico** | USD 1.300 ≈ salario formal privado medio en Argentina (~USD 1.150-1.200 en 2026) | [Cronista](https://www.cronista.com/economia-politica/dia-del-trabajador-como-le-fue-a-los-trabajadores-en-dos-anos-de-milei/), [Hacé Cuentas](https://hacecuentas.com/blog/sueldo-real-argentino-2026) | La meta equivale a un sueldo medio, con varianza cero y sin bankroll en riesgo: es el costo de oportunidad contra el que se compara todo lo demás |
| **Coaching o contenido de póker** | No cuantificado | No relevado | Requiere ser antes un ganador demostrado; es una salida posterior, no un punto de partida |
| **Póker en vivo en Argentina** | No cuantificado | Solo hay referencias de ritmo: ~25-30 manos/h ([BlackRain79](https://www.blackrain79.com/2018/08/hands-per-hour-online-poker.html)); rake y pools locales no relevados | Con ese ritmo se necesitarían décadas para medir el edge con rigor; sirve como hobby o complemento, no como base de un ingreso medible |
| **Staking** (un inversor pone el bankroll a cambio de parte de la ganancia) | Reduce el capital propio necesario | No se encontraron datos de cohortes de stables | Opción si el jugador ya demostró resultados en las etapas 1-2; los contratos y el "makeup" necesitan revisión cuidadosa |

## Conclusión

La pregunta original mezclaba dos proyectos distintos. El que la motivaba, una IA que juega a través de un humano, es el menos interesante: la tecnología existe a medias (la visión funciona, el motor multiway no está demostrado), está prohibida en todas partes y su ventaja depende de que nadie la detecte, mientras las salas invierten justamente en detectar ventajas anómalas y en devolver el dinero a las víctimas. El proyecto que sí se sostiene es usar la IA como un laboratorio de estudio. Pero la evidencia muestra que lo que limita no es la tecnología sino la economía del juego: el rake, el rakeback (que aporta casi la mitad del margen modelado en NL50), la varianza y el tiempo necesario para saber si uno de verdad gana. Un solver no le resuelve a nadie que con 50.000 manos el winrate tenga un margen de error de ±8 bb/100.

En la práctica conviene tratar los USD 1.300/mes como una hipótesis que se pone a prueba en 18-30 meses con poco capital, y no como un plan de negocios. Las primeras dos etapas cuestan unos cientos de dólares y responden la única pregunta que importa: si existe un edge real. Si existe, el objetivo parcial es alcanzable y el completo es posible en NL50+. Si no existe, las mismas habilidades técnicas que inspiraron la idea de la cámara rinden más, y con menos riesgo, construyendo herramientas legítimas de entrenamiento que jugando. Hay tres datos que conviene verificar antes del primer depósito porque pueden cambiar la conclusión: el encuadre fiscal, la reglamentación de la Ley 27.834 y si la sala elegida permite exportar y analizar las manos propias fuera de la sesión.
