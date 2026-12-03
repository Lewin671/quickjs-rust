# T077 Stage 5 Fresh Attribution (`main` `2aa0bd35`) and Dynamic Opcode Mix

Quiet iMac profiling, hardware instruction counts, x86_64 release disassembly, and deterministic `perf-counters` opcode mix driving the frozen [Stage 5 implementation brief](../../proposals/T077-exec-core-stage5.md). Raw `.sample` captures, receipts, and `.asm` dumps stay in `outputs/imac-bench/20261203T070203Z-t077-s5-main-profile/out/`; parsed machine-readable data lives beside this report in [summary.json](summary.json).

---

## 1. Provenance & Method

- **Measured `main` revision**: `2aa0bd3566a42c7b9e0d01aab9e9ab95576b71e9` (`2aa0bd35`, Stage 4 merge of runtime `dcc0d1d7`), canonical release binary built via `qjs_build_revision` (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Binary identity**: `SHA-256 = 78b13d1efac2f057337a7fa05cbd2f1e018ebfb022a4dc48d1f5baf8b8454f3d` (`6,089,020` bytes), `rustc 1.95.0 (59807616e 2026-04-14)`. Comparison base `f258f872caa7601304750856bd84c1a5a7319355`: `SHA-256 = 89eb33fe8523a1dc7c002ba6ae2e55e6d0159fbab1971b457ce6bc775a4a9418` (`6,035,564` bytes).
- **Host**: iMac (`Intel(R) Core(TM) i7-10700 CPU @ 2.90GHz`, x86_64, 32 KiB L1i, macOS 12.6 `21.6.0`).
- **Quiet iMac job ID**: `20261203T070203Z-t077-s5-main-profile` (`--timing`, exit 0 after 245 s, **0 lines in `intruders.log`**, 0 blockers). Covers all 10 development cases, all 7 Stage 4 regressions (profiled and instruction-counted on **both** `2aa0bd35` and `f258f872` in the same quiet job), 4 continuity controls (`broad/empty_loop`, `broad/property_read`, `broad/plain_function_call`, `external/sunspider-1.0/string-unpack-code`), symbol tables for both revisions, and 25 key VM/IC/value disassemblies.
- **Sampling & conservation**: `/usr/bin/sample <pid> 35 1 -mayDie` at 1 ms interval, parsed strictly over `qjs-main` with **100.00% self-sample conservation** on all 28 captures (`21,700` total dev samples, down from `22,423` at `f258f872` and `27,937` at Phase 1 `427b8714`), using the **exact Stage 4 classifier verbatim**. Short external cases use unlooped single runs for hardware insns/cycles/wall and repeat wrappers (`×25`, `×30`, `×18`) for `sample`.
- **Deterministic `perf-counters`**: Local `cargo build --release -p qjs-cli --features perf-counters` at unmodified `2aa0bd35` across all 10 dev cases, 45 external cases, and 31 broad+sentinel cases (zero local timing). Held-out benchmarks were never read, listed, run, or profiled.

---

## 2. Bucket Share on `main` (`2aa0bd35`) and Shift Since Stage 4 Attribution (`f258f872`)

### 2.1 Self-Time Bucket Table (% of `qjs-main` Self Samples; rows sum to 100.0%)

| Case | Samples | Dispatch Body | Call/Return/ Frame | Named Prop IC | Keyed/ Array | Value Clone/Drop | String Ops | Builtins/ Natives | Alloc | GC/ Teardown | Parser/ Compile | Other* |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 1,290 | 39.1 | **21.6** | 2.2 | 2.0 | 5.5 | 0.3 | 1.2 | 4.3 | 1.6 | 2.3 | 19.9 |
| `dev/meriyah/parse` | 1,644 | 31.4 | 13.0 | **18.1** | 2.9 | 5.0 | 1.1 | 0.9 | 5.0 | **7.4** | 0.3 | 14.8 |
| `dev/immutable/persistent` | 2,159 | 35.9 | **19.3** | 7.5 | 3.3 | 6.8 | 0.3 | 0.8 | 6.6 | 1.1 | 1.2 | 17.1 |
| `dev/moment/dates` | 5,954 | 27.5 | 13.7 | **20.9** | 1.5 | 5.8 | 0.8 | 9.3 | 5.9 | 0.3 | 0.2 | 14.2 |
| `dev/diff/compare` | 2,743 | 27.7 | 7.5 | **17.4** | 6.0 | 5.2 | 1.8 | 5.6 | 8.5 | 0.7 | 0.0 | 19.8 |
| `dev/papaparse/csv` | 1,951 | 15.0 | 7.2 | 15.6 | 1.5 | 3.5 | 3.4 | **30.8** | 5.8 | 1.9 | 0.0 | 15.2 |
| `dev/js-yaml/document` | 2,150 | 38.5 | 11.7 | 9.5 | 0.3 | 4.7 | 1.2 | **17.7** | 4.8 | 0.1 | 0.3 | 11.2 |
| `dev/big.js/arith` | 986 | **81.0** | 1.1 | 1.8 | 5.0 | **0.6** | 0.4 | 0.8 | 1.8 | 0.0 | 0.0 | 7.4 |
| `dev/matter-js/simulate` | 2,098 | **67.8** | 2.3 | 14.6 | 1.6 | 7.2 | 0.3 | 0.5 | 0.7 | 0.0 | 0.5 | 4.4 |
| `dev/graphlib/paths` | 725 | 33.7 | 12.3 | **16.7** | 3.5 | 7.2 | 0.6 | 1.8 | 6.2 | 1.7 | 0.4 | 16.1 |
| **Dev Mean (`2aa0bd35`)** | **21,700** | **39.8%** | **11.0%** | **12.4%** | **2.8%** | **5.1%** | **1.0%** | **6.9%** | **5.0%** | **1.5%** | **0.5%** | **14.0%** |
| **Dev Pooled (`2aa0bd35`)** | **21,700** | **35.8%** | **11.4%** | **14.6%** | **2.5%** | **5.4%** | **1.1%** | **8.1%** | **5.3%** | **1.2%** | **0.4%** | **14.2%** |
| Stage 4 Attr Mean (`f258f872`) | 22,423 | 41.5% | 10.6% | 11.8% | 2.7% | 6.7% | 0.9% | 7.2% | 4.8% | 1.4% | 0.5% | 11.9% |
| Phase 1 Mean (`427b8714`) | 27,937 | 32.3% | 14.5% | 12.8% | 4.9% | 6.5% | 3.4% | 6.0% | 4.4% | 0.8% | 0.2% | 14.3% |
| **Δ vs `f258f872` (pp)** | **−3.2%** | **−1.7** | +0.4 | +0.6 | +0.1 | **−1.5** | +0.1 | −0.3 | +0.1 | +0.0 | +0.1 | **+2.1** |
| **Δ vs Phase 1 (pp)** | **−22.3%** | **+7.5** | **−3.5** | −0.4 | **−2.1** | **−1.4** | **−2.4** | +0.9 | +0.6 | +0.7 | +0.3 | −0.3 |
| `kr/json-parse-financial` (×25) | 798 | 0.4 | 0.2 | 22.6 | 1.0 | 2.4 | 6.0 | **39.2** | **20.7** | 3.3 | 0.0 | 4.3 |
| `ss/string-validate-input` (×25) | 860 | 18.4 | 8.9 | 12.3 | 0.3 | 5.6 | 4.7 | 14.8 | 8.9 | 0.0 | 0.0 | **26.1** |
| `ss/bitops-bits-in-byte` (×30) | 794 | **93.7** | 5.2 | 0.1 | 0.0 | 0.5 | 0.0 | 0.0 | 0.0 | 0.1 | 0.0 | 0.4 |
| `kr/imaging-gaussian-blur` | 14,713 | **50.0** | 6.5 | 8.2 | 0.0 | 9.1 | 0.0 | 0.0 | 0.2 | 0.0 | 0.7 | **25.4** |
| `kr/ai-astar` | 4,114 | **41.9** | 0.1 | **16.7** | 0.0 | **18.4** | 0.0 | 0.1 | 0.3 | 0.1 | 0.2 | **22.2** |
| `broad/property_dynamic_read` | 1,489 | **45.1** | 0.0 | **24.6** | **26.9** | 3.4 | 0.0 | 0.1 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/top_level_function_call` | 2,896 | 30.9 | 14.5 | 0.0 | 0.0 | 2.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **52.6** |
| `broad/empty_loop` | 1,178 | **100.0** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/property_read` | 814 | **100.0** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/plain_function_call` | 1,587 | **67.7** | **30.9** | 0.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.3 |
| `ss/string-unpack-code` (×18) | 1,271 | 6.3 | **20.7** | 13.8 | 1.4 | 4.7 | 3.3 | **24.5** | 14.7 | 0.0 | 0.2 | 10.4 |

\* **`Other` sub-breakdown on `2aa0bd35` vs `f258f872` (Dev Mean / Pooled)**:
- `bindings_cells_globals`: **5.69% / 5.77%** (was `5.80%`: `try_captured_cell_load` 1.45% mean / 1.73% pool, `try_fast_global_op` 0.49%, `load_local_slow` 0.66%, `eval_load_local_op` 0.61%, `try_fast_clear_local` 0.51%, `try_store_local_slow` 0.48%).
- `vm_ool_arith_cmp_unary`: **4.01% / 3.86%** (**up +1.65pp** from `2.36%` at `f258f872`! Driven by `try_compare_jump_false_general` 1.24% mean #9 overall, `try_binary_slow`, `try_binary_const_non_number`, `try_compare_const_jump_false_general`, `op_binary`).
- `run_general_rare_dispatch`: **0.88% / 0.97%** (was `0.83%`).
- `true_misc`: **3.45% / 3.60%** (was `2.91%`).

### 2.2 What Moved Since Stage 4 Attribution (`f258f872` -> `2aa0bd35`)

- **Stage 4 cut register-move dispatch and `Value` clone/drop**: `dispatch_loop_body` dropped **−1.7pp mean / −3.4pp pooled** (`41.5% -> 39.8%` mean, `39.2% -> 35.8%` pooled), and `value_clone_drop` dropped **−1.5pp** (`6.7% -> 5.1%` mean; `big.js/arith` fell from `6.8% -> 0.6%` and from `1,503 -> 986` samples, reaching **`1.33× NG`**, the fastest dev case).
- **Stage 4 left an out-of-line compare/binary tail**: `vm_ool_arith_cmp_unary` rose **+1.65pp** (`2.36% -> 4.01%`) because `try_compare_jump_false` (`vm/inline_data.rs:1053`) inlines only `BOTH_LOCAL_CMP` + `(Number, Number)`, sending every mixed-temp and non-number comparison into `try_compare_jump_false_general` (**#9 symbol overall at 1.24% mean; 11.98% self / 25.6% incl in `ai-astar`**).
- **The three largest actionable buckets outside `dispatch::<false>` are now**:
  1. **`named_property_ic` (`12.4%` mean / `14.6%` pooled)** — #2 bucket overall, hitting 9/10 dev cases, 363.8M external hits, and broad property/method workloads.
  2. **`call_return_frame_setup` (`11.0%` mean / `11.4%` pooled)** — splits cleanly into same-VM JS calls (`~6.0%` mean; `try_fast_direct_leaf_call` 2.50% #3 [`5,040 B`], `try_fast_call_local` 1.84% #5 [`8,224 B` — duplicates `execute_borrowed_callee_action` twice!]) and **true nested-VM native→JS callback setup/teardown (`3.71%` mean / `3.00%` pooled, `651` samples)** (`lodash` **10.23%**, `immutable` **8.11%**, `graphlib` **7.31%**, `meriyah` **3.35%**, `js-yaml` **2.14%**, `papaparse` **2.05%**, `diff` **1.79%**, `moment` **1.48%**; `string-unpack-code` **17.39%**).
  3. **`bindings_cells_globals` (`5.69%`) + `vm_ool_arith_cmp_unary` (`4.01%`) = `9.70%` mean**.

### 2.3 Top 20 Symbols Overall (10 Dev Cases, `2aa0bd35`)

| Rank | Symbol | Self Mean % | Self Pooled % | Samples | Incl Mean % | Bucket |
|---:|---|---:|---:|---:|---:|---|
| 1 | `Vm::dispatch::<false>` (`21,456 B`, `subq $456`) | **39.07%** | 35.29% | 7,659 | 92.05% | Dispatch Body |
| 2 | `<Value as Clone>::clone` (`256 B`) | **2.53%** | 2.59% | 561 | 2.53% | Value Clone/Drop |
| 3 | `Vm::try_fast_direct_leaf_call` (`5,040 B`) | **2.50%** | 2.62% | 568 | 2.69% | Call/Frame |
| 4 | `drop_in_place::<Value>` (`240 B`) | **1.91%** | 2.00% | 435 | 1.91% | Value Clone/Drop |
| 5 | `Vm::try_fast_call_local` (`8,224 B`) | **1.84%** | 1.96% | 425 | 2.15% | Call/Frame |
| 6 | `allocator::Pool::with::<allocate>` | **1.83%** | 2.04% | 443 | 2.18% | Allocation |
| 7 | `FirstMatcher::match_pattern` | **1.60%** | 1.84% | 400 | 4.60% | Builtins (RegExp) |
| 8 | `inline_data::try_captured_cell_load` (`5,088 B`) | **1.45%** | 1.73% | 376 | 1.78% | Other (Bindings/Cells) |
| 9 | `inline_data::try_compare_jump_false_general` | **1.24%** | 0.89% | 194 | 1.34% | Other (OOL Cmp) |
| 10 | `regexp::matcher::atom_end` | **1.11%** | 1.24% | 270 | 1.13% | Builtins (RegExp) |
| 11 | `vm_frame_init::prepare_full_frame_into_storage` (`17,520 B`) | **0.98%** | 0.83% | 180 | 1.87% | Call/Frame (Nested VM) |
| 12 | `inline_props::try_fast_get_method_named` | **0.84%** | 1.06% | 230 | 1.60% | Named Prop IC |
| 13 | `CacheData::get_slow_into` (`5,408 B`) | **0.83%** | 1.28% | 277 | 1.31% | Named Prop IC |
| 14 | `inline_props::try_fast_get_named_same_reg` (`1,920 B`) | **0.80%** | 0.74% | 161 | 1.12% | Named Prop IC |
| 15 | `AtomDomain::find_js_string` | **0.79%** | 0.80% | 174 | 0.97% | Named Prop IC |
| 16 | `inline_props::try_fast_set_named_fused` | **0.76%** | 0.82% | 179 | 1.08% | Named Prop IC |
| 17 | `_platform_memmove$VARIANT$Haswell` | **0.74%** | 0.61% | 132 | 0.74% | Allocation |
| 18 | `FirstMatcher::match_group_once_to` | **0.73%** | 0.90% | 196 | 2.44% | Builtins (RegExp) |
| 19 | `Vm::dispatch::<true>` (`22,320 B`, `subq $488`) | **0.68%** | 0.54% | 117 | 12.44% | Dispatch Body |
| 20 | `Vm::load_local_slow` | **0.66%** | 0.65% | 140 | 0.66% | Other (Bindings/Cells) |

Key x86_64 release symbol sizes on `2aa0bd35`: `Vm::dispatch::<false>` = **21,456 B** (`subq $456, %rsp`, **only 48 B below the 21,504 B ceiling**), `Vm::dispatch::<true>` = **22,320 B** (`subq $488`), combined = **43,776 B**.

---

## 3. Dynamic Opcode Mix (`perf-counters` at `2aa0bd35`)

### 3.1 Executed-Op Histogram per Case (% of `executed_ops`; family counters partition 100.0%)

| Case | Ops (M) | `LoadLocal` | `StoreLocal` | `AssignLocal` | Stack (`Dup`/ `Clear`) | `LoadConst` | Numeric (`Bin`/`Un`/ `Upd`) | Named Prop | Computed Prop | Call/ New | Branch/ Return* | Global/ This | General | `BB%` | Nested VMs | Native Calls |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 75.41 | 12.2 | 2.9 | 0.2 | 11.2 | 2.8 | 19.2 | 3.8 | 4.3 | 6.2 | 33.3 | 0.1 | 3.7 | 0.32 | **562,521** | 328,235 |
| `dev/meriyah/parse` | 63.88 | 8.9 | 8.6 | 0.2 | 11.6 | 4.6 | 10.2 | 13.9 | 3.7 | 4.3 | 22.0 | 1.0 | 11.1 | 1.47 | **133,972** | 563,966 |
| `dev/immutable/persistent` | 86.30 | 15.4 | 3.3 | 1.4 | 10.9 | 2.4 | 12.9 | 10.8 | 4.9 | 6.8 | 26.1 | 2.5 | 2.5 | 1.14 | **362,255** | 952,623 |
| `dev/moment/dates` | 153.09 | 7.0 | 3.0 | 2.4 | 12.4 | 2.7 | 12.8 | 18.1 | 1.9 | 8.7 | 25.0 | 4.1 | 1.9 | 0.70 | **86,401** | 6,182,564 |
| `dev/diff/compare` | 140.05 | 11.1 | 6.1 | 1.5 | 10.2 | 2.3 | 15.5 | 12.0 | 3.5 | 2.5 | 18.8 | 1.0 | 15.5 | 1.63 | **70,754** | 1,744,215 |
| `dev/papaparse/csv` | 39.83 | 11.4 | 2.2 | 2.6 | 14.8 | 3.5 | 11.0 | 11.0 | 3.8 | 7.9 | 27.4 | 0.5 | 3.9 | 3.11 | **91,444** | 2,913,616 |
| `dev/js-yaml/document` | 92.11 | 7.7 | 4.0 | 3.2 | 14.7 | 3.2 | 13.3 | 15.6 | 1.1 | 6.7 | 30.1 | 0.4 | 0.2 | 0.02 | 172 | 2,818,619 |
| `dev/big.js/arith` | 189.08 | 3.8 | 3.3 | 2.1 | 6.7 | 0.6 | 19.9 | 0.4 | **36.3** | 0.1 | 19.8 | 0.0 | 7.0 | 0.01 | 1 | 136,503 |
| `dev/matter-js/simulate` | 229.35 | 1.1 | 0.6 | 2.4 | 7.8 | 0.7 | **28.0** | **32.0** | 6.6 | 0.4 | 20.1 | 0.3 | 0.1 | 0.00 | **120,298** | 343,736 |
| `dev/graphlib/paths` | 25.57 | 7.8 | 11.6 | 2.4 | 3.8 | 4.0 | 4.4 | 18.8 | 16.0 | 4.2 | 13.8 | 0.4 | 12.6 | 0.03 | **75,481** | 161,605 |
| **Dev Pooled (`2aa0bd35`)** | **1,094.67** | **7.1%** | **3.5%** | **1.9%** | **10.0%** | **2.0%** | **17.6%** | **14.9%** | **9.9%** | **3.8%** | **23.0%** | **1.1%** | **5.0%** | **0.62** | **1,503,299** | **16,145,682** |
| **External (45) Mean** | 4,407.5† | 5.4% | 1.6% | 1.6% | 4.2% | 1.9% | **34.6%** | 8.4% | 11.5% | 3.9% | 17.1% | 3.0% | 3.6% | — | 471,954† | — |
| **Broad+Sent (31) Mean** | 76.6† | 5.1% | 2.9% | 0.5% | 0.8% | 1.5% | **36.5%** | 6.7% | 7.5% | 5.5% | 28.1% | 0.8% | 1.7% | — | **31†** | — |
| `kr/json-parse-financial` | 0.01 | 14.2 | 0.0 | 0.0 | 0.0 | 0.0 | 14.9 | 7.1 | 0.0 | 7.1 | 14.2 | 14.2 | 28.4 | 21.28 | 1 | 1,001 |
| `ss/string-validate-input` | 1.38 | 4.1 | 7.1 | 1.9 | 6.7 | 5.4 | 17.1 | 11.3 | 1.7 | 10.6 | 19.0 | 10.2 | 4.8 | 4.51 | 1 | 86,004 |
| `ss/bitops-bits-in-byte` | 5.92 | 0.0 | 3.0 | 0.0 | 13.6 | 0.0 | **33.3** | 0.0 | 0.0 | 1.5 | **48.5** | 0.0 | 0.0 | 0.00 | 1 | 1 |
| `kr/imaging-gaussian-blur` | 1,777.85 | 15.9 | 0.0 | 0.0 | 2.2 | 4.1 | **37.4** | 8.0 | 12.0 | 8.0 | 4.4 | 8.0 | 0.0 | 0.00 | 1 | 57 |
| `kr/ai-astar` | 474.87 | 0.0 | 0.0 | 0.0 | 10.0 | 0.0 | 10.0 | **30.0** | 10.1 | 0.0 | **30.0** | 9.9 | 0.0 | 0.00 | 1 | 34,301 |
| `broad/property_dynamic_read` | 9.00 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 44.4 | 0.0 | **33.3** | 0.0 | 22.2 | 0.0 | 0.0 | 0.00 | 1 | 3 |
| `broad/top_level_function_call` | 14.00 | 14.3 | 7.1 | 0.0 | 7.1 | 0.0 | 28.6 | 0.0 | 0.0 | 7.1 | 21.4 | 14.3 | 0.0 | 0.00 | 1 | 3 |
| `ss/string-unpack-code` | 0.60 | 16.8 | 0.0 | 0.0 | 6.1 | 4.5 | 10.7 | 3.4 | 16.8 | 8.4 | 31.0 | 2.3 | 0.0 | 0.01 | **81,467** | 30,231 |

\* `Branch/Return` includes `CompareJumpFalse` and `CompareConstJumpFalse`. † Pooled totals across the lane (`broad+sentinel` at 50K iters/case).

### 3.2 Workload Share by Dominant Execution Category (10 Dev Cases, `2aa0bd35`)

- **Numeric (`Binary`/`Unary`/`Update` + `Compare*JumpFalse`)**: `17.6%` of executed dev ops (`192.9M`) plus numeric compares inside `23.0%` Branch/Return. Highest in `matter-js/simulate` (28.0% — predominantly **f64 physics**, not i32) and `big.js/arith` (19.9% + 36.3% computed array indexing — already `1.33× NG`, fastest dev case).
- **Calls & returns**: `29.30M` ordinary JS calls (`27.80M` same-VM + **`1.50M` nested-VM native callbacks**) plus `16.15M` native calls (`11.0%` self mean / `11.4%` pooled). Over half of all `ColdFrame` pool requests (`1.50M / 2.60M`) are created by nested-VM callbacks calling `prepare_full_frame_into_storage`.
- **Native→JS callbacks across lanes**: **8/10 dev cases** (`3.71%` mean / `3.00%` pooled pure setup/teardown overhead), **5/45 external cases** with `> 1,000` nested VMs (`hash-map` 180K, `raytrace-public-class-fields` 179K, `string-unpack-code` 81K [`17.39%`], `string-tagcloud` 26K, `date-format-tofte` 5.5K), and **0/31 broad+sentinel cases** (`nested_vm = 31` = 1 root VM/case).
- **`Value` clone/drop**: `5.1%` dev mean / `5.4%` pooled (`624` clone samples + `509` drop samples), down −1.5pp from `f258f872`. Largest callers: `Vm::dispatch::<false>` (`1.10%` clone + `0.69%` drop), `try_captured_cell_load` (`0.36%` clone), `CacheData::versioned_own_value` + `NamedStore::descriptor` (`0.32%` clone), `try_zero_copy_general_native_call` + `try_fast_get_named_same_reg` + `try_fast_native_slice_call_in_regs` (`0.37%` drop).

---

## 4. Root Causes of the Seven Stage 4 Regressions (`2aa0bd35` vs `f258f872`)

| Case | Formal Ratio | Insns Ratio (`2aa0`/`f258`) | Root Cause (Backed by Profile Diff & Op Counts) | Removed by Stage 5? |
|---|---:|---:|---|---|
| `kr/json-parse-financial` | 1.059 | **1.0037×** (`422.4M -> 423.9M`) | Only 14,130 JS ops (`0.4%` dispatch); `99.6%` is native `JSON.parse` (`object_sequence` +11s, `value` +21s, `ValueSlots::push` +9s, `allocator::allocate` +9s). Nearly identical retired instructions show pure code-layout / placement shift in `JsonParser`/allocator. | **No** (native parser layout drift; orthogonal to VM execution core). |
| `ss/string-validate-input` | 1.032 | **1.0189×** (`436.1M -> 444.3M`) | Prototype method lookups (`zip.charAt`, `zip.concat`, `pattern.test`) rose `+26s` (`versioned_own_value` +14s, `try_fast_get_method_named` +12s), and Stage 4 string `BinaryConst`/`Binary` (`email + "..."`, `tmp += letters[l]`) bounced through `try_binary_const_non_number` (+8s) -> `op_binary` (+8s) -> `eval_binary_values_with_fused_target` (+7s). | **Yes (S5.2)** — prototype-method IC flattening removes the `+26s` `versioned_own_value` / `try_fast_get_method_named` overhead. |
| `ss/bitops-bits-in-byte` | 1.031 | **1.0583×** (`418.3M -> 442.7M`) | `93.7%` in `dispatch::<false>`, `5.2%` in `try_fast_call_local`. Unified `Binary`/`CompareJumpFalse` flag-bit checks (`LHS_LOCAL`/`RHS_LOCAL`/`ASSIGN_DST`) on every `&`, `<<=`, `<` inside `bitsinbyte(b)` added `+24.4M` retired insns (`+59s` in `dispatch::<false>`). | **Partially (S5.3)** — deduplicating `try_fast_call_local` (5.2% surface) offsets part; keeping `dispatch::<false>` lean avoids further drift. |
| `kr/imaging-gaussian-blur` | 1.030 | **1.0262×** (`228.4B -> 234.4B`) | Fusing captured/global locals into unified `Binary` & `CompareJumpFalse` caused `fast_read_slot_hot` misses to jump into double-OOL `try_binary_slow` (`0 -> +609s`, `4.14%`) + `try_read_captured_number` (`+470s`, `3.98%`) + `try_compare_jump_false_general` (`0 -> +145s`), plus `+147s` in `try_fast_get_method_named` (`8.15%`, `Math.floor`/`Math.exp`). | **Yes (S5.2 + S5.3)** — S5.2 flattens `try_fast_get_method_named` (`8.15%`) and S5.3 eliminates double-OOL `try_binary_slow -> try_read_captured_number` & `try_compare_jump_false_general`. |
| `kr/ai-astar` | 1.027 | **1.0534×** (`55.3B -> 58.3B`) | `try_compare_jump_false` only inlines `BOTH_LOCAL_CMP` + `(Number, Number)`, sending object/boolean compares (`currentNode == end`, `neighbor.closed`) through double-OOL `try_compare_jump_false_general` (`0 -> +493s`, **`11.98%` self / `25.6%` incl!**) + `eval_non_number_compare_general` (`+48s`), alongside `16.3%` in `try_fast_get_named_same_reg` (`curr = curr.parent`). | **Yes (S5.2 + S5.3)** — S5.2 removes `Rc` clone/drop in `same_reg` (`16.3%`) and S5.3 flattens `CompareJumpFalse` non-number/mixed compares (`12.0%`). |
| `broad/property_dynamic_read` | 1.056 | **0.9500×** (`27.50B -> 26.13B`) | Retired instructions **improved −5.00%** (`0.9500×`), yet wall time regressed `+5.6%` (`+91s` in `dispatch::<false>`, `+58s` in `try_fast_get_prop`). Pure code-layout / IPC placement shift when `dispatch::<false>` grew `20,992 -> 21,456 B`. | **Indirectly (S5.2/S5.3)** — keeping `dispatch::<false>` lean and re-checking placement; no logic regression exists. |
| `broad/top_level_function_call` | 1.035 | **1.0097×** (`43.59B -> 44.01B`) | Top-level `i < iterations` misses `fast_read_slot_hot` (`HAS_GLOBAL_ROOT`) and routes through heavier `try_compare_jump_false_general` (`0 -> +107s`, `3.69%`) -> `try_read_captured_number` (`+60s`, `8.01%`) instead of deleted `try_compare_locals_numbers_slow` (`-55s`), plus `+59s` in `op_call_local` (`5.46%`). | **Yes (S5.3)** — inlining `read_captured_number` into `try_compare_jump_false_general` and streamlining `try_fast_call_local` / `try_fast_direct_leaf_call` (`9.15%`). |

---

## 5. Candidate Comparison Driving the Stage 5 Choice

| Candidate Mechanism | Measured Dev Surface (`2aa0bd35`) | External (45) / Broad+Sent (31) Reach | `dispatch::<false>` Impact (`21,456 / 21,504 B`) | Decision |
|---|---|---|---|---|
| **1. Shared-stack native→JS callbacks (`NativeBoundary`, S5.1)** | **`3.71%` mean / `3.00%` pooled** (`1.50M` nested VMs; `lodash` 10.2%, `immutable` 8.1%, `graphlib` 7.3%) -> **−2.5% to −3.0% dev** | Ext: 5/45 cases (`−0.6% to −1.0%`, `string-unpack-code` 17.4%, `hash-map`, `raytrace`). **Broad+Sent: 0/31 (`~0.0%`)** — cannot satisfy `< 1.0` on Broad+Sent alone. | **`0 B`** | **SELECTED (Sub-step S5.1).** |
| **2. Named-Property IC & Prototype-Method Flattening (S5.2)** | **`12.4%` mean / `14.6%` pooled** (#2 bucket; `~5.2%` pooled in directly targeted Tier B helpers) -> **−1.8% to −2.8% dev** | **High on all lanes**: Ext `−1.5% to −2.8%` (`ai-astar`, `gaussian-blur`, `string-validate-input`, `raytrace`, `hash-map`); Broad+Sent `−1.2% to −2.5%`. | **`0 B`** (all Tier B `inline_props.rs` + `named_property_cache.rs`) | **SELECTED (Sub-step S5.2).** |
| **3. `CompareJumpFalse` / Captured-Operand OOL Recovery & `try_fast_call_local` Deduplication (S5.3)** | **`~6.5%` mean** (`try_fast_call_local` 1.84% [`8,224 B` -> `~4.2 KiB`], `try_compare_jump_false_general` 1.24%, `try_captured_cell_load` 1.45%, `try_binary_slow`/captured ~1.0%) -> **−1.5% to −2.5% dev** | **High on all lanes**: Ext `−1.5% to −2.5%` (recovers `ai-astar`, `gaussian-blur`, `top_level_function_call`); Broad+Sent `−2.0% to −3.5%` (`plain_function_call` 30.9%, `top_level_function_call`). | **`<= 0 B` net** (`<= 21,504 B`, `subq <= 456`) | **SELECTED (Sub-step S5.3).** |
| **4. Safe `Value::Int32(i32)` enum variant** | `17.6%` numeric ops (includes f64 `matter-js`; `big.js` already `1.33× NG`); `0%` of `value_clone_drop`. | Mixed: wins on `bitops`/`crypto`, hurts f64 (`matter-js`, `gaussian-blur`, `desaturate`, `audio-*`). | **REJECTED**: 4-way `(Int32\|Number)` + overflow/`-0` checks blow `21,456 B` past `21,504 B` by +3–6 KiB; 2,508 `Value::Number` sites. | **DEFERRED.** |
| **5. S5 `unsafe` 8-byte NaN-boxed `Value` + custom `HeapHeader`** | `value_clone_drop` = **`5.1%` mean / `5.4%` pooled** (down −1.5pp in S4; NG also uses 16B `JSValue`). | Hard ceiling `< 4%` across all lanes. | **DISQUALIFIED** by standing rule (`no unsafe`) and small ceiling. | **DEFERRED.** |
| **6. RegExp matcher optimization** | `5.19%` mean (`papaparse` 28%, `js-yaml` 14%, `moment` 6%; 0% on 6/10 dev cases). | Narrow ext; `0%` broad+sentinel. | `0 B` | **Orthogonal future unit.** |
