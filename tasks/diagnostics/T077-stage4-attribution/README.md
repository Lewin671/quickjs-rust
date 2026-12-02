# T077 Stage 4 Fresh Attribution (`main` `f258f872`) and Dynamic Opcode Mix

Quiet iMac profiling, hardware instruction counts, x86_64 release disassembly, and deterministic `perf-counters` opcode mix driving the frozen [Stage 4 implementation brief](../../proposals/T077-exec-core-stage4.md). Raw `.sample` captures, receipts, and `.asm` dumps stay in `outputs/imac-bench/20261202T225605Z-t077-s4-main-profile/out/`; parsed machine-readable data lives beside this report in [summary.json](summary.json).

---

## 1. Provenance & Method

- **Measured `main` revision**: `f258f872caa7601304750856bd84c1a5a7319355` (`f258f872`, post-Stage 3 + runtime-drop-leak merge `c5714774`/`e3a6b1c6`), canonical release binary built via `qjs_build_revision` (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Binary identity**: `SHA-256 = 89eb33fe8523a1dc7c002ba6ae2e55e6d0159fbab1971b457ce6bc775a4a9418` (`6,035,564` bytes), `rustc 1.95.0 (59807616e 2026-04-14)`.
- **Host**: iMac (`Intel(R) Core(TM) i7-10700 CPU @ 2.90GHz`, x86_64, 32 KiB L1i, macOS 12.6 `21.6.0`).
- **Quiet iMac job ID**: `20261202T225605Z-t077-s4-main-profile` (`--timing`, exit 0 after 155 s, **0 lines in `intruders.log`**). Covers all 10 development cases, all 4 open Stage 3 regressions (`broad/plain_function_call`, `broad/function_call_reordered`, `broad/array_dynamic_read`, `external/kraken-1.1/imaging-desaturate`), and 5 continuity/diagnostic controls (`broad/empty_loop`, `broad/property_read`, `external/sunspider-1.0/bitops-bitwise-and`, `controlflow-recursive`, `string-unpack-code`), plus 20 key VM/IC disassemblies and symbol table.
- **Sampling & conservation**: `/usr/bin/sample <pid> 30 1 -mayDie` at 1 ms interval, strictly parsed over the `qjs-main` thread with 100.00% self-sample conservation verified on all 19 cases (`22,423` total dev samples, down from `24,261` at Stage 3 attribution `1ad0109c` and `27,937` at Phase 1 `427b8714`). Short SunSpider cases use unlooped single runs for hardware insns/wall and repeat wrappers (`×30`, `×45`, `×18`) for `sample`.
- **Classifier alignment**: Cross-validated on `1ad0109c` raw samples against the committed Stage 3 summary (`dispatch` −0.09pp, `call` −0.13pp, `named_property_ic` −0.36pp, `other` +0.10pp, `parser` 0.00pp).
- **Deterministic `perf-counters`**: Local `cargo build --release -p qjs-cli --features perf-counters` at unmodified `f258f872` (zero local timing; `QJS_CF_TRACE=3` used for exact `RegCode` inspection). Held-out benchmarks were never read, listed, run, or profiled.

---

## 2. Bucket Share on `main` (`f258f872`) and Shift Since Phase 1 (`427b8714`) & Stage 3 Attribution (`1ad0109c`)

### 2.1 Self-Time Bucket Table (% of `qjs-main` Self Samples; rows sum to 100.0%)

| Case | Samples | Dispatch Body | Call/Return/ Frame | Named Prop IC | Keyed/ Array | Value Clone/Drop | String Ops | Builtins/ Natives | Alloc | GC/ Teardown | Parser/ Compile | Other* |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 1,334 | 42.8 | 19.6 | 2.3 | 1.4 | 6.5 | 0.3 | 0.7 | 4.8 | 1.7 | 1.7 | 18.1 |
| `dev/meriyah/parse` | 1,641 | 33.5 | 12.3 | 16.9 | 2.6 | 6.0 | 0.7 | 1.2 | 5.7 | **7.8** | 0.7 | 12.5 |
| `dev/immutable/persistent` | 2,152 | 38.9 | 20.1 | 7.2 | 3.7 | 7.9 | 0.3 | 0.8 | 5.3 | 1.1 | 0.7 | 13.9 |
| `dev/moment/dates` | 6,081 | 29.9 | 12.5 | 20.1 | 1.1 | 6.0 | 0.9 | 9.8 | 5.7 | 0.1 | 0.2 | 13.7 |
| `dev/diff/compare` | 2,721 | 29.6 | 8.1 | 17.0 | 5.6 | 6.4 | 1.7 | 5.3 | 8.2 | 0.4 | 0.1 | 17.7 |
| `dev/papaparse/csv` | 1,901 | 13.1 | 7.2 | 13.2 | 1.8 | 4.4 | 2.9 | **34.4** | 6.8 | 1.7 | 0.1 | 14.4 |
| `dev/js-yaml/document` | 2,166 | 41.5 | 10.7 | 9.3 | 1.0 | 5.3 | 1.1 | 16.2 | 4.7 | 0.2 | 0.6 | 9.2 |
| `dev/big.js/arith` | 1,503 | **82.8** | 1.1 | 1.3 | 3.1 | 6.8 | 0.7 | 1.2 | 1.6 | 0.0 | 0.0 | 1.3 |
| `dev/matter-js/simulate` | 2,210 | **71.8** | 2.1 | 12.3 | 1.5 | 7.5 | 0.2 | 0.6 | 0.9 | 0.1 | 0.4 | 2.6 |
| `dev/graphlib/paths` | 714 | 30.7 | 12.0 | 18.8 | 4.6 | 9.8 | 0.6 | 1.8 | 4.5 | 1.4 | 0.3 | 15.6 |
| **Dev Mean (`f258f872`)** | **22,423** | **41.5%** | **10.6%** | **11.8%** | **2.7%** | **6.7%** | **0.9%** | **7.2%** | **4.8%** | **1.4%** | **0.5%** | **11.9%** |
| **Dev Pooled (`f258f872`)** | **22,423** | **39.2%** | **10.7%** | **13.5%** | **2.4%** | **6.4%** | **1.0%** | **8.2%** | **5.1%** | **1.1%** | **0.4%** | **12.1%** |
| Stage 3 Attr Mean (`1ad0109c`) | 24,261 | 40.4% | 10.3% | 15.4% | 2.3% | 6.4% | 1.2% | 7.2% | 3.9% | 0.7% | 0.6% | 11.7% |
| Phase 1 Mean (`427b8714`) | 27,937 | 32.3% | 14.5% | 12.8% | 4.9% | 6.5% | 3.4% | 6.0% | 4.4% | 0.8% | 0.2% | 14.3% |
| **Δ vs Stage 3 Attr (pp)** | **−7.6%** | **+1.1** | +0.3 | **−3.6** | +0.4 | +0.3 | **−0.3** | +0.0 | +0.9 | **+0.7** | −0.1 | +0.2 |
| **Δ vs Phase 1 (pp)** | **−19.7%** | **+9.2** | **−3.9** | −1.0 | **−2.2** | +0.2 | **−2.5** | +1.2 | +0.4 | +0.6 | +0.3 | **−2.4** |
| `broad/plain_function_call` | 1,481 | **65.6** | **32.1** | 0.0 | 0.0 | 1.8 | 0.0 | 0.0 | 0.1 | 0.0 | 0.0 | 0.5 |
| `broad/function_call_reordered` | 1,509 | **70.6** | **27.2** | 0.0 | 0.0 | 1.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.4 |
| `broad/array_dynamic_read` | 1,071 | **100.0** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `kraken/imaging-desaturate` | 3,718 | **78.3** | 0.0 | 0.0 | **13.7** | 3.9 | 0.0 | 0.0 | 0.6 | 0.1 | 2.9 | 0.4 |
| `broad/empty_loop` | 1,179 | **99.9** | 0.0 | 0.1 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| `broad/property_read` | 948 | **99.9** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.1 | 0.0 | 0.0 |
| `ss/bitops-bitwise-and` (×30) | 2,045 | **42.1** | 0.0 | 0.0 | 7.6 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **50.3** |
| `ss/controlflow-recursive` (×45) | 1,088 | **66.9** | **23.4** | 0.0 | 0.0 | 2.7 | 0.0 | 0.0 | 0.0 | 0.1 | 0.0 | 6.9 |
| `ss/string-unpack-code` (×18) | 1,239 | 6.5 | **19.9** | 13.0 | 1.3 | 4.5 | 3.5 | **26.0** | 15.1 | 0.0 | 0.4 | 9.8 |

\* **`Other` sub-breakdown on `f258f872` (Dev Mean / Pooled)**:
- `bindings_cells_globals`: **5.80% / 5.74%** (`try_captured_cell_load` 1.98%, `try_fast_clear_local` 0.67%, `try_store_local_slow` 0.60%, `load_local_slow` 0.56%).
- `vm_ool_arith_cmp_unary`: **2.36% / 2.42%**.
- `run_general_rare_dispatch`: **0.83% / 0.79%**.
- `true_misc`: **2.91% / 3.18%**.

### 2.2 What Moved Since Stage 3 Attribution (`1ad0109c` -> `f258f872`)

- **Stage 3 erased its exact targets**: `named_property_ic` dropped from **15.4% -> 11.8%** mean (**18.3% -> 13.5%** pooled; ~−30% absolute samples). `NamedTarget::load_matched_shared_data` (#2 overall at 3.83%) and `from_utf8` (#15 at 0.77%) vanished from the top 25. `ic_object_misses` fell **−78%** (`16.88M -> 3.74M`). `matter-js/simulate` dropped from 2,935 -> 2,210 samples (−25%) and `broad/property_read` from 1,483 -> 948 (−36%, now 99.9% dispatch).
- **Post-Stage-3 runtime teardown (`e3a6b1c6`)**: `gc_weak` rose +0.7pp (`0.7% -> 1.4%`), concentrated in `meriyah/parse` (`4.1% -> 7.8%`: `GcVisitor::visit_array` 1.89% + `visit_object` 1.65% freeing the large AST at runtime drop).
- **The overwhelming #1 target is now `dispatch_loop_body` (41.5% mean / 39.2% pooled) + `value_clone_drop` (6.7% mean / 6.4% pooled) = 48.2% of the dev lane**: `Vm::dispatch::<false>` alone is **40.86% mean** — more than 13× larger than the #2 symbol (`Value::clone` 3.05%).

### 2.3 Top 15 Symbols Overall (10 Dev Cases, `f258f872`)

| Rank | Symbol | Self Mean % | Self Pooled % | Samples | Incl Mean % | Bucket |
|---:|---|---:|---:|---:|---:|---|
| 1 | `Vm::dispatch::<false>` | **40.86%** | 38.68% | 8,674 | 92.00% | Dispatch Body |
| 2 | `<Value as Clone>::clone` | **3.05%** | 2.91% | 653 | 3.05% | Value Clone/Drop |
| 3 | `Vm::try_fast_direct_leaf_call` | **2.64%** | 2.58% | 579 | 2.82% | Call/Frame |
| 4 | `drop_in_place::<Value>` | **2.42%** | 2.29% | 514 | 2.42% | Value Clone/Drop |
| 5 | `inline_data::try_captured_cell_load` | **1.98%** | 2.21% | 496 | 2.71% | Other (Bindings/Cells) |
| 6 | `Vm::try_fast_call_local` | **1.69%** | 1.80% | 404 | 2.06% | Call/Frame |
| 7 | `allocator::Pool::with::<allocate>` | **1.62%** | 1.79% | 401 | 1.87% | Allocation |
| 8 | `FirstMatcher::match_pattern` | **1.53%** | 1.73% | 387 | 4.96% | Builtins (RegExp) |
| 9 | `regexp::matcher::atom_end` | **1.12%** | 1.24% | 279 | 1.17% | Builtins (RegExp) |
| 10 | `FirstMatcher::match_group_once_to` | **1.11%** | 1.28% | 287 | 2.89% | Builtins (RegExp) |
| 11 | `AtomDomain::find_js_string` | **0.85%** | 0.85% | 190 | 1.05% | Named Prop IC |
| 12 | `inline_props::try_fast_get_method_named` | **0.84%** | 0.95% | 213 | 1.67% | Named Prop IC |
| 13 | `CacheData::get_slow_into` | **0.81%** | 1.19% | 266 | 1.22% | Named Prop IC |
| 14 | `inline_props::try_fast_get_named_same_reg` | **0.76%** | 0.71% | 160 | 1.09% | Named Prop IC |
| 15 | `_platform_memmove$VARIANT$Haswell` | **0.76%** | 0.64% | 143 | 0.76% | Allocation |

Notable #16–#22 symbols directly tied to local-register handling: `prepare_full_frame_into_storage` (#16, 0.74% self / 1.63% incl), `try_fast_clear_local` (#17, 0.67%), `Vm::dispatch::<true>` (#18, 0.61%), `try_store_local_slow` (#19, 0.60% — caused by `try_private_store` checking `fast_assign_slot_hot` on `StoreLocal`, forcing 100% of `const` and cleared `let` initializations out of line!), `drop_value_cold` (#21, 0.56%), `load_local_slow` (#22, 0.56%).

Key x86_64 release symbol sizes on `f258f872`: `Vm::dispatch::<false>` = **20,992 B** (`subq $456, %rsp`), `Vm::dispatch::<true>` = **21,808 B** (`subq $488, %rsp`), combined = **42,800 B**.

---

## 3. Dynamic Opcode Mix (`perf-counters` at `f258f872`)

### 3.1 Executed-Op Histogram per Case (% of `executed_ops`; family counters partition 100.0%)

| Case | Ops (M) | `LoadLocal` (`%auth`) | `StoreLocal`* | `AssignLocal`* | `Dup`+ `ClearReg` | `LoadConst` | Numeric | Named Prop | Computed Prop | Call/ New | Branch/ Return | Global/ This | General | `BindingBoundary` (scope chg) | Nested VMs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 93.0 | 18.5 (84) | 10.1 | 1.6 | 6.2 | 4.9 | 16.9 | 3.1 | 3.5 | 5.0 | 27.0 | 0.1 | 3.2 | 0.4% (0) | 562,521 |
| `dev/meriyah/parse` | 74.4 | 16.8 (88) | 9.8 | 0.2 | 7.5 | 6.9 | 8.7 | 11.9 | 3.2 | 3.7 | 18.9 | 0.8 | 11.6 | 3.3% (8) | 133,972 |
| `dev/immutable/persistent` | 98.6 | 24.6 (76) | 4.5 | 1.4 | 7.6 | 3.4 | 11.4 | 9.5 | 4.3 | 6.0 | 22.8 | 2.2 | 2.3 | 1.2% (0) | 362,255 |
| `dev/moment/dates` | 165.5 | 11.1 (65) | 3.8 | 2.3 | 10.6 | 4.8 | 11.9 | 16.8 | 1.8 | 8.0 | 23.1 | 4.0 | 1.7 | 0.7% (0) | 86,401 |
| `dev/diff/compare` | 159.8 | 19.0 (67) | 5.3 | 1.3 | 7.6 | 3.7 | 13.6 | 10.5 | 3.0 | 2.2 | 16.4 | 0.9 | 16.3 | **4.1%** (56,678) | 70,754 |
| `dev/papaparse/csv` | 42.3 | 15.5 (47) | 2.6 | 2.5 | 12.1 | 5.6 | 10.4 | 10.4 | 3.6 | 7.4 | 25.8 | 0.4 | 3.8 | 3.1% (0) | 91,444 |
| `dev/js-yaml/document` | 99.7 | 11.5 (87) | 5.4 | 3.6 | 12.5 | 4.6 | 12.4 | 14.4 | 1.0 | 6.1 | 27.8 | 0.3 | 0.2 | 0.0% (0) | 172 |
| `dev/big.js/arith` | 351.4 | **24.2** (100) | **12.2** | 4.6 | 9.0 | 1.6 | 14.0 | 0.2 | 19.6 | 0.0 | 10.7 | 0.0 | 3.8 | 0.0% (0) | 1 |
| `dev/matter-js/simulate` | 293.2 | 12.3 (98) | 9.0 | 2.5 | 6.3 | 1.5 | 21.9 | 25.0 | 5.2 | 0.3 | 15.7 | 0.2 | 0.0 | 0.0% (0) | 120,298 |
| `dev/graphlib/paths` | 29.2 | 16.0 (92) | 10.1 | 2.1 | 3.1 | 3.9 | 3.9 | 16.5 | 14.0 | 3.7 | 12.1 | 0.4 | 14.3 | 3.2% (34,687) | 75,481 |
| **Dev Pooled (1,407.1M)** | **1,407.1** | **17.5% (87)** | **8.2%** | **2.7%** | **8.3%** | **3.2%** | **14.7%** | **11.6%** | **7.7%** | **3.0%** | **17.9%** | **0.9%** | **4.4%** | **1.0%** (91,373) | **1,503,299** |
| `broad/plain_function_call` | 8.0 | **12.5** (100) | 0.0 | 0.0 | 0.0 | 0.0 | 37.5 | 0.0 | 0.0 | 12.5 | 37.5 | 0.0 | 0.0 | 0.0% (0) | 1 |
| `broad/function_call_reordered` | 8.0 | **12.5** (100) | 0.0 | 0.0 | 0.0 | 0.0 | 37.5 | 0.0 | 0.0 | 12.5 | 37.5 | 0.0 | 0.0 | 0.0% (0) | 1 |
| `broad/array_dynamic_read` | 15.0 | **26.7** (100) | 0.0 | 0.0 | 0.0 | 0.0 | 33.3 | 0.0 | 26.7 | 0.0 | 13.3 | 0.0 | 0.0 | 0.0% (0) | 1 |
| `kraken/imaging-desaturate` | 704.9 | **12.1** (100) | 0.0 | **12.1** | **12.1** | **9.1** | 30.3 | 0.0 | 18.2 | 0.0 | 6.1 | 0.0 | 0.0 | 0.0% (0) | 1 |
| `broad/property_read` | 12.0 | **25.0** (100) | 0.0 | 0.0 | 0.0 | 0.0 | 33.3 | 25.0 | 0.0 | 0.0 | 16.7 | 0.0 | 0.0 | 0.0% (0) | 1 |
| `ss/bitops-bitwise-and` | 9.6 | 6.2 (0) | 6.3 | 0.0 | 6.3 | 0.0 | 18.7 | 0.0 | 0.0 | 0.0 | 12.5 | 12.5 | **37.5** | **37.5%** (0) | 1 |
| `ss/controlflow-recursive` | 1.7 | **25.9** (40) | 0.0 | 0.0 | 7.7 | 3.4 | 18.2 | 0.0 | 0.0 | 14.4 | 30.4 | 0.0 | 0.0 | 0.0% (0) | 1 |
| `ss/string-unpack-code` | 0.7 | 16.3 (94) | 0.0 | 4.4 | 6.9 | 6.9 | 10.9 | 3.0 | 14.8 | 7.4 | 27.4 | 2.0 | 0.0 | 0.0% (0) | 81,467 |

\* `StoreLocal` and `AssignLocal` counters include `StoreConstLocal` (`assign=false` / `assign=true` respectively); `BindingBoundary` is a subset of `General`.

### 3.2 Share of Register Moves + `BindingBoundary` Removable at Compile Time

Across the 10 development cases, pure register moves and `BindingBoundary` total **529.9M / 1,407.1M = 37.7% of all executed instructions** (`246.7M LoadLocal` + `114.7M StoreLocal` + `37.7M AssignLocal` + `116.9M Dup/ClearReg` + `14.0M BindingBoundary`). Inspecting exact `RegCode` streams (`QJS_CF_TRACE=3`) on representative hot functions shows **why** the existing 21 consecutive-op peepholes leave them behind and **what fraction** a general compile-time operand resolver + destination targeting + static `BindingBoundary` elision removes:

| Op Family | Dev Count (Share) | Why Still Executed Today | Est. Removable Share | Est. Dev Ops Saved | Reasoning / Evidence |
|---|---:|---|---:|---:|---|
| `LoadLocal` | 246.7M (17.5%) | `reg_lower.rs` only fuses `Local+Local` and `Local+Const` binary/compare and consecutive `LoadLocal+GetProp/SetProp`. Mixed `Local+Temp` (`s += o.a`, `s += a[k]`, `s += f(i)`, `b.velocity.x * dt`), `LoadLocal` + `Return`/`JumpIfFalse`/`Unary`/`RequireObjectCoercible`/`ToPropertyKeyForAccess`, `LoadLocal + StoreLocal` (`ri = rl`), and non-adjacent `LoadLocal(obj)` before `GetProp`/`SetProp`/`SetPropNamed` (`r[--rl]`, `data[pix-=4] = ...`) all emit `LoadLocal` (+ `Value::clone`/`drop` on heap values!). ~30–40% remain irreducible (multi-arg `Call`/`CallResolved` staging onto contiguous argument windows, captured-cell reads across calls, `NewArray`/`NewObjectDataLiteral` inputs). | **50–65%** (of the 86.8% auth hits + adj captured) | **123–160M** (8.7–11.4% of all ops) | Verified on `array_dynamic_read` (4/4 `LoadLocal` removed), `property_read` (3/3), `plain_function_call` & `function_call_reordered` (1/1), `imaging-desaturate` (4/4), `big.js` `r[--rl]` & `r[rl]-=bt[rl]`, `matter-js` `velocity.x * dt`. |
| `StoreLocal` | 114.7M (8.2%) | `reg_lower.rs` NEVER fuses `StoreLocal` into `GetPropNamed`, `GetProp`, `Binary*`, `Unary`, `ToPropertyKeyForAccess`, or `New*` (only `LoadConst+StoreLocal` -> `StoreConstLocal`). `compiler_assign.rs` emits 2–4 compiler-temporary `StoreLocal`s (`assign_object`, `assign_value`, `update_old`, `update_new`, `key_slot`) per compound member assignment/update (`big.js` 43.0M, `matter-js` 26.3M). | **45–60%** | **52–69M** (3.7–4.9% of all ops) | Destination-targeting `Binary*`/`GetProp*`/`ToPropertyKeyForAccess`/`Unary` into `compiler_temporary` and initialized mutable locals removes `StoreLocal` directly; `StoreConstLocal` and `for..in` init stores remain. |
| `AssignLocal` | 37.7M (2.7%) | Value-producing `++`/`--` (`p--`, `--rl`, `qi++`, `ai++`) and expression-position assignments (`data[pix1 = pix + 1]`, `k = xc.length`) emit `Dup + AssignLocal` instead of value-producing `UpdateLocal` or direct destination targeting. | **45–60%** | **17–23M** (1.2–1.6% of all ops) | `imaging-desaturate`: 4/4 `AssignLocal` removed (`p--`, `pix-=4`, `pix1=pix+1`, `pix2=pix+2`). `big.js`: `--rl`, `--ri`, `qi++`, `ai++` fused into `UpdateLocal`. |
| `Dup` + `ClearReg` | 116.9M (8.3%) | Emitted by `while (p--)`, `r[--rl]`, `data[pix1=pix+1]`, `LoadLocal(obj)+RequireObjectCoercible+ClearReg` (`big.js` 13.3M!), and `LoadLocal+JumpIfFalse+ClearReg`. `Dup` in `&&`/`||`/chained assignments and `ClearReg` after discarded calls/jumps remain when live. | **35–50%** | **41–58M** (2.9–4.1% of all ops) | `imaging-desaturate`: 4/4 `Dup` removed. `big.js`: `RequireObjectCoercible+ClearReg` and `ToNumeric+Update+Dup` removed. |
| `BindingBoundary` | 14.0M (1.0%) | `binding_boundaries.rs` emits checkpoints for every block/loop/catch with any `let`/`const`, even when `!dynamic_scope_tree` and no declaration in that scope is captured (`99.35%` no-ops across dev; 0 scope changes in 7/10 cases). | **90–96%** | **12.5–13.5M** (0.9–1.0% of all ops) | `diff` −6.5M, `meriyah` −2.4M, `papaparse` −1.3M, `immutable` −1.1M, `moment` −1.1M, `graphlib` −0.9M; `bitops-bitwise-and` drops `var i` checkpoints. |
| **Bonus: `LoadConst`** | 45.3M (3.2%) | `temp op const` (`data[pix]*0.3`, `arr.length - 1`, `obj.x === 0`) misses `BinaryLocalConst`/`CompareLocalConstJumpFalse`. | **20–30%** | **9–14M** (0.6–1.0% of all ops) | Generalizing `BinaryLocalConst`/`CompareLocalConstJumpFalse` to accept temp LHS (`LHS_IS_LOCAL` flag bit) removes 3/3 `LoadConst` in `imaging-desaturate`. |
| **Total Removable** | **529.9M moves+BB** (+45.3M LC) | — | **~46–61% of moves+BB** | **~255–337M ops** (**~18–24% of all dev ops!**) | Plus proportional reduction in `Value::clone` (3.05%) + `drop_in_place::<Value>` (2.42%) whenever eliminated `LoadLocal`/`Dup`/`ClearReg` moved heap values (`Array`/`Object`/`String`). |

---

## 4. Attribution of the Four Open Stage 3 Regressions

| Case | Stage 3 Ratio | `f258f872` Profile Breakdown | Root Cause & Stage 4 Recovery |
|---|---:|---|---|
| `broad/plain_function_call` | 1.035 | `dispatch::<false>` 65.6%, `try_fast_call_local` 29.9% (32.1% incl), `drop` 1.8% | Code-layout/L1i sensitivity when `dispatch::<false>` grew +848 B in Stage 3; inner loop runs 8 RegInsts/iter including `LoadLocal checksum` (12.5%) before `CallLocal addOne(i)`. Because `checksum` is an uncaptured, always-initialized private local, Stage 4 operand resolution eliminates `LoadLocal checksum` across `CallLocal` (**8 -> 7 RegInsts/iter, −12.5% ops**). |
| `broad/function_call_reordered` | 1.031 | `dispatch::<false>` 70.6%, `try_fast_call_local` 25.2% (27.2% incl), `drop` 1.8% | Same Stage 3 layout shift; inner loop runs `CallLocal addOne(i); LoadLocal checksum; Binary` (8 RegInsts/iter). `LoadLocal checksum` is immediately adjacent to `Binary`, so Stage 4 eliminates it (**8 -> 7 RegInsts/iter, −12.5% ops**). |
| `broad/array_dynamic_read` | 1.024 | `dispatch::<false>` **100.0%** | Pure dispatch loop (15 RegInsts/iter): `StoreLocal k` (1) + 4× `LoadLocal s` before `GetProp(a, k); Binary` (4 = 26.7%). Stage 4 eliminates all 5 ops (**15 -> 10 RegInsts/iter, −33.3% ops**). |
| `kraken-1.1/imaging-desaturate` | 1.022 | `dispatch::<false>` **78.3%**, `try_fast_set_prop` 10.0%, `try_overwrite_dense_index` 3.7%, `Value::clone`/`drop` 3.9% | Inner `while (p--) data[pix-=4] = data[pix1=pix+1] = data[pix2=pix+2] = (data[pix]*0.3 + data[pix1]*0.59 + data[pix2]*0.11)` runs **33 RegInsts/iter** (`12.1% LoadLocal`, `12.1% AssignLocal`, `12.1% Dup`, `9.1% LoadConst`). Stage 4 eliminates 3× `LoadLocal data` (plus 3× `ArrayRef` clone/drop!), 4× `Dup+AssignLocal` (via value-producing `UpdateLocal` and destination-targeted `BinaryConst`), and 3× `LoadConst` (**33 -> 17 RegInsts/iter, −48% ops**). |

---

## 5. Candidate Comparison Driving Stage 4 Choice

| Candidate Mechanism | Measured Dev Surface (`f258f872`) | Expected Dev Gain | Expected Ext / Broad / Open-Regr Impact | Risks & Decision |
|---|---|---:|---|---|
| **1. Compile-time operand resolution, destination targeting & static `BindingBoundary` elision** | **`48.2%` direct** (`dispatch` 41.5% + `clone/drop` 6.7%) + `1.3%` `try_store_local_slow`/`clear_local` (`529.9M` moves+BB = 37.7% of ops) | **−7% to −11%** (`~0.89–0.93×`) | **High across all 4 lanes**: cuts 18–24% of dev ops, recovers all 4 open regressions (`−12.5%` to `−48%` ops!), accelerates `property_read` (−25%) & `bitops-bitwise-and`. | **SELECTED FOR STAGE 4.** Retires `BinaryLocals` and `CompareLocalsJumpFalse`, keeping `Vm::dispatch::<false> <= 21.5 KiB` (zero L1i growth). |
| **2. Shared-stack native callbacks (`NativeBoundary`, Stage 5a)** | `~2.4%` mean (`prepare_full_frame_into_storage` 1.63% incl + `enter_indexed` 0.27% + `Vm::drop` 0.36% + wrapper 0.15%) | −1.5% to −1.8% | Near 0% on `big.js`, `matter-js`, `js-yaml`, all 4 open regressions, and most external/broad cases (helps `lodash`, `immutable`, `graphlib`, `string-unpack-code`). | **Deferred to Stage 5a.** Clearly smaller surface and narrower lane reach. |
| **3. Safe `Value::Int32(i32)` variant (Stage 5b)** | `dispatched_numeric_ops` 14.7% (includes f64 physics in `matter-js`) + `computed_prop` 7.7% (`big.js`-heavy) | −2% to −4% | Strong on `big.js` and SunSpider `bitops`/`crypto`; neutral or negative on f64 (`matter-js`, `imaging-desaturate`, `audio-*`) and object-heavy workloads. | **Deferred to Stage 5b (re-evaluate post-Stage 4).** Adding 4-way `(Int32\|Number)` tag dispatch + overflow/`-0` checks to `Vm::dispatch::<false>` (currently 20,992 B) risks tripping the L1i cliff. |
