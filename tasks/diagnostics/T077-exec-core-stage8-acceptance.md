# T077 execution-core Stage 8 acceptance

Lead decision (2026-12-05): **accepted as a payoff stage** and integrated on `main`, but it is a thin
stage: two of its three sub-steps were measured, rejected and reverted, and only S8.3 shipped.
Measured candidate runtime `7613b6b8` on `agent/t077-exec-core-s8/agy`; later branch commits add only
receipts, the resume block and this record. Preceding milestone: `main` `c4a04317` (Stage 7).
[Proposal, lead amendments and receipts](../proposals/T077-exec-core-stage8.md),
[attribution](T077-stage8-attribution/README.md).

Stage 8 is the first stage under the `unsafe` policy the user authorized on 2026-12-04. **It ships no
`unsafe`:** the one sub-step that used it was measured and found to cost more than it saved.
`crates/qjs-runtime` still contains zero `unsafe`.

What shipped, all safe Rust:
- **S8.3:** the out-of-line call/return path is streamlined — the general tails of
  `call_with_discard` / `call_resolved_with_discard` move into their own functions,
  `try_fast_direct_leaf_call`, `classify_borrowed_received_upvalue` and `push_borrowed_leaf_frame`
  become `inline(always)` in release while staying `inline(never)` in debug (so recursion depth is
  preserved), `try_captured_cell_load` gains a `CLEAN_SIMPLE` fast prefix, `FrameStorage::pop_frame`
  drops a `Value::Function` callee inline, and the hot heap-slot copy helpers build the new value
  first and then drop the old one behind a single `is_primitive()` test. `store_null_slot` and its
  cold half are deleted, folded into the two copy helpers. Zero edits to `vm.rs` or the `'dispatch`
  header.

## History before acceptance

The lead amended the frozen proposal with eight amendments. The three that decided the outcome:

- **Amendment 1 — the register stack can move.** The proposal's branded-frame design did not address
  that `FrameStorage` lives on `RuntimeServices::active_storage` and a nested call can push frames and
  **reallocate** the backing `Vec`; today the borrow checker is what forces flush/reload at segment
  boundaries, so a raw pointer or `get_unchecked` slice held across such a point would be dangling —
  undefined behaviour, not a wrong value. The implementation handled this structurally: an invariant
  rank-2 `'brand` lifetime made Rust statically reject any branded handle escaping past the segment
  boundary, every operation inside `'dispatch` that can push a frame, grow storage, call into JS, run a
  getter/setter/Proxy trap, resume a generator or unwind was inventoried and shown to exit the branded
  segment first, and `debug_assert!`s pinned the storage base pointer and length across the scope. The
  design was sound; it was reverted for cost, not for safety.
- **Amendment 4 — S8.1 must earn the `unsafe`**: below about 1.5% measured development-lane saving, it
  reverts. It measured **negative**.
- **Amendment 8** — `unsafe` only inside `verified_code.rs`, nowhere else.

### S8.1 (`VerifiedCode`, verifier-proven unchecked indexing) — reverted

The only sub-step that used `unsafe`. It worked as designed and made the binary smaller and cleaner:
`panic_bounds_check` in `dispatch::<false>` fell 97 → 14, indirect jumps 19 → 2, and the function
shrank 20,040 B → 13,632 B. It was still slower, because the per-instruction bookkeeping the branded
cursor needs (a `FetchStep` sentinel check, recomputing `pc * 12`, segment-entry guards) costs more
than the bounds checks it removes:
- initial `1f80add6`, job `20261205T032714Z`: development +9.31% instructions, +9.03% wall;
- repair `e8f0ba50`, job `20261205T035535Z`: development **+4.95% instructions, +3.12% wall**, with
  all ten development cases between +3.27% and +7.22%;
- compile-time cost (Amendment 3): `dev/meriyah/parse` +5.28% instructions, +3.44% wall. The verifier
  runs on every compiled body, including every direct `eval` and `new Function`.

Reverted in `592936a9` under Amendment 4. Its evidence stands: 20,000 verifier-fuzzer seeds in debug,
release and under ASan; the adversarial malformed-`RegInst` rejection tests passing in release as
Amendment 2 required; and Miri with `-Zmiri-strict-provenance -Zmiri-tree-borrows
-Zmiri-symbolic-alignment-check` passing 6/6, including a case that re-enters the branded scope after a
simulated storage growth. **Conclusion for later stages: verifier-proven unchecked indexing is not
where the remaining gap is.** Do not re-propose it without first making the fetch cursor free.

### S8.2 (dictionary-mode `GlobalBindingCache`) — reverted

This was meant to address `broad/global_read` under the assumption that `globalThis` held more than
`DICTIONARY_WIDTH = 128` builtins and was therefore permanently in dictionary mode. It improved
`global_read` on its first attempt but regressed two other targets:
- initial `48094ee7`, job `20261205T041205Z`: `global_read` 0.8970, `captured_read` 0.9790, but
  `bitops-bitwise-and` **1.1366** and `math-partial-sums` **1.0754**; seven targets 1.0097 together;
- repair `349a6bca`, job `20261205T042345Z`: `global_read` 0.9787, `bitops-bitwise-and` still
  **1.1059**, `math-partial-sums` **1.0454**; seven targets **1.0150**, worse than the first attempt.

Reverted in `9780b942` after its one repair round.

**Root-cause correction (Stage 10 attribution, job `20261205T151214Z-t077-s10-main-profile`):**
both premises of the original Stage 8 S8.2 diagnosis were wrong:
1. A fresh `Runtime::new()` starts `globalThis` with **65** own properties (`< DICTIONARY_WIDTH = 128`)
   in **shared ordinary layout mode** (`!global_object.with_named(|s| s.is_dictionary())`), not
   dictionary mode. Both `GlobalBindingCache::fast_layout_id` (shared-layout fast fields for own
   data properties defined without a `realm.bindings` cell, e.g. `Object.defineProperty(globalThis, ...)`)
   and `load_prop_cache_cold` (`GlobalLoadEntry::GlobalObjectProp`, hit for those same properties
   after `globalThis` enters dictionary mode via `delete` or `>= 128` own properties, and for
   properties inherited from `globalThis`'s prototype chain) are live and reachable by real JS
   programs, verified by unit test
   `global_binding_cache_fast_layout_and_dictionary_cold_paths_are_both_live`.
2. `broad/global_read` does **not** use `GlobalBindingCache` in its hot loop (`glob_op = 7` total
   across the run): `broadGlobalOne` is lowered as a `received_upvalue` local and its hot loop spends
   49% of its wall time in `try_binary_miss -> try_binary_slow -> read_captured_number_inline`, not
   in `GlobalBindingCache`. Across all 86 selection cases, both `fast_layout_id` and
   `load_prop_cache_cold` record zero hits because every case uses declared globals, `globalThis.x = ...`
   assignments (which sync into `realm.bindings` via `prop_ops.rs`), or standard builtins registered
   in `realm.bindings` (`GlobalLoadEntry::RealmCell`). S8.2's `global_read` movement was therefore
   secondary code-layout/cache movement rather than dictionary-global caching.

### S8.3 — kept, after one repair

- initial `8b711e26`, job `20261205T043549Z`: 16 targets 0.9790 instructions / 0.9718 wall, but the
  Amendment 5 control `array_write` regressed to **1.1034 wall** at 1.0029 instructions — removing
  `#[cold]` from the slot-drop helpers let LLVM reorder the primitive branch.
- repair `1fa1056e`, job `20261205T044536Z`: `#[cold]` restored on `store_*_drop_cold` /
  `clear_slot_drop_cold`. 16 targets **0.9855** instructions / **0.9759** wall; the five controls
  1.0000 instructions / 0.9974 wall, with `array_write` back to 1.0000 / 0.9716.
- `7613b6b8` then fixed a 6-frame debug recursion-depth loss on `forEach`/`map`/`reduce`, turning it
  into a 55–60 frame gain, by keeping the new fallback functions `inline(always)` in debug.

### Measurement-infrastructure note

From job `20261205T032714Z` onward, `tools.benchmark.cycle_trust` flagged the iMac's cycle counter as no
longer tracking wall clock and reported `cycles = n/a`. Every sub-step decision after that point was made
on instructions plus wall time. Wall time is the standing promotion metric, so the decisions stand, but
the counter needs its own repair before a stage relies on cycle screens again.

### Independent review

An independent review of `c4a04317..7613b6b8` by a different model found **no defects** and nothing to
block the merge. It verified the one change the lead flagged as unproven — the `try_captured_cell_load`
fast prefix drops four conditions in release and keeps them only as a `debug_assert!` — with a cleaner
argument than the lead's: `can_seed_slot_backed_call` (`function/call.rs:1163-1189`) rejects any function
whose body has a direct eval, a `with`, or a dynamic scope tree, as well as generators, async functions
and capturing closures, so every `CLEAN_SIMPLE` frame is a direct-leaf frame that cannot contain them. It
separately enumerated every writer of `binding_scope_raw` and showed the only one that installs a scope
calls `demote_clean_simple_to_cold()` first, and showed the scope cursor lives in `service.owner`, which a
`CLEAN_SIMPLE` frame never has. It re-ran the 349 compare-qjs fixtures 4-way as a candidate-vs-base diff,
the depth probe in both profiles, 25,149 Test262 tests across two subsets, and about 12,000 of its own
differential fuzz seeds, all with 0 differences; it added a `Rc`-strong-count matrix test for the rewritten
copy helpers and validated its own leak detector against a deliberately broken copy before trusting it. It
left one hardening item, recorded below, and did not re-run `check.sh`, the full Test262 scan, the author's
debug-stress suite or ASan.

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261205T055934Z-t077-s8-formal-b30` compares `7613b6b8` with `c4a04317` and QuickJS-NG. It was not
disturbed (light background activity in 1 sample), it is ready for unit gates, and no case is imprecise.

| Aggregate | Candidate/`c4a04317` | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9946** | 1.7897 |
| External (45) | **0.9957** | 1.1207 |
| Broad + sentinel (31) | **0.9843** | 1.3093 |
| Equal-case selection portfolio (86) | **0.9915** | — |

Stage 7's `array_index_of` regression is repaired: 1.042 → 0.9967. `global_read` stays regressed at
1.0116, because S8.2 was reverted.

Local regressions are reported here; they are not vetoes:
- kraken `json-parse-financial` 1.099;
- sunspider `access-nsieve` 1.035;
- kraken `ai-astar` 1.023;
- broad `empty_loop` 1.037 wall at 1.0000 instructions — a placement effect, not extra work.

## Held-out acceptance

Job `20261205T055938Z-t077-s8-heldout` ran six layouts × 30 pairs: 1,620 valid attempts and 0 heavy
samples (light background activity in 1 sample).
- Geomean of medians: **0.9976** wall (instructions 0.9948).
- Per layout: 0.9923–1.0016, with two layouts marginally above 1.
- Improved: esprima 0.983, d3-array 0.991, ramda 0.994, acorn 0.994, marked 0.997, decimal.js 0.996,
  crypto-js 0.998.
- Regressed (reported, not a veto): mustache 1.0135 wall at 0.9960 instructions, handlebars 1.0129 wall
  at 0.9982 instructions. Both retire fewer instructions than base, so both are placement.

The margin is thin on every lane. It is a real improvement by the stage rule, and it is honest to say the
stage bought far less than its plan predicted.

## Correctness

All checks below were run by the implementer at `7613b6b8` or `208955bf` as noted:
- `check.sh` at `208955bf`, including clippy under the new `unsafe` lints
  (`unsafe_op_in_unsafe_fn`, `clippy::undocumented_unsafe_blocks`, `clippy::missing_safety_doc`).
- A 0-warning `RUSTFLAGS="-D warnings"` release build.
- `compare-qjs.sh`: 349/349 4-way (debug/release × default and `QJS_DISABLE_IC=1`) at `1fa1056e`, plus
  release and ASan-release 349/349 at `7613b6b8`.
- The complete configured Test262 `--all --engine both`: 42,672/42,672, 0 actionable gaps, 0 failures;
  counts unchanged from `main`, so no burndown entry.
- The depth probe: 28/28 vs `c4a04317`, 0 lost depth, with debug `forEach` 900→958, `map` 875→930,
  `reduce` 908→968.
- Dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, with and
  without `QJS_FORCE_EVAL_EXPOSURE=1`): 2,387/2,387 each.
- Binding fuzz (4 × 100 seeds × 6 modes): 260 MATCH, 140 PRE, 0 CHANGED, 0 failures. The Stage 4–7
  reviewer fuzzers (`fuzz`, `fuzzcall`, `fuzzic`, `fuzzarith`, `fuzzcb`, `recfuzz`): 0 diffs, 0 crashes.
- ASan: the `qjs-runtime` suite 2,387/2,387 clean at `1fa1056e`; an ASan release binary clean on
  compare-qjs, the depth probe and the reviewer fuzzers at `7613b6b8`.
- Miri and ASan coverage limits, as Amendment 7 required: Miri cannot run full-realm JS evaluation
  (too slow and stack-heavy) and only covered the isolated `verified_code` suite before S8.1's revert;
  ASan cannot carry the full Test262 scan or 10,000-seed fuzz runs, and does not detect Rust aliasing or
  provenance UB. With zero `unsafe` in the shipped runtime, both limits are vacuous for this stage.

Independently re-run by the reviewer at `7613b6b8` vs `c4a04317`: the revert audit, the zero-`unsafe`
check, the depth probe in both profiles, the 349 fixtures 4-way as a candidate-vs-base diff, 9,034 debug
and 16,115 release Test262 tests, and its own fuzzers — 0 differences everywhere.

After the merge, the lead ran `compare-qjs` and the full `check.sh` on `main`.

Release x86_64 `dispatch::<false>` measures 20,110 B, within the 21,504 B budget; the frame stays at
`subq $440`; `panic_bounds_check` stays at 97 and indirect jumps fell 19 → 15.

Peak-RSS: the manifest's `peak_rss/bytes` lane, 30 blocks per role, 60/60 valid samples, gives
candidate/base **0.9880** (6.72 MB vs 6.80 MB median) — the candidate uses slightly less memory. This is
the `macos-arm64-release-v1` profile run on the lead's own machine, **not** the per-case development-lane
sweep that the Stage 6 and Stage 7 records report: `benchmarks/resources.json` pins the profile to arm64
and the lane refuses to run on the x86_64 iMac, and reproducing the per-case sweep needs the development
lane's fetch cache. The weaker evidence is acceptable here because RSS is a report rather than a veto when
all four aggregates improve, and because the shipped diff adds no data structure, no table sizing and no
per-body allocation at all — S8.1, the only sub-step that would have added a per-bytecode-body
`VerifiedCode`, was reverted.

## Noted for a later task, not Stage 8

- **`broad/global_read` hot path corrected (Stage 10).** Contrary to the original Stage 8 note,
  `globalThis` starts in shared ordinary layout mode (65 own properties, `< DICTIONARY_WIDTH = 128`),
  and `broad/global_read` does not consult `GlobalBindingCache` in its hot loop (`glob_op = 7`); it
  reads `broadGlobalOne` as a `received_upvalue` local through binary-slow / captured-cell loading
  (addressed in Stage 10 S10.3b).
- **Release backstop for the `CLEAN_SIMPLE` captured-cell invariant.** Addressed in Stage 10 S10.3a
  via the structural `FAST_CAPTURED_CELLS` frame header flag cleared on demotion and scope entry.
- **Unfinalized heap values.** The reviewer found that about 5–15% of its generated programs end with a
  heap value that is never finalized, byte-identical on `c4a04317` and `7613b6b8`. This is almost
  certainly reference cycles under `Rc`/`RefCell`, which the planned tracing GC is meant to collect. Not
  a Stage 8 regression; it needs its own triage.
- The pre-existing conformance items recorded under Stage 7 are still open.
