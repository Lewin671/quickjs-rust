# T077 execution-core Stage 4 acceptance

Lead decision (2026-12-03): **accepted as a payoff stage** and integrated on `main`.
Measured candidate runtime `dcc0d1d7` on `agent/t077-exec-core-s4/agy`; branch head `69775d5a` adds
only receipts and the resume block. Preceding milestone: `main` `f258f872` (Stage 3 plus runtime-drop
reclamation). [Proposal and receipts](../proposals/T077-exec-core-stage4.md),
[attribution](T077-stage4-attribution/README.md).

Stage 4 adds:
- static `BindingBoundary` elision, with per-entry TDZ carried by `ClearLocal`;
- elision of unchecked top-level references;
- a general basic-block operand resolver, which replaces the 21 `FusedPeephole` matchers and deletes
  `BinaryLocals` and `CompareLocalsJumpFalse`;
- `STORE_DST`/`ASSIGN_DST` destination targeting;
- value-producing `UpdateLocal`;
- single-use compiler-temporary forwarding;
- inline `StoreLocal`.

## History before acceptance

- The implementation head `abc14872` reached preview development 0.95 / external 0.95.
- An independent review of `f258f872..abc14872` (about 900 targeted cases and 7,500 fuzz seeds against
  QuickJS-NG) found four problems:
  - `Pop` and deferred-source `StoreLocal` skipped the left-to-right flush, so a lower virtual global
    or TDZ local was evaluated after the value above it.
  - A caught TDZ error in a one-argument `CallLocal`/`CallGlobal` yielded `undefined`. This was a
    pre-existing bug, but Stage 4 made it reachable in more shapes.
  - The verifier checked only bounds, although its header claimed ordering checks.
  - `local_read`, `global_read` and `top_level_function_call` regressed by 7–11% in wall time.

  The formal and held-out runs on `abc14872` were cancelled.
- The single repair round (`df118a31..dcc0d1d7`) fixed these:
  - one `prepare_non_stable_below`/`prepare_effect_below` flush helper now serves every consumer;
  - the callee and arguments are read into Rust locals before any scratch register is written;
  - a debug/test-only static destination-write ordering verifier, with the release cost being none;
  - flag-first hot paths in the unified `Binary`/`CompareJumpFalse` arms and an inline numeric
    `Update`.
- A second independent review found the repair mergeable:
  - 966-case order matrix;
  - new fuzz seeds;
  - 75 call shapes;
  - slot-pressure tests.

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261203T045409Z-t077-s4r-formal-b30` compares `dcc0d1d7` with `f258f872` and QuickJS-NG. It was
not disturbed (light background activity in 2 samples, below the threshold), it is ready for unit
gates, and no case is imprecise.

| Aggregate | Candidate/`f258f872` | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9493** | 2.0011 |
| External (45) | **0.9502** | 1.3093 |
| Broad + sentinel (31) | **0.9529** | 1.5150 |
| Equal-case selection portfolio (86) | **0.9510** | — |

No development case regressed by more than 2%. Local regressions are reported here; they are not vetoes:
- external:
  - `json-parse-financial` 1.059;
  - `string-validate-input` 1.032;
  - `bitops-bits-in-byte` 1.031;
  - `imaging-gaussian-blur` 1.030;
  - `ai-astar` 1.027;
  - `string-base64` 1.023;
  - `raytrace-public-class-fields` 1.022.
- broad:
  - `property_dynamic_read` 1.056;
  - `top_level_function_call` 1.035.

All four open Stage 3 regressions recovered: `plain_function_call`, `function_call_reordered`,
`array_dynamic_read` and `imaging-desaturate`.

## Held-out acceptance

Job `20261203T045410Z-t077-s4r-heldout` ran six layouts × 30 pairs: 1,620 valid attempts and 0 heavy
samples.
- Geomean of medians: **0.9888** wall (instructions 0.9890).
- Per layout: 0.9840–0.9959.
- Improved:
  - decimal.js 0.923;
  - d3-array 0.963;
  - acorn 0.987;
  - esprima 0.995;
  - crypto-js 0.996;
  - marked 0.996.
- Regressed (reported, not vetoes):
  - handlebars 1.025 (Stage 3: 1.015);
  - mustache 1.012;
  - ramda 1.006.

## Correctness

All checks below were run at `dcc0d1d7`:
- `check.sh`, with 2,367 `qjs-runtime` tests.
- `compare-qjs.sh`, both default and with `QJS_DISABLE_IC=1`. This includes the evaluation-order
  corpus and the repair fixtures.
- A 0-warning release build.
- The complete configured Test262 `--all`: 42,672/42,672 with 0 actionable gaps. Results are
  unchanged from the burndown entry.
- The depth probe: 28/28 vs `f258f872`, with 0 lost depth.
- Binding fuzz with 8,000 seeds: 0 REGR, 0 INCONS and 0 CHANGED.
- Dual debug stress: 2,367/2,367, both with and without `QJS_FORCE_EVAL_EXPOSURE`.
- The reviewer's fuzzers: 10,500 seeds plus 55 repros, with 0 regressions.

After the merge, the lead ran `compare-qjs` on `main`.

Release x86_64 `dispatch::<false>` measures 21,456 B, within the 21,504 B budget. The `subq $456` frame
did not grow, and the combined size is 43,776 B.
