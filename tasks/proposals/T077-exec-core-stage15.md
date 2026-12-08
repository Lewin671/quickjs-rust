# T077 Execution-Core Stage 15 Frozen Proposal: Static Local-Authority Elision + Out-of-Line Materializer Elimination (Design C)

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 15 attribution & design study](../diagnostics/T077-stage15-attribution/README.md) ([summary.json](../diagnostics/T077-stage15-attribution/summary.json)). **Analysis, design, and frozen proposal only; zero runtime code exists on this branch.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every figure, screen, gate, and projection below uses **retired instructions and wall time only**. **Held-out was never read, listed, run, profiled, or used for scope selection.**

---

## 1. Frozen Source Base, Chosen Design, and Exclusions

- **Frozen source base (`main` HEAD)**: `963d59b9baa066b064dd422ab049ced93d86faae` (`963d59b9`, Stage 14 merged at `d99523e8`, runtime `0348007d`).
- **Standing formal 30-block ratios vs QuickJS-NG** (`20261208T061709Z-t077-s14r2-formal`): Development **`1.306×`**, External **`0.932×`** (faster than NG); vs `da537c75`: Development `0.9691`, External `0.9712`, Broad+Sentinel `0.8161`, 86-case Portfolio `0.9119`; held-out (`20261208T061710Z-t077-s14r2-heldout`) wall `0.9985`, instructions `0.9766`.
- **Chosen design — Design C: Staged Combination of Static Local-Authority Elision (Design A) + Out-of-Line Materializer Elimination (Design B)**:
  - **Why Design C beats Designs A or B alone**:
    - Part A proved that `main` `963d59b9` has **two orthogonal structural bottlenecks** that hit disjoint halves of the benchmark portfolio:
      1. **Per-instruction `active_ref` reloads & `fast_local_flags` misses (Design A)**: `ALL_LOCALS_FAST_READ == 0` on **100.0%** of all 7 non-call benchmarks and **76.5%** of Development local checks (`82%–99.3%` in 8/10 cases), forcing 9–13 instructions and 3 memory loads per local operand, even though **`87.3%` of Dev10 (`484.3M / 554.6M`) and `100.0%` of 5/7 non-call cases are statically provable** at post-peephole lowering time. **Prototype 1-r2 (`782bcf0e`, `20261208T092549Z-t077-s15-proto1-r2`, zero new `unsafe`)** won **all 4 benchmark groups outright**: **Dev `0.9681i / 0.9754w`** (`10/10` win insns: `big.js 0.8593i/0.9111w`, `matter-js 0.9078i/0.9141w`), **Ext `0.9734i / 0.9755w`**, **Broad+Sent `0.8949i / 0.9414w`** (`local_read 0.6759i/0.7106w`, `empty_loop 0.7608i/0.8800w`, `property_read 0.8447i/0.9086w`, `property_write 0.9656i/0.9408w`), **Extra `0.9495i / 0.9557w`**, **40-case geomean `0.9441i / 0.9628w`**.
      2. **Fast-call materializers in real libraries (Design B)**: `4,722,478` materialization events (`8,917,789` materialized frames) per Dev10 run cost `~2,400–2,800` insns/event and dominate the four worst NG-gap workloads (`lodash 1.612×`, `immutable 1.700×`, `moment 1.511×`, `js-yaml 1.215×`). **Prototype 2 (`1f9eecb2`, `20261208T090421Z-t077-s15-proto2`)** won **Dev `0.9729i / 0.9810w`** (`lodash 0.8462i/0.8689w`, `immutable 0.9598i/0.9803w`, `js-yaml 0.9654i/0.9633w`, `graphlib 0.9845i`, `papaparse 0.9904i`, `moment 0.9918i`) *before* adding `Object.prototype.toString.call`, primitive `Instanceof`, or `fck=1/3/5` — and directly isolated two shortcuts to avoid in Stage 15 (cold-outline `try_fast_fn_proto_call` so normal calls pay `+0` insns; keep `ValueView::Number` strictly in `#[inline(never)]` helpers so `run_frame_dispatch::<false>` stays byte-identical).
    - Combining A + B targets **both** non-call/numeric code (`big.js`, `matter-js`, External, Broad) and call/library code (`lodash`, `immutable`, `moment`, `js-yaml`, `graphlib`, `meriyah`, `papaparse`), giving a wide expected margin on all four aggregates and on held-out.
- **Explicit exclusions**:
  - **No `RegOp::New` in-dispatch arm** (`207.9k` events / `3.6%` of materialized frames): requires adding a hot arm to `run_frame_dispatch::<false>` and a `CONSTRUCT` return-override check on every fast return; lower ROI and higher dispatch/unsafe risk than Design B's `+0 B` materializers (`66.8%` of materialized frames).
  - **No inline-assembly `pc` pinning for the `'seq`/`'branch` phi move**: Part A.1 proved the `movq %r12, %r8; movq %r8, %r12` round-trip comes from `RAGreedy` splitting `pc` across `target.is_backward_from(pc)` and is 0-cycle renamed on Skylake/Coffee Lake; Design A already eliminates `28–36` insns/iter on `local_read` (`-32.4%i / -28.9%w`) with zero new `unsafe`.
  - **No allocator / TLS pool redesign** (`meriyah 17.5%`, `papaparse 10.1%`, `diff 9.5%`): deferred to a dedicated memory-subsystem stage (Stage 16 candidate).
  - **No benchmark-shape recognizers, dual execution paths, or silent correctness fallbacks**: static flags prove binding/initialization soundness from `BindingPlan` + post-peephole CFG dataflow alone; all materializer eliminations handle general JS semantics and fall back to the single existing slow path on any exotic/callback case.

---

## 2. Ordered Sub-Steps, Scope, and Prototype-Backed Expected Gains

Execute strictly in order **S15.0 → S15.1 → S15.2 → S15.3 → S15.4**. Each sub-step is independently reviewable, passes the full test suite + `compare-qjs`, and is gated on its own 9-pair 40-case iMac screen before moving on.

### S15.0 — Out-of-Line Non-Numeric `Binary`/`Add`/`Compare` & Primitive `Instanceof` (`+0 B` Dispatch, `0` New `unsafe`)

- **Files**: `crates/qjs-runtime/src/operations.rs`, `crates/qjs-runtime/src/bytecode/vm/inline_data.rs`, `crates/qjs-runtime/src/bytecode/vm/inline_data_tests.rs`.
- **Changes**:
  1. **Captured non-number `Binary`/`Compare` fallback** (`~836k` events / `~1.64M` frames: `562.5k` `StrictNe` in `lodash`, `100k` `StrictEq` in `immutable`, `174k` `CompareJumpFalse` in `immutable`/`js-yaml`/`big.js`): add `read_operand_value_slow` + `try_binary_slow_non_number` in `inline_data.rs` so `try_binary_slow`, `try_binary_const_slow`, `try_compare_jump_false_general`, and `try_compare_const_jump_false_general` evaluate non-numeric captured operands via `eval_binary_without_env` / `eval_non_number_compare_inline` instead of bailing on `as_number() == None`.
  2. **Pure primitive `Add` string concatenation** (`155.6k` events / `319k` frames in `js-yaml`/`moment`/`graphlib`): handle `BinaryOp::Add` when `left.is_string() || right.is_string()` via `concat_primitives` inside `eval_binary_without_env`, while preserving `vm_string_append`'s unique-buffer reuse (in-place `std::mem::replace` when `dst == left_reg` and `left.is_unique()`, returning `false` for non-unique `dst == left_reg` and captured `lhs_local` so mirror-detaching reuse stays 100% intact).
  3. **Callback-free primitive `Instanceof`** (`~276k` events / `~384k` frames in `moment`): when `op == BinaryOp::Instanceof`, `left` is a primitive (`!Object && !Array && !Function && !Map && !Set && !Proxy`), and `right` is a plain `Function` whose prototype chain has no custom `Symbol.hasInstance` (checked via read-only realm/object guard), return `Some(Value::boolean(false))` without materializing.
- **Expected gain** (directly measured in Prototype 2 `1f9eecb2` + primitive `Instanceof`):
  - **Development (10)**: **`-2.5% to -3.8%`** (`lodash ~0.85i/0.87w`, `immutable ~0.96i/0.98w`, `js-yaml ~0.97i/0.96w`, `moment ~0.97i`, `graphlib ~0.985i`).
  - **External / Broad+Sentinel / Non-call 7**: **`~1.000`** (`run_frame_dispatch::<false>` byte-identical!).

### S15.1 — Static Local-Authority Elision (`FLAG_*_STATIC`, `0` New `unsafe`)

- **Files**: `crates/qjs-runtime/src/bytecode/{reg_code.rs,ir.rs,reg_lower.rs,reg_lower/tests.rs,vm.rs,vm/frame_access.rs,vm/dispatch.rs,vm/inline_data.rs,vm/inline_props.rs,vm/inline_specialized.rs}`, `crates/qjs-runtime/src/bytecode/vm_string_append.rs` (mask `FLAG_SPEC_BIN_STATIC` in existing unit test).
- **Changes**:
  1. Allocate 1 free bit in `RegInst.flags: u8` per hot opcode family (`FLAG_SPEC_BIN_STATIC = 0x10`, `FLAG_SPEC_CMP_STATIC = 0x01`, `FLAG_GET_NAMED_STATIC = 0x01`, `FLAG_SET_NAMED_STATIC = 0x10`, `FLAG_GET_PROP_STATIC = 0x04`, `FLAG_SET_PROP_STATIC = 0x10`, `FLAG_UPDATE_STATIC = 0x80`, `FLAG_LOCAL_OP_STATIC = 0x80`, `FLAG_SRC_STATIC = 0x02`), leaving existing `FLAG_*_LOCAL` bits untouched for slow/temp-clearing paths.
  2. Add post-peephole, post-`select_specialized_ops` `compute_reg_must_init` (`StoreLocal`/`StoreConstLocal`-only forward CFG dataflow directly over final `RegInst`s) and `stamp_static_local_flags` in `reg_lower.rs`, proving per-slot authority (`!global_scope && is_function_body && !direct_eval_code && !plan.dynamic_scope_tree`, excluding `sloppy_global_fallback`, `is_received_upvalue`, `this`, `realm_lexical_slots`, `cell_slots`, `arguments_slot`, `arguments_body_copy`, and `parameters.mapped_slots` when `arguments_slot.is_some()`).
  3. Route `self.direct_eval_with_stack() || self.runtime.binding_debug.forcing()` into `SLOW = true` in `vm.rs`, gate every static fast check with `!SLOW && (flags & FLAG_*_STATIC) != 0` (const-folded to 0 instructions in `<false>` and `false` in `<true>`), and verify every stamped site with 128-bit `debug_assert!(active.debug_fast_read_slot / debug_fast_assign_slot)`.
  4. **Layout guard for `sentinel/heterogeneous_property_read`**: Prototype 1-r2 cut `heterogeneous_property_read` instructions by `-9.57%` (`0.9043i`) while wall hit `1.1763w` from a Comet Lake 32 B JCC/DSB boundary in `GetPropNamed`. During S15.1 (or its single repair round if `heterogeneous_property_read > 1.010w`), inspect `objdump` of the `GetPropNamed` arm (or keep `FLAG_GET_NAMED_STATIC` out-of-line/trimmed if its inline branch triggers the JCC-cross-32B stall) so **all 7 non-call cases pass `<= 1.010` wall**.
- **Expected gain (incremental over S15.0, directly measured in Prototype 1-r2 `782bcf0e`)**:
  - **Development (10)**: **`-2.5% to -3.5%`** (`big.js ~0.86i/0.91w`, `matter-js ~0.91i/0.91w`, `10/10` win insns).
  - **External (45)**: **`-2.0% to -3.0%`** (`imaging-darkroom ~0.90i`, `spectral-norm ~0.93i`, `imaging-gaussian-blur ~0.95i`).
  - **Broad+Sentinel (31)**: **`-5.5% to -10.0%`** (`local_read ~0.68i/0.71w`, `empty_loop ~0.76i/0.88w`, `property_read ~0.84i/0.91w`, `branch_arithmetic ~0.87i/0.98w`, `property_write ~0.97i/0.94w`).

### S15.2 — Out-of-Line `Number` Prototype Lookup + Fast-Native `Function.prototype.call` & `Object.prototype.toString` (`+0 B` Dispatch, `0` New `unsafe`)

- **Files**: `crates/qjs-runtime/src/context/realm.rs`, `crates/qjs-runtime/src/bytecode/vm/inline_props.rs`, `crates/qjs-runtime/src/bytecode/vm_fast_native.rs`.
- **Changes**:
  1. Add `Realm::number_prototype_ref(&self) -> Option<&ObjectRef>` and handle `ValueView::Number(_)` strictly inside `#[inline(never)]` `try_fast_get_method_named` and `fast_get_named_non_object_into` (avoiding `#[inline(always)] fast_get_named_hot_into` so `run_frame_dispatch::<false>` stays byte-identical!). Eliminates `40.1k` `GetMethodNamed:Num.toString` (`76.7%` of `matter-js` materializations + `7k` in `js-yaml`) and `57k` `GetPropNamed:Num.*` (`papaparse`/`immutable`).
  2. In `vm_fast_native::eval_fast_native_in_place`: handle `NativeFunction::FunctionPrototypeCall` by forwarding `(args[0] or undefined, args[1..])` to any inner fast native (`hasOwnProperty`, `slice`, `NumberPrototypeToString`, etc.; reject nested `FunctionPrototypeCall`, bound, and class constructors).
  3. Add callback-free `NativeFunction::ObjectPrototypeToString` to `eval_fast_native_in_place` for `Undefined`, `Null`, and plain objects/arrays/functions/strings/numbers/booleans/dates/regexps when `Symbol.toStringTag` is absent on the receiver and its realm prototype chain (guarding prototype validity; falling back to slow `native_object_prototype_to_string` whenever a custom `@@toStringTag` or Proxy/exotic is present). Together with (2), keeps `Object.prototype.toString.call(x)` and `Object.prototype.hasOwnProperty.call(o, k)` 100% in-dispatch across `moment`, `lodash`, `js-yaml`, and `immutable`.
- **Expected gain (incremental over S15.1)**:
  - **Development (10)**: **`-1.0% to -2.0%`** (concentrated in `moment`, `lodash`, `js-yaml`, `papaparse`, `matter-js`).
  - **External / Broad+Sentinel / Non-call 7**: **`~1.000`** (`+0 B` in `run_frame_dispatch::<false>`).

### S15.3 — Cold-Outlined JS-Target `Function.prototype.call` in `FastCtx` (`+0 B` Dispatch, Audited `unsafe`)

- **Files**: `crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs`, `crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame_tests.rs`.
- **Changes**:
  1. Inside `FastCtx::try_fast_call_or_resolved` (only on the existing `(raw_kind & FAST_CALL_IN_DISPATCH) == 0` miss branch when `resolved == true`), dispatch `func.native == Some(NativeFunction::FunctionPrototypeCall) && func.bound.is_none()` to a dedicated **`#[cold] #[inline(never)] fn try_fast_fn_proto_call(...)`**.
  2. Because the hot path of `try_fast_call_or_resolved` is untouched (`+0` instructions on normal JS calls), this eliminates Prototype 2's `+1.8%–3.0%` regression on `broad/method_call`, `controlflow-recursive`, `capturing_closure_call`, and `function_call_two_args`, while keeping all `~900k+` JS-target `fn.call(thisArg, ...)` calls in `moment`, `js-yaml`, `lodash`, and `immutable` in-dispatch.
- **Expected gain (incremental over S15.2)**:
  - **Development (10)**: **`-0.8% to -1.8%`** (`moment`, `js-yaml`, `lodash`, `immutable`).
  - **External / Broad+Sentinel / Non-call 7**: **`~1.000`** (`+0 B` in `run_frame_dispatch::<false>`, `+0` hot insns in `try_fast_call_or_resolved`).

### S15.4 — In-Dispatch Admission Widening for `fck=1/3/5` (`has_dynamic_high_locals` & Non-Contiguous Params; Independently Revertible)

- **Files**: `crates/qjs-runtime/src/bytecode/{vm_call_fast.rs,vm/unchecked/fast_frame.rs,vm/unchecked/fast_frame_tests.rs}`.
- **Changes**:
  1. Widen `FAST_CALL_IN_DISPATCH` (`464.4k` events / `596.0k` frames in `meriyah` [`193.7k`], `immutable` [`158.6k`], `lodash` [`40.3k`], `graphlib` [`38.0k`], `diff` [`33.8k`]) to admit:
     - `tpl.has_dynamic_high_locals` callees by initializing their per-`FastFrame` `fast_actives[depth]` slot (already allocated per `FastFrame`, carrying the full 128-bit `local_init_mask`) and flushing full 128-bit `local_init_mask` if materialized to a `ColdFrame`;
     - `tpl.contiguous_param_base == NO_REG` callees via a `#[cold] #[inline(never)]` parameter-staging helper off the existing fast-call trampoline.
- **Expected gain (incremental over S15.3)**:
  - **Development (10)**: **`-0.8% to -1.8%`** (`meriyah`, `immutable`, `graphlib`, `diff`, `lodash`).
  - **External / Broad+Sentinel / Non-call 7**: **`~1.000` to `-0.5%`** (`+0 B` in `run_frame_dispatch::<false>`).

### Summary of Expected Stage 15 Value

| Sub-Step | `run_frame_dispatch` Delta | New `unsafe` | Dev (10) | External (45) | Broad+Sent (31) | Evidence Basis |
|---|---|---|---:|---:|---:|---|
| **S15.0** OOL non-num `Binary`/`Add`/`Compare` + prim `Instanceof` | **`+0 B`** | **0** | `-2.5% to -3.8%` | `~0.0%` | `~0.0%` | **Measured Proto 2** (`lodash -15.4%i`, `immutable -4.0%i`, `js-yaml -3.5%i`) + `moment` `276k` `Instanceof` |
| **S15.1** Static local-authority elision (`FLAG_*_STATIC`) | `<= +250 B` | **0** | `-2.5% to -3.5%` | `-2.0% to -3.0%` | `-5.5% to -10.0%` | **Measured Proto 1-r2** (`782bcf0e`: Dev `-2.5%w`, Ext `-2.5%w`, Broad13 `-5.9%w`, `local_read -28.9%w`, `big.js -8.9%w`, `matter-js -8.6%w`) |
| **S15.2** OOL `Number` proto + fast-native `call` & `Object.toString` | **`+0 B`** | **0** | `-1.0% to -2.0%` | `~0.0%` | `~0.0%` | Part A.3 (`912k` `moment` `call`, `40k` `matter-js`/`js-yaml` `Num.toString`, `57k` `Num.*`) |
| **S15.3** Cold-outlined JS `Function.prototype.call` in `FastCtx` | **`+0 B`** | `~40` lines | `-0.8% to -1.8%` | `~0.0%` | `~0.0%` | Proto 2 + cold-branch separation |
| **S15.4** Widen `FAST_CALL_IN_DISPATCH` (`fck=1/3/5`) | **`+0 B`** | `~30` lines | `-0.8% to -1.8%` | `-0.0% to -0.5%` | `~0.0%` | Part A.3 (`464k` ev / `596k` fr in `meriyah`/`immutable`/`graphlib`/`diff`/`lodash`) |
| **Cumulative Stage 15 Target** | **`<= +250 B`** | **`~70` lines** | **`-7.0% to -11.0%`** | **`-2.0% to -3.5%`** | **`-5.5% to -10.0%`** | Portfolio **`-4.5% to -7.5%`**; Dev vs NG **`~1.16–1.21×`**, Ext vs NG **`~0.90×`** |

---

## 3. Correctness and `unsafe` Review Plan

No correctness waiver or silent fallback.

### 3.1 Soundness Invariants (Static Authority & `unsafe` Surface)

1. **S15.1 static local-authority soundness (safe Rust, zero `unsafe`; Lead Amendments 1 & 2, updated per Lead Decision 2)**:
   - A `FLAG_*_STATIC` bit on final post-peephole, post-`select_specialized_ops` instruction `pc` asserts that **at that instruction**, local slot `s < 128` is initialized (`local_init_mask`) and its frame register is its sole runtime authority (`authoritative_slots`), with `local.mutable` and empty reference hooks verified for writes/updates.
   - **Core soundness invariant (segment-boundary mode exit, `vm.rs:560`)**:
     Runtime authority can leave a frame's register mid-frame **only** through two funnels, and **every release-build caller of both funnels is reached strictly from a segment-terminating opcode** (never from an inline fast arm inside `run_frame_dispatch::<false>`):
     1. **`Vm::ensure_upvalue_for_parent_slot` (`bytecode/vm_capture.rs:9`)** — clears `slot` from `active.authoritative_slots`, calls `recompute_fast_local_masks()`, installs a `binding_scope` if none is set, and sets `active.slow_flags |= SLOW_AUTHORITY | SLOW_SCOPES`. Exhaustive callers:
        - `vm_capture.rs:113` (`CaptureRoute::ParentLocal`) and `vm_capture.rs:119` (`CaptureRoute::ParentUpvalue`) inside `captured_upvalues_for_function_with_override`, called from:
          - `vm/rare_ops.rs:213` -> `RegOp::NewFunction` (segment-terminating; inline `try_fast_new_function` declines whenever `!tpl.bytecode.binding_plan.received.is_empty()`),
          - `vm_class_region.rs:136` (`build_class_state`, constructor) -> `RegOp::BeginClass` (`vm/rare_ops.rs:254`, segment-terminating),
          - `vm_class.rs:60` (methods), `vm_class.rs:155` (field initializers), `vm_class.rs:199` (static blocks), `vm_private.rs:191` (private methods/accessors), `vm_private.rs:247` (private field initializers) -> `RegOp::DefineClassElement` (`vm/rare_ops.rs:258`, segment-terminating).
        - `vm_class_region.rs:69` (`enter_class`, class name slot) -> `RegOp::NewClass` (`vm/rare_ops.rs:251`, segment-terminating).
        - `vm_scopes.rs:354` (`prepare_scope_cursor_at`), reached via `prepare_scope_cursor` / `prepare_scope_cursor_at` from:
          - `vm_call.rs:715` -> `RegOp::CallDirectEval` / `CallDirectEvalSpread` (segment-terminating),
          - `vm_scopes.rs:197` (`resolve_scope_binding`) and `vm_bindings.rs:1025` (`delete_ident`) -> `LoadIdentWith`, `StoreIdentWith`, `TypeofIdentWith`, `DeleteIdentWith`, `DeleteIdent` (all segment-terminating),
          - `vm_scopes.rs:262` (`select_binding_reference`) -> `ResolveIdentWith` / `BindingBoundary` (segment-terminating),
          - `vm_scopes.rs:404` (`closure_scope_cursor`) -> `NewFunction`, `BeginClass`, `DefineClassElement` (all segment-terminating).
        - Debug-only caller: `vm_binding_debug.rs:29` (`force_binding_exposure`, active only under `QJS_FORCE_EVAL_EXPOSURE=1`, which forces `SLOW = true`).
     2. **Dynamic-scope installation / binding-scope transitions** — `Vm::update_binding_scope` (`bytecode/vm_scopes.rs:37`, setting `SLOW_SCOPES` at `:147` and `SLOW_AUTHORITY` at `:149`), `RegOp::EnterWith` (`vm_with.rs:18`), and `set_direct_eval_with_stack` (`vm/frame_access.rs:780`):
        - `update_binding_scope` is called only by `vm_references.rs:32` (`run_binding_boundary`, reached only from segment-terminating `RegOp::BindingBoundary`, and only when `binding_scope` is already `Some` -> already in `SLOW = true`).
        - `EnterWith` is segment-terminating (and functions containing `with` or `dynamic_scope_tree` are also excluded at compile time); frames with `DIRECT_EVAL_WITH_STACK` enter `SLOW = true` directly.
     - Because every release-build promotion or dynamic-scope transition exits `run_frame_dispatch::<false>` first, the post-miss boundary check at `vm.rs:560` (`if !SLOW && self.active.slow_flags != 0 { if self.active.has_binding_scope() || self.active.authoritative_slots != authority_at_entry { return Ok(FrameExit::RefreshBindings); } ... }`) — together with the top-of-loop `must_slow` check at `vm.rs:412` on callee return — guarantees `<false>` always exits to `<true>` (where `!SLOW` folds to `false`) **before the next statically flagged instruction executes**.
   - **Compile-time stamping, `plan.cell_slots`, and load-time verification**:
     - **Function-level exclusion**: `is_function_body && !global_scope && !is_direct_eval_source && !contains_direct_eval && !contains_with && !plan.dynamic_scope_tree`.
     - **Per-slot exclusion**: excludes `sloppy_global_fallback`, `is_received_upvalue()`, `local.name == "this"` (derived constructor cell), `plan.realm_lexical_slots`, `plan.arguments_slot`, `plan.arguments_body_copy`, `plan.parameters.mapped_slots` (when `arguments_slot.is_some()`), and `plan.cell_slots`.
       **Explicit note on `plan.cell_slots`**: `plan.cell_slots` comes from `upvalue_resolver::resolve_upvalues` (see `upvalue_resolver.rs`, "Resolution scope"), which is a **frame-entry** plan covering only `Op::NewFunction` captures and is **not** the complete capture set (class methods, field initializers, static blocks, private methods/accessors, and class-name captures attach lazily on `NewClass` / `BeginClass` / `DefineClassElement`). Excluding `plan.cell_slots` is an **optimization** (avoiding pointless stamps on slots already boxed at frame entry), **not** the soundness argument.
     - **Final-instruction must-init dataflow** (`reg_lower/static_locals.rs::compute_reg_must_init`): forward bitwise-intersection dataflow over final `RegInst`s where only declaration `StoreLocal` / non-assign `StoreConstLocal` set bits, `ClearLocal` / `FreshIterationScope` clear their slots, `BindingBoundary` / `EnterTry` handlers / `EndFinally` conservatively meet with `never_cleared_entry = entry_init & !cleared_anywhere`, and `AbruptJump` clears `cleared_anywhere` (covering non-simple parameter `ClearLocal` and try-region `cleanup_slots`/`CatchScope::Clear`).
     - **Write & reference constraints**: assigning writes require `local.mutable == true`; `UpdateLocal` requires `!plan.references.dynamic && plan.references.sites.is_empty()`; `StoreLocal` / non-assign `StoreConstLocal` only receive `FLAG_LOCAL_OP_STATIC` when `s` is already in `must_init[pc]` (so `local_init_mask` needs no update).
     - **Load-time verifier check (Amendment 2)**: `VerifiedInsts::verify_with_static_proof` calls `verify_static_local_flags` in **both debug and release builds**, rejecting any unjustified `FLAG_*_STATIC` bit with `VerifyError::InvalidStaticLocalFlag { pc, slot }`. Because `verify_static_local_flags` reuses `compute_reg_must_init` and `check_inst_static_eligibility`, it catches post-stamping mutations, hand-crafted/corrupted bytecode, and flag-bit conflicts, rather than providing an independent proof of the stamping judgement itself.
     - **Runtime `SLOW` barrier**: `Vm::run_current_activation` (`vm.rs:380`) and `Vm::dispatch::<SLOW>` (`vm.rs:412`) route `has_binding_scope || REFERENCE_HOOKS || DIRECT_EVAL_WITH_STACK || binding_debug.forcing()` into `SLOW = true`. In release builds `binding_debug.forcing()` folds to `false`, reducing the release condition to `has_binding_scope || REFERENCE_HOOKS || DIRECT_EVAL_WITH_STACK` (and `has_binding_scope || REFERENCE_HOOKS` on non-eval/`with` frames).
   - **Exhaustive runtime-event soundness table (Amendment 1 + Lead Decision 2)** — every event that can move or inspect a local's authority mid-frame:

     | Runtime Event | Can it move a stamped slot `s`'s authority out of `regs[s]`? | Soundness Proof (Segment-Boundary Exit or Static Exclusion) |
     |---|---|---|
     | **Lazy capture via `ensure_upvalue_for_parent_slot` (`NewFunction`, `NewClass`, `BeginClass`, `DefineClassElement`, private methods/accessors, field initializers, static blocks)** | **Yes** (for class/private captures not in `plan.cell_slots`, or any slot promoted by `prepare_scope_cursor_at`) | Every release caller is reached strictly from a segment-terminating op (enumerated above). `ensure_upvalue_for_parent_slot` clears `authoritative_slots[s]`, sets `binding_scope`, and sets `SLOW_AUTHORITY \| SLOW_SCOPES`; the boundary check at `vm.rs:560` (and `must_slow` at `vm.rs:412` on `PushedFrame` return) exits `<false>` to `<true>` before the next statically flagged instruction runs. |
     | **`ActivationBorrow::ensure_mut` / dynamic scopes (`with`, direct `eval`, `update_binding_scope`)** | `ensure_mut` clears `FAST_CAPTURED_CELLS`; `with` / `eval` / `update_binding_scope` install dynamic scopes | Every release caller (`EnterWith`, `CallDirectEval*`, `BindingBoundary` -> `update_binding_scope`) is segment-terminating; `with`/`eval`/`dynamic_scope_tree` functions are also excluded from stamping, and `DIRECT_EVAL_WITH_STACK` / `has_binding_scope` route to `SLOW = true`. |
     | **Activation materialization (`materialize_frame_activation`)** | No | Allocates `ActivationContext` for call metadata (`this`, `new.target`, `home_object`) and routes `CallSlotRef::CONTEXT`; never mutates `authoritative_slots`, `local_upvalues`, or `local_init_mask`. |
     | **Binding-debug (`forcing`/`poisoning`) & reference hooks (`REFERENCE_HOOKS`)** | `forcing` promotes locals via `force_binding_exposure`; `poisoning` only runs inside `update_binding_scope` | `binding_debug.forcing()` (debug-only) and `REFERENCE_HOOKS` route to `SLOW = true` in `run_current_activation` and `dispatch::<SLOW>` (and `allow_fast_calls` disables in-dispatch calls when `forcing \|\| poison`); `update_binding_scope` requires `has_binding_scope() == true` -> `SLOW = true`. |
     | **Legacy `fn.arguments` / `fn.caller` & sloppy mapped `arguments`** | Legacy `Virtual::FunctionArguments`/`FunctionCaller` return `null`/`undefined` without mutating frames; sloppy `arguments` maps parameter slots | `plan.arguments_slot`, `plan.arguments_body_copy`, and all `plan.parameters.mapped_slots` (whenever `arguments_slot.is_some()`) are statically excluded from `read_eligible`/`assign_eligible`. |
     | **Generator & async suspend/resume (`vm_generator.rs`)** | `attach` runs `refresh_authoritative_slots`; `Resume::Throw`/`Return` jump to catch/finally | `Yield`/`Await`/`YieldDelegate` exit `run_frame_dispatch::<false>`. On resume, `refresh_authoritative_slots` recomputes `authoritative_slots` from `local_upvalues`, and `run_current_activation()` re-checks `SLOW` (`has_binding_scope()` is already set if any slot was promoted before suspend). `EnterTry` meets catch/finally with `never_cleared_entry`, soundly covering `Resume::Throw`/`Return`. |
     | **Exception handlers (`EnterTry`, `Catch`, `Finally`, `EndFinally`, `AbruptJump`, `cleanup_slots`)** | Unwinding runs `cleanup_slots` / `CatchScope::Clear` via `clear_local`, clearing `local_init_mask` bits | Every slot in `cleanup_slots` / `CatchScope::Clear` / `ClearLocal` / `FreshIterationScope` is recorded in `cleared_anywhere`; `EnterTry` catch/finally and `EndFinally` meet with `entry_init & !cleared_anywhere`, and `AbruptJump` clears `cleared_anywhere`. |
     | **`materialize_fast_frames`** | No | Runs strictly outside `enter_fast_segment`, flushing `fast_actives[i]` (`local_init_mask`, `authoritative_slots`, `fast_local_flags`) verbatim into `FrameHeader` without promoting any local out of its register. |
     | **Module live bindings, non-simple parameter `ClearLocal`, derived `this`** | Module live bindings and derived `this` live in cells; `ClearLocal` clears `local_init_mask` | Module live bindings require `!is_function_body` (statically excluded); derived `this` is excluded (`local.name == "this"`); non-simple param `ClearLocal` removes the param from `never_cleared_entry` and clears its dataflow bit at `ClearLocal`. |
   - **Debug-build enforcement**: `ActiveFrameCache::authority_changed_in_segment` (`#[cfg(debug_assertions)]`) is set in `ensure_upvalue_for_parent_slot`, `update_binding_scope`, `EnterWith`, and `set_direct_eval_with_stack(true)`, cleared at every segment boundary in `Vm::dispatch`, and asserted clear alongside 128-bit `debug_fast_read_slot(s)` / `debug_fast_assign_slot(s)` at every statically flagged arm.
2. **S15.0 / S15.2 semantic parity (safe Rust, zero `unsafe`)**:
   - `concat_primitives` preserves unique-buffer in-place string reuse (`vm_string_append` tests) and declines `Symbol` / `Object` operands.
   - Primitive `Instanceof` checks for absent/default `Symbol.hasInstance` on the RHS function and its prototype chain; any exotic/Proxy/custom `@@hasInstance` falls back to `eval_instanceof`.
   - `Object.prototype.toString` checks for absent `Symbol.toStringTag` across receiver + prototype chain and falls back to `native_object_prototype_to_string` on any custom tag, Proxy, or exotic object.
3. **S15.3 / S15.4 `unsafe` invariants & independent review**:
   - All new `unsafe` stays strictly inside `crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs` (keeping file size under `scripts/check-file-size.sh` limits) behind existing `FastCtx` branded APIs, obeying all 7 Stage 14 invariants (including Invariant 7: `fast_frames` and `registers` never reallocate inside `enter_fast_segment`).
   - `try_fast_fn_proto_call` drops all `&Function` borrows before moving `target_fn` from `regs_base.add(base_reg)` into `prefix0_ptr`, clears `regs_base.add(callee_reg)` (`Function.prototype.call`), handles `argc == 0` (`new_this = undefined`, `fwd_argc = 0`), enforces `is_fast_object_receiver` for sloppy targets using `this`, and preserves exact `js_frames` / `max_js_frames` parity.
   - **Independent review (different model)**: mandatory before merge to `main`, auditing (a) S15.1's static authority proof and `SLOW` mode routing, (b) S15.0/S15.2 semantic edge cases (`@@hasInstance`, `@@toStringTag`, string reuse, `Number.prototype` getters/mutated prototypes), and (c) S15.3/S15.4 `unsafe` diffs in `fast_frame.rs` alongside Miri output.

### 3.2 Mandatory Verification Matrix

1. **Per sub-step (S15.0–S15.4)**:
   - `./scripts/check-touched.sh --staged --explain`;
   - Focused unit tests for every new fast path and negative/fallback edge case:
     - S15.0: captured non-number `===`/`!==`/`==`/`!=`, self-aliased captured `x === x`, `vm_string_append` unique-buffer reuse + alias COW, `1 instanceof Fn`, `1 instanceof Proxy`, `1 instanceof CustomHasInstanceFn`, `1 instanceof NonCallable` (TypeError!);
     - S15.1: TDZ `let`/`const` before/after init, `try/catch/finally` TDZ, `for (let i...)` `FreshIterationScope`, mapped `arguments` + duplicate params, derived-class `this`, `with`/`eval` dynamic scopes, programmatic `binding_debug.forcing()`, slots `64..128`, dual debug stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` and `+ QJS_FORCE_EVAL_EXPOSURE=1`);
     - S15.2: mutated `Number.prototype.toString`, getter on `Number.prototype`, `Object.prototype.hasOwnProperty.call`, `Object.prototype.toString.call` with and without custom `Symbol.toStringTag` on object or prototype, `Function.prototype.call.call(...)` fallback;
     - S15.3: `fn.call()` (0 args), `fn.call(obj, a, b)` (strict & sloppy), `fn.call(null)` / `fn.call(1)` (sloppy boxing fallback vs strict primitive `this`), `fn.call` throwing inside a deep fast chain (`materialize_fast_frames` + `Error.prototype.stack` parity), `x = fn.call(x, ...)` aliasing, Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked`;
     - S15.4: `has_dynamic_high_locals` (`>32` locals with `let` TDZ in slot `>=32`) throwing/materializing mid-frame, non-contiguous parameter staging, Miri on `bytecode::vm::unchecked`.
2. **Pre-preview full verification**: Miri on `bytecode::vm::unchecked`, ASan release `./scripts/compare-qjs.sh` (`349/349`), dual debug binding/poisoning stress (`2,455+/2,455+ × 2`), debug & release recursion depth probe (`forEach/map/reduce/yield_star >= 1195/1158/1167/490`, release `4096`), differential fuzzer campaign (`>=` Stage 14 seed budget), release `./scripts/compare-qjs.sh` (`349/349`), full `./scripts/check.sh` (including `portable-value` and `agents`).
3. **Before formal acceptance**: complete configured Test262 `--exact --all` comparison (`42,611/42,611` + `289/289` `Atomics` with `QJS_AGENTS=1`) with zero gaps, zero lost passes, and no new exclusions.

---

## 4. x86_64 Codegen Proxy Gates (Stop for Repair or Lead Decision)

Measured via `objdump` on the iMac canonical x86_64 release binary (`ASM_SUMMARY` reported for every sub-step; baseline `963d59b9`: `Vm::dispatch::<false>` `4,048 B`, `run_frame_dispatch::<false>` `span = 14,766 B`, `insns = 3,461`, `subq = 152 B`, `rbp = 215`, `pbc = 0`):

- **S15.0, S15.2, S15.3, S15.4 (strictly out-of-line sub-steps)**:
  - `run_frame_dispatch::<false>` **byte-identical** (or `|delta_span| <= 32 B`, `delta_insns == 0`, `delta_rbp == 0`, `pbc == 0`) to the immediately preceding kept sub-step;
  - `Vm::dispatch::<false>` byte-identical (`4,048 B`), `Vm::dispatch::<true>` `delta <= +256 B`;
  - All 4 `FastCtx` trampolines keep **`pbc == 0`**; S15.3's `try_fast_call_or_resolved` hot path (`!is_fn_proto_call`) adds **`<= 4` instructions** (cold path outlined to `try_fast_fn_proto_call`).
- **S15.1 (static local-authority elision)**:
  - `run_frame_dispatch::<false>`: `span <= 15,200 B` (Prototype 1-r2 measured `14,958 B`), `subq <= 168 B` (measured `152 B`), `pbc == 0`, `regs_ptr` and `pc` strictly callee-saved (`%rbx` and `%r12`, zero spills of either inside `'dispatch`);
  - `Vm::dispatch::<false>` `span <= 4,160 B` (measured `4,048 B`), `Vm::dispatch::<true>` `delta <= +512 B` (measured `+32 B`);
  - Dynamic `-56(%rbp)` reloads eliminated on all 17 static-flagged hot arms.
- **Debug stack-frame gate**: debug `forEach/map/reduce/yield_star >= 1195/1158/1167/490`.

---

## 5. Stage Contract, Per-Sub-Step Gates, Attempt Budget, and Kill Criteria

- **Stage acceptance contract** (against `main` `963d59b9`):
  - **3-block preview** (before formal): Development, External, Broad+Sentinel, and 86-case Portfolio **all `< 1.000`** with `3/3` valid blocks and zero measurement issues.
  - **Formal 30-block + held-out** (run by the lead): Development, External, Broad+Sentinel, 86-case Portfolio, and held-out geomean **all `< 1.000`** under the formal precision/health protocol; report cumulative QuickJS-NG ratios and RSS.
- **Per-sub-step gates** (9-pair 40-case iMac screen vs the prior kept sub-step, and cumulatively vs `963d59b9`; governed by **Lead Amendment 3**):
  1. Target lane improves in **wall** (`< 1.000`; instructions alone do not carry a decision), and no lane's wall geomean is above `1.003` against the previous kept sub-step;
  2. **All 7 cases without calls (`broad/local_read`, `broad/property_read`, `sentinel/heterogeneous_property_read`, `broad/empty_loop`, `broad/global_read`, `broad/property_write`, `broad/branch_arithmetic`) MUST each be `<= 1.010` in wall against `963d59b9`**;
  3. All §4 and Lead Amendment 6 codegen proxy gates pass;
  4. Report all 10 Development cases individually and explain any case regressing `> 1%`.
- **Attempt budget**: **one implementation pass plus at most one repair round (`1 + 1`) per sub-step** (S15.0–S15.4).
- **Kill criteria**:
  - If **S15.0, S15.2, S15.3, or S15.4** fails its codegen gate, regresses any lane wall above `1.003` against the previous kept sub-step, fails to improve its target lane in wall, or pushes any of the 7 non-call cases above `1.010` wall against `963d59b9` after its single repair round, **`git revert` that sub-step** and continue with the remaining independent sub-steps (S15.3 and S15.4 are explicitly independent).
  - If **S15.1** fails the `<= 1.010` wall gate on `sentinel/heterogeneous_property_read` (or any other non-call case) on pass 1, its single repair round may change code placement (never adding alignment padding or benchmark-specific paths) to clear the layout stall. If S15.1 still violates any non-call `<= 1.010` wall gate after its single repair round, stop and report to the lead instead of waiving the gate.
  - If the 3-block preview of the combined retained sub-steps misses `< 1.000` on any of the four aggregates (Development, External, Broad+Sentinel, 86-case Portfolio), stop and report with the per-case data instead.

---

## 6. Lead Amendments (Approved atop `81312c6e`)

Recorded before any Stage 15 runtime commit:

1. **S15.1 soundness proof & targeted fuzzing**: Write down the complete soundness argument in §3.1 listing every runtime event that can move a local's authority out of its register mid-frame (`ensure_mut` installing dynamic scopes per `81b5d43d` / `FAST_CAPTURED_CELLS`, activation materialization, binding-debug and reference hooks, legacy `fn.arguments` / `fn.caller`, generator and async resume, exception handlers, `materialize_fast_frames`, and any others found). For each, prove either static exclusion by stamping conditions or forced exit from `<false>` dispatch before the next statically flagged instruction runs. Add tests triggering each event between two flagged reads of the same slot. Right after S15.1, run `binding_fuzz` and `fuzzs8` (debug, `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1`), at least 200 seeds each, and report divergences against `main`.
2. **Final-instruction dataflow & `VerifiedInsts` check**: Dataflow runs on final post-peephole instructions, and the bytecode verifier (`VerifiedInsts`) rechecks the must-init / static-flag property at load time (or in debug builds if expensive, explicitly documented) so a stamping bug becomes a verification failure rather than a wrong read.
3. **Wall-based sub-step decisions**: Held-out passed Stage 14 by a thin wall margin (`0.9985`), so instructions alone do not carry a decision. Keep a sub-step only if: (a) its target lane improves in wall, (b) no lane's wall geomean is above `1.003` against the previous kept sub-step, and (c) all 7 cases without calls are each `<= 1.010` wall against `963d59b9`. Otherwise run one repair round, then `git revert`. S15.0 and S15.2 must verify `proto2`'s broad/extra/external wall losses are gone.
4. **S15.2 semantic parity & `compare-qjs` fixtures**:
   - `Object.prototype.toString`: check `@@toStringTag` along the whole prototype chain; any accessor, Proxy, or exotic object on the chain falls back to the full native.
   - `Function.prototype.call` forwarding: preserve exact `this` semantics of the inner native, including primitive `this`, `null`, and `undefined` in sloppy and strict callers.
   - Add `compare-qjs` fixtures covering every one of these cases.
5. **S15.3 and S15.4 independence & `unsafe` discipline**: If S15.3 is reverted, still attempt S15.4. Each adds `unsafe` strictly inside `vm/unchecked/fast_frame.rs` with `// SAFETY:` comments, `debug_assert!`s, unit tests, and Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) before its screen, preserving Invariant 7.
6. **Codegen gates**:
   - S15.0, S15.2, S15.3, S15.4: `run_frame_dispatch::<false>` within `+64 B` of the previous kept sub-step, with **no new `(%rbp)` reloads**.
   - S15.1: `<= +250 B` as proposed; `regs_ptr` and `pc` stay callee-saved; `-0x38(%rbp)` `active_ref` reloads in the flagged arms go to `0`.
   - Report `ASM_SUMMARY` for every sub-step.
7. **Layout rule for `heterogeneous_property_read`**: A repair may change code placement, never add alignment padding or benchmark-specific paths. If the case stays `> 1.010` wall after the single repair, stop and report instead of waiving the gate.

### Lead Decision 1 (After S15.1 Amendment 7 Stop at `0c95c8fb`)

Decision: **Option C** in two steps (recorded before the next runtime commit):

1. **Restore `f00c41b6` plus `cold_if_fast`**: Revert `0c95c8fb` and reapply only the `cold_if_fast` branch weights (`28bc7a1d`) so `regs_ptr` stays callee-saved in `%rbx`, hoisted `-0x38(%rbp)` reloads in flagged arms stay `0`, and S15.1's stronger instruction ratios are retained. Screen the restored head to record its lanes and `ASM_SUMMARY`, then continue.
2. **S15.1b — branch-history-independent polymorphic IC scan (one pass plus one repair)**: The `heterogeneous_property_read` gate is **not waived**. Make the polymorphic scan in `CacheData::get_slow_into` independent of dynamic branch history (a branchless or unrolled fixed-width compare over the entry keys producing an index or a miss, with one branch for the miss, keeping entry count and eviction policy unchanged and adding no shape-count, property-name, or benchmark-visible special cases). Inspect `try_binary_slow` and give it the same treatment if it has the same branch-history-dependent scan shape.
   - **S15.1b gate**: `sentinel/heterogeneous_property_read <= 1.010` wall vs `963d59b9`; the other six non-call cases stay `<= 1.010` wall vs `963d59b9`; every lane stays at or below the restored head's wall; `regs_ptr` and `pc` stay callee-saved; `(%rbp)` refs `<= 253`; `pbc == 0`.
3. **Stop rule**: If S15.1b fails its gate after its single repair round, revert S15.1b only — **do not revert S15.1 and do not stop the stage**. Continue to S15.2, S15.3, and S15.4 under the existing gates, reporting the remaining `sentinel/heterogeneous_property_read` ratio with every screen, and recording in §7 that the lead authorized continuing with that gate knowingly failed (to be adjudicated by the Stage contract and held-out acceptance test).

### Lead Decision 2 (After Formal 30-Block + Held-Out Acceptance & Independent Review on `b7b3de56`)

Stage 15 passed the formal contract (30-block vs `963d59b9`: Development `0.9759` / `1.2731×` NG, External `0.9753` / `0.9091×` NG, Broad+Sentinel `0.9167`, 86-case Portfolio `0.9538`; held-out acceptance passed; `sentinel/heterogeneous_property_read` `1.1336` knowingly carried under Lead Decision 1). Independent review found zero semantic divergences, but identified a proof gap: `plan.cell_slots` is a frame-entry plan covering only `Op::NewFunction` captures and misses lazy class-body captures, so the real soundness guarantee is the `vm.rs:560` segment-boundary check across segment-terminating promotion callers. Before merge, with **no stamping or release-path codegen changes** (release `run_frame_dispatch::<false>` proven byte-identical to `b7b3de56` via `objdump` diff; no iMac runs):

1. Rewrite the soundness invariant in `reg_lower/static_locals.rs` and §3.1 with the full release caller enumeration of `ensure_upvalue_for_parent_slot` and dynamic-scope installation, the `vm.rs:560` segment-boundary guarantee, and an explicit note that `plan.cell_slots` (referencing `upvalue_resolver.rs` "Resolution scope") is a frame-entry optimization, not the soundness argument.
2. Add a `#[cfg(debug_assertions)]` in-segment promotion latch on `ActiveFrameCache`, set on promotion / dynamic-scope installation, cleared at segment boundaries, and asserted clear at every statically flagged local read/assign/update path.
3. Add sloppy & strict tests (and `compare-qjs` fixtures) promoting a slot between two statically flagged reads of that same slot (class method body, class field initializer, static block, private method/accessor, `with` / direct `eval`, and `NewFunction` control).
4. Fix the two smaller review wording points: clarify what `verify_static_local_flags` does/does not catch (removing "independent"), and document that in release builds `SLOW` reduces to `has_binding_scope || REFERENCE_HOOKS || DIRECT_EVAL_WITH_STACK` because `binding_debug.forcing()` is debug-only.

---

## 7. Implementation & Preview Receipts

### 7.1 Final Stage 15 Code Head & Net Scope

- **Branch**: `agent/t077-exec-core-s15/agy` atop `main` `963d59b9baa066b064dd422ab049ced93d86faae`.
- **Final code head**: `1875862b9b63ed2c5a7455f16d7976cfa5f93810` (tree-identical to kept S15.1 commit `cf040ba0`; net `crates/` diff vs `963d59b9`: 18 files, `+1,554/-254`, **zero new `unsafe`**).
- **Retained sub-steps**: **S15.1** (static local-authority elision with post-peephole must-init dataflow, load-time `VerifiedInsts` proof in debug & release, and `cold_if_fast` branch weights).
- **Reverted sub-steps** (each exercised `1 + 1` budget and reverted cleanly per Lead Amendment 3 / Lead Decision 1): **S15.0**, **S15.1b**, **S15.2**, **S15.3**, **S15.4**.
- **Lead Decision 1 record**: S15.1b (branch-history-independent polymorphic IC scan in `CacheData::get_slow_into`) failed its `<= 1.010` wall gate on `sentinel/heterogeneous_property_read` after `1 + 1` (`1.1488w` pass 1, `1.1569w` repair 1 despite `-2.04%` instructions to `0.8864i`) and was reverted (`4844565e`). Per Lead Decision 1's stop rule, **the lead authorized retaining S15.1 and continuing the stage with that single non-call gate (`sentinel/heterogeneous_property_read`) knowingly failed**, to be adjudicated by the Stage contract and the held-out acceptance test.

### 7.2 Sub-Step Screen & Codegen Ledger

All 9-pair 40-case iMac screens report `cand / base` geomeans (`i` = instructions, `w` = wall) and `run_frame_dispatch::<false>` x86_64 codegen (`ASM_SUMMARY` baseline at `963d59b9`: `Vm::dispatch::<false>` `4,048 B`, `run_frame_dispatch::<false>` `14,766 B`, `insns=3,461`, `subq=152 B`, `rbp=215`, `pbc=0`).

| Sub-step | Commit | Screen Job (Base) | Dev10 `i / w` | Ext14 `i / w` | Broad+Sent13 `i / w` | Extra3 `i / w` | `hetero_prop_read` `i / w` | `run_frame_dispatch::<false>` (`span / insns / subq / rbp / pbc`) | Outcome |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| S15.0 p1 | `51bd5cb1` | `20261208T100201Z-t077-s150-screen` (`963d59b9`) | `0.9712 / 0.9834` | `1.0023 / 0.9969` | `1.0018 / 1.0036` | `1.0001 / 1.0137` | `1.0000 / 1.0195` | `14,766 B / 3,461 / 152 / 215 / 0` | Repair |
| S15.0-r1 | `9036552e` | `20261208T102134Z-t077-s150-r1-screen` (`963d59b9`) | `0.9721 / 0.9854` | `1.0017 / 1.0011` | `1.0015 / 1.0041` | `1.0000 / 1.0150` | `1.0000 / 1.0048` (`global_read 1.0319w`) | `14,766 B / 3,461 / 152 / 215 / 0` | **Reverted** (`4fea6c6b`) |
| S15.1 p1 | `f00c41b6` | `20261208T110012Z-t077-s151-screen` (`963d59b9`) | `0.9670 / 0.9809` | `0.9730 / 0.9798` | `0.8932 / 0.9446` | `0.9466 / 0.9485` | `0.9128 / 1.2195` | `14,858 B / 3,470 / 152 / 253 / 0` | Repair |
| S15.1-r1 | `0c95c8fb` | `20261208T114058Z-t077-s151-r1-screen` (`963d59b9`) | `0.9746 / 0.9822` | `0.9808 / 0.9793` | `0.8884 / 0.9125` | `0.9531 / 0.9598` | `0.9187 / 1.1929` | `13,984 B / 3,310 / 168 / 289 / 0` (`regs_ptr` spilled) | Stop -> Lead Decision 1 |
| **S15.1 (kept)** | **`cf040ba0`** | **`20261208T120036Z-t077-s151-restored-screen` (`963d59b9`)** | **`0.9654 / 0.9733`** | **`0.9708 / 0.9668`** | **`0.8890 / 0.9224`** | **`0.9442 / 0.9293`** | **`0.9068 / 1.1440`** | **`14,858 B / 3,470 / 152 / 253 / 0`** (`%rbx`/`%r12`, 0 hoisted `-56(%rbp)`) | **KEPT** (Lead Decision 1) |
| S15.1b p1 | `dd74c51d` | `20261208T121913Z-t077-s151b-screen` (`963d59b9`) | `0.9667 / 0.9767` | `0.9709 / 0.9721` | `0.8908 / 0.9250` | `0.9448 / 0.9578` | `0.9237 / 1.1488` | `14,858 B / 3,470 / 152 / 253 / 0` | Repair |
| S15.1b-r1 | `e9094daa` | `20261208T123715Z-t077-s151b-r1-screen` (`963d59b9`) | `0.9666 / 0.9771` | `0.9705 / 0.9758` | `0.8874 / 0.9470` | `0.9442 / 0.9599` | `0.8864 / 1.1569` | `14,858 B / 3,470 / 152 / 253 / 0` | **Reverted** (`4844565e`) |
| S15.2 p1 | `2d363e89` | `20261208T130109Z-t077-s152-screen` (`4844565e`) | `0.9952 / 1.0017` | `1.0004 / 1.0022` | `1.0001 / 1.0080` | `1.0000 / 1.0035` | `1.0000 / 1.0210` (vs S15.1) | `14,864 B / 3,528 / 152 / 252 / 0` | Repair |
| S15.2-r1 | `f471dd0e` | `20261208T132020Z-t077-s152-r1-screen` (`4844565e`) | `0.9950 / 1.0056` | `1.0004 / 1.0052` | `0.9999 / 1.0152` | `1.0000 / 1.0124` | `1.0001 / 1.0706` (vs S15.1) | `14,864 B / 3,528 / 152 / 252 / 0` | **Reverted** (`c6450404`) |
| S15.3 p1 | `185c3552` | `20261208T134736Z-t077-s153-screen` (`c6450404`) | `0.9995 / 1.0032` | `0.9992 / 1.0140` | `0.9992 / 1.0363` | `0.9970 / 1.0040` | `1.0000 / 1.0748` (vs S15.1) | `14,880 B / 3,520 / 152 / 252 / 0` | Repair |
| S15.3-r1 | `520d20bf` | `20261208T140544Z-t077-s153-r1-screen` (`c6450404`) | `1.0020 / 0.9996` | `1.0013 / 1.0090` | `1.0010 / 1.0161` | `1.0005 / 1.0219` | `0.9972 / 1.0717` (vs S15.1) | `14,894 B / 3,446 / 152 / 251 / 0` | **Reverted** (`ace788c6`) |
| S15.4 p1 | `dd95b508` | `20261208T143149Z-t077-s154-screen` (`ace788c6`) | `0.9999 / 0.9986` | `1.0028 / 1.0060` | `1.0047 / 1.0068` | `1.0054 / 1.0063` | `1.0000 / 1.0615` (vs S15.1) | `14,858 B / 3,470 / 152 / 253 / 0` | Repair |
| S15.4-r1 | `96028be0` | `20261208T145615Z-t077-s154-r1-screen` (`ace788c6`) | `0.9979 / 1.0058` | `0.9995 / 0.9926` | `0.9993 / 0.9980` | `0.9962 / 0.9872` | `1.0000 / 1.0053` (vs S15.1) | `14,858 B / 3,470 / 152 / 253 / 0` | **Reverted** (`1875862b`) |

`Vm::dispatch::<false>` stayed `4,048 B` (`insns=959`, `-1` vs `963d59b9`'s `960`), `Vm::dispatch::<true>` `3,550 B` (`+32 B` vs `963d59b9`), and all four `FastCtx` trampolines kept `pbc == 0` (`try_fast_return=190`, `try_fast_call_local=404`, `try_fast_call_global=542`, `try_fast_call_or_resolved=434`).

### 7.3 3-Block Preview (`20261208T155814Z-t077-s15-preview`, `1875862b` vs `963d59b9`)

All four aggregates pass `< 1.000` with `3/3` valid blocks across all lanes, `75/75` linearity pass, and `measurement_issues: []`:

| Lane | Cases | Valid Blocks | `cand / base` (wall) | `cand / QuickJS-NG` |
| --- | ---: | ---: | ---: | ---: |
| **Development** | 10 | `3/3` | **`0.9747`** (`-2.53%`) | `1.2635×` |
| **External** | 45 | `3/3` | **`0.9741`** (`-2.59%`) | **`0.9082×`** (`jetstream3 0.9751 / 1.0762×`, `kraken 0.9727 / 0.7137×`, `sunspider 0.9747 / 1.0008×`) |
| **Broad+Sentinel** | 31 | `3/3` | **`0.9177`** (`-8.23%`) | **`0.8339×`** (`Broad 25: 0.9131 / 0.7931×`, `Sentinel 6: 0.9370 / 1.0277×`) |
| **Portfolio (all)** | 86 | `3/3` | **`0.9535`** (`-4.65%`) | **`0.9151×`** |

### 7.4 Development Per-Case Table & Materialization Counts (`1875862b` / `cf040ba0` vs `963d59b9`)

| Case | 9-pair Screen `i / w` | 3-block Preview `cand/base` | 3-block `cand/NG` | `ord_call` | `fast_in` (`hit%`) | `fast_ret` | `mat_ev` | `mat_fr` |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `development/lodash/transform` | `0.9856 / 0.9885` | `0.9977` | `1.5936×` | 4,958,112 | 4,273,473 (`86.2%`) | 2,862,604 | 726,532 | 1,410,869 |
| `development/meriyah/parse` | `0.9852 / 0.9986` | `1.0028` | `1.6879×` | 2,303,861 | 1,774,604 (`77.0%`) | 1,219,496 | 477,120 | 555,108 |
| `development/immutable/persistent` | `0.9902 / 1.0039` | `1.0035` | `1.7300×` | 5,429,466 | 4,140,942 (`76.3%`) | 2,219,051 | 880,196 | 1,921,891 |
| `development/moment/dates` | `0.9921 / 0.9891` | `1.0025` | `1.4881×` | 7,758,058 | 7,248,844 (`93.4%`) | 3,668,050 | 1,768,942 | 3,580,794 |
| `development/diff/compare` | `0.9930 / 1.0086` | `1.0006` | `1.1998×` | 2,462,190 | 2,311,889 (`93.9%`) | 2,253,644 | 56,650 | 58,245 |
| `development/papaparse/csv` | `0.9950 / 0.9942` | `0.9895` | `0.9994×` | 1,077,052 | 909,491 (`84.4%`) | 393,436 | 294,899 | 516,055 |
| `development/js-yaml/document` | `0.9771 / 0.9816` | `0.9887` | `1.2042×` | 3,565,998 | 3,501,683 (`98.2%`) | 2,864,903 | 339,824 | 636,780 |
| `development/big.js/arith` | `0.8533 / 0.8886` | `0.8939` | `0.8767×` | 31,237 | 18,302 (`58.6%`) | 0 | 17,404 | 18,302 |
| `development/matter-js/simulate` | `0.8996 / 0.9094` | `0.9158` | `0.9823×` | 712,017 | 591,021 (`83.0%`) | 513,390 | 39,902 | 77,631 |
| `development/graphlib/paths` | `0.9942 / 0.9790` | `0.9599` | `1.2041×` | 1,000,770 | 821,358 (`82.1%`) | 682,525 | 117,728 | 138,833 |

### 7.5 Seven Cases Without Calls (`1875862b` / `cf040ba0` vs `963d59b9`)

| Case | 9-pair Screen `i / w` | 3-block Preview `cand/base` | 3-block `cand/NG` | Gate Status |
| --- | --- | ---: | ---: | --- |
| `broad/local_read` | `0.6759 / 0.7089` | `0.7103` | `0.6956×` | PASS (`<= 1.010`) |
| `broad/empty_loop` | `0.7607 / 0.7965` | `0.8019` | `0.6085×` | PASS (`<= 1.010`) |
| `broad/property_read` | `0.8402 / 0.8984` | `0.9000` | `1.2818×` | PASS (`<= 1.010`) |
| `broad/branch_arithmetic` | `0.8678 / 0.9330` | `0.9312` | `0.9733×` | PASS (`<= 1.010`) |
| `broad/property_write` | `0.9409 / 0.9419` | `0.9465` | `1.1343×` | PASS (`<= 1.010`) |
| `broad/global_read` | `0.9454 / 0.9420` | `0.9529` | `1.4948×` | PASS (`<= 1.010`) |
| `sentinel/heterogeneous_property_read` | `0.9068 / 1.1440` | `1.1388` | `1.0956×` | **FAIL** (Lead Decision 1 authorized continuing after S15.1b failed `1+1`) |

### 7.6 Pre-Preview Verification & Differential Fuzzing (`1875862b`)

- **`./scripts/check.sh`**: PASS (`fmt`, `clippy`, `clippy --features agents`, `agents` tests 21/21, `clippy --features perf-counters`, `perf-counters` tests 12/12, `portable-value`, `check-file-size`, `check-context`, `cargo test` 2,457/2,457, Test262 subset 5,176/5,176).
- **`./scripts/compare-qjs.sh`**: release `351/351` PASS; ASan nightly release (`-Zsanitizer=address`, `aarch64-apple-darwin`) `351/351` PASS, `0` ASan findings.
- **Miri** (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`, `bytecode::vm::unchecked`): `17/17` PASS, `0` errors.
- **Dual debug binding/poisoning stress**:
  - `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1`: `2,457/2,457` PASS.
  - `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_FORCE_EVAL_EXPOSURE=1`: `2,457/2,457` PASS.
- **Recursion depth probe** (`T077-s3a-depth-probe.py`): debug `forEach=1233`, `map=1193`, `reduce=1202`, `yield_star=495` (all `>= 1195/1158/1167/490`, remaining 10 cases at `4096` cap); release all `14/14` at `4096` cap.
- **Differential fuzzing vs `main` `963d59b9`** (`2,830` total seeds, **`0` divergences, `0` ASan findings**):
  - Amendment 1 post-S15.1 campaign (identical tree `f00c41b6`): `binding_fuzz` `240/240` (`MATCH=153, PRE=87`, `0` divergences), `fuzzs8` debug+verify+poison `200/200` (`h_ne_b=0`, 36 pre-existing identical `LEAK/NOFIN`).
  - Pre-preview full campaign (`1875862b` vs `963d59b9`): `fuzz(rel)` 200, `fuzzcall(rel)` 500, `fuzzcall(dbg)` 100, `fuzzic(rel)` 400, `fuzzcb(rel)` 300, `recfuzz(rel)` 150, `fuzzs8(rel)` 400 (`59` pre-existing identical `LEAK/NOFIN`), `fuzzs8(dbg+verify+poison+ic)` 100 (`11` pre-existing identical), `fuzzcall(asan)` 100, `fuzzs8(asan)` 100 (`13` pre-existing identical), `recfuzz(asan)` 40 — **`total_diffs=0`, `asan=0`**.
- **Complete Test262 `--exact --all` + `Atomics` agents**:
  - `QJS_CLI_PROFILE=release ./scripts/find-qjsng-gaps.sh --exact --all --no-recommend`: `42,610/42,610` eligible PASS (`0` fail, `0` timeout, `42,540` `both_pass`, `70` `rust_pass_ng_nonpass`, `62` `not_run` = 61 agent-gated Atomics + 1 pre-existing RegExp `Symbol.split`).
  - `QJS_CLI_PROFILE=release QJS_AGENTS=1 ./scripts/find-qjsng-gaps.sh --exact --all --filter test/built-ins/Atomics/ --no-recommend`: `289/289` PASS (`0` gaps, `0` fail, `0` timeout).

### 7.7 Lead Decision 2 Outcome & Disassembly Parity (`595fc963` vs `b7b3de56`)

- **Proof-gap closure commit**: `595fc963` (zero stamping changes, zero release-path changes, zero new `unsafe`).
- **Disassembly byte-identity proof** (`objdump` + `diff -u` comparing `b7b3de56` against `595fc963` with no iMac runs):
  - **`x86_64-apple-darwin` release**:
    - `Vm::dispatch::<false>`: `span=4048 B insns=959 subq=376 B rbp=227 pbc=3 scaled8_top=[('%rcx', 2), ('%rax', 1)] regs={'%r15': 46, '%r14': 43, '%r13': 24, '%r12': 39, '%rbx': 24}` — **`diff` rc=0, 0 diff lines (byte-identical)**.
    - `Vm::dispatch::<true>`: `span=3552 B insns=802 subq=328 B rbp=191 pbc=3` — **`diff` rc=0, 0 diff lines (byte-identical)**.
    - `run_frame_dispatch::<false>`: `span=14864 B insns=3466 rbp=253 pbc=0 scaled8_top=[('%rbx', 109), ('%rdi', 57), ('%rsi', 6), ('%r8', 5)] regs={'%r15': 135, '%r14': 190, '%r13': 99, '%r12': 168, '%rbx': 150}` — **`diff` rc=0, 0 diff lines (byte-identical)**.
    - `run_frame_dispatch::<true>`: `span=15232 B insns=3586 rbp=236 pbc=1` — **`diff` rc=0, 0 diff lines (byte-identical)**.
  - **`aarch64-apple-darwin` release**:
    - `run_frame_dispatch::<false>`: `3,072 insns / 12,288 B` — **`diff` rc=0, 0 diff lines (byte-identical)**.
    - `run_frame_dispatch::<true>`: `3,172 insns / 12,688 B` — **`diff` rc=0, 0 diff lines (byte-identical)**.
- **Debug-only enforcement & wording fixes**:
  - `ActiveFrameCache::authority_changed_in_segment` (`#[cfg(debug_assertions)]`) set in `ensure_upvalue_for_parent_slot`, `update_binding_scope`, `EnterWith`, and `set_direct_eval_with_stack(true)`; cleared at segment boundaries in `Vm::dispatch` / `run_current_activation` / `reset_segment`; asserted clear at every statically flagged read/assign/update/prop/bin/cmp arm.
  - `verify_static_local_flags` doc comment corrected (removed "Independent"; states plainly what it does and does not catch).
  - Release `SLOW` reduction documented at `vm.rs::run_current_activation` and `vm.rs::dispatch` (`binding_debug.forcing()` folds to `false` in release).
- **New tests & verification gates (`595fc963`)**:
  - `s151_mid_frame_promotion_between_statically_flagged_reads_sloppy_and_strict` (asserting `FLAG_*_STATIC` on slot `x` both before `NewClass` and after `FinishClass` for class method `a5b`, class field initializer, static block, private method, private accessor, plus `with`/direct `eval` and `NewFunction` control in sloppy & strict mode): PASS in debug and release.
  - `s151_debug_latch_panics_on_in_segment_promotion` (`#[cfg(debug_assertions)] #[should_panic]`): PASS in debug.
  - `tests/fixtures/compare-qjs/static-local-mid-frame-promotion.js`: PASS against QuickJS-NG (`352/352` release `compare-qjs`).
  - Full `./scripts/check.sh`: PASS (`2,459/2,459` unit tests, `agents` 21/21, `perf-counters` 12/12, `portable-value`, `5,176/5,176` Test262 subset).
  - Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`, `bytecode::vm::unchecked`): `17/17` PASS.

## 8. Lead Acceptance (2026-12-08)

Merged to `main` as `661691c2` from `agent/t077-exec-core-s15/agy` (`595fc963` code,
`90cd74da` docs). The lead recomputed every lane from the raw artifact JSON rather than
reading the reported figures.

### Formal 30-block, `b7b3de56` vs `main` `963d59b9` (`20261208T161413Z-t077-s15-formal`)

| Lane | vs `963d59b9` | vs QuickJS-NG |
| --- | --- | --- |
| development (10) | `0.9759` | `1.2731×` |
| external (45) | `0.9753` | `0.9091×` |
| broad+sentinel (31) | `0.9167` | |
| 86-case portfolio | `0.9538` | |

All blocks healthy. `big.js/arith 0.881` and `matter-js/simulate 0.908` win for the first
time since Stage 12. Three development cases are flat-to-slightly-up (`diff 1.015`,
`meriyah 1.008`, `immutable 1.006`), which the lane geomean absorbs.

### Held-out acceptance (`20261208T161414Z-t077-s15-heldout`, 9 cases × 180 entries)

Instructions `0.9922`, wall `0.9982`. Both below `1.000`, so the stage contract is met.

The wall margin is thin for the second stage running, and the weakest wall cases are
polymorphic-property-read shaped — the same mechanism as the failed
`heterogeneous_property_read` gate. The lead did not revisit the contract after seeing this
data: the threshold was fixed before the run, and moving it afterwards is how a held-out set
stops being held out. Accepted as specified, with the mechanism recorded as the top Stage 16
target.

### Carried regression

`sentinel/heterogeneous_property_read` is `1.1336`. Under Lead decision 1 the lead refused to
waive the gate, ordered S15.1b to make the polymorphic inline-cache scan
branch-history-independent, and when S15.1b failed its own gate (`1.1488w` / `1.1569w` despite
`0.8864i`) the stop rule carried the regression knowingly into acceptance rather than reverting
S15.1. The cause is established as a Comet Lake branch-history / indirect-predictor shift, not
layout: it reproduced across three independent S15.1 layouts, and `sample` showed two
byte-identical callees slow down (`CacheData::get_slow_into` `+29.1%`,
`try_binary_slow` `+23.2%`).

### Lead verification of the proof-gap closure (`595fc963`)

The lead did not take the implementer's byte-identity claim on trust alone. Read every runtime
hunk in `git diff b7b3de56..595fc963`: every addition is either a comment or
`#[cfg(debug_assertions)]`, so there is nothing for the release compiler to see. That is a
stronger argument than an `objdump` diff of an optimizing compiler, and it agrees with the
reported `diff` rc=0 on both targets.

Spot-checked the three load-bearing claims in the new invariant:

- `vm/frame_meta.rs:215` — `try_fast_new_function`, the only inline fast arm that could reach a
  promotion, returns `false` when `!tpl.bytecode.binding_plan.received.is_empty()` (and when
  `active.has_binding_scope()`). Confirmed.
- `update_binding_scope` has exactly one caller, `vm_references.rs:32`, guarded by
  `if let Some(active) = self.binding_scope()` — so the frame is already in `SLOW = true` — and
  it returns `FrameExit::RefreshBindings` when authority changed. Confirmed.
- Assertion coverage reaches all nine `FLAG_*_STATIC` bits. Six are asserted directly; the three
  core local flags (`FLAG_SRC_STATIC`, `FLAG_LOCAL_OP_STATIC`, `FLAG_UPDATE_STATIC`) inherit the
  latch check through `debug_fast_read_slot` / `debug_fast_assign_slot`, which the existing
  `debug_assert!`s on those paths already call. Confirmed.

Independently re-derived the enumeration's completeness by grepping every mutation of
`authoritative_slots`: the only mid-frame clear is `vm_capture.rs:48` inside the promotion
funnel, plus the dynamic-scope path in `vm_scopes.rs`. The two bulk assignments are not
mid-frame events — `frame_access.rs:407` is `ActiveFrameCache::reset()` at frame teardown, and
`vm_bindings.rs:242` (`refresh_authoritative_slots`) has one caller, generator resume
(`vm_generator.rs:225`), which runs during VM construction immediately after `reset_segment()`
and before any dispatch segment. The enumeration is complete.

### Post-merge verification on `main` `661691c2`

`./scripts/check.sh` exit 0; `QJS_CLI_PROFILE=release ./scripts/compare-qjs.sh` `352/352`.
