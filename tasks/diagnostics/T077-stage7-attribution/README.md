# T077 Stage 7 Fresh Attribution (`main` `cfd230f9`), Per-Op Instruction Audit, and QuickJS-NG Gap Breakdown

Quiet iMac profiling of `main` (`cfd230f9`, byte-identical to accepted Stage 6 runtime `22979fda`), comparison base `58a7a980` (Stage 5, for all 11 Stage 6 regressions), and reference `quickjs-ng` (`f7830186`), hardware instruction/cycle counts, x86_64 release disassembly, N→2N op-family microbenchmark instruction counts, and deterministic `perf-counters` driving the frozen [Stage 7 implementation brief](../../proposals/T077-exec-core-stage7.md). Raw `.sample` captures, receipts, and `.asm` dumps stay in `outputs/imac-bench/20261204T080922Z-t077-s7-main-profile/out/`; compact aggregated data (`48.0 KiB`) lives beside this report in [summary.json](summary.json).

---

## 1. Provenance & Method

- **Measured `main` revision**: `cfd230f92f1c50e8d19afccf97b7866a38baebe5` (`cfd230f9`, Stage 6 merge), canonical release binary built via `qjs_build_revision` (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Binary identity**: `SHA-256 = 69dc5ea42b5823bca842b6f72aff725fd38b69883a39242328c3f56636feb8f9` (`6,182,644` bytes, byte-identical to accepted Stage 6 runtime `22979fda`), `rustc 1.95.0 (59807616e 2026-04-14)`. Comparison base `58a7a980422b27540bd1f5163e3f0daf7fe388e3`: `SHA-256 = d3ad78a61c85b814c724d8967f9639d39923a3ce6102a02223e7f51e02790fc9` (`6,178,188` bytes). Reference `quickjs-ng` (`f7830186`): `SHA-256 = 919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40` (`1,447,872` bytes).
- **Host**: iMac (`Intel(R) Core(TM) i7-10700 CPU @ 2.90GHz`, x86_64, 32 KiB L1i, macOS 12.6 `21.6.0`).
- **Quiet iMac job ID**: `20261204T080922Z-t077-s7-main-profile` (`--timing`, exit 0 after 374 s, **0 lines in `intruders.log`**). Covers all 10 development cases, all 11 Stage 6 regressions (profiled on both `cfd230f9` and `58a7a980`, plus 5 alternating insns/cycles/wall pairs), the top 5 external cases with the largest remaining ratio vs QuickJS-NG (plus #6 `jetstream3-js-subset/hash-map`), 3 continuity controls (`broad/empty_loop`, `broad/property_read`, `broad/plain_function_call`), `quickjs-ng` profiles + hardware counters on all 10 dev cases and 6 external cases, N→2N hardware instruction counts for both Rust and QuickJS-NG across 11 `broad-micro` op-family cases, symbol tables for all three binaries, and x86_64 disassemblies of 51 candidate, 12 base, and 3 QuickJS-NG symbols (`JS_CallInternal`, `JS_GetPropertyInternal`, `JS_SetPropertyInternal`).
- **Sampling & conservation**: `/usr/bin/sample <pid> 35 1 -mayDie` at 1 ms interval, parsed strictly over `qjs-main` (and `com.apple.main-thread` for `quickjs-ng`) with **100.00% self-sample conservation** verified on every capture (`20,684` Rust dev samples vs `21,400` at `58a7a980`; `10,412` QuickJS-NG dev samples). The Stage 6 bucket classifier was cross-validated against `58a7a980` raw samples (`<= 0.44pp` max drift across all 11 buckets; `0.00pp` on `dispatch_loop_body` and `value_clone_drop`, `0.05pp` on `named_property_ic`), extended with Stage 6's new `push_borrowed_leaf_frame`, `classify_borrowed_received_upvalue`, and `clean_upvalue_meta` in `call_return_frame_setup`, and applied identically to both `cfd230f9` and `58a7a980` for apples-to-apples deltas.
- **Deterministic `perf-counters`**: Local `cargo build --release -p qjs-cli --features perf-counters` at unmodified `cfd230f9` across all 10 dev, 12 external, and 13 `broad-micro` N→2N cases (zero local timing). Held-out benchmarks were never read, listed, run, or profiled.

---

## 2. Bucket Share on `main` (`cfd230f9`) and Shift Since Stage 6 Attribution (`58a7a980`)

### 2.1 Self-Time Bucket Table (% of `qjs-main` Self Samples; rows sum to 100.0%)

| Case | Samples | Dispatch Body | Call/Return/ Frame | Named Prop IC | Keyed/ Array | Value Clone/Drop | String Ops | Builtins/ Natives | Alloc | GC/ Teardown | Parser/ Compile | Other* |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 1,175 | 42.4 | **17.7** | 2.5 | 0.9 | 6.4 | 0.2 | 0.8 | 3.8 | 2.3 | 1.9 | **21.2** |
| `dev/meriyah/parse` | 1,550 | 33.6 | 9.8 | **16.8** | 2.5 | 4.5 | 2.1 | 1.5 | 6.5 | **8.4** | 0.7 | 13.6 |
| `dev/immutable/persistent` | 2,026 | 36.1 | **19.5** | 8.4 | 2.2 | 6.9 | 0.3 | 0.8 | 5.4 | 1.5 | 1.1 | 17.8 |
| `dev/moment/dates` | 5,813 | 27.9 | 11.5 | **20.0** | 0.8 | 5.7 | 1.8 | 8.9 | 5.6 | 0.2 | 0.3 | 17.3 |
| `dev/diff/compare` | 2,654 | 28.3 | 5.7 | **19.8** | 3.9 | 4.9 | 1.4 | 5.3 | 8.1 | 0.3 | 0.1 | **22.2** |
| `dev/papaparse/csv` | 1,796 | 14.8 | 4.8 | 14.6 | 1.8 | 4.4 | 2.5 | **34.0** | 6.5 | 2.2 | 0.0 | 14.5 |
| `dev/js-yaml/document` | 2,055 | 41.2 | 10.5 | 8.9 | 0.3 | 5.6 | 1.2 | **16.8** | 3.2 | 0.2 | 0.3 | 11.8 |
| `dev/big.js/arith` | 959 | **78.1** | 1.0 | 2.5 | 4.8 | 1.0 | 0.3 | 2.0 | 2.3 | 0.2 | 0.0 | 7.7 |
| `dev/matter-js/simulate` | 1,971 | **67.9** | 1.8 | 14.7 | 1.7 | 7.4 | 0.1 | 0.3 | 1.1 | 0.1 | 0.5 | 4.6 |
| `dev/graphlib/paths` | 685 | 34.3 | 8.9 | **15.9** | 4.7 | 5.3 | 1.0 | 1.8 | 6.1 | 1.8 | 0.0 | 20.3 |
| **Dev Mean (`cfd230f9`)** | **20,684** | **40.45%** | **9.12%** | **12.40%** | **2.36%** | **5.21%** | **1.08%** | **7.22%** | **4.87%** | **1.71%** | **0.48%** | **15.09%** |
| **Dev Pooled (`cfd230f9`)** | **20,684** | **36.54%** | **9.58%** | **14.57%** | **1.91%** | **5.47%** | **1.27%** | **8.23%** | **5.14%** | **1.29%** | **0.43%** | **15.57%** |
| Stage 6 Attr Mean (`58a7a980`, same cls) | 21,400 | 39.68% | 9.86% | 12.68% | 2.35% | 5.30% | 1.07% | 6.79% | 4.84% | 1.71% | 0.53% | 15.19% |
| Stage 6 Attr Mean (`58a7a980`, committed) | 21,400 | 39.68% | 10.16% | 12.73% | 2.49% | 5.30% | 0.90% | 7.21% | 4.78% | 1.58% | 0.43% | 14.75% |
| **Δ vs `58a7a980` (same cls, pp)** | **−3.3%** | **+0.78** | **−0.73** | **−0.28** | +0.01 | −0.09 | +0.00 | +0.43 | +0.03 | +0.00 | −0.05 | −0.10 |
| `ss/bitops-bitwise-and` (×20; **3.10× NG**) | 1,068 | 34.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **65.8** |
| `ss/controlflow-recursive` (×40; **2.66× NG**) | 966 | **65.6** | **25.1** | 0.0 | 0.0 | 2.3 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 7.0 |
| `ss/crypto-md5` (×45; **2.46× NG**) | 869 | **69.3** | **14.3** | 2.1 | 2.9 | 1.8 | 0.0 | 1.6 | 0.6 | 0.0 | 0.0 | 7.5 |
| `ss/math-partial-sums` (×35; **2.29× NG**) | 1,059 | **44.4** | 2.7 | 4.7 | 0.0 | 3.3 | 0.0 | 3.8 | 0.0 | 0.0 | 0.0 | **41.1** |
| `ss/crypto-sha1` (×45; **2.20× NG**) | 854 | **72.2** | **12.5** | 1.8 | 0.6 | 1.4 | 0.0 | 0.9 | 0.5 | 0.1 | 0.0 | 9.9 |
| `js3/hash-map` (**2.19× NG**) | 729 | **48.8** | **10.8** | **16.2** | 2.5 | 4.5 | 0.4 | 0.3 | 1.8 | 0.7 | 0.0 | 14.0 |
| `broad/empty_loop` (200M) | 1,169 | **99.9** | 0.0 | 0.1 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/property_read` (16M) | 820 | **100.0** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/plain_function_call` (18M) | 1,405 | **66.6** | **31.5** | 0.0 | 0.0 | 1.4 | 0.0 | 0.0 | 0.1 | 0.0 | 0.0 | 0.4 |

\* **`Other` sub-breakdown on `cfd230f9` vs `58a7a980` (Dev Mean / Pooled, same classifier)**:
- `bindings_cells_globals`: **6.02% / 6.11%** (was `6.07%`, −0.05pp: `try_captured_cell_load` 1.26% mean / 1.45% pool, `eval_load_local_op` 0.66%, `try_fast_global_op` 0.61% / 0.94% pool [`13,296 B`, grew `+3,104 B` in S6.2!], `load_local_slow` 0.59%, `try_fast_clear_local` 0.56%, `try_store_local_slow` 0.56%).
- `vm_ool_arith_cmp_unary`: **4.40% / 4.21%** (was `4.24%`, +0.16pp: `try_compare_jump_false_general` 1.15% mean [`1,584 B`, down from `7,824 B`], `try_binary_slow` 0.59%, `op_binary` 0.42%, `eval_binary_without_env` 0.34%, `try_binary_const_non_number` 0.29%, `Value::eq` 0.26%).
- `run_general_rare_dispatch`: **1.03% / 1.13%** (was `0.96%`, +0.07pp: `handle_segment_miss::<false>` 0.55% self / 12.27% incl).
- `true_misc`: **3.64% / 4.12%** (was `3.92%`, −0.28pp).

### 2.2 What Moved Since Stage 6 Attribution (`58a7a980` -> `cfd230f9`)

- **Stage 6 trimmed OOL calls and IC misses**: total dev samples fell `21,400 -> 20,684` (−3.3%; formal 30-block dev `0.9802×`), pooled dev retired instructions fell `218.20B -> 213.71B` (**−2.06%**), `call_return_frame_setup` fell `−0.73pp` (`try_fast_direct_leaf_call` `2.62% -> 1.97%`, `5,024 -> 3,120 B`), `named_property_ic` fell `−0.28pp` (`AtomDomain::find_js_string` dropped out of the top 25 from #15 `0.78%` -> `0.44%`, `CacheData::get_slow_into` fell `1.11% -> 0.80%` pooled, `op_get_prop_named` fell `0.67% -> 0.40%` pooled).
- **Meanwhile `dispatch_loop_body` rose `+0.78pp` to `40.45%` mean (`36.54%` pooled)**, and **every single remaining non-dispatch symbol is now `<= 2.55%`** (and every non-`Value`, non-RegExp VM helper is `<= 1.97%`).
- **One new code-size hotspot appeared**: `try_fast_global_op` grew **`10,192 -> 13,296 B`** (`+3,104 B`) when S6.2 inlined `GlobalBindingCache`'s `Cell` fast path into all 6 arms; it now accounts for `38.5%` of `bitops-bitwise-and` and `28.1%` of `math-partial-sums`.

### 2.3 Top 25 Symbols Overall (10 Dev Cases, `cfd230f9`)

| Rank | Symbol | Size / `subq` | Self Mean % | Self Pooled % | Samples | Incl Mean % | Bucket |
|---:|---|---:|---:|---:|---:|---:|---|
| 1 | `Vm::dispatch::<false>` | `20,960 B / 456` | **39.72%** | 35.94% | 7,433 | 91.90% | Dispatch Body |
| 2 | `<Value as Clone>::clone` | `256 B` | **2.55%** | 2.67% | 553 | 2.55% | Value Clone/Drop |
| 3 | `drop_in_place::<Value>` | `240 B` | **2.00%** | 2.07% | 429 | 2.00% | Value Clone/Drop |
| 4 | `Vm::try_fast_direct_leaf_call` | `3,120 B / 264` | **1.97%** | 2.09% | 432 | 2.57% | Call/Frame |
| 5 | `allocator::Pool::with::<allocate>` | — | **1.80%** | 1.92% | 397 | 2.06% | Allocation |
| 6 | `FirstMatcher::match_pattern` | `6,144 B` | **1.62%** | 1.89% | 390 | 4.94% | Builtins (RegExp) |
| 7 | `inline_data::try_captured_cell_load` | `3,328 B / 120` | **1.26%** | 1.45% | 299 | 1.81% | Other (Bindings/Cells) |
| 8 | `inline_data::try_compare_jump_false_general` | `1,584 B / 40` | **1.15%** | 0.80% | 166 | 1.36% | Other (OOL Cmp) |
| 9 | `inline_props::try_fast_get_method_named` | `2,304 B / 72` | **1.13%** | 1.35% | 280 | 1.67% | Named Prop IC |
| 10 | `regexp::matcher::atom_end` | — | **1.04%** | 1.14% | 235 | 1.13% | Builtins (RegExp) |
| 11 | `Vm::push_borrowed_leaf_frame` | `2,528 B / 280` | **1.03%** | 1.01% | 209 | 1.19% | Call/Frame |
| 12 | `FirstMatcher::match_group_once_to` | — | **1.02%** | 1.18% | 244 | 2.64% | Builtins (RegExp) |
| 13 | `inline_props::try_fast_get_named_same_reg` | `912 B / 48` | **0.95%** | 0.86% | 177 | 1.27% | Named Prop IC |
| 14 | `inline_props::try_fast_set_named` | `4,672 B / 184` | **0.75%** | 0.83% | 172 | 1.24% | Named Prop IC |
| 15 | `Vm::dispatch::<true>` | `22,224 B / 488` | **0.74%** | 0.60% | 124 | 12.54% | Dispatch Body |
| 16 | `allocator::Pool::with::<release>` | — | **0.66%** | 0.67% | 138 | 0.80% | Allocation |
| 17 | `Vm::eval_load_local_op` | `1,600 B` | **0.66%** | 0.44% | 92 | 0.69% | Other (Bindings/Cells) |
| 18 | `inline_data::try_fast_global_op` | **`13,296 B`** | **0.61%** | 0.94% | 194 | 0.71% | Other (Bindings/Cells) |
| 19 | `inline_data::try_binary_slow` | `5,856 B` | **0.59%** | 0.58% | 121 | 0.64% | Other (OOL Arith) |
| 20 | `Vm::load_local_slow` | `4,800 B` | **0.59%** | 0.52% | 107 | 0.60% | Other (Bindings/Cells) |
| 21 | `inline_data::try_fast_clear_local` | `240 B` | **0.56%** | 0.49% | 102 | 0.88% | Other (Bindings/Cells) |
| 22 | `inline_data::try_store_local_slow` | `608 B` | **0.56%** | 0.41% | 85 | 0.56% | Other (Bindings/Cells) |
| 23 | `bytecode::eval_shared_stack_direct_leaf` | `5,584 B` | **0.56%** | 0.37% | 77 | 21.78% | Call/Frame |
| 24 | `Vm::handle_segment_miss::<false>` | `4,704 B / 168` | **0.55%** | 0.56% | 115 | 12.27% | Other (Rare/Miss) |
| 25 | `_platform_memmove$VARIANT$Haswell` | — | **0.54%** | 0.53% | 110 | 0.54% | Allocation |

---

## 3. Attributing the Remaining 1.90× Gap to QuickJS-NG

### 3.1 Hardware Counter Summary (`cfd230f9` vs QuickJS-NG `f7830186`, Same Quiet Job)

- **Development (10 cases)**: Rust retires **1.6793× geomean** more instructions than QuickJS-NG (`213.71B` vs `128.42B` pooled = `1.6641×`, excess **`+85.29B` instructions**), with quiet single-run wall geomean **1.9073×** (formal 30-block **1.8999×**; pooled wall `22,150.7 ms` vs `11,320.0 ms` = `1.9568×`, net excess **`+10,830.7 ms`**). Thus **80.2% of the log-ratio wall gap (`ln 1.6793 / ln 1.9073`) is retired instructions** and **19.8% (`1.136×`) is lower IPC**.
- **Per-case dev insns / wall ratios vs NG**: `immutable/persistent` `1.86× / 2.32×`, `meriyah/parse` `1.92× / 2.21×`, `js-yaml/document` `2.12× / 2.18×`, `moment/dates` `1.72× / 2.17×`, `lodash/transform` `1.84× / 2.10×`, `papaparse/csv` `1.84× / 2.01×`, `matter-js/simulate` `1.53× / 1.82×`, `graphlib/paths` `1.45× / 1.65×`, `diff/compare` `1.45× / 1.62×`, `big.js/arith` `1.26× / 1.29×`.
- **Top 5 external cases vs NG (+ #6 `hash-map`)**:
  - `bitops-bitwise-and`: `3.11×` insns / `3.21×` wall (formal `3.10×`) — NG `99.7%` `JS_CallInternal`, Rust `38.5%` `try_fast_global_op` (`13.3 KiB`!) + `34.2%` `dispatch::<true>` + `10.1%` `try_compare_numbers_slow` + `7.1%` `fast_number_binary_numbers`.
  - `controlflow-recursive`: `2.75×` insns / `2.62×` wall (formal `2.66×`) — NG `97.2%` `JS_CallInternal`, Rust `65.6%` `dispatch::<false>` + `25.1%` call/return (`16.3%` `try_fast_direct_leaf_call`, `4.8%` `stage_non_identity_direct_leaf_args`) + `6.6%` `try_captured_cell_load`.
  - `crypto-md5`: `2.45×` insns / `2.33×` wall (formal `2.46×`) — NG `90.1%` `JS_CallInternal`, Rust `69.3%` `dispatch::<false>` + `14.3%` call/return + `f64` bitwise conversions (`13× to_int32_number_slow`).
  - `math-partial-sums`: `2.24×` insns / `2.24×` wall (formal `2.29×`) — NG `70.4%` `JS_CallInternal`, Rust `44.4%` `dispatch::<true>` + `28.1%` `try_fast_global_op` + `4.7%` `try_fast_get_method_named`.
  - `crypto-sha1`: `2.22×` insns / `2.19×` wall (formal `2.20×`) — NG `89.6%` `JS_CallInternal`, Rust `72.2%` `dispatch::<false>` + `12.5%` call/return + `6.0%` `try_captured_cell_load`.
  - `hash-map` (#6): `2.14×` insns / `2.14×` wall (formal `2.19×`) — NG `72.4%` `JS_CallInternal`, Rust `48.8%` `dispatch::<false>` + `16.2%` named IC + `14.0%` other (`3.3%` `eval_non_number_compare_values`) + `10.8%` call/return.

### 3.2 Bucket-by-Bucket Attribution of the Development Gap vs QuickJS-NG

Each bucket's self-sample share is weighted by engine wall time (`22,150.7 ms` Rust vs `11,320.0 ms` NG; equal-weight mean ratio `1.935×` vs NG `1.000×`):

| Bucket | Rust Mean % | NG Mean % | Rust Pooled (ms) | NG Pooled (ms) | Excess (ms) | Share of Net Gap | Equal-Wt Δ (× NG) | Structural Explanation |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| **`dispatch_loop_body`** | 40.45% | 48.39% | 8,185.7 | 5,217.6 | **+2,968.1** | **+27.4%** | **+0.269×** | **#1 gap pillar.** `dispatch::<false>` (`20.96 KiB`, `subq $456`) spills `code`/`regs`/`active`, has 27 indirect jumps (`Binary`/`CompareJumpFalse`/`Value` sub-switches), `88× panic_bounds_check`, 158 stack spills for `Value` overwrites, and `f64`-only numbers. |
| **`other` (Bindings/OOL Cmp/Miss)** | 15.09% | 5.78% | 3,580.8 | 728.7 | **+2,695.5** | **+24.9%** | **+0.238×** | **4.9× slower than NG**: `bindings_cells_globals` (`6.02%`, `13.3 KiB` `try_fast_global_op`, `try_captured_cell_load`) + `vm_ool_arith_cmp_unary` (`4.40%` non-number `===`/`!==` & captured arith) + `handle_segment_miss` (`1.03%`). |
| **`named_property_ic`** | 12.40% | 6.67% | 3,203.7 | 711.7 | **+2,491.9** | **+23.0%** | **+0.175×** | **4.5× slower than NG**: OOL `try_fast_get_method_named` / `try_fast_get_named_same_reg` / `try_fast_set_named` / `get_slow_into`, `9.27M` remaining `property_text_probes`, `RefCell` + `ValueSlots` 4-way enum + 4-hop `realm.atoms()` chase. |
| **`call_return_frame_setup`** | 9.12% | 0.87% | 1,942.7 | 124.9 | **+1,974.3** | **+18.2%** | **+0.181×** | **15.6× slower OOL**: Every JS→JS call/return exits `'dispatch`, hops through `call_with_discard`/`call_resolved_with_discard` -> `try_fast_direct_leaf_call` or 3-deep `try_fast_call_local`, clones/drops `prefix[0]` via 8-way `Value`, and re-runs `'frame` reload. |
| **`builtins_natives`** | 7.22% | 2.99% | 1,805.9 | 369.1 | +1,436.9 | +13.3% | +0.116× | Rust RegExp `FirstMatcher` (`4.94%` incl; `papaparse` 34%, `js-yaml` 17%) vs NG `lre_exec_backtrack`. Orthogonal to VM core. |
| **`value_clone_drop`** | 5.21% | 0.00% | 1,213.9 | 0.0 | **+1,213.9** | **+11.2%** | **+0.104×** | Pure `Rc` refcount clone/drop tax (`Value::clone` #2, `drop_in_place::<Value>` #3) vs NG's inline 2-insn `JS_DupValue` / 4-insn `JS_FreeValue` on a uniform `JSRefCountHeader`. |
| **`gc_weak` + `string_ops` + `parser_compile` + `keyed_array`** | 5.63% | 7.27% | 1,088.2 | 690.2 | +398.0 | +3.7% | +0.037× | Small; `keyed_array_access` beats NG (`−30 ms`, `−0.008×`). |
| **`allocation`** | 4.87% | **28.03%** | 1,129.9 | 3,477.8 | **−2,347.9** | **−21.7%** | **−0.185×** | **We beat NG by 3.1×** (`SizeClassAllocator` vs macOS `nanov2_malloc`/`free`). |
| **Total (Net)** | **100.0%** | **100.0%** | **22,150.7** | **11,320.0** | **+10,830.7** | **+100.0%** | **+0.935×** | **Non-allocator execution is `21,021 ms` vs `7,842 ms` = `2.68× NG`.** |

---

## 4. Root Causes of All 11 Stage 6 Regressions (`cfd230f9` vs `58a7a980`)

5 alternating pairs (`cfd230f9` vs `58a7a980`) plus side-by-side `.sample` and disassembly diffs in `20261204T080922Z-t077-s7-main-profile`:

| # | Case | Formal | 5-Pair Median (Insns / Cycles / Wall) | Class | Root Cause (Backed by Counters, Profile & Disasm Diff) | Removed by Stage 7? |
|---:|---|---:|---:|---|---|---|
| 1 | `broad/property_dynamic_read` | 1.129 | **`1.0225×` / `1.0765×` / `1.1244×`** (`+144.5M` insns; `+12.0 insns/read`) | **Real insn regression** | The Stage 6 acceptance note suspected memo cost on fresh keys, but this workload uses constant keys `"a"`,`"b"`,`"c"`. Adding 9 new call sites to `#[inline] JsString::property_key_lease` in S6.1a caused LLVM to **de-inline** it out of `ObjectRef::own_data_property_read_string` into a 272 B OOL call (`0 -> +46s` in `property_key_lease`, `90 -> 66s` in `own_data_property_read_string`), plus `try_fast_get_prop` grew `1,120 -> 1,344 B` (`+19s`). | **Yes (S7.1)** — mark `property_key_lease` fast path `#[inline(always)]` with a `#[cold] #[inline(never)]` miss helper. |
| 2 | `broad/many_locals_call` | 1.039 | **`0.9773×` / `1.0476×` / `1.0334×`** (`−331.7M` insns) | **Call-splitting IPC regression** | Stage 6 actually retired **−2.27% fewer** instructions, but S6.3 split `try_fast_call_local` (`5,008 -> 816 B`, `191 -> 51s`) into two extra nested `#[inline(never)]` calls — `push_borrowed_leaf_frame` (`0 -> +97s`) and `classify_borrowed_received_upvalue` (`0 -> +46s`) — adding two OOL call/return hops plus `dispatch::<false>` placement (`+75s`). | **Yes (S7.3)** — inline `classify_borrowed_received_upvalue` and unify the `CallLocal` push path. |
| 3 | `external/kraken-1.1/audio-beat-detection` | 1.030 | **`1.0211×` / `1.1288×` / `1.0723×`** (`+521.5M`, spread `1.0155..1.0294×`) | **Wall-coupled workload** | `calcBeat()` feeds real wall clock `(new Date()).getTime()` into `bd.process(timestamp, fft.spectrum)` after `fft.forward(signal)`. The `dispatch::<false>` placement slowdown on FFT (`+46s` in `dispatch::<false>`) increases elapsed ms per frame, causing `bd.process` to take more time-gated beat branches (hence both run-to-run insn variance and `+2.1%` insns). | **Indirectly (S7.1–S7.2)** — speeding `dispatch::<false>` numeric/array loops lowers elapsed ms per FFT frame. |
| 4 | `broad/array_write` | 1.105 | **`1.0021×` / `0.9423×` / `1.1018×`** (`+33.1M`; wall spread `1.003..1.112×`) | **Code-placement IPC** | Near-zero instruction delta (`+0.21%` = `+0.26 insns/op`), yet bimodal `+10.2%` wall (`1.003..1.112×`) with `+224s` inside `dispatch::<false>` (`917 -> 1141s`) and `+40s` in `try_fast_set_index` after `dispatch::<false>` shifted `−128 B` (`21,088 -> 20,960 B`). | **Yes (S7.1–S7.2)** — shrinking `dispatch::<false>` and eliminating `store_slot` spills + `Add`/`Sub` 2nd jump table cuts both insns and placement sensitivity. |
| 5 | `external/kraken-1.1/imaging-desaturate` | 1.056 | **`0.9956×` / `1.0701×` / `1.0476×`** (`−166.8M` insns) | **Code-placement IPC** | Retired instructions **improved** by −0.44% (`−166.8M`), while `dispatch::<false>` slowed `+111s` (`1515 -> 1626s`) from L1i/branch-alignment shift. | **Indirectly (S7.1–S7.2)** — real numeric/loop instruction cuts in `dispatch::<false>`. |
| 6 | `external/sunspider-1.0/bitops-nsieve-bits` | 1.037 | **`0.9968×` / `1.4252×` / `1.0238×`** (`−2.0M` insns) | **Code-placement IPC** | Retired instructions **improved** by −0.32%; `dispatch::<false>` (`93.3%` self) lost ~2.4% IPC on placement. | **Indirectly (S7.1–S7.2)** — real numeric/branch instruction cuts in `dispatch::<false>`. |
| 7 | `external/kraken-1.1/audio-fft` | 1.036 | **`0.9994×` / `1.0111×` / `1.0337×`** (`−12.7M` insns) | **Code-placement IPC** | Retired instructions **improved** by −0.06% and `try_fast_set_prop` dropped `65 -> 51s`, while `dispatch::<false>` (`90.1%` self) slowed `+69s` on placement. | **Indirectly (S7.1–S7.2)** — dedicated `Add`/`Sub`/`Mul` + spill-free `store_number_slot`. |
| 8 | `development/big.js/arith` | 1.029 | **`1.0034×` / `1.0406×` / `1.0212×`** (`+55.9M` = `+0.30 insns/op`) | **Code-placement + tiny spill** | Tiny `+0.34%` instruction increase (`+0.30 insns/op` across `189M` ops) plus `+21s` inside `dispatch::<false>` (`78.1%` self) from register-allocation/layout shift after Stage 6 edits in `vm.rs`. | **Yes (S7.1–S7.2)** — S7.1 removes `dispatch` spills and S7.2 specializes `Add`/`Sub`/`Mul`/`CmpLt`. |
| 9 | `external/sunspider-1.0/access-fannkuch` | 1.024 | **`1.0022×` / `0.8574×` / `1.0159×`** (`+1.6M` = `+0.17 insns/op`) | **Code-placement IPC** | Tiny `+0.22%` instruction delta with `+59s` in `dispatch::<false>` (`85.5%` self) and `+12s` in `try_fast_get_index`. | **Yes (S7.1–S7.2)**. |
| 10 | `external/kraken-1.1/audio-dft` | 1.022 | **`1.0022×` / `1.0338×` / `1.0178×`** (`+42.8M` = `+0.24 insns/op`) | **Code-placement IPC** | Tiny `+0.22%` instruction delta with `+63s` inside `dispatch::<false>` (`84.8%` self). | **Yes (S7.1–S7.2)**. |
| 11 | `broad/property_write` | 1.022 | **`0.9854×` / `1.0940×` / `1.0123×`** (`−143.9M` insns) | **Code-placement IPC** | Retired instructions **improved** by −1.46% and `try_fast_set_named` dropped `406 -> 385s`, offset by `+29s` in `dispatch::<false>` placement. | **Yes (S7.1–S7.2)**. |

**Summary of Stage 6 regressions**: **6 of 11** retire *fewer* instructions than `58a7a980` (`-0.06%` to `-2.27%`), **3** are tiny `+0.21..+0.34%` `dispatch::<false>` spill/placement drifts, **1** (`audio-beat-detection`) is wall-clock feedback from `(new Date()).getTime()`, and only **1** (`broad/property_dynamic_read`, `+2.25%` insns from `property_key_lease` de-inlining) plus **1** call-splitting IPC loss (`broad/many_locals_call`) are direct code regressions. Both are explicitly fixed in Stage 7.

---

## 5. Instructions per Executed Bytecode Op vs QuickJS-NG

### 5.1 Whole-Corpus Dev Estimate & N→2N Op-Family Microbenchmarks

- **Development lane (10 cases, `cfd230f9` vs QuickJS-NG `f7830186`)**:
  - **Rust (exact)**: `213.71B` retired instructions / `1,094.67M` `executed_ops` (`perf-counters`) = **`195.2` retired instructions per executed `RegCode` op** (range: `86.1` on `big.js/arith`, `118.1` on `matter-js/simulate`, `197.8` on `lodash/transform`, `220.7` on `meriyah/parse`, `230.1` on `immutable/persistent`, `286.3` on `moment/dates`, `542.6` on RegExp-heavy `papaparse/csv`). Excluding allocator & builtins (`13.4%`), VM+IC+call+bindings+value alone retires **`~169` insns/op** (`~71` insns/op inside `dispatch::<false>` alone!).
  - **QuickJS-NG (reasoned estimate from `quickjs-opcode.h` stack expansion verified on the 11 `broad-micro` loops below)**: NG retires `128.42B` instructions on the same 10 dev cases. Because NG is a stack VM (`get_loc` + `get_loc` + `add` + `put_loc` = 4 ops vs our 1 fused `Binary`; `1.8×–2.2×` op expansion across `broad-micro` below), NG executes an estimated **`~2.0B–2.4B` bytecode ops** on dev, giving **`~53.5–64.2` retired instructions per NG op** (`~38–46` insns/op excluding NG's `28.0%` `nanov2_malloc`).
  - **Core finding**: Our 3-address `RegCode` executes **~2× fewer bytecode ops** than QuickJS-NG, yet retires **1.68× more total instructions** because **each `RegCode` op retires ~3.0–3.6× as many x86_64 instructions as an NG bytecode op**.

- **Exact N→2N hardware instruction increments (`op-micro-insns.json`, quiet iMac) paired with exact Rust `perf-counters` ops/iter and `quickjs-opcode.h` NG ops/iter**:

| `broad-micro` Case | Rust ops/it | NG ops/it (est) | Rust insns/it | Rust insns/op | NG insns/it | NG insns/op (est) | Rust/NG insns | Rust / NG wall ns/it |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `broad/empty_loop` | 3.0 | 6.0 | 133.1 | **44.4** | 138.1 | 23.0 | **0.96×** | 6.62 / 7.54 |
| `broad/local_read` (+2 `+= local`) | 5.0 | 14.0 | 321.2 | **64.2** | 246.1 | 17.6 | **1.30×** | 15.86 / 13.45 |
| `broad/branch_arithmetic` | 7.0 | 16.5 | 425.3 | **60.8** | 312.7 | 19.0 | **1.36×** | 23.28 / 17.41 |
| `broad/property_read` (+3 `obj.x`) | 9.0 | 21.0 | 886.6 | **98.5** | 546.4 | 26.0 | **1.62×** | 56.90 / 31.32 |
| `broad/property_write` (+3 `obj.x=`) | 14.0 | 29.0 | 1,608.2 | **114.9** | 1,033.7 | 35.6 | **1.56×** | 109.06 / 62.59 |
| `broad/array_read` (+4 `arr[k]`) | 11.0 | 30.0 | 1,237.8 | **112.5** | 981.7 | 32.7 | **1.26×** | 76.75 / 61.04 |
| `broad/array_write` (+4 `arr[k]=`) | 16.0 | 42.0 | 1,970.8 | **123.2** | 2,386.9 | 56.8 | **0.83×** | 162.48 / 173.94 |
| `broad/plain_function_call` | 7.0 | 16.0 | 1,339.9 | **191.4** | 734.5 | 45.9 | **1.82×** | 87.76 / 44.42 |
| `broad/method_call` | 9.0 | 17.0 | 1,610.2 | **178.9** | 789.6 | 46.4 | **2.04×** | 110.84 / 47.69 |
| `broad/captured_read` | 7.0 | 16.0 | 1,429.1 | **204.2** | 739.5 | 46.2 | **1.93×** | 94.23 / 44.76 |
| `broad/global_read` (+1 `+= glob`) | 4.0 | 10.0 | 332.2 | **83.1** | 194.1 | 19.4 | **1.71×** | 16.80 / 10.49 |

### 5.2 Disassembly Breakdown of the 6 Hottest Op Families (`01-_b0__.asm`, `dispatch::<false>`)

First, **every single op** pays a **14-instruction shared dispatch loop tax** (`01-_b0__.asm` lines 129–142): spilled `code.len` reload + bounds check (`cmpq -272(%rbp), %r12; jae`), `pc * 3` (`leaq (%r12,%r12,2)` for 12-byte `RegInst`), spilled `code.ptr` reload (`movq -168(%rbp), %rcx`), `code.ptr + pc*12`, `cmpq $113; ja`, and a single centralized `jmpq *%rax` (vs NG's 280 computed-goto `jmpq *` sites with register-resident `pc`!). Inside `dispatch::<false>` (`20,960 B`, `4,983` insns, `subq $456`): **`88× panic_bounds_check`**, **`27× indirect jmpq *`**, **`158` stack spills to `-64(%rbp)/-56(%rbp)`** (`Value` overwrite temp), **`84` reloads of `active` (`-80(%rbp)`)**, **`83` of `regs.ptr` (`-48(%rbp)`)**, **`78` of `regs.len` (`-72(%rbp)`)**, and **`13× to_int32_number_slow`**.

| Hot Op Family | Measured Insns/Op (Rust vs NG) | Exact Breakdown from `01-_b0__.asm` (`dispatch::<false>`) |
|---|---|---|
| **1. `Binary` numeric** (`17.6%` dev ops; `193M`) | **~94 insns** (`local_read` Δ `188.1 / 2`) vs NG **54 insns** (4 stack ops = `13.5`/op) | `14` dispatch + `~18` `BOTH_LOCAL`/`assign_dst`/`active.fast_local_flags` (reloaded from `-80(%rbp)`) + `6` `regs[lhs]`/`regs[rhs]` bounds checks & `shll $4` + `4` `Number` tag checks + **`10` 2nd indirect jump table** (`eval_number_binary_code_into`) + `1` `addsd` + **`~16` `clear_a`/`clear_b` checks & bounds checks** (`finish_num_bin_hot`) + **`~25` `regs[dst]` bounds check + `store_number_slot` (`Undefined` temp misses `cmpb $0` -> 16 B spill to `-64/-56(%rbp)` + dual-range primitive check `leal -3; cmpl $3; jb`)**! |
| **2. `CompareJumpFalse`** (`~15%` dev ops) | **~58 insns** (`empty_loop` `133.1 / 3` avg) vs NG **~23 insns/op** | `14` dispatch + `~14` `active.fast_local_flags` + `6` 2× `regs` bounds checks & `shll $4` + `4` `Number` tag checks + **`10` 2nd indirect jump table (`0x1000d0758`)** + `3` `ucomisd`/branch + `7` `target < pc` backedge interrupt poll (`interrupt_state.get()`). Non-number `===`/`!==` exits to OOL `try_compare_jump_false_general` (`1.15%` dev). |
| **3. `GetPropNamed` mono hit** (`13.3%` dev ops; `146M`) | **~157 insns** (`property_read` Δ `(753.5 − 3×94)/3`) vs NG **~82 insns** | `14` dispatch + `~24` `regs_src_dst_mut` + `active` + `site.is_length` + `ObjectRef` tag/exotic/symbol checks + 2× `regs` bounds checks + **`7` 4-pointer chase (`-240(%rbp) -> Realm -> RealmInner -> RealmState -> AtomDomain`) + `domain.ptr_eq`** + **`9` `RefCell<NamedStore>::borrow()` + unborrow** (`movabsq` `isize::MAX` check!) + **`14` `ValueSlots` 4-way niche enum dispatch (`Empty/One/Two/Heap`) + bounds check** + **`26` 5-way `Value` tag indirect jump table (`0x1000cdc0b`) + `store_number_slot` miss on `Undefined` temp (16 B spill to `-64/-56(%rbp)`)** + `clear_reg` check! |
| **4. `GetProp`/`SetProp` dense array** (`9.9%` dev ops; `108M`) | **~110–130 insns** inline; `~182` via OOL `try_fast_get_index` (`array_read`) vs NG **~157** (`array_read`) | `14` dispatch + `~16` `active` + 2–3× `regs` bounds checks + **`25` `array_index_from_number(f64)`** (`cvttsd2si`, `ucomisd`, `movabsq`, `cmovbe`, `cmovnp`, round-trip `cvtsi2sd`, `-0.0` check) + **`9` `RefCell<ArrayData>::borrow()` + unborrow** + `~18` dense bounds check + `DenseIndexRead` enum copy (including overlapping unaligned 4-byte stack copy at lines 2925–2929!) + `clear_primitive_slot` + `store_number_slot` spill! |
| **5. `LoadLocal` / `StoreLocal`** (`12.6%` dev ops; `138M`) | **~55–75 insns** (authoritative), **~180+** (captured) vs NG **~13–18 insns** (`get_loc0`/`put_loc0`) | `14` dispatch + `~12` `active.fast_local_flags` + `6` 2× `regs` bounds checks + **`~25` `copy_reg_slot_fast` 5-way tag switch + `store_slot` 16 B stack spill (`-64/-56(%rbp)`) + dual-range primitive check** (plus OOL `clone_heap_value_cold`/`drop_value_cold` -> 8-way switch for any heap value!). Captured locals call OOL `try_captured_cell_load` (`1.26%`, `3,328 B`). |
| **6. JS→JS Call + Return** (`28.8M` direct-leaf calls) | **~1,033 insns** round-trip (`plain_function_call` Δ `1,207 − 174`) vs NG **~497 insns** (`2.08×`) | `Call`/`CallResolved` exits `'dispatch` -> stores `pc` -> calls OOL `call_with_discard`/`call_resolved_with_discard` -> calls OOL `try_fast_direct_leaf_call` (`3,120 B`) -> `push_clean_direct_leaf` -> loops `'frame` (**~60 insns** full segment reload!). `Return` exits `'dispatch` -> `try_fast_return_to_caller` -> `clear_written` -> `pop_header` (drops `prefix[0]` `Function` via 8-way `drop_value_cold`!) -> `load_active_from_top` -> loops `'frame` (**~60 insns** full reload again!). |

---

## 6. Is Incremental Tuning Running Out? Structural vs Incremental Judgement

**Short answer: Yes, incremental Tier-B tuning IS running out — but 100% safe Rust still has one large structural stage left (`Stage 7: −9% to −14%` projected dev), after which closing the remaining gap to QuickJS-NG WILL require audited `unsafe` (`T077 S5`).**

### 6.1 Evidence That Incremental Tier-B Tuning Is Exhausted

- Stage 6's 4 sub-steps slashed `property_text_probes` by `−40.2%`, `ic_object_misses` by `−59.1%`, shrank `try_compare_jump_false_general` 5×, `try_fast_get_method_named` 3×, and `try_fast_direct_leaf_call` 1.6× — yet netted only **−1.98% dev wall** (`1.937× -> 1.900× NG`) and **−2.06% dev insns** (`218.20B -> 213.71B`).
- Every remaining non-dispatch VM helper in the Top 25 is now **`<= 1.97%`** self time. Continuing to shave Tier-B helpers yields `~1–2%` per stage while risking code-placement regressions inside the `20,960 B` (`544 B` headroom) `dispatch::<false>`.

### 6.2 Full Structural Decomposition of the `+85.29B` Excess Instruction Gap

The `+85.29B` instruction gap (`213.71B` vs NG `128.42B`) is NOT spread thinly across obscure corners — it is concentrated in **five structural mechanisms** summing to `~73–94B` instructions (~100% of the gap):

| Structural Mechanism | Safe Rust or `unsafe`? | Est. Dev Cost (`213.71B` total) | Addressed in Stage 7? |
|---|---|---|---|
| **S-A: `Value` 16 B enum + 8-way `Rc` clone/drop + non-contiguous primitive tags** | **Split**: contiguous primitive tags (`0..=3`) + spill-free `store_slot` + removing dead primitive temp clears is **safe Rust (`~6–10B` insns)**; inline uniform refcount header (`JS_DupValue`/`JS_FreeValue`) requires **audited `unsafe` (`T077 S5`, `~12–16B` insns)** | **`~15–20B` insns** (`5.47%` direct `value_clone_drop` + `~3–5%` inline in `dispatch`) | **Safe half in S7.1** (`~6–10B`); uniform refcount header deferred to lead decision (`unsafe` S5) |
| **S-B: Multiplexed `Binary`/`CompareJumpFalse` (27 indirect jumps), `dispatch::<false>` spills, & `88× panic_bounds_check`** | **Split**: dedicated hot `RegOp`s (`Add`/`Sub`/`Mul`/`CmpLt`/`CmpStrictEq`/`CmpStrictNotEq`) + un-spilling `code`/`regs`/`active` is **safe Rust (`~10–12B` insns)**; verifier-proven unchecked `regs`/`code` indexing (`~4.4B`) & computed-goto (`~3–6%` IPC) require **`unsafe` / `become`** | **`~22–28B` insns** inside `dispatch::<false>` (`36.5%` pooled) | **Safe half in S7.1 + S7.2** (`~10–12B`); unchecked indexing deferred to lead decision |
| **S-C: Call/return `'frame` full reload + OOL trampoline hops + `try_fast_global_op` bloat (`13.3 KiB`)** | **100% safe Rust** | **`~14–18B` insns** (`call_return` `9.58%` + `bindings_cells_globals` `6.11%`) | **Yes — S7.3** (`~6–9B` insns) |
| **S-D: `RefCell` borrows + `ValueSlots` 4-way enum + 4-hop `realm.atoms()` + `f64` array index (`25 insns`)** | **Split**: caching `AtomDomain` per `'frame` & removing `GetPropNamed` 5-way tag jump table is **safe Rust (`~2–3B`)**; removing `RefCell` borrow counters (`~2.3B`) needs `UnsafeCell`, and `Int32` belongs in `T077 S5` opaque `Value` (avoids porting 2,563 `Value::Number` sites twice) | **`~14–18B` insns** (`named_property_ic` `14.57%` + dense array) | **Safe wins in S7.1**; `Int32` & `RefCell` deferred to `T077 S5` |
| **S-E: RegExp `FirstMatcher` (`4.94%` incl) & non-number OOL `===`/`!==`** | **100% safe Rust** (inline non-number `===`/`!==` in S7.2; RegExp orthogonal) | **`~8–10B` insns** | **Non-number `===`/`!==` in S7.2**; RegExp orthogonal |

### 6.3 Honest Boundary for the Lead (`Stage 7 Safe Rust` vs `Stage 8 Audited unsafe`)

- **Stage 7 (100% safe Rust, zero `unsafe`)** captures **`~22–31B` retired instructions (`−9% to −14%` dev projected)** across three structural sub-steps — taking development from **`1.90× -> ~1.63–1.72× NG`** (and external from `1.24× -> ~1.05–1.13× NG`) while fixing the Stage 6 regressions and shrinking `dispatch::<false>`'s hot path.
- **Beyond Stage 7**, the remaining **`~1.45–1.52×` instruction gap (`~55–65B` excess insns)** is dominated by **three costs that safe stable Rust cannot remove**:
  1. **Uniform refcounted `Value` + `Int32` (`T077 S5`, audited `unsafe`)**: `~15–20B` insns (`~8–11%` dev, eliminating `Value::clone`/`drop_in_place::<Value>` 8-way switches + `array_index_from_number`'s 25 insns + `f64` bitwise conversions).
  2. **Verifier-proven unchecked `regs`/`code` indexing (`unsafe get_unchecked`)**: `~4.4B` insns (`~2.1%` dev) + `~1.5 KiB` dispatch text (`88× panic_bounds_check`).
  3. **Borrow-flag-free single-threaded object/array storage (`~2.3B` insns) + computed-goto dispatch (`~3–6%` IPC)**, plus orthogonal safe-Rust **RegExp `FirstMatcher`** (`~4.9%` incl dev).

Stage 7 therefore delivers the last large zero-`unsafe` structural jump; after Stage 7 lands, opening **T077 S5 (audited `unsafe` opaque `Value` + `Int32`)** will be the clear architectural step toward QuickJS-NG parity.
