# T077 Execution-Core Stage 6: Named-Property IC & String-Key Caching, Captured/Global Binding & Compare Recovery, and Direct-Leaf Call/Return Slimming

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 6 fresh attribution](../diagnostics/T077-stage6-attribution/README.md). Landing order: **S6.1 → S6.2 → S6.3** (three independent, general, zero-`unsafe` mechanisms attacking the three largest actionable OOL pillars of the `1.94×` development gap to QuickJS-NG — `67.0%` of the net gap combined — while eliminating both real Stage 5 regressions and preserving `dispatch::<false> <= 21,504 B`, `subq <= 456`). Each sub-step is its own commit series, separately screened on the iMac for **both hardware instructions AND cycles** on target cases and unaffected controls; any sub-step that does not improve its target cases on both instructions and cycles (or hurts controls beyond noise) is repaired or reverted, never kept blindly. No runtime code is written in this freeze commit.

---

## Lead Amendments

Accepted by lead with the following amendments:

1. **Split S6.1 into two separately screened sub-steps**:
   - **S6.1a**: `property_key_lease` wiring, non-index `StringWrapper` `mono_layout_id` admission (`broad/string_slice` regression), and `try_fast_get_method_named` deduplication.
   - **S6.1b**: `MONO_MEGA_SENTINEL`, `MegaTable` change (gated on counter evidence below), generalized `SharedPoly`, and `SharedPoly` write fast path with 2-recipe `AddEntry`.
   - Landing order: **S6.1a → S6.1b → S6.2 → S6.3**, each with its own §6 screen (instructions **and** cycles) and §5 disassembly row.
2. **Prove `MegaTable` thrashing before resizing**: Add `perf-counters`-only counters splitting misses into mega-table lookups, mega hits, mega misses (empty slot), mega misses (live eviction / conflict), poly-site overflow to mega, and misses with no IC state; report for `moment` and `diff`. Resize/associativity change is applied only if conflict misses are a large share, sized from those counters, with dev-lane RSS reported before and after; otherwise address what the counters show or drop that part of S6.1b.
3. **Drop S6.3 item (5)** (`ColdFrame` pool churn avoidance for `FAST_CALL_SLOPPY_DIRECT`).
4. **`store_into_undefined_slot`**: Safe Rust (`mem::replace` + `debug_assert!` + `mem::forget`); document at each call site why the slot is guaranteed `Undefined`.
5. **`GlobalBindingCache` `Cell` fast fields** (not "lock-free"): Use the exact validity check of the existing `RefCell` state (realm address + binding-cell generation + `globalThis` layout id via `load_shared_slot_by_id_into`); add a multi-realm test if the API permits a second realm in one runtime.
6. **S6.2 `with_captured_local_ref`**: One shared helper reusing the exact guard predicate already used by `try_captured_cell_load`.
7. **Screens & budgets**: Every sub-step must achieve `< 1.000` target geomean on both instructions and cycles with no real control regressions, keeping `dispatch::<false> <= 21,504 B` and `subq <= 456`; otherwise repair once or revert and report honestly.

---

## 1. Frozen Source Base, Baselines, and Stage Choice

- **Frozen source base (`main` HEAD)**: `58a7a980422b27540bd1f5163e3f0daf7fe388e3` (`58a7a980`, merge of accepted Stage 5 runtime `e2a7aab4`, binary SHA `d3ad78a61c85b814c724d8967f9639d39923a3ce6102a02223e7f51e02790fc9`). Branch `agent/t077-exec-core-s6/agy` starts directly at `58a7a980`.
- **Comparison baselines**:
  - **Stage 6 comparison endpoint**: `main` at **`58a7a980`** (Stage 5 standing vs QuickJS-NG, formal 30-block `20261203T143834Z-t077-s5r-formal-b30`: development **1.9367× NG**, external **1.2566× NG**, broad+sentinel **1.4707× NG**; held-out `20261203T143835Z-t077-s5r-heldout` **0.9863×** vs `2aa0bd35`).
  - **Fixed rebuild baseline**: `6663738f` (`20261030T045926Z-core-rebuild-baseline`: dev 2.632× NG, ext 0.911× NG, selection 0.971× NG, sentinel 1.046× NG).
- **Attribution evidence**: Quiet iMac job `20261204T011828Z-t077-s6-main-profile-r2` (`58a7a980`, `2aa0bd35` regression pairs/diffs, and `quickjs-ng` profiles on 10 dev + 6 external cases; **0 intruders**, `21,400` Rust dev samples, `10,693` NG dev samples) + deterministic `perf-counters` across all 86 public cases (`1,094.67M` dev ops), summarized in [T077-stage6-attribution](../diagnostics/T077-stage6-attribution/README.md).
- **Why S6.1 + S6.2 + S6.3 — and why `Value::Int32(i32)` is explicitly deferred**:
  1. **Named-Property IC, Megamorphic & String-Keyed Access (S6.1)** attacks `named_property_ic` (**`12.7%` dev mean / `14.9%` pooled; `+2,378 ms` / `+0.159× NG`**, #3 gap pillar): (a) `NamedStore::get_js_string` (`value/layout/slots.rs:159`) and `ObjectRef::{set_js_property,define_js_property,delete_own_property_js}` bypass `JsString::property_key_lease(domain)`, driving **`15.49M` `property_text_probes`** (`AtomDomain::find_js_string` `0.78%` self / `1.04%` incl; `diff/compare` `7.73M`, `papaparse` `3.25M`, `moment` `1.75M`); (b) `String.prototype` has `flavor == STRING_WRAPPER_FLAVOR != 0`, so `shared_ordinary_layout_id_in` returns `None`, causing `broad/string_slice`'s `0 -> +62s` `CacheData::get_slow_into` regression; (c) `try_fast_get_method_named` expands `fast_get_named_method_into` 3× (`7,056 B`); (d) `moment/dates` suffers **`3.60M` `ic_object_misses` (`15.0%` miss rate)** and `153` samples in `get_slow_into` from 1,024-entry direct-mapped `MegaTable` thrashing, `RefCell<State>` borrow on every mega hit, and `Entries::poly` excluding `Missing`/`InheritedConstant` ways from `SharedOwnPoly`.
  2. **Captured-Operand, Global-Binding & OOL-Compare Recovery (S6.2)** attacks `other` (`bindings_cells_globals` `6.27%` + `vm_ool_arith_cmp_unary` `4.44%`) plus `op_get_prop_named` (`2.34%` incl) — **`+2,925 ms` / `+0.258× NG`** (#1 OOL gap pillar!) and the #1 & #4 external NG gaps (`bitops-bitwise-and` `68.7%`, `math-partial-sums` `43.7%`) plus `broad/top_level_function_call` (`+4.45%` insns regression!): (a) Stage 5 exiled `active.realm_binding_slots` to `#[cold] try_captured_cell_load_cold` / `read_captured_number_cold` and bloated `try_compare_jump_false_general` `1,520 -> 7,824 B` by inlining `GlobalBindingCache::try_load_number` (`data_value`) 4×; (b) `try_fast_get_named_op`, `try_fast_get_method_named`, `try_fast_set_named`, `try_fast_get_prop`, and `try_fast_set_prop` bail all the way out to `handle_segment_miss` -> `op_get_prop_named` / `op_set_prop*` -> `load_local_slow` / `eval_load_local_op` whenever a local operand is a captured closure variable (e.g. module-scope helper objects in `matter-js`, `moment`, `papaparse`, `immutable`); (c) `GlobalBindingCache` takes a `RefCell<GlobalCacheState>` borrow + `NamedPropertyCache::data_value` on every global read/write/update.
  3. **Direct-Leaf Call/Return Slimming & `CLEAN_SIMPLE` Frame Fast Path (S6.3)** attacks `call_return_frame_setup` (**`10.2%` dev mean / `10.8%` pooled; `+2,272 ms` / `+0.204× NG`**, #2 OOL gap pillar, plus `22.5%` of `controlflow-recursive`, `13.9%` of `crypto-md5`, `13.1%` of `crypto-sha1`, `12.3%` of `hash-map`, `29.7%` of `plain_function_call`): `try_fast_direct_leaf_call` (`5,024 B`, #3 symbol at `2.62%`) and `try_fast_call_local` (`5,008 B`, #5 symbol at `1.83%`) each dereference `func.bytecode -> direct_leaf_template()` 3×, emit `10x drop_value_cold` checks when writing into guaranteed-`Undefined` fresh callee slots, re-check `lexical_this`, copy a 136-byte `ActiveFrameCache` on every call/return (including `initialized_mutable_slots`/`realm_binding_slots`/`realm_binding_generation` even for `NO_UPVALUES` frames), and recompute `compute_fast_local_flags` on every return even when `header.written == tpl.local_init_mask as u32`.
  4. **Explicit `Value` representation decision (unchanged 16-byte enum; `Int32` deferred)**:
     - **Size / layout**: `size_of::<Value>() == 16`, 12 variants, zero `unsafe`, zero GC tracing changes.
     - **Why `Value::Int32(i32)` is not chosen for Stage 6**: (a) `Vm::dispatch::<false>` sits at **`21,088 B` / `21,504 B` (`416 B` headroom)** and **`subq $456` (`0 B` frame headroom)**; adding `Value::Int32(i32)` forces 4-way `(Int32|Number)` tag dispatch plus exact JS `NaN`/`-0`/overflow checks (`i32::MIN.checked_neg()`, `0 * -1 => -0.0`, `checked_add/sub/mul` overflow to `f64`, exact `/`/`%`) across `Binary`, `BinaryConst`, `CompareJumpFalse`, `CompareConstJumpFalse`, `UpdateLocal`, `Unary`, and dense array indexing — requiring an estimated **+3–6 KiB** in `dispatch::<false>` and touching **`2,513` `Value::Number` match sites** across `crates/qjs-runtime/src/` (`value/`, `operations.rs`, `conversion.rs`, `gc.rs`, `bytecode/`, `array/`, `typed_array/`, `math.rs`, `number.rs`, `date/`, `json/`, `string/`). (b) On the development lane, the 6 slowest cases (`immutable` `2.41×` .. `papaparse` `2.06×`) are only `10–19%` numeric ops, `matter-js` (`28%` numeric) is `f64` physics where an extra `Int32` tag check hurts, and integer-heavy `big.js/arith` is already `1.26× NG`. (c) **What would have to move out of line if a later stage reopens `Int32`**: `GetProp`/`SetProp` dense array fast paths, `GetPropNamed` inline path, `Unary`, and `UpdateLocal` (~3.5–4.5 KiB combined) would first need to be moved out of `dispatch::<false>` and verified cycle-neutral on `matter-js`/`big.js`/`imaging-*` before adding `Int32` arms, with full audit of all 2,513 `Value::Number` sites, `GcVisitor` (still primitive, zero heap edges), and NaN/`-0`/overflow differential fuzzing.

- **Explicitly out of scope**: `Value` representation changes (`Int32` or `unsafe` NaN-boxing), RegExp `FirstMatcher` rewrite (`4.6%` incl, orthogonal future unit), `unsafe` code, global mutable state, parser/AST changes, or benchmark-shaped recognizers.

---

## 2. Exact Files in Scope, Deletions, and Changed Types/IR/Ops

### 2.1 Files in Scope (By Independent Sub-Step, in Landing Order S6.1 → S6.2 → S6.3)

| Sub-Step | Path | Stage 6 Responsibility |
|---|---|---|
| **S6.1** | `crates/qjs-runtime/src/value/layout/slots.rs`, `value/object/named_properties.rs`, `value/array.rs`, `function/value.rs` | Replace raw `domain.find_js_string(key)` calls in `NamedStore::get_js_string`, `ObjectRef::{set_js_property, define_js_property, delete_own_property_js}`, `ArrayRef::set_js_property`, and `Function::own_property_js` with `key.property_key_lease(domain)` (find-only memoization on `JsString`, never interning on misses and already domain-checked & cleared on COW mutation). |
| **S6.1** | `crates/qjs-runtime/src/value/layout/version.rs`, `value/object/slot_reads.rs`, `bytecode/named_property_cache.rs`, `named_property_cache/{misses,stores}.rs`, `property/mega_cache.rs`, `bytecode/vm/inline_props.rs` | (1) Fix `broad/string_slice`: add `LayoutVersion::shared_non_index_layout_id_in(domain)` admitting `flavor == 0` OR (`flavor == STRING_WRAPPER_FLAVOR` when the site key is non-index, proven by `KeyLease::array_index() == NO_ARRAY_INDEX` at `record_resolution` / `sync_mono_fast_path`), so `String.prototype` hits `mono_layout_id` directly with zero `get_slow_into` hop. (2) Deduplicate `try_fast_get_method_named` in `inline_props.rs` so `fast_get_named_method_into` expands once (`7,056 B -> <= 3,584 B`). (3) Set `mono_layout_id = MONO_MEGA_SENTINEL` (`u64::MAX`, never allocated by `next_layout_id`) when a site transitions to `Entries::Mega` so `get_slow_into` jumps directly to `domain.mega_lookup_into` without `self.state.borrow()`; expand `MegaTable` from 1,024 direct-mapped to **2,048 × 2-way associative (4,096 entries)**, lazily allocated per megamorphic domain. (4) Generalize `SharedOwnPolyData` to `SharedPolyData` (`layout_ids: [u64; 4]`, `slots: [u32; 4]`, `kinds: [u8; 4]` covering `OwnData`, `Missing`, and `InheritedConstant`) so mixed 2–4-way polymorphic sites hit by `LayoutId` scan without `Weak`/`Rc` matching. (5) Fast-path `SharedPolyData` own-writable writes in `stores.rs` by `LayoutId` and allow up to 2 `AddEntry` transition recipes per write site (`add: [Option<AddEntry>; 2]`). |
| **S6.2** | `crates/qjs-runtime/src/bytecode/global_binding_cache.rs`, `bytecode/vm/inline_data.rs` | (1) Add lock-free `Cell` fast fields on `GlobalBindingCache` (`fast_realm_addr: Cell<usize>`, `fast_realm_gen: Cell<u64>`, `fast_layout_id: Cell<u64>`, `fast_slot_flags: Cell<u32>`) mirroring `CacheData` for own-shared `globalThis` data properties (cleared on `GlobalBindingCache::clear()`), bypassing `self.state.borrow()` and `NamedPropertyCache::data_value` on `try_load_into`, `try_load_number`, `try_store_in_realm`, and `try_update_number_in_realm`. (2) Keep `GlobalObjectProp` slow fallback out-of-line (`#[inline(never)]`) so `read_captured_number_inline` no longer inlines `data_value` 4× into `try_compare_jump_false_general` (`7,824 B -> <= 3,200 B`). (3) Restore `active.realm_binding_slots` (`meta.realm.binding_cells().generation() == active.realm_binding_generation`) into the warm path of `try_captured_cell_load` and `read_captured_number_inline` (removing the `+4.45%` insns regression on `broad/top_level_function_call`). |
| **S6.2** | `crates/qjs-runtime/src/bytecode/vm/inline_props.rs`, `bytecode/vm/inline_data.rs` | Add one shared `#[inline(never)]` Tier-B helper `with_captured_local_ref` (borrowing `BindingCell::with_value` under the exact guards of `try_captured_cell_load`: `!direct_eval_with_stack`, `!has_binding_scope`, `!contains_direct_eval`, `scope_cursor_is_none`, `(READONLY_UPVALUES \| DIRECT_MUTABLE_UPVALUES)` or valid `realm_binding_slots`) and invoke it on the local-slot miss path of `try_fast_get_named_op` (via a cold helper, `0 B` added to `dispatch::<false>`), `try_fast_get_method_named`, `try_fast_set_named`, `try_fast_get_prop`, and `try_fast_set_prop` so captured-local property ops stay inside `dispatch::<false>` with zero `handle_segment_miss` bounce and zero receiver `Value::clone`+`drop`. |
| **S6.3** | `crates/qjs-runtime/src/bytecode/frame_bank.rs`, `bytecode/vm_call.rs`, `bytecode/vm_call_fast.rs`, `bytecode/vm_frame_init.rs`, `bytecode/vm/frame_access.rs`, `bytecode/frame_stack.rs` | (1) Add zero-`unsafe` `store_into_undefined_slot` in `frame_bank.rs` (same pattern as `clear_primitive_slot`: `debug_assert!(matches!(old, Value::Undefined)); std::mem::forget(old)`) and a single `FrameStorage::push_clean_direct_leaf` helper taking `(callee, recv, width, argc, dst, flags, lexical_this)` so `try_fast_direct_leaf_call`, `push_borrowed_leaf_frame`, and `eval_shared_stack_direct_leaf` write `prefix[0..2]` and parameter slots with zero `drop_value_cold` checks and zero `lexical_this` re-matching. (2) Unify `DirectLeafTemplate` lookup so `try_fast_direct_leaf_call` and `try_fast_call_local` dereference `func.bytecode -> direct_leaf_template()` once instead of 3×, cutting both helpers from `5.0 KiB -> <= 3.2 KiB`. (3) Pack `FAST_CALL_CLEAN_SIMPLE` (`0x40`) into `func.fast_call_kind` in `resolve_fast_call_kind` when `!tpl.has_dynamic_high_locals && !needs_ref_hooks` and `(NO_UPVALUES | READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES-admitted)`, and skip writing cold `ActiveFrameCache` upvalue fields (`initialized_mutable_slots`, `realm_binding_slots`, `realm_binding_generation`) on `FAST_CALL_NO_UPVALUES` `CLEAN_SIMPLE` pushes/returns. (4) In `load_active_from_top` (`frame_access.rs:1038`), fast-path `header.written == tpl.local_init_mask as u32` to load `tpl.fast_read_locals` / `tpl.fast_assign_locals` / `tpl.fast_local_flags` directly without recomputing `compute_fast_local_flags`. (5) For `FAST_CALL_SLOPPY_DIRECT` functions with `<= 32` locals and zero `sloppy_global_fallback` cells present in `realm` (or static realm generation check), avoid unnecessary `ColdFrame` pool churn where proven safe — or keep `ColdFrame` strictly for frames that actually require per-frame `local_upvalues`. |

### 2.2 Exact Deletions (Zero Dual Paths)

1. **S6.1 deletions**:
   - Raw `domain.find_js_string(key)` bypasses in `NamedStore::get_js_string` and `ObjectRef::{set,define,delete}_*js_property` (replaced by `JsString::property_key_lease`);
   - Duplicate 2nd and 3rd inlined copies of `fast_get_named_method_into` inside `try_fast_get_method_named`;
   - `Entries::SharedOwnPoly` replaced in-place by generalized `Entries::SharedPoly` (single polymorphic fast-path representation, no dual poly variants).
2. **S6.2 deletions**:
   - Redundant 4× inline expansion of `NamedPropertyCache::data_value` inside `GlobalBindingCache::try_load_number` / `try_compare_jump_false_general`;
   - Exile of `active.realm_binding_slots` to `try_captured_cell_load_cold` / `read_captured_number_cold`.
3. **S6.3 deletions**:
   - Triple `func.bytecode -> direct_leaf_template()` dereferences and `store_slot` (`drop_value_cold`) writes onto guaranteed-`Undefined` callee prefix/parameter slots in `try_fast_direct_leaf_call` and `push_borrowed_leaf_frame`;
   - Unconditional `compute_fast_local_flags` recomputation on `CLEAN_SIMPLE` returns when `header.written == tpl.local_init_mask as u32`.

### 2.3 Changed Types / IR / Ops

- **Bytecode / `RegInst` IR**: **Unchanged** (`size_of::<RegInst>() == 12`; zero new or modified `RegOp`s).
- **`Value` enum**: **Unchanged** (`size_of::<Value>() == 16`, 12 variants, zero `unsafe`).
- **`FrameHeader`**: **Unchanged** (`size_of::<FrameHeader>() == 64`, `align_of == 8`).
- **`CacheData`**: **Unchanged size** (`size_of::<CacheData>() <= 112`; `MONO_MEGA_SENTINEL = u64::MAX` reuses existing `mono_layout_id: Cell<u64>`, zero new fields; `SharedPolyData` adds `[u8; 4]` `kinds` inside its existing `Box`).
- **`MegaTable`**: Lazily allocated `2,048 × 2`-way (`4,096` entries, `~224 KiB` only on domains that enter `Entries::Mega`; `0 B` otherwise).
- **`GlobalBindingCache`**: Adds lock-free `Cell` fast fields (`fast_realm_addr`, `fast_realm_gen`, `fast_layout_id`, `fast_slot_flags`: +24 B per global cache site, cleared on `clear()`).

---

## 3. Complete Invariant Matrix

| Surface | Invariant & Mechanical Proof |
|---|---|
| **Environment & binding model (`docs/design/env-model-rewrite.md`)** | Strictly slot-indexed locals + shared `BindingCell`s; zero name-keyed snapshots. S6.2's `with_captured_local_ref` borrows the exact `BindingCell` resolved by `resolve_local_upvalue_cell` under the exact guards of `try_captured_cell_load`; S6.3 preserves `FrameHeader`, `FrameContext`, and `ActivationBorrow::Frame(top_idx)` identically. |
| **Captured cells** | `with_captured_local_ref` NEVER crosses JS execution while holding a `BindingCell` borrow (`cell.with_value` runs strictly callback-free IC/dense-array lookup and releases the borrow BEFORE writing `dst` or calling `drop_value_cold`, mirroring `load_shared_slot_by_id_into`!). TDZ uninitialized cells return `None` from `cell.with_value`, falling back cleanly to `handle_segment_miss` to throw `ReferenceError`. |
| **`with` / direct-`eval` / `arguments`** | Every S6.2 captured-local and global-cache fast path requires `!meta.direct_eval_with_stack() && !active.has_binding_scope() && !meta.bytecode.contains_direct_eval() && meta.scope_cursor_is_none() && active.active_reference_count == 0 && !meta.has_module_imports()`. `with`, direct `eval`, and `arguments`-using functions bypass all fast paths cleanly. |
| **Generators & async suspension (Stage 5 `SavedActiveStorage` & shared-stack callbacks)** | S6.3's `push_clean_direct_leaf` applies only to non-generator, non-async direct-leaf functions (`!func.is_generator && !func.is_async`, enforced in `resolve_fast_call_kind`). `RuntimeServices::active_storage`, `SavedActiveStorage`, `ActivationBorrow::Frame(top_idx)`, and `boundary_depth` unwind semantics remain completely untouched. |
| **Exceptions & `finally`** | Any miss or throwing operation (getter, Proxy trap, TypeError on null/undefined receiver, TDZ ReferenceError, stack overflow) exits the Tier-B helper with `false` (leaving registers unchanged) and routes through the existing `handle_segment_miss` / `raise_in_current_frame` / `unwind_to(boundary_depth)` path, preserving `try`/`catch`/`finally` and `Error().stack` identically. |
| **Re-entrancy & stack depth (depth probe)** | S6.3 preserves `stack_policy.try_push_js_frame` and `stack_policy.check_call_entry` on every frame push and shrinks `try_fast_direct_leaf_call` / `try_fast_call_local` Rust stack frames (`<= 264 B` / `<= 296 B`), preserving `28/28` depth-probe pass and `0` lost depth vs `58a7a980` in both debug and release. |
| **Runtime-drop teardown contract (`host.rs`, `gc.rs`)** | `GlobalBindingCache`'s new `Cell` fast fields store ONLY numeric IDs (`usize`/`u64`/`u32`), zero `Rc`s; `GlobalBindingCache::clear()` resets all `Cell`s to `0`. `MegaTable` and `SharedPolyData` pin zero JS objects, layouts, or key leases (weak-only `Constant`s and `StructuralDependency`s). `JsString::property_key_lease` holds only `WeakKeyLease` (already verified by `property_key_memo_is_find_only_domain_checked_and_cleared_on_mutation`). |
| **`QJS_FORCE_EVAL_EXPOSURE`** | Under `QJS_FORCE_EVAL_EXPOSURE=1`, `finalize_direct_leaf_push_from_top` still checks `self.runtime.binding_debug.forcing()` BEFORE taking `FAST_CALL_CLEAN_SIMPLE`, forcing a `ColdFrame` and calling `force_binding_exposure(first_scope)`. Every S6.2/S6.3 fast path gates on `fast_read_slot_hot` / `active` masks, routing through `BindingCell`s cleanly. |
| **IC invalidation & String wrapper soundness (`docs/design/core-rebuild-objects.md`)** | (1) `StringWrapper` `mono_layout_id` admission is restricted strictly to `is_non_index` keys (`array_index == NO_ARRAY_INDEX`), so virtual string indices (`"0"`, `"1"`, ...) NEVER hit `mono_layout_id` even on `new String("abc")`. (2) `MONO_MEGA_SENTINEL == u64::MAX` can never collide with any live `LayoutId` (`next_layout_id` aborts before `u64::MAX` or caps at `u64::MAX - 1`). (3) `SharedPolyData` `Missing` / `InheritedConstant` ways verify `chain.validity.is_valid()` and weak `constant.copy_data_into(dst)` (dead weak targets miss cleanly). (4) `GlobalBindingCache` fast `Cell`s check `fast_realm_addr == Rc::as_ptr(realm) as usize && fast_realm_gen == realm.binding_cells().generation()` AND `global_this.load_shared_slot_by_id_into(domain, fast_layout_id, slot, dst)` (plus `MONO_WRITABLE_BIT` on writes, never bypassing non-writable / accessor / `globalThis` / lexical shadowing). (5) `QJS_VERIFY_IC=1` verifies every mono, poly, and mega hit; `QJS_DISABLE_IC=1` disables all recording/probing. |

---

## 4. Expected Payoff Estimates (Grounded in `main` `58a7a980`)

> **Note:** All percentages below are planning estimates derived from the `58a7a980` quiet iMac profile (`20261204T011828Z-t077-s6-main-profile-r2`). **Acceptance is by measurement only** (per-sub-step iMac insns+cycles screens, §5 disassembly checks, 3-block preview, and lead-run formal 30-block + held-out comparisons).

| Sub-Step | Measured Surface (`58a7a980`) | Capture Est. | Expected Dev (10) | Expected Ext (45) | Expected Broad+Sent (31) | Key Cases & Regressions Recovered |
|---|---|---:|---:|---:|---:|---|
| **S6.1 — Named-Property IC, Megamorphic & String-Key Caching** | `~4.8%` dev pooled (`find_js_string` 0.79% / 15.49M probes, `get_slow_into` 1.11% / 3.60M `moment` misses, `try_fast_get_method_named` 1.18% / 7.1 KiB, `try_fast_set_named` 0.86%, `NamedStore::get` ~0.85%) | ~35–50% | **−1.5% to −2.5%** | **−1.0% to −2.0%** | **−1.5% to −2.5%** | **Eliminates `broad/string_slice` (+2.4%)**; `moment` (−3–5%), `diff` (−2.5–4%), `papaparse`, `meriyah`, `graphlib`, `js-yaml`, `hash-map`, `polymorphic_call_site`, `heterogeneous_property_read`, `string_key_map_churn`. |
| **S6.2 — Captured-Operand, Global-Binding & OOL-Compare Recovery** | `~4.5%` dev mean (`op_get_prop_named` 2.34% incl, `load_local_slow` + `eval_load_local_op` 1.38%, `try_compare_jump_false_general` 1.23% / 7.8 KiB, `try_fast_global_op` 0.56%); `68.7%` `bitops-bitwise-and`, `43.7%` `math-partial-sums`, `47.0%` `top_level_function_call` | ~35–50% | **−1.5% to −2.5%** | **−2.0% to −3.5%** | **−2.0% to −3.5%** | **Eliminates `broad/top_level_function_call` (+2.7% / +4.45% insns)**; slashes #1 & #4 external NG gaps (`bitops-bitwise-and` −20–30%, `math-partial-sums` −12–20%); speeds `matter-js`, `moment`, `papaparse`, `lodash`, `immutable`, `global_read`, `captured_read`/`write`, `capturing_closure_call`. |
| **S6.3 — Direct-Leaf Call/Return Slimming & `CLEAN_SIMPLE` Fast Path** | `~7.3%` dev mean (`try_fast_direct_leaf_call` 2.62% / 5.0 KiB, `try_fast_call_local` 1.83% / 5.0 KiB, `eval_shared_stack_direct_leaf` 0.60%, return/reload + `1.10M` `ColdFrame` ~2.2%); `22.5%` `controlflow-recursive`, `13–14%` `crypto-md5`/`sha1`, `12.3%` `hash-map`, `29.7%` `plain_function_call` | ~25–38% | **−1.8% to −2.8%** | **−1.5% to −2.5%** | **−2.0% to −3.5%** | Slashes #2, #3, #5, #6 external NG gaps (`controlflow-recursive` −8–12%, `crypto-md5`/`sha1`, `hash-map`); speeds `immutable`, `lodash`, `moment`, `meriyah`, `js-yaml`, `graphlib`, `plain_function_call`, `recursive_call_tree`, `method_call`. |
| **Total Stage 6 Projection (Multiplicative)** | **~16.6% direct Tier-B/IC/Call surface** | — | **−4.7% to −7.6%** (`0.924–0.953×`) | **−4.4% to −7.8%** (`0.922–0.956×`) | **−5.4% to −9.2%** (`0.908–0.946×`) | **Dev: `1.94× -> ~1.79–1.85× NG`**; **Ext: `1.26× -> ~1.16–1.20× NG`**; **Broad+Sent: `1.47× -> ~1.34–1.39× NG`**; **Held-out: `< 1.0`**; removes both real Stage 5 regressions. |

---

## 5. Mandatory x86_64 Release Disassembly Checks

Verified on the iMac against the canonical release binary (`nm` + `objdump -d`) after **each** sub-step (S6.1, S6.2, S6.3) and before formal timing:

| Check | `main` (`58a7a980`) Baseline | Stage 6 Target | How Verified |
|---|---:|---:|---|
| `Vm::dispatch::<false>` text size | 21,088 B | **`<= 21,504 B`** (`0 B` growth in S6.1/S6.2; `<= 21,088 B` expected after S6.3) | `objdump -d` span |
| Combined `Vm::dispatch::<false>` + `<true>` | 43,504 B | **`<= 44,032 B`** | `objdump -d` sum |
| `Vm::dispatch::<false>` stack frame (`subq $N, %rsp`) | 456 B | **`<= 456 B`** (zero stack-frame growth) | Prologue `subq` |
| `try_fast_get_method_named` text size | 7,056 B | **`<= 3,584 B`** (after S6.1 deduplication) | `objdump -d` span |
| `try_compare_jump_false_general` text size | 7,824 B | **`<= 3,200 B`** (after S6.2 OOL global load) | `objdump -d` span |
| `try_fast_direct_leaf_call` / `try_fast_call_local` text size | 5,024 B / 5,008 B | **`<= 3,200 B` each** (after S6.3 unification) | `objdump -d` span |
| `drop_value_cold` call count inside `try_fast_direct_leaf_call` | 10 | **`<= 2`** (zero on fresh `Undefined` callee slots) | `objdump -d` grep |
| `broad/empty_loop` retired instructions & cycles vs `58a7a980` | 26.44B (200M iters) | **`<= 1.000×` insns, `<= 1.02×` cycles** | iMac screen |
| `size_of::<Value>()`, `RegInst`, `FrameHeader`, `CacheData` | 16 / 12 / 64 / `<= 112` B | **Unchanged** (compile-time `const _: ()` asserts) | Build assert |

---

## 6. Per-Sub-Step iMac Screen Protocol (Instructions AND Cycles Required)

**Stage 5 lesson**: Instruction counts alone missed the per-native-call cycle tax in the first S5.1 attempt (`moment` was `1.027` insns but `1.118` cycles and failed held-out). Every Stage 6 sub-step (S6.1, S6.2, S6.3) is screened on the quiet iMac (`scripts/imac-bench.sh run --timing`) with **7 alternating pairs** measuring **BOTH hardware instructions AND cycles** (plus wall context) against the immediately preceding step AND `58a7a980`:

- **S6.1 Screen Cases**:
  - *Targeted*: `dev/moment/dates`, `dev/diff/compare`, `dev/papaparse/csv`, `dev/meriyah/parse`, `dev/graphlib/paths`, `broad/string_slice`, `sentinel/polymorphic_call_site`, `sentinel/heterogeneous_property_read`, `sentinel/prototype_method_call`, `sentinel/string_key_map_churn`, `external/jetstream3-js-subset/hash-map`.
  - *Unaffected controls (must stay `<= 1.005×` insns and within noise on cycles)*: `dev/big.js/arith`, `broad/empty_loop`, `broad/array_allocation`, `external/sunspider-1.0/controlflow-recursive`.
- **S6.2 Screen Cases**:
  - *Targeted*: `dev/matter-js/simulate`, `dev/moment/dates`, `dev/papaparse/csv`, `dev/lodash/transform`, `dev/immutable/persistent`, `broad/top_level_function_call`, `broad/global_read`, `broad/captured_read`, `sentinel/capturing_closure_call`, `external/sunspider-1.0/bitops-bitwise-and`, `external/sunspider-1.0/math-partial-sums`.
  - *Unaffected controls*: `dev/big.js/arith`, `broad/empty_loop`, `broad/property_read`, `broad/string_slice`.
- **S6.3 Screen Cases**:
  - *Targeted*: `dev/immutable/persistent`, `dev/lodash/transform`, `dev/moment/dates`, `dev/meriyah/parse`, `dev/js-yaml/document`, `dev/graphlib/paths`, `broad/plain_function_call`, `broad/method_call`, `sentinel/recursive_call_tree`, `external/sunspider-1.0/controlflow-recursive`, `external/sunspider-1.0/crypto-md5`, `external/sunspider-1.0/crypto-sha1`, `external/jetstream3-js-subset/hash-map`.
  - *Unaffected controls*: `dev/big.js/arith`, `broad/empty_loop`, `broad/property_read`, `broad/array_allocation`.

**Gate**: A sub-step passes only if its targeted-case geomean is **`< 1.000` on BOTH instructions AND cycles**, unaffected controls show no real regression, and §5 disassembly checks pass. Otherwise repair once or revert that sub-step before proceeding.

---

## 7. Risks & Mitigations

| Risk | Mitigation |
|---|---|
| **S6.1: `StringWrapper` `mono_layout_id` aliasing index keys on `new String("abc")` or stale prototype after `String.prototype` mutation** | Gate `StringWrapper` `mono_layout_id` strictly on `key.array_index() == NO_ARRAY_INDEX`; `LayoutId` changes on any structural edit to `String.prototype` and `StringWrapper` is excluded from `MONO_WRITABLE_BIT` writes. Test `new String("abc")[0]`, `"abc"[0]`, `String.prototype.slice = ...`, `delete String.prototype.slice`, and cross-realm strings under `QJS_VERIFY_IC=1` and `QJS_DISABLE_IC=1`. |
| **S6.1: `MegaTable` 2-way expansion or `MONO_MEGA_SENTINEL` causes stale hit or cross-domain aliasing** | Reserve `u64::MAX` (`next_layout_id` aborts at `u64::MAX - 1`); `mega_lookup_into` still checks `store.domain().ptr_eq(domain)`, `is_published()`, `layout_id`, `epoch`, `key_id`, `key_recycle_gen`, `validity.is_valid()`, and weak `Constant` upgrade, releasing all `RefCell` borrows before writing `dst`. |
| **S6.2: `with_captured_local_ref` holds a `BindingCell` borrow across a getter/Proxy/drop or bypasses TDZ/`with`/direct-`eval`** | Only runs callback-free IC/dense-array fast paths; clones/copies result into a local before releasing the cell borrow and writing `dst` (`drop_value_cold` never runs inside `cell.with_value`); uninitialized TDZ cells return `None` -> generic slow path throws `ReferenceError`; gated by all `try_captured_cell_load` scope/eval/binding-scope guards. |
| **S6.2: `GlobalBindingCache` lock-free `Cell` fields miss realm `let`/`const` shadowing or non-writable `globalThis` property** | Every fast hit checks `fast_realm_addr == Rc::as_ptr(realm) as usize && fast_realm_gen == realm.binding_cells().generation()` (any top-level `let`/`const`/class/eval declaration bumps `realm.binding_cells().generation()`!) AND `global_this.load_shared_slot_by_id_into` / `write_shared_slot_by_id_*` (`MONO_WRITABLE_BIT` excludes read-only/accessor/`globalThis` properties). |
| **S6.3: `store_into_undefined_slot` overwrites a non-`Undefined` slot (leaking an `Rc`)** | `debug_assert!(matches!(old, Value::Undefined))` + `QJS_POISON_RELEASED_SCOPES=1` verify every fresh callee prefix/parameter slot in all unit, Test262, and fuzzer runs. Zero `unsafe` so a violation can never be UB. |
| **S6.3: Code-layout / IPC drift on `broad/array_allocation` or `broad/empty_loop`** | Screen BOTH cycles and instructions on controls after each sub-step; keep `dispatch::<false>` `<= 21,504 B` and `subq <= 456`. |

---

## 8. Sub-Step Landing Sequence (Each Compiling, `check-touched`-Green, Separately Screened)

1. **S6.1 — Named-Property IC, Megamorphic & String-Key Caching**:
   - Wire `JsString::property_key_lease(domain)` into `NamedStore::get_js_string`, `ObjectRef::{set,define,delete}_*js_property`, `ArrayRef::set_js_property`, `Function::own_property_js`.
   - Admit non-index `StringWrapper` shared layouts to `mono_layout_id` (`String.prototype` fix); deduplicate `try_fast_get_method_named` (`7,056 -> <= 3,584 B`); add `MONO_MEGA_SENTINEL` + 2-way × 2,048 `MegaTable`; generalize `SharedOwnPoly` -> `SharedPoly` (`OwnData`/`Missing`/`InheritedConstant`); fast-path `SharedPoly` writes and 2-recipe `AddEntry`.
   - Add focused tests (under `QJS_VERIFY_IC=1` and `QJS_DISABLE_IC=1`): `new String("abc")[0]` vs `.slice`, mutated/deleted `String.prototype` method, cross-realm string, mixed present/missing/proto-const 4-way polymorphic site, >4-shape megamorphic site with prototype mutation, and 2-shape write transition.
   - *Gate*: `perf-counters` check (`property_text_probes` `15.49M -> < 4M`, `moment` `ic_object_misses` `3.60M -> < 1M`), §5 disasm check, §6 S6.1 iMac insns+cycles screen.
2. **S6.2 — Captured-Operand, Global-Binding & OOL-Compare Recovery**:
   - Add lock-free `Cell` fast fields on `GlobalBindingCache`; keep `GlobalObjectProp` slow fallback OOL so `try_compare_jump_false_general` shrinks `7,824 -> <= 3,200 B`; restore `active.realm_binding_slots` to the warm path of `try_captured_cell_load` & `read_captured_number_inline`.
   - Add shared `with_captured_local_ref` for Tier-B captured-local property ops (`GetPropNamed`, `GetMethodNamed`, `SetPropNamed`, `GetProp`, `SetProp`).
   - Add focused tests: TDZ captured object/property read & write, `with` / direct `eval` shadowing a captured object, global `var` shadowed by subsequent script `let`/`const`, read-only / accessor / `configurable: false` global properties, top-level `let`/`const` loop variables.
   - *Gate*: §5 disasm check, §6 S6.2 iMac insns+cycles screen (verify `broad/top_level_function_call` recovers `<= 0.96×` insns vs `58a7a980`).
3. **S6.3 — Direct-Leaf Call/Return Slimming & `CLEAN_SIMPLE` Frame Fast Path**:
   - Add `store_into_undefined_slot` and `FrameStorage::push_clean_direct_leaf`; unify `DirectLeafTemplate` lookup in `try_fast_direct_leaf_call` / `try_fast_call_local` / `eval_shared_stack_direct_leaf`; pack `FAST_CALL_CLEAN_SIMPLE` into `func.fast_call_kind`; skip cold `ActiveFrameCache` upvalue field writes on `NO_UPVALUES` calls/returns and skip `compute_fast_local_flags` when `header.written == tpl.local_init_mask as u32`.
   - Add focused tests: `CLEAN_SIMPLE` recursive calls with `QJS_POISON_RELEASED_SCOPES=1` & `QJS_FORCE_EVAL_EXPOSURE=1`, `new` construct returning primitive vs object, sloppy vs strict `this` coercion, lexical arrow `this`, and exception unwind across stacked `CLEAN_SIMPLE` + callback frames.
   - *Gate*: `T077-s3a-depth-probe.py` debug & release vs `58a7a980` (0 lost depth), §5 disasm check (`try_fast_direct_leaf_call` & `try_fast_call_local <= 3,200 B`, `dispatch::<false> <= 21,504 B`, `subq <= 456`), §6 S6.3 iMac insns+cycles screen.
4. **S6.4 — 3-block iMac preview (`t077-s6-preview` vs `58a7a980`), at most 1 repair round if needed, full §9.2 correctness gates, & T077 resume update** (lead runs formal 30-block and held-out).

---

## 9. Case Inventories, Correctness Gates, Attempt Budget, and Aggregate Rule

### 9.1 Case Inventories

- **Development lane (10 cases, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External lane (45 cases, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad microbenchmark lane (25 cases, `benchmarks/manifest.json`)** & **Generic sentinel lane (6 cases, `benchmarks/generic-sentinels-manifest.json`)**: combined with development and external for the equal-case selection portfolio (86 public cases total).
- **Held-out lane (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 9.2 Correctness Gates (All Required Before Formal Timing)

1. **Verifiers**: `reg_lower/verify.rs` (debug/test), `QJS_VERIFY_BINDINGS=1`, `QJS_VERIFY_IC=1`, `QJS_POISON_RELEASED_SCOPES=1`.
2. **`./scripts/check.sh`**: format, clippy (default / `agents` / `perf-counters`), `agents` & `perf-counters` tests, full workspace tests (including `runtime_drop` reclamation tests), benchmark-tool tests, context & file-size checks, Test262 subset.
3. **`./scripts/compare-qjs.sh`** (default) and **`QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`**.
4. **Complete configured Test262 `--all --exact`** (`QJS_CLI_PROFILE=release QJS_AGENTS=1`): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; append to `docs/conformance/burndown.jsonl` if counts change.
5. **Depth probe**: `tasks/diagnostics/T077-s3a-depth-probe.py` debug & release against `58a7a980`: **28/28 pass**, **0 `stack-abort`**, **0 lost depth**.
6. **Differential fuzzing**:
   - `tools.binding_fuzz.run` (8,000 seeds = 2,000 × 4 profiles, 6 modes vs `58a7a980` and QuickJS-NG): **0 REGR / 0 INCONS / 0 CHANGED / 0 crashes/timeouts**.
   - Stage 4 reviewer corpus in `/Users/qingyingliu/Code/co-work-space/tmp/t077-s4-review/` (111 repros, `fuzz.py` 7,500 seeds, `fuzz2.py` 3,000 seeds) and Stage 5 reviewer fuzzers in `/Users/qingyingliu/Code/co-work-space/tmp/t077-s5-review/` (`fuzzcb.py` 5,000 release + 5,000 debug seeds, `fuzz.py`/`fuzz2.py`, plus `recfuzz.py` if present) against `58a7a980`: **0 diffs or crashes**.
7. **Dual debug stress**: `cargo test -p qjs-runtime` with `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, both **with** `QJS_FORCE_EVAL_EXPOSURE=1` and **without** it.
8. **0-warning release build** (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §5 x86_64 release disassembly audit.

### 9.3 Aggregate Rule & Attempt Budget

- **Payoff stage rule**: Stage 6 is a **payoff stage**. Under the formal 30-block iMac protocol + held-out acceptance run by the lead, **all four formal aggregates** — **development geomean**, **external aggregate**, **equal-case selection portfolio**, and **held-out geomean** — must be **`< 1.0`** vs `main` (`58a7a980`), with cumulative Rust/NG ratios also reported. Local per-case and RSS limits (1.10× case / 1.05× geomean) are diagnostic reports, not vetoes when all four overall aggregates improve.
- **Attempt budget**: **One implementation pass (S6.1 → S6.2 → S6.3) plus at most one repair round** if a sub-step screen, 3-block preview, disassembly gate, or lead review finds a localized regression or defect. If Stage 6 still fails to beat `58a7a980` on all four formal aggregates, stop and source-revert to `58a7a980` rather than retaining dual paths.

---

## 10. Implementation Receipts (`agent/t077-exec-core-s6/agy`, Final Runtime `22979fda`)

### 10.1 Sub-Step Commits & Per-Step iMac Screens (7 Alternating Pairs)

Base: `main` = `58a7a980` (binary SHA `d3ad78a6...`). Final runtime candidate: **`22979fda`** (binary SHA `69dc5ea4...`). Proposal freeze: `c2f1213b`; lead amendments: `e1710131`.

| Step | Commits | iMac Screen Job | Targets (vs prev: insns / cyc / wall) | Controls (vs prev: insns / cyc / wall) | Targets vs `58a7a980` |
|---|---|---|---|---|---|
| **S6.1a** | `376f6344`, `1f92bef1` | `20261204T020052Z-t077-s61a-r2-screen` | `0.9937 / 0.9778 / 0.9852` (`string_slice 0.9485 / 0.7499 / 0.9025`) | `0.9995 / 0.8875 / 1.0073` (`array_allocation 0.9979`) | `0.9937 / 0.9778 / 0.9852` |
| **S6.1b** | `96864912` | `20261204T021902Z-t077-s61b-screen` + `20261204T023107Z-t077-s61b-rss-disasm` | `0.9993 / 0.9945 / 0.9987` (`moment 0.9877`, `diff 0.9827`) | `1.0000 / 1.0353 / 0.9912` (`array_allocation 1.0000`) | `0.9930 / 0.9323 / 0.9848` |
| **S6.2** | `275f3f37`, `ca4fcf5c`, `59257fef` | `20261204T031243Z-t077-s62-final-screen` | `0.9716 / 0.9493 / 0.9742` (`papaparse 0.9525`, `top_level_function_call 0.9569`) | `1.0013 / 1.1002 / 1.0136` | `0.9703 / 1.0049 / 0.9680` |
| **S6.3** | `d10f22ca`, `a9251bce`, `2d9d9ddc`, `327d7060`, `3d35be51` | `20261204T034931Z-t077-s63-final-screen` + `20261204T040927Z-t077-s63-final-disasm` | `0.9732 / 0.9872 / 0.9842` (`plain_function_call 0.9321`, `method_call 0.9377`) | `0.9998 / 0.9943 / 1.0022` (`array_allocation 1.0000`) | `0.9709 / 0.9722 / 0.9765` |
| **Repair** | `22979fda` | `20261204T043936Z-t077-s6-repair-check` (5 pairs on 12 preview regressions) | Outlined captured-local slow paths (`try_fast_get_prop` `2,480 -> 1,344 B`, `try_fast_set_prop` `3,328 -> 2,928 B`, `try_fast_set_named` `4,864 -> 4,672 B`), removed `&meta` from dense hot paths, packed `SharedPoly` kinds into `slots[29..31]` & dropped `shared_guard_layout_id` chase (`heterogeneous_property_read` `1.0089 -> 0.9981` insns / `0.9148` cyc) | — | — |

### 10.2 Mega-Cache Miss Split (Amendment 2), `perf-counters`, and Dev-Lane Max RSS

- **MegaTable counter proof (pre-S6.1b vs final `22979fda`)**:
  - `development/moment/dates`: pre-S6.1b had `ic_object_misses = 3,601,321`, `ic_mega_lookups = 3,911,651`, `ic_mega_hits = 3,911,634` (**99.9996%** hit rate), **`ic_mega_misses_conflict = 0`**, `ic_mega_insert_evictions = 0`, `ic_mega_misses_empty = 17`, `ic_poly_overflow_to_mega = 5`, `ic_misses_empty_site = 778`, `ic_misses_mono_site = 2,088,071`, `ic_misses_poly_site = 57`, `ic_misses_mega_site = 51`. Root cause was 5× redundant IC re-probing in `prop_ops.rs` (`get_value` → `read_value` → `get_value` → `read_target`), not table conflicts. Per Lead Amendment 2, **dropped `MegaTable` resize/2-way expansion** (retained 1,024-entry direct-mapped table, zero extra table RSS). After S6.1b (`22979fda`): `ic_object_misses = 1,440,694` (**−60.0%**), `ic_mega_hits = 3,911,634 / 3,911,651`, `ic_mega_misses_conflict = 0`, `ic_misses_mono_site = 1,368,057`, `ic_misses_mega_site = 34`.
  - `development/diff/compare`: pre-S6.1b had `ic_object_misses = 120,500`, `ic_mega_lookups = 96,741`, `ic_mega_hits = 57,156` (59.1%), `ic_mega_misses_empty = 1,013`, `ic_mega_misses_conflict = 38,179`, `ic_mega_misses_invalid = 393`, `ic_mega_insert_evictions = 38,180`, `ic_poly_overflow_to_mega = 20`, `ic_misses_mega_site = 118,755`. After S6.1b (`22979fda`): `ic_object_misses = 80,818` (**−33.0%**), `ic_mega_hits = 57,155 / 96,741`, `ic_mega_misses_conflict = 38,179`, `ic_misses_mega_site = 80,111`.
- **Dev-lane `perf-counters` totals (`58a7a980` → `22979fda`)**:
  - `property_text_probes`: `15,490,000` → **`9,267,798`** (**−40.2%**)
  - `ic_object_misses`: `3,736,215` → **`1,529,111`** (**−59.1%**)
- **Dev-lane Max RSS (`20261204T043936Z-t077-s6-repair-check/out/dev-rss.json`, `58a7a980` → `22979fda`)**: geomean **`0.9753×`** (−2.47%; `papaparse` `96.07 -> 81.72 MiB` [0.8507], `diff` `14.82 -> 13.91 MiB` [0.9383], `graphlib` 0.9748, `js-yaml` 0.9787, `meriyah` 0.9872, `immutable` 0.9907, `big.js` 0.9927, `matter-js` 1.0069, `lodash` 1.0109, `moment` 1.0347).

### 10.3 Mandatory §5 x86_64 Release Disassembly Audit

| Symbol / Metric | `58a7a980` | S6.1a (`1f92bef1`) | S6.1b (`96864912`) | S6.2 (`59257fef`) | S6.3 (`3d35be51`) | **Final `22979fda`** | Target |
|---|---:|---:|---:|---:|---:|---:|---|
| `Vm::dispatch::<false>` | 21,088 B (`subq 456`) | 21,088 B (`456`) | 21,088 B (`456`) | 21,072 B (`456`) | 20,832 B (`456`) | **20,960 B (`subq 456`)** | `<= 21,504 B`, `<= 456` (PASS) |
| Combined `dispatch::<false> + <true>` | 43,504 B | 43,504 B | 43,504 B | 42,992 B | 42,512 B | **43,184 B** | `<= 44,032 B` (PASS) |
| `try_fast_get_method_named` | 7,056 B | 4,272 B | 3,712 B | 2,304 B | 2,304 B | **2,304 B** | `<= 3,584 B` (PASS) |
| `try_compare_jump_false_general` | 7,824 B | 7,872 B | 7,872 B | 1,584 B | 1,584 B | **1,584 B** | `<= 3,200 B` (PASS) |
| `try_fast_direct_leaf_call` | 5,024 B (`10` drops) | 5,024 B | 5,024 B | 5,024 B | 3,120 B (`1` drop) | **3,120 B (`subq 264`, `1` drop)** | `<= 3,200 B`, `<= 2` drops (PASS) |
| `try_fast_call_local` | 5,008 B | 5,008 B | 5,008 B | 5,008 B | 816 B (+shared `2,528 B`) | **816 B** (`subq 40`, `0` drops; `push_borrowed_leaf_frame` 2,528 B, `0` drops) | `<= 3,200 B` (PASS) |
| `Value` / `RegInst` / `FrameHeader` / `CacheData` | 16 / 12 / 64 / `<=112` B | unchanged | unchanged | unchanged | unchanged | **16 / 12 / 64 / `<=112` B** | Unchanged (PASS) |

### 10.4 3-Block iMac Preview (`20261204T044545Z-t077-s6-preview-r2`, `22979fda` vs `58a7a980`)

Pre-repair preview (`20261204T040927Z-t077-s6-preview`, `3d35be51`, 3 blocks): dev `0.9942`, ext `0.9994`, broad+sentinel `0.9875`, 86-case portfolio `0.9945` — exposed localized regressions in `try_fast_get_prop`/`try_fast_set_prop`/`try_fast_set_named` and `SharedPoly` (`heterogeneous_property_read 1.0726`, `audio-beat-detection 1.0781`).

Final repair-round 3-block preview (**`20261204T044545Z-t077-s6-preview-r2`**, `22979fda` vs `58a7a980`, `workers-4`, `measurement_issues: []`, 1 light intruder sample below threshold):

| Lane | Cases | Pre-repair (`3d35be51`) | **Final Preview (`22979fda` / `58a7a980`)** | **`22979fda` / QuickJS-NG** |
|---|---:|---:|---:|---:|
| **Development** | 10 | `0.9942` | **`0.9827`** | **`1.8974×`** |
| **External** | 45 | `0.9994` | **`0.9885`** | **`1.2427×`** |
| **Broad + Sentinel** | 31 | `0.9875` | **`0.9862`** (broad `0.9903`, sentinel `0.9690`) | **`1.4528×`** |
| **Equal-case portfolio** | 86 | `0.9945` | **`0.9870`** | **`1.3810×`** |

- **Development cases (`22979fda` / `58a7a980` | / NG)**: `papaparse/csv` **`0.9495`** (`1.9908×`), `immutable/persistent` **`0.9596`** (`2.2779×`), `moment/dates` **`0.9637`** (`2.2097×`), `js-yaml/document` **`0.9662`** (`2.1849×`), `meriyah/parse` **`0.9822`** (`2.2022×`), `diff/compare` **`0.9894`** (`1.6487×`), `matter-js/simulate` **`0.9904`** (`1.6949×`), `graphlib/paths` **`0.9907`** (`1.6547×`), `lodash/transform` `1.0095` (`2.1032×`), `big.js/arith` `1.0292` (`1.2895×`).
- **Stage 5 regression & key target cases**: `broad/string_slice` **`0.9219`** (`0.7724× NG`), `broad/top_level_function_call` **`0.9288`** (`5.1714× NG`), `broad/array_allocation` **`1.0054`** (CI `[0.9889, 1.0087]`, `0.3626× NG`), `broad/global_read` **`0.9368`**, `broad/method_call` **`0.9471`**, `broad/plain_function_call` **`0.9499`**, `sentinel/polymorphic_call_site` **`0.9436`**, `sentinel/prototype_method_call` **`0.9462`**, `sentinel/string_key_map_churn` **`0.9786`**, `sentinel/heterogeneous_property_read` **`0.9837`**, `sunspider/bitops-bitwise-and` **`0.8896`**, `jetstream3/cdjs` **`0.9233`**, `sunspider/math-partial-sums` **`0.9452`**.

### 10.5 §9.2 Final Correctness Gates (All Verified at `22979fda`)

1. **`./scripts/check.sh`**: format, clippy (default / `agents` / `perf-counters`), `agents` (21/21), `perf-counters` (12/12), full workspace tests (2,380 `qjs-runtime` tests including all 23 `tests::runtime_drop::*` reclamation tests + multi-realm `GlobalBindingCache` teardown test), benchmark-tool tests, context & file-size checks, Test262 subset (5,176/5,176). **PASS**.
2. **`./scripts/compare-qjs.sh`** (default) and **`QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`**. **PASS**.
3. **Complete configured Test262 `--all --exact`** (`QJS_CLI_PROFILE=release QJS_AGENTS=1`): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG (`both_pass: 42,602`, `rust_pass_quickjs_ng_nonpass: 70`; counts unchanged vs `docs/conformance/burndown.jsonl`). **PASS**.
4. **Depth probe** (`tasks/diagnostics/T077-s3a-depth-probe.py` debug & release vs `58a7a980`): **28/28 pass**, **0 `stack-abort`**, **0 lost depth** (debug: `forEach 893`, `map 868`, `reduce 903`, `yield_star 415`; release: `yield_star 3950`, all other 23 cases `4096 cap`). **PASS**.
5. **Differential fuzzing**:
   - `tools.binding_fuzz.run` (8,000 seeds = 2,000 × 4 profiles, 6 modes vs `58a7a980` & QuickJS-NG): `MATCH: 5258`, `PRE: 2742`, **0 REGR / 0 INCONS / 0 CHANGED / 0 crashes or timeouts**. **PASS**.
   - Stage 4 & Stage 5 reviewer corpora & fuzzers (`22979fda` vs `58a7a980`): 554 Stage 4 repros (`0` diffs / `0` crashes), `fuzz.py` 7,500 seeds (`0/0`), `fuzz2.py` 3,000 seeds (`0/0`), `fuzzcb.py` 5,000 release seeds (`0/0`) and 5,000 debug seeds (`0/0`), `recfuzz.py` 500 seeds (`0` crashes; only expected non-semantic recursion-depth count prints in `rec1–3.js` and `recfuzz` seed 391 matching NG). **PASS**.
6. **Dual debug stress** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`): **2,380/2,380 pass** without `QJS_FORCE_EVAL_EXPOSURE` and **2,380/2,380 pass** with `QJS_FORCE_EVAL_EXPOSURE=1`. **PASS**.
7. **0-warning release build** (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) & §5 x86_64 disassembly audit (`20261204T043936Z-t077-s6-repair-check`). **PASS**.
