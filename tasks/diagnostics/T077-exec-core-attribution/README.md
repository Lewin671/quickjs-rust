# T077 Execution-Core Attribution & Staged Cutover Plan (Phase 1)

## 1. Provenance & Method

- **Measured revision**: `427b8714644533a8e4c28bcabc39770d9e560986` (`427b8714`), exact canonical release binary built via `qjs_build_revision` (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Binary identity**: `SHA-256 = 651063c1aebdf6b0461d03f86611be855b4d7958ab0d1d27e4ea66cd1e4a9354` (6,279,692 bytes), `rustc 1.95.0 (59807616e 2026-04-14)`.
- **Host**: iMac (`Intel(R) Core(TM) i7-10700 CPU @ 2.90GHz`, x86_64, 32 KiB L1i, macOS 12.6 `21.6.0`).
- **iMac job IDs**:
  - `20261201T183145Z-t077-exec-core-profile-r2` (exit 0, 93 s; all 16 profiles, receipts, symbols, disassemblies, and hardware instruction counts).
  - `20261201T175758Z-t077-exec-core-profile` (exit 1 after 6 s — aborted on `ProcessResult.wall_ns` typo before any sampling; replaced by `-r2`).
- **Fetched raw receipts & artifacts**: `outputs/imac-bench/20261201T183145Z-t077-exec-core-profile-r2/out/` (contains `samples/*.sample`, `receipts/*/receipt.json`, `symbols-427b8714.json`, `symbols-60e5e818.json`, `disasm/*.asm`, `profile-index.json`). Machine-readable parsed summary beside this report: `tasks/diagnostics/T077-exec-core-attribution/summary.json`.
- **Sampling & conservation method**: macOS `/usr/bin/sample <pid> 30 1 -mayDie -file <out>` at 1 ms interval. Because `qjs-cli` runs the engine on the spawned 16 MiB `qjs-main` thread while `com.apple.main-thread` blocks in `pthread_join`, every profile is parsed strictly over the `qjs-main` call tree. Self samples are computed as `node.count - sum(child.count)` and verified to conserve 100.00% of `qjs-main` samples on every case (27,937 total samples across the 10 development cases). Inclusive fractions deduplicate recursive self-ancestors and are never summed across symbols.
- **Supplemental deterministic counts**: local `cargo build --release -p qjs-cli --features perf-counters` at `427b8714` (deterministic op/call/IC/boundary counts only; zero local timing). Held-out benchmarks were never read, run, or profiled.
- **Reference 3-block preview**: `outputs/imac-bench/20261201T160059Z-t083-end-to-end-r2-b3/out/bundle/` (`39dd829f` vs `396450db` and NG: dev 2.65× NG, external 1.70× NG) and `outputs/imac-bench/20261201T160058Z-t083-vm-gap-s4-r2-b3/out/bundle/` (`39dd829f` vs `60e5e818`: T083 preview regressions on `bitops-bitwise-and` 1.377×, `property_dynamic_read` 1.306×, `empty_loop` 1.202×).

---

## 2. Self-Time Attribution (Development Lane + Regressions + Diagnostics)

### 2.1 Bucket Share per Case (% of `qjs-main` Self Samples; rows sum to 100.0%)

| Case | Samples | Dispatch Body | Call/Return/ Frame | Named Prop IC | Keyed/ Array | Value Clone/Drop | String Ops | Builtins/ Natives | Alloc | GC/ Weak | Parser/ Compile | Other* |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `dev/lodash/transform` | 1,746 | 28.4 | 28.8 | 3.3 | 3.3 | 6.7 | 0.3 | 1.1 | 4.4 | 0.8 | 1.2 | 21.6 |
| `dev/meriyah/parse` | 1,914 | 28.1 | 15.7 | 19.0 | 2.1 | 6.5 | 0.4 | 2.5 | 5.3 | 4.1 | 0.4 | 16.0 |
| `dev/immutable/persistent` | 2,520 | 30.1 | 26.9 | 8.2 | 2.9 | 8.5 | 0.6 | 1.2 | 5.7 | 0.6 | 0.3 | 15.0 |
| `dev/moment/dates` | 7,196 | 23.1 | 18.2 | 20.2 | 0.9 | 6.8 | 1.4 | 10.1 | 4.9 | 0.2 | 0.1 | 14.1 |
| `dev/diff/compare` | 3,295 | 26.0 | 9.3 | 18.8 | 3.2 | 6.3 | 2.9 | 4.1 | 8.1 | 0.1 | 0.0 | 21.2 |
| `dev/papaparse/csv` | 2,450 | 9.5 | 7.6 | 10.9 | 1.3 | 3.8 | **24.2** | **24.4** | 5.0 | 0.9 | 0.0 | 12.4 |
| `dev/js-yaml/document` | 2,507 | 35.1 | 18.8 | 9.3 | 0.4 | 6.0 | 1.9 | 14.5 | 2.9 | 0.2 | 0.0 | 10.9 |
| `dev/big.js/arith` | 2,271 | **55.1** | 0.6 | 1.5 | **23.8** | 8.1 | 0.3 | 0.4 | 1.0 | 0.0 | 0.0 | 9.2 |
| `dev/matter-js/simulate` | 3,170 | **62.3** | 2.9 | **21.4** | 4.9 | 5.5 | 0.2 | 0.6 | 0.4 | 0.0 | 0.2 | 1.7 |
| `dev/graphlib/paths` | 868 | 25.0 | 16.5 | 15.4 | 6.3 | 6.5 | 1.7 | 1.3 | 5.9 | 0.8 | 0.0 | 20.6 |
| **Dev Equal-Weight Mean** | **27,937** | **32.3%** | **14.5%** | **12.8%** | **4.9%** | **6.5%** | **3.4%** | **6.0%** | **4.4%** | **0.8%** | **0.2%** | **14.3%** |
| **Dev Pooled** | **27,937** | **31.8%** | **14.3%** | **14.5%** | **4.1%** | **6.5%** | **3.2%** | **7.0%** | **4.4%** | **0.6%** | **0.2%** | **13.6%** |
| `ss/bitops-bitwise-and` (1×) | 122 | 18.9 | 0.0 | 0.0 | 0.0 | 1.6 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 79.5 |
| `ss/bitops-bitwise-and#x20` | 2,822 | 29.6 | 0.0 | 0.0 | 0.0 | 2.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **67.6** |
| `broad/property_dynamic_read` | 2,106 | 31.0 | 0.0 | 12.3 | 20.8 | 9.6 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | **26.3** |
| `broad/empty_loop` | 1,885 | **99.9** | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.1 |
| `broad/plain_function_call` | 1,921 | 39.8 | **56.8** | 0.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 2.4 |
| `broad/property_read` | 2,044 | **71.3** | 0.0 | **24.6** | 0.0 | 4.1 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |

\* **Exact sub-breakdown of `Other` across the 10 development cases** (14.27% equal-weight mean / 13.60% pooled):
1. **Out-of-line bindings / cells / globals** (`5.03%` mean / `4.46%` pooled): `try_captured_cell_load` (1.73% pooled), `store_local_slow` (0.46%), `clear_local` (0.41% — 2.46% of `diff/compare`), `try_read_captured_number` (0.26%), `load_local_slow` (0.26%), `DynamicBindings::cell` (0.25%), `eval_load_local_op` (0.16%), `op_store_local` (0.14%).
2. **Out-of-line VM arithmetic / compare / unary ops** (`4.36%` mean / `4.45%` pooled): `eval_binary_values_with_fused_target` (0.83%), `op_unary` (0.69%), `op_binary` (0.38%), `op_compare_local_const_jump_false` (0.37%), `op_binary_locals` (0.30%), `op_binary_local_const` (0.27%), `Value::eq` (0.26%), `eval_binary_without_env` (0.22%), `eval_binary` (0.19%), `try_binary_locals_slow` (0.14%), `typeof_value` (0.13%), `abstract_eq` (0.12%).
3. **Out-of-line `run_general_op` / `run_rare_op` dispatch routers** (`1.83%` mean / `1.68%` pooled): driven by `FunctionPrologueEnd` (on every JS call), `ToPropertyKeyForAccess` (`4.45%` of `big.js/arith` in `run_rare_op` alone!), and `ClearLocal` (`diff/compare`).
4. **True miscellaneous** (`3.05%` mean / `3.01%` pooled): tail of >200 symbols, largest single symbol `ObjectRef::write_or_create_data_key_impl` (0.12%).

**Top `Builtins/Natives` families (7.0% pooled / 6.0% mean across 10 dev cases)**:
- **RegExp matcher/exec/test**: `4.93%` pooled (`FirstMatcher::match_pattern` 1.48%, `match_group_once_to` 0.89%, `atom_end` 0.86%, `SimpleAtom::step` 0.21%, `simple_atom_matcher` 0.21%, `PreparedRegexp::match_input` 0.20%, etc. — concentrated in `papaparse/csv` ~20%, `moment/dates` ~6.5%, `js-yaml/document` ~6%).
- **Fast-native dispatch trampoline** (`eval_fast_native_in_place`, `try_fast_native_slice_call`, `try_fast_global_native_call`): `1.09%` pooled.
- **`Array.prototype` builtins** (`some`, `sort`, `slice`, `push`, etc.): `0.26%` pooled (note: `Array.prototype.sort` callback overhead lands in `call_return_frame_setup` via `nested_vm_constructions`).
- **`Map`/`Set` builtins**: `0.19%`; **`Object` builtins**: `0.16%`; **`Date` builtins**: `0.13%`; **`Symbol` (`well_known_symbol`)**: `0.10%`; **abstract conversions (`to_number_with_env`, etc.)**: `0.09%`; **other (Math/JSON/etc.)**: `0.07%`.

### 2.2 Top 15 Symbols Overall (10 Development Cases, Ranked by Equal-Weight Mean Self%)

> Note (`docs/performance-knowledge.md`): **Inclusive % overlaps across caller/callee pairs and must not be added.** Only Self % partitions total execution time.

| Rank | Symbol | Self Mean % | Self Pooled % | Self Samples | Incl Mean % | Bucket |
|---:|---|---:|---:|---:|---:|---|
| 1 | `Vm::dispatch::<false>` | **31.83%** | 31.39% | 8,769 | 94.55% | Dispatch Body |
| 2 | `NamedTarget::load_matched_shared_data` | **3.60%** | 3.64% | 1,017 | 4.04% | Named Prop IC |
| 3 | `<Value as Clone>::clone` | **3.13%** | 3.05% | 853 | 3.13% | Value Clone/Drop |
| 4 | `drop_in_place::<Value>` | **3.05%** | 3.14% | 878 | 3.05% | Value Clone/Drop |
| 5 | `core::str::converts::from_utf8` | **2.65%** | 2.46% | 687 | 2.65% | String Ops (74.5%) / Named IC (16.8%) |
| 6 | `_platform_memmove$VARIANT$Haswell` | **2.57%** | 2.62% | 733 | 2.57% | Call/Frame (89.7% of symbol!) |
| 7 | `Vm::try_fast_get_prop` | **2.33%** | 1.97% | 550 | 3.68% | Keyed/Array |
| 8 | `Vm::try_fast_direct_leaf_call` | **2.15%** | 2.24% | 625 | 4.57% | Call/Frame |
| 9 | `Vm::try_captured_cell_load` | **1.64%** | 1.73% | 482 | 2.23% | Other (Bindings/Cells) |
| 10 | `LocalKey::<allocator::Pool>::with::<allocate>` | **1.63%** | 1.66% | 464 | 1.87% | Allocation |
| 11 | `Vm::enter_function_body` | **1.36%** | 1.43% | 399 | 1.39% | Call/Frame (`FunctionPrologueEnd`) |
| 12 | `FirstMatcher::match_pattern` | **1.27%** | 1.48% | 414 | 3.73% | Builtins (RegExp) |
| 13 | `Vm::execute_borrowed_callee_action` | **1.04%** | 0.98% | 273 | 1.90% | Call/Frame |
| 14 | `Vm::try_fast_call_local` | **0.99%** | 0.95% | 266 | 3.50% | Call/Frame |
| 15 | `Vm::run_rare_op` | **0.95%** | 0.89% | 249 | 4.12% | Other (Rare Dispatch Router) |

---

## 3. Deterministic `perf-counters` Evidence (10 Development Cases = 1.436B Ops)

| Metric | Aggregate (10 Dev) | Share / Rate | Key Outliers |
|---|---:|---|---|
| `executed_ops` | 1,436,025,174 | 100.0% | `big.js` 351.4M, `matter-js` 293.9M, `moment` 173.2M |
| `dispatched_local_binding_ops` + `stack_ops` | 399.0M + 116.9M | **35.9% of all ops** | `big.js` 50.1%, `immutable` 36.1%, `lodash` 34.6% |
| `dispatched_general_ops` | 104,271,195 | **7.3% of all ops** | `diff` 28.5M (17.5%), `big.js` 26.5M (7.6%), `meriyah` 10.7M (14.0%) |
| `ordinary_call_attempts` (`direct_leaf` / `generic`) | 29,298,761 | **98.25% direct leaf** (28.79M / 0.51M) | `moment` 7.76M, `immutable` 5.43M, `lodash` 4.96M |
| `nested_vm_constructions` | **1,503,299** | 5.1% of JS calls! | `lodash` 562.5K (`Array.sort`), `immutable` 362.3K, `meriyah` 134.0K, `matter-js` 120.3K |
| `local_slot_pool_requests` | 29,298,771 | 1.00 / JS call | Every leaf call takes + resizes + recycles a `Vec<Value>` |
| `binding_boundary_events` vs `scope_changes` | 13,974,416 vs 91,373 | **99.35% no-ops!** | **0 scope changes in 7/10 dev cases**; `diff` 6.61M (56.7K chg), `meriyah` 2.46M (8 chg!) |
| `ic_object_hits` vs `ic_object_misses` | 120.64M vs 16.88M | **12.3% overall miss rate** | **`moment/dates`: 15.34M misses (48.3% miss rate!)**; `meriyah`: 1.24M (18.3%) |
| Non-Object IC hits (`fn` + `str` + `arr`) | 9.55M | 7.3% of IC hits | `moment` 3.35M, `js-yaml` 2.33M, `papaparse` 1.62M |
| `native_calls` | 16,145,682 | — | `moment` 6.18M, `papaparse` 2.91M, `js-yaml` 2.82M |

---

## 4. Hypothesis Verification & Unexpected Findings

### Hypothesis 1 (Calls / Frames): **STRONGLY CONFIRMED**
- `call_return_frame_setup` is **14.5% equal-weight mean** of the development lane (28.8% `lodash`, 26.9% `immutable`, 18.8% `js-yaml`, 18.2% `moment`, 16.5% `graphlib`, 15.7% `meriyah`) and **56.8% self** on `broad/plain_function_call` (3.20× NG).
- **Exact machine-code proof (`disasm/10-try_fast_call_local.asm`, `disasm/02-b0_.asm`)**: `size_of::<FrameState>() == 288` bytes (`0x120`), `size_of::<SuspendedFrame<InlineFrame>>() == 304` bytes (`0x130`). Every call executes `rep movsq` (104 B) + two `288 B` `memcpy`s; every return executes a `304 B` `memcpy` + `drop_in_place::<FrameState>` + `288 B` `memcpy` = **~1,168 B of frame copying per call/return**.
- **89.7%** of all `_platform_memmove$VARIANT$Haswell` samples in the development lane (2.30% of total dev time, 9.94% of `plain_function_call`) come directly from these frame copies!
- **93.3%** of all `Vec<Value>::resize` samples (0.60% of dev time) come from `LocalRegPool::take` / `GeneralPool::take_registers` resizing recycled register vectors across callees of differing `num_registers` (and 9.1% of all `drop_in_place::<Value>` comes from `Vec<Value>::resize`!).
- Every single one of the 29.3M JS calls executes `RegOp::FunctionPrologueEnd` -> `run_general_op` -> `#[cold] run_rare_op` -> `enter_function_body` (1.36% self in `enter_function_body` alone + ~1.0% in `run_general_op`/`run_rare_op` = **~2.3% of dev**, **5.32% of `plain_function_call`**), doing zero semantic work for >98% of functions!
- **Additional call cost discovered**: **1.50M `nested_vm_constructions`** from native callbacks (`Array.prototype.sort` in `lodash`, `forEach`/`map`/getters in `immutable`/`meriyah`/`matter-js`) bypass `Vm::callers` and construct a fresh `Vm` on every callback.

### Hypothesis 2 (Dispatch / Register Access): **STRONGLY CONFIRMED — COMPOUNDED BY 40.9 KiB L1i & REGISTER-SPILL CLIFF**
- `Vm::dispatch::<false>` is **31.83% equal-weight mean** (62.3% `matter-js`, 55.1% `big.js`, 99.95% `empty_loop`, 71.3% `property_read`).
- **Symbol-size & assembly proof (`symbols-427b8714.json`, `disasm/02-b0_.asm`)**:
  - `Vm<InlineFrame>::dispatch::<false>` is **40,880 bytes** (9,296 x86_64 instructions), **exceeding Intel i7-10700's 32 KiB L1i cache**.
  - Because `Vm<F>` is monomorphized across `InlineFrame` and `Box<FrameState>` × `{SLOW=false, SLOW=true}`, there are **four copies totaling 165,296 bytes** (`40.9 KB + 41.4 KB + 40.7 KB + 42.3 KB`)!
  - `Vm::dispatch::<false>` allocates a **1,016-byte stack frame** (`subq $1016, %rsp`). On **every single instruction fetch** (`+323..+383`), LLVM reloads `code.len` (`-1000(%rbp)`) and `code.ptr` (`-1008(%rbp)`), and spills the fetched 12 B `RegInst` to `-56(%rbp)` and `-64(%rbp)`.
  - Every local op reloads `self` (`-48(%rbp)`), loads 128-bit `fast_read_locals`/`fast_assign_locals` masks, reloads `self.current.regs.{ptr,len}`, bounds-checks, and on backedges polls `stack_policy.poll_interrupt()`. On `empty_loop`, 3 `RegInst`s retire **168.3 x86_64 instructions/iteration** (**56 x86_64 instructions per RegInst**!).

### Hypothesis 3 (Lowering): **CONFIRMED WITH HIGH-PAYOFF SPECIFICS**
- **35.9%** of all 1.436B executed ops in the development lane are pure register shuffling (`399.0M` local load/store/assign + `116.9M` `Dup`/`ClearReg`; **50.1%** in `big.js/arith`).
- `broad/property_read` executes **12 RegInsts/iter** (`3` per `checksum += object.a`: `LoadLocal`, `GetPropNamed`, `Binary`) because `reg_lower.rs` only fuses `LoadLocal+LoadLocal+Binary` and `LoadLocal+Const+Binary`, never `LoadLocal+<expr>+Binary`.
- **Additional lowering wastes discovered**:
  - `big.js/arith` executes **26.5M `ToPropertyKeyForAccess`** (from `c[i] += ...` compound subscript assignments), routed into `#[cold] run_rare_op` (**6.4% of `big.js/arith`**!).
  - `diff/compare` executes `ClearLocal` inside loops through `#[cold] run_rare_op` (**4.2% of `diff/compare`**!).
  - **14.0M `BindingBoundary`** ops execute across dev with a **99.35% no-op rate** (0 scope changes in 7/10 dev cases), and force top-level scripts like `bitops-bitwise-and` onto `dispatch::<true>` with 6 `BindingBoundary` ops/iter.

### Hypothesis 4 (Value / Object Representation): **PARTIALLY CONFIRMED / NUANCED**
- **Confirmed**: `Value::clone` (3.13% mean) + `drop_in_place::<Value>` (3.05% mean) + teardown = **6.5% equal-weight mean** across all 10 dev cases. Moving 16-byte `Option<Value>` across out-of-line boundaries also triggers heavy stack traffic.
- **Refuted as a near-term priority**: The specific non-Object IC cost (`fast_get_named_non_object`) is only **0.51% equal-weight mean / 0.58% pooled** (9.55M hits vs 120.6M ordinary `Object` hits).
- **What actually dominates named-property cost (7× larger than non-Object ICs)**:
  1. **`NamedTarget::load_matched_shared_data` (#2 symbol overall: 3.60% mean, 18.0% `matter-js`, 24.6% `broad/property_read`)**: Despite `#[inline(always)]`, `self.with_store(|s| ...)` compiles to an **out-of-line closure call** wrapped in `RefCell::borrow()` inc/dec + `sret` return to `-592(%rbp)`, followed by **two redundant stack-to-stack unaligned copies** (`-592 -> -160 -> -248`, `disasm/02-b0_.asm:+19073..+19230`)!
  2. **Megamorphic IC misses**: `moment/dates` has **15.34M `ic_object_misses` (48.3% miss rate)** and `meriyah/parse` has **1.24M (18.3%)**; once a site passes 4 shapes (`Entries::Mega`), every read falls into `op_get_prop_named` (8.20% incl in `moment`) -> `read_key_slow` (6.25% incl) -> `probe_js` -> `probe_slot`.
- Note: 64-bit QuickJS-NG also uses a **16-byte `JSValue`** (`JS_TAG_INT` + uniform RC header), confirming that 16-byte `Value` is **not** the primary reason for the 2.65× gap.

### Unexpected Finding #5 (Not in H1–H4): **$O(N^2)$ `from_utf8` in `String.prototype.indexOf` (`papaparse/csv` 22.1%)**
- `core::str::converts::from_utf8` is the **#5 hottest symbol across the entire development lane** (`2.65%` equal-weight mean / `2.46%` pooled; **22.08% self time in `papaparse/csv`**!).
- **74.5%** of all `from_utf8` samples come from `crates/qjs-runtime/src/string/prototype/search/units.rs:70`: `input.as_ascii()` runs full-string `std::str::from_utf8` from byte `0..len` on every `indexOf(needle, start)` call over a large Latin-1 haystack. Another **16.8%** comes from `AtomDomain::find_js_string` / `virtual_index_property_js` / `NamedTarget::probe_js`.

---

## 5. Attribution of the Three T083 Preview Regressions (`427b8714` vs `60e5e818`)

| Case | T083 Preview Wall (`39dd829f`/`60e5e818`) | Retired Insns (`60e5e818` -> `427b8714`) | Root Cause (100% Confirmed) |
|---|---:|---:|---|
| `sunspider-1.0/bitops-bitwise-and` | **1.377×** (7.94× NG) | 1.499B -> 2.187B (**+45.9%**) | T083 fused `LoadGlobal; LoadLocal i; Binary(&)` into `RegOp::BinaryGlobal`. Its `#[inline(never)] try_binary_global` calls `try_read_captured_number(1)` on top-level `var i`, which **fails 100% of iterations** because `has_global_binding_root()` disables `indexed_cell_slots` and `fast_read_locals`! Every iteration falls through to `op_binary_global` (**38.1% incl**) -> `load_local_slow` + `DynamicBindings::cell` + `memcmp`. Compounded by `SLOW=true` (`dispatch::<true>` 29.6%), 16 RegInsts/iter, and 6 `BindingBoundary`/iter. |
| `broad/property_dynamic_read` | **1.306×** (2.15× NG) | 26.25B -> 31.35B (**+19.4%**) | T083 fused `LoadLocal o; LoadLocal k; GetProp` (`flags=0x03`) and marked `try_fast_get_prop` `#[inline(never)]` handling **only `Value::Number` keys**. On string keys (`object[first]`), `try_fast_get_prop` fails 100% (`5.89%` self), falling into `op_get_prop` (`14.86%` self / `60.45%` incl), which calls `eval_load_local_op` **twice** (`26.31%` self!) cloning+dropping both `object` and `key` (`9.64%` clone+drop) on every read. |
| `broad/empty_loop` | **1.202×** (1.55× NG) | 32.25B -> 33.65B (**+4.3%**) | `99.95%` of samples are in `Vm::dispatch::<false>` (40.9 KiB > 32 KiB L1i, 1,016 B stack frame). T083 added `&reg_code.local_global_caches` to `try_update_local_number` (+7 x86_64 insns/iter = +4.3%) and shifted loop codegen/placement inside the 40.9 KiB dispatch body (hot `CompareLocalsJumpFalse` arm at `+21,218` bytes from loop header `+320`). |

---

## 6. Staged Execution-Core Plan (Ordered by Expected Whole-Program Payoff)

Ordering follows two criteria: (1) immediate zero-risk bugfixes/elisions first so baseline is clean, then (2) structural cutovers ordered by target surface × capture ratio on the development and external lanes. Every stage deletes the code it replaces (zero dual paths, zero fallback to old paths at stage exit).

### Stage 0 — Immediate T083 Regression Repair, Latin-1 Byte Search, and Prologue/Rare-Op Elision
- **Scope**:
  - `crates/qjs-runtime/src/string/prototype/search/units.rs` (search `Latin1(&[u8])` slices directly with byte two-way/memmem; never call `as_ascii()`/`from_utf8` in `find`/`rfind`).
  - `crates/qjs-runtime/src/bytecode/{compiler_function.rs, reg_lower.rs, vm.rs, vm/rare_ops.rs, vm/inline_data.rs, vm/prop_ops.rs, vm/general_ops.rs}`:
    - Omit `RegOp::FunctionPrologueEnd` at compile/lowering time when `!is_generator && !is_async && !creates_capturing_closures && arguments_body_copy.is_none() && param_var_target == body_var_target`.
    - Handle `RegOp::ToPropertyKeyForAccess` numeric fast path and `RegOp::ClearLocal` authoritative fast path without bouncing through `#[cold] run_rare_op`.
    - Fix `try_binary_global` (support global-root `local_global_caches[rhs_idx]` so `var i` hits inline) and `op_get_prop` / `try_fast_get_prop` (borrow authoritative local `object` and string `key` without `eval_load_local_op` cloning).
- **Deleted**: `input.as_ascii()` calls in `units::find`/`rfind`; redundant `FunctionPrologueEnd` emission on non-splitting leaf/ordinary functions; dead double-cloning path in `op_get_prop`.
- **Invariants kept**: Exact UTF-16 code-unit indexing/search semantics; generator/async `stop_at_prologue` pause; parameter-expression/body `variable_target` split and `arguments_body_copy`; TDZ & eval binding authority (`QJS_VERIFY_BINDINGS` / `QJS_FORCE_EVAL_EXPOSURE`).
- **Expected payoff (arithmetic)**:
  - `units::find` `from_utf8` removal: eliminates ~21% of `papaparse/csv` -> **~2.3% dev geomean**.
  - Eliding no-op `FunctionPrologueEnd`: eliminates `enter_function_body` (1.36% mean) + ~60% of `run_general_op`/`run_rare_op` on 28.8M leaf calls (~1.0%) -> **~2.2% dev geomean** (~5.5% `plain_function_call`).
  - `ToPropertyKeyForAccess` + `ClearLocal` fast paths: recovers ~5% on `big.js/arith`, ~3% on `diff/compare` -> **~0.8% dev geomean**.
  - T083 fixes: recovers `bitops-bitwise-and` (~1.38× -> ~1.0× or faster) and `property_dynamic_read` (~1.31× -> ~0.95×).
  - **Stage 0 total**: **~5.0–6.5% dev geomean** (2.65× -> ~2.49× NG) and **~2–4% external geomean**.
- **Main risks**: Splitting parameter/body variable scopes in sloppy eval (must keep `FunctionPrologueEnd` whenever `binding_plan.has_split_parameters` or `eval` can observe param vs body scope); `ToPropertyKeyForAccess` non-index numbers (negative/NaN/fractional must still coerce to string).
- **Verification**: `cargo test -p qjs-runtime`, Test262 `language/expressions/assignment`, `language/statements/for`, `built-ins/String/prototype/indexOf`, `language/eval-code`, `QJS_VERIFY_BINDINGS=1 QJS_FORCE_EVAL_EXPOSURE=1`, `compare-qjs.sh`, `check.sh`, iMac formal/triage screen.

### Stage 1 — Contiguous Register Stack + 64-Byte `FrameHeader` Cutover (`frame_bank.rs` -> `Vm`)
- **Scope**:
  - `crates/qjs-runtime/src/bytecode/{frame_bank.rs, vm.rs, frame_stack.rs, frame_pool.rs, frame_owner.rs, vm_call.rs, vm_call_fast.rs, vm_frame_init.rs, vm_generator.rs, vm_bindings.rs, vm_binding_debug.rs, frame_program.rs}`
  - `crates/qjs-runtime/src/context/{activation.rs, call_owner.rs}` (lazy activation materialization via `FrameHeader::service: FrameContext`, only when exposed).
- **Architecture**:
  - Wire `FrameStorage` (`registers: Vec<Value>`, `frames: Vec<FrameHeader>` — 64 B each) directly into `Vm`.
  - **Argument windows**: Caller evaluates arguments into `regs[call_base..call_base + argc]` at top of its frame; callee's register window starts directly at `callee_base` (overlapping/moving in place with zero `Vec<Value>` take/resize/recycle and zero `FrameState` 288 B `mem::replace`!).
  - **Hot slice binding (T021 lesson)**: Bind `let mut regs: &mut [Value] = &mut self.storage.registers[base..base + width]` once per non-reentrant dispatch segment; hot addressing is `regs[r]`, NEVER `storage.registers[base + r]`. End the slice borrow before call push/growth; rebind on return.
  - **Suspendable frames**: Statically known generators/async/TLA functions own a boxed `SuspendedExecution` record from entry (never living on the contiguous inline stack).
  - **De-monomorphize `Vm<F>`**: Remove the `F: VmFrame<'a>` generic parameter so `Vm::dispatch` has 2 instantiations (`SLOW=false/true`) instead of 4 (immediately halving dispatch code size from 165 KB -> ~82 KB!).
  - **Eliminate per-entry `FrameBytecode::clone()` and `verify_binding_authority()`**: Root/frame code owners live in `FrameHeader::program: Option<Rc<Bytecode>>`; derive `FrameProgramView` by borrow without bumping `Rc<Bytecode>` refcount on every call/return! Gate `verify_binding_authority()` strictly on `#[cfg(debug_assertions)]` (or a single cold branch when `binding_debug.verifying()`).
- **Deleted**: `Vm::callers: Vec<SuspendedFrame<F>>`, `LocalRegPool`, `InlineFrame`/`VmFrame` trait monomorphization, per-call 288 B `FrameState` construction/swapping for ordinary synchronous calls, `#![allow(dead_code)]` on `frame_bank.rs`.
- **Invariants kept**:
  - Binding model (`docs/design/env-model-rewrite.md`): cells/ScopeLeases/closures/mapped arguments own independent `Rc`s and NEVER point into `FrameStorage::registers`.
  - Generator/async suspension (`docs/design/generator-suspension.md`): boxed from entry; yield/await detaches box cleanly.
  - Native re-entry (`NativeBoundary` in `docs/design/core-rebuild-execution.md`): detach/borrow caller slice safely across native->JS callbacks without holding a live `&mut FrameStorage` borrow across JS.
  - Direct `eval` & `with`: materialize `ActivationContext` lazily from `FrameHeader::service` on first exposure; keep `QJS_POISON_RELEASED_SCOPES` / `QJS_POISON_RELEASED_ACTIVATIONS`.
  - Stack depth guards: `StackPolicy::max_js_frames` + native stack anchor; qualify with `tasks/diagnostics/T077-s3a-depth-probe.py` in debug & release on the default CLI thread stack.
- **Expected payoff (arithmetic)**:
  - `call_return_frame_setup` is **14.5% equal-weight mean** of dev (28.8% `lodash`, 26.9% `immutable`, 18.8% `js-yaml`, 18.2% `moment`, 16.5% `graphlib`, 15.7% `meriyah`; 56.8% `plain_function_call`).
  - Removing 1,168 B/call `memmove` (2.3% dev), `LocalRegPool` + `Vec::resize` (0.6% + 0.3% drop), `FrameState`/`ActivationContext`/`BorrowedCalleeAction` construction & drop (~3.5%), `FrameBytecode` Rc churn, and argument copying removes **~55–65%** of non-callback call overhead -> **~7–10% dev geomean** (~15–20% on `lodash`/`immutable`/`js-yaml`/`moment`/`controlflow-recursive`/`hash-map`; ~35–45% on broad call micros!).
- **Main risks**: T021-style register-base reload regressions if LLVM fails to keep `regs: &mut [Value]` in a register across call/cold paths (mitigate by inspecting x86_64 disassembly of `Vm::dispatch::<false>` before timing!); abrupt unwind (`throw`) must clear written ranges across popped `FrameHeader`s; `clear_written` must never leave stale `Rc` values alive in pooled `FrameStorage`.
- **Verification**: Complete `T077-s3a-depth-probe.py` (debug + release), `QJS_VERIFY_BINDINGS=1 QJS_FORCE_EVAL_EXPOSURE=1 QJS_POISON_RELEASED_ACTIVATIONS=1`, full `cargo test -p qjs-runtime`, `compare-qjs.sh`, `check.sh`, full `--exact --all` Test262, and x86_64 disassembly audit of `Vm::dispatch::<false>`.

### Stage 2 — Dispatch Loop Slimming (L1i Fit, Zero Fetch Spills, Mask Elision, Inline Keyed/Non-Number Fast Paths)
- **Scope**: `crates/qjs-runtime/src/bytecode/{vm.rs, vm/inline_data.rs, vm/general_ops.rs, reg_code.rs, frame_bank.rs}`, `crates/qjs-runtime/src/stack_policy.rs`.
- **Architecture**:
  - **Shrink `Vm::dispatch::<false>` from 40,880 B -> <= 18–20 KiB** (fits cleanly inside Intel i7-10700's 32 KiB L1i + DSB) and cut its stack frame from **1,016 B -> <= 192 B** so `code.ptr`, `code.len`, `regs.ptr`, `regs.len`, and `pc` stay in x86_64 registers with **zero per-instruction stack spills**:
    - Outline cold/multi-branch sub-cases out of hot match arms (`SetPropNamed` non-mono/fused flags, `Call`/`CallResolved` fallback staging, slow global/captured branches) into small `#[inline(never)]` helpers.
    - Unify duplicate `CompareLocalsJumpFalse` / `CompareLocalConstJumpFalse` / `CompareJumpFalse` jump-backedge tails.
  - **Eliminate per-op `u128` mask tests on leaf/authoritative frames**: When a `FrameHeader` has `ALL_LOCALS_FAST` (no captured/TDZ/eval/with slots — true for the vast majority of leaf functions and hot inner loops, verified at frame entry and cleared on any promotion), local reads/writes index `regs[slot]` directly without loading/shifting 128-bit `fast_read_locals`/`fast_assign_locals` masks!
  - **Amortize backedge interrupt check**: Maintain a local `u16` countdown (e.g. poll `stack_policy.poll_interrupt()` every 256 backedges, or 1 single-byte flag check when no interrupt callback is installed — zero call overhead on the 99.99% case while keeping bounded interrupt latency!).
  - **Inline tiny dense-array keyed read/write + non-number `===`/`!==`/`!` fast paths**:
    - Bring dense `Array` integer-index hit out of `#[inline(never)] try_fast_get_prop` (`2.33%` mean, **13.4% of `big.js/arith`**!) and `try_fast_set_prop` (**4.6% of `big.js/arith`**!) into a lean inlineable fast path (or compact specialized helper).
    - Handle `!bool`/`!undefined`/`!null`/`!object` and `===`/`!==` on `Undefined`/`Null`/`Boolean` inline in `Unary`/`Compare*JumpFalse`, removing the `op_unary` (`0.69%`) and `op_compare_local_const_jump_false` (`0.37%`) cold exits.
- **Deleted**: Per-instruction `self.current.regs` reloads; redundant per-op 128-bit mask checks on `ALL_LOCALS_FAST` frames; bloated inline fallback code inside `dispatch::<false>` match arms.
- **Invariants kept**: Exact TDZ/const-assign/captured-cell enforcement (any frame with uninitialized TDZ locals, const locals, or captured slots clears `ALL_LOCALS_FAST` or uses the mask); exact interrupt hook responsiveness (`RuntimeOptions` interrupt tests); safe Rust slice bounds checks (no `unsafe` raw pointers unless separately measured later).
- **Expected payoff (arithmetic)**:
  - Target surface: `dispatch_loop_body` (32.3%) + `keyed_array_access` (4.9%) + `vm_ool_arith_cmp_unary` (4.4%) = **41.6% equal-weight mean of dev** (and 79% of `big.js/arith`, 67% of `matter-js/simulate`, 99.95% of `empty_loop`).
  - Fitting `dispatch::<false>` into L1i, removing per-fetch stack spills (`-1008/-1000/-64/-56(%rbp)`), eliminating `u128` mask ops, amortizing interrupt poll, and inlining dense-array + primitive-compare fast paths cuts this 41.6% surface by **~25–33%** -> **~10–14% dev geomean** and **~15–22% external geomean** (`empty_loop` ~1.54× -> ~1.0× NG; `big.js/arith` -20–25%!).
- **Main risks**: LLVM codegen sensitivity ("dispatch loop sits on a codegen cliff", `docs/performance-knowledge.md`); verify symbol size (<= 20 KiB), stack frame (<= 192 B), and hot-arm assembly after every change, and re-pin `hot-functions-x86_64.order` at stage end.
- **Verification**: Disassembly audit (`objdump -d`), `empty_loop`/`local_read`/`big.js`/`matter-js` instruction-count checks, interrupt-hook tests, full `check.sh` + `compare-qjs.sh` + complete `--exact --all` Test262.

### Stage 3 — Named-Property IC Flattening (Inlined Direct Shared Load + Megamorphic Shape×Atom Cache)
- **Scope**: `crates/qjs-runtime/src/bytecode/{named_property_cache.rs, named_property_cache/stores.rs, vm/inline_data.rs}`, `crates/qjs-runtime/src/value/{named.rs, object/mod.rs, layout/mod.rs, layout/value_slots.rs}`, `crates/qjs-runtime/src/property/atom.rs`.
- **Architecture**:
  - **Eliminate out-of-line `NamedTarget::load_matched_shared_data::{closure}` + triple stack copy**:
    - On the hot `Value::Object(receiver)` path, bypass the `NamedTarget` enum and closure entirely with a tiny `#[inline(always)]` `ObjectRef::load_shared_slot(&self, version: LayoutVersion, slot: u32) -> Option<Value>` (writing directly into `regs[dst]` via out-param or direct return without `Option<Value>` triple stack shuffles).
    - Evaluate storing the object's shared `LayoutId` (`Cell<u32>`) beside the `RefCell<NamedStore>` (or checking shape version without full `NamedStore` wrapper overhead) so IC version checks are a single integer compare before touching slots.
  - **Bounded per-`AtomDomain` / per-realm megamorphic shape×atom cache**:
    - Direct-mapped 1,024-entry table keyed by `hash(layout_id, atom_id) -> (layout_id, atom_id, slot, flags)` checked on `Entries::Mega` (and polymorphic miss) before calling `NamedStore::probe_slot` / `AtomDomain::find`. Invalidated automatically by `LayoutId` immutability (shared layouts never mutate in place!).
  - **Direct Latin-1 atom lookup**: Remove `from_utf8` validation in `AtomDomain::find_js_string`, `NamedTarget::probe_js`, and `ObjectRef::virtual_index_property_js` (0.42% of dev).
- **Deleted**: Out-of-line closure indirection for `ObjectRef` mono-shared reads; `Entries::Mega` uncached fallback straight to full generic lookup; `from_utf8` calls on Latin-1 property-name paths.
- **Invariants kept**: Prototype-sensitive layout identity (`docs/design/core-rebuild-objects.md`); accessor/exotic/TypedArray/Symbol-primitive guards; bounded cache memory; lease-safe key recycling (never retain strong receiver or heap constant in megamorphic table).
- **Expected payoff (arithmetic)**:
  - Target surface: `named_property_ic` = **12.8% equal-weight mean / 14.5% pooled** (21.4% `matter-js`, 20.2% `moment`, 19.0% `meriyah`, 18.8% `diff`, 15.4% `graphlib`; 24.6% `property_read`).
  - Inlining `load_matched_shared_data` + removing sret copies saves ~60–75% of its 3.60% mean (~2.4% dev, ~12% `matter-js`, ~22% `property_read`).
  - Megamorphic shape×atom cache cuts 15.34M `moment/dates` + 1.24M `meriyah/parse` IC misses by ~55–70% (~3.0–4.5% dev mean, ~8–11% `moment/dates` & `meriyah/parse`).
  - Direct Latin-1 atom lookup saves ~0.4%.
  - **Stage 3 total**: **~5.5–7.5% dev geomean** and **~3–5% external geomean**.
- **Main risks**: Stale megamorphic entries after `LayoutId` recycling or dictionary-mode transition (restrict megamorphic cache strictly to immutable shared own-data layouts with live `LayoutId` epoch check, mirroring `SharedOwnPoly`).
- **Verification**: IC-off differential tests, `QJS_VERIFY_IC=1` debug probes, Test262 `language/expressions/property-accessors`, `built-ins/Object`, `built-ins/Proxy`, `check.sh`, `compare-qjs.sh`, complete `--exact --all` Test262.

### Stage 4 — Register-IR Lowering & Data-Flow Cleanup (Operand Source Resolution + Compile-Time `BindingBoundary` Elision)
- **Scope**: `crates/qjs-runtime/src/bytecode/{reg_lower.rs, reg_lower/single_op.rs, compiler*.rs, binding_boundaries.rs, reference_plan.rs}`.
- **Architecture**:
  - **General operand-source resolution in `reg_lower.rs`**: Replace ad-hoc triple pattern matching with a basic-block value-tracking pass over the transient stack `Op` stream. When a stack slot was pushed by `LoadLocal(s)` and no intervening instruction can write `s`, consumer ops (`Binary`, `CompareJumpFalse`, `GetPropNamed`, `GetProp`, `SetPropNamed`, `SetProp`, `Call`, `Return`) read `s` directly instead of materializing a temp copy (`LoadLocal` + `ClearReg`), and dead `Dup`/`ClearReg` pairs are elided.
    - Example: `s += o.a` drops from 3 RegInsts (`LoadLocal s`, `GetPropNamed o.a`, `Binary Add`) to 2 (`GetPropNamed o.a`, `BinaryLocalReg Add s, t0 -> s`).
  - **Compile-time `BindingBoundary` elision**: Omit `RegOp::BindingBoundary` instructions whenever the enclosing scope/body has no `eval`, no `with`, no TDZ capture boundary, and statically provable reference admission (turning 13.9M no-op `BindingBoundary` dispatches in dev -> ~0, and letting top-level `bitops-bitwise-and` run on `dispatch::<false>` instead of `dispatch::<true>`!).
- **Deleted**: Ad-hoc special-case peephole matchers superseded by general operand-source resolution; redundant no-op `BindingBoundary` instructions in static bodies.
- **Invariants kept**: Exact JS left-to-right evaluation order (never bypass a `LoadLocal` across any instruction that could mutate the slot via assignment, call, getter, coercion, or closure); exact TDZ/eval/with checkpoint PC map (`docs/design/env-model-checkpoints.md`); verifier enforces operand bounds and CFG join depths.
- **Expected payoff (arithmetic)**:
  - Removing 30–40% of `LoadLocal` (246.7M) + `Dup`/`ClearReg` (116.9M) eliminates **~10–14% of all executed RegInsts** across the 1.436B-op dev corpus, reducing remaining `dispatch_loop_body` + `Value::clone`/`drop` proportionally -> **~5–8% dev geomean** and **~8–15% external geomean** (`bitops-bitwise-and` drops from 16 -> ~6–7 RegInsts/iter on `dispatch::<false>`, ~2–3× speedup!).
- **Main risks**: Aliasing/re-evaluation hazard if a local is modified between its original `LoadLocal` and consumer (e.g. `x + (x = 2)` or `x + f()` where `f` mutates captured `x`). Rule: conservatively materialize `LoadLocal` to a temp whenever the local is written or may be aliased/captured before consumption; never allow coercion helpers to `mem::replace` a local register directly.
- **Verification**: Differential tests for evaluation order (`a + (a = 2)`, `a + obj.valueOf()`, captured mutation during RHS), `reg_lower` verifier tests, `QJS_VERIFY_BINDINGS=1`, Test262 `language/expressions/*` + `language/eval-code`, `check.sh`, `compare-qjs.sh`, complete `--exact --all` Test262.

### Stage 5 — Shared-Stack Native Callbacks + `Int32` Evaluation
- **5a — Reusing `FrameStorage` across native→JS callbacks**:
  - **Scope**: `crates/qjs-runtime/src/function/call.rs`, `crates/qjs-runtime/src/bytecode/{vm.rs, frame_bank.rs, vm_call.rs}`.
  - **What**: Eliminate the **1.50M `nested_vm_constructions`** (`lodash` 562K, `immutable` 362K, `meriyah` 134K, `matter-js` 120K, `papaparse` 91K, `moment` 86K) by pushing callback frames onto a pooled/re-entrant `FrameStorage` via `NativeBoundary` instead of constructing a fresh `Vm` + `FrameState` + `LocalRegPool` per callback.
  - **Payoff**: **~2–4% dev geomean** (~6–10% on `lodash/transform` and `immutable/persistent`).
- **5b — Safe `Value::Int32(i32)` variant (conditional on post-Stage-4 re-profile)**:
  - **Scope**: `crates/qjs-runtime/src/value/mod.rs`, `value/access.rs`, `bytecode/{vm/inline_data.rs, vm_props.rs}`, `operations.rs`.
  - **What**: Add `Value::Int32(i32)` inside the existing safe 16-byte `Value` enum (12 -> 13 variants, still 16 bytes, zero `unsafe`), matching QuickJS-NG's `JS_TAG_INT` for integer loops, bitwise ops (`&`, `|`, `^`, `<<`, `>>`, `>>>`), and dense array indexing without `f64` round-trips.
  - **Payoff**: Re-profile after Stage 4 before committing; expected **~4–8% dev** and **~12–20% external** (especially `big.js/arith`, `bitops-*`, `crypto-*`, `access-*`).

### Cumulative Payoff Projection (Multiplicative)

| Stage | Est. Dev Ratio (vs prev) | Est. Cumulative Dev vs NG | Primary Target |
|---|---:|---:|---|
| Baseline (`427b8714` preview) | — | ~2.65× | — |
| Stage 0 (T083 fixes + Latin-1 `find` + prologue/rare elision) | ~0.94× | ~2.49× | `papaparse`, `big.js`, `diff`, `bitops`, `prop_dyn` |
| Stage 1 (Contiguous `FrameStorage` + 64B `FrameHeader` + de-mono) | ~0.91× | ~2.26× | `lodash`, `immutable`, `js-yaml`, `moment`, `graphlib`, calls |
| Stage 2 (Dispatch <=20 KiB L1i + zero spills + mask/array/cmp inline) | ~0.88× | ~1.99× | `matter-js`, `big.js`, `empty_loop`, all dev/external |
| Stage 3 (Inlined `ObjectRef` shared load + megamorphic IC cache) | ~0.93× | ~1.85× | `matter-js`, `moment`, `meriyah`, `diff`, `property_read` |
| Stage 4 (General operand-source lowering + `BindingBoundary` elision) | ~0.93× | ~1.72× | All dev/external (`-10–14%` executed ops) |
| Stage 5 (Re-entrant native callbacks + optional `Value::Int32`) | ~0.92× | ~1.58× | `lodash`, `immutable`, `big.js`, `bitops`/`crypto` |

*(Conservative arithmetic estimates; real multiplicative effect depends on L1i/branch-predictor interactions and must be validated at each stage via formal 30-block + held-out iMac comparisons.)*

---

## 7. Explicitly NOT Recommended (and Why)

1. **8-byte NaN-boxed / `unsafe` custom-header `Value` (T077 S5) now**:
   - `Value::clone` + `drop_in_place::<Value>` is **6.5% equal-weight mean** of dev. QuickJS-NG itself uses a **16-byte `JSValue`** on 64-bit platforms and is still 2.65× faster — proving 16B `Value` is not the bottleneck. S5 is 8–12 weeks of `unsafe` crate-wide churn for a bounded ceiling (< 6%). Re-evaluate only after Stages 0–4 bring dev below ~1.5× NG.
2. **Unifying `Array`/`Function`/`Map`/`Set` into `Value::Object` to eliminate `fast_get_named_non_object`**:
   - Profile refutes this: `fast_get_named_non_object` is only **0.51% equal-weight mean** (0.58% pooled). Merging `ArrayRef` into `ObjectRef` risks adding an indirection to dense array indexing (`keyed_array_access` = 4.9% mean, 23.8% of `big.js/arith`) for < 0.5% upside.
3. **Re-introducing auxiliary tier executors (`typed_loop`, `numeric_plan`, `compact_fn`, `virtual_object`)**:
   - Violates the T077/T078 single-VM architecture and reintroduces dual-path bugs and admission/handback overhead. All wins above come from the single `RegCode` VM.
4. **Shrinking or pooling `FrameState` in place**:
   - T021 already proved rearranging/pooling `FrameState` in place is neutral or negative. Stage 1 deletes `FrameState` from ordinary synchronous calls outright via `FrameStorage` + 64B `FrameHeader`.
5. **Unchecked raw-pointer register indexing (`get_unchecked`) before measuring safe slice binding**:
   - Explicitly deferred by `docs/design/core-rebuild-execution.md`. Bind `regs: &mut [Value]` safely first in Stage 1–2 and measure remaining bounds-check cost in disassembly before considering any `unsafe`.
6. **Mixing RegExp engine optimization into execution-core stages**:
   - RegExp matching is **4.93% pooled** of dev (`papaparse`, `moment`, `js-yaml`), completely orthogonal to VM frames/dispatch/ICs. Track it as a separate safe-Rust RegExp unit, never via FFI/PCRE.

---

## 8. Open Questions for the Architect (Lead)

1. **Stage 0 bundling vs separate PRs**: Should Stage 0 (`units::find` Latin-1 byte search, T083 regression fixes, `FunctionPrologueEnd` elision, `ToPropertyKeyForAccess`/`ClearLocal` fast paths) land as one clean pre-cutover commit before Stage 1, or should Stage 0 be split into two smaller commits (T083+string fix, then prologue/rare elision)?
2. **Stage 1 vs Stage 2 sequencing**: De-monomorphizing `Vm<F>` and binding `regs: &mut [Value]` happens naturally during Stage 1 (`FrameStorage` cutover), while aggressive dispatch-arm slimming (`<= 20 KiB`) + `ALL_LOCALS_FAST` + interrupt-countdown amortization is Stage 2. Does the lead prefer keeping Stage 1 strictly scoped to the `FrameStorage`/`FrameHeader` cutover (targeting clean neutrality or immediate 7–10% call win) and Stage 2 as the dedicated L1i/dispatch slimming payer?
3. **Interrupt-poll cadence in Stage 2**: Is an amortized backedge countdown (e.g., poll `StackPolicy::poll_interrupt()` every 256 backedges, or a single `Cell<bool>` fast-check when no interrupt callback is installed) acceptable under `RuntimeOptions` embedder interrupt contracts?
4. **Megamorphic IC table scope in Stage 3**: Should the bounded 1,024-entry `(LayoutId, AtomId) -> (slot, flags)` megamorphic table live on `AtomDomain` (shared across realms in a `RuntimeGroup`) or per `Realm`? (Because `LayoutId` is unique per `AtomDomain` and immutable for shared layouts, `AtomDomain` makes cross-realm shapes safe with zero extra guards.)
5. **Formal 30-block baseline**: Note that `20261201T175042Z-t077-post-t083-baseline-b30` completed (`done 0`) on the iMac right before our profiling job — should Stage 0/1 target `427b8714` against that newly sealed 30-block baseline?
