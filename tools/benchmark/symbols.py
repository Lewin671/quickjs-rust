"""Function-size differences between two executables.

An unrelated edit can change inlining or unrolling of a hot function; diffing
symbol sizes is the first check before attributing a regression to a change's
own logic (docs/performance-knowledge.md, "Codegen").
"""

from __future__ import annotations

import re
import subprocess
from collections import defaultdict
from pathlib import Path

TEXT_TYPES = {"t", "T"}
# Legacy Rust mangling appends a per-build hash that must not split one function in two.
_RUST_HASH = re.compile(r"::h[0-9a-f]{16}$")


class SymbolError(RuntimeError):
    pass


def parse_nm(output: str) -> dict[str, int]:
    """Per-copy sizes of text symbols from address-sorted `nm -n -C` output.

    A symbol's size is the distance to the next defined address. The legacy
    Rust hash suffix is dropped because it changes every build, which would
    otherwise make one function look like two; `-Csymbol-mangling-version=v0`,
    which the measurement recipe uses, has no such suffix.

    Each name maps to the **tuple of its copies' sizes, never their sum**. A
    function can exist once per codegen unit, so summing turns a change in
    copy count into an apparent size change: that is how a byte-identical
    function with two copies in one build and one in the next read as a
    `1504 B` growth and produced a false attribution in T077 Stage 18. Copies
    stay separate here, and `size_diff` states the count when it changes.
    """
    entries: list[tuple[int, str, str]] = []
    for line in output.splitlines():
        parts = line.split(" ", 2)
        if len(parts) != 3:
            continue
        address, kind, name = parts
        try:
            entries.append((int(address, 16), kind, name))
        except ValueError:
            continue
    copies: dict[str, list[int]] = defaultdict(list)
    for (address, kind, name), (next_address, _, _) in zip(entries, entries[1:]):
        if kind in TEXT_TYPES and next_address > address:
            copies[_RUST_HASH.sub("", name)].append(next_address - address)
    return {name: tuple(sorted(sizes)) for name, sizes in copies.items()}


def symbol_sizes(binary: Path) -> dict[str, tuple[int, ...]]:
    try:
        completed = subprocess.run(
            ["nm", "-n", "-C", "--defined-only", str(binary)],
            capture_output=True, text=True, timeout=120, check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise SymbolError(f"nm failed: {error}") from error
    if completed.returncode != 0:
        raise SymbolError(f"nm exited {completed.returncode}: {completed.stderr.strip()[:200]}")
    sizes = parse_nm(completed.stdout)
    if not sizes:
        raise SymbolError(f"no text symbols in {binary} (stripped?)")
    return sizes


def size_diff(base: Path, candidate: Path) -> list[tuple[str, int, int]]:
    """(name, base bytes, candidate bytes) per changed symbol, largest change first.

    The bytes are totals over a symbol's codegen-unit copies, so they are only
    a size comparison when the copy count is unchanged. When it changes, the
    name carries `(xN -> xM)` so the row is read as duplication rather than as
    the function growing or shrinking by a whole copy.
    """
    before, after = symbol_sizes(base), symbol_sizes(candidate)
    changed = []
    for name in before.keys() | after.keys():
        old_copies, new_copies = before.get(name, ()), after.get(name, ())
        if old_copies == new_copies:
            continue
        label = name if len(old_copies) == len(new_copies) else (
            f"{name}  (x{len(old_copies)} -> x{len(new_copies)})")
        changed.append((label, sum(old_copies), sum(new_copies)))
    changed.sort(key=lambda row: (-abs(row[2] - row[1]), row[0]))
    return changed


def render(changes: list[tuple[str, int, int]], limit: int) -> str:
    if not changes:
        return "symbol sizes: no function changed size"
    lines = [
        f"symbol sizes: {len(changes)} function(s) changed; largest {min(limit, len(changes))}:",
        "| base bytes | candidate bytes | delta | function |",
        "| ---: | ---: | ---: | --- |",
    ]
    for name, before, after in changes[:limit]:
        shown = name if len(name) <= 110 else name[:107] + "..."
        lines.append(f"| {before} | {after} | {after - before:+d} | `{shown}` |")
    return "\n".join(lines)
