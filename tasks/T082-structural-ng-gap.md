# T082: Structural QuickJS-NG gap closure

- Status: active.
- Implementation: Stage A1+Lex (`87245c1e`), Iter+T0a+`t082-tax-fix` (`9b51fcae`,
  with T084 `1b4bf41b`), Stage D1 (`e34d11f9`), and `t082-b1e` (U1′ + Stage B1 +
  Stage E, `455779a9`, promoted under Lead Promotion Decision overall-first) on
  `main`; Stage B2 in review/qualification.
- Verified at: `455779a9` (Policy v8 decision receipt `20261214T024039Z-t082-b1e-v8-decide`
  `6ea720ec...`, base `79e35502`: K=6 panel `20261214T005642Z-t082-b1e-v8-panel`
  30/30 lane×layout `<1.000x`, Dev `0.9258-0.9393x`, Portfolio `0.9413-0.9657x`,
  targets K=6 `d3-delaunay 0.8082x`/`lodash 0.9261x`/`recursive_call_tree 0.8453x`;
  30-block formal `20261214T005643Z-t082-b1e-v8-formal` Dev11 `0.9355x`/`1.1135x` NG
  11/11 `<1.0x` base, Broad25 `0.9552x`/`0.6079x` NG, Sent6 `0.9313x`/`0.8733x` NG,
  JS3 `0.9235x`/`0.8687x` NG, Kraken `0.9980x`/`0.6750x` NG, SS `0.9870x`/`0.8910x`
  NG; 30-pair held-out `20261214T005644Z-t082-b1e-v8-heldout` `0.9570x` 9/9 pass &
  `<1.0x` insns, 0 events; Test262 `42,672/42,672`, 0 gap; see [unit index](performance-units/README.md)).
- Evidence: [staged plan](proposals/T077-structural-ng-gap.md),
  [attribution and ASM](diagnostics/T077-structural-ng-gap/README.md),
  [A1+Lex](diagnostics/T082-a1-lex/README.md),
  [Stage Iter](diagnostics/T082-iter/README.md),
  [Iter+T0a regression & tax-fix](diagnostics/T082-tax/README.md),
  [Stage B attribution & Q2 baseline](diagnostics/T082-stageb/README.md).
- Unresolved: 24/87 selection cases remain `>=1.00x` NG at `455779a9` (Dev11
  `1.1135x` NG: `immutable 1.651x`, `lodash 1.394x`, `d3-delaunay 1.337x`,
  `moment 1.267x`, `meriyah 1.194x`, `js-yaml 1.092x`, `graphlib 1.032x`;
  `broad/property_write 1.103x`, `sentinel/recursive_call_tree 1.109x`, 15 Ext).
- Next action: validate [t082-b2.json](performance-units/t082-b2.json) on iMac,
  run Stage B2 formal Policy v8 adjudication + Test262 CI, then launch Stage L1+L2.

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

3. **What the portfolio does not measure at all: the iteration protocol.**
   Discovered 2026-12-11 while sizing [T083](archive/T083-es2015-portfolio-coverage.md)'s
   case. Local arm64 directional at the Stage 19 head, per element **inside a
   function**: an indexed array loop costs `455` instructions against NG's
   `405` (`1.13x`), but `for (var v of a)` costs `7,454` against `429`
   (**`17.37x`**), `for (const v of set)` `18.14x`, `[...a]` `18.32x`, and
   `for-of` over a generator `7.76x`. `var`, `let` and `const` differ by `8%`,
   so this is not gap 2; the cost is per step, not per iterator; and our
   absolute cost is flat across sources while NG's varies `325`-`1,296`,
   because NG has a fast path per iterator kind and we have none. Mechanism:
   `RegOp::IteratorStep` is a rare op (`vm/rare_ops.rs:141`), so **every
   element of every `for-of` exits the inner dispatch loop**, and the step runs
   the generic protocol (`iterator/protocol.rs:24`) with a generic
   `call_function`, a freshly allocated argument `Vec` and a string-keyed
   `"done"` lookup. `0/86` portfolio cases exercise it hot, which is why
   eighteen stages never saw it. Tables, controls and the profile:
   [iteration protocol](diagnostics/T082-iteration-protocol/README.md).

The development libraries we trail worst (`immutable 1.729`, `meriyah 1.641`,
`lodash 1.594`, `moment 1.389`) are not explained by gap 2: `lodash`,
`immutable`, `moment`, `matter-js` and `big.js` contain **zero** `let`/`const`.
Gaps 2 and 3 are additional, not an explanation of gap 1.

The same run puts the broad lane at `0.7548x` NG overall, with the losses
concentrated exactly where Stages `Lex` and `T0a` aim:
`top_level_function_call 3.137`, `global_read 1.496`, `captured_write 1.313`,
`property_write 1.137`; everything else is at or below `0.98x`, down to
`object_allocation 0.242` and `closure_allocation_call 0.271`. External:
Kraken `0.709`, JetStream subset `0.989`, SunSpider `0.985`.


## Stage A1 + Stage Lex: delivered (2026-12-12)

Merged to `main` as `87245c1e`. The log of its four repair rounds moved to
[the T082 log](archive/T082-log.md); the measurements and the lead's own
verification are in [the A1+Lex evidence](diagnostics/T082-a1-lex/README.md).

## Stage Iter + Stage T0a: delivered (2026-12-12)

Fast-forward merged to `main` as `4b376ddf` (`7bfb7ce4..4b376ddf`, base
`65018e9b`). Authoritative iMac x86_64 evaluation:
`20261213T001936Z-t082-iter-t0a-r9-eval` (R8:
`20261212T225051Z-t082-iter-t0a-r8-eval`).

- **Stage Iter (`7bfb7ce4..6273f5fd`)**: in-dispatch `IteratorStep` (merged into
  `try_inline_general_op`), built-in iterator fast paths (Array, String, Set,
  Map, warm in-dispatch generator resume), and direct iterable spread fast
  paths (`[...a]`, `f(...a)`). Closed all **16/16** `iter-attribution` cases
  below NG (`7.243x -> 0.535x NG`, `0.0739x` base = 13.5x speedup;
  `array_forof_512` `0.583x`, `set_forof` `0.719x`, `map_forof_keys` `0.711x`,
  `array_spread_literal` `0.084x`, `generator_forof` `0.825x` / R8 `0.783x` NG).
- **Stage T0a (`3ffa9c77..4b376ddf`)**: lock-free `CachedNumber` `BindingCell`,
  fast-mode `REFERENCE_HOOKS` with lock-free `BindingBoundary` elision,
  `CLEAN_GLOBAL_SCRIPT` / `PROMOTE_EXTRA_GLOBALS` segment-scoped global +
  sloppy-extra-slot promotion (`max_miss_pc` backoff + `Interrupt` reset),
  adaptive loop `PROMOTED_RO_UPVALUES`, zero-push `try_fast_global_op` (`32 B`),
  and 3-pointer `try_binary_miss` / `try_binary_const_miss`.
- **Measured standing (`4b376ddf` vs `65018e9b` & NG)**: `broad-vs-ng` **24/25 < NG**
  (`0.640x NG`; `top_level_function_call` `3.026x -> 0.859x`, `global_read`
  `1.465x -> 0.640x`, `captured_write` `1.271x -> 0.930x`, `plain_function_call`
  `0.633x`, `function_call_two_args` `0.756x`); `external-vs-ng` `0.843x NG`
  (`3d-morph` `1.187x -> 0.754x`, `bitops-bitwise-and` `3.013x -> 1.201x`,
  `math-partial-sums` `1.831x -> 1.480x`); `cheap87` `ALL(87)` `w=0.9624x / i=0.9479x`
  (`internal(31)` `w=0.9067x / i=0.9099x`, `whole(56)` `w=0.9946x / i=0.9697x`);
  x86_64 `run_frame_dispatch::<false>` `13,808 B` (`subq=9`, `drop_erased_header=2`).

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
   [T083](archive/T083-es2015-portfolio-coverage.md). Adding a case turns out to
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

## Lead decision 6 (2026-12-12): Stage Iter attribution & scope

Attribution frozen at [Stage Iter attribution](diagnostics/T082-iter/README.md)
(`20261212T094304Z-t082-iter-attribution`, 16 cases, 30 blocks, checksum-gated):
`for-of` cost `39.2x` an index read vs NG's `1.28x`, driven by shared per-step
machinery (`~8,086` insns/step across all iterator kinds). Stage Iter
(`7bfb7ce4..6273f5fd`) delivered in-dispatch `IteratorStep`, built-in
Array/String/Set/Map/warm-generator fast paths, and direct spread fast paths,
bringing all 16/16 cases below NG (`7.243x -> 0.535x NG`). Gates remain
governed by `benchmarks/policies/` bands per decision 5.

## U1 / B1 / Stage E (`t082-ta-elem` -> `t082-b1-execframe` -> `t082-b1e`)

- `t082-ta-elem` (`33c8ecb7`, review `APPROVE`, Test262 `42,672/42,672` 0 gap): `d3-delaunay 0.8082x`, rejected (`20261213T173842Z-t082-ta-v8-decide`) on `audio-beat-detection` instruction cap (proven `(new Date()).getTime()` time-dependent workload with ~1% same-binary / 2.85% cross-layout spread in `20261213T165839Z-t082-ta-abd-diag`) + ~1% `inline_props.rs` layout tax; cleaned as U1′ (`f8f28f4b`).
- `t082-b1e` (U1′ + Stage B1 + Stage E, `455779a9`, reviews `APPROVE`, Miri 20/20, Test262 `42,672/42,672` 0 gap `49188339167`): **promoted & integrated under Lead Promotion Decision (T022 overall-first)** after sealing `20261214T024039Z-t082-b1e-v8-decide` (`6ea720ec...`); all lanes & held-out (`0.9570x`, 9/9) improved; disclosed 4 mechanical tool items (`recursive_call_tree` 1/30 K0 pair `1.0007x` during `72.3% otool-classic`, other 29 `0.767–0.911x` & insns `0.8468x`; `audio-beat-detection` K0 `1.0117x` `Date.getTime()` alert with 6/6 faster wall `0.983–0.999x`; `base` `array_allocation` linearity `1.2128`; `heterogeneous_property_read` formal CI width `2.78%`, K=6 pass).

## Scope

- Allowed paths: `tasks/`, `docs/design/`, and per stage the paths its frozen
  unit declares.
- Forbidden paths: `benchmarks/held-out*` for any profiling or selection.
- Owner boundary: lead owns the plan, integration, iMac adjudication and the
  resume block; implementation goes to the peer in its own worktree.
- Base sha, branch and worktree: per stage; recorded in the stage's unit.

## Acceptance

- [x] Stage A1 landed with its ASM pre-gate and iMac evidence.
- [x] Stage Lex landed; `for (let ...)` in a function body no worse than
      `for (var ...)` against NG, with per-iteration closure semantics and
      TDZ behaviour unchanged.
- [x] Stage Iter landed; `for-of` over an array, a `Set` and a generator, and
      spread, all below `1.00x` NG per element, with iterator-protocol
      semantics (`next`/`return`/`throw` overrides, abrupt completion and
      `IteratorClose`) unchanged.
- [x] Stage T0a landed; `top_level_function_call`, `global_read`, and
      `captured_write` all below `1.00x` NG with full ES2025 global/upvalue
      aliasing semantics preserved.
- [x] ES2015+ coverage qualified in the portfolio as policy v8 (T083, `639016da...`).
- [ ] Every lane and the held-out set below `1.00x` NG.

## Verification

Per stage: `./scripts/check.sh`, `./scripts/compare-qjs.sh`, the Test262
slices the change touches, a local `x86_64` ASM pre-gate against the bounds
the stage declares, then one iMac v7 six-layout formal run plus held-out.
An independent review by a different model than the implementer precedes
every merge.
