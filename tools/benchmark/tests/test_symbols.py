"""Symbol-size diffing must never read a change in copy count as a size change.

A function can be emitted once per codegen unit. Collapsing those copies into
one name and summing them is what made a byte-identical function look like a
`1504 B` growth in T077 Stage 18, so these tests pin the behaviour that
prevents it rather than the convenience that caused it.
"""
from __future__ import annotations

import unittest

from tools.benchmark.symbols import parse_nm, render, size_diff, symbol_sizes


def nm(*rows: tuple[int, str, str]) -> str:
    return "\n".join(f"{address:016x} {kind} {name}" for address, kind, name in rows)


class ParseNmTests(unittest.TestCase):
    def test_codegen_unit_copies_stay_separate_sizes(self) -> None:
        """`.NNNN` is a copy disambiguator, not noise: keep the copies apart."""
        output = nm(
            (0x1000, "t", "_ZN3foo17h0123456789abcdefE.40"),
            (0x1100, "t", "_ZN3foo17h0123456789abcdefE.41"),
            (0x1200, "t", "_end"),
        )
        self.assertEqual(
            parse_nm(output),
            {"_ZN3foo17h0123456789abcdefE.40": (0x100,),
             "_ZN3foo17h0123456789abcdefE.41": (0x100,)},
        )

    def test_legacy_hash_suffix_collapses_but_copies_are_listed_not_summed(self) -> None:
        """The per-build hash must not split one function, and must not merge two."""
        output = nm(
            (0x1000, "t", "foo::h0123456789abcdef"),
            (0x1400, "t", "foo::hfedcba9876543210"),
            (0x1500, "t", "_end"),
        )
        self.assertEqual(parse_nm(output), {"foo": (0x100, 0x400)})

    def test_only_text_symbols_with_forward_progress_count(self) -> None:
        output = nm(
            (0x1000, "d", "data"),
            (0x1000, "T", "entry"),
            (0x1040, "t", "_end"),
        )
        self.assertEqual(parse_nm(output), {"entry": (0x40,)})


class SizeDiffTests(unittest.TestCase):
    def setUp(self) -> None:
        self.recorded: dict[str, dict[str, tuple[int, ...]]] = {}
        self._real = symbol_sizes

    def diff(self, before: dict, after: dict) -> list[tuple[str, int, int]]:
        import tools.benchmark.symbols as module
        original = module.symbol_sizes
        module.symbol_sizes = lambda path: {"base": before, "cand": after}[str(path)]
        try:
            return size_diff("base", "cand")  # type: ignore[arg-type]
        finally:
            module.symbol_sizes = original

    def test_a_lost_copy_is_labelled_as_duplication_not_as_shrinking(self) -> None:
        """The Stage 18 case: identical bytes, two copies then one."""
        rows = self.diff({"foo": (1504, 1504)}, {"foo": (1504,)})
        self.assertEqual(rows, [("foo  (x2 -> x1)", 3008, 1504)])
        self.assertIn("x2 -> x1", render(rows, 5))

    def test_equal_copy_count_reports_the_plain_name(self) -> None:
        rows = self.diff({"foo": (100,)}, {"foo": (140,)})
        self.assertEqual(rows, [("foo", 100, 140)])

    def test_identical_copy_tuples_are_not_reported(self) -> None:
        self.assertEqual(self.diff({"foo": (100, 100)}, {"foo": (100, 100)}), [])

    def test_a_resized_copy_is_reported_even_at_an_unchanged_total(self) -> None:
        """Summing would hide this entirely: 100+300 and 200+200 both total 400."""
        rows = self.diff({"foo": (100, 300)}, {"foo": (200, 200)})
        self.assertEqual(rows, [("foo", 400, 400)])


if __name__ == "__main__":
    unittest.main()
