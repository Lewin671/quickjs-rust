# T081: `codegen-units=1` measurement recipe and layout policy v7

- Status: active — v7 is qualified and committed; the bridge measurement and the
  merge to `main` are what remain.
- Implementation: present on `agent/t081-cgu1-policy-v7/agy`. `RUST_RECIPE` and
  `Cargo.toml` are `codegen-units=1`, `layout_identity.OFFSETS` is
  `(0, 16, 32, 240, 512, 1008)`, the revision-build cache is keyed on a recipe
  digest, and `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json` is
  the qualified artifact.
- Verified at: `36641347` on the iMac, 2026-12-10. Twelve queue jobs
  (`20261210T102952Z-t081-build-matrix-r2` through
  `20261210T131723Z-t081-qualify`), every timing job with `--timing`, no
  disturbance above threshold. `layout_schedule_calibration --stage qualify`
  reported `qualified: true, failures: []`. Locally `767/767` benchmark tool
  tests, `104/104` unit plans, `performance-policy-audit.sh` ok, `check.sh`
  green.
- Evidence: [the job plan](diagnostics/T081-jobplan/README.md), the frozen
  [calibration plan](calibration-plans/T081.json), and §Results below. The
  artifact's own `evidence` block names its nine queue jobs, which
  `imac-bench.sh prune` protects because it reads `benchmarks/policies/*.json`.
- Unresolved: the bridge measurement (§Plan step 5); the merge to `main`; and
  the two consequences in §Results that are deliberate, not oversights.
- Next action: queue the bridge (`cgu=1` vs `cgu=16` at `94efda72` over the
  7-offset union, matched offset against matched offset), then merge.

## Goal

Replace the measurement recipe's `codegen-units=16` with `codegen-units=1` and
publish `imac-x86_64-rust1.95-fat1-layout-v7.json`, so that a per-case
instruction ratio off `1.000` means changed work and nothing else.

Under `lto="fat"` with `codegen-units=16`, rustc still runs the full per-CGU
`opt-level=3` pipeline before linking, so a size change anywhere moves its
greedy 16-bin merge and a pre-link inline can unswitch a loop in a function the
change never touched. That is why the binding `instruction_band` was `1.0069`
rather than `1.000` for 84 of the 86 cases, and it had twice been the thing that
had to be explained away rather than measured: Stage 17's
`jetstream3/hash-map 1.0013i` and Stage 18's `broad/array_allocation 1.00860i`,
a day of attribution each. `cgu=1` cuts `771 -> 61` changed symbols on a
representative pair and removes `-23/-58` `(%rbp)` spills from
`run_frame_dispatch::<false>` / `Vm::dispatch::<false>`.

Success criteria: (1) a qualified v7 whose `instruction_band` is at or near the
`1.01` floor `layout_rule.py:56` already applies, so the floor binds instead of
a drift allowance under it; (2) a documented statement of how Stage <= 18
figures relate to v7 ones; (3) the offset list's `mod 64` gap closed in the same
recalibration.

## Why one recalibration and not two

`layout_schedule_bands.estimate` derives every `wall_band` as
`spread(values) = max/min` over the six per-layout medians and every lane
ceiling from the spread of per-layout lane geomeans, so bands are a direct
function of `layout_identity.OFFSETS`. Changing the recipe and changing the
offsets each invalidate the same artifact and each need the same full A/A, so
doing them separately pays qualification twice. They go together.

## Decisions

### Recipe

`codegen-units=1`, everything else byte-for-byte as `RUST_RECIPE` has it today.
`Cargo.toml`'s release profile moves with it, keeping T047's workspace/harness
parity, because the configuration we measure should be the one we ship.

### Offsets: `64 -> 32`

`OFFSETS` becomes `(0, 16, 32, 240, 512, 1008)`.

Offsets must be multiples of `16`: the pad is one `.p2align 4` NOP atom ordered
before the natural symbol inventory, and `-align-all-functions=4` aligns every
function, so a non-multiple shift is absorbed by alignment padding and fails
`layout_variant_audit`'s `actual_uniform_shift` check. A uniform shift therefore
has exactly four phases `mod 64`. The current list realizes `{0, 16, 0, 48, 0,
48}`: phase `32` is never sampled, phase `0` three times, and `64` adds nothing
over offset `0` that the larger offsets do not already cover. The swap gives
`{0, 16, 32, 48, 0, 48}` — all four phases, and the Comet Lake 32-byte half-line
parity goes from `4/2` to `3/3` — at the same build cost.

**This does not fix the `mod 32` 50/50 artifact, and nothing can.** With
16-byte granularity `mod 32` has two residues and six offsets split `3/3`, so a
change that shifts a hot function `16 B` has every offset either double or
cancel the shift and the panel reports exactly half the alignment penalty. That
is a property of uniform 16-byte-granular shifts, not of the list. The rule
stays: report the two parity classes before calling such a case a regression. An
earlier note in [T077](T077-core-rebuild.md) claimed a future offset list could
fix this; that claim was wrong and is corrected there.

### Naming

`imac-x86_64-rust1.95-fat1-layout-v7.json`. The counter stays monotone across
the family rather than restarting at `v1`, so "v7" orders unambiguously against
v1..v6 in every record that cites a policy.

## Plan

Steps 1-4 are done. The retention prune landed in `imac-bench.sh` and reclaimed
`32.66 GiB` (free `11.96 -> 44.64 GiB`) by deleting only `*.asm`, which no record
cites; the job plan is in [diagnostics](diagnostics/T081-jobplan/README.md); the
twelve jobs ran in the fail-fast order it specified and v7 published. What
remains:

5. **Bridge — and it is not a conversion factor.** A stage figure is a
   candidate/base ratio in which **both roles were built with the same recipe**,
   so changing the recipe rescales no past ratio. There is no number to multiply
   `Dev10 0.98165` by, and a record implying otherwise would invite exactly that
   mistake. What the recipe moves is the noise floor and which cases show drift.
   So the bridge measures the **absolute** `cgu=1 / cgu=16` cost of one frozen
   revision (`94efda72`) across the 86 cases, and the record will state that
   Stage <= 18 ratios stay valid as measured, carrying v6's wider drift
   allowance rather than v7's. `layout_panel` refuses the pairing
   (`layout_panel.py:44-48` requires both matrices' `host` to equal the live
   `host_identity()`, and the recipe is part of that host) and `perf-compare.sh`
   cannot produce it (it builds both roles with the current checkout's recipe),
   so it runs on the raw `layout_variants` + `tools.benchmark.screen` path over
   the 7-offset union `{0, 16, 32, 64, 240, 512, 1008}`, pairing offset `k`
   against the same offset `k` and never a `32` against a `64`. Medians over
   `new6` and `old6` separately then isolate the `64 -> 32` swap from the recipe
   effect, which this calibration cannot do because it changed both at once.
6. **Merge** the branch to `main`, so no revision exists in which the recipe and
   the binding policy disagree.

## Prerequisites, and the two the lead changed

Six landed before any host time; all are in
[the job plan](diagnostics/T081-jobplan/README.md) §0.3 with file and line. The
audit ran the experiment rather than reasoning about it: with only `OFFSETS`
changed the benchmark tool tests went `767/767 -> 8` failures and `65` errors.
Two of the six were fixed structurally instead of locally:

1. **`scripts/lib.sh` would have silently measured the wrong binary.**
   `qjs_build_revision` cached under a directory *labelled* `compiler-fat16-abort-v1`
   and returned it whenever the file existed, never comparing `RUST_RECIPE`, so
   under `cgu=1` a cached `cgu=16` binary would be measured under a `cgu=1`
   attestation: no error, plausible numbers. Bumping the label to `fat1` would
   fix this migration and leave the identical trap armed for the next, so the
   key is now a digest of the recipe itself.
2. **`Cargo.toml` moved to `codegen-units = 1` too**, satisfying T047's
   workspace/harness parity test rather than relaxing it: the configuration we
   measure should be the one we ship.

## Scope

- Allowed paths: `tools/benchmark/`, `benchmarks/policies/`, `scripts/`,
  `docs/performance-workflow.md`, `docs/layout-policy-artifacts.md`,
  `docs/performance-knowledge.md`, this file, and — because changing `OFFSETS`
  rehashes protocol aggregates and changing the recipe breaks workspace/harness
  parity — `Cargo.toml`, `benchmarks/analysis.json`,
  `benchmarks/resource-analysis.json`, `benchmarks/performance-policy.json`.
- Forbidden paths: `crates/**` — this task changes no engine code. Any
  engine-visible change belongs to a performance stage, not to the instrument.
- Owner boundary: the lead owns the queue, the adjudication and the publish.
- Base sha: `94efda72`.

## Cost

Accepted deliberately: `+19 s` per build (`72 s` vs `53 s` locally) across every
variant of every future measurement; one full fresh A/A calibration; a new
policy artifact; and loss of direct comparability with every Stage <= 18 figure,
mitigated but not erased by step 5's bridge.

The reason to pay it now rather than later is that the comparability break is a
one-time cost that grows with every stage added under v6, while the drift it
removes has already twice forced a day of attribution. Immediately after a
merged stage, with `main` clean, is the cheapest moment this cost will ever
have.

## Results

`benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json`, sha256
`ac5ce05494576fb902d3b8097f2de1fa3d99dd2af3f277a7ce596d87b34fe941`, **qualified on
the first attempt** with `failures: []`, carrying v6's `held_out_rule` and
`formal_precision_rule` forward, and needing no power continuation at any stage.
The full record, including every case's band, is in
[diagnostics](diagnostics/T081-v7-qualification/README.md).

- **Instruction bands, the point of the exercise**: per-case median
  `1.00690 -> 1.00080`, an `8.6x` tightening, with **`85` of `86` cases at or
  below the `1.01` floor** `layout_rule.py:56` already applied — so the floor is
  now the binding number rather than a drift allowance underneath it, which was
  success criterion 1. A per-case ratio off `1.000` by more than `0.08%` now
  means changed work; under v6 anything under `0.69%` was unattributable, and
  establishing that twice cost a day each.
- **Wall bands tightened, against first appearances**: the maximum rose
  (`1.11317 -> 1.27602`) while the **median fell** (`1.05013 -> 1.03412`), and
  only `5` of `86` widened by over `2%`. The maximum is one case,
  `broad/array_allocation 1.0501 -> 1.2760` — the same case whose Stage 18 drift
  the lead misattributed, whose cause is an always-empty `holes: BTreeSet` built
  and dropped on every array literal, and which now also sets the `broad` lane's
  wall ceiling. Removing it is worth doing for that second reason.
- **What this data cannot say**: recipe and offsets changed in one calibration,
  deliberately, so the wall changes are not attributable to either alone. Only
  the bridge separates them.
- **Two deliberate consequences**: the nine frozen `tasks/performance-units/*.json`
  plans still name v6 and cannot run under the new recipe —
  `load_policy(live=True)` raises `host/recipe mismatch: recalibration required`,
  a loud and correct failure, and they are frozen evidence that must not be
  edited. `quick_triage.py` stays pinned to v5 for the same reason: its controls
  were fixed before its first run, so repointing it would destroy its own
  comparability.
- **Cost, measured**: twelve jobs, about `2.4 h` of host time against a `4.5 h`
  estimate; `46 s` per variant build under `cgu=1`.

## Acceptance

- [x] Retention prune implemented in the queue script and run: `32.66 GiB`
      reclaimed, free `11.96 -> 44.64 GiB`, no JSON or binary removed.
- [x] Recalibration job plan written with per-job wall-clock and disk estimates.
- [x] Three A2 lane sources plus held-out pilot collected under `cgu=1` and the
      new offsets, workers-4, disturbance below threshold throughout.
- [x] Canonical formal bundle collected with byte-identical roles.
- [x] Qualification reports `qualified: true`, `failures: []`.
- [ ] Bridge measured and the v6/v7 relationship recorded on `94efda72`.
- [ ] Recipe, `OFFSETS` and the artifact merged to `main` in one state;
      `check.sh` green; CI green.

## Verification: not started.
