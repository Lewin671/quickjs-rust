# T022: Evidence-bound performance priority controller

- Status: active; standing controller, serial and workers-4 schema-3 host policies qualified.
- Implementation: present; qualified iMac [v2](../benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v2.json)/[v3 +development](../benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v3.json)
  bind serial layout gates; [v4](archive/T059-held-out-layout-policy-v4.md) supplies serial held-out/lane gates. [v5](../benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v5.json) binds workers-4 collection; qualification is in [T060](archive/T060-parallel-layout-policy-v5.md). [V6](archive/T062-formal-precision-rule.md) changes prospective formal analysis only. [V7](archive/T081-cgu1-layout-policy-v7.md) adopted `codegen-units=1` (`fat1`), and [v8](../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v8.json) ([T083](archive/T083-es2015-portfolio-coverage.md), 11 development suites, 87 selection + 9 held-out) is the current binding iMac policy. Other hosts recalibrate.
- Verified at: 3be0ba66, final full/branch gates; 552 tests, 5170 Test262,
  91 plans independently checked. Qualification/live load recorded in T055.
  V5 qualification at f83cfe11 and its full gate at 76e456e8 are recorded in T060;
  v7 (`36641347`) and v8 (`861bdbfe`) qualifications are recorded in [T081](archive/T081-cgu1-layout-policy-v7.md) and [T083](archive/T083-es2015-portfolio-coverage.md).
  Legacy retained decisions remain verified only at their recorded revisions.
- Evidence: [T083 v8 qualification](diagnostics/T083-v8-qualification/README.md); [T055](archive/T055-layout-noise-control.md) owns B calibration and hashes; [T037](archive/T037-integration-batch-1.md) owns historical unstable-base decisions.
- Unresolved: ruleset check unconfigured; tooling does not yet encode the [overall-first rule](#overall-first-acceptance-user-rule-2026-10-22) (plans state it in prose); [T065 amendment](proposals/T065-core-migration-acceptance.md) is superseded; T077 uses its authorized milestone contract. **Whether to lower the `1.01` per-case instruction floor**, now priced in [diagnostics](diagnostics/T022-instruction-floor/README.md): v7's bands are `1.0008` on median, so `max(1.01, I_i)` sits `12x` above the measured noise. The floor **cannot reject on its own** — rejection needs a consistent excess *and* a median above `1.03` — so no floor down to `1.0010` would have rejected any accepted case in Stage 17 or 18; it governs labels, and the data supports `1.0030`-`1.0050` (no rejections, no `incomplete`, and it surfaces the `~0.8%` instruction rises on `broad/string_slice` and `broad/array_index_of` that Stage 18 shipped unexamined because `1.01` hid them). **Blocked on scope, not evidence**: `max(1.01, I_i)` is a published decision rule used twice above, the second time for held-out promotion under `six-layout-persistence-v4`, so changing it needs a new held-out rule version and a republished artifact, and must not happen inside a stage.
- Next action: freeze fresh schema-3 queue/unit plans against the qualified Policy v8 (`imac-x86_64-rust1.95-fat1-layout-v8.json`, 11 development suites, workers-4); preserve the independent promotion gates below.

Commands and interpretation: [the performance workflow](../docs/performance-workflow.md);
schemas and protocol mechanics: `docs/benchmarking.md`. This file states the rules.
## Goal

Govern optimization work on `quickjs-rust` (this Rust ECMA-262 JavaScript
interpreter) so a campaign does not spend successive commits on a low-reach leaf
path while larger gaps against the C reference JS engine (`QuickJS-NG`) remain.
The controller turns candidate/base/QuickJS-NG benchmark artifacts into a
current opportunity queue, binds each optimization to a predeclared plan, and
records an explicit retain/reject/inconclusive decision after measurement.

This is process infrastructure, not a new runtime fast path. It does not turn
variable GitHub-hosted preview numbers into fixed-hardware performance claims.

## Mechanism

1. `scripts/performance-decision.sh queue` consumes one exact preview bundle
   (`summary.json`, `report.json`, and `external-report.json`) and emits a
   SHA-bound queue of broad, sentinel, external and development opportunities above the campaign
   target ratio.
2. A future optimization declares
   `tasks/performance-units/<unit>.json` before implementation. The plan fixes
   its base SHA, queue SHA, target/control cases, profile receipts, general
   mechanism, semantic risks, fast gate, and two-attempt stop budget.
3. `validate-unit` refuses a stale queue, targets not backed by a profile, or a
   queue-mode plan that does not address a top-ranked opportunity. A lower
   priority task requires a written override rather than silently claiming ROI.
4. `decide` evaluates the candidate/base metrics against the frozen targets and
   controls. A complete promotion also requires complete broad/external
   evidence and zero Test262 parity gaps. Valid negative evidence is recorded
   as `rejected`; incomplete/noisy evidence is `inconclusive`, never progress.
5. A plan declaring `"unit_kind": "migration"` (schema 2) is a staged
   architectural program instead of a leaf fast path. Its intermediate stages
   are classified by `decide --mode stage` as `advance`, `abort`, or
   `inconclusive` against a regression budget, never as `retained` or
   `rejected`; the migration itself reaches the ordinary payoff gate only at
   its final stage. Full contract in `docs/benchmarking.md`.

## Evidence hardening (2026-09-05)

- Queue schema 2 binds all three engine identities and optionally ranks the
  generic sentinels. The CLI replays colocated raw evidence before queue or
  decision generation; source revisions, binary hashes and exact inventories
  must agree across lanes.
- `validate-unit --profile-root` reads content-hashed receipts and verifies the
  actual profile/workload assets against the queue candidate executable.
  `check-unit` remains an archival structural check.
- Decisions require at least 30 paired blocks, policy-versioned intervals, and all
  six sentinels. Promotion applies the regression ceiling to every broad and
  external case, not just the hand-selected controls.
- `python3 -m tools.benchmark.compare` produces a complete local bundle and
  lane-separated summary. Detailed commands and interpretation live in
  [the performance workflow](../docs/performance-workflow.md).

## Layout-robust decisions

New units use the host-bound schema-3 rule; adoption requires the qualified
policy produced under [T055](archive/T055-layout-noise-control.md). Older plans and their rejected budgets
are historical and never acquire an extra attempt from this rule change.

- Freeze targets/payoffs, controls, mechanism class, memory wall targets,
  offsets and the complete measurement/attempt budget before implementation.
- A target must beat both its payoff and reciprocal case wall band B_i,
  with every pair improving. A declared full panel uses all six target
  medians as an additional geometric aggregate; natural and panel targets
  both require every pair to improve.
- A control instruction change opens an event only when every pair exceeds
  max(1.01,I_i). A median-only excess is an unresolved instruction alert.
  A consistent excess with median above 1.03 rejects at the hard cap.
  Otherwise instructions alone do not reject: require all six matching
  layouts' wall medians above B_i to establish persistent cost.
- A single-layout wall median above B_i opens a wall event. Six medians
  above B_i reject, even with flat instructions; a complete mixed panel
  resolves the event as nonpersistent. An absent panel stays incomplete.
- Every lane and the equal-case portfolio have their own wall ceilings; a
  portfolio gain cannot hide a failed lane. Under v4 a natural lane excess is
  a lane event needing K=6; it rejects only if the six-layout geomean or every
  layout exceeds the ceiling (v2/v3: any layout). Formal intervals stay mandatory.
  Development-enabled policies add all ten programs (non-targets are controls)
  and their own lane ceiling. V2 remains valid without development references.
- Instruction-blind changes (Value, memory layout, allocation) predeclare
  memory-sensitive wall targets, always run K=6, retain resource evidence,
  and require longer formal wall evidence. Flat instructions do not waive
  costs. No post-failure target, offset or threshold selection.
- Held-out is mandatory promotion acceptance and never selects work. Under v4
  a program above B_i with every instruction pair above max(1.01,I_i) rejects;
  a wall-only program or lane excess needs the K=6 held-out panel and rejects
  only if all six exceed. Serial v2/v3 plans inherit v4's held-out gate; v5 uses its own workers-4 bands.
- New workers-4 plans bind v6 formal [two-look threshold precision](../docs/layout-policy-artifacts.md#prospective-formal-precision-v2); old plans keep their policy. Budgets do not reset.
- Every calibration/formal A/A automatically uses frozen precision allocation
  n=min(240,ceil(base_n*(h/.03)^2)); pilot retained; predicted stage then cap.
  At240 imprecise bands are diagnostic, mandatory K=6, including held-out
  and canonical formal cases under the old rule. Other payoff/budget/precision gates remain.
- Policy data is versioned/hash-bound to the host, compiler recipe and collection schedule.
  A different host or recipe recalibrates. Measurements use distinct stable
  equal-length binary paths created once. Apply the [load-only recovery contract](../docs/layout-policy-artifacts.md#load-only-pair-recovery);
  cap failures/formal DISTURBED jobs replace whole. Valid failures spend attempts.

K=6 is six screens, not six attempts; correctness, identity, formal precision and migration/payoff stay. Schema 1/2 keeps the
previous cycles-first rule for replay; schema 3 uses wall plus instructions.
Commands live in [the workflow](../docs/performance-workflow.md#screen-gate)
and artifact contracts in [benchmarking](../docs/benchmarking.md#layout-policy-and-panel-artifacts).

## Unstable frozen-base cases: lead amendment, 2026-10-12

This historical waiver applies to schema-1/2 decisions; schema 3 retains its
full wall-precision gates. The lead made this rule change on **2026-10-12**.
A frozen base can itself be imprecise; requiring every candidate to repair its
ratio would hold unrelated decisions hostage. A case can be unstable_on_base
only with same-protocol base/base A/A evidence at least as long as the bundle,
an A/A interval wider than the precision limit, and candidate/base instructions
inside that case's measured A/A instruction floor. Evidence is hashed into the
decision. Such a control uses the instruction gate; instruction growth fails.
It is excluded from timing precision readiness, never counted as a passed
target; a declared target remains inconclusive. Every other gate is unchanged.
The lead authorizes re-deciding the sealed batch-1 bundle with this evidence
before applying the split/re-measure rule. Mechanics and floor definition:
[benchmarking](../docs/benchmarking.md#unstable-frozen-base-evidence).

## Overall-first acceptance: user rule, 2026-10-22

The user set this standing rule (first applied in
[T066](archive/T066-size-class-allocator.md#lead-promotion-decision-2026-10-22)).
When every whole-portfolio measure is faster — development lane, external
lane, all-case portfolio, and held-out — a local measure that gets worse
(one lane ceiling, an individual microbenchmark or sentinel, peak RSS) does
not block promotion. Correctness and zero Test262 gaps are never waivable.
New plans state this rule when frozen, naming which gates are overall and
which are local, so it is never applied after seeing results. Local
regressions are recorded and reported, not hidden. RSS defaults: per-case
median ratio ≤1.10, development geomean ≤1.05, at least 15 alternating pairs.

For [T077](T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) only, the lead/user decision of 2026-10-29 replaces per-unit 5% payoff, attempt budgets and instruction pre-gates with its milestone contract. Other units keep the rules below.

## Why staged migrations exist

Single-attempt leaf rules closed every structural attempt after one implementation; a migration's early stages cannot pay for themselves. Stage gates keep every final standard and change only how work reaches it ([rationale](archive/T022-staged-migration-rationale.md)). An `abort` closes one implementation shape, not a mechanism family.

Raw timing artifacts remain outside Git. The queue and decision bind their
SHA-256 values so a small reviewable plan cannot be detached from its evidence.
For a migration whose plan freezes an older base, dispatch the hosted preview
from current `main` with that ancestor as `base_sha`; immediate-parent push
previews are useful incremental diagnostics but cannot satisfy the controller's
base-SHA binding.

## Scope

- Allowed paths: `tools/benchmark/**`, `scripts/performance-decision.sh`,
  `docs/benchmarking.md`, `tasks/performance-units/**`, and this task.
- Forbidden paths: runtime benchmark workarounds keyed to workload names,
  checksums, paths, or iteration counts; `third_party/**`.
- Owner boundary: serialize changes to benchmark policy/schema and global
  performance documentation on the integration branch.

## Acceptance criteria

- [x] The queue only ranks complete candidate/base/QuickJS-NG external rows
  and broad cases still above the campaign target.
- [x] A unit plan is SHA-bound to its exact evidence queue and base revision.
- [x] A plan cannot choose target cases after measurement, omit current profile
  coverage, or use an unexplained priority override.
- [x] Fast and promotion decisions distinguish retained, rejected, and
  inconclusive evidence, including zero-gap Test262 validation.
- [x] A staged architectural migration can reach that gate: its stages are
  judged against a bounded regression budget, measured cumulatively against one
  migration base, and an aborted stage closes an implementation rather than a
  mechanism family.
- [x] Promotion evidence that a single shared development host can produce:
  cycle-based decisions with a wall-time divergence guard.
- [ ] Add a repository ruleset-required `Performance decision` check once
  fixed-hardware or approved same-host promotion infrastructure is available.

## Verification

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover \
  -s tools/benchmark/tests -v
./scripts/performance-decision.sh --help
./scripts/check.sh
```

## Operating rule

The next runtime optimization starts by generating a queue from the exact
parent revision's preview artifact and profiling the top external
opportunities. The queue is a generated artifact: `performance-decision.sh
queue --output <path>` writes it under `target/`, and it is not stored in the
repository. Generate it for the revision being worked on; `validate-unit`
refuses a stale one. The work may proceed only after its plan passes
`validate-unit`. Each implementation attempt is first checked with the
layout-robust dual-metric screen; only a passing screen spends a formal run, and
screened units planned from the same queue may share one batched promotion
run (gates and batching rules in
[the performance workflow](../docs/performance-workflow.md#screen-gate)).
Exhausting the plan's attempt budget (`max_attempts`, at most two failed
screens) closes that mechanism and requires a new profile; it does not
justify another variation of the same leaf specialization.

A neutrality control must execute the path it is guarding. Broad portfolio
cases do not: at 100,000 nominal iterations `plain_function_call` performs five
real calls and `property_read` eleven real property operations, because the
loop is folded whole (measured before the loop-template plans were removed on
2026-10-09; re-check each case with counters before relying on it). Use
`benchmarks/generic-sentinels-manifest.json` and the `perf-counters` build to
control generic-path work.
