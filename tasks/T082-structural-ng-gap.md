# T082: Structural QuickJS-NG gap closure

- Status: active.
- Implementation: none. Phase 0 is inventory, attribution and a staged plan;
  no runtime code has changed.
- Verified at: `64bb7ac5` (plan and evidence merged to `main` after four lead
  review rounds and one independent review by a different model).
  `./scripts/check-context.py` ok; docs-only, so no Rust gates applied. The
  campaign's NG standing below was re-measured at the Stage 19 head
  (`f3ffb695`) on the acceptance host, replacing the Stage 17 figure.
- Evidence: [staged plan](proposals/T077-structural-ng-gap.md),
  [attribution and ASM](diagnostics/T077-structural-ng-gap/README.md).
  Lead-side reproductions are in `tmp/qjs-ng-gap/` in the workspace (local
  arm64, directional only).
- Unresolved: the portfolio cannot see gap 2 or gap 3 below; each stage still
  needs its own frozen performance unit before runtime code is written; the
  plan document itself still shows the two-gap framing and the pre-`Iter`
  stage order; the two Stage Lex blockers below are in repair; and one
  **pre-existing** divergence the review surfaced is still open -- at script
  top level `for (let x...)`, `for-of` heads and `switch(){case: let x}` are
  registered as *global lexical* declarations, so after a prior `let x = 1`,
  `$262.evalScript("for (let x=0;x<2;x++){}")` throws
  `SyntaxError: global lexical declaration x conflicts...` where it is legal
  (a loop scope is not the global lexical environment). Identical at
  `8a536148`, so not caused by Stage Lex; it also likely keeps
  `FreshIterationScope` alive for top-level `for (let ...)`. Gets its own task
  if Stage Lex closes without it.
- Next action: implement **Stage A1** then **Stage Lex** (plan §7), each with
  its local `x86_64` ASM pre-gate, then one iMac v7 formal plus held-out; then
  attribute and freeze **Stage Iter** (decision 4).

## Goal

Beat QuickJS-NG on every lane, including real libraries, by lifting
structural ceilings rather than accumulating sub-1% point fixes. T018 holds
the campaign contract; this task owns the structural axes and their order.

The plan's stage order, scopes, deletions, per-stage reach ranges, gates and
engineer-week sizing live in [the plan](proposals/T077-structural-ng-gap.md);
they are not restated here. Stage 19 of [T077](T077-core-rebuild.md) keeps
only `S19.4`; its `S19.5` and `S19.6` are deferred into `L2` and `B` here,
because both are `run_frame_dispatch` size and arity work whose price is set
by headroom `A1` and `B` change. `L1`/`L2` deliberately land after Stage `B`
so the low-arity handler ABI and the zero-exit loop are verified once,
against the final frame representation, instead of twice.

## Three independent gaps, not one

Keeping these apart matters, because the measured lane gap and the largest
per-case ratios have different causes.

1. **What the portfolio measures.** Development lane `1.2249x` NG, measured on
   the acceptance host at the Stage 19 head (`f3ffb695`, 30 blocks,
   `20261211T140322Z-t077-s19-accept`; `1.27x` at Stage 17): `immutable 1.729`,
   `meriyah 1.641`, `lodash 1.594`, `moment 1.389`, `graphlib 1.198`,
   `js-yaml 1.149`, `diff 1.051`, `papaparse 0.981`, `matter-js 0.978`,
   `big.js 0.872`. Attributed to call/return tiers, dispatch exits and frame
   materialization, runtime-decided binding paths, cycle GC and string-key
   hashing. These hit ES5-style code too.
2. **What the portfolio barely measures.** Post-ES2015 binding idioms. Same
   loop body, local arm64 directional at `64bb7ac5`: `for (var i...)` inside a
   function is `0.78x` NG, `for (let i...)` is `1.61x`, with one `const` in the
   body `2.30x`; at top level `let` reaches `10.4-13.1x`. A closure in the loop
   body costs only 26% more than none, so the per-iteration scope is paid
   whether or not anything captures.

The development libraries we trail worst (`immutable 1.729`, `meriyah 1.641`,
`lodash 1.594`, `moment 1.389`) are not explained by gap 2: `lodash`,
`immutable`, `moment`, `matter-js` and `big.js` contain **zero** `let`/`const`.
Gaps 2 and 3 are additional, not an explanation of gap 1.

3. **What the portfolio does not measure at all: the iteration protocol.**
   Discovered 2026-12-11 while sizing [T083](T083-es2015-portfolio-coverage.md)'s
   case. Local arm64 directional at the Stage 19 head (`f3ffb695`), 480,000
   element steps **inside a function**, `/usr/bin/time -l` retired
   instructions per element:

   | construct | NG | rust | ratio |
   |---|---:|---:|---:|
   | `for (var k = 0; k < a.length; k++)` over a 512-array | `405` | `455` | `1.13x` |
   | `for (var v of a)` | `429` | `7,454` | **`17.37x`** |
   | `for (let v of a)` | `458` | `8,002` | `17.47x` |
   | `for (const v of a)` | `458` | `8,016` | `17.49x` |
   | `for (const v of set)` | `325` | `5,896` | `18.14x` |
   | `[...a]` spread | `361` | `6,617` | `18.32x` |
   | `for (const c of string)` | `1,099` | `5,996` | `5.46x` |
   | `for (const v of generator())` | `1,296` | `10,053` | `7.76x` |

   Three things this says. The `var` row rules out lexical binding as the
   cause: `var`, `let` and `const` cost within `8%` of each other, so gap 2
   accounts for `~550` of the `~7,500`. The per-element cost barely moves with
   array length (`8,874` at `len=8`, `8,021` at `len=512`), so it is a
   per-step cost, not per-iterator setup. And rust's absolute cost is nearly
   flat across sources (`5,900`-`8,000`) while NG's varies `325`-`1,296`: NG
   has fast paths per iterator kind and we have none.

   Mechanism, read off the source: `RegOp::IteratorStep` is handled in
   `bytecode/vm/rare_ops.rs:141` and is listed in
   `bytecode/vm/unchecked/mod.rs:116`, so **every element of every `for-of`
   exits the inner dispatch loop**, and the step itself runs the fully generic
   protocol (`iterator/protocol.rs:24`): a generic `call_function` for `next`
   with a freshly heap-allocated `Vec` of arguments, then a **string-keyed**
   `property_value(result, "done")` lookup, on every element.

   A `sample` profile of the array `for-of` loop confirms the exit directly:
   `4003` of `4010` samples sit in `Vm::dispatch::<false>`, the **outer**
   bounce loop, and `6` in `run_frame_dispatch::<false>`, the inner loop where
   ordinary work runs. For this construct the inner loop is effectively
   unused.

   This reaches `for-of`, spread, array and object destructuring from
   iterables, `Array.from`, `yield*`, and `Map`/`Set` iteration -- most of how
   modern JavaScript loops. `0/86` portfolio cases exercise it hot, which is
   why eighteen stages of this campaign never saw it.

The same run puts the broad lane at `0.7548x` NG overall, with the losses
concentrated exactly where Stages `Lex` and `T0a` aim:
`top_level_function_call 3.137`, `global_read 1.496`, `captured_write 1.313`,
`property_write 1.137`; everything else is at or below `0.98x`, down to
`object_allocation 0.242` and `closure_allocation_call 0.271`. External:
Kraken `0.709`, JetStream subset `0.989`, SunSpider `0.985`.

## Stage A1 + Stage Lex: first delivery, in repair (2026-12-11)

Five commits on `agent/t082-a1-lex/agy` atop `8a536148` (A1 `a6fc0ac0`; Lex
parts 1-4 `a0b5c5f0`, `54b0296e`, `0fb61ca6`, `370ac9b9`). **Not merged.**
The ASM pre-gate and every directional target are met -- the lead re-measured
both independently -- and the merge onto `main` is conflict-free and passes
`./scripts/check.sh` and `./scripts/compare-qjs.sh`. Two blockers found after
that, and both are in repair:

1. **Correctness, from Lex part 2.** A fused local receiver (`q.x`, `q[0]`)
   does not count as a read of the slot, so a TDZ violation can go **silent**
   and return the previous iteration's value. A regression against
   `8a536148`.
2. **Performance, from Lex part 4.** Top-level `var` costs `+19.6%` for no
   benefit, because the new lexical clause calls `warm_captured_cell_core`
   before testing the cheap static mask. `broad/top_level_function_call` and
   `broad/global_read` are top-level `var` cases, so this would breach their
   `1.01` instruction gate.

Standing lesson from blocker 1: a `~14.5k`-file `language/` Test262
differential against the base showed **zero** differences, and the stage's own
`2,486` unit tests missed it too. **A passing Test262 run is not evidence for a
static-admission change**; the read set has to be proved exhaustive at the type
level instead.

Numbers, bisects, counters and repros: [A1+Lex evidence](diagnostics/T082-a1-lex/README.md).

## Lead decisions (2026-12-11)

1. **Plan frozen for Stages A1 and Lex; later stages re-priced before each
   starts.** A1 and Lex are small, independent of the frame rebuild, and carry
   the most certain payoff. Stages from `B` onward get a fresh attribution at
   their own base revision before freezing, because every landed stage moves
   the pools their reach was derived from.
2. **Stage `Lex` is promoted ahead of `T0a` and `B`** on measured reach per
   engineer-week. It is a general block-scoped binding stage, not a top-level
   one: top level is one case of it.
3. **The portfolio gets ES2015+ coverage, as a correctness-of-measurement
   repair, not a scoring change.** Only `7/86` cases contain `for (let` or a
   loop-body `const` at all; `0/86` cover top-level `let`/`const`; `0/31`
   broad and sentinel cases contain either. Acceptance evidence that cannot
   see a `1.6-2.3x` regression range is not fit to adjudicate this campaign.
   Constraints: a real third-party library or script, pinned and hash-verified
   like every other case, chosen for idiom coverage before measurement; its
   per-case band qualified on the iMac before any stage cites it; never a
   synthetic micro-case shaped to move a number. Owned by
   [T083](T083-es2015-portfolio-coverage.md). Adding a case turns out to
   require a **new policy version**, not an additive band: every qualified
   policy binds `development_manifest_sha256`
   (`layout_policy.py:122`), so an eleventh case makes v7 unloadable. v8 is
   therefore qualified only **after** A1 and Lex are measured and merged under
   v7, so no in-flight stage has its policy changed underneath it.
4. **Stage `Iter` is inserted as the next stage after `Lex`**, and would have
   outranked `Lex` had gap 3 been measured before the plan was frozen. Scope:
   an in-dispatch `IteratorStep` that does not exit the inner loop, plus a
   fast path per built-in iterator kind (array, string, `Map`, `Set`,
   generator) that skips the generic `call_function`, the per-step argument
   `Vec` and the string-keyed `"done"` lookup. Its reach is `~7,000`
   instructions per element on the most common loop in modern JavaScript,
   against `~550` for `Lex`'s per-iteration scope on the same loop. It is not
   promoted ahead of `Lex` only because `Lex` is already in flight and
   stopping it would waste the work; it is **not** re-ordered behind `T0a` or
   `B`. Per decision 1 it gets its own frozen attribution before any runtime
   code is written, since the `~7,000` figure is local arm64 and directional.
5. **No reach figure from a local arm64 profile becomes a gate.** Gates come
   from `benchmarks/policies/` per-case bands, as T081 established. The plan's
   ranges are for ordering work, nothing else.

## Scope

- Allowed paths: `tasks/`, `docs/design/`, and per stage the paths its frozen
  unit declares.
- Forbidden paths: `benchmarks/held-out*` for any profiling or selection.
- Owner boundary: lead owns the plan, integration, iMac adjudication and the
  resume block; implementation goes to the peer in its own worktree.
- Base sha, branch and worktree: per stage; recorded in the stage's unit.

## Acceptance

- [ ] Stage A1 landed with its ASM pre-gate and iMac evidence.
- [ ] Stage Lex landed; `for (let ...)` in a function body no worse than
      `for (var ...)` against NG, with per-iteration closure semantics and
      TDZ behaviour unchanged.
- [ ] Stage Iter landed; `for-of` over an array, a `Set` and a generator, and
      spread, all below `1.00x` NG per element, with iterator-protocol
      semantics (`next`/`return`/`throw` overrides, abrupt completion and
      `IteratorClose`) unchanged.
- [ ] ES2015+ coverage qualified in the portfolio as policy v8 (T083).
- [ ] Every lane and the held-out set below `1.00x` NG.

## Verification

Per stage: `./scripts/check.sh`, `./scripts/compare-qjs.sh`, the Test262
slices the change touches, a local `x86_64` ASM pre-gate against the bounds
the stage declares, then one iMac v7 six-layout formal run plus held-out.
An independent review by a different model than the implementer precedes
every merge.
