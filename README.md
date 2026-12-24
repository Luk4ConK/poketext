<img src="assets/icon.svg" width="64" height="64" alt="">

# poketext — MVP v1.0

Motor de decisión en tiempo real **API-native** para **No-Limit Texas Hold'em Cash Games**, con kernel nativo **C++17** (`13,3 M manos/seg`), solver **DCFR+ con Rake y Explotación Segura RNR**, **Base de Datos SQLite + Modelador Bayesiano de Jugadores**, arena de **Benchmarking A/B (Duplicate Match + AIVAT)** y **Consola Web MVP interactiva de 4 pestañas**.

> **Alcance:** integración estrictamente por protocolo estructurado (JSON/HTTP o ACPC `MATCHSTATE`) para plataformas privadas consentidas y experimentación humano-vs-IA. Sin cámara en vivo, sin captura automática de pantalla ni automatización de interfaces gráficas. La única entrada por imagen es la **importación post-sesión** de capturas, de a una y a mano, para revisar manos ya jugadas en el Simulador Custom.

---

## Arquitectura del sistema

- **`src/poketext/native/`** — Kernel compilado en **C++17** (`dcfr_core.dll`, sin dependencias externas de runtime) para evaluación exacta de 5–7 cartas (`13,3 M/s`), matrices exactas de River (`0,38 ms`), matrices exactas de Turn sobre las 44 cartas de river (`0,83 ms` para 100×100) y matrices de Flop (`5,8 ms` muestreado / `23 ms` exacto en 1.176 runouts), con fallback automático bit-exacto en Python/NumPy.
- **`src/poketext/engine/`** —
  - `isomorphism.py`: canonicalizador exacto de los **1.755 flops isomórficos** (colapsa los 22.100 flops físicos sin pérdida estratégica).
  - `subgame_cfr.py`: solver **DCFR+** vectorizado con soporte nativo de **Rake (`rake_pct`, `rake_cap`)**, **Restricted Nash Response (RNR)** y **Certificado de Seguridad GTO** (`gto_safety_exploitability_pct`).
  - `postflop_solver.py`: solver depth-limited de **Flop** (con caché LRU isomórfica) y **Turn** (expectativa exacta de 44 rivers).
  - `preflop.py`: motor preflop sensible a **rake**, **profundidad de stack** (`40/100/200+ bb`), **bunching effect (6-max)** y ajuste seguro RNR.
  - `router.py`, `ranges.py`, `grid.py`, `backends.py`: router híbrido de 4 calles, traducción pseudo-armónica (Ganzfried–Sandholm), agregador de **matriz 13×13** e interfaz para backends compilados externos.
- **`src/poketext/storage/` y `src/poketext/modeling/`** —
  - `db.py`: base **SQLite** thread-safe (modo WAL) con 8 tablas (`tables`, `hands`, `actions`, `player_showdowns`, `player_sizing_events`, `player_node_stats`, `player_sessions`, `benchmark_runs`), decaimiento exponencial **EWMA** (`0.96`) y conteo explícito de **censura de showdown**.
  - `opponent.py`: modelador jerárquico bayesiano de 3 niveles: mezcla **Dirichlet** de 6 arquetipos (`GTO_Reg`, `TAG`, `LAG`, `Nit`, `Loose_Passive`, `Maniac`), posterior por nodo con intervalos de confianza *anytime-valid*, detector de **deriva/tilt**, análisis de *sizing tells* con tasa de censura y compuerta segura **Confidence-Scheduled RNR** con presupuesto KL.
- **`src/poketext/evaluation/`** — Arena de **Partidas Duplicadas** HU, estimador insesgado **AIVAT**, All-in EV y 6 oponentes calibrados (`TAG`, `LAG`, `Nit`, `CallingStation`, `NonStationaryTilt`, `Random`).
- **`src/poketext/server/`** — Servidor HTTP JSON/ACPC + **Consola Web MVP de 5 pestañas** (`static/index.html`, `styles.css`, `app.js`):
  1. **Mesa Privada en Vivo (HU):** jugá manos HU rápidas contra el motor con **Modo Asesor RTA** opcional y persistencia automática en SQLite.
  2. **Simulador Custom (2–9J / 100% Manual):** armá mesas de **2 a 9 jugadores** (`HU`, `3-Max`, `6-Max`, `9-Max`) agregando/quitando/editando asientos en vivo, stacks desiguales con **side pots exactos**, blinds/ante/straddle/rake, controladores mezclados (`Hero`, `Manual`, `Poketext RTA`, `Bots`), **selector visual de mazo de 52 cartas** para replicar calle por calle lo que ocurre en partidas reales, `Undo` y Asesor RTA + perfiles SQLite en vivo.
  3. **Laboratorio DCFR+ / RNR / Rake:** resolvé Flop/Turn/River con matriz interactiva **13×13**, comparando GTO puro ($p=0$) vs. RNR seguro ($p>0$).
  4. **Inteligencia de Jugadores:** inspeccioná perfiles bayesianos, arquetipos, compuerta $p(I)$ por nodo, *sizing tells* + censura y alertas de tilt/deriva.
  5. **Arena Benchmark A/B:** ejecutá partidas duplicadas comparando **GTO Puro** vs. **RNR Adaptativo** con gráficos de IC 95% (Raw vs. Duplicate vs. AIVAT).
- **`src/poketext/vision/`** — `screenshot_reader.py`: digitalizador **post-sesión** de capturas. Envía una imagen a Claude (visión + salida JSON estructurada) y convierte lo leído en un borrador del builder del Simulador Custom: asientos en sentido horario, stacks en bb al inicio de la calle, botón, Hero y sus cartas, board, pozo inicial y las apuestas de la calle que hay que reproducir a mano.
- **`src/poketext/study/`** — estudio post-sesión: `replay.py` reconstruye una secuencia legal de la calle a partir de las apuestas finales visibles hasta tu decisión; `compare.py` ubica tu acción real en la estrategia mixta del RTA (frecuencia, jugada principal, EV estimado cedido); `service.py` reproduce el spot en una mesa privada y guarda el resultado en el Diario de Estudio (`study_reviews` en SQLite).
- **`src/poketext/history/`** — importador de historiales exportados (PokerStars / GGPoker, cash NLHE): `parser.py` los lee e `importer.py` reproduce cada mano en el motor del Simulador Custom, que valida cada acción y persiste la mano con el mismo camino que las mesas, alimentando los perfiles bayesianos. Opcionalmente compara cada decisión del Hero con el RTA.
- **`reports/` y `simulations/`** — Informes completos de viabilidad económica, arquitectura API-native, investigación de estrategias/datos RTA y simulaciones Monte Carlo (`poker_income_sim.py`).

---

## Inicio rápido del MVP

### 1. Lanzar la Consola Web MVP (un solo comando)
```powershell
.\start_mvp.ps1 -OpenBrowser
```
O manualmente:
```powershell
$env:PYTHONPATH = "src"
python -m poketext serve --host 127.0.0.1 --port 8080 --db data/poketext.db
```
Abrí `http://127.0.0.1:8080` en tu navegador.

### 2. Ejecutar suite completa de tests
```powershell
$env:PYTHONPATH = "src"
python -m unittest discover -s tests -v
```

### 3. Comandos CLI útiles
```powershell
$env:PYTHONPATH = "src"

# Resolver un spot de River con Rake 5% y RNR contra Over-Folder
python -m poketext solve-river --board AsKd7c2s9h --oop "AA,KK,QQ,76s,65s" --ip "JJ,TT,99,AJs,KQs" --pot 20 --stack 40 --rake-pct 0.05 --rake-cap 3 --rnr-p 0.55 --villain-bias '{"fold":0.8,"call":0.15,"raise":0.05}' --hero-hand AcAh

# Correr benchmark duplicado + AIVAT (GTO o RNR adaptativo)
python -m poketext benchmark --opponent calling_station --deals 50 --rake-pct 0.05 --enable-rnr

# Regenerar base de datos demo con suite A/B completa (5 perfiles de rivales)
python scripts/seed_mvp_demo.py 40
```

### 4. Importar manos desde capturas (post-sesión)

Por defecto la lectura usa **tu sesión de Claude Code** (`claude -p`, con tu login de claude.ai). Consume el uso de tu plan y no necesita créditos de API. Solo hace falta tener `claude` instalado y la sesión iniciada:
```powershell
claude auth status               # debe decir "authMethod": "claude.ai"
.\start_mvp.ps1 -OpenBrowser
```
Para usar la API en su lugar, poné `POKETEXT_VISION_BACKEND=api` e instalá el SDK con `pip install -e ".[vision]"`. Para las credenciales, corré `ant auth login` o definí `ANTHROPIC_API_KEY`. En modo Claude Code el servidor quita esas variables del proceso hijo, para que nunca se facture a la API por error. Por CLI: `python -m poketext read-screenshot captura.png --backend claude_code`.
En **Simulador Custom → ▣ Importar desde Captura**, elegí, arrastrá o pegá (Ctrl+V) una captura o foto de la mesa y tocá **Analizar captura**. El resultado completa el builder y muestra qué revisar: lecturas dudosas, jugadores excluidos y las apuestas de la calle actual que hay que repetir después de crear la mesa. Corregí lo que haga falta y tocá **✦ Crear Mesa Custom**.

Cómo se arma el spot:
- Los stacks se cargan como estaban **al empezar la calle** (stack visible + apuesta en frente), convertidos a bb.
- En flop, turn o river se excluyen los jugadores que ya foldearon y se reubica el botón para que el primero en actuar siga siendo el mismo. Sus apuestas pasan al pozo como dinero muerto.
- El mazo queda en modo manual: Hero = `human` y el resto = `manual`, para reproducir la mano calle por calle.
**Objetivo de rendimiento:** el programa busca funcionar lo más rápido posible, aplicando todas las optimizaciones necesarias para operar con la mínima latencia y el máximo rendimiento, al nivel de un programa en vivo o mejor.
También por CLI:
```powershell
python -m poketext read-screenshot mano.png --bb 0.5 --units currency
```
#### Comparar tu decisión con el RTA

Lo ideal es una captura tomada **justo antes de actuar** (con tus botones Fold / Call / Raise a la vista). Podés subir todas las capturas de la sesión juntas y tocar **Analizar todas**. Para cada una:

1. Elegila de la lista: el builder se completa con el **estado** (en mano / foldeó / all-in) y la **apuesta en la calle** de cada jugador. El lector compara el monto del botón Call con las apuestas leídas y avisa si no coinciden.
2. Corregí lo que haga falta y en **Comparar mi decisión con el RTA** anotá lo que hiciste (acción y monto total en la calle).
3. Recién entonces se reconstruye la calle hasta tu turno, se consulta al RTA y se muestra su estrategia completa: tu frecuencia, la jugada principal, un veredicto (coincide / mixta / poco frecuente / desvío) y el EV estimado que cediste. Todo queda en el **Diario de Estudio**.

### 5. Importar historiales de mano (post-sesión)

En la pestaña **Estudio**, cargá los `.txt` exportados de PokerStars o GGPoker (cash NLHE) o pegá el texto y tocá **Importar manos**. Cada mano se reproduce en el simulador y se guarda en SQLite: perfiles bayesianos, stats por nodo, sizing y showdowns. Las manos repetidas se saltean. Con **Comparar cada decisión del Hero con el RTA**, cada decisión tuya entra al Diario, que resume en qué calles y acciones te alejás más del RTA.

Por CLI:
```powershell
python -m poketext import-history sesion1.txt sesion2.txt --review
```
Las manos con ciegas muertas, straddles no estándar o stacks menores a 1 bb se informan como "no reproducibles" y no se guardan.

Variables opcionales: `POKETEXT_VISION_MODEL` (por defecto `claude-opus-5-5`) y `POKETEXT_VISION_EFFORT` (por defecto `high`). La imagen se envía a Claude (Anthropic). Cada análisis consume uso de tu plan en modo Claude Code, o tokens de la API en modo API. Una captura tarda unos 15 s.
