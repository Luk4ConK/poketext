"""Pluggable external solver backend interfaces (Phase 2 integration).

Allows connecting high-performance compiled Rust/C++ postflop solvers
(`postflop-solver`, `GTOpen`, `TexasSolver`) for real-time Flop and Turn HU
subgame solving without modifying the protocol layer or benchmark harness.
"""

from __future__ import annotations

from abc import ABC, abstractmethod
from dataclasses import dataclass
from pathlib import Path

from poketext.engine.ranges import HandRange
from poketext.protocol.schema import GameState


@dataclass(frozen=True)
class ExternalSolveOutput:
    """Normalized output returned by any compiled external solver backend."""

    strategy: dict[str, float]
    action_evs: dict[str, float]
    action_amounts: dict[str, float]
    exploitability_pct_pot: float | None
    iterations: int
    backend_name: str


class ExternalSolverBackend(ABC):
    """Abstract interface for external Rust/C++/GPU postflop solvers."""

    @property
    @abstractmethod
    def name(self) -> str:
        """Human-readable backend identifier."""

    @abstractmethod
    def is_available(self) -> bool:
        """True if the compiled binary/library is installed and ready."""

    @abstractmethod
    def solve_postflop(
        self,
        state: GameState,
        oop_range: HandRange,
        ip_range: HandRange,
        time_budget_ms: int,
    ) -> ExternalSolveOutput | None:
        """Solve a Flop/Turn/River HU spot and return strategy for hero's combo."""


class NullExternalSolverBackend(ExternalSolverBackend):
    """Default no-op backend when no compiled external Flop/Turn solver is configured."""

    @property
    def name(self) -> str:
        return "none"

    def is_available(self) -> bool:
        return False

    def solve_postflop(
        self,
        state: GameState,
        oop_range: HandRange,
        ip_range: HandRange,
        time_budget_ms: int,
    ) -> ExternalSolveOutput | None:
        return None


class LocalBinarySolverBackend(ExternalSolverBackend):
    """Configurable adapter scaffold for CLI/IPC solvers (TexasSolver / postflop-solver CLI).

    Validates binary presence cleanly. Subclass or supply a command builder when
    wiring your compiled Phase 2 solver binary.
    """

    def __init__(self, binary_path: str | Path, backend_label: str = "external_cli_solver") -> None:
        self._binary_path = Path(binary_path)
        self._label = backend_label

    @property
    def name(self) -> str:
        return self._label

    def is_available(self) -> bool:
        return self._binary_path.is_file()

    def solve_postflop(
        self,
        state: GameState,
        oop_range: HandRange,
        ip_range: HandRange,
        time_budget_ms: int,
    ) -> ExternalSolveOutput | None:
        if not self.is_available():
            return None
        raise NotImplementedError(
            f"Configure protocol serialization for {self._label} at {self._binary_path} "
            "before enabling real-time Flop/Turn CLI solves."
        )
