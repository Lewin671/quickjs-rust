# T077 Execution-Core Stage 17 — Out-of-Line Slow-Path Elimination & Library-Level Allocation Fast Paths (Frozen Proposal)

- **Status**: **Approved with lead amendments** (see §0); **S17.3 deferred to Stage 18 by lead decision**. Stage 17 scope is **S17.0 → S17.1 → S17.2 → S17.4 → S17.5** (**zero new `unsafe`**, **`+0 B` `run_frame_dispatch::<false>`** across the entire stage).
- **Frozen source base**: `b4aaa565914acee4413b20a288436b897eecda84` (`main` after Stage 16 merge; formal 30-block vs Stage 15: Development `0.9979` / `1.2718×` NG, External layout-averaged median `0.9964` / formal `0.9986` / `0.9075×` NG, Broad+Sentinel `0.9767`, 86-case Portfolio `0.9906`, Held-out `0.9966` wall at `1.0004` instructions).
- **Working branch**: `agent/t077-exec-core-s17/agy` (branched cleanly from `b4aaa565914acee4413b20a288436b897eecda84`; do not merge `main` unless directed).
- **Fresh attribution**: [tasks/diagnostics/T077-stage17-attribution/README.md](../diagnostics/T077-stage17-attribution/README.md) ([summary.json](../diagnostics/T077-stage17-attribution/summary.json)), from iMac jobs `20261209T065409Z-t077-s17-attr-r2` (Part A1 ASM-only feature diff) and `20261209T070040Z-t077-s17-attr-r3` (Part A2 7-pair NG gap + active-CPU `sample` stacks + `QJS_ALLOC_COUNTERS`) plus local 86-case `perf-counters` sweep on `b4aaa565`.

---

## 0. Lead Amendments (Recorded Before First Runtime Commit)

1. **Scope cut — S17.3 deferred to Stage 18**: S17.3 (library-level hot slab inside `qjs-runtime`, targeting unconditional `3.79%` Dev10 `SizeClassAllocator` TLS/owner overhead) is **deferred to Stage 18 by lead decision**. It is the only sub-step that may introduce `unsafe` and requires Miri strict-provenance + tree-borrows, ASan release, Cycle-GC sweep integration, and a per-case RSS gate; decoupling it keeps Stage 17 strictly zero-`unsafe` and `+0 B` dispatch (**S17.0 → S17.1 → S17.2 → S17.4 → S17.5**). Attribution and the rewritten candidate stay recorded here; Job 2 is dropped for Stage 17.
2. **S15.0 revert characterization corrected**: Stage 15 S15.0-r1 (`9036552e`) vs `963d59b9` had three lane aggregates above threshold (`Ext14 1.0017i/1.0011w`, `Broad+Sent13 1.0015i/1.0041w`, `Extra3 1.0000i/1.0150w`, `hetero 1.0000i/1.0048w`, `global_read 1.0319w`) alongside `Dev10 0.9721i/0.9854w` on a byte-identical dispatch loop (`14,766 B / 3,461 insns`). Every adverse figure sits at flat instructions (`1.0000..1.0017i`), matching correlated single-layout placement drift across lanes.
3. **Job 1 (`t077-s170-xlayout-screen`) expanded to all failed lanes**: Must re-screen **Dev10 + Ext14 + Broad+Sent13 + Extra3** (all 40 screen cases, including all 8 non-call cases) on the same 4-layout cross-layout median + `ASM_SUMMARY`.
4. **Development IPC gap recorded as strategic fact**: `1.2710×` NG wall at `1.1303×` NG instructions puts our Development IPC at `0.889×` NG (`~11%` below QuickJS-NG); instruction removal alone cannot close Development, so every sub-step reports wall and instructions separately.
5. **Factual & boundary fixes**: §6 enumerates **8** non-call cases (not 7); `compare-qjs` on `b4aaa565` is **`352/352`** (not `351/351`); S17.2 explicitly enforces the protected environment/binding model boundary (`docs/design/env-model-rewrite.md`: slot-indexed locals + shared upvalue cells, never per-call name-keyed snapshots).

---

## 1. Strategic Thesis From Fresh `b4aaa565` Attribution

Post-Stage-16 `main` (`b4aaa565`) sits at **`1.2710×` NG wall (`1.1303×` insns)** on Development, **`0.9075×` NG** on External (with concentrated `1.30×–2.93×` gaps on global-op and TypedArray cases), and **`0.8646×–0.9934×` NG** on 7 of 8 non-call Broad/Sentinel cases (`property_write 1.1987×`; `top_level_function_call 2.4452×`, `recursive_call_tree 1.2702×`).

Three structural facts from the fresh `b4aaa565` attribution govern Stage 17:

1. **Development IPC is `~11%` below QuickJS-NG (`1.1303 / 1.2710 = 0.889×` NG IPC)**: We execute `13%` more instructions than QuickJS-NG on Development and retire them `11%` less efficiently. Instruction removal alone cannot close the Development gap, and a sub-step that cuts instructions while costing IPC can come out behind in wall time. Every sub-step therefore reports **wall and instructions separately**, and wall time (on cross-layout medians for non-call cases and External) carries the gate.
2. **All five largest remaining gaps live strictly OUTSIDE `run_frame_dispatch::<false>`**:
   - Fast-frame materializations + outer-dispatch bounces (`7.14%` active Dev10 CPU; `4.72M` events / `8.91M` frames) — directly attacked by Stage 15's already-proven **S15.0** (`-2.8%i / -1.5%w` Dev10, `+0 B` dispatch), whose Stage 15 single-layout failures (`Ext14 1.0017i/1.0011w`, `Broad+Sent13 1.0015i/1.0041w`, `Extra3 1.0000i/1.0150w`, `global_read 1.0319w`) all occurred at flat instruction ratios (`1.0000..1.0017i`), consistent with correlated single-layout placement drift.
   - Repeated `TypedArray` + `ArrayBuffer` borrows per element access (**`38.9%` active CPU in `jetstream3/gaussian-blur`**, `1,065 ms`, `1.3957×` NG; plus 5 other heavy External TypedArray benchmarks).
   - `GlobalBindingCache` `RefCell` traffic + `BindingBoundary` `SLOW = true` traps (**`40.8%` `try_fast_global_op` + `35.9%` `run_frame_dispatch::<true>` in `bitops-bitwise-and`** `2.9319×` NG; **`25%` global ops + `24%` `BindingBoundary` in `math-partial-sums`** `1.8019×` NG; **`22.3%` `try_fast_global_op` in `top_level_function_call`** `2.4452×` NG; `209.6M` global ops in External).
   - **Unconditional** global-allocator cross-thread safety (`POOL.with` -> macOS `tlv_get_addr` on every alloc/free + `(*page).owner.load(Acquire)` on every free) — **not** `--features agents` (settled as zero-cost via Part A1 ASM-diff) — costing **`3.79%` mean active Dev10 CPU** across `33.71M` block allocs/frees (`diff 7.00%`, `moment 4.86%`, `immutable 4.70%`). **Deferred to Stage 18 by lead decision** so its `unsafe`/Miri/ASan/Cycle-GC/RSS audit does not gate Stage 17's zero-`unsafe` wins.
   - Local/captured slow-path leaks in `inline_data.rs` (`try_fast_clear_local` zeroing `fast_local_flags = 0`, `read_captured_number_inline` bypassing indexed cells into `#[cold]`, non-received local cells missing `warm_captured_cell_core`), costing **`12.54%` active CPU in `diff/compare`**, `6.22%` in `graphlib/paths`, and `18.23%` in `top_level_function_call`.
3. **Keeping `run_frame_dispatch::<false>` byte-identical (`+0 B`, `3,470 insns`, `subq 152 B`, `rbp 253`, `pbc 0`) and adding zero new `unsafe` across the entire stage** avoids register-spilling regressions, PHR branch-history regressions, and allocator-audit coupling while attacking the top Dev, External, and Broad bottlenecks.

---

## 2. Ordered Sub-Steps, Exact Slow Paths, and Measured Headroom

Execute strictly in order **S17.0 → S17.1 → S17.2 → S17.4 → S17.5** (**S17.3 deferred to Stage 18 by lead decision**). Every performance sub-step preserves byte-identical `run_frame_dispatch::<false>`, introduces **zero new `unsafe`**, reports wall and instructions separately, and is gated on its own screen (with **cross-layout medians** over an even `layout_variants` count for non-call cases and External) before moving on. Each sub-step gets at most **`1 + 1`** (one pass plus one repair round); exhaustion reverts in-branch cleanly.

### S17.0 — Re-Screen & Land Stage 15 S15.0: Out-of-Line Non-Numeric `Binary`/`Add`/`Compare` & Callback-Free `Instanceof` (`+0 B` Dispatch, `0` New `unsafe`)

- **Measured `b4aaa565` headroom**: `7.14%` active Dev10 CPU in materialization/outer-dispatch transitions (`4.72M` events), `eval_binary_without_env` (`2.53%` `lodash`), `try_binary_slow` (`0.56%` Dev10), `try_compare_jump_false_general` (`0.43%` Dev10, `1.59%` `hash-map`). Stage 15 already measured `9036552e` vs `963d59b9` on x86_64 at `Dev10 0.9721i/0.9854w` (`p1: 0.9712i/0.9834w`) with a byte-identical dispatch loop (`14,766 B / 3,461 insns`). Its Stage 15 single-layout screen failed three lane figures (`Ext14 1.0017i/1.0011w`, `Broad+Sent13 1.0015i/1.0041w`, `Extra3 1.0000i/1.0150w`, plus `hetero 1.0000i/1.0048w` and `global_read 1.0319w`), every one at flat instructions (`1.0000..1.0017i`) — the signature of correlated single-layout placement drift across lanes.
- **Specific slow path**: `try_binary_slow`, `try_binary_const_slow`, `try_compare_jump_false_general`, and `try_compare_const_jump_false_general` in `crates/qjs-runtime/src/bytecode/vm/inline_data.rs` bail on `as_number() == None` for captured non-number operands and primitive `Add` string concatenation, forcing `materialize_fast_frames` + `Vm::dispatch`; `Instanceof` materializes on primitive LHS or ordinary callable RHS without custom `@@hasInstance`.
- **Files**: `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `inline_data_binary.rs`, `inline_data_tests.rs`, `crates/qjs-runtime/src/operations.rs`, `crates/qjs-runtime/src/symbol.rs`.
- **Execution plan**:
  1. Cherry-pick `51bd5cb1` + `9036552e` onto `b4aaa565` (auditing and eliminating any numeric-path overhead that contributed to `Ext14 1.0017i` / `Broad+Sent13 1.0015i` in Stage 15 so flat-instruction lanes stay `<= 1.000i`).
  2. Screen on the **4-layout cross-layout median** across **all four screen lanes** (**Dev10 + Ext14 + Broad+Sent13 + Extra3**, including all 8 non-call cases; Job 1 in §7) so every lane S15.0 failed in Stage 15 is directly re-adjudicated.
- **Expected gain**: **Dev10 `-1.5% to -2.0%` wall (`-2.8%` insns)**, **External `~0.998–1.000`**, **Broad+Sentinel `~1.000`** (cross-layout median).

### S17.1 — Single-Borrow Direct `TypedArray` Element Read & Write (`+0 B` Dispatch, `0` New `unsafe`)

- **Measured `b4aaa565` headroom**: **`38.9%` active CPU in `external/jetstream3-js-subset/gaussian-blur`** (`1,065.0 ms`, `1.3957×` NG wall, `1.2437×` NG insns): `typed_array_length_for_buffer_byte_length` (`7.37%`), `set_view_element` (`5.47%`), `try_fast_get_prop` (`4.36%`), `get_view_element` (`4.20%`), `try_fast_set_prop` (`3.67%`), `typed_array_length` (`3.28%`), `buffer_byte_length` (`3.01%`), `read_element` (`2.75%`), `typed_array_buffer_detached` (`2.54%`), `try_set_integer_indexed_primitive_element` (`2.27%`). Also hits `kraken/audio-{beat-detection,dft,fft,oscillator}` and `jetstream3/stanford-crypto-aes` (6 External + 4 Dev bundles).
- **Specific slow path**: In `crates/qjs-runtime/src/typed_array/element.rs`, `integer_indexed_value` (`L271`) borrows `ObjectRef` 4 times, clones/drops `Rc<ObjectRef>` (`buffer`) 3 times, and borrows `ArrayBuffer` 3 times per read; `try_set_integer_indexed_primitive_element` (`L346`) borrows `ObjectRef` 6 times, clones/drops `Rc<ObjectRef>` 4 times, and borrows `ArrayBuffer` 4 times per write.
- **Files**: `crates/qjs-runtime/src/typed_array.rs`, `crates/qjs-runtime/src/typed_array/element.rs`, `crates/qjs-runtime/src/array_buffer.rs`, `crates/qjs-runtime/src/value/object/storage.rs` (read-only `with_typed_array_slots` accessor), `crates/qjs-runtime/src/bytecode/vm/inline_props.rs` (`try_fast_get_prop` / `try_fast_set_prop`, strictly out-of-line).
- **Design**:
  - Replace the multi-borrow helpers inside `integer_indexed_value` and `try_set_integer_indexed_primitive_element` with a single `object.with_typed_array_slots(|slots| ...)` borrowing `slots.buffer_ref()` directly (**0 `Rc` clones**, 1 `ObjectRef` borrow, 1 `ArrayBuffer` borrow), computing effective length once (supporting both fixed-length and length-tracking resizable/shared buffers), checking detached/immutable/bounds once, and reading/writing the typed element bytes directly for all 9 numeric `TypedArray` kinds (delegating BigInt/object coercion and immutable rejection to existing paths with identical observable order of side effects).
- **Expected gain**: **`-20% to -30%` on `gaussian-blur`**, **`-5% to -15%` on `audio-*` / `stanford-crypto-aes`**, **External `-1.0% to -2.0%` wall** (layout-averaged), **Dev10 `~0.998–1.000`**, **Broad+Sentinel `1.000`** (`+0 B` dispatch).

### S17.2 — Fast `GlobalBindingCache` (`var` Slot-Cache + `Cell`-Cached Global Stores) & Elidable `BindingBoundary` Fast Path (`+0 B` `<false>` Dispatch, `0` New `unsafe`)

- **Measured `b4aaa565` headroom**:
  - `external/sunspider-1.0/bitops-bitwise-and` (`2.9319×` NG wall, `2.9681×` NG insns): `40.78%` `try_fast_global_op` + `35.92%` `run_frame_dispatch::<true>` + `1.80M` `binding_boundary_events` (`23.1%` of ops).
  - `external/sunspider-1.0/math-partial-sums` (`1.8019×` NG wall, `1.9263×` NG insns): `25.0%` global ops + `24.0%` `binding_boundary_events` (`762k`).
  - `broad/top_level_function_call` (`2.4452×` NG wall, `2.0377×` NG insns): `22.27%` `try_fast_global_op` + `18.23%` `try_captured_cell_load_{slow,cold}` / `read_captured_number_cold`.
  - `209.6M` External global ops (`141.5M` `imaging-gaussian-blur`, `47.0M` `ai-astar`, `8.2M` `audio-oscillator`, `5.8M` `imaging-darkroom`) + `11.9M` Dev10 global ops (`6.26M` `moment/dates` at `1.97%` active CPU, `2.18M` `immutable` at `1.17%`, `1.44M` `diff` at `1.16%`) + `4.68M` `binding_boundary_events` in `gaussian-blur` and `2.29M` in `diff/compare`.
- **Specific slow paths**:
  1. `GlobalBindingCache::try_store` (`global_binding_cache.rs:567-599`) has no `Cell` fast fields: every store executes `self.state.borrow()` (`RefCell`) + `write_shared_slot_by_id_ref` + `cell.publish_object_number` (`RefCell::borrow_mut` on `BindingCell`).
  2. `GlobalBindingCache::populate_load` (`global_binding_cache.rs:395-404`) leaves `fast_layout_id = 0` for `var` bindings (`RealmCell`), forcing every global `var` read (and `local_global_caches` read in top-level scripts) through `self.state.borrow()` + `BindingCell::copy_value_into`.
  3. Global-scope sloppy-assignment reference checkpoints (`reference_hooks`) keep frames like `bitops-bitwise-and` and `math-partial-sums` in `run_frame_dispatch::<true>` (`SLOW = true`) and run `resolve_frame_creation` + `resolve_frame_scope_cursor` + `try_elide_event_inline` on every `BindingBoundary` even when `!has_binding_scope && active_reference_count == 0` and all events are statically proven elidable on the frame's immutable `AdmissionContext`.
- **Files**: `crates/qjs-runtime/src/bytecode/global_binding_cache.rs`, `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `crates/qjs-runtime/src/bytecode/vm.rs`, `crates/qjs-runtime/src/bytecode/binding_metadata/references.rs` (only out-of-line helpers + frame-entry `must_slow` check; `run_frame_dispatch::<false>` stays byte-identical!).
- **Protected architectural boundary (`docs/design/env-model-rewrite.md`)**: The environment/binding model (slot-indexed locals plus shared upvalue `BindingCell`s) is a protected architectural boundary. S17.2 MUST NOT reintroduce any per-call name-keyed snapshot or name-keyed cache lookup, and MUST preserve slot/shared-cell identity (`BindingCell` synchronization, `local_global_caches` slot indexing, `realm_generation` + `layout_id` + `object_route_is_invalidated()` guards, and mirror-slot clearing). Every cached fast field lives on the existing bytecode-indexed `GlobalBindingCache` slot (`RegCode::global_caches` / `RegCode::local_global_caches`) and proves equivalence to the backing `globalThis` slot + `BindingCell`.
- **Design**:
  1. Populate `fast_layout_id`/`fast_slot_flags` on `GlobalBindingCache` for `ObjectStorage`-backed `var` `RealmCell`s as well as `GlobalObjectProp` (invalidated by `realm_generation` + `layout_id` + `cell.object_route_is_invalidated()`, preserving exact non-writable / accessor / `delete` / lexical-shadowing / `globalThis` mutation semantics).
  2. Add `Cell`-backed store-cache fast fields (`fast_store_realm_addr`, `fast_store_realm_gen`, `fast_store_layout_id`, `fast_store_slot`) on `GlobalBindingCache` for own-shared writable data properties backed by a live `globalThis` slot (skipping `self.state.borrow()` on hot global stores; preserving exact `BindingCell` sync and mirror-slot clearing).
  3. Cache per-frame `all_reference_events_elidable` at frame entry (when `!has_binding_scope && active_reference_count == 0 && !contains_direct_eval && !contains_with` and every reference event in the function elides under its fixed `AdmissionContext`) so pure global-scope loops execute in `run_frame_dispatch::<false>` instead of `<true>` without changing any semantic behavior when `with`/`eval`/getters/proxies are present.
- **Expected gain**: **`bitops-bitwise-and -30% to -50%`**, **`math-partial-sums -15% to -25%`**, **`broad/top_level_function_call -15% to -25%`**, **External `-1.5% to -2.5%`**, **Broad+Sentinel `-1.0% to -2.0%`**, **Dev10 `-0.5% to -1.0%`**.

### S17.3 — Library-Level Single-Threaded Hot Slab Inside `qjs-runtime` (Rewritten Candidate 3 — **Deferred to Stage 18 by Lead Decision**)

- **Status**: **Deferred to Stage 18 by lead decision** (not implemented in Stage 17). Attribution and rewritten candidate are retained here as the Stage 18 starting record.
- **Measured `b4aaa565` headroom**: `33.71M` block allocs + `33.71M` frees across Dev10 costing **`3.79%` mean active Dev10 CPU** (`diff 7.00%` / `9.29M`, `moment 4.86%` / `8.71M`, `immutable 4.70%` / `3.80M`, `graphlib 4.20%`, `meriyah 4.13%`, `papaparse 3.81%`, `js-yaml 3.30%`, `lodash 2.97%`), broken down into `Pool::with(allocate)` `2.11%`, `Pool::with(release)` `0.68%`, `tlv_get_addr` `0.51%`, `GlobalAlloc` wrappers `0.49%`; plus `date-format-tofte 3.09%` and `hash-map 2.27%` in External.
- **Specific slow path**: `crates/qjs-cli/src/allocator.rs` (`allocate` `L567`, `release` `L611`) unconditionally invokes `POOL.with` (macOS `tlv_get_addr`) on every allocation and free plus `(*page).owner.load(Ordering::Acquire) == pool.thread_id()` on every free. Per Stage 16 Amendment 2, **`qjs-cli` stays untouched and zero global mutable state is added**.
- **Stage 18 handoff sketch**: Profile top `qjs-runtime` allocation types locally, then prototype a library-level single-threaded freelist slab owned inside `!Send` `Runtime`/`GcHeap` with its own Miri strict-provenance + tree-borrows, ASan release, Cycle-GC sweep integration, and per-case RSS `<= 1.02×` gate.

### S17.4 — Local & Captured Slow-Path Repair (`try_fast_clear_local`, `read_captured_number_inline`, `warm_captured_cell_core`, `+0 B` Dispatch, `0` New `unsafe`)

- **Measured `b4aaa565` headroom**: **`12.54%` active CPU in `development/diff/compare`** (`try_fast_clear_local 3.83%`, `try_store_local_slow 2.26%`, `read_captured_number_cold 2.21%`, `try_captured_cell_load_cold 2.14%`, `try_captured_cell_load_slow 2.10%`), **`6.22%` in `development/graphlib/paths`** (`try_store_local_slow 3.69%`, `try_fast_clear_local 2.53%`), **`18.23%` in `broad/top_level_function_call`**, and **`9.06%` in `sentinel/recursive_call_tree`** (`try_captured_cell_load`).
- **Specific slow paths**:
  1. `try_fast_clear_local` (`inline_data.rs:1605`) unconditionally writes `active_mut.fast_local_flags = 0`, stripping `FAST_ALL_LOCAL_READS | FAST_ALL_LOCAL_ASSIGNS` for all remaining locals in the function after a single loop-scoped `let` `ClearLocal`.
  2. `read_captured_number_inline` (`inline_data.rs:839`) passes `check_indexed_fallback = false` to `warm_captured_cell`, forcing every indexed captured-cell numeric read through `#[cold] #[inline(never)] read_captured_number_cold`.
  3. `warm_captured_cell_core` (`inline_data.rs:278-287`) rejects non-received locally promoted cells in functions without `READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES`, forcing a 3-hop chain (`try_captured_cell_load` -> `try_captured_cell_load_slow` -> `#[cold] try_captured_cell_load_cold`) on every read in `diff/compare`.
- **Files**: `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `crates/qjs-runtime/src/bytecode/frame_bank.rs` (strictly out-of-line; `+0 B` in `run_frame_dispatch::<false>`).
- **Expected gain**: **`diff/compare -4% to -7%`**, **`graphlib/paths -2% to -4%`**, **Dev10 `-0.6% to -1.2%` wall**, **Broad+Sentinel `-0.5% to -1.0%`**.

### S17.5 — `branch_diversity.rs` Exhaustive `RegOp` Hygiene (Zero-Runtime-Cost, No Measurement Needed)

- **Scope**: Candidate 7 from the Stage 17 brief. Replace `_ => u16::from(inst.flags)` in `executed_path_signature` (`crates/qjs-runtime/src/bytecode/reg_lower/branch_diversity.rs:188`) and `_ => u8::MAX` in `withhold_cost` (`branch_diversity.rs:243`) with exhaustive matches over `RegOp` (or `OpSpec`-delegated predicates), paired with exhaustive `ALL_REG_OPS` unit tests in the shape of `op_spec_jump_target_imm_matches_legacy_ten_op_set`.
- **Verification**: Prove zero stamped-bytecode change and byte-identical release `run_frame_dispatch::<false>` via `objdump` diff; no iMac run needed.

---

## 3. Explicit Exclusions & Dropped Candidate-Pool Items

Every item from the Stage 17 brief's candidate pool was audited against fresh `b4aaa565` evidence; the following are **explicitly dropped**:

1. **Stage 15 S15.2 (`Number` prototype lookup + fast-native `Function.prototype.call` / `Object.prototype.toString`) — DROPPED**: Unlike S15.0 (byte-identical dispatch loop, `-2.8%i / -1.7%w` Dev10), Stage 15 receipts (`tasks/proposals/T077-exec-core-stage15.md` §7.2) show S15.2 (`2d363e89`, `f471dd0e`) grew `run_frame_dispatch::<false>` by `+58` instructions (`3,470 -> 3,528`), delivered only `-0.48%` Dev10 instructions, and regressed wall across every lane (`Dev 1.0017w/1.0056w`, `Ext 1.0022w/1.0052w`, `Broad+Sent 1.0080w/1.0152w`).
2. **S16.0 §7.5 items 2–5 & Period-1 / Period-*k* widening — DROPPED**:
   - Items 2, 3, 4, and **5** (`withhold_cost` for `Add`/`Sub`/`Mul`, verified independently by the lead at `branch_diversity.rs:207-211`) are **already closed** on `b4aaa565`.
   - Period-1 (`op_a == op_b`) remains an unmeasured open question in both directions (consistent with `branch_diversity.rs`'s header; this proposal makes no claim either way). On `b4aaa565`, 7 of 8 non-call Broad/Sentinel cases are already faster than QuickJS-NG (`0.58×–0.99×` NG, `heterogeneous_property_read = 0.8646×` NG at `IPC 18.96`; only `property_write` is `1.1987×` NG at `1.1479×` insns) and no Dev10/External gap exhibits a tight-loop PHR stall. Widening `branch_diversity.rs` has no measured `b4aaa565` headroom and risks re-introducing Stage 16's external arithmetic regressions.
3. **Dense `ArrayData` + Unified Inline `same_reg` `GetPropNamed` (reverted S16.2) — DROPPED**: Fresh `b4aaa565` `sample` stacks show dense array helpers `< 0.25%` Dev10 active CPU (`matter-js` `0.9922×` and `big.js` `0.8809×` are already `< 1.00×` NG) and `try_fast_get_named_same_reg` `0.85%` Dev10 mean (mostly `matter-js 7.16%`). Stage 16 S16.2-r1 proved inlining `same_reg` without `black_box(active)` hurts register pressure and fails non-call gates, while fresh attribution found far larger out-of-line wins (TypedArrays `38.9%` `gaussian-blur`, S15.0 `-2.8%i`, globals `40.8%` `bitops-bitwise-and`, allocator `3.79%` Dev10, local/captured slow paths `12.5%` `diff`).
4. **`plan.cell_slots` / independent `verify_static_local_flags` — DROPPED**: Proof debt only (`0%` speed headroom); Stage 15 Lead Decision 2 (`595fc963`) already closed the soundness gap with the `vm.rs:560` segment-boundary invariant, complete caller enumeration, debug-only `authority_changed_in_segment` tripwire, and class/private/dynamic-scope promotion tests.
5. **`pin_dispatch_regs` on non-x86_64 targets — DROPPED**: Already a clean no-op outside `x86_64` release (`unchecked/mod.rs:1713-1716`), `aarch64` `objdump` already keeps `regs`/`pc` in callee-saved `x20`/`x26`, and formal/held-out runs on `x86_64`.
6. **Original Candidate 3 ("`--features agents` costs the single-threaded core") — CLOSED & REPLACED BY S17.3**: Part A1 ASM-diff (`20261209T065409Z-t077-s17-attr-r2`) proved `Vm::dispatch::<false>` and `Pool::with(allocate/release)` / `GlobalAlloc::dealloc` are code-identical with or without `--features agents`.
7. **Benchmark-specific recognizers / alignment padding / `qjs-cli` global mutable allocator state — EXCLUDED BY RULE**.

---

## 4. `unsafe` Surface & Soundness Invariants

- **Entire Stage 17 (S17.0, S17.1, S17.2, S17.4, S17.5)**: **Zero new `unsafe` code**. Workspace lint `unsafe_code = "deny"` remains untouched in every modified module. (S17.3 — the only candidate that could have introduced `unsafe` — is deferred to Stage 18.)

---

## 5. x86_64 Codegen Proxy Gates & Verification Matrix

### 5.1 x86_64 Codegen Proxy Baseline (`b4aaa565`, `ASM_SUMMARY`)

- `Vm::dispatch::<false>`: `span = 4,048 B`, `insns = 959`, `subq = 376 B`, `rbp = 227`, `pbc = 3`.
- `run_frame_dispatch::<false>`: `span = 14,858 B`, `insns = 3,470`, `subq = 152 B`, `rbp = 253`, `pbc = 0`, `regs_ptr` (`%rbx`) and `pc` (`%r12`) callee-saved.
- **Stage 17 invariant**: Every sub-step **S17.0, S17.1, S17.2, S17.4, S17.5** MUST keep `run_frame_dispatch::<false>` **byte-identical** (or `delta_insns == 0`, `delta_subq == 0`, `delta_rbp == 0`, `pbc == 0`, `regs_ptr`/`pc` callee-saved) to `b4aaa565`. Report `ASM_SUMMARY` on every screen.

### 5.2 Mandatory Verification Matrix

1. **Per sub-step (S17.0, S17.1, S17.2, S17.4, S17.5)**:
   - `./scripts/check-touched.sh --staged --explain`;
   - Focused unit + `compare-qjs` semantic tests covering every edge case:
     - S17.0: captured non-number `===`/`!==`/`==`/`!=`, self-aliased `x === x`, `vm_string_append` unique-buffer reuse + alias COW, primitive `instanceof` (`Fn`, `Proxy`, custom `@@hasInstance`, non-callable `TypeError`);
     - S17.1: all 11 TypedArray kinds (`Uint8/Int8/Uint8Clamped/Uint16/Int16/Uint32/Int32/Float32/Float64/BigInt64/BigUint64`), detached buffer read/write, resizable `ArrayBuffer` (fixed-length & length-tracking shrink/grow), immutable `ArrayBuffer` rejection before coercion, OOB & negative-zero / fractional indices, `valueOf` side effects that detach or resize the buffer mid-write, `SharedArrayBuffer` with `--features agents`;
     - S17.2: `var` vs `let`/`const` vs undeclared sloppy global stores, `delete globalThis.x`, `Object.defineProperty(globalThis, 'x', { writable: false / get / set })`, `with` / direct `eval` shadowing, cross-realm global caches, mirror-slot clearing, `BindingBoundary` reference ordering when getter/setter/Proxy deletes or mutates a binding mid-assignment, slot/shared-cell identity preservation;
     - S17.4: `ClearLocal` inside nested `for (let ...)` loops followed by TDZ reads/writes and closure capture promotion, indexed cell numeric/value reads with slots `0..127`, dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` and `+ QJS_FORCE_EVAL_EXPOSURE=1`);
     - S17.5: exhaustive `ALL_REG_OPS` tests for `executed_path_signature` and `withhold_cost`, `objdump` byte-identity proof on release `run_frame_dispatch::<false>`.
2. **Pre-handoff full verification**:
   - `./scripts/check.sh` (including `portable-value`, `agents`, `perf-counters`, `check-file-size`, `check-context`, Test262 subset);
   - Release & ASan release `./scripts/compare-qjs.sh` (`352/352` on `b4aaa565` + new fixtures);
   - Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked`;
   - Dual debug binding/poisoning stress;
   - Recursion depth probe (`T077-s3a-depth-probe.py`);
   - Complete configured Test262 `--exact --all` + `QJS_AGENTS=1` `Atomics` comparison with zero gaps, zero lost passes, and no new exclusions;
   - Independent review (different model) before merge.

---

## 6. Fixed Stage 17 Gates

- **Stage contract (lead-owned formal & held-out vs `b4aaa565`)**:
  - Development `< 1.000` (formal);
  - **External `< 1.000` on the layout-averaged median** (median of each case's cross-layout median over an even number of `layout_variants` layouts, per Lead Decision 3);
  - Broad+Sentinel `< 1.000` (formal);
  - 86-case Portfolio `< 1.000` (formal);
  - Held-out `< 1.000` (lead-owned, never run/read/profiled by implementer).
- **Per-sub-step screen gates**:
  - Target lane improves in **wall** (`< 1.000`) and instructions (`<= 1.000`), reporting wall and instructions separately; no lane regresses `> 1.003` vs the prior kept sub-step;
  - **All 8 non-call Broad/Sentinel cases (`broad/local_read`, `broad/empty_loop`, `broad/property_read`, `broad/array_dynamic_read`, `broad/branch_arithmetic`, `broad/global_read`, `broad/property_write`, `sentinel/heterogeneous_property_read`) judged on cross-layout median (even variant count, e.g. 4 layouts) `<= 1.010` wall vs `b4aaa565`**;
  - `1 + 1` attempt budget per sub-step (revert in-branch on exhaustion; never silently re-scope).

---

## 7. Approved Pre-Implementation iMac Job

- **Job 1 — S17.0 4-layout cross-layout re-screen (`t077-s170-xlayout-screen`, APPROVED by lead)**: Cherry-pick S15.0 (`51bd5cb1` + `9036552e`, auditing/removing any flat-lane instruction overhead) onto `b4aaa565`, then measure **all four screen lanes (`Dev10` + `Ext14` + `Broad+Sent13` + `Extra3`, 40 cases total including all 8 non-call cases)** across **4 `layout_variants` layouts** (even variant count) vs `b4aaa565` + `ASM_SUMMARY`.
  ```bash
  /Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh run --timing \
    --ref <s170-sha> --with b4aaa565914acee4413b20a288436b897eecda84 \
    --name t077-s170-xlayout-screen -- bash -c '<4-layout cross-layout median screen (Dev10 + Ext14 + Broad+Sent13 + Extra3) + ASM_SUMMARY>'
  ```
- *(Job 2 for S17.3 is dropped — S17.3 is deferred to Stage 18 by lead decision.)*

---

## 8. Implementation Ledger & Screen Receipts

### 8.1 S17.0 (Reverted After `1 + 1` — `8236890`)

- **Pass 1 (`bded47bf`)** — 4-layout screen `20261209T073022Z-t077-s170-xlayout-screen` (`0, 16, 64, 240 B` × 5 pairs × 41 cases vs `b4aaa565`):
  - Lanes (`insns / wall` 4-layout medians): **Dev10 `0.9715 / 0.9833`** (`4/4` layouts win), **Ext14 `1.0015 / 1.0001`**, **Broad+Sent13 `1.0020 / 1.0105`**, **Extra3 `1.0013 / 1.0150`**, **NonCall8 `1.0021 / 1.0112`** (`5/8` > `1.010`).
  - `ASM_SUMMARY`: `Vm::dispatch::<false>` byte-identical (`959/959`, `4,048 B`), `run_frame_dispatch::<false>` same codegen (`3,470/3,470`, `14,858 B`, `subq 152`, `rbp 253`, `pbc 0`), **but** calling 7–8-argument `#[cold]` helpers caused genuine stack-frame spills in the slow helpers: `try_binary_slow` `subq 72->104, rbp 80->141`, `try_binary_const_slow` `subq 40->56, rbp 39->60`, `try_compare_jump_false_general` `subq 56->88, rbp 23->45`. This confirmed S15.0's Stage 15 revert was a mix of genuine slow-helper codegen spills and single-layout placement, not noise alone.
- **Repair 1 (`d3bf4730`)** — packed cold non-number args into 5–6 register pass-by-value calls (`pack_bin_args` `u64` + 8-byte `FrameMeta` by value) and unified `try_compare_jump_false_general` to a single call (`try_binary_slow` `subq 88, rbp 111`; `try_binary_const_slow` `subq 72, rbp 81`; `try_compare_jump_false_general` `subq 56, rbp 37` — improved, not restored to `b4aaa565`).
  - **6-layout screen `20261209T082618Z-t077-s170-r1-xlayout-screen`** (full `layout_variants` offsets `0, 16, 64, 240, 512, 1008 B` × 3 pairs × 41 cases; note these 6 offsets balance `mod 32` 3/3, not `mod 64` [`0, 16, 0, 48, 0, 48`], and sample only a few relative alignment states between differing binary sizes):
    - **Dev10 (10)**: **`0.9721i / 0.9742w`** (`per_layout_w = [0.9744, 0.9695, 0.9769, 0.9716, 0.9825, 0.9744]`, 6/6 win) — PASS.
    - **Ext14 (14)**: **`1.0022i / 0.9978w`** (`[0.9988, 0.9962, 1.0006, 0.9942, 1.0006, 0.9963]`) — wall PASS, insns `+0.22%`.
    - **Broad+Sent13 (13)**: **`1.0022i / 1.0048w`** (`[1.0033, 1.0061, 1.0104, 1.0052, 1.0069, 1.0219]`) — **FAIL `> 1.003`**.
    - **Extra3 (3)**: **`1.0010i / 1.0106w`** (`[1.0178, 1.0069, 1.0150, 0.9968, 1.0148, 0.9866]`) — **FAIL `> 1.003`**.
    - **NonCall8 (8)**: `7/8` PASS (`local_read 0.9974`, `empty_loop 1.0012`, `property_read 1.0022`, `array_dynamic_read 0.9991`, `branch_arithmetic 1.0056`, `property_write 1.0066`, `heterogeneous_property_read 1.0071`), **`broad/global_read` FAIL (`1.0096i / 1.0479w`, `[1.0206, 1.0813]`, 6/6 slower)**.
    - **7 named per-case instruction ratios (pre-committed gate `<= 1.001`) — `0/7` PASS**: `broad/global_read 1.0096i`, `bitops-bitwise-and 1.0108i`, `top_level_function_call 1.0134i`, `3d-morph 1.0119i`, `captured_read 1.0042i`, `heterogeneous_property_read 1.0019i`, `capturing_closure_call 1.0029i`.
- **Verdict**: Exhausted `1 + 1` and failed pre-committed instruction, non-call, and lane gates -> **reverted cleanly in-branch (`8236890`; `crates/` tree-identical to `b4aaa565`)**. Settled conclusion: the "S15.0 may have been reverted on placement noise" hypothesis is falsified — Stage 15 was right to revert S15.0 (its Dev10 win is real and layout-independent, paid for in instructions elsewhere). Proceeding to **S17.1**.

### 8.2 S17.1 (Single-Borrow TypedArray Access — `8731198a` + test/ledger pin)

- **Scope (`8731198a`, zero new `unsafe`, no `inline_props.rs` / dispatch changes)**:
  - `crates/qjs-runtime/src/value/object/array_buffer_methods.rs`: `ObjectRef::with_attached_buffer_bytes` and `ObjectRef::with_attached_mutable_buffer_bytes` (single `cold_if_present()` dereference combining immutable, detach, and `RefCell` borrow; `#[cold]` shared-buffer helpers preserving `--features agents` `SharedBacking`).
  - `crates/qjs-runtime/src/typed_array.rs`: `TypedArraySlots::effective_length(&self, buffer_byte_length, shift)` using bit shifts (`0..=3`) + `checked_mul`; slot helpers borrow `&slots.buffer` directly with zero `Rc` clones.
  - `crates/qjs-runtime/src/typed_array/element.rs`: single-borrow `get_view_element`, `integer_indexed_value`, `set_view_element`, and `try_set_integer_indexed_primitive_element` with unboxed direct numeric writes, fast `|n| < 2^52 -> n as i64` wrapping (zero libm `fmod` on hot path), and `#[cold] #[inline(never)]` outlining for BigInt/String/`>= 2^52` fallbacks.
  - `crates/qjs-runtime/src/array_buffer.rs`: removed dead `mutate_array_buffer_bytes`.
- **Observable side-effect order proof (all 4 invariants unchanged)**:
  1. **`valueOf` / `toString` mid-write detach or resize**: `try_set_integer_indexed_primitive_element` **never** invokes user JS — it admits only side-effect-free primitives (`Number`, `Boolean`, `Null`, `Undefined`, `String` for numeric kinds; `BigInt` for BigInt kinds) and returns `None` for any `Object`, `Function`, `Symbol`, or cross-kind value (after checking `is_immutable`). All coercions that can execute JS run on `set_integer_indexed_element` / `set_indexed_element`, where `coerce_element(...)` completes **before** `typed_array_buffer_detached` and **before** `set_view_element` borrows the buffer and evaluates `slots.effective_length(bytes.len(), shift)`. Therefore a mid-write detach drops the store, a mid-write shrink makes an index OOB, and a mid-write grow lets a previously-OOB length-tracking write land.
     - Pinned by: `typed_array::element::tests::single_borrow_typed_array_read_write_preserves_resizable_immutable_oob_and_valueof_semantics` (`valueOf` shrinking `rab2` mid-write), `typed_array::element::tests::mid_write_coercion_detach_grow_and_detached_read_semantics` (`valueOf` detaching via `ab.transfer()` mid-write and `toString` growing a length-tracking buffer mid-write), `typed_array::ordering_tests::set_from_array_like_continues_after_target_detach`, and `typed_array::ordering_tests::copy_within_recomputes_resizable_view_length_after_coercion`.
  2. **Resizable and length-tracking `ArrayBuffer` shrink/grow**: `effective_length` is never cached on the view; every `get_view_element` / `set_view_element` / `try_set_integer_indexed_primitive_element` / `typed_array_length` recomputes it from the live `bytes.len()` inside the single borrow. Fixed-length views drop to length `0` (OOB) when `byte_offset + fixed_length * element_size > bytes.len()` and recover on regrow; length-tracking views compute `(bytes.len() - byte_offset) >> shift`.
     - Pinned by: `typed_array::element::tests::single_borrow_typed_array_read_write_preserves_resizable_immutable_oob_and_valueof_semantics`, `typed_array::element::tests::mid_write_coercion_detach_grow_and_detached_read_semantics`, `typed_array::tests::resizable_buffer_views_track_effective_length`, `typed_array::indexed_tests::own_keys_track_resizable_typed_array_length`, and `typed_array::iteration_tests::iteration_reads_undefined_past_shrunk_or_detached_bounds`.
  3. **Immutable-buffer rejection ordering relative to coercion**: `set_indexed_element`, `set_integer_indexed_element`, and `define_indexed_element_value` check `is_immutable` before `coerce_element`. `try_set_integer_indexed_primitive_element` checks `cold.array_buffer_immutable.get()` inside `with_attached_mutable_buffer_bytes` for side-effect-free primitives (returning `Some(false)` without writing) and explicitly returns `array_buffer::is_immutable(buffer).then_some(false)` before returning `None` for any non-primitive or cross-kind value (rejecting before `valueOf` or `ToNumber(BigInt)` runs).
     - Pinned by: `typed_array::element::tests::single_borrow_typed_array_read_write_preserves_resizable_immutable_oob_and_valueof_semantics` (both object `valueOf` and strict primitive `Number` fast path), `typed_array::indexed_tests::immutable_typed_array_indexed_assignment_rejects_before_value_coercion`, `typed_array::indexed_tests::reflect_set_immutable_typed_array_canonical_keys_return_false_without_coercion`, `typed_array::indexed_tests::reflect_set_rejects_immutable_typed_array_receiver_before_coercion`, and Test262 `test/built-ins/TypedArray/prototype/copyWithin/immutable-buffer.js`.
  4. **Detached-buffer reads (and writes)**: `with_attached_buffer_bytes` checks `cold.array_buffer_detached.get()` inside the single `cold_if_present()` probe and returns `None`; `get_view_element` maps `None` to `Value::undefined()` without consulting the prototype chain; `with_attached_mutable_buffer_bytes` silently skips the write on detached buffers (no throw even in strict mode).
     - Pinned by: `typed_array::element::tests::mid_write_coercion_detach_grow_and_detached_read_semantics` (detached static & dynamic integer-index reads with `Uint32Array.prototype["0"]` getter + strict primitive write), `typed_array::indexed_tests::integer_index_read_fast_path_matches_spec`, `typed_array::indexed_tests::typed_array_integrity_tracks_empty_and_detached_views`, `typed_array::iteration_tests::iteration_reads_undefined_past_shrunk_or_detached_bounds`, and `tests/fixtures/compare-qjs/typed-array-prototype-numeric-barrier.js`.
  5. **Numeric storage coercion parity**: `typed_array::element::tests::fast_numeric_typed_array_write_matches_reference_coercion_for_all_edge_values` verifies `write_coerced_number_element` byte-for-byte against `coerce_number_element` + `write_element` across all 9 numeric kinds × 36 edge values (`0`, `-0`, `NaN`, `±Infinity`, `±2^52 ± 1`, `±2^53 ± 1`, `±1e20`, `±1e308`, half-even clamping boundaries, negative wraps).
- **Local pre-screen verification**:
  - `./scripts/check-touched.sh --staged --explain`: PASS (`check-context`, `rustfmt`, `clippy --workspace --all-targets -D warnings`, `check-file-size`, `2,465/2,465` `qjs-runtime` unit tests).
  - `--features agents`: `clippy --workspace --features agents --all-targets -- -D warnings` PASS; `typed_array` (`137/137`) + `atomics` (`21/21`) PASS.
  - `./scripts/compare-qjs.sh`: **`352/352` PASS**.
  - `./scripts/test262-subset.sh`: `test/built-ins/TypedArray` (`71/71`) PASS, `test/built-ins/ArrayBuffer` (`134/134`) PASS.
  - Local isolated `x86_64-apple-darwin` cross-compile (`build_cache.py` recipe, `8731198a` vs `b4aaa565`): `Vm::dispatch::<false>` **byte-identical** (`959/959` insns, `4,048/4,048 B`), `run_frame_dispatch::<false>` **byte-identical** (`3,466/3,466` insns, `14,858/14,858 B`, `subq 152/152`, `rbp 253/253`, `pbc 0/0`), `get_view_element` `518 -> 197` insns (`-62%`), `try_set_integer_indexed_primitive_element` `315 -> 226` insns (`-28%`, `fmod 0`, `drops 0`).
- **6-layout screen `20261209T093623Z-t077-s171-xlayout-screen`** (`d1fd2d8e` vs `b4aaa565`, full 6 `layout_variants` offsets `0, 16, 64, 240, 512, 1008 B` × 3 pairs × 46 cases; exit 0, 7 light background samples below disturbance threshold):
  - **Toolchain & `3,470` vs `3,466` reconciliation**: Both hosts run `rustc 1.95.0 (59807616e 2026-04-14)` and emit identical `run_frame_dispatch::<false>` byte span (`14,858 B`, `subq 152`, `rbp 253`, `pbc 0`). The 4-line instruction-count difference is the disassembler: iMac `objdump` is `Apple LLVM 14.0.0 (clang-1400.0.29.202)` (`3,470` insns, matching §5.1 verbatim), while the local Mac `objdump` is `Apple LLVM 21.0.0` (`3,466` insns).
  - **iMac `ASM_SUMMARY` (`variant0`)**:
    - `Vm::dispatch::<false>`: **byte-identical** (`ident=True`, `959/959` insns, `4,048/4,048 B`, `subq 376/376`, `rbp 227/227`, `pbc 3/3`).
    - `run_frame_dispatch::<false>`: **byte-identical** (`ident=True`, `3,470/3,470` insns, `14,858/14,858 B`, `subq 152/152`, `rbp 253/253`, `pbc 0/0`).
    - `get_view_element`: `518 -> 197` insns (`-62%`), `1,856 -> 688 B`, `subq 56 -> 48`, `rbp 34 -> 11`; `integer_indexed_value` eliminated.
    - `try_set_integer_indexed_primitive_element`: `315 -> 226` insns (`-28%`), `1,162 -> 874 B`, `fmod 0/0`.
  - **Lane 6-layout cross-layout medians (`insns / wall`)**:
    - **Dev10 (10)**: **`1.0000i / 0.9975w`** (`per_layout_w = [0.9964, 0.9944, 1.0009, 0.9988, 0.9986, 1.0008]`) — **PASS (`<= 1.003`)**.
    - **Ext14 (14)**: **`0.9798i / 0.9712w`** (`per_layout_w = [0.9676, 0.9731, 0.9750, 0.9693, 0.9722, 0.9722]`, 6/6 win) — **PASS (`< 1.000`)**.
    - **ExtTypedArray9 (9)**: **`0.9691i / 0.9543w`** (`[0.9548, 0.9508, 0.9582, 0.9565, 0.9565, 0.9550]`):
      - `external/jetstream3-js-subset/gaussian-blur`: **`0.7531i / 0.6741w`** (`[0.6676, 0.6880]`, 6/6 win; `-24.7%i / -32.6%w`).
      - `imaging-desaturate`: `1.0005i / 0.9677w`; `imaging-gaussian-blur`: `1.0001i / 0.9922w`; `imaging-darkroom`: `1.0002i / 0.9978w`.
      - `audio-beat-detection`: `1.0002i / 1.0026w`; `audio-dft`: `1.0000i / 1.0013w`; `audio-fft`: `1.0000i / 1.0072w`; `audio-oscillator`: `1.0000i / 1.0020w`; `stanford-crypto-aes`: `1.0000i / 1.0031w`.
    - **Broad+Sent13 (13)**: **`1.0000i / 1.0079w`** (`per_layout_w = [1.0061, 1.0030, 1.0090, 1.0060, 1.0110, 1.0057]`, 6/6 `>= 1.003`) — **MISSES pre-committed `<= 1.003` gate**.
    - **Extra3 (3)**: **`1.0000i / 1.0077w`** (`[1.0104, 1.0244, 0.9958, 1.0090, 1.0028, 1.0089]`).
    - **NonCall8 (8)**: **`1.0000i / 1.0021w`** — **8/8 PASS (`<= 1.010`)**: `local_read 1.0020`, `empty_loop 1.0016`, `property_read 1.0014`, `array_dynamic_read 0.9989`, `branch_arithmetic 0.9990`, `global_read 0.9992`, `property_write 1.0051`, `heterogeneous_property_read 1.0100`.
    - **Per-case instruction gate (`<= 1.001` on all 46 cases)**: **PASS** (`0/46` above `1.001`; max = `1.0010` on `meriyah/parse`; all 13 `Broad+Sent13` cases are `1.0000i`).
  - **Two factual findings explaining the two gate misses (neither fixable by a `typed_array` code repair)**:
    1. **Kraken 1.1 `audio-*` (and `imaging-*`) do not use `TypedArray`**: Verified directly in `target/benchmarks/external-cache/kraken-1.1/audio-{beat-detection,dft,fft,oscillator}-data.js` that all four `audio-*` workloads use plain `new Array(...)` (mentioning `Float32Array` only in JSDoc comments). `jetstream3-js-subset/gaussian-blur` (`Float32Array` + `Uint32Array`) is the only hot TypedArray kernel in External, and S17.1 cut it by `-24.7%i / -32.6%w`.
    2. **`Broad+Sent13 = 1.0079w` at `1.0000i` is pure 16-CGU fat-LTO symbol-order placement drift**: Driven by `sentinel/recursive_call_tree` (`1.0000i / 1.0465w`, oscillating `[1.0811, 1.0165, 1.0719, 1.0159, 1.0719, 1.0211]` between `0 mod 64` and `16/48 mod 64`) and `broad/captured_read` (`1.0000i / 1.0364w`, `[1.0385, 1.0353, 1.0376, 1.0479, 1.0342, 1.0232]`), neither of which executes any `typed_array` or `array_buffer` code. Isolated `x86_64` `objdump` diff (`d1fd2d8e` vs `b4aaa565`) confirms **`0` diffs** on `run_frame_dispatch::<false>`, `Vm::dispatch::<false>`, `try_fast_return_to_caller`, `handle_segment_miss::<false>`, and `op_call_local` (and only 1 cold `stack_overflow_error` symbol alias in `call_with_discard`), **while** `run_frame_dispatch::<false>` moved **`-1,023,168 B`** (`-1 MB`) relative to `Vm::dispatch::<false>` (`+384 B`) and `handle_segment_miss::<false>` shifted `mod64: 16 -> 32` (`-112 B`). Because `layout_variants` pads `base` and `cand` identically, it cannot average out a CGU-order relative distance / phase shift between two builds.
  - **Lead Decision 1 control (`20261209T103446Z-t077-s171-neutral-band`)**: Screened three semantically neutral rebuilds of `b4aaa565` on throwaway branch `exp/s17-neutral` (pinned by annotated local tag `evidence/t077-s17-neutral-band` on `55e759f4`; branch and tag retained locally until stage merge, never merged or pushed to origin) against unmodified `b4aaa565` across the 13 `Broad+Sent` cases + `Extra3` (6 `layout_variants` offsets `0, 16, 64, 240, 512, 1008 B` × 3 pairs; exit 0; the three `otool-classic` samples in `intruders.log` at 10:58:17, 11:00:12, and 11:15:24 fell strictly inside build/ASM gaps with zero overlap against the timed windows 10:48–10:56, 11:02–11:10, and 11:16:28–11:24). Pure `mod`-reorder rebuilds produced identical fat-LTO binaries locally, so all three used dead `#[used]` anchors to never-called `#[cold] #[inline(never)]` functions across distinct modules; every rebuild had **`0` diffs (`ident=True`)** on `run_frame_dispatch::<false>` (`3,470/3,470`, `14,858 B`), `Vm::dispatch::<false>` (`959/959`, `4,048 B`), `try_fast_return_to_caller` (`642/642`, `2,926 B`), and `handle_segment_miss::<false>` (`1,284/1,284`, `4,782 B`), and `1.0000i` on every case:
    - **`N1` (`b91edd68`, `typed_array/element.rs`)**: `rfd mod64 16->0`, `rel(rfd - vmd) delta = -16 B` -> `Broad+Sent13 = 1.0000i / 0.9946w` (15-case BS `0.9963w`), `Extra3 = 1.0000i / 1.0018w`, `recursive_call_tree = 1.0022w`, `captured_read = 0.9946w`.
    - **`N2` (`fd9112de`, `bytecode/reg_lower.rs`)**: `rfd mod64 16->48`, `vmd mod64 0->16`, `hsm mod64 32->0`, `rel(rfd - vmd) delta = +1,116,496 B` -> **`Broad+Sent13 = 1.0000i / 1.0039w`** (15-case BS `1.0055w`, `>= 1.003`), `Extra3 = 1.0000i / 1.0107w`, **`recursive_call_tree = 1.0356w`**, `captured_read = 1.0041w`.
    - **`N3` (`55e759f4`, `value/object.rs` + `array.rs`)**: `rfd mod64 16->32`, `vmd mod64 0->48`, `rel(rfd - vmd) delta = -302,368 B` -> **`Broad+Sent13 = 1.0000i / 1.0125w`** (15-case BS `1.0128w`, exceeds S17.1's `1.0079`), `Extra3 = 1.0000i / 1.0124w`, **`recursive_call_tree = 1.0240w`**, `captured_read = 1.0085w` (individual layouts up to `1.0420`).
  - **Measured Broad+Sentinel 6-layout neutral codegen band**: `Broad+Sent13` wall **`[0.9946, 1.0125]`**, `Extra3` **`[1.0018, 1.0124]`**, `sentinel/recursive_call_tree` **`[1.0022, 1.0356]`**, `broad/captured_read` **`[0.9946, 1.0085]`** (all at `1.0000i`). Recorded in `docs/performance-knowledge.md`. **Residual**: the band is a lower bound on the instrument's error (3 rebuilds are a small sample of CGU-order space), and `captured_read` (`1.0364` under S17.1 vs `[0.9946, 1.0085]` neutral median) is unexplained at the median even though its individual layouts (up to `1.0420` on N3) are inside it.
  - **Verdict (per Lead Decision 1 pre-committed both-directions rule)**: Two of three neutral rebuilds crossed `Broad+Sent13 >= 1.003` (`N2 1.0039w`, `N3 1.0125w`) and moved `recursive_call_tree` into S17.1's range (`1.0356w`), proving `Broad+Sent13` cannot distinguish S17.1 (`1.0079w` at `1.0000i`) from zero semantic change. **S17.1 (`d1fd2d8e`) is ACCEPTED** on the resolving lanes (`Ext14 0.9798i / 0.9712w` 6/6 win, `gaussian-blur 0.7531i / 0.6741w`, `Dev10 1.0000i / 0.9975w`, `NonCall8 8/8 <= 1.010`, `0/46` cases `> 1.001i`, byte-identical `run_frame_dispatch::<false>`). Stage contract still requires `Broad+Sentinel < 1.000` on lead-run formal against `b4aaa565`, and this band argument is not licensed again (measured once, here). Proceeding to **S17.2**.

### 8.3 S17.2 (Fast `ObjectStorage` Global Slot-Cache & Segment-Level `ReferencePlan` Elision — `091372f5`, Pre-Screen)

- **Scope (`091372f5`, zero new `unsafe`, `+0 B` in `run_frame_dispatch::<false>`)**:
  - `crates/qjs-runtime/src/bytecode/global_binding_cache.rs`:
    - `populate_load` now syncs the `Cell` fast fields (`fast_realm_addr`, `fast_realm_gen`, `fast_layout_id`, `fast_slot_flags`) for active `BindingKind::ObjectStorage` `RealmCell`s (`var` / top-level `function` bindings backed by synchronized `globalThis` own data properties), bypassing both `self.state.borrow()` and `cell.borrow_state()` on `LoadGlobal`, `BinaryGlobal`, `CompareGlobalConstJumpFalse`, `CallGlobal` (`load_borrowed_callee`), and top-level `local_global_caches` loads.
    - `eval_store_entry` and `eval_store_value_entry` drop the redundant `cell.object_route_is_invalidated()` `RefCell` borrow on the hot store path (already enforced by `cached_gen == realm_generation`, because all 5 `invalidate_object_route()` call sites bump `realm.binding_cells().generation()`, verified with `debug_assert!`) and outline the dictionary-mode `layout_id == 0` fallback (`write_own_version_slot_cold`).
  - `crates/qjs-runtime/src/bytecode/reference_admission.rs`, `vm.rs`, `vm/dispatch.rs`, `vm/inline_data.rs`, `vm_fast_native.rs`, `reg_lower/static_locals.rs`:
    - Added `ReferencePlan::all_bound_now` and `Vm::must_use_slow_dispatch` + `#[cold] #[inline(never)] can_elide_reference_hooks_cold` so frames with `REFERENCE_HOOKS` (configurable sloppy-global loops such as `bitops-bitwise-and` and `math-partial-sums`) execute in `run_frame_dispatch::<false>` whenever `active_reference_count == 0` and `all_bound_now` holds.
    - **Soundness proof (two closure invariants; audited by lead at `091372f5`)**:
      1. **Structural closure of `<false>`**: every opcode arm in `run_frame_dispatch::<false>` either completes on a pure fast path (`break 'seq`) without executing user JS, or misses (`break 'dispatch`) back to `Vm::dispatch`, which re-runs `must_use_slow_dispatch` (`all_bound_now`) before entering the next segment. `allow_fast_calls` stays disabled when `REFERENCE_HOOKS != 0`, so JS callees exit the segment.
      2. **Whitelist closure of in-segment native calls**: `RegOp::Call` tries `vm_fast_native::try_fast_native_slice_call_in_regs` (`crates/qjs-runtime/src/bytecode/vm/dispatch.rs:469`) before checking `allow_fast_calls` and stays in-segment on hit. Soundness therefore relies on `eval_fast_native_in_place` (`crates/qjs-runtime/src/bytecode/vm_fast_native.rs:160`) admitting only natives that cannot re-enter the JS VM, run user code, or delete/reconfigure object properties (all 100 admitted `NativeFunction` variants were audited by the lead at `091372f5`; invariant documented in `vm_fast_native.rs`'s module header).
    - **Debug-only live verification (R3)**: `verify_dispatch_interval_inner::<false>` (`inline_data.rs`) re-checks `all_bound_now(ctx)` (with live `same_identity` + `same_structure` / re-prove) rather than a stale cached bool.
- **Protected architectural boundary proof (`docs/design/env-model-rewrite.md` §8)**:
  - No per-call name-keyed snapshot or name-keyed lookup is added; all caches live on bytecode-indexed `GlobalBindingCache` slots.
  - Global lexicals (`BindingKind::Lexical`) **never** arm `fast_layout_id` and remain strictly on their canonical `RealmCell`s; a later script declaring `let name` bumps `realm.binding_cells().generation()`, immediately invalidating any prior `ObjectStorage` `fast_layout_id`.
  - Direct `globalThis` writes, `Object.defineProperty` value updates, accessor replacement, and `delete` all synchronize with or change `globalThis`'s `LayoutId` (invalidating `fast_layout_id` immediately).
  - Pinned by: `global_binding_cache::tests::fast_global_slot_syncs_object_storage_var_and_preserves_lexical_cell_boundary`, `global_binding_cache::tests::load_this_and_global_binding_ic_invalidate_on_readonly_accessor_delete_and_lexical_shadow`, `reference_admission::tests::segment_reference_elision_switches_back_to_slow_after_mid_frame_delete`, `reference_admission::tests::segment_reference_elision_handles_sloppy_global_loop_and_lexical_shadow`, and `reference_admission::tests::segment_reference_elision_preserves_in_segment_native_and_post_delete_slow_switch` (R4 in-segment `Math.imul`/`Math.floor` native between `BindingBoundary` and `PutValue` followed by `delete` -> `SLOW` switch).
- **Local pre-screen verification (`091372f5` + R1–R4 closure)**:
  - `./scripts/check-touched.sh --staged --explain`: **PASS** (`check-context`, `rustfmt`, `clippy --workspace --all-targets -D warnings`, `check-file-size`, **`2,469/2,469`** `qjs-runtime` tests, **`65/65`** Test262 `eval-code`/`block`/`function` subset cases).
  - `--features agents` clippy: **PASS**; `QJS_FORCE_EVAL_EXPOSURE=1` stress tests (`global_binding_cache` 5/5, `reference_admission` 3/3): **PASS**; `./scripts/compare-qjs.sh`: **`352/352` PASS**.
  - Local isolated `x86_64-apple-darwin` cross-compile (vs `83dbd382`): `run_frame_dispatch::<false>` **byte-identical** (`ident=True`, `3,466/3,466` local = `3,470/3,470` iMac, `14,858/14,858 B`, `subq 152/152`, `rbp 253/253`, `pbc 0/0`), `Vm::dispatch::<false>` `959 -> 912` insns (`subq 376 -> 360`, `rbp 227 -> 223`), `try_fast_global_op` `2,776 -> 2,738` insns (`12,224 -> 12,016 B`).
- **Pre-committed S17.2 screen gates (`t077-s172-xlayout-screen`, vs `83dbd382`, 6-offset `layout_variants` × 3 pairs × 43 cases)**: `Ext14` insns `<= 0.995`, `Broad+Sent13` insns `<= 0.995`, `Dev10` insns `<= 1.000`, no case `> 1.001` insns, `run_frame_dispatch::<false>` `+0 B` on iMac `ASM_SUMMARY`; `Broad+Sent13` wall + band cases reported as info against `[0.9946, 1.0125]` (acting on wall only if `> 1.0125` at `1.0000i`).
