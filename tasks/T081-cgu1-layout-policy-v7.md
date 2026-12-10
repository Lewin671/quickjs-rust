# T081: `codegen-units=1` measurement recipe and layout policy v7

- Status: active.
- Implementation: none. Nothing in `tools/benchmark/` or `benchmarks/policies/`
  has changed yet; `imac-x86_64-rust1.95-fat16-layout-v6.json` remains the only
  binding artifact and `RUST_RECIPE` still passes `codegen-units=16`.
- Verified at: architecture read only, on `main` `94efda72` (2026-12-10). The
  qualification pipeline was read end to end (`layout_schedule_bands.py`,
  `layout_qualification.py`, `layout_held_out_policy.py`, `layout_variants.py`,
  `layout_identity.py`) to establish feasibility and the exact input inventory.
  No measurement has been taken under the new recipe.
- Evidence: this file; the Stage 17 and Stage 18 drift records
  ([Stage 17](proposals/T077-exec-core-stage17.md),
  [Stage 18](proposals/T077-exec-core-stage18.md)); the v5 recalibration
  precedent ([T060](archive/T060-parallel-layout-policy-v5.md)).
- Unresolved: the whole measurement sequence below, and the cost question in
  §Cost. No band, ceiling or offset has been measured under `cgu=1`.
- Next action: §Plan step 1 — land the retention prune so the iMac has room for
  the recalibration, then step 2's job plan.

## Goal

Replace the measurement recipe's `codegen-units=16` with `codegen-units=1` and
publish `imac-x86_64-rust1.95-fat1-layout-v7.json`, so that a per-case
instruction ratio off `1.000` means changed work and nothing else.

Under `lto="fat"` with `codegen-units=16`, rustc still runs the full per-CGU
`opt-level=3` pipeline before linking, so a size change anywhere moves its
greedy 16-bin merge and a pre-link inline can unswitch a loop in a function the
change never touched. That is why the binding `instruction_band` is `1.0069`
rather than `1.000` for 84 of the 86 cases, and it has twice been the thing that
had to be explained away rather than measured:

- Stage 17: `jetstream3/hash-map 1.0013i`, first attributed to a
  `prepare_full_frame_into_storage` split that turned out to run twice in that
  case.
- Stage 18: `broad/array_allocation 1.00860i`, from
  `<BTreeMap<usize, SetValZST> as Drop>::drop` losing a `root == null` early
  return (`+10i` x `2.88M` array literals = `+0.855%` against a measured
  `+0.860%`), gone again in the shipping build because the partition moved
  once more.

Both were resolved correctly, but each cost a day of attribution to establish
that the instrument moved rather than the engine. `cgu=1` cuts `771 -> 61`
changed symbols on a representative pair and removes `-23/-58` `(%rbp)` spills
from `run_frame_dispatch::<false>` / `Vm::dispatch::<false>`.

Success criteria:

1. A qualified `fat1-layout-v7` artifact whose `cases[*].instruction_band` is at
   or near the `1.01` floor that `layout_rule.py:56` already applies, so the
   floor becomes the binding number instead of a drift allowance under it.
2. A documented conversion between v6 and v7 figures, so Stage <= 18 results
   stay interpretable rather than being silently abandoned.
3. The offset list's `mod 64` gap closed in the same recalibration.

## Why one recalibration and not two

`layout_schedule_bands.estimate` derives every `wall_band` as
`spread(values) = max(values) / min(values)` over the six per-layout medians,
and every lane ceiling from the spread of per-layout lane geomeans. The bands
are therefore a direct function of `layout_identity.OFFSETS`. Changing the
recipe and changing the offsets each invalidate the same artifact and each
require the same full A/A, so doing them separately pays the qualification
twice. They go together.

## Decisions

### Recipe

`codegen-units=1`; everything else byte-for-byte as `RUST_RECIPE` has it today
(`lto="fat"`, `opt-level=3`, `panic="abort"`, `--locked --release -p qjs-cli
--features agents`, `CARGO_ENCODED_RUSTFLAGS=-Csymbol-mangling-version=v0` plus
`-Cllvm-args=-align-all-functions=4`, `CARGO_INCREMENTAL=0`). `--features
agents` stays for comparability regardless of the allocator question.

### Offsets: `64 -> 32`

`OFFSETS` becomes `(0, 16, 32, 240, 512, 1008)`.

The pad is a single `.p2align 4` NOP atom ordered before the natural symbol
inventory (`layout_variants.py` `HELPER`), and `-align-all-functions=4` gives
every function 16-byte alignment. An offset that is not a multiple of `16` is
absorbed by alignment padding, so the realized shift would round up and fail
`layout_variant_audit.audit`'s `actual_uniform_shift` check. Offsets are
therefore multiples of `16`, and a uniform shift has exactly four distinct
phases `mod 64`.

The current list realizes phases `{0, 16, 0, 48, 0, 48}`: phase `32` is never
sampled and phase `0` is sampled three times, because `64` is the same phase as
`0` and contributes nothing the natural variant does not already give. Swapping
it for `32` yields `{0, 16, 32, 48, 0, 48}` — all four phases, better balance,
same number of builds, same build cost.

**This does not fix the `mod 32` 50/50 artifact, and nothing can.** With
16-byte granularity `mod 32` has two residues and six offsets split 3/3 between
them, so a change that shifts a hot function `16 B` has every offset either
double or cancel the shift and the panel reports exactly half the alignment
penalty. That is a property of uniform 16-byte-granular shifts, not of the list.
The working rule stays: report the two parity classes before calling such a case
a regression. An earlier note in
[T077](T077-core-rebuild.md) claimed a future offset list could fix this; that
claim was wrong and is corrected there.

### Naming

`imac-x86_64-rust1.95-fat1-layout-v7.json`. The version counter stays monotone
across the whole family rather than restarting at `v1` for the new recipe, so
"v7" orders unambiguously against v1..v6 in every record that cites a policy.

## Plan

1. **Retention prune, first, because it is on the critical path.** The iMac has
   `12 GiB` free and `tmp/bench-queue` holds `83 G` across `1,374` job
   directories; this recalibration builds many six-variant sets. The long-term
   fix is not a one-off deletion but a rule the harness enforces: keep each
   job's small artifacts (`status`, `log`, `command.sh`, `run.sh`,
   `intruders.log`, `out/**/*.json`) indefinitely and drop the regenerable
   blobs (`binaries/`, `*.asm`, `build/`, `source/`) once a job is `done` and
   fetched. Every number any record cites lives in the JSON, so nothing
   citable is lost. Implement it as a prune step in the queue script, not as a
   manual `rm`.
2. **Job plan for the recalibration.** `layout_schedule_bands.inputs` needs all
   three frozen A2 lane sources (`portfolio`, `development`, `held-out`), a
   held-out 30-pair A/A pilot, and `require_same(binding(4), ...)` — the
   workers-4 schedule. `layout_qualification.main` additionally needs a
   canonical formal bundle with byte-identical roles
   (`verify_formal_identity`), a sealed `intruders.log` that
   `pair_disturbance.verify_formal_load` accepts, and a host attestation.
   Produce the exact command sequence, each job's expected wall-clock and disk,
   and the order that lets a failure be resumed rather than restarted.
3. **Run it** through the serialized queue, lead-owned, with `--timing` on every
   job that produces a wall figure.
4. **Publish v7** only if `qualify` reports `qualified: true` with an empty
   `failures` list. An unqualified artifact is recorded and not used, as v1 was.
5. **Bridge.** Measure `main` `94efda72` under both recipes across the 86-case
   portfolio and record the per-lane conversion, so Stage <= 18 figures convert
   instead of expiring. `performance-workflow.md` already requires this.
6. **Switch the recipe** in `tools/benchmark/build_cache.py` and `OFFSETS` in
   `layout_identity.py` in the same commit as the v7 artifact, so no revision
   ever exists in which the recipe and the binding policy disagree.

## Scope

- Allowed paths: `tools/benchmark/`, `benchmarks/policies/`, `scripts/`,
  `docs/performance-workflow.md`, `docs/layout-policy-artifacts.md`,
  `docs/performance-knowledge.md`, this file.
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

## Acceptance

- [ ] Retention prune implemented in the queue script and run; space reclaimed
      reported before/after; no `out/**/*.json` removed.
- [ ] Recalibration job plan written with per-job wall-clock and disk estimates.
- [ ] Three A2 lane sources plus held-out pilot collected under `cgu=1` and the
      new offsets, workers-4, with a clean sealed load log.
- [ ] Canonical formal bundle collected with byte-identical roles.
- [ ] `layout_qualification` reports `qualified: true`, `failures: []`.
- [ ] v6 -> v7 conversion recorded per lane on `94efda72`.
- [ ] `build_cache.py` recipe and `layout_identity.OFFSETS` switched in the same
      commit as the artifact; `check.sh` green; CI green.

## Verification

Not started.
