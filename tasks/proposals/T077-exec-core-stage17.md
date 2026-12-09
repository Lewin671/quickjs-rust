# T077 Execution-Core Stage 17 — Out-of-Line Slow-Path Elimination & Library-Level Allocation Fast Paths (Frozen Proposal)

- **Status**: Frozen proposal awaiting lead approval (**docs-only; zero runtime code commits until approved**).
- **Frozen source base**: `b4aaa565914acee4413b20a288436b897eecda84` (`main` after Stage 16 merge; formal 30-block vs Stage 15: Development `0.9979` / `1.2718×` NG, External layout-averaged median `0.9964` / formal `0.9986` / `0.9075×` NG, Broad+Sentinel `0.9767`, 86-case Portfolio `0.9906`, Held-out `0.9966` wall at `1.0004` instructions).
- **Working branch**: `agent/t077-exec-core-s17/agy` (branched cleanly from `b4aaa565914acee4413b20a288436b897eecda84`; do not merge `main` unless directed).
- **Fresh attribution**: [tasks/diagnostics/T077-stage17-attribution/README.md](../diagnostics/T077-stage17-attribution/README.md) ([summary.json](../diagnostics/T077-stage17-attribution/summary.json)), from iMac jobs `20261209T065409Z-t077-s17-attr-r2` (Part A1 ASM-only feature diff) and `20261209T070040Z-t077-s17-attr-r3` (Part A2 7-pair NG gap + active-CPU `sample` stacks + `QJS_ALLOC_COUNTERS`) plus local 86-case `perf-counters` sweep on `b4aaa565`.

---

## 1. Strategic Thesis From Fresh `b4aaa565` Attribution

Post-Stage-16 `main` (`b4aaa565`) sits at **`1.2710×` NG wall (`1.1303×` insns)** on Development, **`0.9075×` NG** on External (with concentrated `1.30×–2.93×` gaps on global-op and TypedArray cases), and **`0.8646×–0.9934×` NG** on all 7 non-call Broad/Sentinel cases (with `2.4452×` on `broad/top_level_function_call` and `1.2702×` on `sentinel/recursive_call_tree`).

Two structural facts from the fresh `b4aaa565` attribution govern Stage 17:

1. **All five largest remaining gaps live strictly OUTSIDE `run_frame_dispatch::<false>`**:
   - Fast-frame materializations + outer-dispatch bounces (`7.14%` active Dev10 CPU; `4.72M` events / `8.91M` frames) — directly attacked by Stage 15's already-proven **S15.0** (`-2.8%i / -1.7%w` Dev10, `+0 B` dispatch), which was only reverted on single-layout placement noise (`global_read 1.0319w` at `1.0000i`).
   - Repeated `TypedArray` + `ArrayBuffer` borrows per element access (**`38.9%` active CPU in `jetstream3/gaussian-blur`**, `1,065 ms`, `1.3957×` NG; plus 5 other heavy External TypedArray benchmarks).
   - `GlobalBindingCache` `RefCell` traffic + `BindingBoundary` `SLOW = true` traps (**`40.8%` `try_fast_global_op` + `35.9%` `run_frame_dispatch::<true>` in `bitops-bitwise-and`** `2.9319×` NG; **`25%` global ops + `24%` `BindingBoundary` in `math-partial-sums`** `1.8019×` NG; **`22.3%` `try_fast_global_op` in `top_level_function_call`** `2.4452×` NG; `209.6M` global ops in External).
   - **Unconditional** global-allocator cross-thread safety (`POOL.with` -> macOS `tlv_get_addr` on every alloc/free + `(*page).owner.load(Acquire)` on every free) — **not** `--features agents` (settled as zero-cost via Part A1 ASM-diff) — costing **`3.79%` mean active Dev10 CPU** across `33.71M` block allocs/frees (`diff 7.00%`, `moment 4.86%`, `immutable 4.70%`).
   - Local/captured slow-path leaks in `inline_data.rs` (`try_fast_clear_local` zeroing `fast_local_flags = 0`, `read_captured_number_inline` bypassing indexed cells into `#[cold]`, non-received local cells missing `warm_captured_cell_core`), costing **`12.54%` active CPU in `diff/compare`**, `6.22%` in `graphlib/paths`, and `18.23%` in `top_level_function_call`.
2. **Keeping `run_frame_dispatch::<false>` byte-identical (`+0 B`, `3,470 insns`, `subq 152 B`, `rbp 253`, `pbc 0`) across the entire stage** avoids both x86_64 register-spilling regressions and PHR branch-history regressions while attacking `~15%–20%` of Dev10 active CPU and the top External/Broad bottlenecks.

---

## 2. Ordered Sub-Steps, Exact Slow Paths, and Measured Headroom

Execute strictly in order **S17.0 → S17.1 → S17.2 → S17.3 → S17.4 → S17.5**. Every performance sub-step preserves byte-identical `run_frame_dispatch::<false>` and is gated on its own screen (with **cross-layout medians** over an even `layout_variants` count for non-call cases and External) before moving on. Each sub-step gets at most **`1 + 1`** (one pass plus one repair round); exhaustion reverts in-branch cleanly.

### S17.0 — Re-Screen & Land Stage 15 S15.0: Out-of-Line Non-Numeric `Binary`/`Add`/`Compare` & Callback-Free `Instanceof` (`+0 B` Dispatch, `0` New `unsafe`)

- **Measured `b4aaa565` headroom**: `7.14%` active Dev10 CPU in materialization/outer-dispatch transitions (`4.72M` events), `eval_binary_without_env` (`2.53%` `lodash`), `try_binary_slow` (`0.56%` Dev10), `try_compare_jump_false_general` (`0.43%` Dev10, `1.59%` `hash-map`). Stage 15 already measured `9036552e` on x86_64 at **`-2.8%` Dev10 instructions / `-1.5% to -1.7%` Dev10 wall** (`0.9712i/0.9834w` p1, `0.9721i/0.9854w` r1) with byte-identical `run_frame_dispatch::<false>`. Reverted solely on single-layout `global_read 1.0319w` (at `1.0000i`).
- **Specific slow path**: `try_binary_slow`, `try_binary_const_slow`, `try_compare_jump_false_general`, and `try_compare_const_jump_false_general` in `crates/qjs-runtime/src/bytecode/vm/inline_data.rs` bail on `as_number() == None` for captured non-number operands and primitive `Add` string concatenation, forcing `materialize_fast_frames` + `Vm::dispatch`; `Instanceof` materializes on primitive LHS or ordinary callable RHS without custom `@@hasInstance`.
- **Files**: `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `inline_data_binary.rs`, `inline_data_tests.rs`, `crates/qjs-runtime/src/operations.rs`, `crates/qjs-runtime/src/symbol.rs`.
- **Execution plan**:
  1. Cherry-pick `51bd5cb1` + `9036552e` onto `b4aaa565` (fixing any minor numeric-path overhead that caused `Ext14 1.0017i` in Stage 15 so External instructions stay `<= 1.000i`).
  2. Screen **first on the 4-layout cross-layout median** for all 7 non-call cases + Dev10 + Ext14 (`imac-bench` Job 1 in §7) before deciding keep/repair/revert.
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
- **Design**:
  1. Populate `fast_layout_id`/`fast_slot_flags` on `GlobalBindingCache` for `ObjectStorage`-backed `var` `RealmCell`s as well as `GlobalObjectProp` (invalidated by `realm_generation` + `layout_id` + `cell.object_route_is_invalidated()`, preserving exact non-writable / accessor / `delete` / lexical-shadowing / `globalThis` mutation semantics).
  2. Add `Cell`-backed store-cache fast fields (`fast_store_realm_addr`, `fast_store_realm_gen`, `fast_store_layout_id`, `fast_store_slot`) on `GlobalBindingCache` for own-shared writable data properties backed by a live `globalThis` slot (skipping `self.state.borrow()` on hot global stores; preserving exact `BindingCell` sync and mirror-slot clearing).
  3. Cache per-frame `all_reference_events_elidable` at frame entry (when `!has_binding_scope && active_reference_count == 0 && !contains_direct_eval && !contains_with` and every reference event in the function elides under its fixed `AdmissionContext`) so pure global-scope loops execute in `run_frame_dispatch::<false>` instead of `<true>` without changing any semantic behavior when `with`/`eval`/getters/proxies are present.
- **Expected gain**: **`bitops-bitwise-and -30% to -50%`**, **`math-partial-sums -15% to -25%`**, **`broad/top_level_function_call -15% to -25%`**, **External `-1.5% to -2.5%`**, **Broad+Sentinel `-1.0% to -2.0%`**, **Dev10 `-0.5% to -1.0%`**.

### S17.3 — Library-Level Single-Threaded Hot Slab Inside `qjs-runtime` (Rewritten Candidate 3 — Prototype-Gated)

- **Measured `b4aaa565` headroom**: `33.71M` block allocs + `33.71M` frees across Dev10 costing **`3.79%` mean active Dev10 CPU** (`diff 7.00%` / `9.29M`, `moment 4.86%` / `8.71M`, `immutable 4.70%` / `3.80M`, `graphlib 4.20%`, `meriyah 4.13%`, `papaparse 3.81%`, `js-yaml 3.30%`, `lodash 2.97%`), broken down into `Pool::with(allocate)` `2.11%`, `Pool::with(release)` `0.68%`, `tlv_get_addr` `0.51%`, `GlobalAlloc` wrappers `0.49%`; plus `date-format-tofte 3.09%` and `hash-map 2.27%` in External.
- **Specific slow path**: `crates/qjs-cli/src/allocator.rs` (`allocate` `L567`, `release` `L611`) unconditionally invokes `POOL.with` (macOS `tlv_get_addr`) on every allocation and free plus `(*page).owner.load(Ordering::Acquire) == pool.thread_id()` on every free. Per Stage 16 Amendment 2, **`qjs-cli` stays untouched and zero global mutable state is added**.
- **Library-level design (prototype-first)**:
  1. **Step 3a (local diagnostic, zero iMac time)**: Instrument the top allocation call-sites/types in `qjs-runtime` across Dev10 (`diff`, `moment`, `immutable`, `meriyah`) to verify which 1–2 fixed-size runtime types (`ObjectData` / `NamedStore` backing / `JsString` / `Function` / `BindingCell` / `ArrayData`) generate `> 60%` of the `33.71M` Dev10 block allocs.
  2. **Step 3b (throwaway `exp/s17-slab` prototype + iMac screen)**: Implement a single-threaded freelist slab owned inside `!Send` `qjs-runtime` (`Runtime` / `GcHeap` or thread-owned runtime context already reachable from creation sites — **zero `qjs-cli` changes, zero global mutable state, zero TLS, zero atomics, `+0 B` in `run_frame_dispatch::<false>`**) for those top fixed-size runtime types.
  3. **Prototype gate (mandatory before committing S17.3)**: Dev10 wall `<= 0.990` vs S17.2 (`>= 1.0%` win), per-case RSS `<= 1.02×` `b4aaa565`, Miri + ASan clean, `run_frame_dispatch::<false>` byte-identical. If the prototype misses `< 0.990` Dev10 wall or exceeds `1.02×` RSS, **drop S17.3 cleanly without burning an implementation round** and proceed to S17.4.
- **Expected gain**: **Dev10 `-1.2% to -2.5%` wall**, **External `-0.3% to -0.8%`**, **Broad+Sentinel `~1.000`**.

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
   - Period-1 (`op_a == op_b`) remains an unmeasured open question in both directions (consistent with `branch_diversity.rs`'s header; this proposal makes no claim either way). On `b4aaa565`, all 7 non-call Broad/Sentinel cases are already faster than QuickJS-NG (`0.58×–0.99×` NG, `heterogeneous_property_read = 0.8646×` NG at `IPC 18.96`) and no Dev10/External gap exhibits a tight-loop PHR stall. Widening `branch_diversity.rs` has no measured `b4aaa565` headroom and risks re-introducing Stage 16's external arithmetic regressions.
3. **Dense `ArrayData` + Unified Inline `same_reg` `GetPropNamed` (reverted S16.2) — DROPPED**: Fresh `b4aaa565` `sample` stacks show dense array helpers `< 0.25%` Dev10 active CPU (`matter-js` `0.9922×` and `big.js` `0.8809×` are already `< 1.00×` NG) and `try_fast_get_named_same_reg` `0.85%` Dev10 mean (mostly `matter-js 7.16%`). Stage 16 S16.2-r1 proved inlining `same_reg` without `black_box(active)` hurts register pressure and fails non-call gates, while fresh attribution found far larger out-of-line wins (TypedArrays `38.9%` `gaussian-blur`, S15.0 `-2.8%i`, globals `40.8%` `bitops-bitwise-and`, allocator `3.79%` Dev10, local/captured slow paths `12.5%` `diff`).
4. **`plan.cell_slots` / independent `verify_static_local_flags` — DROPPED**: Proof debt only (`0%` speed headroom); Stage 15 Lead Decision 2 (`595fc963`) already closed the soundness gap with the `vm.rs:560` segment-boundary invariant, complete caller enumeration, debug-only `authority_changed_in_segment` tripwire, and class/private/dynamic-scope promotion tests.
5. **`pin_dispatch_regs` on non-x86_64 targets — DROPPED**: Already a clean no-op outside `x86_64` release (`unchecked/mod.rs:1713-1716`), `aarch64` `objdump` already keeps `regs`/`pc` in callee-saved `x20`/`x26`, and formal/held-out runs on `x86_64`.
6. **Original Candidate 3 ("`--features agents` costs the single-threaded core") — CLOSED & REPLACED BY S17.3**: Part A1 ASM-diff (`20261209T065409Z-t077-s17-attr-r2`) proved `Vm::dispatch::<false>` and `Pool::with(allocate/release)` / `GlobalAlloc::dealloc` are code-identical with or without `--features agents`.
7. **Benchmark-specific recognizers / alignment padding / `qjs-cli` global mutable allocator state — EXCLUDED BY RULE**.

---

## 4. `unsafe` Surface & Soundness Invariants

- **S17.0, S17.1, S17.2, S17.4, S17.5**: **Zero new `unsafe` code** (`unsafe_code = "deny"` remains untouched in all modified modules).
- **S17.3 (library-level hot slab inside `qjs-runtime`, prototype-gated)**:
  - Preferred: **zero new `unsafe`** using a `Vec`/index-backed freelist pool owned by `!Send` `Runtime`/`GcHeap` if the prototype hits `<= 0.990` Dev10 wall.
  - Permitted only if needed by the prototype: one small dedicated module (`crates/qjs-runtime/src/gc/slab.rs` or `value/slab.rs`) with `#[allow(unsafe_code)]`, strictly obeying every `AGENTS.md` rule:
    - Safe external API (`!Send`, `!Sync`, owned explicitly by `Runtime`/`GcHeap`, zero global mutable state);
    - `// SAFETY:` on every `unsafe` block and `# Safety` on every `unsafe fn`;
    - `debug_assert!` checking slot occupancy, generation/liveness, and alignment invariants (poisoning freed slots in debug builds);
    - Cycle-GC integration verified (no dangling pointers on sweep or `Runtime` drop; every slab page freed on `Runtime::drop`);
    - Mandatory Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) + nightly ASan release (`351/351` `compare-qjs` + fuzzer) + RSS `<= 1.02×` `b4aaa565` per case before landing.

---

## 5. x86_64 Codegen Proxy Gates & Verification Matrix

### 5.1 x86_64 Codegen Proxy Baseline (`b4aaa565`, `ASM_SUMMARY`)

- `Vm::dispatch::<false>`: `span = 4,048 B`, `insns = 959`, `subq = 376 B`, `rbp = 227`, `pbc = 3`.
- `run_frame_dispatch::<false>`: `span = 14,858 B`, `insns = 3,470`, `subq = 152 B`, `rbp = 253`, `pbc = 0`, `regs_ptr` (`%rbx`) and `pc` (`%r12`) callee-saved.
- **Stage 17 invariant**: Every sub-step **S17.0–S17.5** MUST keep `run_frame_dispatch::<false>` **byte-identical** (or `delta_insns == 0`, `delta_subq == 0`, `delta_rbp == 0`, `pbc == 0`, `regs_ptr`/`pc` callee-saved) to `b4aaa565`. Report `ASM_SUMMARY` on every screen.

### 5.2 Mandatory Verification Matrix

1. **Per sub-step (S17.0–S17.5)**:
   - `./scripts/check-touched.sh --staged --explain`;
   - Focused unit + `compare-qjs` semantic tests covering every edge case:
     - S17.0: captured non-number `===`/`!==`/`==`/`!=`, self-aliased `x === x`, `vm_string_append` unique-buffer reuse + alias COW, primitive `instanceof` (`Fn`, `Proxy`, custom `@@hasInstance`, non-callable `TypeError`);
     - S17.1: all 11 TypedArray kinds (`Uint8/Int8/Uint8Clamped/Uint16/Int16/Uint32/Int32/Float32/Float64/BigInt64/BigUint64`), detached buffer read/write, resizable `ArrayBuffer` (fixed-length & length-tracking shrink/grow), immutable `ArrayBuffer` rejection before coercion, OOB & negative-zero / fractional indices, `valueOf` side effects that detach or resize the buffer mid-write, `SharedArrayBuffer` with `--features agents`;
     - S17.2: `var` vs `let`/`const` vs undeclared sloppy global stores, `delete globalThis.x`, `Object.defineProperty(globalThis, 'x', { writable: false / get / set })`, `with` / direct `eval` shadowing, cross-realm global caches, mirror-slot clearing, `BindingBoundary` reference ordering when getter/setter/Proxy deletes or mutates a binding mid-assignment;
     - S17.3 (if retained): Miri strict-provenance + tree-borrows on slab module, ASan release `compare-qjs`, `Runtime` drop leak/reuse stress, Cycle-GC sweep with slab-allocated cycles, per-case RSS `<= 1.02×` `b4aaa565`;
     - S17.4: `ClearLocal` inside nested `for (let ...)` loops followed by TDZ reads/writes and closure capture promotion, indexed cell numeric/value reads with slots `0..127`, dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` and `+ QJS_FORCE_EVAL_EXPOSURE=1`);
     - S17.5: exhaustive `ALL_REG_OPS` tests for `executed_path_signature` and `withhold_cost`, `objdump` byte-identity proof on release `run_frame_dispatch::<false>`.
2. **Pre-handoff full verification**:
   - `./scripts/check.sh` (including `portable-value`, `agents`, `perf-counters`, `check-file-size`, `check-context`, Test262 subset);
   - Release & ASan release `./scripts/compare-qjs.sh` (`351/351` + new fixtures);
   - Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked` (and S17.3 slab if present);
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
  - Target lane improves in **wall** (`< 1.000`) and instructions (`<= 1.000`), and no lane regresses `> 1.003` vs the prior kept sub-step;
  - **All 7 non-call Broad/Sentinel cases (`local_read`, `empty_loop`, `property_read`, `array_dynamic_read`, `branch_arithmetic`, `global_read`, `property_write`, plus `sentinel/heterogeneous_property_read`) judged on cross-layout median (even variant count, e.g. 4 layouts) `<= 1.010` wall vs `b4aaa565`**;
  - S17.3 RSS gate: `<= 1.02×` `b4aaa565` per case;
  - `1 + 1` attempt budget per sub-step (revert in-branch on exhaustion; never silently re-scope).

---

## 7. Proposed Pre-Implementation iMac Jobs (Awaiting Lead Approval — NOT Queued)

None of the following jobs have been queued. Once this proposal is approved, we request approval to run them **serially, one at a time**:

1. **Job 1 — S17.0 cross-layout re-screen (`t077-s170-xlayout-screen`)**: Cherry-pick S15.0 (`51bd5cb1` + `9036552e`, with any numeric-path fix) onto `b4aaa565`, then measure Dev10 + Ext14 + all 8 non-call Broad/Sentinel cases across **4 `layout_variants` layouts** (even variant count) vs `b4aaa565` + `ASM_SUMMARY`.
   ```bash
   /Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh run --timing \
     --ref <s170-sha> --with b4aaa565914acee4413b20a288436b897eecda84 \
     --name t077-s170-xlayout-screen -- bash -c '<4-layout cross-layout median screen + ASM_SUMMARY>'
   ```
2. **Job 2 — S17.3 library-level slab prototype screen (`t077-s173-proto-screen`, only after local allocation-type histogram + throwaway `exp/s17-slab` branch)**: 9-pair screen on Dev10 + Ext14 + 4-layout non-call Broad/Sentinel + per-case peak RSS (`wait4`) + `ASM_SUMMARY`.
   ```bash
   /Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh run --timing \
     --ref <exp-s17-slab-sha> --with <s172-sha> \
     --name t077-s173-proto-screen -- bash -c '<Dev10 + Ext14 + 4-layout non-call + wait4 RSS + ASM_SUMMARY>'
   ```
