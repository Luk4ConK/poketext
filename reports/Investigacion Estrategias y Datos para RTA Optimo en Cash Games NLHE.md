# Investigación: Estrategias Óptimas, Arquitectura de Datos y Modelado de Jugadores para un RTA en Cash Games NLHE

*Documento de investigación técnica y diseño de sistema. Fecha: 19 de diciembre de 2026.*  
*Ámbito: motor de decisión en tiempo real (API-native) para entornos privados consentidos de No-Limit Texas Hold'em Cash Games, orientado a evaluar el techo real de desempeño frente a jugadores humanos experimentados.*

---

## 1. Principio rector: GTO como ancla, Explotación Certificada como techo

La literatura de IA en juegos de información imperfecta (2007–2026) converge en una conclusión clara sobre cómo maximizar rendimiento frente a jugadores humanos en NLHE Cash Games:

1. **GTO puro (CFR / DCFR / Blueprint + Subgame Solving)** garantiza un piso inexplotable en juegos de 2 jugadores suma-cero y un desempeño empíricamente superhumano en 6-max (Pluribus), pero **deja EV significativo sobre la mesa** frente a humanos con fugas persistentes (over-folding a c-bet, calling stations, desbalanceo de tamaños en river, tilt).
2. **Explotación ingenua (*Best Response* directo sobre estadísticas observadas)** es peligrosa contra jugadores experimentados: con muestras chicas sobreajusta al ruido de cartas, y contra un regular atento se vuelve trivialmente contra-explotable en cuanto el rival cambia de marcha.
3. **El diseño óptimo** combina ambos mundos: **un motor GTO sensible al rake como estrategia ancla** + **un módulo jerárquico bayesiano de perfilado de rivales** que solo activa desviaciones explotativas bajo **restricciones matemáticas de seguridad** (*Restricted Nash Response*, *Data-Biased Response*, *Confidence-Scheduled Responses* y regularización KL).

| Estrategia | Fortaleza | Debilidad principal | Uso recomendado en el RTA |
|---|---|---|---|
| **GTO puro (Blueprint + Subgame Solving)** | Inexplotable (HU); sólido contra rivales desconocidos o muy fuertes | No maximiza contra fugas claras del rival o de la mesa | **Ancla obligatoria** con 0–100 manos y en nodos sin muestra suficiente |
| **Best Response (BR) ingenuo / Node-Locking sin cota** | Máximo EV teórico si el modelo del rival es 100% exacto y estacionario | Catastrófico con muestras chicas o si el rival se adapta | **Descartado** en producción |
| **Restricted Nash Response (RNR) / Data-Biased Response (DBR)** | Trade-off matemático óptimo entre explotación y seguridad; $p(I)$ escala con los datos de cada nodo | Requiere calibrar pseudocuentas del prior y peso $p(I)$ | **Núcleo de explotación** en subjuegos postflop y ajustes preflop |
| **Safe Exploitation con Secuencias de Confianza y Presupuesto KL (2025–2026)** | Solo explota cuando el intervalo de confianza *anytime-valid* se separa del equilibrio y acota pérdidas bajo cambio de marcha del rival | Más complejo de implementar; requiere trackear historial completo por nodo | **Capa de control** para jugar contra regulares experimentados que se adaptan |

---

## 2. Estrategias algorítmicas óptimas para Cash Games NLHE

Un RTA pensado específicamente para **Cash Games** tiene exigencias matemáticas distintas a un bot de torneos o a un benchmark académico sin rake.

### 2.1 Especificidades críticas de Cash Games (que cambian el equilibrio)

1. **Impacto del Rake y Rake Cap (no usar soluciones cEV sin rake):**
   - El rake transforma un juego de suma cero en uno de suma negativa. Resolver cash games con `rake = 0` produce estrategias **estructuralmente perdedoras** en límites con rake medio/alto.
   - **Efecto preflop:** castiga severamente el *cold-calling* (especialmente fuera de posición y en botes multiway), estrecha los rangos de apertura desde UTG/HJ y empuja la estrategia óptima hacia **3-bet o fold** en casi todas las posiciones salvo BB (que ya invirtió 1 bb) y parcialmente BTN.
   - **Efecto postflop:** devalúa manos medias que dependen de realizar equity barato; los solvers bajo rake aumentan la frecuencia de check/fold con manos marginales y prefieren líneas que cierren botes antes o presionen con *fold equity*.
   - **Regla de ingeniería:** las tablas preflop y los solvers postflop deben recibir explícitamente `(rake_pct, rake_cap_bb, no_flop_no_drop)` como parámetros de primera clase.

2. **Bunching Effect en 6-max / 9-max:**
   - Cuando jugadores en posiciones tempranas (UTG, HJ) foldean, sus rangos de fold contienen desproporcionadamente cartas bajas y medias, por lo que **el mazo restante se enriquece en cartas altas** (Ases, Reyes, broadways).
   - Ignorar el *bunching effect* distorsiona las frecuencias de robo desde CO/BTN/SB y la defensa de BB. Solvers modernos como `postflop-solver` (Rust) modelan explícitamente el bunching hasta 4 jugadores foldeados sin heurísticas aproximadas.

3. **Profundidad de stack dinámica (50 bb, 100 bb, 150–250 bb+ deep) y SPR:**
   - En cash games los stacks no son uniformes: una misma mesa suele mezclar un short-stack de 40 bb con regulares de 100 bb y deep stacks de 200+ bb.
   - A mayor stack efectivo, el valor relativo de la **ventaja de nuts** (*nut advantage*), *suited connectors*, *suited aces* y pares bajos aumenta por *implied odds*, y el árbol postflop crece exponencialmente.
   - **Regla de ingeniería:** indexar tablas preflop en al menos 4–5 cubetas de stack efectivo (`40bb`, `60bb`, `100bb`, `150bb`, `200bb+`) y usar *depth-limited solving* en postflop cuando el SPR supera un umbral.

### 2.2 Arquitectura algorítmica por calle y número de jugadores

| Situación | Frecuencia en Cash 6-max | Algoritmo óptimo en tiempo real | Latencia objetivo |
|---|---|---|---|
| **Preflop (cualquier # jugadores)** | 100% de manos | **Lookup exacto precomputado** (169 manos canónicas × posición × stack × rake × acción previa) + ajuste bayesiano/DBR contra perfiles extremos | `< 1 ms` |
| **Flop HU** | ~80–85% de los botes que ven flop | **Caché L1 de 1.755 flops isomórficos** (los 22.100 flops físicos colapsan sin pérdida estratégica a 1.755 clases por simetría de palos) + **Nested Safe Subgame Solving** en Rust/CUDA cuando el spot sale del árbol cacheado | `< 10 ms` (hit) / `1–5 s` (solve) |
| **Turn HU** | Subconjunto de botes HU | **DCFR+ en tiempo real sin abstracción de cartas** (compilado en Rust/C++ con SIMD/Rayon o GPU) arrancando desde el *Public Belief State* actualizado | `0,1–1,5 s` |
| **River HU** | Subconjunto de botes HU | **DCFR+ exacto sin abstracción de cartas** (rango contra rango, blockers exactos, exploitability `< 0,25%` del bote); permite inyectar **RNR / Node-Locking seguro** en milisegundos | `5–200 ms` |
| **Postflop Multiway (3+ jugadores)** | ~15–20% de los botes postflop | **Blueprint MCCFR** entrenado offline con abstracción *Potential-Aware EMD* + búsqueda con límite de profundidad y **múltiples estrategias de continuación sesgadas** (estilo Pluribus) o red de valor sobre estados de creencia (estilo ReBeL) | `0,5–3 s` |

### 2.3 Abstracción de tamaños de apuesta y manejo de acciones *Off-Tree*

- **Cuántos tamaños de apuesta usar:** la investigación con solvers demuestra que el costo en EV de usar una abstracción compacta y bien elegida (2–3 tamaños por calle: ej. `33%`, `75%`, `125%` pot + `all-in` según SPR) es sorprendentemente bajo (**`< 0,1–0,5 bb/100`**), mientras que agregar 5–7 tamaños multiplica el tamaño del árbol y empeora la convergencia dentro del presupuesto de tiempo.
  - Tamaños pequeños (`25%–33%`): alta frecuencia en boards con ventaja de rango lineal y protección.
  - Tamaños grandes / overbets (`75%–150%+`): rangos polarizados (nuts + bluffs con buenos blockers / equity).
- **Cuando el rival apuesta un tamaño fuera del árbol (*Off-Tree*):**
  - *Nivel 1 (rápido):* **Traducción pseudo-armónica** (Ganzfried & Sandholm, 2013), que evita las fugas del redondeo al vecino más cercano preservando la geometría de *pot odds*.
  - *Nivel 2 (óptimo en tiempo real):* **Nested Safe Subgame Solving** (Libratus/Pluribus): reconstruir el subjuego **desde el tamaño exacto** que apostó el humano sin redondear, anclando las hojas con estrategias de continuación seguras o una red de valor (*ReBeL / DeepStack*). Esto elimina por completo la posibilidad de que un humano experimentado explote bordes de abstracción.
- **Anytime Solving (manejo estricto de latencia):** el motor debe mantener siempre una acción de respaldo válida en `<5 ms` (desde el blueprint/lookup) y refinar iterativamente con DCFR+ hasta cumplir la tolerancia de *exploitability* o agotar el 85% del `time_budget_ms`.

---

## 3. Qué datos necesita el RTA: esquema completo en 4 capas

Guardar "solo cartas y apuestas" es insuficiente para un sistema óptimo. Los datos deben estructurarse en **cuatro capas bien diferenciadas**.

### Capa A — Reglas económicas y contexto de mesa (Estático / por mesa)
- `table_id`, `game_type` (`nlhe_hu`, `nlhe_6max`, `nlhe_9max`), `small_blind`, `big_blind`, `ante`, `straddle`.
- `rake_pct`, `rake_cap_bb`, `no_flop_no_drop` (booleano).
- Perfil de profundidad de la mesa: stacks de todos los asientos (permite calcular stacks efectivos pares y detectar short-stacks o deep-stacks).

### Capa B — Estado dinámico de la mano (*Public Belief State*)
- `hand_id`, `timestamp_utc`, `button_seat`, `hero_seat`, `hole_cards`, `board`.
- Secuencia completa de eventos `ActionEvent`: `(street, seat, action, amount_chips, pot_before, bet_frac_pot, effective_spr, decision_time_ms)`.
- **Estado de creencias vivo (*Reach Probabilities*):** vector de pesos sobre los **1.326 combos** por cada jugador activo, actualizado calle por calle tras cada acción observada. Este es el dato matemático más importante del motor: el solver de Turn/River solo es tan preciso como los rangos que heredó de Preflop y Flop.

### Capa C — Historial persistente de jugadores (Base de datos conductual)

Guardar cada decisión histórica por `player_id` permite detectar patrones reales **siempre que se respete la velocidad de convergencia estadística** de cada métrica:

| Métrica / Feature | Qué mide | Muestra mínima (señal gruesa) | Muestra fiable (convergencia) | Valor explotativo principal |
|---|---|---|---|---|
| **VPIP** | % de manos en que pone dinero voluntariamente preflop | ~20–50 manos | 300+ manos | Detecta inmediatamente recreacionales loose (>35%) o nits (<17%) |
| **PFR y brecha (VPIP − PFR)** | Iniciativa preflop vs. pasividad (limp / cold-call) | ~20–50 manos | 300+ manos | Brecha grande (>12 pp) = *Calling Station / Loose-Passive* |
| **RFI por posición (UTG/HJ/CO/BTN/SB)** | Frecuencia de apertura según asiento | ~100 manos | 500–1.000 manos | Ajustar defensa de BB y frecuencia de 3-bet por posición |
| **Limp % y Fold to Iso-Raise** | Pasividad preflop y respuesta a aislamientos | ~50–100 manos | 300–500 manos | Enorme fuente de EV en cash games con recreacionales |
| **3-Bet % y Fold to 3-Bet %** | Agresión preflop y defensa frente a resubidas | ~100 ops (~1.000 manos) | 500+ ops (~5.000 manos) | Ajustar 4-bet bluffs y frecuencia de 3-bet ligero |
| **Flop C-Bet % y Fold to Flop C-Bet %** | Frecuencia de continuación y abandono en flop (IP vs. OOP, SRP vs. 3BP) | ~30 ops (~100–200 manos) | 200+ ops (~600–1.000 manos) | Explotación de mayor impacto postflop (float/probe/barrel) |
| **Turn Barrel / Delayed C-Bet / Check-Raise Flop** | Presión en calles medias y defensa agresiva | ~50–100 ops (~1.000+ manos) | 300+ ops (~3.000+ manos) | Detecta rivales "one-and-done" o sobre-agresivos en flop |
| **WTSD % y W$SD %** | Tendencia a llegar al showdown y tasa de victoria en él | ~100 showdowns (~500–1.000 manos) | 300+ showdowns (~3.000 manos) | Alto WTSD (>32%) → ampliar valor fino y recortar bluffs; bajo (<24%) → presionar más |
| **WWSF % y AFq por calle** | Agresión general postflop y pelea por botes | ~200 ops | 1.000+ ops | Separa regulares pasivos de LAGs que roban botes abandonados |
| **River Bet / River Fold to Raise / River Bluff %** | Comportamiento en el river | ~500+ ops | 2.000+ ops (**rara vez converge por jugador**) | **Peligro de sobreajuste:** nunca usar crudo; solo con fuerte prior bayesiano + arquetipo |

#### Tres señales especiales de alto valor en cash games (cuando se guardan historiales)

1. **Sizing Tells (Correlación tamaño de apuesta ↔ fuerza al showdown):**
   - Guardar en una tabla `player_showdowns` cada mano revelada junto con el vector de tamaños apostados por calle (`<35%`, `35%–65%`, `65%–110%`, `>110% overbet`) y la categoría de fuerza relativa de mano (*air*, *bluff-catcher*, *medium value*, *strong/nuts*).
   - Muchos humanos (incluso ganadores de límites medios) desbalancean sus tamaños de forma inconsciente (ej.: apuestan 25%–33% en river solo con manos medias de bloqueo y overbetean casi exclusivamente por valor). A diferencia de estadísticas raras, los *sizing tells* extremos son una de las fugas más rentables para ajustar vía *node-locking* acotado.
   - **Advertencia crítica — Censura de Showdown (*Showdown Censoring*, arXiv ago-2026):** las manos que llegan al showdown **no** son una muestra aleatoria de las apuestas del rival (si tú foldeás ante un overbet, nunca ves si era bluff o valor). Si calculás `bluffs_vistos / showdowns` sin corregir por la frecuencia con que tú o la mesa pagan cada tamaño, sobreestimás o subestimás el bluff real. El registro debe guardar **tanto los showdowns como los folds ante cada tamaño** para estimar correctamente la tasa bajo censura.

2. **Timing Tells (Latencia de decisión):**
   - Guardar `decision_time_ms` por acción, **normalizado intra-jugador** (z-score o percentil respecto a la propia mediana del jugador en esa sesión, ya que el multitabling o la latencia de red cambian el tiempo base).
   - Señales empíricas típicas: *snap-call* / *snap-check* suelen asociarse a rangos *capped* o decisiones triviales; *tank-raise* suele sesgarse hacia fuerza polarizada o decisiones difíciles.
   - **Regla de ingeniería:** nunca codificar reglas fijas globales de timing; tratarlo como feature auxiliar bayesiana que solo adquiere peso tras validar correlación estadísticamente significativa en el historial propio de ese jugador.

3. **Detección de Deriva No Estacionaria (*Tilt* y Cambio de Marcha / *Gear Shifting*):**
   - Los humanos no son estacionarios: después de perder un bote grande (`>50 bb`), llevar 3+ horas jugando o notar que el bot los explota, cambian sus frecuencias.
   - Un promedio acumulado simple desde la mano #1 tarda cientos de manos en reflejar un cambio repentino.
   - **Solución:** mantener **dos vistas en paralelo** por jugador:
     - **Perfil estructural (largo plazo):** acumulación histórica con decaimiento lento.
     - **Perfil de sesión (EWMA — Media Móvil Exponencialmente Ponderada):** peso exponencial con vida media de ~30–50 manos + indicadores de contexto (`session_net_bb`, `last_20_hands_net_bb`, `big_pot_lost_recently`, `session_duration_min`).
   - Cuando la divergencia entre el perfil EWMA reciente y el estructural supera un umbral estadístico (detección de cambio de régimen / *drift*), el motor incrementa temporalmente la incertidumbre (reduce explotación arriesgada si es un regular que cambió de marcha, o ajusta hacia explotación de tilt si VPIP/AFq se dispararon tras una pérdida fuerte).

### Capa D — Datos de mesa y tendencias poblacionales (*Pool Priors / MDA*)
- **Priors del pool privado:** en vez de inicializar a un jugador nuevo asumiendo GTO perfecto, usar las frecuencias agregadas de las manos ya observadas en esa misma plataforma privada (análisis de población propio) como prior empírico $\theta_{\text{pool}}$.
- **Meta de la mesa actual:** VPIP medio de la mesa, % de botes multiway y perfil de los jugadores inmediatamente a izquierda y derecha del héroe (abrir desde CO con dos *calling stations* en las ciegas requiere un rango distinto que con dos regulares agresivos de 3-bet alto).

---

## 4. Cómo explotar historiales sin sobreajustar: el modelo jerárquico de 3 niveles

El mayor error al construir un RTA adaptativo es intentar estimar 80 estadísticas independientes por jugador desde la mano 30. La arquitectura respaldada por la investigación resuelve el problema en **tres niveles conectados**:

```
   [Historial del jugador + Pool de la plataforma]
                         │
                         ▼
   NIVEL 1: Mezcla Bayesiana de Arquetipos (Dirichlet Mixture)
   (20–300 manos) → P(Nit | datos), P(TAG | datos), P(LAG | datos),
                    P(Loose-Passive | datos), P(Maniac | datos), P(GTO-Reg | datos)
                         │  transfiere prior informado a calles tardías
                         ▼
   NIVEL 2: Frecuencias por Nodo (Dirichlet-Multinomial + EWMA Drift)
   θ̂(I) = [ α₀ · θ_arquetipo(I) + c_EWMA(I) ] / [ α₀ + n_EWMA(I) ]
                         │  produce media posterior + intervalo de confianza anytime-valid
                         ▼
   NIVEL 3: Compuerta de Explotación Segura (CS-RNR + Presupuesto KL)
   • Calcula peso seguro p(I) ∈ [0, p_max]:
     si el IC del rival incluye la frecuencia GTO → p(I) = 0 (juega GTO puro)
   • Si el IC se separa del GTO → p(I) crece gradualmente acotado por riesgo KL
   • Alimenta al solver DCFR+ como Restricted Nash Response (RNR)
```

### Por qué funciona esta arquitectura

1. **Transferencia de información con muestras chicas (Nivel 1):** con solo 40 manos de un rival (`VPIP 52%`, `PFR 8%`, `Limp 35%`), todavía no viste casi ningún River suyo, pero su probabilidad posterior de ser *Loose-Passive* ya supera el 85%. Ese arquetipo entrega un prior mucho más realista para sus calles postflop (más calldown, menos bluffs polarizados) que asumir GTO perfecto.
2. **Suavizado bayesiano exacto por nodo (Nivel 2):** las pseudocuentas $\alpha_0$ impiden reaccionar a ruido. Ejemplo: si un rival foldeó 3 de 3 veces a c-bet en flop ($100\%$ crudo), con prior de arquetipo $45\%$ y $\alpha_0 = 20$, su posterior es $(20 \cdot 0.45 + 3) / 23 = 52.2\%$, no $100\%$. En cambio, con 120 observaciones y 78 folds ($65\%$), el posterior sube a $62.1\%$ con intervalo estrecho.
3. **Explotación certificada y anti-trampa (Nivel 3):**
   - **Data-Biased / Confidence-Scheduled RNR:** en el solver de subjuego (por ejemplo, nuestro `RiverDCFRSolver` o el backend postflop de Fase 2), el rival se modela como una mezcla: con probabilidad $p(I)$ sigue su estrategia posterior estimada $\hat{\sigma}_{\text{rival}}$ y con probabilidad $1 - p(I)$ juega una mejor respuesta libre contra nosotros.
   - Si el rival es un regular fuerte cuyas frecuencias están cerca del GTO, $p(I) \approx 0$ y el motor converge automáticamente al **GTO puro** (cero vulnerabilidad).
   - Si el rival desvía de forma estadísticamente confirmada, $p(I)$ sube y el solver encuentra automáticamente la **respuesta explotativa más rentable sin abrir flancos innecesarios** (y si el rival detecta el ajuste y cambia de marcha, la deriva EWMA + presupuesto KL retrae $p(I)$ de inmediato).

---

## 5. Qué NO funciona (antipatrones a evitar antes de programar)

1. **Usar un LLM en el bucle de decisión en tiempo real:** los benchmarks de 2026 muestran que incluso los mejores LLMs pierden 16–20 bb/100 contra un solver en HU, cometen ~2% de errores de lectura de cartas y tienen latencias incompatibles con subgame solving. El LLM solo sirve **fuera de línea** para generar reportes post-experimento o resumir patrones del historial.
2. **Aplicar *node-locking* ingenuo en un único nodo:** bloquear una sola acción del rival (ej. "paga de más en el flop") hace que el solver asuma que en turn y river el rival volverá a jugar GTO perfecto, lo que genera líneas distorsionadas. Siempre hay que propagar ajustes coherentes de arquetipo o acotar la divergencia respecto al ancla GTO mediante RNR / KL.
3. **Ignorar el rake en cash games:** usar rangos de torneo/cEV produce over-calling preflop que desangra bb/100 en mesas con rake.
4. **Confiar en estadísticas de River o showdowns sin corrección de muestra/censura:** con menos de ~500 oportunidades en river, la tasa cruda de bluff o fold-to-raise es ruido puro y suele estar sesgada por censura de showdown.
5. **Medir si el modelado de rivales funciona mirando solo bb/100 bruto en pocas manos:** cualquier mejora explotativa real debe validarse con **A/B testing en partidas duplicadas + AIVAT** (comparando *GTO puro* vs. *GTO + RNR Bayesiano* sobre las mismas cartas contra los mismos humanos/agentes).

---

## 6. Traducción directa al diseño de `poketext` (Plan técnico antes de codificar Fase 2)

El esqueleto actual de `src/poketext` ya implementa el contrato API/ACPC, evaluador exacto, rangos, traducción pseudo-armónica, solver DCFR+ de River y harness Duplicate + AIVAT. A la luz de esta investigación, la arquitectura óptima para las próximas fases de implementación queda definida en **4 bloques concretos**:

### Bloque 1 — Base de datos persistente de historiales y perfiles (`src/poketext/storage/`)
Esquema SQLite ligero (local, cero dependencias externas, migrable a PostgreSQL) con 5 tablas:
- `tables`: reglas económicas (`rake_pct`, `rake_cap_bb`, `blinds`, `ante`, `game_type`).
- `hands`: metadata de mano, board, pot final, rake cobrado, resultado.
- `actions`: cada decisión con `(hand_id, player_id, street, node_key, action, bet_frac_pot, effective_spr, decision_time_ms, is_hero)`.
- `player_showdowns`: cartas reveladas, categoría de fuerza de mano, secuencia de `bet_frac_pot` y conteo de acciones no vistas (para corregir censura de showdown).
- `player_profiles`: conteos acumulados + acumuladores **EWMA** por `(player_id, node_key)` + distribución posterior sobre $K = 6$ arquetipos + alertas de *drift*/tilt de sesión.

### Bloque 2 — Motor de perfilado bayesiano y explotación segura (`src/poketext/modeling/`)
- **Clasificador Dirichlet de 6 arquetipos** (*GTO-Reg, TAG, LAG, Nit, Loose-Passive, Maniac*) actualizado en `<1 ms` tras cada mano.
- **Estimador Dirichlet-Multinomial por nodo** con prior heredado del arquetipo + decaimiento EWMA.
- **Detector de *sizing tells* y *drift* de sesión** (divergencia EWMA vs. estructural).
- **Planificador de confianza (*Confidence-Scheduled* $p(I)$):** calcula el parámetro de restricción $p(I) \in [0, p_{\max}]$ y el presupuesto de divergencia KL para cada nodo consultado.

### Bloque 3 — Solver DCFR+ con soporte nativo de Restricted Nash Response (RNR) y Rake
- Extender `src/poketext/engine/subgame_cfr.py` para aceptar:
  - `rake_pct` y `rake_cap` directamente en los pagos terminales (actualmente asume suma constante `pot_0` sin rake).
  - `villain_model_strategy` y peso de confianza `rnr_p` $\in [0, 1]$: en los nodos del rival, su estrategia en cada iteración DCFR se restringe a `p * sigma_model + (1 - p) * sigma_cfr`, produciendo una **Restricted Nash Response real** en milisegundos.
- Conectar `ExternalSolverBackend` a un solver postflop compilado (`postflop-solver` en Rust o `TexasSolver` en C++) con soporte de **rake, bunching effect, node-locking** y caché L1 de **1.755 flops isomórficos** para resolver Flop y Turn HU en tiempo real.

### Bloque 4 — Validación experimental A/B en tu plataforma privada
- Correr dos versiones instrumentadas del mismo motor sobre partidas duplicadas + AIVAT contra los jugadores experimentados:
  - **Brazo A (Control):** Motor GTO puro (ancla rake-aware + DCFR+ sin modelado de rivales).
  - **Brazo B (Tratamiento):** Mismo motor + Base de datos de rivales + Perfilado Bayesiano + RNR seguro.
- Criterio científico: solo promover el módulo adaptativo si demuestra ganancia positiva estadísticamente significativa sobre el Brazo A (o confirmar empíricamente en qué perfil de jugador suma EV y contra qué regulares conviene mantener $p(I) \to 0$).

---

## Referencias principales utilizadas
- Johanson, Zinkevich & Bowling (NIPS 2007) — *Computing Robust Counter-Strategies* (Restricted Nash Response, RNR).
- Johanson & Bowling (AAMAS 2009) — *Data Biased Robust Counter Strategies* (Data-Biased Response, DBR).
- Ganzfried & Sandholm (2013) — *Action Translation in Extensive-Form Games with Large Action Spaces* (mapeo pseudo-armónico).
- Moravčík et al. (Science 2017) — *DeepStack: Expert-level artificial intelligence in heads-up no-limit poker*.
- Brown & Sandholm (NeurIPS 2017; AAAI 2019; Science 2019) — *Safe and Nested Subgame Solving*, *Discounted CFR*, *Pluribus*.
- Burch et al. (AAAI 2018) — *AIVAT: A New Variance Reduction Technique for Agent Evaluation in Imperfect Information Games*.
- Brown et al. (NeurIPS 2020) — *Combining Deep Reinforcement Learning and Search for Imperfect-Information Games* (ReBeL).
- Sokota et al. (2023–2024) — *A Unified Approach to Reinforcement Learning, Quantal Response Equilibria, and Two-Player Zero-Sum Games* (Magnetic Mirror Descent, MMD).
- Literatura reciente de explotación segura (2025–2026): *Confidence-Scheduled Restricted Responses* (arXiv jul-2026), *Safe Observation Capacity under Showdown Censoring* (arXiv ago-2026), *SafeAdapt-Poker: Counterfactual Risk Calibration under Opponent Shift* (arXiv oct-2026).
