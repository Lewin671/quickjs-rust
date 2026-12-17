"""Tests for static hot-code section and macOS order-file layout invariants."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from tools.benchmark import layout_target_check as check


class LayoutTargetCheckTests(unittest.TestCase):
    def test_repository_hot_sections_and_targets_are_consistent(self):
        self.assertEqual(check.check_hot_sections(), [])
        self.assertEqual(check.check_layout_targets(), [])

    def test_repository_order_files_pass_check_all(self):
        self.assertEqual(check.check_all(), [])

    def test_rejects_duplicate_hot_section_annotations(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            src = root / "crates/qjs-runtime/src"
            src.mkdir(parents=True)
            (src / "a.rs").write_text(
                '#[unsafe(link_section = ".qjs_hot.000_dispatch_fast")]\n'
                '#[unsafe(link_section = ".qjs_hot.000_dispatch_fast")]\n',
                encoding="utf-8",
            )
            cli = root / "crates/qjs-cli"
            cli.mkdir(parents=True)
            (cli / "hot-sections-elf.ld").write_text(
                "SECTIONS { .text.qjs_hot : ALIGN(4096) { "
                "*(.qjs_hot.000_dispatch_fast) *(SORT(.qjs_hot.*)) } } "
                "INSERT BEFORE .text;\n",
                encoding="utf-8",
            )
            problems = check.check_hot_sections(root)
            self.assertTrue(any("duplicate hot section" in p for p in problems), problems)

    def test_rejects_order_file_with_legacy_symbols_or_mixed_hashes(self):
        fast = (
            "__RNvNtNtNtCs2f0sRQfXLMo_11qjs_runtime8bytecode2vm8dispatch"
            "23run_frame_dispatch_fast"
        )
        slow_other_hash = (
            "__RNvNtNtNtCs93CNxA9ZQ5c_11qjs_runtime8bytecode2vm8dispatch"
            "23run_frame_dispatch_slow"
        )
        legacy = (
            "__RNvNtNtNtCs2f0sRQfXLMo_11qjs_runtime8bytecode10typed_loop"
            "7execute9call_leaf"
        )
        with tempfile.TemporaryDirectory() as work:
            order = Path(work) / "hot-functions.order"
            order.write_text(
                "# pinned: fast executor at 0x400, slow executor at 0xc40 mod 4 KiB "
                "(python3 -m tools.benchmark.layout_pin), head 2\n"
                f"{fast}\n{slow_other_hash}\n{legacy}\n",
                encoding="utf-8",
            )
            problems = check.check_order_file(order)
            self.assertTrue(any("legacy 'typed_loop'" in p for p in problems), problems)
            self.assertTrue(any("mixes multiple qjs_runtime crate hashes" in p for p in problems), problems)


if __name__ == "__main__":
    unittest.main()
