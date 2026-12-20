# Arquitectura RTA API-Native y Protocolo de Benchmark Humano-vs-IA

*Documento técnico y plan de experimentación. Fecha: 19 de diciembre de 2026.*  
*Alcance estricto: entorno privado con permiso explícito para agentes/RTA mediante protocolo estructurado (JSON/HTTP o ACPC). Sin cámara externa, sin captura de pantalla, sin automatización de interfaz gráfica ni técnicas de evasión.*

---

## 1. Cambio de paradigma: de visión artificial a arquitectura API-native

Eliminar la cámara externa y operar directamente sobre una plataforma privada que habilita la integración por protocolo resuelve de raíz el cuello de botella de percepción y redefine el proyecto como un **sistema de decisión en tiempo real para juegos de información imperfecta** más un **marco experimental riguroso** para medir su desempeño frente a humanos experimentados.

| Dimensión | Hipótesis descartada (cámara + scraping) | Arquitectura API-native (este proyecto) |
|---|---|---|
| Ingesta de estado | Visión por computador (~98–99% precisión; ~1–2% errores de lectura corrompen la mano) | Payload estructurado JSON/WebSocket o protocolo ACPC (`MATCHSTATE`): **0% error de lectura**, `<1 ms` |
| Historial de acciones y stacks | Reconstrucción frágil por frames | Estado exacto y determinista provisto por el servidor de la plataforma |
| Ejecución | Humano traduciendo salidas (introduce error de ejecución y latencia) | Respuesta estructurada (distribución mixta + acción muestreada + EV); permite probar **tanto ejecución directa por API como modo asesor humano** y medir la brecha entre ambos |
| Auditoría científica | Difícil de reproducir | Logging determinista en JSONL, partidas duplicadas (mismas cartas espejadas) y estimación de varianza reducida (AIVAT) |

---

## 2. Qué se necesita realmente para competir contra humanos experimentados

Un error frecuente en proyectos de IA de póker es confundir un motor heurístico (equity + pot odds + reglas) o un LLM generalista con un motor competitivo. La evidencia empírica fija un piso técnico claro:

| Nivel de motor | Tecnología | Rendimiento esperado frente a regulares experimentados | Rol en el proyecto |
|---|---|---|---|
| **Nivel 0 — Heurístico / Equity** | Evaluación de mano + Monte Carlo + reglas | Pierde fuerte: rangos desbalanceados, explotable por tamaño y frecuencia | Baseline de control y prueba del harness |
| **Nivel 1 — LLM generalista** | Prompts / tool-calling sobre LLM | Pierde ~16–20 bb/100 contra GTO Wizard AI en HU ([arXiv 2603.23660](https://arxiv.org/html/2603.23660)); latencia alta | **Fuera del loop en tiempo real**; solo analista post-sesión |
| **Nivel 2 — Híbrido Preflop + Solver Postflop HU (DCFR)** | Tablas GTO preflop + solver DCFR exacto en tiempo real en botes HU (~80–85% de los botes postflop en 6-max) | **Muy fuerte en HU**; competitivo/superior frente a regulares humanos en botes heads-up si las tablas preflop y el tracking de rangos son sólidos | **Núcleo de Fase 1–2** (River DCFR nativo en v0.1 + integración Rust/C++ para Flop/Turn) |
| **Nivel 3 — Blueprint MCCFR + Subgame Solving con límite de profundidad** | Arquitectura tipo Pluribus / DeepStack / ReBeL: blueprint precomputado (6-max) + búsqueda en subjuegos con hojas sesgadas o red de valor | **Nivel profesional / superhumano** en HU y multiway (Pluribus: +48 ± 25 mbb/mano en 6-max frente a pros) | **Objetivo de Fase 3** para evaluar techo real en 6-max multiway |
| **Nivel 4 — Explotación segura (A/B experimental)** | Tracking bayesiano de oponentes + *node-locking* / *Restricted Nash Response* (RNR) | Teóricamente superior a GTO puro frente a rivales con fugas estables; riesgo de contra-explotación si la muestra es chica | **Experimento Fase 4**: comparar GTO puro vs. Explotación acotada |

**Conclusión de diseño:** para medir el alcance *real* de un RTA moderno frente a jugadores experimentados no sirve un LLM ni un bot de reglas. Se requiere una **arquitectura híbrida de 3 capas** (lookup preflop + solver DCFR en tiempo real para botes HU + blueprint/subgame solving para multiway), desacoplada del servidor de juego mediante un contrato API limpio.

---

## 3. Arquitectura del sistema (3 capas + harness experimental)

```
┌─────────────────────────────────────────────────────────────────────────┐
│                    PLATAFORMA PRIVADA (CONSENTIDA)                      │
│     Envía estado exacto vía HTTP JSON / WebSocket / ACPC MATCHSTATE     │
└───────────────────────────────────┬─────────────────────────────────────┘
                                    │ GameState (cartas, board, stacks,
                                    │ historial, pot, acciones legales)
                                    ▼
┌─────────────────────────────────────────────────────────────────────────┐
│                 CAPA 0: ADAPTADOR DE PROTOCOLO Y API                    │
│  POST /v1/decide  │  POST /v1/decide/acpc  │  Validación + Telemetría   │
└───────────────────────────────────┬─────────────────────────────────────┘
                                    ▼
┌─────────────────────────────────────────────────────────────────────────┐
│             CAPA 1: TRACKER DE CREENCIAS Y TRADUCCIÓN DE ACCIONES       │
│  • Rango vivo (1.326 combos) por jugador activo                         │
│  • Actualización bayesiana street a street                              │
│  • Traducción pseudo-armónica (Ganzfried-Sandholm) para tamaños off-tree│
└───────────────────────────────────┬─────────────────────────────────────┘
                                    ▼
┌─────────────────────────────────────────────────────────────────────────┐
│                    ROUTER DE DECISIÓN EN TIEMPO REAL                    │
├──────────────────────┬──────────────────────────┬───────────────────────┤
│   PREFLOP (< 1 ms)   │  POSTFLOP HU (0.05–6 s)  │ POSTFLOP MULTIWAY     │
│                      │                          │                       │
│  Lookup de tablas    │  • River: Solver DCFR    │ • Fase 1 (v0.1):      │
│  GTO precomputadas   │    exacto en memoria     │   Fallback heurístico │
│  (169 manos canón.,  │    (incluido en v0.1)    │   etiquetado          │
│  posición, stack,    │  • Flop/Turn: Backend    │ • Fase 3: Blueprint   │
│  secuencia, rake)    │    externo Rust/C++      │   MCCFR 6-max +       │
│                      │    (postflop-solver /    │   depth-limited       │
│                      │    GTOpen / TexasSolver) │   subgame solving     │
│                      │    + caché de 1.755      │                       │
│                      │    flops isomórficos     │                       │
└──────────┬───────────┴────────────┬─────────────┴───────────┬───────────┘
           └────────────────────────┼─────────────────────────┘
                                    ▼
┌─────────────────────────────────────────────────────────────────────────┐
│                SALIDA ESTRUCTURADA + LOGGER EXPERIMENTAL                │
│  • Distribución mixta {acción: probabilidad} + EV por acción            │
│  • Acción muestreada (con RNG o argmax) + exploitability + latencia_ms  │
│  • Registro JSONL para evaluación AIVAT / Duplicate Match / Post-mortem │
└─────────────────────────────────────────────────────────────────────────┘
```

### 3.1 Contrato de entrada y salida (Protocolo)

El motor nunca lee pantallas ni procesa imágenes. Recibe un `GameState` explícito (en JSON o ACPC `MATCHSTATE`) con:
- `hand_id`, `game_type` (`nlhe_hu` o `nlhe_6max`), `small_blind`, `big_blind`, `ante`, `rake_pct`, `rake_cap`
- `street` (`preflop`, `flop`, `turn`, `river`)
- `hero_seat`, `button_seat`, `hole_cards` (2 cartas), `board` (0, 3, 4 o 5 cartas)
- `seats`: lista con `seat`, `player_id`, `stack`, `committed_street`, `committed_total`, `in_hand`, `all_in`
- `actions`: secuencia completa de acciones de la mano por street
- `legal_actions`: acciones permitidas con rangos `min_amount` / `max_amount`
- `time_budget_ms`: presupuesto de tiempo para la decisión

Devuelve un `DecisionResponse` con:
- `recommended_action` y `amount` (muestreados de la estrategia mixta para mantener balance)
- `strategy`: mapa de probabilidades `{acción: prob}`
- `action_evs`: valor esperado estimado por acción en fichas / big blinds
- `engine_tier`: qué capa resolvió la mano (`preflop_lookup`, `dcfr_river_solver`, `external_postflop_solver`, `multiway_blueprint`, `baseline_fallback`)
- `exploitability_pct_pot`: distancia a equilibrio de Nash cuando la resuelve un solver DCFR
- `latency_ms` y `iterations`

### 3.2 Traducción de acciones fuera del árbol (*Off-Tree Action Translation*)

En No-Limit Hold'em un humano puede apostar cualquier tamaño (por ejemplo, 63% del bote cuando el árbol abstracto del solver tiene 50% y 75%). Si se redondea al más cercano (*nearest-neighbor*), un jugador experimentado puede explotar el borde de redondeo.

La solución estándar en IA de póker es el **mapeo pseudo-armónico** (Ganzfried & Sandholm, 2013): dado un tamaño real $x \in [A, B]$ (como fracción del bote) entre dos tamaños abstractos $A$ y $B$, la probabilidad de mapear la acción al tamaño menor $A$ es:

$$f_{A,B}(x) = \frac{(B - x)(1 + A)}{(B - A)(1 + x)}$$

Esto preserva la geometría de *pot odds* y minimiza la pérdida de EV por abstracción. Está implementado directamente en `src/poketext/engine/ranges.py`.

### 3.3 Integración de solvers open-source de alto rendimiento (Fase 2)

En Python + NumPy puro se puede resolver un subjuego de **River** exacto rango-contra-rango en decenas a cientos de milisegundos (lo que ya implementa `src/poketext/engine/subgame_cfr.py`), pero resolver un árbol completo de **Flop o Turn** en tiempo real requiere compilación nativa SIMD/multihilo o GPU:

| Motor open-source | Lenguaje | Algoritmo | Fortaleza principal | Latencia típica (postflop HU) |
|---|---|---|---|---|
| **`postflop-solver`** (`b-inary/postflop-solver`) | Rust (SIMD + Rayon) | DCFR con isomorfismos y *bunching effect* nativo (6-max) | Librería limpia y ultra rápida en CPU para 2 jugadores postflop | River: ~5–30 ms; Turn: ~0.1–1 s; Flop (árbol compacto): ~2–8 s |
| **`GTOpen`** (`MatthewPDingle/GTOpen`) | Rust + CUDA GPU | CFR en CPU/GPU + Multiway Preflop Lab | Resuelve árboles de Flop de millones de nodos en segundos con GPU NVIDIA | Flop en GPU: ~1–3 s |
| **`TexasSolver`** (`bupticybee/TexasSolver`) | C++ (+ forks CUDA) | CFR+ | Interfaz CLI/scriptable madura, fácil de envolver vía subprocess/IPC | Turn: ~0.3–2 s; Flop: ~3–15 s |
| **`103.RSCH.river`** (`Smokeybear10`) | Rust | Abstracción EMD + External-Sampling MCCFR | Referencia open-source de blueprint estilo Pluribus | Blueprint offline + lookup en ms |

La arquitectura define una interfaz abstracta `ExternalSolverBackend` (`src/poketext/engine/backends.py`) para conectar cualquiera de estos motores sin tocar el protocolo de red ni el harness experimental.

---

## 4. Protocolo experimental: cómo medir el alcance real frente a humanos experimentados

Probar una IA en 2.000 manos contra un humano y mirar el resultado neto en bb/100 **no prueba nada**: con un desvío estándar típico de NLHE de ~90–100 bb/100, el error estándar en 2.000 manos es $\approx 21\text{ bb/100}$ (IC95% de $\pm 42\text{ bb/100}$). Cualquier diferencia menor a 40 bb/100 se pierde en el ruido.

Para obtener conclusiones científicamente defendibles en muestras manejables, el experimento debe combinar **tres mecanismos de reducción de varianza**:

### 4.1 Tabla de potencia estadística (manos necesarias para confirmar un edge con IC95% > 0)

| Método de evaluación | Desvío estándar efectivo típico (bb/100) | Manos para confirmar +10 bb/100 | Manos para confirmar +5 bb/100 | Manos para confirmar +3 bb/100 |
|---|---|---|---|---|
| **Resultado bruto (bb/100)** | ~95 | ~34.700 | ~138.700 | ~385.200 |
| **Partidas duplicadas (*Duplicate Match*)** | ~55–65 | ~11.600–16.200 | ~46.500–65.000 | ~129.000–180.000 |
| **AIVAT (Burch et al., AAAI 2018)** | ~20–35 | ~1.500–4.700 | ~6.100–18.800 | ~17.000–52.300 |

*Nota: los desvíos de Duplicate y AIVAT dependen de la calidad de la función de valor $V(s)$ del agente; cuanto mejor es la estimación de valor del solver, mayor es la reducción de varianza (sin introducir sesgo).*

### 4.2 Diseño experimental recomendado en la plataforma privada

1. **Formato inicial (HU 100 bb, sin rake o con rake explícito configurable):**
   - Comenzar en **Heads-Up (2 jugadores)** con **partidas duplicadas**: dos mesas simultáneas donde las cartas privadas y el board de la mesa A se espejan en la mesa B con los asientos invertidos (Humano recibe la mano del Bot y viceversa).
   - Esto elimina casi por completo la varianza de distribución de cartas y permite probar la capa exacta (Preflop GTO + Solver Postflop DCFR) donde la tecnología ya es matemáticamente verificable.
2. **Evaluación en dos modos (experimento comparativo):**
   - **Modo A — Ejecución directa IA vs. Humano:** el motor responde directamente a la API de la plataforma. Mide el techo real del motor.
   - **Modo B — Humano asistido por RTA vs. Humano experimentado:** un operador recibe la salida estructurada (estrategia mixta + EV) y ejecuta las decisiones. Comparar Modo A vs. Modo B cuantifica la **pérdida de EV por ejecución humana** (simplificación de frecuencias, presión de tiempo, errores de traducción).
3. **Expansión a 6-max (Fase 3):**
   - Configuración **5 copias IA + 1 Humano experimentado** (como en la segunda fase de Pluribus) y **1 IA + 5 Humanos experimentados**.
   - Registro separado de EV en **botes postflop HU** vs. **botes postflop multiway (3+)** para aislar dónde gana y dónde pierde el motor.
4. **Métricas obligatorias por experimento:**
   - `raw_bb_per_100` y su intervalo de confianza al 95%
   - `all_in_ev_bb_per_100` (ajuste de equity en all-ins)
   - `duplicate_paired_bb_per_100` (t-test pareado sobre pares de manos espejadas)
   - `aivat_bb_per_100` (estimador insesgado con función de valor en cada nodo de decisión)
   - `latency_ms` (p50, p95, p99) y tasa de timeout
   - `exploitability_pct_pot` en spots resueltos por DCFR
   - Desglose de EV por calle (Preflop / Flop / Turn / River) y por capa del router

---

## 5. Presupuesto de cómputo y hardware

| Fase | Qué corre | Hardware necesario | Costo estimado |
|---|---|---|---|
| **Fase 0–1 (v0.1 actual)** | API JSON/ACPC + Preflop Lookup + River DCFR en NumPy + Duplicate/AIVAT Harness | PC local actual (Ryzen 7 8c/16t, Python 3.12) | **USD 0** |
| **Fase 2 (Solver Postflop HU real)** | `postflop-solver` (Rust CPU) o `GTOpen` (CUDA GPU) + caché de 1.755 flops isomórficos | PC local (CPU 8–16 hilos) o GPU dedicada (RTX 4070/4090) / servidor cloud (~16–32 vCPU o 1× L4/RTX) | **USD 0 local** o **USD 80–250/mes** en nube |
| **Fase 3 (Blueprint 6-max MCCFR)** | Entrenamiento offline estilo Pluribus (abstracción EMD + DCFR/MCCFR) + servidor de inferencia | Instancia cloud spot de 64–128 vCPU y 256–512 GB RAM por 5–10 días | **USD 150–450** por corrida de entrenamiento |
| **Fase 4 (Análisis post-sesión con LLM)** | Explicación de manos críticas donde los humanos vencieron al solver | API LLM sobre 200–500 manos seleccionadas por experimento | **USD 20–80/experimento** |

---

## 6. Plan de implementación por etapas

| Etapa | Entregable concreto | Criterio de validación (Go / No-Go) | Estado |
|---|---|---|---|
| **Etapa 1 (v0.1 — Implementada hoy)** | Paquete `src/poketext`: protocolo JSON + ACPC, evaluador rápido, tracker de rangos + traducción pseudo-armónica, tablas preflop, **solver DCFR real de River**, router híbrido, arena Duplicate Match, estimador AIVAT, servidor HTTP y tests | Todos los tests pasan; solver DCFR converge a `exploitability < 0.5%` del bote en spots canónicos de River; AIVAT reduce la varianza sin sesgo frente a bb/100 bruto | **Construido en este repositorio** |
| **Etapa 2 (Integración Solver Postflop HU)** | Compilar e integrar `postflop-solver` (Rust) o `TexasSolver`/`GTOpen` tras la interfaz `ExternalSolverBackend`; precomputar librería de 1.755 flops isomórficos; conectar adaptador real de la plataforma privada | Latencia p95 < 5 s en Flop/Turn/River; el motor vence consistentemente (> +15 bb/100) a baselines TAG/LAG y empata/supera a bots open-source (Slumbot/OpenSpiel) | Siguiente paso |
| **Etapa 3 (Piloto HU vs. Humanos Experimentados)** | 10.000–20.000 manos duplicadas HU (100 bb) contra un panel de regulares experimentados con evaluación AIVAT + medición de Modo A (API) vs. Modo B (asesor humano) | Intervalo de confianza AIVAT suficientemente estrecho (±5 bb/100) para concluir si el motor supera a regulares en HU y cuánto EV se pierde en ejecución humana | Pendiente plataforma |
| **Etapa 4 (Extensión 6-max y Explotación A/B)** | Entrenamiento de blueprint MCCFR 6-max multiway + experimento controlado GTO puro vs. Explotación acotada (RNR / node-locking) | Medir brecha exacta de rendimiento entre botes HU y botes 3-way+ frente a humanos experimentados | Futuro |

---

## 7. Límites honestos de la versión v0.1 entregada hoy

Para mantener el criterio de **no confundir un prototipo con un sistema probado**:
- **Lo que v0.1 ya hace con rigor matemático real:**
  - Evaluación exacta de manos de 5 y 7 cartas y cálculo de equity.
  - Traducción de acciones off-tree mediante fórmula pseudo-armónica exacta.
  - **Solver DCFR verdadero en River** (rango contra rango sobre combos reales, cálculo exacto de matriz de showdown y convergencia medida con *exploitability* real).
  - Arena de **partidas duplicadas** y cálculo de **AIVAT** + intervalos de confianza pareados.
  - Servidor HTTP JSON + parser ACPC listo para integrarse con la plataforma privada.
- **Lo que v0.1 todavía NO resuelve a nivel superhumano:**
  - Las calles de **Flop y Turn** y los botes **multiway (3+)** usan hoy una capa `baseline_fallback` (equity + textura + pot odds) claramente etiquetada en la respuesta API hasta conectar el backend compilado de Fase 2 (`postflop-solver` / `GTOpen` / `TexasSolver`) y el blueprint de Fase 3.
  - Las tablas preflop incluidas son rangos base estructurados en código/JSON, pensados para reemplazarse por soluciones exactas exportadas de solver preflop según el rake y profundidad de stack de tu plataforma privada.
