# T081: `codegen-units=1` measurement recipe and layout policy v7

- Status: closed, complete. Merged to `main` as `ae81b4fb` with `check.sh` and
  CI green; branch `agent/t081-cgu1-policy-v7/agy` deleted after proving it an
  ancestor of `main`.
- Implementation: on `main`. `RUST_RECIPE` and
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
- Evidence: [the job plan](diagnostics/T081-jobplan/README.md), the
  [qualification record](diagnostics/T081-v7-qualification/README.md), the
  [bridge](diagnostics/T081-bridge/README.md), the frozen
  [calibration plan](calibration-plans/T081.json), and §Results. The artifact's
  own `evidence` block names its nine queue jobs, which `imac-bench.sh prune`
  protects because it reads `benchmarks/policies/*.json`.
- Unresolved: nothing in this task. The two consequences in §Results are
  deliberate rather than oversights, and the frozen v6 plans failing loudly
  under the new recipe is the intended behaviour.
- Next action: none. Performance work resumes at T077 Stage 19, which must
  start from a fresh 86-case attribution under this recipe rather than the
  queue carried under v6.

## Goal

Replace the measurement recipe's `codegen-units=16` with `codegen-units=1` and
publish `imac-x86_64-rust1.95-fat1-layout-v7.json`, so that a per-case
instruction ratio off `1.000` means changed work and nothing else.

Under `lto="fat"` with `codegen-units=16`, rustc still runs the full per-CGU
`opt-level=3` pipeline before linking, so a size change anywhere moves its
greedy 16-bin merge and a pre-link inline can unswitch a loop in a function the
change never touched. That is why the binding `instruction_band` was `1.0069`
rather than `1.000` for 84 of the 86 cases, and it had twice cost a day of
attribution to explain away rather than measure: Stage 17's
`jetstream3/hash-map 1.0013i`, Stage 18's `broad/array_allocation 1.00860i`.
`cgu=1` cuts `771 -> 61` changed symbols on a representative pair and removes
`-23/-58` `(%rbp)` spills from `run_frame_dispatch::<false>` /
`Vm::dispatch::<false>`.

Success criteria, all met: (1) a qualified v7 whose `instruction_band` is at the
resolution of real work rather than of build drift; (2) a documented statement
of how Stage `<= 18` figures relate to v7 ones — the answer is that they do not
convert; (3) the `mod 64` offset gap closed — met mechanically, though the
bridge then showed the gap never mattered (§Decisions).

## Decisions

Both changes went into **one** recalibration: `layout_schedule_bands.estimate`
derives every band from `spread(values) = max/min` over the six per-layout
medians, so bands are a direct function of `layout_identity.OFFSETS`, and
recipe and offsets each invalidate the same artifact and each need the same
full A/A. Separately would pay qualification twice. The price is that this
calibration alone cannot attribute its wall changes to either one; the bridge
is what recovers that.

### Recipe

`codegen-units=1`, everything else byte-for-byte as `RUST_RECIPE` has it today.
`Cargo.toml`'s release profile moves with it, keeping T047's workspace/harness
parity, because the configuration we measure should be the one we ship.

### Offsets: `64 -> 32`, and it bought nothing

`OFFSETS` becomes `(0, 16, 32, 240, 512, 1008)`. Offsets must be multiples of
`16` (the pad is one `.p2align 4` NOP atom and `-align-all-functions=4` aligns
every function, so a non-multiple shift is absorbed by alignment padding and
fails `layout_variant_audit`'s `actual_uniform_shift` check), so a uniform
shift has four phases `mod 64`. The old list realizes `{0, 16, 0, 48, 0, 48}`,
never sampling phase `32`; the new one realizes `{0, 16, 32, 48, 0, 48}`.

**That argument was formally true and operationally empty.** The bridge
measured it: the new list's wall spread — the quantity a band is derived from —
is marginally *narrower*, `19` of `86` cases are wider under the old list
against `15` under the new, `52` agree within `0.1%`, and offset `32` is an
extreme as often as `64` was. The lists are interchangeable for band
derivation, so **v7's tightened bands come from the recipe alone**. The swap is
harmless and kept; reverting it would cost a full A/A to gain nothing. Figures
in [diagnostics](diagnostics/T081-bridge/README.md).

**Neither list fixes the `mod 32` 50/50 artifact, and nothing can**: with
16-byte granularity `mod 32` has two residues and six offsets split `3/3`, so
the panel reports exactly half of any `16 B` shift's penalty. That is a
property of uniform 16-byte-granular shifts, not of the list; the rule is in
[performance-knowledge](../docs/performance-knowledge.md). An earlier note in
[T077](T077-core-rebuild.md) claimed a future list could fix it; it was wrong
and is corrected there.

### Naming

`imac-x86_64-rust1.95-fat1-layout-v7.json`. The counter stays monotone across
the family rather than restarting at `v1`, so "v7" orders unambiguously against
v1..v6 in every record that cites a policy.

## Plan

Steps 1-4 done: the retention prune landed in `imac-bench.sh` and reclaimed
`32.66 GiB` (free `11.96 -> 44.64 GiB`) by deleting only `*.asm`, which no
record cites, and the twelve jobs ran in the fail-fast order
[the job plan](diagnostics/T081-jobplan/README.md) specified.

5. **Bridge — done, and it is not a conversion factor.** A stage figure is a
   candidate/base ratio in which **both roles were built with the same recipe**,
   so changing the recipe rescales no past ratio: there is no number to multiply
   `Dev10 0.98165` by. It therefore measured the **absolute** `cgu=1 / cgu=16`
   cost of one frozen revision (`94efda72`) over the 7-offset union, matched
   offset against matched offset, on the raw `layout_variants` +
   `tools.benchmark.screen` path, because `layout_panel` refuses a cross-recipe
   pair and `perf-compare.sh` cannot build one
   ([diagnostics](diagnostics/T081-bridge/README.md)).
6. **Merge** to `main`, so no revision exists in which the recipe and the
   binding policy disagree.

## Prerequisites, and the two the lead changed

Six landed before any host time; all are in
[the job plan](diagnostics/T081-jobplan/README.md) §0.3 with file and line. Two
were fixed structurally instead of locally:

1. **`scripts/lib.sh` would have silently measured the wrong binary.**
   `qjs_build_revision` cached under a directory *labelled*
   `compiler-fat16-abort-v1` and returned it whenever the file existed, never
   comparing `RUST_RECIPE`, so under `cgu=1` a cached `cgu=16` binary would be
   measured under a `cgu=1` attestation: no error, plausible numbers. Bumping
   the label to `fat1` would fix this migration and leave the trap armed for the
   next, so the key is now a digest of the recipe itself.
2. **`Cargo.toml` moved to `codegen-units = 1` too**, satisfying T047's
   workspace/harness parity test rather than relaxing it: the configuration we
   measure should be the one we ship.

## Scope

- Allowed paths: `tools/benchmark/`, `benchmarks/policies/`, `scripts/`,
  `docs/performance-{workflow,knowledge}.md`,
  `docs/layout-policy-artifacts.md`, this file, and — because `OFFSETS` rehashes
  protocol aggregates and the recipe breaks workspace/harness parity —
  `Cargo.toml`, `benchmarks/{analysis,resource-analysis,performance-policy}.json`.
- Forbidden paths: `crates/**` — this task changes no engine code. Any
  engine-visible change belongs to a performance stage, not to the instrument.
- Owner boundary: the lead owns the queue, the adjudication and the publish.
- Base sha: `94efda72`.

## Cost

Accepted deliberately: `+19 s` per build locally across every variant of every
future measurement; one full fresh A/A calibration; a new policy artifact; loss
of direct comparability with every Stage `<= 18` figure, bounded but not erased
by the bridge; and, now measured, `+0.37%` retired instructions in the shipping
configuration at no wall cost.

Paid now rather than later because the comparability break is a one-time cost
that grows with every stage added under v6, while the drift it removes had
already twice forced a day of attribution. Immediately after a merged stage,
with `main` clean, is the cheapest moment it will ever have.

## Results

`benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json`, sha256
`ac5ce05494576fb902d3b8097f2de1fa3d99dd2af3f277a7ce596d87b34fe941`, **qualified on
the first attempt** with `failures: []`, carrying v6's `held_out_rule` and
`formal_precision_rule` forward, and needing no power continuation at any stage.
The full record, including every case's band, is in
[diagnostics](diagnostics/T081-v7-qualification/README.md).

- **Instruction bands, the point of the exercise**: per-case median
  `1.00690 -> 1.00080`, an `8.6x` tightening. A per-case ratio off `1.000` by
  more than `0.08%` now means changed work; under v6 anything under `0.69%` was
  unattributable, and establishing that twice cost a day each.
- **What this did *not* buy, correcting the lead's own earlier framing**: it did
  not tighten any gate. `layout_rule.py:56` takes
  `max(1.01, instruction_band)`, and the band exceeded `1.01` for `2` of `86`
  cases under v6 and for `1` under v7, so the effective per-case instruction
  gate was `1.01` before and is `1.01` now — marginally *looser*, by one case.
  The `1.0069` median band was never the gate for the other `84`; the floor was
  already binding. **v7 bought attribution resolution, not gate precision**, and
  Stage 19 therefore faces exactly the bar Stage 18 did. An earlier wording here
  and in [the qualification record](../diagnostics/T081-v7-qualification/README.md)
  said the floor "now binds instead of a drift allowance under it", conflating
  the A/A noise floor with the verdict threshold; the merge commit `ae81b4fb`
  carries the same conflation and cannot be rewritten.
- **Open question this creates, since priced and handed to
  [T022](../T022-performance-priority-controller.md)**: with bands at `1.0008`
  the `1.01` floor is `12x` the measured noise. The measurement is in
  [diagnostics](../diagnostics/T022-instruction-floor/README.md) and the fear
  that motivated caution was misplaced: the floor **cannot reject on its own**,
  because rejection also requires a median above `1.03`, so no floor down to
  `1.0010` would have rejected any accepted case in Stage 17 or 18. It governs
  labels. It is blocked on scope instead — `max(1.01, I_i)` is a published
  decision rule that held-out promotion shares under
  `six-layout-persistence-v4`.
- **Wall bands tightened, against first appearances**: the maximum rose
  (`1.11317 -> 1.27602`) while the **median fell** (`1.05013 -> 1.03412`), with
  only `5` of `86` widening by over `2%`. The maximum is one case,
  `broad/array_allocation 1.0501 -> 1.2760`, whose always-empty `holes: BTreeSet`
  per array literal also sets the `broad` lane's wall ceiling; the bridge shows
  its `0.894-1.263` cross-offset wall spread is the widest of all `86`, so the
  band is the case's own sensitivity, not a v7 artifact.
- **The bridge, which separates recipe from offsets**: at `94efda72`, `cgu=1`
  retires `+0.37%` more instructions portfolio-wide and is **wall-neutral**
  (`0.99995`), with `sentinel` the one adverse lane (`1.01288` wall at `0.99831`
  instructions). **`13` of `86` cases move more than `1%` on instructions** with
  no source change, which is why no cross-recipe comparison is admissible and
  why Stage `<= 18` figures stay valid exactly as measured, carrying v6's wider
  allowance. The offset swap contributed nothing (§Decisions).
  `broad/array_allocation` at `0.98468` confirms the Stage 18 mechanism from the
  other side: `cgu=1` keeps the `BTreeMap::drop` early return the `cgu=16`
  partition had lost.
- **Two deliberate consequences**: the nine frozen
  `tasks/performance-units/*.json` plans still name v6 and cannot run under the
  new recipe — `load_policy(live=True)` raises `host/recipe mismatch:
  recalibration required`, a loud and correct failure, and they are frozen
  evidence that must not be edited. `quick_triage.py` stays pinned to v5 for the
  same reason: its controls were fixed before its first run.
- **Cost, measured**: twelve jobs, `~2.4 h` of host time against a `4.5 h`
  estimate; `46 s` per variant build; the bridge a further `3603 s`.

## Acceptance

- [x] Retention prune implemented in the queue script and run: `32.66 GiB`
      reclaimed, free `11.96 -> 44.64 GiB`, no JSON or binary removed.
- [x] Recalibration job plan written with per-job wall-clock and disk estimates.
- [x] Three A2 lane sources plus held-out pilot collected under `cgu=1` and the
      new offsets, workers-4, undisturbed.
- [x] Canonical formal bundle collected with byte-identical roles.
- [x] Qualification reports `qualified: true`, `failures: []`.
- [x] Bridge measured and the v6/v7 relationship recorded on `94efda72`:
      `+0.37%` instructions, wall-neutral, no conversion factor exists.
- [x] Recipe, `OFFSETS` and the artifact merged to `main` in one state
      (`ae81b4fb`); `check.sh` green locally; CI run `48612345151` success.

## Verification

`check.sh` green on `7a2d4035` (Test262 subset `5176/5176`);
`validate-agent-branch.sh` exit `0` against base `94efda72`, `25` files all in
§Scope with `crates/**` untouched. The bridge's guard proved seven distinct
binary pairs and its `cgu=1` binary reproduced the frozen `portfolio_image`.
