//! Python `engine.cards` -> `poketext_core::cards`; `protocol.schema` ->
//! `poketext_core::schema`; engine mapping: `ranges` -> `ranges`, `isomorphism` -> `isomorphism`,
//! `subgame_cfr` -> `subgame_cfr`, `postflop_solver` -> `postflop_solver`,
//! `preflop` -> `preflop`, `router` -> `router`, `backends` -> `backends`,
//! `grid` -> `grid`, `native` -> `native`, and `protocol.acpc` -> `acpc`.

pub mod acpc;
pub mod audit;
pub mod backends;
pub mod grid;
pub mod isomorphism;
pub mod native;
pub mod postflop_solver;
pub mod preflop;
pub mod ranges;
pub mod router;
pub mod subgame_cfr;
mod team;
pub mod turn_two_street;
