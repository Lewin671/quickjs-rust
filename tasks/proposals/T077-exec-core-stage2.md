# T077 Execution-Core Stage 2: `Vm::dispatch` Slimming, `ALL_LOCALS_FAST`, Single-Flag Backedge Polling, and Inline Dense-Array / Primitive Fast Paths

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only), the Phase 2 architect decisions, and [Stage 2 regression attribution](../diagnostics/T077-stage2-attribution/README.md). No Stage 2 runtime code exists at this commit.

---

## 1. Frozen Source Base, Lead Amendments, and Stage Boundary

- **Frozen source base (Stage 1 accepted on `main`)**: `64b59cad3269dd2b6c21e8efb55559aac423908f` (`64b59cad`, merged into `agent/t077-exec-core-s2/agy`; runtime code `0f2c0502e67945d470f48a356691045cafbce715`; [Stage 1 acceptance](../diagnostics/T077-exec-core-stage1-acceptance.md)).
- **Baseline references (30-block iMac formal)**:
  - Preceding accepted milestone (Stage 1 on `main`, `64b59cad`): `20261202T014046Z-t077-s1-formal-b30` (`0f2c0502` vs Stage 0 `f65bacf6`: development **0.9310×** / 2.3510× NG, external **0.9851×** / 1.6274× NG, broad+sentinel **0.9449×** / 1.8414× NG), held-out `20261202T014047Z-t077-s1-heldout` (**0.9907×** wall), precision continuation `20261202T022628Z-t077-s1-formal-continuation` (`closure_allocation_call` **1.0415×** precise; `object_allocation` imprecise at cap).
  - Post-T083 formal baseline: `20261201T175042Z-t077-post-t083-baseline-b30` (`427b8714`: dev 2.649× NG, ext 1.698× NG).
  - Fixed rebuild baseline: `20261030T045926Z-core-rebuild-baseline` (`6663738f`: dev 2.632× NG, ext 0.911× NG, selection 0.971× NG, sentinel 1.046× NG).
- **Lead go-ahead amendments (recorded before runtime edits)**:
  1. Merge `main` (`64b59cad`) into `agent/t077-exec-core-s2/agy` before S2.1.
  2. §5 code-size (`<= 20 KiB` / `<= 42 KiB`), stack-frame (`<= 192 B`), and spill-free fetch numbers are **targets checked in release assembly after each sub-step**, not the acceptance rule; acceptance remains the T077 aggregate rule (all four aggregates `< 1.0` vs Stage 1). Report any missed target with its reason rather than contorting code, adding `unsafe`, or adding benchmark-shaped arms.
  3. Sub-steps S2.1–S2.5 each land as compiling, `check-touched`-green commits with per-sub-step iMac hardware instruction counts (no-timing job) on the regression set; run one 3-block preview vs `main` (`64b59cad`) at the end (`--name t077-s2-preview`).
  4. **Attempt budget**: one implementation pass plus at most one repair round if the preview does not put development, external, and broad all below `1.0` vs Stage 1.
  5. **Equality fast paths**: loose `==`/`!=` vs `null`/`undefined` keeps `IsHTMLDDA` excluded and never calls user code; strict equality matches the slow path on `NaN`, `+0/-0`, `BigInt`, and string contents, with unit tests at the lowest useful layer.
  6. **Interrupt poll**: single `Cell<u8>` state, one byte test when idle, poll on every backedge and call entry when armed; document bound on `Runtime::set_interrupt_handler` and `RuntimeOptions`; add unit tests verifying an installed hook fires in a tight loop and in deep recursion.
  7. **Dual debug stress runs**: run both with `QJS_FORCE_EVAL_EXPOSURE=1` and *without* it (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`) so `CLEAN_SIMPLE` frames are directly stress-tested.
- **Stage 2 scope boundary (strict)**:
  - **In scope**:
    1. Slim `Vm::dispatch::<false>` to **`<= 20 KiB`** (combined `<false>` + `<true>` **`<= 42 KiB`**) and stack frame to **`<= 192 B`** by deleting the escaped 80-byte `SegmentFrame` struct, keeping `regs`, `code`, `pc`, and local-fast flags in registers, and applying a general operation-frequency / re-entrancy outlining rule.
    2. Add `ALL_LOCALS_FAST` (`fast_local_flags: u8`) + `u64` low-64 fast mask test to eliminate 28-instruction `u128` bitmask shifts on hot local, binary, compare, and property ops.
    3. Eliminate inline `Rc::drop_slow` ladders and duplicate value drops via `#[cold] #[inline(never)] drop_value_cold`, unified `store_slot`/`clear_slot`, and `clone_value_fast`.
    4. Deduplicate the 3× `fast_number_binary_numbers` expansion (grouping all 6 bitwise/shift ops behind one `to_int32_number` pair) and the 4× `fast_get_named_from_value` IC expansion (bringing `GetMethodNamed` & `GetThisMethodNamed` back inline with zero code blowup).
    5. Unify interrupt polling into a single `Cell<u8>` flag and one shared backedge tail in `Vm::dispatch` satisfying the architect's bounded-latency contract, documented on `Runtime::set_interrupt_handler` and `RuntimeOptions`.
    6. Inline dense-array (`GetProp`/`SetProp`/`GetPropIndex`/`SetPropIndex` when `ArrayData::cold` is `None`) and primitive compare/unary fast paths (including `(non-IsHTMLDDA, Null|Undefined)` and identity `Eq`/`Ne` in `eval_binary_without_env`), plus slimming segment-miss re-entry for root/global frames and sparse-array first writes.
  - **Explicitly out of scope (deferred to later stages)**:
    - **Stage 3**: Named-property IC internal flattening (`ObjectRef::load_shared_slot`, megamorphic shape×atom cache on `AtomDomain`, direct Latin-1 atom lookup).
    - **Stage 4**: General operand-source resolution in `reg_lower.rs` and compile-time `BindingBoundary` elision.
    - **Stage 5**: Shared-stack native->JS callbacks (`NativeBoundary` reusing `FrameStorage` to eliminate `nested_vm_constructions` in `string-unpack-code` / `papaparse` / `matter-js`) and conditional `Value::Int32`.
    - `unsafe_code = "deny"` remains intact; unchecked register indexing remains forbidden.

---

## 2. Files in Scope

| Path | Stage 2 Responsibility |
| --- | --- |
| `crates/qjs-runtime/src/bytecode/vm.rs` | Delete `SegmentFrame` construction; keep `regs: &mut [Value]`, `code: &[RegInst]`, `pc: usize`, `fast_local_flags: u8`, and `interrupt_state` cell pointer in local variables inside `'dispatch`; unify all 7–8 jump backedges onto one shared backedge poll; share one inline arithmetic/bitwise block and one inline named-read block; apply the Tier A/B/C outlining rule; slim `'frame` re-entry (avoid `resolve_frame_bytecode_and_realm_slow` on hot root/global re-entries). |
| `crates/qjs-runtime/src/bytecode/vm/inline_data.rs` | Delete `SegmentFrame<'r>` struct; convert remaining callback-free Tier B helpers (global binding ops, captured-cell slow paths, non-number binary/compare, `try_inline_general_op`) into narrow-argument `#[inline(never)]` free/associated functions taking `&mut [Value]` and explicit scalars/refs instead of `&mut SegmentFrame`. |
| `crates/qjs-runtime/src/bytecode/vm/inline_props.rs` | Replace 4× duplicated `fast_get_named_from_value` + outlined `try_fast_get_method_named`/`try_fast_get_this_method_named` with one shared inline mono-own/length fast path + cold poly/proto/non-object helper; replace `#[inline(never)] try_fast_get_prop`/`try_fast_set_prop` with thin inline dense-array fast path + narrow-argument `#[inline(never)]` slow path for string keys, typed arrays, and sparse/hole arrays; outline `SetPropNamed` cleanly without `SegmentFrame`. |
| `crates/qjs-runtime/src/bytecode/vm/frame_access.rs` | Add `fast_local_flags: u8` (`ALL_LOCALS_FAST_READ`, `ALL_LOCALS_FAST_ASSIGN`) + `fast_read_lo: u64` / `fast_assign_lo: u64` helpers on `ActiveFrameCache`, maintained in `recompute_fast_local_masks`, `load_active_from_frame`, `set_local_initialized`, and `try_fast_clear_local`. |
| `crates/qjs-runtime/src/bytecode/vm_binding_debug.rs` | Assert `fast_local_flags` invariants (`ALL_LOCALS_FAST_READ`, `ALL_LOCALS_FAST_ASSIGN`) against `expected_read` / `expected_assign` whenever `QJS_VERIFY_BINDINGS=1` is active. |
| `crates/qjs-runtime/src/bytecode/frame_bank.rs` | Add `#[cold] #[inline(never)] drop_value_cold(Value)` and `clear_slot(&mut Value)` / `clear_primitive_slot(&mut Value)`; rewrite `store_slot` as unconditional `mem::replace` + single primitive tag check + `drop_value_cold`. |
| `crates/qjs-runtime/src/bytecode/vm_bindings.rs` | Split `clone_local_value` into inline primitive copy + `#[cold] #[inline(never)] clone_heap_value_cold(&Value) -> Value`; hoist `current_bytecode()` in `load_local_slow` to remove redundant `parameter_binding_crosses_body` lookups on root/global frames. |
| `crates/qjs-runtime/src/bytecode/vm_props.rs` | Refactor `fast_number_binary_numbers` so `Add`/`Sub`/`Mul`/`Div` stay minimal inline, all 6 bitwise/shift ops share ONE `(to_int32_number(l), to_int32_number(r))` pair, and `Rem`/`Pow` route to a `#[cold] #[inline(never)]` helper; keep `fast_primitive_unary` compact. |
| `crates/qjs-runtime/src/operations.rs` | Extend `eval_binary_without_env` for callback-free `Eq`/`Ne` cases: `(non-IsHTMLDDA, Null | Undefined)` -> `false`/`true`, and same-family reference identity `(Object, Object)` / `(Array, Array)` / `(Function, Function)` / `(Map, Map)` / `(Set, Set)` -> `ptr_eq`. |
| `crates/qjs-runtime/src/value/array.rs` | Add thin `#[inline(always)]` `direct_dense_index_fast(&self, index: usize) -> Option<Value>` and `try_overwrite_dense_index_fast` guarded by a single `self.0.cold.get().is_none() && index < self.0.state.length()` check using `clone_local_value` / `store_slot`; add non-hazard dense-extend fast path for unmaterialized `new Array(n)` writes below `length` inside `try_fast_set_prop_slow`. |
| `crates/qjs-runtime/src/stack_policy.rs` & `crates/qjs-runtime/src/host.rs` | Replace dual `has_interrupt: Cell<bool>` + `interrupted: Cell<bool>` with single `interrupt_state: Cell<u8>` (`0` idle, `1` armed, `2` interrupted); expose `interrupt_state_cell(&self) -> &Cell<u8>`; document exact backedge/call poll latency bound on `Runtime::set_interrupt_handler` and `RuntimeOptions`. |
| `crates/qjs-runtime/src/bytecode/*tests*.rs` & `crates/qjs-runtime/src/tests/` | Add focused unit tests for `ALL_LOCALS_FAST` promotion/TDZ/const invalidation, interrupt-handler bounded latency on every backedge/call, `IsHTMLDDA` loose `==`/`!=` with `null`/`undefined`, dense vs holey/frozen/accessor array reads/writes, and `drop_value_cold` deep-drop safety. |

---

## 3. Exact Deletions (Zero Dual Paths at Stage Exit)

Every replaced structure or duplicate expansion is deleted within Stage 2; no parallel fast/legacy dispatch loop or duplicate wrapper may remain:

1. **`SegmentFrame<'r>` 80-byte struct and all `&mut SegmentFrame` methods** (`vm/inline_data.rs`, `vm/inline_props.rs`, `vm.rs`): deleted.
2. **3× duplicated 19-arm `#[inline(always)] fast_number_binary_numbers` expansion** (`vm_props.rs`, `vm/inline_data.rs`): deleted. Replaced by one shared inline arithmetic/single-conversion-bitwise block in `Vm::dispatch` + one cold `Rem`/`Pow` helper.
3. **4× duplicated `fast_get_named_from_value` expansion and separate `#[inline(never)] try_fast_get_method_named` / `try_fast_get_this_method_named` wrappers** (`vm/inline_props.rs`): deleted. Replaced by one unified inline named-read site shared by all four named-get opcodes.
4. **8 duplicated `stack_policy.poll_interrupt()` + `RuntimeError` backedge tails** (`vm.rs`) and **dual `has_interrupt` / `interrupted` `Cell<bool>` fields** (`stack_policy.rs`): deleted. Replaced by one `interrupt_state: Cell<u8>` and one unified backedge check.
5. **Inline `*dst = value` destructor branch in `store_slot` and raw `regs[r] = Value::Undefined` clears inside `Vm::dispatch`** (`frame_bank.rs`, `vm/inline_data.rs`, `vm/inline_props.rs`): deleted. Replaced by `store_slot` / `clear_slot` calling `#[cold] #[inline(never)] drop_value_cold`.
6. **Out-of-line-only `try_fast_get_prop` / `try_fast_set_prop` entry path for dense arrays** (`vm/inline_props.rs`): deleted as the first hop; dense `ArrayRef` reads/writes execute inline, delegating only non-dense/string/typed-array/sparse cases to a narrow-argument cold helper.

---

## 4. Target Shape of `Vm::dispatch`

### 4.1 General Outlining Rule and Hot-Arm Budget

Every bytecode opcode is placed into one of three tiers strictly by **(1) operation frequency class** and **(2) whether it can invoke user JS code or mutate the frame stack** — never by benchmark shape or source pattern:

| Tier | Admission Rule | Hot-Arm Budget | Opcodes |
| --- | --- | --- | --- |
| **Tier A — Inline in `'dispatch`** | High-frequency, callback-free, stack-preserving ops whose fast path needs no `RuntimeError` construction, no `Rc::drop_slow`, and no cold state. | <= ~15–25 x86_64 insns on fast path; shared kernels for binary arithmetic, named reads, and backedge jumps so code is never duplicated across opcode variants. | Fetch/decode; `BindingBoundary` (no-op when `!SLOW`); `LoadConst`, `Dup`, `ClearReg`, `ClearLocal`, `LoadLocal`, `StoreLocal`, `AssignLocal`, `StoreConstLocal`, `LoadThis`; `Unary`, `ToNumeric`, `Update`, `UpdateLocal`, `Binary`, `BinaryLocals`, `BinaryLocalConst` (shared numeric core); `CompareJumpFalse`, `CompareLocalsJumpFalse`, `CompareLocalConstJumpFalse`, `Jump`, `JumpIfFalse`, `JumpIfTrue`, `JumpIfNotNullish` (shared backedge tail); `GetPropNamed`, `GetThisPropNamed`, `GetMethodNamed`, `GetThisMethodNamed` (shared single mono-hit/length site); `GetProp`, `GetPropIndex`, `SetProp`, `SetPropIndex` (inline dense `ArrayRef` fast path only); `Call`/`CallResolved`/`CallResolvedGuardedMathUnary` native tag check; `RequireObjectCoercible`, `RequireCallable`, `ToPropertyKeyForAccess`. |
| **Tier B — Out-of-line in-segment (`#[inline(never)]`, narrow args)** | Medium-frequency callback-free ops or slow sub-cases of Tier A ops. Must take ONLY narrow slices/scalars (`regs: &mut [Value]`, `active: &mut ActiveFrameCache`, `realm: &Realm`, `inst: RegInst`, ...) — NEVER `&mut SegmentFrame` — so `regs` and `code` stay in registers across `'dispatch`. | 1 `callq` + branch on bool in `'dispatch` (~4–6 insns). | Global binding cache ops (`LoadGlobal`, `StoreGlobalStrict`, `StoreGlobalSloppy`, `StoreLocalOrGlobalSloppy`, `UpdateGlobal`, `BinaryGlobal`, `CompareGlobalConstJumpFalse`); `SetPropNamed`; non-dense / string-key / typed-array / sparse `GetProp`/`SetProp`; poly/proto/non-object named-read miss (`fast_get_named_slow`); captured-cell local slow paths; non-number binary/compare slow paths; `Rem`/`Pow`; `try_inline_general_op` (`Typeof`, dense `NewArray`, `NewConstArray`, `NewObjectLiteral`, `NewObjectDataLiteral`, `ForInKeyIsEnumerable`); `try_fast_native_slice_call_in_regs`. |
| **Tier C — Out-of-segment (`'frame` / `handle_segment_miss`)** | Frame-stack-mutating ops (`Call`, `CallLocal`, `CallGlobal`, `CallResolved`, `New`, `Return`) and any op that can invoke user JS code (getters/setters/Proxy/`valueOf`/`toString`/`eval`/generators/exceptions/scopes/GC). | Single `break 'segment inst;` (~2 insns). | Calls, constructs, returns, generic property/operator/binding fallbacks, `CreateClosure` (unless pure allocation proves cheaper in-segment), `try`/`with`/`using`/`yield`/`await`. |

### 4.2 Register-Residency Contract (Deleting `SegmentFrame`)

In Stage 1 (`0f2c0502`), passing `&mut seg` to 15+ out-of-line helpers forced LLVM to materialize all 80 bytes of `SegmentFrame` at `-400(%rbp)..-328(%rbp)` and spill `regs.len` (144 refs), `regs.ptr` (114 refs), `code.ptr` (`-472(%rbp)`), `inst` (`-80..-72(%rbp)`), and `next_pc` (`-64(%rbp)`).

Stage 2 deletes `SegmentFrame` completely. Inside `'segment`, `'dispatch` holds only 6 scalar/slice locals:
- `regs: &mut [Value]` (`ptr` + `len` — never taken by `&mut` into a struct),
- `code: &[RegInst]` (`ptr` + `len` — immutable borrow, never aliased by any Tier B call),
- `pc: usize`,
- `fast_local_flags: u8` (reloaded from `self.active.fast_local_flags` only after a Tier B call that can mutate `active` or after `StoreLocal`/`ClearLocal` changes init masks).

Every Tier B helper receives narrow arguments directly in SysV x86_64 registers (`rdi`, `rsi`, `rdx`, `rcx`, `r8`, `r9`) so `code.ptr`, `code.len`, `regs.ptr`, `regs.len`, and `pc` remain in callee-saved registers (`%rbx`, `%r12`–`%r15`) across the entire hot loop with zero per-instruction spills.

### 4.3 `ALL_LOCALS_FAST` and `u64` Low-Mask Fast Path

Stage 1's `1_u128 << slot` emits 14 x86_64 instructions per operand (28 instructions for `CompareLocalsJumpFalse` and `BinaryLocals`).

Stage 2 adds two bits to `ActiveFrameCache::fast_local_flags: u8`:
- **`ALL_LOCALS_FAST_READ` (`1 << 0`)**: set iff `!direct_eval_with_stack`, `num_locals <= 128`, and `(fast_read_locals & all_locals_mask) == all_locals_mask` (every declared local `0..num_locals` is authoritative and initialized; no TDZ, no captured cells, no global-root fallback).
- **`ALL_LOCALS_FAST_ASSIGN` (`1 << 1`)**: set iff `ALL_LOCALS_FAST_READ` holds AND `(fast_assign_locals & all_locals_mask) == all_locals_mask` (every declared local is also mutable — no `const` locals).

Hot local-mask test in Tier A:
1. If `(fast_local_flags & ALL_LOCALS_FAST_READ) != 0` (1-byte register test!): **skip all bitmask shifts** — `regs[slot]` is guaranteed authoritative and initialized (`regs[slot]` bounds check still holds under `unsafe_code = "deny"`).
2. Otherwise (frames with a captured cell, TDZ local, or `const` local on assign): test `slot < 64 && ((fast_read_locals as u64) >> slot) & 1 != 0` — compiles to a single `btq` on x86_64 instead of 14-instruction `u128` shifts; slots `64..128` fall back to the `u128` check in Tier B.
3. `fast_local_flags` is recomputed whenever `local_init_mask`, `authoritative_slots`, or `direct_eval_with_stack` changes (`recompute_fast_local_masks`, `load_active_from_frame`, `set_local_initialized`, `try_fast_clear_local`, promotion to cell). `vm_binding_debug.rs` asserts exact equality under `QJS_VERIFY_BINDINGS=1`.

### 4.4 Cold Drop and Clone Hygiene

- `frame_bank::drop_value_cold(value: Value)` (`#[cold] #[inline(never)]`) owns all non-primitive `Value` drops (`String`, `BigInt`, `Function`, `Array`, `Object`, `Proxy`, `Map`, `Set`).
- `frame_bank::store_slot(dst: &mut Value, value: Value)` (`#[inline(always)]`):
  ```rust
  let old = std::mem::replace(dst, value);
  if matches!(old, Value::Number(_) | Value::Boolean(_) | Value::Null | Value::Undefined) {
      std::mem::forget(old);
  } else {
      drop_value_cold(old);
  }
  ```
  Writes `dst` once, checks `old`'s 1-byte discriminant once, and calls `drop_value_cold` only on heap tags — eliminating all 32 inline `Rc::drop_slow` branches and keeping `value` off the stack.
- `clear_primitive_slot(dst: &mut Value)` is used when a Tier A arm has already matched `Value::Number(_)` on a consumed temporary (e.g., `Binary`, `CompareJumpFalse`), avoiding even the cold drop branch.
- `vm_bindings::clone_local_value` copies primitives inline and calls `#[cold] #[inline(never)] clone_heap_value_cold(&Value) -> Value` for heap values.

### 4.5 Interrupt-Poll Design (Architect Q3 Bounded-Latency Contract)

To satisfy both zero hot-loop bloat and strict bounded interrupt latency:

1. **Single-byte state (`StackPolicy`)**: Replace `has_interrupt: Cell<bool>` and `interrupted: Cell<bool>` with a single `interrupt_state: Cell<u8>`:
   - `0` = no handler installed and not interrupted,
   - `1` = interrupt handler installed,
   - `2` = already interrupted (`InternalError: interrupted` latched until outermost `enter_host()` resets it).
2. **Unified single backedge path in `Vm::dispatch`**: All backward-branching opcodes (`Jump`, `JumpIfFalse`, `JumpIfTrue`, `JumpIfNotNullish`, `CompareJumpFalse`, `CompareLocalsJumpFalse`, `CompareLocalConstJumpFalse`, `CompareGlobalConstJumpFalse`) funnel taken branches through one shared helper block:
   ```rust
   if target < pc {
       crate::diagnostics::count!(loop_backedges);
       if interrupt_state.get() != 0 {
           pc = target; // or preserve pc for error reporting
           break 'segment INTERRUPT_SENTINEL; // handled once outside 'segment
       }
   }
   pc = target;
   continue 'dispatch;
   ```
   - **No hook installed (`interrupt_state == 0`)**: **1 single byte compare** (`cmpb $0, (%rXX); jne cold_interrupt`) on the unified backedge path — zero `poll_interrupt_slow` calls inside `'dispatch`, zero `RuntimeError` stack frames inside `'dispatch`.
   - **Hook installed (`interrupt_state != 0`)**: **every backward branch** exits to `stack_policy.poll_interrupt_slow()` (at most **1 loop iteration** — bounded strictly by the static straight-line instruction count of the loop body before its backedge, with zero multi-iteration deferral), and **every JS/native call entry** (`try_push_js_frame` / `check_call_entry`) polls immediately on entry.
3. **API documentation**: Document this exact bound ("polled on every loop backedge — at most one loop iteration — and on every function call entry, so an installed handler fires within one straight-line basic-block/loop-body pass") on both `Runtime::set_interrupt_handler` (`crates/qjs-runtime/src/host.rs`) and `RuntimeOptions` (`crates/qjs-runtime/src/stack_policy.rs`).

### 4.6 Inline Dense-Array, Deduplicated Named-Read, and Primitive Compare/Unary Fast Paths

1. **Inline dense-array fast path (`GetProp`, `GetPropIndex`, `SetProp`, `SetPropIndex`)**:
   - On `ArrayRef` (`value/array.rs`), `ArrayData::cold: OnceCell<Box<ArrayColdData>>` is `None` whenever the array has neither holes nor materialized named properties. A single pointer check (`self.0.cold.get().is_none()`) plus `index < self.0.state.length()` (and `!self.0.state.frozen()` for writes) validates a dense read/overwrite in ~15 instructions without calling `has_hole` or `has_property_at_index`, using `clone_local_value` / `store_slot`.
   - `GetProp` and `SetProp` handle `Value::Array` + `Value::Number` integer index on this dense fast path inline in Tier A; string keys, typed arrays, and arrays with `cold.is_some()` or unmaterialized sparse length (`new Array(n)` first writes as in `access-nsieve`) route to a Tier B helper (`try_fast_get_prop_slow` / `try_fast_set_prop_slow`) where non-hazard dense extension can run in-segment without triggering a full `'frame` re-entry when `array_uses_realm_prototype` and the realm `Array.prototype` has no index hazard.
2. **Deduplicated single inline named-read site (`GetPropNamed`, `GetThisPropNamed`, `GetMethodNamed`, `GetThisMethodNamed`)**:
   - All four opcodes resolve their receiver `&Value` and destination mode, then share **ONE** inline site in `Vm::dispatch` for: (a) `site.is_length` on `Array`/`String`, and (b) mono own-shared `ObjectRef` slot hit. Poly/prototype/non-object/string-prototype reads route to one `#[inline(never)] fast_get_named_slow`.
   - This eliminates 3 of the 4 duplicated `NamedPropertyCache` expansions (cutting ~6 KiB) while bringing `GetMethodNamed` and `GetThisMethodNamed` back inline with zero stack-frame growth.
3. **Inline primitive compare & unary fast paths + `eval_binary_without_env` completion**:
   - `CompareJumpFalse`, `CompareLocalsJumpFalse`, `CompareLocalConstJumpFalse` share one inline compare tail: `(Number, Number)` stays inline; on non-number, handle tag-mismatch `StrictEq`/`StrictNe`, `(Null|Undefined, Null|Undefined)` `Eq`/`Ne`/`StrictEq`/`StrictNe`, and `(Boolean, Boolean)` inline in ~8 instructions before calling `eval_non_number_compare_values`.
   - Extend `operations::eval_binary_without_env` (`operations.rs`) so `Eq`/`Ne` handles `(non-IsHTMLDDA, Null | Undefined)` -> `false`/`true` (note: `html_dda::is_html_dda` is strictly `Value::Function(f)` with `NativeFunction::IsHtmlDda`, so `Object`, `Array`, `Number`, `String`, `Boolean`, `Map`, `Set`, `BigInt`, `Proxy` are never `IsHTMLDDA` and never invoke user code) and same-variant identity `(Object, Object)` / `(Array, Array)` / `(Function, Function)` / `(Map, Map)` / `(Set, Set)` -> `ptr_eq`. This eliminates the `ai-astar` `Object == null` segment-miss cliff.
   - Keep `Unary` (`Not`, `Void`, `Minus`, `Plus`, `BitwiseNot`) inline in one compact arm.
4. **Shared numeric binary core (`Binary`, `BinaryLocals`, `BinaryLocalConst`)**:
   - All three decode `(left: f64, right: f64, op, dst, assign_dst)` and jump to **ONE** shared numeric evaluation block where `Add`/`Sub`/`Mul`/`Div` execute directly, all 6 bitwise/shift ops (`BitwiseAnd | BitwiseOr | BitwiseXor | Shl | Shr | UShr`) share **ONE** `(to_int32_number(left), to_int32_number(right))` conversion (since `ToUint32(x) == ToInt32(x) as u32` for every IEEE-754 `f64`), and `Rem`/`Pow` call a single cold helper.

---

## 5. Mandatory x86_64 Release Disassembly Targets and Verification

Produced on the iMac against the exact canonical release binary (`nm` + `objdump -d`, no `--timing` required) before formal timing:

| Check | Stage 1 Baseline (`0f2c0502`) | Stage 2 Target | How Verified |
| --- | ---: | ---: | --- |
| `Vm::dispatch` instantiation count | 2 (`<false>`, `<true>`) | **2** (`<false>`, `<true>`) | `nm` symbol count |
| `Vm::dispatch::<false>` text size | 35,552 B (34.7 KiB) | **`<= 20,480 B` (20 KiB)** (fits inside 32 KiB L1i) | `objdump -d` address span |
| Combined `Vm::dispatch::<false>` + `<true>` text | 72,816 B (71.1 KiB) | **`<= 43,008 B` (42 KiB)** | `objdump -d` sum |
| `Vm::dispatch::<false>` stack frame (`subq $N, %rsp`) | 1,000 B | **`<= 192 B`** | Prologue `subq` check |
| Fetch-loop spills (`code.ptr` reload, `next_pc` spill, `inst` spill) | 4 `(%rbp)` ops / fetch | **0** `next_pc` spills, **0** `code.ptr` reloads | `objdump -d` fetch loop |
| `SegmentFrame` symbols in binary | 20+ | **0** (deleted) | `nm` grep `SegmentFrame` |
| Inline `Rc::drop_slow` calls in `Vm::dispatch::<false>` | 32 (4×8 ladders) | **0** (all routed to `drop_value_cold`) | `objdump -d` grep `drop_slow` |
| `poll_interrupt_slow` calls in `Vm::dispatch::<false>` | 8 | **`<= 1`** (single cold exit outside `'segment`) | `objdump -d` grep `poll_interrupt_slow` |
| `to_int32_number_slow` + `to_uint32_number_slow` in `Vm::dispatch::<false>` | 37 | **`<= 4`** (1 shared bitwise pair + `Unary::BitwiseNot`) | `objdump -d` grep `to_.*int32_number_slow` |
| `ALL_LOCALS_FAST` on `LoadLocal`/`BinaryLocals`/`CompareLocalsJumpFalse` | 28-insn `u128` shifts | 1-byte `fast_local_flags` check on fast path | `objdump -d` arm inspection |

---

## 6. Stage 1 Formal Regression Recovery Map

Expected recovery for all 22 regressions in `20261202T014046Z-t077-s1-formal-b30` (attributed in `20261202T022831Z-t077-s2-regression-attr`), grounded in measured instruction and IPC deltas:

| Case (Formal 30b vs Stage 0) | Attr Insns / IPC | Primary Cause | Stage 2 Recovery Mechanism | Expected Recovery vs Stage 1 |
| --- | :---: | --- | --- | --- |
| `broad/local_read` (**1.155×**) | 1.018× / **0.887×** | (b)+(a) Fetch spills, spill density, `u128` masks | Delete `SegmentFrame` + <=192 B frame + <=20 KiB L1i + `ALL_LOCALS_FAST` | **-16% to -22%** (recovers below Stage 0, ~0.90–0.96× S0) |
| `kraken/ai-astar` (**1.139×**) | **1.152×** / 1.021× | (a) `Object==null` segment breaks + 45-insn re-entry | `eval_binary_without_env` `(non-IsHTMLDDA, Null|Undef)` + inline dense array + `ALL_LOCALS_FAST` | **-15% to -20%** (recovers below Stage 0, ~0.91–0.96× S0) |
| `sentinel/string_key_map_churn` (**1.136×**) | 1.063× / 0.968× | (a)+(b) Segment re-entry + `try_fast_get_prop` + IPC | Delete `SegmentFrame` + slim `'frame` re-entry + <=20 KiB L1i | **-8% to -13%** (recovers to ~0.99–1.04× S0) |
| `sunspider/date-format-tofte` (**1.089×**) | **1.142×** / 1.043× | (c)+(a) `eval()` 5,501 nested VMs + scopes + `dispatch` | Slim `dispatch` + deduplicated `GetMethodNamed` (partial; `eval` nested VMs are Stage 5a) | **-4% to -7%** (partial recovery to ~1.02–1.05× S0; remainder Stage 5a) |
| `sunspider/string-base64` (**1.088×**) | 1.095× / 1.004× | (c)+(a) Outlined `GetMethodNamed` (+5.2pp) + string detach | Restore inline deduplicated `GetMethodNamed` + `ALL_LOCALS_FAST` + <=20 KiB L1i | **-8% to -11%** (recovers to <=1.00× S0) |
| `sunspider/access-nsieve` (**1.088×**) | 1.094× / 0.997× | (a) Sparse `new Array(n)` first-write segment break + dense array | Inline dense array + in-segment non-hazard sparse-write fast path + `ALL_LOCALS_FAST` | **-11% to -15%** (recovers below Stage 0, ~0.93–0.97× S0) |
| `sunspider/date-format-xparb` (**1.071×**) | **1.143×** / 1.065× | (c)+(a) Outlined `GetThisMethodNamed` + non-num compare + `dispatch` | Restore inline `GetThisMethodNamed` + inline primitive compare + slim `'frame` re-entry | **-6% to -9%** (recovers to ~0.98–1.01× S0) |
| `sunspider/3d-morph` (**1.069×**) | 1.053× / 0.991× | (a) Root global loop `try_read_captured_number` + `GlobalBindingCache` | Narrow-arg Tier B global helpers + inline dense array + <=20 KiB L1i | **-6% to -9%** (recovers to ~0.98–1.01× S0) |
| `kraken` & `js3/stanford-crypto-aes` (**1.064×/1.062×**) | 1.012× / **0.951–0.958×** | (b)+(a) Dispatch IPC drop + 3× bitwise + out-of-line `GetProp` | <=20 KiB L1i + <=192 B frame + unified single-int32 bitwise + inline dense array + `ALL_LOCALS_FAST` | **-9% to -14%** (recovers below Stage 0, ~0.92–0.96× S0) |
| `broad/branch_arithmetic` (**1.062×**) | 1.005× / **0.962×** | (b) 97.6% `dispatch::<false>` IPC + `u128` masks + backedge poll | <=20 KiB L1i + <=192 B frame + `ALL_LOCALS_FAST` + single-flag backedge poll | **-10% to -15%** (recovers below Stage 0, ~0.90–0.95× S0) |
| `broad/property_dynamic_read` (**1.058×**) | **0.971×** / **0.908×** | (b) Pure -9.2% IPC loss in `dispatch::<false>` | <=20 KiB L1i + <=192 B frame + zero fetch spills | **-8% to -12%** (recovers below Stage 0, ~0.93–0.97× S0) |
| `broad/top_level_function_call` (**1.051×**) | 1.084× / 0.978× | (a)+(b) Root-global `load_local_slow` + segment re-entry | Hoist `current_bytecode()` in `load_local_slow` + slim root `'frame` re-entry + <=20 KiB L1i | **-6% to -9%** (recovers to ~0.96–0.99× S0) |
| `sunspider/3d-cube` (**1.046×**) | 1.039× / 0.989× | (a)+(b) `dispatch` spills + out-of-line `GetProp` + segment miss | <=20 KiB L1i + inline dense array + `ALL_LOCALS_FAST` | **-7% to -10%** (recovers below Stage 0, ~0.94–0.97× S0) |
| `sunspider/string-unpack-code` (**1.046×**) | 1.080× / 1.038× | (c) **81,467 nested VMs** (`replace` callbacks; Stage 5a boundary) | Slim `dispatch` (+1.1pp); callback VM setup is explicitly **Stage 5a** | **-1% to -2%** in Stage 2 (full recovery in Stage 5a) |
| `broad/closure_allocation_call` (**1.0415×**) | 1.080× / 1.029× | (a)+(c) `CreateClosure` segment break + `clone_current_bytecode` | Slim `'frame` re-entry + <=20 KiB L1i + avoid `clone_current_bytecode` on `CreateClosure` | **-4% to -7%** (recovers to ~0.97–1.00× S0) |
| `kraken` & `js3/gaussian-blur` (**1.039×/1.032×**) | **0.985–0.992×** / **0.944–0.956×** | (b) Pure -4.4% to -5.6% IPC drop in `dispatch::<false>` | <=20 KiB L1i + <=192 B frame + zero fetch spills + `ALL_LOCALS_FAST` | **-7% to -11%** (recovers below Stage 0, ~0.92–0.96× S0) |
| `broad/string_slice` (**1.036×**) | **0.996×** / **0.960×** | (c)+(b) Outlined `GetMethodNamed` (+6.9pp) + -4.0% IPC | Restore inline deduplicated `GetMethodNamed` + <=20 KiB L1i | **-7% to -10%** (recovers below Stage 0, ~0.93–0.96× S0) |
| `sunspider/string-validate-input` (**1.031×**) | 1.052× / 1.049× | (c)+(a) Outlined `GetMethodNamed` (+5.5pp) + string detach | Restore inline deduplicated `GetMethodNamed` + <=20 KiB L1i | **-5% to -7%** (recovers to ~0.96–0.98× S0) |
| `development/papaparse/csv` (**1.029×**) | 1.068× / 1.041× | (c)+(a) **91,444 nested VMs** (Stage 5a) + `load_local_slow` + `dispatch::<true>` | Slim `dispatch::<true>` + `load_local_slow` + inline primitive compare (partial; callbacks Stage 5a) | **-2% to -4%** (recovers to ~0.99–1.01× S0; full win in Stage 5a) |
| `broad/empty_loop` (**1.025×**) | **0.982×** / **0.972×** | (b) Pure -2.8% IPC + duplicated backedge poll | <=20 KiB L1i + <=192 B frame + single-flag backedge poll + `ALL_LOCALS_FAST` | **-8% to -14%** (recovers well below Stage 0, ~0.88–0.94× S0) |

---

## 7. Risks, Mitigations, and Sub-Step Landing Sequence

### 7.1 Key Risks and Mitigations

| Risk | Mitigation |
| --- | --- |
| Stale `ALL_LOCALS_FAST` flag after closure capture, `eval`, TDZ `ClearLocal`, or `const` declaration | Recompute `fast_local_flags` in every single mask-mutating helper (`recompute_fast_local_masks`, `load_active_from_frame`, `set_local_initialized`, `try_fast_clear_local`, cell promotion); verify unconditionally under `QJS_VERIFY_BINDINGS=1` + 8,000-seed `binding_fuzz`. |
| Interrupt-handler regression (missed or delayed interrupt on tight loops, `while(true)`, mutual recursion, or re-entrant native callbacks) | Unify `interrupt_state: Cell<u8>` so every backedge and call checks `!= 0` immediately; add unit tests covering every backward-branching opcode (`Jump`, `JumpIfFalse`, `JumpIfTrue`, `JumpIfNotNullish`, `Compare*JumpFalse`) and call recursion with exact iteration-count bounds. |
| `eval_binary_without_env` `Eq`/`Ne` mishandling `IsHTMLDDA` or `Symbol`/exotic equality | Restrict `(non-IsHTMLDDA, Null|Undefined)` strictly to variants that can never be `IsHTMLDDA` (`Number`, `String`, `Boolean`, `BigInt`, `Object`, `Array`, `Map`, `Set`, `Proxy` — never `Value::Function`); keep `loose_null_comparison_in_a_function_keeps_is_html_dda` and full Test262 green. |
| Dense-array fast path bypassing holes, frozen arrays, accessor properties on `Array.prototype`, or sparse-write `Array.prototype` index hazards | Guard inline dense reads/writes on `self.0.cold.get().is_none() && index < length` (and `!frozen` on writes); guard in-segment sparse-write extension strictly on `array_uses_realm_prototype` + `!array_prototype_chain_has_index_hazard` + `!frozen` + `extensible` + `index < length`. |
| LLVM still spilling `regs` / `code` or exceeding 20 KiB / 192 B targets | Verify x86_64 release `objdump -d` after each sub-step against §5 targets before moving to formal timing; never leave a fat `#[inline(always)]` helper inside `'dispatch`. |

### 7.2 Sub-Step Landing Sequence

1. **S2.1 — Cold drop/clone hygiene & unified single-flag interrupt polling**: `drop_value_cold`, `store_slot`/`clear_slot`/`clear_primitive_slot`, `clone_heap_value_cold`, `StackPolicy::interrupt_state: Cell<u8>`, unified backedge tail, API docs on `Runtime::set_interrupt_handler` & `RuntimeOptions`, interrupt unit tests.
2. **S2.2 — Delete `SegmentFrame`, Tier A/B outlining, & register-resident fetch loop**: eliminate `SegmentFrame<'r>`, outline Tier B global-cache and `SetPropNamed` helpers with narrow args, share one numeric binary core (unified single-int32 bitwise + cold `Rem`/`Pow`), slim root/global `'frame` re-entry.
3. **S2.3 — `ALL_LOCALS_FAST` + `u64` low-mask fast path**: `ActiveFrameCache::fast_local_flags`, `vm_binding_debug.rs` assertions, `load_local_slow` hoisting.
4. **S2.4 — Deduplicated inline named-read/method-get, inline dense-array fast paths, & primitive compare/unary fast paths**: single inline named-read site restoring `GetMethodNamed`/`GetThisMethodNamed`, `ArrayRef` dense fast path (`cold.is_none()`), non-hazard sparse-write fast path, `eval_binary_without_env` `(non-IsHTMLDDA, Null|Undefined)` & identity `Eq`/`Ne`.
5. **S2.5 — §5 x86_64 disassembly gate, full correctness gates, 3-block preview, Test262 burndown, & T077 resume update**.

---

## 8. Case Inventories, Correctness Gates, and Aggregate Comparison Rule

### 8.1 Case Inventories

Identical to [Stage 1 §6.1](T077-exec-core-stage1.md#61-case-inventories):
- **Development lane (10 cases, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External lane (45 cases, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad microbenchmark lane (25 cases, `benchmarks/manifest.json`)** & **Generic sentinel lane (6 cases, `benchmarks/generic-sentinels-manifest.json`)**: combined with development and external for the equal-case selection portfolio (86 public cases total).
- **Held-out lane (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 8.2 Correctness Gates (All Required Before Formal Timing)

1. `./scripts/check.sh` (format, clippy default/`agents`/`perf-counters`, `agents` & `perf-counters` tests, workspace tests, benchmark-tool tests, context & file-size checks, Test262 subset).
2. `./scripts/compare-qjs.sh` and `QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`.
3. Complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, release binary): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; record entry in `docs/conformance/burndown.jsonl`.
4. `tasks/diagnostics/T077-s3a-depth-probe.py` debug and release with `--baseline` against Stage 1's depth matrix: **28/28 pass**, **0 `stack-abort`**, **0 lost depth**.
5. `tools/binding_fuzz` default 8,000-seed 6-mode run against Stage 1 HEAD and QuickJS-NG: **0 REGR**, **0 INCONS**, **0 CHANGED**, **0 panics/crashes/timeouts**.
6. Dual debug stress checks: both with `QJS_FORCE_EVAL_EXPOSURE=1` (`QJS_VERIFY_BINDINGS=1 QJS_FORCE_EVAL_EXPOSURE=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`) and *without* it (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, exercising `CLEAN_SIMPLE` frames), plus Stage 2 interrupt-latency, equality-edge, and dense/sparse-array tests.
7. Clean release build (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §5 x86_64 release disassembly verification.

### 8.3 Aggregate Comparison Rule (T077 Payoff Stage)

Stage 2 is a **payoff stage** targeting the 31.3% equal-weight mean `vm_dispatch_and_locals` bucket on the development lane (Phase 1 attribution) plus the 22 local regressions attributed in [T077-stage2-attribution](../diagnostics/T077-stage2-attribution/README.md).

- **Endpoints measured (30-block formal iMac protocol + held-out acceptance by lead)**:
  1. Frozen Stage 2 candidate vs **preceding accepted milestone** (Stage 1 accepted HEAD `fafd5d15` / `0f2c0502`).
  2. Frozen Stage 2 candidate vs **fixed rebuild baseline** (`6663738f`) and post-T083 formal baseline (`427b8714`), reporting cumulative Rust/NG ratios across all lanes.
- **Acceptance condition**: All **four** formal aggregates — **development geomean**, **external aggregate**, **equal-case selection portfolio**, and **held-out geomean** — must improve (**`< 1.0`** under the existing formal 30-block precision/health protocol) vs Stage 1 accepted HEAD. Local lane/case/microbenchmark and RSS thresholds (per-case 1.10×, geomean 1.05×) are diagnostic reports, not vetoes when all four overall aggregates improve.
- **Stop / fallback rule**: If Stage 2 fails to improve all four formal aggregates vs Stage 1, stop before Stage 3, diagnose on the development lane and release disassembly, and repair or source-revert to Stage 1 HEAD (`fafd5d15`). Never retain dual dispatch loops.

---

## 9. Implementation & Verification Receipt (S2.1–S2.5)

- **Branch / runtime HEAD**: `agent/t077-exec-core-s2/agy`, final runtime commit `a41830c1` (base Stage 1 `main` `64b59cad`).
- **Commits & per-sub-step iMac checks vs Stage 1 (`64b59cad`)**:
  - `167ba3d3` — Merged `main` (`64b59cad`) and recorded all 7 lead amendments.
  - `ddbe740b` (**S2.1**, job `20261202T043959Z-t077-s2-1-insns`): cold drop/clone hygiene (`drop_value_cold`, `store_slot`/`clear_slot`/`clear_primitive_slot`/`discard`), single-flag `StackPolicy::interrupt_state: Cell<u8>`, unified `'branch` backedge tail, latency-bound docs on `Runtime::set_interrupt_handler` & `RuntimeOptions`, tight-loop + recursion interrupt tests. (`poll_interrupt_slow` 8→1, `sub_rsp` 1,000→776 B; `Option<RegInst>` exit temporarily raised `empty_loop` insns to 1.2058×.)
  - `bc164747` (**S2.2**, job `20261202T044857Z-t077-s2-2-insns`): deleted `SegmentFrame<'r>`, read-only `FrameMeta<'r>` for Tier B cold helpers, borrowed `&RegInst` + 1-bit `bool` exit eliminating fetch-loop SROA unpack, outlined Tier B global/set-named/index ops, unified numeric core. (`Vm::dispatch::<false>` 35,552→21,984 B, `SegmentFrame` 26→0, `rbp_loads` 1,039→550, `empty_loop` 0.8728× insns.)
  - `23dd82c3` (**S2.3**, job `20261202T045654Z-t077-s2-3-insns`): `ActiveFrameCache::fast_local_flags` (`ALL_LOCALS_FAST_READ`/`ASSIGN`) + `u64` low-64 mask checks, `vm_binding_debug.rs` assertions, hoisted `current_bytecode()` in `load_local_slow`. (`shldq` 15→0, `local_read` 0.8642× insns, `empty_loop` 0.7395× insns.)
  - `4f50b7f0` (**S2.4**, job `20261202T050910Z-t077-s2-4-insns`): `clear_slot` in `pop_header`/`clear_written` (`drop_slow` 33→1), `ArrayRef` dense fast paths (`cold.is_none()`), in-segment non-hazard sparse-write fast path, `eval_binary_without_env` `(non-Function, Null|Undefined)` & identity `Eq`/`Ne` + `IsHTMLDDA`/symbol/edge tests. (`ai-astar` 0.7672×, `big.js` 0.8081×, `access-nsieve` 0.8384× insns.)
  - `e14f724b` (**S2.4b**, job `20261202T051704Z-t077-s2-4b-insns`): dispatch slimming to 18,752 B / 38,096 B combined. Initial 3-block preview (`20261202T052034Z-t077-s2-preview`) regressed wall time (dev 1.0061×, ext 1.0946×, broad+sent 1.1123×) despite lower instructions.
  - `a41830c1` (**Repair round 1**, bisect `20261202T053455Z-t077-s2-bisect-ipc`, verify `20261202T054836Z-t077-s2-r1-verify`): eliminated overlapping 15-byte `Value` stores (`movq +8` + `movq +1` store-forwarding stalls) via typed `store_number_slot`/`store_bool_slot`/`copy_reg_slot_fast`/`DenseIndexRead`, removed nested bitwise jump table, separated compare-jump arms to avoid BTB aliasing, and split `handle_call_or_return_miss` + `#[cfg_attr(debug_assertions, inline(never))]` to recover debug recursion depth (+202 frames on `forEach`).

### 9.1 x86-64 Release Disassembly Audit (`a41830c1` vs Stage 1 `64b59cad` & §5 Targets)

| Metric | Stage 1 (`64b59cad`) | Stage 2 (`a41830c1`) | §5 Target |
| --- | ---: | ---: | --- |
| `Vm::dispatch::<false>` size | 35,552 B (34.7 KiB) | **20,128 B (19.66 KiB)** | `<= 20 KiB` (met) |
| `Vm::dispatch::<true>` size | 37,264 B (36.4 KiB) | **20,976 B (20.48 KiB)** | — |
| Combined dispatch size | 72,816 B (71.1 KiB) | **41,104 B (40.14 KiB)** | `<= 42 KiB` (met) |
| `SegmentFrame` symbols | 26 | **0** | `0` (met) |
| `subq $..., %rsp` (`<false>`) | 1,000 B | **440 B** (−56.0%) | `<= 192 B` (target; −560 B cut) |
| `(%rbp)` loads in `<false>` | 1,039 | **467** (−55.1%) | reduced |
| `Rc::drop_slow` in `<false>` | 33 | **1** | `0` (32 removed) |
| `drop_in_place::<Value>` | 53 | **4** | reduced |
| `poll_interrupt_slow` calls | 8 | **1** | `<= 1` (met) |
| `shldq` (`u128` shifts) | 15 | **0** | `0` (met) |
| Named IC calls in `<false>` | 29 | **3** | `<= 2` (26 removed) |
| Overlapping `movq +1`/`+7` in `<false>` | 9 (at `e14f`) | **1** (0 into `regs`) | eliminated on hot stores |

### 9.2 3-Block iMac Preview (`20261202T055323Z-t077-s2-preview-r1`, `a41830c1` vs `64b59cad`)

Zero disturbance (`measurement_issues: []`). All public aggregates `< 1.000×` vs Stage 1:

| Aggregate | Stage 2 (`a41830c1`) / Stage 1 (`64b59cad`) | Stage 2 / QuickJS-NG |
| --- | ---: | ---: |
| Development (10) | **0.9554×** | 2.2439× |
| External (45) | **0.8852×** | 1.4436× |
| Broad + sentinel (31) | **0.9109×** (broad 0.8984×, sentinel 0.9652×) | 1.6732× |

Stage 1 local regressions in `t077-s2-preview-r1` (`S2/S1`): `local_read` **0.6101×**, `empty_loop` **0.6187×**, `access-nsieve` **0.7593×**, `stanford-crypto-aes` **0.7672×** / **0.7752×**, `imaging-gaussian-blur` **0.8133×**, `branch_arithmetic` **0.8254×**, `ai-astar` **0.8286×**, `3d-cube` **0.8551×**, `property_dynamic_read` **0.8562×**, `gaussian-blur` **0.8666×**, `3d-morph` **0.8875×**, `string_slice` **0.8986×**, `string-base64` **0.9436×**, `string_key_map_churn` **0.9483×**, `top_level_function_call` **0.9686×**, `papaparse/csv` **0.9769×**, `date-format-tofte` **0.9842×**, `string-validate-input` **0.9903×**, `date-format-xparb` **0.9918×**, `closure_allocation_call` 1.0127×, `string-unpack-code` 1.0213×.

### 9.3 Correctness Gates at `a41830c1`

- `./scripts/check.sh`: pass (format, clippy default/`agents`/`perf-counters`, workspace & feature tests, context, file-size, 5,176 curated Test262 subset).
- `./scripts/compare-qjs.sh`: pass (default and `QJS_DISABLE_IC=1`).
- `RUSTFLAGS="-D warnings" cargo build --release --workspace`: pass (0 warnings).
- Dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`): **2,306/2,306 pass** both with `QJS_FORCE_EVAL_EXPOSURE=1` and without it (`CLEAN_SIMPLE` + `ALL_LOCALS_FAST`).
- Complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, release CLI): **42,672/42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; recorded in `docs/conformance/burndown.jsonl`.
- Depth probe (`tasks/diagnostics/T077-s3a-depth-probe.py` vs Stage 1 `64b59cad`): **28/28 pass**, 0 `stack-abort`, 0 lost depth (`debug forEach` 850 vs 648, `release forEach` 3,990 vs 3,374, `release yield_star` 3,389 vs 2,911).
- `tools/binding_fuzz` (8,000 seeds, 6 modes vs `64b59cad` & QuickJS-NG): **8,000/8,000** (`5,256 MATCH`, `2,744 PRE`, **0 `REGR`**, **0 `INCONS`**, **0 `CHANGED`**, 0 panics/crashes/timeouts).
