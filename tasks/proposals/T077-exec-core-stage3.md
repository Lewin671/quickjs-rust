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
- **Stage 3 scope boundary (strict, incorporating architect go-ahead amendments)**:
  - **In scope (in amended execution order)**:
    1. **S3.0 — Stage 2 call/recursion regression repair & captured-cell tightening (first)**:
       - Dispatch `RegOp::Call` -> `call_with_discard` and `RegOp::CallResolved` -> `call_resolved_with_discard` directly in `Vm::dispatch`'s `'frame` loop (both are already `#[inline(never)]`), eliminating the 14,784 B / 520 B `handle_call_or_return_miss` trampoline on hot calls while preserving `Vm::dispatch` frame size and debug recursion depth.
       - Drop `prefix[0]` directly in `FrameStorage::pop_header` (always `Value::Function` on popped JS frames, removing the wasted 4-tag primitive check) and tighten `inline_data::try_captured_cell_load` (#6 symbol overall at 2.20% mean / 2.43% pooled; 12.8% `controlflow-recursive`, 10.4% `recursive_call_tree`, 5.08% `diff/compare`) to write directly into `&mut regs[dst]` without double `u128` shifts, redundant `fast_read_locals` checks, or `clone_local_value` closure `sret`.
    2. **S3.1 — Direct Latin-1 atom lookup & monotonic `LayoutId`**:
       - Replace `AtomTable::ascii_entries: NameMap<Box<str>, _>` + `non_ascii_entries: NameMap<JsString, _>` with `latin1_entries: NameMap<Box<[u8]>, Weak<KeyRecord>>` + `wide_entries: NameMap<JsString, Weak<KeyRecord>>`, and expose `AtomDomain::{find_latin1, intern_latin1}`.
       - Delete `as_ascii()` / `std::str::from_utf8` calls on Latin-1 property-name, array-index, and JSON-key lookup paths (`AtomDomain::find_js_string`, `try_intern_js_string`, `NamedTarget::probe_js`, `ObjectRef::virtual_index_property_js`, `property/array.rs`, `json/parser/objects.rs`).
       - Replace redundant `Layout::owner: Weak<OwnerState>` (`8 B`, recoverable via `self.domain.shape_owner()`) with a monotonic, never-reused `id: LayoutId(NonZeroU64)` minted by `AtomDomain::next_layout_id()`, keeping `size_of::<Layout>() == 80 B` unchanged.
    3. **S3.a / S3.b — Named-property IC flattening in two steps (smallest structure change first)**:
       - **S3.a (required first)**: flatten the monomorphic and polymorphic hit paths *keeping* `RefCell<NamedStore>` on `ObjectData`: inline the shared-slot load, write directly into `&mut regs[dst]`, remove the `NamedTarget::load_matched_shared_data` / `write_matched_object_data_owned` closure calls and 6× 15-byte `sret` copies, and flatten `try_fast_set_named` / `try_fast_get_method_named` / `try_fast_get_this_method_named`. Measure iMac instruction counts and x86_64 disassembly.
       - **S3.b (conditional on S3.a evidence)**: ONLY if S3.a's instruction counts and disassembly show the `RefCell` borrow itself is still a material cost, perform the `Cell<ValueSlots>` take/restore split (`NamedStore` 80 B + `OnceCell<Box<ColdPayload>>` 8 B preserving `ObjectData == 96 B`). Every take/restore window must provably run no user code and no re-entrant access to the same store (documented in the module header with a debug-only re-entrancy check), and no identity check may compare raw pointers of possibly-freed layouts (use never-reused `LayoutId` or a pointer whose `Layout` is kept alive by the store itself, stated in the header). If S3.a already captures the win, skip S3.b and record why.
    4. **S3.3 — Bounded megamorphic cache on `AtomDomain` (in-segment lookup, never-reused `LayoutId` + `epoch`)**:
       - Add a lazily allocated, bounded **1,024-entry** direct-mapped `MegaTable` on `AtomDomain` keyed strictly by `(layout_id: LayoutId, epoch: u64, key_id: KeyId[, key_recycle_gen: u32])` — **never** by raw `Rc` address — respecting dictionary `epoch`s, `key_recycle_gen`, and `StructuralDependency` validity cells. Never caches accessors, exotics, proxies, or anything whose answer depends on a prototype that can change without bumping a checked epoch/dependency.
       - Consult `MegaTable` **in-segment** from `CacheData::get_slow_into` on `Entries::Mega` (and polymorphic miss) without breaking `'dispatch`, cloning `Rc<Bytecode>`, or entering `op_get_prop_named`.
       - Add focused tests covering prototype mutation, add/delete properties, redefining as accessor, dictionary mode, proxies, `__proto__`, `KeyId` recycling, and switching realms between hits.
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
| `crates/qjs-runtime/src/value/layout/{mod.rs, edit.rs, roots.rs, prototype.rs, slots.rs, version.rs, lazy.rs, host.rs, append_recipe.rs, append_batch.rs, string_wrapper.rs, tiny.rs, transitions.rs, value_slots.rs}` | Replace redundant `Layout::owner: Weak<OwnerState>` with monotonic `id: LayoutId` (`size_of::<Layout>() == 80 B` preserved); expose `shared_layout_id()` and direct `load_shared_slot_by_id_into` / `write_shared_slot_by_id_owned` (S3.a) and `mega_lookup_key` returning `(LayoutId, u64)` without raw `Rc` addresses. Conditional S3.b only if S3.a shows `RefCell` borrow is material: split `NamedStore` (`80 B`, zero outer `RefCell`) into `{ shared_layout_id: Cell<u64>, values: Cell<ValueSlots>, meta: RefCell<NamedMeta> }` with documented no-re-entrancy proof and debug re-entrancy guard. |
| `crates/qjs-runtime/src/value/object.rs` & `crates/qjs-runtime/src/value/object/{cold.rs, slot_reads.rs, data_write.rs, named_properties.rs, teardown.rs}` | Keep `ObjectData == 96 B`; expose direct `ObjectRef::{load_shared_slot_by_id_into, write_shared_slot_by_id_owned}` (S3.a); remove `as_ascii()`/`from_utf8` in `virtual_index_property_js`. Conditional S3.b only: drop outer `RefCell`, box `cold` as `OnceCell<Box<ColdPayload>>` (`8 B`), add `flags::PROTOTYPE_VALUE_WATCHED`. |
| `crates/qjs-runtime/src/value/named.rs` & `crates/qjs-runtime/src/property/array.rs` | Remove `NamedTarget::load_matched_shared_data` closure indirection from ordinary `ObjectRef` hot paths; replace `as_ascii()` in `NamedTarget::probe_js` and `property/array.rs` with direct Latin-1 byte probing (`StringUnits::Latin1`). |
| `crates/qjs-runtime/src/bytecode/named_property_cache.rs` & `crates/qjs-runtime/src/bytecode/named_property_cache/{misses.rs, stores.rs, constants.rs}` | Add `mono_layout_id: Cell<u64>` + `mono_slot_flags: Cell<u32>` (bit 31 = writable) on `CacheData` while shrinking `local_slot` to `Option<u16>` (`size_of::<CacheData>() <= 112 B`); upgrade `SharedOwnPoly` to hold `layout_ids: [u64; 4]` + `slots: [u32; 4]` alongside `entries: [Entry; 4]` for parallel `LayoutId` matching (no raw-pointer comparisons); add `get_hot_own_shared_into(&self, object, name, dst)` and `get_slow_into` consulting `AtomDomain`'s `MegaTable` in-segment on `Entries::Mega`/poly miss; populate `MegaTable` on megamorphic resolutions (own data, missing, inherited constant — never accessors/exotics); keep `QJS_DISABLE_IC=1` and `QJS_VERIFY_IC=1` exact. |
| `crates/qjs-runtime/src/bytecode/vm/inline_props.rs` | Rewrite `try_fast_get_named_op` and `fast_get_named_hot` to write directly into `&mut regs[dst]` with zero `Option<Value>` `sret` copies; flatten `try_fast_set_named` / `try_fast_set_named_fused` to hit `write_shared_slot_owned` directly; flatten `try_fast_get_method_named` / `try_fast_get_this_method_named` using direct mono/constant lookup. |
| `crates/qjs-runtime/src/bytecode/vm.rs`, `frame_bank.rs`, `vm/inline_data.rs`, `vm_call.rs` | Dispatch `RegOp::Call` -> `self.call_with_discard` and `RegOp::CallResolved` -> `self.call_resolved_with_discard` directly in `'frame` (removing them from `handle_call_or_return_miss` while keeping `call_with_discard` / `call_resolved_with_discard` `#[inline(never)]`); drop `prefix[0]` directly via `drop_value_cold` in `FrameStorage::pop_header`; tighten `try_captured_cell_load` (single mask check, direct `copy_value_into_slot` into `&mut regs[dst]`, no closure `sret`). |
| `crates/qjs-runtime/src/json/parser.rs` & `json/parser/objects.rs` | Replace `std::str::from_utf8(&bytes[start..end])` + `domain.intern(...)` with `domain.intern_latin1(&bytes[start..end])` and `key.as_ascii()` index check with `array_index_from_latin1_bytes`. |
| `docs/design/core-rebuild-objects.md` & `crates/qjs-runtime/src/bytecode/named_property_cache/tests.rs`, `value/layout/tests.rs`, `property/atom/tests.rs` | Update physical layout note (`NamedStore` 80 B lock-free, `ObjectData` 96 B, `Layout` 80 B with monotonic `LayoutId`, `MegaTable` contract); add focused unit tests covering all §4.5 invariants. |

---

## 3. Exact Deletions (Zero Dual Paths at Stage Exit)

Every replaced mechanism is deleted within Stage 3; no parallel legacy path may remain:

1. **Closure-wrapped `NamedTarget::load_matched_shared_data` / `write_matched_object_data_owned` on the hot ordinary-object IC path** (`value/named.rs`, `named_property_cache.rs`, `named_property_cache/stores.rs`): deleted. Replaced by direct `load_shared_slot_by_id_into` and `write_shared_slot_by_id_owned` (and if S3.b runs, outer `RefCell<NamedStore>` and unboxed `OnceCell<ColdPayload>` are deleted in favor of `Cell<ValueSlots>` + `OnceCell<Box<ColdPayload>>`).
2. **Redundant `Layout::owner: Weak<OwnerState>` field** (`value/layout/mod.rs`, `edit.rs`, `roots.rs`, `tiny.rs`, `transitions.rs`): deleted. Replaced by monotonic `Layout::id: LayoutId` (`8 B`); owner lookups read `self.domain.shape_owner()`.
3. **16-byte `CacheData::local_slot: Option<usize>`** (`named_property_cache.rs`): deleted. Replaced by `Option<u16>` (`4 B`) alongside `mono_layout_id` (`8 B`) and `mono_slot_flags` (`4 B`).
4. **Uncached `Entries::Mega` immediate segment-break fallback** (`named_property_cache.rs`, `named_property_cache/misses.rs`): deleted as the first hop. Megamorphic reads probe `AtomDomain::mega_cache` in-segment first; only true misses / accessors / exotics fall through to `op_get_prop_named`.
5. **`AtomTable::ascii_entries: NameMap<Box<str>, _>` and `non_ascii_entries`** (`property/atom.rs`), plus **`as_ascii()` / `std::str::from_utf8` calls** in `AtomDomain::find_js_string`, `try_intern_js_string`, `NamedTarget::probe_js`, `ObjectRef::virtual_index_property_js`, `property/array.rs`, and `json/parser/objects.rs`: deleted. Replaced by `latin1_entries: NameMap<Box<[u8]>, _>` + `wide_entries` and `find_latin1` / `intern_latin1`.
6. **`RegOp::Call` and `RegOp::CallResolved` arms inside `Vm::handle_call_or_return_miss`** (`bytecode/vm.rs`): deleted. Dispatched directly in `'frame` to `call_with_discard` and `call_resolved_with_discard`.

---

## 4. Target Architecture & Semantic Invariants

### 4.1 Flattened Monomorphic / Polymorphic IC (S3.a First; S3.b Conditional)

- **S3.a (smallest structure change, keeping `RefCell<NamedStore>`)**:
  - Keep `ObjectData::properties: RefCell<NamedStore>` (`ObjectData` 96 B unchanged) and flatten the hot ordinary-object read/write/method paths by:
    - Storing `mono_layout_id: Cell<u64>` (never-reused `LayoutId::get()`, `0` = uncached) + `mono_slot_flags: Cell<u32>` (bit 31 = writable) directly on `CacheData` (shrinking `local_slot` from `Option<usize>` 16 B to `Option<u16>` 4 B so `size_of::<CacheData>() <= 112 B` is unchanged), and parallel `layout_ids: [u64; 4]` + `slots: [u32; 4]` on `SharedOwnPoly`. Using `LayoutId` guarantees zero raw-pointer comparisons against possibly-freed layouts!
    - Adding direct inline helpers on `ObjectRef` / `NamedStore` (`load_shared_slot_by_id_into(&self, expected_id: u64, slot: usize, dst: &mut Value) -> bool`, `write_shared_slot_by_id_owned(...) -> Result<(), Value>`) that borrow `self.0.properties` once, check `store.shared_layout_id() == expected_id`, copy the slot directly into `dst` (via `copy_value_into_slot` / direct `f64`/`bool` store, zero closure call and zero `Option<Value>` `sret` copies), and release the borrow before returning (or for writes, drop `old` **after** releasing the `RefMut` borrow!).
    - Flattening `try_fast_set_named`, `try_fast_set_named_fused`, `try_fast_get_method_named`, and `try_fast_get_this_method_named` onto the same zero-closure, zero-`sret` path.
  - Measure S3.a on the iMac (no-timing hardware instruction counts + x86_64 disassembly of `Vm::dispatch::<false>` and `GetPropNamed`).
- **S3.b (conditional `Cell<ValueSlots>` split — ONLY if S3.a disassembly/insns prove `RefCell` borrow is still material)**:
  - Split `NamedStore` (`80 B`, zero outer `RefCell`) into `{ shared_layout_id: Cell<u64> /* or live-owned token documented in header */, values: Cell<ValueSlots>, meta: RefCell<NamedMeta> }` and box `ObjectData::cold` once (`OnceCell<Box<ColdPayload>>`, `8 B`) so `size_of::<ObjectData>() == 96 B` stays intact.
  - Document the no-user-code / no-re-entrancy proof for every `Cell<ValueSlots>` take/restore window in the module header, add a debug-only re-entrancy check (`Cell<bool>` or `meta.try_borrow().is_ok()` + active-take guard in `#[cfg(debug_assertions)]`), always restore `values.set(slots)` **before** `discard(old)`, and never compare raw pointers of possibly-freed layouts (key by never-reused `LayoutId` or a pointer whose `Layout` is kept alive by the store itself, stated in the header).
  - If S3.a already captures the win and `RefCell` overhead is immaterial, skip S3.b and report why.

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

### 7.2 Sub-Step Landing Sequence (Amended Order)

Each sub-step lands as a compiling, `check-touched`-green commit on `agent/t077-exec-core-s3/agy` accompanied by an iMac no-timing hardware instruction count check on the regression and IC-heavy set:

1. **S3.0 — Call-trampoline repair & `try_captured_cell_load` tightening (mechanism 4)**: direct `'frame` dispatch of `RegOp::Call`/`CallResolved` to `#[inline(never)]` `call_with_discard`/`call_resolved_with_discard`, direct `prefix[0]` drop in `FrameStorage::pop_header`, `try_captured_cell_load` writing directly into `&mut regs[dst]`.
2. **S3.1 — Direct Latin-1 atom lookup & monotonic `LayoutId` (mechanism 3)**: `AtomTable::latin1_entries` + `wide_entries`, `find_latin1`/`intern_latin1`, `key_recycle_gen`, `Layout::id: LayoutId` (replacing `owner`), remove `from_utf8` from `AtomDomain::find_js_string`, `NamedTarget::probe_js`, `virtual_index_property_js`, `property/array.rs`, `json/parser/objects.rs` + unit tests.
3. **S3.a — Named-property IC flattening keeping `RefCell<NamedStore>`**: inline shared-slot load/write keyed by never-reused `LayoutId`, write directly into `&mut regs[dst]`, remove `NamedTarget::load_matched_shared_data` / `write_matched_object_data_owned` closure calls and 6× `sret` copies, flatten `SharedOwnPoly` and method-get fast paths; inspect iMac instruction counts and x86_64 disassembly.
4. **S3.b — Conditional `Cell<ValueSlots>` split**: ONLY if S3.a's instruction counts and disassembly show `RefCell` borrow overhead is still material; otherwise skip S3.b and document why.
5. **S3.3 — Bounded `MegaTable` on `AtomDomain`**: lazily allocated 1,024-entry table keyed by `(LayoutId, epoch, KeyId[, key_recycle_gen])`, in-segment `get_slow_into` lookup on `Entries::Mega`/poly miss, plus focused unit tests for prototype mutation, add/delete properties, redefining as accessor, dictionary mode, proxies, `__proto__`, `KeyId` recycling, and switching realms between hits.
6. **S3.4 — §6 x86_64 disassembly gate, 3-block iMac preview (`--name t077-s3-preview` vs `main` `1ad0109c`), full §8.2 correctness gates, Test262 burndown, & T077 resume update** (attempt budget: 1 implementation pass + at most 1 repair round if development, external, and broad are not all `< 1.0` vs `main`).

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

---

## 9. Implementation Receipt (`agent/t077-exec-core-s3/agy`)

Final runtime SHA: **`b14b9f65`** (`b14b9f65df0cb254ba3c10ee2350807caaabb2ec`) over `main` base **`1ad0109c`**.

### 9.1 Sub-Step Commits & iMac Instruction Progression (vs `1ad0109c`)

| Sub-step | Commit | iMac Insns Job | Key Cumulative Instruction Ratios vs `1ad0109c` |
| --- | --- | --- | --- |
| S3.0 (Call/CallResolved + captured-cell) | `ab6c6fc1` | `20261202T103012Z-t077-s30-insns-r9` | `controlflow-recursive` `0.9608`, `recursive_call_tree` `0.9638`, `method_call` `0.9830`, `hash-map` `0.9905` |
| S3.1 (Latin-1 atom lookup + monotonic `LayoutId`) | `9e3e6e4a` | `20261202T103328Z-t077-s31-insns` | `json-parse-financial` `0.9013`, `string-unpack-code` `0.9564`, `diff/compare` `0.9681`, `papaparse/csv` `0.9689` |
| S3.a (IC flattening, keeping `RefCell<NamedStore>`) | `c5561062` | `20261202T104104Z-t077-s3a-insns` | `property_write` `0.8638`, `property_read` `0.8889`, `heterogeneous_property_read` `0.8965`, `matter-js/simulate` `0.9093` |
| S3.b (`Cell<ValueSlots>` split) | **Skipped** | — | S3.a x86_64 disasm showed 0 closure calls, 0 `sret` copies, direct `movsd` into `regs[dst]`, and only 7 scalar insns for `RefCell` borrow/release — avoiding 15-file `NamedStore` churn and 32 B `Cell` DSE risk |
| S3.3 (bounded per-domain `MegaTable` + perf-counters test fix) | `0e657357`, `21354a8c` | `20261202T105221Z-t077-s33-insns` | `moment/dates` `0.8721` (`-10.5%` from `MegaTable`), `meriyah/parse` `0.9286`, `diff/compare` `0.9496`; all 15/15 `< 1.0` |
| S3.4 (unify `Call`/`CallResolved` result slot for depth parity) | `b14b9f65` | `20261202T112149Z-t077-s34-v2-insns` | All 15/15 `< 1.0`: `property_write` `0.8634`, `moment/dates` `0.8714`, `property_read` `0.8862`, `heterogeneous_property_read` `0.8980`, `json-parse-financial` `0.9011`, `matter-js/simulate` `0.9114`, `meriyah/parse` `0.9280`, `diff/compare` `0.9491`, `string-unpack-code` `0.9575`, `controlflow-recursive` `0.9577`, `hash-map` `0.9586`, `method_call` `0.9604`, `recursive_call_tree` `0.9614`, `papaparse/csv` `0.9738`, `plain_function_call` `0.9973` |

### 9.2 x86_64 Release Disassembly Audit (`1ad0109c` vs `b14b9f65`, `20261202T112149Z-t077-s34-v2-insns`)

| Symbol | Base B (frame) | Cand B (frame) | Delta B | Notes |
| --- | --- | --- | --- | --- |
| `Vm::dispatch::<false>` | 20,128 (440) | 20,976 (456) | +848 | Combined `<false>+<true>` = `42,784 B <= 44,032 B` (`1,248 B` headroom); `0` `load_matched_shared_data`, `0` `from_utf8`, `21` `drop_value_cold` |
| `Vm::dispatch::<true>` | 20,976 (472) | 21,808 (488) | +832 | Direct `call_with_discard` (`1`) + `call_resolved_with_discard` (`1`) |
| `Vm::handle_call_or_return_miss` | 14,784 (520) | 14,096 (520) | -688 | Cold-only (`Return`/`CallGlobal`/`New`/miss); bypassed for `Call`/`CallResolved` |
| `Vm::call_with_discard` / `call_resolved_with_discard` | 1,856 (184) / 3,232 (264) | 1,856 (184) / 3,232 (264) | +0 / +0 | Dispatched directly from `'frame` |
| `inline_data::try_captured_cell_load` | 3,424 (184) | 5,232 (136) | +1,808 | Frame `-48 B` |
| `inline_props::try_fast_set_named` / `_fused` | 1,456 (136) / 3,728 (200) | 2,064 (120) / 4,688 (184) | +608 / +960 | Frames `-16 B` each; direct slot writes |
| `inline_props::try_fast_get_method_named` / `_this_` | 4,784 (104) / 3,136 (88) | 6,864 (152) / 2,528 (88) | +2,080 / -608 | Direct `LayoutId` mono/poly dispatch |
| `CacheData::get_slow_into` (replaced `get_slow`) | 832 (n/a) | 5,408 (168) | NEW | In-place `&mut Value` (`0` `sret`), `SharedOwnPoly` + bounded `MegaTable` + non-object fast path |
| `NamedTarget::load_matched_shared_data` | 272 (40) | deleted | DELETED | Replaced by `ObjectRef::load_shared_slot_by_id_into` |

### 9.3 Quiet 3-Block iMac Preview (`20261202T112417Z-t077-s3-final-preview`, `b14b9f65` vs `1ad0109c`)

`measurement_issues: []`, 0 background intruders, `workers-4`, 3 blocks (diagnostic preview; not a formal 30-block claim):

| Lane (cases) | `cand/base` geomean | `cand/ng` geomean | Highlights |
| --- | --- | --- | --- |
| Development (10) | **0.9346** (`-6.54%`) | `2.0993` | `matter-js/simulate` `0.7480`, `moment/dates` `0.9023`, `graphlib/paths` `0.9347`, `meriyah/parse` `0.9387`, `diff/compare` `0.9427`; 9/10 `< 1.0`, `big.js/arith` `1.0065` |
| External (45) | **0.9559** (`-4.41%`) | `1.3750` | `audio-oscillator` `0.6811`, `access-nbody` `0.6823`, `ai-astar` `0.7929`, `audio-dft` `0.8620`, `imaging-gaussian-blur` `0.8683`, `cdjs` `0.8998`, `hash-map` `0.9226` |
| Broad (25) | **0.9414** (`-5.86%`) | `1.4577` | `property_read` `0.6264`, `property_write` `0.6548`, `object_allocation` `0.7608`, `math_abs` `0.8174`, `method_call` `0.9054`, `captured_write` `0.9152` |
| Sentinel (6) | **0.9532** (`-4.68%`) | `2.3160` | All 6/6 `< 1.0`: `prototype_method_call` `0.9226`, `recursive_call_tree` `0.9375`, `heterogeneous_property_read` `0.9492`, `string_key_map_churn` `0.9515` |

All four Stage 2 open regressions repaired vs `1ad0109c`: `json-parse-financial` **`0.9096`** (`cand/ng` `0.2565`), `controlflow-recursive` **`0.9491`** (`2.7057`), `recursive_call_tree` **`0.9375`** (`3.0206`), `string-unpack-code` **`0.9665`** (`0.6059`).

### 9.4 Final Correctness Gates (`b14b9f65`)

1. `./scripts/check.sh`: **PASS** (format, clippy default/`agents`/`perf-counters`, 21 agents tests, 12 perf-counters tests, workspace tests, 35 script tests, git-hook isolation, context & file-size checks, 5,176 Test262 subset).
2. `./scripts/compare-qjs.sh` (default & `QJS_DISABLE_IC=1`): **PASS**.
3. `RUSTFLAGS="-D warnings" cargo build --release --workspace`: **PASS** (`0` warnings).
4. Complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, release): **42,672 / 42,672 pass**, `0` fail, `0` timeout, `0` not-run, `0` actionable gaps vs QuickJS-NG (`42,602` pass / `70` NG-only fail); recorded in `docs/conformance/burndown.jsonl` (`source: local-t077-s3-agents`).
5. `tasks/diagnostics/T077-s3a-depth-probe.py` vs `1ad0109c` (debug & release): **28/28 PASS**, `0` lost depth (`debug` `forEach` `856` `+6`, `map` `833` `+5`, `reduce` `865` `+5`, `yield_star` `407` `+0`; `release` exact parity `3990`/`3911`/`3911`/`3389`; all 10 cap cases `4096`).
6. `tools/binding_fuzz` 8,000-seed 6-mode run (`--count 2000` × 4 profiles vs `1ad0109c` & QuickJS-NG): **8,000/8,000 PASS** (`5,256 MATCH`, `2,744 PRE`, `0` REGR/INCONS/CHANGED/PANIC/CRASH/TIMEOUT).
7. Dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, both with and without `QJS_FORCE_EVAL_EXPOSURE=1`): **2,317/2,317 PASS** on both runs.

### 9.5 Independent-Review Repair Receipt (`37b6f144`)

Repaired final runtime SHA: **`37b6f144`** (`37b6f1445e5da10ea07257193e44dd83554fc760`) over `main` base **`1ad0109c`**.

- **Repair commits**:
  1. `9094be7e`: `S3 repair: reset Bytecode IC sites on AtomDomain switch to prevent LayoutId aliasing` (`IcDomainGuard` pinned by `WeakAtomDomain`, clearing `named_get_sites`, `named_set_sites`, `global_caches`, `local_global_caches`, `enum_caches`).
  2. `868d297c`: `S3 repair: key wide_entries by Box<[u16]> and remove unsound JsString atom-flag inequality` (`wide_entries: NameMap<Box<[u16]>, Weak<KeyRecord>>` mirroring `latin1_entries`; removed the non-transitive `self.0.atom && other.0.atom => false` shortcut from `PartialEq for JsString`, fixing dead-atom re-interning, `Object.keys({string:1})[0] === typeof "a"`, and all `JsString`-keyed maps/sets).
  3. `37b6f144`: `S3 repair: move IC domain guard to Vm entry and Function creation for zero dispatch overhead` (`bind_ic_domain_for_root` in `Vm::with_frame_bytecode` + `#[cold] #[inline(never)] release_active_root` in `Vm::drop`, `bind_ic_domain_for_function` in `Function::new_user_compiled_inner`, zero instructions added to `Vm::dispatch`).
- **iMac instruction & disassembly check (`20261202T131026Z-t077-s3-repair-final-insns`, `37b6f144` vs `1ad0109c`)**:
  - Identical symbol sizes and stack frames to `b14b9f65` (`Vm::dispatch::<false>` `20,976 B` frame `456 B`, `<true>` `21,808 B` frame `488 B`, combined `42,784 B <= 44,032 B`).
  - Zero measurable cost across all 15 cases (all `< 1.0`): `property_write` `0.8635`, `moment/dates` `0.8718`, `property_read` `0.8863`, `heterogeneous_property_read` `0.8979`, `json-parse-financial` `0.9009`, `matter-js/simulate` `0.9115`, `meriyah/parse` `0.9286`, `diff/compare` `0.9492`, `controlflow-recursive` `0.9581`, `string-unpack-code` `0.9590`, `method_call` `0.9604`, `recursive_call_tree` `0.9613`, `hash-map` `0.9623`, `papaparse/csv` `0.9747`, `plain_function_call` `0.9973`.
- **Quiet 3-block iMac preview (`20261202T131224Z-t077-s3-repair-preview`, `37b6f144` vs `1ad0109c`, `measurement_issues: []`, 0 intruders)**:
  - Development (10): **`0.9371`** (`-6.29%`, `cand/ng` `2.0923`); External (45): **`0.9523`** (`-4.77%`, `cand/ng` `1.3695`); Broad (25): **`0.9418`** (`-5.82%`, `cand/ng` `1.4532`); Sentinel (6): **`0.9452`** (`-5.48%`, `cand/ng` `2.3150`, all 6/6 `< 1.0`).
  - Open regressions: `json-parse-financial` `0.8685`, `controlflow-recursive` `0.9564`, `recursive_call_tree` `0.9316`, `string-unpack-code` `0.9660`.
- **Final correctness gates on `37b6f144`**: `./scripts/check.sh` PASS; `./scripts/compare-qjs.sh` (default & `QJS_DISABLE_IC=1`) PASS; `RUSTFLAGS="-D warnings" cargo build --release --workspace` PASS (`0` warnings); Test262 `--all --engine both` (`QJS_AGENTS=1`, release) **42,672 / 42,672 pass** (`0` fail/timeout/not-run/gaps; recorded in `docs/conformance/burndown.jsonl`); `T077-s3a-depth-probe.py` vs `1ad0109c` **28/28 PASS, `0` lost depth** (`debug` `+0..+6`, `release` `forEach` `4052` `+62`, `map`/`reduce` `3970` `+59`, `yield_star` `3389` `+0`); `tools/binding_fuzz` 8,000-seed 6-mode **8,000/8,000 PASS** (`5,256 MATCH`, `2,744 PRE`, `0` REGR/INCONS/CHANGED); dual debug stress **2,322/2,322 PASS** (with and without `QJS_FORCE_EVAL_EXPOSURE=1`).

### 9.6 Independent-Review Repair Round 2 Receipt (`6bd86f03`)

Repaired final runtime SHA: **`6bd86f03`** (`6bd86f03ac2ba381b4618fb4d6c299d21f0a831b`) over `main` base **`1ad0109c`**.

- **Commit**: `6bd86f03` (`S3 repair2: rebind dead IC domains, bound foreign clones, and scope templates per realm`):
  1. **Dead-domain in-place rebind & bounded per-domain foreign clones (`linked_code.rs`, `ir.rs`)**: `bind_ic_domain_for_root` / `bind_ic_domain_for_function` rebind primary in place (`!owner.is_live() && active_roots == 0`, clearing all 5 IC tables + `template_objects`, zero clones) and otherwise cache at most one fresh clone per `(body, domain)` in `IcDomainState::foreign` (bounded to `MAX_FOREIGN_IC_DOMAINS = 4`, dead domains pruned), so repeated `eval_bytecode` and concurrent domains share one warm IC table and per-realm template cache across all closures of a literal.
  2. **Per-`(site, realm)` template objects (`ir.rs`, `vm_literals.rs`)**: replaced site-only `HashMap<usize, Value>` with `Vec<CachedTemplate>` keyed by `(site, Weak<RealmState>)`, cleared on domain switch and empty on foreign clones, restoring ECMA-262 §13.2.8.4 per-realm template identity and `Array.prototype` across both cross-domain reuse and multi-realm `$262.createRealm()` sharing one `AtomDomain`.
  3. **Cleared old-domain retainers & honest teardown (`global_binding_cache.rs`, `named_property_cache.rs`, `stores.rs`, `vm_iter.rs`)**: removed un-clearable `OnceCell`s retaining old-domain `BindingCell`s (`hot_load`/`hot_store`) and `AppendRecipe { after: Rc<Layout> }` (`first_add`); precomputed `Bytecode::has_domain_state` for an honest inline `release_active_root` (no `#[cold]`/5-table scan); documented leaked-`Vm` fallback; outlined cold `delegate_throw`/`delegate_return` in `vm_iter.rs` to recover/improve `yield_star` depth.
  4. **Unit coverage (`linked_code/tests.rs`)**: added 4 focused tests (`closure_clones_are_bounded_to_at_most_one_per_domain_and_zero_after_dead_domain`, `template_identity_across_closures_and_realm_prototype_after_domain_switch`, `two_live_domains_each_share_warm_ics_across_closures_of_one_literal`, `clear_all_domain_state_releases_old_domain_global_cells_and_append_recipes`).
- **iMac instruction & disassembly check (`20261202T142324Z-t077-s3-repair2-insns`, `6bd86f03` vs `1ad0109c`)**:
  - Byte-for-byte identical `Vm::dispatch` symbol sizes & stack frames (`<false>` `20,976 B` / `456 B`, `<true>` `21,808 B` / `488 B`, combined `42,784 B <= 44,032 B`).
  - All 15 cases `< 1.0`: `property_write` `0.8635`, `moment/dates` `0.8745`, `property_read` `0.8862`, `heterogeneous_property_read` `0.8980`, `json-parse-financial` `0.9041`, `matter-js/simulate` `0.9115`, `meriyah/parse` `0.9321`, `diff/compare` `0.9490`, `string-unpack-code` `0.9531`, `controlflow-recursive` `0.9586`, `method_call` `0.9604`, `recursive_call_tree` `0.9618`, `hash-map` `0.9622`, `papaparse/csv` `0.9738`, `plain_function_call` `0.9972`.
- **Quiet 3-block iMac preview (`20261202T142554Z-t077-s3-repair2-preview`, `6bd86f03` vs `1ad0109c`, `measurement_issues: []`, 0 intruders)**:
  - Development (10): **`0.9305`** (`-6.95%`, `cand/ng` `2.0960`, 9/10 `< 1.0`); External (45): **`0.9493`** (`-5.07%`, `cand/ng` `1.3671`, 35/45 `< 1.0`); Broad (25): **`0.9372`** (`-6.28%`, `cand/ng` `1.4540`); Sentinel (6): **`0.9581`** (`-4.19%`, `cand/ng` `2.3514`, 6/6 `< 1.0`).
  - Open regressions: `json-parse-financial` `0.9118`, `controlflow-recursive` `0.9180`, `recursive_call_tree` `0.9318`, `string-unpack-code` `0.9889`.
- **Final correctness gates on `6bd86f03`**: `./scripts/check.sh` PASS; `./scripts/compare-qjs.sh` (default & `QJS_DISABLE_IC=1`) PASS; `RUSTFLAGS="-D warnings" cargo build --release --workspace` PASS (`0` warnings); Test262 `--all --engine both` (`QJS_AGENTS=1`, release) **42,672 / 42,672 pass** (`0` fail/timeout/not-run/gaps; recorded in `docs/conformance/burndown.jsonl`, `source: local-t077-s3-repair2-agents`); `T077-s3a-depth-probe.py` vs `1ad0109c` **28/28 PASS, `0` lost depth** (`debug` `forEach` `856` `+6`, `map` `833` `+5`, `reduce` `865` `+5`, `yield_star` `407` `+0`; `release` `forEach` `4052` `+62`, `map`/`reduce` `3970` `+59`, `yield_star` `3673` `+284`; all 10 cap cases `4096`); `tools/binding_fuzz` 8,000-seed 6-mode **8,000/8,000 PASS** (`5,256 MATCH`, `2,744 PRE`, `0` REGR/INCONS/CHANGED); dual debug stress **2,326/2,326 PASS** (with and without `QJS_FORCE_EVAL_EXPOSURE=1`).
