# T077 Execution-Core Stage 5: Tier-B Compare/Call-Local Recovery, Named-Property IC Flattening, and Shared-Stack Native Callbacks

Frozen implementation brief (incorporating lead review amendments) per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 5 fresh attribution](../diagnostics/T077-stage5-attribution/README.md). Landing order: **S5.3 → S5.2 → S5.1** (cheapest, lowest-risk recoveries first; riskiest shared-stack change last, isolated). Each sub-step is its own commit series, separately measured with iMac no-timing instruction counts (10 dev cases, 7 Stage 4 regressions, controls) plus the §5 disassembly table; any sub-step that does not reduce instructions on its target cases is reverted, not kept. No runtime code is written in this freeze commit.

---

## 1. Frozen Source Base, Baselines, and Stage Choice

- **Frozen source base (`main` HEAD)**: `2aa0bd3566a42c7b9e0d01aab9e9ab95576b71e9` (`2aa0bd35`, merge of accepted Stage 4 runtime `dcc0d1d7` + acceptance receipts `208e0a64`). Branch `agent/t077-exec-core-s5/agy` starts directly at `2aa0bd35`.
- **Comparison baselines**:
  - **Stage 5 comparison endpoint**: `main` at **`2aa0bd35`** (Stage 4 standing vs QuickJS-NG, formal 30-block `20261203T045409Z-t077-s4r-formal-b30`: development **2.0011× NG**, external **1.3093× NG**, broad+sentinel **1.5150× NG**; held-out `20261203T045410Z-t077-s4r-heldout` **0.9888×** vs `f258f872`).
  - **Fixed rebuild baseline**: `6663738f` (`20261030T045926Z-core-rebuild-baseline`: dev 2.632× NG, ext 0.911× NG, selection 0.971× NG, sentinel 1.046× NG).
- **Attribution evidence**: Quiet iMac job `20261203T070203Z-t077-s5-main-profile` (`2aa0bd35` + `f258f872` regression diffs, 0 intruders, 21,700 dev samples) + deterministic `perf-counters` across all 86 public cases (`1,094.67M` dev ops), summarized in [T077-stage5-attribution](../diagnostics/T077-stage5-attribution/README.md).
- **Why these three independent, general, zero-`unsafe` mechanisms — and why NOT `Int32` or `unsafe` 8-byte `Value`**:
  1. **Shared-stack native→JS callbacks (S5.1)** attack **`3.71%` dev mean / `3.00%` pooled** (`1,503,299` nested VMs in dev: `lodash` 10.23%, `immutable` 8.11%, `graphlib` 7.31%; `471,954` in external including `string-unpack-code` 17.39%, `hash-map`, `raytrace-public-class-fields`) with `0 B` growth in `dispatch::<false>`. However, `perf-counters` across all 31 broad+sentinel cases proves **0/31 broad+sentinel cases execute >100 nested VMs** (`nested_vm = 31` total = 1 root VM/case), so S5.1 alone cannot clear the `< 1.0` aggregate rule on Broad+Sentinel.
  2. **Named-Property IC & Prototype-Method Flattening (S5.2)** attacks the **#2 largest bucket across the entire engine (`12.4%` dev mean / `14.6%` dev pooled)** — specifically the `~5.2%` pooled Tier-B surface (`CacheData::get_slow_into` 1.98% incl, `try_fast_get_method_named` 2.00% incl, `try_fast_set_named_fused` 1.33% incl, `try_fast_get_named_same_reg` 1.11% incl / **16.3% of `ai-astar`**, `versioned_own_value` 0.55%) — across **all four lanes** with `0 B` growth in `dispatch::<false>`.
  3. **`CompareJumpFalse` / Captured-Operand OOL Recovery, `try_fast_call_local` Deduplication, and `bitops-bits-in-byte` Dispatch Cleanup (S5.3)** attacks **`~6.5%` dev mean** (`try_fast_call_local` 1.84% #5 at **`8,224 B`** due to double-inlined `execute_borrowed_callee_action`, `try_captured_cell_load` 1.45% #8 at `5,088 B`, `try_compare_jump_false_general` 1.24% #9 / **11.98% self & 25.6% incl in `ai-astar`** / `3.69%` in `top_level_function_call`, plus double-OOL `try_binary_slow -> try_read_captured_number` at `8.1%` in `imaging-gaussian-blur`) AND diagnoses/removes the Stage 4 `+5.8%` instruction regression in `bitops-bits-in-byte` inside `dispatch::<false>` (exact `01-_b0__.asm` diagnosis: (a) `CompareConstJumpFalse` at `0x1000cdfe9` runs `decode_binary_op` + a 24-bit `0xFFF9FF` bitmask test before checking `Value::Number` and re-checks `addl $-9; cmpl $10` at `0x1000cec9b`, plus materializes a boolean `movb $1, %dl` on `fast_read_slot_hot`; (b) `BinaryConst` at `0x1000ceb98` re-tests `andb $32, %cl` (`!lhs_local`) with a 9-insn `clear_l` computation and spills `NO_REG` to `-96(%rbp)` even after `lhs_local` already proved `clear_l == NO_REG`; (c) `Binary` at `0x1000cdc4c`/`0x1000cee49` checks `flags >= HOT_LOCAL_ASSIGN` first (missing `b & m` where `assign_dst == 0`), re-tests `cmpb $96, %dl`, spills `clear_r` to `-96(%rbp)`, and double-clamps `decode_binary_op` at `0x1000cccf2` + `0x1000ceea3`), directly recovering up to 5 of the 7 Stage 4 regressions and accelerating broad call microbenchmarks (`plain_function_call` 30.9% call).
  4. **Explicit rejection of `Value` representation changes in Stage 5**:
     - **S5 `unsafe` 8-byte NaN-boxed `Value` + custom `HeapHeader`**: Disqualified by the standing rule (`no unsafe`) AND bounded by `value_clone_drop = 5.1%` dev mean (down −1.5pp in Stage 4; QuickJS-NG also uses a 16-byte `JSValue` on x86_64).
     - **Safe `Value::Int32(i32)` variant inside the 16-byte `Value` enum**: `Vm::dispatch::<false>` currently measures **`21,456 B`** against a **`21,504 B`** ceiling (**48 B headroom**) and **`subq $456`** (**0 B stack-frame headroom**). Adding `Value::Int32(i32)` touches **2,508 `Value::Number` match sites** across the workspace (`value/mod.rs`, `value/access.rs`, `operations.rs`, `gc.rs`, `vm.rs`, `vm/inline_data.rs`, `vm_props.rs`, `vm_fast_native.rs`, `array/`, `math.rs`, etc.), requires exact JS NaN/`-0`/overflow (`i32::MIN.checked_neg()`, `0 * -1 => -0.0`, `checked_add/sub/mul` overflow promotion to `f64`, exact division/modulo), and injects 4-way `(Int32|Number)` tag dispatch into `Binary`, `BinaryConst`, `CompareJumpFalse`, `CompareConstJumpFalse`, `UpdateLocal`, and `Unary` — blowing `dispatch::<false>` by an estimated **+3–6 KiB** past the L1i/spill cliff, hurting `f64`-heavy workloads (`matter-js` 28% numeric, `imaging-gaussian-blur`, `imaging-desaturate`, `audio-*`), and missing the 6 slowest dev workloads (`immutable` 2.49×, `lodash` 2.30×, `moment` 2.29×, `meriyah` 2.29×, `js-yaml` 2.26×, `papaparse` 2.12×; integer-heavy `big.js/arith` is already `1.33× NG`). **Value representation stays unchanged (`size_of::<Value>() == 16`, 12 variants, zero `unsafe`, zero GC tracing changes).**

- **Explicitly out of scope**: `Value` representation changes (`Int32` or 8-byte NaN-boxing), RegExp matcher optimization (`5.19%` dev mean, orthogonal unit), `JsonParser` native codegen, any `unsafe` code, global mutable state, parser changes, or benchmark-shaped recognizers.

---

## 2. Exact Files in Scope, Deletions, and Changed Types/IR/Ops

### 2.1 Files in Scope (By Independent Sub-Step, in Landing Order S5.3 → S5.2 → S5.1)

| Sub-Step | Path | Stage 5 Responsibility |
|---|---|---|
| **S5.3** | `crates/qjs-runtime/src/bytecode/vm_call_fast.rs` | Deduplicate `try_fast_call_local`: compute `action` in one `if/else` (authoritative local vs direct received upvalue) and call `execute_borrowed_callee_action` **once**, cutting `try_fast_call_local` from `8,224 B` -> `<= 5,120 B`. |
| **S5.3** | `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `vm.rs`, `vm_props.rs` | (1) Remove the `bitops-bits-in-byte` `+5.8%` `dispatch::<false>` overhead on `Binary`/`BinaryConst`/`CompareConstJumpFalse` (raw `u8` op-tag dispatch avoiding double `decode_binary_op` clamping and the `0xFFF9FF` bitmask before `Value::Number`; check `both_local` cleanly without redundant re-tests or `-96(%rbp)` `NO_REG` spills; keep `dispatch::<false> <= 21,504 B` and `subq <= 456`). (2) In `try_compare_jump_false_general`, inline `eval_primitive_compare_fast` + object/array/function `ptr_eq` directly (deleting the extra `#[inline(never)] eval_non_number_compare_general` call), keeping mixed-temp numeric compares lean in a single OOL call without inflating `dispatch::<false>`. (3) Inline `read_captured_number_inline` into `try_binary_slow`, `try_binary_const_slow`, and `try_compare_jump_false_general` (eliminating double-OOL calls per captured/global operand on `imaging-gaussian-blur` and `top_level_function_call`). (4) Hoist the `READONLY_UPVALUES \| DIRECT_MUTABLE_UPVALUES` and `HAS_GLOBAL_ROOT` fast branches in `try_captured_cell_load` and split cold fallback out so its hot path stays compact. |
| **S5.2** | `crates/qjs-runtime/src/bytecode/named_property_cache.rs`, `named_property_cache/stores.rs`, `value/object/slot_reads.rs`, `value/layout/storage.rs` | Reassign `CacheData::mono_slot_flags: Cell<u32>` bits with **zero new fields** (`size_of::<CacheData>() <= 112` unchanged): low 29 bits = slot index (`MONO_SLOT_MASK = 0x1fff_ffff`, max `536,870,911`; shared layouts cap at `DICTIONARY_WIDTH = 128` in `value/layout/mod.rs:64` & `edit.rs:189`, and we enforce `slot <= MAX_LAYOUT_SLOT` at assignment in `value/layout/storage.rs:108` and in `sync_mono_fast_path`), bit 29 = `MONO_WRITABLE_BIT`, bit 30 = `MONO_VERIFY_BIT`, bit 31 = `MONO_PROTO_CONST_BIT` (sign bit so own-vs-proto check is a single `testl/js`). When `first_active` holds a monomorphic prototype `Constant` on a shared ordinary layout, `get_hot_proto_const_into` checks `object.matches_shared_layout_id(domain, expected_id)` + `entry.chain.validity.is_valid()` + `constant.copy_data_into(dst)` without calling `get_slow_into` or borrowing `CacheData::state`. Add `ObjectRef::matches_shared_layout_id(&self, domain, expected_id)` in `slot_reads.rs`. |
| **S5.2** | `crates/qjs-runtime/src/bytecode/vm/inline_props.rs` | (1) Rewrite `try_fast_get_named_same_reg` to read from `&regs[reg]` into a stack `out` before `store_slot(&mut regs[reg], out)`, deleting `clone_value_fast` + `discard` on `x = x.next` / `curr = curr.parent`. (2) Route `try_fast_get_method_named` and `try_fast_get_this_method_named` through `get_hot_method_into` (checking `MONO_PROTO_CONST_BIT` first, then own-shared), and write `String`/`Array`/`Function`/`Map`/`Set` prototype-constant hits directly into `dst` via `copy_data_into` instead of `CacheData::get_value` `Option<Value>` `sret` copies. (3) Merge `try_fast_set_named` + `try_fast_set_named_fused` into one Tier-B helper and delete the redundant `receiver.clone()` on `obj_is_this` (`this.x = v`). |
| **S5.1** | `crates/qjs-runtime/src/context/services.rs` | Add `pub(crate) active_storage: Option<crate::bytecode::frame_bank::FrameStorage>` directly on `RuntimeServices` (**no `RefCell`**; exclusive ownership enforced statically by `&mut RuntimeServices`; `None` whenever a `Vm` is executing or idle, `Some(storage)` only while parked across a Rust call; unwound and dropped on `RuntimeServices::drop`). |
| **S5.1** | `crates/qjs-runtime/src/bytecode/frame_bank.rs`, `vm_context.rs` | Add `ParkedContext` / `NativeBoundaryGuard` (RAII park/restore of `Vm::storage` into `runtime.active_storage` while moving top-frame `FrameContext` + 4 prefix slots `[callee, this, new_target, ...]` — and for native calls, caller operands into a guard-owned `[Value; 8]` or `Vec<Value>` buffer, never borrowing parked registers — onto the Rust stack with zero clones/allocs) and `FrameStorage::unwind_to(depth: usize)` (clearing only frames `depth..`, preserving `0..depth` intact). Route every re-entrant `Vm -> Context` boundary through `ParkedContext` so **every** Rust→JS re-entry sees `runtime.active_storage`. |
| **S5.1** | `crates/qjs-runtime/src/bytecode/vm.rs`, `vm_frame_init.rs`, `vm_call.rs`, `vm_generator.rs` | Parameterize `Vm` with `boundary_depth: usize` and `Vm::run_to_depth(boundary_depth)` so normal return, uncaught throw, and `Vm::drop` unwind strictly to `boundary_depth` and return `storage` to `runtime.active_storage` when `boundary_depth > 0` (or `frame_stacks.put` when `boundary_depth == 0`). Replace all nested-VM entry functions with **one** unified shared-stack entry (`eval_on_active_or_new_storage` / `eval_shared_stack_direct_leaf` + `eval_shared_stack_full_frame` both driving `Vm` at `boundary_depth = active_storage.frames.len()`, falling back to `frame_stacks.take()` ONLY at `depth == 0` host entry when `active_storage` is `None`). In `vm_generator.rs`, add `SavedActiveStorage` RAII guard around `SuspendedActivation::attach` so resuming a generator inside a callback temporarily parks the caller's `active_storage` on the Rust stack and restores it on yield/return/throw. |
| **S5.1** | `crates/qjs-runtime/src/function/call.rs`, `diagnostics.rs` | Route `call_direct_leaf_function`, `call_function_slice`, `try_construct_direct_leaf_function`, and `call_with_arguments` directly into the single shared-stack entry (using `fast_call_kind_if_admitted` + `CLEAN_SIMPLE` frame push, zero `ActivationContext`/`DirectCallSlots`/`ColdFrame`). Delete nested-VM direct-leaf fallback helpers (`call_direct_indexed_fallback`, `construct_direct_fallback`, `eval_direct_call_bytecode`, `eval_direct_call_fallback`, `Vm::new_with_globals_upvalues_with_stack_and_direct_call_slots`). Add `shared_stack_callback_entries` counter (`perf-counters` only). |

### 2.1a Complete Rust→JS Re-Entry Path Inventory (S5.1)

Every path where Rust code can invoke JavaScript while a `Vm` is active on `RuntimeServices`:

| # | Rust→JS Re-Entry Path | Entry Mechanism in Codebase | Runs on Shared Stack? | Notes / Ownership |
|---|---|---|---|---|
| 1 | **Native builtin callbacks** (`Array.prototype.{map,filter,forEach,reduce,sort,find,flatMap,from}`, `TypedArray.*`, `String.prototype.{replace,replaceAll}`, `JSON.parse` reviver, `JSON.stringify` replacer/`toJSON`, `Map`/`Set`/`WeakMap`/`WeakSet`, `Object.groupBy`, `Iterator.prototype.*`, `RegExp` custom `exec`) | `vm_call.rs` parks `Vm::storage` via `NativeBoundaryGuard` (guard-owned `[Value; 8]`/`Vec<Value>` arg buffer, never borrowing parked regs) → `call_native_function` → `function::call_function` / `call_function_slice` / `call_with_arguments` → single shared-stack entry | **Yes** | Non-reentrant `try_fast_global_native_call` / `try_fast_native_slice_call_in_regs` stay zero-copy (never call JS); all general natives park first. |
| 2 | **Getters and setters reached from IC slow paths & property ops** (`vm/prop_ops.rs`, `vm_props.rs`, `vm_set.rs`, `vm_bindings.rs`, `vm_scopes.rs`, `vm_with.rs`, `object/descriptor.rs`, `object/prototype.rs`) | `Vm` parks `storage` via `ParkedContext` before calling `get_property*`/`set_property*`/`direct_leaf_getter` → `call_function` / `call_with_arguments` → single shared-stack entry | **Yes** | Zero `RefCell` borrows held across JS (`ObjectRef::0.properties` released before getter/setter call). |
| 3 | **`ToPrimitive` (`valueOf`/`toString`/`[Symbol.toPrimitive]`) from `Binary`/compare/unary/key coercion** (`vm.rs::coerce_property_key`, `vm_ops.rs`, `vm/general_ops.rs`, `operations.rs`, `string/coercion.rs`, `value/coercion.rs`) | `Vm` parks `storage` via `ParkedContext` before `to_property_key_value`/`eval_binary_values`/`eval_compare`/`to_number`/`to_string` → `call_function` → single shared-stack entry | **Yes** | Same single entry. |
| 4 | **Proxy traps** (`proxy.rs`: all 13 MOP traps reached from calls, property reads/writes, `in`, `delete`, `for..in`, `Object.*`, `Reflect.*`, `with`, classes) | `Vm` parks `storage` via `ParkedContext` before any `&mut Context` call that can reach a `Proxy` → `proxy.rs` → `call_function`/`call_with_arguments` → single shared-stack entry | **Yes** | Proxy trap argument arrays are owned by `proxy.rs`, never borrowing parked registers. |
| 5 | **Iterator protocol & explicit resource management** (`vm_iter.rs` `for..of`/spread/destructuring/`yield*`, `vm_dispose.rs` `using`/`await using`, `map.rs`, `set.rs`, `set/composition.rs`, `object/from_entries.rs`, `iterator/{from,zip}.rs`, `promise/combinators.rs`) | `Vm` parks `storage` via `ParkedContext` before calling iterator/dispose helpers → `call_function` → single shared-stack entry | **Yes** | Covers `[Symbol.iterator]`, `.next()`, `.return()`, `.throw()`, `[Symbol.dispose]`, `[Symbol.asyncDispose]`. |
| 6 | **`Function.prototype.{call,apply,bind}` and `Reflect.{apply,construct}`** | Direct JS calls already unwrap iteratively on the active `Vm` (`vm_call.rs::dispatch_call_slice` / `dispatch_construct_slice`). Indirect calls from Rust (`native/`, `reflect.rs`) go via `call_with_arguments` → single shared-stack entry | **Yes** | No dual path. |
| 7 | **Direct `eval` & indirect `eval`** (`vm_call.rs::invoke_direct_eval_or_call`, `eval.rs`) | `invoke_direct_eval_or_call` prepares `ScopeCursor`/`PrivateEnvironment`, copies args to guard buffer, parks `storage` via `ParkedContext` → `native_eval` → `eval_function_bytecode` → single shared-stack entry | **Yes** | Pushes eval frame at `boundary_depth` on `runtime.active_storage`. |
| 8 | **Class field initializers, static blocks, heritage, `super()`** (`function/call.rs::initialize_instance_fields`, `vm_class.rs`, `vm_class_region.rs`) | `Vm` parks `storage` via `ParkedContext` (or already parked inside `call_with_arguments`) → single shared-stack entry | **Yes** | Same single entry. |
| 9 | **Generator & async function creation/resume** (`generator.rs`, `async_function.rs`, `async_generator.rs`, `bytecode/vm_generator.rs`) | Suspended frames live in `SuspendedActivation(Box<SuspendedActivationData { storage: FrameStorage, root_env, suspension }>)` owned by `GeneratorState::SuspendedStart`/`SuspendedYield` (cannot stay on the caller's `FrameStorage` across suspension). On `start_suspended_at_body`/`run_from_start`/`run_from_yield`, `SavedActiveStorage` temporarily moves `runtime.active_storage.take()` onto the Rust stack and restores it on yield/return/throw. | **Own suspended storage for the generator itself; shared stack for all callbacks inside the generator** | Resuming inside a callback never overwrites the caller's parked `active_storage`, and callbacks invoked inside the generator share the generator's `FrameStorage` above frame 0. |
| 10 | **Promise reaction jobs** (`promise/jobs.rs::drain_promise_jobs`, `vm_bindings.rs`, `vm_jobs.rs`, `vm_module.rs`, `module/{mod,link}.rs`) | Drained at depth 0 (`js_frames == 0`, `runtime.active_storage == None`) via `call_function` → single shared-stack entry (sees `active_storage == None`, acquires one pooled `FrameStorage` at `boundary_depth = 0`) | **Host/depth-0 entry (`active_storage == None`); shared stack for all nested callbacks inside each job** | One unified entry; no separate job-VM constructor. |
| 11 | **Host callbacks & module evaluation** (`host.rs`, `native.rs`, `vm_module.rs`, `vm_import.rs`, `agent.rs`) | Host `NativeFunction` called from JS runs with `Vm::storage` parked in `runtime.active_storage`; re-entering JS with `&mut Context` (`call_function`/`eval_bytecode_with_env`) uses the single shared-stack entry. Fresh top-level host `Realm::eval` (`eval_bytecode_in_realm` with new `RuntimeServices`) has `active_storage == None` and runs at depth 0. Synchronous module evaluation (`vm_module.rs`) routes through the same entry. | **Yes** when using active `Context`; depth-0 host entry only when `active_storage == None` | A nested `Vm` with its own `FrameStorage` exists **only** for depth-0 host entry (`active_storage == None`) and suspended generators (`SuspendedActivation`). |

### 2.1b `RuntimeServices::active_storage` Type & Borrow Discipline (S5.1)

- **Exact type**: `pub(crate) active_storage: Option<crate::bytecode::frame_bank::FrameStorage>` on `RuntimeServices` (`crates/qjs-runtime/src/context/services.rs`).
- **Borrow discipline**: Plain `Option<FrameStorage>` owned directly by `RuntimeServices` — **no `RefCell`**. Exclusive access is statically guaranteed by `&mut RuntimeServices`:
  - While any `Vm` is executing bytecode, `vm.storage` owns the `FrameStorage` and `runtime.active_storage` is `None`.
  - Before calling any re-entrant Rust function with `&mut Context<'_>`, `Vm` creates a stack-local RAII `ParkedContext` / `NativeBoundaryGuard` that flushes `self.active`, detaches the top frame's `FrameContext` + 4 prefix slots (and for native calls moves `callee`/`this`/`args` into a guard-owned `[Value; 8]` or `Vec<Value>` buffer — **never borrowing parked registers**), and moves `self.storage` into `self.runtime.active_storage = Some(storage)`.
  - On Rust→JS re-entry, the single shared-stack entry takes `runtime.active_storage.take()` (making `active_storage == None` again while the inner `Vm` runs at `boundary_depth = storage.frames.len()`), and returns `storage` (unwound to `boundary_depth`) to `runtime.active_storage = Some(storage)` before returning to Rust.
  - When `ParkedContext` / `NativeBoundaryGuard` drops (normal return, JS error, or unwind), it takes `storage` back from `runtime.active_storage`, restores `FrameContext` + prefix slots, restores `vm.storage`, and reloads `vm.active`.
  - **Zero `RefCell` borrows are ever held across a call into JS** (checked across `ObjectRef::0.properties`, `CacheData::state`, `GeneratorState`, and `RuntimeServices`).

### 2.1c Proof That `LayoutId` Identity Implies Exact `[[Prototype]]` (S5.2)

1. **Canonical root per `(Prototype::identity, flavor)`**: `PropertyOwner::root_for(prototype, flavor)` (`crates/qjs-runtime/src/value/layout/roots.rs:119-153`) keys `self.0.roots` by `(kind, address, flavor)` where `(kind, address) = prototype.map(Prototype::identity).unwrap_or((0, 0))` (`roots.rs:123-124`). Every distinct `[[Prototype]]` identity gets a distinct root `Layout` with a freshly allocated monotonic, never-reused `LayoutId` (`self.domain().next_layout_id()`, `roots.rs:134`) and `prototype: prototype.map(WeakPrototype::new)` (`roots.rs:143`).
2. **Transitions preserve prototype identity**: Every shared layout transition (`append`, `reconfigure`, `integrity`) inherits `self.prototype.clone()` and allocates a fresh `LayoutId`; layouts never mutate their `prototype` field in place.
3. **`setPrototypeOf` / `__proto__` always transitions `LayoutId`**: `Object.setPrototypeOf` and the `Object.prototype.__proto__` setter (`crates/qjs-runtime/src/object/prototype.rs:97-103`) call `ObjectRef::set_prototype_slot` (`crates/qjs-runtime/src/value/object.rs:935,951`) → `NamedStore::set_prototype` (`crates/qjs-runtime/src/value/layout/prototype.rs:320`) → `NamedStore::rebase` (`prototype.rs:326-378`). Whenever prototype identity changes (`prototype.rs:328-330`), `rebase` fetches a root for the **new** prototype (`owner.empty_layout`/`owner.root_for`, `prototype.rs:334-338`), invalidates dependencies (`prototype.rs:340`), clears any cached guard (`prototype.rs:341`), and rebuilds `self.layout` from that new root (replaying own-property transitions `next = next.append(...)`, `prototype.rs:353-363`), assigning a strictly different `LayoutId`.
4. **Deferred seeds, dictionaries, non-ordinary flavors, and foreign domains are excluded**: `LayoutVersion::shared_ordinary_layout_id_in(domain)` (`crates/qjs-runtime/src/value/layout/version.rs:46-63`) returns `Some(layout.id)` **only** when `self.epoch == 0 && !layout.dictionary && !layout.deferred_seed && !layout.transient && layout.flavor == 0 && layout.domain.ptr_eq(domain)`. Therefore, within a domain, `store.layout_id().get() == expected_id && store.domain().ptr_eq(domain)` strictly implies the exact `[[Prototype]]` and own-property shape of the cached layout.

### 2.2 Exact Deletions (Zero Dual Paths)

1. **S5.1 deletions**:
   - `function::call::call_direct_indexed_fallback` and `construct_direct_fallback`;
   - `bytecode::vm::eval_direct_call_bytecode` and `eval_direct_call_fallback`;
   - `Vm::new_with_globals_upvalues_with_stack_and_direct_call_slots` (replaced by unified shared-stack frame entry; root script/eval entry keeps `Vm::new` / `Vm::with_frame_bytecode`).
2. **S5.2 deletions**:
   - Redundant `clone_value_fast` + `discard` bounce in `try_fast_get_named_same_reg`;
   - Redundant `receiver.clone()` on `this.x = v` and split double-`#[inline(never)]` `try_fast_set_named -> try_fast_set_named_fused` bounce;
   - `Option<Value>` `sret` `fast_get_named_method_value` / `CacheData::get_value` detour in `try_fast_get_method_named` for `String`/`Array`/`Function` receivers.
3. **S5.3 deletions**:
   - Duplicate second inlined copy of `execute_borrowed_callee_action` inside `try_fast_call_local`;
   - Extra `#[inline(never)] eval_non_number_compare_general` wrapper hop;
   - Separate `#[inline(never)] try_read_captured_number` hop from `try_binary_slow` / `try_binary_const_slow` / `try_compare_jump_false_general`.

### 2.3 Changed Types / IR / Ops

- **Bytecode / `RegInst` IR**: **Unchanged** (`size_of::<RegInst>() == 12`; no new or modified `RegOp`s).
- **`Value` enum**: **Unchanged** (`size_of::<Value>() == 16`, 12 variants, zero `unsafe`).
- **`FrameHeader`**: **Unchanged** (`size_of::<FrameHeader>() == 64`, `align_of == 8`).
- **`CacheData`**: **Unchanged size** (`size_of::<CacheData>() <= 112`; zero fields added; `mono_slot_flags: Cell<u32>` uses bits 0..28 (`MONO_SLOT_MASK = 0x1fff_ffff`, max `536,870,911`, enforced at layout slot assignment and `sync_mono_fast_path`; shared layouts cap at `DICTIONARY_WIDTH = 128`), bit 29 = `MONO_WRITABLE_BIT`, bit 30 = `MONO_VERIFY_BIT`, bit 31 = `MONO_PROTO_CONST_BIT`).
- **`RuntimeServices`**: Adds `active_storage: Option<FrameStorage>` (48 bytes, plain `Option`, no `RefCell`, empty when idle).

---

## 3. Complete Invariant Matrix

| Surface | Invariant & Mechanical Proof |
|---|---|
| **Environment & binding model (`docs/design/env-model-rewrite.md`)** | Strictly slot-indexed locals + shared `BindingCell`s; zero name-keyed snapshots. S5.1 uses the exact same `fast_call_kind_if_admitted` + `finalize_direct_leaf_push_from_top` path as JS→JS calls (`CLEAN_SIMPLE`, `READONLY_UPVALUES`, `DIRECT_MUTABLE_UPVALUES`, `SLOPPY_DIRECT`). Caller `FrameContext` + 3 prefix slots move cleanly into `NativeBoundaryGuard` and restore identically (preserving any lazily materialized `ContextOwner`!). |
| **Captured cells** | `BindingCell`s own independent `Rc`s and never point into `FrameStorage::registers`. S5.1 never shares or aliases caller registers with callback frames (`callee_base = caller_end + PREFIX`). S5.3's inlined `read_captured_number_inline` preserves exact `HAS_GLOBAL_ROOT`, `DIRECT_EVAL_WITH_STACK`, `indexed_cell_slots`, `realm_binding_generation`, and `scope_cursor_is_none` guards. |
| **`with` / direct-`eval` / `arguments`** | Direct `eval` keeps `DirectEvalSite` borrowing the caller's prepared `ScopeCursor` + `PrivateEnvironment` while parking `self.storage` cleanly before calling `native_eval` (whose `eval_call_bytecode` pushes onto `runtime.active_storage` at `boundary_depth`!). `with` and `arguments`-using functions fail `fast_call_kind_if_admitted` and push a full frame onto `runtime.active_storage` at `boundary_depth` via `prepare_full_frame_into_storage` (same semantics, shared stack). |
| **Generators & async suspension** | Suspended generator/async frames live in `SuspendedActivation(Box<SuspendedActivationData>)` owned by `GeneratorState::SuspendedStart`/`SuspendedYield` (never on the caller's `FrameStorage` across suspension). Calling a `function*` or `async function` inside a callback creates its `SuspendedActivation` without disturbing `runtime.active_storage`; resuming it (`start_suspended_at_body`/`run_from_start`/`run_from_yield`) saves `runtime.active_storage.take()` in an RAII `SavedActiveStorage` guard, runs on the generator's own `FrameStorage` (allowing callbacks *inside* the generator to share that storage), detaches back on `yield`/`await` (or drops on return/throw), and restores the caller's `active_storage` on exit/error. |
| **Diagnostics (`Error().stack` & error locations)** | `ParkedContext` preserves the active caller's `FrameContext` / `CreationContext` (and writes back any lazily materialized `ContextOwner`), and `Vm` preserves exact frame-origin capture (`capture_error_origin`). `Error().stack` and error locations inside callbacks must be unchanged vs `2aa0bd35` (compared directly against base `2aa0bd35`, not NG). |
| **Stack overflow & re-entrancy (depth probe)** | Arbitrary nesting `JS -> native -> JS -> native -> JS` nests `boundary_depth` monotonically (`0 < d1 < d2 < ...`) on the single `FrameStorage`, checked on every entry against BOTH `stack_policy.try_push_js_frame` (JS frame budget) AND `stack_policy.check_call_entry` (C-stack pointer anchor). Unbounded native↔JS recursion (`[1].map(function f(){ return [1].map(f) })`) must raise a catchable `RangeError`, never abort. `T077-s3a-depth-probe.py` must lose 0 depth vs `2aa0bd35` in both debug and release. |
| **Exceptions & `finally`** | When a callback throws across a native frame (e.g. `Array.prototype.sort`/`forEach`/`map`/`reduce`, `String.prototype.replace`, `JSON.parse` reviver, Proxy trap, getter/setter), `Vm::run_to_depth(boundary_depth)` unwinds frames `boundary_depth..` (running inner `try`/`finally` handlers inside the callback), calls `FrameStorage::unwind_to(boundary_depth)` to clear written slots & return any `ColdFrame`s for `boundary_depth..` while leaving `0..boundary_depth` untouched, restores `storage` to `runtime.active_storage`, and returns `Err(err)` to the native builtin. The native propagates `Err(err)` out through `NativeBoundaryGuard::drop`, which restores `self.storage` + `prefix` + `header.service`, reloads `self.active`, and routes `Err(err)` to the outer JS frame's `catch`/`finally` handlers. |
| **Runtime-drop teardown contract (`host.rs`, `gc.rs`)** | `RuntimeServices::active_storage` is `None` at every quiescent boundary (RAII `ParkedContext`/`NativeBoundaryGuard` always removes/restores it on normal return, JS throw, or unwind), and `RuntimeServices::drop` unwinds & drops any storage before `teardown_when_orphaned`. While a callback is active on the Rust stack, every `Value` in `FrameStorage::registers` (parked or active) and in `NativeBoundaryGuard` (detached prefix + moved args) retains real `Rc` strong counts > 0, so the Bacon-Rajan trial-deletion collector (`gc.rs`) automatically treats them as external roots without scanning `FrameStorage` directly; no `CacheData` mono-proto entry holds strong references (`Constant` uses weak handles only, preserving orphan teardown and `WeakRef` semantics). |
| **`QJS_FORCE_EVAL_EXPOSURE`** | Under `QJS_FORCE_EVAL_EXPOSURE=1`, `finalize_direct_leaf_push_from_top` already checks `forcing` and skips `CLEAN_SIMPLE`, taking a `ColdFrame` and calling `force_binding_exposure(first_scope)`. Because S5.1 uses `finalize_direct_leaf_push_from_top` directly and S5.2/S5.3 gate all local accesses on `fast_read_slot_hot` / `fast_assign_slot_hot`, forced exposure routes cleanly through `BindingCell`s on every path. |
| **IC invalidation (`docs/design/core-rebuild-objects.md`)** | S5.2's `MONO_PROTO_CONST_BIT` fast path checks: (1) `object.matches_shared_layout_id(domain, expected_id)` (never-reused `LayoutId` implying exact `[[Prototype]]` and domain identity), (2) `entry.chain.validity.is_valid()` (prototype-chain generation check), and (3) `constant.copy_data_into(dst)` (weak upgrade — dead weak targets miss cleanly). On any prototype mutation, shadowing property add, or `QJS_DISABLE_IC=1`, `first_active` / `mono_layout_id` is cleared (`0`) or `validity.is_valid()` returns `false`. `QJS_VERIFY_IC=1` invokes `verify_hot` on every mono-proto hit. |

---

## 4. Expected Payoff Estimates (Grounded in `main` `2aa0bd35`)

> **Note:** All payoff percentages below are **planning estimates** derived from the `2aa0bd35` attribution profile. **Acceptance is by measurement only** (per-sub-step iMac no-timing instruction counts + §5 disassembly, 3-block preview, and lead-run formal 30-block + held-out comparisons). Any sub-step that does not reduce retired instructions on its target cases is reverted, not kept.

| Sub-Step | Measured Surface (`2aa0bd35`) | Capture Est. | Expected Dev (10) | Expected Ext (45) | Expected Broad+Sent (31) | Key Cases & Regressions Recovered |
|---|---|---:|---:|---:|---:|---|
| **S5.1 — Shared-stack native callbacks** | Dev `3.71%` mean / `3.00%` pooled (`1.50M` nested VMs); Ext 5/45 cases (`472K` nested VMs); Broad+Sent `0/31` | ~70–80% | **−2.5% to −3.0%** | **−0.6% to −1.0%** | `~0.0%` | `lodash` (−7–8%), `immutable` (−6–7%), `graphlib` (−5–6%), `meriyah`, `string-unpack-code` (−13–15%), `hash-map`, `raytrace-public-class-fields` (recovers S4 1.022). |
| **S5.2 — Named-Property IC & Prototype-Method Flattening** | `named_property_ic` `12.4%` mean / `14.6%` pooled (`~5.2%` pooled in directly targeted Tier-B helpers); `363.8M` ext IC hits | ~35–50% of targeted helpers | **−1.8% to −2.8%** | **−1.5% to −2.8%** | **−1.2% to −2.5%** | 9/10 dev cases (`moment`, `meriyah`, `diff`, `matter-js`, `graphlib`, `papaparse`, `js-yaml`), `ai-astar` (−4–6% from zero-clone `same_reg`), `imaging-gaussian-blur` (`8.15%` method IC), `string-validate-input` (recovers S4 1.032), `prototype_method_call`, `polymorphic_call_site`. |
| **S5.3 — `CompareJumpFalse` / Captured-Operand OOL Recovery & `try_fast_call_local` Dedup** | `~6.5%` dev mean (`try_fast_call_local` 1.84%, `try_captured_cell_load` 1.45%, `try_compare_jump_false_general` 1.24%, `try_binary_slow`/captured ~1.0%) | ~25–40% | **−1.5% to −2.5%** | **−1.5% to −2.5%** | **−2.0% to −3.5%** | Recovers `ai-astar` (`12.0%` self / `25.6%` incl OOL cmp!), `imaging-gaussian-blur` (`8.1%` double-OOL captured binary), `top_level_function_call` (`1.035`), speeds `plain_function_call` (`30.9%` call), `function_call_reordered`, `recursive_call_tree`, all 10 dev cases. |
| **Total Stage 5 Projection (Multiplicative)** | **~22% direct surface** | — | **−5.7% to −8.1%** (`0.919–0.943×`) | **−3.6% to −6.2%** (`0.938–0.964×`) | **−3.2% to −5.9%** (`0.941–0.968×`) | **Dev: `2.00× -> ~1.84–1.89× NG`**; **Ext: `1.31× -> ~1.23–1.26× NG`**; **Broad+Sent: `1.52× -> ~1.43–1.47× NG`**; **Held-out: `< 1.0`**; recovers 4–5 of 7 Stage 4 regressions. |

---

## 5. Mandatory x86_64 Release Disassembly Checks

Verified on the iMac against the canonical release binary (`nm` + `objdump -d`) after **each** sub-step (S5.1, S5.2, S5.3) and before formal timing:

| Check | `main` (`2aa0bd35`) Baseline | Stage 5 Target | How Verified |
|---|---:|---:|---|
| `Vm::dispatch::<false>` text size | 21,456 B | **`<= 21,504 B`** (0 growth in S5.1 & S5.2; strictly `<= 21,504 B` in S5.3) | `objdump -d` span |
| Combined `Vm::dispatch::<false>` + `<true>` | 43,776 B | **`<= 44,032 B`** | `objdump -d` sum |
| `Vm::dispatch::<false>` stack frame (`subq $N, %rsp`) | 456 B | **`<= 456 B`** (zero stack-frame growth) | Prologue `subq` |
| `Vm::try_fast_call_local` text size | 8,224 B | **`<= 5,120 B`** (after S5.3 deduplication) | `objdump -d` span |
| Deleted nested-VM symbols (`eval_direct_call_fallback`, `call_direct_indexed_fallback`) | Present | **0** (deleted after S5.1) | `nm` / `objdump` grep |
| `broad/empty_loop` retired instructions vs `2aa0bd35` | 26.44B (200M iters) | **`<= 1.000×`** (zero dispatch-loop cliff) | iMac insns check |
| `size_of::<Value>()`, `RegInst`, `FrameHeader`, `CacheData` | 16 / 12 / 64 / `<= 112` B | **Unchanged** (compile-time `const _: ()` asserts) | Build assert |

---

## 6. Risks & Mitigations

| Risk | Mitigation |
|---|---|
| **S5.1: Re-entrant callback throw/unwind corrupts caller frames `0..boundary_depth` or leaves `active_storage` stranded as `None`** | Always use RAII `NativeBoundaryGuard` (restores `storage`, `prefix`, and `FrameContext` in `Drop` on every return/error path); `FrameStorage::unwind_to(boundary_depth)` asserts `frames.len() >= boundary_depth` and clears ONLY `boundary_depth..`; add unit & differential tests for nested throws (`Array.map` throwing inside `Array.sort` inside `try/finally`), `QJS_POISON_RELEASED_SCOPES=1`, and recursive native↔JS re-entrancy. |
| **S5.1: Native accesses `ctx.caller()` / error origin / direct `eval` while `storage` is parked** | `NativeBoundaryGuard` moves caller's `FrameContext` + 3 prefix slots onto the Rust stack and passes `ActivationBorrow::Indexed` / `ActivationBorrow::Full` through `Context`; on `Drop`, `NativeBoundaryGuard` writes `FrameContext` back (retaining any lazily materialized `Box<ActivationContext>`!). Direct `eval` prepares `ScopeCursor` before parking and runs `eval_call_bytecode` on `runtime.active_storage` at `boundary_depth`. |
| **S5.1: Rust stack frame growth in `eval_shared_stack_direct_leaf` reduces `forEach`/`map`/`reduce` recursion depth** | Mark `eval_shared_stack_direct_leaf` `#[inline(never)]`, keep its stack frame compact (no inline `ColdFrame` or `ActivationContext` locals), and gate on `T077-s3a-depth-probe.py` debug & release vs `2aa0bd35` (0 lost depth). |
| **S5.2: Stale prototype-constant hit after prototype mutation, shadowing property add, or cross-domain `LayoutId` aliasing** | Reuse the existing `Bytecode::bind_ic_domain_for_*` domain binding + `object.matches_shared_layout_id(domain, expected_id)` (never-reused `LayoutId` implies exact `[[Prototype]]`) + `entry.chain.validity.is_valid()` + weak `Constant::copy_data_into`. Verify with `QJS_VERIFY_IC=1`, `QJS_DISABLE_IC=1`, and prototype-mutation / realm-teardown tests. |
| **S5.3: Expanding `try_compare_jump_false` inline tips `dispatch::<false>` over `21,504 B` or `subq $456`** | Check `objdump -d` span and `empty_loop` insns immediately after S5.3. If inlining mixed-temp numeric compares pushes `dispatch::<false>` over `21,504 B`, keep `try_compare_jump_false` at its exact `2aa0bd35` inline footprint and flatten everything inside `#[inline(never)] try_compare_jump_false_general` (still eliminating the double-OOL `eval_non_number_compare_general` and `try_read_captured_number` hops!). |

---

## 7. Sub-Step Landing Sequence (S5.3 → S5.2 → S5.1; Each Compiling, `check-touched`-Green, Separately Measured)

1. **S5.3 — `CompareJumpFalse` / Captured-Operand OOL Recovery, `try_fast_call_local` Deduplication, and `bitops-bits-in-byte` Dispatch Cleanup**:
   - Deduplicate `try_fast_call_local` (`8,224 B -> <= 5,120 B`); clean up `Binary`/`BinaryConst`/`CompareConstJumpFalse` in `vm.rs`/`inline_data.rs` to eliminate the `bitops-bits-in-byte` `+5.8%` `dispatch::<false>` overhead (within `dispatch::<false> <= 21,504 B` and `subq <= 456`); flatten `try_compare_jump_false_general` (delete `eval_non_number_compare_general` hop, inline primitive + object `ptr_eq`, fast mixed-temp number compare); inline `read_captured_number_inline` into `try_binary_slow`/`try_binary_const_slow`/`try_compare_jump_false_general`; tighten `try_captured_cell_load`.
   - *Checks*: iMac no-timing insns delta vs `2aa0bd35` (10 dev, 7 regressions including `bitops-bits-in-byte` before/after, controls) + §5 disasm check (`dispatch::<false> <= 21,504 B`, `subq <= 456`, `try_fast_call_local <= 5,120 B`, `empty_loop <= 1.000×`). Revert if target instructions do not drop.
2. **S5.2 — Named-Property IC & Prototype-Method Flattening**:
   - Reassign `mono_slot_flags` bits (`MONO_PROTO_CONST_BIT = 1 << 31`, `MONO_VERIFY_BIT = 1 << 30`, `MONO_WRITABLE_BIT = 1 << 29`, `MONO_SLOT_MASK = 0x1fff_ffff` enforced at layout slot assignment and `sync_mono_fast_path`); add `ObjectRef::matches_shared_layout_id` + `get_hot_method_into`; zero-clone `try_fast_get_named_same_reg`; flatten `try_fast_get_method_named` / `try_fast_get_this_method_named` (including `String`/`Array`/`Function`/`Map`/`Set` direct `copy_data_into`); merge `try_fast_set_named` + `try_fast_set_named_fused` and remove `this.clone()`.
   - Add focused IC tests (run under **both** `QJS_VERIFY_IC=1` and `QJS_DISABLE_IC=1`):
     - two same-shape objects with different prototypes hitting one site;
     - `Object.setPrototypeOf` after warmup;
     - a prototype method replaced, deleted, or shadowed by an own property after warmup;
     - a cross-realm receiver;
     - `x = x.next` (own/inherited/getter/throwing) and `this.x = v` (non-writable/accessor/frozen `this`).
   - *Checks*: iMac no-timing insns delta vs S5.3 and `2aa0bd35` + §5 disasm check (`dispatch::<false> <= 21,504 B`, `subq <= 456`, `size_of::<CacheData>() <= 112`). Revert if target instructions do not drop.
3. **S5.1 — Unified Shared-Stack Rust→JS Re-Entry (`NativeBoundary` / `ParkedContext`)**:
   - Add `RuntimeServices::active_storage: Option<FrameStorage>`, `ParkedContext`/`NativeBoundaryGuard` (guard-owned arg buffer, never borrowing parked registers), `FrameStorage::unwind_to`, `Vm::run_to_depth`, `SavedActiveStorage` in `vm_generator.rs`, and the single shared-stack entry; port all §2.1a re-entry paths; delete `call_direct_indexed_fallback`/`construct_direct_fallback`/`eval_direct_call_bytecode`/`eval_direct_call_fallback`/`Vm::new_with_globals_upvalues_with_stack_and_direct_call_slots`.
   - Add focused tests:
     - a generator started at top level and resumed inside a `map` callback, and the reverse;
     - a throw inside a generator resumed inside a `sort` comparator, caught outside;
     - an `async` function that awaits inside a `forEach` callback and resumes from a job at depth 0;
     - `return()`/`throw()` on a generator suspended inside a callback;
     - `Error().stack` and error locations inside callbacks unchanged vs `2aa0bd35`;
     - unbounded native↔JS recursion (`[1].map(function f(){ return [1].map(f) })`) raising a catchable `RangeError`, never aborting;
     - nested native↔JS throws + `try`/`finally`, getters/setters/`ToPrimitive`/Proxy traps/iterators/direct `eval`/`with`/`arguments`, `Runtime::drop` orphan reclamation, and `QJS_FORCE_EVAL_EXPOSURE=1`.
   - *Checks*: `perf-counters` nested-`Vm` count on dev lane before and after (`1.50M -> ~10`), `T077-s3a-depth-probe.py` debug & release vs `2aa0bd35` (0 lost depth), iMac no-timing insns delta vs S5.2 and `2aa0bd35` + §5 disasm check (`dispatch::<false> <= 21,504 B`, 0 deleted nested-VM symbols). Revert if target instructions do not drop.
4. **S5.4 — 3-block iMac preview (`t077-s5-preview` vs `2aa0bd35`), at most 1 repair round if needed, full §8.2 correctness gates, Test262 burndown (if results changed), & T077 resume update** (lead runs formal 30-block and held-out).

---

## 8. Case Inventories, Correctness Gates, Attempt Budget, and Aggregate Rule

### 8.1 Case Inventories

- **Development lane (10 cases, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External lane (45 cases, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad microbenchmark lane (25 cases, `benchmarks/manifest.json`)** & **Generic sentinel lane (6 cases, `benchmarks/generic-sentinels-manifest.json`)**: combined with development and external for the equal-case selection portfolio (86 public cases total).
- **Held-out lane (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 8.2 Correctness Gates (All Required Before Formal Timing)

1. **Verifiers**: `reg_lower/verify.rs` (debug/test), `QJS_VERIFY_BINDINGS=1`, `QJS_VERIFY_IC=1`, `QJS_POISON_RELEASED_SCOPES=1`.
2. **`./scripts/check.sh`**: format, clippy (default/`agents`/`perf-counters`), `agents` & `perf-counters` tests, full workspace tests (including `runtime-drop-leak` reclamation tests), benchmark-tool tests, context & file-size checks, Test262 subset.
3. **`./scripts/compare-qjs.sh`** (default) and **`QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`**.
4. **Complete configured Test262 `--all --engine both`** (`QJS_AGENTS=1`, release binary): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; record entry in `docs/conformance/burndown.jsonl`.
5. **Depth probe**: `tasks/diagnostics/T077-s3a-depth-probe.py` debug & release against `2aa0bd35`: **28/28 pass**, **0 `stack-abort`**, **0 lost depth**.
6. **Differential fuzzing**:
   - `tools/binding_fuzz` default 8,000-seed 6-mode run against `2aa0bd35` and QuickJS-NG: **0 REGR / 0 INCONS / 0 CHANGED / 0 crashes/timeouts**.
   - Stage 4 reviewer fuzzers & repros in `/Users/qingyingliu/Code/co-work-space/tmp/t077-s4-review/`: `fuzz.py` (7,500 seeds), `fuzz2.py` (3,000 seeds), and all 55 repro scripts (`m1..m9`, `ev/*`, `tl/*`, `many.js`, `tdzmany.js`) + `callmatrix.js` / `cmpmatrix*.js` against `2aa0bd35` & QuickJS-NG: **0 regressions**.
7. **Dual debug stress**: `cargo test -p qjs-runtime` with `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, both **with** `QJS_FORCE_EVAL_EXPOSURE=1` and **without** it.
8. **0-warning release build** (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §5 x86_64 release disassembly audit.

### 8.3 Aggregate Rule & Attempt Budget

- **Payoff stage rule**: Stage 5 is a **payoff stage**. Under the formal 30-block iMac protocol + held-out acceptance run by the lead, **all four formal aggregates** — **development geomean**, **external aggregate**, **equal-case selection portfolio**, and **held-out geomean** — must be **`< 1.0`** vs `main` (`2aa0bd35`), with cumulative Rust/NG ratios also reported. Local per-case and RSS limits (1.10× case / 1.05× geomean) are diagnostic reports, not vetoes when all four overall aggregates improve.
- **Attempt budget**: **One implementation pass (S5.3 -> S5.2 -> S5.1) plus at most one repair round** if the 3-block preview, disassembly gate, or lead review finds a localized regression or defect. If Stage 5 still fails to beat `2aa0bd35` on all four formal aggregates, stop and source-revert to `2aa0bd35` rather than retaining dual paths.

---

## 9. Implementation Receipts (`agent/t077-exec-core-s5/agy`, Runtime Head `6107cbed`)

### 9.1 Sub-Step Commit Sequence & Per-Step iMac Measurements (No-Timing Insns + §5 Disassembly)

Base revision: `main` = `2aa0bd3566a42c7b9e0d01aab9e9ab95576b71e9` (`2aa0bd35`, binary SHA `78b13d1e...`).

| Sub-step | Commits | iMac Job | 30-Case Geomean Insns (vs prev / vs `2aa0bd35`) | `dispatch::<false>` | `subq` | Combined `dispatch` | `try_fast_call_local` | Deleted nested-VM symbols |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Base (`main`) | `2aa0bd35` | `20261203T070203Z-t077-s5-main-profile` | `1.0000` | `21,456 B` | `456 B` | `43,776 B` | `8,224 B` | 2 present |
| Freeze + Attribution | `dc3e6139` | — | — | — | — | — | — | — |
| **S5.3** | `1abcab87`, `35029df9` | `20261203T075146Z-t077-s53b-insns` | `0.9805` / `0.9805` | `21,152 B` | `456 B` | `43,216 B` | `5,088 B` | 2 present |
| **S5.2** | `628cddec` | `20261203T080113Z-t077-s52-insns` | `0.9994` / `0.9799` | `21,136 B` | `456 B` | `43,184 B` | `5,088 B` | 2 present |
| **S5.1** | `bfe8a005`, `1d557c74`, `6107cbed` | `20261203T090311Z-t077-s51b-insns`, `20261203T092806Z-t077-s5-final-disasm` | `0.9927` / **`0.9732`** | **`21,072 B`** | **`456 B`** | **`43,456 B`** | **`5,120 B`** | **`0`** (`[]`) |

Key per-sub-step instruction highlights (vs preceding step / cumulative vs `2aa0bd35`):
- **S5.3 (`35029df9`)**: 10/10 dev cases `< 1.0` (`matter-js` `0.9728`, `big.js` `0.9860`, `immutable` `0.9898`, `meriyah` `0.9909`, `js-yaml` `0.9913`); recovered `bitops-bits-in-byte` `0.9456`, `imaging-gaussian-blur` `0.9569`, `ai-astar` `0.9158`, `property_dynamic_read` `0.9767`; `global_read` `0.9344`; `property_read` `0.9585`.
- **S5.2 (`628cddec`)**: `sentinel/prototype_method_call` `0.9860` incremental (`0.9628` cumulative), `meriyah` `0.9959`, `moment` `0.9959`, `matter-js` `0.9955`, `graphlib` `0.9958`, `immutable` `0.9963`.
- **S5.1 (`1d557c74` / `6107cbed`)**: `string-unpack-code` `0.9022` incremental (`0.9001` cumulative), `lodash` `0.9581` (`0.9546` cumulative), `meriyah` `0.9772`, `immutable` `0.9784`, `graphlib` `0.9960`, `matter-js` `0.9949`; all 6 sentinels `0.9448–0.9821` cumulative.

### 9.2 `perf-counters` Nested-`Vm` Elimination Across 10 Dev Cases (`20261203T090311Z-t077-s51b-insns`)

| Dev Case | `2aa0bd35` `nested_vm_constructions` | Stage 5 `nested_vm_constructions` | Stage 5 `shared_stack_callback_entries` |
| --- | ---: | ---: | ---: |
| `development/lodash/transform` | 562,521 | **1** | 562,520 |
| `development/meriyah/parse` | 133,972 | **1** | 133,971 |
| `development/immutable/persistent` | 362,255 | **1** | 362,254 |
| `development/moment/dates` | 86,401 | **1** | 86,400 |
| `development/diff/compare` | 70,754 | **1** | 70,753 |
| `development/papaparse/csv` | 91,444 | **1** | 91,443 |
| `development/js-yaml/document` | 172 | **1** | 171 |
| `development/big.js/arith` | 1 | **1** | 0 |
| `development/matter-js/simulate` | 120,298 | **1** | 120,297 |
| `development/graphlib/paths` | 75,481 | **1** | 75,480 |
| **Total (10 dev cases)** | **1,503,299** | **10** (1 per script) | **1,503,289** |

### 9.3 3-Block iMac Preview (`20261203T091557Z-t077-s5-preview`, `6107cbed` vs `2aa0bd35`)

Candidate binary SHA `49c5ddaf9d529b7311b38d9cb44dd60806abbf31695c6d87ac07f6f5c79b24a0` vs base `2aa0bd35` (`78b13d1e...`) and QuickJS-NG (`f7830186`, `919f7235...`), `measurement_issues: []`, light background activity in 1 sample (below threshold):

| Lane | Cases | Candidate / `2aa0bd35` | Candidate / NG |
| --- | ---: | ---: | ---: |
| **Development** | 10 | **`0.9838`** | **`1.9660×`** |
| **External** | 45 | **`0.9737`** | **`1.2723×`** |
| **Broad + Sentinel** | 31 | **`0.9612`** | **`1.4543×`** |
| **Equal-case portfolio** | 86 | **`0.9703`** | — |

Development cases (`6107cbed` / `2aa0bd35` | `6107cbed` / NG): `lodash/transform` `0.9232` (`2.1152×`), `matter-js/simulate` `0.9377` (`1.7122×`), `big.js/arith` `0.9591` (`1.2779×`), `immutable/persistent` `0.9658` (`2.4230×`), `papaparse/csv` `0.9876` (`2.0871×`), `meriyah/parse` `0.9928` (`2.2850×`), `graphlib/paths` `0.9973` (`1.7311×`), `js-yaml/document` `1.0132` (`2.2463×`), `moment/dates` `1.0310` (`2.3761×`), `diff/compare` `1.0370` (`1.7461×`).

7 Stage 4 regressions in `t077-s5-preview` (`6107cbed` / `2aa0bd35`):
- `external/kraken-1.1/ai-astar`: **`0.9161`** (`1.6279× NG`, recovered)
- `external/kraken-1.1/json-parse-financial`: **`0.9489`** (`0.2451× NG`, recovered)
- `external/sunspider-1.0/bitops-bits-in-byte`: **`0.9543`** (`1.4787× NG`, recovered)
- `broad/property_dynamic_read`: **`0.9578`** (`1.0387× NG`, recovered)
- `external/kraken-1.1/imaging-gaussian-blur`: **`0.9625`** (`1.6267× NG`, recovered)
- `broad/top_level_function_call`: `1.0134` (`5.4689× NG`, reduced from `+3.5%`)
- `external/sunspider-1.0/string-validate-input`: `1.0722` (`1.5581× NG`; `1.0075` insns)

### 9.4 §8.2 Final Correctness Gates (All Verified at `6107cbed`)

1. `./scripts/check.sh`: format, clippy (default / `agents` / `perf-counters`), `agents` (21/21), `perf-counters` (12/12), workspace tests (2,374 `qjs-runtime` tests including new S5.2 IC/proto tests, 5 S5.1 `callback_reentry` tests, and 23 `runtime_drop` reclamation tests), benchmark-tool tests, context & file-size checks, Test262 subset (5,176/5,176). PASS.
2. `./scripts/compare-qjs.sh` (default) and `QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`. PASS.
3. **Complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, release)**: **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG (`both.pass: 42,602`, `quickjs-rust.pass.quickjs-ng.nonpass: 70`); identical to existing `docs/conformance/burndown.jsonl`. PASS.
4. `tasks/diagnostics/T077-s3a-depth-probe.py` debug & release vs `2aa0bd35`: **28/28 pass**, 0 `stack-abort`, **0 lost depth** (debug: `forEach` 858→863, `map` 835→840, `reduce` 866→873, `yield_star` 410→413; release: `forEach` 4052→4096 cap, `map` 3970→4031, `reduce` 3990→4031, `yield_star` 3691→3761; all other 20 cases 4096 cap). PASS.
5. `tools.binding_fuzz.run` (8,000 seeds = 2,000 × 4 profiles, 6 modes vs `2aa0bd35` & QuickJS-NG): `MATCH: 5258`, `PRE: 2742`, **0 REGR / 0 INCONS / 0 CHANGED**. PASS.
6. **Stage 4 reviewer repros & fuzzers (`6107cbed` vs `2aa0bd35`)**: 111 repro scripts (`callmatrix.js`, `cmpmatrix*.js`, `m1..m9`, `ev/*`, `sl/*`, `sl2/*`, `tl/*`, `many.js`, `tdzmany.js`), `fuzz.py` 10,000 seeds (`0..7500` + `10000..12500`), and `fuzz2.py` 3,000 seeds (`0..3000`): **0 diffs**. PASS.
7. **Dual debug stress** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`): **2,374/2,374 pass** without `QJS_FORCE_EVAL_EXPOSURE` and **2,374/2,374 pass** with `QJS_FORCE_EVAL_EXPOSURE=1`. PASS.
8. **0-warning release build** (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §5 x86_64 disassembly audit (`20261203T092806Z-t077-s5-final-disasm`). PASS.


---

## 10. Stage 5 Repair Round Receipts (`agent/t077-exec-core-s5/agy`, Runtime Head `e2a7aab4`)

### 10.1 Formal Trigger & 3-Revision Cost Breakdown (`20261203T123358Z-t077-s5r-diag`)

Independent review of `6107cbed` found 0 correctness bugs (~24,000 callback fuzz seeds, recursion fuzzing, ~150 IC invalidation cases, interrupt harness, Test262 head-vs-base). In the lead's formal 30-block run (`20261203T103401Z-t077-s5-formal-b30` vs `2aa0bd35`), all public lanes improved (dev `0.9813`, ext `0.9729`, broad+sentinel `0.9633`, portfolio `0.9704`), but **held-out acceptance failed (geomean > 1 on all layouts)**. Public regressions in that formal run: `moment/dates` `1.040`, `diff/compare` `1.022`, `string-fasta` `1.063`, `string-validate-input` `1.059`, `date-format-tofte` `1.050`, `date-format-xparb` `1.043`, `math_abs` `1.026`, `empty_loop` `1.032`.

3-pair no-timing iMac diagnostic (`20261203T123358Z-t077-s5r-diag`, instructions / cycles / wall):

| Case | `628cddec` (S5.2) / `2aa0bd35` | `6107cbed` (S5.1) / `628cddec` | `6107cbed` (S5.1) / `2aa0bd35` |
| --- | --- | --- | --- |
| `development/moment/dates` | `0.9921 / 0.9749 / 1.0073` | `1.0259 / 1.0705 / 1.0225` | `1.0177 / 1.0163 / 1.0403` |
| `development/diff/compare` | `0.9957 / 0.9943 / 0.9815` | `1.0144 / 1.0361 / 1.0359` | `1.0101 / 0.9995 / 1.0193` |
| `development/papaparse/csv` | `0.9990 / 0.9341 / 0.9898` | `1.0090 / 1.0612 / 1.0047` | `1.0080 / 0.9267 / 0.9737` |
| `external/sunspider-1.0/string-fasta` | `0.9904 / 1.1109 / 0.9976` | `1.0376 / 1.0641 / 1.0598` | `1.0277 / 1.1044 / 1.0505` |
| `external/sunspider-1.0/string-validate-input` | `1.0019 / 1.0724 / 1.0065` | `1.0041 / 1.0091 / 1.0392` | `1.0060 / 1.1235 / 1.0578` |
| `external/sunspider-1.0/date-format-tofte` | `0.9969 / 0.9564 / 0.9844` | `1.0396 / 1.0177 / 1.0434` | `1.0376 / 1.1791 / 1.0758` |
| `external/sunspider-1.0/date-format-xparb` | `0.9896 / 0.7803 / 0.9754` | `1.0621 / 0.8931 / 1.1059` | `1.0511 / 0.8302 / 1.0592` |
| `broad/math_abs` | `0.9901 / 1.2096 / 1.0120` | `1.0011 / 0.4730 / 1.0141` | `0.9912 / 1.1765 / 1.0252` |
| `broad/empty_loop` | `1.0077 / 1.1338 / 1.0059` | `1.0000 / 1.1138 / 1.0325` | `1.0076 / 0.9278 / 1.0408` |
| `development/lodash/transform` | `0.9943 / 0.9225 / 0.9717` | `0.9581 / 0.9278 / 0.9428` | `0.9527 / 0.9129 / 0.9211` |
| **10-case geomean** | `0.9958 / 1.0018 / 0.9931` | `1.0148 / 0.9439 / 1.0293` | `1.0106 / 1.0131 / 1.0254` |

Root cause (from `objdump` of `6107cbed`):
1. `Vm::park_context` (`1,168 B`, `subq $184`) moved `FrameStorage` (56 B), `FrameContext` (24 B), and 4 `PREFIX` `Value`s (64 B) on every VM↔Rust crossing, emitted **8 out-of-line `drop_in_place<Value>` calls** (4 on `[Value::Undefined; 4]` init, 4 on drop), and ran `flush_active_to_top()` + `load_active_from_top()` unnecessarily.
2. `try_unparked_fast_native_call` bloated to `4,608 B` (`subq $264`) by inlining the `is_non_reentrant_call` allow-list.
3. `broad/empty_loop` (`+0.77%` insns at S5.2 vs `main`, `1.0000` insns at S5.1 vs S5.2): 1 extra instruction/iter (`movsd 8(%rdx), %xmm1` hoisted before `eval_number_compare_code` instead of folded `ucomisd 8(%rdx), %xmm0`), plus a `+3.25%` code-alignment shift in S5.1 (within the 9.0% layout band).

### 10.2 Structural Fix Commits (Net -453 Lines; `is_non_reentrant_call` & `ParkedVmContext` Deleted)

- `b950e20f`: Moved `FrameStorage` permanently onto `RuntimeServices::active_storage` (non-`Option`, shrinking `Vm` by 56 B); replaced `ActivationBorrow::Indexed` / `ParkedVmContext` / `park_context` / `unparked_context` with zero-move `ActivationBorrow::Frame(top_idx)` and unified `Vm::context()` (0 `FrameStorage`/`FrameContext`/`PREFIX` moves, 0 `ActiveFrameCache` flush/reload on VM↔Rust crossings, 0 drop guard); added `drop_value_fast`; **deleted `is_non_reentrant_call` (283 lines), `try_unparked_fast_native_call`, and `ArrayRef::is_plain_dense_default_proto`**.
- `a08db9fc`: Eliminated out-of-line `Option::map_or` call, `[a0, a1]` double-copy, and repeated `Vec` reloads in `try_zero_copy_general_native_call`, and added a stack-backed `3..=8`-arg path (`invoke_direct_native_medium`) hitting `try_fast_global_native_call` with zero heap `Vec` allocation.
- `e2a7aab4`: Placed `active_storage` at offset 0 of `RuntimeServices`, reused a single `storage` borrow in `try_fast_return_to_caller`, and fast-pathed `<=2`-arg `construct_with_discard`.

### 10.3 Pre-Preview Gate, §5 Disassembly & `perf-counters` (`e2a7aab4`)

- **Pre-preview gate (`20261203T133440Z-t077-s5r-screen3` 7 pairs + `20261203T134448Z-t077-s5r-gate-confirm` 9 pairs)**:
  - `development/moment/dates` vs `2aa0bd35`: **`0.9926` insns / `0.9931` cycles** (9 pairs; `0.9925 / 0.9878` in 7-pair `screen3`). PASS (`<= 1.00` both).
  - `development/diff/compare` vs `2aa0bd35`: **`0.9952` insns / `0.9832` cycles** (9 pairs; wall `0.9778`). PASS (`<= 1.00` both).
  - 13-case geomean vs `2aa0bd35` (`screen3`, 7 pairs): **`0.9949` insns / `0.9382` cycles / `0.9876` wall**.
  - vs `628cddec` (S5.2): `moment/dates` `0.9742` cyc, `diff/compare` `0.9811` cyc, `papaparse/csv` `0.9875` cyc, `string-fasta` `0.8067` cyc (9p), `string-validate-input` `0.9549` cyc (9p), `date-format-tofte` `1.0044` cyc, `date-format-xparb` `0.9955` insns / `0.9876` wall (noisy cycles `[0.76, 1.77]`, `0.9448` cyc vs `main`), `math_abs` `0.9493` cyc (9p), `empty_loop` `0.9253` cyc (`1.0000` insns), `lodash/transform` `0.8659` cyc, `js-yaml/document` `0.9938` cyc, `plain_function_call` `0.9789` cyc, `method_call` noisy cycles `[0.33, 2.11]` (`0.8482` cyc vs `main`). PASS.
- **§5 x86_64 disassembly (`20261203T133440Z-t077-s5r-screen3/out/sym-info.json`)**: `dispatch::<false>` **`21,088 B`** (`subq $456`), `try_fast_call_local` **`5,008 B`** (`subq $296`), `call_with_discard` `1,792 B`, `call_resolved_with_discard` `3,088 B`, `try_zero_copy_general_native_call` **`2,112 B`** (smaller than `2aa0bd35`'s `2,368 B`), forbidden symbols **`[]`**. PASS.
- **`perf-counters` across 10 dev cases**: `nested_vm_constructions` = **`10`** (1 per script), `shared_stack_callback_entries` = **`1,503,289`**. PASS.

### 10.4 3-Block iMac Preview (`20261203T134831Z-t077-s5-repair-preview`, `e2a7aab4` vs `2aa0bd35`)

Candidate binary SHA `d3ad78a61c85b814c724d8967f9639d39923a3ce6102a02223e7f51e02790fc9` vs base `2aa0bd35` (`78b13d1e...`) and QuickJS-NG (`f7830186`, `919f7235...`), `measurement_issues: []`, light background activity in 1 sample (below threshold):

| Lane | Cases | Pre-repair formal (`6107cbed`) | **Repair preview (`e2a7aab4`)** | `e2a7aab4` / NG |
| --- | ---: | ---: | ---: | ---: |
| **Development** | 10 | `0.9813` | **`0.9672`** | **`1.9347×`** |
| **External** | 45 | `0.9729` | **`0.9585`** | **`1.2524×`** |
| **Broad + Sentinel** | 31 | `0.9633` | **`0.9690`** (broad `0.9707`, sentinel `0.9622`) | **`1.4683×`** |
| **Equal-case portfolio** | 86 | `0.9704` | **`0.9633`** | — |

Development cases (`e2a7aab4` / `2aa0bd35` | `e2a7aab4` / NG): `lodash/transform` **`0.9091`** (`2.1255×`), `big.js/arith` **`0.9406`** (`1.2514×`), `matter-js/simulate` **`0.9480`** (`1.7055×`), `immutable/persistent` **`0.9700`** (`2.3949×`), `papaparse/csv` **`0.9771`** (`2.0850×`), `graphlib/paths` **`0.9780`** (`1.7049×`), `meriyah/parse` **`0.9789`** (`2.2631×`), `diff/compare` **`0.9798`** (`1.6454×`), `moment/dates` **`0.9937`** (`2.2589×`), `js-yaml/document` `1.0008` (`2.2618×`).

All 8 public formal regressions recovered/reduced: `moment/dates` `1.040 -> 0.9937`, `diff/compare` `1.022 -> 0.9798`, `string-fasta` `1.063 -> 0.9504`, `date-format-xparb` `1.043 -> 0.9591`, `string-validate-input` `1.059 -> 1.0155`, `date-format-tofte` `1.050 -> 1.0234`, `math_abs` `1.026 -> 1.0062`, `empty_loop` `1.032 -> 1.0020`. Worst case across all 86 public benchmarks is `1.0234`.

### 10.5 §8.2 Final Correctness Gates & Stage 5 Reviewer Fuzzers (All Verified at `e2a7aab4`)

1. `./scripts/check.sh`: format, clippy (default / `agents` / `perf-counters`), `agents` (21/21), `perf-counters` (12/12), workspace tests (2,374 `qjs-runtime` tests + 23 `runtime_drop` reclamation tests), benchmark-tool tests, context & file-size checks, Test262 subset (5,176/5,176). PASS.
2. `./scripts/compare-qjs.sh` (default) and `QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`. PASS.
3. **0-warning release build** (`RUSTFLAGS="-D warnings" cargo build --release --workspace`). PASS.
4. **Complete configured Test262 `--all --exact` (`QJS_CLI_PROFILE=release QJS_AGENTS=1`)**: **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG (`both_pass: 42,602`, `rust_pass_quickjs_ng_nonpass: 70`). PASS.
5. `tasks/diagnostics/T077-s3a-depth-probe.py` debug & release vs `2aa0bd35`: **28/28 pass**, 0 `stack-abort`, **0 lost depth** (debug: `forEach` 858→893, `map` 835→868, `reduce` 866→903, `yield_star` 410→415; release: `forEach`/`map`/`reduce` all 4096 cap, `yield_star` 3691→3950; all other 20 cases 4096 cap). PASS.
6. `tools.binding_fuzz.run` (8,000 seeds = 2,000 × 4 profiles, 6 modes vs `2aa0bd35` & QuickJS-NG): `MATCH: 5258`, `PRE: 2742`, **0 REGR / 0 INCONS / 0 CHANGED**. PASS.
7. **Dual debug stress** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`): **2,374/2,374 pass** without `QJS_FORCE_EVAL_EXPOSURE` and **2,374/2,374 pass** with `QJS_FORCE_EVAL_EXPOSURE=1`. PASS.
8. **Stage 4 reviewer repros & fuzzers (`e2a7aab4` vs `2aa0bd35`)**: 111 repro scripts (`0` diffs), `fuzz.py` 7,500 seeds (`0` diffs), `fuzz2.py` 3,000 seeds (`0` diffs). PASS.
9. **Stage 5 reviewer fuzzers (`e2a7aab4` vs `2aa0bd35`)**: `recfuzz.py` 300 release + 100 debug seeds (`bad 0`); `fuzzcb.py` **5,000 release seeds** (`H!=B: 0, crash: 0`) and **5,000 debug seeds** (4,998/5,000 passed in-timeout with 0 diffs/crashes; the 2 debug timeouts — seeds 333 & 2999 — also take 45s / >15s in `2aa0bd35` debug and match `2aa0bd35` release with `0` diffs). PASS.
