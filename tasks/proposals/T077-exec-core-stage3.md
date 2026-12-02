# T077 Execution-Core Stage 3: Named-Property IC Flattening, Bounded Megamorphic Cache, Latin-1 Atom Lookup, and Call-Trampoline Repair

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 3 fresh attribution](../diagnostics/T077-stage3-attribution/README.md). No Stage 3 runtime code exists at this commit.

---

## 1. Frozen Source Base, Baselines, and Stage Boundary

- **Frozen source base (`main` HEAD)**: `1ad0109cc0d579652edc768d84127cd35aa65141` (`1ad0109c`, `agent/t077-exec-core-s3/agy` branched directly from `1ad0109c`). Includes Stage 2 runtime `a41830c1` ([Stage 2 acceptance](../diagnostics/T077-exec-core-stage2-acceptance.md)) plus the separate array-index-write semantics fix (`28795093`, `1ad0109c`).
- **Baseline references (30-block iMac formal)**:
  - Preceding accepted milestone (Stage 2 on `main`, runtime `a41830c1`): `20261202T071508Z-t077-s2-formal-b30` (`a41830c1` vs Stage 1 `64b59cad`: development **0.9535×** / 2.2431× NG, external **0.8886×** / 1.4452× NG, broad+sentinel **0.9093×** / 1.6753× NG), held-out `20261202T071509Z-t077-s2-heldout` (**0.9722×** wall, 0.9700× insns).
  - Stage 1 milestone (`64b59cad`): `20261202T014046Z-t077-s1-formal-b30` (dev 2.3510× NG, ext 1.6274× NG, broad+sentinel 1.8414× NG).
  - Post-T083 formal baseline (`427b8714`): `20261201T175042Z-t077-post-t083-baseline-b30` (dev 2.649× NG, ext 1.698× NG).
  - Fixed rebuild baseline (`6663738f`): `20261030T045926Z-core-rebuild-baseline` (dev 2.632× NG, ext 0.911× NG, selection 0.971× NG, sentinel 1.046× NG).
- **Attribution evidence**: `20261202T094914Z-t077-s3-main-profile-r2` (`1ad0109c`, 0 intruders, 24,261 dev samples) and `20261202T094607Z-t077-s2-call-regr-attr` (`64b59cad` vs `a41830c1` vs `1ad0109c`, 0 intruders), summarized in [T077-stage3-attribution](../diagnostics/T077-stage3-attribution/README.md).
- **Stage 3 scope boundary (strict)**:
  - **In scope**:
    1. **Named-property IC flattening (zero closure / zero `RefCell` / zero `sret` copies)**:
       - Move `shared_layout_token: Cell<*const Layout>` and `values: Cell<ValueSlots>` outside `RefCell<NamedMeta>` inside `NamedStore` (`80 B`), and box `ObjectData::cold` once (`OnceCell<Box<ColdPayload>>`, `8 B`) so `size_of::<ObjectData>()` remains **96 bytes** (112 B allocator class unchanged).
       - Add inline lock-free `mono_shared_ptr: Cell<*const Layout>` + `mono_shared_slot: Cell<u32>` (bit 31 = writable, backed by the live `Weak<Layout>` in `CacheData::first`) while shrinking `CacheData::local_slot` from `Option<usize>` (`16 B`) to `Option<u16>` (`4 B`), keeping `size_of::<CacheData>() <= 112 B` unchanged.
       - Replace `NamedTarget::load_matched_shared_data` closure/sret reads and `write_matched_data`/`write_matched_object_data_owned` closure writes on ordinary objects with direct slot loads/stores into `&mut regs[dst]`, plus parallel pointer matching on `SharedOwnPoly` without borrowing `RefCell` on the receiver.
       - Flatten monomorphic own-shared and prototype-constant hits in `try_fast_get_method_named` / `try_fast_get_this_method_named` so method calls avoid `NamedTarget` closure and `RefCell` overhead.
    2. **Bounded megamorphic cache on `AtomDomain` (in-segment lookup, never-reused `LayoutId` + `epoch`)**:
       - Replace redundant `Layout::owner: Weak<OwnerState>` (`8 B`, recoverable via `self.domain.shape_owner()`) with a monotonic, never-reused `id: LayoutId(NonZeroU64)` minted by `AtomDomain::next_layout_id()`, keeping `size_of::<Layout>() == 80 B` unchanged.
       - Add a lazily allocated, bounded **1,024-entry** direct-mapped `MegaTable` on `AtomDomain` keyed strictly by `(layout_id: LayoutId, epoch: u64, key_id: KeyId)` — **never** by raw `Rc` address — respecting dictionary `epoch`s, `key_recycle_gen` (for missing/inherited entries), and `StructuralDependency` validity cells.
       - Consult `MegaTable` **in-segment** from `CacheData::get_slow` on `Entries::Mega` (and polymorphic miss) without breaking `'dispatch`, cloning `Rc<Bytecode>`, or entering `op_get_prop_named`.
    3. **Direct Latin-1 atom lookup**:
       - Replace `AtomTable::ascii_entries: NameMap<Box<str>, _>` + `non_ascii_entries: NameMap<JsString, _>` with `latin1_entries: NameMap<Box<[u8]>, Weak<KeyRecord>>` + `wide_entries: NameMap<JsString, Weak<KeyRecord>>`, and expose `AtomDomain::{find_latin1, intern_latin1}`.
       - Delete `as_ascii()` / `std::str::from_utf8` calls on Latin-1 property-name, array-index, and JSON-key lookup paths (`AtomDomain::find_js_string`, `try_intern_js_string`, `NamedTarget::probe_js`, `ObjectRef::virtual_index_property_js`, `property/array.rs`, `json/parser/objects.rs`).
    4. **Stage 2 call/recursion regression repair & captured-cell tightening (explicitly owned by Stage 3)**:
       - Dispatch `RegOp::Call` -> `call_with_discard` and `RegOp::CallResolved` -> `call_resolved_with_discard` directly in `Vm::dispatch`'s `'frame` loop (both are already `#[inline(never)]`), eliminating the 14,784 B / 520 B `handle_call_or_return_miss` trampoline on hot calls while preserving `Vm::dispatch` frame size and debug recursion depth.
       - Drop `prefix[0]` directly in `FrameStorage::pop_header` (always `Value::Function` on JS frames, removing the wasted 4-tag primitive check) and tighten `inline_data::try_captured_cell_load` (#6 symbol overall at 2.20% mean / 2.43% pooled; 12.8% `controlflow-recursive`, 10.4% `recursive_call_tree`, 5.08% `diff/compare`) to write directly into `&mut regs[dst]` without double `u128` shifts, redundant `fast_read_locals` checks, or `clone_local_value` closure `sret`.
  - **Explicitly out of scope (deferred to later stages)**:
    - **Stage 4**: General operand-source resolution in `reg_lower.rs` and compile-time `BindingBoundary` elision (addressing the remaining 35.9% redundant register-shuffling ops in `dispatch_loop_body`).
    - **Stage 5a**: Re-entrant shared-stack native->JS callbacks (`NativeBoundary` reusing `FrameStorage` to eliminate the `1.50M` `nested_vm_constructions` in `lodash`, `immutable`, `string-unpack-code`).
    - **Stage 5b**: Safe `Value::Int32(i32)` variant (conditional on post-Stage-4 re-profile).
    - RegExp matcher optimization (`4.7%` pooled) remains an orthogonal non-VM unit.
    - `unsafe_code = "deny"` remains intact everywhere; zero `unsafe`, zero global mutable state, zero benchmark-shaped recognizers.

---

## 2. Files in Scope

| Path | Stage 3 Responsibility |
| --- | --- |
| `crates/qjs-runtime/src/property/atom.rs` | Mint monotonic never-reused `LayoutId(NonZeroU64)` (`next_layout_id`, abort on overflow above `LAYOUT_ID_MAX`); add `key_recycle_gen: Cell<u32>` incremented only when `free_ids.pop()` recycles a `KeyId`; host lazily allocated bounded 1,024-entry `MegaTable` on `DomainState`; replace `ascii_entries`/`non_ascii_entries` with `latin1_entries: NameMap<Box<[u8]>, Weak<KeyRecord>>` + `wide_entries`; add `find_latin1`, `intern_latin1`, `array_index_from_latin1_bytes`. |
| `crates/qjs-runtime/src/value/layout/{mod.rs, edit.rs, roots.rs, prototype.rs, slots.rs, version.rs, lazy.rs, host.rs, append_recipe.rs, append_batch.rs, string_wrapper.rs, tiny.rs, transitions.rs, value_slots.rs}` | Replace redundant `Layout::owner: Weak<OwnerState>` with `id: LayoutId` (`size_of::<Layout>() == 80 B` preserved); split `NamedStore` into `{ shared_layout_token: Cell<*const Layout>, values: Cell<ValueSlots>, meta: RefCell<NamedMeta> }` (`80 B`, zero outer `RefCell`); synchronize `shared_layout_token` (null unless `!dictionary && !deferred_seed && !transient && flavor == 0`) on every structural transition; add `PROTOTYPE_VALUE_WATCHED` synchronization on prototype-mode entry / value-instability transition; provide lock-free `load_shared_slot_into`, `write_shared_slot_owned` (restoring `Cell<ValueSlots>` before `discard(old)`!), and `mega_lookup_key` returning `(LayoutId, u64)` without raw `Rc` addresses. |
| `crates/qjs-runtime/src/value/object.rs` & `crates/qjs-runtime/src/value/object/{cold.rs, slot_reads.rs, data_write.rs, named_properties.rs, teardown.rs}` | Embed `properties: NamedStore` (`80 B`) directly without outer `RefCell`; change `cold` to `OnceCell<Box<ColdPayload>>` (`8 B`, collapsing inner double-boxing) so `size_of::<ObjectData>() == 96 B` stays intact; add `flags::PROTOTYPE_VALUE_WATCHED` (or bit-63 barrier) checked on lock-free writes; expose direct `ObjectRef::{shared_layout_token, load_shared_slot_into, write_shared_slot_owned}`; remove `as_ascii()`/`from_utf8` in `virtual_index_property_js`. |
| `crates/qjs-runtime/src/value/named.rs` & `crates/qjs-runtime/src/property/array.rs` | Remove `NamedTarget::load_matched_shared_data` closure indirection from ordinary `ObjectRef` hot paths; replace `as_ascii()` in `NamedTarget::probe_js` and `property/array.rs` with direct Latin-1 byte probing (`StringUnits::Latin1`). |
| `crates/qjs-runtime/src/bytecode/named_property_cache.rs` & `crates/qjs-runtime/src/bytecode/named_property_cache/{misses.rs, stores.rs, constants.rs}` | Add `mono_shared_ptr: Cell<*const Layout>` + `mono_shared_slot: Cell<u32>` (bit 31 = writable) on `CacheData` while shrinking `local_slot` to `Option<u16>` (`size_of::<CacheData>() <= 112 B`); upgrade `SharedOwnPoly` to hold `ptrs: [*const Layout; 4]` + `slots: [u32; 4]` alongside `entries: [Entry; 4]` for lock-free 4-way parallel matching; add `get_hot_own_shared_into(&self, object, name, dst)` and `get_slow_into` consulting `AtomDomain`'s `MegaTable` in-segment on `Entries::Mega`/poly miss; populate `MegaTable` on megamorphic resolutions (own data, missing, inherited constant — never accessors/exotics); keep `QJS_DISABLE_IC=1` and `QJS_VERIFY_IC=1` exact. |
| `crates/qjs-runtime/src/bytecode/vm/inline_props.rs` | Rewrite `try_fast_get_named_op` and `fast_get_named_hot` to write directly into `&mut regs[dst]` with zero `Option<Value>` `sret` copies; flatten `try_fast_set_named` / `try_fast_set_named_fused` to hit `write_shared_slot_owned` directly; flatten `try_fast_get_method_named` / `try_fast_get_this_method_named` using direct mono/constant lookup. |
| `crates/qjs-runtime/src/bytecode/vm.rs`, `frame_bank.rs`, `vm/inline_data.rs`, `vm_call.rs` | Dispatch `RegOp::Call` -> `self.call_with_discard` and `RegOp::CallResolved` -> `self.call_resolved_with_discard` directly in `'frame` (removing them from `handle_call_or_return_miss` while keeping `call_with_discard` / `call_resolved_with_discard` `#[inline(never)]`); drop `prefix[0]` directly via `drop_value_cold` in `FrameStorage::pop_header`; tighten `try_captured_cell_load` (single mask check, direct `copy_value_into_slot` into `&mut regs[dst]`, no closure `sret`). |
| `crates/qjs-runtime/src/json/parser.rs` & `json/parser/objects.rs` | Replace `std::str::from_utf8(&bytes[start..end])` + `domain.intern(...)` with `domain.intern_latin1(&bytes[start..end])` and `key.as_ascii()` index check with `array_index_from_latin1_bytes`. |
| `docs/design/core-rebuild-objects.md` & `crates/qjs-runtime/src/bytecode/named_property_cache/tests.rs`, `value/layout/tests.rs`, `property/atom/tests.rs` | Update physical layout note (`NamedStore` 80 B lock-free, `ObjectData` 96 B, `Layout` 80 B with monotonic `LayoutId`, `MegaTable` contract); add focused unit tests covering all §4.5 invariants. |

---

## 3. Exact Deletions (Zero Dual Paths at Stage Exit)

Every replaced mechanism is deleted within Stage 3; no parallel legacy path may remain:

1. **Outer `RefCell<NamedStore>` wrapper on `ObjectData::properties`** (`value/object.rs`) and **closure-wrapped `NamedTarget::load_matched_shared_data` / `write_matched_object_data_owned` on the hot ordinary-object IC path** (`value/named.rs`, `named_property_cache.rs`, `named_property_cache/stores.rs`): deleted. Replaced by lock-free `NamedStore::load_shared_slot_into` and `write_shared_slot_owned`.
2. **Unboxed 16-byte `OnceCell<ColdPayload>` on `ObjectData`** (`value/object.rs`, `value/object/cold.rs`): deleted. Replaced by 8-byte `OnceCell<Box<ColdPayload>>` (flattening inner `DateData`/`StringData`/`SlotData` boxes so cold objects do not double-allocate).
3. **Redundant `Layout::owner: Weak<OwnerState>` field** (`value/layout/mod.rs`, `edit.rs`, `roots.rs`, `tiny.rs`, `transitions.rs`): deleted. Replaced by monotonic `Layout::id: LayoutId` (`8 B`); owner lookups read `self.domain.shape_owner()`.
4. **16-byte `CacheData::local_slot: Option<usize>`** (`named_property_cache.rs`): deleted. Replaced by `Option<u16>` (`4 B`) alongside `mono_shared_ptr` (`8 B`) and `mono_shared_slot` (`4 B`).
5. **Uncached `Entries::Mega` immediate segment-break fallback** (`named_property_cache.rs`, `named_property_cache/misses.rs`): deleted as the first hop. Megamorphic reads probe `AtomDomain::mega_cache` in-segment first; only true misses / accessors / exotics fall through to `op_get_prop_named`.
6. **`AtomTable::ascii_entries: NameMap<Box<str>, _>` and `non_ascii_entries`** (`property/atom.rs`), plus **`as_ascii()` / `std::str::from_utf8` calls** in `AtomDomain::find_js_string`, `try_intern_js_string`, `NamedTarget::probe_js`, `ObjectRef::virtual_index_property_js`, `property/array.rs`, and `json/parser/objects.rs`: deleted. Replaced by `latin1_entries: NameMap<Box<[u8]>, _>` + `wide_entries` and `find_latin1` / `intern_latin1`.
7. **`RegOp::Call` and `RegOp::CallResolved` arms inside `Vm::handle_call_or_return_miss`** (`bytecode/vm.rs`): deleted. Dispatched directly in `'frame` to `call_with_discard` and `call_resolved_with_discard`.

---

## 4. Target Architecture & Semantic Invariants

### 4.1 Lock-Free `NamedStore` and Flattened Monomorphic / Polymorphic IC

`NamedStore` separates hot immutable-shape read/write state from cold structural metadata while keeping all physical sizes identical or smaller:

```rust
// crates/qjs-runtime/src/value/layout/mod.rs (80 B total; NO outer RefCell on ObjectData)
pub(crate) struct NamedStore {
    /// Non-null `Rc::as_ptr(&meta.layout)` IFF `!dictionary && !deferred_seed
    /// && !transient && flavor == 0`; null otherwise.
    shared_layout_token: Cell<*const Layout>, // 8 B
    values: Cell<ValueSlots>,                 // 32 B (zero RefCell borrow!)
    meta: RefCell<NamedMeta>,                 // 40 B (layout: Rc<Layout> 8, cold: 8, prototype: 16, borrow: 8)
}
```

- **Physical size assertions (64-bit, preserved)**:
  - `size_of::<Layout>() == 80` (`id: LayoutId` replaces `owner: Weak<OwnerState>`)
  - `size_of::<NamedStore>() == 80`
  - `size_of::<ObjectData>() == 96` (`NamedStore` 80 + `index_property_count` 4 + `flags` 2 + pad 2 + `OnceCell<Box<ColdPayload>>` 8 = 96 B -> unchanged 112 B allocator class!)
  - `size_of::<Entry>() == 32`
  - `size_of::<CacheData>() <= 112` (`mono_shared_ptr: Cell<*const Layout>` 8 + `mono_shared_slot: Cell<u32>` 4 + `local_slot: Option<u16>` 4 = 16 B, replacing `local_slot: Option<usize>` 16 B)
- **Inline monomorphic own-shared read (`GetPropNamed` / `GetThisPropNamed`)**:
  1. Load `expected = site.cache.mono_shared_ptr.get()`. If `expected == receiver.shared_layout_token()` and `!expected.is_null()` (one `cmpq` + null test, which simultaneously proves ordinary object, non-TypedArray, non-Symbol, non-ModuleNamespace, non-Array.prototype, non-StringIndices, non-dictionary, non-deferred, non-transient, exact shared layout, and same `AtomDomain` because `CacheData::first` holds a live `Weak<Layout>` pinning `expected`'s allocation!):
  2. Read `slot = (site.cache.mono_shared_slot.get() & 0x7fff_ffff) as usize`.
  3. Call `receiver.load_shared_slot_into(slot, &mut regs[dst])`:
     - `let slots = self.0.properties.values.replace(ValueSlots::Empty);`
     - Match `slots` (checking `Heap` / `Two` / `One` without an indirect jump table); extract primitive `f64`/`bool`/`Null`/`Undefined` -> immediately restore `self.0.properties.values.set(slots)` BEFORE `store_number_slot`/`store_bool_slot`/`clear_slot` (exposing zero calls between `replace` and `set` so LLVM DSE eliminates both stores on primitives!).
     - On heap values: `let cloned = clone_heap_value_cold(val); self.0.properties.values.set(slots); store_slot(dst, cloned);` (zero JS can execute during `clone_heap_value_cold`).
     - Zero `RefCell::borrow()`, zero closure call, zero `sret` / `Option<Value>` stack copies!
  4. On `clear_reg != NO_REG`, note we must read `receiver` first (or extract the primitive / clone before clearing `regs[clear_reg]`), matching current semantics when `dst == clear_reg` or `dst != clear_reg`.
- **Lock-free monomorphic own-shared write (`SetPropNamed`)**:
  - In `try_fast_set_named` / `try_fast_set_named_fused` (after checking `!meta.is_global_object`):
    - Check `!expected.is_null() && expected == receiver.shared_layout_token() && (raw_slot & MONO_WRITABLE_BIT) != 0 && !receiver.is_prototype_value_watched()`.
    - Write via `write_shared_slot_owned(slot, value)`:
      ```rust
      let mut slots = self.0.properties.values.replace(ValueSlots::Empty);
      let old = std::mem::replace(slots.get_slot_mut(slot).expect("guarded slot"), value);
      self.0.properties.values.set(slots); // MUST restore BEFORE dropping `old`!
      discard(old);
      ```
    - If `receiver.is_prototype_value_watched()` is true (value-stable prototype holder), misses to `NamedStoreMut::overwrite_guarded_data` -> `before_value_write(true)` -> invalidates prototype constants!
- **Lock-free 4-way `SharedOwnPoly`**:
  - `SharedOwnPoly` stores `Box<SharedOwnPolyData>` with `ptrs: [*const Layout; 4]` (all backed by live `Weak<Layout>` in `entries[0..4].version`), `slots: [u32; 4]`, and `entries: [Entry; 4]`.
  - Reads `let tok = receiver.shared_layout_token();` once with zero `RefCell::borrow()`, matches all 4 pointers in parallel, and calls `receiver.load_shared_slot_into(poly.slots[idx] as usize, dst)`.

### 4.2 Bounded Megamorphic Cache on `AtomDomain` (`MegaTable`)

Lives on `DomainState` (`crates/qjs-runtime/src/property/atom.rs`), lazily allocated as `OnceCell<RefCell<Box<[MegaEntry; 1024]>>>` (or `RefCell<Option<Box<[MegaEntry; 1024]>>>`) on the first `Entries::Mega` miss, so realms without megamorphic sites pay **0 bytes** and every domain is strictly bounded to **1,024 entries (~40–48 KiB)**:

```rust
pub(crate) struct LayoutId(NonZeroU64); // monotonic per AtomDomain, never reused; overflow aborts

#[derive(Clone)]
struct MegaEntry {
    layout_id: u64,                     // 0 = empty; never a raw Rc address!
    epoch: u64,                         // 0 for immutable shared layout; >=1 for dictionary layout
    key_id: u32,                        // KeyId::get()
    key_recycle_gen: u32,               // checked for Missing & InheritedConstant entries
    slot: u32,                          // own data slot index
    kind: u8,                           // 0=Empty, 1=OwnData, 2=Missing, 3=InheritedConstant
    validity: Option<StructuralDependency>, // Rc<Cell<bool>> only; pins NO JS object
    constant: Option<Constant>,         // strictly Weak handles; pins NO JS object
}
```

- **Hash index**: `((layout_id.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (u64::from(key_id.get()).wrapping_mul(0xbf58_476d_1ce4_e5b9))) >> 54) as usize` (10 bits -> `0..1024`).
- **Lookup (in-segment, from `CacheData::get_slow_into`)**:
  1. Require `domain.ic_policy().enabled` and `key.belongs_to(receiver_domain)` (guarantees receiver and key share THIS `AtomDomain`).
  2. Obtain receiver's `(layout_id: LayoutId, epoch: u64)` from `NamedStore`:
     - Only ordinary objects (`named_kind() == Some(0)`) and published layouts (`!needs_publication()`) are admitted; dictionary objects ARE eligible (their `epoch >= 1` is read from `layout.epoch.get()`).
     - Notice: for ordinary shared objects (`!shared_layout_token.is_null()`), `layout_id` can be read without borrowing `RefCell` ONLY if stored or via one cheap borrow of `meta` (which is already on the cold `get_slow` path — megamorphic reads still skip `'dispatch` break, `clone_current_bytecode`, `op_get_prop_named`, `probe_js`, `from_utf8`, `LayoutData::borrow()`, and `IdIndex::probe`!).
  3. Probe `table[idx]`:
     - **`OwnData`**: matches iff `entry.layout_id == layout_id.get() && entry.epoch == epoch && entry.key_id == key.id().get()`. Loads live via `receiver.load_slot_into(entry.slot as usize, dst)`.
     - **`Missing`**: matches iff `entry.layout_id == layout_id.get() && entry.epoch == epoch && entry.key_id == key.id().get() && entry.key_recycle_gen == domain.key_recycle_gen() && entry.validity.as_ref().is_none_or(StructuralDependency::is_valid)`. Stores `Value::Undefined` into `dst`.
     - **`InheritedConstant`**: matches iff `entry.layout_id == layout_id.get() && entry.epoch == epoch && entry.key_id == key.id().get() && entry.key_recycle_gen == domain.key_recycle_gen() && entry.validity.as_ref().is_some_and(StructuralDependency::is_valid)`. Loads `entry.constant.as_ref()?.data()` (weak upgrade; if dead, misses cleanly) into `dst`.
  4. **Never admitted**: `Probe::Accessor`, `Probe::Virtual`, `Probe::Exotic`, un-trackable prototype chains (Proxy in chain -> `chain_dependency()` is `None`), deferred/transient unpublished layouts, foreign-domain receivers.
  5. **Population**: On a megamorphic miss inside `CacheData::read_target`, after `resolve_read` produces a pure `Resolution`, insert `OwnData` / `Missing` / `InheritedConstant` into `domain.mega_cache` (overwriting `table[idx]` directly — strictly bounded, zero growth).

### 4.3 Direct Latin-1 Atom Lookup

- `AtomTable` (`crates/qjs-runtime/src/property/atom.rs`) stores:
  - `latin1_entries: NameMap<Box<[u8]>, Weak<KeyRecord>>` — holds ALL single-byte Latin-1 keys (`0x00..=0xFF`, which is a strict superset of ASCII `0x00..=0x7F`).
  - `wide_entries: NameMap<JsString, Weak<KeyRecord>>` — holds ONLY Wide UTF-16 keys with any code unit `> 0xFF` (including isolated surrogates).
- **Encoding disjointness invariant**:
  - For any `&str` where `text.is_ascii()`, its UTF-8 bytes (`0x00..=0x7F`) are byte-for-byte identical to its Latin-1 code units -> `find`/`try_intern` probes `latin1_entries.get(text.as_bytes())` directly with zero allocation!
  - For any `&str` where `!text.is_ascii()`, convert via `JsString::from(text)` (which stores `U+0080..=U+00FF` as `Latin1(bytes)` and `> U+00FF` as `Wide(units)`) and dispatch on `units()` -> guaranteed single canonical table per string content!
  - For any `&JsString`, `find_js_string` / `try_intern_js_string` dispatches directly on `key.units()`:
    - `StringUnits::Latin1(bytes)` -> `latin1_entries.get(bytes)` (**zero `is_ascii()` scan, zero `std::str::from_utf8`!**)
    - `StringUnits::Wide(_)` -> `wide_entries.get(key)`
  - Expose `AtomDomain::find_latin1(&self, bytes: &[u8])` and `intern_latin1(&self, bytes: &[u8])` for callers that already hold validated Latin-1 slices (e.g., `json/parser/objects.rs`).
  - Replace `key.as_ascii()` in `NamedTarget::probe_js`, `ObjectRef::virtual_index_property_js`, `property/array.rs`, and `json/parser.rs` with direct `StringUnits::Latin1(bytes)` byte checks (`array_index_from_latin1_bytes`, `bytes == b"length"`, `canonical_numeric_index_bytes`).

### 4.4 Stage 2 Call/Recursion Regression Repair & Captured-Cell Tightening

1. **Direct `'frame` dispatch of `RegOp::Call` and `RegOp::CallResolved` (`bytecode/vm.rs`)**:
   - Move `RegOp::Call` -> `self.call_with_discard(slow_inst.a, slow_inst.b, slow_inst.imm as usize, (slow_inst.flags & 0x40) != 0)?` and `RegOp::CallResolved` -> `self.call_resolved_with_discard(...)` directly into the `'frame` `match slow_inst.op` in `Vm::dispatch`, keeping `call_with_discard` (184 B frame) and `call_resolved_with_discard` (264 B frame) `#[inline(never)]`.
   - `handle_call_or_return_miss` retains only `Return` (cold), `CallLocal` (cold fallback), `CallGlobal`, and `New`.
   - Eliminates the 28-instruction / 6-push / `subq $520` / indirect-jump / `addq $520` / 6-pop trampoline on every `RegOp::Call` and `RegOp::CallResolved` while keeping `Vm::dispatch` stack frame and debug recursion depth unchanged!
2. **`FrameStorage::pop_header` prefix[0] drop (`bytecode/frame_bank.rs`)**:
   - `prefix[0]` (`base - PREFIX`) is always `Value::Function` on popped JS frames. Replace `clear_slot(&mut self.registers[base - PREFIX])` (which tests 4 primitive tags only to branch to `drop_value_cold` 100% of the time) with direct `drop_value_cold(std::mem::replace(&mut self.registers[base - PREFIX], Value::Undefined))` (guarded by `if !matches!(old, Value::Undefined)` only for root/test frames).
3. **`try_captured_cell_load` tightening (`bytecode/vm/inline_data.rs`)**:
   - Avoid the redundant `active.fast_read_locals & (1_u128 << slot)` check for `slot < 64` (already checked by `try_private_load`) and eliminate the second `1_u128 << slot` shift.
   - Check the common direct-received-upvalue fast path (`!direct_eval_with_stack && (header.flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0`) first using `u64` low-64 bit tests for `slot < 64`, and copy directly into `&mut regs[dst]` via `cell.copy_value_into(&mut regs[dst as usize])` (using `copy_value_into_slot`), removing `clone_local_value` closure `sret` and `Option<Value>` double-copies!

### 4.5 Complete Semantic Invariant Matrix

| Surface | Invariant & Mechanical Proof |
| --- | --- |
| **Prototype-chain mutation** | Inherited/missing entries in both per-site `CacheData` and `MegaTable` store `StructuralDependency` (`Rc<Cell<bool>>`) armed through every ancestor `PrototypeState`. Any structural mutation on any prototype invalidates the subtree in O(1) (`Cell<bool>::set(false)`). Value writes on a value-stable prototype holder see `PROTOTYPE_VALUE_WATCHED` set on the holder, forcing the write off the lock-free path into `before_value_write(true)` -> `PrototypeState::value_write`, invalidating prototype constants (until value-unstable after 4 writes). |
| **Accessors (getters/setters)** | `mono_shared_ptr` is set ONLY for `DATA \| OWN \| SHARED` (`mono_shared_slot` bit 31 additionally requires `WRITABLE && !WRITE_FORBIDDEN`). `MegaTable` NEVER admits `Probe::Accessor` (always falls through to `op_get_prop_named` -> `accessor()` -> getter invocation with zero borrows held). Reconfiguring an own data property to an accessor transitions to a new shared `Layout` (new `LayoutId` and pointer) or bumps dictionary `epoch`, instantly invalidating every per-site and megamorphic entry. |
| **Proxies** | `Value::Proxy` is a distinct `Value` variant and never enters `ObjectRef` fast paths or `MegaTable`. A `Proxy` anywhere in an object's prototype chain causes `Prototype::enter_prototype_mode` to set `trackable = false` -> `chain_dependency()` returns `None` -> neither `CacheData` nor `MegaTable` can ever admit an inherited or missing outcome over a Proxy chain. Own data properties on ordinary objects still shadow a Proxy prototype per ECMAScript `OrdinaryGet`; deleting that own property changes layout/epoch and restores full Proxy traversal. |
| **`__proto__` (`setPrototypeOf`)** | `NamedStore::rebase` assigns a new prototype-bound `Layout` (new `LayoutId` and pointer) for shared objects, copies + bumps `epoch` for dictionary objects, synchronizes `shared_layout_token`, and calls `PrototypeState::reparent` + `invalidate` if the receiver is a prototype holder. Both receiver and descendant IC/megamorphic entries invalidate immediately. |
| **Dictionary-mode objects** | `NamedStore::shared_layout_token` is ALWAYS `null` when `layout.dictionary == true`, so dictionary objects never enter lock-free `mono_shared_ptr` or `SharedOwnPoly`. In `MegaTable`, dictionary own-data entries are keyed by `(layout.id: LayoutId, layout.epoch: u64, key.id(): KeyId)`. Every structural edit (`define`, `delete`, `reconfigure`, `rebase`, `seal`/`freeze`) bumps `epoch` (or mints a fresh `LayoutId` on `u64::MAX` rollover / `Rc::make_mut` dissociation), instantly invalidating stale entries. While `epoch` is unchanged, the dictionary still owns the live `KeyLease` for `key_id`, proving `key_id` cannot have been recycled. |
| **Multiple realms (same & foreign `AtomDomain`)** | Communicating realms in one `RuntimeGroup` share one `AtomDomain` (one `LayoutId` counter, one `MegaTable`); layouts include prototype identity so Realm A's `Object.prototype` and Realm B's `Object.prototype` produce distinct `LayoutId`s and pointers. Foreign `AtomDomain`s cannot collide on per-site `mono_shared_ptr`/`SharedOwnPoly` because `CacheData` holds a live `Weak<Layout>` pinning the allocation address (disjoint across all live domains). Foreign `AtomDomain`s cannot collide on `MegaTable` because every lookup verifies `key.belongs_to(store.domain())` before probing `store.domain()`'s own `MegaTable`. |
| **KeyId recycling safety** | For `MegaTable::OwnData`, matching `(layout_id, epoch)` proves the exact live `Layout` with zero structural edits, which continuously owns the live `KeyLease` for `key_id` -> `key_id` could NEVER have been recycled into `free_ids`. For `MegaTable::{Missing, InheritedConstant}` (where receiver's `Layout` does not own `key_id`), `AtomDomain::key_recycle_gen: Cell<u32>` increments whenever `free_ids.pop()` recycles any ID, and lookup requires `entry.key_recycle_gen == domain.key_recycle_gen()`. |
| **`Cell<ValueSlots>` re-entrancy & drop safety** | `load_shared_slot_into` never calls JS (only `clone_heap_value_cold`, which only bumps `Rc` refcounts) and restores `Cell<ValueSlots>` immediately. `write_shared_slot_owned` ALWAYS calls `self.values.set(slots)` **before** calling `discard(old)`, so arbitrary transitive drops of `old` observe a 100% consistent `ObjectData`. Debug builds assert `self.meta.try_borrow().is_ok()` on every lock-free access, proving no hot read/write ever overlaps a structural `RefMut<NamedMeta>`. |
| **Debug/IC modes** | `QJS_DISABLE_IC=1` (`!domain.ic_policy().enabled`) disables `mono_shared_ptr`, `SharedOwnPoly`, and `MegaTable` population and lookup completely. `QJS_VERIFY_IC=1` in debug builds verifies EVERY hit (including `mono_shared_ptr`, `SharedOwnPoly`, and `MegaTable`) against pure uncached `resolve(target, name, None)` without replaying accessors or Proxy traps. |

---

## 5. Expected Payoff Arithmetic (Grounded in `main` `1ad0109c` Profiles)

All surfaces are measured self-time fractions from `20261202T094914Z-t077-s3-main-profile-r2` (`24,261` dev samples) and deterministic counters at `1ad0109c`:

| Component | Measured Dev Surface (`1ad0109c`) | Capture Estimate | Expected Dev Geomean Gain | Key Affected Cases |
| --- | --- | --- | ---: | --- |
| **1. Mono & 4-way poly IC flattening** (`load_matched_shared_data` 3.83% mean + caller `RefCell`/6×`sret` in `dispatch` ~1.7% + named sets 1.1% + method-get mono 1.1% + `SharedOwnPoly` 0.5%) | ~8.2% equal-weight mean (~9.5% pooled) | 45–60% | **−3.5% to −4.5%** | `matter-js` (−14% to −18%), `property_read` (−25% to −35%), `property_write` (−20% to −30%), `heterogeneous_property_read` (−15% to −22%), `method_call`, `js-yaml` |
| **2. Bounded `MegaTable` on `AtomDomain`** (`15.34M` `moment` + `1.24M` `meriyah` misses; `op_get_prop_named` 9.40% incl `moment`, 5.44% incl `meriyah`) | ~2.2% equal-weight mean (~3.5% pooled) | 55–70% | **−1.2% to −1.8%** | `moment/dates` (−6% to −9%), `meriyah/parse` (−3% to −5%) |
| **3. Direct Latin-1 atom lookup** (`AtomDomain::find*` 1.08% mean + `from_utf8` property/JSON 0.70% pooled; `10.97%` self `json-parse-financial`) | ~1.8% equal-weight mean | 45–65% | **−0.8% to −1.2%** | `diff/compare` (−2.5% to −4%), `papaparse/csv` (−2% to −3%), `json-parse-financial` (−8% to −13%), `string-unpack-code` (−2% to −3%) |
| **4. Call trampoline & captured-cell repair** (`handle_call_or_return_miss` 0.64% mean + `try_captured_cell_load` 2.20% mean) | ~2.84% equal-weight mean | 35–50% | **−1.0% to −1.5%** | `controlflow-recursive` (−6% to −9%, full recovery of 1.094×), `recursive_call_tree` (−4% to −7%, full recovery of 1.050×), `method_call` (−3% to −5%), `hash-map` (−2% to −4%), `diff/compare` |
| **Total Stage 3 Projection** | **~15.0% direct surface** | — | **−6.5% to −8.5%** (`0.915–0.935×`) | Dev: **2.243× -> ~2.05–2.10× NG**; Ext: **1.445× -> ~1.37–1.39× NG** (−3.5% to −5.5%); Broad+Sent: **1.675× -> ~1.55–1.59× NG** (−5.0% to −7.5%) |

---

## 6. Mandatory x86_64 Release Disassembly Checks

Checked on the iMac against the exact canonical release binary (`nm` + `objdump -d`, no `--timing` required) after each sub-step and before formal timing. Targets are engineering checks reported with exact numbers; acceptance remains the §8.3 aggregate rule:

| Check | `main` (`1ad0109c`) Baseline | Stage 3 Target | How Verified |
| --- | ---: | ---: | --- |
| `Vm::dispatch::<false>` text size | 20,128 B (19.66 KiB) | **`<= 21,504 B`** (stays cleanly inside 32 KiB L1i) | `objdump -d` span |
| Combined `Vm::dispatch::<false>` + `<true>` | 41,104 B (40.14 KiB) | **`<= 44,032 B`** | `objdump -d` sum |
| `Vm::dispatch::<false>` stack frame (`subq $N, %rsp`) | 440 B | **`<= 320 B`** (drops `-440(%rbp)` IC `sret` buffer) | Prologue `subq` |
| `load_matched_shared_data` calls in `Vm::dispatch::<false>` | 1 (out-of-line closure + 6× 15 B `sret` copies) | **0** (inline `shared_layout_token` compare + direct slot write) | `objdump -d` grep |
| `RefCell::borrow` (`incq`/`decq` + `panic_already_mutably_borrowed`) on `GetPropNamed` mono-shared hit | 1 inc/dec + overflow branch | **0** on mono own-shared hit | `objdump -d` arm audit |
| Overlapping 15-byte `movq +1`/`+7` `sret` copies on `GetPropNamed` mono-shared hit | 6 | **0** on primitive hits (`movsd` directly into `regs[dst]`) | `objdump -d` arm audit |
| `Cell<ValueSlots>` DSE on `Value::Number` hit | N/A | **0** redundant stores to `ObjectData::values` on `Value::Number` hit | `objdump -d` arm audit |
| `handle_call_or_return_miss` invoked for `RegOp::Call` / `RegOp::CallResolved` | Yes (14,784 B, 520 B frame trampoline) | **0** (direct calls to `call_with_discard` / `call_resolved_with_discard` in `'frame`) | `objdump -d` `'frame` audit |
| `std::str::from_utf8` calls in `AtomDomain::find_js_string` / `NamedTarget::probe_js` / `json::parser::objects` | Present (`0.70%` dev, `10.97%` `json-parse-financial`) | **0** on Latin-1 paths | `objdump -d` symbol audit |
| `Layout` / `ObjectData` / `CacheData` / `Entry` sizes | 80 / 96 / `<=112` / 32 B | **80 / 96 / `<=112` / 32 B** (zero growth) | Compile-time `const _: ()` asserts |

---

## 7. Risks, Mitigations, and Sub-Step Landing Sequence

### 7.1 Key Risks and Mitigations

| Risk | Mitigation |
| --- | --- |
| LLVM fails to DSE `Cell<ValueSlots>::replace(Empty)` + `set(slots)` on primitive `GetPropNamed` hits, causing cache-line dirtying or 32-byte copies | Inspect x86_64 release `objdump -d` right after S3.2; restore `values.set(slots)` immediately after extracting primitive scalar (zero calls in between). If LLVM still emits redundant stores, keep `ValueSlots` read helper minimal and verify with iMac hardware instruction & IPC checks on `property_read` and `matter-js`. |
| `write_shared_slot_owned` dropping `old` while `Cell<ValueSlots>` is `Empty` (re-entrant drop hazard) | Structural rule: ALWAYS call `self.values.set(slots)` BEFORE `discard(old)` — zero drops ever execute while `values` is taken. Verify with cyclic/nested object drop stress tests. |
| Stale `shared_layout_token` or `PROTOTYPE_VALUE_WATCHED` after structural mutation, `__proto__` change, dictionary transition, or prototype-mode entry | Funnel ALL layout/prototype/flavor/mode mutations in `value/layout/` through `sync_shared_layout_token()`, and add a debug invariant check in `NamedStore::verify()` + `QJS_VERIFY_IC=1` asserting exact equality between `shared_layout_token` and the canonical condition. |
| Stale `MegaTable` hit after `KeyId` recycling, dictionary mutation, prototype mutation, or cross-domain object ingress | Own-data entries are protected by `(LayoutId, epoch, KeyId)` (layout owns live `KeyLease` while `(LayoutId, epoch)` matches). Missing and inherited-constant entries additionally require `key_recycle_gen` match AND `StructuralDependency::is_valid()`. Every lookup checks `key.belongs_to(store.domain())`. Add targeted unit tests for all 6 §4.5 surfaces including forced `KeyId` recycling via `AtomDomain::limited_for_test`. |
| Inlining lock-free `GetPropNamed` inflates `Vm::dispatch::<false>` past 21.5 KiB or hurts non-property loops via L1i/code-layout cliff | Keep ONLY the single `mono_shared_ptr` check + `load_shared_slot_into` inline in the shared `GetPropNamed`/`GetThisPropNamed` arm; route poly, mega, dictionary, prototype, and non-object paths to `#[inline(never)] get_slow_into`. Check `objdump -d` size + `empty_loop`/`local_read` insns after each sub-step. |
| `RegOp::Call` / `CallResolved` direct `'frame` dispatch reducing debug recursion depth | Keep `call_with_discard` and `call_resolved_with_discard` `#[inline(never)]` (do not inline into `dispatch`); verify `T077-s3a-depth-probe.py` debug + release 28/28 with 0 lost depth vs Stage 2! |

### 7.2 Sub-Step Landing Sequence

1. **S3.1 — Direct Latin-1 atom lookup & monotonic `LayoutId`**: `AtomTable::latin1_entries` + `wide_entries`, `find_latin1`/`intern_latin1`, `key_recycle_gen`, `Layout::id: LayoutId` (replacing `owner`), remove `from_utf8` from `AtomDomain::find_js_string`, `NamedTarget::probe_js`, `virtual_index_property_js`, `property/array.rs`, `json/parser/objects.rs` + unit tests.
2. **S3.2 — Lock-free `NamedStore` + `OnceCell<Box<ColdPayload>>` + flattened mono/poly IC**: split `NamedStore` (`shared_layout_token`, `Cell<ValueSlots>`, `RefCell<NamedMeta>`), preserve `ObjectData == 96 B` & `CacheData <= 112 B`, inline `mono_shared_ptr` reads/writes + `SharedOwnPoly` parallel pointer match + flattened `try_fast_get_method_named`/`try_fast_get_this_method_named` + x86_64 disassembly & DSE verification.
3. **S3.3 — Bounded `MegaTable` on `AtomDomain`**: lazily allocated 1,024-entry table keyed by `(LayoutId, epoch, KeyId)` (+ `key_recycle_gen` & `StructuralDependency`), in-segment `get_slow_into` lookup on `Entries::Mega`/poly miss, full §4.5 invariant unit tests (prototype mutation, accessors, Proxies, `__proto__`, dictionary mode, multi-realm & foreign domain, `KeyId` recycling).
4. **S3.4 — Stage 2 call/recursion regression repair & `try_captured_cell_load` tightening**: direct `'frame` dispatch of `Call`/`CallResolved`, `FrameStorage::pop_header` direct `prefix[0]` drop, `try_captured_cell_load` single-mask direct slot copy; iMac hardware insn verification on `controlflow-recursive`, `recursive_call_tree`, `method_call`, `hash-map`, `json-parse-financial`, `property_read`, `property_write`, `moment/dates`, `matter-js/simulate`.
5. **S3.5 — §6 x86_64 disassembly gate, full §8.2 correctness gates, 3-block iMac preview (`--name t077-s3-preview`), Test262 burndown, & T077 resume update** (attempt budget: 1 implementation pass + at most 1 repair round if preview does not put dev, external, and broad+sentinel all `< 1.0` vs Stage 2 on `main`).

---

## 8. Case Inventories, Correctness Gates, and Aggregate Comparison Rule

### 8.1 Case Inventories

Identical to [Stage 2 §8.1](T077-exec-core-stage2.md#81-case-inventories):
- **Development lane (10 cases, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External lane (45 cases, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad microbenchmark lane (25 cases, `benchmarks/manifest.json`)** & **Generic sentinel lane (6 cases, `benchmarks/generic-sentinels-manifest.json`)**: combined with development and external for the equal-case selection portfolio (86 public cases total).
- **Held-out lane (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 8.2 Correctness Gates (All Required Before Formal Timing)

1. `./scripts/check.sh` (format, clippy default/`agents`/`perf-counters`, `agents` & `perf-counters` tests, workspace tests, benchmark-tool tests, context & file-size checks, Test262 subset).
2. `./scripts/compare-qjs.sh` and `QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`.
3. Complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, release binary): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; record entry in `docs/conformance/burndown.jsonl`.
4. `tasks/diagnostics/T077-s3a-depth-probe.py` debug and release with `--baseline` against Stage 2's depth matrix: **28/28 pass**, **0 `stack-abort`**, **0 lost depth**.
5. `tools/binding_fuzz` default 8,000-seed 6-mode run against `main` (`1ad0109c`) and QuickJS-NG: **0 REGR**, **0 INCONS**, **0 CHANGED**, **0 panics/crashes/timeouts**.
6. Dual debug stress checks: both with `QJS_FORCE_EVAL_EXPOSURE=1` (`QJS_VERIFY_BINDINGS=1 QJS_FORCE_EVAL_EXPOSURE=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`) and *without* it (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`), exercising lock-free `mono_shared_ptr`, `SharedOwnPoly`, and `MegaTable` verification on every hit, plus all new §4.5 invariant tests.
7. Clean release build (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §6 x86_64 release disassembly audit.

### 8.3 Aggregate Comparison Rule (T077 Payoff Stage)

Stage 3 is a **payoff stage** targeting the #1 untouched runtime bucket (`named_property_ic` = **15.4% mean / 18.3% pooled** on `main` `1ad0109c`) plus the Stage 2 call/recursion regressions (`controlflow-recursive`, `recursive_call_tree`, `method_call`, `hash-map`, `json-parse-financial`).

- **Endpoints measured (30-block formal iMac protocol + held-out acceptance by lead)**:
  1. Frozen Stage 3 candidate vs **Stage 2 on `main`** (`1ad0109c`).
  2. Frozen Stage 3 candidate vs **fixed rebuild baseline** (`6663738f`) and post-T083 formal baseline (`427b8714`), reporting cumulative Rust/NG ratios across all lanes.
- **Acceptance condition**: All **four** formal aggregates — **development geomean**, **external aggregate**, **equal-case selection portfolio**, and **held-out geomean** — must improve (**`< 1.0`** under the existing formal 30-block precision/health protocol) vs Stage 2 on `main` (`1ad0109c`). Local lane/case/microbenchmark and RSS thresholds (per-case 1.10×, geomean 1.05×) are diagnostic reports, not vetoes when all four overall aggregates improve.
- **Stop / fallback rule**: If Stage 3 fails to improve all four formal aggregates vs Stage 2 on `main`, stop before Stage 4, diagnose on the development lane and release disassembly, and repair or source-revert to `main` (`1ad0109c`). Never retain dual IC paths or raw-address megamorphic fallbacks.
