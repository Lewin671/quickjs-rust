# T082: Structural QuickJS-NG gap closure

- Status: active.
- Implementation: Stage A1 and Stage Lex are on `main` (merge `87245c1e`,
  owner work `a79d2f06`); Stage Iter and the remaining stages are not started.
- Verified at: `87245c1e` (Stage A1 + Lex merged to `main`). Accepted as iMac
  `20261212T054240Z-t082-a1lex-accept4` (A `f569ef18` -> `a79d2f06`): six
  layout variants at 86 cases with zero rejects and zero control events, every
  lane 0/6 over ceiling, portfolio wall 0.9560-0.9673 against 1.0149,
  instruction geomean 0.9718-0.9721, the thirty-pair held-out panel **PASS**,
  and the formal 30-block comparison `success` with all 25 broad and 6 sentinel
  cases at or below 1.0 against base. Post-integration `check.sh` exit `0`
  (5,176 Test262 subset cases), `compare-qjs.sh` exit `0`, `check-context.py`
  ok. The NG standing below was re-measured at the Stage 19 head (`f3ffb695`).
- Evidence: [staged plan](proposals/T077-structural-ng-gap.md),
  [attribution and ASM](diagnostics/T077-structural-ng-gap/README.md),
  [A1+Lex](diagnostics/T082-a1-lex/README.md). Lead-side reproductions are in
  `tmp/qjs-ng-gap/` in the workspace (local arm64, directional only).
- Unresolved: the portfolio cannot see gap 2 or gap 3 below; each stage still
  needs its own frozen performance unit before runtime code is written; and the
  plan document itself still shows the two-gap framing and the pre-`Iter` stage
  order. The pre-existing top-level `for (let ...)` global-lexical divergence
  the Stage Lex review surfaced is now
  [T084](T084-top-level-for-let-global-lexical-conflict.md).
- Next action: **[T083](T083-es2015-portfolio-coverage.md) first** -- it is a
  prerequisite for Stage Iter, not parallel work. A frozen unit names portfolio
  case ids as its targets, and no case in the 86 exercises `for-of`, spread or
  `Map`/`Set` iteration, so Stage Iter cannot name a gate target today: its
  benefit would be invisible to acceptance while any regression it caused
  elsewhere would be measured. So qualify policy **v8** with the eleventh
  `d3-delaunay` suite, commit the entry and v8 together, generate a fresh
  opportunity queue at that base, then freeze Stage Iter's plan under decision
  6's narrowed scope, and only then write runtime code. Decision 4's
  prerequisite is met: the attribution is frozen at
  [diagnostics/T082-iter](diagnostics/T082-iter/README.md) from job
  `20261212T094304Z-t082-iter-attribution`, and it narrowed the stage to the
  shared per-step path -- `for-of` costs 39.2x an index read for us against
  NG's 1.28x on a loop we already win 0.485x, the cost is per element not per
  loop, and it barely varies by iterator kind, a hand-written JS iterator being
  cheaper than our own built-in Array one. The two standing lessons from Stage
  A1 + Lex's four repair rounds are in the
  [A1+Lex evidence](diagnostics/T082-a1-lex/README.md).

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
   Discovered 2026-12-11 while sizing [T083](T083-es2015-portfolio-coverage.md)'s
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

## Lead decision 6 (2026-12-12): Stage Iter's scope, after its attribution

Decision 4 required a fresh attribution before any Stage Iter runtime code.
It is now frozen: [Stage Iter attribution](diagnostics/T082-iter/README.md),
job `20261212T094304Z-t082-iter-attribution` on the acceptance host, 16 cases
and two engines at 30 blocks, with a checksum-agreement gate passed before any
number was measured.

The attribution **narrows decision 4's scope to its first clause**. We are
twice as fast as NG on a plain indexed loop (0.485x) while `for-of` over the
same array costs 39.2x an index read for us against 1.28x for NG; the cost is
per element (~8,086) not per loop (~7,611 of setup); and it barely depends on
the iterator kind (6,322-8,101, against NG's 421-4,479), with a hand-written JS
object cheaper than our own built-in Array iterator. So the shared per-step
machinery is the cost and our built-ins add to the generic path rather than
bypassing it. Decisions, binding on later owners:

1. **Stage Iter is the shared per-step path only**: an in-dispatch
   `IteratorStep` that does not exit the inner loop, removing the generic
   `call_function`, the per-step argument `Vec` and the string-keyed `"done"`
   lookup from the step itself. Target: move `for-of`'s per-element cost toward
   the 206-instruction indexed-read floor we already beat NG on.
2. **The per-kind fast paths of decision 4 are deferred**, not cancelled, and
   are re-priced against a fresh attribution once the shared path lands. Five
   fast paths built on today's structure would each re-pay the cost that makes
   a plain JS object cheaper than our built-in array iterator.
3. **`for-of` loop setup is out of scope.** `GetIterator`/`IteratorClose` are
   ~7,611 instructions per loop, amortised to nothing past a few elements.
4. **The non-loop consumers stay out of this stage** -- `[...a]` (worst ratio
   at 19.32x), `f(...a)` and array destructuring are separate ops. They are in
   scope only where they share the per-step path, and `map_forof_entries`
   (30,002 per entry, two nested protocols) is its own later item.
5. **No number in the attribution is a gate**, per decision 5. Gates come from
   `benchmarks/policies/` bands; the attribution orders work.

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
