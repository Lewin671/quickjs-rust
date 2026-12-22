# T077: In-place core rebuild

- Status: active. `T078` clean core (`22e8f8a6`), post-T078 `RegCode`
  optimizations (`aee01f17`–`427b8714`), and execution-core Stages 0–19 through
  `f3ffb695` (`S19.1` + `S19.2` Part C) are on `main`; structural QuickJS-NG gap
  work moved to [T082](T082-structural-ng-gap.md).
- Implementation: Stages 0–9, Stage 10 fallback exit (`FAST_CAPTURED_CELLS` +
  records), R1 compiled RegExp matcher, `S11V` verified views, Stages 12–18, and
  Stage 19 `S19.1` + `S19.2` Part C (`f3ffb695`) are on `main`; `S19.3` skipped,
  `S19.5`/`S19.6` deferred into T082 (`L2`/`B`); `S19.4` remains open.
- Verified at: `f3ffb695` (2026-12-11, Stage 19 `S19.1`+`S19.2` acceptance under
  `imac-x86_64-rust1.95-fat1-layout-v7.json`: formal 30-block + 30-pair 6-layout
  held-out `20261211T140322Z-t077-s19-accept` exit `0`, held-out
  `0.99949i / 0.99589w`; 86-case 6-layout portfolio
  `20261211T121205Z-t077-s19ab-rescreen-r2` `0.99310i / 0.99160w`, zero rejects).
- Evidence: [full stage log](archive/T077-core-rebuild-log.md) (Stages 0–19
  acceptance history & S1–S7 checklists), [Stage 19 proposal](proposals/T077-exec-core-stage19.md),
  [Stage 19 attribution](diagnostics/T077-stage19-attribution/README.md),
  [target design](../docs/design/core-rebuild.md), [baseline](diagnostics/T077-baseline.md).
- Unresolved: `S19.4` (bounded dynamic-append shared-transition promotion in
  `value/layout/edit.rs`), `plan.cell_slots` independent verification, open
  `S16.0` items 1 & 6, reverted `S16.2` scope, `S17.3` allocator/slab deferral,
  `pin_dispatch_regs` on non-x86_64, and `try_binary_slow` arity reduction (see
  "Open items and standing rules" below).
- Next action: keep `S19.4` queued behind [T082](T082-structural-ng-gap.md) on
  the iMac; preserve the standing measurement and codegen rules below.

## Summary of landed stages (T078 + Stages 0–19)

This task governs the in-place execution-core rebuild of `quickjs-rust` (this
Rust ECMA-262 JavaScript interpreter), measured against the C reference JS
engine `QuickJS-NG`. Full per-stage receipts, hashes, attributions, repair
records, and historical S1–S7 checklists live verbatim in
[full stage log](archive/T077-core-rebuild-log.md).

- **Foundation (`T078` + Stages 0–9, through `3d293f97`)**: clean `Runtime`/`Realm`
  API, single `RegCode` VM, safe cycle GC, `Latin1 | Wide` `JsString`, and
  execution-core Stages 0–9 (Stage 9 opaque packed `Value` + `HeapRc<T>` on
  `main`: dev `0.8766×`, ext `0.9280×`, portfolio `0.9186×`, held-out `0.8824×`).
- **Stage 10 fallback exit + R1 + S11V + Stages 12–18**: compiled RegExp
  bytecode matcher (R1, `faecd69b`), verifier-proven length-free views (`S11V`),
  contiguous params & IC streamlining (Stage 12), pointer `Pc<'s>` (Stage 13),
  in-dispatch JS-to-JS call/return frame switching (Stage 14, `d99523e8`),
  static local-authority elision (`FLAG_*_STATIC`, Stage 15, `661691c2`),
  op-pair branch-diversity preservation (`branch_diversity.rs`, Stage 16),
  single-borrow `TypedArray` + direct upvalues (Stage 17, `d6f7d5fb`), and
  in-dispatch `vm_fast_native` expansion + `Instanceof` + sloppy direct calls
  (Stage 18, `6314c1a6`, zero new `unsafe`).
- **Stage 19 zero-`dispatch.rs` half (`f3ffb695`, 2026-12-11)**: `S19.1`
  (`ee009737`, incl. removing always-empty `holes: BTreeSet` from
  `ArrayRef::with_dense_storage`) and `S19.2` Part C (`fc671f2b`) accepted and
  merged under `fat1-layout-v7`; `S19.2` Part B failed its `0 callq` pre-gate on
  an 8-argument ABI, so `S19.3` was skipped; `S19.5` and `S19.6` were deferred
  into [T082](T082-structural-ng-gap.md) (`L2` and `B`).
- **Closed items formerly tracked here**: `cgu=1` recipe & Policy v7 closed in
  [T081](archive/T081-cgu1-layout-policy-v7.md) (`ae81b4fb`); `tools/benchmark/symbols.py`
  CGU-copy summing bug fixed (`parse_nm` preserves per-copy tuples); Stage 18
  review conformance findings closed in [T079](archive/T079-regexp-test-exec-override.md)
  and [T080](archive/T080-object-tostring-hasown-conformance.md).

## Open items and standing rules

Still-open items tracked under T077:

1. **`S19.4` (queued behind T082)**: bounded dynamic-append shared-transition
   promotion in `value/layout/edit.rs` (`-2.92% moment` / `-0.30%` Dev10);
   object-layout work touching no `dispatch.rs`, queued behind T082's higher-reach
   stages on the iMac.
2. **Stage 20 arity item**: reducing `try_binary_slow`'s 8-argument ABI that
   defeated sibling tail calls in `S19.2` Part B (causing `S19.3` to be skipped).
3. **`plan.cell_slots` proof debt**: add an independent `verify_static_local_flags`
   pass that re-derives authority instead of trusting a frame-entry plan that
   misses class-body, private-member, and dynamic-scope captures.
4. **Open `S16.0` items** ([Stage 16 §7.5](proposals/T077-exec-core-stage16.md)
   items 1 and 6 only): period-1 runs (`op_a == op_b`) and bytecode-level layout
   sensitivity of elision coverage (item 7 closed by `S17.5`).
5. **Reverted `S16.2` scope**: dense `ArrayData` + unified inline `same_reg`
   `GetPropNamed` (any new version must be screened without `black_box(active)`).
6. **`S17.3` `HeapRc<T>` slab / single-threaded allocator fast path (deferred on
   arithmetic)**: size-class allocator costs `~106` retired instructions per
   alloc+free pair (all `33.65M` Dev10 allocs are `~3.8%`; `HeapRc<T>` caps at
   `~1.1%` gross). Note that global allocator cross-thread safety (`POOL.with`
   and `owner.load(Acquire)`) is unconditional, not gated on `--features agents`
   (`build_cache.py` must keep passing `--features agents`).
7. **`pin_dispatch_regs` on non-x86_64 targets**.
8. **Confirmed design constraints**: `S15.0` revert is confirmed (`7–8`-argument
   `#[cold]` helpers force outgoing stack args and spills in `try_binary_slow`);
   `S15.2` stays dropped; `S17.2` segment-level reference elision stays closed
   unless a different sub-step measurably changes its precondition.

Standing rules that outlive Stage 19:

- Gates come from `benchmarks/policies/` per-case bands, never from ad-hoc
  neutral rebuilds or forecasts, and the per-case instruction gate runs on the
  full portfolio, never a screen subset.
- No figure converts across a compiler-recipe boundary (`cgu=16` vs `cgu=1`);
  Stage `<= 18` ratios remain valid only as measured under `fat16`. Half-reporting
  of any `16 B` shift is structural; report both `mod 32` parity classes.
- `--timing` is required for any iMac job whose output includes a wall figure.
  A wait condition is not a success condition (`imac-bench.sh status` prints `done`
  for failed jobs too), and `screen` exiting `4` means *incomplete*, not failure.
- A six-layout screen at `3` pairs carries `decision_evidence: false` and screens
  only; acceptance needs `>= 5` pairs (held-out panel at `30` pairs).
- Frozen instruments (`quick_triage.py`, committed `tasks/performance-units/*.json`)
  are never repointed at a new policy, which destroys their comparability.

## Authority and scope

The lead supersedes the 2026-10-23 no-rewrite decision on 2026-10-29 after the
user authorizes large refactoring: correct, fast, advanced/reasonable/clear.
Route: in-place staged replacement inside qjs-runtime on main; no second engine,
tracing GC, FFI, Rust async, benchmark-specific recognizers or old-path fallback.
Keep slot/shared-cell identity. Delete replaced code within its replacement stage.

The [target design](../docs/design/core-rebuild.md) owns architecture. The lead owns integration/formal timing; this owner may merge main into its branch only when directed. Global/shared API changes have one owner.

## Stage acceptance (overrides ordinary unit gates for T077 only)

Every S1–S7 landing requires focused semantic tests, full `check.sh`, all NG fixtures and a complete configured `--exact --all` Test262 comparison with zero
gaps/no lost passes, no new exclusions; append the complete scan's burndown.
Curated slices alone cannot authorize a landing. Use debug stress modes below,
default/agents/perf-counters configurations and both production targets where
representation changes. No correctness waiver or silent fallback.

Freeze each stage's exact source base, deletions, APIs, case inventories and aggregate comparison rule **before code** in its implementation brief.
This is not a schema-3 leaf plan: T022's 5% payoff, finite attempt budgets and
instruction pre-gates do not govern rebuild stages. Existing collectors are
reused; their strict local rejection label is retained alongside lead decisions.
They do not yet encode this complete contract; never label it automated retained.

Measure development geomean, external aggregate, equal-case selection portfolio and held-out geomean against the preceding accepted milestone and fixed rebuild
baseline. A payoff stage improves **all four** (<1 with the existing formal
precision/health protocol); report cumulative NG ratios too. Local lane/case/
microbenchmark and RSS limits (per-case 1.10, geomean 1.05) are reports, not vetoes
when all overall aggregates improve. Missing/unhealthy evidence is not a waiver.
Held-out remains acceptance-only: no reading/profiling or scope selection; freeze
the candidate before collection, and report a failure to the lead without tuning
against individual held-out inputs.

An enabling stage may be neutral (no unresolved overall aggregate loss) only with its named payer. Development must improve at least every second
stage: S2 vs baseline, S4 vs S2, S6 vs S4, S7 vs S5. For these pairs compare the
unchanged accepted pair endpoints, not multiplied ratios from unrelated runs.
If a payer misses, stop the dependent sequence, diagnose on development and
repair/re-scope the stage for lead review; do not close on promised later gains.
Do not change the predeclared contract to fit results. A stage fallback is a
source revert to the last verified main milestone, never retained dual execution.

Rebuild baseline ([receipt](diagnostics/T077-baseline.md)): job `20261030T045926Z-core-rebuild-baseline`, source `6663738f`, 30 blocks: Rust/NG development **2.632**, external 0.911, selection 0.971, sentinel 1.046; A/A 1.000.
Bind its exact source/binary/corpus/recipe hashes when the lead records it.
T018's 2×-faster-than-NG per-case target stays open; architectural completion
plus aggregate improvement is progress, not proof of that campaign target.

## Throughput and verification

Lead serializes iMac timing (~9 min triage/~25 min 30-block comparison); retain
K=6, complete formal precision/health evidence, held-out 30 pairs and RSS >=15
alternating pairs using qualified host manifests. While an exact candidate is
measuring, implementers run correctness and design the next stage on isolated
branches; no source/result drift, host timing overlap or cancellation of others.
Every stage receipt records hashes, both relative baselines, deletions, counters,
all local regressions, aggregate results and the lead decision in the repository.
