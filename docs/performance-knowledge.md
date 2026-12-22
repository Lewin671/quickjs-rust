# Durable performance knowledge

Durable rules for making `quickjs-rust`—a Rust ECMA-262 (ES2025) JavaScript
bytecode interpreter (`qjs`) benchmarked against the C JavaScript engine
`QuickJS-NG`—fast across revisions. Read before any performance unit.

Admission rule: an entry belongs here only if it would still hold after a
major refactor. It is a rule with its reason. It carries no measured
numbers, dates, offsets or commit hashes. Ratios, rankings, per-operation
costs, profile conclusions and falsified mechanisms are state: they live in
the unit plans and task files, bound to a base revision, and dated observations
live in [the archive](../tasks/archive/performance-observations.md).

The procedure is in [performance-workflow.md](performance-workflow.md);
tool and artifact meanings are in [benchmarking.md](benchmarking.md).

## Measuring

- **Judge CPU work by cycles; keep wall time beside them.** Background load
  moves wall time far more than cycles or instructions. Cycles include
  cache misses and stalls but exclude time off-CPU, so a wall-time
  regression that cycles do not show is a real cost the counters cannot see.
- **Measure the noise floor, do not assume it.** Compare a binary against a
  byte-identical copy of itself on the same host and harness. A difference
  inside that spread demonstrates nothing. The floor depends on machine and
  corpus, so re-measure it.
- **Judge a unit on the lane geomean.** An aggregate over many cases
  resolves much smaller effects than one case. Attribute a single-case
  change only when it exceeds that case's own same-binary spread.
- **Compare like with like.** Candidate and base run through the same
  harness, with the same build recipe, interleaved on one host. The path of
  a script or a binary can change its timing, so never compare numbers
  taken along different paths, and warm each new binary once first.
- **Keep samples long enough.** Short runs are dominated by startup, timer
  resolution and scheduling. Raise iterations until a sample clears the
  harness minimum; do not add repetitions of a too-short sample.
- **Measure one operation by increment.** An empty loop body often runs on
  a different tier, so subtracting it measures a tier change. Time N and 2N
  operations in the same body shape, after confirming both run on one tier.
- **Split a slow case into micro-pieces.** Time each piece at N and 2N on
  this engine and on the reference. A piece whose cost grows faster than N,
  or whose increment is far above the reference's, is the one to fix; the
  whole-case ratio hides which piece that is.
- **Serialize timing.** Concurrent builds, tests or agents corrupt timings and turn
  slow cases into spurious timeouts; write code in parallel, measure one at a time.
- **Separate process layout from execution drift.** Nearly equal retired
  instructions do not imply stable latency or a startup-selected mode. Check
  per-process distributions and execution segments, then correlate backing
  stores and scratch/stack addresses with the slow samples. Fixed argv/env
  and disabled ASLR need not fix the actual entry stack. A diagnostic
  logger can itself change layout; confirm the uninstrumented spread and
  keep diagnostic timings out of promotion evidence; revision-bound evidence
  is in [the owning task](../tasks/archive/T038-audio-dft-variance.md).
- **Diagnostic builds never time.** `perf-counters` adds work; use it only to count and trace.
- **Benchmark builds always enable `--features agents`.** `tools/benchmark/build_cache.py`
  passes `--features agents` for baseline comparability; do not change it, and treat
  optimizations gated off under `feature = "agents"` as inactive in measured builds.
- **Judge the external lane on a layout-averaged median.** The formal comparison is single-layout, so its lane
  figure carries a fixed placement offset of roughly `0.5%` (`2%` per case) that 30 blocks of timing cannot average
  away. Decide the external gate on the median of all cases across the full `layout_variants` offset list, at the
  same `< 1.000` threshold. Lanes whose instruction counts change are judged on the formal.
- **Gate small-loop non-call cases on a cross-layout median, and read wall as a 50/50 mix.** Single-layout tight-loop
  screens swing over `10%` purely from `mod 32`/`mod 64` placement on identical code, so adjudicate non-call gates on the
  `layout_variants` cross-layout median, running the whole offset list, never a subset. But offsets must be multiples of
  `16` (the pad is `.p2align 4` and `-align-all-functions=4` aligns every function), so `mod 32` has only two residues and
  the list splits 3/3 between them: when a change shifts a hot function `16 B`, every offset either doubles or cancels the
  shift and the panel reports exactly **half** the alignment penalty, never zero and never all of it. That is structural —
  no offset list fixes it. It split `34` of `86` cases' wall by over `3%` along that parity in Stage 18 and pushed a case
  past its band at identical instructions, so report the two classes first ([Stage 18](../tasks/proposals/T077-exec-core-stage18.md)).
- **A changed instruction count is never placement, but not always real work.** No number of layouts explains a
  per-case ratio off `1.000`; with more than one codegen unit it can still be build partitioning, a size change
  elsewhere moving rustc's CGU merge ([Stage 17](../tasks/proposals/T077-exec-core-stage17.md)). The recipe pins one
  unit to remove that — so **a ratio is valid only against its own recipe**: a recipe change voids it, never rescales it.
- **Read the binding per-case bands in `benchmarks/policies/` before setting a gate.** The artifact records A/A bands *per
  case* for this host/toolchain/recipe (not one number for all), that CGU drift included, the verdict code floors them at
  `1.01`, and it outranks ad-hoc rebuilds: **a tighter gate rejects good work**, and a figure inside a band is not a win.
- **Local `aarch64` instruction pre-checks are a directional filter, never a gate.** A local `aarch64` pre-check can clear a change that regresses `x86_64` instructions because the two toolchains inline cold helpers differently; confirm hot-helper codegen with `x86_64` `objdump` and adjudicate on the target host.

## Knowing what a benchmark exercises

- **A neutrality control must execute the path it guards.** A loop that a
  tier folds or specializes whole performs almost none of its nominal
  operations. Confirm with execution counters or the trace that a case runs
  the path in question before using it as a control.
- **Find the blocker before changing code.** Use the trace histograms and a
  profile of the exact binary to name the instruction, shape or call that
  keeps work on the slow path. A suspected cost is not a reason to optimize.
- **Inclusive profile fractions overlap.** Samples attributed to a caller
  include its callees; never add inclusive fractions as independent costs.

## Codegen

- **Unrelated edits change inlining and layout.** Adding code elsewhere in a
  crate can stop the compiler inlining or unrolling a hot function. When a
  case regresses without an explanation, diff symbol sizes between the two
  builds before blaming the change's logic, and pin load-bearing helpers
  with `#[inline(always)]` or `#[inline(never)]`.
- **Hot code placement is an input, so pin it.** Where a function lands
  decides which cache sets and predictor entries its loops share. An edit
  that only moves hot code can change cycles at identical instruction
  counts. Keep the hot functions in the linker order file and regenerate it
  in the commit that adds a hot function; a stale file surfaces as a
  regression several commits later, where no per-commit comparison sees it.
- **An executor's address and its callees' addresses both matter.** An order alone does not hold them, because
  functions placed earlier change size with most edits. Give the executor and each hot callee a fixed slot and re-pin
  after every change to them. The fast address window depends on the executor revision, so a formerly good offset can
  become the degraded one: re-scan the controls instead of treating a default offset as universal; revision-bound
  evidence is in [the owning task](../tasks/archive/T037-integration-batch-1.md#placement-check).
- **Keep an executor in its caller's codegen unit.** A generic dispatch
  loop is instantiated where it is called; moving that caller to another
  module recompiles the loop differently.
- **Know each case's codegen band.** Functions holding a dispatch loop are compiled differently after edits
  anywhere in the crate, which moves call-heavy cases at identical execution counts. The band is the one in
  `benchmarks/policies/`, not one you re-measure per change; judge a control regression on the aggregate, with
  every other hot function byte-identical.
- **Price the allocator before planning work that removes allocations.** A large allocation count is not a cost. This
  engine's size-class allocator costs only `~106` retired instructions per alloc+free pair, so all of Development's
  `33.6M` allocations are `~3.8%` of its instructions, removing `14.8%` of them bought `<= 0.56%`, and one extra
  discriminant branch per read cancelled that ([Stage 18](../tasks/proposals/T077-exec-core-stage18.md)).
- **Hand a dispatch loop the storage, not its owner.** Reaching a register
  file through its owning struct adds a pointer load the loop cannot keep
  in a register. When instructions fall and cycles rise, suspect an extra
  indirection before alignment.
- **Keep hot dispatch arms tiny.** Growing an arm of a hot interpreter
  `match` perturbs register allocation and placement for the whole loop and
  can slow workloads that never reach the arm. Put new work behind one
  out-of-line call from the arm, and measure the aggregate even when the
  change only adds a case.
- **Lowering must not make repeated op-pair sequences branch-identical.**
  Eliding per-instruction checks can collapse distinct dynamic paths across
  repeating op pairs into one branch-history trajectory, aliasing history-indexed
  predictors in dispatch and unchanged callees and hurting IPC even as instructions
  fall ([Stage 16 attribution](../tasks/diagnostics/T077-stage16-attribution/README.md)).
- **Dispatch loops spill when their inlining graph moves.** Edits to strings, `Value`, or callees can grow the hot loop and add spills with no logic change ([T058](../tasks/archive/T058-instruction-diagnosis.md), [T063](../tasks/archive/T063-instruction-diagnosis.md)); compare hot-loop size and stack reloads across release builds and keep an instruction-sensitive control (`property_dynamic_read`, `recursive_call_tree`) in triage.

## Correctness while optimizing

- **"An older build fails too" needs a bisect.** Reproducing a bug on an
  earlier build does not show it predates your change.
- **Make possible hangs fail.** A test for a loop or control-flow change
  carries an in-script guard counter that throws past a bound, so a hang
  fails fast instead of stalling CI.
- **A faster wrong answer is a regression.** A benchmark's stdout sentinel
  only proves it reached the end; rely on the workload's own validation and
  Test262 for correctness.
