# T077 Execution-Core Stage 4: General Compile-Time Operand Resolution, Destination Targeting, and Static `BindingBoundary` Elision

Implementation brief and receipts per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only), [Stage 4 fresh attribution](../diagnostics/T077-stage4-attribution/README.md), and the architect go-ahead amendments (2026-12-02). Implemented and verified on `agent/t077-exec-core-s4/agy` (runtime head `abc14872`, ready for lead review and formal 30-block + held-out acceptance).

---

## 1. Frozen Source Base, Baselines, and Stage Boundary

- **Frozen source base (`main` HEAD)**: `f258f872caa7601304750856bd84c1a5a7319355` (`f258f872`, `agent/t077-exec-core-s4/agy` branched directly from `f258f872`). Includes accepted Stages 0–3 (`6bd86f03` / `c47174c1`) plus the post-Stage-3 runtime-drop-leak merge (`c5714774` direct intrinsic resolution, `e3a6b1c6` dropped-runtime reclamation).
- **Baseline references**:
  - **Stage 4 comparison endpoint**: `main` at **`f258f872`** (because `e3a6b1c6` adds exit teardown cost vs `c47174c1`, Stage 4 is measured directly against `f258f872`, never against pre-merge Stage 3).
  - Preceding accepted milestone (Stage 3 runtime `6bd86f03`, formal 30-block `20261202T151019Z-t077-s3r2-formal-b30` and held-out `20261202T151021Z-t077-s3r2-heldout`): development **2.1003× NG**, external **1.3672× NG**, broad+sentinel **1.5824× NG**; held-out **0.9650×** vs Stage 2.
  - Fixed rebuild baseline (`6663738f`, `20261030T045926Z-core-rebuild-baseline`): development 2.632× NG, external 0.911× NG, selection 0.971× NG, sentinel 1.046× NG.
- **Attribution evidence**: Quiet iMac job `20261202T225605Z-t077-s4-main-profile` (`f258f872`, 0 intruders, 22,423 dev samples) + deterministic `perf-counters` opcode mix (`1,407.1M` dev ops), summarized in [T077-stage4-attribution](../diagnostics/T077-stage4-attribution/README.md).
- **Why this mechanism (over Stage 5a callbacks and Stage 5b `Int32`)**:
  - `dispatch_loop_body` (**41.5% mean / 39.2% pooled**) + `value_clone_drop` (**6.7% mean / 6.4% pooled**) = **48.2% of the dev lane** (and 66–100% of all four open Stage 3 regressions).
  - **`529.9M / 1,407.1M` (37.7%)** of executed dev instructions are pure register moves (`LoadLocal` 246.7M, `StoreLocal` 114.7M, `AssignLocal` 37.7M, `Dup`/`ClearReg` 116.9M) or `BindingBoundary` (14.0M, 99.35% no-ops), plus `45.3M` `LoadConst`. Compile-time operand resolution, destination targeting, and static `BindingBoundary` elision remove an estimated **~255–337M ops (~18–24% of all executed dev ops)** while **deleting** two duplicate hot dispatch opcodes (`BinaryLocals`, `CompareLocalsJumpFalse`).
  - By contrast, shared-stack native callbacks (Stage 5a) address **~2.4%** dev mean (`prepare_full_frame_into_storage` 1.63% incl + `enter_indexed` 0.27% + `Vm::drop` 0.36% + wrapper 0.15%) with ~0% external/broad reach; safe `Value::Int32` (Stage 5b) touches a smaller, narrower numeric surface (14.7% numeric ops, including f64 physics in `matter-js`) while risking blowing `Vm::dispatch::<false>` (currently 20,992 B) past the 21.5 KiB L1i budget.
- **Stage 4 scope boundary**:
  - **In scope**:
    1. Static `BindingBoundary` elision for non-dynamic, non-captured scopes and provably-unneeded top-level script reference sites.
    2. General basic-block operand-source resolution (`reg_lower/operand_resolve.rs`) replacing the 21 ad-hoc consecutive-op peepholes, unifying `Binary`+`BinaryLocals` and `CompareJumpFalse`+`CompareLocalsJumpFalse`, generalizing `BinaryConst` / `CompareConstJumpFalse` to temp LHS, and adding `SRC_IS_LOCAL` fast paths on `Return`, `JumpIf*`, `Unary`, `RequireObjectCoercible`, `ToPropertyKeyForAccess`, `StoreLocal`, `AssignLocal`, `SetPropIndex`.
    3. Direct destination targeting (`StoreLocal` / `AssignLocal` / `Dup+AssignLocal` elision), value-producing prefix/postfix `UpdateLocal`, dead single-use compiler-temporary elimination within basic blocks, inline `StoreLocal` for authoritative uninitialized `let`/`const`, and conservative `ClearReg` elision.
    4. Verifier extensions in `reg_lower.rs` and differential/stress test coverage.
  - **Explicitly out of scope**:
    - Shared-stack native callbacks (`NativeBoundary`, Stage 5a).
    - `Value::Int32(i32)` representation (Stage 5b, re-evaluated post-Stage 4).
    - RegExp matcher optimization (`3.8%` pooled in top symbols, orthogonal unit).
    - `unsafe_code = "deny"` remains intact everywhere; zero `unsafe`, zero global mutable state, zero benchmark-shaped recognizers, zero parser changes.

---

## 2. Files in Scope

| Path | Stage 4 Responsibility |
| --- | --- |
| `crates/qjs-runtime/src/bytecode/binding_boundaries.rs`, `compiler_control.rs` & `binding_boundaries_tests.rs` | Extend `transparent()` to collapse `Block`/`FunctionBody`/`Loop`/`Catch`/`ClassName` scopes with matching `variable_target` when `!plan.dynamic_scope_tree` and none of `scope.declarations` are in `plan.cell_slots`. Emit `Op::ClearLocal(slot)` at `switch` CaseBlock entry (`compile_switch_scoped`) so `Op::ClearLocal` uniformly re-establishes TDZ on every lexical scope entry (blocks, loops, `for-in`/`for-of`, `switch`, `catch`, `class`). Add tests for loop re-entry TDZ, `switch` case-block lexical TDZ, `catch` parameter shadowing, and labelled `continue` into a scope with `let`. |
| `crates/qjs-runtime/src/bytecode/reference_plan.rs` | Precise top-level elision rule (Amendment 3): in top-level `Script`/`Module` bodies (`bytecode.global_scope && !plan.dynamic`), omit ONLY `ReferenceTarget::Name` sites with `!site.checked` (`draft.read == Some(draft.start)`, e.g. compound/update/append sites whose read throws at `start` before any RHS effect and whose `PutValue` via `set_bound_global` matches ES2025 `SetMutableBinding` regardless of RHS mutations; top-level `Script`/`Module` always has `has_scope_cursor == false` and `global_code == true`, so `simple_context` holds statically). Do NOT elide `checked == true` sites (`x = rhs`), because a prior script's configurable global property could be deleted before `x = rhs`. Add multi-script same-realm tests: global `let` shadowing a global object property read by script 1's function, deleting a configurable global read by script 1, and redefining a global property/var as an accessor via `Object.defineProperty(globalThis, ...)`. |
| `crates/qjs-runtime/src/bytecode/reg_code.rs` | Delete `RegOp::BinaryLocals` and `RegOp::CompareLocalsJumpFalse`; rename `BinaryLocalConst` -> `BinaryConst` and `CompareLocalConstJumpFalse` -> `CompareConstJumpFalse`; document uniform flag-bit constants (`FLAG_LHS_LOCAL`, `FLAG_RHS_LOCAL`, `FLAG_ASSIGN_DST`, `FLAG_STORE_DST`, `FLAG_SRC_LOCAL`, `FLAG_DISCARD`, `FLAG_UPDATE_VALUE`, `FLAG_UPDATE_POSTFIX`). Preserve `size_of::<RegInst>() == 12`. |
| `crates/qjs-runtime/src/bytecode/reg_lower/operand_resolve.rs` *(new)* | General basic-block virtual-stack operand resolver, aliasing/initialization soundness analysis (`slot_is_private_unaliased`, `always_init`, per-block `init_set`), destination targeting (`StoreLocal`/`AssignLocal`/`Dup+AssignLocal`), value-producing `UpdateLocal`, and single-use `compiler_temporary` copy forwarding. |
| `crates/qjs-runtime/src/bytecode/reg_lower.rs`, `reg_lower/single_op.rs`, `reg_lower/tests.rs` | Replace the 21 ad-hoc `FusedPeephole` matchers with `operand_resolve.rs`; extend `verify_reg_code()` to validate every lowered `RegInst`'s register bounds, local-flag invariants, `written_ranges`, and `pc_scopes`/`BindingPlan` relocation; add differential evaluation-order, aliasing, TDZ, `const`, `arguments`, and suspension tests. |
| `crates/qjs-runtime/src/bytecode/vm.rs` | Delete `RegOp::BinaryLocals` and `RegOp::CompareLocalsJumpFalse` match arms; update unified `Binary`, `CompareJumpFalse`, `BinaryConst`, `CompareConstJumpFalse`, `UpdateLocal`, `Unary`, `JumpIf*`, `Return`, `RequireObjectCoercible`, `ToPropertyKeyForAccess`, `StoreLocal`, `AssignLocal`, `SetPropIndex` arms while keeping `Vm::dispatch::<false>` `<= 21,504 B`. |
| `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `inline_props.rs`, `general_ops.rs`, `vm_ops.rs` | Delete `try_binary_locals_*`, `op_binary_locals`, `try_compare_locals_*`, `op_compare_locals_jump_false`; unify fast and slow handlers onto `Binary`/`CompareJumpFalse`/`BinaryConst`/`CompareConstJumpFalse`; add inline `StoreLocal` fast path for authoritative uninitialized `let`/`const` (`slot < 32`, `!has_global_binding_root`); support `DST` targeting on `GetPropNamed`/`GetThisPropNamed`/`GetPropIndex`/`ToPropertyKeyForAccess`/`Unary`; support value-producing `UpdateLocal`. |
| `crates/qjs-runtime/src/bytecode/vm/frame_access.rs` & `vm_call.rs` | Support `Return` with `SRC_IS_LOCAL` directly in return settlement without moving through a temp slot. |

---

## 3. Exact Deletions & Changed IR/Ops (Zero Dual Paths)

### 3.1 Deletions
1. **The 21 ad-hoc consecutive-op `FusedPeephole` enum variants and matching ladder** (`bytecode/reg_lower.rs:433-1327`): deleted and replaced by the single general basic-block pass in `reg_lower/operand_resolve.rs` (keeping `CallLocal`/`CallGlobal`/`GetThisPropNamed`/`GetThisMethodNamed`/`GetMethodNamed`/`StoreConstLocal`/`BinaryGlobal`/`CompareGlobalConstJumpFalse`/`UpdateGlobal` lowered cleanly through the same pass, never a second peephole pass).
2. **`RegOp::BinaryLocals` and `RegOp::CompareLocalsJumpFalse`** (`reg_code.rs`, `vm.rs`, `vm/inline_data.rs`, `vm/general_ops.rs`, `vm_ops.rs`): deleted. Subsumed completely by unified `RegOp::Binary` (`LHS_LOCAL | RHS_LOCAL`) and `RegOp::CompareJumpFalse` (`LHS_LOCAL | RHS_LOCAL`).
3. **No-op `BindingBoundary` instructions on non-dynamic, non-captured scopes** (`binding_boundaries.rs`): deleted from emitted `RegCode` at compile time.

### 3.2 Changed `RegInst` Encodings (`size_of::<RegInst>() == 12` unchanged)

| `RegOp` | `flags` Bit Layout | Operands (`a`, `b`, `c`, `imm`) | Notes |
| --- | --- | --- | --- |
| `Binary` | `0..5`: `BinaryOp` (0..24); `5` (`0x20`): `LHS_LOCAL`; `6` (`0x40`): `RHS_LOCAL`; `7` (`0x80`): `ASSIGN_DST` | `a`: dst (temp or local); `b`: lhs reg; `c`: rhs reg; `imm`: `0` (or `1` = `STORE_DST` for init `StoreLocal` into `compiler_temporary`/auth local) | Subsumes `BinaryLocals`. Only clears consumed temp regs (`!LHS_LOCAL`, `!RHS_LOCAL`). |
| `BinaryConst` *(renamed from `BinaryLocalConst`)* | `0..5`: `BinaryOp`; `5` (`0x20`): `LHS_LOCAL`; `6` (`0x40`): `STORE_DST`; `7` (`0x80`): `ASSIGN_DST` | `a`: dst; `b`: lhs (local or temp); `c`: `const_idx: u16` | Handles both `local op const` and `temp op const` (`data[pix]*0.3`). |
| `CompareJumpFalse` | `0..5`: `BinaryOp`; `5` (`0x20`): `LHS_LOCAL`; `6` (`0x40`): `RHS_LOCAL`; `7` (`0x80`): `DISCARD_BOOL` | `a`: temp dst (skipped on jump if `DISCARD_BOOL`); `b`: lhs; `c`: rhs; `imm`: target PC | Subsumes `CompareLocalsJumpFalse`. |
| `CompareConstJumpFalse` *(renamed from `CompareLocalConstJumpFalse`)* | `0..5`: `BinaryOp`; `5` (`0x20`): `LHS_LOCAL`; `7` (`0x80`): `DISCARD_BOOL` | `a`: temp dst; `b`: lhs (local or temp); `c`: `const_idx: u16`; `imm`: target PC | Handles both `local cmp const` and `temp cmp const`. |
| `UpdateLocal` | `0` (`0x01`): `Decrement`; `1` (`0x02`): `PRODUCE_VALUE`; `2` (`0x04`): `POSTFIX` | `a`: local slot; `b`: value dst temp (`NO_REG` when `!PRODUCE_VALUE`) | Covers `i++`, `++i`, `while (p--)`, `r[--rl]`, `qc[qi++]` in 1 op. |
| `Unary` | `0..5`: `UnaryOp`; `5` (`0x20`): `SRC_LOCAL`; `6` (`0x40`): `STORE_DST`; `7` (`0x80`): `ASSIGN_DST` | `a`: dst; `b`: src (local or temp) | `!x`, `-x`, `~x` without `LoadLocal` or `StoreLocal`. |
| `JumpIfFalse` / `JumpIfTrue` / `JumpIfNotNullish` | `0` (`0x01`): `SRC_LOCAL`; `1` (`0x02`): `DISCARD` | `a`: tested reg (local or temp); `imm`: target PC | `if (x)` / `while (rl)` -> 1 op (`ClearReg` elided when `DISCARD` + `!SRC_LOCAL` or `SRC_LOCAL`). |
| `Return` | `0` (`0x01`): `SRC_LOCAL` | `a`: return reg (local or temp) | `return x;` -> 1 op (reads/clones `regs[a]` or falls back to `load_local_slow` if non-fast). |
| `StoreLocal` / `AssignLocal` | `0` (`0x01`): `SRC_LOCAL` | `a`: dst local slot; `b`: src (temp or local) | `var ri = rl;` / `a = b;` -> 1 op without temp bounce. |
| `RequireObjectCoercible` | `0` (`0x01`): `SRC_LOCAL` | `a`: reg (temp or local) | Checks `&regs[a]` directly without `LoadLocal` + `ClearReg` + `Rc` clone/drop. |
| `ToPropertyKeyForAccess` | `0` (`0x01`): `SRC_LOCAL`; `6` (`0x40`): `STORE_DST` | `a`: dst (temp or `compiler_temporary` local); `b`: src (local or temp) | Fuses `LoadLocal(k); ToPropertyKeyForAccess; StoreLocal(key_slot)` -> 1 op. |
| `GetPropNamed` / `GetThisPropNamed` / `GetPropIndex` | `6` (`0x40`): `STORE_DST`; `7` (`0x80`): `ASSIGN_DST` | `a`: dst (temp or local); `b`/`c`/`imm`: unchanged | Writes directly into local slot on `var xc = x.c;`, `let n = a.length;`, `x = x.next` (handling `dst == obj_reg` safely via existing `try_fast_get_named_same_reg`). |
| `SetPropIndex` | `0`: `is_strict`; `1` (`0x02`): `OBJ_LOCAL`; `2` (`0x04`): `OBJ_THIS`; `3` (`0x08`): `VAL_LOCAL`; `7` (`0x80`): `DISCARD` | `a`: temp dst; `b`: obj reg; `c`: val reg; `imm`: index | Mirrors `SetPropNamed` so `a[0] = v` elides `LoadLocal` on obj & val. |

---

## 4. Semantic Invariants & Soundness Proof

### 4.1 Basic-Block Operand-Resolution Soundness Rules (`operand_resolve.rs`)

For each basic block (delimited by `pinned[pc]`):
- **`slot_is_private_unaliased(s)`**: `s < 128 && !locals[s].is_received_upvalue() && !locals[s].sloppy_global_fallback && !global_scope && !plan.dynamic_scope_tree && !cell_slot_set[s] && !mapped_arg_set[s]`.
  - Any slot that is captured (`plan.cell_slots`), received (`from_env`), a sloppy global, in a global script (`global_scope`), in a body with `eval`/`with` anywhere in its tree (`dynamic_scope_tree`), or a mapped `arguments` parameter (`mapped_arg_set`, populated whenever `plan.arguments_slot.is_some()` and `plan.parameters.mapped_slots` contains `Some(s)`) is **NEVER** treated as unaliased across an intervening effectful op.
- **`slot_provably_initialized(s, block_init)`**: `always_init[s] || block_init[s]`, where `always_init[s]` is true iff `plan.initial_slots[s]` is `InitialSlot::Undefined` (compiler temporaries and non-global hoisted `var`/functions) or a simple parameter in a body with no parameter default expressions, AND `s` is never targeted by `Op::ClearLocal(s)` or `Op::FreshIterationScope` (or has been re-initialized in the current basic block after the last clear).
- **Materialization barriers (strictly conservative)**:
  1. **Direct write to `s`**: before any op that can write/clear `s`, materialize every pending `VirtualOp::Local { slot: s }` (and drop any single-use temp-local alias to `s`).
  2. **Effectful / potentially-throwing op**: before any op other than pure `LoadConst`/`LoadLocal`/`LoadThis`/`Dup`/`Pop`/`NewConstArray`/`NewObjectLiteral`, materialize every pending `VirtualOp::Local { slot: s }` unless `slot_is_private_unaliased(s) && slot_provably_initialized(s, block_init)`.
     - **Why TDZ is 100% preserved**: if `s` could be in TDZ (`!provably_initialized`), `LoadLocal(s)` is NEVER deferred past any throwing/effectful op, so `x + foo()` still throws `ReferenceError` before calling `foo()`.
     - **Why aliasing/mutation order is 100% preserved**: in `x + (x = 2)`, the assignment to `x` triggers Rule 1 and materializes `x`'s old value BEFORE `x = 2` executes. In `x + f()` where `f` mutates captured `x`, `x` is in `cell_slot_set` -> Rule 2 materializes `x` BEFORE calling `f()`. In `function f(a) { return a + (arguments[0] = 9, 1); }`, `a` is in `mapped_arg_set` -> Rule 2 materializes `a` BEFORE `arguments[0] = 9`.
     - **Why coercion order (`x + obj.valueOf()`) is 100% preserved**: in `Binary` / `CompareJumpFalse`, the fast path executes only on `(Value::Number, Value::Number)` (no `valueOf`); the slow path clones `lhs` FIRST and `rhs` SECOND before invoking `ToPrimitive`, so `mutator.valueOf()` mutating `x` cannot alter the already-read `lhs`.
  3. **Control-flow, exception, and suspension boundaries**: at every `pinned[pc]`, `has_reference_event[pc]`, branch, jump, `EnterTry`, `ExitTry`, `BeginFinally`, `EndFinally`, `Yield`, `Await`, `YieldDelegate`, `Throw`, `CallDirectEval*`, `EnterWith`, `ExitWith`, materialize ALL remaining pending virtual stack entries in bottom-to-top stack order so the register stack matches verified depth `d` identically.
  4. **Destination targeting (`STORE_DST` / `ASSIGN_DST`) — Amendment 6**:
     - **Module-header invariant (`operand_resolve.rs`)**: a `STORE_DST`/`ASSIGN_DST` op may write the destination ONLY after every operation that can throw or run user code has completed. Verified by `verify_reg_code()` (rejecting any `STORE_DST`/`ASSIGN_DST` on non-admitted ops or invalid local indices) and debug assertions on destination-targeted slow paths.
     - `ASSIGN_DST`: runtime checks `active.fast_assign_slot_hot(dst)` (requires authoritative, mutable, initialized). On miss (TDZ, `const`, captured cell, `QJS_FORCE_EVAL_EXPOSURE=1`), falls back to the general slow path which evaluates the op into a temporary and calls `assign_local(dst, val)`, preserving exact `ReferenceError`/`TypeError` and evaluation order (e.g. `const k = 1; k = k + side()` still evaluates `side()` before throwing `TypeError`!).
     - `STORE_DST`: allowed ONLY on `compiler_temporary` slots (always authoritative, initialized, mutable, never captured/exposed) or non-global `can_fast_local(dst)` slots where the fast path checks `authoritative && !direct_eval_with_stack` and updates `local_init_mask` if needed (falling back to `store_local_slow` if exposed).
     - **Inline `StoreLocal` mask bound (`u32::BITS as usize` = 32)**: bounded strictly by the width of `FrameHeader::written: u32` (the existing 32-bit inline `local_init_mask` window preserved across `CLEAN_SIMPLE` frames in `bytecode/frame_bank.rs` and `vm/frame_access.rs`), never an arbitrary constant.
     - `Dup; AssignLocal(slot)` fusion: only when `slot_is_private_unaliased(slot) && slot_provably_initialized(slot, block_init) && locals[slot].mutable`. Pushes `VirtualOp::Local { slot }` onto the virtual stack; if a subsequent op mutates `slot` (e.g., `(x = 1) + (x = 2)`), Rule 1 automatically materializes the first value before the second write!

### 4.2 Complete Protected-Boundary Invariant Matrix

| Surface | Invariant & Mechanical Proof |
| --- | --- |
| **Environment / binding model (`docs/design/env-model-rewrite.md`)** | Strictly slot-indexed locals + shared `BindingCell`s; zero name-keyed snapshots. Every `*_LOCAL` / `ASSIGN_DST` / `STORE_DST` fast path gates on `active.fast_read_slot_hot` / `active.fast_assign_slot_hot` / `authoritative_slots` and falls back to canonical cell routes on miss. |
| **Captured cells** | `plan.cell_slots` and `received_upvalue_slots` are excluded from `slot_is_private_unaliased` and from `binding_boundaries.rs::transparent()`. Captured locals are never deferred across effectful ops, and scopes declaring captured bindings always keep their `BindingBoundary` checkpoints and `pc_scopes` transitions so loop/block re-entry allocates fresh cells. |
| **`with` / direct-`eval` / `arguments`** | `plan.dynamic_scope_tree` disables both cross-effect local deferral AND non-empty `BindingBoundary` elision for the entire body. Mapped `arguments` parameters (`mapped_arg_set`) are excluded from `slot_is_private_unaliased`. `has_reference_event[pc]` forces full virtual-stack materialization and blocks destination targeting across the reference boundary. |
| **Generators & async suspension** | `Yield`, `Await`, and `YieldDelegate` are full materialization barriers; all live expression values reside in their verified `regs[num_locals..num_locals+d]` slots before suspension and after resumption. `BindingBoundary` checkpoints around `Yield`/`Await`/`YieldDelegate` are preserved whenever `pc_scopes` or `references` are non-trivial. |
| **Exceptions & `finally`** | `EnterTry`, `ExitTry`, `BeginFinally`, `EndFinally`, `Throw`, and `AbruptJump` are full materialization barriers and pinned PCs. Any op that throws before writing `dst` leaves `dst` unchanged; `FrameStorage::pop_header` clears `written_ranges` computed over the final lowered `RegInst` slice. |
| **Debugger-visible state** | No JS debugger exists in the engine; error diagnostics and `pc_scopes` remain valid for every retained scope, and `plan.validate(num_locals, insts.len())` enforces exact PC alignment after lowering. |
| **`QJS_FORCE_EVAL_EXPOSURE`** | Under `QJS_FORCE_EVAL_EXPOSURE=1` (debug stress), forced-exposed slots clear `authoritative_slots`, so every `*_LOCAL` / `ASSIGN_DST` / `STORE_DST` op cleanly misses its fast bit-test and executes its canonical slow path via `BindingCell`! For `BindingBoundary` elision: root/function-scope bindings and all captured/dynamic scopes remain materialized and forced (`env-model-rewrite.md`: *"Forcing applies to materialized declarations"*); per-entry TDZ on elided non-captured scopes is uniformly owned by `Op::ClearLocal` (at block, loop, `for-in`/`for-of`, `switch` CaseBlock, `catch`, and `class` entry) and `Op::FreshIterationScope`. **Amendment 1 (approved)**: `vm/inline_data.rs` (`dispatch_verifier_rejects_a_scope_transfer_without_a_checkpoint`) updates only its input snippet to `"let a=1; {let b=2; (() => b)();}"` while leaving `verify_dispatch_interval` untouched; no other verifier or test expectation is changed. |

---

## 5. Expected Payoff Arithmetic (Grounded in `main` `f258f872`)

| Component | Measured Dev Surface (`f258f872`) | Est. Op Reduction | Expected Dev Geomean Gain | Key Affected Cases |
| --- | --- | --- | ---: | --- |
| **1. General operand-source resolution** (unified `Binary`/`CompareJumpFalse`, `BinaryConst`/`CompareConstJumpFalse`, `SRC_LOCAL` on `Return`/`JumpIf*`/`Unary`/`RequireObjectCoercible`/`ToPropertyKeyForAccess`/`StoreLocal`/`AssignLocal`, cross-expr `GetProp`/`SetProp`/`SetPropNamed`/`SetPropIndex`) | `dispatch` 41.5% + `clone/drop` 6.7%; `246.7M LoadLocal` + `45.3M LoadConst` | **−132M to −174M ops** (−9.4% to −12.4% of all dev ops) | **−4.0% to −6.0%** | `array_dynamic_read` (−27% ops), `property_read` (−25%), `plain_function_call` & `function_call_reordered` (−12.5%), `imaging-desaturate`, `big.js`, `immutable`, `diff`, `lodash`, `matter-js`, `controlflow-recursive` |
| **2. Destination targeting, value-producing `UpdateLocal`, single-use temp forwarding & inline `StoreLocal`** | `dispatch` 41.5% + `clone/drop` 6.7% + `try_store_local_slow` 0.60%; `114.7M StoreLocal` + `37.7M AssignLocal` + `116.9M Dup/ClearReg` | **−110M to −150M ops** (−7.8% to −10.7% of all dev ops) | **−3.0% to −4.5%** | `big.js/arith` (−25–35% ops!), `imaging-desaturate` (−48% total ops!), `matter-js/simulate`, `lodash`, `meriyah`, `js-yaml`, `graphlib` |
| **3. Static `BindingBoundary` elision** | `14.0M BindingBoundary` (1.0% dev ops; 37.5% `bitops-bitwise-and`) | **−12.5M to −13.5M ops** (−0.9% dev ops) | **−0.3% to −0.7%** | `diff/compare` (−6.5M ops), `meriyah` (−2.4M), `papaparse` (−1.3M), `graphlib` (−0.9M), `bitops-bitwise-and` |
| **Total Stage 4 Projection** | **~49.5% direct surface** | **−255M to −337M ops (−18% to −24%)** | **−7.0% to −11.0%** (`0.89–0.93×`) | Dev: **~2.10× -> ~1.88–1.95× NG**; Ext: **−6% to −10%** (`~1.37× -> ~1.24–1.29× NG`); Broad+Sent: **−8% to −13%**; **full recovery of all 4 open Stage 3 regressions**. |

---

## 6. Mandatory x86_64 Release Disassembly Checks

Verified on the iMac against the canonical release binary (`nm` + `objdump -d`) after each sub-step and before formal timing:

| Check | `main` (`f258f872`) Baseline | Stage 4 Target | How Verified |
| --- | ---: | ---: | --- |
| `Vm::dispatch::<false>` text size | 20,992 B (20.50 KiB) | **`<= 21,504 B`** (ideally `< 20,992 B` after deleting 2 arms) | `objdump -d` span |
| Combined `Vm::dispatch::<false>` + `<true>` | 42,800 B (41.80 KiB) | **`<= 44,032 B`** | `objdump -d` sum |
| `Vm::dispatch::<false>` stack frame (`subq $N, %rsp`) | 456 B | **`<= 456 B`** (zero stack-frame growth) | Prologue `subq` |
| `RegOp::BinaryLocals` / `CompareLocalsJumpFalse` symbols | Present | **0** (deleted) | `nm` / `objdump` grep |
| `broad/empty_loop` retired instructions vs `f258f872` | 26.84B (200M iters) | **`<= 1.000×`** (zero dispatch-loop cliff) | iMac insns check |
| `size_of::<RegInst>()` | 12 B | **12 B** (compile-time `const _: ()` assert) | Build assert |

---

## 7. Risks, Mitigations, and Sub-Step Landing Sequence

### 7.1 Key Risks and Mitigations

| Risk | Mitigation |
| --- | --- |
| **Evaluation-order / aliasing bug** (e.g. `a + (a = 2)`, `a + f()` mutating captured `a`, `a + obj.valueOf()`, `arguments[0]` mutating mapped parameter `a`, TDZ throw skipped by deferring `LoadLocal`) | Enforce the strict 4-rule materializer in `operand_resolve.rs`; never defer captured, received, global, dynamic-scope, mapped-`arguments`, or uninitialized locals across any effectful op; add targeted differential unit tests for every hazard + 8,000-seed `binding_fuzz` + complete Test262 `--all`. |
| **Adding flag-bit checks inside hot `Binary` / `CompareJumpFalse` / `JumpIfFalse` arms inflates `Vm::dispatch::<false>` past 21.5 KiB or slows `empty_loop`** | Deleting `BinaryLocals` and `CompareLocalsJumpFalse` frees ~2.5–3 KiB inside `dispatch::<false>`; keep non-number / slow-local / captured branches in `#[inline(never)]` Tier B helpers (`inline_data.rs`); audit `objdump -d` size, frame size, and `empty_loop` insns after **every** sub-step. |
| **Stale temp values retained across calls/loops if `ClearReg` elision is too aggressive** | Only elide `ClearReg` when the immediately next unpinned instruction unconditionally overwrites that exact register without calls/suspensions; verify `written_ranges` and GC/teardown tests (including `runtime-drop-leak` reclamation tests!). |
| **`BindingBoundary` elision breaks scope poisoning or `QJS_FORCE_EVAL_EXPOSURE=1` on a non-obvious scope** | Never elide scopes with any binding in `plan.cell_slots` or when `plan.dynamic_scope_tree` is true; run full dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1` both with and without `QJS_FORCE_EVAL_EXPOSURE=1`). |
| **`dst == src` aliasing in destination-targeted ops** (`x = x.next`, `x = x + 1`, `x = a[x]`) | Every destination-targeted fast and slow handler reads `src` before writing `dst` (matching existing `try_fast_get_named_same_reg` / `Binary` / `GetProp` contracts); verifier and unit tests explicitly cover `dst == src` for every targeted op. |

### 7.2 Sub-Step Landing Sequence (Amended; Each Compiling, `check-touched`-Green, with Op-Count Table, iMac Insns & §6 Disasm)

1. **S4.1 — Static `BindingBoundary` elision & TDZ entry uniformity (Amendments 1–3)**: `binding_boundaries.rs` (`transparent()` for non-dynamic, non-captured scopes), `compiler_control.rs` (`Op::ClearLocal` at `switch` CaseBlock entry), `reference_plan.rs` (top-level `!site.checked` elision only), `vm/inline_data.rs` approved snippet update, 4 TDZ/shadowing tests + 3 multi-script same-realm tests.
   - *Checks*: 23-case `perf-counters` op-count delta vs `f258f872`, iMac no-timing insns + §6 disasm check.
2. **S4.1b — Evaluation-order differential corpus (Amendment 5, before S4.2)**: add `tests/fixtures/compare-qjs/` fixture family covering all 9 scenarios (`valueOf`/`toString`/getter side effects, `x + (x = ...)` / `(x = 1) + (x = 2)`, `const`/TDZ compound assign/update, mapped `arguments` mid-expr mutation, captured local mid-expr mutation, `yield`/`await` mid-expr & call args, exception caught preserving destination-targeted local, `try`/`finally` overriding return, direct `eval` reading/writing locals). Verify `compare-qjs.sh` default + `QJS_DISABLE_IC=1` + debug stress sets pass before S4.2 lands.
3. **S4.2 — Unified `Binary` / `CompareJumpFalse` / `BinaryConst` / `CompareConstJumpFalse` & general basic-block operand resolver (Amendment 4)**: add `reg_lower/operand_resolve.rs`, delete `BinaryLocals`, `CompareLocalsJumpFalse`, and all 21 `FusedPeephole` matchers; add `SRC_LOCAL` on `Return`, `JumpIf*`, `Unary`, `RequireObjectCoercible`, `ToPropertyKeyForAccess`, `StoreLocal`, `AssignLocal`, `SetPropIndex`; extend `reg_lower` verifier.
   - *Checks*: **23-case `perf-counters` op-count gate (no case may execute more ops than at `f258f872`)** + iMac no-timing insns + §6 disasm check (`Vm::dispatch::<false> <= 21,504 B`, `empty_loop <= 1.00×`).
4. **S4.3 — Destination targeting, value-producing `UpdateLocal`, single-use `compiler_temporary` forwarding & inline `StoreLocal` (Amendment 6)**: destination-target `GetProp*`/`Binary*`/`Unary`/`ToPropertyKeyForAccess`/`New*` into `compiler_temporary` & initialized mutable locals (writing `dst` strictly after all throwing/user-code operations complete); fuse `Dup+AssignLocal` on private unaliased locals; value-producing prefix/postfix `UpdateLocal`; fast inline `StoreLocal` bounded by `u32::BITS as usize` (`FrameHeader::written`); conservative `ClearReg` elision.
   - *Checks*: **23-case `perf-counters` op-count table** + iMac no-timing insns + §6 disasm check (`Vm::dispatch::<false> <= 21,504 B`, frame `<= 456 B`).
5. **S4.4 — 3-block iMac preview (`t077-s4-preview` vs `f258f872`), at most 1 repair round if needed, full §8.2 gates, Test262 burndown, & T077 resume update** (lead runs formal 30-block and held-out).

---

## 8. Case Inventories, Correctness Gates, Attempt Budget, and Aggregate Rule

### 8.1 Case Inventories
- **Development lane (10 cases, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External lane (45 cases, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad microbenchmark lane (25 cases, `benchmarks/manifest.json`)** & **Generic sentinel lane (6 cases, `benchmarks/generic-sentinels-manifest.json`)**: combined with development and external for the equal-case selection portfolio (86 public cases total).
- **Held-out lane (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 8.2 Correctness Gates (All Required Before Formal Timing)
1. **Verifier extensions (`reg_lower.rs`)**: post-lowering verifier checks register bounds (`< num_registers`), local-flag bounds (`< num_locals` and `< 128` where required), jump/handler targets (`< insts.len()`), `written_ranges` coverage of every written register, and `BindingPlan::validate`.
2. `./scripts/check.sh` (format, clippy default/`agents`/`perf-counters`, `agents` & `perf-counters` tests, workspace tests including `runtime-drop-leak` reclamation tests, benchmark-tool tests, context & file-size checks, Test262 subset).
3. `./scripts/compare-qjs.sh` and `QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`.
4. Complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, release binary): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; record entry in `docs/conformance/burndown.jsonl`.
5. `tasks/diagnostics/T077-s3a-depth-probe.py` debug and release against `f258f872`: **28/28 pass**, **0 `stack-abort`**, **0 lost depth**.
6. `tools/binding_fuzz` default 8,000-seed 6-mode differential run against `main` (`f258f872`) and QuickJS-NG: **0 REGR**, **0 INCONS**, **0 CHANGED**, **0 panics/crashes/timeouts**.
7. Dual debug stress runs: `cargo test -p qjs-runtime` with `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, both **with** `QJS_FORCE_EVAL_EXPOSURE=1` and **without** it.
8. Clean release build (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §6 x86_64 release disassembly audit.

### 8.3 Aggregate Rule & Attempt Budget
- **Payoff stage rule**: Stage 4 is a **payoff stage**. Under the formal 30-block iMac protocol + held-out acceptance run by the lead, **all four formal aggregates** — **development geomean**, **external aggregate**, **equal-case selection portfolio**, and **held-out geomean** — must be **`< 1.0`** vs `main` (`f258f872`), with cumulative Rust/NG ratios also reported. Local per-case and RSS limits (1.10× case / 1.05× geomean) are diagnostic reports, not vetoes when all four overall aggregates improve.
- **Attempt budget**: **One implementation pass plus at most one repair round** (if the 3-block preview, disassembly gate, or lead review identifies a localized regression or defect). If Stage 4 still fails to beat `f258f872` on all four formal aggregates, stop and source-revert to `f258f872` rather than retaining dual lowering paths.

---

## 9. Implementation Receipts (`agent/t077-exec-core-s4/agy` vs `f258f872`)

### 9.1 Commits per Sub-Step (23-Case Strict Op Counts & iMac Retired Instructions)

Baseline `f258f872`: dev pooled `1,407,061,926` ops (`13,974,416` `BindingBoundary`), `Vm::dispatch::<false>` `20,992 B` (`subq $456`), `<true>` `21,808 B` (`subq $488`), combined `42,800 B`, 5 deleted-op symbol hits.

| Sub-Step | Commit | 23-Case Strict Ops (Dev Pooled / Max Case) | iMac Job (`--insns`) | 23-Case Insns Geomean (Dev10) | `empty_loop` Insns / Wall | `dispatch::<false>` (Frame) |
| --- | --- | --- | --- | --- | --- | --- |
| Proposal + amendments | `839965bf`, `34fdcc25` | doc-only | `20261202T225605Z-t077-s4-main-profile` | baseline | baseline | `20,992 B` (`$456`) |
| **S4.1** Static `BindingBoundary` elision & `!checked` global refs | `d142419f` | `0.9948×` (`BB` `13.97M -> 6.79M`, −51.4%; 0 regr) | `20261202T233223Z-t077-s41-insns-r3` | `0.9992×` (`0.9984×`) | `0.9999×` / `0.9851×` | `20,992 B` (`$456`) |
| **S4.1b** Eval-order differential corpus (3 `compare-qjs` fixtures + post-`await` test) | `a553ae3a` | test-only (4-mode `compare-qjs` green) | — | — | — | — |
| **S4.2** General basic-block operand resolver; delete 21 peepholes, `BinaryLocals`, `CompareLocalsJumpFalse` | `a6bfcc4d` | `0.8732×` (−12.7%; 0 regr) | `20261203T000400Z-t077-s42-insns` | `0.9699×` (`0.9786×`) | `1.2016×` / `1.2324×` | `21,968 B` (`$472`) |
| **S4.3a** Dest targeting, value `UpdateLocal`, `ctmp_forward`, `maybe_uninitialized_this` | `ce1a085d` | `0.7778×` (−22.2%; 0 regr) | `20261203T003229Z-t077-s43-insns` | `0.9547×` (`0.9618×`) | `1.1344×` / `1.2654×` | `21,264 B` (`$456`) |
| **S4.3b** In-place `UpdateLocal` number write (elide `drop_in_place`) + unified `Store/AssignLocal` | `e2a5cb2d` | unchanged from `ce1a085d` | `20261203T004254Z-t077-s43-insns-r2` | `0.9465×` (`0.9599×`) | `1.0148×` / `1.0207×` | `21,568 B` (`$472`) |
| **S4.3c** Outline `ToNumeric`/`Update` & `StoreLocal` slow mask; inline local primitive `CompareConst` | `90bc4211` | unchanged from `ce1a085d` | `20261203T004726Z-t077-s43-insns-r3` | **`0.9406×`** (`0.9596×`) | **`0.9850×` / `0.9955×`** | **`20,096 B` (`$456`)** |
| **Fuzz fix** Materialize unstable earlier operands before impure later operands (`binding-627`) | `abc14872` | **`0.7780×`** (`1,407.1M -> 1,094.7M`, −22.2%; 0 regr vs `f258f872`; `papaparse/csv` +0.55% ops vs `90bc4211`, net `0.9416×` vs `f258f872`) | `20261203T011053Z-t077-s4-final-disasm` | identical VM / disasm | identical VM / disasm | **`20,096 B` (`$456`)** |
| **Repair 1–5** Mask-width constant (`df118a31`), single left-to-right flush helper for `Pop`/`StoreLocal`/all consumers (`70519145`), preserve caught TDZ in `CallLocal`/`CallGlobal` (`5dc87fca`), debug-only static ordering verifier (`23d7cfbe`), unified hot local `Binary`/`CompareJumpFalse`/inline numeric `Update` (`dcc0d1d7`) | `df118a31`–`dcc0d1d7` | unchanged on clean loops; `papaparse/csv` remains `0.9416×` vs `f258f872` (+0.55% vs `90bc4211`) | `20261203T041033Z-t077-s4-repair-insns` | **`0.9488×`** (`0.9597×`) | **`0.9851×` / `0.9978×`** | **`21,456 B` (`$456`)** |

Final 23-case strict `perf-counters` op-count ratios (`abc14872` vs `f258f872`, 0 regressions; `papaparse/csv` +0.55% ops vs `90bc4211`, net `0.9416×` vs `f258f872`): `big.js/arith` `0.5381`, `imaging-desaturate` `0.5455`, `array_dynamic_read` `0.7333`, `property_read` `0.7500`, `heterogeneous_property_read` `0.7500`, `matter-js/simulate` `0.7823`, `string_key_map_churn` `0.7866`, `capturing_closure_call` `0.8000`, `prototype_method_call` `0.8001`, `lodash/transform` `0.8108`, `polymorphic_call_site` `0.8364`, `meriyah/parse` `0.8587`, `graphlib/paths` `0.8746`, `immutable/persistent` `0.8748`, `plain_function_call` `0.8750`, `function_call_reordered` `0.8750`, `diff/compare` `0.8765`, `js-yaml/document` `0.9241`, `moment/dates` `0.9253`, `papaparse/csv` `0.9416`, `controlflow-recursive` `0.9667`, `recursive_call_tree` `0.9992`, `empty_loop` `1.0000`.

Repair-round retired-instruction deltas on the three regressed microbenchmarks (`20261203T032340Z-t077-s4-f4-baseline` `abc14872` → `20261203T041033Z-t077-s4-repair-insns` `dcc0d1d7`, ratios vs `f258f872`):
- `broad/local_read`: `1.0622×` → **`1.0063×`** (−5.26% insns; 3-block preview wall `1.106×` → **`1.0005×`**)
- `broad/global_read`: `1.1315×` → **`0.9452×`** (−16.46% insns; 3-block preview wall `1.105×` → **`0.7264×`**)
- `broad/top_level_function_call`: `1.0372×` → **`1.0096×`** (−2.66% insns; 3-block preview wall `1.068×` → **`1.0339×`**)
- `broad/empty_loop`: `0.9850×` → **`0.9851×`** (+0.02% insns; 3-block preview wall **`0.9905×`**)

### 9.2 §6 Final x86_64 Release Disassembly Audit (`20261203T041033Z-t077-s4-repair-insns`, `dcc0d1d7`)

| Check | `f258f872` Baseline | §6 Target | `dcc0d1d7` Final | Result |
| --- | ---: | ---: | ---: | --- |
| `Vm::dispatch::<false>` text size | 20,992 B | `<= 21,504 B` | **21,456 B** (+464 B, 48 B below ceiling) | PASS |
| `Vm::dispatch::<true>` text size | 21,808 B | — | **22,320 B** (+512 B) | PASS |
| Combined `dispatch::<false>` + `<true>` | 42,800 B | `<= 44,032 B` | **43,776 B** (256 B below ceiling) | PASS |
| `Vm::dispatch::<false>` stack frame (`subq`) | 456 B | `<= 456 B` | **456 B** (0 growth; `<true>` `488 B`) | PASS |
| `BinaryLocals` / `CompareLocalsJumpFalse` symbols | 5 | 0 | **0** | PASS |
| `broad/empty_loop` retired insns vs `f258f872` | 1.0000× | `<= 1.000×` | **0.9851×** (preview wall `0.9905×`) | PASS |
| `size_of::<RegInst>()` | 12 B | 12 B | **12 B** (compile-time assert) | PASS |

### 9.3 Three-Block iMac Preview (`20261203T041034Z-t077-s4-repair-preview`, `dcc0d1d7` vs `f258f872`, 0 `measurement_issues`)

Prior pre-repair preview `20261203T005028Z-t077-s4-preview` (`90bc4211`) had dev `0.9422×`, ext `0.9369×`, broad+sentinel `0.9585×`, selection `0.9453×`, with `local_read` `1.106×`, `global_read` `1.105×`, and `top_level_function_call` `1.068×`. Repaired head `dcc0d1d7` (no dedicated opcodes re-added):

| Lane | Cases | Candidate / `f258f872` | Base (`f258f872`) / NG | Candidate / NG |
| --- | ---: | ---: | ---: | ---: |
| **Development** | 10 | **`0.9481×`** | 2.1189× | **2.0090×** |
| **External** (JS3 `0.9766×`, Kraken `0.9221×`, SunSpider `0.9644×`) | 45 | **`0.9524×`** | 1.3728× | **1.3074×** |
| **Broad + Sentinel** (Broad `0.9576×`, Sentinel `0.9413×` 6/6 `<1`) | 31 | **`0.9544×`** | 1.5783× | **1.5064×** |
| **Equal-case selection portfolio** | 86 | **`0.9526×`** | 1.5183× | **1.4464×** |

All four open Stage 3 regressions remain recovered in `t077-s4-repair-preview`:
- `broad/plain_function_call`: **`0.9976×`** (`2.0804× NG`)
- `broad/function_call_reordered`: **`0.9808×`** (`2.0890× NG`)
- `broad/array_dynamic_read`: **`0.9129×`** (`1.1606× NG`)
- `external/kraken-1.1/imaging-desaturate`: **`0.678×`** (**`0.904× NG`**)

### 9.4 §8.2 Final Correctness Gates (All Verified at `dcc0d1d7`)

1. **Verifier extensions (`reg_lower/verify.rs`, `23d7cfbe`)**: gated under `#[cfg(any(debug_assertions, test))]` (zero release compile-time cost; internal compiler invariants enforced across debug, test, and stress builds). Statically checks register bounds, temp/local separation (`>= num_locals`), reserved flag-bit hygiene, jump/handler targets, 8-op `ASSIGN_DST` admissibility & local-slot eligibility (`!sloppy_global_fallback`, `!is_received_upvalue`), `written_ranges` coverage, `BindingPlan::validate`, and static emission-window ordering (`win_start..inst_pc` before a reachable `ASSIGN_DST` write contains only pure temp materializations and never writes/clears `dst`; runtime post-effect ordering inside VM handlers is explicitly documented as outside static checks). 4 negative `#[should_panic]` unit tests pass. PASS.
2. `./scripts/check.sh`: format, clippy (default / `agents` / `perf-counters`), `agents` (21/21) & `perf-counters` (12/12) tests, workspace tests (2,367 `qjs-runtime` tests), benchmark-tool tests, context & file-size checks, Test262 subset. PASS.
3. `./scripts/compare-qjs.sh` (default) and `QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh` (including S4.1b corpus + new repair fixtures `eval-order-deferred-pop-store.js`, `eval-order-matrix.js`, `tdz-call-catch.js`). PASS.
4. **Complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, release)**: **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG (`both_pass: 42,602`, `rust_pass_ng_nonpass: 70`); results unchanged from the `abc14872` entry in `docs/conformance/burndown.jsonl`. PASS.
5. `tasks/diagnostics/T077-s3a-depth-probe.py` debug & release vs `f258f872`: **28/28 pass**, 0 `stack-abort`, 0 lost depth (debug: `forEach` 853→858, `map` 830→835, `reduce` 862→866, `yield_star` 404→410; release: `forEach` 3990→4052, `map` 3911→3970, `reduce` 3911→3990, `yield_star` 3389→3691). PASS.
6. `tools.binding_fuzz.run` (8,000 seeds = 2,000 × 4 profiles, 6 modes vs `f258f872` & QuickJS-NG): `MATCH: 5256`, `PRE: 2742`, `FIXED: 2`, **0 REGR / 0 INCONS / 0 CHANGED / 0 crashes/timeouts**. PASS.
7. **Dual debug stress** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1` on `qjs-runtime`): **2,367/2,367 pass** without `QJS_FORCE_EVAL_EXPOSURE` and **2,367/2,367 pass** with `QJS_FORCE_EVAL_EXPOSURE=1`. PASS.
8. **0-warning release build** (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §6 x86_64 disassembly audit (`20261203T041033Z-t077-s4-repair-insns`). PASS.
9. **Reviewer repros & fuzzers (`dcc0d1d7` vs `f258f872` & QuickJS-NG)**: all 55 reviewer repro scripts (`m1..m9`, `ev/c1..c16`, `tl/*`, `many.js`, `tdzmany.js`) have 0 regressions (6 `H != B` fixes matching QuickJS-NG); `fuzz.py` (7,500 seeds: `0..5000` + `10000..12500`, including `11987`) has **0 real diffs** (`37/37` `H != B` match QuickJS-NG, fixing `f258f872`'s `E:undefined` TDZ bug); `fuzz2.py` (3,000 seeds: `0..3000`, including `1716`) has **0 real diffs** (`1/1` `H != B` seed `1716` matches QuickJS-NG). PASS.
