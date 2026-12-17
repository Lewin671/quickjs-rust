"""Symbols, sizes and fake tool output shared by the layout tool tests.

Every engine symbol literal here is a real `rustc` v0 spelling copied from the
canonical 0.1.4 unified register VM release binary; the `_OLD` spellings change
the crate disambiguator hash to simulate an earlier build or version bump.
Inventing a spelling would test the decoder against itself rather than against
what rustc emits. The standard-library filler names are synthetic: only their
crate, uniqueness and 16-byte-aligned sizes matter to the code under test, and
they are generated with length-correct `v0` identifiers.

The fake binary is one section. `rows` lays the functions out consecutively
from `START`, and `tool_patch` reports `__text` as starting there with a size
that covers every function the fixture defines, so the last function has an
extent like any other. `__mh_execute_header` is emitted *before* the section:
it is not a function of `__text`, and a layout may not place anything by it.
"""

from __future__ import annotations

import subprocess
from pathlib import Path
from typing import Sequence
from unittest.mock import patch

from tools.benchmark import layout_pin

START = 0x100000000
# The Mach-O header symbol sits at the image base, before `__text`.
IMAGE_BASE = START - 0x1000

# Unified register VM fast-mode (`SLOW = false`) and slow-mode (`SLOW = true`)
# dispatch loop entries, plus their const-generic fallback spellings.
FAST_ENTRY = (
    "__RNvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm8dispatch"
    "23run_frame_dispatch_fast"
)
SLOW_ENTRY = (
    "__RNvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm8dispatch"
    "23run_frame_dispatch_slow"
)
SLOW_FALLBACK = (
    "__RINvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm8dispatch"
    "18run_frame_dispatchKb1_EB8_"
)
# Not an executor: a distinct VM helper in the same module tree that no target
# may conflate with `run_frame_dispatch_*`.
VM_DISPATCH_FAST = (
    "__RNvMs0_NtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vmNtB5_2Vm13dispatch_fast"
)
TRY_FAST_CALL_LOCAL = (
    "__RNvMNtNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm9unchecked"
    "16exec_frame_callsNtNtB4_10exec_frame7ExecCtx19try_fast_call_local"
)
TRY_FAST_CALL_GLOBAL = (
    "__RNvMNtNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm9unchecked"
    "16exec_frame_callsNtNtB4_10exec_frame7ExecCtx20try_fast_call_global"
)
TRY_FAST_CALL_PLAIN = (
    "__RNvMNtNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm9unchecked"
    "16exec_frame_callsNtNtB4_10exec_frame7ExecCtx19try_fast_call_plain"
)
TRY_FAST_CALL_RESOLVED = (
    "__RNvMNtNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm9unchecked"
    "16exec_frame_callsNtNtB4_10exec_frame7ExecCtx26try_fast_call_resolved_ool"
)
TRY_FAST_RETURN = (
    "__RNvMs2_NtNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm9unchecked"
    "10exec_frameNtB5_7ExecCtx15try_fast_return"
)
TRY_FAST_RETURN_TO_CALLER = (
    "__RNvMNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode11frame_stack"
    "NtNtB4_2vm2Vm25try_fast_return_to_caller"
)
TRY_FAST_GET_INDEX = (
    "__RINvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm12inline_props"
    "18try_fast_get_indexKb0_EB8_"
)
TRY_FAST_SET_INDEX = (
    "__RNvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm12inline_props"
    "18try_fast_set_index"
)
TRY_FAST_SET_NAMED = (
    "__RINvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm12inline_props"
    "18try_fast_set_namedKb0_EB8_"
)
TRY_FAST_GET_PROP = (
    "__RINvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm12inline_props"
    "17try_fast_get_propKb0_EB8_"
)
TRY_FUSED_GLOBAL_MATH = (
    "__RNvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm11inline_math"
    "29try_fused_global_math_in_regs"
)
TRY_GUARDED_MATH = (
    "__RNvNtNtNtCslWLIktyW4Qk_11qjs_runtime8bytecode2vm8dispatch"
    "24try_guarded_math_in_regs"
)
DIRECT_DENSE_INDEX_VALUE = (
    "__RNvMs5_NtNtCslWLIktyW4Qk_11qjs_runtime5value5arrayNtB5_8ArrayRef"
    "24direct_dense_index_value"
)
OWN_DATA_PROPERTY_READ = (
    "__RNvMNtNtNtCslWLIktyW4Qk_11qjs_runtime5value6object10slot_reads"
    "NtB4_9ObjectRef22own_data_property_read"
)
WRITE_EXISTING_OWN_DATA_PROPERTY = (
    "__RNvMNtNtNtCslWLIktyW4Qk_11qjs_runtime5value6object16named_properties"
    "NtB4_9ObjectRef32write_existing_own_data_property"
)
DROP_IN_PLACE = (
    "__RINvNtCs3jiI88Gf6x3_4core3ptr13drop_in_placeNtNtCslWLIktyW4Qk_11qjs_runtime"
    "5value5ValueEBK_"
)
# The linker appends this suffix to a duplicate of the same function, at an
# address of its own; nothing in a symbol table says which body runs.
DROP_IN_PLACE_DUPLICATE = DROP_IN_PLACE + ".3946"
CLONE = (
    "__RNvXs1_NtCslWLIktyW4Qk_11qjs_runtime5valueNtB5_5Value"
    "NtNtCs3jiI88Gf6x3_4core5clone5Clone5clone"
)

# Earlier build spellings: another crate disambiguator hash, simulating a
# version bump or feature-set change.
FAST_ENTRY_OLD = FAST_ENTRY.replace("CslWLIktyW4Qk_", "CscvRFTxyzId2_")
SLOW_ENTRY_OLD = SLOW_ENTRY.replace("CslWLIktyW4Qk_", "CscvRFTxyzId2_")
TRY_FAST_CALL_LOCAL_OLD = TRY_FAST_CALL_LOCAL.replace("CslWLIktyW4Qk_", "CscvRFTxyzId2_")
# A pinned callee the fixture binary deliberately omits (`dispatch_slow`):
# a rewrite drops its line and reports it.
ABSENT_CALLEE_OLD = (
    "__RNvMs0_NtNtCscvRFTxyzId2_11qjs_runtime8bytecode2vmNtB5_2Vm13dispatch_slow"
)
# A stale engine name that is not a target of any kind: a rewrite cannot tell
# where it belongs, so it has to refuse rather than drop it silently.
REMOVED_BY_LTO_OLD = (
    "__RNvNtNtNtCscvRFTxyzId2_11qjs_runtime8bytecode2vm8dispatch14removed_by_lto"
)

# Historical pre-T077 typed_loop v0 spellings retained for `test_layout_symbols`
# and the archived K0 `test_kernel_isolation` / `test_kernel_referents` unit tests.
WIDE_CLOSURE = (
    "__RNCINvNtNtNtCs93CNxA9ZQ5c_11qjs_runtime8bytecode10typed_loop7execute3run"
    "NtNtNtNtB8_10compact_fn4wide10loop_frame13WideLoopFrameEs_0Ba_"
)
INTERPRETER_CLOSURE = (
    "__RNCINvNtNtNtCs93CNxA9ZQ5c_11qjs_runtime8bytecode10typed_loop7execute"
    "3runNtNtB8_2vm2VmEs_0Ba_"
)
INTERPRETER_FALLBACK = (
    "__RINvNtNtNtCs93CNxA9ZQ5c_11qjs_runtime8bytecode10typed_loop7execute"
    "18try_run_typed_loopNtNtB6_2vm2VmEB8_"
)
CALL_LEAF = (
    "__RNvNtNtNtCs93CNxA9ZQ5c_11qjs_runtime8bytecode10typed_loop7execute9call_leaf"
)
WIDE_PLAIN_OLD = (
    "__RINvNtNtNtCscvRFTxyzId2_11qjs_runtime8bytecode10typed_loop7execute3run"
    "NtNtNtNtB6_10compact_fn4wide10loop_frame13WideLoopFrameEB8_"
)
INTERPRETER_PLAIN_OLD = (
    "__RINvNtNtNtCscvRFTxyzId2_11qjs_runtime8bytecode10typed_loop7execute3run"
    "NtNtB6_2vm2VmEB8_"
)
CALL_LEAF_OLD = (
    "__RNvNtNtNtCscvRFTxyzId2_11qjs_runtime8bytecode10typed_loop7execute9call_leaf"
)


def _std_name(index: int) -> str:
    name = f"f{index}"
    return f"__RNvNtCsg55jX0GwzBC_3std2io{len(name)}{name}"


def _std_name_of(name: str) -> str:
    return f"__RNvNtCsg55jX0GwzBC_3std2io{len(name)}{name}"


# Standard-library filler candidates: concrete functions in `std`, emitted
# once, 16-byte aligned.
STD = (
    (_std_name_of("page_worth"), 0x1000),
    (_std_name_of("half_page"), 0x800),
    (_std_name_of("quarter_page"), 0x400),
    (_std_name_of("eighth_page"), 0x200),
    (_std_name_of("sixteenth_page"), 0x100),
    *((_std_name(index), 0x10) for index in range(1200)),
)

# The Mach-O header is a `T` symbol before the section; it is not a function of
# `__text`, and the distance to `_main` is not a size to lay anything out by.
HEADER_NAME = "__mh_execute_header"
MAIN_NAME = "_main"
MAIN = (MAIN_NAME, 0x200)
EH_PERSONALITY = ("_rust_eh_personality", 0x40)

# Everything the engine fixture defines, in section order. Several optional
# callees (including `Vm::dispatch_slow`) are deliberately absent so tests
# cover absent optional callees. The executors are sized so their offsets
# modulo 4 KiB differ, and `_main` comes last.
ENGINE = (
    *STD,
    (FAST_ENTRY, 0x2B20),
    (SLOW_ENTRY, 0x29D0),
    (SLOW_FALLBACK, 0x400),
    (VM_DISPATCH_FAST, 0xC30),
    (TRY_FAST_CALL_LOCAL, 0x300),
    (TRY_FAST_CALL_GLOBAL, 0xAF0),
    (TRY_FAST_CALL_PLAIN, 0x360),
    (TRY_FAST_CALL_RESOLVED, 0x410),
    (TRY_FAST_RETURN, 0x320),
    (TRY_FAST_RETURN_TO_CALLER, 0xB80),
    (TRY_FAST_GET_INDEX, 0x400),
    (TRY_FAST_SET_INDEX, 0xB70),
    (TRY_FAST_SET_NAMED, 0x510),
    (TRY_FAST_GET_PROP, 0x520),
    (TRY_FUSED_GLOBAL_MATH, 0x7F0),
    (TRY_GUARDED_MATH, 0x550),
    (DIRECT_DENSE_INDEX_VALUE, 0x1C0),
    (OWN_DATA_PROPERTY_READ, 0x3E0),
    (WRITE_EXISTING_OWN_DATA_PROPERTY, 0x440),
    (DROP_IN_PLACE, 0xF0),
    (DROP_IN_PLACE_DUPLICATE, 0xF0),
    (CLONE, 0x100),
    EH_PERSONALITY,
    MAIN,
)
# The order file an earlier pin produced: the same engine names under an older
# crate hash, plus one pinned callee the fixture binary omits.
ENGINE_ORDER = (
    FAST_ENTRY_OLD,
    SLOW_ENTRY_OLD,
    TRY_FAST_CALL_LOCAL_OLD,
    ABSENT_CALLEE_OLD,
)

_EXTERNAL_KINDS = {MAIN_NAME: "T", "_rust_eh_personality": "T", HEADER_NAME: "T"}


def rows(entries: Sequence[tuple[str, int]], start: int = START,
         header: bool = True) -> list[tuple[int, str, str]]:
    """(address, nm type, name) rows for a fake binary."""
    built, address = [], start
    for name, size in entries:
        built.append((address, _EXTERNAL_KINDS.get(name, "t"), name))
        address += size
    if header:
        built.insert(0, (IMAGE_BASE, "T", HEADER_NAME))
    return built


def section_size(entries: Sequence[tuple[str, int]]) -> int:
    """The `__text` size that covers every function `entries` defines."""
    return sum(size for _, size in entries)


def nm_text(built: Sequence[tuple[int, str, str]]) -> str:
    """`nm` output for those rows, with non-text rows that must be ignored."""
    lines = ["                 U _CCRandomGenerateBytes",
             "0000000000000000 b _some_bss",
             "                 U __NSGetArgc"]
    lines += [f"{address:016x} {kind} {name}" for address, kind, name in built]
    return "\n".join(lines) + "\n"


def otool_text(start: int = START, size: int = 0x1000) -> str:
    """`otool -l` output naming the `__text` section's address and size."""
    return ("Load command 1\n"
            "      cmd LC_SEGMENT_64\n"
            "  sectname __text\n"
            "   segname __TEXT\n"
            f"      addr 0x{start:x}\n"
            f"      size 0x{size:x}\n")


def tool_patch(entries: Sequence[tuple[str, int]] = ENGINE, start: int = START):
    """Patches `layout_pin.subprocess.run` with the fake `otool` and `nm`."""
    listing = nm_text(rows(entries, start))
    section = otool_text(start, section_size(entries))

    def run(argv, **_kwargs):
        if argv[0] == "otool":
            return subprocess.CompletedProcess(argv, 0, stdout=section, stderr="")
        if argv[0] == "nm":
            return subprocess.CompletedProcess(argv, 0, stdout=listing, stderr="")
        raise AssertionError(f"unexpected command {argv}")

    return patch("tools.benchmark.layout_pin.subprocess.run", side_effect=run)


def read_symbols(entries: Sequence[tuple[str, int]] = ENGINE,
                 start: int = START) -> layout_pin.TextSymbols:
    """The fixture binary's `__text` symbols, read through the real parser."""
    with tool_patch(entries, start):
        return layout_pin.text_symbols(Path("qjs"))


def write_order(path: Path, lines: Sequence[str], header: Sequence[str] = ()) -> Path:
    """An order file whose body is `lines`, after any `header` comment lines."""
    comments = list(header) or ["# Hot functions first, hottest first. Generated by "
                                "`python3 -m tools.benchmark.order_file`; regenerate after "
                                "large changes."]
    path.write_text("".join(f"{line}\n" for line in comments)
                    + "".join(f"{line}\n" for line in lines), encoding="utf-8")
    return path
