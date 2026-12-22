# T086 call attribution

Per-form cost of call shapes against QuickJS-NG, from the `call-attribution`
lane (`benchmarks/call-attribution-manifest.json`). Diagnostic only: no figure
here decides a promotion.

## Baseline (`9e253d21`)

- Revision: `9e253d21` (binary sha256 `3d65486f…`); QuickJS-NG `f7830186`
  (binary `919f7235…`).
- Host: the iMac (x86_64, i7-10700), canonical release recipe (fat LTO, one
  codegen unit, `panic=abort`, `--features agents`). The raw result file names
  an arm64 target and `lto: off`: those are static fields of the manifest, not
  detected values.
- Run: job `20261222T055750Z-t086-call-attr-base`, 30 blocks, 1,536 s.
  All 33 cases printed identical checksums and operation counts on both
  engines before timing.
- Script: [attr.sh](attr.sh) (`REV=<sha>`, queued with
  `imac-bench.sh run --timing`).

Medians over 30 blocks. `−empty` subtracts the `empty_loop` cost per
operation; for the cases with 64 operations per iteration it slightly
over-corrects, so read those net figures as approximate. `instr ratio` is
retired instructions per operation, ours / NG.

| case | family | n | ours ns/op | NG ns/op | ratio | ours−empty | NG−empty | net ratio | instr ratio |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|
| empty_loop | controls | 30 | 6.2 | 10.3 | 0.60 | 0.0 | 0.0 | nan | 0.64 |
| plain_call | controls | 30 | 23.1 | 44.8 | 0.52 | 17.0 | 34.4 | 0.49 | 0.59 |
| method_call | controls | 30 | 37.2 | 48.3 | 0.77 | 31.1 | 38.0 | 0.82 | 0.85 |
| index_loop_call | controls | 30 | 33.5 | 45.8 | 0.73 | 27.3 | 35.5 | 0.77 | 0.84 |
| try_in_loop | exception | 30 | 132.8 | 13.2 | 10.06 | 126.6 | 2.9 | 44.22 | 7.36 |
| try_in_callee | exception | 30 | 254.4 | 48.7 | 5.22 | 248.2 | 38.4 | 6.47 | 4.21 |
| finally_in_callee | exception | 30 | 339.1 | 56.6 | 5.99 | 332.9 | 46.3 | 7.19 | 5.07 |
| throw_catch | exception | 30 | 616.9 | 2380.3 | 0.26 | 610.7 | 2370.0 | 0.26 | 0.28 |
| default_param | parameters | 30 | 205.9 | 67.0 | 3.07 | 199.7 | 56.6 | 3.53 | 2.80 |
| destructured_param | parameters | 30 | 536.5 | 77.7 | 6.90 | 530.3 | 67.4 | 7.87 | 6.06 |
| rest_param | parameters | 30 | 548.7 | 328.5 | 1.67 | 542.6 | 318.2 | 1.71 | 1.66 |
| spread_call | parameters | 30 | 443.4 | 940.6 | 0.47 | 437.2 | 930.3 | 0.47 | 0.47 |
| arguments_length | parameters | 30 | 132.4 | 292.8 | 0.45 | 126.3 | 282.4 | 0.45 | 0.53 |
| arguments_loop | parameters | 30 | 436.5 | 369.8 | 1.18 | 430.3 | 359.5 | 1.20 | 1.25 |
| bound_call | indirection | 30 | 373.8 | 61.7 | 6.06 | 367.6 | 51.4 | 7.16 | 4.82 |
| call_js | indirection | 30 | 139.8 | 78.1 | 1.79 | 133.7 | 67.8 | 1.97 | 1.93 |
| apply_array | indirection | 30 | 410.6 | 193.5 | 2.12 | 404.5 | 183.2 | 2.21 | 2.12 |
| apply_arguments | indirection | 30 | 518.2 | 455.8 | 1.14 | 512.1 | 445.5 | 1.15 | 1.18 |
| getter | accessors | 30 | 170.4 | 65.3 | 2.61 | 164.2 | 55.0 | 2.99 | 2.53 |
| setter | accessors | 30 | 402.3 | 84.5 | 4.76 | 396.1 | 74.1 | 5.34 | 4.74 |
| tagged_template | accessors | 30 | 85.5 | 52.0 | 1.65 | 79.3 | 41.6 | 1.90 | 1.58 |
| super_method | classes | 30 | 537.6 | 113.3 | 4.74 | 531.5 | 103.0 | 5.16 | 3.76 |
| derived_construct | classes | 30 | 1129.4 | 417.7 | 2.70 | 1123.2 | 407.4 | 2.76 | 2.51 |
| base_construct | classes | 30 | 138.1 | 349.9 | 0.39 | 131.9 | 339.5 | 0.39 | 0.42 |
| class_fields_construct | classes | 30 | 189.5 | 569.9 | 0.33 | 183.3 | 559.5 | 0.33 | 0.37 |
| private_field_method | classes | 30 | 130.3 | 64.7 | 2.01 | 124.1 | 54.4 | 2.28 | 1.96 |
| array_foreach | callbacks | 30 | 111.2 | 46.0 | 2.42 | 105.0 | 35.6 | 2.95 | 2.50 |
| array_map | callbacks | 30 | 118.7 | 104.4 | 1.14 | 112.5 | 94.1 | 1.20 | 1.29 |
| array_reduce | callbacks | 30 | 80.4 | 41.8 | 1.92 | 74.3 | 31.5 | 2.36 | 2.02 |
| array_sort | callbacks | 30 | 242.4 | 226.1 | 1.07 | 236.2 | 215.8 | 1.09 | 1.14 |
| closure_callback | callbacks | 30 | 368.3 | 642.7 | 0.57 | 362.1 | 632.4 | 0.57 | 0.62 |
| generator_forof | suspension | 30 | 270.7 | 117.5 | 2.30 | 264.5 | 107.1 | 2.47 | 2.13 |
| async_call | suspension | 30 | 1956.3 | 1923.3 | 1.02 | 1950.1 | 1913.0 | 1.02 | 0.87 |

## Stage P (`c292c237`, candidate code `04887f78`)

- Revision: `c292c237` (identical `crates/` to `04887f78`, binary sha256
  `81c3b24a…`); QuickJS-NG `f7830186` (binary `919f7235…`).
- Run: job `20261222T134544Z-t086-stage-p-call-attr`, 30 blocks, 1,539 s, zero
  heavy disturbance (`1` light sample below threshold), `attribution.json`
  sha256 `eff71c62…`. All 33 cases matched checksums and operation counts on
  both engines before timing.

| case | family | n | ours ns/op | NG ns/op | ratio | ours−empty | NG−empty | net ratio | instr ratio |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|
| empty_loop | controls | 30 | 6.6 | 10.3 | 0.64 | 0.0 | 0.0 | nan | 0.64 |
| plain_call | controls | 30 | 23.0 | 44.8 | 0.51 | 16.4 | 34.5 | 0.47 | 0.59 |
| method_call | controls | 30 | 38.8 | 48.3 | 0.80 | 32.2 | 38.0 | 0.85 | 0.85 |
| index_loop_call | controls | 30 | 35.0 | 45.8 | 0.76 | 28.4 | 35.5 | 0.80 | 0.84 |
| try_in_loop | exception | 30 | 7.9 | 13.2 | 0.60 | 1.3 | 2.9 | 0.46 | 0.57 |
| try_in_callee | exception | 30 | 23.3 | 48.6 | 0.48 | 16.7 | 38.3 | 0.44 | 0.55 |
| finally_in_callee | exception | 30 | 40.2 | 56.6 | 0.71 | 33.6 | 46.3 | 0.73 | 0.81 |
| throw_catch | exception | 30 | 405.3 | 2382.3 | 0.17 | 398.7 | 2372.0 | 0.17 | 0.19 |
| default_param | parameters | 30 | 41.3 | 66.9 | 0.62 | 34.7 | 56.6 | 0.61 | 0.69 |
| destructured_param | parameters | 30 | 54.6 | 77.7 | 0.70 | 48.0 | 67.4 | 0.71 | 0.86 |
| rest_param | parameters | 30 | 166.0 | 326.4 | 0.51 | 159.4 | 316.1 | 0.50 | 0.58 |
| spread_call | parameters | 30 | 462.2 | 942.5 | 0.49 | 455.6 | 932.2 | 0.49 | 0.47 |
| arguments_length | parameters | 30 | 134.0 | 292.7 | 0.46 | 127.4 | 282.3 | 0.45 | 0.53 |
| arguments_loop | parameters | 30 | 435.5 | 370.4 | 1.18 | 428.9 | 360.1 | 1.19 | 1.25 |
| bound_call | indirection | 30 | 366.8 | 61.7 | 5.94 | 360.2 | 51.4 | 7.01 | 4.76 |
| call_js | indirection | 30 | 141.3 | 78.1 | 1.81 | 134.7 | 67.7 | 1.99 | 1.93 |
| apply_array | indirection | 30 | 410.3 | 193.9 | 2.12 | 403.7 | 183.5 | 2.20 | 2.10 |
| apply_arguments | indirection | 30 | 526.8 | 453.9 | 1.16 | 520.2 | 443.6 | 1.17 | 1.17 |
| getter | accessors | 30 | 172.1 | 65.5 | 2.63 | 165.5 | 55.2 | 3.00 | 2.54 |
| setter | accessors | 30 | 397.4 | 83.0 | 4.79 | 390.8 | 72.7 | 5.38 | 4.71 |
| tagged_template | accessors | 30 | 86.5 | 50.2 | 1.72 | 79.9 | 39.9 | 2.00 | 1.59 |
| super_method | classes | 30 | 562.8 | 113.3 | 4.97 | 556.2 | 103.0 | 5.40 | 3.73 |
| derived_construct | classes | 30 | 1162.7 | 417.1 | 2.79 | 1156.1 | 406.8 | 2.84 | 2.50 |
| base_construct | classes | 30 | 139.2 | 350.2 | 0.40 | 132.6 | 339.9 | 0.39 | 0.42 |
| class_fields_construct | classes | 30 | 194.1 | 571.2 | 0.34 | 187.5 | 560.9 | 0.33 | 0.37 |
| private_field_method | classes | 30 | 132.2 | 64.5 | 2.05 | 125.6 | 54.2 | 2.32 | 1.96 |
| array_foreach | callbacks | 30 | 111.1 | 46.0 | 2.42 | 104.5 | 35.6 | 2.93 | 2.50 |
| array_map | callbacks | 30 | 117.9 | 103.7 | 1.14 | 111.3 | 93.4 | 1.19 | 1.29 |
| array_reduce | callbacks | 30 | 80.4 | 41.9 | 1.92 | 73.8 | 31.5 | 2.34 | 2.03 |
| array_sort | callbacks | 30 | 241.7 | 225.8 | 1.07 | 235.1 | 215.5 | 1.09 | 1.14 |
| closure_callback | callbacks | 30 | 369.9 | 643.5 | 0.57 | 363.3 | 633.2 | 0.57 | 0.62 |
| generator_forof | suspension | 30 | 258.9 | 117.8 | 2.20 | 252.3 | 107.5 | 2.35 | 1.99 |
| async_call | suspension | 30 | 2024.8 | 1922.0 | 1.05 | 2018.2 | 1911.7 | 1.06 | 0.87 |

## Reading

- **Stage P closes every gap it owns and beats QuickJS-NG on all seven forms**:
  `try_in_loop` `132.8 -> 7.9 ns/op` (`10.06x -> 0.60x`, net `44.22x -> 0.46x`),
  `try_in_callee` `254.4 -> 23.3 ns/op` (`5.22x -> 0.48x`, net `6.47x -> 0.44x`),
  `finally_in_callee` `339.1 -> 40.2 ns/op` (`5.99x -> 0.71x`, net `7.19x -> 0.73x`),
  `throw_catch` `616.9 -> 405.3 ns/op` (`0.26x -> 0.17x`),
  `default_param` `205.9 -> 41.3 ns/op` (`3.07x -> 0.62x`, net `3.53x -> 0.61x`),
  `destructured_param` `536.5 -> 54.6 ns/op` (`6.90x -> 0.70x`, net `7.87x -> 0.71x`),
  and `rest_param` `548.7 -> 166.0 ns/op` (`1.67x -> 0.51x`, net `1.71x -> 0.50x`).
- Plain, method, and indexed controls keep identical instruction ratios (`0.59`,
  `0.85`, `0.84` vs NG); `plain_call` is `23.0 ns/op` (`0.51x` NG).
- Remaining gaps belong to Stage C (bound calls `7.01x` net, setters/getters
  `5.38x`/`3.00x`, `super.m()` `5.40x`, derived `new` `2.84x`, `apply` array
  `2.20x`, `call_js` `1.99x`), Stage I (`forEach` `2.93x`, `reduce` `2.34x`),
  and non-T086 forms (private methods `2.32x`, generator `for-of` `2.35x`,
  tagged templates `2.00x`).
