# T077 execution-core Stage 5 acceptance

Lead decision (2026-12-03): **accepted as a payoff stage** and integrated on `main`.
Measured candidate runtime `e2a7aab4` on `agent/t077-exec-core-s5/agy`; later branch commits add only
receipts, the resume block and this record. Preceding milestone: `main` `2aa0bd35` (Stage 4).
[Proposal and receipts](../proposals/T077-exec-core-stage5.md),
[attribution](T077-stage5-attribution/README.md).

Stage 5 adds:
- **S5.3:** out-of-line flattening of non-number compare, binary and captured-cell cold paths; one
  shared `try_fast_call_local` (8,224 B → 5,008 B); dual global compare.
- **S5.2:** a `LayoutId`-checked monomorphic prototype-constant IC (`MONO_PROTO_CONST_BIT` packed into
  `mono_slot_flags`), zero-clone same-register `GetPropNamed` (`x = x.next`), merged `SetPropNamed`.
- **S5.1 (with repair):** native→JS callbacks run on the shared register stack instead of a nested
  `Vm`. `FrameStorage` lives permanently at offset 0 of `RuntimeServices::active_storage`; native calls
  borrow the active frame through zero-move `ActivationBorrow::Frame(top_idx)` and the unified
  `Vm::context()`. Generators stash their storage in `SavedActiveStorage`. Development nested-`Vm`
  constructions fell from 1,503,299 to 10.

## History before acceptance

- The first implementation head `6107cbed` passed an independent review with no bugs and passed every
  public formal lane (`20261203T103401Z-t077-s5-formal-b30`): development 0.9813, external 0.9729,
  broad + sentinel 0.9633, portfolio 0.9704.
- Its held-out run (`20261203T103401Z-t077-s5-heldout`) **failed**: geomean 1.0245 wall
  (instructions 1.0066), every layout 1.017–1.029.
- Diagnosis used development data only, with no held-out profiling. The original S5.1 parked
  `FrameStorage`, the `FrameContext` and four prefix values into an `Option` on every native call, and
  an `is_non_reentrant_call` allow-list sent misclassified natives to fresh pooled storage. At
  `6107cbed` vs S5.2, `moment/dates` showed instructions 1.027 and cycles 1.118, which is a per-native-call
  tax that is mostly cycles.
- The single repair round (`b950e20f`, `a08db9fc`, `e2a7aab4`) removed the parking entirely, along with
  the allow-list, `try_unparked_fast_native_call`, the native-argument double copy, the `Vec` allocation
  for 3–8 arguments, and the construct overhead for ≤ 2 arguments. The screen showed `moment/dates` at
  0.9926 instructions / 0.9931 cycles.
- A second independent review of the repair found it mergeable:
  - Test262 head vs base: 0 differences;
  - 2,374/2,374 runtime tests;
  - `fuzzcb` 12,500 seeds;
  - new generator/callback repros;
  - an interrupt harness.

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261203T143834Z-t077-s5r-formal-b30` compares `e2a7aab4` with `2aa0bd35` and QuickJS-NG. It was
not disturbed (light background activity in 3 samples, below the threshold) and reported no
measurement issues.

| Aggregate | Candidate/`2aa0bd35` | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9658** | 1.9367 |
| External (45) | **0.9603** | 1.2566 |
| Broad + sentinel (31) | **0.9710** | 1.4707 |
| Equal-case selection portfolio (86) | **0.9648** | — |

The tool's `decision_readiness` is `inconclusive` because one case is imprecise:
`external/kraken-1.1/audio-fft` has ratio 0.926 with CI [0.888, 0.937], a 4.3% half-width against the 3%
precision line. The whole interval is below 1. Counting it as 1.0 would move the external geomean by
about 0.2%, which does not change the decision.

No development or external case regressed by more than 2%. Local regressions are reported here; they
are not vetoes:
- broad `array_allocation` 1.036;
- broad `top_level_function_call` 1.027;
- broad `string_slice` 1.024.

All eight public regressions seen at `6107cbed` are gone.

## Held-out acceptance

Job `20261203T143835Z-t077-s5r-heldout` ran six layouts × 30 pairs: 1,620 valid attempts and 0 heavy
samples (light background activity in 4 samples).
- Geomean of medians: **0.9863** wall (instructions 0.9851).
- Per layout: 0.9804–0.9918.
- Improved:
  - ramda 0.960;
  - acorn 0.975;
  - decimal.js 0.980;
  - crypto-js 0.983;
  - handlebars 0.989 (Stage 4: 1.025);
  - esprima 0.991;
  - d3-array 0.992.
- Regressed (reported, not vetoes):
  - marked 1.007;
  - mustache 1.002.

## Correctness

All checks below were run at `e2a7aab4`:
- `check.sh`, with 2,374 `qjs-runtime` tests and 23 `runtime_drop` tests.
- `compare-qjs.sh`, both default and with `QJS_DISABLE_IC=1`.
- A 0-warning release build.
- The complete configured Test262 `--all --exact`: 42,672/42,672 with 0 gaps.
- The depth probe: 28/28 vs `2aa0bd35`, with 0 lost depth.
- Binding fuzz with 8,000 seeds: 0 REGR, 0 INCONS and 0 CHANGED.
- Dual debug stress: 2,374/2,374, both with and without `QJS_FORCE_EVAL_EXPOSURE`.
- Stage 4 reviewer corpus (111 repros, 10,500 fuzz seeds) and the Stage 5 reviewer fuzzers
  (`recfuzz` 400 seeds, `fuzzcb` 10,000 seeds by the implementer and 12,500 by the reviewer): 0 diffs or
  crashes.

After the merge, the lead ran `compare-qjs` on `main`.

Release x86_64 `dispatch::<false>` measures 21,088 B, within the 21,504 B budget, and the `subq $456`
frame did not grow.
