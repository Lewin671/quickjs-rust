# T077 Execution-Core Stage 17 — Fresh Attribution (`b4aaa565`)

- **Frozen base**: `b4aaa565914acee4413b20a288436b897eecda84` (`main` after Stage 16 merge; formal 30-block vs Stage 15: Development `0.9979` / `1.2718×` NG, External layout-averaged median `0.9964` / formal `0.9986` / `0.9075×` NG, Broad+Sentinel `0.9767`, 86-case Portfolio `0.9906`, Held-out `0.9966` wall at `1.0004` instructions).
- **Receipts**:
  - Part A1 (`--features agents` vs no-`agents` ASM-only check, exact `tools/benchmark/build_cache.py:43-58` recipe): iMac job **`20261209T065409Z-t077-s17-attr-r2`** (`x86_64` Comet Lake).
  - Part A2 (7-pair `b4aaa565` vs QuickJS-NG wall & instructions over Dev10 + top-15 External + 13 Broad+Sentinel, 4-rep `sample` leaf stacks, untimed `QJS_ALLOC_COUNTERS` across all 38 cases): iMac job **`20261209T070040Z-t077-s17-attr-r3`**.
  - Local 86-case `--features perf-counters` sweep on `b4aaa565` (`86/86` OK, 147 counters/case).
  - Machine-readable data: [summary.json](summary.json).

---

## 1. Part A1 — `--features agents` ASM-Only Verdict (Closed, Zero Timing Needed)

Both `--features agents` and no-`agents` binaries were built from `git archive b4aaa565` using the exact `tools/benchmark/build_cache.py:43-58` harness recipe verbatim (`--locked --release -p qjs-cli`, `opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `CARGO_INCREMENTAL=0`, `CARGO_ENCODED_RUSTFLAGS='-Csymbol-mangling-version=v0\x1f-Cllvm-args=-align-all-functions=4'`). Cross-checking hand-built `--features agents` against `qjs_build_revision` (`b_main`) returned **`8/8` target symbols 100% identical** (`hand_agents_vs_cache_main`), confirming exact recipe parity.

| Symbol | `agents` (`insns / span B`) | `no-agents` (`insns / span B`) | Structural Verdict |
| --- | ---: | ---: | --- |
| `Vm::dispatch::<false>` | `959 / 4,048` | `959 / 4,048` | **Byte-identical** (`subq 376`, `rbp 227`) |
| `run_frame_dispatch::<false>` | `3,470 / 14,858` | `3,470 / 14,858` | **Same codegen** (`subq 152`, `rbp 253`, `pbc 0`); only diff is 1 `NativeFunctionId` discriminant (`cmpw $187` vs `$179` from 8 `Atomics`/`SharedArrayBuffer` variants) |
| `Pool::with(allocate)` | `356 / 1,473` | `356 / 1,473` | **Identical** (diff is `dyld_stub_binder` stub address offset only) |
| `Pool::with(release)` | `128 / 490` | `128 / 490` | **Identical** (stub address offset only) |
| `GlobalAlloc::alloc_zeroed` | `66 / 232` | `66 / 232` | **Identical** (stub address offset only) |
| `GlobalAlloc::dealloc` | `51 / 193` | `51 / 193` | **Identical** (stub address offset only) |
| `GlobalAlloc::alloc` | `56 / 200` | `53 / 193` | `+3` insns (`cmpq $16, %rdi` alignment check retained by fat LTO because `agents` adds an `align > 16` callsite, not synchronization) |
| `GlobalAlloc::realloc` | `181 / 667` | `178 / 665` | `+3` insns (`cmpq $16, %rsi`, same LTO alignment-check retention) |

**Conclusion**: `#[cfg(feature = "agents")]` does not appear anywhere in `crates/qjs-cli/src/allocator.rs`, and the feature adds zero synchronization instructions to dispatch or the allocator. The `--features agents` question is **closed with no timed run**. The real allocator cost is **unconditional** across every build (§3).

---

## 2. Part A2 — Fresh Four-Lane Gap vs QuickJS-NG (`b4aaa565`, 7-Pair iMac)

`IPC proxy = instructions / wall_ns` (`insns/ns`; higher is better). `sample` runs capture both the active JS thread and a sleeping OS thread parked in `__ulock_wait` (`50.0%` of raw samples); all CPU-share percentages below exclude idle wait frames (`__ulock_wait`, `kevent`, `mach_msg`, `__psynch_cvwait`) so percentages sum over **active JS CPU time**.

### 2.1 Development Lane (10 cases — Geomean `1.2710×` NG wall, `1.1303×` NG insns)

| Case | `b4aaa565` ms | NG ms | `wall/NG` | `insns/NG` | IPC `qjs/NG` | `block_allocs` | Alloc+TLS CPU% | `mat_events` |
| --- | ---: | ---: | ---: | ---: | :---: | ---: | ---: | ---: |
| `development/immutable/persistent` | 1,592.0 | 920.1 | **1.7303×** | 1.4657× | 9.86 / 11.63 | 3,798,128 | 4.70% | 880,196 |
| `development/meriyah/parse` | 1,292.7 | 757.5 | **1.7064×** | 1.5253× | 8.66 / 9.69 | 2,855,251 | 4.13% | 477,120 |
| `development/lodash/transform` | 1,012.5 | 630.4 | **1.6062×** | 1.4246× | 11.43 / 12.88 | 1,727,770 | 2.97% | 726,532 |
| `development/moment/dates` | 3,997.6 | 2,716.9 | **1.4713×** | 1.1404× | 7.29 / 9.41 | 8,706,647 | 4.86% | 1,768,942 |
| `development/graphlib/paths` | 555.3 | 448.3 | **1.2386×** | 1.0670× | 9.43 / 10.95 | 1,329,972 | 4.20% | 117,728 |
| `development/js-yaml/document` | 1,177.0 | 972.4 | **1.2105×** | 1.1629× | 9.10 / 9.48 | 1,931,223 | 3.30% | 339,824 |
| `development/diff/compare` | 2,099.9 | 1,751.0 | **1.1993×** | 1.0862× | 10.49 / 11.58 | 9,286,555 | **7.00%** | 56,650 |
| `development/papaparse/csv` | 982.6 | 979.7 | 1.0030× | 0.8869× | 10.63 / 12.02 | 2,364,492 | 3.81% | 294,899 |
| `development/matter-js/simulate` | 1,256.8 | 1,266.7 | 0.9922× | 0.9661× | 13.57 / 13.94 | 753,075 | 0.79% | 39,902 |
| `development/big.js/arith` | 721.8 | 819.4 | 0.8809× | 0.8115× | 14.53 / 15.77 | 957,782 | 2.13% | 17,404 |
| **Dev10 Aggregate / Total** | — | — | **1.2710×** | **1.1303×** | — | **33,710,895** | **3.79%** | **4,719,197** |

### 2.2 Top-15 External Gap Cases (Geomean `1.3714×` NG wall, `1.3563×` NG insns)

| Case | `b4aaa565` ms | NG ms | `wall/NG` | `insns/NG` | IPC `qjs/NG` | `block_allocs` | Dominant Slow Path (`sample` / `perf-counters`) |
| --- | ---: | ---: | ---: | ---: | :---: | ---: | --- |
| `sunspider-1.0/bitops-bitwise-and` | 63.0 | 21.5 | **2.9319×** | 2.9681× | 15.05 / 14.86 | 10,787 | `try_fast_global_op` `40.8%`, `run_frame_dispatch::<true>` `35.9%`, `1.80M` `BindingBoundary` (`23.1%` ops) |
| `sunspider-1.0/math-partial-sums` | 32.2 | 17.9 | **1.8019×** | 1.9263× | 11.46 / 10.72 | 12,059 | `25.0%` global ops (12 sloppy globals/iter) + `24.0%` `BindingBoundary` (`762k`) |
| `sunspider-1.0/crypto-md5` | 20.9 | 12.9 | **1.6198×** | 1.6017× | 10.21 / 10.33 | 34,278 | `58.2%` numeric/bitops + `7.6%` helper calls (`1.7M` ops) |
| `sunspider-1.0/date-format-tofte` | 114.3 | 76.0 | **1.5032×** | 1.3201× | 9.20 / 10.48 | 436,342 | `instantiate_scope` `7.9%` + `prepare_scope_cursor_at` `6.2%` + `new_user_compiled_inner` `3.4%` (`eval`/`new Function`) |
| `sunspider-1.0/crypto-sha1` | 19.9 | 13.8 | **1.4431×** | 1.4253× | 9.89 / 10.01 | 26,118 | `51.2%` numeric/bitops + `6.6%` helper calls |
| `sunspider-1.0/bitops-3bit-bits-in-byte` | 20.7 | 14.7 | **1.4052×** | 1.4345× | 11.71 / 11.47 | 11,433 | `66.6%` numeric/bitops + `4.2%` calls |
| `jetstream3-js-subset/gaussian-blur` | 1,065.0 | 763.1 | **1.3957×** | 1.2437× | 12.31 / 13.82 | 737,507 | **`38.9%` TypedArray element get/set** (`typed_array_length_for_buffer_byte_length 7.4%`, `set_view_element 5.5%`, `get_view_element 4.2%`, `try_fast_get/set_prop 8.0%`, `buffer_byte_length/detached 5.6%`) + `4.68M` `BindingBoundary` |
| `sunspider-1.0/bitops-nsieve-bits` | 33.3 | 24.0 | **1.3888×** | 1.3142× | 13.85 / 14.63 | 12,138 | `45.6%` numeric + `19.3%` computed array ops |
| `sunspider-1.0/controlflow-recursive` | 18.0 | 13.2 | **1.3622×** | 1.4546× | 11.33 / 10.61 | 12,176 | `14.9%` recursive JS calls |
| `jetstream3-js-subset/hash-map` | 512.2 | 380.0 | **1.3480×** | 1.3997× | 13.23 / 12.74 | 914,415 | `FastCtx` calls/returns `14.2%` + `Vm::dispatch` `4.2%` + `try_fast_get_this_method_named` `3.5%` + `180k` materializations |
| `sunspider-1.0/3d-raytrace` | 38.6 | 29.7 | **1.3009×** | 1.1917× | 10.14 / 11.07 | 70,853 | `32%` numeric + `20%` named + `16%` computed + `15.3k` materializations |
| `sunspider-1.0/access-nbody` | 25.4 | 19.5 | **1.3007×** | 1.2252× | 11.61 / 12.32 | 17,017 | `44.6%` numeric + `41.0%` named prop |
| `sunspider-1.0/3d-morph` | 34.4 | 28.7 | 1.1981× | 1.1705× | 11.96 / 12.24 | 12,031 | `56.2%` numeric + `216k` `Math.sin` native calls |
| `kraken-1.1/stanford-crypto-aes` | 561.5 | 592.3 | 0.9480× | 1.0050× | 13.99 / 13.20 | 673,322 | Already `< 1.00×` NG (uses TypedArrays) |
| `kraken-1.1/imaging-desaturate` | 1,849.2 | 2,890.2 | 0.6398× | 0.6841× | 15.88 / 14.85 | 1,720,613 | Already `0.64×` NG |

### 2.3 Broad & Sentinel (13 key cases — Geomean `1.0063×` NG wall, `1.0454×` NG insns)

| Case | `b4aaa565` ms | NG ms | `wall/NG` | `insns/NG` | IPC `qjs/NG` | Dominant Slow Path (`sample`) |
| --- | ---: | ---: | ---: | ---: | :---: | --- |
| `broad/top_level_function_call` | 329.9 | 134.9 | **2.4452×** | 2.0377× | 14.36 / 17.23 | `try_fast_global_op` `22.3%` + `try_captured_cell_load_{slow,cold}`/`read_captured_number_cold` `18.2%` + `FastCtx` `23.1%` |
| `broad/captured_write` | 131.0 | 98.3 | **1.3329×** | 1.3266× | 15.64 / 15.71 | `300k` `BindingBoundary` (`23.1%` ops) + captured cell write |
| `sentinel/recursive_call_tree` | 2,912.0 | 2,292.6 | **1.2702×** | 1.2928× | 14.97 / 14.71 | `run_frame_dispatch` `47.5%` + `FastCtx::try_fast_call_or_resolved` `25.0%` + `try_fast_return` `10.0%` + `try_captured_cell_load` `9.1%` + `install_owned_call` `8.4%` |
| `broad/property_write` | 218.7 | 182.4 | **1.1987×** | 1.1479× | 15.69 / 16.38 | Named own-data write path |
| `sentinel/capturing_closure_call` | 68.8 | 61.0 | 1.1283× | 1.1144× | 15.51 / 15.71 | Closure call + captured-cell load |
| `sentinel/prototype_method_call` | 80.8 | 80.8 | 1.0005× | 1.0679× | 15.47 / 14.49 | Near parity with NG |
| `broad/global_read` | 250.0 | 251.6 | 0.9934× | **1.2211×** | 19.33 / 15.73 | `try_binary_slow` `40.9%` + `try_binary_miss` `13.0%` (captured realm `var broadGlobalOne` misses `try_add` local check) |
| `broad/branch_arithmetic` | 221.5 | 232.5 | 0.9527× | 0.9698× | 18.12 / 17.80 | Faster than NG |
| `broad/property_read` | 252.2 | 268.8 | 0.9381× | 1.0394× | 18.96 / 17.12 | Faster than NG (Stage 16 PHR fix active) |
| `sentinel/heterogeneous_property_read` | 220.2 | 254.7 | 0.8646× | 1.1111× | 18.96 / 14.75 | Faster than NG (Stage 16 PHR fix active) |
| `broad/local_read` | 223.3 | 319.2 | 0.6995× | 0.6985× | 17.82 / 17.85 | Faster than NG |
| `broad/empty_loop` | 313.3 | 506.7 | 0.6182× | 0.6471× | 19.18 / 18.32 | Faster than NG |
| `broad/array_dynamic_read` | 282.3 | 484.1 | 0.5832× | 0.6038× | 18.28 / 17.65 | Faster than NG |

---

## 3. Active-CPU Attribution & Unconditional Global-Allocator Quantification

### 3.1 Equal-Weight Dev10 Active-CPU Top Symbols (`b4aaa565`)

| Rank | Active CPU% | Symbol / Family | Primary Drivers |
| ---: | ---: | --- | --- |
| 1 | `33.51%` | `run_frame_dispatch::<false>` | Core interpreter loop (`big.js 81.1%`, `matter-js 71.9%`, `js-yaml 33.8%`, `lodash 26.3%`, `diff 25.3%`, `meriyah 22.5%`, `graphlib 22.2%`, `immutable 22.0%`, `moment 19.4%`, `papaparse 10.7%`) |
| 2 | **`7.14%`** | **Fast-frame materialization & outer-dispatch bounces** (`Vm::dispatch::<false>` `3.32%`, `Vm::try_fast_return_to_caller` `2.19%`, `prepare_full_frame_into_storage` `0.64%`, `eval_shared_stack_direct_leaf` `0.57%`, `handle_segment_miss::<false>` `0.42%`) | `4.72M` materialization events / `8.91M` materialized frames across Dev10 (`moment 1.77M`, `immutable 880k`, `lodash 727k`, `meriyah 477k`, `js-yaml 340k`, `papaparse 295k`). **S15.0 directly eliminates `~1.05M` of these.** |
| 3 | **`5.37%`** | **In-dispatch `FastCtx` call/return** (`try_fast_call_or_resolved` `2.31%`, `try_fast_call_local` `1.25%`, `try_fast_return` `0.97%`, `push_owned_borrowed_args` `0.84%`) | `25.59M` fast calls in Dev10; `43.4%` in `recursive_call_tree`, `14.2%` in `hash-map` |
| 4 | **`4.37%`** | **Captured-cell & local slow paths** (`try_captured_cell_load` `1.21%`, `Vm::load_local_slow` `0.80%`, `try_fast_clear_local` `0.74%`, `try_store_local_slow` `0.67%`, `try_captured_cell_load_slow` `0.62%`, plus `_cold`/`read_captured_number_cold`) | **`12.54%` in `diff/compare`**, `6.22%` in `graphlib/paths`, `18.23%` in `top_level_function_call`, `9.06%` in `recursive_call_tree` |
| 5 | **`3.79%`** | **Unconditional `SizeClassAllocator` + macOS TLS (`tlv_get_addr`)** (`Pool::with(allocate)` `2.11%`, `Pool::with(release)` `0.68%`, `tlv_get_addr` `0.51%`, `GlobalAlloc` wrappers `0.49%`) | **`33.71M` block allocs + `33.71M` frees** in Dev10 (`diff 7.00%` / `9.29M`, `moment 4.86%` / `8.71M`, `immutable 4.70%` / `3.80M`, `graphlib 4.20%`, `meriyah 4.13%`) |
| 6 | `2.86%` | Out-of-line named property helpers (`try_fast_get_method_named` `1.31%`, `try_fast_set_named` `1.00%`, `try_fast_get_named_same_reg` `0.85%`, `CacheData::get_slow_into` `0.73%`) | `matter-js` (`same_reg 7.16%`, `set_named 4.93%`), `diff` (`get_slow_into 3.57%`), `moment` (`get_slow_into 2.49%`, `get_method 2.31%`), `js-yaml` (`get_method 3.45%`) |
| 7 | `1.39%` | Out-of-line binary / compare slow paths (`try_binary_slow` `0.56%`, `try_compare_jump_false_general` `0.43%`, `eval_binary_without_env` `0.40%`) | `lodash` (`eval_binary_without_env 2.53%`, `try_binary_slow 1.36%`), `immutable`, `js-yaml`; **directly targeted by S15.0** |
| 8 | `1.00%` | `run_frame_dispatch::<true>` (`0.60%`) + `Vm::dispatch::<true>` (`0.40%`) | `papaparse/csv` (`7.54%` in `<true>`!), `bitops-bitwise-and` (`35.92%` in `<true>`!) |
| 9 | `0.92%` | Computed property slow paths (`try_fast_get_prop` `0.52%`, `try_fast_set_prop` `0.40%`) | Low on Dev10 (`big.js 2.36%`, `matter-js 1.18%`), **massive on External TypedArrays (`gaussian-blur 38.9%`!)** |
| 10 | `0.69%` | `try_fast_global_op` | `moment 1.97%`, `immutable 1.17%`, `diff 1.16%`, **`bitops-bitwise-and 40.78%`**, **`top_level_function_call 22.27%`**, `209.6M` global ops in External |

### 3.2 Unconditional Global-Allocator Breakdown (`alloc-counters` + `sample`)

Every allocation in `crates/qjs-cli/src/allocator.rs` unconditionally calls `POOL.with` (compiling to macOS dynamic TLS `tlv_get_addr`) and every free unconditionally calls `POOL.with` + `(*page).owner.load(Ordering::Acquire) == pool.thread_id()` regardless of `--features agents`:

- **Dev10**: `33,710,895` block allocs / `33,708,525` frees -> **`3.79%` mean active CPU** (range `0.79%` in `matter-js` to **`7.00%` in `diff/compare`** at `9.29M` blocks and `4.86%` in `moment/dates` at `8.71M` blocks).
- **External**: `date-format-tofte 3.09%` (`436k` blocks), `hash-map 2.27%` (`914k` blocks), `gaussian-blur 0.85%` (`738k` blocks).
- **Broad+Sentinel**: `0.00%–0.18%` (`20k–31k` startup blocks only).

---

## 4. Slow-Path Root Causes Feeding the Stage 17 Opportunity Queue

1. **Non-numeric captured `Binary`/`Compare`, primitive `Add` string concat, and `Instanceof` materializations (S15.0 — Rank 1)**: `try_binary_slow`, `try_binary_const_slow`, `try_compare_jump_false_general`, and `try_compare_const_jump_false_general` bail to `Vm::dispatch` on `as_number() == None`, triggering `~1.05M` fast-frame materializations in Dev10 (`lodash`, `immutable`, `js-yaml`, `moment`, `graphlib`, `big.js`). Already measured `Dev10 0.9721i/0.9854w` (`p1: 0.9712i/0.9834w`) with a byte-identical dispatch loop (`14,766 B / 3,461 insns`, `9036552e`); its Stage 15 single-layout failures (`Ext14 1.0017i/1.0011w`, `Broad+Sent13 1.0015i/1.0041w`, `Extra3 1.0000i/1.0150w`, `hetero 1.0000i/1.0048w`, `global_read 1.0319w`) all sat at flat instructions (`1.0000..1.0017i`), matching correlated single-layout placement drift.
2. **Repeated `TypedArray` + `ArrayBuffer` borrows per element access (Rank 2 — NEW discovery)**: In `crates/qjs-runtime/src/typed_array/element.rs`, `integer_indexed_value` (`L271`) performs 4 `ObjectRef` borrows, 3 `Rc<ObjectRef>` buffer clones/drops, and 3 `ArrayBuffer` borrows per read; `try_set_integer_indexed_primitive_element` (`L346`) performs 6 `ObjectRef` borrows, 4 `Rc<ObjectRef>` clones/drops, and 4 `ArrayBuffer` borrows per write. Drives **`38.9%` active CPU in `jetstream3/gaussian-blur`** (`1,065 ms`, `1.3957×` NG) and hits 6 heavy External benchmarks (`gaussian-blur`, `stanford-crypto-aes`, `audio-{beat-detection,dft,fft,oscillator}`).
3. **`GlobalBindingCache` `RefCell` traffic + `BindingBoundary` `SLOW = true` traps (Rank 3 — NEW discovery)**:
   - `GlobalBindingCache::try_store` (`global_binding_cache.rs:567`) has no `Cell` fast fields, unconditionally taking `self.state.borrow()` + `cell.publish_object_number` (`RefCell::borrow_mut`) on every global store.
   - `GlobalBindingCache::populate_load` (`global_binding_cache.rs:395`) leaves `fast_layout_id = 0` for `var` bindings (`RealmCell`), forcing every `LoadGlobal` / `local_global_caches` read of a global `var` through `self.state.borrow()` + `BindingCell::copy_value_into`.
   - Global-scope sloppy assignments (`bitops-bitwise-and`, `math-partial-sums`) trigger `reference_hooks` -> `run_frame_dispatch::<true>` (`SLOW = true`) and execute `BindingBoundary` on `23%–24%` of all ops (`1.80M` in `bitops-bitwise-and`, `762k` in `math-partial-sums`, `4.68M` in `gaussian-blur`, `2.29M` in `diff/compare`).
4. **Unconditional `SizeClassAllocator` TLS + atomic owner check (Rank 4 — Candidate 3 rewritten)**: `3.79%` mean Dev10 active CPU (`7.00%` `diff`, `4.86%` `moment`, `4.70%` `immutable`). Must be addressed at library level inside `!Send` `qjs-runtime` (`Runtime`/`GcHeap` hot slab), not in `qjs-cli` and with zero global mutable state.
5. **Local/captured slow paths in `inline_data.rs` (Rank 5 — NEW discovery)**: `try_fast_clear_local` (`inline_data.rs:1605`) zeroes `active_mut.fast_local_flags = 0` on every `ClearLocal`; `read_captured_number_inline` (`L839`) passes `check_indexed_fallback = false`, sending indexed cell reads to `#[cold] read_captured_number_cold`; and non-received local-promoted cells miss `warm_captured_cell_core` (`L278`) into `#[cold] try_captured_cell_load_cold`. Together these consume **`12.54%` active CPU in `diff/compare`**, `6.22%` in `graphlib/paths`, and `18.23%` in `broad/top_level_function_call`.

---

## 5. Candidate-Pool Pruning Summary (Dropped Items)

- **Stage 15 S15.2 (`Number` prototype / `Function.prototype.call` / `Object.prototype.toString`)**: Dropped. Stage 15 receipts (`T077-exec-core-stage15.md` §7.2) show S15.2 did **not** keep `run_frame_dispatch::<false>` unchanged (`+58` insns: `3,470 -> 3,528`), delivered only `-0.48%` Dev10 instructions, and regressed wall across every lane (`Dev 1.0017w/1.0056w`, `Ext 1.0022w/1.0052w`, `Broad+Sent 1.0080w/1.0152w`).
- **S16.0 §7.5 items 2–5 & period-1/period-*k* widening**: Items 2–4 and 5 (`withhold_cost` for `Add`/`Sub`/`Mul`) are **already closed** on `b4aaa565`. Period-1 (`op_a == op_b`) remains an open question in both directions (per `branch_diversity.rs` header), with zero measured headroom on `b4aaa565` (all 7 non-call Broad/Sentinel cases are already `< 1.00×` NG or instruction-bound, with `heterogeneous_property_read = 0.8646×` NG at `IPC 18.96`).
- **Dense `ArrayData` + unified inline `same_reg` `GetPropNamed` (reverted S16.2)**: Dropped. Fresh `b4aaa565` `sample` stacks show dense array helpers `< 0.25%` Dev10 mean (`matter-js` and `big.js` are already `< 1.00×` NG) and `try_fast_get_named_same_reg` `0.85%` Dev10 mean (mostly `matter-js 7.16%`), whereas Stage 16 S16.2-r1 proved inlining `same_reg` without `black_box(active)` hurts register pressure.
- **`plan.cell_slots` / independent `verify_static_local_flags`**: Dropped (proof debt, `0%` speed headroom; soundness gap already closed by Stage 15 Lead Decision 2 `595fc963`).
- **`pin_dispatch_regs` on non-x86_64**: Dropped (already a safe no-op outside `x86_64`, `aarch64` `objdump` keeps `regs`/`pc` in callee-saved `x20`/`x26`, formal/held-out runs on `x86_64`).
