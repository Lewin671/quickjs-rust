# T082 Stage A1 + Stage Lex: measurement and review evidence

Owned by [T082](../../T082-structural-ng-gap.md). Implementation lives on
`agent/t082-a1-lex/agy`; nothing here is merged. Every number below is local
`arm64` directional or a local `x86_64` cross-build disassembly, never an
acceptance gate: gates come only from `benchmarks/policies/`.

## Stage A1 + Stage Lex: first delivery and its two blockers (2026-12-11)

Implemented by the peer on `agent/t082-a1-lex/agy` as five commits atop
`8a536148` (A1 `a6fc0ac0`; Lex parts 1-4 `a0b5c5f0`, `54b0296e`, `0fb61ca6`,
`370ac9b9`). **Not merged.** Verified by the lead, then an independent review
by a different model than the implementer.

What holds. The lead re-measured the `x86_64` ASM pre-gate on its own
cross-build with the `build_cache.py` recipe: in `run_frame_dispatch::<false>`,
`drop_erased_header` call sites `27 -> 2`, size `14,876 -> 14,722`, `subq`
`152` unchanged, `(%rbp)` refs `230 -> 160` (beating the `<= 190` aim),
`%rbx`/`%r12` loop-carried writes preserved at `2`/`3`, and
`Vm::dispatch::<false>` byte-identical across all three revisions. Stage Lex
adds `0` on every ASM metric. Local arm64 directional, insns/iteration, net of
`empty.js`: `u-let` `504.7 -> 116.2`, `u-const` `807.7 -> 139.8`, `t-fn-let`
`504.7 -> 116.2`, `t-top-block` `5,233 -> 138.9`, `t-top-let`
`5,467 -> 579.5`. `u-let-closure` stays at `638` because that loop's closure
genuinely captures, which is the analysis correctly declining. The merge of A1
and Lex onto `main` is conflict-free and passes `./scripts/check.sh` (5,176
Test262 subset cases) and `./scripts/compare-qjs.sh`.

Blocker 1, correctness, from Lex part 2. `compute_preinit_non_tdz_slots` does
not count a **fused local receiver** as a read of a slot. The compiler fuses
`LoadLocal(slot); GetPropNamed` into `GetPropNamed` with
`cache.local_slot() == Some(slot)` (`compiler_values.rs:318-325`) and
`q[<literal>]` into `GetPropIndex` with the slot packed in the upper 32 bits
(`:341-349`); `observed_slot` (`binding_plan.rs:704-722`) lists neither, so a
slot read only that way is admitted as TDZ-unobservable and its `ClearLocal`
is dropped. `function f(){ q.length; let q = 'a'; }` throws `TypeError`
instead of `ReferenceError`, and a `switch` that reads `q` in a later case
**silently returns the previous iteration's value with no error at all**. Both
throw correctly at `8a536148`, so both are regressions.

The measurement lesson is as important as the defect: a `~14.5k`-file
`language/` Test262 differential against the base showed **zero** differences,
and the stage's own `2,486` unit tests and `65` Test262 cases missed it too.
A passing Test262 run is not evidence for this class of change.

Blocker 2, performance, from Lex part 4. `t-top.js` (top-level `var` only,
no lexical binding at all) costs `+19.6%`. Bisected per commit on local arm64,
insns/iteration: base `1496.7`, A1 `1480.1`, Lex1 `1483.0`, Lex2 `1481.1`,
Lex3 `1476.5`, **Lex4 `1766.5`**; the same commit buys `t-mix2`
`3288.8 -> 1633.1`. `QJS_PERF_COUNTERS=1` on `t-top` is identical across Lex4
(same `executed_ops`, same `dispatched_general_ops`), so no route changed and
no extra op ran: the cost is strictly more work on the same path. In
`try_captured_cell_load_slow` and `read_captured_number_inline`
(`vm/inline_data.rs`) the new clause calls `warm_captured_cell_core` *before*
testing `kind == Lexical`, so every plain `var` access pays that call and the
realm generation check and then falls through anyway. The repair is to gate
both sites on the cheap static `realm_lexical_mask` test first. This matters
beyond the repro: `broad/top_level_function_call` and `broad/global_read` are
top-level `var` cases, and `+19.6%` instructions would breach their `1.01`
per-case instruction gate.

## Repair round 1 and the lead's verification (2026-12-11)

Three repair commits from the peer (`ed092759`, `986ff146`, `00e52c60`) plus
one lead commit (`5e795254`). Branch head `5e795254`.

**Blocker 1 repaired structurally.** `ed092759` introduces
`bytecode/ir/slot_access.rs`: one `LocalSlotAccess` classification
(`InitStore` / `Clear` / `ObserveRead` / `ObserveWrite`) and
`Op::for_each_local_slot_access`, from which `compute_preinit_non_tdz_slots`,
`op_touches_local_slot` and `compute_readonly_received_upvalue_slots` are all
derived, so the three consumers cannot disagree. It classifies the fused
receivers on `GetPropNamed` (`cache.local_slot()`), `GetPropIndex`
(`decode_index_receiver`) and `SetPropNamed`. The lead's `5e795254` finished
the no-drift guarantee the commit message claimed: 23 arms still used
`{ .. }`, including `SetPropIndex` -- the dual of the very fusion that caused
the defect -- so every arm now binds its fields by name and a new
slot-bearing field fails to compile. The lead checked the two variants that
could plausibly already carry a slot: `EnumerateKeysCache` holds a layout
version, a validity dependency and a keys array keyed on the runtime
receiver, with no local slot, and `SetPropIndex` carries only an index and a
strictness flag, so nothing live was hiding behind the wildcards.

Verified by the lead across 17 read shapes, each run on the fixed head, the
base `8a536148` and QuickJS-NG: all three agree on every shape. That includes
both silent variants (`switch` reading a later case, `while` reading before
the declaration), which now throw `ReferenceError`, and the two positive
controls, which still return their values.

**Blocker 2 repaired, and it ended better than baseline.** `986ff146` gates
the `HAS_GLOBAL_ROOT` lexical cell paths on the static `realm_lexical_mask`,
and `00e52c60` adds a `HAS_REALM_LEXICALS` frame-header flag (bit `16`;
the lead confirmed bit `16` was free and that `flags` is a `u32` with no
16-bit masking) and outlines the lookup into one `#[inline(never)]`
`realm_lexical_cell`, so a plain `var` script skips the path on a single
register bit test.

Lead-measured, local arm64 directional, median of 3, net of `empty.js`,
insns/iteration:

| repro | base `8a536148` | before repair `370ac9b9` | after `5e795254` | NG | after/NG |
|---|---:|---:|---:|---:|---:|
| `u-var` | 118.4 | 111.8 | 116.8 | 235.2 | `0.50x` |
| `u-let` | 506.5 | 111.7 | **116.9** | 301.4 | **`0.39x`** |
| `u-let-closure` | 640.1 | 633.8 | 638.6 | 380.7 | `1.68x` |
| `u-const` | 809.5 | 134.8 | **140.2** | 346.6 | **`0.40x`** |
| `t-fn` | 118.3 | 111.7 | 116.7 | 235.2 | `0.50x` |
| `t-fn-let` | 506.4 | 111.8 | **116.9** | 336.5 | **`0.35x`** |
| `t-top` | 1,496.4 | 1,766.5 | **1,465.9** | 483.0 | `3.03x` |
| `t-top-let` | 5,467.5 | 574.6 | **604.6** | 379.5 | `1.59x` |
| `t-top-block` | 5,232.8 | 134.7 | **139.4** | 338.4 | **`0.41x`** |
| `t-mix1` | 4,631.7 | 717.7 | **650.8** | 387.4 | `1.68x` |
| `t-mix2` | 3,296.5 | 1,627.9 | **1,599.0** | 474.4 | `3.37x` |

`t-top` is `1,465.9` against a `1,496.4` baseline, so the regression is not
merely repaired but slightly reversed, and `t-mix2` improved further.
`u-let-closure` still costs `638`: that loop's closure genuinely captures, so
the per-iteration scope is required, and the remaining `1.68x` there is a
later stage's work, not a miss.

**Merged chain and its gates.** `lead/t082-a1-lex-integrate` carries
A `f569ef18` (`main`) -> B `98f66ead` (A1) -> C `57179023` (A1 + Lex). Both
merges were conflict-free. On C: `./scripts/check.sh` exit `0` with 5,176
Test262 subset cases, `./scripts/compare-qjs.sh` exit `0`. The lead re-ran the
`x86_64` ASM pre-gate on the merged chain and it reproduces exactly --
`run_frame_dispatch::<false>` `drop_erased_header` `27 -> 2`, size
`14,876 -> 14,722`, `subq` `152` held, `(%rbp)` `230 -> 160`, `%rbx`/`%r12`
`2`/`3` preserved, C identical to B on every metric, and
`Vm::dispatch::<false>` byte-identical across all three. The repair cost no
ASM headroom.

## iMac screen `20261211T191008Z-t082-a1lex-screen`

Six layouts at the v7 offsets `[0,16,32,240,512,1008]` x five pairs x all 86
policy cases, run as two transitions (A->B, B->C) so a breach is attributable
to one stage. Exit `0` after 8,715 s; the variant guard passed (`static_pass`,
the v7 offsets, three distinct variant sets).

Five pairs, not three, because `layout_rule.evaluate` raises
`layout verdict needs at least five pairs` below that. Note separately that
`screen.py` hardcodes `decision_evidence: false` **at every pair count** and
is serial-only, while policy v7 binds
`measurement_schedule = case-shards-v1/4`; `evaluate` therefore refuses a
screen packet outright (`measurement schedule mismatch: recalibration
required`). A screen can block a merge but can never grant one. The numbers
below are the v7 arithmetic applied descriptively; the formal verdict comes
from `layout_iteration` plus `layout_panel` at four workers.

**Composed A->C -- the merge that actually ships -- has exactly one reject.**

| | insn geomean | portfolio wall | development wall | rejects |
|---|---|---|---|---|
| A->B (A1) | 0.9917-0.9921 | 0.9635-0.9828 | 0.9664-0.9842 | 1 |
| B->C (Lex) | 0.9954-0.9961 | 0.9856-1.0108 | 0.9669-0.9921 | 1 |
| A->C composed | 0.9875-0.9878 | 0.9686-0.9874 | 0.9516-0.9697 | **1** |

No lane is over its ceiling in any layout on the composed chain. Composed
instruction wins: `development/diff/compare` 0.8608,
`development/graphlib/paths` 0.8852,
`external/jetstream3-js-subset/raytrace-public-class-fields` 0.9111,
`development/meriyah/parse` 0.9438. Only two of 86 cases exceed 1.01 on
composed instructions, and both are the same mechanism.

**The reject: `sentinel/heterogeneous_property_read`, Stage A1.** Instruction
median 1.0452-1.0454 and min above 1.045 in all six layouts, against a ceiling
of `max(1.01, 1.0008) = 1.0100` and a median hard cap of 1.03 -- a panel
instruction hard-cap reject in every layout, with the wall also over its
1.0268 band in all six. `external/sunspider-1.0/3d-raytrace` is 1.0169 on the
same mechanism (a control event, under the 1.03 cap). Reproduced on local
arm64: B/A `1.0339` on that case while `broad/property_read` *improved* to
0.9756.

Mechanism: A1 moved the named-get fast path from the store-into-destination
form (`get_hot_own_shared_into`, taking `dst: &mut Value`) to a by-value
`Option<Value>` form, which is what let it drop the `get_src_dst_mut` split
borrow and shrink `run_frame_dispatch`. The non-mono path now routes through a
new `#[inline(never)] CacheData::get_slow` that is a pure wrapper -- it builds
a stack temp, inits it to `undefined`, calls `get_slow_into` with
`&mut temp`, reloads, carries the temp's refcount/drop edge, and the caller
then does a second `store_slot`. Confirmed in the B disassembly. A three-shape
site is `Entries::SharedPoly`, so all three reads per iteration pay it.

**Not blocking: `broad/captured_read`, Stage Lex.** Wall 1.0431-1.0654 against
a 1.0422 band in all six layouts with instructions flat at 1.0000, so the
B->C leg rejects on persistence -- but composed under A->C it is 0/6 over
band (wall 0.9539-1.0405), because A1's win on that case absorbs it. The cost
is real and worth recovering: `run_frame_dispatch::<false>` is byte-identical
B->C, so the variants cannot reach it, and a per-symbol size diff of the two
x86 cross-builds shows every captured-cell helper grew --
`try_captured_cell_load_slow` +453, `initial_authoritative_slots` +523,
`try_fast_get_prop_captured` +110, `try_update_captured_number` +107,
`try_assign_captured_value` +95, plus a new 561-byte `realm_lexical_cell` and
seven more. The pattern is one `#[inline(always)]` predicate
(`can_write_lexical_cell`, and `warm_captured_cell_core`'s new disjunct)
replicated into every hot helper; a `var` capture never takes either branch,
so instructions stay flat while the surrounding code moves.

Ruled out, do not retry: the three eager
`let preinit_non_tdz = (… & bit) != 0;` bindings in `inline_data.rs` looked
like the tax. The lead rewrote all three to evaluate lazily inside the
disjunct, rebuilt and measured **no effect** (1.0000 on `captured_read`,
`capturing_closure_call` and `string_key_map_churn`); LLVM had already sunk
the load. Reverted. `Vm::dispatch::<false>` is byte-identical across A, B
and C.

`external/sunspider-1.0/bitops-bitwise-and` is 1.0193 on the B->C leg and
composes to 1.0095 -- within 0.0005 of the 1.01 ceiling, so it is the one
number that could turn the formal run into a reject.

Round-2 feedback to agy: `tmp/qjs-ng-gap/feedback-a1-lex-r2.md` in the
workspace.

## Round-2 repairs and measurement point D

Agy's two repairs, `35afeed7` (finding 1) and `6bdf12b7` (finding 2), merged
to `lead/t082-a1-lex-integrate` as D `c80b8170` (conflict-free;
`validate-agent-branch.sh` exit `0`). Both took the shape the feedback asked
for rather than a narrower one.

Finding 1: `CacheData::get_slow` and `get_hot_own_shared` are deleted. The
inline path is now `get_mono_own_shared` returning
`MonoOwnSharedGet::{Hit(Value), MonoMiss, NonMono}`, so a monomorphic hit
still travels by register and a non-monomorphic site routes to an outlined
`#[inline(never)] try_fast_get_named_non_mono_reg` that re-derives
`regs.get_src_dst_mut(src, dst)` inside its own frame and writes straight into
`dst_slot`. `get_slow_into_inline` takes the cold site metadata as a closure,
so `bytecode`/`site_name` are materialized only on the megamorphic and cold
paths -- which is why the monomorphic case came out *better* than before the
stage. Non-object heap and `This` receivers go to a `#[cold]`
`try_fast_get_named_other_op`.

Finding 2: the realm-lexical predicates are outlined into a new
`vm/inline_data_captured.rs` -- `can_write_lexical_cell_raw`,
`try_assign_lexical_cell_value`, `warm_captured_cell_core` and
`try_load_realm_lexical` are all `#[inline(never)]`, while
`FAST_CAPTURED_CELLS` and `read_captured_number_inline` stay inline.
`Vm::initial_authoritative_slots` splits its global-scope scan into an
outlined helper with the loop-invariant predicates hoisted.

**Lead verification at D, independent of agy's report.** Local arm64, median
of 5, whole-process retired instructions:

| case | B/A | C/B | D/C | **D/A** |
|---|---:|---:|---:|---:|
| `sentinel/heterogeneous_property_read` | 1.0339 | 1.0039 | 0.9644 | **1.0010** |
| `broad/property_read` | 0.9757 | 1.0000 | 0.9655 | **0.9419** |
| `broad/captured_read` | 1.0000 | 1.0066 | 0.9950 | 1.0016 |
| `sentinel/capturing_closure_call` | 0.9965 | 1.0046 | 0.9965 | 0.9977 |
| `sentinel/prototype_method_call` | 0.9931 | 1.0040 | 0.9902 | 0.9873 |
| `sentinel/string_key_map_churn` | 0.9954 | 1.0038 | 0.9972 | 0.9963 |

The blocking reject is gone and the Lex captured-cell tax is recovered.

Agy reported the two near-ceiling external cases as unavailable locally; they
are in fact in `target/benchmarks/external-cache/`, and the harness's own
`screen.resolve_cases` will bundle them. Measured that way, D/A:
`external/sunspider-1.0/3d-raytrace` **1.0105**,
`external/sunspider-1.0/bitops-bitwise-and` **1.0055**,
`external/kraken-1.1/json-stringify-tinderbox` 1.0065 (ceiling 1.0127). The
first two sit just above the 1.01 instruction ceiling and far below the 1.03
median hard cap, so they are control events for the six-layout panel to
resolve, not rejects. `broad/top_level_function_call` moved D/C `1.0112` but
is D/A `0.9984`, and the policy compares against A.

ASM pre-gate at D, lead's own tool, over the whole chain
(A `f569ef18` / B `98f66ead` / C `57179023` / D `c80b8170`):

| `run_frame_dispatch::<false>` | A | B | C | **D** | bound |
|---|---:|---:|---:|---:|---|
| size | 14,876 | 14,722 | 14,722 | **13,986** | -- |
| `subq` | 152 | 152 | 152 | **152** | `<= 152` |
| `(%rbp)` | 230 | 160 | 160 | **184** | `<= 230` |
| `drop_erased_header` | 27 | 2 | 2 | **2** | `<= 2` |
| `->rbx` / `->r12` | 2/3 | 2/3 | 2/3 | **2/3** | preserved |

All four hard bounds hold; D sheds another 736 bytes. `Vm::dispatch::<false>`
is byte-identical across all four revisions. The per-symbol gate is met with
room: every captured-cell helper is *below* B --
`try_fast_get_prop_captured` 2,956 -> 1,183, `try_fast_set_named_captured`
1,389 -> 577, `try_fast_get_method_named_captured` 1,280 -> 490,
`try_captured_cell_load_slow` 2,284 -> 1,681. The new large symbols
(`try_fast_get_named_other_op` 2,176, `try_fast_get_named_non_mono_reg` 1,682,
`captured::*`) are the intended outlines.

**Correctness, lead's own tests.** The nine TDZ shapes from round 1 (including
`q[0]`, `typeof q.x`, `q.x.y`, `new q.X()`, `class X extends q.Y`, the async
variant and two positive controls) agree across A, D and NG. Because finding
1 rewrote the named-get fast path, the lead added eight differential shapes it
had not covered: five-shape polymorphic own-data, same-register destination
(`dst == src`), prototype-chain reads with polymorphic receivers, megamorphic
(40 shapes), non-object heap receivers sharing one site
(Array/String/Function/Map/Set), a missing property through a polymorphic
site, prototype getters with polymorphic receivers, and a mid-loop shape
transition with `delete`. A, D and NG produce identical output line for line.

Gates at D: `./scripts/check.sh` exit `0` (5,176 Test262 subset cases),
`./scripts/compare-qjs.sh` exit `0`.

iMac rescreen `20261211T234816Z-t082-a1lex-rescreen` submitted: six layouts x
five pairs x 86 cases, the **single** transition A->D, since both round-1
rejects are repaired and one transition is the shipping question at half the
host time. Remote `command.sh` verified at 6,986 bytes with both full shas.
