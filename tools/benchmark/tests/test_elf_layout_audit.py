"""Tests for the pure-Python ELF64 `.text.qjs_hot` layout audit."""

from __future__ import annotations

import contextlib
import io
import json
import struct
import tempfile
import unittest
from pathlib import Path

from tools.benchmark import elf_layout_audit as audit

FAST_SYM = (
    "_RNvNtNtNtCs2f0sRQfXLMo_11qjs_runtime8bytecode2vm8dispatch"
    "23run_frame_dispatch_fast"
)
SLOW_SYM = (
    "_RNvNtNtNtCs2f0sRQfXLMo_11qjs_runtime8bytecode2vm8dispatch"
    "23run_frame_dispatch_slow"
)
CALL_LOCAL_SYM = (
    "_RNvMNtNtNtNtCs2f0sRQfXLMo_11qjs_runtime8bytecode2vm9unchecked"
    "16exec_frame_callsNtNtB4_10exec_frame7ExecCtx19try_fast_call_local"
)
VM_DISPATCH_SLOW_SYM = (
    "_RNvMs0_NtNtCs2f0sRQfXLMo_11qjs_runtime8bytecode2vmNtB5_2Vm13dispatch_slow"
)


def _strtab(strings: list[str]) -> tuple[bytes, dict[str, int]]:
    buf = bytearray(b"\x00")
    offsets: dict[str, int] = {"": 0}
    for text in strings:
        if text in offsets:
            continue
        offsets[text] = len(buf)
        buf.extend(text.encode("utf-8") + b"\x00")
    return bytes(buf), offsets


def build_elf64(
    *,
    hot_addr: int = 0x10000,
    hot_size: int = 0x5000,
    hot_align: int = 4096,
    hot_flags: int = audit.SHF_ALLOC | audit.SHF_EXECINSTR,
    include_hot: bool = True,
    text_addr: int = 0x16000,
    text_size: int = 0x10000,
    orphan_names: tuple[str, ...] = (),
    symbols: list[tuple[str, str, int, int]] | None = None,
) -> bytes:
    """Assemble a minimal valid 64-bit little-endian ELF with section headers & `.symtab`."""
    section_names = [""]
    if include_hot:
        section_names.append(audit.HOT_SECTION)
    section_names.append(audit.TEXT_SECTION)
    section_names.extend(orphan_names)
    section_names.extend([".strtab", ".symtab", ".shstrtab"])
    shstrtab, sh_name_off = _strtab(section_names)
    sec_index = {name: i for i, name in enumerate(section_names)}

    if symbols is None:
        symbols = [
            (FAST_SYM, audit.HOT_SECTION, hot_addr, 0x2000),
            (CALL_LOCAL_SYM, audit.HOT_SECTION, hot_addr + 0x2000, 0x500),
            (SLOW_SYM, audit.HOT_SECTION, hot_addr + 0x2500, 0x2000),
            (VM_DISPATCH_SLOW_SYM, audit.HOT_SECTION, hot_addr + 0x4500, 0x500),
        ]

    strtab, sym_name_off = _strtab([name for name, _, _, _ in symbols])
    symtab = bytearray(struct.pack("<IBBHQQ", 0, 0, 0, 0, 0, 0))
    for name, sec_name, addr, size in symbols:
        symtab.extend(
            struct.pack(
                "<IBBHQQ",
                sym_name_off[name],
                (0 << 4) | audit.STT_FUNC,
                0,
                sec_index[sec_name],
                addr,
                size,
            )
        )

    header_size = 64
    strtab_off = header_size
    symtab_off = strtab_off + len(strtab)
    shstrtab_off = symtab_off + len(symtab)
    shoff = shstrtab_off + len(shstrtab)

    shdrs = bytearray()
    for name in section_names:
        if name == "":
            fields = (0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
        elif name == audit.HOT_SECTION:
            fields = (sh_name_off[name], 1, hot_flags, hot_addr, 0, hot_size, 0, 0, hot_align, 0)
        elif name == audit.TEXT_SECTION:
            fields = (
                sh_name_off[name], 1, audit.SHF_ALLOC | audit.SHF_EXECINSTR,
                text_addr, 0, text_size, 0, 0, 16, 0,
            )
        elif name in orphan_names:
            fields = (
                sh_name_off[name], 1, audit.SHF_ALLOC | audit.SHF_EXECINSTR,
                text_addr + text_size, 0, 0x40, 0, 0, 16, 0,
            )
        elif name == ".strtab":
            fields = (sh_name_off[name], 3, 0, 0, strtab_off, len(strtab), 0, 0, 1, 0)
        elif name == ".symtab":
            fields = (
                sh_name_off[name], audit.SHT_SYMTAB, 0, 0, symtab_off, len(symtab),
                sec_index[".strtab"], 1, 8, 24,
            )
        elif name == ".shstrtab":
            fields = (sh_name_off[name], 3, 0, 0, shstrtab_off, len(shstrtab), 0, 0, 1, 0)
        else:
            raise AssertionError(name)
        shdrs.extend(struct.pack("<IIQQQQIIQQ", *fields))

    e_ident = (
        audit.ELF_MAGIC
        + bytes([audit.ELFCLASS64, audit.ELFDATA2LSB, 1, 0])
        + b"\x00" * 8
    )
    ehdr = struct.pack(
        "<16sHHIQQQIHHHHHH",
        e_ident, 3, 62, 1, 0, 0, shoff, 0, header_size, 0, 0, 64,
        len(section_names), sec_index[".shstrtab"],
    )
    return ehdr + strtab + bytes(symtab) + shstrtab + bytes(shdrs)


class ElfLayoutAuditTests(unittest.TestCase):
    def _audit_bytes(self, blob: bytes) -> audit.ElfLayoutReport:
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "qjs"
            path.write_bytes(blob)
            return audit.audit_elf(path)

    def test_valid_hot_section_passes(self):
        report = self._audit_bytes(build_elf64())
        self.assertTrue(report.ok, report.problems)
        self.assertEqual(report.fast_executor.value, 0x10000)
        self.assertEqual(report.slow_executor.value, 0x12500)
        rendered = audit.render(report)
        self.assertIn(".text.qjs_hot", rendered)
        self.assertIn("mod 64 = 0x0", rendered)

    def test_fails_when_hot_section_missing(self):
        report = self._audit_bytes(build_elf64(include_hot=False, symbols=[]))
        self.assertFalse(report.ok)
        self.assertTrue(any("missing .text.qjs_hot" in p for p in report.problems))

    def test_fails_when_hot_section_misaligned_or_after_text(self):
        report = self._audit_bytes(build_elf64(hot_addr=0x10010, hot_align=16, text_addr=0x10000))
        self.assertFalse(report.ok)
        self.assertTrue(any("sh_addralign" in p for p in report.problems))
        self.assertTrue(any("not 4096-byte aligned" in p for p in report.problems))
        self.assertTrue(any("does not precede .text" in p for p in report.problems))

    def test_fails_when_orphan_section_remains(self):
        report = self._audit_bytes(build_elf64(orphan_names=(".qjs_hot.999_extra",)))
        self.assertFalse(report.ok)
        self.assertTrue(any("unmerged orphan hot sections" in p for p in report.problems))

    def test_fails_when_fast_executor_not_at_hot_section_start(self):
        report = self._audit_bytes(
            build_elf64(
                symbols=[
                    (CALL_LOCAL_SYM, audit.HOT_SECTION, 0x10000, 0x500),
                    (FAST_SYM, audit.HOT_SECTION, 0x10500, 0x2000),
                    (SLOW_SYM, audit.HOT_SECTION, 0x12500, 0x2000),
                ]
            )
        )
        self.assertFalse(report.ok)
        self.assertTrue(any("is not at .text.qjs_hot start" in p for p in report.problems))

    def test_fails_when_slow_executor_precedes_fast_callee(self):
        report = self._audit_bytes(
            build_elf64(
                symbols=[
                    (FAST_SYM, audit.HOT_SECTION, 0x10000, 0x2000),
                    (SLOW_SYM, audit.HOT_SECTION, 0x12000, 0x2000),
                    (CALL_LOCAL_SYM, audit.HOT_SECTION, 0x14000, 0x500),
                ]
            )
        )
        self.assertFalse(report.ok)
        self.assertTrue(any("precedes fast-mode hot callees" in p for p in report.problems))

    def test_fails_when_no_fast_callees_present(self):
        report = self._audit_bytes(
            build_elf64(
                symbols=[
                    (FAST_SYM, audit.HOT_SECTION, 0x10000, 0x2000),
                    (SLOW_SYM, audit.HOT_SECTION, 0x12000, 0x2000),
                ]
            )
        )
        self.assertFalse(report.ok)
        self.assertTrue(any("no fast-mode hot callees" in p for p in report.problems))

    def test_cli_json_and_exit_status(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "qjs"
            path.write_bytes(build_elf64())
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                status = audit.main(["--binary", str(path), "--json"])
            self.assertEqual(status, 0)
            payload = json.loads(out.getvalue())
            self.assertTrue(payload["ok"])
            self.assertEqual(payload["fast_executor"]["value"], 0x10000)


if __name__ == "__main__":
    unittest.main()
