"""Tests for the layout targets, selection, pinning and audit.

Two contracts these tests hold the implementation to:

* staleness is judged on the *raw* spelling, because that is what the linker
  resolves; a canonical match is a replacement to write, never proof the entry
  is live.
* two live definitions of one body at different addresses are ambiguous, and
  coalesced spellings at one address are unpinnable: neither is ever chosen
  silently.
"""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.benchmark import layout_pin
from tools.benchmark.tests import layout_fixtures as fx

EXECUTOR = layout_pin.FAST_EXECUTOR
SLOW_EXECUTOR = layout_pin.SLOW_EXECUTOR
CALL_LOCAL = layout_pin.CALLEES[1]
CALL_GLOBAL = layout_pin.CALLEES[2]
ABSENT_CALLEE = layout_pin.CALLEES[-1]  # `<Vm>::dispatch_slow`
TAIL_DROP = layout_pin.TAIL_CALLEES[1]


def slot_position(head, symbols, name):
    """The position `name` lands at, as the linker order would place it."""
    position = symbols.start
    for entry in head:
        if entry == name:
            return position
        position += symbols.sizes.get(entry, 0)
    raise AssertionError(f"{name} is not in the head")


def finding_for(symbols, role, target=None, listed=()):
    for finding in layout_pin.findings_for(symbols, listed):
        if finding.role == role and (target is None or finding.target == target):
            return finding
    raise AssertionError(f"{role} {target}")


class FillerTests(unittest.TestCase):
    sizes = {"__RNvNtCsg55jX0GwzBC_3std2io2f0": 0x40,
             "__RNvNtCsg55jX0GwzBC_3std2io2f1": 0x40,
             "__RNvNtCsg55jX0GwzBC_3std2io2f2": 0x40}
    counts = {name: 1 for name in sizes}
    generic = "__RINvNtCsg55jX0GwzBC_3std2rt15handle_rt_paniciE"

    def test_sums_exactly_and_uses_aligned_concrete_std_functions_only(self):
        picked = layout_pin.filler(self.sizes, self.counts, 0x80, set())
        self.assertEqual(sum(self.sizes[name] for name in picked), 0x80)
        self.assertEqual(len(picked), 2)
        with self.assertRaises(layout_pin.LayoutError):
            layout_pin.filler(self.sizes, self.counts, 0x20, set())
        with self.assertRaises(layout_pin.LayoutError):
            layout_pin.filler(dict(self.sizes, **{self.generic: 0x40}), self.counts,
                              0x40, set(list(self.sizes)[:3] + [self.generic]))
        doubled = dict(self.counts, **{list(self.sizes)[0]: 2})
        with self.assertRaises(layout_pin.LayoutError):
            layout_pin.filler(self.sizes, doubled, 0x40, set(list(self.sizes)[1:]))

    def test_a_pool_that_cannot_sum_fails_rather_than_guessing(self):
        unaligned = {"__RNvNtCsg55jX0GwzBC_3std2io2f0": 0x30}
        with self.assertRaises(layout_pin.LayoutError):
            layout_pin.filler(unaligned, {list(unaligned)[0]: 1}, 0x80, set())

    def test_an_excluded_name_is_absent_from_a_selection_that_still_succeeds(self):
        picked = layout_pin.filler(self.sizes, self.counts, 0x80, set())
        excluded = picked[0]
        alternative = layout_pin.filler(self.sizes, self.counts, 0x80, {excluded})
        self.assertNotIn(excluded, alternative)
        self.assertEqual(sum(self.sizes[name] for name in alternative), 0x80)
        with self.assertRaises(layout_pin.LayoutError):
            layout_pin.filler(self.sizes, self.counts, 0x80, set(self.sizes))

    def test_definition_crate_follows_impl_paths_without_searching_identifiers(self):
        module = "NtCsAlternate_3std2io"
        error = "NtNtCsAlternate_3std2io5Error"
        display = "NtNtCsCoreHash_4core3fmt7Display"
        cursor = "INtNtCsAlternate_3std2io6CursorjE"
        for parent in (module, f"Ms7_{module}{error}",
                       f"Xs7_{module}{error}{display}", f"Y{cursor}{display}"):
            self.assertEqual(layout_pin.definition_crate(f"__RNv{parent}1a"), "std")
        for malformed in ("__RNv", "__RNvC", "__RNvCsMissingTerminator3std",
                          "__RNvC99std", "__RNvN1C3std", "__RNvB0_"):
            self.assertIsNone(layout_pin.definition_crate(malformed))

    def test_a_workspace_instance_is_not_a_filler_candidate(self):
        workspace = "__RNvNtCsg55jX0GwzBC_3std2rt4workCsWorkspaceHash_11qjs_runtime"
        with self.assertRaises(layout_pin.LayoutError):
            layout_pin.filler({workspace: 0x70}, {workspace: 1}, 0x70, set())

    def test_slot_budget_keeps_a_recorded_slot_and_grows_a_smaller_one(self):
        self.assertEqual(layout_pin.slot_budget(0x200, 0x300), 0x300)
        self.assertEqual(layout_pin.slot_budget(0x310, 0x300), 0x500)
        self.assertEqual(layout_pin.slot_budget(0x200, None), 0x300)


class TextSymbolTests(unittest.TestCase):
    def test_reads_the_section_and_ignores_non_text_rows(self):
        symbols = fx.read_symbols()
        self.assertEqual(symbols.start, fx.START)
        self.assertEqual(symbols.size_of(fx.FAST_ENTRY), 0x2B20)
        self.assertEqual(symbols.size_of(fx.TRY_FAST_CALL_LOCAL), 0x300)
        self.assertIsNone(symbols.size_of("_some_bss"))
        self.assertIsNone(symbols.size_of("__NSGetArgc"))

    def test_the_mach_header_is_outside_the_section_and_not_a_candidate(self):
        symbols = fx.read_symbols()
        self.assertNotIn(fx.HEADER_NAME, symbols.names)
        self.assertIsNone(symbols.size_of(fx.HEADER_NAME))
        self.assertNotIn(fx.HEADER_NAME, symbols.counts)

    def test_the_last_function_has_the_section_size_as_its_extent(self):
        symbols = fx.read_symbols()
        last_name, last_size = fx.ENGINE[-1]
        self.assertEqual(last_name, fx.MAIN_NAME)
        self.assertEqual(symbols.size_of(last_name), last_size)
        self.assertEqual(symbols.address_of(last_name),
                         fx.START + fx.section_size(fx.ENGINE) - last_size)

    def test_spellings_that_share_an_address_are_all_unpinnable(self):
        entries = ((fx.TRY_FAST_CALL_LOCAL_OLD, 0), (fx.TRY_FAST_CALL_LOCAL, 0x300),
                   (fx.MAIN_NAME, 0x200))
        symbols = fx.read_symbols(entries)
        for name in (fx.TRY_FAST_CALL_LOCAL_OLD, fx.TRY_FAST_CALL_LOCAL):
            with self.subTest(name=name):
                self.assertIsNone(symbols.size_of(name))
                self.assertNotIn(name, symbols.sizes)
        finding = finding_for(symbols, "callee", CALL_LOCAL)
        self.assertFalse(finding.in_binary)
        self.assertEqual({entry.text for entry in finding.unpinnable},
                         {fx.TRY_FAST_CALL_LOCAL_OLD, fx.TRY_FAST_CALL_LOCAL})


class DefinitionTests(unittest.TestCase):
    def test_two_spellings_at_two_addresses_are_two_bodies(self):
        entries = fx.ENGINE + ((fx.FAST_ENTRY_OLD, 0x800),)
        symbols = fx.read_symbols(entries)
        matched = layout_pin.SymbolIndex(symbols.names).match(EXECUTOR)
        self.assertEqual({entry.text for entry in matched},
                         {fx.FAST_ENTRY, fx.FAST_ENTRY_OLD})
        selected, unselected = layout_pin.definitions(matched, symbols)
        self.assertEqual(len(selected), 2)
        self.assertEqual(unselected, ())

    def test_coalesced_spellings_are_one_unpinnable_address(self):
        entries = ((fx.CLONE, 0), (fx.CLONE + ".3946", 0x80), (fx.MAIN_NAME, 0x200))
        symbols = fx.read_symbols(entries)
        matched = layout_pin.SymbolIndex(symbols.names).match(layout_pin.TAIL_CALLEES[0])
        self.assertEqual(len(matched), 2)
        selected, unselected = layout_pin.definitions(matched, symbols)
        self.assertEqual(selected, ())
        self.assertEqual({entry.text for entry in unselected},
                         {fx.CLONE, fx.CLONE + ".3946"})


class FindingTests(unittest.TestCase):
    def test_executors_are_found_at_distinct_page_offsets(self):
        symbols = fx.read_symbols()
        fast = finding_for(symbols, "fast executor")
        self.assertEqual(fast.chosen.text, fx.FAST_ENTRY)
        self.assertFalse(fast.ambiguous)
        self.assertEqual(fast.address, symbols.address_of(fx.FAST_ENTRY))
        self.assertEqual(fast.size, 0x2B20)
        slow = finding_for(symbols, "slow executor")
        self.assertEqual(slow.chosen.text, fx.SLOW_ENTRY)
        self.assertEqual(slow.alternatives, (layout_pin.SLOW_EXECUTOR_FALLBACK,))
        self.assertNotEqual(fast.offset, slow.offset)

    def test_a_primary_executor_alone_is_not_a_failure(self):
        entries = tuple((name, size) for name, size in fx.ENGINE
                        if name != fx.SLOW_FALLBACK)
        symbols = fx.read_symbols(entries)
        layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40)
        self.assertEqual(finding_for(symbols, "slow executor").alternatives, ())

    def test_the_two_executor_roles_never_conflate_fast_and_slow_dispatch(self):
        symbols = fx.read_symbols()
        fast = finding_for(symbols, "fast executor")
        slow = finding_for(symbols, "slow executor")
        self.assertNotEqual(fast.target, slow.target)
        self.assertEqual(fast.target, layout_pin.FAST_EXECUTOR)
        self.assertEqual(slow.target, layout_pin.SLOW_EXECUTOR)
        self.assertIn(fx.VM_DISPATCH_FAST, symbols.names)

    def test_two_live_bodies_of_one_target_are_ambiguous(self):
        symbols = fx.read_symbols(fx.ENGINE + ((fx.FAST_ENTRY_OLD, 0x800),))
        fast = finding_for(symbols, "fast executor")
        self.assertTrue(fast.ambiguous)
        self.assertIsNone(fast.chosen)
        self.assertEqual(len(fast.addresses), 2)
        with self.assertRaises(layout_pin.LayoutError) as caught:
            layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40)
        self.assertIn("fast executor", str(caught.exception))

    def test_an_explicit_selection_resolves_ambiguity(self):
        symbols = fx.read_symbols(fx.ENGINE + ((fx.FAST_ENTRY_OLD, 0x800),))
        with patch.dict(layout_pin.SELECTED_SPELLINGS, {EXECUTOR: fx.FAST_ENTRY_OLD}):
            fast = finding_for(symbols, "fast executor")
            self.assertFalse(fast.ambiguous)
            self.assertEqual(fast.chosen.text, fx.FAST_ENTRY_OLD)
            layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40)
        with patch.dict(layout_pin.SELECTED_SPELLINGS, {EXECUTOR: "not_a_spelling"}):
            with self.assertRaises(layout_pin.LayoutError) as caught:
                layout_pin.findings_for(symbols, ())
            self.assertIn("which the binary does not define", str(caught.exception))

    def test_the_two_bodies_of_drop_in_place_make_it_unpinnable(self):
        symbols = fx.read_symbols()
        tail = finding_for(symbols, "tail callee", TAIL_DROP)
        self.assertTrue(tail.ambiguous)
        self.assertEqual([entry.text for entry in tail.binary],
                         [fx.DROP_IN_PLACE, fx.DROP_IN_PLACE_DUPLICATE])
        self.assertIsNone(tail.chosen)
        head = layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40)
        self.assertNotIn(fx.DROP_IN_PLACE, head)
        self.assertNotIn(fx.DROP_IN_PLACE_DUPLICATE, head)

    def test_a_callee_the_binary_lacks_is_reported_not_inferred(self):
        symbols = fx.read_symbols()
        absent = finding_for(symbols, "callee", ABSENT_CALLEE, listed=fx.ENGINE_ORDER)
        self.assertFalse(absent.in_binary)
        self.assertTrue(absent.listed)
        unlisted = finding_for(symbols, "callee", ABSENT_CALLEE)
        self.assertFalse(unlisted.listed)
        self.assertTrue(finding_for(symbols, "callee", CALL_LOCAL).in_binary)


class RequireTests(unittest.TestCase):
    def test_a_binary_without_the_executor_fails_even_when_the_order_file_names_it(self):
        entries = tuple((name, size) for name, size in fx.ENGINE if name != fx.FAST_ENTRY)
        symbols = fx.read_symbols(entries)
        with self.assertRaises(layout_pin.LayoutError) as caught:
            layout_pin.pin_head(fx.ENGINE_ORDER, symbols, offset=0x80, vm_offset=0x40)
        self.assertIn("fast executor", str(caught.exception))

    def test_an_executor_that_shares_an_address_cannot_be_pinned(self):
        entries = ((fx.FAST_ENTRY_OLD, 0), (fx.FAST_ENTRY, 0x2B20),
                   (fx.SLOW_ENTRY, 0x29D0), (fx.MAIN_NAME, 0x200))
        symbols = fx.read_symbols(entries)
        self.assertIsNone(symbols.size_of(fx.FAST_ENTRY))
        with self.assertRaises(layout_pin.LayoutError) as caught:
            layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40)
        self.assertIn("fast executor", str(caught.exception))

    def test_the_slow_executor_is_only_required_when_asked_for(self):
        entries = tuple((name, size) for name, size in fx.ENGINE
                        if name not in (fx.SLOW_ENTRY, fx.SLOW_FALLBACK))
        symbols = fx.read_symbols(entries)
        layout_pin.pin_head([], symbols, offset=0x80, vm_offset=None)
        with self.assertRaises(layout_pin.LayoutError) as caught:
            layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40)
        self.assertIn("slow executor", str(caught.exception))


class PinTests(unittest.TestCase):
    def test_head_places_the_executors_at_their_offsets(self):
        symbols = fx.read_symbols()
        head = layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40)
        self.assertEqual(slot_position(head, symbols, fx.SLOW_ENTRY) % 0x1000, 0x40)
        self.assertEqual(slot_position(head, symbols, fx.FAST_ENTRY) % 0x1000, 0x80)
        self.assertLess(head.index(fx.SLOW_ENTRY), head.index(fx.FAST_ENTRY))
        for name in head[:head.index(fx.SLOW_ENTRY)]:
            self.assertEqual(layout_pin.definition_crate(name), "std")

    def test_the_head_writes_only_names_the_binary_has(self):
        symbols = fx.read_symbols()
        head = layout_pin.pin_head(fx.ENGINE_ORDER, symbols, offset=0x80, vm_offset=0x40)
        for name in head:
            self.assertIn(name, symbols.sizes, name)
        self.assertNotIn(fx.ABSENT_CALLEE_OLD, head)
        self.assertNotIn(fx.FAST_ENTRY_OLD, head)
        self.assertNotIn(fx.DROP_IN_PLACE_DUPLICATE, head)

    def test_a_callee_slot_keeps_the_next_callee_in_place_when_it_shrinks(self):
        symbols = fx.read_symbols()
        next_callee = fx.TRY_FAST_CALL_GLOBAL
        budgets: dict[str, int] = {}
        head = layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40, budgets=budgets)
        where = slot_position(head, symbols, next_callee)
        self.assertEqual(budgets[fx.TRY_FAST_CALL_LOCAL],
                         layout_pin.slot_budget(symbols.size_of(fx.TRY_FAST_CALL_LOCAL),
                                                budgets.get(fx.TRY_FAST_CALL_LOCAL)))
        smaller = dict(symbols.sizes, **{fx.TRY_FAST_CALL_LOCAL: 0x180})
        shrunk = layout_pin.TextSymbols(symbols.start, symbols.names, symbols.addresses,
                                        smaller, symbols.counts)
        shrunk_head = layout_pin.pin_head([], shrunk, offset=0x80, vm_offset=0x40,
                                          budgets=budgets)
        self.assertEqual(budgets[fx.TRY_FAST_CALL_LOCAL], 0x400)
        self.assertEqual(slot_position(shrunk_head, shrunk, next_callee), where)

    def test_a_recorded_slot_larger_than_a_page_is_padded_in_full(self):
        symbols = fx.read_symbols()
        next_callee = fx.TRY_FAST_CALL_GLOBAL
        base = layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40,
                                   budgets={fx.TRY_FAST_CALL_LOCAL: 0x400})
        head = layout_pin.pin_head([], symbols, offset=0x80, vm_offset=0x40,
                                   budgets={fx.TRY_FAST_CALL_LOCAL: 0x3000})
        self.assertEqual(slot_position(head, symbols, next_callee)
                         - slot_position(base, symbols, next_callee), 0x3000 - 0x400)

    def test_pin_puts_the_head_before_the_rest_of_the_list(self):
        symbols = fx.read_symbols()
        body = [fx.MAIN_NAME, fx.TRY_FAST_CALL_LOCAL, fx.CLONE]
        pinned = layout_pin.pin(body, symbols, offset=0x80, vm_offset=0x40)
        self.assertLess(pinned.index(fx.FAST_ENTRY), pinned.index(fx.TRY_FAST_CALL_LOCAL))
        self.assertLess(pinned.index(fx.FAST_ENTRY), pinned.index(fx.CLONE))
        for line in body:
            self.assertEqual(pinned.count(line), 1)
        self.assertLess(pinned.index(fx.CLONE), pinned.index(fx.MAIN_NAME))


class OrderFileTests(unittest.TestCase):
    def test_audit_reads_the_whole_file_including_a_previous_pin_head(self):
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(
                Path(work) / "order", [fx.MAIN_NAME, fx.CLONE],
                header=["# pinned: fast executor at 0x80 mod 4 KiB "
                        "(python3 -m tools.benchmark.layout_pin), head 1",
                        fx.FAST_ENTRY_OLD])
            order_file = layout_pin.read_order(order)
            self.assertEqual(order_file.head_length, 1)
            self.assertEqual(order_file.head, (fx.FAST_ENTRY_OLD,))
            self.assertEqual(order_file.body, (fx.MAIN_NAME, fx.CLONE))
            with fx.tool_patch():
                report = layout_pin.audit(Path("qjs"), order)
        stale_names = [entry.name for entry in report.stale]
        self.assertIn(fx.FAST_ENTRY_OLD, stale_names)
        self.assertEqual([entry.replacement for entry in report.stale
                          if entry.name == fx.FAST_ENTRY_OLD], [fx.FAST_ENTRY])
        self.assertFalse(report.ok())

    def test_staleness_is_judged_on_the_raw_spelling_not_the_canonical_one(self):
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(Path(work) / "order", [fx.FAST_ENTRY_OLD])
            with fx.tool_patch():
                report = layout_pin.audit(Path("qjs"), order)
        stale = report.stale[0]
        self.assertEqual(stale.name, fx.FAST_ENTRY_OLD)
        self.assertEqual(stale.replacement, fx.FAST_ENTRY)
        self.assertTrue(stale.engine)
        self.assertEqual(report.slot("fast executor").chosen.text, fx.FAST_ENTRY)
        self.assertFalse(report.ok())
        self.assertTrue(any(fx.FAST_ENTRY_OLD in problem for problem in report.strict_problems()))

    def test_a_natural_order_of_every_name_is_current(self):
        entries = [name for name, _ in fx.ENGINE]
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(Path(work) / "order", entries)
            with fx.tool_patch():
                report = layout_pin.audit(Path("qjs"), order)
        self.assertEqual(report.stale, ())
        self.assertEqual(report.executor_problems(), ())
        self.assertEqual(report.strict_problems(), ())
        self.assertTrue(report.ok())
        problems = report.problems()
        self.assertTrue(any(ABSENT_CALLEE in problem for problem in problems))
        self.assertTrue(any("tail callee" in problem for problem in problems))
        self.assertTrue(all("fast executor" not in problem for problem in problems))

    def test_a_stale_budget_and_a_duplicate_entry_are_reported(self):
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(
                Path(work) / "order", [fx.MAIN_NAME, fx.MAIN_NAME],
                header=[f"# budget 0x100 {fx.FAST_ENTRY_OLD}",
                        f"# budget 0x100 {fx.TRY_FAST_CALL_LOCAL}"])
            with fx.tool_patch():
                report = layout_pin.audit(Path("qjs"), order)
        by_name = {entry.name: entry for entry in report.stale}
        self.assertIn(fx.FAST_ENTRY_OLD, by_name)
        self.assertIn(fx.TRY_FAST_CALL_LOCAL, by_name)
        self.assertEqual(by_name[fx.TRY_FAST_CALL_LOCAL].source, "budget")
        self.assertEqual(report.duplicates, (fx.MAIN_NAME,))
        self.assertFalse(report.ok())
        self.assertTrue(any("more than once" in problem
                            for problem in report.strict_problems()))

    def test_a_pin_is_byte_idempotent_and_reports_what_it_dropped(self):
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(Path(work) / "order", list(fx.ENGINE_ORDER))
            with fx.tool_patch():
                first = layout_pin.pin_order_file(order, Path("qjs"), 0x80, 0x40)
                once = order.read_text()
                layout_pin.pin_order_file(order, Path("qjs"), 0x80, 0x40)
            self.assertEqual(once, order.read_text())
            order_file = layout_pin.read_order(order)
            self.assertIn(fx.FAST_ENTRY, order_file.head)
            self.assertIn(fx.SLOW_ENTRY, order_file.head)
            self.assertNotIn(fx.FAST_ENTRY_OLD, order_file.head)
            self.assertNotIn(fx.FAST_ENTRY_OLD, order_file.body)
            self.assertNotIn(fx.ABSENT_CALLEE_OLD, order_file.symbols)
            self.assertTrue(any(fx.ABSENT_CALLEE_OLD in problem
                                for problem in first.problems()))
            self.assertIn(fx.TRY_FAST_CALL_LOCAL, order_file.symbols)

    def test_pin_order_file_refuses_a_binary_without_the_executor(self):
        entries = tuple((name, size) for name, size in fx.ENGINE if name != fx.FAST_ENTRY)
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(Path(work) / "order", list(fx.ENGINE_ORDER))
            original = order.read_text()
            with fx.tool_patch(entries):
                with self.assertRaises(layout_pin.LayoutError):
                    layout_pin.pin_order_file(order, Path("qjs"), 0x80, 0x40)
            self.assertEqual(order.read_text(), original)

    def test_pin_order_file_refuses_stale_unknown_unless_prune_missing(self):
        body = list(fx.ENGINE_ORDER) + [fx.REMOVED_BY_LTO_OLD]
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(Path(work) / "order", body)
            original = order.read_text()
            with fx.tool_patch():
                with self.assertRaises(layout_pin.LayoutError):
                    layout_pin.pin_order_file(order, Path("qjs"), 0x80, 0x40)
            self.assertEqual(order.read_text(), original)
            with fx.tool_patch():
                layout_pin.pin_order_file(order, Path("qjs"), 0x80, 0x40, prune_missing=True)
            self.assertNotIn(fx.REMOVED_BY_LTO_OLD, order.read_text())

    def test_executor_offsets_read_where_the_binary_put_them(self):
        symbols = fx.read_symbols()
        with fx.tool_patch():
            fast, slow = layout_pin.executor_offsets(Path("qjs"))
        self.assertEqual(fast, symbols.address_of(fx.FAST_ENTRY) % 0x1000)
        self.assertEqual(slow, symbols.address_of(fx.SLOW_ENTRY) % 0x1000)
        self.assertNotEqual(fast, slow)

    def test_preserve_offsets_reads_the_binary_and_rejects_explicit_offsets(self):
        symbols = fx.read_symbols()
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(Path(work) / "order", [])
            with fx.tool_patch():
                self.assertEqual(layout_pin.main(["--binary", "qjs", "--order", str(order),
                                                  "--preserve-offsets"]), 0)
            head = layout_pin.read_order(order).head
            self.assertEqual(slot_position(head, symbols, fx.FAST_ENTRY) % 0x1000,
                             symbols.address_of(fx.FAST_ENTRY) % 0x1000)
            with fx.tool_patch():
                self.assertEqual(layout_pin.main(["--binary", "qjs", "--order", str(order),
                                                  "--preserve-offsets", "--offset", "0x0"]), 1)


class ReportTests(unittest.TestCase):
    def test_summary_and_problems_are_deterministic(self):
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(Path(work) / "order", list(fx.ENGINE_ORDER))
            with fx.tool_patch():
                report = layout_pin.audit(Path("qjs"), order)
        self.assertEqual(report.summary(), report.summary())
        self.assertEqual(report.problems(), report.problems())
        self.assertIn(f"callees 16/{len(layout_pin.CALLEES)} in the binary", report.summary())
        self.assertEqual(report.ordered()[0].role, "fast executor")
        self.assertEqual(len(report.ordered()),
                         len(layout_pin.CALLEES) + len(layout_pin.TAIL_CALLEES) + 2)


class PreserveOptionalSlowExecutorTests(unittest.TestCase):
    def test_preserve_mode_does_not_enable_an_absent_slow_executor(self):
        entries = tuple((name, size) for name, size in fx.ENGINE
                        if name not in (fx.SLOW_ENTRY, fx.SLOW_FALLBACK))
        with tempfile.TemporaryDirectory() as work:
            order = fx.write_order(Path(work) / "order", [name for name, _ in entries])
            with fx.tool_patch(entries):
                self.assertEqual(layout_pin.main(["--binary", "qjs", "--order", str(order),
                                                  "--preserve-offsets"]), 0)
            self.assertNotIn("slow executor at", order.read_text())


if __name__ == "__main__":
    unittest.main()
