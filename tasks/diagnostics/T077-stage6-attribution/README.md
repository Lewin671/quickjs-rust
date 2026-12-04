# T077 Stage 6 Fresh Attribution (`main` `58a7a980`), Dynamic Opcode Mix, and QuickJS-NG Gap Breakdown

Quiet iMac profiling of `main` (`58a7a980`), comparison base `2aa0bd35` (for Stage 5 regressions), and reference `quickjs-ng` (`f7830186`), hardware instruction/cycle counts, x86_64 release disassembly, and deterministic `perf-counters` opcode mix driving the frozen [Stage 6 implementation brief](../../proposals/T077-exec-core-stage6.md). Raw `.sample` captures, receipts, and `.asm` dumps stay in `outputs/imac-bench/20261204T011828Z-t077-s6-main-profile-r2/out/`; parsed machine-readable data lives beside this report in [summary.json](summary.json).

---

## 1. Provenance & Method

- **Measured `main` revision**: `58a7a980422b27540bd1f5163e3f0daf7fe388e3` (`58a7a980`, Stage 5 merge of accepted runtime `e2a7aab4`), canonical release binary built via `qjs_build_revision` (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Binary identity**: `SHA-256 = d3ad78a61c85b814c724d8967f9639d39923a3ce6102a02223e7f51e02790fc9` (`6,178,188` bytes, byte-identical to accepted Stage 5 runtime `e2a7aab4`), `rustc 1.95.0 (59807616e 2026-04-14)`. Comparison base `2aa0bd3566a42c7b9e0d01aab9e9ab95576b71e9`: `SHA-256 = 78b13d1efac2f057337a7fa05cbd2f1e018ebfb022a4dc48d1f5baf8b8454f3d` (`6,089,020` bytes). Reference `quickjs-ng` (`f7830186`): `SHA-256 = 919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40` (`1,447,872` bytes).
- **Host**: iMac (`Intel(R) Core(TM) i7-10700 CPU @ 2.90GHz`, x86_64, 32 KiB L1i, macOS 12.6 `21.6.0`).
- **Quiet iMac job ID**: `20261204T011828Z-t077-s6-main-profile-r2` (`--timing`, exit 0 after 180 s, **0 lines in `intruders.log`**; initial attempt `20261204T011508Z-t077-s6-main-profile` exited 1 during symbol-table dump on a `None`-sized `quickjs-ng` symbol before any sampling). Covers all 10 development cases, all 3 Stage 5 regressions (profiled on both `58a7a980` and `2aa0bd35` plus 5 alternating insns/cycles/wall pairs), the 5 external cases with the largest remaining ratio vs QuickJS-NG (plus #6 `jetstream3-js-subset/hash-map`), 3 continuity controls (`broad/empty_loop`, `broad/property_read`, `broad/plain_function_call`), `quickjs-ng` profiles + hardware counters on all 10 development cases and the 6 external cases, symbol tables for all three binaries, and 45 key VM/IC/call/value disassemblies.
- **Sampling & conservation**: `/usr/bin/sample <pid> 35 1 -mayDie` at 1 ms interval, parsed strictly over `qjs-main` (and `com.apple.main-thread` for single-threaded `quickjs-ng`) with **100.00% self-sample conservation** verified on all 41 captures (`21,400` total Rust dev samples vs `21,700` at `2aa0bd35` and `10,693` QuickJS-NG dev samples). The Stage 5 bucket classifier was cross-validated on `2aa0bd35` raw samples (`<= 0.34pp` max drift across all 11 buckets; `0.00pp` on `dispatch_loop_body`, `vm_ool_arith_cmp_unary`, and `run_general_rare_dispatch`), extended with Stage 5's new `eval_shared_stack_direct_leaf` symbol in `call_return_frame_setup`, and applied identically to both `58a7a980` and `2aa0bd35` for apples-to-apples deltas.
- **Deterministic `perf-counters`**: Local `cargo build --release -p qjs-cli --features perf-counters` at unmodified `58a7a980` across all 86 public cases (zero local timing). Held-out benchmarks were never read, listed, run, or profiled.

---

## 2. Bucket Share on `main` (`58a7a980`) and Shift Since Stage 5 Attribution (`2aa0bd35`)

### 2.1 Self-Time Bucket Table (% of `qjs-main` Self Samples; rows sum to 100.0%)

| Case | Samples | Dispatch Body | Call/Return/ Frame | Named Prop IC | Keyed/ Array | Value Clone/Drop | String Ops | Builtins/ Natives | Alloc | GC/ Teardown | Parser/ Compile | Other* |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 1,201 | 41.3 | **19.1** | 2.7 | 1.6 | 5.7 | 0.2 | 0.9 | 3.5 | 1.9 | 1.8 | **21.2** |
| `dev/meriyah/parse` | 1,591 | 33.4 | 10.9 | **16.8** | 2.1 | 4.3 | 0.9 | 3.0 | 6.9 | **7.7** | 0.7 | 13.4 |
| `dev/immutable/persistent` | 2,117 | 36.0 | **20.1** | 9.5 | 3.0 | 6.8 | 0.7 | 0.9 | 5.1 | 1.2 | 0.9 | 15.9 |
| `dev/moment/dates` | 6,089 | 27.3 | 13.0 | **20.8** | 1.1 | 5.7 | 1.2 | 10.2 | 5.3 | 0.2 | 0.2 | 15.0 |
| `dev/diff/compare` | 2,726 | 27.7 | 6.6 | **18.9** | 5.4 | 5.0 | 1.4 | 5.0 | 8.0 | 0.6 | 0.0 | **21.5** |
| `dev/papaparse/csv` | 1,904 | 15.7 | 7.3 | 14.2 | 1.6 | 4.4 | 2.8 | **30.1** | 7.0 | 1.8 | 0.0 | 15.1 |
| `dev/js-yaml/document` | 2,148 | 38.9 | 10.5 | 9.3 | 0.4 | 5.1 | 1.1 | **18.4** | 3.8 | 0.2 | 0.3 | 11.9 |
| `dev/big.js/arith` | 942 | **79.2** | 0.6 | 2.8 | 4.1 | **1.1** | 0.3 | 1.5 | 1.7 | 0.1 | 0.0 | 8.6 |
| `dev/matter-js/simulate` | 1,980 | **65.8** | 2.2 | 14.9 | 1.9 | 7.9 | 0.1 | 0.5 | 0.6 | 0.1 | 0.4 | 5.6 |
| `dev/graphlib/paths` | 702 | 31.3 | 11.4 | **17.4** | 3.7 | 7.1 | 0.3 | 1.7 | 6.0 | 1.9 | 0.0 | 19.2 |
| **Dev Mean (`58a7a980`)** | **21,400** | **39.7%** | **10.2%** | **12.7%** | **2.5%** | **5.3%** | **0.9%** | **7.2%** | **4.8%** | **1.6%** | **0.4%** | **14.8%** |
| **Dev Pooled (`58a7a980`)** | **21,400** | **35.6%** | **10.8%** | **14.9%** | **2.2%** | **5.5%** | **1.1%** | **8.6%** | **5.1%** | **1.2%** | **0.4%** | **14.8%** |
| Stage 5 Attr Mean (`2aa0bd35`, same cls) | 21,700 | 39.8% | 10.7% | 12.6% | 2.5% | 5.0% | 1.0% | 7.3% | 5.0% | 1.5% | 0.5% | 14.1% |
| Stage 5 Attr Mean (`2aa0bd35`, committed) | 21,700 | 39.8% | 11.0% | 12.4% | 2.8% | 5.1% | 1.0% | 6.9% | 5.0% | 1.5% | 0.5% | 14.0% |
| **Δ vs `2aa0bd35` (same cls, pp)** | **−1.4%** | **−0.1** | **−0.6** | +0.1 | −0.0 | +0.3 | −0.1 | −0.1 | −0.2 | +0.1 | −0.0 | +0.6 |
| `broad/array_allocation` (12M) | 1,082 | 31.8 | 0.0 | 5.3 | **22.1** | 3.6 | 0.0 | 1.9 | **17.0** | 0.0 | 0.0 | **18.3** |
| `broad/top_level_function_call` (12M) | 3,032 | 31.4 | **20.3** | 0.0 | 0.0 | 1.3 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **47.0** |
| `broad/string_slice` (12M) | 1,216 | 22.4 | 0.0 | **27.2** | 0.0 | 7.5 | 4.5 | **16.4** | **20.3** | 0.0 | 0.0 | 1.6 |
| `ss/bitops-bitwise-and` (×20; **3.60× NG**) | 1,206 | 31.3 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **68.7** |
| `ss/controlflow-recursive` (×40; **2.72× NG**) | 977 | **67.7** | **22.5** | 0.0 | 0.0 | 2.7 | 0.0 | 0.0 | 0.1 | 0.0 | 0.0 | 7.1 |
| `ss/crypto-md5` (×45; **2.54× NG**) | 914 | **68.2** | **13.9** | 2.5 | 2.6 | 1.9 | 0.2 | 1.0 | 0.7 | 0.0 | 0.0 | 9.1 |
| `ss/math-partial-sums` (×35; **2.40× NG**) | 1,065 | **45.4** | 1.7 | 4.3 | 0.0 | 1.9 | 0.0 | 3.1 | 0.0 | 0.0 | 0.0 | **43.7** |
| `ss/crypto-sha1` (×45; **2.30× NG**) | 879 | **71.4** | **13.1** | 2.2 | 1.3 | 1.6 | 0.1 | 1.1 | 0.3 | 0.0 | 0.0 | 8.9 |
| `js3/hash-map` (**2.25× NG**) | 756 | **51.7** | **12.3** | **15.1** | 2.0 | 4.9 | 0.7 | 0.3 | 1.5 | 0.8 | 0.0 | 10.8 |
| `broad/empty_loop` (200M) | 1,218 | **99.9** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.1 | 0.0 | 0.0 | 0.0 |
| `broad/property_read` (16M) | 803 | **100.0** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/plain_function_call` (18M) | 1,544 | **68.3** | **29.7** | 0.0 | 0.0 | 1.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.8 |

\* **`Other` sub-breakdown on `58a7a980` vs `2aa0bd35` (Dev Mean / Pooled, same classifier)**:
- `bindings_cells_globals`: **6.27% / 6.37%** (was `6.08%`: `try_captured_cell_load` 1.16% mean / 1.35% pool, `eval_load_local_op` 0.69%, `load_local_slow` 0.69%, `try_store_local_slow` 0.56%, `try_fast_global_op` 0.56% / 0.79% pool, `try_fast_clear_local` 0.50%).
- `vm_ool_arith_cmp_unary`: **4.44% / 4.19%** (was `4.19%`: `try_compare_jump_false_general` 1.23% mean #8 overall — bloated `1,520 B -> 7,824 B` in Stage 5! — plus `try_binary_slow`, `try_compare_const_jump_false_general`, `eval_non_number_compare_values`).
- `run_general_rare_dispatch`: **0.75% / 0.79%** (was `0.88%`).
- `true_misc`: **3.29% / 3.43%** (was `2.95%`).

### 2.2 What Moved Since Stage 5 Attribution (`2aa0bd35` -> `58a7a980`)

- **Stage 5 eliminated nested-VM callback creation across the entire dev lane**: `nested_vm_constructions` fell from `1,503,299 -> 10` (1 per script; `1,503,289` `shared_stack_callback_entries`), `prepare_full_frame_into_storage` vanished from the top 25 (was #11 at 0.98% mean / 1.87% incl), `call_return_frame_setup` dropped `−0.6pp` relative share on top of the `−3.42%` formal dev wall reduction (`0.9658×` vs `2aa0bd35`), and `lodash/transform` dropped `−8.5%` wall.
- **Stage 5 shrank `dispatch::<false>` and `try_fast_call_local`, but bloated `try_compare_jump_false_general` and `try_fast_get_method_named`**: `Vm::dispatch::<false>` dropped `21,456 B -> 21,088 B` (`subq $456`, **416 B headroom**), `try_fast_call_local` shrank `8,224 B -> 5,008 B`, and `try_captured_cell_load` shrank `5,088 B -> 3,072 B` (splitting `2,480 B` into `try_captured_cell_load_cold`). However, inlining `GlobalBindingCache::try_load_number` (which inlined `NamedPropertyCache::data_value` 4×) exploded `try_compare_jump_false_general` from **`1,520 B -> 7,824 B`** (#8 symbol overall), and expanding `fast_get_named_method_into` in 3 branches grew `try_fast_get_method_named` to **`7,056 B`** (#11 symbol overall).

### 2.3 Top 25 Symbols Overall (10 Dev Cases, `58a7a980`)

| Rank | Symbol | Size / `subq` | Self Mean % | Self Pooled % | Samples | Incl Mean % | Bucket |
|---:|---|---:|---:|---:|---:|---:|---|
| 1 | `Vm::dispatch::<false>` | `21,088 B / 456` | **39.03%** | 35.06% | 7,502 | 92.07% | Dispatch Body |
| 2 | `<Value as Clone>::clone` | `256 B` | **2.74%** | 2.79% | 597 | 2.74% | Value Clone/Drop |
| 3 | `Vm::try_fast_direct_leaf_call` | `5,024 B / 264` | **2.62%** | 2.79% | 597 | 2.80% | Call/Frame |
| 4 | `drop_in_place::<Value>` | `240 B` | **1.96%** | 2.04% | 437 | 1.96% | Value Clone/Drop |
| 5 | `Vm::try_fast_call_local` | `5,008 B / 296` | **1.83%** | 2.06% | 440 | 2.15% | Call/Frame |
| 6 | `allocator::Pool::with::<allocate>` | — | **1.70%** | 1.92% | 410 | 2.02% | Allocation |
| 7 | `FirstMatcher::match_pattern` | — | **1.52%** | 1.78% | 380 | 4.60% | Builtins (RegExp) |
| 8 | `inline_data::try_compare_jump_false_general` | **`7,824 B / 136`** | **1.23%** | 0.96% | 205 | 1.32% | Other (OOL Cmp) |
| 9 | `inline_data::try_captured_cell_load` | `3,072 B / 120` | **1.16%** | 1.35% | 289 | 1.91% | Other (Bindings/Cells) |
| 10 | `regexp::matcher::atom_end` | — | **1.00%** | 1.13% | 242 | 1.05% | Builtins (RegExp) |
| 11 | `inline_props::try_fast_get_method_named` | **`7,056 B / 72`** | **0.94%** | 1.18% | 252 | 1.32% | Named Prop IC |
| 12 | `FirstMatcher::match_group_once_to` | — | **0.91%** | 1.11% | 238 | 2.50% | Builtins (RegExp) |
| 13 | `inline_props::try_fast_get_named_same_reg` | — | **0.81%** | 0.70% | 150 | 1.06% | Named Prop IC |
| 14 | `inline_props::try_fast_set_named` | `4,640 B / 168` | **0.81%** | 0.86% | 183 | 1.21% | Named Prop IC |
| 15 | `AtomDomain::find_js_string` | — | **0.78%** | 0.79% | 169 | 1.04% | Named Prop IC |
| 16 | `Vm::eval_load_local_op` | — | **0.69%** | 0.50% | 106 | 0.75% | Other (Bindings/Cells) |
| 17 | `Vm::load_local_slow` | — | **0.69%** | 0.60% | 129 | 0.69% | Other (Bindings/Cells) |
| 18 | `allocator::Pool::with::<release>` | — | **0.65%** | 0.69% | 148 | 0.84% | Allocation |
| 19 | `Vm::dispatch::<true>` | `22,416 B / 488` | **0.65%** | 0.52% | 112 | 12.10% | Dispatch Body |
| 20 | `CacheData::get_slow_into` | `5,408 B / 168` | **0.63%** | 1.11% | 237 | 1.30% | Named Prop IC |
| 21 | `Vm::op_get_prop_named` | `5,072 B / 360` | **0.62%** | 0.67% | 143 | **2.34%** | Named Prop IC |
| 22 | `_platform_memcmp$VARIANT$Base` | — | **0.61%** | 0.58% | 125 | 0.61% | Other (Misc) |
| 23 | `bytecode::eval_shared_stack_direct_leaf` | — | **0.60%** | 0.41% | 87 | 21.68% | Call/Frame (Callbacks) |
| 24 | `inline_data::try_store_local_slow` | — | **0.56%** | 0.41% | 88 | 0.56% | Other (Bindings/Cells) |
| 25 | `inline_data::try_fast_global_op` | — | **0.56%** | 0.79% | 168 | 0.66% | Other (Bindings/Cells) |

Key call-graph findings on `58a7a980`:
1. **`AtomDomain::find_js_string` (`169` self samples; `15.49M` `property_text_probes`)**: `62.7%` called from `ObjectRef::own_property_js` -> `NamedStore::get_js_string` (`value/layout/slots.rs:159`), `22.5%` from `ArrayRef::property_js` -> `NamedStore::get_js_string`, `6.5%` from `ArrayRef::set_js_property`, `3.6%` from `Function::own_property_js` — **all bypassing `JsString::property_key_lease(domain)`**!
2. **`Vm::op_get_prop_named` (`2.34%` incl; `100%` from `handle_segment_miss`) + `Vm::load_local_slow` (`28.7%` from `op_get_prop_named`, `17.8%` `op_binary`, `17.1%` `op_load_local`, `8.5%` `op_get_method_named`) + `Vm::eval_load_local_op` (`35.8%` `op_binary`, `27.4%` `op_set_prop`, `10.4%` `op_set_prop_named`)**: Whenever a named or computed property op uses a **captured closure local** (e.g. module-scope helper objects in `matter-js`, `moment`, `papaparse`, `immutable`), `try_fast_get_named_op` / `try_fast_get_method_named` / `try_fast_set_named` / `try_fast_get_prop` / `try_fast_set_prop` fail `fast_read_slot_hot` and bail out of `dispatch::<false>` through `handle_segment_miss`!
3. **`CacheData::get_slow_into` (`237` self samples; `87.8%` from `dispatch::<false>`)**: Heavily concentrated in `moment/dates` (`153` samples, **`3.60M` `ic_object_misses` = `15.0%` miss rate**, `1.37M` `ic_object_probes`) and `diff/compare` (`54` samples, `120K` misses), caused by 1,024-entry direct-mapped `MegaTable` conflict thrashing, `self.state.borrow()` on every megamorphic hit, and `Entries::poly` rejecting `SharedOwnPoly` whenever any of the 4 shapes is `Missing` or `InheritedConstant`.
4. **`<Value as Clone>::clone` (`2.74%`) + `drop_in_place::<Value>` (`1.96%`)**: `41.0%` of `Value::clone` (via tail-call from `clone_heap_value_cold`) and `29.1%` of `drop_in_place::<Value>` originate in `dispatch::<false>`; other top callers are `try_captured_cell_load` + `try_captured_cell_load_cold` + `BindingCell::read` (`17.4%` of clone) and `NamedStore::descriptor` + `read_data_slot` (`7.9%` of clone).

---

## 3. Dynamic Opcode Mix & Execution Counters (`perf-counters` at `58a7a980`)

### 3.1 Executed-Op Histogram & IC / Call Mix per Case (% of `executed_ops`)

| Case | Ops (M) | `LoadLocal` | `StoreLocal` | `AssignLocal` | Stack (`Dup`/`Clr`) | `LoadConst` | Numeric (`Bin`/`Un`/`Upd`) | Named Prop | Computed Prop | Call/ New | Branch/ Return* | Global/ This | General | Shared CBs | Native Calls | Obj IC Hits (M) | Obj IC Miss % | Text Probes (M) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 75.41 | 12.2 | 2.9 | 0.2 | 11.2 | 2.8 | 19.2 | 3.8 | 4.3 | 6.2 | 33.3 | 0.1 | 3.7 | 562,520 | 328,235 | 1.49 | 0.0% | 0.20 |
| `dev/meriyah/parse` | 63.88 | 8.9 | 8.6 | 0.2 | 11.6 | 4.6 | 10.2 | 13.9 | 3.7 | 4.3 | 22.0 | 1.0 | 11.1 | 133,971 | 563,966 | 5.93 | 0.0% | 1.04 |
| `dev/immutable/persistent` | 86.30 | 15.4 | 3.3 | 1.4 | 10.9 | 2.4 | 12.9 | 10.8 | 4.9 | 6.8 | 26.1 | 2.5 | 2.5 | 362,254 | 952,623 | 5.86 | 0.0% | 0.16 |
| `dev/moment/dates` | 153.09 | 7.0 | 3.0 | 2.4 | 12.4 | 2.7 | 12.8 | 18.1 | 1.9 | 8.7 | 25.0 | 4.1 | 1.9 | 86,400 | 6,182,564 | 20.34 | **15.0%** | 1.75 |
| `dev/diff/compare` | 140.05 | 11.1 | 6.1 | 1.5 | 10.2 | 2.3 | 15.5 | 12.0 | 3.5 | 2.5 | 18.8 | 1.0 | 15.5 | 70,753 | 1,744,215 | 11.67 | 1.0% | **7.73** |
| `dev/papaparse/csv` | 39.83 | 11.4 | 2.2 | 2.6 | 14.8 | 3.5 | 11.0 | 11.0 | 3.8 | 7.9 | 27.4 | 0.5 | 3.9 | 91,443 | 2,913,616 | 1.70 | 0.1% | **3.25** |
| `dev/js-yaml/document` | 92.11 | 7.7 | 4.0 | 3.2 | 14.7 | 3.2 | 13.3 | 15.6 | 1.1 | 6.7 | 30.1 | 0.4 | 0.2 | 171 | 2,818,619 | 9.49 | 0.0% | 0.65 |
| `dev/big.js/arith` | 189.08 | 3.8 | 3.3 | 2.1 | 6.7 | 0.6 | 19.9 | 0.4 | **36.3** | 0.1 | 19.8 | 0.0 | 7.0 | 0 | 136,503 | 0.12 | 0.5% | 0.16 |
| `dev/matter-js/simulate` | 229.35 | 1.1 | 0.6 | 2.4 | 7.8 | 0.7 | **28.0** | **32.0** | 6.6 | 0.4 | 20.1 | 0.3 | 0.1 | 120,297 | 343,736 | **64.04** | 0.0% | 0.12 |
| `dev/graphlib/paths` | 25.57 | 7.8 | 11.6 | 2.4 | 3.8 | 4.0 | 4.4 | 18.8 | 16.0 | 4.2 | 13.8 | 0.4 | 12.6 | 75,480 | 161,605 | 4.38 | 0.0% | 0.44 |
| **Dev Pooled (`58a7a980`)** | **1,094.67** | **7.1%** | **3.5%** | **1.9%** | **10.0%** | **2.0%** | **17.6%** | **14.9%** | **9.9%** | **3.8%** | **23.0%** | **1.1%** | **5.0%** | **1,503,289** | **16,145,682** | **125.03** | **2.9%** | **15.49** |
| `ss/bitops-bitwise-and` | 7.80 | 7.7 | 0.0 | 0.0 | 7.7 | 0.0 | 23.1 | 0.0 | 0.0 | 0.0 | 15.4 | **15.4** | **23.1** | 0 | 1 | 0.00 | — | 0.00 |
| `ss/controlflow-recursive` | 1.65 | **23.4** | 0.0 | 0.0 | 8.0 | 0.0 | 18.9 | 0.0 | 0.0 | **14.9** | **31.4** | 0.0 | 0.0 | 0 | 1 | 0.00 | — | 0.00 |
| `ss/crypto-md5` | 1.68 | 15.1 | 0.0 | 0.0 | 0.0 | 0.0 | **58.2** | 1.9 | 3.8 | 7.6 | 8.6 | 0.0 | 0.9 | 0 | 15,859 | 0.00 | — | 0.00 |
| `ss/math-partial-sums` | 3.17 | 4.0 | 0.0 | 0.0 | 0.0 | 0.0 | **30.0** | 4.0 | 0.0 | 4.0 | 2.0 | **25.0** | **24.0** | 0 | 63,489 | 0.13 | 0.0% | 0.00 |
| `ss/crypto-sha1` | 1.84 | 10.2 | 0.0 | 0.0 | 2.6 | 0.0 | **51.2** | 1.1 | 5.4 | 6.6 | 13.0 | 0.0 | 0.6 | 0 | 10,108 | 0.00 | — | 0.00 |
| `js3/hash-map` | 53.46 | 12.7 | 0.0 | 0.0 | 11.3 | 0.0 | 10.4 | **19.7** | 2.8 | 5.9 | 26.2 | 0.0 | 3.5 | 179,984 | 23 | 8.15 | 0.0% | 0.00 |
| `broad/array_allocation` (50K) | 0.50 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 20.0 | 0.0 | 10.0 | 0.0 | 20.0 | 0.0 | 10.0 | 0 | 3 | 0.00 | — | 0.00 |
| `broad/top_level_function_call` (50K) | 0.70 | 14.3 | 7.1 | 0.0 | 7.1 | 0.0 | 28.6 | 0.0 | 0.0 | 7.1 | 21.4 | **14.3** | 0.0 | 0 | 3 | 0.00 | — | 0.00 |
| `broad/string_slice` (50K) | 0.45 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 22.2 | **22.2** | 0.0 | 11.1 | 22.2 | 0.0 | 0.0 | 0 | 50,003 | 0.05 | 0.0% | 0.00 |

\* `Branch/Return` includes `CompareJumpFalse` and `CompareConstJumpFalse`. Additional pooled dev counters: `named_property_reads` = `146.12M`, `named_property_writes` = `17.10M`, `ic_function_hits` = `4.59M`, `ic_string_wrapper_hits` = `3.99M` (`71K` misses), `ic_array_hits` = `0.97M`, `property_id_probes` = `26.07M`, `property_symbol_probes` = `2.48M`, `property_transition_hits` = `919.8K` (`24.7K` misses), `ordinary_call_attempts` = `29.30M` (`28.79M` direct leaf, `0.51M` generic), `cold_frame_pool_requests` = `1,101,625` (`meriyah` 399K, `moment` 243K, `immutable` 238K), `binding_boundary_events` = `6,794,788` (`1` scope change).

---

## 4. Attributing the Remaining 1.94× Gap to QuickJS-NG

### 4.1 Hardware Counter Summary (Rust `58a7a980` vs QuickJS-NG `f7830186`, Same Quiet Job)

- **Development (10 cases)**: Rust retires **1.711× geomean** more instructions than QuickJS-NG (`218.20B` vs `128.46B` pooled = `1.699×`), with single-run wall geomean **1.925×** (formal 30-block **1.937×**; pooled wall `22,698 ms` vs `11,385 ms` = `1.994×`). Thus **~76% of the log-ratio wall gap (`ln 1.71 / ln 1.94`) is retired instruction count** and **~24% (`1.13×`) is lower IPC** (larger code footprint, pointer chasing, and OOL branch traffic).
- **Per-case dev insns / wall ratios vs NG**: `immutable/persistent` `1.90× / 2.39×`, `moment/dates` `1.76× / 2.27×`, `js-yaml/document` `2.17× / 2.25×`, `meriyah/parse` `1.94× / 2.21×`, `lodash/transform` `1.87× / 2.06×`, `papaparse/csv` `1.95× / 2.07×`, `matter-js/simulate` `1.54× / 1.78×`, `graphlib/paths` `1.47× / 1.67×`, `diff/compare` `1.48× / 1.64×`, `big.js/arith` `1.26× / 1.25×`.
- **Top 5 external cases vs NG (insns / wall ratios)**: `bitops-bitwise-and` `3.36× / 3.54×` (NG `100.0%` inside `JS_CallInternal`, Rust `68.7%` OOL global/compare!), `controlflow-recursive` `2.82× / 2.68×` (NG `97.2%` `JS_CallInternal`, Rust `22.5%` OOL call + `6.3%` cell load), `crypto-md5` `2.54× / 2.36×` (NG `89.2%` `JS_CallInternal`, Rust `13.9%` OOL call + `4.3%` cell load + f64 bitwise), `math-partial-sums` `2.36× / 2.41×` (NG `67.9%` `JS_CallInternal` + `22.6%` `libsystem_m`, Rust `31.9%` `try_fast_global_op` + `eval_store_entry`), `crypto-sha1` `2.32× / 2.22×` (NG `89.1%` `JS_CallInternal`, Rust `13.1%` OOL call + `4.9%` cell load); plus #6 `hash-map` `2.20× / 2.23×` (NG `67.0%` `JS_CallInternal` / `0%` OOL call / `6.3%` prop, Rust `12.3%` OOL call + `15.1%` named IC + `10.8%` other).

### 4.2 Bucket-by-Bucket Attribution of the Development Gap vs QuickJS-NG

Each bucket's self-sample share is multiplied by each engine's wall time (`22,698 ms` Rust vs `11,385 ms` NG; equal-weight mean ratio `1.958×` vs NG = `1.000×`):

| Bucket | Rust Mean % | NG Mean % | Rust Pooled (ms) | NG Pooled (ms) | Excess (ms) | Share of Net Gap | Equal-Wt Δ (× NG) | Structural Explanation |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| **`other` (Bindings/Cells/OOL Cmp)** | 14.8% | 3.3% | 3,345.0 | 420.5 | **+2,924.6** | **+25.9%** | **+0.258×** | **8.0× slower than NG**: `bindings_cells_globals` (`6.3%` — captured cells/globals) + `vm_ool_arith_cmp_unary` (`4.4%` — `7.8 KiB` `try_compare_jump_false_general`). NG derefs `JSVarRef*` inline. |
| **`dispatch_loop_body`** | 39.7% | 48.3% | 8,151.3 | 5,232.6 | **+2,918.6** | **+25.8%** | **+0.257×** | NG's `JS_CallInternal` uses computed-goto, packed bytecodes, inline JS calls/returns, and `Int32`; our `dispatch::<false>` is `21.1 KiB` with 12-byte `RegInst` + `f64`. |
| **`named_property_ic`** | 12.7% | 9.4% | 3,371.9 | 993.6 | **+2,378.3** | **+21.0%** | **+0.159×** | **3.4× slower than NG**: `15.49M` unmemoized `find_js_string` probes, `3.60M` `moment` IC misses (`1,024`-entry `MegaTable` thrash), `7.1 KiB` `try_fast_get_method_named`, `op_get_prop_named` (`2.34%` incl) on captured locals. |
| **`call_return_frame_setup`** | 10.2% | 1.0% | 2,421.4 | 149.8 | **+2,271.6** | **+20.1%** | **+0.204×** | **16× slower OOL**: NG handles JS→JS calls inside `JS_CallInternal`; our `try_fast_direct_leaf_call` (`5.0 KiB`, `2.62%`) + `try_fast_call_local` (`5.0 KiB`, `1.83%`) re-read `DirectLeafTemplate` 3×, run `drop_value_cold` checks on fresh `Undefined` slots, and reload 136 B `ActiveFrameCache`. |
| **`builtins_natives`** | 7.2% | 4.0% | 1,923.6 | 492.8 | +1,430.9 | +12.6% | +0.111× | Mostly Rust RegExp `FirstMatcher` (`4.6%` incl) vs NG's `lre_exec_backtrack` (`2.1%`). Orthogonal to VM core. |
| **`value_clone_drop`** | 5.3% | 0.9% | 1,246.3 | 129.3 | +1,117.0 | +9.9% | +0.097× | **9.6× slower**: `Rc` refcount clone/drop through `clone_heap_value_cold` / `drop_value_cold` vs NG's inline `JS_DupValue` / `JS_FreeValue` (non-atomic C `ref_count++`). |
| **`gc_weak` + `parser_compile` + `string_ops` + `keyed_array`** | 5.4% | 7.2% | 1,098.7 | 647.5 | +451.2 | +4.0% | +0.034× | Modest; `keyed_array_access` is already at parity with NG (`−0.005×`). |
| **`allocation`** | 4.8% | **26.0%** | 1,140.3 | 3,319.0 | **−2,178.7** | **−19.3%** | **−0.164×** | **We beat NG by 2.9×!** NG spends `26.0%` in macOS `nanov2_malloc`/`free`; our `SizeClassAllocator` takes `4.8%`. |
| **Total (Net)** | **100.0%** | **100.0%** | **22,698.1** | **11,384.9** | **+11,313.1** | **+100.0%** | **+0.958×** | **Non-allocator execution is `21,558 ms` vs `8,066 ms` = `2.67× NG`; top 3 actionable OOL pillars (`other`, `named_property_ic`, `call_return_frame_setup`) = `67.0%` of the entire net gap (`+0.621× NG`)!** |

---

## 5. Root Causes of the Three Stage 5 Regressions (`58a7a980` vs `2aa0bd35`)

5 alternating pairs (`58a7a980` vs `2aa0bd35`) plus side-by-side `.sample` diffs in `20261204T011828Z-t077-s6-main-profile-r2`:

| Case | Formal Ratio | 5-Pair Median (Insns / Cycles / Wall) | Root Cause (Backed by Hardware Counters & Profile Diff) | Removed by Stage 6? |
|---|---:|---:|---|---|
| `broad/array_allocation` | 1.036 | **`1.0007×` / `1.0762×` / `1.0359×`** (`17.62B` vs `17.61B`) | Retired instructions are virtually unchanged (`+0.07%`) and `try_new_dense_array_in_regs` stays byte-identical (`464 B`), while `dispatch::<false>` (`+46s`) and `try_new_dense_array_in_regs` (`+29s`) slowed on cycles/IPC due to code-layout shift after Stage 5 shrank `dispatch::<false>` (`21,456 -> 21,088 B`). | **Indirectly** — no logic regression exists; re-verify cycles after Stage 6 placement. |
| `broad/top_level_function_call` | 1.027 | **`1.0445×` / `1.0709×` / `1.0244×`** (`45.97B` vs `44.01B`) | **Real `+4.45%` (+1.96B) instruction regression**: Stage 5 (S5.3) split `try_captured_cell_load` and `read_captured_number_inline` so top-level `let`/`const` bindings (`active.realm_binding_slots`) fell into `#[cold] #[inline(never)] try_captured_cell_load_cold` (`0 -> +185s`) and `read_captured_number_cold` (`0 -> +130s`), plus `try_compare_jump_false_general` bloated `1,520 -> 7,824 B` (`84 -> 253s`, `+169s`). | **Yes (S6.2)** — keeping `realm_binding_slots` in the warm path of `try_captured_cell_load` & `read_captured_number_inline` and slimming `try_compare_jump_false_general` (`7,824 -> <= 3,200 B`). |
| `broad/string_slice` | 1.024 | **`1.0026×` / `0.9726×` / `1.0222×`** (`18.47B` vs `18.42B`) | Stage 5 (S5.2) routed `Value::String` in `try_fast_get_method_named` (`inline_props.rs:365`) to `get_hot_own_shared_into(proto)` on `String.prototype`, which has `flavor == STRING_WRAPPER_FLAVOR != 0`. Because `shared_ordinary_layout_id_in` rejects `flavor != 0`, `mono_layout_id` stays `0`, sending **100% of `s.slice` lookups** into `#[inline(never)] CacheData::get_slow_into` (`0 -> +62s`, `+5.10pp`) before reaching `versioned_own_value`! | **Yes (S6.1)** — admitting non-index `StringWrapper` shared layouts to `mono_layout_id` eliminates the `get_slow_into` hop and replaces `versioned_own_value` with direct `LayoutId` slot load. |

---

## 6. Candidate Comparison Driving the Stage 6 Choice

| Candidate Mechanism | Measured Dev Surface (`58a7a980`) | External / Broad+Sent Reach | `dispatch::<false>` Impact (`21,088 / 21,504 B`, `416 B` left) | Decision |
|---|---|---|---|---|
| **1. Named-Property IC, Megamorphic & String-Keyed Access (S6.1)** | `named_property_ic` **`12.7%` mean / `14.9%` pooled** (`+0.159× NG`): `AtomDomain::find_js_string` (`15.49M` probes, `1.04%` incl), `CacheData::get_slow_into` (`1.11%` pool, `3.60M` `moment` misses), `try_fast_get_method_named` (`7,056 B`, `1.18%` pool), `try_fast_set_named` (`0.86%` pool) | **High on all 4 lanes**: fixes `broad/string_slice` (+2.4%), accelerates `hash-map`, `polymorphic_call_site`, `heterogeneous_property_read`, `prototype_method_call`, `string_key_map_churn` | **`0 B`** (all Tier B + `value/layout` + `property/mega_cache`) | **SELECTED (Sub-step S6.1).** |
| **2. Captured-Operand, Global-Binding & OOL-Compare Recovery (S6.2)** | `bindings_cells_globals` (`6.3%`) + `vm_ool_arith_cmp_unary` (`4.4%`) + `op_get_prop_named` (`2.34%` incl) = **`~13%` surface (`+0.258× NG` in `other`)** | **Very high on all 4 lanes**: fixes `broad/top_level_function_call` (+4.45% insns), attacks #1 & #4 external NG gaps (`bitops-bitwise-and` `68.7%`, `math-partial-sums` `43.7%`), `global_read`, `captured_read`/`write`, `capturing_closure_call` | **`<= 0 B`** (all Tier B `inline_data.rs`, `inline_props.rs`, `global_binding_cache.rs`) | **SELECTED (Sub-step S6.2).** |
| **3. Direct-Leaf Call/Return Slimming & `CLEAN_SIMPLE` Frame Fast Path (S6.3)** | `call_return_frame_setup` **`10.2%` mean / `10.8%` pooled** (`+0.204× NG`): `try_fast_direct_leaf_call` (`2.62%`, `5.0 KiB`), `try_fast_call_local` (`1.83%`, `5.0 KiB`), `1.10M` `ColdFrame` pool requests, 136 B `ActiveFrameCache` reload | **Very high on all 4 lanes**: attacks #2, #3, #5, #6 external NG gaps (`controlflow-recursive` `22.5%`, `crypto-md5` `13.9%`, `crypto-sha1` `13.1%`, `hash-map` `12.3%`), `plain_function_call` (`29.7%`), `recursive_call_tree`, `method_call` | **`<= 0 B`** (shrinks `load_active_from_top` inside `dispatch::<false>`) | **SELECTED (Sub-step S6.3).** |
| **4. Safe `Value::Int32(i32)` enum variant** | `17.6%` numeric ops (includes `f64`-heavy `matter-js` 28%; `big.js` is already `1.26× NG`, fastest dev case); top 6 slowest dev cases (`immutable`..`papaparse`, `2.06–2.41× NG`) are only `10–19%` numeric | Mixed: helps `crypto-md5`/`sha1`/`bitops-*`, risks regressing `f64` workloads (`matter-js`, `audio-*`, `imaging-*`, `math-partial-sums`) | **DEFERRED**: `2,513` `Value::Number` match sites; 4-way `(Int32\|Number)` + overflow/`-0` checks need ~3–6 KiB vs `416 B` headroom (`subq $456` at ceiling). Requires first slimming `dispatch::<false>` by >= 4 KiB. | **DEFERRED** (re-evaluate after S6.1–S6.3). |
| **5. `Value` clone/drop / `unsafe` 8-byte NaN-boxing** | `value_clone_drop` = `5.3%` mean (`+0.097× NG`); S6.2 already eliminates receiver `Value::clone`+`drop` on captured-local property ops, and S6.3 eliminates `drop_value_cold` checks on fresh `Undefined` call slots | Bounded ceiling without `unsafe` | Disqualified by `no unsafe` standing rule | **PARTIALLY CAPTURED** by S6.2/S6.3; NaN-boxing deferred. |
| **6. RegExp matcher (`FirstMatcher`)** | `4.6%` incl dev (`papaparse` 30%, `js-yaml` 18%, `moment` 10%; 0% on 6/10 dev cases) | Narrow external; 0% broad+sentinel | `0 B` | **Orthogonal future unit.** |
