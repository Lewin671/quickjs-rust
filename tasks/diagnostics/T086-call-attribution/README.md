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

## Stage C1 (`a78c8d0e`, candidate code `27cf2dbc`)

- Revision: `a78c8d0e` (identical `crates/` to `27cf2dbc`, binary sha256
  `0d7ab5ff…`); QuickJS-NG `f7830186` (binary `919f7235…`).
- Run: job `20261222T194446Z-t086-stage-c1-call-attr`, 30 blocks, 1,543 s, zero
  heavy disturbance (`1` light sample below threshold), `attribution.json`
  sha256 `99a316b5…`. All 33 cases matched checksums and operation counts on
  both engines before timing.

| case | family | n | ours ns/op | NG ns/op | ratio | ours−empty | NG−empty | net ratio | instr ratio |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|
| empty_loop | controls | 30 | 6.6 | 10.3 | 0.64 | 0.0 | 0.0 | nan | 0.64 |
| plain_call | controls | 30 | 23.3 | 44.8 | 0.52 | 16.7 | 34.5 | 0.48 | 0.59 |
| method_call | controls | 30 | 39.7 | 48.3 | 0.82 | 33.1 | 38.0 | 0.87 | 0.85 |
| index_loop_call | controls | 30 | 34.6 | 45.8 | 0.75 | 28.0 | 35.5 | 0.79 | 0.84 |
| try_in_loop | exception | 30 | 7.9 | 13.2 | 0.60 | 1.3 | 2.9 | 0.46 | 0.57 |
| try_in_callee | exception | 30 | 23.7 | 48.6 | 0.49 | 17.1 | 38.3 | 0.45 | 0.55 |
| finally_in_callee | exception | 30 | 41.1 | 56.7 | 0.72 | 34.5 | 46.3 | 0.74 | 0.81 |
| throw_catch | exception | 30 | 400.2 | 2382.3 | 0.17 | 393.6 | 2372.0 | 0.17 | 0.19 |
| default_param | parameters | 30 | 41.0 | 67.0 | 0.61 | 34.4 | 56.7 | 0.61 | 0.69 |
| destructured_param | parameters | 30 | 57.1 | 78.1 | 0.73 | 50.5 | 67.8 | 0.74 | 0.86 |
| rest_param | parameters | 30 | 170.1 | 327.0 | 0.52 | 163.5 | 316.6 | 0.52 | 0.58 |
| spread_call | parameters | 30 | 237.2 | 944.3 | 0.25 | 230.6 | 934.0 | 0.25 | 0.28 |
| arguments_length | parameters | 30 | 132.7 | 293.8 | 0.45 | 126.1 | 283.4 | 0.44 | 0.53 |
| arguments_loop | parameters | 30 | 438.1 | 369.6 | 1.19 | 431.5 | 359.3 | 1.20 | 1.25 |
| bound_call | indirection | 30 | 132.5 | 61.7 | 2.15 | 125.9 | 51.4 | 2.45 | 2.05 |
| call_js | indirection | 30 | 131.1 | 78.1 | 1.68 | 124.5 | 67.8 | 1.84 | 1.80 |
| apply_array | indirection | 30 | 157.4 | 194.8 | 0.81 | 150.8 | 184.5 | 0.82 | 0.93 |
| apply_arguments | indirection | 30 | 287.6 | 456.2 | 0.63 | 281.0 | 445.9 | 0.63 | 0.71 |
| getter | accessors | 30 | 133.8 | 65.5 | 2.04 | 127.2 | 55.2 | 2.30 | 2.06 |
| setter | accessors | 30 | 171.1 | 83.0 | 2.06 | 164.5 | 72.6 | 2.27 | 2.20 |
| tagged_template | accessors | 30 | 86.1 | 50.2 | 1.72 | 79.5 | 39.8 | 1.99 | 1.59 |
| super_method | classes | 30 | 148.6 | 113.4 | 1.31 | 142.0 | 103.1 | 1.38 | 1.28 |
| derived_construct | classes | 30 | 978.0 | 416.9 | 2.35 | 971.4 | 406.6 | 2.39 | 2.09 |
| base_construct | classes | 30 | 137.0 | 350.8 | 0.39 | 130.4 | 340.4 | 0.38 | 0.42 |
| class_fields_construct | classes | 30 | 192.8 | 570.8 | 0.34 | 186.3 | 560.5 | 0.33 | 0.37 |
| private_field_method | classes | 30 | 134.6 | 64.5 | 2.09 | 128.0 | 54.1 | 2.36 | 1.96 |
| array_foreach | callbacks | 30 | 111.6 | 46.1 | 2.42 | 105.0 | 35.7 | 2.94 | 2.50 |
| array_map | callbacks | 30 | 119.8 | 104.0 | 1.15 | 113.2 | 93.7 | 1.21 | 1.29 |
| array_reduce | callbacks | 30 | 80.8 | 41.8 | 1.93 | 74.2 | 31.5 | 2.35 | 2.03 |
| array_sort | callbacks | 30 | 242.2 | 226.2 | 1.07 | 235.6 | 215.9 | 1.09 | 1.14 |
| closure_callback | callbacks | 30 | 371.5 | 640.8 | 0.58 | 364.9 | 630.5 | 0.58 | 0.62 |
| generator_forof | suspension | 30 | 264.3 | 117.7 | 2.24 | 257.7 | 107.4 | 2.40 | 1.99 |
| async_call | suspension | 30 | 1953.6 | 1932.0 | 1.01 | 1947.0 | 1921.6 | 1.01 | 0.87 |

## Stage I (`eae6d8a2`, candidate code `42191408`)

- Revision: `eae6d8a2` (identical `crates/` to `42191408`, binary sha256
  `3c66930d…`); QuickJS-NG `f7830186` (binary `919f7235…`).
- Run: job `20261223T052330Z-t086-stage-i-call-attr`, 30 blocks, 1,542 s, zero
  heavy disturbance (`2` light samples below threshold), `attribution.json`
  sha256 `002aee23…`. All 33 cases matched checksums and operation counts on
  both engines before timing.

| case | family | n | ours ns/op | NG ns/op | ratio | ours−empty | NG−empty | net ratio | instr ratio |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|
| empty_loop | controls | 30 | 6.1 | 10.3 | 0.59 | 0.0 | 0.0 | nan | 0.64 |
| plain_call | controls | 30 | 22.9 | 44.9 | 0.51 | 16.8 | 34.5 | 0.49 | 0.59 |
| method_call | controls | 30 | 37.3 | 48.4 | 0.77 | 31.3 | 38.0 | 0.82 | 0.85 |
| index_loop_call | controls | 30 | 32.3 | 45.9 | 0.70 | 26.3 | 35.5 | 0.74 | 0.84 |
| try_in_loop | exception | 30 | 7.4 | 13.2 | 0.56 | 1.4 | 2.9 | 0.48 | 0.57 |
| try_in_callee | exception | 30 | 23.4 | 48.6 | 0.48 | 17.3 | 38.2 | 0.45 | 0.55 |
| finally_in_callee | exception | 30 | 37.9 | 56.7 | 0.67 | 31.9 | 46.3 | 0.69 | 0.81 |
| throw_catch | exception | 30 | 397.9 | 2378.7 | 0.17 | 391.9 | 2368.3 | 0.17 | 0.19 |
| default_param | parameters | 30 | 40.5 | 67.0 | 0.60 | 34.5 | 56.7 | 0.61 | 0.69 |
| destructured_param | parameters | 30 | 51.1 | 77.7 | 0.66 | 45.1 | 67.3 | 0.67 | 0.86 |
| rest_param | parameters | 30 | 162.6 | 326.7 | 0.50 | 156.5 | 316.4 | 0.49 | 0.57 |
| spread_call | parameters | 30 | 238.3 | 942.8 | 0.25 | 232.2 | 932.5 | 0.25 | 0.28 |
| arguments_length | parameters | 30 | 129.1 | 291.5 | 0.44 | 123.0 | 281.2 | 0.44 | 0.52 |
| arguments_loop | parameters | 30 | 431.7 | 370.6 | 1.16 | 425.7 | 360.3 | 1.18 | 1.24 |
| bound_call | indirection | 30 | 130.7 | 61.7 | 2.12 | 124.7 | 51.4 | 2.43 | 2.04 |
| call_js | indirection | 30 | 127.0 | 78.1 | 1.63 | 121.0 | 67.8 | 1.79 | 1.79 |
| apply_array | indirection | 30 | 152.6 | 194.6 | 0.78 | 146.6 | 184.2 | 0.80 | 0.93 |
| apply_arguments | indirection | 30 | 280.6 | 454.4 | 0.62 | 274.5 | 444.1 | 0.62 | 0.71 |
| getter | accessors | 30 | 129.3 | 65.6 | 1.97 | 123.2 | 55.2 | 2.23 | 2.05 |
| setter | accessors | 30 | 170.9 | 83.0 | 2.06 | 164.9 | 72.7 | 2.27 | 2.19 |
| tagged_template | accessors | 30 | 85.2 | 50.2 | 1.70 | 79.2 | 39.8 | 1.99 | 1.58 |
| super_method | classes | 30 | 150.2 | 113.5 | 1.32 | 144.2 | 103.1 | 1.40 | 1.28 |
| derived_construct | classes | 30 | 937.9 | 417.0 | 2.25 | 931.9 | 406.7 | 2.29 | 2.05 |
| base_construct | classes | 30 | 135.1 | 351.6 | 0.38 | 129.0 | 341.3 | 0.38 | 0.42 |
| class_fields_construct | classes | 30 | 189.0 | 571.3 | 0.33 | 183.0 | 561.0 | 0.33 | 0.37 |
| private_field_method | classes | 30 | 128.9 | 64.5 | 2.00 | 122.8 | 54.2 | 2.27 | 1.96 |
| array_foreach | callbacks | 30 | 47.4 | 46.0 | 1.03 | 41.3 | 35.6 | 1.16 | 1.20 |
| array_map | callbacks | 30 | 54.2 | 103.9 | 0.52 | 48.1 | 93.5 | 0.51 | 0.63 |
| array_reduce | callbacks | 30 | 25.0 | 41.9 | 0.60 | 18.9 | 31.5 | 0.60 | 0.67 |
| array_sort | callbacks | 30 | 130.3 | 226.2 | 0.58 | 124.2 | 215.9 | 0.58 | 0.61 |
| closure_callback | callbacks | 30 | 368.6 | 641.1 | 0.57 | 362.5 | 630.8 | 0.57 | 0.62 |
| generator_forof | suspension | 30 | 254.4 | 117.8 | 2.16 | 248.4 | 107.5 | 2.31 | 1.98 |
| async_call | suspension | 30 | 1963.9 | 1928.7 | 1.02 | 1957.9 | 1918.4 | 1.02 | 0.87 |

## Reading

- **Stage P closes every gap it owns and beats QuickJS-NG on all seven forms**:
  `try_in_loop` `132.8 -> 7.9 ns/op` (`10.06x -> 0.60x`, net `44.22x -> 0.46x`),
  `try_in_callee` `254.4 -> 23.3 ns/op` (`5.22x -> 0.48x`, net `6.47x -> 0.44x`),
  `finally_in_callee` `339.1 -> 40.2 ns/op` (`5.99x -> 0.71x`, net `7.19x -> 0.73x`),
  `throw_catch` `616.9 -> 405.3 ns/op` (`0.26x -> 0.17x`),
  `default_param` `205.9 -> 41.3 ns/op` (`3.07x -> 0.62x`, net `3.53x -> 0.61x`),
  `destructured_param` `536.5 -> 54.6 ns/op` (`6.90x -> 0.70x`, net `7.87x -> 0.71x`),
  and `rest_param` `548.7 -> 166.0 ns/op` (`1.67x -> 0.51x`, net `1.71x -> 0.50x`).
- **Stage C1 cuts every indirect, accessor, and `super` form sharply, flipping
  both `apply` forms below QuickJS-NG** (vs Stage P `c292c237`):
  `super_method` `562.8 -> 148.6 ns/op` (`4.97x -> 1.31x`, net `5.40x -> 1.38x`),
  `bound_call` `366.8 -> 132.5 ns/op` (`5.94x -> 2.15x`, net `7.01x -> 2.45x`),
  `apply_array` `410.3 -> 157.4 ns/op` (`2.12x -> 0.81x`, net `2.20x -> 0.82x`),
  `apply_arguments` `526.8 -> 287.6 ns/op` (`1.16x -> 0.63x`),
  `setter` `397.4 -> 171.1 ns/op` (`4.79x -> 2.06x`, net `5.38x -> 2.27x`),
  `getter` `172.1 -> 133.8 ns/op` (`2.63x -> 2.04x`, net `3.00x -> 2.30x`),
  `spread_call` `462.2 -> 237.2 ns/op` (`0.49x -> 0.25x`),
  `derived_construct` `1162.7 -> 978.0 ns/op` (`2.79x -> 2.35x`), and
  `call_js` `141.3 -> 131.1 ns/op` (`1.81x -> 1.68x`).
- **Stage I cuts all four array callback iteration/sort forms by `1.86–3.23x`,
  flipping `map`, `reduce`, and `sort` well below QuickJS-NG** (vs Stage C1
  `a78c8d0e`): `array_foreach` `111.6 -> 47.4 ns/op` (`2.42x -> 1.03x`, net
  `2.94x -> 1.16x`, instr `2.50 -> 1.20`), `array_map` `119.8 -> 54.2 ns/op`
  (`1.15x -> 0.52x`, net `1.21x -> 0.51x`, instr `1.29 -> 0.63`), `array_reduce`
  `80.8 -> 25.0 ns/op` (`1.93x -> 0.60x`, net `2.35x -> 0.60x`, instr `2.03 ->
  0.67`), and `array_sort` `242.2 -> 130.3 ns/op` (`1.07x -> 0.58x`, net `1.09x
  -> 0.58x`, instr `1.14 -> 0.61`), while `closure_callback` stays `0.57x` NG.
- Plain, method, and indexed controls keep identical instruction ratios (`0.59`,
  `0.85`, `0.84` vs NG); `plain_call` is `22.9 ns/op` (`0.51x` NG).
- Remaining gaps belong to Stage C2 (segment-exit overhead on `bound_call`
  `2.43x` net, `getter`/`setter` `2.23x`/`2.27x`, `call_js` `1.79x`,
  `super_method` `1.40x`; plus `derived_construct` `2.29x`) and non-T086 forms
  (private methods `2.27x`, generator `for-of` `2.31x`, tagged templates
  `1.99x`).
