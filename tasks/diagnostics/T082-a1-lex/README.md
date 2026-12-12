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

## Round-2 rescreen verdict: the arm64 fix did not hold on x86

`20261211T234816Z-t082-a1lex-rescreen` finished exit `0` after 4,549 s, both
transitions complete, `T082_GUARD ok`, light background activity in 2 samples
(below the disturbance threshold). Portfolio is a clear win:

| per layout offset | 0 | 16 | 32 | 240 | 512 | 1008 |
|---|---:|---:|---:|---:|---:|---:|
| geomean instructions | 0.9830 | 0.9826 | 0.9830 | 0.9828 | 0.9829 | 0.9828 |
| geomean wall | 0.9767 | 0.9747 | 0.9623 | 0.9697 | 0.9761 | 0.9702 |

Every lane ceiling holds in all six layouts (`broad`, `development`,
`external`, `sentinel`, `portfolio`, each `0/6` over). `3d-raytrace` is an
instruction control event at 1.0226 and the panel resolves it, because the
median stays under the 1.03 hard cap. `bitops-bitwise-and` did not even
register as an event.

**One case still rejects, the same one as round 1.**

```
sentinel/heterogeneous_property_read   (manifest: critical = true)
  insn median [1.0350 1.0351 1.0352 1.0352 1.0351 1.0352]
  insn min    [1.0349 1.0350 1.0351 1.0350 1.0350 1.0350]
  wall median [1.0575 1.1038 1.0717 1.0918 1.0859 1.1179]  band 1.0268
```

`min == median` to four digits in all six layouts: a deterministic +3.5%, and
it breaks both v7 rules independently (the `max(1.01, instruction_band)` floor
with the 1.03 median hard cap, and six-layout wall persistence).

x86 attribution across the two screens: A->A1 `1.0452`, A1->C (Stage Lex)
`1.0000`, A->D `1.0352`. Stage Lex is innocent; the round-2 repair recovered
1.0 of the 4.5 points. A1 alone is still worth keeping on x86 -- its own
portfolio is geomean instructions 0.992 and wall 0.978 -- so the case is a
repair target, not a reason to revert A1.

### The measurement trap this exposed

arm64, median of 7, `instructions retired`, same iteration count:

| | A `f569ef18` | A1 `98f66ead` | D `c80b8170` |
|---|---:|---:|---:|
| instructions | 3,745,006,141 | 3,871,730,732 | 3,748,267,068 |
| vs A | -- | 1.0338 | **1.00088** |

arm64 reports the case fixed; x86 reports 1.0352. The round-2 record above
accepted the arm64 number as evidence that finding 1 was closed. **It was
not.** For this case a local arm64 instruction count is not a pass signal,
and the only locally checkable gate is the x86 cross-build disassembly.

### Mechanism: the call takes more than six arguments

`run_frame_dispatch::<false>` makes exactly one call for the slow/non-mono
named read in every revision; what changed is its calling convention.

| | A `f569ef18` | A1 `98f66ead` | D `c80b8170` |
|---|---|---|---|
| callee | `CacheData::get_slow_into` | `CacheData::get_slow` (75 B wrapper) | `try_fast_get_named_non_mono_reg` (1,682 B) |
| source parameters | self + 5 | self + 5, via an `Option<Value>` round trip | 6 (`regs, meta, src, dst, clear_src, site`) |
| argument slots after LLVM | 6 | 6 | **8** |
| stack arguments | **0** | 0 | **2** (`pushq %rax`, `pushq %r11`) |

Both prologues save the same registers (rbp/r15/r14/r13/r12/rbx + rax), so
outlining is not the cost, and the *source* arity is not the cost either:
`Reg`, `FrameMeta` (a `&FastFrame`) and `&mut RegWindow` are all one word in
release, so the helper declares six one-word parameters. The cost is that
LLVM's interprocedural **argument promotion** replaces pointer parameters with
the scalars loaded from them, and the promoted total is **eight**. The callee
reloads the two that did not fit -- `movl 0x18(%rbp), %eax` is a *32-bit*
stack argument, which no declared parameter is, so it is a promoted field --
and then re-derives the register pair it was handed indirectly
(`movq (%rdi,%r8,8), %r15`, `movq (%rdi,%rcx,8), %rbx`) plus `as_object`.
That is ~12-14 instructions per named read; three reads per iteration against
a ~974-instruction loop body gives the +3.5% measured.

So the lever is not "declare at most six parameters" -- D already does -- but
"keep the promoted total at six". `CacheData::get_slow_into` is the shape that
already holds: six slots, every one of them either a pointer used as a pointer
or a scalar, so promotion has nothing left to invent, and it has other callers
that keep it stable.

AArch64 passes eight integer arguments in registers, so the pushes and
reloads do not exist and only the register-window re-derivation remains
(~3 instructions, ~0.1%) -- which is precisely the arm64 1.00088. The same
source, one ABI that spills and one that does not.

### Round-3 prescription

The non-monomorphic named read must reach `CacheData::get_slow_into` with at
most six register arguments and **zero stack arguments**, with
`(obj_ref, dst_slot)`, the same-register fallback and `as_object` resolved by
the caller -- the shape A already had. `clear_src` and the `assign_dst`
counter stay in the caller after the call returns rather than becoming
parameters. A1's drop collapse must survive: `drop_erased_header` call sites
stay `<= 2`, and the `Option<Value>` round trip must not come back for the
monomorphic path either. `(%rbp)` has headroom for moving the resolution back
into the caller (A 230 at the ceiling, D 184); size `< 14,880 B` and
`subq <= 152` do not.

The source shape is the implementer's call; the gate is the disassembly, and
the one thing that must not appear is a seventh argument. Brief:
`tmp/qjs-ng-gap/feedback-a1-lex-r3.md` (outside the repo).

## Round 3: the arity repair, verified at the merge point

Owner commit `f576492f` on `agent/t082-a1-lex/agy` (`+86 / -237` lines, two
files), merged to `lead/t082-a1-lex-integrate` as `2c1beb28`.

The shape: `(obj_ref, dst_slot)` is resolved in the caller again, `src == dst`
is outlined to a three-argument `try_fast_get_named_same_reg(slot, meta,
site)`, and `MonoOwnSharedGet::NonMono` calls
`CacheData::get_slow_into(domain, Some(meta.bytecode()), Some(site.name),
receiver, dst_slot)` directly -- base A's shape. Non-object heap receivers go
straight to `fast_get_named_non_object_into`. `.length` and
`MonoOwnSharedGet::Hit` stay inline in registers with a tail-merged
`store_slot`, so `a6fc0ac0`'s drop collapse survives. Deleted:
`try_fast_get_named_non_mono_reg`, `try_fast_get_named_non_mono_same_reg`,
`try_fast_get_named_other_op`, `CacheData::get_slow_into_inline` and the lazy
`cold_site` closure -- `get_slow_into` is back to its A signature.

**Lead's own pre-gate**, one tool over all four x86_64 cross-builds:

| `run_frame_dispatch::<false>` | A | A1 | D | **r3 `f576492f`** | bound |
|---|---:|---:|---:|---:|---|
| size | 14,876 | 14,722 | 13,986 | **14,578** | `< 14,880` |
| `subq` | 152 | 152 | 152 | **152** | `<= 152` |
| `(%rbp)` | 230 | 160 | 184 | **150** | `<= 230` |
| `drop_erased_header` | 27 | 2 | 2 | **2** | `<= 2` |
| `->rbx` / `->r12` | 2/3 | 2/3 | 2/3 | **2/3** | preserved |
| `pushq` at the slow-read call | 0 | 0 | **2** | **0** | 0 |

`(%rbp)` is lower than at any earlier point in the chain, so the repair buys
*less* layout sensitivity, not more. `Vm::dispatch::<false>` stays 4,384 B at
all four revisions. The call site is A's again:

```asm
movl %r11d, %r14d ; addq $0x10, %rdi ; movl 0x10(%rax), %ecx
movq -0x60(%rbp), %rax ; movq 0x28(%rax), %rsi
callq <CacheData::get_slow_into>      ; five setup instructions, zero pushq
```

Borrow and semantic review: `RegWindow::get_src_dst_mut` returns `None` only
when `src == dst`, so the new unconditional `clear_reg = Some(obj_reg)` in the
`Some` arm is exactly the old `clear_src = obj_reg != dst`; `This` takes its
receiver from `meta`, not `regs`, so there is no split borrow; and the
same-register path is A's, which is why it cannot regress against the baseline
the policy compares to (a polymorphic `x = x.foo` falls back to the general op
there, as in A).

**Targeted x86 probe** `20261212T013947Z-t082-a1lex-probe3`, exit `0` after
**268 s** -- natural layout, five pairs, seven cases, built with the v7 recipe
from `git archive` of each revision. A -> `2c1beb28`:

| case | instructions | wall |
|---|---:|---:|
| `sentinel/heterogeneous_property_read` | **0.9557** | 0.9164 |
| `broad/property_read` | 0.9333 | 0.8737 |
| `broad/property_dynamic_read` | 0.9873 | 0.9946 |
| `broad/method_call` | 0.9824 | 0.9455 |
| `sentinel/prototype_method_call` | 0.9795 | 0.9624 |
| `sentinel/polymorphic_call_site` | 0.9867 | 0.9555 |
| `sentinel/string_key_map_churn` | 0.9904 | 0.9689 |

geomean instructions 0.9734, wall 0.9446; every case under 1.0. The rejecting
case went 1.0352 -> 0.9557, so removing the ABI tax did more than erase the
3.5%: A1's own structural win on that case was being masked by it. The probe
is a probe, not a verdict -- `screen.py` is serial-only and v7 binds
`case-shards-v1/4` -- so it clears the way to spend acceptance time, nothing
more. Four minutes of host time against seventy-five for a six-layout screen
is the reason to run one first.

Gates at the merge point `2c1beb28`: `./scripts/check.sh` exit `0` (5,176
Test262 subset cases), `./scripts/compare-qjs.sh` exit `0`.

Operational note: a freshly created worktree has no submodules, so `check.sh`
fails there on missing `third_party/test262` allowlist entries and
`compare-qjs.sh` on a missing `third_party/quickjs-ng` Makefile. Those gates
must run in a checkout that has them. Also note the merge point is *not*
content-equal to the owner commit -- the integration branch carries main's
Stage 19 work that the owner branch (based on `8a536148`) does not -- so the
owner's own gate run does not substitute for one at the merge point.

Acceptance submitted as `20261212T015052Z-t082-a1lex-accept`, one booking for
four steps because the twelve layout-variant builds are the expensive part and
the screen gate and the held-out panel share them: the two six-variant
matrices, the six-layout public screen at five pairs (the gate that caught
round 2), the formal 30-block three-engine comparison at four workers, and the
held-out six-layout panel at thirty pairs. Remote `command.sh` verified at
7,638 bytes with both full shas and all 86 cases.

## Acceptance verdict (A `f569ef18` -> E `2c1beb28`)

Job `20261212T015052Z-t082-a1lex-accept`, exit 0 after 9,350 s. Everything the
round-3 repair targeted passed, and one unrelated case rejected.

Cleared:

- `sentinel/heterogeneous_property_read`, the round-2 reject: wall 1.0352 ->
  **0.9556**, 0.8502 against QuickJS-NG.
- `broad/captured_read`, the Stage-Lex-era reject (1.0431-1.0654 in all six
  layouts, instructions exactly 1.0000): now 0.9350-0.9704.
- Instruction geomean 0.9813-0.9817 per layout; wall portfolio 0.9633-0.9712
  against a 1.0149 ceiling; broad, development, external and sentinel lanes all
  0/6 over their ceilings.
- Held-out six-layout panel, 9 programs at 30 pairs: **zero rejects, PASS**
  (verdict only; no per-case held-out number was read).
- Formal 30-block three-engine comparison: `state: success`, every external and
  development case healthy. Against QuickJS-NG, JetStream-3 subset 0.937x,
  Kraken 1.1 0.679x, SunSpider 1.0 0.966x.

Rejected, one case:

| `broad/array_read` | six-layout values |
|---|---|
| instruction medians | 0.9880 0.9881 0.9880 0.9880 0.9880 0.9880 |
| wall medians | 1.0915 1.0706 1.1098 1.0793 1.0848 1.0937 |
| `wall_band` | 1.02677 |

All six over band, so under v7 this is a persistent-wall reject rather than an
event. The formal 30-block run confirms it independently at **1.0784 [1.0756,
1.0834]**, interval healthy: 1.2% fewer instructions, 8% more wall time, an IPC
loss of about 10%. The workload is `runArrayRead` -- four constant-index reads
`array[0..3]` off a 4-element dense array in a tight loop. Against QuickJS-NG the
case is still 0.9070, so this is a regression against our own base, not a loss to
NG.

The same case at D was `[0.9979, 0.9911, 0.9918, 1.0188, 0.9940, 1.0141]`, 0/6
over band. D was clean and E is not, and D -> E is exactly the round-3 diff.

## The reject is intra-function code placement

D -> E changes **nine** symbols in the x86_64 cross-build:

```
 -2176  2176 -> None   inline_props::try_fast_get_named_other_op
 -1682  1682 -> None   inline_props::try_fast_get_named_non_mono_reg
  +718 14402 -> 15120  vm::dispatch::run_frame_dispatch::<true>
  +592 13986 -> 14578  vm::dispatch::run_frame_dispatch::<false>
  -155   155 -> None   inline_props::try_fast_get_named_non_mono_same_reg
   -49   624 ->  575   inline_props::try_fast_get_named_same_reg
   +22  1274 -> 1296   inline_props::try_fast_get_named_captured_local
   -18  1602 -> 1584   named_property_cache::CacheData::get_slow_into
    -2   269 ->  267   named_property_cache::Entry::matches
```

Round 3 deleted three `#[inline(never)]` helpers. `try_fast_get_named_op` is
`inline(always)` in release, so the paths those helpers held are now inlined at
each dispatch call site: +592 bytes inside the hot function. Aligning the two
disassemblies by their call-target sequence, every block after the first
named-get region shifts progressively, +107 bytes near the top to +600..+712
near the bottom. The constant-index array-read handler is one of the displaced
blocks.

**Size is not the lever.** A's `run_frame_dispatch::<false>` is 14,876 bytes,
larger than D (13,986) and E (14,578), and A is the 1.0 reference for this case.
The repair target is position, not size.

## What the gate can and cannot see

The six layout variants shift the whole text section uniformly, so every
function's *interior* block layout is identical in all six. An intra-function
placement hazard is therefore invariant across the panel and looks exactly like
a real cost. That is a known structural limit of the persistence rule, not a
reason to waive it: the lead's 2026-10-17 decision
([T059](../../archive/T059-held-out-layout-policy-v4.md)) answered the same
class of problem for held-out by *calibrating bands across six layouts and
adding the K=6 panel*, and
[T077 Stage 15](../../proposals/T077-exec-core-stage15.md) fixes the procedure
for a case that lands over band: one repair round that may change code
placement, never alignment padding and never a benchmark-specific path, and if
the case is still over band after it, stop and report to the lead instead of
waiving the gate.

Supporting observation: across four screens the instruction-attributable reject
was real and was fixed, while the wall-only reject moved between unrelated cases
-- `broad/captured_read` at C, `broad/array_read` at E, each with instruction
ratios at or below 1.000, each cleared by the next revision without being
targeted. Any edit inside a ~14.5 KB monolithic dispatch function reshuffles its
whole interior, so with 86 cases some case landing badly is likely per attempt.
This argues for keeping cold and variant paths out of `run_frame_dispatch` as a
standing structural goal, which is also the round-4 prescription.

## Round 4 brief

Prescription: D's out-of-line structure with round 3's argument-register
discipline, since both halves are independently verified on the acceptance host.
Restore `try_fast_get_named_non_mono_reg`, `try_fast_get_named_non_mono_same_reg`
and `try_fast_get_named_other_op` as `#[inline(never)]`, but keep the six-slot
`get_slow_into(&self, domain, Some(bytecode), Some(site.name), receiver,
dst_slot)` and do not reintroduce `get_slow_into_inline` or its lazy closure.
Every restored helper must show zero stack arguments on x86: six declared
one-word parameters is not sufficient, because argument promotion replaces a
pointer parameter with the scalars loaded through it.

Worktree `agent/t082-a1-lex-r4/agy` at
`projects/quickjs-rust-worktrees/wt-quickjs-rust-t082-a1-lex-r4-agy`, based on
`2c1beb28` with submodules initialised. Brief at
`tmp/qjs-ng-gap/feedback-a1-lex-r4.md` in the workspace.

## Process correction: the cheap probe needs full case coverage

The round-3 probe ran seven hand-picked cases on the natural layout in 268 s and
was clean, but `broad/array_read` was not among them, so it missed the reject
that the acceptance run then found 2.6 hours later. The cases a placement change
can break are not predictable from the diff -- that is the whole point of the
mechanism above -- so a narrow probe cannot screen one.

The cheap tier should instead be **all 86 cases on the natural layout at five
pairs**, about a sixth of the six-layout screen's cost. At natural layout
`array_read` reads 1.0915, so that tier would have rejected round 3 before any
acceptance booking. Keep a narrow probe only for confirming a specific
hypothesis, never as a pre-acceptance gate.

## The index-read call site carries five stack arguments in every revision

`broad/array_read` is `RegOp::GetPropIndex`, whose dispatch arm calls the
out-of-line `inline_props::try_fast_get_index`. That function is **not** in the
nine-symbol D -> E diff -- it is byte-identical in A, D and E -- and its call
site inside `run_frame_dispatch::<false>` is the same in all three:

```
movq    0x18(%rdi), %rcx
movq    0x38(%rdi), %r9
movq    0x30(%rdi), %r8
movzwl  0x2(%r12), %r11d
movzwl  0x6(%r12), %r14d
movzbl  0x1(%r12), %r15d
subq    $0x8, %rsp
movq    %rbx, %rdi
pushq   %r15
pushq   %r10
pushq   %r14
pushq   %rax
pushq   %r11
callq   <inline_props::try_fast_get_index>
```

Five `pushq` plus `subq $0x8, %rsp`: 48 bytes of stack traffic per constant-index
array read, plus the callee's reloads. The signature is why --
`(regs: &mut [Value], active, dst: u16, obj_reg: u16, local_slot_reg: u16,
index: usize, flags: u8)` is eight slots before promotion, against six integer
argument registers. The computed-key sibling in the same file already has the
right shape: `try_fast_get_prop_dense_hot(regs: &mut RegWindow, active,
inst: OpInst<{RegOp::GetProp as u8}>)`, three parameters, and its case
`broad/array_dynamic_read` measures 0.9563.

This is pre-existing and therefore **not** the regression: identical in A, D and
E, so it cannot explain a ratio that moved. It is, however, real work on exactly
the path that is now over band, it is the same ABI class round 3 repaired for
the named-read path, and removing it is generic -- every constant-subscript read
goes through it, with no workload shape recognised.

Round 4 therefore leads with this and keeps the placement restoration as the
fallback. Rationale for the ordering: the ABI change removes instructions, so it
is checkable statically and cannot simply relocate the problem, whereas any
placement change is a different roll of the same dice. Note also that chasing
the alignment directly is not an option -- the layout rule forbids adding
alignment padding, so a precise boundary target yields no legal remedy; the legal
remedies are removing work and moving code out of the hot function, in that
order.

The runner and its arithmetic are `tmp/t082-a1lex/cheap86.sh.tmpl` and
`tmp/t082-a1lex/cheap86-verdict.py` in the workspace (same shape as
`probe3.sh.tmpl`, but `--case broad --case sentinel --case external --case
development`, which is all 86 policy cases). Self-tested against the
acceptance run's own natural-layout packet `AE_v0.json`: 86/86 coverage, one
flag, `broad/array_read` wall 1.0915 over its 1.0268 band, every lane under
its ceiling and instruction geomean 0.9816 -- exactly the acceptance verdict,
reached from one layout.

Read it as a flag, not a verdict. One layout cannot apply the six-layout
persistence rule, so a case over band here needs the panel to confirm, and a
case under band here is not a pass. `screen.py` also hardcodes
`decision_evidence: false` and runs serially, while v7 binds
`case-shards-v1` with four workers, so `layout_rule.evaluate` refuses a
screen packet outright.

## Correction: the `subq <= 152` pre-gate figure was a parsing artifact

Every `subq <= 152` reading earlier in this record is wrong. Re-measured on the
same four x86_64 cross-builds with a parser that strips the address-and-bytes
prefix by regex, `run_frame_dispatch::<false>` contains **12** `subq`
instructions at A and **11** at r4, confirmed independently with
`llvm-objdump | grep -c $'\tsubq'`. No plain metric on that function yields 152:
at A, `%rsp` references are 22, `pushq` 72, `popq` 11. Treat 152 as noise from
the same tab-splitting bug that once reported `subq=0 callq=0`, and do not
reuse it as a bound.

The other three bounds do reproduce and still hold, so only this row changes:

| bound | A | D | E | r4 | limit |
|---|---|---|---|---|---|
| `run_frame_dispatch::<false>` size | 14,872 | 13,982 | 14,574 | **13,950** | `< 14,880` |
| `subq` | 12 | 12 | 12 | **11** | `<= 12` (was mis-stated as 152) |
| `(%rbp)` refs | 230 | 184 | 150 | **191** | `<= 230` |
| `drop_erased_header` calls | 27 | 2 | 2 | **2** | `<= 2` |
| `%rbx`/`%r12` loop-pointer writes | 2/3 | 2/3 | 2/3 | **2/3** | preserved |
| `pushq` at the `get_slow_into` call | 0 | n/a | 0 | **0** | `0` |
| `pushq` at the `try_fast_get_index` call | 5 | 5 | 5 | **0** | `0` |
| `subq $N, %rsp` at that call | 1 | 1 | 1 | **0** | `0` |
| `Vm::dispatch::<false>` size | 4,380 | 4,380 | 4,380 | **4,380** | unchanged |

D has no `get_slow_into` call site because its slow read went through
`get_slow_into_inline`; that is where its two stack arguments were.

Supporting stack metrics at r4, all moving the right way: `pushq` 72 -> 62,
`popq` 11 -> 6, `%rsp` references 22 -> 20.

The runner is `/tmp/pregate2.py`, which is not durable evidence. What matters is
the method: match a symbol with `^[0-9a-f]+ <(.*)>:$` (splitting on `<` truncates
`::<false>` and silently matches nothing), strip each line's prefix with
`re.sub(r'^\s*[0-9a-f]+:\s*(?:[0-9a-f]{2} )+\s*','',line)`, and count outgoing
stack arguments only between the preceding `callq`/`jmpq`/`retq` and the call
under test.

## Round 4: the index-read ABI repair (`a79d2f06`)

One commit on `agent/t082-a1-lex-r4/agy`, based on the merge point `2c1beb28`,
four files, `+523/-476`. `try_fast_get_index` now takes
`(&mut RegWindow, &ActiveFrameCache, OpInst<{RegOp::GetPropIndex}>)` -- three
pointer arguments -- and the dispatch arm stops unpacking
`raw.{a,b,c,imm,flags}` and stops loading `frame.tables()`.

Lead review, the four places this could have gone wrong:

1. **Tightening the `OpSpec` is sound.** `GetPropIndex` moves from the
   conservative `OpSpec::OTHER` to `(Reg, OptReg, RegIfBIsNoReg, Other)`. The
   producer-side `reg_lower/verify.rs` already constrains it exactly as it
   constrains `GetPropNamed`: `a` is a written register (`check_local_128` under
   `FLAG_DST_ASSIGN_LOCAL`, else `check_temp_dst`), `b == NO_REG` implies
   `check_local(c)`, otherwise `check_reg(b)` and `c == NO_REG` is asserted, and
   there is no site-table assertion on `imm` (hence `ImmKind::Other`). So the
   new spec only states what the producer already guarantees. `SetPropIndex`
   stays `OTHER`. The new `index_target()` carries a `const` assert that it can
   only be used where `SPEC.b` is `OptReg` and `SPEC.c` is `RegIfBIsNoReg`, and
   its `b == NO_REG` test is equivalent to the old `c != NO_REG` test under that
   same verified invariant.
2. **The dense-read fallback chain is value-equivalent.**
   `direct_dense_index_fast` returns `Some` only when `cold.get().is_none()`,
   and both disqualifiers consult `cold`: `has_hole` is
   `cold_if_present().is_some_and(..)` and `has_property_at_index` goes through
   `materialized_named()`, which is `cold.get()?.named.get()`. So a `fast` hit
   implies `direct_dense_index_value` would return the same element, and the
   fallback preserves the old behaviour whenever `fast` declines. This is also
   the reader the computed-index sibling `try_fast_get_prop_dense_hot` already
   uses, so `a[0]` and `a[i]` now share it.
3. **Honouring `FLAG_GET_NAMED_STATIC` is not a new assumption.**
   `reg_lower/static_locals.rs` already sets that flag on `GetPropIndex` in the
   *same match arm* as `GetPropNamed`, and only after `check_assign(a)` and
   `check_read(c)` succeed -- precisely the two facts the fast path used to
   re-establish dynamically. The old `try_fast_get_index` simply never read the
   flag and paid the dynamic check every time. Debug builds assert the strict
   per-slot authority through `debug_fast_assign_slot` / `debug_fast_read_slot`,
   which use the exact `slot < 128 && u128 bit` test.
4. **The shared `*_hot` helpers behave differently, in the safe direction.**
   `fast_read_slot_hot` / `fast_assign_slot_hot` test `slot < 64` against a u64
   mask, where the old inline code tested `slot >= 128` against a u128 mask.
   For slots 64..127 without the blanket flag the new code is *more*
   conservative and falls to the generic op, which is always safe. With
   `ALL_LOCALS_FAST_READ` set it accepts slots the old code rejected, which is
   correct by that flag's documented meaning -- every local in `0..num_locals`
   is authoritative and initialised. Watch `broad/many_locals_call`,
   `broad/local_read` and `broad/property_read` for the conservative direction.

The `unchecked/spec.rs` split was forced, not optional: `unchecked/mod.rs` was
at 1,999 lines against the 2,000-line guard, so the new accessors did not fit.
Extracting the pure `const` opcode specification is a clean semantic boundary
and the invariant owner stays `unchecked`. One nit, not a blocker: the moved
types are declared `pub(in crate::bytecode::vm)` where
`pub(in crate::bytecode::vm::unchecked)` would be tighter.

Lead verification at `a79d2f06`: branch scope ok (4 files, all under
`crates/qjs-runtime`), `./scripts/check.sh` exit `0` with 5,176 Test262 subset
cases and `./scripts/compare-qjs.sh` exit `0`, both run by the lead in a
checkout that has submodules. Pre-gate values are in the correction table
above; the headline is `try_fast_get_index`'s call site going from five `pushq`
plus a `subq` to **zero of each**, with `run_frame_dispatch::<false>` at 13,950
bytes, smaller than every other revision in the chain.

`a79d2f06` is a direct descendant of `2c1beb28`, so taking it is a
fast-forward and the measurement target is that commit itself, not a new merge.

Queued the corrected cheap tier as `20261212T052543Z-t082-a1lex-cheap86`
(A `f569ef18` -> `a79d2f06`, all 86 cases, natural layout, five pairs) before
spending a six-layout acceptance.

## Round 4 cheap tier: zero flags, and the reject turned into a win

`20261212T052543Z-t082-a1lex-cheap86`, A `f569ef18` -> `a79d2f06`, all 86 cases
on the natural layout at five pairs, exit 0 after **849 s** -- confirming the
tier's cost estimate at about a sixth of a six-layout screen.

**86/86 coverage, zero flagged cases.** Lane wall geomeans: broad 0.9397,
development 0.9499, external 0.9665, sentinel 0.9664, portfolio **0.9567**
against a 1.0149 ceiling. Instruction geomean **0.9721**. Every lane and the
portfolio improved on E (0.9666 wall / 0.9816 instructions).

The rejecting case and the three watch cases from review point 4:

| case | E insn | r4 insn | E wall | r4 wall | band |
|---|---:|---:|---:|---:|---:|
| `broad/array_read` | 0.9880 | **0.7374** | 1.0915 | **0.8524** | 1.0268 |
| `broad/array_write` | 0.9913 | **0.8243** | 0.9897 | 0.8120 | 1.0268 |
| `broad/many_locals_call` | 0.9877 | 0.9870 | 0.9914 | 0.9580 | 1.1446 |
| `broad/local_read` | 0.9770 | 0.9540 | 0.9259 | 0.8921 | 1.0446 |
| `broad/property_read` | 0.9333 | 0.9350 | 0.8807 | 0.8836 | 1.0422 |

`array_read` is not merely repaired: it executes **26% fewer instructions** than
base and runs 15% faster, because the five stack arguments and their callee
reloads are gone from every constant-index read. The conservative direction of
the shared `*_hot` helpers did not cost anything measurable -- all three watch
cases are flat or better.

`array_write` improving by 17% in instructions is not an anomaly and is worth
recording as the generality check: `runArrayWrite` performs five constant-index
*reads* (`array[3]`, `array[0]`, `array[1]`, `array[2]`, `array[3]`) alongside
its four writes, so it goes through the same repaired path. Conversely
`broad/array_index_of`, which calls `array.indexOf(3)` and has no
constant-index read, is unchanged in instructions at 0.9853. **Only the cases
that perform the operation moved, and every case that performs it moved.** That
is the signature of a generic ABI repair rather than anything keyed to a
workload's shape.

Highest wall ratio at r4 is `broad/plain_function_call` at 1.0265 against a
1.0372 band -- inside, but the closest case and the one to watch in the panel.

`lead/t082-a1-lex-integrate` fast-forwarded to `a79d2f06`. Six-layout
acceptance queued as `20261212T054240Z-t082-a1lex-accept4` (remote
`command.sh` verified at 7,639 bytes with both full shas and 86 `--case`
arguments). Note for whoever adapts `accept3.sh` again: relabelling `E` to `F`
must also reach the `sets['E']` references inside the heredoc guard, which
would otherwise `KeyError` only *after* the twelve expensive variant builds.

## Round 4 acceptance: clean (A `f569ef18` -> F `a79d2f06`)

`20261212T054240Z-t082-a1lex-accept4`, exit 0 after 9,237 s, and this run was
quiet -- light background activity in 6 samples, below the disturbance
threshold, where the round-3 acceptance carried a `DISTURBED` warning.

Six-layout public screen, 86 cases at five pairs, v7 arithmetic applied
descriptively: **zero rejects, zero instruction control events, zero
natural-layout wall events.**

| lane | per-layout wall geomean | ceiling | over |
|---|---|---:|---:|
| broad | 0.9428 0.9548 0.9420 0.9639 0.9424 0.9589 | 1.0276 | 0/6 |
| development | 0.9527 0.9463 0.9515 0.9461 0.9495 0.9509 | 1.0062 | 0/6 |
| external | 0.9651 0.9669 0.9709 0.9712 0.9639 0.9735 | 1.0097 | 0/6 |
| sentinel | 0.9696 0.9803 0.9724 0.9878 0.9642 0.9800 | 1.0167 | 0/6 |
| portfolio | 0.9574 0.9619 0.9603 0.9673 0.9560 0.9670 | 1.0149 | 0/6 |

Instruction geomean per layout: 0.9720 0.9721 0.9718 0.9719 0.9720 0.9719.

Held-out six-layout panel, 9 programs at 30 pairs: **zero rejects, PASS**
(verdict only).

Formal 30-block three-engine comparison: `state: success`,
`ready_for_unit_gates`. **Every one of the 25 broad cases and all 6 sentinels
is at or below 1.0 against base** -- the four that were above it at E
(`array_read` 1.0784, `array_allocation` 1.0138, `array_index_of` 1.0041,
`closure_allocation_call` 1.0024) are now 0.8524, 0.9793, 0.9609 and 0.9965.
`array_write` is 0.8139. Against QuickJS-NG: JetStream-3 subset 0.934x with
3/1 resolved wins, Kraken 1.1 0.678x with 13/0, SunSpider 1.0 0.961x with
12/14; development lane `diff` 0.894x, `big.js` 0.810x, `matter-js` 0.922x,
`papaparse` 0.983x.

The NG losses that remain are the pre-existing campaign targets, not
regressions from this work: `top_level_function_call` 3.03x, `global_read`
1.47x, `recursive_call_tree` 1.33x, `captured_write` 1.27x, and the four
development libraries at 1.38-1.70x (`immutable`, `lodash`, `meriyah`,
`moment`).
