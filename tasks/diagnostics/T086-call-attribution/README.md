# T086 call attribution: baseline

Per-form cost of call shapes against QuickJS-NG, from the `call-attribution`
lane (`benchmarks/call-attribution-manifest.json`). Diagnostic only: no figure
here decides a promotion.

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

## Reading

- Plain, method and indexed calls, `throw`/`catch`, spread, `arguments.length`,
  base and field construction, and closure callbacks are already faster than
  QuickJS-NG.
- The largest gaps are the forms that Stage P owns: `try` in a loop (44x
  net), `try` and `finally` in a callee (6.5x, 7.2x), and default,
  destructured and rest parameters (3.5x, 7.9x, 1.7x).
- Stage C owns bound calls (7.2x), setters and getters (5.3x, 3.0x),
  `super.m()` (5.2x), derived `new` (2.8x), `apply` of an array (2.2x) and
  `f.call` (2.0x).
- Stage I owns `forEach` and `reduce` (3.0x, 2.4x net); `map` and `sort` are
  near parity.
- Not owned by any T086 stage yet: private method calls (2.3x), generator
  `for-of` (2.5x) and tagged templates (1.9x).
