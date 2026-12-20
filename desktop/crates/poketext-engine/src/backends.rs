//! External postflop solver backend interfaces.
use crate::ranges::HandRange;
use poketext_core::schema::GameState;
use std::path::{Path, PathBuf};
#[derive(Debug, Clone)]
pub struct ExternalSolveOutput {
    pub strategy: std::collections::BTreeMap<String, f64>,
    pub action_evs: std::collections::BTreeMap<String, f64>,
    pub action_amounts: std::collections::BTreeMap<String, f64>,
    pub exploitability_pct_pot: Option<f64>,
    pub iterations: i64,
    pub backend_name: String,
}
pub trait ExternalSolverBackend: Send + Sync {
    fn name(&self) -> &str;
    fn is_available(&self) -> bool;
    fn solve_postflop(
        &self,
        state: &GameState,
        oop: &HandRange,
        ip: &HandRange,
        time_budget_ms: i64,
    ) -> anyhow::Result<Option<ExternalSolveOutput>>;
}
#[derive(Debug, Default, Clone)]
pub struct NullExternalSolverBackend;
impl ExternalSolverBackend for NullExternalSolverBackend {
    fn name(&self) -> &str {
        "none"
    }
    fn is_available(&self) -> bool {
        false
    }
    fn solve_postflop(
        &self,
        _: &GameState,
        _: &HandRange,
        _: &HandRange,
        _: i64,
    ) -> anyhow::Result<Option<ExternalSolveOutput>> {
        Ok(None)
    }
}
#[derive(Debug, Clone)]
pub struct LocalBinarySolverBackend {
    pub binary_path: PathBuf,
    pub backend_label: String,
}
impl LocalBinarySolverBackend {
    pub fn new(path: impl AsRef<Path>, label: impl Into<String>) -> Self {
        Self {
            binary_path: path.as_ref().to_path_buf(),
            backend_label: label.into(),
        }
    }
}
impl ExternalSolverBackend for LocalBinarySolverBackend {
    fn name(&self) -> &str {
        &self.backend_label
    }
    fn is_available(&self) -> bool {
        self.binary_path.is_file()
    }
    fn solve_postflop(
        &self,
        _: &GameState,
        _: &HandRange,
        _: &HandRange,
        _: i64,
    ) -> anyhow::Result<Option<ExternalSolveOutput>> {
        if !self.is_available() {
            return Ok(None);
        }
        anyhow::bail!("Configure protocol serialization for {} at {} before enabling real-time Flop/Turn CLI solves.",self.backend_label,self.binary_path.display())
    }
}
