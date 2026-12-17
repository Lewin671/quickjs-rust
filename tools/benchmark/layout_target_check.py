"""Static consistency checks for hot-code layout annotations and order files.

Runs in milliseconds during `scripts/check.sh` without requiring an LTO build:
1. Scans `crates/qjs-runtime/src/**/*.rs` for `.qjs_hot.*` `link_section`
   literals and verifies uniqueness, valid rank prefixes, and alignment with
   `crates/qjs-cli/hot-sections-elf.ld`.
2. Audits `tools/benchmark/layout_targets.py`, `hot-functions-x86_64.order`,
   and `hot-functions.order` to prevent dead pre-T077 `typed_loop`/`compact_fn`
   targets, missing executors, or mixed crate disambiguator hashes from
   silently rotting again.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path
from typing import Sequence

from .layout_symbols import SymbolIndex
from .layout_tables import read_order
from .layout_targets import (
    CALLEES,
    FAST_EXECUTOR,
    FAST_EXECUTOR_FALLBACK,
    RUNTIME_CRATE,
    SLOW_EXECUTOR,
    SLOW_EXECUTOR_FALLBACK,
    TAIL_CALLEES,
)

ROOT = Path(__file__).resolve().parents[2]
_SECTION_LITERAL = re.compile(r'link_section\s*=\s*"(\.qjs_hot\.[^"]+)"')
_RANK_SECTION = re.compile(r"^\.qjs_hot\.([0-9]{3})_[a-z0-9_]+$")
_RUNTIME_DISAMBIGUATOR = re.compile(r"Cs([0-9A-Za-z]+)_11qjs_runtime")
_LEGACY_FRAGMENTS = ("typed_loop", "compact_fn")
_PRIMARY_SECTION = ".qjs_hot.000_dispatch_fast"


def scan_hot_sections(runtime_src: Path) -> list[tuple[str, Path]]:
    """Return `(section_name, file_path)` for every `.qjs_hot.*` literal in Rust sources."""
    found: list[tuple[str, Path]] = []
    for path in sorted(runtime_src.rglob("*.rs")):
        for line in path.read_text(encoding="utf-8").splitlines():
            if line.lstrip().startswith("//"):
                continue
            for match in _SECTION_LITERAL.finditer(line):
                found.append((match.group(1), path))
    return found


def check_hot_sections(root: Path = ROOT) -> list[str]:
    """Verify `.qjs_hot.*` source annotations match `hot-sections-elf.ld`."""
    problems: list[str] = []
    runtime_src = root / "crates/qjs-runtime/src"
    elf_script = root / "crates/qjs-cli/hot-sections-elf.ld"
    annotations = scan_hot_sections(runtime_src)
    if not annotations:
        problems.append("no .qjs_hot.* link_section annotations found in crates/qjs-runtime/src")
        return problems

    seen: dict[str, Path] = {}
    for name, path in annotations:
        if not _RANK_SECTION.fullmatch(name):
            problems.append(f"malformed hot section name {name!r} in {path}")
        if name in seen:
            problems.append(f"duplicate hot section {name!r} in {seen[name]} and {path}")
        seen[name] = path

    if _PRIMARY_SECTION not in seen:
        problems.append(f"missing primary hot section {_PRIMARY_SECTION!r}")

    if not elf_script.is_file():
        problems.append(f"missing ELF linker script {elf_script}")
    else:
        script_text = elf_script.read_text(encoding="utf-8")
        for required in (".text.qjs_hot", "ALIGN(4096)", _PRIMARY_SECTION,
                         "SORT(.qjs_hot.*)", "INSERT BEFORE .text;"):
            if required not in script_text:
                problems.append(f"{elf_script} missing required clause {required!r}")
    return problems


def check_layout_targets() -> list[str]:
    """Ensure `layout_targets.py` contains no deleted pre-T077 targets."""
    problems: list[str] = []
    all_targets = (
        FAST_EXECUTOR,
        FAST_EXECUTOR_FALLBACK,
        SLOW_EXECUTOR,
        SLOW_EXECUTOR_FALLBACK,
        *CALLEES,
        *TAIL_CALLEES,
    )
    for target in all_targets:
        for legacy in _LEGACY_FRAGMENTS:
            if legacy in target:
                problems.append(f"layout_targets.py references legacy {legacy!r}: {target}")
    return problems


def check_order_file(order_path: Path) -> list[str]:
    """Check one macOS order file for executor presence, legacy rot, and hash consistency."""
    problems: list[str] = []
    if not order_path.is_file():
        return [f"missing order file {order_path}"]
    order = read_order(order_path)
    head_index = SymbolIndex(order.head)
    for label, target in (("fast executor", FAST_EXECUTOR), ("slow executor", SLOW_EXECUTOR)):
        if not head_index.match(target):
            problems.append(f"{order_path.name}: pinned head missing {label} ({target})")
    for sym in order.names:
        for legacy in _LEGACY_FRAGMENTS:
            if legacy in sym:
                problems.append(f"{order_path.name}: contains legacy {legacy!r} symbol {sym}")
                break
    hashes = {
        match.group(1)
        for sym in order.names
        for match in _RUNTIME_DISAMBIGUATOR.finditer(sym)
    }
    if not hashes:
        problems.append(f"{order_path.name}: contains no {RUNTIME_CRATE} symbols")
    elif len(hashes) > 1:
        problems.append(
            f"{order_path.name}: mixes multiple {RUNTIME_CRATE} crate hashes: "
            + ", ".join(sorted(hashes))
        )
    return problems


def check_all(root: Path = ROOT) -> list[str]:
    """Run all static hot-code layout checks across the repository."""
    problems = check_hot_sections(root)
    problems.extend(check_layout_targets())
    for filename in ("hot-functions-x86_64.order", "hot-functions.order"):
        problems.extend(check_order_file(root / "crates/qjs-cli" / filename))
    return problems


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="python3 -m tools.benchmark.layout_target_check",
                                     description=__doc__.split("\n\n")[0])
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    problems = check_all(args.root.resolve())
    for problem in problems:
        print(f"error: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
