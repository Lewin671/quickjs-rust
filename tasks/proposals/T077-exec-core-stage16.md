# T077 Execution-Core Stage 16 Frozen Proposal: Memory-Subsystem & Lock-Free Object/Array Representation (Designs 2 + 1)

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 16 attribution, A1 differential diagnosis & design study](../diagnostics/T077-stage16-attribution/README.md) ([summary.json](../diagnostics/T077-stage16-attribution/summary.json)). **Analysis, design, and frozen proposal only; zero runtime code exists on this branch.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every figure, screen, gate, and projection below uses **retired instructions and wall time only**. **Held-out was never read, listed, run, profiled, or used for scope selection.**

---

## 1. Frozen Source Base, Chosen Design, and Exclusions

- **Frozen source base (`main` HEAD)**: `7401c700` (Stage 15 merge commit `661691c25f8d3e13d8970e621f556d326c42e449`, runtime `595fc963` byte-identical to formal candidate `b7b3de56`).
- **Standing Stage 15 formal 30-block ratios** (`20261208T161413Z-t077-s15-formal` vs `963d59b9`): Development `0.9759` (**`1.2731×` QuickJS-NG**), External `0.9753` (**`0.9091×` QuickJS-NG**), Broad+Sentinel `0.9167`, 86-case Portfolio `0.9538`; held-out (`20261208T161414Z-t077-s15-heldout`) wall `0.9982`, instructions `0.9922`; carried regression `sentinel/heterogeneous_property_read = 1.1336`.
- **Part A1 diagnosis summary (`sentinel/heterogeneous_property_read = 1.1336`)**:
  - Differential experiments (`20261208T184728Z-t077-s16-a1-diag`, `20261208T190228Z-t077-s16-a1-followup`) **jointly confirmed H1 (global PHR path into unchanged callees) and H2 (indirect-target prediction at `.Ldispatch` iBTB)** and **ruled out H3 (load-dependency chain) and H4 (front-end DSB/I-cache layout)**:
    - Regression is already `+9.23%` wall (`1.0923w`) at `N = 1` (monomorphic, `get_slow_into` never called), flat at `+14.0%–14.9%` for `N = 2, 3, 4`, and flips to a **`-9.0%` win (`0.9109w` mod / `0.9020w` rand)** at `N = 8` (`MegaTable`).
    - On a **byte-identical** `run_frame_dispatch::<false>`, unstamping any single one of `Add #0`, `#1`, or `#2` breaks the 3-way PHR symmetry across the repeating `(GetPropNamed, Add)` pairs and flips wall from `1.1619w` to **`0.9432w–0.9458w`** (`IPC 14.43 -> 18.03–18.36`), while unstamping `Add #3` does nothing (`1.2140w`).
    - A zero-load flags-differentiated branch in `try_add` (`723297c7`) fixes `heterogeneous_property_read` to **`0.9329w`** vs `963d59b9` (`0.8323w` vs `main`), fixes `N = 1` to **`0.8929w`**, and drops `get_slow_into` CPU samples by **`-25.9%`** (`754 -> 559`). Uniform branches (`branch_nt`/`branch_t`) and `load_only` fail (`1.184w–1.230w`).
  - **Consequence**: We do **not** propose a dummy branch or sentinel-only fix. Part A2's general representation & allocator/GC mechanisms target far larger real-world wins across all four lanes and earn Stage 16 priority.
- **Chosen design — Staged Combination of Design 2 (`S16.0`: Runtime Exclusive-Thread Allocator Fast-Path + Deferred Cycle-GC Registration) + Design 1 (`S16.1`: Flat-Header Inline-4 `ObjectData` + Lock-Free Named Property Access; `S16.2`: Lock-Free Dense `ArrayData` + Unified Inline `same_reg` `GetPropNamed`)**:
  - **Why Designs 2 + 1 beat the alternatives**:
    - Part A2 proved that **`127.9M` monomorphic object IC hits + `94.5M` dense array ops** (`1,872 ms` OOL + a large share of `5,177 ms` inner dispatch) and **`1,233 ms` (`8.4%` of Dev10) in TLS allocator pool + Cycle GC** (`732 ms` in `Pool`/`tlv_get_addr`/`dealloc`, `158.5 ms` = `12.1%` of `meriyah/parse` in Cycle GC sweeping acyclic AST nodes) are the two largest structural bottlenecks that remain untouched after Stages 11–15.
    - **Prototype 1 (`8e905ca3`) and Prototype 1-r2 (`a6745555`)** proved Design 1 cuts instructions across **all 4 benchmark groups** (`Dev 0.9744i / 0.9860w` with `10/10` Dev insn wins and `9/10` Dev wall wins including Stage 15 non-winners `meriyah 0.9765i/0.9816w` and `immutable 0.9844i/0.9811w`, `matter-js 0.8884i/0.9186w`, `moment 0.9859i/0.9856w`, `js-yaml 0.9731i/0.9840w`; `Ext 0.9945i`; `Broad+Sent 0.9760i` with `property_read 0.8690i/0.9227w`, `property_write 0.8922i/0.9328w`; `Extra 0.9988i`), while isolating the exact two causes of Proto 1/1-r2's non-object wall drift (`black_box(active)` inflating `rbp 253 -> 280`, and `try_fast_get_named_op` CFG churn hoisting `-56(%rbp)` reloads).
    - **Prototype 2 (`942d805a`)** exposed the exact build constraint that would otherwise trap S16.0 (`tools/benchmark/build_cache.py:45` always passes `--features agents`, and `qjs-cli/src/main.rs:66` spawns a 16 MiB `qjs-main` thread), telling us to implement a **runtime exclusive-thread handoff** (disabled dynamically if an agent worker spawns) at **`+0 B` in `run_frame_dispatch::<false>`**.
    - Pairing **S16.0** (allocator + deferred GC -> hits `meriyah`, `papaparse`, `diff`, `immutable`, `moment` at `+0 B` dispatch), **S16.1** (flat-header inline-4 `ObjectData` + lock-free `NamedStore` -> hits `matter-js`, `meriyah`, `js-yaml`, `graphlib`, `moment`, `hash-map`, `property_read/write`), and **S16.2** (lock-free dense `ArrayData` + unified `same_reg` -> hits `big.js`, `matter-js`, and array-heavy External benchmarks `imaging-*`, `spectral-norm`, `3d-morph`, `nsieve-bits`) gives broad, orthogonal wins on **all four lanes** with only **three focused sub-steps**.
- **Explicit exclusions**:
  - **No Stage 15 materializer re-runs (Design 3: `S15.0`/`S15.2`/`S15.3`/`S15.4`, `New`)**: Stage 15 already spent a full `1 + 1` budget on all four OOL materializer sub-steps and reverted every one on wall/layout gates. Re-attempting them before landing Designs 2 + 1 risks repeating Stage 15's revert loop; defer to Stage 17 after memory/object/array wins widen the lane margins.
  - **No dummy branch or sentinel-only fix for `heterogeneous_property_read`**: ruled out on principle; Stage 16 gates it at "no worse than `main`" (`<= 1.010` vs `661691c2`).
  - **No tail-threaded dispatch / bytecode superinstructions (Design 4)**: blocked by unstable Rust `become` and dispatch-size / benchmark-shape risks.
  - **No `black_box(active)` in `cold_active`**: directly caused Proto 1-r2's `rbp 253 -> 280` spill bloat and `empty_loop`/`3d-morph`/`spectral-norm` wall regressions.

---

## 2. Ordered Sub-Steps, Scope, and Prototype-Backed Expected Gains

Execute strictly in order **S16.0 → S16.1 → S16.2**. Each sub-step is independently reviewable, passes the full test suite + `compare-qjs` + Miri (on touched `unsafe` modules), and is gated on its own 9-pair 40-case iMac screen before advancing.

### S16.0 — Runtime Exclusive-Thread `qjs-cli` Allocator Fast-Path + Deferred Cycle-GC Registration (`+0 B` Dispatch, Small Audited `unsafe`)

- **Files**: `crates/qjs-cli/src/allocator.rs`, `crates/qjs-cli/src/main.rs`, `crates/qjs-runtime/src/builtins/agent.rs` (or the agent-spawn entry point, calling a registered disable hook before spawning any worker thread), `crates/qjs-runtime/src/gc/weak_list.rs`, `crates/qjs-runtime/src/value/{object,array,heap_rc}.rs`.
- **Changes**:
  1. **Runtime exclusive-thread allocator fast-path (`qjs-cli/src/allocator.rs`)**:
     - Keep `SizeClassAllocator`'s existing `thread_local!` `Pool` for multi-threaded / test / pre-handoff / `agents`-worker execution.
     - Add an `AtomicU8` mode (`0 = TLS`, `1 = EXCLUSIVE_ACTIVE`, `2 = MULTI_THREADED_PERMANENT`) and an exclusive owner thread-id + single global `UnsafeCell<Pool>` active **only** while `qjs-main` (`main.rs:66`) is the sole running JS thread (entered via an RAII guard around `run()` after `qjs-main` starts and exited before `qjs-main` returns; permanently transitioned to `2` with `SeqCst` fence + draining back to TLS/global heap before any `$262.agent` / `SharedArrayBuffer` worker thread is spawned).
     - Eliminates macOS `tlv_get_addr` (`87.1 ms`) and `RefCell` borrow-flag checks on every `<= 512 B` alloc/dealloc (`731.8 ms` = `5.0%` of Dev10) **even under `--features agents`** (resolving Proto 2's build-config discovery).
  2. **Deferred Cycle-GC registration (`0` new `unsafe`)**:
     - Stop eagerly pushing every newly allocated `ObjectRef` and `ArrayRef` into `GcWeakLists` at creation time.
     - An object or array with only primitive values (or an empty prototype-only container that has never received a heap-container edge) **cannot participate in a reference cycle**. Set a `GC_REGISTERED` header bit (in existing `HeapHeader` flags) and register into `GcWeakLists` lazily on the first insertion of a cycle-capable edge (another `Object`, `Array`, `Function`, `Map`, `Set`, `Proxy`, `Promise`, `Generator`, or custom prototype mutation) or `WeakRef`/`FinalizationRegistry` attachment.
     - Directly targets `meriyah/parse`'s **`158.5 ms` (`12.1%`)** Cycle-GC overhead on acyclic AST nodes + `ObjectRef::from_ready_named`'s weak-list churn across all Dev10 workloads.
- **Expected gain (vs `main` `661691c2`)**:
  - **Development (10)**: **`-2.0% to -3.5%`** (`meriyah -6% to -11%`, `papaparse -2.5% to -4.5%`, `diff -2% to -3.5%`, `immutable -1.5% to -3%`, `moment -1.5% to -3%`).
  - **External (45)**: **`-0.3% to -1.0%`** (`hash-map` and allocation-bearing benchmarks).
  - **Broad+Sentinel (31) & Non-Call 7**: **`~1.000`** (`run_frame_dispatch::<false>` 100% byte-identical!).

### S16.1 — Flat-Header Inline-4 `ObjectData` + Lock-Free Named Property Access (Zero Dispatch CFG Churn, Small Audited `unsafe`)

- **Files**: `crates/qjs-runtime/src/value/layout/{mod.rs,slots.rs,named_store.rs,tests.rs}`, `crates/qjs-runtime/src/value/object/{mod.rs,storage.rs}`, `crates/qjs-runtime/src/bytecode/named_property_cache.rs`, `crates/qjs-runtime/src/bytecode/vm/inline_props.rs`.
- **Changes**:
  1. **Flat-header inline-4 `ObjectData` (`128 B` exact `HeapBox` size class)**:
     - Move `fast_layout_id: Cell<u32>` and `fast_domain: Cell<*const ()>` directly into `ObjectData`'s Cache Line 0 right after `HeapHeader`, updated on every shape transition / dictionary conversion (dictionary mode sets `fast_layout_id = 0` so IC probes miss cleanly).
     - Expand inline storage in `ValueSlots` from `Inline2` (`[Value; 2]`) to **`Inline4` (`[Value; 4]`)** so `size_of::<ObjectData>() == 112 B` and `size_of::<HeapBox<ObjectData>>() == 128 B` (exact size-class fit in `SizeClassAllocator`, verified by `physical_budgets` unit test; eliminates the secondary `Vec<Value>` heap allocation on every 3–4 property object in `meriyah`, `matter-js`, `graphlib`, `moment`, `js-yaml`, and `hash-map`).
  2. **Lock-free `FastStoreCell<NamedStore>`**:
     - Small single-threaded interior-mutability wrapper in `value/layout/`: uses **`RefCell<T>` under `#[cfg(debug_assertions)]`** (so every debug test & fuzzer catches any aliasing/re-entrancy bug immediately!) and **`UnsafeCell<T>` under `#[cfg(not(debug_assertions))]`** behind safe scoped borrow helpers that never call arbitrary JS while held.
     - Single-threaded invariant: JS `ObjectData` instances are strictly realm/thread-local (`!Send`, `!Sync`; `SharedArrayBuffer` workers run isolated runtimes with no shared `ObjectData`).
  3. **In-place IC slot read/write without dispatch CFG churn**:
     - Update `ObjectRef::load_shared_slot_by_id_into` and `store_shared_slot_by_id` to check `fast_layout_id` + `fast_domain` directly on Cache Line 0 and index inline `[Value; 4]` (or overflow slice) with zero `RefCell` borrow/drop and zero `Rc<Layout>` chase.
     - Update `CacheData::get_slow_into` / `get_slow_value` to avoid redundant double-dispatch on poly/mega hits.
     - **Explicitly keep `try_fast_get_named_op`'s dispatch CFG unchanged and do NOT add `black_box(active)`**, avoiding both Proto 1's 10 hoisted `-56(%rbp)` reloads and Proto 1-r2's `rbp 253 -> 280` spill bloat.
- **Expected gain (incremental over S16.0, backed by Proto 1 `8e905ca3` + Proto 1-r2 `a6745555`)**:
  - **Development (10)**: **`-2.0% to -3.0%`** (`matter-js -5% to -7%`, `meriyah -2%`, `js-yaml -2.5%`, `immutable -1.5%`, `moment -1.5%`, `graphlib -2%`).
  - **External (45)**: **`-0.5% to -1.5%`** (`hash-map -3–4%`, `imaging-gaussian-blur -1–2%`, zero non-object regressions).
  - **Broad+Sentinel (31)**: **`-2.0% to -3.5%`** (`property_read -6% to -9%`, `property_write -6% to -8%`, `local_read`/`empty_loop`/`heterogeneous_property_read` neutral `<= 1.010`).

### S16.2 — Lock-Free Dense `ArrayData` + Unified Inline `same_reg` `GetPropNamed` (Small Audited `unsafe`)

- **Files**: `crates/qjs-runtime/src/value/array/{mod.rs,elements.rs}`, `crates/qjs-runtime/src/bytecode/vm/inline_props.rs`, `crates/qjs-runtime/src/bytecode/vm/dispatch.rs`.
- **Changes**:
  1. **Lock-free `FastStoreCell<ArrayElements>` (dense slice fast-path)**:
     - Replace `ArrayData.elements: RefCell<ArrayElements>` with the same `FastStoreCell<ArrayElements>` (`RefCell` in debug, `UnsafeCell` in release) plus a Cache-Line-0 `dense_len_or_zero` / `is_dense` fast indicator so `ArrayRef::direct_dense_index_value` and `GetProp`/`SetProp` dense element reads/writes skip `RefCell::borrow/drop` and non-dense dispatch overhead on `55.5M` array ops in `big.js`, `15.2M` in `matter-js`, and array-heavy External benchmarks (`spectral-norm`, `3d-morph`, `imaging-darkroom`, `imaging-desaturate`, `imaging-gaussian-blur`, `bitops-nsieve-bits`).
     - All sparse, hole-with-prototype-lookup, out-of-bounds, non-writable-length, and exotic/accessor writes still route through the exact existing slow path with no borrows held across callbacks.
  2. **Unified inline `same_reg` `GetPropNamed` (`dst == obj`)**:
     - Eliminate the `dst == obj` inline-arm decline that currently sends `try_fast_get_named_same_reg` out-of-line for **`95.7 ms` (`7.7%` of `matter-js`!)** by reading the slot value into a local `Value` before replacing `regs[dst]` (preserving exact `Value` drop order and refcount safety when `dst == obj`), verified against the `ASM_SUMMARY` `rbp <= 253` and `0` hoisted `-56(%rbp)` reload gates.
- **Expected gain (incremental over S16.1)**:
  - **Development (10)**: **`-1.0% to -2.0%`** (`matter-js -4% to -6%`, `big.js -3% to -5%`, `diff -1%`, `immutable -1%`).
  - **External (45)**: **`-1.5% to -3.5%`** (`imaging-*`, `3d-morph`, `spectral-norm`, `bitops-nsieve-bits`).
  - **Broad+Sentinel (31)**: **`-0.5% to -1.5%`** (`property_read`, array-indexed benchmarks).

### Summary of Expected Stage 16 Value

| Sub-Step | `run_frame_dispatch::<false>` Delta | New `unsafe` | Dev (10) | External (45) | Broad+Sent (31) | Evidence Basis |
|---|---|---|---:|---:|---:|---|
| **S16.0** Runtime excl-thread alloc + deferred Cycle-GC | **`+0 B` (byte-identical)** | `~50` lines (`qjs-cli`) | `-2.0% to -3.5%` | `-0.3% to -1.0%` | `~0.0%` | Part A2 (`732 ms` `Pool`/`tlv` + `158.5 ms` `meriyah` Cycle GC) + Proto 2 `--features agents` discovery |
| **S16.1** Flat-header inline-4 `ObjectData` + lock-free store | **`<= +0 B` (shrinks `~100–250 B`)** | `~35` lines (`value/layout`) | `-2.0% to -3.0%` | `-0.5% to -1.5%` | `-2.0% to -3.5%` | **Measured Proto 1 & 1-r2** (`Dev 0.9744i/0.9860w`, `matter-js 0.882i`, `meriyah 0.977i`, `property_read 0.869i/0.923w`, `property_write 0.892i/0.933w`) |
| **S16.2** Lock-free dense `ArrayData` + inline `same_reg` | `<= +150 B` | `~35` lines (`value/array`) | `-1.0% to -2.0%` | `-1.5% to -3.5%` | `-0.5% to -1.5%` | Part A2 (`95.7 ms` `same_reg` in `matter-js`; `55.5M` dense array ops in `big.js`; `15.2M` in `matter-js`) |
| **Cumulative Stage 16 Target** | **`<= +150 B` net** | **`~120` lines isolated** | **`-4.5% to -8.0%`** | **`-2.0% to -5.5%`** | **`-2.5% to -5.0%`** | Portfolio **`-3.0% to -6.0%`**; Dev vs NG **`~1.17–1.22×`**, Ext vs NG **`~0.86–0.89×`** |

---

## 3. Correctness and `unsafe` Review Plan

No correctness waiver or silent fallback.

### 3.1 Soundness Invariants & `unsafe` Surface

1. **S16.0 exclusive-thread allocator handoff (`crates/qjs-cli/src/allocator.rs`, `~50` lines `unsafe`)**:
   - **Invariant**: The exclusive `UnsafeCell<Pool>` is accessed **only** when `ALLOC_MODE.load(Ordering::Relaxed) == MODE_EXCLUSIVE` AND the current thread matches `OWNER_THREAD_ID` (cached in a tiny non-TLS/fast check or guaranteed by `MODE_EXCLUSIVE` only being set while `qjs-main` is the sole user thread running and the parent thread is blocked inside `handle.join()`).
   - **Multi-thread / `agents` safety**: Before any `$262.agent` worker thread is spawned (or whenever `#[cfg(test)]` is active), `disable_exclusive_allocator()` transitions `ALLOC_MODE` to `MODE_MULTI_THREADED` (`SeqCst`), drains any exclusive-pool free-list pointers into the system/TLS backing safely on the owner thread *before* `thread::spawn`, and permanently routes all subsequent alloc/dealloc calls to the existing TLS `Pool`.
   - **Re-entrancy safety**: Inside `Pool::allocate` / `Pool::release`, no Rust allocation occurs on the fast path; fallback to `System` allocator never touches the exclusive pool while a mutable borrow is live.
   - **Proof**: Every `unsafe` block carries a `// SAFETY:` comment; `debug_assert!` verifies owner thread ID and non-re-entrancy; unit tests exercise pre-handoff, in-handoff, post-handoff, `agents` worker spawn (`21/21` `agents` tests + `289/289` `Atomics` Test262), and multi-threaded stress under Miri / ASan.
2. **S16.1 deferred Cycle-GC registration (`0` new `unsafe`; Amendment 2 exhaustive invariant)**:
   - **Core soundness invariant**: An `ObjectRef` (`flags::GC_REGISTERED = 1 << 14`) or `ArrayRef` (`PackedState::GC_REGISTERED = 32`) may remain unregistered in `GcWeakLists` **only** while it holds zero cycle-capable outgoing edges other than a same-domain `Object` prototype (which has a strictly older creation timestamp and cannot close a cycle without another registered node). Any unregistered object or array **must register (`ensure_gc_registered()`) at the moment it first receives a value, accessor, prototype mutation, internal slot, or `FinalizationRegistry` observation that can participate in a cycle**.
   - **Proof by induction**: Suppose a directed cycle `v_0 -> v_1 -> ... -> v_{k-1} -> v_0` existed with zero registered nodes. Every `Function`, `Proxy`, `Map`, `Set`, and `RealmState` registers unconditionally at creation, so every `v_i` would have to be an unregistered `ObjectRef` or `ArrayRef`. Because unregistered objects/arrays hold zero cycle-capable own values, zero accessors, zero cold/internal slots, and never underwent `set_prototype`, every edge `v_i -> v_{(i+1)%k}` would have to be an initial `[[Prototype]]` edge pointing to an older object — impossible. Therefore every cycle contains at least one registered node, and `collect_cycles_and_sweep_inner`'s transitive `GcVisitor::visit_edges` expansion discovers the entire cycle.
   - **Orphan teardown invariant**: `GcWeakLists::orphaned` is set to `true` in `collect_cycles_and_sweep_orphaned` (`gc.rs`). Both `ObjectData::drop` (`value/object/teardown.rs`) and `ArrayData::drop` (`value/array.rs`) invoke `drop_orphaned()` whenever `ORPHAN_SWEEP` is set **or** `!GC_REGISTERED && domain.gc().is_orphaned()`, guaranteeing host-held unregistered objects/arrays reclaim their orphaned `RealmState`/`AtomDomain` on last-handle drop.
   - **Exhaustive mutation & observation enumeration** (`Value::is_cycle_capable` in `value/access.rs` matches `GcVisitor::visit_value` 1-to-1: `Object | Array | Function | Map | Set | Proxy` -> `true`; `Number | Boolean | Null | Undefined | String | BigInt` -> `false`):

     | Route / Operation | Entry Points | Registration Rule / Proof |
     |---|---|---|
     | **Object creation** | `ObjectRef::from_ready_named` (`value/object.rs`, sole `ObjectData` constructor) | Registers immediately iff `NamedStore::requires_cycle_gc_registration()` (`cold` accessors present, foreign-domain or non-`Object` prototype, or any own slot `is_cycle_capable()`). |
     | **Object property set (ordinary, IC, poly, cached add, global)** | `write_or_create_data_key_impl` (`data_write.rs`), `set_lease` / `write_existing_own_data_property*_if` (`named_properties.rs`), `write_*_slot_by_id_*` (`slot_reads.rs`), `stores.rs` (`write_add_owned`, `write_target`, `write_slow*_in_domain`, `write_dict_fallback*`), `named.rs::write_matched_data` | Calls `ensure_gc_registered()` (outside `RefCell` borrow) whenever `value.is_cycle_capable()`. `append_string_property` mutates only a `JsString` (primitive); `delete_key`, `seal`, `freeze`, `materialize_layout` cannot introduce edges. |
     | **Object `defineProperty` / accessors / class fields** | `define_key` (`named_properties.rs`), `install_shared_class_field` / `install_constant_class_fields` (`class_fields.rs`) | Registers whenever `property.is_accessor() || property.value.is_cycle_capable()` (or any constant class field `is_cycle_capable()`). |
     | **Object prototype change** | `ObjectRef::set_prototype_slot` (`value/object.rs`) | Unconditionally calls `ensure_gc_registered()` whenever `prototype.is_some()`. |
     | **Object internal / cold slots** | `generator_state`, `async_generator_state`, `private_storage`, `set_private_environment`, `set_module_namespace_bindings` (`value/object.rs`), `set_builtin_slot` (`internal_slots.rs` — covers `Promise`, `WeakMap`, `WeakSet`, `WeakRef`, `FinalizationRegistry`, `IteratorHelper`, `DisposableStack`, `Error` cause), `set_typed_array_slots` (`typed_array_methods.rs`) | Every site installing a GC-traced cold/internal slot calls `ensure_gc_registered()`. Pure scalar/byte cold payloads (`DateData`, `StringData`, `ArrayBuffer` bytes, `to_string_tag`) hold zero `GcNode` edges (verified by `ColdPayload::may_hold_gc_edges()` debug assert). |
     | **Array creation** | `ArrayRef::with_storage` (`value/array.rs`, sole `ArrayData` constructor) | Registers immediately iff `elements.iter().any(Value::is_cycle_capable)`. |
     | **Array element writes** | `push_literal_value`, `replace_dense_elements`, `define_plain_elements`, `with_plain_dense_mutation_with_prototype`, `with_dense_writable_elements`, `with_distinct_dense_writable_elements`, `with_dense_hole_tail_append_and_readable_elements`, `try_overwrite_dense_index`, `try_overwrite_dense_index_owned`, `set` (`value/array.rs`); inline `try_overwrite_dense_index_fast` declines when `!gc_registered() && value.is_cycle_capable()` so slow path registers once | Calls `ensure_gc_registered()` (outside `elements` borrow) whenever any inserted value `is_cycle_capable()`. `push_literal_hole`, `pop`, `set_len`, `delete_index` cannot introduce cycle-capable values. |
     | **Array named properties / `defineProperty` / prototype** | `set` (sparse `>= MAX_DENSE_STORAGE_LENGTH`), `set_js_property`, `define_js_property`, `define_symbol_property`, `set_prototype_slot` (`value/array.rs`), `ArrayRef::with_named_mut` (`value/array/named.rs`) | Every site that mutates or materializes `cold.named` unconditionally calls `ensure_gc_registered()`. |
     | **`WeakRef` / `FinalizationRegistry` / `WeakMap` / `WeakSet`** | `finalization_registry.rs::native_finalization_registry_prototype_register`; `gc.rs` ephemeron solver | `FinalizationRegistry.prototype.register` bumps `allocation_debt` and registers `Object`/`Array` targets so quiescent cleanup scheduling is preserved. `WeakRef::deref()` inspects `HeapWeak::strong_count` directly (acyclic targets drop immediately via RC; cyclic targets are caught by registered cycle partner). `WeakMap`/`WeakSet` containers themselves are registered; ephemeron solver treats unregistered keys outside `index_map` as externally live and discovers keys inside cycles via transitive `visit_edges`. |
   - **Debug enforcement**: `ObjectRef::visit_gc_edges` and `ArrayRef::visit_gc_edges` assert under `#[cfg(debug_assertions)]` that no unregistered object/array holds any cycle-capable own value, accessor, cold GC edge, or materialized array named store.
   - **Verification**: All existing cycle-GC tests (`cycle`, `ephemeron`, `weak_ref`, `finalization_registry`, `runtime_drop`, `fuzzs8`) plus dedicated tests `deferred_gc_registration_skips_primitive_containers_and_registers_on_first_cyclic_edge` and `host_held_unregistered_object_and_array_reclaim_orphaned_domain_on_drop` pass (`2,462/2,462`).
3. **S16.2 `FastStoreCell` & flat-header inline-4 `ObjectData` (`crates/qjs-runtime/src/value/layout/fast_cell.rs`, `5` `unsafe` blocks behind safe API; Amendment 4 exhaustive audit)**:
   - **API-enforced drop-outside-borrow & shape**:
     - `FastStoreCell` lives in a small dedicated module (`crates/qjs-runtime/src/value/layout/fast_cell.rs`, `#![allow(unsafe_code)]`) with `!Send + !Sync` enforced by `PhantomData<*mut ()>`, `RefCell<NamedStore>` under `#[cfg(debug_assertions)]`, `UnsafeCell<NamedStore>` under `#[cfg(not(debug_assertions))]`, `// SAFETY:` on all 5 `unsafe` blocks, and `debug_assert!` checking `fast_layout_id == store.layout_id().get()` and `std::ptr::eq(fast_domain, store.domain().identity_raw_ptr())` on every access.
     - Zero public `unsafe fn`s and **zero raw `&mut NamedStore` / `&mut Value` escape hatch** on `ObjectRef`: every mutation goes through either (a) `FastStoreCell::with_mut` / `try_with_mut` yielding safe `MutStore<'_>` (`crates/qjs-runtime/src/value/layout/mut_store.rs`, zero `unsafe`), which routes **every** displaced `Value`, `Property`, `Prototype`, `Rc<AccessorState>`, replaced `NamedStore`, and `PrototypeState::reparent` work into `DeferredDrops` drained strictly **after** the exclusive borrow ends, or (b) `FastStoreCell`'s private single-slot helpers `write_slot_data_only_owned` / `write_slot_data_only_ref`, which return displaced `Option<Value>` by value out of the borrow scope and call `discard(old)` strictly **after** the borrow ends.
     - `Lookup::remove` moves the removed `Value`/`Rc<AccessorState>` directly into the returned `Property` (dropping zero values inside the borrow), and `MutStore::define_key` / `set_key_if_allowed` / `delete_key` / `any_non_configurable` / `contains_js_string` inspect `Attributes` bitmasks directly without cloning or dropping temporary `Property` descriptors.
     - `ObjectData` is `#[repr(C)]` (`112 B` in release, `HeapBox<ObjectData> == 128 B` exact; `ValueSlots` 2-variant inline-4 `40 B`, zero `unsafe`; `NamedStore` `#[repr(C)]` `72 B` with `values` first so `HeapHeader`, `fast_layout_id`, `fast_domain`, and `slots[0..3]` occupy cache line 0).
   - **Exhaustive `FastStoreCell` borrow-scope audit (100% of call sites in the repository)**:

     | Category & File / Method | Access Kind | What Runs Inside the Borrow & Proof of Non-Re-Entrancy |
     |---|---|---|
     | **Fast-path IC loads** (`fast_cell.rs`: `load_shared_slot_by_id_into`, `load_own_version_slot_into`, `load_shared_number_by_id`, `load_poly_shared_by_id_into`, `matches_deferred_guard_cold`) | `with_ref` | Reads `store.slot_value(slot)` / `matches_own_version` / `matches_shared_layout_id` and clones `&Value` (`HeapRc` refcount bump or inline copy) out of the borrow. `*dst = cloned` (which may drop old `*dst`) runs strictly **after** `with_ref` returns. Zero JS, zero drops, zero nested borrows. |
     | **Fast-path IC writes** (`fast_cell.rs`: `write_shared_slot_by_id_{owned,ref}`, `write_poly_shared_slot_by_id_{owned,ref}`) | Private `write_slot_data_only_{owned,ref}` | Calls `prepare_guarded_write()` (mutates only `PrototypeState`'s `Cell` counters), `slot_value_mut(slot)`, `overwrite_if_number` or `std::mem::replace(target, value)`. Returns displaced `Option<Value>` out of the borrow and calls `discard(old)` strictly **after** the borrow ends. Zero JS, zero drops inside borrow, zero nested borrows. |
     | **Lock-free domain check** (`object.rs::is_in_domain` -> `fast_cell.rs::is_in_domain`) | None (`*const ()` read) | Pure `std::ptr::eq(self.fast_domain, domain.identity_raw_ptr())`. No borrow at all. |
     | **Ordinary property reads & probes** (`object/slot_reads.rs`: `own_data_property_read`, `own_data_property_read_string`, `own_data_slot`, `layout_data_slot`, `layout_data_slot_value`, `layout_matches`; `object/named_properties.rs`: `is_sealed`, `is_frozen`, `own_property`, `own_property_js`, `own_symbol_property`, `own_property_symbols`; `object/key_order.rs::own_string_keys_with_enumerability`; `object.rs`: `Debug::fmt`, `domain`, `layout_revision`, `prototype_slot`, `module_namespace_export_property`) | `with_ref` | Pure read-only lookup / key-list / descriptor clone on `NamedStore` (allocates only `Vec`/`Property` clones via `HeapRc::clone`, never calls `GcWeakLists` or JS). `own_property*` / `module_namespace_export_property` read cold bindings only **after** `with_ref` returns. Zero nested `FastStoreCell` borrows (`chain_dependency` and `first_prototype_data` release `self`'s borrow before touching prototype objects). |
     | **External `ObjectRef::with_named` read closures** (`context/realm/construction.rs`, `property/mega_cache.rs`, `value/named.rs`, `bytecode/named_property_cache.rs:1204,1231`, `bytecode/named_property_cache/{stores,misses}.rs`, `bytecode/enumerate_keys_cache.rs:42`, `bytecode/global_binding_cache.rs:313`) | `with_ref` | Pure metadata/slot reads (`layout`, `layout_id`, `mega_epoch`, `version`, `domain().ic_policy()`, `matches_*`, `append_recipe`, `load_guarded_number`, `classify_borrowed_callee`, `probe_slot`, `load_guarded_data`). Zero JS, zero drops of arbitrary values, zero nested `FastStoreCell` borrows (verified by `value/named.rs::chain_dependency` & `first_prototype_data` releasing `o`'s borrow first). |
     | **Ordinary data writes & definitions** (`object/data_write.rs::write_or_create_data_key_impl`; `object/named_properties.rs`: `define_key`, `set_lease`, `write_existing_own_data_property*_if`, `delete_key`, `seal`, `freeze`, `append_string_property`) | `with_mut` (`MutStore`) | Prototype chain walk in `data_write.rs` runs strictly **outside** `with_mut`. All `MutStore` edits (`write_existing_key`, `define_enumerable_data`, `define_key`, `set_key_if_allowed`, `write_existing*_data`, `delete_key`) push every displaced `Value`/`Property`/`AccessorState` into `DeferredDrops` (dropped after borrow ends). `seal`/`freeze` (`transform_descriptors`) mutate only `Rc<Layout>` (no `Value` drops). `append_string_property` mutates only `JsString`'s byte buffer in place. |
     | **Class field installation** (`object/class_fields.rs`: `install_shared_class_field`, `install_constant_class_fields`) | `with_mut` (`MutStore`) | Only admitted for ordinary extensible objects with observer-free values already evaluated before `with_mut`. Uses `MutStore::apply_append_recipe_ref` (unused clone pushed to `DeferredDrops`), `apply_append_batch`, `contains_js_string`, `any_non_configurable`, `define_key`, and `plan.borrow()` (`RefCell<FieldPlans>` on AST, never an `ObjectData`). Zero JS, zero in-borrow drops. |
     | **Layout / prototype / flavor / IC mutations** (`object.rs`: `refresh_named_flavor`, `set_prototype_slot`, `test_set_layout_epoch`; `object/slot_reads.rs`: `materialize_layout`, `enter_prototype_mode_local`; `bytecode/global_binding_cache.rs:374,521,640,718,841`; `bytecode/named_property_cache/stores.rs:90,103,166,218,303,347,399,450`; `value/named.rs:299`) | `with_mut` (`MutStore`) | `set_prototype` / `set_flavor` push displaced `Prototype` AND `(PrototypeState, new_proto)` reparenting into `DeferredDrops`, so `Prototype::enter_prototype_mode` and old-prototype drop run strictly **after** the borrow ends. `stores.rs` / `global_binding_cache.rs` use `MutStore::overwrite_guarded_data`, `apply_append_recipe_{owned,ref}`, and `materialize_layout`; all displaced values drop after the borrow ends. |
     | **GC tracing & cycle breaking** (`object.rs`: `atom_domain`, `visit_gc_edges`, `clear_own_properties_preserving_prototype`, `clear_cycle_edges`) | `try_with_ref` / `try_with_mut` | GC runs only at safepoints (`drain_promise_jobs`, `Runtime::drop`, `drop_orphaned` — never inside any `FastStoreCell` borrow). `clear_cycle_edges` / `clear_own_properties_preserving_prototype` move children into `pending` and place the replaced old `NamedStore` in `DeferredDrops::old_store` so it drops strictly **after** the borrow ends. |
     | **Unique-ownership teardown** (`object/teardown.rs`: `ObjectRef::release_into`, `ObjectData::drop_orphaned`, `ObjectData::drop`) | `FastStoreCell::get_mut(&mut self)` | Requires `&mut ObjectData` (proven unique by `HeapRc::into_inner` / `Drop::drop` when `strong == 0`). Rust borrow checker statically guarantees exclusivity. |
4. **S16.2 `FastStoreCell<ArrayElements>` & inline `same_reg` (`crates/qjs-runtime/src/value/array/`, `~35` lines `unsafe`)**:
   - **Invariant**: Same non-re-entrant single-threaded invariant as `FastStoreCell<NamedStore>` (debug builds use `RefCell`; replaced `Value`s on `SetProp` are dropped *outside* the mutable borrow scope so a `Drop` chain cannot re-enter `ArrayElements`). For `same_reg` `GetPropNamed` (`dst == obj`), the loaded `Value` is cloned into a temporary register before `regs[dst]` (holding the receiver `ObjectRef`) is dropped, so the receiver stays alive throughout the slot read even if its refcount was 1.
   - **Verification**: Miri (`strict-provenance`, `tree-borrows`, `symbolic-alignment-check`) on `value::array` + `bytecode::vm::unchecked`; targeted `same_reg` unit tests where `obj` has refcount `1` and `obj = obj.prop` drops the old object synchronously.
5. **Mandatory independent review (different model)** before merge to `main`:
   - Audit (a) S16.0's exclusive-thread allocator state machine & `agents` handoff + deferred Cycle-GC edge completeness, (b) S16.1/S16.2's `FastStoreCell` non-re-entrancy & drop-outside-borrow discipline, and (c) Miri + ASan + differential-fuzzing outputs.

### 3.2 Mandatory Verification Matrix

1. **Per sub-step (S16.0–S16.2)**:
   - `./scripts/check-touched.sh --staged --explain`;
   - Focused unit tests + `compare-qjs` fixtures for every new path and negative/fallback edge case:
     - S16.0: exclusive-thread alloc/dealloc stress, `agents` worker spawn disabling exclusive mode (`cargo test --features agents`), deferred GC registration across all cycle topologies (object-object, array-array, object-array, closure-object, getter/setter-object, custom prototype cycle, `WeakRef`/`FinalizationRegistry` on initially primitive-only objects);
     - S16.1: `physical_budgets` (`size_of::<HeapBox<ObjectData>>() == 128` in release), Inline4 transitions (`0->1->2->3->4->5` overflow to `Vec` and delete/dictionary fallback), re-entrant getter mutating the same object under debug `RefCell`, self-referential property overwrite (`o.x = o; o.x = 0`), Miri on `value::layout` + `value::object`;
     - S16.2: dense array read/write/hole/prototype-setter/out-of-bounds/non-writable-length/shrink, `same_reg` (`x = x.a`) with refcount-1 receiver and nested object drop, Miri on `value::array` + `bytecode::vm::unchecked`.
2. **Pre-preview full verification**: Miri (`strict-provenance`, `tree-borrows`, `symbolic-alignment-check`) on `value::layout`, `value::object`, `value::array`, `bytecode::vm::unchecked`, and `qjs-cli::allocator`; ASan release `./scripts/compare-qjs.sh` (`352+/352+`); dual debug binding/poisoning stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` and `+ QJS_FORCE_EVAL_EXPOSURE=1`); debug & release recursion depth probe (`forEach/map/reduce/yield_star >= 1195/1158/1167/490`, release `4096`); differential fuzzer campaign (`>= 2,500` seeds including `fuzzs8` cycle/leak/finalizer checks, `fuzzic`, `fuzzcall`, `fuzzcb`, `0` divergences); release `./scripts/compare-qjs.sh`; full `./scripts/check.sh` (including `portable-value`, `agents`, `perf-counters`).
3. **Before formal acceptance**: complete configured Test262 `--exact --all` comparison (`42,610+/42,610+` + `289/289` `Atomics` with `QJS_AGENTS=1`) with zero gaps, zero lost passes, and no new exclusions.

---

## 4. x86_64 Codegen Proxy Gates (Stop for Repair or Lead Decision)

Measured via `objdump` on the iMac canonical x86_64 release binary (`ASM_SUMMARY` reported for every sub-step; baseline `main` `661691c2`: `Vm::dispatch::<false>` `4,048 B / 959 insns / subq 376 / rbp 227 / pbc 3`, `run_frame_dispatch::<false>` `span = 14,858 B`, `insns = 3,470`, `subq = 152 B`, `rbp = 253`, `pbc = 0`, `regs_ptr = %rbx`, `pc = %r12`):

- **S16.0 (allocator + deferred Cycle GC)**:
  - `run_frame_dispatch::<false>` and `Vm::dispatch::<false>` **100% byte-identical** to `661691c2` (`delta_span == 0`, `delta_insns == 0`, `delta_rbp == 0`, `pbc == 0`).
- **S16.1 (flat-header inline-4 `ObjectData` + lock-free named store)**:
  - `run_frame_dispatch::<false>`: **`span <= 14,858 B`** (must not grow; Proto 1 measured `14,577 B`), **`rbp <= 253`** (no `black_box(active)` spill bloat!), **`0` hoisted `-56(%rbp)` reloads** in `FLAG_*_STATIC` arms, `subq <= 152 B`, `pbc == 0`, `regs_ptr = %rbx`, `pc = %r12`;
  - `Vm::dispatch::<false>`: `span <= 4,112 B`, `pbc <= 3`.
- **S16.2 (lock-free dense `ArrayData` + unified inline `same_reg`)**:
  - `run_frame_dispatch::<false>`: **`span <= 15,008 B`** (`<= +150 B` over `661691c2`), **`rbp <= 253`**, **`0` hoisted `-56(%rbp)` reloads** in `FLAG_*_STATIC` arms, `subq <= 152 B`, `pbc == 0`, `regs_ptr = %rbx`, `pc = %r12`;
  - `Vm::dispatch::<false>`: `span <= 4,112 B`, `pbc <= 3`.
- **Debug stack-frame gate**: debug `forEach/map/reduce/yield_star >= 1195/1158/1167/490`.

---

## 5. Stage Contract, Per-Sub-Step Gates, Attempt Budget, and Kill Criteria

- **Stage acceptance contract** (against `main` `7401c700` / `661691c2`):
  - **3-block preview** (before formal): Development, External, Broad+Sentinel, and 86-case Portfolio **all `< 1.000`** with `3/3` valid blocks and zero measurement issues.
  - **Formal 30-block + held-out** (run by the lead): Development, External, Broad+Sentinel, 86-case Portfolio, and held-out geomean **all `< 1.000`** under the formal precision/health protocol; report cumulative QuickJS-NG ratios and RSS (verifying `128 B` `ObjectData` stays within RSS policy — inline-4 *saves* a secondary `Vec` heap allocation for `>= 3`-property objects while adding `+32 B` for `0..2`-property objects; report exact RSS ratio across all workloads).
- **Per-sub-step gates** (9-pair 40-case iMac screen vs the prior kept sub-step, and cumulatively vs `661691c2`):
  1. **Wall decides**: Target lane improves in **wall** (`< 1.000`; instructions alone do not carry a decision), and **no lane's wall geomean is above `1.003`** against the previous kept sub-step.
  2. **Cases without calls (explicit rule)**:
     - The **6 non-call cases** (`broad/local_read`, `broad/property_read`, `broad/empty_loop`, `broad/global_read`, `broad/property_write`, `broad/branch_arithmetic`) MUST each be **`<= 1.010` in wall** against `main` (`661691c2`).
     - **`sentinel/heterogeneous_property_read` explicit rule**: None of S16.0, S16.1, or S16.2 is aimed at the sentinel's PHR symmetry collapse, so its gate is **"no worse than `main` (`<= 1.010` in wall against `661691c2`)"**. (If any future sub-step or lead-directed repair explicitly targets `heterogeneous_property_read`, its gate tightens to `<= 1.010` vs `963d59b9`.)
  3. All §4 codegen proxy gates pass (`ASM_SUMMARY` reported for every sub-step).
  4. Report all 10 Development cases individually and explain any case regressing `> 1%`.
- **Attempt budget**: **one implementation pass plus at most one repair round (`1 + 1`) per sub-step** (S16.0, S16.1, S16.2).
- **Kill criteria**:
  - If **S16.0**, **S16.1**, or **S16.2** fails its §4 codegen gate, fails to improve its target lane in wall, regresses any lane wall above `1.003` vs the prior kept sub-step, pushes any of the 6 non-call cases above `1.010` wall vs `main`, or pushes `sentinel/heterogeneous_property_read` worse than `main` (`> 1.010` vs `661691c2`) after its single repair round, **`git revert` that sub-step** and proceed with any remaining independent sub-step (S16.0 is independent of S16.1/S16.2; S16.2's dense-array part is independent of S16.1's `ObjectData` layout).
  - If S16.1 increases RSS unexpectedly on `0..2`-property-heavy workloads without offsetting wall/allocation gains, evaluate shrinking inline storage or reverting S16.1 cleanly in its single repair round.
  - If the 3-block preview of the combined retained sub-steps misses `< 1.000` on any of the four aggregates (Development, External, Broad+Sentinel, 86-case Portfolio), **stop and report** to the lead with the per-case data instead of tweaking gates or pushing into formal.

---

## 6. Lead Amendments (Approved atop `d3fd3b5e`)

Recorded before the first Stage 16 runtime commit. These amendments supersede the original sub-step set, order, and gates in §§1–5 wherever they differ:

1. **Amendment 1 — A1 PHR-symmetry finding becomes S16.0 (generalized, tight sentinel gate)**:
   - A branch conditioned on a real instruction property (such as `LHS_LOCAL` in `723297c7`) is **not** a dummy branch; it reflects what the instruction actually does.
   - **Generalize**: state the rule — distinct statically flagged instructions in a repeating sequence must keep distinct branch paths — and implement it where the stamping decision is made (`reg_lower/static_locals.rs`) so it holds for `GetPropNamed`/`GetProp`/`SetNamed`/`SetProp`/`Cmp`/`Add` sequences, not only `Add`. If the general form costs more than the narrow one, measure both and report (a smaller general win is preferred over a larger narrow one).
   - **Screen first on all lanes**: run the 40-case 9-pair iMac screen against `661691c2` before anything else in this stage.
   - **Tight gates**: `sentinel/heterogeneous_property_read <= 1.010` in wall against **`963d59b9`** (not `main`); the other six cases without calls `<= 1.010` wall against `main` (`661691c2`); no lane wall above `1.003` against `main`; `regs_ptr` and `pc` stay callee-saved; `(%rbp)` refs `<= 253`; `pbc == 0`.
   - Record the general rule ("lowering must not make repeated op-pair sequences branch-identical") in [docs/performance-knowledge.md](../../docs/performance-knowledge.md) with the byte-identical bisection as its evidence.
2. **Amendment 2 — `qjs-cli` exclusive-thread allocator REJECTED; keep deferred Cycle-GC registration as S16.1**:
   - The `qjs-cli` exclusive-thread allocator fast-path is rejected (unmeasured because Proto 2 was compiled out under `--features agents`; violates keeping `qjs-cli` thin; introduces global mutable state in the allocator). Propose a library-level allocator solution separately for Stage 17 with a prototype active in the measured build.
   - Keep **deferred Cycle-GC registration** for provably acyclic objects/arrays as **S16.1** (library-level, zero new `unsafe`, targeting `meriyah/parse`'s `158.5 ms` / `12.1%` Cycle GC).
   - Write the soundness invariant in §3.1: **an object or array that was not registered because it held only primitives must register at the moment it first receives a value that can participate in a cycle**, with an exhaustive enumeration of every mutation/observation site (property set, array element set, prototype change, `defineProperty`, getter/setter installation, `WeakRef`/`FinalizationRegistry` observation, internal slots) showing each site either registers or provably cannot introduce a cyclic edge.
3. **Amendment 3 — `--features agents` finding: record, do not change benchmark build**:
   - Recorded in [docs/performance-knowledge.md](../../docs/performance-knowledge.md). Do **not** alter `tools/benchmark/build_cache.py:45` (changing it breaks comparability with every prior baseline).
4. **Amendment 4 — `FastStoreCell` mandatory soundness conditions (S16.2)**:
   - **API-enforced drop-outside-borrow**: the `FastStoreCell` API must return displaced `Value`s so no caller can write a borrow scope that drops a `Value` in place inside the borrow.
   - **Exhaustive borrow-scope audit list**: enumerate every borrow scope in the codebase and prove why no arbitrary JS, getter, setter, Proxy trap, `Drop` of an arbitrary `Value`, or GC-triggering allocation can run inside it.
   - **AGENTS.md shape**: small module, safe API, `// SAFETY:` on every `unsafe` block, `# Safety` on every `unsafe fn`, `debug_assert!` for every invariant, `!Send` / `!Sync` enforced in the type.
   - **Verify before the screen**: run Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on touched modules, ASan `compare-qjs`, and re-entrancy probes (re-entrant getter mutating same object, `o.x = o; o.x = 0`, refcount-1 receiver) *before* queuing the S16.2 screen.
   - Independent review by a different model will audit S16.2 specifically before merge.
5. **Amendment 5 — Re-prototype S16.2 in its actual proposed shape**:
   - Proto 1-r2 included `black_box(active)` (`rbp 280 > 253` and 3 non-call failures). Re-prototype flat-header inline-4 `ObjectData` + `FastStoreCell<NamedStore>` with **no `black_box(active)`** and **no `try_fast_get_named_op` CFG churn** directly atop landed S16.0/S16.1, and screen that before committing to S16.2.
6. **Amendment 6 — Three sub-steps only; dense `ArrayData` and unified `same_reg` deferred to Stage 17**:
   - Final Stage 16 sub-step set and order:
     1. **S16.0**: Generalized PHR-symmetry preservation in static local-authority stamping (`reg_lower/static_locals.rs`).
     2. **S16.1**: Deferred Cycle-GC registration for provably acyclic objects and arrays (`0` new `unsafe`).
     3. **S16.2**: Flat-header inline-4 `ObjectData` (`128 B` `HeapBox`) + API-enforced `FastStoreCell<NamedStore>` (no `black_box(active)`, no `try_fast_get_named_op` CFG churn).
7. **Amendment 7 — RSS is a hard gate on S16.2's own screen**:
   - Peak RSS on S16.2's screen must be **`<= 1.02×` `main` on every Development and External case**, reported per case.
8. **Amendment 8 — Wall-based sub-step decisions**:
   - Keep a sub-step only if its target lane improves in wall, no lane's wall geomean is above `1.003` against the previous kept sub-step, and all 7 cases without calls are `<= 1.010` wall against `main` (with S16.0's tighter sentinel gate `<= 1.010` wall vs `963d59b9`). Otherwise one repair round (`1 + 1` budget), then `git revert`.
   - Before preview: full §3.2 matrix, `./scripts/check.sh`, release & ASan `compare-qjs`, Miri on every touched `unsafe` module, dual debug binding/poisoning stress, debug depth probe, complete Test262 `--exact --all` + `Atomics` agents, and RSS report. Preview: 3-block against `main` `7401c700`, all four lanes `< 1.000`.

### Lead Decision 1 (After S16.0-r1 Non-Call Gate Failure at `3e8f9227`)

Neither Option A nor Option B without cross-layout data: a single-layout screen cannot separate a `mod 32` linker-alignment shift from a real branch-history regression on `empty_loop` and `global_read` (both leave `run_frame_dispatch::<false>` instruction-identical).

- **Measurement**: Re-measure all **seven cases without calls** (`broad/local_read`, `broad/empty_loop`, `broad/property_read`, `broad/branch_arithmetic`, `broad/global_read`, `broad/property_write`, `sentinel/heterogeneous_property_read`) on `3e8f9227` against `661691c2` (plus `sentinel/heterogeneous_property_read` against `963d59b9`) across the 6-variant `tools.benchmark.layout_variants` matrix used by the formal and held-out protocols. Report per case the cross-layout median and spread, plus each variant's `run_frame_dispatch::<false>` link address and dispatch-head `js` `mod 32` position.
- **Fixed decision rule (pre-committed before data)**:
  - **Cross-layout median `<= 1.010` wall for all seven** (with `sentinel/heterogeneous_property_read <= 1.010` vs `963d59b9`) → gate met in substance; keep `3e8f9227` as S16.0 base and proceed to S16.1 and S16.2.
  - **Any case `> 1.010` in the cross-layout median** → regression is real; revert S16.0 per Amendment 8 and proceed to S16.1 and S16.2 on `f8e77e48` (retaining `branch_diversity.rs` receipts in docs).
- **Follow-on knowledge rule**: If the alignment hypothesis is confirmed, state its implication for earlier single-layout screens and record the cross-layout-median rule for small-loop / non-call gates in [docs/performance-knowledge.md](../../docs/performance-knowledge.md).

---

## 7. Implementation & Preview Receipts

### 7.1 S16.0 — Generalized Repeating Op-Pair Branch-Diversity Preservation (`1 + 1` Budget Used; Stopped for Lead Decision)

- **Implementation**: Added `preserve_repeating_pair_branch_diversity` in `crates/qjs-runtime/src/bytecode/reg_lower/branch_diversity.rs` (called from `stamp_static_local_flags` in `static_locals.rs`): within any straight-line run (no interior jump targets or unconditional terminators) of `>= 3` consecutive identical opcode pairs `(op_a, op_b)` with uniform static-stamp polarity and at least one side stamped, withholds `FLAG_*_STATIC` on alternating occurrences (`k = 1, 3, ...`) on the cheaper side (fewest dynamic local checks, ties to `op_b`). Zero changes to `run_frame_dispatch::<false>`, zero new `unsafe`. Verified `2,460/2,460` `qjs-runtime` unit tests (including new test `static_local_stamping_breaks_repeating_op_pair_branch_symmetry` covering `(GetPropNamed, Add)`, `(GetProp, Add)`, `(GetPropNamed, SetPropNamed)`, `(GetPropNamed, CmpConstStrictEqJumpFalse)`, and 2-pair preservation) + 65 Test262 subset cases.
- **Pass 1 (`a82a3d80`, job `20261208T204453Z-t077-s160-screen`, `exit 0`, 843 s, vs `661691c2`)**:
  - `ASM_SUMMARY`: `Vm::dispatch::<false>` `4,048 B / 959 insns / rbp 227 / pbc 3` (structurally identical); `run_frame_dispatch::<false>` `14,858 B / 3,470 insns / subq 152 B / rbp 253 / pbc 0` (**`0` structural instruction diffs** vs `661691c2`; linked at `0x100242100`, `mod 64 = 0`, vs base `0x1002b19b0`, `mod 64 = 48`).
  - **Lanes**: Dev `1.0001i / 1.0028w`, Ext `1.0003i / 1.0026w`, **Broad+Sent `1.0020i / 0.9616w`**, Extra `1.0000i / 1.0044w`, 40-case `1.0008i / 0.9893w`.
  - **Non-Call 7**: `local_read 1.0000i/0.9806w`, **`property_read 1.0159i/0.6918w`** (`-30.8%` wall!), `branch_arithmetic 1.0000i/1.0052w`, `global_read 0.9999i/1.0050w`, `property_write 1.0000i/1.0081w`, **`sentinel/heterogeneous_property_read 1.0102i/0.8197w` vs `main` (`0.9159i / 0.9314w` vs `963d59b9`, PASS `<= 1.010`)**, **`empty_loop 1.0000i/1.0524w` (FAIL `> 1.010`)**.
- **Repair 1 (`3e8f9227`, job `20261208T210406Z-t077-s160-r1-screen`, `exit 0`, 842 s, vs `661691c2`)**:
  - Split `preserve_repeating_pair_branch_diversity` into `reg_lower/branch_diversity.rs` (`#[inline(never)]`).
  - `ASM_SUMMARY`: `Vm::dispatch::<false>` `4,048 B / 959 insns / rbp 227 / pbc 3` (structurally identical); `run_frame_dispatch::<false>` `14,858 B / 3,470 insns / subq 152 B / rbp 253 / pbc 0` (**`0` structural instruction diffs** vs `661691c2`; linked at `0x100259dc0`, again `mod 64 = 0`).
  - **Lanes (ALL THREE formal lanes `< 1.000` wall!)**: **Dev `1.0002i / 0.9966w`** (`diff 0.9834w`, `big.js 0.9814w`, `js-yaml 0.9925w`, `moment 0.9961w`, `graphlib 0.9968w`, `papaparse 1.0013w`, `meriyah 1.0020w`, `immutable 1.0031w`, `lodash 1.0047w`, `matter-js 1.0052w`), **Ext `1.0003i / 0.9963w`**, **Broad+Sent `1.0020i / 0.9538w`**, Extra `1.0000i / 1.0082w`, **40-case `1.0008i / 0.9833w`**.
  - **Non-Call 7**: `local_read 1.0000i/0.9849w`, **`property_read 1.0159i/0.6897w`** (`-31.0%` wall!), `branch_arithmetic 1.0000i/1.0003w`, `property_write 1.0000i/0.9874w`, **`sentinel/heterogeneous_property_read 1.0101i/0.8009w` vs `main` (`0.9160i / 0.9189w` vs `963d59b9`, PASS `<= 1.010`!)**, **`empty_loop 1.0000i/1.0466w` (FAIL `> 1.010`)**, **`global_read 1.0000i/1.0125w` (FAIL `> 1.010`)**.
- **Root cause of `empty_loop` (`1.0466w`) / `global_read` (`1.0125w`) on `i = 1.0000`**:
  - `objdump` of `inner_base.asm` vs `inner_cand.asm` proved `0` structural instruction diffs, with `inner_base` linked at `0x1002b19b0` (`mod 32 = 16`, dispatch-head `js` at `mod 32 = 9..14`, `jmpq *%rax` at `mod 32 = 29`) while both `a82a3d80` (`0x100242100`) and `3e8f9227` (`0x100259dc0`) linked at `mod 32 = 0` (`js` at `mod 32 = 25..30`, following `leaq` crossing `31..5`, `jmpq *%rax` at `mod 32 = 13`).
- **Lead Decision 1 — 6-variant `layout_variants` cross-layout adjudication (`20261208T212505Z-t077-s160-noncall7-layouts`, `exit 0`, `OFFSETS = [0, 16, 64, 240, 512, 1008]`, 9 pairs per variant, `3e8f9227` vs `661691c2`, plus sentinel vs `963d59b9`)**:
  - **Variant `run_frame_dispatch::<false>` link addresses & dispatch-head `js` (`mod 32`)**:
    - `v0` (`+0 B`): base `0x1002b19b0` (`mod32=16`, `js 9..14`), cand `0x100259dc0` (`mod32=0`, `js 25..30`), s14 `0x100194280` (`mod32=0`, `js 25..30`)
    - `v1` (`+16 B`): base `0x1002b19c0` (`mod32=0`, `js 25..30`), cand `0x100259dd0` (`mod32=16`, `js 9..14`), s14 `0x100194290` (`mod32=16`, `js 9..14`)
    - `v2` (`+64 B`): base `0x1002b19f0` (`mod32=16`, `js 9..14`), cand `0x100259e00` (`mod32=0`, `js 25..30`), s14 `0x1001942c0` (`mod32=0`, `js 25..30`)
    - `v3` (`+240 B`): base `0x1002b1aa0` (`mod32=0`, `js 25..30`), cand `0x100259eb0` (`mod32=16`, `js 9..14`), s14 `0x100194370` (`mod32=16`, `js 9..14`)
    - `v4` (`+512 B`): base `0x1002b1bb0` (`mod32=16`, `js 9..14`), cand `0x100259fc0` (`mod32=0`, `js 25..30`), s14 `0x100194480` (`mod32=0`, `js 25..30`)
    - `v5` (`+1008 B`): base `0x1002b1da0` (`mod32=0`, `js 25..30`), cand `0x10025a1b0` (`mod32=16`, `js 9..14`), s14 `0x100194670` (`mod32=16`, `js 9..14`)
  - **Per-case 6-layout wall ratios (`3e8f9227 / 661691c2`, and sentinel vs `963d59b9`)**:
    - `broad/local_read`: median **`0.9975`** (spread `0.0547`: `[0.9732, 1.0279, 0.9783, 1.0068, 0.9894, 1.0057]`, `i=1.0000`) — **PASS**
    - `broad/empty_loop`: median **`1.0008`** (spread `0.1545`: `[1.0468, 0.9548, 1.0485, 0.8981, 1.0478, 0.8940]`, `i=1.0000`) — **PASS** (exact parity flip `1.047` on `v0/v2/v4` vs `0.955/0.898/0.894` on `v1/v3/v5` proves pure `mod 32`/`mod 64` placement!)
    - `broad/property_read`: median **`0.6884`** (spread `0.0608`: `[0.6951, 0.7087, 0.6901, 0.6503, 0.6866, 0.6479]`, `i=1.0159`) — **PASS (`-31.2%` wall across all 6 layouts!)**
    - `broad/branch_arithmetic`: median **`0.9808`** (spread `0.0500`: `[1.0048, 0.9633, 0.9983, 0.9616, 1.0040, 0.9548]`, `i=1.0000`) — **PASS**
    - `broad/global_read`: median **`0.9969`** (spread `0.0546`: `[0.9999, 0.9939, 1.0075, 0.9537, 1.0044, 0.9529]`, `i=1.0000`) — **PASS**
    - `broad/property_write`: median **`1.0036`** (spread `0.0424`: `[1.0039, 1.0372, 1.0076, 0.9997, 1.0034, 0.9948]`, `i=1.0000`) — **PASS**
    - `sentinel/heterogeneous_property_read`: vs `main` median **`0.7958`** (spread `0.0317`: `[0.7886, 0.8031, 0.8047, 0.7840, 0.8073, 0.7756]`, `i=1.0101`); vs **`963d59b9`** median **`0.9259`** (spread `0.0212`: `[0.9155, 0.9367, 0.9157, 0.9307, 0.9237, 0.9281]`, `i=0.9160`) — **PASS (`<= 1.010` vs `963d59b9` across all 6 layouts!)**
  - **Implication for earlier single-layout screens (Stages 11–16)**: A `15.5%` single-layout spread on `empty_loop` (and `4.2%–6.1%` on the other tight non-call loops) means single-layout non-call screens can false-fail or false-pass purely on link address — some earlier OOL sub-steps reverted solely on single-layout non-call microbenchmarks (e.g., Stage 15's `S15.0`/`S15.2` when `run_frame_dispatch::<false>` was unchanged) may have been placement noise rather than real regressions, whereas real predictor regressions (`S15.1` on `heterogeneous_property_read`) reproduced across multiple layouts. Going forward, non-call gates are adjudicated by the `layout_variants` cross-layout median (recorded in `docs/performance-knowledge.md`).
- **Verdict**: **KEPT** (`3e8f9227` is the S16.0 base; all 7 non-call cross-layout medians `<= 1.010`, sentinel vs `963d59b9` `0.9259w`, all 3 formal lanes `< 1.000` wall). Proceeding to S16.1.

### 7.2 S16.1 — Deferred Cycle-GC Registration for Provably Acyclic Objects and Arrays (`1 + 1` Budget Exhausted; Reverted)

- **Implementation (`0789735d`)**: Deferred `GcWeakLists::register_object`/`register_array` for objects and arrays holding only primitive values, zero-new-`unsafe`, guarded by `ObjectData` `GC_REGISTERED` (`1 << 14`) and `ArrayData` `PackedState::GC_REGISTERED` (`32`), with debug-mode invariant assertions in `visit_gc_edges`, orphan-domain fallback in `ObjectData::drop`/`ArrayData::drop`, and exhaustive route enumeration in §3.1 (`2,462/2,462` tests + `65/65` Test262 subset + `portable-value` + `--features agents` GC tests).
- **Pass 1 (`0789735d`, job `20261208T221147Z-t077-s161-screen`, `exit 0`, 1025 s, vs S16.0-r1 `3e8f9227`)**:
  - `ASM_SUMMARY`: `run_frame_dispatch::<false>` `15,008 B (+150 B) / 3,560 insns (+90) / subq 152 B / rbp 258 (+5, FAIL > 253) / pbc 0`.
  - **Lanes vs `3e8f9227`**: Dev `1.0451i / 1.0473w` (`meriyah 1.0133i / 0.9850w`, `papaparse 1.2933i / 1.2420w`, `js-yaml 1.0974i / 1.0688w`, `big.js 1.0430i / 1.0966w`), Ext `1.0094i / 1.0253w`, Broad+Sent `1.0021i / 1.0376w`, Extra `1.0095i / 1.0185w`.
  - **Root causes**: (1) `with_plain_dense_mutation_with_prototype` ran an `O(N)` `elements.iter().any(Value::is_cycle_capable)` scan on every `Array.prototype.push`/`pop`/`shift`, turning dense pushes into `O(N^2)`; (2) inlining 8-way `ValueView` decode + `register_gc_cold` calls inside `run_frame_dispatch::<false>` added `+90 insns / +5 rbp` spills across unrelated handlers (`bitops-bitwise-and 1.0380i`, `math-partial-sums 1.0285i`).
- **Repair 1 (`a951f1db`, job `20261208T223525Z-t077-s161-r1-screen`, `exit 0`, 933 s, vs S16.0-r1 `3e8f9227`)**:
  - Replaced `is_cycle_capable()` with 3-instruction `heap_kind()` check, declined first cycle-capable write into unregistered objects/arrays to existing out-of-line slow paths (zero `register_gc_cold` calls in `run_frame_dispatch::<false>`), and passed `O(added)` `adds_cycle_capable` to `with_plain_dense_mutation`.
  - `ASM_SUMMARY`: `run_frame_dispatch::<false>` `14,878 B (+20 B) / 3,530 insns (+60) / subq 152 B / rbp 252 (-1, PASS <= 253) / pbc 0`; slow path `15,342 B (+110 B)`.
  - **Lanes vs `3e8f9227`**: **Dev `1.0002i / 1.0033w`** (`papaparse 0.9860i / 0.9619w`, `meriyah 0.9994i / 0.9895w`, `lodash 0.9990i / 1.0029w`, `matter-js 1.0012i / 1.0056w`, `immutable 1.0021i / 1.0062w`, `js-yaml 1.0005i / 1.0085w`, `graphlib 1.0005i / 1.0117w`, `diff 1.0059i / 1.0118w`, `moment 1.0011i / 1.0121w`, `big.js 1.0067i / 1.0246w`), **Ext `1.0014i / 1.0070w`**, **Broad+Sent `1.0006i / 1.0087w`**, Extra `1.0015i / 1.0025w`.
  - **Why it missed the lane gate**: `papaparse` (`-3.8%` wall) and `meriyah` (`-1.05%` wall) genuinely benefit from skipping GC registration on primitive-only arrays/objects, but workloads that either attach child objects immediately (paying both the per-write registration guard and later registration) or rarely trigger Cycle GC (`big.js`, `diff`, `moment`, `graphlib`, `External`) pay the inline write-guard and drop-time `is_orphaned` tax across every write/drop, pushing all three lane geomeans above `1.003` wall.
- **Verdict**: **REVERTED** per Amendment 8 (`1 + 1` budget exhausted; Dev `1.0033w` failed `< 1.000` target wall gate and Ext `1.0070w` / Broad+Sent `1.0087w` exceeded `1.003`). Runtime restored identically to S16.0-r1 (`3e8f9227`); proceeding to S16.2.
