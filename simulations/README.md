# Simulaciones de ingreso - NLHE 6-max cash online (HIPOTETICO)

Modelo Monte Carlo + calculos analiticos para evaluar que se necesita para USD 1.300 netos/mes.
**Todos los resultados son hipoteticos**: dependen de supuestos (winrate, rake pagado, rakeback, sd, volumen), no de datos reales.

## Ejecutar
```
pip install numpy matplotlib
python poker_income_sim.py          # corrida completa (~5 min), semilla fija 20261219
python poker_income_sim.py --quick  # prueba rapida (menos trayectorias)
python poker_income_sim.py --notes RUTA.md   # cambia la ruta de las notas
```
Genera CSV/JSON en esta carpeta, graficos en `plots/` y las notas en
`../research_notes/Viabilidad del póker online con IA/simulaciones_rentabilidad.md`
(incluye `conclusiones_es.md` si existe; esas conclusiones se escribieron a mano tras ver los resultados).

## Supuestos (todos editables al inicio de `poker_income_sim.py`)
- Bloques de 100 manos ~ Normal(winrate efectivo, sd); sd 95 bb/100 regular (85-105), 105 fast-fold.
- Winrate neto de rake (pes/base/opt): NL2-5 2/5/8; NL10 1.5/4/7; NL25 1/3/5; NL50 0.5/2.5/4; NL100 0/2/3.5; NL200 -0.5/1.5/3; mas break-even (0).
- Rake pagado (bb/100): NL2-10 12.5; NL25 9; NL50 7; NL100 5.5; NL200 4.5. Rakeback 0/15/30% del rake pagado, sumado al winrate.
- Volumen: 75 manos/h/mesa (fast-fold 220), 2/4/6 mesas, 80/120/160 h/mes, 22 dias; inviable > 10 h/dia.
- Costos USD 100/mes (50-250); impuesto 0/15/35% sobre beneficio mensual positivo.
- RoR = exp(-2 wr B / sd^2) (literatura); identificacion n = (1,96 sd / wr)^2 x 100 (literatura).
- Fuente de winrates/rake/rakeback: supuestos informados por datos de comunidad, a refinar.

## Salidas
`required_hands.csv`, `monthly_distribution.csv`, `annual_sim.csv`, `annual_sim_tax.csv`, `bankroll_reco.csv`, `ror.csv`,
`movedown_sim.csv`, `identification.csv`, `identification_ci.csv`, `uncertainty.json`, `min_viable.csv`,
`min_viable_all_grid.csv`, `params.json`, `plots/*.png`.
