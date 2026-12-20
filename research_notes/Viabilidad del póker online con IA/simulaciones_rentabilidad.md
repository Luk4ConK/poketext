# Simulaciones de rentabilidad - NLHE 6-max cash online (objetivo USD 1.300 netos/mes)

> **AVISO: todos los resultados son HIPOTETICOS.** Salen de un modelo con supuestos explicitos (no de datos propios ni de resultados demostrados). Los winrates, el rake pagado y el rakeback son supuestos informados por datos de comunidad que se afinaran. Reproducible: `simulations/poker_income_sim.py` (semilla fija 20261219). Salidas numericas: CSV/JSON en `simulations/`; graficos en `simulations/plots/`.

## 0. Supuestos y tipo de fuente

| Parametro | Valor | Tipo de fuente |
|---|---|---|
| Resultado por bloque de 100 manos | Normal(media = winrate efectivo, sd) | Supuesto de modelado (aproximacion habitual en literatura; ignora curtosis y colas pesadas) |
| Desviacion estandar | regular 6-max 95 bb/100 (rango 85-105); fast-fold 105 | Literatura/comunidad (rangos tipicos); valor puntual = supuesto |
| Bloques independientes | Sin autocorrelacion, sin tilt, sin cambios de nivel | Supuesto |
| Winrates (neto de rake, antes de RB) | NL2-5: 2/5/8; NL10: 1.5/4/7; NL25: 1/3/5; NL50: 0.5/2.5/4; NL100: 0/2/3.5; NL200: -0.5/1.5/3 (pes/base/opt) + break-even 0 | Supuesto informado por datos de comunidad, a refinar |
| Rake pagado (bb/100) | NL2-NL10 12.5; NL25 9; NL50 7; NL100 5.5; NL200 4.5 | Supuesto (puntos medios de los rangos indicados; sitios con rake pesado) |
| Rakeback | 0%, 15%, 30% del rake pagado; winrate efectivo = winrate + RB x rake pagado | Supuesto (depende del sitio/programa; no verificado) |
| Volumen | regular 75 manos/h/mesa; fast-fold 220 manos/h/mesa-equivalente; 2/4/6 mesas (fast-fold 1/2/3); 80/120/160 h/mes; 22 dias | Supuesto (rangos habituales) |
| Costos fijos | USD 100/mes base (rango 50-250) | Supuesto |
| Impuestos | 0% / 15% / 35% sobre el beneficio mensual positivo (sin compensar perdidas entre meses) | Supuesto simplificado; NO es asesoramiento fiscal |
| Objetivo | USD 1.300 netos/mes (despues de costos, e impuestos si aplica) = USD 15.600/ano | Dado |
| Bloque de simulacion / semilla | 100 manos; numpy default_rng(20261219) | Tecnico |
| Riesgo de ruina | RoR = exp(-2 * wr * B / sd^2), wr y sd por 100 manos, B en bb (1 buy-in = 100bb); sin costos ni retiros | Literatura (formula estandar de movimiento browniano con deriva) |
| Horas necesarias para identificar winrate | manos = (1,96 * sd / wr)^2 * 100 | Literatura (IC normal) |
| Move-down | baja un limite si < 25 buy-ins del limite actual; sube si >= 75; ruina = bankroll < USD 2; retiro opcional del excedente sobre 30 BI | Supuesto (regla de ejemplo) |
| Winrate al cambiar de limite | se usan los winrates del escenario para cada limite (en bb/100) | Supuesto |
| No modelado | bonos/promos, variacion de rake por sitio, comisiones de retiro/FX, mejora o deterioro de habilidad, game selection, dias sin jugar, riesgo de plataforma/cuenta | Limitacion |


## 1. Manos mensuales requeridas para USD 1.300 netos ESPERADOS

Formula: manos = (1.300/(1-impuesto) + costos) / (winrate efectivo x bb) x 100. Costos USD 100, impuesto 0%, formato regular (75 manos/h/mesa). Horas/dia = manos / (mesas x 75) / 22. **X** = inviable (> 10 h/dia). `inf.` = sin esperanza positiva. wr ef. = winrate + RB x rake pagado (bb/100).

| Limite | Escenario | wr | RB | wr ef. | Manos/mes | h/dia 2 mesas | h/dia 4 | h/dia 6 |
|---|---|---|---|---|---|---|---|---|
| NL2 | Pesimista | 2.0 | 0% | 2.0 | 3,500,000 | 1060.6 X | 530.3 X | 353.5 X |
| NL2 | Pesimista | 2.0 | 15% | 3.875 | 1,806,452 | 547.4 X | 273.7 X | 182.5 X |
| NL2 | Pesimista | 2.0 | 30% | 5.75 | 1,217,391 | 368.9 X | 184.4 X | 123.0 X |
| NL2 | Base | 5.0 | 0% | 5.0 | 1,400,000 | 424.2 X | 212.1 X | 141.4 X |
| NL2 | Base | 5.0 | 15% | 6.875 | 1,018,182 | 308.5 X | 154.3 X | 102.8 X |
| NL2 | Base | 5.0 | 30% | 8.75 | 800,000 | 242.4 X | 121.2 X | 80.8 X |
| NL2 | Optimista | 8.0 | 0% | 8.0 | 875,000 | 265.1 X | 132.6 X | 88.4 X |
| NL2 | Optimista | 8.0 | 15% | 9.875 | 708,861 | 214.8 X | 107.4 X | 71.6 X |
| NL2 | Optimista | 8.0 | 30% | 11.75 | 595,745 | 180.5 X | 90.3 X | 60.2 X |
| NL2 | Break-even | 0.0 | 0% | 0.0 | inf. | inf. | inf. | inf. |
| NL2 | Break-even | 0.0 | 15% | 1.875 | 3,733,333 | 1131.3 X | 565.7 X | 377.1 X |
| NL2 | Break-even | 0.0 | 30% | 3.75 | 1,866,667 | 565.7 X | 282.8 X | 188.6 X |
| NL5 | Pesimista | 2.0 | 0% | 2.0 | 1,400,000 | 424.2 X | 212.1 X | 141.4 X |
| NL5 | Pesimista | 2.0 | 15% | 3.875 | 722,581 | 219.0 X | 109.5 X | 73.0 X |
| NL5 | Pesimista | 2.0 | 30% | 5.75 | 486,957 | 147.6 X | 73.8 X | 49.2 X |
| NL5 | Base | 5.0 | 0% | 5.0 | 560,000 | 169.7 X | 84.8 X | 56.6 X |
| NL5 | Base | 5.0 | 15% | 6.875 | 407,273 | 123.4 X | 61.7 X | 41.1 X |
| NL5 | Base | 5.0 | 30% | 8.75 | 320,000 | 97.0 X | 48.5 X | 32.3 X |
| NL5 | Optimista | 8.0 | 0% | 8.0 | 350,000 | 106.1 X | 53.0 X | 35.4 X |
| NL5 | Optimista | 8.0 | 15% | 9.875 | 283,544 | 85.9 X | 43.0 X | 28.6 X |
| NL5 | Optimista | 8.0 | 30% | 11.75 | 238,298 | 72.2 X | 36.1 X | 24.1 X |
| NL5 | Break-even | 0.0 | 0% | 0.0 | inf. | inf. | inf. | inf. |
| NL5 | Break-even | 0.0 | 15% | 1.875 | 1,493,333 | 452.5 X | 226.3 X | 150.8 X |
| NL5 | Break-even | 0.0 | 30% | 3.75 | 746,667 | 226.3 X | 113.1 X | 75.4 X |
| NL10 | Pesimista | 1.5 | 0% | 1.5 | 933,333 | 282.8 X | 141.4 X | 94.3 X |
| NL10 | Pesimista | 1.5 | 15% | 3.375 | 414,815 | 125.7 X | 62.9 X | 41.9 X |
| NL10 | Pesimista | 1.5 | 30% | 5.25 | 266,667 | 80.8 X | 40.4 X | 26.9 X |
| NL10 | Base | 4.0 | 0% | 4.0 | 350,000 | 106.1 X | 53.0 X | 35.4 X |
| NL10 | Base | 4.0 | 15% | 5.875 | 238,298 | 72.2 X | 36.1 X | 24.1 X |
| NL10 | Base | 4.0 | 30% | 7.75 | 180,645 | 54.7 X | 27.4 X | 18.2 X |
| NL10 | Optimista | 7.0 | 0% | 7.0 | 200,000 | 60.6 X | 30.3 X | 20.2 X |
| NL10 | Optimista | 7.0 | 15% | 8.875 | 157,746 | 47.8 X | 23.9 X | 15.9 X |
| NL10 | Optimista | 7.0 | 30% | 10.75 | 130,233 | 39.5 X | 19.7 X | 13.2 X |
| NL10 | Break-even | 0.0 | 0% | 0.0 | inf. | inf. | inf. | inf. |
| NL10 | Break-even | 0.0 | 15% | 1.875 | 746,667 | 226.3 X | 113.1 X | 75.4 X |
| NL10 | Break-even | 0.0 | 30% | 3.75 | 373,333 | 113.1 X | 56.6 X | 37.7 X |
| NL25 | Pesimista | 1.0 | 0% | 1.0 | 560,000 | 169.7 X | 84.8 X | 56.6 X |
| NL25 | Pesimista | 1.0 | 15% | 2.35 | 238,298 | 72.2 X | 36.1 X | 24.1 X |
| NL25 | Pesimista | 1.0 | 30% | 3.7 | 151,351 | 45.9 X | 22.9 X | 15.3 X |
| NL25 | Base | 3.0 | 0% | 3.0 | 186,667 | 56.6 X | 28.3 X | 18.9 X |
| NL25 | Base | 3.0 | 15% | 4.35 | 128,736 | 39.0 X | 19.5 X | 13.0 X |
| NL25 | Base | 3.0 | 30% | 5.7 | 98,246 | 29.8 X | 14.9 X | 9.9 |
| NL25 | Optimista | 5.0 | 0% | 5.0 | 112,000 | 33.9 X | 17.0 X | 11.3 X |
| NL25 | Optimista | 5.0 | 15% | 6.35 | 88,189 | 26.7 X | 13.4 X | 8.9 |
| NL25 | Optimista | 5.0 | 30% | 7.7 | 72,727 | 22.0 X | 11.0 X | 7.3 |
| NL25 | Break-even | 0.0 | 0% | 0.0 | inf. | inf. | inf. | inf. |
| NL25 | Break-even | 0.0 | 15% | 1.35 | 414,815 | 125.7 X | 62.9 X | 41.9 X |
| NL25 | Break-even | 0.0 | 30% | 2.7 | 207,407 | 62.9 X | 31.4 X | 20.9 X |
| NL50 | Pesimista | 0.5 | 0% | 0.5 | 560,000 | 169.7 X | 84.8 X | 56.6 X |
| NL50 | Pesimista | 0.5 | 15% | 1.55 | 180,645 | 54.7 X | 27.4 X | 18.2 X |
| NL50 | Pesimista | 0.5 | 30% | 2.6 | 107,692 | 32.6 X | 16.3 X | 10.9 X |
| NL50 | Base | 2.5 | 0% | 2.5 | 112,000 | 33.9 X | 17.0 X | 11.3 X |
| NL50 | Base | 2.5 | 15% | 3.55 | 78,873 | 23.9 X | 11.9 X | 8.0 |
| NL50 | Base | 2.5 | 30% | 4.6 | 60,870 | 18.4 X | 9.2 | 6.2 |
| NL50 | Optimista | 4.0 | 0% | 4.0 | 70,000 | 21.2 X | 10.6 X | 7.1 |
| NL50 | Optimista | 4.0 | 15% | 5.05 | 55,446 | 16.8 X | 8.4 | 5.6 |
| NL50 | Optimista | 4.0 | 30% | 6.1 | 45,902 | 13.9 X | 7.0 | 4.6 |
| NL50 | Break-even | 0.0 | 0% | 0.0 | inf. | inf. | inf. | inf. |
| NL50 | Break-even | 0.0 | 15% | 1.05 | 266,667 | 80.8 X | 40.4 X | 26.9 X |
| NL50 | Break-even | 0.0 | 30% | 2.1 | 133,333 | 40.4 X | 20.2 X | 13.5 X |
| NL100 | Pesimista | 0.0 | 0% | 0.0 | inf. | inf. | inf. | inf. |
| NL100 | Pesimista | 0.0 | 15% | 0.825 | 169,697 | 51.4 X | 25.7 X | 17.1 X |
| NL100 | Pesimista | 0.0 | 30% | 1.65 | 84,848 | 25.7 X | 12.9 X | 8.6 |
| NL100 | Base | 2.0 | 0% | 2.0 | 70,000 | 21.2 X | 10.6 X | 7.1 |
| NL100 | Base | 2.0 | 15% | 2.825 | 49,558 | 15.0 X | 7.5 | 5.0 |
| NL100 | Base | 2.0 | 30% | 3.65 | 38,356 | 11.6 X | 5.8 | 3.9 |
| NL100 | Optimista | 3.5 | 0% | 3.5 | 40,000 | 12.1 X | 6.1 | 4.0 |
| NL100 | Optimista | 3.5 | 15% | 4.325 | 32,370 | 9.8 | 4.9 | 3.3 |
| NL100 | Optimista | 3.5 | 30% | 5.15 | 27,184 | 8.2 | 4.1 | 2.8 |
| NL100 | Break-even | 0.0 | 0% | 0.0 | inf. | inf. | inf. | inf. |
| NL100 | Break-even | 0.0 | 15% | 0.825 | 169,697 | 51.4 X | 25.7 X | 17.1 X |
| NL100 | Break-even | 0.0 | 30% | 1.65 | 84,848 | 25.7 X | 12.9 X | 8.6 |
| NL200 | Pesimista | -0.5 | 0% | -0.5 | inf. | inf. | inf. | inf. |
| NL200 | Pesimista | -0.5 | 15% | 0.175 | 400,000 | 121.2 X | 60.6 X | 40.4 X |
| NL200 | Pesimista | -0.5 | 30% | 0.85 | 82,353 | 25.0 X | 12.5 X | 8.3 |
| NL200 | Base | 1.5 | 0% | 1.5 | 46,667 | 14.1 X | 7.1 | 4.7 |
| NL200 | Base | 1.5 | 15% | 2.175 | 32,184 | 9.8 | 4.9 | 3.2 |
| NL200 | Base | 1.5 | 30% | 2.85 | 24,561 | 7.4 | 3.7 | 2.5 |
| NL200 | Optimista | 3.0 | 0% | 3.0 | 23,333 | 7.1 | 3.5 | 2.4 |
| NL200 | Optimista | 3.0 | 15% | 3.675 | 19,048 | 5.8 | 2.9 | 1.9 |
| NL200 | Optimista | 3.0 | 30% | 4.35 | 16,092 | 4.9 | 2.4 | 1.6 |
| NL200 | Break-even | 0.0 | 0% | 0.0 | inf. | inf. | inf. | inf. |
| NL200 | Break-even | 0.0 | 15% | 0.675 | 103,704 | 31.4 X | 15.7 X | 10.5 X |
| NL200 | Break-even | 0.0 | 30% | 1.35 | 51,852 | 15.7 X | 7.9 | 5.2 |


Sensibilidad a costos e impuestos (escenario **base**, RB 30%, manos/mes requeridas):

| Limite | c50/t0% | c50/t15% | c50/t35% | c100/t0% | c100/t15% | c100/t35% | c250/t0% | c250/t15% | c250/t35% |
|---|---|---|---|---|---|---|---|---|---|
| NL2 | 771,429 | 902,521 | 1,171,429 | 800,000 | 931,092 | 1,200,000 | 885,714 | 1,016,807 | 1,285,714 |
| NL5 | 308,571 | 361,008 | 468,571 | 320,000 | 372,437 | 480,000 | 354,286 | 406,723 | 514,286 |
| NL10 | 174,194 | 203,795 | 264,516 | 180,645 | 210,247 | 270,968 | 200,000 | 229,602 | 290,323 |
| NL25 | 94,737 | 110,836 | 143,860 | 98,246 | 114,345 | 147,368 | 108,772 | 124,871 | 157,895 |
| NL50 | 58,696 | 68,670 | 89,130 | 60,870 | 70,844 | 91,304 | 67,391 | 77,366 | 97,826 |
| NL100 | 36,986 | 43,272 | 56,164 | 38,356 | 44,641 | 57,534 | 42,466 | 48,751 | 61,644 |
| NL200 | 23,684 | 27,709 | 35,965 | 24,561 | 28,586 | 36,842 | 27,193 | 31,218 | 39,474 |


Fast-fold (sd 105, 220 manos/h por mesa-equivalente): ver `required_hands.csv` (columnas `hday_1t`, `hday_2t`, `hday_3t` con format=fastfold). Las manos requeridas no cambian con el formato; cambia el tiempo y la varianza.


## 2. Distribucion del ingreso mensual (neto, tras costos USD 100; impuesto 0%)

Media/sd/percentiles de 400.000 meses simulados. P(>=1.300) y P(<0) = probabilidad de un mes dado. Volumen A = 4 mesas x 120 h (36.000 manos); B = 6 mesas x 160 h (72.000 manos).

| Limite | Esc. | RB | Vol. | Manos | Media | SD | P10 | P50 | P90 | P(>=1300) | P(<0) | P(>=1300) con imp. 15% |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| NL10 | Pesimista | 0% | A | 36,000 | -46 | 180 | -277 | -46 | 184 | 0% | 60% | 0% |
| NL10 | Pesimista | 0% | B | 72,000 | 7 | 254 | -319 | 7 | 334 | 0% | 49% | 0% |
| NL10 | Pesimista | 30% | A | 36,000 | 89 | 180 | -142 | 89 | 319 | 0% | 31% | 0% |
| NL10 | Pesimista | 30% | B | 72,000 | 277 | 254 | -49 | 277 | 604 | 0% | 14% | 0% |
| NL10 | Base | 0% | A | 36,000 | 44 | 180 | -187 | 44 | 274 | 0% | 40% | 0% |
| NL10 | Base | 0% | B | 72,000 | 187 | 254 | -139 | 187 | 514 | 0% | 23% | 0% |
| NL10 | Base | 30% | A | 36,000 | 179 | 180 | -52 | 179 | 409 | 0% | 16% | 0% |
| NL10 | Base | 30% | B | 72,000 | 457 | 254 | 131 | 457 | 784 | 0% | 4% | 0% |
| NL10 | Optimista | 0% | A | 36,000 | 152 | 180 | -79 | 152 | 382 | 0% | 20% | 0% |
| NL10 | Optimista | 0% | B | 72,000 | 403 | 254 | 77 | 403 | 730 | 0% | 6% | 0% |
| NL10 | Optimista | 30% | A | 36,000 | 287 | 180 | 56 | 287 | 517 | 0% | 6% | 0% |
| NL10 | Optimista | 30% | B | 72,000 | 673 | 254 | 347 | 673 | 1,000 | 1% | 0% | 0% |
| NL25 | Pesimista | 0% | A | 36,000 | -11 | 450 | -587 | -11 | 566 | 0% | 51% | 0% |
| NL25 | Pesimista | 0% | B | 72,000 | 79 | 636 | -736 | 78 | 894 | 3% | 45% | 1% |
| NL25 | Pesimista | 30% | A | 36,000 | 232 | 450 | -344 | 232 | 809 | 1% | 30% | 0% |
| NL25 | Pesimista | 30% | B | 72,000 | 565 | 636 | -250 | 564 | 1,380 | 12% | 19% | 6% |
| NL25 | Base | 0% | A | 36,000 | 169 | 450 | -407 | 169 | 746 | 1% | 35% | 0% |
| NL25 | Base | 0% | B | 72,000 | 439 | 636 | -376 | 438 | 1,254 | 9% | 25% | 4% |
| NL25 | Base | 30% | A | 36,000 | 412 | 450 | -164 | 412 | 989 | 2% | 18% | 1% |
| NL25 | Base | 30% | B | 72,000 | 925 | 636 | 110 | 924 | 1,740 | 28% | 7% | 17% |
| NL25 | Optimista | 0% | A | 36,000 | 349 | 450 | -227 | 349 | 926 | 2% | 22% | 0% |
| NL25 | Optimista | 0% | B | 72,000 | 799 | 636 | -16 | 798 | 1,614 | 21% | 10% | 13% |
| NL25 | Optimista | 30% | A | 36,000 | 592 | 450 | 16 | 592 | 1,169 | 6% | 9% | 2% |
| NL25 | Optimista | 30% | B | 72,000 | 1,285 | 636 | 470 | 1,284 | 2,100 | 49% | 2% | 35% |
| NL50 | Pesimista | 0% | A | 36,000 | -12 | 900 | -1,165 | -12 | 1,142 | 7% | 51% | 4% |
| NL50 | Pesimista | 0% | B | 72,000 | 77 | 1,272 | -1,553 | 77 | 1,709 | 17% | 48% | 13% |
| NL50 | Pesimista | 30% | A | 36,000 | 366 | 900 | -787 | 366 | 1,520 | 15% | 34% | 10% |
| NL50 | Pesimista | 30% | B | 72,000 | 833 | 1,272 | -797 | 833 | 2,465 | 36% | 26% | 29% |
| NL50 | Base | 0% | A | 36,000 | 348 | 900 | -805 | 348 | 1,502 | 14% | 35% | 9% |
| NL50 | Base | 0% | B | 72,000 | 797 | 1,272 | -833 | 797 | 2,429 | 35% | 27% | 28% |
| NL50 | Base | 30% | A | 36,000 | 726 | 900 | -427 | 726 | 1,880 | 26% | 21% | 19% |
| NL50 | Base | 30% | B | 72,000 | 1,553 | 1,272 | -77 | 1,553 | 3,185 | 58% | 11% | 51% |
| NL50 | Optimista | 0% | A | 36,000 | 618 | 900 | -535 | 618 | 1,772 | 22% | 25% | 16% |
| NL50 | Optimista | 0% | B | 72,000 | 1,337 | 1,272 | -293 | 1,337 | 2,969 | 51% | 15% | 44% |
| NL50 | Optimista | 30% | A | 36,000 | 996 | 900 | -157 | 996 | 2,150 | 37% | 13% | 28% |
| NL50 | Optimista | 30% | B | 72,000 | 2,093 | 1,272 | 463 | 2,093 | 3,725 | 73% | 5% | 67% |
| NL100 | Pesimista | 0% | A | 36,000 | -104 | 1,799 | -2,409 | -104 | 2,203 | 22% | 52% | 18% |
| NL100 | Pesimista | 0% | B | 72,000 | -105 | 2,544 | -3,366 | -106 | 3,157 | 29% | 52% | 26% |
| NL100 | Pesimista | 30% | A | 36,000 | 490 | 1,799 | -1,815 | 490 | 2,797 | 33% | 39% | 28% |
| NL100 | Pesimista | 30% | B | 72,000 | 1,083 | 2,544 | -2,178 | 1,082 | 4,345 | 47% | 34% | 43% |
| NL100 | Base | 0% | A | 36,000 | 616 | 1,799 | -1,689 | 616 | 2,923 | 35% | 37% | 31% |
| NL100 | Base | 0% | B | 72,000 | 1,335 | 2,544 | -1,926 | 1,334 | 4,597 | 51% | 30% | 47% |
| NL100 | Base | 30% | A | 36,000 | 1,210 | 1,799 | -1,095 | 1,210 | 3,517 | 48% | 25% | 43% |
| NL100 | Base | 30% | B | 72,000 | 2,523 | 2,544 | -738 | 2,522 | 5,785 | 68% | 16% | 65% |
| NL100 | Optimista | 0% | A | 36,000 | 1,156 | 1,799 | -1,149 | 1,156 | 3,463 | 47% | 26% | 42% |
| NL100 | Optimista | 0% | B | 72,000 | 2,415 | 2,544 | -846 | 2,414 | 5,677 | 67% | 17% | 64% |
| NL100 | Optimista | 30% | A | 36,000 | 1,750 | 1,799 | -555 | 1,750 | 4,057 | 60% | 17% | 55% |
| NL100 | Optimista | 30% | B | 72,000 | 3,603 | 2,544 | 342 | 3,602 | 6,865 | 82% | 8% | 79% |


## 3. Simulacion de 12 meses (10,000 trayectorias por caso)

Meta anual = USD 15.600. Drawdown en buy-ins (100 bb) sobre la serie de resultados en bb (con RB). Racha sin maximos = mayor tramo (manos) sin superar el maximo previo del bankroll. Peor mes = minimo de los 12 meses netos de costos.

| Limite | Esc. | RB | Vol. | Anual medio | P10 | P90 | P(anual>=15.6k) | P(anual<0) | Peor mes P50 | Peor mes P10 | P(>=1 mes<0) | DD max BI (P50/P90) | Racha s/ maximo manos (P50/P90) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| NL10 | Pesimista | 30% | 4x120h | 1,065 | 251 | 1,867 | 0% | 5% | -198 | -340 | 99% | 31 / 46 | 65k / 125k |
| NL10 | Pesimista | 30% | 6x160h | 3,314 | 2,185 | 4,450 | 0% | 0% | -128 | -324 | 83% | 37 / 52 | 88k / 157k |
| NL10 | Base | 0% | 4x120h | 530 | -269 | 1,330 | 0% | 20% | -242 | -385 | 100% | 36 / 54 | 84k / 170k |
| NL10 | Base | 0% | 6x160h | 2,257 | 1,113 | 3,382 | 0% | 0% | -216 | -423 | 96% | 43 / 63 | 120k / 225k |
| NL10 | Base | 30% | 4x120h | 2,160 | 1,363 | 2,961 | 0% | 0% | -106 | -250 | 87% | 25 / 35 | 41k / 73k |
| NL10 | Base | 30% | 6x160h | 5,492 | 4,383 | 6,590 | 0% | 0% | 53 | -151 | 36% | 29 / 39 | 54k / 90k |
| NL10 | Optimista | 30% | 4x120h | 3,445 | 2,647 | 4,247 | 0% | 0% | 2 | -140 | 49% | 20 / 28 | 27k / 46k |
| NL10 | Optimista | 30% | 6x160h | 8,064 | 6,921 | 9,196 | 0% | 0% | 271 | 65 | 5% | 23 / 31 | 34k / 54k |
| NL25 | Pesimista | 30% | 4x120h | 2,817 | 774 | 4,854 | 0% | 4% | -473 | -832 | 99% | 37 / 56 | 91k / 184k |
| NL25 | Pesimista | 30% | 6x160h | 6,823 | 3,961 | 9,600 | 0% | 0% | -441 | -930 | 92% | 44 / 65 | 129k / 246k |
| NL25 | Base | 0% | 4x120h | 2,035 | 35 | 4,013 | 0% | 10% | -551 | -906 | 99% | 41 / 64 | 109k / 223k |
| NL25 | Base | 0% | 6x160h | 5,295 | 2,473 | 8,061 | 0% | 1% | -566 | -1,067 | 96% | 49 / 74 | 159k / 317k |
| NL25 | Base | 30% | 4x120h | 4,958 | 2,992 | 6,934 | 0% | 0% | -300 | -665 | 91% | 30 / 44 | 59k / 112k |
| NL25 | Base | 30% | 6x160h | 11,095 | 8,261 | 13,901 | 2% | 0% | -83 | -586 | 59% | 35 / 49 | 79k / 140k |
| NL25 | Optimista | 30% | 4x120h | 7,130 | 5,122 | 9,132 | 0% | 0% | -123 | -485 | 70% | 25 / 36 | 42k / 73k |
| NL25 | Optimista | 30% | 6x160h | 15,392 | 12,575 | 18,266 | 46% | 0% | 274 | -231 | 23% | 29 / 40 | 54k / 91k |
| NL50 | Pesimista | 30% | 4x120h | 4,395 | 450 | 8,388 | 0% | 8% | -1,061 | -1,772 | 99% | 43 / 69 | 122k / 253k |
| NL50 | Pesimista | 30% | 6x160h | 9,889 | 4,183 | 15,534 | 10% | 1% | -1,210 | -2,210 | 97% | 53 / 81 | 187k / 376k |
| NL50 | Base | 0% | 4x120h | 4,241 | 260 | 8,229 | 0% | 9% | -1,078 | -1,779 | 100% | 43 / 69 | 123k / 259k |
| NL50 | Base | 0% | 6x160h | 9,618 | 3,989 | 15,371 | 9% | 2% | -1,228 | -2,232 | 98% | 54 / 83 | 190k / 388k |
| NL50 | Base | 30% | 4x120h | 8,740 | 4,706 | 12,712 | 1% | 0% | -709 | -1,388 | 94% | 33 / 50 | 74k / 144k |
| NL50 | Base | 30% | 6x160h | 18,718 | 13,128 | 24,362 | 76% | 0% | -473 | -1,453 | 76% | 40 / 57 | 103k / 186k |
| NL50 | Optimista | 30% | 4x120h | 12,003 | 8,014 | 15,985 | 12% | 0% | -427 | -1,149 | 82% | 29 / 41 | 54k / 101k |
| NL50 | Optimista | 30% | 6x160h | 25,106 | 19,371 | 30,888 | 98% | 0% | 64 | -919 | 47% | 33 / 47 | 73k / 127k |
| NL100 | Pesimista | 30% | 4x120h | 5,868 | -2,084 | 13,818 | 6% | 17% | -2,374 | -3,773 | 100% | 50 / 82 | 160k / 328k |
| NL100 | Pesimista | 30% | 6x160h | 12,963 | 1,646 | 24,039 | 38% | 7% | -2,983 | -4,981 | 99% | 64 / 102 | 260k / 552k |
| NL100 | Base | 0% | 4x120h | 7,424 | -645 | 15,394 | 9% | 12% | -2,237 | -3,671 | 100% | 47 / 77 | 144k / 303k |
| NL100 | Base | 0% | 6x160h | 16,012 | 4,728 | 27,264 | 52% | 3% | -2,744 | -4,689 | 99% | 59 / 93 | 228k / 474k |
| NL100 | Base | 30% | 4x120h | 14,631 | 6,636 | 22,646 | 44% | 1% | -1,647 | -3,084 | 97% | 37 / 57 | 91k / 183k |
| NL100 | Base | 30% | 6x160h | 30,450 | 19,198 | 41,853 | 95% | 0% | -1,518 | -3,541 | 88% | 45 / 66 | 131k / 253k |
| NL100 | Optimista | 30% | 4x120h | 21,004 | 12,905 | 29,118 | 81% | 0% | -1,097 | -2,525 | 89% | 31 / 46 | 66k / 126k |
| NL100 | Optimista | 30% | 6x160h | 43,327 | 32,216 | 54,621 | 100% | 0% | -434 | -2,471 | 62% | 37 / 53 | 89k / 161k |


Efecto de impuestos (NL50 base, RB 30%, 6x160h):

| Impuesto | Anual medio | P10 | P(anual>=15.6k) | P(>=1 mes<0) |
|---|---|---|---|---|
| 0% | 18,632 | 13,008 | 75% | 76% |
| 15% | 15,746 | 10,825 | 52% | 76% |
| 35% | 11,882 | 7,958 | 11% | 76% |


## 4. Bankroll y riesgo de ruina

### 4.1 Buy-ins recomendados (formula, sd = 95, infinito horizonte, sin retiros)

| Limite | Esc. | RB | wr ef. | BI RoR<5% | BI RoR<1% | USD RoR<5% | USD RoR<1% |
|---|---|---|---|---|---|---|---|
| NL2 | Pesimista | 0% | 2.0 | 67.6 | 103.9 | 135 | 208 |
| NL2 | Pesimista | 30% | 5.75 | 23.5 | 36.1 | 47 | 72 |
| NL2 | Base | 0% | 5.0 | 27.0 | 41.6 | 54 | 83 |
| NL2 | Base | 30% | 8.75 | 15.4 | 23.7 | 31 | 47 |
| NL2 | Optimista | 0% | 8.0 | 16.9 | 26.0 | 34 | 52 |
| NL2 | Optimista | 30% | 11.75 | 11.5 | 17.7 | 23 | 35 |
| NL5 | Pesimista | 0% | 2.0 | 67.6 | 103.9 | 338 | 520 |
| NL5 | Pesimista | 30% | 5.75 | 23.5 | 36.1 | 118 | 181 |
| NL5 | Base | 0% | 5.0 | 27.0 | 41.6 | 135 | 208 |
| NL5 | Base | 30% | 8.75 | 15.4 | 23.7 | 77 | 119 |
| NL5 | Optimista | 0% | 8.0 | 16.9 | 26.0 | 84 | 130 |
| NL5 | Optimista | 30% | 11.75 | 11.5 | 17.7 | 58 | 88 |
| NL10 | Pesimista | 0% | 1.5 | 90.1 | 138.5 | 901 | 1,385 |
| NL10 | Pesimista | 30% | 5.25 | 25.7 | 39.6 | 257 | 396 |
| NL10 | Base | 0% | 4.0 | 33.8 | 52.0 | 338 | 520 |
| NL10 | Base | 30% | 7.75 | 17.4 | 26.8 | 174 | 268 |
| NL10 | Optimista | 0% | 7.0 | 19.3 | 29.7 | 193 | 297 |
| NL10 | Optimista | 30% | 10.75 | 12.6 | 19.3 | 126 | 193 |
| NL25 | Pesimista | 0% | 1.0 | 135.2 | 207.8 | 3,380 | 5,195 |
| NL25 | Pesimista | 30% | 3.7 | 36.5 | 56.2 | 913 | 1,404 |
| NL25 | Base | 0% | 3.0 | 45.1 | 69.3 | 1,127 | 1,732 |
| NL25 | Base | 30% | 5.7 | 23.7 | 36.5 | 593 | 911 |
| NL25 | Optimista | 0% | 5.0 | 27.0 | 41.6 | 676 | 1,039 |
| NL25 | Optimista | 30% | 7.7 | 17.6 | 27.0 | 439 | 675 |
| NL50 | Pesimista | 0% | 0.5 | 270.4 | 415.6 | 13,518 | 20,781 |
| NL50 | Pesimista | 30% | 2.6 | 52.0 | 79.9 | 2,600 | 3,996 |
| NL50 | Base | 0% | 2.5 | 54.1 | 83.1 | 2,704 | 4,156 |
| NL50 | Base | 30% | 4.6 | 29.4 | 45.2 | 1,469 | 2,259 |
| NL50 | Optimista | 0% | 4.0 | 33.8 | 52.0 | 1,690 | 2,598 |
| NL50 | Optimista | 30% | 6.1 | 22.2 | 34.1 | 1,108 | 1,703 |
| NL100 | Pesimista | 0% | 0.0 | inf. | inf. | n/a | n/a |
| NL100 | Pesimista | 30% | 1.65 | 81.9 | 125.9 | 8,193 | 12,594 |
| NL100 | Base | 0% | 2.0 | 67.6 | 103.9 | 6,759 | 10,390 |
| NL100 | Base | 30% | 3.65 | 37.0 | 56.9 | 3,704 | 5,693 |
| NL100 | Optimista | 0% | 3.5 | 38.6 | 59.4 | 3,862 | 5,937 |
| NL100 | Optimista | 30% | 5.15 | 26.2 | 40.4 | 2,625 | 4,035 |
| NL200 | Pesimista | 0% | -0.5 | inf. | inf. | n/a | n/a |
| NL200 | Pesimista | 30% | 0.85 | 159.0 | 244.5 | 31,808 | 48,896 |
| NL200 | Base | 0% | 1.5 | 90.1 | 138.5 | 18,024 | 27,708 |
| NL200 | Base | 30% | 2.85 | 47.4 | 72.9 | 9,486 | 14,583 |
| NL200 | Optimista | 0% | 3.0 | 45.1 | 69.3 | 9,012 | 13,854 |
| NL200 | Optimista | 30% | 4.35 | 31.1 | 47.8 | 6,215 | 9,554 |


### 4.2 RoR por bankroll: formula vs simulacion (horizonte 1.000.000 manos, 5,000 trayectorias)

La simulacion (horizonte finito de 1M manos) coincide con la formula (horizonte infinito) salvo ruido Monte Carlo y diferencias menores en casos de bajo winrate.

| Limite | Esc. | RB | wr ef. | 20 BI (f/s %) | 30 BI (f/s %) | 50 BI (f/s %) | 75 BI (f/s %) | 100 BI (f/s %) |
|---|---|---|---|---|---|---|---|---|
| NL2 | Base | 0% | 5.0 | 10.9 / 10.1 | 3.6 / 3.2 | 0.4 / 0.3 | 0.0 / 0.1 | 0.0 / 0.0 |
| NL2 | Base | 30% | 8.75 | 2.1 / 1.9 | 0.3 / 0.5 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 0.0 |
| NL5 | Base | 0% | 5.0 | 10.9 / 10.0 | 3.6 / 3.7 | 0.4 / 0.3 | 0.0 / 0.0 | 0.0 / 0.0 |
| NL5 | Base | 30% | 8.75 | 2.1 / 1.8 | 0.3 / 0.2 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 0.0 |
| NL10 | Base | 0% | 4.0 | 17.0 / 16.5 | 7.0 / 6.9 | 1.2 / 1.0 | 0.1 / 0.1 | 0.0 / 0.0 |
| NL10 | Base | 30% | 7.75 | 3.2 / 2.8 | 0.6 / 0.5 | 0.0 / 0.0 | 0.0 / 0.0 | 0.0 / 0.0 |
| NL25 | Pesimista | 0% | 1.0 | 64.2 / 61.1 | 51.4 / 48.1 | 33.0 / 29.2 | 19.0 / 14.4 | 10.9 / 7.2 |
| NL25 | Pesimista | 30% | 3.7 | 19.4 / 18.5 | 8.5 / 8.3 | 1.7 / 1.7 | 0.2 / 0.3 | 0.0 / 0.0 |
| NL25 | Base | 0% | 3.0 | 26.5 / 25.0 | 13.6 / 12.3 | 3.6 / 3.1 | 0.7 / 1.0 | 0.1 / 0.2 |
| NL25 | Base | 30% | 5.7 | 8.0 / 7.6 | 2.3 / 2.1 | 0.2 / 0.1 | 0.0 / 0.0 | 0.0 / 0.0 |
| NL50 | Pesimista | 0% | 0.5 | 80.1 / 73.4 | 71.7 / 62.1 | 57.5 / 44.1 | 43.6 / 27.9 | 33.0 / 16.0 |
| NL50 | Pesimista | 30% | 2.6 | 31.6 / 31.5 | 17.8 / 17.4 | 5.6 / 5.4 | 1.3 / 1.3 | 0.3 / 0.4 |
| NL50 | Base | 0% | 2.5 | 33.0 / 31.7 | 19.0 / 18.4 | 6.3 / 6.3 | 1.6 / 1.7 | 0.4 / 0.3 |
| NL50 | Base | 30% | 4.6 | 13.0 / 12.3 | 4.7 / 4.2 | 0.6 / 0.5 | 0.0 / 0.0 | 0.0 / 0.0 |
| NL100 | Base | 0% | 2.0 | 41.2 / 40.5 | 26.5 / 25.7 | 10.9 / 10.4 | 3.6 / 3.5 | 1.2 / 1.2 |
| NL100 | Base | 30% | 3.65 | 19.8 / 19.1 | 8.8 / 8.9 | 1.8 / 1.6 | 0.2 / 0.2 | 0.0 / 0.1 |
| NL200 | Base | 0% | 1.5 | 51.4 / 48.9 | 36.9 / 35.2 | 19.0 / 17.4 | 8.3 / 7.1 | 3.6 / 3.1 |
| NL200 | Base | 30% | 2.85 | 28.3 / 26.8 | 15.0 / 14.2 | 4.3 / 4.0 | 0.9 / 0.6 | 0.2 / 0.2 |


(Formato 'formula / simulacion' en %. Tabla completa en `ror.csv`.)


### 4.3 Regla move-down y retiros (NL25/NL50, RB 30%, 72.000 manos/mes, 12 meses, 5,000 trayectorias)

Move-down: baja un limite si el bankroll < 25 BI del limite actual; sube (hasta el limite inicial) si >= 75 BI. Ruina = bankroll < USD 2. 'Retiro' = se retira hasta USD 1.300/mes solo del excedente sobre 30 BI del limite actual (tras pagar costos USD 100/mes del bankroll).

| Limite | Esc. | Bankroll inicial | Variante | P(ruina 12m) | P(bajo alguna vez) | Bankroll final P10 | P50 | Retirado medio | Retirado P10 | P(retirar>=15.6k) |
|---|---|---|---|---|---|---|---|---|---|---|
| NL25 | Pesimista | 30 BI ($750) | fijo, sin retiros | 9.6% | 0% | 2,580 | 7,421 | 0 | 0 | 0% |
| NL25 | Pesimista | 30 BI ($750) | move-down, sin retiros | 0.5% | 66% | 4,147 | 7,246 | 0 | 0 | 0% |
| NL25 | Pesimista | 30 BI ($750) | fijo, retiro USD1300/mes | 54.9% | 0% | -22 | 0 | 5,111 | 250 | 0% |
| NL25 | Pesimista | 30 BI ($750) | move-down, retiro USD1300/mes | 16.2% | 100% | -0 | 300 | 4,599 | 1,350 | 0% |
| NL25 | Pesimista | 50 BI ($1,250) | fijo, sin retiros | 2.7% | 0% | 5,132 | 7,987 | 0 | 0 | 0% |
| NL25 | Pesimista | 50 BI ($1,250) | move-down, sin retiros | 0.2% | 16% | 5,037 | 7,930 | 0 | 0 | 0% |
| NL25 | Pesimista | 50 BI ($1,250) | fijo, retiro USD1300/mes | 51.9% | 0% | -21 | 1 | 5,948 | 1,334 | 0% |
| NL25 | Pesimista | 50 BI ($1,250) | move-down, retiro USD1300/mes | 13.6% | 100% | 1 | 300 | 5,413 | 2,179 | 0% |
| NL25 | Base | 30 BI ($750) | fijo, sin retiros | 2.8% | 0% | 8,743 | 11,815 | 0 | 0 | 0% |
| NL25 | Base | 30 BI ($750) | move-down, sin retiros | 0.0% | 51% | 8,755 | 11,651 | 0 | 0 | 0% |
| NL25 | Base | 30 BI ($750) | fijo, retiro USD1300/mes | 17.3% | 0% | -6 | 750 | 10,028 | 4,810 | 1% |
| NL25 | Base | 30 BI ($750) | move-down, retiro USD1300/mes | 0.3% | 98% | 300 | 750 | 9,761 | 6,433 | 0% |
| NL25 | Base | 50 BI ($1,250) | fijo, sin retiros | 0.3% | 0% | 9,533 | 12,392 | 0 | 0 | 0% |
| NL25 | Base | 50 BI ($1,250) | move-down, sin retiros | 0.0% | 5% | 9,551 | 12,304 | 0 | 0 | 0% |
| NL25 | Base | 50 BI ($1,250) | fijo, retiro USD1300/mes | 14.5% | 0% | -4 | 750 | 10,804 | 6,875 | 1% |
| NL25 | Base | 50 BI ($1,250) | move-down, retiro USD1300/mes | 0.1% | 95% | 300 | 750 | 10,335 | 7,040 | 1% |
| NL50 | Pesimista | 30 BI ($1,500) | fijo, sin retiros | 19.5% | 0% | -19 | 10,797 | 0 | 0 | 0% |
| NL50 | Pesimista | 30 BI ($1,500) | move-down, sin retiros | 0.2% | 74% | 4,797 | 11,031 | 0 | 0 | 0% |
| NL50 | Pesimista | 30 BI ($1,500) | fijo, retiro USD1300/mes | 58.0% | 0% | -47 | -3 | 6,882 | 0 | 3% |
| NL50 | Pesimista | 30 BI ($1,500) | move-down, retiro USD1300/mes | 8.1% | 98% | 61 | 750 | 7,042 | 2,372 | 2% |
| NL50 | Pesimista | 50 BI ($2,500) | fijo, sin retiros | 7.3% | 0% | 4,964 | 12,435 | 0 | 0 | 0% |
| NL50 | Pesimista | 50 BI ($2,500) | move-down, sin retiros | 0.0% | 26% | 6,431 | 12,205 | 0 | 0 | 0% |
| NL50 | Pesimista | 50 BI ($2,500) | fijo, retiro USD1300/mes | 49.8% | 0% | -43 | 316 | 8,605 | 1,300 | 6% |
| NL50 | Pesimista | 50 BI ($2,500) | move-down, retiro USD1300/mes | 5.8% | 92% | 150 | 750 | 8,506 | 3,466 | 6% |
| NL50 | Base | 30 BI ($1,500) | fijo, sin retiros | 5.0% | 0% | 13,071 | 20,027 | 0 | 0 | 0% |
| NL50 | Base | 30 BI ($1,500) | move-down, sin retiros | 0.0% | 58% | 14,075 | 19,876 | 0 | 0 | 0% |
| NL50 | Base | 30 BI ($1,500) | fijo, retiro USD1300/mes | 12.9% | 0% | -6 | 5,305 | 12,969 | 4,655 | 31% |
| NL50 | Base | 30 BI ($1,500) | move-down, retiro USD1300/mes | 0.0% | 77% | 1,500 | 4,902 | 13,015 | 8,617 | 25% |
| NL50 | Base | 50 BI ($2,500) | fijo, sin retiros | 1.0% | 0% | 15,223 | 21,094 | 0 | 0 | 0% |
| NL50 | Base | 50 BI ($2,500) | move-down, sin retiros | 0.0% | 8% | 15,542 | 20,990 | 0 | 0 | 0% |
| NL50 | Base | 50 BI ($2,500) | fijo, retiro USD1300/mes | 6.4% | 0% | 1,500 | 6,192 | 14,246 | 12,164 | 53% |
| NL50 | Base | 50 BI ($2,500) | move-down, retiro USD1300/mes | 0.0% | 45% | 1,500 | 5,764 | 14,126 | 10,653 | 50% |


## 5. Identificacion estadistica del winrate

Manos necesarias para que el IC95% (bilateral) del winrate observado excluya 0, tomando el winrate observado como verdadero: n = (1,96 sd / wr)^2 x 100. Tambien se muestra la version unilateral 90% (z=1,645).

| wr obs. (bb/100) | n sd85 | n sd95 | n sd105 | n uni 90% sd85 | sd95 | sd105 |
|---|---|---|---|---|---|---|
| 1 | 2,775,556 | 3,467,044 | 4,235,364 | 1,955,103 | 2,442,188 | 2,983,393 |
| 2 | 693,889 | 866,761 | 1,058,841 | 488,776 | 610,547 | 745,848 |
| 3 | 308,395 | 385,227 | 470,596 | 217,234 | 271,354 | 331,488 |
| 4 | 173,472 | 216,690 | 264,710 | 122,194 | 152,637 | 186,462 |
| 5 | 111,022 | 138,682 | 169,415 | 78,204 | 97,688 | 119,336 |
| 6 | 77,099 | 96,307 | 117,649 | 54,308 | 67,839 | 82,872 |
| 8 | 43,368 | 54,173 | 66,178 | 30,548 | 38,159 | 46,616 |
| 10 | 27,756 | 34,670 | 42,354 | 19,551 | 24,422 | 29,834 |


Semiancho del IC95% del winrate segun manos jugadas (bb/100):

| Manos | sd 85 | sd 95 | sd 105 |
|---|---|---|---|
| 10,000 | 16.66 | 18.62 | 20.58 |
| 25,000 | 10.54 | 11.78 | 13.02 |
| 50,000 | 7.45 | 8.33 | 9.2 |
| 100,000 | 5.27 | 5.89 | 6.51 |
| 250,000 | 3.33 | 3.72 | 4.12 |
| 500,000 | 2.36 | 2.63 | 2.91 |
| 1,000,000 | 1.67 | 1.86 | 2.06 |


## 6. Incertidumbre en el winrate verdadero (sobreestimar la habilidad)

Escenario: el jugador cree que es un ganador de 4 bb/100 (neto de rake), pero el winrate verdadero ~ Normal(media 2, sd 2). P(verdadero<0) = 15.9%; P(<1) = 30.9%; P(<2) = 50.0%; P(< 4) = 84.1%. Volumen 72.000 manos/mes, 12 meses, costos USD 100.

| Limite | RB | Anual esp. (cree 4) | Anual esp. (incierto) | P10 inc. | P90 inc. | P(anual>=15.6k) cree | inc. | P(anual<0) cree | inc. | P(mes>=1300) cree | inc. |
|---|---|---|---|---|---|---|---|---|---|---|---|
| NL25 | 30% | 13,276 | 8,967 | 2,757 | 15,180 | 15% | 9% | 0% | 3% | 38% | 22% |
| NL50 | 30% | 25,134 | 16,522 | 4,055 | 29,025 | 98% | 54% | 0% | 4% | 73% | 52% |
| NL25 | 0% | 7,446 | 3,124 | -3,079 | 9,323 | 0% | 0% | 0% | 26% | 14% | 8% |
| NL50 | 0% | 16,075 | 7,387 | -5,050 | 19,788 | 54% | 20% | 0% | 22% | 51% | 32% |


Actualizacion bayesiana: prior Normal(2, 2) y observado 4 bb/100 tras N manos (sd 95):

| Manos | Error est. observado | Media posterior | SD posterior | P(wr>0) | P(wr>=2) | P(wr>=4) |
|---|---|---|---|---|---|---|
| 10,000 | 9.5 | 2.08 | 1.96 | 0.857 | 0.517 | 0.164 |
| 25,000 | 6.01 | 2.2 | 1.9 | 0.877 | 0.542 | 0.171 |
| 50,000 | 4.25 | 2.36 | 1.81 | 0.904 | 0.579 | 0.183 |
| 100,000 | 3.0 | 2.61 | 1.66 | 0.942 | 0.644 | 0.203 |
| 250,000 | 1.9 | 3.05 | 1.38 | 0.987 | 0.777 | 0.245 |
| 500,000 | 1.34 | 3.38 | 1.12 | 0.999 | 0.892 | 0.289 |
| 1,000,000 | 0.95 | 3.63 | 0.86 | 1.0 | 0.971 | 0.334 |


## 7. Configuraciones minimas viables

Criterios: esperado >= USD 1.300 netos (costos 100, impuesto 0%), P(mes>0) >= 60%, <= 10 h/dia, y bankroll con RoR < 5% (formula, usando wr efectivo con RB; columna de RoR<1% como referencia). Para cada (limite, escenario, RB) se elige la combinacion mesas x horas con menos manos. Solo aparecen las combinaciones que cumplen.

| Limite | Esc. | wr | RB | Mesas | h/mes (h/dia) | Manos/mes | Esperado neto | P(mes>0) | P(mes>=1300) | BI RoR<5% | Bankroll USD RoR<5% | USD RoR<1% |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| NL50 | Base | 2.5 | 30% | 6 | 160 (7.27) | 72,000 | 1,556 | 89% | 58% | 29.4 | 1,469 | 2,259 |
| NL50 | Optimista | 4.0 | 0% | 6 | 160 (7.27) | 72,000 | 1,340 | 85% | 51% | 33.8 | 1,690 | 2,598 |
| NL50 | Optimista | 4.0 | 15% | 6 | 160 (7.27) | 72,000 | 1,718 | 91% | 63% | 26.8 | 1,338 | 2,058 |
| NL50 | Optimista | 4.0 | 30% | 4 | 160 (7.27) | 48,000 | 1,364 | 90% | 52% | 22.2 | 1,108 | 1,703 |
| NL100 | Base | 2.0 | 0% | 6 | 160 (7.27) | 72,000 | 1,340 | 70% | 51% | 67.6 | 6,759 | 10,390 |
| NL100 | Base | 2.0 | 15% | 6 | 120 (5.45) | 54,000 | 1,426 | 74% | 52% | 47.9 | 4,785 | 7,356 |
| NL100 | Base | 2.0 | 30% | 4 | 160 (7.27) | 48,000 | 1,652 | 79% | 57% | 37.0 | 3,704 | 5,693 |
| NL100 | Optimista | 3.5 | 0% | 4 | 160 (7.27) | 48,000 | 1,580 | 78% | 55% | 38.6 | 3,862 | 5,937 |
| NL100 | Optimista | 3.5 | 15% | 4 | 120 (5.45) | 36,000 | 1,457 | 79% | 54% | 31.3 | 3,126 | 4,805 |
| NL100 | Optimista | 3.5 | 30% | 4 | 120 (5.45) | 36,000 | 1,754 | 84% | 60% | 26.2 | 2,625 | 4,035 |
| NL200 | Base | 1.5 | 0% | 4 | 160 (7.27) | 48,000 | 1,340 | 63% | 50% | 90.1 | 18,024 | 27,708 |
| NL200 | Base | 1.5 | 15% | 4 | 120 (5.45) | 36,000 | 1,466 | 66% | 52% | 62.2 | 12,431 | 19,109 |
| NL200 | Base | 1.5 | 30% | 4 | 120 (5.45) | 36,000 | 1,952 | 71% | 57% | 47.4 | 9,486 | 14,583 |
| NL200 | Optimista | 3.0 | 0% | 2 | 160 (7.27) | 24,000 | 1,340 | 68% | 50% | 45.1 | 9,012 | 13,854 |
| NL200 | Optimista | 3.0 | 15% | 2 | 160 (7.27) | 24,000 | 1,664 | 71% | 55% | 36.8 | 7,357 | 11,309 |
| NL200 | Optimista | 3.0 | 30% | 2 | 120 (5.45) | 18,000 | 1,466 | 72% | 53% | 31.1 | 6,215 | 9,554 |
| NL200 | Break-even | 0.0 | 30% | 6 | 120 (5.45) | 54,000 | 1,358 | 62% | 50% | 100.1 | 20,027 | 30,786 |


Ninguna combinacion de NL2-NL25 ni del escenario pesimista cumple los criterios en la grilla (2/4/6 mesas x 80/120/160 h). Lista completa de la grilla evaluada: `min_viable_all_grid.csv`. Nota: el bankroll usa el winrate efectivo con RB, por lo que depende del supuesto de rakeback.


## 8. Graficos

- `simulations/plots/sample_paths.png`: trayectorias de ejemplo
- `simulations/plots/monthly_distribution.png`: distribucion mensual
- `simulations/plots/ror_curves.png`: curvas de RoR
- `simulations/plots/uncertainty.png`: incertidumbre del winrate
- `simulations/plots/identification.png`: manos para identificar el winrate

## Conclusiones (HIPOTETICAS, condicionadas a los supuestos de la seccion 0)

1. **Volumen requerido (sec. 1).** Con winrates base y RB 30%, USD 1.300 netos esperados requieren ~61k manos/mes en NL50 (6 mesas x ~136 h = 6,2 h/dia; 9,2 h/dia con 4 mesas), ~98k en NL25 (inviable con 6 mesas, ~9,9 h/dia al limite) y ~180k en NL10 (inviable). NL2-NL10 no alcanzan el objetivo con ningun volumen razonable; el ingreso ahi es de cientos de USD, no de miles. Con RB 0% solo NL100+ (4-6 mesas) o NL50 con 6 mesas x >160 h se acercan. Con break-even y RB 30% (solo rakeback) la meta exige >= NL100 con 8,6 h/dia a 6 mesas: el rakeback solo no sostiene el objetivo salvo limites altos.
2. **Dependencia del rakeback.** En NL50 base, 6x160 h: media anual ~USD 18.700 con RB 30% (P(anual >= 15.600) = 76%) vs ~USD 9.600 con RB 0% (P = 9%). Buena parte del margen depende del parametro MENOS verificado (rake pagado x porcentaje de RB).
3. **Volatilidad mensual (sec. 2).** Aun donde la media es ~1.300-1.550, la sd mensual es ~640 (NL25, 72k manos) a ~1.270 (NL50, 72k manos). P(mes >= 1.300) ronda 50-60% en las configuraciones minimas viables y P(mes < 0) 7-11% en NL50/NL25 base. Un ingreso "mensual estable" no existe a estos limites; hace falta colchon de varios meses.
4. **12 meses (sec. 3).** NL50 base RB 30%, 6x160 h: P(anual >= 15.600) = 76%; P(al menos un mes negativo) = 76%; drawdown maximo mediano ~40 BI (P90 ~57); la racha sin nuevos maximos P90 es ~186k manos (~2,6 meses de volumen). Con 4 mesas x 120 h la probabilidad de la meta anual cae a ~1%.
5. **Bankroll (sec. 4).** Formula y simulacion coinciden (horizonte 1M manos). Para RoR < 5%: NL50 base ~54 BI (USD 2.700) sin RB / ~29 BI (USD 1.470) con RB 30%; NL25 base ~45 / ~24 BI; para RoR < 1%: NL50 base ~83 / ~45 BI. Si ademas se retiran USD 1.300/mes (sec. 4.3) manteniendo solo 30 BI, la ruina a 12 meses sube a 13-17% (NL50/NL25 base, limite fijo), y mucho mas en escenario pesimista (50-58%). La regla move-down la baja a ~0-0,3% (base) pero implica bajar de limite en 77-98% de las trayectorias con retiro: el ingreso objetivo no se sostiene sin un bankroll bastante mayor al minimo de la formula. Referencia prudente: >= 50-75 BI del limite objetivo mas colchon de 3-6 meses de gastos.
6. **Identificacion (sec. 5).** Con sd 95 y winrate observado 4 bb/100 se necesitan ~217k manos para IC95% > 0 (~867k si observado 2 bb/100; ~3,5M si 1 bb/100). El IC95% de 50k manos es de +/- 8,3 bb/100. Una etapa de validacion de pocas decenas de miles de manos NO permite concluir que hay edge.
7. **Incertidumbre del winrate (sec. 6).** Si el jugador cree 4 bb/100 pero el verdadero ~ N(2, 2): en NL50 RB 30% el ingreso anual esperado baja de ~USD 25.100 a ~USD 16.500; P(meta anual) de 98% a 54%; en NL50 RB 0% de 54% a 20% y P(anual < 0) de 0% a 22%. Tras 50k manos observando 4 bb/100, la media posterior es solo 2,4 bb/100 (P(wr>0) = 90%).
8. **Configuraciones minimas viables (sec. 7).** Solo NL50 en adelante cumplen (esperado >= 1.300, P(mes>0) >= 60%, RoR < 5%) en escenario base u optimista; en el pesimista ninguna. El caso minimo es NL50 base, RB 30%, 6 mesas x 160 h (7,3 h/dia), bankroll >= USD ~1.470 por la formula pura (en la practica usar >= USD 2.500-3.750, ver punto 5). Todo esto es un modelo con supuestos no verificados; la validacion con datos reales (seccion 5) debe preceder a cualquier decision.



## Limitaciones

- Modelo normal con bloques independientes: subestima colas y rachas reales (tilt, cambios de nivel, varianza de rake, bonos).
- Los winrates y el rake pagado son supuestos; los resultados cambian de forma casi proporcional con ellos. Cualquier conclusion debe re-evaluarse con datos propios reales (muestra grande, ver seccion 5).
- RoR por formula ignora costos fijos, retiros y que el winrate puede variar con el limite.
- Impuestos: modelo simplificado, no asesoramiento fiscal.
