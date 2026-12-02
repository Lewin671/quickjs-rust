# T077 execution-core Stage 1 acceptance

Lead decision (2026-12-02): **accepted as a payoff stage** and integrated on `main`.
Candidate runtime `0f2c0502` on `agent/t077-exec-core-s1/agy` (docs-only head `fafd5d15`);
preceding milestone Stage 0 on `main` (`f65bacf6`). Stage 1 replaces per-call `FrameState`
swapping, `Vm::callers` and `LocalRegPool` with one contiguous `FrameStorage` and makes `Vm`
non-generic ([proposal](../proposals/T077-exec-core-stage1.md)).

## History before acceptance

- First delivery `0366a381` regressed in a 3-block preview (development 1.242, external 1.137).
  The lead's independent review found six slow-path sites deep-cloning `Bytecode`
  (fixed in `973f8b8a`); the next preview still showed development 1.079, external 1.035,
  `recursive_call_tree` 1.31.
- Repair `1446ad49..0f2c0502` (attributed with iMac profiles and instruction counts): direct-leaf
  frames with realm/direct-mutable upvalues or high hoisted locals were forced onto pooled
  `ColdFrame`s, `DirectLeafTemplate::initialized_mutable_cells` was stale-zero, common non-throwing
  ops left the dispatch segment and cloned the bytecode handle, and scope instantiation re-cloned
  per declaration. An independent review of the repair found no defects (docs fixed in `fafd5d15`).

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261202T014046Z-t077-s1-formal-b30` (`0f2c0502` vs `f65bacf6` and QuickJS-NG), not disturbed.

| Aggregate | Candidate/Stage 0 | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9310** | 2.3510 |
| External (45) | **0.9851** | 1.6274 |
| Broad + sentinel (31) | **0.9449** | 1.8414 |

Local regressions (reported, not vetoes under the overall-first rule; Stage 2 owns them):
broad/sentinel `local_read` 1.155, `string_key_map_churn` 1.136, `branch_arithmetic` 1.062,
`property_dynamic_read` 1.058, `top_level_function_call` 1.051, `string_slice` 1.036, `empty_loop`
1.025; external `ai-astar` 1.139, `date-format-tofte` 1.089, `string-base64` 1.088, `access-nsieve`
1.088, `date-format-xparb` 1.071, `3d-morph` 1.069, `stanford-crypto-aes` (both) ~1.063, `3d-cube`
1.046, `string-unpack-code` 1.046, gaussian-blur (both) ~1.035, `string-validate-input` 1.031;
development `papaparse/csv` 1.029.

Continuation `20261202T022628Z-t077-s1-formal-continuation`: `closure_allocation_call` is precise
at 240 blocks, 1.0415 [1.0143, 1.0470] (local regression); `object_allocation` stays imprecise at
the cap (0.9452 [0.8880, 0.9570]).

## Held-out acceptance

Job `20261202T014047Z-t077-s1-heldout`: six layouts × 30 pairs, 1,620 valid attempts, 0 heavy
samples. Geomean of medians **0.9907** wall (instructions 1.0115); per-layout geomeans
0.9879–0.9933. Improved: esprima 0.892, acorn 0.928, decimal.js 0.970, ramda 0.973, mustache
0.987, marked 0.994. Regressed: d3-array 1.068, handlebars 1.065, crypto-js 1.055. Held-out stays
acceptance-only; these are not profiled or tuned against.

## Correctness

At `0f2c0502`: `check.sh`, `compare-qjs.sh` (default and `QJS_DISABLE_IC=1`), 0-warning release
build, complete configured Test262 `--all` 42,672/42,672 with 0 actionable gaps (burndown
recorded), depth probe 28/28 vs Stage 0 with 0 `stack-abort`, binding fuzz 8,000 seeds with
0 REGR/INCONS/CHANGED, debug stress modes 2,301/2,301, and the x86_64 release disassembly gates
(2 dispatch instantiations totalling 71.1 KiB, 1,000 B dispatch frame, no frame copies on the
call/return path). The 28 IC-internal unit tests that fail under `QJS_DISABLE_IC=1` fail
identically at Stage 0.
