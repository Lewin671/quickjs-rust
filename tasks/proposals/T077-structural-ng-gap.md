# T077 Structural QuickJS-NG Gap Closure — Design Draft (`64bb7ac5`)

- **Status**: **DRAFT (not frozen — Phase 0 inventory & design proposal only; zero runtime code changes)**
- **Base revision**: `64bb7ac5fe96a4cc044589c57fe0900dca8f1d07` (`main`)
- **Evidence packet**: [T077-structural-ng-gap diagnostics](../diagnostics/T077-structural-ng-gap/README.md)
- **Protected boundary**: [env-model-rewrite.md](../../docs/design/env-model-rewrite.md) (slot-indexed locals + shared upvalue `BindingCell`s; never reintroduce per-call name-keyed snapshots)
- **Formal gate authority**: [imac-x86_64-rust1.95-fat1-layout-v7.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json) (`codegen-units=1`, `lto="fat"`, `opt-level=3`, `panic="abort"`, `--features agents`). All local `aarch64` profiles cited below are **directional only** and establish **zero acceptance gates**.
- **Stage 19 coordination**: [Stage 19](T077-exec-core-stage19.md) owns `S19.4` (dynamic-append shared-transition promotion), `S19.5` (out-of-line `GetProp`/`GetPropNamed`), and `S19.6` (`RegOp::New` trampoline). This draft does **not** assume `S19.6` is cancelled; Stage B absorbs `S19.6` if it lands or subsumes it if skipped.

---

## 1. Executive Diagnosis & Final Stage Order

Stage 17 iMac formal standing vs QuickJS-NG (`rust/NG` wall time, `>1` slower): Dev10 `~1.27×` (`immutable 1.73`, `meriyah 1.72`, `lodash 1.60`, `moment 1.48`, `graphlib 1.23`, `js-yaml 1.20`, `diff 1.19`), Ext45 `~0.91×` with tail outliers (`bitops-bitwise-and 3.0`, `math-partial-sums 1.91`, `crypto-md5 1.70`, `controlflow-recursive 1.46`), Broad (`top_level_function_call 3.15`, `global_read 1.50`, `captured_write 1.34`), Sentinel (`recursive_call_tree 1.45`).

Fresh `64bb7ac5` local `aarch64` attribution (`profile_gap.py --profile --sample-repeats 3` + controlled ES2015+ loop tests, **directional only**; full tables in [diagnostics §5 & §7](../diagnostics/T077-structural-ng-gap/README.md#5-directional-rust-vs-ng-attribution-64bb7ac5-task-2)) exposes **four structural ceilings** — including a severe ES2015+ lexical-loop cliff that the 2010-era `var`-dominated 86-case portfolio largely hides:

1. **General block-scoped `let`/`const` & per-iteration loop penalty (`Stage 2. Lex`, highest ROI at `1–1.5 eng-wk` — precedes `T0a` and `B`)**: Inside an **ordinary function** (`u-*.js`, zero top-level code), changing only `var` to `let` in `for (let i = 0; ...)` flips quickjs-rust from **`0.78×` NG (22% faster, `171 i/it`)** to **`1.61×` NG (61% slower, `516 i/it`)**, and adding one `const k = i;` in the loop body pushes it to **`2.30×` NG (`874 i/it`)** — because unconditional `FreshIterationScope` exits dispatch and `ClearLocal` kills `FLAG_LOCAL_OP_STATIC` even with zero closure capture. At top level (`t-top-let`/`t-top-block`/`t-mix1`), blanket `global_scope` exclusion from `authoritative_slots` compounds this to **`10.4–13.1×` NG (`4,598–5,435 i/it`)**. Only **`7 / 86` (`8.1%`)** portfolio cases even contain `for (let` or `const`-in-loop (`0/25` Broad, `0/6` Sentinel, `4/10` Dev, `3/45` Ext), and **`0 / 86`** cover top-level `let`/`const`.
2. **`REFERENCE_HOOKS` (`SLOW = true`) & global `var`/sloppy-global overhead (`Stage 3. T0a`, `1–1.5 eng-wk`)**: `REFERENCE_HOOKS` pins **`14 / 86`** portfolio cases (`broad/top_level_function_call` + `13/45` External, incl. `bitops-bitwise-and`, `math-partial-sums`) to `SLOW = true`, while `HAS_GLOBAL_ROOT` `var`s (`t-top.js`: `2.87×` NG) and `broad/global_read` (`1.50×`) bypass register fast paths through 10-arg `try_fast_global_op`.
3. **Fragmented call/return tiers & dual frame stacks (`Stage 4. B`, `4–6 eng-wk`, settled before `L1`/`L2`)**: On Dev10 (`119.46B` Rust vs `103.34B` NG = `1.156×`, net gap `+16.12B`; Top-5 `1.326×`, `+15.99B`), `FastFrame` vs `FrameHeader` + `ActiveFrameCache` + `ColdFrame` produces 5 call tiers, 3 return tiers, `4.30M` materializations (`8.41M` flushed frames), and heavy Tier-0 calls (`recursive_call_tree` `34.4%` in `call_return`).
4. **Saturated `x86_64` dispatch registers (`Stage 1. A1`, `Stage 5a/5b. L1/L2`), function-body runtime binding probes (`Stage 6. C`), double-triggered `HashMap` GC (`Stage 7. D1/D2`), & uncached string keys (`Stage 8. E`)**: `run_frame_dispatch::<false>` (`14,132 B` code + `748 B` jump table = `14,880 B`, `subq 152`, `229` `(%rbp)` refs, `86` direct `callq`s incl. `27× drop_erased_header`) pins only `%rbx`/`%r12` and spills `active_ref`/`frame` `146` times (`63.8%` of code stack accesses); `meriyah` spends `12.5%` leaf / `~14.2%` inclusive stack in GC + `9.3%` in `strings_keys`.

**Final stage order (§7)**: **`1. A1`** (`drop_erased_header`, frees x86 headroom) → **`2. Lex`** (general block-scoped `let`/`const` authority + non-escaping `FreshIterationScope`/`ClearLocal` elision) → **`3. T0a`** (`REFERENCE_HOOKS` + global `var` fast path) → **`4. B`** (unified `ExecFrame` & call/return) → **`5a/5b. L1/L2`** (3-GPR `DispatchCtx` + hybrid zero-exit `COLD_TABLE` built once on `ExecFrame`) → **`6. C`** (function-body binding/operand opcodes) → **`7. D1/D2`** (cycle GC) → **`8. E`** (cached `KeyId` & enumeration).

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

---

## 2. Axis 0 (Stages Lex & T0a): Block-Scoped `let`/`const` & Global/`REFERENCE_HOOKS` Fast Paths

### 2.1 Why Stage `Lex` (Formerly `T0b`) Is Reframed and Ranked #2 (Ahead of `T0a` and `B`)

Controlled function-body measurements at `64bb7ac5` ([diagnostics §7.1](../diagnostics/T077-structural-ng-gap/README.md#71-controlled-micro-reproduction-64bb7ac5-local-aarch64-rust_recipe-directional)) prove this is **not a top-level quirk — it hits every post-ES2015 function body**:
- `function run() { var s=0; for (var i=0;i<300000;i++) s+=i; return s; }`: **`0.78×` NG (`171 i/it`, 22% faster)**
- `function run() { var s=0; for (let i=0;i<300000;i++) s+=i; return s; }`: **`1.61×` NG (`516 i/it`, 61% slower)** — 1 no-op `FreshIterationScope` exit/iter (`compiler_control.rs:142,215,299`, `vm_bindings.rs:1111`). Adding an unexecuted closure capturing `i` costs only `+26%` (`649 i/it`, `1.62×` NG), confirming we pay nearly the full per-iteration environment price even when nothing captures!
- `function run() { var s=0; for (let i=0;i<300000;i++) { const k=i; s+=k; } return s; }`: **`2.30×` NG (`874 i/it`)** — `FreshIterationScope` exit (`~299 i/it`) PLUS per-iteration `ClearLocal` (`try_fast_clear_local ~77 i/it`) killing `FLAG_LOCAL_OP_STATIC` (`static_locals.rs:105`) and forcing `const k = i` through out-of-line `try_private_store_local_src` (`~151 i/it`).
- At top level (one special case of the same block-scope machinery), `vm_frame_bindings.rs:340-353` additionally blanks `authoritative_slots` for all non-temporary locals in `global_scope == true` and `inline_data.rs:425,710,862,883,923` block `realm_binding_slots` cell paths under `HAS_GLOBAL_ROOT`, amplifying this to **`10.4–13.1×` NG (`4,598–5,435 i/it`, `4–5` exits/iter)**.

**Why `Lex` precedes both `T0a` and `B`**: `for (let i = 0; ...)` and `const` inside loop bodies are the dominant loop idioms of all post-ES2015 JavaScript; `Lex` costs only `1–1.5 eng-wk`, has **zero overlap or throwaway work** with `B`'s `ExecFrame` rewrite, and flips ordinary ES2015+ function loops from `1.61–2.30×` slower back to `~0.75–0.90×` faster than NG (and top-level `let` loops from `12–13×` to `< 0.6×`).

**Portfolio measurement-validity blind spot ([diagnostics §7.3](../diagnostics/T077-structural-ng-gap/README.md#73-86-portfolio-case-audit--es2015-measurement-validity-blind-spot))**: Only **`7 / 86` (`8.1%`)** portfolio cases even contain any `for (let` or `const`-in-loop (`0/25` Broad, `0/6` Sentinel, `4/10` Dev [`meriyah`, `diff`, `graphlib`, `papaparse`], `3/45` External [JetStream3]; only `4/86` hit `try_fast_clear_local`/`fresh_iteration_scope` in samples), and **`0 / 86`** cover top-level `let`/`const`. **Recommendation (lead decision)**: consider adding modern ES2015+ function-body and top-level/module workloads to the development or held-out lane so formal tracking sees modern JS idioms. **Justification rule**: `Lex` is justified strictly by the generality of post-ES2015 block-scoped loops, never by adding cases to move a score.

### 2.2 General Fixes Preserving the Protected Environment Model (`env-model-rewrite.md`)

1. **Stage `2. Lex` (`1–1.5 eng-wk`) — General Block-Scoped Binding Authority & Non-Escaping Per-Iteration/TDZ Elision**:
   - **Non-escaping `FreshIterationScope` elision (any function or script)**: `BindingPlan` elides `FreshIterationScope` ONLY when no closure, class, direct `eval`, or `with` inside the loop body can observe per-iteration cell identity. Whenever any closure/class/`eval`/`with` can capture a loop lexical binding (`for (let i = 0; i < N; i++) fns.push(() => i)`), `FreshIterationScope` stays emitted and creates a fresh `BindingCell::fresh_for_iteration` (`env-model-rewrite.md` #4 intact).
   - **Non-escaping `ClearLocal` TDZ-reset elision (any function or script)**: For block-scoped `let`/`const` bindings that (a) do not escape (no closure/class/`eval`/`with`), (b) are unconditionally initialized at block entry before any read on every path (`const k = i;`), and (c) have no `const` re-assignment, omit the per-iteration `ClearLocal` TDZ reset so `StaticLocalProof` retains `FLAG_LOCAL_OP_STATIC` and `const k = i` compiles to an inline static register move (`u-const`: `874 → ~190–230 i/it`, `2.30× → ~0.75–0.90×` NG).
   - **Per-slot register authority in any scope (`vm_frame_bindings.rs:340-353`, `static_locals.rs:153`)**: Mark any non-captured local authoritative whenever `!local.hoisted && !local.sloppy_global_fallback && !realm_lexical_slots[slot] && !module_root_binding && local_upvalues[slot].is_none()` (free of direct `eval`/`with`/`dynamic_scope_tree`), regardless of `bytecode.global_scope`.
   - **Inline `realm_binding_slots` cell path under `HAS_GLOBAL_ROOT` (`inline_data.rs:425, 710, 862, 883, 923`)**: Allow inline read/write through `local_upvalue_cell(slot)` guarded by `realm_binding_generation` + `!cell.object_route_is_invalidated()` + mutability/TDZ checks (zero `HashMap` lookup, zero exit).
   - **Mandatory `Lex` correctness gates**: `closure_state.rs` loop-cell tests, nested `for (let ...)` closure captures with `break`/`continue`/update mutations, `for (let ...) { eval(...); }`, `let`/`const` TDZ & `const` assignment `TypeError`, cross-script top-level `let`/`const` visibility, and Test262 `language/statements/for/head-let-*` + `language/block-scope/*`.
2. **Stage `3. T0a` (`1–1.5 eng-wk`) — `REFERENCE_HOOKS` Decoupling & Cached Global `var`/Sloppy-Global Fast Path**:
   - Restrict `SLOW = true` to `has_binding_scope() || (flags & DIRECT_EVAL_WITH_STACK) != 0 || binding_debug.forcing()`, decoupling `REFERENCE_HOOKS` (`14 / 86` portfolio cases: `broad/top_level_function_call` + `13/45` External) from `FLAG_*_STATIC` and `allow_fast_calls` (sound whenever `active_reference_count == 0`).
   - Reuse `GlobalBindingCache` (`realm_gen` + `global_layout_id` 2-load guard → direct `global_obj.slots[offset]`) for hoisted `var`s (`t-top.js`: `2.87×` NG) and function-body global reads (`broad/global_read`: `1.50×`), and omit no-op `BindingBoundary` when `REFERENCE_HOOKS == 0` / zero dynamic sites. Direct `eval`, `delete globalThis.x`, `Object.defineProperty` accessor/non-writable transitions, or `Proxy` globals bump `realm_binding_generation`/`global_layout_id` (`env-model-rewrite.md` #8) and fall back to full semantic `Get`/`SetMutableBinding`/`GlobalReference::select`.
   - *Re-attributed reach*: `T0a` claims `top_level_function_call` (`-60%..-72%`), `bitops-bitwise-and` (`-55%..-70%`), `math-partial-sums` (`-30%..-45%`), and `global_read` (`-35%..-50%`), removing them from Stages `B` and `C`.

---

## 3. Axis 1 (Stage B): Unified `ExecFrame` & Call/Return Protocol (Settled Before L1/L2)

**Ordering rationale (eliminating double verification)**: Building the low-arity handler ABI and two-phase `COLD_TABLE` loop on top of `FastFrame`/`FastCtx` and then deleting `FastFrame`/`FastCtx` in Stage B would pay the `x86_64` ASM pre-gate and iMac verification cost twice. Therefore **Stage B lands immediately after `A1` + `Lex` + `T0a`** to settle `ExecFrame` as the final frame representation first; `L1` and `L2` then build once on top of `ExecFrame`. During Stage B (before `L2`), rare ops still exit to `Vm::dispatch`, **but with zero `FastFrame` shadow stack and zero `materialize_fast_frames` (`8.41M` flushed frames → `0`)** — exiting only commits `pc` and `frames.set_len(new_len)`!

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
| **2. Lex** *(Block `let`/`const` & Loop Scope — all functions + global)* | 1–1.5 | General non-escaping `FreshIterationScope` & `ClearLocal` TDZ-reset elision via `BindingPlan`; per-slot `authoritative_slots` + `FLAG_*_STATIC` for non-global block `let`/`const` in any scope (`vm_frame_bindings.rs:348`); inline `realm_binding_slots` cell path under `HAS_GLOBAL_ROOT`. | `run_frame_dispatch::<false>` `<=` A1 `subq`/`(%rbp)`; 0 segment exits on non-capturing `for (let ...)` + `const`-in-loop. | **Function bodies**: **`u-let`** (`516 i/it`, `1.61×` NG → **`-62% .. -68%`**, `~0.78×` NG); **`u-const`** (`874 i/it`, `2.30×` NG → **`-72% .. -78%`**, `~0.75–0.90×` NG); **`t-fn-let`** (`473 i/it` → **`-75% .. -82%`**). **Top level**: **`t-top-let`** (`5,435 i/it`, `12.4×` → **`-95% .. -97%`**); **`t-top-block`** (`5,310 i/it`, `13.1×` → **`-97% .. -98%`**); **`t-mix1`** (`-75% .. -80%` standalone); **`t-mix2`** (`-50% .. -60%`). **Current 86-case portfolio**: `-0.5% .. -1.8%` on `diff`/`meriyah`/`graphlib`/`raytrace-pub-flds` (only `7/86` cases contain `for(let)`/`const`-in-loop). | Same + **closure-capture-in-loop gates** (`closure_state.rs`, nested `for (let)` closures, `eval` in loop, TDZ/`const`, Test262 `for/head-let-*` & `block-scope/*`); iMac v7 formal. |
| **3. T0a** *(`REF_HOOKS` & Global `var`)* | 1–1.5 | Decouple `REFERENCE_HOOKS` from `SLOW` (`allow_fast_calls`, `FLAG_*_STATIC`); 2-load `GlobalBindingCache` fast load/store for `HAS_GLOBAL_ROOT` `var`s & sloppy globals; omit no-op `BindingBoundary`. | `run_frame_dispatch::<false>` `<=` A1 `subq`/`(%rbp)`; `FastCl > 0` on `top_level_fn` / `date-format-tofte` / `audio-oscillator`. | `t-top.js` (`~1,463 i/it` → **`-75% .. -85%`**); **`top_level_fn`** (`16.17B`: `7.34B` `binding` + `3.92B` `loop_ex`): **`-60% .. -72%`**; **`bitops`** (`856M`: `518M` `binding`): **`-55% .. -70%`**; **`math-partial-sums`** (`347M`: `136M` `binding`): **`-30% .. -45%`**; **`global_read`** (`10.28B`: `5.73B` `binding`): **`-35% .. -50%`**; **Dev10 `-0.5% .. -1.5%`**. | Same + Test262 global/eval/delete/accessor/strict-mode tests; iMac v7 formal. |
| **4. B** *(Unified `ExecFrame`)* | 4–6 | Compile-time `FrameTemplate` + single `ExecFrame` (`<= 64 B`) on `frame_bank.frames`; in-dispatch ordinary/capturing/`arguments`/`new` (absorbs/subsumes `S19.6`)/`super`/return/T4. Deletes `FastFrame`/`FastCtx`/`materialize_fast_frames`, `DirectLeafTemplate`, `ActiveFrameCache` copies. | `run_frame_dispatch` `<=` A1 bound; inline hot `Return <= 40` insns; **Miri clean on Invariant B7 capacity-overflow & growth tests**; `unsafe` confined to `unchecked/`. | `materialize` share of `loop_exits` (`~3.4–4.9B`) + `40–60%` of Rust `call_return` (`12.71B` → `5.1–7.6B`): **Dev10 `-7.1% .. -10.5%`** (Top-5 `-11% .. -17%`); `recursive_call_tree` (`3.08B / 8.95B` `call_ret`) **`-20% .. -30%`**; `controlflow-rec` (`77.8M / 174M`) **`-25% .. -35%`**; `captured_write` (`2.70B / 7.91B`) **`-15% .. -25%`**. | Same + Test262 `call`/`new`/`super`/`arguments`/`class`/`eval` + recursion limits; iMac v7 formal (`MatEv` deleted, `GenFrm` `-90%+`). |
| **5a. L1** *(3-GPR Arity Walls on `ExecFrame`)* | 1–1.5 | Introduce Phase-1 `DispatchCtx` (`ExecCtx: Copy` + `with_window`); convert the 3 arity walls (`try_binary_slow`, `try_compare_jump_false_general`, `try_fast_global_op`) on final `ExecFrame` to 3-GPR `(&mut DispatchCtx, RegInst)`. | `<=` B `subq`/`(%rbp)`; **0 stack-arg `pushq`** at the 3 call sites; **`try_binary_slow` router disassembly confirms `jmp` (not `callq`)**; `regs`/`pc` confirmed in callee-saved GPRs on hot inline arms; numeric/cmp helpers `<= 72/80` and `<= 56/23`. | S18.3/S19.2 captured `StrictEq`/`StrictNe` bounces + remaining global helper calls: **Dev10 `-1.0% .. -2.2%`** (`1.2–2.6B` of `binding_slow` + `loop_exits`). | Same + Test262 binary/comparison/global slices; iMac v7 formal. |
| **5b. L2** *(Hybrid Zero-Exit Loop on `ExecFrame`)* | 2–3 | Hybrid `'reload` / `'inner` `COLD_TABLE` zero-exit loop (Option C: ~18 inline ops + `_ => COLD_TABLE[op](vm, inst)`). Deletes outer `Vm::dispatch` bounce completely. | `run_frame_dispatch` `~4–6 KB`, **`subq <= 96`, `(%rbp) <= 80`**; disassembly confirms `regs`/`pc` in callee-saved GPRs with **zero per-op reloads from `DispatchCtx`** on hot inline arms; Miri clean on `with_window`. *(Fallback: Option B full table.)* | Remaining outer-bounce `loop_exits` (`~2.6–4.1B`): **Dev10 `-2.2% .. -3.5%`** insns + estimated `3–6%` `x86_64` wall lift on spill-heavy Dev cases (`lodash`, `moment`, `immutable`). | Same + Miri on `unchecked`; iMac v7 6-layout formal + held-out non-regression. |
| **6. C** *(Function Binding/Operand Opcodes)* | 3–4 | Distinct function-body opcodes (`LoadReg`/`LoadUpvalue`/`LoadCell`/`LoadDynamic`), int32 bitwise ops, `GetLength`, dead loop `BindingBoundary` elision (capturing fns). Deletes `FLAG_*_STATIC` & 12-guard hot `load_local_slow`. | `run_frame_dispatch` stays within L2 bound (`subq <= 96`, `(%rbp) <= 80`). | `45–70%` of remaining function-body `binding_slow` (`diff 2.52B`, `immutable 1.85B`, `moment 1.33B`, `lodash 0.88B`, `captured_write 1.50B`): **Dev10 `-3.0% .. -4.8%`**; `crypto-md5` **`-20% .. -30%`**; `captured_write` extra `-10% .. -15%`. *(Excludes T0a/Lex gains!)* | Same + Test262 `let`/`const`/`var`/`with`/`for`/`eval`/`module` + env-model invariant tests; iMac v7 formal. |
| **7. D1 / D2** *(Cycle GC)* | 0.5–1 / 2–3 | D1: live-proportional GC threshold + fix double exit GC. D2: intrusive `HeapHeader` list + mark/trial-rc, deleting `WeakBucket` Vecs & `GcIdentityMap`. | Miri clean on D2 intrusive `HeapHeader` module. | `55–80%` of Rust `gc` (`1.52B` Dev10; `1.14B` `meriyah`, `0.58B` `cdjs`): **Dev10 `-0.7% .. -1.0%`**, **`meriyah` `-8% .. -11%`**, `cdjs` `-5% .. -8%`. | Same + cycle-GC stress tests + Miri; iMac v7 formal + peak RSS gate. |
| **8. E** *(Cached `KeyId` & Enum)* | 1.5–2 | Cached `KeyId`/hash on `JsString`; 4-entry polymorphic `KeyId` `EnumerateKeysCache` skipping `NameSet<JsString>` on clean proto chains; `KeyId` `ForInKeyIsEnumerable`. | N/A (not in dispatch). | `50–75%` of Rust `strings_keys` (`4.79B` Dev10): **Dev10 `-2.0% .. -3.0%`** (`2.4–3.6B`), **`meriyah` `-6% .. -9%`**, `moment` `-4% .. -7%`, `diff` `-3% .. -5%`. | Same + Test262 `for-in`/`Object.keys`/Proxy `ownKeys`; iMac v7 formal (`property_text_probes` `-70%+`). |

**Cumulative directional reach (`A1`–`E`)**: **~`-16.5% .. -27%`** on Dev10 retired instructions (`1.156× → ~0.85–0.96×` NG, plus `x86_64` spill wall lift from `A1`/`L2` closing iMac's `1.27×` wall gap below `1.00×` NG), while resolving every current `>1.2×` outlier across Dev, Ext45, Broad, and Sentinel without double-counting across stages.

---

## 8. Key Risks & Mitigations

1. **Stage `Lex` / `T0a` per-iteration `let` capture, TDZ, & global invalidation edge cases**: Eliding `FreshIterationScope` or `ClearLocal` must NEVER skip fresh `BindingCell` creation when any closure, class, `eval`, or `with` can capture a loop lexical binding, nor allow reading a `let`/`const` before initialization; direct `eval`, `delete globalThis.x`, `Object.defineProperty` getter/setter/non-writable transitions, and `with` must bump `realm_binding_generation` or `global_layout_id`. Gate on full Test262 `for/head-let-*`/`block-scope/*`/`global`/`eval` + explicit closure-capture-in-loop tests.
2. **Stage B `FrameStorage` growth & micro-call overhead**: Enforce Invariant B7 under Miri on forced capacity-overflow + unwind tests; keep `ExecFrame <= 64 B` and hot return `<= 40` insns, screening `recursive_call_tree` early.
3. **Stage L1/L2 LLVM tail-call or register-promotion misses**: Mandatory local `x86_64` v7 ASM pre-gates confirming `jmp` (not `callq`) and zero per-op reloads on hot arms; escape hatches: shrink L2 inline op set (18 → 12) or fall back to Option B full 256-entry handler table.
4. **Stage D2 intrusive `unsafe` GC & RSS**: Ship safe D1 first (>50% of `meriyah`'s GC win immediately); require Miri-clean unit tests and bounded peak RSS on iMac for D2.
5. **Stage 19 coordination (`S19.4`/`S19.5`/`S19.6`)**: Stage 19 lands first on `main`; `A1`/`T0`/`B` rebase cleanly on top (`S19.4` orthogonal, `S19.5` slots into `COLD_TABLE` in `L2`, `S19.6` absorbed into or delivered by `B`).
