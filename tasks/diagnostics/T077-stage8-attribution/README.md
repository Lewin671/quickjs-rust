# T077 Stage 8 Fresh Attribution (`main` `c4a04317`), Per-Op Instruction Audit, Regression Root Causes, and Re-Priced `unsafe` vs Safe Options

Quiet iMac profiling of `main` (`c4a04317`, Stage 7 merge), comparison base `cfd230f9` (Stage 6, for both public Stage 7 regressions), and reference `quickjs-ng` (`f7830186`), hardware instruction/cycle counts, x86_64 release disassembly, N→2N op-family microbenchmark instruction counts, and deterministic `perf-counters` driving the frozen [Stage 8 implementation brief](../../proposals/T077-exec-core-stage8.md). Raw `.sample` captures, receipts, and `.asm` dumps stay in `outputs/imac-bench/20261205T023654Z-t077-s8-main-profile/out/`; compact aggregated data (`46.7 KiB`) lives beside this report in [summary.json](summary.json).

---

## 1. Provenance & Method

- **Measured `main` revision**: `c4a043178cca938c6fec8aee9bfad8b9eed58f3d` (`c4a04317`, merge of accepted Stage 7 runtime `8167d24a`), canonical release binary built via `qjs_build_revision` (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Binary identity**: `SHA-256 = 683a2ca10cdee0f442be06a458409311c886fabb2db300e49911734689e63b06` (`6,168,220` bytes), `rustc 1.95.0 (59807616e 2026-04-14)`. Comparison base `cfd230f92f1c50e8d19afccf97b7866a38baebe5`: `SHA-256 = 69dc5ea42b5823bca842b6f72aff725fd38b69883a39242328c3f56636feb8f9` (`6,182,644` bytes, byte-identical to Stage 7 attribution). Reference `quickjs-ng` (`f7830186`): `SHA-256 = 919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40` (`1,447,872` bytes).
- **Host**: iMac (`Intel(R) Core(TM) i7-10700 CPU @ 2.90GHz`, x86_64, 32 KiB L1i, macOS 12.6 `21.6.0`).
- **Quiet iMac job ID**: `20261205T023654Z-t077-s8-main-profile` (`--timing`, exit 0 after 205 s, **0 lines in `intruders.log`**). Covers all 10 development cases, both public Stage 7 regressions (`broad/array_index_of`, `broad/global_read` — profiled on both `c4a04317` and `cfd230f9` plus 7 alternating insns/cycles/wall pairs; held-out `d3-array` is acceptance-only and was never read, listed, run, or profiled), the top 5 external cases with the largest remaining ratio vs QuickJS-NG (plus #6 `sunspider-1.0/math-partial-sums`, tied with #5 at `2.0217×` vs `2.0220×` NG), 3 continuity controls (`broad/empty_loop`, `broad/property_read`, `broad/plain_function_call`), `quickjs-ng` profiles + hardware counters on all 10 dev and 6 external cases, N→2N hardware instruction counts for both Rust and QuickJS-NG across 12 `broad-micro` op-family cases, symbol tables, and x86_64 disassemblies of 60 candidate, 16 base, and 3 QuickJS-NG symbols.
- **Sampling & conservation**: `/usr/bin/sample <pid> 35 1 -mayDie` at 1 ms interval, parsed strictly over `qjs-main` (and `com.apple.main-thread` for `quickjs-ng`) with **100.00% self-sample conservation** verified on every capture (`19,580` Rust dev samples vs `20,684` at `cfd230f9`, `-5.3%`; `10,312` QuickJS-NG dev samples). The Stage 7 bucket classifier was cross-validated against `cfd230f9` raw samples (`0.00pp` drift on `dispatch_loop_body`, `<= 0.15pp` across `call_return_frame_setup`/`named_property_ic`/`keyed_array_access`/`value_clone_drop`/`string_ops`/`parser_compile`, `<= 1.00pp` max on `builtins_natives`/`other`), extended with Stage 7's `store_slot_drop_cold` in `value_clone_drop` and `inline_specialized::` in `other:vm_ool_arith_cmp_unary`, and applied identically to both `c4a04317` and `cfd230f9` for apples-to-apples deltas.
- **Deterministic `perf-counters`**: Local `cargo build --release -p qjs-cli --features perf-counters` at unmodified `c4a04317` across all 10 dev, 6 external, and 12 `broad-micro` N→2N cases (zero local timing).

---

## 2. Bucket Share on `main` (`c4a04317`) and Shift Since Stage 7 Attribution (`cfd230f9`)

### 2.1 Self-Time Bucket Table (% of `qjs-main` Self Samples; rows sum to 100.0%)

| Case | Samples | Dispatch Body | Call/Return/ Frame | Named Prop IC | Keyed/ Array | Value Clone/Drop | String Ops | Builtins/ Natives | Alloc | GC/ Teardown | Parser/ Compile | Other* |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 1,124 | 42.4 | **16.3** | 2.9 | 1.1 | 7.7 | 0.1 | 0.5 | 3.7 | 1.7 | 2.3 | **21.3** |
| `dev/meriyah/parse` | 1,492 | 30.2 | 10.4 | **19.3** | 2.0 | 4.8 | 2.0 | 0.9 | 6.2 | **7.8** | 0.8 | 15.6 |
| `dev/immutable/persistent` | 1,957 | 36.6 | **16.8** | 9.2 | 2.4 | 7.1 | 0.4 | 1.1 | 4.6 | 1.2 | 1.1 | 19.6 |
| `dev/moment/dates` | 5,586 | 25.8 | 13.8 | **19.1** | 1.1 | 6.6 | 1.7 | 9.1 | 5.2 | 0.2 | 0.1 | 17.4 |
| `dev/diff/compare` | 2,522 | 25.9 | 7.3 | **20.4** | 4.2 | 6.6 | 1.3 | 4.6 | 7.9 | 0.2 | 0.2 | **21.4** |
| `dev/papaparse/csv` | 1,753 | 13.5 | 6.4 | 12.8 | 0.7 | 5.1 | 2.7 | **34.1** | 7.0 | 2.0 | 0.1 | 15.5 |
| `dev/js-yaml/document` | 1,953 | 35.3 | 14.1 | 8.7 | 0.6 | 6.0 | 0.9 | **16.7** | 4.9 | 0.2 | 0.4 | 12.1 |
| `dev/big.js/arith` | 818 | **81.4** | 1.2 | 3.4 | 3.5 | 1.6 | 0.2 | 1.7 | 2.6 | 0.0 | 0.0 | 4.3 |
| `dev/matter-js/simulate` | 1,714 | **60.6** | 2.3 | 13.5 | 2.6 | **14.4** | 0.2 | 0.5 | 0.9 | 0.1 | 0.6 | 4.3 |
| `dev/graphlib/paths` | 661 | 32.2 | 8.5 | **15.9** | 4.5 | 8.0 | 0.6 | 1.5 | 4.2 | 2.0 | 0.5 | 22.1 |
| **Dev Mean (`c4a04317`)** | **19,580** | **38.41%** | **9.70%** | **12.52%** | **2.27%** | **6.77%** | **1.02%** | **7.08%** | **4.75%** | **1.53%** | **0.61%** | **15.35%** |
| **Dev Pooled (`c4a04317`)** | **19,580** | **33.62%** | **10.79%** | **14.50%** | **1.95%** | **6.88%** | **1.23%** | **8.29%** | **5.12%** | **1.16%** | **0.47%** | **15.98%** |
| Stage 7 Attr Mean (`cfd230f9`, same cls) | 20,684 | 40.45% | 9.08% | 12.30% | 2.39% | 5.36% | 1.07% | 6.58% | 4.64% | 1.51% | 0.52% | 16.09% |
| Stage 7 Attr Mean (`cfd230f9`, committed) | 20,684 | 40.45% | 9.12% | 12.40% | 2.36% | 5.21% | 1.08% | 7.22% | 4.87% | 1.71% | 0.48% | 15.09% |
| **Δ vs `cfd230f9` (same cls, pp)** | **−5.3%** | **−2.05** | **+0.62** | **+0.22** | −0.12 | **+1.41** | −0.05 | +0.51 | +0.11 | +0.02 | +0.08 | **−0.74** |
| `ss/bitops-bitwise-and` (×20; **2.91× NG**) | 982 | 34.5 | 0.0 | 6.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **58.7** |
| `ss/controlflow-recursive` (×40; **2.58× NG**) | 901 | **62.3** | **26.3** | 0.1 | 0.0 | 2.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 8.5 |
| `ss/crypto-md5` (×45; **2.27× NG**) | 781 | **65.6** | **17.0** | 1.4 | 2.4 | 2.7 | 0.1 | 0.1 | 1.2 | 0.1 | 0.0 | 9.3 |
| `ss/crypto-sha1` (×45; **2.05× NG**) | 755 | **69.9** | **15.2** | 1.2 | 1.1 | 1.6 | 0.1 | 0.4 | 1.1 | 0.0 | 0.1 | 9.3 |
| `js3/hash-map` (**2.02× NG**) | 669 | **50.1** | **16.3** | **12.0** | 2.4 | 6.1 | 0.3 | 1.3 | 3.0 | 0.3 | 0.0 | 8.2 |
| `ss/math-partial-sums` (×35; **2.02× NG**) | 856 | **42.2** | 8.5 | 5.4 | 0.0 | 3.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **40.9** |
| `broad/array_index_of` (10M; **1.042× s7**) | 604 | 23.5 | **34.9** | 16.9 | 0.0 | **16.7** | 0.0 | 0.0 | 0.0 | 1.5 | 0.0 | 6.5 |
| `broad/global_read` (60M; **1.036× s7**) | 912 | **52.4** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **47.6** |
| `broad/empty_loop` (200M) | 1,049 | **99.9** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.1 | 0.0 | 0.0 |
| `broad/property_read` (16M) | 692 | **99.9** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.1 | 0.0 | 0.0 |
| `broad/plain_function_call` (18M) | 1,465 | **68.5** | **30.1** | 0.0 | 0.0 | 1.4 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |

\* **`Other` sub-breakdown on `c4a04317` vs `cfd230f9` (Dev Mean / Pooled, same classifier)**:
- `bindings_cells_globals`: **5.48% / 5.40%** (`+0.09pp`: `try_captured_cell_load` 1.44% mean / 1.69% pool, `eval_load_local_op` 0.64%, `try_store_local_slow` 0.59%, `load_local_slow` 0.56%, `try_fast_global_op` 0.55% / 0.80% pool [`12,752 B`], `try_fast_clear_local` 0.48%).
- `vm_ool_arith_cmp_unary`: **2.51% / 2.61%** (**`−1.50pp`!!** S7.2 inline `CmpConstStrictEqJumpFalse` / `StrictEqConst` knocked `try_compare_jump_false_general` out of the Top 25 from #8 `1.15%` -> `< 0.45%`!).
- `run_general_rare_dispatch`: **0.58% / 0.67%** (`−0.11pp`: `handle_segment_miss::<false>` 0.47% self / 12.00% incl).
- `true_misc`: **6.78% / 7.29%** (`+0.78pp`, dominated by macOS TLS `tlv_get_addr` `0.55%` and scattered `< 0.35%` helpers).

### 2.2 What Moved Since Stage 7 Attribution (`cfd230f9` -> `c4a04317`)

- **Stage 7 cut `dispatch_loop_body` and OOL comparison sharply**: total dev samples fell `20,684 -> 19,580` (**−5.3%**, formal 30-block dev `0.9470×`), pooled dev retired instructions fell `213.71B -> 202.16B` (**−5.41%**, **`−11.55B` insns**), `dispatch_loop_body` dropped **`−2.05pp` mean / `−2.91pp` pooled** (`36.54% -> 33.62%`), and `vm_ool_arith_cmp_unary` dropped **`−1.50pp`**!
- **Two costs rose in relative (and absolute) prominence**:
  1. **`value_clone_drop` jumped `+1.41pp` to `6.77%` mean (`6.88%` pooled)** — driven by S7.1a's **`#[cold]` `store_slot_drop_cold`** (#11 overall at `0.97%` mean / `1.52%` incl; `matter-js/simulate` `value_clone_drop` jumped `7.4% -> 14.4%`!) plus `copy_non_number_reg_slot` (#14 at `0.83%` mean, nested inside `LoadLocal` of objects/arrays/strings).
  2. **`call_return_frame_setup` rose `+0.62pp` to `9.70%` mean (`10.79%` pooled)** because S7.3 was reverted — it is now the **#2 gap pillar vs QuickJS-NG** (`+2,103 ms`, `+22.0%` of the remaining net gap, overtaking `dispatch_loop_body` at `+1,970 ms`!).

### 2.3 Top 25 Symbols Overall (10 Dev Cases, `c4a04317`)

| Rank | Symbol | Size / `subq` | Self Mean % | Self Pooled % | Samples | Incl Mean % | Bucket |
|---:|---|---:|---:|---:|---:|---:|---|
| 1 | `Vm::dispatch::<false>` | `20,048 B / 440` | **37.74%** | 33.06% | 6,474 | 92.00% | Dispatch Body |
| 2 | `<Value as Clone>::clone` | `256 B` | **2.68%** | 2.77% | 543 | 2.68% | Value Clone/Drop |
| 3 | `drop_in_place::<Value>` | `240 B` | **2.12%** | 2.16% | 423 | 2.12% | Value Clone/Drop |
| 4 | `allocator::Pool::with::<allocate>` | — | **2.00%** | 2.20% | 431 | 2.33% | Allocation |
| 5 | `Vm::try_fast_direct_leaf_call` | `3,104 B / 264` | **1.70%** | 2.02% | 396 | 2.27% | Call/Frame |
| 6 | `FirstMatcher::match_pattern` | `6,192 B` | **1.63%** | 1.92% | 375 | 5.48% | Builtins (RegExp) |
| 7 | `inline_data::try_captured_cell_load` | `2,848 B / 120` | **1.44%** | 1.69% | 331 | 2.26% | Other (Bindings/Cells) |
| 8 | `regexp::matcher::atom_end` | — | **1.32%** | 1.48% | 289 | 1.40% | Builtins (RegExp) |
| 9 | `FirstMatcher::match_group_once_to` | — | **1.15%** | 1.33% | 261 | 2.95% | Builtins (RegExp) |
| 10 | `Vm::push_borrowed_leaf_frame` | `2,512 B / 280` | **1.04%** | 1.04% | 203 | 1.13% | Call/Frame |
| 11 | `frame_bank::store_slot_drop_cold` | `64 B` (`#[cold]`) | **0.97%** | 0.93% | 182 | 1.52% | Value Clone/Drop |
| 12 | `inline_props::try_fast_set_named` | `4,464 B / 184` | **0.90%** | 0.93% | 182 | 1.38% | Named Prop IC |
| 13 | `inline_props::try_fast_get_method_named` | `1,760 B / 72` | **0.87%** | 1.10% | 216 | 1.54% | Named Prop IC |
| 14 | `frame_bank::copy_non_number_reg_slot` | `384 B` | **0.83%** | 0.84% | 164 | 1.05% | Call/Frame (Slot Copy) |
| 15 | `Vm::classify_borrowed_received_upvalue` | `784 B` | **0.75%** | 0.82% | 160 | 0.75% | Call/Frame |
| 16 | `Vm::dispatch::<true>` | `20,992 B / 472` | **0.67%** | 0.56% | 109 | 12.58% | Dispatch Body |
| 17 | `allocator::Pool::with::<release>` | — | **0.66%** | 0.72% | 141 | 0.86% | Allocation |
| 18 | `Vm::eval_load_local_op` | `1,584 B` | **0.64%** | 0.41% | 81 | 0.71% | Other (Bindings/Cells) |
| 19 | `vm_fast_native::try_fast_native_slice_call_in_regs` | `624 B` | **0.63%** | 0.76% | 149 | 2.14% | Call/Frame |
| 20 | `inline_props::try_fast_get_named_same_reg` | `608 B / 16` | **0.61%** | 0.50% | 97 | 1.32% | Named Prop IC |
| 21 | `inline_data::try_store_local_slow` | `592 B` | **0.59%** | 0.35% | 69 | 0.59% | Other (Bindings/Cells) |
| 22 | `Vm::load_local_slow` | `4,800 B` | **0.56%** | 0.53% | 103 | 0.56% | Other (Bindings/Cells) |
| 23 | `_platform_memmove$VARIANT$Haswell` | — | **0.56%** | 0.53% | 103 | 0.56% | Allocation |
| 24 | `tlv_get_addr` | — | **0.55%** | 0.66% | 129 | 0.55% | Other (TLS) |
| 25 | `inline_data::try_fast_global_op` | **`12,752 B / 200`** | **0.55%** | 0.80% | 157 | 0.63% | Other (Bindings/Cells) |

---

## 3. Attributing the Remaining 1.80× Gap to QuickJS-NG

### 3.1 Hardware Counter Summary (`c4a04317` vs QuickJS-NG `f7830186`, Same Quiet Job)

- **Development (10 cases)**: Rust retires **1.5835× geomean** more instructions than QuickJS-NG (`202.16B` vs `128.46B` pooled = `1.5737×`, excess **`+73.70B` instructions**, down from `+85.29B` on `cfd230f9`), with quiet single-run wall geomean **1.7836×** (formal 30-block **1.8008×**; pooled wall `20,838.1 ms` vs `11,265.8 ms` = `1.8497×`, net excess **`+9,572.3 ms`**). Thus **79.4% of the log-ratio wall gap (`ln 1.5835 / ln 1.7836`) is retired instructions** and **20.6% (`1.1263×`) is lower IPC**.
- **Per-case dev insns / wall ratios vs NG (formal 30-block NG wall in parens)**: `immutable/persistent` `1.79× / 2.23×` (`2.27×`), `moment/dates` `1.68× / 2.13×` (`2.15×`), `meriyah/parse` `1.85× / 2.09×` (`2.10×`), `js-yaml/document` `2.04× / 2.09×` (`2.10×`), `lodash/transform` `1.76× / 1.98×` (`1.99×`), `papaparse/csv` `1.81× / 1.95×` (`1.97×`), `graphlib/paths` `1.41× / 1.61×` (`1.65×`), `diff/compare` `1.40× / 1.55×` (`1.58×`), `matter-js/simulate` `1.31× / 1.47×` (`1.47×`, down from `1.82×`!), `big.js/arith` `1.06× / 1.10×` (`1.11×`, down from `1.29×`!).
- **Top 5 external cases vs NG (+ #6 `math-partial-sums`, tied at `2.022×`)**:
  1. `bitops-bitwise-and` (formal **`2.913× NG`**, `2.93×` insns): NG `99.7%` `JS_CallInternal`; Rust **`38.0%` `try_fast_global_op` (`12.8 KiB`!)** + `34.5%` `dispatch::<true>` + `10.1%` `try_compare_numbers_slow` + `6.8%` `fast_number_binary_numbers` + `6.2%` `try_captured_cell_load`.
  2. `controlflow-recursive` (formal **`2.584× NG`**, `2.60×` insns): NG `98.4%` `JS_CallInternal`; Rust `62.2%` `dispatch::<false>` + **`26.3%` call/return** (`17.9%` `try_fast_direct_leaf_call`, `4.1%` `stage_non_identity_direct_leaf_args`, `3.3%` `call_with_discard`) + **`8.5%` `try_captured_cell_load`**.
  3. `crypto-md5` (formal **`2.274× NG`**, `2.21×` insns): NG `87.4%` `JS_CallInternal`; Rust `65.6%` `dispatch::<false>` + **`17.0%` call/return** (`8.7%` `try_fast_direct_leaf_call`, `2.3%` `push_borrowed_leaf_frame`) + `5.5%` `try_captured_cell_load` + `f64` bitwise conversions.
  4. `crypto-sha1` (formal **`2.049× NG`**, `2.01×` insns): NG `87.5%` `JS_CallInternal`; Rust `69.8%` `dispatch::<false>` + **`15.2%` call/return** (`9.5%` `try_fast_direct_leaf_call`, `1.9%` `call_with_discard`) + `5.8%` `try_captured_cell_load` + `f64` bitwise conversions.
  5. `jetstream3-js-subset/hash-map` (formal **`2.022× NG`**, `1.97×` insns): NG `69.8%` `JS_CallInternal`; Rust `50.1%` `dispatch::<false>` + **`16.3%` call/return** (`7.8%` `try_fast_direct_leaf_call`) + `12.0%` named IC + `6.1%` `value_clone_drop`.
  6. `math-partial-sums` (formal **`2.022× NG`**, `1.99×` insns): NG `68.1%` `JS_CallInternal`; Rust `42.2%` `dispatch::<true>` + **`30.0%` `try_fast_global_op`** + `5.1%` `try_fast_native_slice_call_in_regs` + `4.8%` `try_fast_get_method_named`.

### 3.2 Bucket-by-Bucket Attribution of the Development Gap vs QuickJS-NG

Each bucket's self-sample share is weighted by engine wall time (`20,838.1 ms` Rust vs `11,265.8 ms` NG; equal-weight mean ratio `1.821×` vs NG `1.000×`):

| Bucket | Rust Mean % | NG Mean % | Rust Pooled (ms) | NG Pooled (ms) | Excess (ms) | Share of Net Gap | Equal-Wt Δ (× NG) | Structural Explanation |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| **`other` (Bindings/Cells/Globals + OOL)** | 15.35% | 7.08% | 3,324.5 | 800.5 | **+2,524.0** | **+26.4%** | **+0.220×** | **#1 gap pillar.** `bindings_cells_globals` (`5.48%`: `try_captured_cell_load` 1.44%, `eval_load_local_op` 0.64%, `try_fast_global_op` `12.8 KiB` hitting `#[cold] load_prop_cache_cold` on dictionary-mode `globalThis`) + `vm_ool_arith_cmp_unary` (`2.51%`, down `−1.50pp`) + `handle_segment_miss` (`0.47%`). |
| **`call_return_frame_setup`** | 9.70% | 0.86% | 2,233.9 | 130.4 | **+2,103.4** | **+22.0%** | **+0.184×** | **#2 gap pillar (17.1× slower OOL).** `try_fast_direct_leaf_call` (1.70%), `push_borrowed_leaf_frame` (1.04%), `copy_non_number_reg_slot` (0.83%), `classify_borrowed_received_upvalue` (0.75% nested hop), `call_with_discard` trampoline, and 8-way `drop_value_cold` in `pop_header`. |
| **`named_property_ic`** | 12.52% | 8.51% | 3,005.5 | 959.0 | **+2,046.5** | **+21.4%** | **+0.146×** | **3.1× slower than NG**: OOL `try_fast_set_named` (0.90%), `try_fast_get_method_named` (0.87%), `try_fast_get_named_same_reg` (0.61%), `CacheData::get_slow_into` (0.52%), `9.27M` `property_text_probes`, `RefCell` + `ValueSlots` 4-way enum. |
| **`dispatch_loop_body`** | 38.41% | 47.07% | 7,041.7 | 5,071.9 | **+1,969.8** | **+20.6%** | **+0.184×** | **Dropped `−998 ms` in Stage 7 (`+2,968 -> +1,970 ms`)**, now #4! Remaining tax: **`97× panic_bounds_check`**, **`104×` `-48(%rbp)` (`regs.len`) spills** (incl. 1/op in dispatch header!), **`95×` `-64(%rbp)` (`regs.ptr`) spills**, per-op `code.len` check, `f64`-only numbers (`array_index_from_number`), and centralized `jmpq *`. |
| **`value_clone_drop`** | 6.77% | 0.00% | 1,435.8 | 0.0 | **+1,435.8** | **+15.0%** | **+0.123×** | **Up from `11.2%` -> `15.0%` of net gap**: `Value::clone` (#2, 2.68%), `drop_in_place::<Value>` (#3, 2.12%), and **`#[cold]` `store_slot_drop_cold` (#11, 0.97% self / 1.52% incl)** vs NG's inline 2-insn `JS_DupValue` / 4-insn `JS_FreeValue`. |
| **`builtins_natives`** | 7.08% | 2.94% | 1,723.8 | 370.6 | +1,353.2 | +14.1% | +0.109× | Rust RegExp `FirstMatcher` (`5.48%` incl; `papaparse` 34.1%, `js-yaml` 16.7%, `moment` 9.1%) vs NG `lre_exec_backtrack`. Orthogonal to VM core. |
| **`gc_weak` + `string_ops` + `parser_compile` + `keyed_array`** | 5.43% | 5.68% | 1,007.7 | 521.9 | +485.7 | +5.1% | +0.043× | Small; `keyed_array_access` nearly matches NG (`+85 ms`, `+0.002×`). |
| **`allocation`** | 4.75% | **27.84%** | 1,065.3 | 3,411.5 | **−2,346.2** | **−24.5%** | **−0.189×** | **We beat NG by 3.2×** (`SizeClassAllocator` vs macOS `nanov2_malloc`/`free`). |
| **Total (Net)** | **100.0%** | **100.0%** | **20,838.1** | **11,265.8** | **+9,572.3** | **+100.0%** | **+0.821×** | **Non-allocator execution is `19,773 ms` vs `7,854 ms` = `2.52× NG` (was `2.68×`).** |

---

## 4. Root Causes of All 3 Stage 7 Regressions (`c4a04317` vs `cfd230f9`)

7 alternating pairs (`c4a04317` vs `cfd230f9`) plus side-by-side `.sample` and disassembly diffs in `20261205T023654Z-t077-s8-main-profile`:

| # | Case | Formal | 7-Pair Median (Insns / Cycles / Wall) | Class | Root Cause (Backed by Counters, Profile & Source/Disasm) | Fix in Stage 8 |
|---:|---|---:|---:|---|---|---|
| 1 | `broad/array_index_of` | 1.0419 | **`0.9338×` / `0.9273×` / `1.0470×`** (`−68.92 insns/iter`; wall `[1.0410, 1.0525]`) | **OOL `#[cold]` call / IPC regression** (NOT extra insns!) | Retired instructions **improved `−6.62%`**, yet wall regressed **`+4.70%`** consistently across all 7 pairs. Side-by-side `.sample` diff proves why: S7.1a introduced **two new OOL hops** that jumped from `0 -> 111` samples (`18.4%` of total runtime): **`#[cold] store_slot_drop_cold` (`0 -> +65s`, `10.8%`)** and **`copy_non_number_reg_slot` (`0 -> +46s`, `7.6%`)**. Every iteration of `array.indexOf(3)` copies heap `Value::Array`/`Value::Function` slots and overwrites temp slots, bouncing `copy_non_number_reg_slot -> Value::clone -> #[cold] store_slot_drop_cold -> drop_in_place::<Value>` (3 nested OOL hops + `#[cold]` far-section I-cache/branch penalty!). | **Yes (S8.3)** — remove `#[cold]` from `store_slot_drop_cold`/`clear_slot_drop_cold` (keep `#[inline(never)]`) and drop overwritten heap values directly inside `copy_non_number_reg_slot` without calling `store_slot_drop_cold`. |
| 2 | `broad/global_read` | 1.0356 | **`0.9940×` / `0.9643×` / `1.0072×`** (`−1.99 insns/iter`; wall `[0.9751, 1.0155]`) | **Added OOL hop (`try_binary_miss`) + placement** | Retired instructions improved slightly (`−0.60%`, `−1.99 insns/iter`), because S7.2's `CmpLtJumpFalse` saved `~13` insns/iter on `i < iterations` while `checksum += broadGlobalOne` (where `broadGlobalOne` is a top-level `var` read inside `runGlobalRead` via `received_upvalue` / `BindingCell`) was rewritten from `Binary` to `RegOp::Add`. On `cfd230f9`, `Binary` missed `fast_read_opt_two_hot` and jumped straight to `try_binary_slow` (`38.8%`). On `c4a04317`, `try_add` calls **`#[inline(never)] try_binary_miss` (`0 -> +119s`, `13.0%` of runtime!)**, which re-runs `fast_read_opt_two_hot` and then calls `try_binary_slow` (`34.5%`) — 2 nested OOL calls instead of 1! | **Yes (S8.2)** — eliminate the redundant `try_binary_miss` wrapper hop (`try_add`/`try_sub`/`try_mul` call `try_binary_slow` directly on `!fast_ok` and `try_non_number_binary_fast` directly on non-number), AND add dictionary-mode `GlobalBindingCache` fast path for top-level global ops! |
| 3 | `held-out/d3-array` | 1.036 | `0.9999×` insns (from Stage 7 acceptance `20261204T132554Z-t077-s7-heldout`) | **Pure code-placement IPC** | Zero extra instructions (`0.9999×` insns in 6 layouts × 30 pairs). Never read, listed, run, or profiled. | **Indirectly (S8.1–S8.3)** — real instruction cuts in `dispatch::<false>` and call/slot helpers. |

### 4.1 Can a Dictionary-Mode Global Read Be Made Fast? (Answering the S7.3 Post-Mortem)

Reverted S7.3 failed on `bitops-bitwise-and` (`+9.1%` insns) and `math-partial-sums` (`+6.4%` insns) because it factored `try_fast_global_op` around `GlobalBindingCache`'s existing `Cell` fast path — which **NEVER HITS** on `globalThis`! Inspecting `crates/qjs-runtime/src/bytecode/global_binding_cache.rs:186-390` and `crates/qjs-runtime/src/value/layout/{mod,version,edit}.rs` reveals the exact architectural defect and its clean 100% safe-Rust fix:

1. **Why the current `Cell` fast path is dead code on `globalThis`**: `globalThis` starts with >128 built-in properties (`DICTIONARY_WIDTH = 128`), so `globalThis` is **permanently dictionary-mode** (`layout.dictionary == true`). `GlobalBindingCache::populate_load` calls `version.shared_ordinary_layout_id_in(realm.atoms())?`, which explicitly rejects `layout.dictionary` (`version.rs:68`). Therefore `self.fast_layout_id` stays **`0` forever**! Every top-level global load/write/update/`BinaryGlobal` wastes a dead `fast_layout_id != 0` check, takes `self.state.borrow()` (`RefCell`), and invokes **`#[cold] #[inline(never)] load_prop_cache_cold`** → `NamedPropertyCache::get(global_this)` (a second `RefCell` borrow + `LayoutVersion` check + `ObjectRef` borrow + `Value` clone + `store_slot`). That is why `bitops-bitwise-and` spends **`38.0%`** and `math-partial-sums` spends **`30.0%`** inside the `12,752 B` `try_fast_global_op`!
2. **Why dictionary-mode `globalThis` CAN be just as fast as a shared shape (100% safe Rust)**: In `value/layout/edit.rs:333-350`, **every** structural mutation to a dictionary-mode `NamedStore` (append, reconfigure, delete, integrity/freeze, prototype change) goes through `edit_layout()` → `bump_epoch()`, which monotonically increments `layout.epoch: Cell<u64>` (`1, 2, 3, ...`) and allocates a fresh never-reused `LayoutId` on `u64::MAX` wrap! Shared layouts always have `epoch == 0`. Thus the pair **`(layout_id, epoch)`** (within `store.domain().ptr_eq(realm.atoms())`, `layout_id != 0`) is a **100% sound, ABA-proof O(1) guard for BOTH shared AND dictionary-mode own data properties**!
3. **The right fix (S8.2)**: Add one `fast_layout_epoch: Cell<u64>` field (and `FAST_GLOBAL_WRITABLE_BIT`) to `GlobalBindingCache`, populate `fast_*` for dictionary-mode `globalThis` own data properties too, and route `try_load_into`, `try_load_number`, `with_loaded_value`, `try_store`, and `try_update_number` directly through `(realm_addr, realm_gen, layout_id, layout_epoch, slot)` — **eliminating `self.state.borrow()`, `#[cold] load_prop_cache_cold`, and `NamedPropertyCache` dispatch on every hot global access**, while shrinking `try_fast_global_op` (`12,752 B -> <= 6,400 B`) by deleting the dead duplicate fallback branches!

---

## 5. Instructions per Executed Bytecode Op vs QuickJS-NG & Stage 7 Prediction Scorecard

### 5.1 Whole-Corpus Dev & N→2N Op-Family Comparison (`cfd230f9` -> `c4a04317` vs QuickJS-NG)

- **Development lane (10 cases, `1,094.67M` `executed_ops`)**: Rust retired instructions per executed `RegCode` op dropped **`195.2 -> 184.7` insns/op** (**−5.41%**; `big.js/arith` `86.1 -> 72.7`, `matter-js/simulate` `118.1 -> 100.8`, `lodash/transform` `197.8 -> 189.2`, `diff/compare` `210.0 -> 201.9`, `js-yaml/document` `211.5 -> 204.1`, `meriyah/parse` `220.7 -> 212.0`, `immutable/persistent` `230.1 -> 222.5`, `moment/dates` `286.3 -> 280.1`). Excluding allocator & builtins (`13.4%`), VM+IC+call+bindings+value alone retires **`~160` insns/op** (vs NG's estimated `~53–64` total / `~38–46` non-allocator insns/op).
- **Exact N→2N hardware instruction increments (`op-micro-insns.json`, quiet iMac) paired with exact Rust `perf-counters` ops/iter**:

| `broad-micro` Case | Rust ops/it | `cfd230f9` insns/it | `c4a04317` insns/it | Δ vs `cfd230f9` | `c4a04317` insns/op | NG insns/it | NG insns/op (est) | Rust/NG insns | Rust / NG wall ns/it |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `broad/empty_loop` | 3.0 | 133.1 | **120.1** | **−9.8%** | **40.0** | 138.1 | 23.0 | **0.87×** | **5.8 / 7.3** |
| `broad/local_read` (+2 `+= local`) | 5.0 | 321.2 | **264.2** | **−17.8%** | **52.8** | 246.1 | 17.6 | **1.07×** | **13.2 / 13.4** |
| `broad/branch_arithmetic` | 7.0 | 425.3 | **366.7** | **−13.8%** | **52.4** | 312.7 | 19.0 | **1.17×** | 18.5 / 17.2 |
| `broad/property_read` (+3 `obj.x`) | 9.0 | 886.6 | **681.4** | **−23.1%** | **75.7** | 546.4 | 26.0 | **1.25×** | 46.7 / 31.0 |
| `broad/property_write` (+3 `obj.x=`) | 14.0 | 1,608.2 | **1,383.8** | **−14.0%** | **98.8** | 1,033.7 | 35.6 | **1.34×** | 86.1 / 62.8 |
| `broad/array_read` (+4 `arr[k]`) | 11.0 | 1,237.8 | **1,028.8** | **−16.9%** | **93.5** | 981.6 | 32.7 | **1.05×** | 67.1 / 60.5 |
| `broad/array_write` (+4 `arr[k]=`) | 16.0 | 1,970.8 | **1,771.5** | **−10.1%** | **110.7** | 2,386.8 | 56.8 | **0.74×** | **130.5 / 172.8** |
| `broad/plain_function_call` | 7.0 | 1,339.9 | **1,253.9** | −6.4% | **179.1** | 734.5 | 45.9 | **1.71×** | 83.4 / 43.9 |
| `broad/method_call` | 9.0 | 1,610.2 | **1,521.2** | −5.5% | **169.0** | 789.6 | 46.4 | **1.93×** | 108.1 / 46.7 |
| `broad/captured_read` | 7.0 | 1,429.1 | **1,380.2** | −3.4% | **197.2** | 739.5 | 46.2 | **1.87×** | 106.8 / 45.1 |
| `broad/global_read` (+1 `+= glob`) | 4.0 | 332.2 | **330.2** | −0.6% | **82.6** | 194.1 | 19.4 | **1.70×** | 16.6 / 10.4 |
| `broad/array_index_of` | 7.0 | — | **967.8** | — | **138.3** | 965.8 | 69.0 | **1.00×** | 68.5 / 65.8 |

### 5.2 Which Stage 7 Predicted Savings Materialized and Which Did Not

| Stage 7 Component | Stage 7 Prediction | Measured Outcome (`c4a04317` vs `cfd230f9`) | Verdict |
|---|---|---|---|
| **S7.1a + S7.1b** (contiguous-primitive `Value`, spill-free `store_slot`, dead temp clears, `to_int32` outlining, cached `domain`, `GetPropNamed` load, `property_key_lease`) | `−3.0% to −5.0%` dev (`~6–10B` insns); `dispatch` `<= 17,500 B`, `subq <= 360`; `property_dynamic_read` fixed | **Materialized on insns, partial on `subq` & heap-overwrite IPC**: `dispatch::<false>` shrank `20,960 -> 17,120 B` after S7.1b (`subq 456 -> 440`, not `<= 360` because `regs.len`/`regs.ptr`/`active` stayed spilled!). `-64/-56(%rbp)` `Value` overwrite spills vanished completely (`store_number_slot` is now 4 insns: `cmpb $4; jae; movb $0; movsd`); `property_read` plunged **`−23.1%`** (`157 -> 115` insns/op!), `array_read` `−16.9%`, `property_dynamic_read` `0.742×`. **Side effect**: marking `store_slot_drop_cold` `#[cold]` plus `copy_non_number_reg_slot` caused a heap-overwrite IPC penalty (`array_index_of` `1.042×` wall at `0.934×` insns; `matter-js` `value_clone_drop` `14.4%`). | **Mostly materialized** (heap-overwrite `#[cold]` side effect fixed in S8.3) |
| **S7.2** (7 specialized ops via late pass + inline `===`/`!==`) | `−4.0% to −6.0%` dev (`~10–12B` insns); `local_read <= 240` insns/it; `empty_loop <= 0.90×` insns | **Partially materialized (7 of 12 ops fit budget)**: `empty_loop` hit **`0.902×`** (`133.1 -> 120.1` insns/it, now **0.87× NG** and **faster than NG in wall time: 5.8 vs 7.3 ns!**); `local_read` hit **`264.2`** insns/it (`−17.8%`, `Binary(Add)` `94 -> 72` insns/op, beating NG on wall time `13.2 vs 13.4 ns`!); `vm_ool_arith_cmp_unary` fell **`−1.50pp`**. Combined S7.1+S7.2 retired **`−11.55B` dev insns (`−5.41%`)** and **`−5.3%` dev wall** (`0.947×` formal; `−9.4%` external, `−8.5%` broad+sent) — **lower than the `−9.2% to −14.2%` total Stage 7 projection** primarily because (a) S7.3 was reverted (`−2.5% to −4.0%` unrealized), (b) only 7 of 12 ops qualified `>= 1%` dev frequency, and (c) S7.2 added `97` vs `88` `panic_bounds_check`s, keeping `regs.len` (`-48(%rbp)`, 104 reloads) spilled! | **Materialized for the 7 ops; shortfall = reverted S7.3 + `regs.len` spills** |
| **S7.3** (direct-leaf call/return + `CLEAN_SIMPLE` `'frame` + `try_fast_global_op` slimming) | `−2.5% to −4.0%` dev (`~6–8.5B` insns) | **Did NOT materialize (reverted)** — `global_this` is dictionary-mode so factoring `try_fast_global_op` pushed the hot global path out of line, and editing `dispatch::<false>`'s `'frame`/`'dispatch` header added `pc` copies. `plain_function_call` (`1,062` vs NG `497` insns = `2.14×`), `method_call` (`1.93×`), `captured_read` (`1.87×`), and `global_read` (`1.70×`) remain the biggest gaps. | **Reverted; redesigned cleanly in S8.2 + S8.3** |

### 5.3 Updated Disassembly Breakdown of the 6 Hottest Op Families (`01-_b0__.asm`, `c4a04317`)

Inside `dispatch::<false>` (`20,048 B`, `4,744` insns, `subq $440`): **`97× panic_bounds_check`** (up from 88!), **`19× indirect jmpq *`** (down from 27), **`2× to_int32_number_slow`** (down from 13), **`104×` reloads of `-48(%rbp)` (`regs.len` — including `1000cdf00: movq -48(%rbp), %r13` on EVERY dispatch iteration!)**, **`95×` of `-64(%rbp)` (`regs.ptr`)**, **`84×` of `-56(%rbp)` (`active`)**, and per-op `cmpq -288(%rbp), %r12; jae` (`code.len`) + `movq -128(%rbp), %rcx` (`code.ptr`).

| Hot Op Family | Measured Insns/Op (`c4a04317` vs `cfd230f9` vs NG) | Exact Remaining Tax in `01-_b0__.asm` (`c4a04317`) |
|---|---|---|
| **1. `Add`/`Sub`/`Mul` (specialized)** | **`72.0`** (was `94`, **−23%**) vs NG `54` (4 stack ops) | `14` dispatch (incl. `regs.len` reload + `code.len` check + `code.ptr` reload) + `~18` `active` bit-mask checks + **`6` 3× `regs` bounds checks** (`cmpl %r13d; jbe`) + `6` `shll $4` / `Number` tag checks + `2` `movsd`/`addsd` + `5` spill-free `cmpb $4; movb $0; movsd`! |
| **2. `CmpLtJumpFalse` (specialized)** | **`40.0`** (`empty_loop` avg; was `44.4`) vs NG `~23`/op | `14` dispatch + `~10` `active` checks + **`4` 2× `regs` bounds checks** + `4` `Number` checks + `3` `ucomisd`/branch + `5` backedge interrupt poll. Beats NG per loop iteration (`120.1` vs `138.1` insns, `5.8` vs `7.3` ns)! |
| **3. `GetPropNamed` mono hit** | **`115.1`** (`property_read` Δ; was `157`, **−27%**) vs NG `~82` | `14` dispatch + `~18` `active`/exotic checks + **`4` 2× `regs` bounds checks + `named_get_sites` bounds check** + `domain.ptr_eq` (cached!) + **`~9` `RefCell<NamedStore>::borrow()` + unborrow** + **`~14` `ValueSlots` 4-way enum + slot bounds check** + `Number`-first load + spill-free `store_number_slot` (5-way jump table & 4-hop `realm.atoms()` are GONE!). |
| **4. `GetProp`/`SetProp` dense array** | **`~155`** (`array_read` Δ; was `182`) vs NG `~157`; `array_write` **`0.74× NG`** | `14` dispatch + `~16` `active` + **`6` 3× `regs` bounds checks** + **`~25` `array_index_from_number(f64)`** (`cvttsd2si` + round-trip + `-0.0` check) + **`~9` `RefCell<Vec<Value>>::borrow()`** + dense bounds check + `DenseIndexRead` + spill-free `store_number_slot`. |
| **5. `LoadLocal` / `StoreLocal`** | **`~45–55`** (`Number`), **`~110+`** (heap via `copy_non_number_reg_slot`) vs NG `~13–18` | `14` dispatch + `~10` `active` + **`4` 2× `regs` bounds checks** + `Number` fast check. Heap copies pay **3 nested OOL calls** (`copy_non_number_reg_slot -> Value::clone -> #[cold] store_slot_drop_cold -> drop_in_place::<Value>`)! |
| **6. JS→JS Call + Return** | **`1,062`** round-trip (`plain_function_call` Δ) vs NG **`497`** (`2.14×`) | `Call` exits `'dispatch` → `call_with_discard` trampoline → `try_fast_direct_leaf_call` (`3,104 B`) → `push_clean_direct_leaf` → `'frame` reload (~60 insns). `Return` → `try_fast_return_to_caller` → `clear_written` → `pop_header` (8-way `drop_value_cold` on `prefix[0]` `Function`) → `'frame` reload (~60 insns). |

---

## 6. Re-Pricing Every `unsafe` Option and Every Remaining Safe-Rust Option Against `c4a04317`

With `c4a04317` at `202.16B` dev insns (`+73.70B` excess vs NG, `1.80×` formal dev wall, `1.13×` external, `1.33×` broad+sentinel) and audited `unsafe` Rust authorized under `AGENTS.md` (`8b229264`), every candidate mechanism is re-priced honestly against the current binary:

| Option | Safe / `unsafe` | Re-Priced Dev Insns Saving | Re-Priced Dev Wall / Cycles Saving | Risk Surface & Safe API Boundary | Stage 8 Decision |
|---|---|---|---|---|---|
| **U1: Opaque 8-byte NaN-boxed `Value` + custom `HeapHeader` + `Int32` (`T077 S5`)** | **`unsafe`** (`value/repr/` + `value/heap_rc.rs`) | **`~16–22B`** (**`~8–11%`** dev) | **`~10–14%`** dev (`~15–20%` on `crypto-*`, `matter-js`, `hash-map`) | **High migration surface**: **11,855 `Value::<Variant>` sites across 380 files** (`5,319` in 213 prod files + `6,536` in 190 test files) plus 8 `Rc<*Data>`/`Weak<*Data>` types wired into `gc.rs`, `teardown.rs`, `weak_target.rs`, `object.rs`, `array.rs`, `js_string.rs`, `function/value.rs`. Safe API: opaque non-`Copy` `Value` + `ValueView<'a>` + `HeapRc<T>`/`HeapWeak<T>` behind `value/repr/`, 48-bit provenance-preserving NaN-boxing + portable 16-byte fallback. **Cannot be split into `< 1.0`-measurable sub-steps inside Stage 8** without a forbidden dual representation. | **Defer to dedicated Stage 9 (`T077 S5`)** with full written migration plan in Stage 8 proposal §10! |
| **U2: Verifier-proven unchecked `regs`/`code`/`constants`/`sites` indexing** | **`unsafe`** (`bytecode/verified_code.rs`, ~220 lines) | **`~6.0–8.5B`** (**`~3.0–4.2%`** dev) | **`~3.5–5.0%`** dev (`~3.5–5.5%` ext, `~4.0–6.5%` broad+sent) | **Low, tightly bounded risk surface**: eliminates `97× panic_bounds_check`, `104×` `-48(%rbp)` `regs.len` reloads (incl. 1/op in dispatch header, freeing `%r13` for `regs.ptr`/`code.ptr`!), per-op `code.len` check (trailing terminal sentinel), and shrinks `dispatch::<false>` `~1.8–2.5 KiB`. Safe API: sealed `VerifiedCode` (unconditional release `verify_memory_bounds()`) + lifetime-branded `with_verified_frame` / `VerifiedFrame<'brand>` / `RegIdx<'brand>` — safe callers cannot forge or cross-frame-mix indices; every `unsafe` has `debug_assert!`, `// SAFETY:`, Miri + ASan/UBSan coverage. | **SELECT for Stage 8 (S8.1)** |
| **U3: Borrow-flag-free object/array storage (`UnsafeCell`)** | **`unsafe`** | `~2.1B` (`~1.0%` dev) | `~1.0–1.5%` dev | **High aliasing/re-entrancy risk for low payoff**: `ObjectData.properties` and `ArrayData.elements` are mutably borrowed across ~40 methods + `gc.rs`, and overwriting a `Value` can trigger `drop_orphaned() -> sweep_orphaned_domain() -> gc.rs` while a borrow is live! Also explicitly prohibited by `docs/design/core-rebuild-memory.md:42` (*"Keep RefCell or equivalent checked interior borrows"*). | **REJECT** |
| **U4: Computed-goto / tail-call dispatch (`become`)** | Unstable Rust | `~0B` insns | `~3–6%` IPC | Blocked on stable `rustc 1.95` (`explicit_tail_calls` is nightly-only; inline asm is forbidden). | **BLOCKED on stable Rust** |
| **S1: Dictionary-mode `GlobalBindingCache` (`fast_layout_epoch`) + `try_fast_global_op` slimming + `try_binary_miss` hop removal** | **100% Safe Rust** | **`~1.0–1.5B`** (`~0.5–1.0%` dev; **−25–35%** `bitops-bitwise-and`, **−20–30%** `math-partial-sums`, **−12–20%** `global_read`) | **`~0.5–1.0%`** dev, **`~2.0–3.5%`** ext, **`~1.5–2.5%`** broad+sent | **Very low risk**: uses existing ABA-proof `(layout_id, epoch)` dictionary guard on `NamedStore`; fixes `broad/global_read` Stage 7 regression (`try_binary_miss` 13.0% hop) and slashes #1 external (`bitops-bitwise-and`, `2.91× NG`) and #6 (`math-partial-sums`, `2.02× NG`). | **SELECT for Stage 8 (S8.2)** |
| **S2: OOL Direct-Leaf Call/Return Streamlining (Zero `dispatch` header edits!) + Hot Heap-Slot Drop/Copy Fix** | **100% Safe Rust** | **`~4.5–7.5B`** (**`~2.5–4.0%`** dev) | **`~2.5–4.0%`** dev, **`~2.5–4.5%`** ext, **`~3.0–5.0%`** broad+sent | **Low risk**: strictly OOL helpers (`frame_bank.rs`, `vm_call.rs`, `vm_call_fast.rs`, `inline_data.rs`) with **zero edits to `dispatch::<false>`'s `'dispatch` header** (avoiding S7.3's `pc`-copy regression). Fixes `broad/array_index_of` (`1.042×` from `#[cold] store_slot_drop_cold` + `copy_non_number_reg_slot`), eliminates `call_with_discard` trampoline and `classify_borrowed_received_upvalue` hop, specializes `pop_header` `Value::Function` drop, and slims `try_captured_cell_load`. | **SELECT for Stage 8 (S8.3)** |
| **S3: RegExp `FirstMatcher` optimization** | **100% Safe Rust** | `~4–6B` (`~2–3%` dev) | `~2–3%` dev (`papaparse` 34%, `js-yaml` 17%) | Low risk, completely orthogonal to VM execution core. | **DEFER to dedicated RegExp unit** |

### 6.1 Summary Trajectory

- **Stage 8 (S8.1 `VerifiedCode` unchecked indexing + S8.2 dictionary-mode `GlobalBindingCache` & `try_binary_miss` fix + S8.3 OOL call/return & heap-slot fix)** projects **`−5.9% to −9.0%` dev** (`1.80× -> ~1.64–1.69× NG`), **`−7.8% to −12.9%` ext** (`1.13× -> ~0.98–1.04× NG`, **reaching QuickJS-NG parity on external!**), and **`−8.3% to −13.4%` broad+sentinel** (`1.33× -> ~1.15–1.22× NG`), while reversing both public Stage 7 regressions and keeping `dispatch::<false> <= 19,500 B` (`subq <= 440`).
- **Stage 9 (`T077 S5` — Opaque 8-byte NaN-boxed `Value` + custom `HeapHeader` + `Int32`, written migration plan in Stage 8 proposal §10)** then captures the largest single remaining block (**`~10–14%` dev wall**, `~1.64–1.69× -> ~1.42–1.50× NG`), with orthogonal **RegExp `FirstMatcher`** (`~2–3%` dev) beside it.
