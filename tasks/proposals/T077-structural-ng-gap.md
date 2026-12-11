# T077 Structural QuickJS-NG Gap Closure — Design Draft (`64bb7ac5`)

- **Status**: **DRAFT (not frozen — Phase 0 inventory & design proposal only; zero runtime code changes)**
- **Base revision**: `64bb7ac5fe96a4cc044589c57fe0900dca8f1d07` (`main`)
- **Evidence packet**: [T077-structural-ng-gap diagnostics](../diagnostics/T077-structural-ng-gap/README.md)
- **Protected boundary**: [env-model-rewrite.md](../../docs/design/env-model-rewrite.md) (slot-indexed locals + shared upvalue `BindingCell`s; never reintroduce per-call name-keyed snapshots)
- **Formal gate authority**: [imac-x86_64-rust1.95-fat1-layout-v7.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json) (`codegen-units=1`, `lto="fat"`, `opt-level=3`, `panic="abort"`, `--features agents`). All local `aarch64` profiles cited below are **directional only** and establish **zero acceptance gates**.
- **Stage 19 coordination**: [Stage 19](T077-exec-core-stage19.md) owns `S19.4` (dynamic-append shared-transition promotion), `S19.5` (out-of-line `GetProp`/`GetPropNamed`), and `S19.6` (`RegOp::New` trampoline). This draft does **not** assume `S19.6` is cancelled; Stage B absorbs `S19.6` if it lands or subsumes it if skipped.

---

## 1. Executive Diagnosis: Four Structural Ceilings

Stage 17 iMac formal standing vs QuickJS-NG (`rust/NG` wall time, `>1` slower): Dev10 `~1.27×` (`immutable 1.73`, `meriyah 1.72`, `lodash 1.60`, `moment 1.48`, `graphlib 1.23`, `js-yaml 1.20`, `diff 1.19`), Ext45 `~0.91×` with severe tail outliers (`bitops-bitwise-and 3.0`, `math-partial-sums 1.91`, `crypto-md5 1.70`, `controlflow-recursive 1.46`), Broad (`top_level_function_call 3.15`, `global_read 1.50`, `captured_write 1.34`), Sentinel (`recursive_call_tree 1.45`).

Fresh `64bb7ac5` local `aarch64` attribution (`profile_gap.py --profile --sample-repeats 3`, **directional only**; full 23-case comparable deltas & Rust-side absolute pools in [diagnostics §5](../diagnostics/T077-structural-ng-gap/README.md#5-directional-rust-vs-ng-attribution-64bb7ac5-task-2)): Dev10 Rust `119,461.1M` vs NG `103,338.5M` retired insns (**`1.156×`**, net gap **`+16,122.6M`**); Top-5 slower Dev Rust `65,100.8M` vs NG `49,107.3M` (**`1.326×`**, net gap **`+15,993.5M`**).

> **Cross-engine bucket comparability caveat**: QuickJS-NG executes dispatch, inline JS→JS calls (`OP_call`), and returns (`OP_return`) inside one `JS_CallInternal` function (`quickjs.c:17550-18160`), so leaf-symbol sampling attributes nearly all of NG's call/return work to `dispatch_core` (showing NG `call_return = 1.7%` and `loop_exits = 0.0%`). **Only the combined Execution Core (`dispatch_core + call_return + loop_exits`) is comparable across engines**: Dev10 Rust `82.74B` vs NG `66.51B` = **`+16.23B`** (`100.7%` of the `+16.12B` net gap); Top-5 Rust `44.89B` vs NG `32.64B` = **`+12.25B`** (`76.6%` of the `+15.99B` Top-5 gap). The three indented sub-rows below are **non-comparable across engines** and are shown strictly as **Rust-side absolute cost pools** from which §7 derives all aggregate and per-case reach targets.

| Bucket (Dev10, `64bb7ac5` arm64 directional) | Rust (M / % of Rust) | NG (M / % of NG) | Comparable `R − NG` (M) |
| --- | ---: | ---: | ---: |
| **Execution Core** (`dispatch + call_ret + loop_exits`) | **82,743.0 (69.3%)** | **66,513.3 (64.4%)** | **+16,229.7** |
| &nbsp;&nbsp;↳ `dispatch_core` *(Rust internal pool)* | 62,513.3 (52.3%) | 64,717.7 (62.6%) | *(non-comparable)* |
| &nbsp;&nbsp;↳ `call_return` *(Rust internal pool)* | 12,705.2 (10.6%) | 1,795.6 (1.7%) | *(non-comparable)* |
| &nbsp;&nbsp;↳ `loop_exits` *(Rust internal pool)* | 7,524.5 (6.3%) | 0.0 (0.0%) | *(non-comparable)* |
| `binding_slow` (runtime-decided local/cell/global/boundary) | 7,953.0 (6.7%) | 1,797.3 (1.7%) | **+6,155.8** |
| `property_ic` (IC misses + non-object / keyed overhead) | 11,485.0 (9.6%) | 8,014.8 (7.8%) | **+3,470.2** |
| `strings_keys` (`EnumerateKeys` + `JsString` hashing) | 4,787.4 (4.0%) | 1,749.8 (1.7%) | **+3,037.6** |
| `gc` (double-GC on exit + 3-pass `HashMap` cycle collector) | 1,518.7 (1.3%) | 663.4 (0.6%) | **+855.2** |
| `builtins` + `other` | 4,694.4 (3.9%) | 6,964.0 (6.7%) | -2,269.6 |
| `allocation` (heap allocation) | 6,279.7 (5.3%) | 17,635.8 (17.1%) | **-11,356.2** |

*(Direct `/usr/bin/time -l` measurement of Top-5 library load-only `lib-*.js`: `1,609M` vs `627M` = `+982M`, `6.1%` of the `+15,994M` Top-5 gap. Steady-state execution is ~94%.)*

Four structural ceilings explain the gap:
1. **Top-level scripts & `REFERENCE_HOOKS` (`SLOW = true`) self-inflicted penalty (§2)**: A 300k loop (`t-top.js` vs `t-fn.js`, `64bb7ac5` arm64 directional) costs **`471.8M` vs `58.2M` (`8.1×` slower at top level; `2.87×` slower than NG)**, while the identical loop inside a function is **`0.644×` (`1.55×` faster than NG)**. Across the 86 non-held-out portfolio cases, `REFERENCE_HOOKS` pins **`14 / 86` cases** (`13/45` External + `broad/top_level_function_call`) to `SLOW = true` (`allow_fast_calls = false`, all `!SLOW` static paths compiled out), driving the worst `2.0–3.7×` outliers.
2. **Fragmented execution & dual frame stacks (§3)**: `FastFrame` (shadow stack) vs `FrameHeader` + `ActiveFrameCache` + `ColdFrame` creates 5 call tiers, 3 return tiers, `4.30M` Dev10 materializations (`8.41M` flushed frames), and heavy Tier-0 calls (`recursive_call_tree` `34.4%` in `call_return`).
3. **Saturated `x86_64` registers & wide-arity helper ABI (§4)**: `run_frame_dispatch::<false>` (`14,132 B` code + `748 B` jump table = `14,880 B`, `subq 152`, **`229` `(%rbp)` refs**, **`86` direct `callq`s** incl. `27× drop_erased_header`) pins only `%rbx`/`%r12`; `%r13/%r14/%r15` are clobbered as call temps, spilling `active_ref` (`80`) and `frame` (`66`) (`63.8%` of code stack accesses). `try_fast_global_op` (10 args), `try_binary_slow` (8 args), and `try_compare_jump_false_general` (8 args) push stack args and blocked S18.3 / S19.2 Part B.
4. **Function-body runtime binding probes + non-intrusive GC + uncached string keys (§5–§6)**: `LoadLocal`/`StoreLocal` test static `BindingPlan` facts dynamically; `meriyah` spends `12.5%` leaf / `~14.2%` inclusive stack in double-triggered 3-pass `HashMap` GC plus `9.3%` in `strings_keys`.

---

## 2. Axis 0 (Stage T0): Top-Level Script & `REFERENCE_HOOKS` Fast-Path Unlock

### 2.1 Root Cause & 86-Portfolio Audit ([diagnostics §7](../diagnostics/T077-structural-ng-gap/README.md#7-top-level-script--reference_hooks-slow--true-audit-86-portfolio-cases))

Two compound causes create the `8.1×` top-level / `SLOW` penalty:
1. **`REFERENCE_HOOKS` (NOT `has_binding_scope()` and NOT `DIRECT_EVAL_WITH_STACK`) forces `SLOW = true`**: At `vm_frame_init.rs:140-142`, `!bytecode.binding_plan.references.can_skip(&*env)` sets `REFERENCE_HOOKS` whenever *even one* checked `ReferenceTarget::Name` write (`x = expr`) is not already a non-configurable (`IMMUTABLE`) own property on `globalThis` at `PC = 0` (`reference_admission.rs:285-307`). That flips `must_slow = true` (`vm.rs:433-434`), routing the **entire frame** into `run_frame_dispatch::<true>` (`SLOW = true`), which (a) compiles out every `!SLOW && (flags & FLAG_*_STATIC)` arm in `dispatch.rs`/`inline_specialized.rs`, (b) sets `allow_fast_calls = false` (`vm.rs:443`), and (c) runs `AdmissionContext` + `try_elide_event_inline` on every `BindingBoundary`.
   - **86-case portfolio count** (`25` Broad + `6` Sentinel + `10` Dev + `45` External; zero held-out accessed): **`14 / 86` cases** hit `REFERENCE_HOOKS` (`ref_chk > 0`) on hot execution — `broad/top_level_function_call` (`FastCl = 0, DLF = 100,002`) and **`13 / 45` External** (`bitops-bitwise-and`, `math-partial-sums` [inside `function partial(n)` via undeclared `a2..a9`!], `date-format-tofte` [`FastCl=0, DLF=16.5k`], `date-format-xparb`, `string-validate-input` [`FastCl=0, DLF=20k`], `3d-{raytrace,cube,morph}`, `bitops-3bit-bits-in-byte`, and `kraken-1.1/audio-{beat-detection,dft,fft,oscillator}` [`FastCl=0, DLF=4k`]). **`0 / 10` Dev10** and **`0 / 6` Sentinel** hit `ref_chk > 0`.
2. **Even with `SLOW = false`, top-level `var`s (`HAS_GLOBAL_ROOT`, `global_scope = true`) bypass every register fast path**: Verified on `t-top.js` (`ref_chk = 0`, `run_frame_dispatch::<false>`, yet **`471.8M` vs `58.2M` = `8.1×`**): `static_locals.rs:153` hard-excludes `!global_scope`, top-level `var`s miss `active.authoritative_slots`/`fast_read_*_hot` into `try_compare_numbers_slow`/`try_captured_cell_load_slow` → `local_global_caches`, writes execute `StoreGlobalSloppy` → `try_fast_global_op` (`2,776i`, 10 scalar args), and `BindingBoundary` still dispatches 3×/iter (`900,005` ops on 300k iters).
   - **86-case top-level loop count**: **`4 / 86`** execute their hot loop body directly at top level (`broad/top_level_function_call`, `sunspider-1.0/bitops-bitwise-and`, `kraken-1.1/json-parse-financial`, `sunspider-1.0/regexp-dna`); `10/10` Dev10 and `19/45` External have outer top-level driver loops. (`broad/global_read` runs inside `function runGlobalRead` with `SLOW = false`, paying pure `try_fast_global_op` cost: `5,729.1M / 10,277.5M = 55.7%`.)

### 2.2 General Fix Preserving the Protected Environment Model (`env-model-rewrite.md`)

`REFERENCE_HOOKS` pinning the whole frame to `SLOW = true` is **purely conservative**, not required for correctness (`env-model-rewrite.md:84-87`, `static_locals.rs:19-72`):
1. **Decouple `REFERENCE_HOOKS` from `SLOW`, `FLAG_*_STATIC`, and `allow_fast_calls`**:
   - Restrict `SLOW = true` strictly to frames that can dynamically alter local-slot authority: `has_binding_scope() || (flags & DIRECT_EVAL_WITH_STACK) != 0 || binding_debug.forcing()`.
   - Private local slots (`FLAG_*_STATIC`) never alias globals and cannot lose authority from a configurable global assignment; in-dispatch calls (`allow_fast_calls`) remain sound when `active_reference_count == 0` (any saved reference bank on `ColdFrame` stays intact across callee frames).
   - `BindingBoundary` checks `(frame.header_flags() & REFERENCE_HOOKS) != 0` only at `BindingBoundary` ops (and once `AdmissionCache` proves `all_bound` under `(realm_gen, global_layout)`, elides inline with a 2-load structural guard; scripts with zero `checked` sites omit `BindingBoundary` in non-eval/`with` loops).
2. **Fast Cached Global-Slot Path for `HAS_GLOBAL_ROOT` Top-Level `var`s & Sloppy Globals**:
   - In any frame statically free of `eval`, `with`, and module imports, reuse the existing `GlobalBindingCache` (`fast_realm_addr`, `fast_realm_gen`, `fast_layout_id`, `fast_slot_index`) for writable own data properties on `globalThis`:
     - Compact cached global load/store helper (2-load guard: `realm_gen == cached_gen && global_layout == cached_layout` → direct `global_obj.slots[offset]` read/write) replaces the 8-guard `try_fast_global_op` cascade for both top-level `var`s and function-body global reads (`broad/global_read`).
     - In `HAS_GLOBAL_ROOT` scripts (`t-top.js`, `bitops-bitwise-and`), lower `Add`/`CmpLtJumpFalse` reads of top-level `var`s through cached global loads into temp regs (or inline 2-load `local_global_caches` read) instead of failing `fast_read_*_hot` into `try_compare_numbers_slow`/`try_captured_cell_load_slow`.
   - **Invalidation & Protected Env-Model Proof**: Any later direct `eval` (declaring a global lexical or `with`), `delete globalThis.x`, `Object.defineProperty` converting a data property to an accessor/non-writable, or global `Proxy` bumps `realm_binding_generation` or `global_layout_id` (`env-model-rewrite.md` invariant #8). Both `GlobalBindingCache` and `AdmissionCache` fail their 2-load structural guard immediately and fall back to full semantic `Get`/`SetMutableBinding`/`GlobalReference::select`. Zero name-keyed per-call snapshots are introduced.
3. **Why Stage T0 runs 2nd (immediately after `A1`) & Reach Re-Attribution**:
   - Stage T0 is `1–1.5 eng-wk`, orthogonal to `FastFrame` vs `ExecFrame` (zero throwaway work before Stage B), and directly eliminates the worst `2.0–3.7×` portfolio outliers (`top_level_function_call`, `bitops-bitwise-and`, `math-partial-sums`, `global_read`, plus 10 more `ref_chk > 0` Ext45 cases).
   - **Re-attributed reach**: Stage B and Stage C no longer claim `top_level_function_call`, `bitops-bitwise-and`, `math-partial-sums`, or `global_read`! (On `top_level_function_call`'s `16,173.1M` Rust total, `7,339.1M` is `binding_slow` + `3,921.9M` is `loop_exits` from `SLOW=true`, while `call_return` is only `2,485.2M = 15.4%`.)

---

## 3. Axis 1 (Stage B): Unified `ExecFrame` & Call/Return Protocol (Settled Before L1/L2)

**Ordering rationale (eliminating double verification)**: Building the low-arity handler ABI and two-phase `COLD_TABLE` loop on top of `FastFrame`/`FastCtx` and then deleting `FastFrame`/`FastCtx` in Stage B would pay the `x86_64` ASM pre-gate and iMac verification cost twice. Therefore **Stage B lands immediately after `A1` + `T0`** to settle `ExecFrame` as the final frame representation first; `L1` and `L2` then build once on top of `ExecFrame`. During Stage B (before `L2`), rare ops still exit to `Vm::dispatch`, **but with zero `FastFrame` shadow stack and zero `materialize_fast_frames` (`8.41M` flushed frames → `0`)** — exiting only commits `pc` and `frames.set_len(new_len)`!

### 3.1 Compile-Time Fixed `FrameTemplate` & Single `ExecFrame` Stack

Replace `DirectLeafTemplate` + `FAST_CALL_*` bitmasks with one immutable `FrameTemplate` on `Bytecode` (`reg_count`, `param_count`, `param_base`, `this_slot`, `arguments_slot`, `cell_init_range`, `flags`: `STRICT | CONSTRUCT_BASE | CONSTRUCT_DERIVED | ARROW_LEXICAL_THIS | HAS_HOME_OBJECT | HAS_REST_OR_DEFAULTS | NEEDS_DYNAMIC_SCOPE`).

Replace the dual `FastFrame` / `FrameHeader` stacks with **one `ExecFrame` (`<= 64 B`, `#[repr(C)]`, `Copy`) directly inside `FrameStorage::frames`**:
- Fields: `base: u32`, `reg_count: u16`, `caller_dst: u16`, `saved_pc: u32`, `flags: u16` (`CONSTRUCT`, `CONSTRUCT_DERIVED`, `HAS_CELLS`, `HAS_AUX`), `argc: u16`, `callee: *const FunctionData` (rooted in `prefix[0]`), `upvalues_ptr: *const UpvalueCellPtr` (borrowed from `callee.upvalues`, **zero `Vec` clone**), `aux_idx: u32` (`NONE` for 99% of frames; side-table `ColdFrameAux` only for `eval`/`with`/generators/rest-args).
- **Handles all ordinary JS calls & returns in-dispatch**: ordinary/method calls, capturing closures (`cell_init_range` inline `BindingCell` init, `75.8%` of `k0x01`), lazy `arguments` (`arguments_slot` sentinel, `14.6%` of `k0x01`), `new` (`CONSTRUCT`/`CONSTRUCT_DERIVED` via cached prototype+layout; absorbs `S19.6` if landed or delivers the `1.31M` materialization win if skipped), `super` (`callee.home_object`, `9.3%` of `k0x01`), inline `flags == 0` return (`<= 40` insns vs `190i` `FastCtx::try_fast_return` + `642i` `try_fast_return_to_caller`), and unified T4 shared-stack callbacks.
- **Deletes**: `FastFrame`, `FastCtx` call/return trampolines, `materialize_fast_frames` (`fast_frame.rs`, ~1,800 lines), `DirectLeafTemplate` & `FAST_CALL_*` (`vm_call_fast.rs`, ~1,075 lines), `ActiveFrameCache` 136 B per-call copies (`install_owned_callee_active`), `enter_indexed_function_activation` split, and `eval_shared_stack_direct_leaf` duplication.

### 3.2 `FrameStorage` Capacity & Growth Invariant (Invariant B7 — Miri Pre-Gate)

Today `fast_frame.rs` Invariant 7 prevents pointer invalidation by forbidding `fast_frames`/`fast_actives`/`registers` reallocation inside a fast segment. Because Stage B pushes `ExecFrame`s directly into `FrameStorage::frames` and `FrameStorage::registers` from inside Phase 1, it enforces **Invariant B7**:
1. **Pre-reserved headroom before Phase 1 entry**: `with_window` ensures `frames.capacity() - frames.len() >= MIN_FRAME_HEADROOM` (e.g., `32`) and `registers.len() - top_end >= MIN_REG_HEADROOM` (e.g., `256` pre-cleared `Undefined` slots) *before* minting `ExecCtx` (`frame_base`, `frame_cap_end = frame_base.add(frames.capacity())`, `regs_base`, `regs_end = regs_base.add(registers.len())`).
2. **Hard bounds check before every inline push — zero in-segment reallocation**: `try_push_inline` checks `depth < max_js_frames`, `next_frame < ctx.frame_cap_end`, and `next_regs_end <= ctx.regs_end` **before** writing any slot. If either buffer lacks capacity, `try_push_inline` returns `false` and **immediately exits Phase 1 (`with_window`)**!
3. **Commit-before-grow on Phase 1 exit**: `with_window` commits `(*end_frame).pc = end_pc` and `vm.storage.frames.set_len(new_len)` (valid because `ExecFrame: Copy` and every slot in `0..new_len` is initialized), then drops all Phase 1 handles cleanly. Only in **Phase 2** (exclusive `&mut Vm`, zero live pointers into `FrameStorage`) does the cold handler call `frames.reserve(...)` / `registers.resize(...)`, push the frame, and re-enter Phase 1 with fresh pointers.
4. **Miri pre-gate (mandatory for Stage B)**: Dedicated unit tests forcing repeated `frames` and `registers` capacity overflow + reallocation + nested inline push/pop + unwind must pass under **`cargo +nightly miri test`** (already validated on our standalone prototype in `/tmp/t077-phase0/proto_crate`, §4.1).

### 3.3 `unsafe`-Convergence Resolution (`AGENTS.md` Boundary)

To resolve the tension between `AGENTS.md` (confining `unsafe` behind a safe API) and Stage B's zero-indirection hot path: **100% of `#[allow(unsafe_code)]` stays confined inside `crates/qjs-runtime/src/bytecode/vm/unchecked/`** (keeping `dispatch.rs` 100% safe Rust under workspace `unsafe_code = "deny"`). `unchecked/` exposes `#[inline(always)]` zero-cost branded accessors (`ExecFrameRef<'s, 'c>::{flags, upvalues_ptr, bytecode, realm, width}`, `ExecCtx<'c>::{try_push_inline, try_pop_inline}`), following the exact pattern `FrameRef`/`RegWindow` already use (`fast_frame.rs:376-501`) so LLVM lowers every accessor to a single register-offset load with zero overhead.

---

## 4. Axis 2 (Stages A1, L1, L2): Sound 3-GPR Context & Zero-Exit Dispatch on `ExecFrame`

### 4.1 Sound Two-Phase Borrow Model (`rustc 1.95.0` + Miri Verified)

Holding `vm: &mut Vm` (`noalias`) alongside `regs: *mut Value` into `vm.runtime.active_storage` is aliasing UB, and returning `&'c FastCtx<'c>` from a helper that constructs `FastCtx` locally fails borrow checking (`E0515`). We avoid **both** by making `ExecCtx<'c>` **`Copy`** (raw pointers derived once from `FrameStorage` + shared `&'c Cell` counters — zero `&'c Self` self-borrow, zero `&mut Vm`) and entering Phase 1 via a **rank-2 scoped `with_window` callback** (preserving invariant `Brand<'s>`):

```rust
#[derive(Clone, Copy)]
pub(in crate::bytecode::vm) struct ExecCtx<'c> {
    frame_base: *mut ExecFrame,      // replaces `FastCtx::frame_base`
    frame_cap_end: *mut ExecFrame,   // replaces `FastCtx::frame_limit` (Invariant B7)
    regs_base: *mut Value,           // provenance root for inline push/pop
    regs_end: *mut Value,            // replaces `FastCtx::regs_end`
    js_frames: &'c Cell<usize>,      // replaces `FastCtx::js_frames`
    max_js_frames: usize,
    interrupt_state: &'c Cell<u8>,   // replaces `FastCtx::interrupt_state`
}

#[repr(C)]
pub(in crate::bytecode::vm) struct DispatchCtx<'s, 'r, 'c> {
    pub ctx: ExecCtx<'c>,            // Copy value (replaces `&FastCtx<'c>` at dispatch.rs:77; NO E0515!)
    pub frame: ExecFrameRef<'s, 'c>, // replaces `FrameRef<'s, 'c>` at dispatch.rs:78
    pub regs: RegWindow<'s, 'r>,     // replaces `RegWindow<'s, 'r>` at dispatch.rs:79 (sole window owner)
    pub pc: Pc<'s>,                  // replaces `Pc<'s>` at dispatch.rs:81
}

'reload: loop {
    // Phase 1: branded handles live ONLY inside `with_window`; ZERO `&mut Vm` exists!
    let slow_inst = with_window(vm, |DispatchCtx { ctx, mut frame, mut regs, mut pc }| {
        'inner: loop {
            // ~16-20 hot zero-call ops on local SSA `regs`, `pc`, `frame` (NOT behind a pointer!).
            // Non-reentrant slow helpers materialize `&mut DispatchCtx` on the cold edge (3 GPRs).
            // Any re-entrant / rare op or capacity-overflow push breaks `'inner` -> returns `(frame, pc, inst)`.
        }
    }); // <--- `with_window` commits `pc` & `frames.set_len(new_len)`, drops Phase-1 borrows!

    // Phase 2: `vm: &mut Vm` regains SOLE exclusive provenance (`ActivationBorrow::Frame` & Vec growth sound!).
    match COLD_TABLE[slow_inst.op as usize](vm, slow_inst) {
        Step::Continue => continue 'reload,
        Step::ReturnTop(v) => return Ok(Completion::Return(v)),
        Step::Throw(e) => return Err(e),
    }
}
```

- **Prototype verification**: Standalone prototype `/tmp/t077-phase0/proto_crate` exercising rank-2 `with_window`, `Copy` `ExecCtx`, 3-GPR `try_binary_slow(&mut DispatchCtx, RegInst)`, inline `try_push_inline`/`try_pop_inline`, and forced Phase-2 `frames`/`registers` reallocation passed **`cargo check` on `rustc 1.95.0 (59807616e 2026-04-14)`** and **`cargo +nightly miri run`** with zero errors and zero UB (`miri+rustc1.95 proto ok: Value(42)`).

### 4.2 Exact 3-GPR System V ABI, Tail-Call Caveat & Dispatch Options (`x86_64`)

- **3-GPR ABI (0 stack args)**: `RegInst` is **12 bytes** (`#[repr(C)]`, `reg_code.rs:261-274`), classified `INTEGER, INTEGER` on System V AMD64 (**2 GPRs: `%rsi`, `%rdx`**). Together with `&mut DispatchCtx` or `&mut Vm` in `%rdi`, both Phase-1 and Phase-2 handlers use **3 GPRs (`%rdi`, `%rsi`, `%rdx`)** — well under the 6 System V GPR arg registers, eliminating stack pushes (`try_fast_global_op` 4 pushes, `try_binary_slow`/`try_compare_jump_false_general` 2 pushes).
- **Stable-Rust tail-call & register-residency caveats**:
  1. Stable Rust 1.95 has no guaranteed `become`. 3-GPR arity makes sibling tail calls **eligible**, not guaranteed; **Stage L1's local `x86_64` ASM pre-gate must verify actual `jmp` (not `callq`) in disassembly** of the `try_binary_slow` router.
  2. Reaching `pc`/`regs`/`frame` behind an indirect pointer puts them in memory across calls; `'inner` keeps `regs`, `pc`, `frame` as **local SSA values** (materializing `DispatchCtx` only on cold edges), and **Stages L1/L2 ASM pre-gates must confirm in `x86_64` disassembly** that `regs`/`pc` reside in callee-saved GPRs with zero per-op memory reloads on hot inline arms.
- **Dispatch structure options (stable Rust 1.95; no `become`/C/FFI/asm)**:
  - *Option A (Minimal-inline `match` + 3-GPR handlers)*: ~120 distinct cold `callq` sites still inhabit the same CFG (`subq` ~96–136); fragile as Stage C adds opcodes.
  - *Option B (Full 256-entry handler table)*: Loop is ~12 insns (`subq <= 32, (%rbp) <= 4`), making the `152/229` bound irrelevant, at +3–6 cyc/op on tight ALU loops. **Automatic fallback if Option C spills.**
  - *Option C (Hybrid `'inner` ~16–20 hot ops + ONE `_ => COLD_TABLE[op](vm, slow_inst)` — Recommended)*: Collapses `run_frame_dispatch` from `14,880 B / 187 arms / 86 callq / subq 152 / 229 rbp` to **`~4–6 KB / ~20 arms / <= 6 callq / subq <= 96 / rbp <= 80`** (after A1 collapses `27× drop_erased_header` into 1 cold helper), giving zero-call dispatch on ~75–85% of dynamic ops and permanent immunity to opcode-count bloat.

---

## 5. Axis 3 (Stage C): Function-Body Compile-Time Binding & Operand Opcodes

Targets the **remaining function-body `binding_slow` pool** after Stage T0 (Dev10 `7,953.0M` total, dominated by `diff 2,519.7M`, `immutable 1,849.6M`, `moment 1,331.8M`, `lodash 880.0M`, plus `captured_write 1,500.7M` and `crypto-md5` bitwise ops):
- Emit distinct opcodes from `BindingPlan`: `LoadReg`/`StoreReg`/`MoveReg` (inline, zero `FLAG_*_STATIC` / `fast_read_*_hot` tests), `LoadUpvalue(dst, u)`/`StoreUpvalue(u, src)` (direct `upvalues_ptr[u]`), `LoadCell(dst, c)`/`StoreCell(c, src)` (direct `regs[c].as_cell()`, deleting the 12-guard hot `load_local_slow` cascade), `LoadDynamic`/`StoreDynamic` (`COLD_TABLE`, ONLY when `eval`/`with`/imports exist), inline int32 `BitAnd`/`BitOr`/`BitXor`/shifts (`crypto-md5`), static `GetLength`, and dead loop `BindingBoundary` elision for non-capturing loops (`captured_write 300k`, `diff 2.29M`, `papaparse 1.24M`).
- **Protected boundary proof (`env-model-rewrite.md`)**: Locals remain slot-indexed registers; captured variables remain shared `BindingCell`s at fixed upvalue indices (`callee.upvalues[u]`). Zero per-call name-keyed snapshots or legacy applyback.

---

## 6. Later Stages: Cycle GC (D1/D2) & Cached-Atom `JsString` / `KeyId` Enumeration (E)

- **Stage D1 (Safe Rust, `0.5–1 eng-wk`) & D2 (Confined `unsafe` + Miri, `2–3 eng-wk`)**: Targets Rust's **`1,518.7M` Dev10 `gc` pool** (`meriyah 1,141.4M = 12.5%` leaf / `~14.2%` inclusive stack, `cdjs 581.5M = 10.7%`, `papaparse 377.3M = 4.3%`; [diagnostics §6.1](../diagnostics/T077-structural-ng-gap/README.md#61-cycle-gc-attribution-meriyahparse-125-leaf--142-inclusive-stack-vs-ng-5)). D1 replaces fixed `AUTO_GC_DEBT_THRESHOLD = 32_768` (`gc.rs:148`) with NG-style live-proportional `max(MIN, live + live/2)` and eliminates double exit GC (`drain_promise_jobs_with_mode` + `teardown_when_orphaned`). D2 embeds intrusive list links + `gc_trial_rc`/`gc_color` in `HeapHeader`, deleting 6 `WeakBucket` Vecs & `GcIdentityMap` `HashMap` (confined `#[allow(unsafe_code)]`, `// SAFETY:`, `debug_assert!`, Miri).
- **Stage E (`1.5–2 eng-wk`)**: Targets Rust's **`4,787.4M` Dev10 `strings_keys` pool** (`moment 2,079.3M`, `papaparse 970.1M`, `meriyah 847.1M`, `diff 842.9M`) + `8.32M` `property_text_probes` ([diagnostics §6.2](../diagnostics/T077-structural-ng-gap/README.md#62-property-key--enumeration-attribution-strings_keys-30376m-dev10-8471m-meriyah-15883m-moment-7640m-diff)). Adds interior-mutable `Cell<u32>` `cached_key_id` + cached hash on heap `JsString`s; upgrades `EnumerateKeysCache` to 4-entry polymorphic `KeyId` cache in `COLD_TABLE`; skips `NameSet<JsString>` on clean prototype chains and passes `KeyId` to `ForInKeyIsEnumerable`.

---

## 7. Reordered Bisectable Migration Plan, Sizing & Rust-Side Reach

Every stage is independently screenable with **zero double-payment** (`L1`/`L2` are built and ASM-gated once on final `ExecFrame`). All reach ranges below are **derived exclusively from measured Rust-side absolute cost pools at `64bb7ac5`** ([diagnostics §5.3](../diagnostics/T077-structural-ng-gap/README.md#53-rust-side-absolute-removable-cost-pools-23-cases-m-retired-insns-directional); Dev10 Rust total `119,461.1M`, directional arm64 — **never** M1 acceptance gates). Each stage requires its own frozen performance unit plan and iMac v7 6-layout formal verification.

| Order / Stage | Size (eng-wk) | Scope & Deletions | Mandatory Local `x86_64` v7 ASM / Miri Pre-Gate | Directional Expected Reach (Derived from Rust Absolute Pools) | Correctness & iMac v7 Checks |
| --- | :---: | --- | --- | --- | --- |
| **1. A1** | 0.5–1 | Collapse `27×` inlined `drop_erased_header` in `dispatch.rs` into 1 `#[cold] #[inline(never)]` helper. No ABI or loop change. | `drop_erased_header` calls `27 → <= 2`; `< 14,880 B`; `subq <= 152` (target `<= 136`), `(%rbp) <= 229` (target `<= 190`); `%rbx`/`%r12` preserved. | `dispatch_core` (`62.51B`): **Dev10 `-0.2% .. -0.6%`** insns; frees `x86_64` spill/i-cache headroom for all later stages. | `check.sh`, `compare-qjs.sh`, Test262; iMac v7 screen. |
| **2. T0** *(Top-Level & `REF_HOOKS`)* | 1–1.5 | Decouple `REFERENCE_HOOKS` from `SLOW` (`allow_fast_calls`, `FLAG_*_STATIC`); fast 2-load `GlobalBindingCache` load/store for `HAS_GLOBAL_ROOT` scripts & sloppy globals (`eval`/delete/accessor invalidation preserved). | `run_frame_dispatch::<false>` `<=` A1 `subq`/`(%rbp)`; `t-top.js` drops `>3×`; `FastCl > 0` on `top_level_fn` / `date-format-tofte` / `audio-oscillator`. | **`top_level_fn`** (`16.17B`: `7.34B` `binding` + `3.92B` `loop_ex`): **`-60% .. -72%`**; **`bitops`** (`856M`: `518M` `binding`): **`-55% .. -70%`**; **`math-partial-sums`** (`347M`: `136M` `binding`): **`-30% .. -45%`**; **`global_read`** (`10.28B`: `5.73B` `binding`): **`-35% .. -50%`**; **Dev10 `-0.5% .. -1.5%`** (global reads + driver loops). | Same + Test262 global/eval/delete/accessor/strict-mode tests; iMac v7 formal. |
| **3. B** *(Unified `ExecFrame`)* | 4–6 | Compile-time `FrameTemplate` + single `ExecFrame` (`<= 64 B`) on `frame_bank.frames`; in-dispatch ordinary/capturing/`arguments`/`new` (absorbs/subsumes `S19.6`)/`super`/return/T4. Deletes `FastFrame`/`FastCtx`/`materialize_fast_frames`, `DirectLeafTemplate`, `ActiveFrameCache` copies. | `run_frame_dispatch` `<=` A1 bound; inline hot `Return <= 40` insns; **Miri clean on Invariant B7 capacity-overflow & growth tests**; `unsafe` confined to `unchecked/`. | `materialize` share of `loop_exits` (`~3.4–4.9B`) + `40–60%` of Rust `call_return` (`12.71B` → `5.1–7.6B`): **Dev10 `-7.1% .. -10.5%`** (Top-5 `-11% .. -17%`); `recursive_call_tree` (`3.08B / 8.95B` `call_ret`) **`-20% .. -30%`**; `controlflow-rec` (`77.8M / 174M`) **`-25% .. -35%`**; `captured_write` (`2.70B / 7.91B`) **`-15% .. -25%`**. | Same + Test262 `call`/`new`/`super`/`arguments`/`class`/`eval` + recursion limits; iMac v7 formal (`MatEv` deleted, `GenFrm` `-90%+`). |
| **4a. L1** *(3-GPR Arity Walls on `ExecFrame`)* | 1–1.5 | Introduce Phase-1 `DispatchCtx` (`ExecCtx: Copy` + `with_window`); convert the 3 arity walls (`try_binary_slow`, `try_compare_jump_false_general`, `try_fast_global_op`) on final `ExecFrame` to 3-GPR `(&mut DispatchCtx, RegInst)`. | `<=` B `subq`/`(%rbp)`; **0 stack-arg `pushq`** at the 3 call sites; **`try_binary_slow` router disassembly confirms `jmp` (not `callq`)**; `regs`/`pc` confirmed in callee-saved GPRs on hot inline arms; numeric/cmp helpers `<= 72/80` and `<= 56/23`. | S18.3/S19.2 captured `StrictEq`/`StrictNe` bounces + remaining global helper calls: **Dev10 `-1.0% .. -2.2%`** (`1.2–2.6B` of `binding_slow` + `loop_exits`). | Same + Test262 binary/comparison/global slices; iMac v7 formal. |
| **4b. L2** *(Hybrid Zero-Exit Loop on `ExecFrame`)* | 2–3 | Hybrid `'reload` / `'inner` `COLD_TABLE` zero-exit loop (Option C: ~18 inline ops + `_ => COLD_TABLE[op](vm, inst)`). Deletes outer `Vm::dispatch` bounce completely. | `run_frame_dispatch` `~4–6 KB`, **`subq <= 96`, `(%rbp) <= 80`**; disassembly confirms `regs`/`pc` in callee-saved GPRs with **zero per-op reloads from `DispatchCtx`** on hot inline arms; Miri clean on `with_window`. *(Fallback: Option B full table.)* | Remaining outer-bounce `loop_exits` (`~2.6–4.1B`): **Dev10 `-2.2% .. -3.5%`** insns + estimated `3–6%` `x86_64` wall lift on spill-heavy Dev cases (`lodash`, `moment`, `immutable`). | Same + Miri on `unchecked`; iMac v7 6-layout formal + held-out non-regression. |
| **5. C** *(Function Binding/Operand Opcodes)* | 3–4 | Distinct function-body opcodes (`LoadReg`/`LoadUpvalue`/`LoadCell`/`LoadDynamic`), int32 bitwise ops, `GetLength`, dead loop `BindingBoundary` elision (capturing fns). Deletes `FLAG_*_STATIC` & 12-guard hot `load_local_slow`. | `run_frame_dispatch` stays within L2 bound (`subq <= 96`, `(%rbp) <= 80`). | `45–70%` of remaining function-body `binding_slow` (`diff 2.52B`, `immutable 1.85B`, `moment 1.33B`, `lodash 0.88B`, `captured_write 1.50B`): **Dev10 `-3.0% .. -4.8%`**; `crypto-md5` **`-20% .. -30%`**; `captured_write` extra `-10% .. -15%`. *(Excludes T0 gains!)* | Same + Test262 `let`/`const`/`var`/`with`/`for`/`eval`/`module` + env-model invariant tests; iMac v7 formal. |
| **6. D1 / D2** *(Cycle GC)* | 0.5–1 / 2–3 | D1: live-proportional GC threshold + fix double exit GC. D2: intrusive `HeapHeader` list + mark/trial-rc, deleting `WeakBucket` Vecs & `GcIdentityMap`. | Miri clean on D2 intrusive `HeapHeader` module. | `55–80%` of Rust `gc` (`1.52B` Dev10; `1.14B` `meriyah`, `0.58B` `cdjs`): **Dev10 `-0.7% .. -1.0%`**, **`meriyah` `-8% .. -11%`**, `cdjs` `-5% .. -8%`. | Same + cycle-GC stress tests + Miri; iMac v7 formal + peak RSS gate. |
| **7. E** *(Cached `KeyId` & Enum)* | 1.5–2 | Cached `KeyId`/hash on `JsString`; 4-entry polymorphic `KeyId` `EnumerateKeysCache` skipping `NameSet<JsString>` on clean proto chains; `KeyId` `ForInKeyIsEnumerable`. | N/A (not in dispatch). | `50–75%` of Rust `strings_keys` (`4.79B` Dev10): **Dev10 `-2.0% .. -3.0%`** (`2.4–3.6B`), **`meriyah` `-6% .. -9%`**, `moment` `-4% .. -7%`, `diff` `-3% .. -5%`. | Same + Test262 `for-in`/`Object.keys`/Proxy `ownKeys`; iMac v7 formal (`property_text_probes` `-70%+`). |

**Cumulative directional reach (`A1`–`E`)**: **~`-16.5% .. -27%`** on Dev10 retired instructions (`1.156× → ~0.85–0.96×` NG, plus `x86_64` spill wall lift from `A1`/`L2` closing iMac's `1.27×` wall gap below `1.00×` NG), while resolving every current `>1.2×` outlier across Dev, Ext45, Broad, and Sentinel without double-counting across stages.

---

## 8. Key Risks & Mitigations

1. **Stage T0 global invalidation edge cases**: Direct `eval` declaring global lexicals, `delete globalThis.x`, `Object.defineProperty` getter/setter/non-writable transitions, and `with` must bump `realm_binding_generation` or `global_layout_id`. Gate on full Test262 `global`/`eval`/`strict-mode` + targeted invalidation unit tests.
2. **Stage B `FrameStorage` growth & micro-call overhead**: Enforce Invariant B7 under Miri on forced capacity-overflow + unwind tests; keep `ExecFrame <= 64 B` and hot return `<= 40` insns, screening `recursive_call_tree` early.
3. **Stage L1/L2 LLVM tail-call or register-promotion misses**: Mandatory local `x86_64` v7 ASM pre-gates confirming `jmp` (not `callq`) and zero per-op reloads on hot arms; escape hatches: shrink L2 inline op set (18 → 12) or fall back to Option B full 256-entry handler table.
4. **Stage D2 intrusive `unsafe` GC & RSS**: Ship safe D1 first (>50% of `meriyah`'s GC win immediately); require Miri-clean unit tests and bounded peak RSS on iMac for D2.
5. **Stage 19 coordination (`S19.4`/`S19.5`/`S19.6`)**: Stage 19 lands first on `main`; `A1`/`T0`/`B` rebase cleanly on top (`S19.4` orthogonal, `S19.5` slots into `COLD_TABLE` in `L2`, `S19.6` absorbed into or delivered by `B`).
