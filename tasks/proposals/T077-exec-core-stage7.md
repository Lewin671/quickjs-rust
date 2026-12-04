# T077 Execution-Core Stage 7: Contiguous-Primitive `Value` & Spill-Free `dispatch`, Dedicated Hot `RegOp` Specialization, and Streamlined Direct-Leaf Call/Return

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 7 fresh attribution](../diagnostics/T077-stage7-attribution/README.md). Landing order: **S7.1 → S7.2 → S7.3** (three independent, general, zero-`unsafe` structural mechanisms attacking the dominant per-op instruction overhead inside `dispatch::<false>`, the secondary indirect-jump sub-dispatch on multiplexed `Binary`/`CompareJumpFalse`, and the direct-leaf call/return trampoline + `'frame` reload tax — while eliminating both direct Stage 6 regressions and preserving `dispatch::<false> <= 21,504 B`, `subq <= 456`). Each sub-step is its own commit series, separately screened on the iMac for **both hardware instructions AND cycles** on targets and controls; any sub-step that does not beat `< 1.000` on both instructions and cycles on its targets (or regresses controls) is repaired or reverted, never kept blindly. No runtime code is written in this freeze commit.

---

## 1. Frozen Source Base, Baselines, and Stage Choice

- **Frozen source base (`main` HEAD)**: `cfd230f92f1c50e8d19afccf97b7866a38baebe5` (`cfd230f9`, merge of accepted Stage 6 runtime `22979fda`, binary SHA `69dc5ea42b5823bca842b6f72aff725fd38b69883a39242328c3f56636feb8f9`). Branch `agent/t077-exec-core-s7/agy` starts directly at `cfd230f9`.
- **Comparison baselines**:
  - **Stage 7 comparison endpoint**: `main` at **`cfd230f9`** (Stage 6 standing vs QuickJS-NG, formal 30-block `20261204T054210Z-t077-s6-formal-b30`: development **1.8999× NG**, external **1.2432× NG**, broad+sentinel **1.4551× NG**; held-out `20261204T054211Z-t077-s6-heldout` **0.9595×** vs `58a7a980`).
  - **Fixed rebuild baseline**: `6663738f` (`20261030T045926Z-core-rebuild-baseline`: dev 2.632× NG, ext 0.911× NG, selection 0.971× NG, sentinel 1.046× NG).
- **Attribution evidence**: Quiet iMac job `20261204T080922Z-t077-s7-main-profile` (`cfd230f9`, `58a7a980` 11-regression pairs/diffs, `quickjs-ng` profiles on 10 dev + 6 external cases, N→2N `op-micro-insns.json` on 11 `broad-micro` cases, and x86_64 disassemblies; **0 intruders**, `20,684` Rust dev samples, `10,412` NG dev samples) + deterministic `perf-counters` (`1,094.67M` dev ops), summarized in [T077-stage7-attribution](../diagnostics/T077-stage7-attribution/README.md).
- **Why S7.1 + S7.2 + S7.3 — and why Stage 7 moves from Tier-B tuning to safe-Rust structural `dispatch` work**:
  1. **S7.1 — Contiguous Primitive `Value` Tags (`0..=3`), Spill-Free Slot Stores, Dead Primitive Temp Clear Removal, `dispatch::<false>` Slimming, & `property_key_lease` Fix**:
     - Disassembly of `dispatch::<false>` (`01-_b0__.asm`, `20,960 B`, `subq $456`, `544 B` headroom) shows **158 stack spills to `-64(%rbp)/-56(%rbp)`** (`mem::replace` + `drop_value_fast`), **84 reloads of `active`**, **83 of `regs.ptr`**, **78 of `regs.len`**, **17 of `code.ptr`/`code.len`** (2 per dispatch iteration!), **`13× to_int32_number_slow`**, and a **5-way indirect jump table** inside `GetPropNamed` (`0x1000cdc0b`) plus a **4-pointer chase** (`realm -> RealmInner -> RealmState -> AtomDomain`) on every monomorphic hit.
     - Because `Value::BigInt(1)` and `Value::String(2)` sit between `Value::Number(0)` and `Value::Boolean(3)`/`Null(4)`/`Undefined(5)`, every overwrite of an `Undefined` temp slot misses `if let Value::Number` in `store_number_slot` and copies 16 bytes to `-64/-56(%rbp)` to run a two-range primitive check (`leal -3; cmpl $3; jb`). Grouping the 4 primitive variants at tags `0..=3` turns `is_primitive` into one `cmpb $4, (%dst)` **before** `mem::replace`, eliminating the 16-byte stack spill across all ~717M dev ops that write registers, shrinking `dispatch::<false>` by `>= 3.5 KiB` (to `<= 17,500 B`, `subq <= 360`), and un-spilling `code`/`regs`/`active`.
     - Removing `clear_primitive_slot` on dead numeric temp registers (`Binary`, `BinaryConst`, `GetProp`, `SetProp`, `Update`, `CompareJumpFalse`) eliminates the `clear_a`/`clear_b` checks and 2 `regs` bounds checks in `finish_num_bin_hot` (zero heap retention; `clear_written` clears every written slot on frame exit).
     - Marking `JsString::property_key_lease`'s fast hit path `#[inline(always)]` with a `#[cold] #[inline(never)]` miss helper eliminates Stage 6's `broad/property_dynamic_read` regression (`+2.25%` insns / `+12.4%` wall from LLVM de-inlining `property_key_lease`).
  2. **S7.2 — Dedicated Hot `RegOp` Specialization (Splitting Multiplexed `Binary` & `CompareJumpFalse` + Fast Non-Number `===`/`!==`)**:
     - `dispatch::<false>` currently has **27 indirect jumps (`jmpq *`)** because `Binary` (`193M` dev ops, `17.6%`) and `CompareJumpFalse`/`CompareConstJumpFalse` (`~160M` dev ops) execute a **2nd indirect jump table** (`eval_number_binary_code_into` / `0x1000d0758`) plus runtime `BOTH_LOCAL`/`assign_dst` decoding on every single op — driving `Binary(Add)` to **94 insns/op** vs NG's **54 insns** for 4 stack ops (`13.5`/op)!
     - Using the `>= 3.5 KiB` headroom freed by S7.1 (keeping final `dispatch::<false> <= 21,504 B`, `subq <= 456`), S7.2 lowers the hottest operators (`Add`, `Sub`, `Mul`, `AddConst`, `SubConst`, `CmpLtJumpFalse`, `CmpLeJumpFalse`, `CmpStrictEqJumpFalse`, `CmpStrictNotEqJumpFalse`, `CmpConstLtJumpFalse`, `CmpConstStrictEqJumpFalse`, `CmpConstStrictNotEqJumpFalse`) into dedicated `RegOp`s with direct `addsd`/`subsd`/`mulsd`/`ucomisd` and inline primitive/pointer `===`/`!==` (`Undefined`/`Null`/`Boolean`/`Object` `ptr_eq`/`String` `ptr_eq` + len/content fast check), attacking both `dispatch_loop_body` (`40.45%` mean, `+2,968 ms` vs NG) and `vm_ool_arith_cmp_unary` (`4.40%` mean, `try_compare_jump_false_general` `1.15%`, `try_binary_slow` `0.59%`, `Value::eq` `0.26%`).
  3. **S7.3 — Direct-Leaf Call/Return Streamlining, `CLEAN_SIMPLE` Fast `'frame` Re-Entry, & `try_fast_global_op` Slimming**:
     - `call_return_frame_setup` is **`9.12%` mean / `9.58%` pooled (`+1,974 ms` vs NG, 15.6× slower OOL)**; `broad/plain_function_call` retires **1,033 insns** per JS→JS call+return vs NG **497 insns** (`2.08×`), and `broad/method_call` **1,477 vs 652 insns** (`2.27×`).
     - Eliminating the `call_with_discard` / `call_resolved_with_discard` OOL trampoline hop before `try_fast_direct_leaf_call` (`222s + 210s` dev calls), re-unifying `classify_borrowed_received_upvalue` into `try_fast_call_local` (fixing Stage 6's `broad/many_locals_call` regression!), adding a compact `CLEAN_SIMPLE` `'frame` re-entry path skipping `is_root`/`root_env`/`REFERENCE_HOOKS`/`resolve_frame_bytecode_and_realm` cold checks, specializing `pop_header` `prefix[0]` `Value::Function` drop directly without 8-way `drop_value_cold`, and factoring `try_fast_global_op`'s duplicated `GlobalBindingCache` fast probe (`13,296 B -> <= 6,400 B`, `38.5%` of `bitops-bitwise-and`, `28.1%` of `math-partial-sums`) attacks both the #1/#2/#4/#5/#6 external NG gaps and the slowest dev cases (`immutable`, `lodash`, `moment`, `meriyah`, `js-yaml`).
  4. **Explicit `Value` representation contract & why `Value::Int32(i32)` and `unsafe` NaN-boxing / unified refcount header are NOT in Stage 7**:
     - **S7.1 `Value` layout change**: Only reorders existing enum variants inside `crates/qjs-runtime/src/value/mod.rs` so primitives are contiguous at `0..=3` (`Number(f64)`, `Boolean(bool)`, `Null`, `Undefined`) and heap `Rc` variants occupy `4..=11` (`String`, `Object`, `Array`, `Function`, `Map`, `Set`, `Proxy`, `BigInt`).
       - `size_of::<Value>() == 16` unchanged, zero `unsafe`, **0 match-site edits** across all `2,563` `Value::Number` and other `Value::*` match sites (verified: `std::mem::discriminant` is used only for `!=` in `inline_data.rs:1140,1829`, never ordered or cast).
       - **NaN / `-0` / overflow semantics**: 100% identical to `cfd230f9` (`Value::Number(f64)` unchanged; `NaN` comparisons, `-0.0` sign preservation, `Object.is`, bitwise `ToInt32`, and exact IEEE-754 arithmetic are untouched).
       - **GC tracing**: 100% identical (`GcVisitor::visit_value` still visits zero edges for tags `0..=3` and traces all `4..=11` heap variants identically).
     - **Why `Value::Int32(i32)` is deferred to `T077 S5`**: Adding `Int32` in safe Rust requires auditing all **2,563** `Value::Number` match sites, adds `+3–5 KiB` to `dispatch::<false>`, risks regressing `f64`-heavy workloads (`matter-js`, `audio-*`, `imaging-*`), yields zero reduction in `value_clone_drop` (`5.47%`), and would have to be ported a second time when `T077 S5` introduces the opaque `Value` facade.
     - **Why audited `unsafe` is excluded from Stage 7**: Standing rule prohibits `unsafe` without explicit lead authorization. As quantified in [Section 6.3 of the attribution](../diagnostics/T077-stage7-attribution/README.md#63-honest-boundary-for-the-lead-stage-7-safe-rust-vs-stage-8-audited-unsafe), after Stage 7 captures the remaining `~9–14%` safe-Rust structural headroom, closing the remaining `~1.45–1.52×` instruction gap will require lead approval of `T077 S5` (audited `unsafe` uniform-refcount `Value` + `Int32` + verifier-proven unchecked `regs`/`code` indexing, `~12–16%` dev).

- **Explicitly out of scope**: `unsafe` code, `Value::Int32(i32)`, global mutable state, RegExp `FirstMatcher` rewrite (`4.94%` incl, orthogonal future unit), parser/AST changes, or benchmark-shaped recognizers.

---

## 2. Exact Files in Scope, Deletions, and Changed Types/IR/Ops

### 2.1 Files in Scope (By Independent Sub-Step, in Landing Order S7.1 → S7.2 → S7.3)

| Sub-Step | Path | Stage 7 Responsibility |
|---|---|---|
| **S7.1** | `crates/qjs-runtime/src/value/mod.rs`, `value/js_string.rs`, `value/object/slot_reads.rs`, `bytecode/frame_bank.rs`, `bytecode/vm.rs`, `bytecode/vm/inline_data.rs`, `bytecode/vm/inline_props.rs`, `bytecode/vm_props.rs` | (1) Reorder `Value` enum variants so `Number`, `Boolean`, `Null`, `Undefined` are contiguous at `0..=3`; add `#[inline(always)] pub(crate) fn is_primitive(&self) -> bool`. (2) Rewrite `store_slot`, `store_number_slot`, `store_bool_slot`, `clear_slot`, `copy_value_into_slot`, `copy_reg_slot_fast` to check `dst.is_primitive()` (`cmpb $4`) **before** `mem::replace` + `#[cold] #[inline(never)] store_slot_drop_cold`, eliminating the 16-byte `-64/-56(%rbp)` stack spill on all primitive/temp writes. (3) Delete dead `clear_primitive_slot` writes on numeric temps in `finish_num_bin_hot` (`clear_a`/`clear_b`), `Binary`/`BinaryConst`, `GetProp`, `SetProp`, `Update`, and `CompareJumpFalse`/`CompareConstJumpFalse` numeric paths. (4) Move the `13×` inlined bitwise `to_int32_number_slow` cold paths inside `eval_number_binary_code_into` out-of-line (`#[cold] #[inline(never)]`) so `dispatch::<false>` shrinks `20,960 B -> <= 17,500 B` (`subq <= 360`) and un-spills `code`/`regs`/`active`. (5) Cache `domain = realm.atoms()` once at `'frame` entry in `dispatch` (eliminating the 4-pointer chase on every `GetPropNamed` hit) and replace the 5-way `Value` tag jump table in `load_shared_slot_by_id_into` with a `Number`-first / `is_primitive` branch. (6) Fix `broad/property_dynamic_read`: mark `JsString::property_key_lease` (and `intern_property_key_lease`) fast path `#[inline(always)]` with `#[cold] #[inline(never)] property_key_lease_miss`. |
| **S7.2** | `crates/qjs-runtime/src/bytecode/reg_code.rs`, `bytecode/reg_lower/operand_resolve.rs`, `bytecode/reg_lower/single_op.rs`, `bytecode/reg_lower/verify.rs`, `bytecode/reg_lower/tests.rs`, `bytecode/vm.rs`, `bytecode/vm/inline_data.rs`, `bytecode/vm/general_ops.rs`, `bytecode/vm_string_append.rs`, `bytecode/binding_boundaries_tests.rs` | (1) Add dedicated hot `RegOp`s emitted directly by `reg_lower` (preserving exact `inst.flags` encoding so slow paths share existing `op_binary`/`op_compare_jump_false` handlers with zero duplication): `Add`, `Sub`, `Mul`, `AddConst`, `SubConst`, `CmpLtJumpFalse`, `CmpLeJumpFalse`, `CmpStrictEqJumpFalse`, `CmpStrictNotEqJumpFalse`, `CmpConstLtJumpFalse`, `CmpConstStrictEqJumpFalse`, `CmpConstStrictNotEqJumpFalse` (12 new variants: 130 -> 142 of 256, `size_of::<RegInst>() == 12` unchanged). (2) In `dispatch::<false>`, execute `Add`/`Sub`/`Mul`/`AddConst`/`SubConst` with direct `addsd`/`subsd`/`mulsd` + spill-free `store_number_slot` (zero 2nd indirect jump, zero `clear_a`/`clear_b` branches). (3) Execute `CmpLtJumpFalse`/`CmpLeJumpFalse`/`CmpConstLtJumpFalse` with direct `ucomisd` (zero 2nd indirect jump). (4) Execute `CmpStrictEqJumpFalse`/`CmpStrictNotEqJumpFalse` (+ `Const`) with inline fast paths for `Number`, `Undefined`, `Null`, `Boolean`, `Object`/`Array`/`Function` (`ptr_eq`), and `String` (`JsString::ptr_eq` fast hit + `#[inline(never)]` content-compare helper on distinct-pointer same-len strings), keeping non-number `===`/`!==` inside `dispatch::<false>` without bouncing to `try_compare_jump_false_general` / `eval_non_number_compare_values`. (5) Update `verify_reg_code` to validate all 12 new `RegOp`s with identical bounds, flag-hygiene, and destination-ordering checks. |
| **S7.3** | `crates/qjs-runtime/src/bytecode/vm.rs`, `bytecode/vm_call.rs`, `bytecode/vm_call_fast.rs`, `bytecode/frame_bank.rs`, `bytecode/frame_stack.rs`, `bytecode/vm/frame_access.rs`, `bytecode/global_binding_cache.rs`, `bytecode/vm/inline_data.rs` | (1) Route `RegOp::Call` and `RegOp::CallResolved` direct-leaf hits straight from `dispatch::<false>` into `try_fast_direct_leaf_call` (bypassing the `call_with_discard` / `call_resolved_with_discard` OOL trampoline hop; those remain strictly the slow-path fallback on miss). (2) Fix `broad/many_locals_call`: inline `classify_borrowed_received_upvalue` back into `try_fast_call_local` / `push_borrowed_leaf_frame` (1 OOL hop instead of 3 nested `#[inline(never)]` hops). (3) Add a compact `CLEAN_SIMPLE` `'frame` re-entry path in `dispatch::<false>` when `top_idx > self.boundary_depth && (flags & CLEAN_SIMPLE) != 0`: skip `is_root`/`root_env`/`REFERENCE_HOOKS`/`resolve_frame_bytecode_and_realm` cold checks and resolve `bytecode` directly from `prefix[0]`. (4) In `FrameStorage::pop_header`, drop `Value::Function(f)` directly in `prefix[0]` without routing through 8-way `drop_value_cold`. (5) Slim `try_fast_global_op` (`13,296 B -> <= 6,400 B`) by factoring the duplicated `GlobalBindingCache` `Cell` fast-load/store helpers out of its 6 arms. |

### 2.2 Exact Deletions (Zero Dual Paths)

1. **S7.1 deletions**:
   - Two-range primitive checks and unconditional 16-byte `mem::replace` stack spills on primitive overwrites in `store_slot`/`store_number_slot`/`store_bool_slot`/`clear_slot`/`copy_value_into_slot`/`copy_reg_slot_fast`;
   - Dead `clear_primitive_slot` calls and `clear_a`/`clear_b` parameters/branches in `finish_num_bin_hot` (`vm.rs` + `inline_data.rs`), `GetProp`, `SetProp`, `Update`, and `CompareJumpFalse` numeric paths;
   - Inline copies of `to_int32_number_slow` cold paths inside `dispatch::<false>`;
   - Redundant per-hit 4-pointer `realm.atoms()` chase in `GetPropNamed` and the 5-way `Value` tag jump table in `load_shared_slot_by_id_into`.
2. **S7.2 deletions**:
   - Generic `RegOp::Binary` / `BinaryConst` / `CompareJumpFalse` / `CompareConstJumpFalse` emission for the 12 specialized operators (single lowering choice per operator — never emitting both);
   - Redundant slow-path bounces through `try_compare_jump_false_general` / `eval_non_number_compare_values` for primitive/pointer `===`/`!==`.
3. **S7.3 deletions**:
   - Double-trampoline call path (`dispatch` -> `call_with_discard`/`call_resolved_with_discard` -> `try_fast_direct_leaf_call`) on direct-leaf `Call`/`CallResolved`;
   - Separate `#[inline(never)] classify_borrowed_received_upvalue` hop in `vm_call_fast.rs`;
   - 8-way `drop_value_cold` dispatch for `prefix[0]` `Value::Function` in `pop_header`;
   - 6× duplicated inline `GlobalBindingCache` fast-probe expansions inside `try_fast_global_op`.

### 2.3 Changed Types / IR / Ops

- **`Value` enum**: `size_of::<Value>() == 16` unchanged; variants reordered so `Number=0`, `Boolean=1`, `Null=2`, `Undefined=3`, heap `Rc` variants `4..=11`. Zero `unsafe`.
- **`RegInst` / `RegOp` IR**: `size_of::<RegInst>() == 12` unchanged; `RegOp` adds 12 dedicated hot variants (`130 -> 142` of `256` `repr(u8)` slots). No new side tables, no flag-layout changes.
- **`FrameHeader` / `CacheData` / `GlobalBindingCache`**: Sizes unchanged (`64 B` / `<= 112 B` / unchanged).

---

## 3. Complete Invariant Matrix

| Surface | Invariant & Mechanical Proof |
|---|---|
| **Environment & binding model (`docs/design/env-model-rewrite.md`)** | Strictly slot-indexed locals + shared `BindingCell`s; zero name-keyed snapshots. All 12 new S7.2 `RegOp`s preserve identical `active.fast_read_*` / `fast_assign_*` guards and `verify_reg_code` static destination-ordering rules (`assign_dst_slot` covers `Add`/`Sub`/`Mul`/`AddConst`/`SubConst` identically to `Binary`/`BinaryConst`). |
| **Captured cells** | Any captured local operand in the 12 new `RegOp`s fails `fast_read_*`/`fast_assign_*` and delegates to the exact existing `try_binary_slow` / `try_compare_jump_false_general` / `op_binary` / `op_compare_jump_false` handlers. S7.3's re-unified `try_fast_call_local` keeps the exact `direct_readonly_upvalue_owner` + `BindingCell::with_value` borrow discipline (releasing cell borrow before pushing frame). |
| **`with` / direct-`eval` / `arguments`** | S7.1's dead primitive temp clear removal only affects expression temp registers (`>= num_locals`), never local slots or `arguments`-aliased slots. S7.2's new `RegOp`s gate on `active.fast_read_*`/`fast_assign_*` (cleared under `direct_eval_with_stack` / `with` / `arguments`). S7.3's `CLEAN_SIMPLE` `'frame` re-entry requires `(flags & CLEAN_SIMPLE) != 0 && top_idx > self.boundary_depth`, which excludes `with`, direct-`eval`, `arguments`, and root frames. |
| **Generators & async suspension (`SavedActiveStorage` & shared-stack callbacks)** | S7.3's `CLEAN_SIMPLE` `'frame` re-entry and direct `try_fast_direct_leaf_call` dispatch apply strictly to non-generator, non-async direct-leaf functions (`!func.is_generator && !func.is_async`). Leaving `Value::Number` in dead expression temp slots is 100% safe across generator `yield`/`await` suspension because `SavedActiveStorage` saves/restores `Value` slots verbatim and `Value::Number` holds zero `Rc` references. |
| **Exceptions & `finally`** | On any non-numeric or throwing operand (e.g., `Symbol` coercion, `BigInt` TypeError, getter, TDZ ReferenceError), all 12 new `RegOp`s exit cleanly without modifying `dst` and route through `handle_segment_miss` -> `op_binary` / `op_compare_jump_false` -> `raise_in_current_frame` / `unwind_to(boundary_depth)`, preserving `try`/`catch`/`finally` and `Error().stack` identically. |
| **Re-entrancy & stack depth (depth probe)** | S7.1 shrinks `dispatch::<false>` stack frame (`subq $456 -> <= 360` after S7.1; `<= 456` after S7.2/S7.3). S7.3 removes one OOL call frame (`call_with_discard` / `call_resolved_with_discard`) on direct-leaf calls and preserves `stack_policy.try_push_js_frame` / `pop_js_frame` on every call/return, guaranteeing `28/28` depth-probe pass and `0` lost depth vs `cfd230f9` in both debug and release. |
| **Runtime-drop teardown (`host.rs`, `gc.rs`)** | `Value` variant reordering preserves `GcVisitor::visit_value` and `teardown::clear_value` identically (primitives `0..=3` hold zero `Rc` edges; heap `4..=11` trace/defer identically). Dead numeric temp slots hold only `Value::Number` (zero `Rc`s) and are cleared on frame return (`clear_written`) and abrupt unwind (`unwind_to`). `JsString::property_key_lease` still stores only `WeakKeyLease`. |
| **`QJS_FORCE_EVAL_EXPOSURE`** | Under `QJS_FORCE_EVAL_EXPOSURE=1`, `finalize_direct_leaf_push_from_top` still forces a `ColdFrame` and clears `CLEAN_SIMPLE`, so S7.3's `CLEAN_SIMPLE` `'frame` re-entry is bypassed cleanly and every S7.2 `RegOp` routes captured/exposed locals through `BindingCell`s. |
| **IC invalidation (`docs/design/core-rebuild-objects.md`)** | Caching `domain = realm.atoms()` at `'frame` entry preserves the exact `store.domain().ptr_eq(domain)` + `layout_id == expected_id` check on every `GetPropNamed` hit (a frame's `realm` is immutable for the frame's lifetime, and `Bytecode::bind_ic_domain_for_*` still clears/clones cross-domain IC sites). `property_key_lease` still verifies `weak.upgrade()` + `key.belongs_to(domain)` and clears on COW mutation. `QJS_VERIFY_IC=1` and `QJS_DISABLE_IC=1` remain fully active. |

---

## 4. Expected Payoff Estimates (Grounded in `main` `cfd230f9`)

> **Note:** All percentages below are planning estimates derived from the `cfd230f9` quiet iMac attribution (`20261204T080922Z-t077-s7-main-profile`) and `01-_b0__.asm` instruction counts. **Acceptance is by measurement only** (per-sub-step iMac insns+cycles screens, §5 disassembly checks, 3-block preview, and lead-run formal 30-block + held-out comparisons).

| Sub-Step | Measured Surface (`cfd230f9`) | Capture Est. | Expected Dev (10) | Expected Ext (45) | Expected Broad+Sent (31) | Key Cases & Regressions Recovered |
|---|---|---:|---:|---:|---:|---|
| **S7.1 — Contiguous-Primitive `Value`, Spill-Free Stores, Dead Temp Clears, `dispatch` Slimming, & `property_key_lease` Fix** | `~717M` dev ops/run writing registers (`158` `-64/-56(%rbp)` spills, `code`/`regs`/`active` dispatch spills, `clear_a`/`clear_b` checks, `GetPropNamed` 4-hop `domain` + 5-way tag switch) + `property_key_lease` OOL call | ~8–14 insns/op saved (`~6–10B` insns) | **−3.0% to −5.0%** | **−2.5% to −4.5%** | **−4.0% to −6.5%** | **Eliminates `broad/property_dynamic_read` (+12.9%)**; shrinks `dispatch::<false>` by `>= 3.5 KiB` & `subq <= 360`; speeds `property_read`, `array_write`, `big.js`, `matter-js`, `diff`, `moment`, `imaging-desaturate`, `audio-*`. |
| **S7.2 — Dedicated Hot `RegOp` Specialization (`Add`/`Sub`/`Mul` & `Cmp*JumpFalse` + Fast Non-Number `===`/`!==`)** | `193M` `Binary` + `~160M` `CompareJumpFalse` (`~32%` dev ops, 2nd indirect jump) + `vm_ool_arith_cmp_unary` (`4.40%` mean: `try_compare_jump_false_general` `1.15%`, `try_binary_slow` `0.59%`, `Value::eq` `0.26%`) | ~25–35 insns saved on `~250M` ops + ~40% of OOL cmp (`~10–12B` insns) | **−4.0% to −6.0%** | **−4.5% to −7.0%** | **−5.0% to −8.0%** | Cuts `Binary(Add)` `94 -> ~38` insns; speeds `local_read`, `branch_arithmetic`, `empty_loop`, `big.js`, `matter-js`, `lodash`, `meriyah`, `immutable`, `diff`, `js-yaml`, `hash-map`, `audio-fft`/`dft`, `imaging-desaturate`, `access-fannkuch`, `bitops-nsieve-bits`. |
| **S7.3 — Direct-Leaf Call/Return Streamlining, `CLEAN_SIMPLE` Fast `'frame` Re-Entry, & `try_fast_global_op` Slimming** | `call_return_frame_setup` (`9.58%` pooled, `28.8M` direct-leaf calls × `~1,033` insns) + `~3.5B` `'frame` reload insns + `try_fast_global_op` (`13.3 KiB`, `38.5%` `bitops-bitwise-and`, `28.1%` `math-partial-sums`) | ~200–280 insns saved per direct-leaf round-trip (`~6–8.5B` insns) | **−2.5% to −4.0%** | **−2.5% to −4.5%** | **−3.5% to −6.0%** | **Eliminates `broad/many_locals_call` (+3.9%)**; slashes `plain_function_call`, `method_call`, `controlflow-recursive`, `crypto-md5`/`sha1`, `bitops-bitwise-and`, `math-partial-sums`, `hash-map`, `immutable`, `lodash`, `moment`, `meriyah`, `js-yaml`. |
| **Total Stage 7 Projection (Multiplicative)** | **~65% direct `dispatch` + call + OOL cmp/global surface** | — | **−9.2% to −14.2%** (`0.858–0.908×`) | **−9.2% to −15.2%** (`0.848–0.908×`) | **−12.0% to −19.1%** (`0.809–0.880×`) | **Dev: `1.90× -> ~1.63–1.72× NG`**; **Ext: `1.24× -> ~1.05–1.13× NG`**; **Broad+Sent: `1.46× -> ~1.18–1.28× NG`**; **Held-out: `< 1.0`**; removes both direct Stage 6 regressions & recovers placement regressions. |

---

## 5. Mandatory x86_64 Release Disassembly Checks

Verified on the iMac against the canonical release binary (`nm` + `objdump -d`) after **each** sub-step (S7.1, S7.2, S7.3) and before formal timing:

| Check | `main` (`cfd230f9`) Baseline | Stage 7 Target | How Verified |
|---|---:|---:|---|
| `Vm::dispatch::<false>` text size | 20,960 B | **S7.1: `<= 17,500 B`**; **Final (S7.2/S7.3): `<= 21,504 B`** | `objdump -d` span |
| Combined `Vm::dispatch::<false>` + `<true>` | 43,184 B | **`<= 44,032 B`** | `objdump -d` sum |
| `Vm::dispatch::<false>` stack frame (`subq $N, %rsp`) | 456 B | **S7.1: `<= 360 B`**; **Final: `<= 456 B`** | Prologue `subq` |
| `-64(%rbp)`/`-56(%rbp)` `Value` overwrite spills in `dispatch::<false>` | 158 refs | **`<= 30` refs** (after S7.1 contiguous-primitive `store_slot`) | `objdump -d` grep |
| `to_int32_number_slow` calls in `dispatch::<false>` | 13 | **`<= 2`** (moved out of line in S7.1) | `objdump -d` grep |
| `JsString::property_key_lease` fast path in `own_data_property_read_string` | OOL call (`272 B`) | **Inlined** (0 OOL calls on cache hit; only `property_key_lease_miss` OOL) | `objdump -d` check |
| `try_fast_global_op` text size | 13,296 B | **`<= 6,400 B`** (after S7.3 factoring) | `objdump -d` span |
| `try_fast_call_local` + `push_borrowed_leaf_frame` hop count | 3 nested `#[inline(never)]` | **`<= 2`** (`classify_borrowed_received_upvalue` inlined) | `objdump -d` check |
| `broad/local_read` incremental insns/iter vs `cfd230f9` | 321.2 insns/it | **`<= 240` insns/it** (after S7.2 dedicated `Add`) | iMac screen |
| `broad/empty_loop` retired insns & cycles vs `cfd230f9` | 133.1 insns/it | **`<= 0.90×` insns, `<= 0.95×` cycles** (after S7.2 `CmpLtJumpFalse`) | iMac screen |
| `size_of::<Value>()`, `RegInst`, `FrameHeader`, `CacheData` | 16 / 12 / 64 / `<= 112` B | **Unchanged** (compile-time `const _: ()` asserts) | Build assert |

---

## 6. Per-Sub-Step iMac Screen Protocol (Instructions AND Cycles Required)

Every Stage 7 sub-step (S7.1, S7.2, S7.3) is screened on the quiet iMac (`scripts/imac-bench.sh run --timing`) with **7 alternating pairs** measuring **BOTH hardware instructions AND cycles** (plus wall context) against the immediately preceding step AND `cfd230f9`:

- **S7.1 Screen Cases**:
  - *Targeted*: `dev/matter-js/simulate`, `dev/moment/dates`, `dev/diff/compare`, `dev/meriyah/parse`, `dev/big.js/arith`, `broad/property_dynamic_read`, `broad/property_read`, `broad/property_write`, `broad/array_write`, `broad/local_read`, `external/kraken-1.1/imaging-desaturate`, `external/kraken-1.1/audio-fft`.
  - *Unaffected controls (must stay `<= 1.005×` insns and within noise on cycles)*: `broad/empty_loop`, `broad/string_slice`, `external/sunspider-1.0/controlflow-recursive`, `dev/papaparse/csv`.
- **S7.2 Screen Cases**:
  - *Targeted*: `dev/big.js/arith`, `dev/matter-js/simulate`, `dev/lodash/transform`, `dev/meriyah/parse`, `dev/immutable/persistent`, `dev/diff/compare`, `dev/js-yaml/document`, `broad/empty_loop`, `broad/local_read`, `broad/branch_arithmetic`, `broad/array_write`, `external/kraken-1.1/imaging-desaturate`, `external/kraken-1.1/audio-fft`, `external/kraken-1.1/audio-dft`, `external/sunspider-1.0/access-fannkuch`, `external/sunspider-1.0/bitops-nsieve-bits`, `external/jetstream3-js-subset/hash-map`.
  - *Unaffected controls*: `broad/string_slice`, `broad/object_allocation`, `broad/array_allocation`, `broad/property_dynamic_read`.
- **S7.3 Screen Cases**:
  - *Targeted*: `dev/immutable/persistent`, `dev/lodash/transform`, `dev/moment/dates`, `dev/meriyah/parse`, `dev/js-yaml/document`, `dev/graphlib/paths`, `broad/plain_function_call`, `broad/method_call`, `broad/many_locals_call`, `sentinel/recursive_call_tree`, `external/sunspider-1.0/controlflow-recursive`, `external/sunspider-1.0/crypto-md5`, `external/sunspider-1.0/crypto-sha1`, `external/sunspider-1.0/bitops-bitwise-and`, `external/sunspider-1.0/math-partial-sums`, `external/jetstream3-js-subset/hash-map`.
  - *Unaffected controls*: `dev/big.js/arith`, `broad/empty_loop`, `broad/property_read`, `broad/array_write`.

**Gate**: A sub-step passes only if its targeted-case geomean is **`< 1.000` on BOTH instructions AND cycles**, unaffected controls show no real regression, and §5 disassembly checks pass. Otherwise repair once or revert that sub-step before proceeding.

---

## 7. Risks & Mitigations

| Risk | Mitigation |
|---|---|
| **S7.1: Removing `clear_primitive_slot` leaves a stale `Value::Number` where a debug assert or poisoning check expects `Undefined`** | Only remove `clear_primitive_slot` on expression temp registers (`>= num_locals`) that were already proven `Value::Number` (zero `Rc`s). `clear_written` still resets every written slot in `written_ranges` to `Undefined` on frame return, and `store_into_undefined_slot` is used exclusively on fresh callee frames. Verify with `QJS_POISON_RELEASED_SCOPES=1` across full test suite + fuzzers. |
| **S7.1: `Value` variant reordering subtly alters niche layout of `Option<Value>` or `ValueSlots`** | Keep compile-time `const _: ()` asserts on `size_of::<Value>() == 16`, `size_of::<NamedStore>() == 64`, `size_of::<FrameHeader>() == 64`, and `size_of::<CacheData>() <= 112`. Inspect `01-_b0__.asm` to verify `cmpb $4, (%dst)` and `-64/-56(%rbp)` spill elimination. |
| **S7.2: New dedicated `RegOp`s blow past the `21,504 B` / `subq $456` budget in `dispatch::<false>` or regress L1i/IPC** | S7.1 MUST land first and prove `dispatch::<false> <= 17,500 B` (`subq <= 360`) before S7.2 adds any new `RegOp` arm. Keep S7.2 slow paths strictly out-of-line (sharing `op_binary`/`op_compare_jump_false` via `handle_segment_miss`), and check both size and cycles after S7.2. If all 12 ops exceed `21,504 B`, drop the lowest-frequency `Const` variants (`SubConst`/`CmpLe`) to stay inside budget. |
| **S7.2: Inline `StrictEq`/`StrictNotEq` mishandles `-0.0 === +0.0`, `NaN === NaN`, or distinct-pointer equal `JsString`s** | IEEE-754 `f64 == f64` (`ucomisd`) already returns `true` for `-0.0 === +0.0` and `false` for `NaN === NaN`; distinct-pointer `JsString`s call `#[inline(never)]` `JsString::eq` (never assuming pointer inequality implies string inequality); `BigInt` falls back to `try_compare_jump_false_general`. Cover with unit tests + `cmpmatrix*.js` + Test262 + fuzzers. |
| **S7.3: `CLEAN_SIMPLE` `'frame` re-entry bypasses `REFERENCE_HOOKS`, `root_env`, or `QJS_FORCE_EVAL_EXPOSURE`** | Gate strictly on `top_idx > self.boundary_depth && (flags & (CLEAN_SIMPLE | REFERENCE_HOOKS)) == CLEAN_SIMPLE && !self.active.has_binding_scope()` (preserving `debug_assert!` of `verify_binding_authority()`). Test under dual debug stress (`QJS_FORCE_EVAL_EXPOSURE=1` and `0`) and all Stage 4–6 reviewer fuzzers. |
| **S7.3: Direct `Call`/`CallResolved` -> `try_fast_direct_leaf_call` changes `this` coercion or `eval`/native dispatch** | Only enter `try_fast_direct_leaf_call` when `matches!(&regs[callee], Value::Function(f) if f.native_entry.is_none())`; any non-eligible/bound/class/generator/async/native callee returns `Ok(None)` and falls straight into `call_with_discard` / `call_resolved_with_discard` untouched. |

---

## 8. Sub-Step Landing Sequence (Each Compiling, `check-touched`-Green, Separately Screened)

1. **S7.1 — Contiguous-Primitive `Value`, Spill-Free Slot Stores, Dead Primitive Temp Clear Removal, `dispatch` Slimming, & `property_key_lease` Fix**:
   - Reorder `Value` enum variants (`Number`, `Boolean`, `Null`, `Undefined` at `0..=3`), rewrite `store_slot`/`store_number_slot`/`store_bool_slot`/`clear_slot`/`copy_*` with `dst.is_primitive()` before `mem::replace` + `store_slot_drop_cold`, remove dead `clear_primitive_slot` calls in numeric/array hot paths, outline `13× to_int32_number_slow` cold paths, cache `domain` at `'frame` entry & simplify `load_shared_slot_by_id_into`, and make `JsString::property_key_lease` fast path `#[inline(always)]` with OOL miss helper.
   - Add focused tests: primitive/heap overwrite & refcount drop accounting, `QJS_POISON_RELEASED_SCOPES=1` across numeric/array loops and exceptions, cross-realm `GetPropNamed` IC invalidation, and `property_key_lease` COW invalidation.
   - *Gate*: §5 disasm check (`dispatch::<false> <= 17,500 B`, `subq <= 360`, `-64/-56(%rbp)` spills `<= 30`, `property_key_lease` inlined), §6 S7.1 iMac insns+cycles screen (verify `broad/property_dynamic_read` recovers `<= 0.98×` insns and `<= 0.92×` wall vs `cfd230f9`).
2. **S7.2 — Dedicated Hot `RegOp` Specialization**:
   - Add the 12 dedicated hot `RegOp`s in `reg_code.rs`, emit them in `reg_lower/{operand_resolve,single_op}.rs`, verify them in `reg_lower/verify.rs`, implement direct `dispatch::<false>` arms (including inline primitive/pointer/string `===`/`!==`), and wire `handle_segment_miss` to existing `op_binary`/`op_compare_jump_false`.
   - Add focused tests: `-0.0 === +0.0`, `NaN === NaN`, distinct-pointer equal strings (`"ab"` vs `"a" + "b"`), `BigInt === Number`, `Symbol` add/sub `TypeError`, captured-local operands, `ASSIGN_DST` evaluation-order throw before write, and `verify_reg_code` tests for every new `RegOp`.
   - *Gate*: §5 disasm check (`dispatch::<false> <= 21,504 B`, `subq <= 456`, `local_read <= 240` insns/it, `empty_loop <= 0.90×` insns), §6 S7.2 iMac insns+cycles screen.
3. **S7.3 — Direct-Leaf Call/Return Streamlining, `CLEAN_SIMPLE` Fast `'frame` Re-Entry, & `try_fast_global_op` Slimming**:
   - Bypass `call_with_discard`/`call_resolved_with_discard` on direct-leaf `Call`/`CallResolved`, re-unify `classify_borrowed_received_upvalue` into `try_fast_call_local`, add compact `CLEAN_SIMPLE` `'frame` re-entry, specialize `pop_header` `Value::Function` drop, and factor `try_fast_global_op` (`<= 6,400 B`).
   - Add focused tests: recursive `Call`/`CallResolved`/`CallLocal` with `QJS_POISON_RELEASED_SCOPES=1` & `QJS_FORCE_EVAL_EXPOSURE=1`, `new` construct returning primitive vs object, sloppy/strict `this`, lexical arrow `this`, generator/async interleaved with `CLEAN_SIMPLE` frames, and global `var`/`let` shadowing across realms.
   - *Gate*: `T077-s3a-depth-probe.py` debug & release vs `cfd230f9` (`28/28`, `0` lost depth), §5 disasm check (`try_fast_global_op <= 6,400 B`, `dispatch::<false> <= 21,504 B`, `subq <= 456`), §6 S7.3 iMac insns+cycles screen (verify `broad/many_locals_call` recovers `< 0.97×` cycles/wall).
4. **S7.4 — 3-block iMac preview (`t077-s7-preview` vs `cfd230f9`), at most 1 repair round if needed, full §9.2 correctness gates, & T077 resume update** (lead runs formal 30-block and held-out).

---

## 9. Case Inventories, Correctness Gates, Attempt Budget, and Aggregate Rule

### 9.1 Case Inventories

- **Development lane (10 cases, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External lane (45 cases, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad microbenchmark lane (25 cases, `benchmarks/manifest.json`)** & **Generic sentinel lane (6 cases, `benchmarks/generic-sentinels-manifest.json`)**: combined with development and external for the equal-case selection portfolio (86 public cases total).
- **Held-out lane (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 9.2 Correctness Gates (All Required Before Formal Timing)

1. **Verifiers**: `reg_lower/verify.rs` (debug/test, extended for all 12 new `RegOp`s), `QJS_VERIFY_BINDINGS=1`, `QJS_VERIFY_IC=1`, `QJS_POISON_RELEASED_SCOPES=1`.
2. **`./scripts/check.sh`**: format, clippy (default / `agents` / `perf-counters`), `agents` & `perf-counters` tests, full workspace tests (including all `runtime_drop` reclamation tests), benchmark-tool tests, context & file-size checks, Test262 subset.
3. **`./scripts/compare-qjs.sh`** (default) and **`QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh`**.
4. **Complete configured Test262 `--all --exact`** (`QJS_CLI_PROFILE=release QJS_AGENTS=1`): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; append to `docs/conformance/burndown.jsonl` if counts change.
5. **Depth probe**: `tasks/diagnostics/T077-s3a-depth-probe.py` debug & release against `cfd230f9`: **28/28 pass**, **0 `stack-abort`**, **0 lost depth**.
6. **Differential fuzzing** (all against `cfd230f9`, plus QuickJS-NG where supported):
   - `tools.binding_fuzz.run` (8,000 seeds = 2,000 × 4 profiles, 6 modes): **0 REGR / 0 INCONS / 0 CHANGED / 0 crashes/timeouts**.
   - Stage 4 reviewer corpus in `/Users/qingyingliu/Code/co-work-space/tmp/t077-s4-review/` (`callmatrix.js`, `cmpmatrix*.js`, `tdzmany.js`, `many.js`, `fuzz.py` 7,500 seeds, `fuzz2.py` 3,000 seeds): **0 diffs or crashes**.
   - Stage 5 reviewer fuzzers in `/Users/qingyingliu/Code/co-work-space/tmp/t077-s5-review/` (`fuzzcb.py` 5,000 release + 2,000 debug seeds, `recfuzz.py` 3,000 seeds): **0 diffs or crashes**.
   - Stage 6 reviewer fuzzers in `/Users/qingyingliu/Code/co-work-space/tmp/t077-s6-review/` (`fuzzic.py` 6,000 release + 2,000 debug seeds, `fuzzcall.py` 6,000 release + 2,000 debug seeds): **0 head-vs-base diffs or crashes**.
7. **Dual debug stress**: `cargo test -p qjs-runtime` with `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`, both **with** `QJS_FORCE_EVAL_EXPOSURE=1` and **without** it.
8. **0-warning release build** (`RUSTFLAGS="-D warnings" cargo build --release --workspace`) and §5 x86_64 release disassembly audit.

### 9.3 Aggregate Rule & Attempt Budget

- **Payoff stage rule**: Stage 7 is a **payoff stage**. Under the formal 30-block iMac protocol + held-out acceptance run by the lead, **all four formal aggregates** — **development geomean**, **external aggregate**, **equal-case selection portfolio**, and **held-out geomean** — must be **`< 1.0`** vs `main` (`cfd230f9`), with cumulative Rust/NG ratios also reported. Local per-case and RSS limits (1.10× case / 1.05× geomean) are diagnostic reports, not vetoes when all four overall aggregates improve.
- **Attempt budget**: **One implementation pass (S7.1 → S7.2 → S7.3) plus at most one repair round** if a sub-step screen, 3-block preview, disassembly gate, or lead review finds a localized regression or defect. If Stage 7 still fails to beat `cfd230f9` on all four formal aggregates, stop and source-revert to `cfd230f9` rather than retaining dual paths.

---

## Lead Amendments

Accepted by the lead with the following amendments (applies to implementation without rewriting §§1–9):

1. **Split S7.1 into two separately screened sub-steps**:
   - **S7.1a (representation)**: `Value` variant reorder (primitives at discriminants `0..=3`), `is_primitive()` store check before replace/drop, and dead primitive temp clear removal.
   - **S7.1b (dispatch slimming)**: outlining `to_int32_number_slow` and other cold paths, keeping `code`/`regs` out of spills, per-`'frame` `domain` caching, simpler `GetPropNamed` value load, and `property_key_lease` inline fix (`property_dynamic_read`).
   - Landing order: **S7.1a → S7.1b → S7.2 → S7.3**, each with its own §6 screen (instructions and cycles) and disassembly row.
2. **`Value` variant-order / discriminant audit** (completed before any reorder):
   - *Derives on `Value` & embedding types*: `Value` (`crates/qjs-runtime/src/value/mod.rs:63`) derives `Clone` only (manual `Debug` and `PartialEq`; no `Ord`, `PartialOrd`, `Eq`, `Hash`, `Serialize`, `Deserialize`). Embedding types (`CollectionKey`, `ValueSlots`, `Option<Value>`, `NamedPropertyCache`, `PendingCatch`, `CallOwner`, `AsyncGenerator`) never derive `Ord`/`PartialOrd`/`Hash` over `Value`; `CollectionKey::hash` uses an explicit manual `match` with fixed tags `0..=11`. Zero occurrences of `std::mem::Discriminant<Value>` in the workspace.
   - *`std::mem::discriminant`*: only two `Value` sites (`crates/qjs-runtime/src/bytecode/vm/inline_data.rs:1140, 1829`), both strictly `!=` comparisons (never hashed, ordered, or cast).
   - *`as u8` casts / range matches / sorting by kind / serialization*: none in `crates/` or `tests/` (`ValueKind` also has zero `as` casts and zero sorting; no `serde` dependency).
   - *Debug output & `perf-counters`*: `fmt::Debug for Value` (`value/mod.rs:92–112`) matches explicitly by variant name and is order-independent (`qjs-cli::format_value` uses `Debug` or `ValueKind`); `crates/qjs-runtime/src/diagnostics.rs` has zero `Value` variant/discriminant references.
   - *Layout / niche checks*: `Value` uses `#[repr(u8)]` with explicit discriminants (`Number = 0`, `Boolean = 1`, `Null = 2`, `Undefined = 3`, heap `4..=11`), backed by compile-time `const _: ()` assertions for `0..=3`, `size_of::<Value>() == 16`, `size_of::<Option<Value>>() == 16`, and `size_of::<ValueSlots>() == 32`, plus a unit test exercising `is_primitive()` on every variant.
3. **S7.2 late op-selection pass & frequency-driven op set**:
   - Emit specialized ops in a single late pass after operand resolution, destination targeting, and all other lowering so earlier passes, resolver, and liveness see only generic `Binary`/`BinaryConst`/`CompareJumpFalse`/`CompareConstJumpFalse`.
   - Each specialized arm executes only its fast case (Number/Number arith & compares; cheap identity cases for `===`/`!==`) and delegates everything else to the existing generic slow path (zero second generic implementation).
   - Verifier checks specialized op invariants; debug printers and disassemblers handle them.
   - Choose the op set from measured dev-lane dynamic frequency (exclude candidates `< ~1%` of dev ops) and fit inside the headroom S7.1 actually frees (`dispatch::<false> <= 21,504 B`, `subq <= 456`), reporting any omitted ops.
   - Add/extend a differential fuzzer covering arithmetic and comparison over mixed operand types (Number incl. `NaN`/`±0`/`±Infinity`, int-valued doubles, strings, booleans, `null`/`undefined`, objects with `valueOf`/`toString`/`Symbol.toPrimitive`, BigInt, Symbols) in every operand position (`reg/reg`, `reg/const`, `const/reg`), run against `cfd230f9` and QuickJS-NG.
4. **S7.3**: as proposed; `try_fast_global_op` factoring must not weaken any global-binding guard.
5. **`audio-beat-detection`**: wall-clock-coupled; report instruction counts only, never use as evidence for or against a sub-step.
6. **Screens & budgets**: every sub-step must beat `< 1.000` on both instructions and cycles on its targets without real control regressions, and keep `dispatch::<false> <= 21,504 B` and `subq <= 456`, or be repaired within the step or reverted.
7. **Preview & gates**: run one 3-block iMac preview (`t077-s7-preview` vs `cfd230f9`; development, external, and broad+sentinel all `< 1.0`), then full §9.2 gates including the Stage 4/5/6 reviewer fuzzers (`fuzzic.py`, `fuzzcall.py`) and the new arithmetic/comparison fuzzer. Never push to `origin`.

---

## 10. Implementation Receipts

Branch: `agent/t077-exec-core-s7/agy` (base `main` = `cfd230f9`, freeze = `79c2ecb7`, lead-amendment audit = `06bc7dc5`, final runtime commit = `8167d24a`). Never pushed to `origin`.

### 10.1 Sub-Step Commits & iMac Counter Screens (7 pairs each)

| Sub-Step | Commit | Status | iMac Screen Job | Targets vs prev (insns / cycles / wall) | Controls vs prev (insns / cycles / wall) | Cumulative Targets vs `cfd230f9` (insns / cycles / wall) |
|---|---|---|---|---|---|---|
| **Freeze & audit** | `79c2ecb7`, `06bc7dc5` | Kept | — | — | — | — |
| **S7.1a (representation)** | `b2cc24d5` | **Accepted** | `20261204T085203Z-t077-s71a-screen` | **0.9371× / 0.9084× / 0.9305×** | **0.9746× / 0.9583× / 0.9972×** | 0.9371× / 0.9084× / 0.9305× |
| **S7.1b (dispatch slimming)** | `0657e3d9` | **Accepted** | `20261204T090943Z-t077-s71b-screen` | **0.9680× / 0.9708× / 0.9223×** | 0.9858× / 1.0106× (micro noise) / 0.9741× | **0.9071× / 0.8376× / 0.8578×** |
| **S7.2 (late 7-op specialization)** | `df2c5be7` | **Accepted** | `20261204T093532Z-t077-s72-screen` | **0.9599× / 0.9849× / 0.9713×** | 0.9743× / 1.0143× (micro noise) / 0.9613× | **0.8837× / 0.8716× / 0.8674×** |
| **S7.3 (initial)** | `383e74eb` | **Failed gate** | `20261204T095931Z-t077-s73-screen` | 1.0004× / 1.0070× / 0.9777× | 1.0143× / 0.8973× / 1.0190× | 0.9295× / 0.9246× / 0.9246× |
| **S7.3 (repair)** | `f2144239` | **Failed gate** | `20261204T101640Z-t077-s73-r2-screen` | 0.9940× / 1.0131× / 0.9778× | 1.0039× / 0.9838× / 0.9915× | 0.9236× / 0.9104× / 0.9211× |
| **Revert S7.3** | `2ed9d7d5` | **Accepted** | `20261204T103143Z-t077-s7-preview` | Reverts `383e74eb`+`f2144239` (retains `#[cfg(any(debug_assertions, test))]` release warning fix on `specialized_binary_op_code`) | — | — |
| **S7.2 debug stack-depth fix** | `8167d24a` | **Accepted (final runtime)** | `20261204T104611Z-t077-s7-final-disasm` + `20261204T104920Z-t077-s7-preview` | Outlines 7 S7.2 helpers in debug builds (`#[cfg_attr(debug_assertions, inline(never))]` / `#[cfg_attr(not(debug_assertions), inline(always))]`) in `vm/inline_specialized.rs` | — | See §10.4 preview |

Why S7.3 was reverted per Amendment 6: `global_this` holds >64 built-in properties and is always in dictionary mode (`layout_id == 0`), so factoring `try_fast_global_op` pushed the hot global-var read/write path out-of-line (`bitops-bitwise-and` `+9.1%` insns / `+5.3%` wall, `math-partial-sums` `+6.4%` insns / `+5.9%` wall even after repair), and adding `CLEAN_SIMPLE` + `Call|CallResolved` handling to `dispatch::<false>` introduced extra `pc` register copies in the dispatch header (`empty_loop` `+0.84%–1.67%` insns, targets `1.0131×` cycles).

### 10.2 x86_64 Release Disassembly Table (iMac)

| Revision | Step | `dispatch::<false>` (B) | `subq` (B) | `panic_bounds_check` | Indirect `jmpq *` | `to_int32_number_slow` | `dispatch::<true>` (B) | Combined (B) |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| `cfd230f9` | `main` baseline | 20,960 | 456 | 88 | 27 | 13 | 22,224 | 43,184 |
| `b2cc24d5` | S7.1a | 20,256 | 456 | 85 | 20 | 13 | 20,912 | 41,168 |
| `0657e3d9` | S7.1b | 17,120 | 440 | 77 | 36 | 2 | 18,272 | 35,392 |
| `df2c5be7` / `2ed9d7d5` | S7.2 / Revert S7.3 | 20,112 | 440 | 97 | 13 | 2 | 21,072 | 41,184 |
| `383e74eb` | S7.3 initial (reverted) | 20,592 | 440 | 97 | 31 | 2 | 20,832 | 41,424 |
| `f2144239` | S7.3 repair (reverted) | 20,224 | 440 | 97 | 20 | 2 | 21,728 | 41,952 |
| **`8167d24a`** | **Final runtime** | **20,048** | **440** | **97** | **19** | **2** | **20,992** | **41,040** |

All accepted steps and final head satisfy `dispatch::<false> <= 21,504 B`, `subq <= 456`, and combined `<= 44,032 B`. In `0657e3d9`–`8167d24a`, `own_data_property_read_string` makes `0` inline calls to `property_key_lease` (`1` cold miss call to `property_key_lease_miss`).

### 10.3 S7.2 Measured Dev-Lane Dynamic Op Frequency & Final Op Set

Measured across all 10 development cases (`1,094,673,241` total executed dev ops). Emitted by one late op-selection pass `select_specialized_ops` in `reg_lower.rs` running strictly after `compute_written_ranges` (which asserts specialized ops are unreachable during earlier lowering) and before `verify_reg_code`.

**Selected 7 specialized ops (`>= ~1%` pooled or mean share; `139.00M` ops = `12.70%` pooled / `9.92%` mean):**

| Generic Form | Specialized `RegOp` | Dev Executions | Pooled % | Mean % | Max Case % |
|---|---|---:|---:|---:|---:|
| `CompareJumpFalse(Lt)` | `CmpLtJumpFalse` | 32,845,172 | 3.00% | 2.40% | 7.10% |
| `Binary(Mul)` | `Mul` | 26,956,778 | 2.46% | 1.26% | 11.12% |
| `Binary(Sub)` | `Sub` | 21,424,302 | 1.96% | 1.16% | 4.61% |
| `Binary(Add)` | `Add` | 19,633,949 | 1.79% | 1.28% | 5.74% |
| `BinaryConst(Add)` | `AddConst` | 18,379,077 | 1.68% | 1.23% | 5.66% |
| `CompareConstJumpFalse(StrictEq)` | `CmpConstStrictEqJumpFalse` | 10,498,833 | 0.96% | 1.30% | 6.10% |
| `BinaryConst(StrictEq)` | `StrictEqConst` | 9,263,987 | 0.85% | 1.29% | 4.39% |

**Omitted candidates (`< 1%` of dev ops):** `CompareJumpFalse(Gt)` (0.73%), `Binary(StrictEq)` (0.53%), `Binary(Lt)` (0.44%), `BinaryConst(Eq)` (0.31%), `CompareJumpFalse(Ge)` (0.28%), `BinaryConst(Sub)` (0.25%), `CompareConstJumpFalse(Lt)` (0.24%), `CompareConstJumpFalse(StrictNe)` (0.24%), `CompareJumpFalse(StrictNe)` (0.22%), `Binary(StrictNe)` (0.20%), `CompareJumpFalse(StrictEq)` (0.19%), `CompareConstJumpFalse(Eq)` (0.18%), `CompareConstJumpFalse(Ne)` (0.15%), `BinaryConst(BitwiseOr)` (0.15%), `CompareConstJumpFalse(Gt)` (0.14%), `Binary(Gt)` (0.14%), `BinaryConst(Rem)` (0.14%), `BinaryConst(Div)` (0.11%), `BinaryConst(StrictNe)` (0.11%), `CompareJumpFalse(Le)` (0.10%).

### 10.4 3-Block iMac Preview & RSS (`8167d24a` vs `cfd230f9`)

- **Final preview job**: **`20261204T104920Z-t077-s7-preview`** (`8167d24a`, binary SHA `aad5ce810b5551dc0fd18444ed0ef99bb68776077c11240aba9bbc77f1f8a57b` vs `cfd230f9`, `69dc5ea42b5823bca842b6f72aff725fd38b69883a39242328c3f56636feb8f9`; 3 blocks, `workers-4`). *(Earlier preview `20261204T103143Z-t077-s7-preview` on `2ed9d7d5` showed matching results: dev `0.9472×`, ext `0.9080×`, broad+sentinel `0.9102×`, portfolio `0.9133×`.)*
- **Dev-lane Max RSS** (`20261204T110046Z-t077-s7-final-rss2`, `8167d24a` vs `cfd230f9`): geomean **`1.0119×`** (range `0.9765×` `js-yaml` to `1.0537×` `immutable`).

| Lane | Cases | `cand / cfd230f9` | `cand / quickjs-ng` | Notes |
|---|---:|---:|---:|---|
| **Development** | 10 | **0.9514×** | **1.7977×** | 10/10 below `1.0` (`big.js` `0.8548×`, `matter-js` `0.8705×`, `js-yaml` `0.9639×`, `lodash` `0.9665×`, `meriyah` `0.9680×`, `moment` `0.9684×`, `diff` `0.9750×`, `papaparse` `0.9811×`, `immutable` `0.9813×`, `graphlib` `0.9960×`) |
| **External** | 45 | **0.9036×** | **1.1192×** | JetStream 3 `0.9147×` (`1.3182×` NG), **Kraken `0.8461×` (`0.8633×` NG)**, SunSpider `0.9339×` (`1.2473×` NG) |
| **Broad** | 25 | **0.9096×** | **1.2122×** | — |
| **Sentinel** | 6 | **0.9589×** | **1.9943×** | — |
| **Broad + Sentinel** | 31 | **0.9189×** | **1.3348×** | — |
| **Full Portfolio** | 86 | **0.9145×** | **1.2602×** | — |

**Status of the 11 Stage 6 regressions (`20261204T104920Z-t077-s7-preview`; `audio-beat-detection` from `20261204T104611Z-t077-s7-final-disasm`):**

| Case | `cand / cfd230f9` | `cand / quickjs-ng` | Notes |
|---|---:|---:|---|
| `broad/property_dynamic_read` | **0.7420×** | 0.8642× | Fixed by S7.1b `property_key_lease` inline fast path |
| `broad/many_locals_call` | **0.7952×** | 1.1000× | Recovered via S7.1/S7.2 slot & dispatch wins |
| `external/kraken-1.1/audio-beat-detection` | **0.8381× insns** `[0.8330, 0.8412]` | — | Wall/cycles excluded per Amendment 5; instruction count only |
| `broad/array_write` | **0.8039×** | 0.7680× | — |
| `external/kraken-1.1/imaging-desaturate` | **0.7468×** | 0.6439× | — |
| `external/sunspider-1.0/bitops-nsieve-bits` | **0.8548×** | 1.4905× | — |
| `external/kraken-1.1/audio-fft` | **0.7018×** | 0.7201× | — |
| `development/big.js/arith` | **0.8548×** | 1.0994× | — |
| `external/sunspider-1.0/access-fannkuch` | **0.8694×** | 0.6263× | — |
| `external/kraken-1.1/audio-dft` | **0.8302×** | 1.0760× | — |
| `broad/property_write` | **0.7931×** | 1.3972× | — |

### 10.5 Correctness Gates (All Run on Final Runtime `8167d24a`)

1. **`RUSTFLAGS="-D warnings" cargo build --release --workspace`**: **PASS** (0 warnings).
2. **`./scripts/check.sh`**: **PASS** (fmt, clippy default/`agents`/`perf-counters`, `agents` 21/21, `perf-counters` 12/12, full workspace tests incl. 2,386 `qjs-runtime` tests with `is_primitive_covers_every_value_variant` + slot-overwrite refcount drop accounting + S7.2 verifier/runtime tests, context, file-size, 5,176/5,176 Test262 subset).
3. **`./scripts/compare-qjs.sh`**: **PASS** (349/349 fixtures in debug `COMPARE_QJS_JOBS=4` and release `QJS_CLI_PROFILE=release`, both default and `QJS_DISABLE_IC=1`; note: running debug at default full-core parallelism can hit the 10s wall timeout on `named-property-iterative-release.js`, which runs in 3.75s single-threaded debug / 0.13s release).
4. **Complete configured Test262 `--all --exact`** (`QJS_CLI_PROFILE=release QJS_AGENTS=1` with `--features agents` binary): **PASS** (`42,672 / 42,672` pass, `0` fail, `0` timeout, `0` not-run, `0` actionable gaps vs QuickJS-NG; `both_pass: 42,602`, `rust_pass_quickjs_ng_nonpass: 70`; identical to `docs/conformance/burndown.jsonl`, so no redundant burndown entry added).
5. **Depth probe** (`tasks/diagnostics/T077-s3a-depth-probe.py` vs `cfd230f9`): **PASS** (**28/28**, 0 `stack-abort`, 0 lost depth; gained depth in both profiles: debug `forEach 893->900`, `map 868->875`, `reduce 903->908`, `yield_star 415->416`; release `yield_star 3950->3970`; all other 23 cases `4096 cap`).
6. **`tools.binding_fuzz.run`** (6 modes vs `cfd230f9` and QuickJS-NG): **PASS** (`8,000 / 8,000` seeds = `2,000 × 4` profiles; `MATCH: 5,258`, `PRE: 2,742`, `0` `CHANGED`, `0` mode failures).
7. **Dual debug stress** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1 cargo test -p qjs-runtime`): **PASS** (`2,386/2,386` without `QJS_FORCE_EVAL_EXPOSURE=1` and `2,386/2,386` with `QJS_FORCE_EVAL_EXPOSURE=1`).
8. **Stage 4/5/6 reviewer corpus & fuzzers** (vs `cfd230f9`): **PASS** — static corpus (`31/31` files rel+dbg, 0 diffs), Stage 4 `fuzz.py` (`7,500` seeds, 0 diffs), `fuzz2.py` (`3,000` seeds, 0 diffs), Stage 5 `fuzzcb.py` (`5,000` rel + `2,000` dbg seeds; 0 semantic diffs — seed `659` timed out identically in head and base, seed `3580` recursed +14 frames deeper before identical unwind), `recfuzz.py` (`3,000` seeds, 0 diffs), Stage 6 `fuzzic.py` (`6,000` rel + `2,000` dbg w/ `QJS_VERIFY_IC=1`, 0 diffs), `fuzzcall.py` (`6,000` rel + `2,000` dbg, 0 diffs).
9. **Stage 7 mixed-type arithmetic & comparison differential fuzzer** (`fuzz_arith_cmp.py` across `reg/reg`, `reg/const`, `const/reg` over `NaN`/`±0`/`±Infinity`/int-doubles/strings/booleans/`null`/`undefined`/`valueOf`/`toString`/`Symbol.toPrimitive`/BigInt/Symbols vs `cfd230f9` and QuickJS-NG): **PASS** (`6,000` rel + `2,000` dbg = `8,000` seeds, **`0` diffs vs `cfd230f9`**; `903` rel / `304` dbg pre-existing `head == base != NG` diffs from pre-existing `qjs-rust` relational `Symbol.toPrimitive` hint `'default'` vs `'number'` and QuickJS-NG's `-1n <= -2147483648` bug).
