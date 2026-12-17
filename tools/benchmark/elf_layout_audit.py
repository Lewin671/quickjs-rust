"""Fail-closed ELF64 hot-code section layout audit for Linux `qjs` binaries.

Parses ELF64 little-endian section headers and `.symtab` directly in Python so
the audit works identically on Linux CI runners and macOS unit-test hosts
without depending on binutils output formatting.

Contract verified:
1. `.text.qjs_hot` exists with `SHF_ALLOC | SHF_EXECINSTR`, `sh_addralign >= 4096`,
   `sh_addr % 4096 == 0`, `sh_size > 0`, and sits completely ahead of `.text`.
2. No unmerged `.qjs_hot.*` orphan sections remain in the final linked binary.
3. `run_frame_dispatch_fast` is defined inside `.text.qjs_hot` at exact offset 0
   (`st_value == .text.qjs_hot.sh_addr`, guaranteeing 4096B, 64B, and 32B alignment).
4. `run_frame_dispatch_slow` is defined inside `.text.qjs_hot` after
   `run_frame_dispatch_fast` and after every fast-mode pinned callee present in
   `.text.qjs_hot`.
"""

from __future__ import annotations

import argparse
import json
import struct
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Sequence

from .layout_symbols import parse_symbol
from .layout_targets import FAST_EXECUTOR, SLOW_EXECUTOR, SLOW_SECTION_CALLEES

ELF_MAGIC = b"\x7fELF"
ELFCLASS64 = 2
ELFDATA2LSB = 1
SHT_SYMTAB = 2
SHF_ALLOC = 0x2
SHF_EXECINSTR = 0x4
STT_FUNC = 2
HOT_SECTION = ".text.qjs_hot"
TEXT_SECTION = ".text"
ORPHAN_PREFIX = ".qjs_hot."
REQUIRED_ALIGN = 4096


class ElfLayoutError(ValueError):
    """The binary is not a readable ELF64 little-endian image."""


@dataclass(frozen=True)
class ElfSection:
    index: int
    name: str
    sh_type: int
    sh_flags: int
    sh_addr: int
    sh_offset: int
    sh_size: int
    sh_link: int
    sh_addralign: int
    sh_entsize: int


@dataclass(frozen=True)
class ElfSymbol:
    name: str
    canonical: str | None
    shndx: int
    value: int
    size: int
    sym_type: int


@dataclass(frozen=True)
class ElfLayoutReport:
    binary: Path
    hot_section: ElfSection | None
    text_section: ElfSection | None
    orphan_sections: tuple[str, ...]
    fast_executor: ElfSymbol | None
    slow_executor: ElfSymbol | None
    hot_symbols: tuple[ElfSymbol, ...]
    problems: tuple[str, ...]

    @property
    def ok(self) -> bool:
        return not self.problems


def _cstr(table: bytes, offset: int) -> str:
    if offset < 0 or offset >= len(table):
        raise ElfLayoutError(f"string table offset {offset} out of range")
    end = table.find(b"\x00", offset)
    if end < 0:
        end = len(table)
    return table[offset:end].decode("utf-8", errors="replace")


def parse_elf64(data: bytes) -> tuple[tuple[ElfSection, ...], tuple[ElfSymbol, ...]]:
    """Return `(sections, symtab_symbols)` from a 64-bit little-endian ELF image."""
    if len(data) < 64 or data[:4] != ELF_MAGIC:
        raise ElfLayoutError("not an ELF file")
    if data[4] != ELFCLASS64 or data[5] != ELFDATA2LSB:
        raise ElfLayoutError("expected 64-bit little-endian ELF (ELFCLASS64/ELFDATA2LSB)")
    e_shoff, = struct.unpack_from("<Q", data, 40)
    e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<HHH", data, 58)
    if e_shoff == 0 or e_shnum == 0 or e_shentsize < 64:
        raise ElfLayoutError("ELF image has no section header table")
    if e_shoff + e_shnum * e_shentsize > len(data):
        raise ElfLayoutError("truncated ELF section header table")
    if e_shstrndx >= e_shnum:
        raise ElfLayoutError("invalid ELF section header string table index")

    raw_headers = []
    for index in range(e_shnum):
        off = e_shoff + index * e_shentsize
        fields = struct.unpack_from("<IIQQQQIIQQ", data, off)
        raw_headers.append((index, *fields))

    shstr_off, shstr_size = raw_headers[e_shstrndx][5], raw_headers[e_shstrndx][6]
    if shstr_off + shstr_size > len(data):
        raise ElfLayoutError("truncated ELF .shstrtab")
    shstrtab = data[shstr_off:shstr_off + shstr_size]

    sections = tuple(
        ElfSection(
            index=index,
            name=_cstr(shstrtab, sh_name),
            sh_type=sh_type,
            sh_flags=sh_flags,
            sh_addr=sh_addr,
            sh_offset=sh_offset,
            sh_size=sh_size,
            sh_link=sh_link,
            sh_addralign=sh_addralign,
            sh_entsize=sh_entsize,
        )
        for index, sh_name, sh_type, sh_flags, sh_addr, sh_offset, sh_size,
        sh_link, _sh_info, sh_addralign, sh_entsize in raw_headers
    )

    symbols: list[ElfSymbol] = []
    for sec in sections:
        if sec.sh_type != SHT_SYMTAB:
            continue
        if sec.sh_entsize < 24 or sec.sh_offset + sec.sh_size > len(data):
            raise ElfLayoutError("malformed ELF .symtab")
        if sec.sh_link >= len(sections):
            raise ElfLayoutError("ELF .symtab sh_link out of range")
        strsec = sections[sec.sh_link]
        if strsec.sh_offset + strsec.sh_size > len(data):
            raise ElfLayoutError("truncated ELF .strtab")
        strtab = data[strsec.sh_offset:strsec.sh_offset + strsec.sh_size]
        count = sec.sh_size // sec.sh_entsize
        for idx in range(count):
            off = sec.sh_offset + idx * sec.sh_entsize
            st_name, st_info, _st_other, st_shndx, st_value, st_size = struct.unpack_from(
                "<IBBHQQ", data, off
            )
            name = _cstr(strtab, st_name)
            if not name:
                continue
            parsed = parse_symbol(name)
            symbols.append(
                ElfSymbol(
                    name=name,
                    canonical=None if parsed is None else parsed.canonical,
                    shndx=st_shndx,
                    value=st_value,
                    size=st_size,
                    sym_type=st_info & 0xF,
                )
            )
    return sections, tuple(symbols)


def audit_elf(binary: Path) -> ElfLayoutReport:
    """Audit `binary` for `.text.qjs_hot` alignment, ordering, and executors."""
    sections, symbols = parse_elf64(binary.read_bytes())
    by_name = {sec.name: sec for sec in sections}
    hot = by_name.get(HOT_SECTION)
    text = by_name.get(TEXT_SECTION)
    orphans = tuple(sorted(sec.name for sec in sections if sec.name.startswith(ORPHAN_PREFIX)))
    problems: list[str] = []

    if orphans:
        problems.append(f"unmerged orphan hot sections remain: {', '.join(orphans)}")
    if text is None:
        problems.append(f"missing {TEXT_SECTION} section")
    if hot is None:
        problems.append(f"missing {HOT_SECTION} section")
    else:
        required_flags = SHF_ALLOC | SHF_EXECINSTR
        if (hot.sh_flags & required_flags) != required_flags:
            problems.append(
                f"{HOT_SECTION} flags {hot.sh_flags:#x} lack SHF_ALLOC|SHF_EXECINSTR"
            )
        if hot.sh_size == 0:
            problems.append(f"{HOT_SECTION} is empty")
        if hot.sh_addralign < REQUIRED_ALIGN:
            problems.append(
                f"{HOT_SECTION} sh_addralign {hot.sh_addralign} < {REQUIRED_ALIGN}"
            )
        if hot.sh_addr % REQUIRED_ALIGN != 0:
            problems.append(
                f"{HOT_SECTION} sh_addr {hot.sh_addr:#x} is not {REQUIRED_ALIGN}-byte aligned"
            )
        if text is not None and hot.sh_addr + hot.sh_size > text.sh_addr:
            problems.append(
                f"{HOT_SECTION} ({hot.sh_addr:#x}..{hot.sh_addr + hot.sh_size:#x}) "
                f"does not precede {TEXT_SECTION} ({text.sh_addr:#x})"
            )

    hot_symbols: tuple[ElfSymbol, ...] = ()
    fast_sym: ElfSymbol | None = None
    slow_sym: ElfSymbol | None = None
    if hot is not None:
        hot_end = hot.sh_addr + hot.sh_size
        hot_funcs = sorted(
            (
                sym for sym in symbols
                if sym.shndx == hot.index
                and sym.sym_type == STT_FUNC
                and hot.sh_addr <= sym.value < hot_end
            ),
            key=lambda sym: (sym.value, sym.name),
        )
        hot_symbols = tuple(hot_funcs)
        fast_matches = [sym for sym in hot_funcs if sym.canonical == FAST_EXECUTOR]
        slow_matches = [sym for sym in hot_funcs if sym.canonical == SLOW_EXECUTOR]
        if len(fast_matches) != 1:
            problems.append(
                f"expected 1 {FAST_EXECUTOR} in {HOT_SECTION}, found {len(fast_matches)}"
            )
        else:
            fast_sym = fast_matches[0]
            if fast_sym.value != hot.sh_addr:
                problems.append(
                    f"{FAST_EXECUTOR} at {fast_sym.value:#x} is not at {HOT_SECTION} start "
                    f"{hot.sh_addr:#x}"
                )
        if len(slow_matches) != 1:
            problems.append(
                f"expected 1 {SLOW_EXECUTOR} in {HOT_SECTION}, found {len(slow_matches)}"
            )
        else:
            slow_sym = slow_matches[0]
            if fast_sym is not None and slow_sym.value <= fast_sym.value:
                problems.append(
                    f"{SLOW_EXECUTOR} ({slow_sym.value:#x}) must follow "
                    f"{FAST_EXECUTOR} ({fast_sym.value:#x})"
                )
            fast_callees = [
                sym for sym in hot_funcs
                if sym.canonical not in {FAST_EXECUTOR, SLOW_EXECUTOR, *SLOW_SECTION_CALLEES}
            ]
            if not fast_callees:
                problems.append(f"no fast-mode hot callees found in {HOT_SECTION}")
            elif slow_sym.value <= max(sym.value for sym in fast_callees):
                problems.append(
                    f"{SLOW_EXECUTOR} ({slow_sym.value:#x}) precedes fast-mode hot callees"
                )

    return ElfLayoutReport(
        binary=binary,
        hot_section=hot,
        text_section=text,
        orphan_sections=orphans,
        fast_executor=fast_sym,
        slow_executor=slow_sym,
        hot_symbols=hot_symbols,
        problems=tuple(problems),
    )


def render(report: ElfLayoutReport) -> str:
    lines = [f"elf binary {report.binary}: {len(report.hot_symbols)} hot functions"]
    if report.hot_section is not None:
        sec = report.hot_section
        lines.append(
            f"  {sec.name}: addr={sec.sh_addr:#x} size={sec.sh_size:#x} "
            f"align={sec.sh_addralign} (mod 4 KiB = {sec.sh_addr % REQUIRED_ALIGN:#x})"
        )
    if report.text_section is not None:
        sec = report.text_section
        lines.append(f"  {sec.name}: addr={sec.sh_addr:#x} size={sec.sh_size:#x}")
    for label, sym in (("fast executor", report.fast_executor),
                       ("slow executor", report.slow_executor)):
        if sym is not None:
            lines.append(
                f"  {label}: {sym.canonical} at {sym.value:#x} size={sym.size:#x} "
                f"(mod 64 = {sym.value % 64:#x})"
            )
    for problem in report.problems:
        lines.append(f"  error: {problem}")
    return "\n".join(lines)


def as_json(report: ElfLayoutReport) -> dict:
    return {
        "binary": str(report.binary),
        "ok": report.ok,
        "hot_section": None if report.hot_section is None else {
            "name": report.hot_section.name,
            "addr": report.hot_section.sh_addr,
            "size": report.hot_section.sh_size,
            "align": report.hot_section.sh_addralign,
            "flags": report.hot_section.sh_flags,
        },
        "text_section": None if report.text_section is None else {
            "name": report.text_section.name,
            "addr": report.text_section.sh_addr,
            "size": report.text_section.sh_size,
        },
        "orphan_sections": list(report.orphan_sections),
        "fast_executor": None if report.fast_executor is None else {
            "name": report.fast_executor.name,
            "canonical": report.fast_executor.canonical,
            "value": report.fast_executor.value,
            "size": report.fast_executor.size,
        },
        "slow_executor": None if report.slow_executor is None else {
            "name": report.slow_executor.name,
            "canonical": report.slow_executor.canonical,
            "value": report.slow_executor.value,
            "size": report.slow_executor.size,
        },
        "hot_symbols": [
            {"name": sym.name, "canonical": sym.canonical, "value": sym.value, "size": sym.size}
            for sym in report.hot_symbols
        ],
        "problems": list(report.problems),
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="python3 -m tools.benchmark.elf_layout_audit",
                                     description=__doc__.split("\n\n")[0])
    parser.add_argument("--binary", type=Path, required=True, help="Linux ELF qjs binary")
    parser.add_argument("--json", action="store_true", help="print JSON report")
    args = parser.parse_args(argv)
    try:
        report = audit_elf(args.binary.resolve())
    except (ElfLayoutError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    if args.json:
        print(json.dumps(as_json(report), indent=2))
    else:
        print(render(report))
    return 0 if report.ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
