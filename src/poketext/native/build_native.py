"""Build script for the zero-dependency native C++17 poker math kernel."""

from __future__ import annotations

import ctypes
import os
import shutil
import subprocess
import sys
from pathlib import Path

REQUIRED_EXPORTS = (
    "poketext_eval_7card",
    "poketext_eval_batch",
    "poketext_river_matrices",
    "poketext_turn_expected_matrices",
    "poketext_flop_expected_matrices",
)


def _library_filename() -> str:
    if sys.platform == "win32":
        return "dcfr_core.dll"
    if sys.platform == "darwin":
        return "libdcfr_core.dylib"
    return "libdcfr_core.so"


def get_library_path() -> Path:
    """Return the expected absolute path of the compiled native library."""
    return Path(__file__).resolve().parent / _library_filename()


def _find_compiler() -> str:
    env_cxx = os.environ.get("POKETEXT_CXX")
    if env_cxx:
        resolved = shutil.which(env_cxx) or (env_cxx if Path(env_cxx).is_file() else None)
        if resolved:
            return resolved

    for candidate in ("g++", "clang++"):
        found = shutil.which(candidate)
        if found:
            return found

    if sys.platform == "win32":
        for fallback in (
            r"C:\msys64\ucrt64\bin\g++.exe",
            r"C:\msys64\mingw64\bin\g++.exe",
            r"C:\msys64\clang64\bin\clang++.exe",
        ):
            if Path(fallback).is_file():
                return fallback

    raise RuntimeError(
        "No C++17 compiler (g++/clang++) found on PATH or standard MSYS2 locations."
    )


def _compiler_command(compiler: str, src: Path, dst: Path) -> list[str]:
    if sys.platform == "win32":
        # Zero-runtime-dependency 64-bit Windows DLL: statically link libgcc, libstdc++,
        # and winpthread so only built-in Windows system DLLs (KERNEL32 + UCRT) are imported.
        return [
            compiler,
            "-O3",
            "-std=c++17",
            "-shared",
            "-static",
            "-static-libgcc",
            "-static-libstdc++",
            "-fno-exceptions",
            "-fno-rtti",
            "-s",
            str(src),
            "-o",
            str(dst),
        ]
    return [
        compiler,
        "-O3",
        "-std=c++17",
        "-shared",
        "-fPIC",
        "-fno-exceptions",
        "-fno-rtti",
        str(src),
        "-o",
        str(dst),
    ]


def build_native_library(force: bool = True) -> Path:
    """Compile ``dcfr_core.cpp`` into a standalone native shared library.

    Args:
        force: When False, skip compilation if the existing binary is newer than the source.

    Returns:
        Absolute ``Path`` to the compiled shared library.
    """
    pkg_dir = Path(__file__).resolve().parent
    src = pkg_dir / "dcfr_core.cpp"
    dst = get_library_path()

    if not src.is_file():
        raise FileNotFoundError(f"Native C++ source not found: {src}")

    if not force and dst.is_file() and dst.stat().st_mtime >= src.stat().st_mtime:
        return dst

    compiler = _find_compiler()
    tmp_dst = dst.with_name(f".{dst.stem}.tmp{dst.suffix}")
    cmd = _compiler_command(compiler, src, tmp_dst)

    # Ensure compiler bin dir is on PATH while compiling (for cc1plus/ld/as on Windows MSYS2)
    env = os.environ.copy()
    compiler_dir = str(Path(compiler).resolve().parent)
    if compiler_dir not in env.get("PATH", "").split(os.pathsep):
        env["PATH"] = compiler_dir + os.pathsep + env.get("PATH", "")

    try:
        proc = subprocess.run(
            cmd,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(
                f"Native compilation failed (exit {proc.returncode}):\n"
                f"Command: {' '.join(cmd)}\n"
                f"Stdout:\n{proc.stdout}\n"
                f"Stderr:\n{proc.stderr}"
            )
        os.replace(tmp_dst, dst)
    finally:
        if tmp_dst.exists():
            try:
                tmp_dst.unlink()
            except OSError:
                pass

    return dst


def _verify_library(lib_path: Path) -> None:
    lib = ctypes.CDLL(str(lib_path))
    for sym in REQUIRED_EXPORTS:
        if not hasattr(lib, sym):
            raise RuntimeError(f"Compiled library {lib_path} is missing export: {sym}")


if __name__ == "__main__":
    built = build_native_library(force=True)
    _verify_library(built)
    print(f"Built and verified native library: {built} ({built.stat().st_size:,} bytes)")
