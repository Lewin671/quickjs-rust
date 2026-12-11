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
