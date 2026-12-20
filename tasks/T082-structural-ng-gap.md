# T082: Structural QuickJS-NG gap closure

- Status: active.
- Implementation: A1+Lex (`87245c1e`), Iter+T0a+`t082-tax-fix` (`9b51fcae`, T084 `1b4bf41b`), D1 (`e34d11f9`), `t082-b1e` (`455779a9`), B2 (`0da7f45d`), Wave 3 (`48138837`), Wave 4+5 (`582fa5c3`), Wave 6 (`85eb88c2`), Wave 7 (`b06c1afc`), Wave 8 (`b51fd43d`), Wave 9 (`ee471934`), Wave 10 (`31445c53`), Wave 11 (`47e75965`), and Wave 12 (`t082-wave12`, `56193581`, Policy v8 `retained`) on `main`.
- Verified at: `56193581` (receipt `20261216T171520Z-t082-wave12-v8-decide` `c643350c...`, `decision: retained`, `reasons: []`, base `47e75965`: K=6 panel `20261216T154843Z-t082-wave12-v8-panel` 87/87 `pass`, Portfolio `0.9825–1.0132x` gm `0.9905x`, target K=6 `date-format-tofte 0.7151x`/`0.8094x` insns; 30-block formal `20261216T154844Z-t082-wave12-v8-formal` Broad25 **25/25 `<1.0x` NG** (`0.5430x`), Sent6 5/6 `<1.0x` NG (`0.7848x`; `recursive_call_tree 1.0052x` NG), Dev11 7/11 `<1.0x` NG (**`0.8952x` NG**; `immutable 0.9451x`/`1.171x`, `lodash 0.9842x`/`1.036x`, `meriyah 0.9890x`/`1.134x`, `moment 0.9931x`/`1.063x`), Ext45 35/45 `<1.0x` NG (`0.6774x`; `date-format-tofte 0.7111x`/`0.7985x` NG flipped `<1.0x` NG, `cdjs 0.9486x`), All87 **`0.9885x`/`0.6652x` NG** (`72/87 <1.0x` NG); held-out **`0.9844x`** 9/9 `pass`, 0 events; Test262 `42,672/42,672` 0 gap; see [unit index](performance-units/README.md)).
- Evidence: [staged plan](proposals/T077-structural-ng-gap.md), [attribution and ASM](diagnostics/T077-structural-ng-gap/README.md), [A1+Lex](diagnostics/T082-a1-lex/README.md), [Stage Iter](diagnostics/T082-iter/README.md), [Iter+T0a tax-fix](diagnostics/T082-tax/README.md), [Stage B attribution](diagnostics/T082-stageb/README.md).
- Unresolved: 14 cases remain `>=1.00x` NG at Q13 baseline `95fb0fbb` (`20261219T122158Z-t082-q13-prep-formal`, `summary.json` `11d4d222...`, `q13-queue.json` `40f1af21...`, All87 `0.6701x` NG, `73/87 <1.0x` NG: Broad 1 `property_write 1.009x`; Sent 1 `recursive_call_tree 1.017x`; Dev 3 `immutable 1.194x`, `meriyah 1.134x`, `lodash 1.047x`; Ext 9 SunSpider `crypto-md5 1.338x`, `access-nbody 1.207x`, `crypto-sha1 1.153x`, `math-partial-sums 1.141x`, `controlflow-recursive 1.119x`, `bitops-3bit-bits-in-byte 1.112x`, `bitops-nsieve-bits 1.103x`, `3d-raytrace 1.100x`, `bitops-bits-in-byte 1.042x`). `t082-wave13a` (`development/immutable/persistent`) closed-rejected after 2/2 K=6 attempts without merging runtime code (diagnostic branch `agent/t082-wave13a/agy` retained; Mechanism 1 got ~5% target speedup in Attempt 1 and failed on hot-loop codegen — per T022 rules the mechanism family is not banned, reopening requires a fresh profile and new frozen plan).
- Next action: paused after Wave 12 per user instruction (2026-12-17 CST); resumed 2026-12-19 CST (robustness + Wave 13); paused again by user instruction 2026-12-20 CST after Wave 13a (closed-rejected, 2/2 attempts). `t082-wave13b` (plan `d76213b9`, base `95fb0fbb`, target `development/meriyah/parse`) is unverified and unmeasured: attempt-1 implementation `7d80c6ab` on `agent/t082-wave13b/agy` (pushed for preservation, not merged) folds in a fix for a MegaTable correctness bug found before measurement (`MissingAppend` shared the Missing kind bits, so megamorphic reads returned `undefined` for keys inherited from a prototype with a writable data property; repro kept as a unit test), but `check.sh`, Miri, CI and binding differential fuzz did not finish, and no iMac job ran, so no attempt is spent. When resumed: run those gates on `7d80c6ab`, get an independent review of every path sharing the per-runtime MegaTable, then run the `t082-wave13b` K=6 panel, formal, held-out and decide on iMac.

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

## U1 / B1 / Stage E / Stage B2 / Wave 3–13

- `t082-b1e` (`455779a9`, Test262 0 gap): Lead Promotion (`20261214T024039Z`, `6ea720ec...`); all lanes & held-out (`0.9570x`, 9/9) improved; 4 mechanical items.
- `t082-b2` (`0da7f45d`, review `APPROVE`, Miri 28/28, Test262 0 gap): Lead Promotion (`20261214T055050Z`, `8b7c12e9...`, `failures: []`, sole mechanical item `audio-beat-detection` `1.0131x`); Dev11 `0.9291x`/`1.0345x` NG, All87 `0.9655x`/`0.7561x` NG, held-out `0.9336x` (9/9).
- `t082-wave3` (`48138837`, 100% safe Rust, reviews `APPROVE`, Test262 0 gap `49246499322`): unconditional Policy v8 `retained` (`20261214T101724Z`, `264ecc90...`, `reasons: []`); K=6 30/30 & 87/87 pass (`d3-delaunay 0.8938x`), Dev11 `0.9749x`/`1.0078x` NG, All87 `0.9809x`/`0.7418x` NG, held-out `0.9864x` (9/9, 0 events).
- `t082-wave45` (`582fa5c3`, reviews `707a331f` `APPROVE`, Miri 32/32, Test262 0 gap `49407739668`): unconditional Policy v8 `retained` (`20261214T235146Z`, `e906e8ef...`, `reasons: []`); K=6 30/30 `<1.00x` & 87/87 pass (`d3-delaunay 0.9483x`), Dev11 `0.9786x`/`0.9855x` NG, Sent6 `6/6 <1.0x` NG, All87 `0.9629x`/`0.7138x` NG (`67/87 <1.0x` NG), held-out `0.9753x` (9/9).
- `t082-wave6` (`85eb88c2`, reviews `707a331f` `APPROVE`, Miri 33/33, Test262 0 gap `49467274893`): unconditional Policy v8 `retained` (`20261215T062750Z`, `8ecd01f7...`, `reasons: []`); K=6 30/30 & 87/87 pass (`date-format-tofte 0.8971x`), Broad25 `25/25 <1.0x` NG, Sent6 `6/6 <1.0x` NG, Dev11 `0.9888x`/`0.9741x` NG, All87 `0.9852x`/`0.7039x` NG (`68/87 <1.0x` NG), held-out `1.0017x`/`0.9978x` insns (9/9, 0 events).
- `t082-wave7` (`b06c1afc`, reviews `707a331f` `APPROVE`, Miri 34/34, Test262 0 gap `49502943082`): unconditional Policy v8 `retained` (`20261215T103319Z`, `766dca5a...`, `reasons: []`); K=6 87/87 pass (`math-partial-sums 0.9334x`/`0.9027x` insns), formal `bitops-bitwise-and 0.9167x`, `math-partial-sums 0.9269x`, `hash-map 0.9552x`, All87 `0.7070x` NG (`68/87 <1.0x`), K=6 held-out `1.0127x`/`0.9994x` insns (9/9 `pass`).
- `t082-wave8` (`b51fd43d`, reviews `707a331f` `APPROVE`, Miri 35/35, Test262 0 gap `49544758820`): unconditional Policy v8 `retained` (`20261215T142017Z`, `adf9ee84...`, `reasons: []`); K=6 87/87 pass (`lodash/transform 0.8000x`/`0.7993x` insns, Portfolio gm `0.9845x`), formal Dev11 `0.9718x`/`0.9572x` NG, Ext45 `33/45 <1.0x` NG (`date-format-xparb 0.9553x` NG, `string-validate-input 0.9712x` NG, `string-base64 0.8120x`), All87 `0.7041x` NG, held-out **`0.9619x`** (9/9 `pass`, 0 events).
- `t082-wave9` (`ee471934`, reviews `707a331f` `APPROVE`, Miri 37/37, Test262 0 gap `49619877102`): unconditional Policy v8 `retained` (`20261215T204350Z`, `78c1699b...`, `reasons: []`); K=6 87/87 pass (`math-partial-sums 0.8795x`/`0.8898x` insns, Portfolio `0.9685–0.9907x` gm `0.9764x`), formal Broad25 `0.9731x`/`0.5540x` NG, Sent6 `6/6 <1.0x` NG, Dev11 `0.9636x`/`0.9225x` NG, Ext45 `0.9659x`/`0.6970x` NG `34/45 <1.0x` (`hash-map 0.9594x` NG), All87 **`0.9692x`/`0.6821x` NG (`70/87 <1.0x`)**, held-out **`0.9678x`** (9/9 `<1.0x` `pass`, 0 events).
- `t082-wave10` (`31445c53`, review `707a331f` `APPROVE`, Miri 38/38, Test262 0 gap `49696733049`): unconditional Policy v8 `retained` (`20261216T032233Z`, `07c8dd10...`, `reasons: []`); K=6 87/87 pass (`bitops-3bit-bits-in-byte 0.9248x`/`0.9857x` insns, Portfolio `0.9918–0.9946x` gm `0.9931x`), formal Broad25 **25/25 `<1.0x` NG** (`0.5494x`), Sent6 `5/6 <1.0x` NG, Dev11 `0.9917x`/`0.9152x` NG, Ext45 **35/45 `<1.0x` NG** (`0.6915x`), All87 **`0.9921x`/`0.6770x` NG (`71/87 <1.0x`)**, held-out **`0.9901x`** (9/9 `pass`, 0 events).
- `t082-wave11` (`47e75965`, review `707a331f` `APPROVE`, Miri 39/39, Test262 0 gap `49746863025`): unconditional Policy v8 `retained` (`20261216T090228Z`, `a8b2a1a6...`, `reasons: []`); K=6 87/87 pass (`d3-delaunay/tessellate 0.8650x`/`0.8814x` insns, Portfolio `0.9848–1.0181x` gm `0.9952x`), formal Broad25 **25/25 `<1.0x` NG** (`0.5467x`), Sent6 **6/6 `<1.0x` NG** (`0.7889x`, `recursive_call_tree 0.9892x` NG), Dev11 **7/11 `<1.0x` NG** (`0.9122x`, `d3-delaunay 0.8661x`/`0.9377x` NG), Ext45 **35/45 `<1.0x` NG** (`0.6865x`, `crypto-sha1 0.9208x`), All87 **`0.9945x`/`0.6730x` NG (`73/87 <1.0x`)**, held-out `1.0103x <= 1.0128x` (9/9 `pass`, 0 events).
- `t082-wave12` (`56193581`, review `707a331f` `APPROVE`, Miri 9/9 + 39/39, Test262 0 gap `49796623109`): unconditional Policy v8 `retained` (`20261216T171520Z`, `c643350c...`, `reasons: []`); K=6 87/87 pass (`date-format-tofte 0.7151x`/`0.8094x` insns, Portfolio `0.9825–1.0132x` gm `0.9905x`), formal Broad25 **25/25 `<1.0x` NG** (`0.5430x`), Sent6 `5/6 <1.0x` NG (`0.7848x`), Dev11 `7/11 <1.0x` NG (**`0.8952x` NG**, `immutable 0.9451x`, `lodash 0.9842x`), Ext45 `35/45 <1.0x` NG (`0.6774x`, `date-format-tofte 0.7111x`/`0.7985x` NG flipped `<1.0x` NG, `cdjs 0.9486x`), All87 **`0.9885x`/`0.6652x` NG (`72/87 <1.0x`)**, held-out **`0.9844x`** (8/9 `<1.0x`, 9/9 `pass`, 0 events).
- `t082-wave13a` (base `95fb0fbb`, frozen plan `5c711378` `0874263e...`, target `development/immutable/persistent`): **closed-rejected (`2/2` K=6 attempts spent, no Attempt 3; diagnostic branch `agent/t082-wave13a/agy` retained)**. Attempt 1 (`1da5077c`, `20261219T150058Z-t082-wave13a-v8-panel`): target `30/30 <1.0`, `target_aggregate 0.9457x`, `insns 0.9707x`, `wall_median 0.9532x`, rejected on `bitops-3bit-bits-in-byte` `+1.58%` insns / `+8.83%` wall (`frame` occupied `%r15` in `run_frame_dispatch_fast`). Attempt 2 (`2165e9f9`, `20261219T161807Z-t082-wave13a-r2-v8-panel`): `%r15` freed, but target missed payoff/noise/all-pairs gates (`wall_median 0.9665x`, `target_aggregate 0.9630x`) and `sentinel/capturing_closure_call` regressed across all six layouts (`1.0674x`). Mechanism 1 achieved ~5% target speedup in Attempt 1 and failed on hot-loop codegen; per T022 rules the mechanism family is not banned (reopening requires a fresh profile and new frozen plan).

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
