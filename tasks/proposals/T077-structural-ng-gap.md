# T077 Structural QuickJS-NG Gap Closure — Design Draft (`64bb7ac5`)

- **Status**: **DRAFT (not frozen — Phase 0 inventory & design proposal only; zero runtime code changes)**
- **Base revision**: `64bb7ac5fe96a4cc044589c57fe0900dca8f1d07` (`main`)
- **Evidence packet**: [T077-structural-ng-gap diagnostics](../diagnostics/T077-structural-ng-gap/README.md)
- **Protected boundary**: [env-model-rewrite.md](../../docs/design/env-model-rewrite.md) (slot-indexed locals + shared upvalue `BindingCell`s; never reintroduce per-call name-keyed snapshots)
- **Formal gate authority**: [imac-x86_64-rust1.95-fat1-layout-v7.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json) (`codegen-units=1`, `lto="fat"`, `opt-level=3`, `panic="abort"`, `--features agents`). All local `aarch64` profiles cited below are **directional only** and establish **zero acceptance gates**.
- **Stage 19 coordination**: [Stage 19](T077-exec-core-stage19.md) owns `S19.4` (dynamic-append shared-transition promotion), `S19.5` (out-of-line `GetProp`/`GetPropNamed`), and `S19.6` (`RegOp::New` trampoline). This draft does **not** assume `S19.6` is cancelled; Stage B absorbs `S19.6` if it lands or subsumes it if skipped.

---

## 1. Executive Diagnosis: Why Micro-Fixes Cannot Close the NG Gap

Stage 17 iMac formal standing vs QuickJS-NG (`rust/NG` wall time, `>1` slower): Dev10 `~1.27×` (`immutable 1.73`, `meriyah 1.72`, `lodash 1.60`, `moment 1.48`, `graphlib 1.23`, `js-yaml 1.20`, `diff 1.19`), Ext45 `~0.91×` with tail outliers (`bitops-bitwise-and 3.0`, `math-partial-sums 1.91`, `crypto-md5 1.70`, `controlflow-recursive 1.46`), Broad (`top_level_function_call 3.15`, `global_read 1.50`, `captured_write 1.34`), Sentinel (`recursive_call_tree 1.45`).

Fresh `64bb7ac5` local `aarch64` attribution (`profile_gap.py --profile --sample-repeats 3`, **directional only**; full 23-case matrix in [diagnostics §5](../diagnostics/T077-structural-ng-gap/README.md#5-directional-rust-vs-ng-attribution-64bb7ac5-task-2)): Dev10 Rust `119,461.1M` vs NG `103,338.5M` retired insns (**`1.156×`**, net gap **`+16,122.6M`**); Top-5 slower Dev Rust `65,100.8M` vs NG `49,107.3M` (**`1.326×`**, net gap **`+15,993.5M`**).

> **Cross-engine bucket comparability caveat**: QuickJS-NG executes dispatch, inline JS→JS calls (`OP_call`), and returns (`OP_return`) inside one `JS_CallInternal` function (`quickjs.c:17550-18160`), so leaf-symbol sampling attributes nearly all of NG's call/return work to `dispatch_core` (showing NG `call_return = 1.7%` and `loop_exits = 0.0%`). **Only the combined Execution Core (`dispatch_core + call_return + loop_exits`) is comparable across engines**: Dev10 Rust `82.74B` vs NG `66.51B` = **`+16.23B`** (`100.7%` of the `+16.12B` net gap); Top-5 Rust `44.89B` vs NG `32.64B` = **`+12.25B`** (`76.6%` of the `+15.99B` Top-5 gap). The three indented sub-rows below are **non-comparable across engines** and are shown strictly as **Rust-side absolute cost pools** from which §6 derives per-stage reach.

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

Three structural ceilings block further micro-patches:
1. **Saturated `x86_64` register allocation & wide-arity helper ABI**: `run_frame_dispatch::<false>` is `14,880 B` (`subq 152`, `230 (%rbp)` refs, `86` code `callq`s incl. `27× drop_erased_header`). Only `%rbx` (`regs_ptr`) and `%r12` (`pc`) stay loop-carried; `%r13/%r14/%r15` are clobbered as call temps, forcing `active_ref` (`80` refs) and `frame` (`66` refs) onto the stack (`62–64%` of stack accesses). Meanwhile `try_fast_global_op` (10 args), `try_binary_slow` (8 args), and `try_compare_jump_false_general` (8 args) spill args onto the stack and blocked S18.3 / S19.2 Part B.
2. **Fragmented execution & dual frame stacks**: `FastFrame` (shadow stack) vs `FrameHeader` + `ActiveFrameCache` + `ColdFrame` creates 5 call tiers, 3 return tiers, `4.30M` Dev10 materializations (`8.41M` flushed frames), `0` fast calls from top-level scripts (`SLOW = true`), and heavy Tier-0 calls (`recursive_call_tree` `34.4%` in `call_return`).
3. **Runtime-decided bindings + non-intrusive GC + uncached string keys**: `LoadLocal`/`StoreLocal`/`try_fast_global_op` dynamically test static `BindingPlan` facts; dead loop `BindingBoundary` burns `60.4%` of `bitops-bitwise-and`; `meriyah` spends `12.5%` leaf / `~14.2%` inclusive stack in double-triggered 3-pass `HashMap` GC plus `9.3%` in `strings_keys`.

QuickJS-Rust already **beats NG by `-11.36B` on `allocation`** and matches NG on hot micro-ops. Lifting these structural ceilings moves all lanes below `1.00×` NG.

---

## 2. Axis 1: Sound Low-Arity Context & Zero-Exit Dispatch on `x86_64`

Copying NG's monolithic `JS_CallInternal` shape caused four recorded `regs_ptr`-eviction rollbacks (`S12.0`, `S12.2`, `S13.4`, Stage 11). We must shrink `run_frame_dispatch` while keeping rare ops from bouncing back through `Vm::dispatch` — **and preserve strict Rustonomicon aliasing soundness**.

### 2.1 Sound Low-Arity Context & Aliasing Proof (Built on `unchecked` + `ActivationBorrow`)

**Why `&mut Vm` + `regs: *mut Value` is unsound**: `Vm` owns `&mut RuntimeServices`, which owns `active_storage: FrameStorage` (backing `registers`, `frames`, `fast_frames`, `fast_actives`). Holding `&mut Vm` (which carries LLVM `noalias`) simultaneously with a live raw pointer `regs: *mut Value` into `active_storage.registers` violates Stacked Borrows / Tree Borrows: touching `&mut Vm` asserts exclusive access over `active_storage`, invalidating `regs`.

The codebase already solved this correctly in [unchecked/mod.rs](../../crates/qjs-runtime/src/bytecode/vm/unchecked/mod.rs) and [fast_frame.rs](../../crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs): `enter_fast_segment` (`fast_frame.rs:1510`) borrows `&mut FrameStorage` once, hands `run_frame_dispatch` a **shared** `ctx: &FastCtx<'c>` (containing only raw pointers + `&'c Cell<_>`, zero `noalias` over registers) plus branded handles `RegWindow<'s, 'r>` (sole exclusive owner of the active register window), `FrameRef<'s, 'c>`, `ActiveRef<'s, 'c>`, and `Pc<'s>`, and drops `RegWindow` before any code forms `&mut FrameStorage` or `ActivationBorrow::Frame(idx)` (`vm_context.rs:33`).

We preserve that exact discipline across **two strictly disjoint aliasing phases**:

#### Phase 1 — Segment-resident `DispatchCtx<'s, 'r, 'c>` (for non-reentrant slow helpers; zero `&mut Vm`)

```rust
#[repr(C)]
pub(in crate::bytecode::vm) struct DispatchCtx<'s, 'r, 'c> {
    ctx: &'c FastCtx<'c>,          // shared borrow (replaces `ctx: &FastCtx<'c>` at dispatch.rs:77)
    frame: FrameRef<'s, 'c>,       // replaces `frame: FrameRef<'s, 'c>` at dispatch.rs:78
    regs: RegWindow<'s, 'r>,       // replaces `regs: RegWindow<'s, 'r>` at dispatch.rs:79 (sole exclusive window owner)
    active: ActiveRef<'s, 'c>,     // replaces `active_ref: ActiveRef<'s, 'c>` at dispatch.rs:80
    pc: Pc<'s>,                    // replaces `pc: Pc<'s>` at dispatch.rs:81
}
```

- **Aliasing proof**: `DispatchCtx` contains **zero `&mut Vm`** and **zero `&mut FrameStorage`**. Every field is an existing branded type from `unchecked`. Passing `&mut DispatchCtx<'s, 'r, 'c>` to a non-reentrant helper (`try_binary_slow`, `try_compare_jump_false_general`, `try_fast_global_op`) transfers sole exclusive access to `RegWindow<'s, 'r>` and shared access to `&FastCtx<'c>` with zero aliasing overlap.
- **Hot-loop register residency**: Inside the hot inline `'inner` loop, `regs`, `pc`, `frame`, and `active` remain **loop-local SSA variables** (NOT accessed through an indirect `&mut DispatchCtx` pointer on every hot op). `DispatchCtx` is materialized on the stack only on the cold edge calling an out-of-line helper, and local variables are updated on return — OR, if kept in a single struct, the ASM pre-gate must explicitly verify LLVM promoted `regs`/`pc` into callee-saved GPRs with zero per-op memory reloads.

#### Phase 2 — Lexical two-phase `'reload` / `'inner` loop (for re-entrant `COLD_TABLE` ops; Stage A3+)

Ops that can run JS getters/proxies, allocate frames via `ActivationBorrow::Frame(top_idx)`, or grow `FrameStorage` (`EnumerateKeys`, `ForInKeyIsEnumerable`, `New`, cold `Call`/`Return`, `DeleteProp`, `Throw`) require `&mut Vm`. Instead of holding `&mut Vm` alongside `RegWindow`, `run_frame_dispatch` uses a **borrow-checker-enforced lexical scope boundary** inside the single dispatch function:

```rust
'reload: loop {
    // Phase 1: borrow `vm` exclusively to mint branded handles (`FastCtx`, `FrameRef`,
    // `RegWindow`, `ActiveRef`, `Pc`). No `&mut Vm` exists anywhere inside `'inner`!
    let slow_inst: RegInst = {
        let (ctx, mut frame, mut regs, mut active, mut pc) = enter_window(vm);
        'inner: loop {
            // ~16-20 hot zero-call ops inline on local `regs`/`pc`/`frame`/`active`.
            // Non-reentrant slow helpers build `&mut DispatchCtx` on the cold edge (3 GPRs).
            // Any re-entrant / rare op commits `pc` (and flushes FastFrame pre-Stage B)
            // and breaks `'inner`:
            //   _ => { commit_window_pc(&ctx, frame, pc); break 'inner inst; }
        }
    }; // <--- `RegWindow`, `FrameRef`, `ActiveRef`, `FastCtx` DROP HERE! Provenance returns to `vm`.

    // Phase 2: `vm: &mut Vm` now holds SOLE exclusive access — zero aliasing UB!
    // `ActivationBorrow::Frame(top_idx)` and `FrameStorage` growth are 100% sound and Miri-clean.
    match COLD_TABLE[slow_inst.op as usize](vm, slow_inst) {
        Step::Continue => continue 'reload, // refreshes local handles directly inside this function
        Step::ReturnTop(val) => return Ok(Completion::Return(val)),
        Step::Throw(err) => return Err(err),
    }
}
```

- **Why this is sound**: Phase 1 and Phase 2 have non-overlapping lexical lifetimes enforced by Rust's borrow checker. No raw pointer into `active_storage` survives across the Phase 1 → Phase 2 boundary; `COLD_TABLE` handlers receive exclusive `&mut Vm` cleanly, and `continue 'reload` re-mints fresh branded handles directly inside `run_frame_dispatch` without bouncing back to `Vm::dispatch`.

### 2.2 Exact System V `x86_64` Handler ABI & Tail-Call Verification

- `RegInst` is **12 bytes** (`#[repr(C)]`, `reg_code.rs:261-274`), classified `INTEGER, INTEGER` under System V AMD64, so passing `RegInst` by value occupies **2 GPRs (`%rsi`, `%rdx`)**.
- Therefore, both Phase-1 handlers `fn(&mut DispatchCtx<'s, 'r, 'c>, RegInst) -> FastStep` and Phase-2 handlers `fn(&mut Vm, RegInst) -> Step` use **3 GPRs (`%rdi`, `%rsi`, `%rdx`)** — well under the 6 System V GPR parameter registers (`%rdi, %rsi, %rdx, %rcx, %r8, %r9`), with **zero stack-arg pushes** (fixing `try_fast_global_op`'s 4 stack pushes and `try_binary_slow`/`try_compare_jump_false_general`'s 2 stack pushes).
- **Important stable-Rust caveat**: Stable Rust 1.95 has no guaranteed `become` tail call. Dropping arity from 8–10 args to 3 GPRs removes the stack-arg ABI barrier (S19.2 Part B) and makes sibling tail calls **eligible**, NOT guaranteed. Every stage relying on sibling tail calls (Stage A2 `try_binary_slow` router, etc.) **must verify actual `jmp` (not `callq`) in `x86_64` disassembly** in its local ASM pre-gate.

### 2.3 Comparing Dispatch Loop Structures on Stable Rust 1.95

*(Constraints: stable Rust 1.95 only — no nightly `become`, no C/FFI, no inline asm beyond the existing zero-instruction `pin_dispatch_regs` hint.)*

| Option | Loop Shape | Hot-Op Dispatch Cost | `x86_64` Frame / Spill Behavior | Verdict |
| --- | --- | --- | --- | --- |
| **A. Minimal-inline `match` + 3-GPR handlers** | Single `match` with ~20 hot arms + ~120 cold arms each calling a helper | 1 indirect jump (`jmp *table`) | ~120 distinct `callq` sites still inhabit the same LLVM CFG (`subq` ~96–136); fragile as Stage C adds opcodes. | Viable, but fragile. |
| **B. Full 256-entry handler table** | `loop { match TABLE[op](...) { ... } }` | 1 indirect `callq` + `ret` on **every** op | Loop is ~12 insns (`subq <= 32`, `(%rbp) <= 4`) — **`152/230` bound becomes irrelevant**. Risk: +3–6 cycles/op on tight ALU loops (`big.js`, `matter-js`). | Clean **automatic fallback** if Option C fails ASM pre-gate. |
| **C. Hybrid: Tiny inline `match` + `_ => COLD_TABLE[op]` (Recommended)** | `'inner` handles **only** ~16–20 zero-call hot ops inline (local/const/int-ALU/branch/fast-return/monomorphic `GetPropNamed`); **all ~120 remaining ops break `'inner` into ONE `_ =>` arm** invoking `COLD_TABLE[op](vm, slow_inst)` | **Zero-call indirect jump** on ~75–85% of dynamic ops; 1 indirect call on cold/rare ops (which already exited or called out!) | CFG collapses from `187` arms / `86 callq`s (`14,880 B`) to **~20 arms / `<= 6 callq`s (`~4–6 KB`)**. Only 1 `COLD_TABLE` call site exists outside `'inner`, and `27× drop_erased_header` collapses to 1 cold helper (Stage A1). Target `subq <= 96`, `(%rbp) <= 80`, with `regs`/`pc` confirmed in callee-saved GPRs in ASM. | **Primary design.** Hot-op speed of Option A + permanent immunity to opcode-count bloat. |

---

## 3. Axis 2: One Uniform Compile-Time Call & Return Protocol (Stage B)

Targets Rust's **`12,705.2M` `call_return` pool** (`10.6%` of Dev10 Rust; `10,974.1M` = `16.9%` of Top-5 Rust) and the remainder of Rust's **`7,524.5M` `loop_exits` pool** (`8.41M` materialized frames), plus `top_level_function_call` (`16.17B` Rust: `3.92B` `loop_exits` + `2.49B` `call_return` + `7.34B` `SLOW`-mode `binding_slow`), `recursive_call_tree` (`3.08B / 8.95B = 34.4%` `call_return`), `controlflow-recursive` (`44.7%` `call_return`), and `captured_write` (`34.1%` `call_return`).

### 3.1 Compile-Time Fixed `FrameTemplate` & Single `ExecFrame` Stack

Replace `DirectLeafTemplate` + `FAST_CALL_*` bitmasks with one immutable `FrameTemplate` on `Bytecode`:
- `reg_count: u16`, `param_count: u16`, `param_base: u16` (`NO_REG` if pattern/rest), `this_slot: u16`, `arguments_slot: u16`, `cell_init_range: (u16, u16)` (contiguous local slots needing fresh `BindingCell`s on entry), and `flags: FrameFlags` (`STRICT`, `CONSTRUCT_BASE`, `CONSTRUCT_DERIVED`, `ARROW_LEXICAL_THIS`, `HAS_HOME_OBJECT`, `HAS_REST_OR_DEFAULTS`, `NEEDS_DYNAMIC_SCOPE`).

Eliminate the parallel `FastFrame` shadow stack completely: **every JS frame is a single compact `ExecFrame` (`<= 64 B`, `#[repr(C)]`) pushed directly onto `frame_bank.frames`**:
- Fields: `base: u32`, `reg_count: u16`, `caller_dst: u16`, `saved_pc: u32`, `flags: u16` (`CONSTRUCT`, `CONSTRUCT_DERIVED`, `HAS_CELLS`, `HAS_AUX`), `argc: u16`, `callee: *const FunctionData` (rooted in `prefix[0]`), `upvalues_ptr: *const UpvalueCellPtr` (borrowed directly from `callee.upvalues`, **zero `Vec` clone**), `aux_idx: u32` (`NONE` for 99% of frames; side-table `ColdFrameAux` only for `eval`/`with`/generators/rest-args).
- **Zero `ActiveFrameCache` 136 B per-call copies** (`install_owned_callee_active` deleted) and **zero `materialize_fast_frames`** (since `frame_bank.frames` *is* the live stack!).

### 3.2 All Ordinary JS Calls & Returns Inside Dispatch

1. **Ordinary, method, and `SLOW`-caller → fast-callee calls**: Remove `allow_fast_calls = !SLOW` (`vm.rs:443`). Top-level scripts call JS functions via the same in-dispatch push (`top_level_function_call` drops `100,002` outer-loop bounces to `0`). One `push_js_frame` handles ordinary calls and methods (coercing sloppy `this` only when `!STRICT && uses_this && !is_object`).
2. **Capturing closures (`75.8%` of `k0x01` fallbacks)**: `ExecFrame` borrows `callee.upvalues` directly (zero `Vec` clone) and initializes `cell_init_range` slots with fresh `BindingCell`s in-dispatch — bypassing `prepare_full_frame_into_storage` (`3,850i`) and `Box<ColdFrame>`.
3. **`arguments` (`14.6%` of `k0x01`, `127k` Dev10 `ArgMat`)**: When `arguments_slot != NO_REG`, raw args stay in a contiguous arg slice while `regs[arguments_slot]` holds an unmaterialized sentinel; JS `arguments` materializes lazily only on `GetArguments`.
4. **`new` / `Construct` (Stage 19 `S19.6` coordination)**: `RegOp::New` routes through `COLD_TABLE` (zero `'inner` bloat) into `op_new(&mut Vm, inst) -> Step`, allocating receiver from the constructor's cached `prototype` + initial `Layout` and pushing an `ExecFrame` with `CONSTRUCT` (or `CONSTRUCT_DERIVED` with TDZ `this`). If Stage 19 lands `S19.6`, Stage B replaces its separate trampoline with `op_new`; if skipped, Stage B delivers the `1.31M` materialization win directly.
5. **`super` (`9.3%` of `k0x01`)**: `SuperGet`/`SuperCall` read `callee.home_object` directly from `ExecFrame` without `ColdFrame` or `ActivationContext`.
6. **Unified Return**: Inline `'inner` `RegOp::Return` (when `depth > boundary_depth && flags == 0`) clears written regs, pops `ExecFrame`, writes `caller_dst`, and switches local `regs`/`pc`/`frame` in ~25–35 insns (vs `190i` `FastCtx::try_fast_return` + `642i` `try_fast_return_to_caller`). Cold returns (`CONSTRUCT`, `CONSTRUCT_DERIVED`, `HAS_AUX`, `boundary_depth`) route to `COLD_TABLE` `return_slow(&mut Vm, inst)`.
7. **Native calls & T4 callbacks (`14.25M` `Native`, `1.50M` `ShStk`)**: Native calls run directly from `COLD_TABLE` without materializing any JS frames; T4 callbacks simply push an `ExecFrame` at `boundary_depth = current_depth` and enter the same `run_frame_dispatch`.

### 3.3 Explicit Deletions Enabled by Stages A3 + B

- Delete `FastFrame`, `FastCtx` call/return trampolines, and `materialize_fast_frames` (`fast_frame.rs`, ~1,800 lines).
- Delete `DirectLeafTemplate` and `FAST_CALL_*` multi-tier flags (`vm_call_fast.rs`, ~1,075 lines).
- Delete outer `Vm::dispatch` bounce loop (`vm.rs:420-820`) and 136 B `ActiveFrameCache` copy/flush machinery.
- Delete `enter_indexed_function_activation` vs `enter_function_activation` split (`vm_call.rs:1026-1365`) and `eval_shared_stack_direct_leaf` duplication (`vm.rs:159-316`).

---

## 4. Axis 3: Compile-Time Binding & Operand Decisions (Stage C)

Targets Rust's **`7,953.0M` `binding_slow` pool** (`6.7%` of Dev10 Rust; `4,615.7M` Top-5 Rust; `2,519.7M` `diff`; `1,849.6M` `immutable`; `517.5M / 856.3M = 60.4%` on `bitops-bitwise-and`; `135.8M / 347.3M = 39.1%` on `math-partial-sums`; `5,729.1M / 10,277.5M = 55.7%` on `global_read`; `1,500.7M / 7,908.3M = 19.0%` on `captured_write`).

### 4.1 Distinct Compile-Time Opcodes

`BindingPlan` already classifies every variable reference at compile time. Emit distinct opcodes instead of runtime flag probes:
- **Private local**: `LoadReg` / `StoreReg` / `MoveReg` (inline `'inner`, zero `FLAG_*_STATIC` or `fast_read_slot_hot` bitmask checks).
- **Received upvalue**: `LoadUpvalue(dst, u)` / `StoreUpvalue(u, src)` → direct `(*upvalues_ptr.add(u)).get()/set()` (with `LoadUpvalueTdz` only when `BindingPlan` cannot prove initialization).
- **Own captured cell**: `LoadCell(dst, c)` / `StoreCell(c, src)` → direct `regs[c].as_cell().get()/set()`, deleting the 12-guard `load_local_slow` hot cascade.
- **Clean global**: `LoadGlobalCached(dst, site)` / `StoreGlobalCached(site, src)` (in functions statically free of `eval`/`with`/imports/sloppy-fallback) → single `global_shape` guard + direct slot load/store (vs `try_fast_global_op`'s `2,776i` / 8-guard check); miss routes to `COLD_TABLE`.
- **Dynamic scope**: `LoadDynamic` / `StoreDynamic` (`COLD_TABLE`), emitted ONLY when `eval`, `with`, or live module imports exist in the lexical chain.
- **Static-operand ALU/Compare/Props**: Compiler loads captured operands into temps before ALU/Compare (removing `fast_read_*_hot` tests across `Binary`, `CompareJumpFalse`, `Unary`, `GetMethodNamed`, `CallLocal`, `Return`); add inline int32 `BitAnd`/`BitOr`/`BitXor`/shifts (`crypto-md5` `1.65×`); split static `GetLength` from `GetPropNamed`.
- **Dead loop `BindingBoundary` elision**: Omit `BindingBoundary` when a loop creates no closures capturing per-iteration `let`/`const` bindings and contains no `eval`/`with` (eliminating `1.80M` on `bitops-bitwise-and`, `762k` on `math-partial-sums`, `300k` on `captured_write`, and most of `6.79M` Dev10 `BindBnd`).

### 4.2 Protected Architectural Boundary Proof (`docs/design/env-model-rewrite.md`)

**Strictly preserved**: locals remain slot-indexed registers in the frame window; captured variables remain shared `BindingCell`s at fixed upvalue indices (`callee.upvalues[u]`). Zero per-call name-keyed snapshots, zero name maps on normal calls, zero legacy applyback. `BindingPlan` drives compile-time opcode selection; `eval`/`with` stay isolated in `LoadDynamic`/`StoreDynamic` + `ColdFrameAux`.

---

## 5. Later Stages: Cycle GC & Property-Key / Enumeration

### 5.1 Stage D — Cycle GC Trigger Hygiene (D1) & Intrusive `HeapHeader` Collector (D2)

Targets Rust's **`1,518.7M` `gc` pool** on Dev10, concentrated in **`meriyah/parse` (`1,141.4M = 12.5%` leaf / `~14.2%` inclusive stack)**, `cdjs` (`581.5M = 10.7%`), and `papaparse` (`377.3M = 4.3%`) ([diagnostics §6.1](../diagnostics/T077-structural-ng-gap/README.md#61-cycle-gc-attribution-meriyahparse-125-leaf--142-inclusive-stack-vs-ng-5)).
- **D1 (Safe Rust, `0.5–1 eng-wk`)**: Replace fixed `AUTO_GC_DEBT_THRESHOLD = 32_768` (`gc.rs:148`) with a live-heap-proportional threshold matching NG (`max(MIN, live + live / 2)`), and eliminate the back-to-back double GC on exit (`drain_promise_jobs_with_mode` + `teardown_when_orphaned` with zero intervening allocations).
- **D2 (Confined `unsafe` + Miri, `2–3 eng-wk`)**: Embed intrusive doubly-linked list pointers + `gc_trial_rc: u32` + `gc_color: u8` in `HeapHeader` for cycle-capable objects, deleting the 6 `WeakBucket` Vecs, per-allocation `Weak::downgrade`, `Weak::upgrade`, and `GcIdentityMap` `hashbrown::HashMap` (matching NG `JS_RunGC`, `quickjs.c:6958-7089`). Confined to one `#[allow(unsafe_code)]` module with `// SAFETY:` proofs, `debug_assert!` checks, and Miri unit tests per `AGENTS.md`.

### 5.2 Stage E — Cached-Atom `JsString` & `KeyId`-Native Enumeration (`1.5–2 eng-wk`)

Targets Rust's **`4,787.4M` `strings_keys` pool** (`4.0%` of Dev10 Rust: `moment 2,079.3M`, `papaparse 970.1M`, `meriyah 847.1M`, `diff 842.9M`) plus `8.32M` Dev10 `property_text_probes` ([diagnostics §6.2](../diagnostics/T077-structural-ng-gap/README.md#62-property-key--enumeration-attribution-strings_keys-30376m-dev10-8471m-meriyah-15883m-moment-7640m-diff)).
1. Add interior-mutable `Cell<u32>` `cached_key_id` + cached 32-bit hash on heap `JsString`s so dynamic `obj[str]` (`GetProp`/`SetProp`) bypasses `AtomTable` byte hashing on hit.
2. Upgrade `EnumerateKeysCache` to 4-entry polymorphic `(LayoutId, proto_epoch) -> Arc<[KeyId]>` inside `COLD_TABLE`; skip `NameSet<JsString>` entirely when prototype chain has 0 enumerable keys (else dedup by `KeyId`), and pass `KeyId` directly to `ForInKeyIsEnumerable`.

---

## 6. Bisectable Staged Migration Plan, Sizing & Rust-Side Reach

All reach ranges below are **estimated from measured Rust-side absolute instruction pools** at `64bb7ac5` (Dev10 Rust total = `119,461.1M`; directional arm64 — **never** M1 acceptance gates). Every sub-step is independently screenable, requires a frozen performance unit plan, and is adjudicated only on the iMac v7 6-layout panel.

| Stage | Size (eng-wk) | Scope & Deletions | Stage B Prereq? | Mandatory Local `x86_64` v7 ASM Pre-Gate | Directional Expected Reach (Derived from Rust Absolute Pool) | Correctness & iMac v7 Verification |
| --- | :---: | --- | :---: | --- | --- | --- |
| **A1** | 0.5–1 | Collapse `27×` inlined `drop_erased_header` in `dispatch.rs` into one `#[cold] #[inline(never)]` overwrite-drop helper. No ABI or loop change. | No *(run first for headroom)* | `drop_erased_header` calls `27 → <= 2`; padded size `< 14,880 B`; `subq <= 152` (target `<= 136`), `(%rbp) <= 230` (target `<= 190`); `%rbx`/`%r12` preserved. | `dispatch_core` (`62.51B`): **Dev10 `-0.2% .. -0.6%`** insns (`0.2–0.7B`); primary payoff is `x86_64` spill/i-cache headroom. | `check.sh`, `compare-qjs.sh`, Test262; iMac v7 screen confirming zero regression + freed ASM budget. |
| **A2** | 1–1.5 | Introduce Phase-1 `DispatchCtx<'s,'r,'c>` (zero `&mut Vm`); convert **only** the 3 arity walls (`try_binary_slow`, `try_compare_jump_false_general`, `try_fast_global_op`) to 3-GPR `(&mut DispatchCtx, RegInst)`, unblocking S18.3/S19.2 captured `StrictEq`/`StrictNe`. | Soft *(establishes `DispatchCtx`)* | `run_frame_dispatch` `<=` A1 `subq`/`(%rbp)`; **0 stack-arg `pushq`** at the 3 call sites; **`regs`/`pc` verified in callee-saved GPRs** on hot inline arms; **`try_binary_slow` router disassembly confirms `jmp` (not `callq`)**; numeric/cmp helpers stay `<= 72/80` and `<= 56/23`. | `binding_slow` (`7.95B`) + S19.2 bounces in `loop_exits` (`7.52B`): **Dev10 `-1.0% .. -2.5%`** (`1.2–3.0B`); `global_read` `-10% .. -25%`, `bitops` `-10% .. -20%`. | Same + Test262 binary/comparison/global slices; iMac v7 formal. |
| **A3** | 2–3 | Hybrid `'reload` / `'inner` zero-exit dispatch (Option C: ~18 inline ops + `_ => COLD_TABLE[op](vm, inst)`). Deletes outer `Vm::dispatch` bounce for depth-0/rare ops. | **Hard prereq** | `run_frame_dispatch` `~4–6 KB`, **`subq <= 96`, `(%rbp) <= 80`**; disassembly confirms `regs_ptr`, `pc` (and `frame`/`active`) in callee-saved GPRs with **zero per-op reloads from `DispatchCtx`** on hot inline arms; single `COLD_TABLE` call outside `'inner`. *(Fallback: Option B full table.)* | `35–55%` of Rust `loop_exits` (`7.52B` → `2.6–4.1B`): **Dev10 `-2.2% .. -3.5%`** insns + estimated `3–6%` `x86_64` wall lift on spill-heavy cases (`lodash`, `moment`, `immutable`). | Same + Miri check on `unchecked` segment boundary; iMac v7 6-layout formal + held-out non-regression. |
| **B** | 4–6 | Uniform compile-time `FrameTemplate` + `ExecFrame` on `frame_bank`; in-dispatch ordinary/capturing/`arguments`/`new` (absorbs/subsumes `S19.6`)/`super`/`SLOW`-caller calls; unified return & T4 callbacks. Deletes `FastFrame`/`FastCtx`/`materialize_fast_frames`, `DirectLeafTemplate`, `ActiveFrameCache` copies. | — | `run_frame_dispatch` stays within A3 bound (`subq <= 96`, `(%rbp) <= 80`, `regs`/`pc` callee-saved); inline hot `Return` `<= 40` insns. | Remaining `loop_exits` (`~3.4–4.9B`) + `40–60%` of Rust `call_return` (`12.71B` → `5.1–7.6B`): **Dev10 `-7.1% .. -10.5%`** (`8.5–12.5B`; Top-5 `-11% .. -17%`); `top_level_fn` `-60% .. -70%`, `recursive_call_tree` `-20% .. -30%`. | Same + Test262 `call`/`new`/`super`/`arguments`/`class`/`eval` + recursion limits; iMac v7 formal (`MatEv` deleted, `GenFrm` `-90%+`). |
| **C** | 3–4 | Distinct compile-time binding/operand opcodes (`LoadReg`/`LoadUpvalue`/`LoadCell`/`LoadGlobalCached`/`LoadDynamic`), int32 bitwise ops, `GetLength`, dead loop `BindingBoundary` elision. Deletes `FLAG_*_STATIC` & 12-guard hot `load_local_slow`. | — | `run_frame_dispatch` stays within A3 bound (`subq <= 96`, `(%rbp) <= 80`); `LoadGlobalCached` inline path `<= 8` insns. | `50–75%` of remaining Rust `binding_slow` (`7.95B` → `4.0–6.0B`): **Dev10 `-3.3% .. -5.0%`**; `bitops` `-55% .. -70%`, `math-partial-sums` `-30% .. -45%`, `crypto-md5` `-20% .. -30%`, `global_read` `-35% .. -50%`. | Same + Test262 `let`/`const`/`var`/`with`/`for`/`eval`/`module` + env-model invariant tests; iMac v7 formal (`BindBnd` `-90%+`). |
| **D1 / D2** | 0.5–1 / 2–3 | D1: live-proportional GC threshold + fix double exit GC. D2: intrusive `HeapHeader` linked list + mark/trial-rc, deleting `WeakBucket` Vecs & `GcIdentityMap`. | — | N/A (not in dispatch). | `55–80%` of Rust `gc` (`1.52B` Dev10; `1.14B` `meriyah`, `0.58B` `cdjs`): **Dev10 `-0.7% .. -1.0%`**, **`meriyah` `-8% .. -11%`**, `cdjs` `-5% .. -8%`. | Same + cycle-GC stress tests + **Miri** on D2 intrusive `HeapHeader`; iMac v7 formal + peak RSS gate. |
| **E** | 1.5–2 | Cached `KeyId`/hash on `JsString`; 4-entry polymorphic `KeyId` `EnumerateKeysCache` skipping `NameSet<JsString>` on clean proto chains; `KeyId` `ForInKeyIsEnumerable`. | — | N/A (not in dispatch). | `50–75%` of Rust `strings_keys` (`4.79B` Dev10): **Dev10 `-2.0% .. -3.0%`** (`2.4–3.6B`), **`meriyah` `-6% .. -9%`**, `moment` `-4% .. -7%`, `diff` `-3% .. -5%`. | Same + Test262 `for-in`/`Object.keys`/Proxy `ownKeys`; iMac v7 formal (`property_text_probes` `-70%+`). |

**Cumulative directional reach (A1–E)**: **~`-16.5% .. -26%`** on Dev10 retired instructions (moving `1.156×` → `~0.85–0.96×` NG, plus `x86_64` spill wall recovery from A1/A3 closing iMac's `1.27×` wall gap below `1.00×` NG), while resolving every current `>1.2×` outlier across Dev, Ext45, Broad, and Sentinel.

---

## 7. Key Risks & Mitigations

1. **A2/A3 LLVM register promotion or tail-call misses**: Mitigated by mandatory local `x86_64` v7 ASM pre-gates checking actual `jmp` (not `callq`) and zero per-op memory reloads on hot inline arms. Escape hatches: shrink A3 inline op set (18 → 12 ops) or switch to Option B full 256-entry handler table.
2. **A3/B `ExecFrame` micro-call regression (`recursive_call_tree`)**: Keep `ExecFrame <= 64 B` and inline `flags == 0` return `<= 40` insns; screen `recursive_call_tree` on the first Stage B build before adding `arguments`/`new`/`super`.
3. **Stage C `eval`/`with`/TDZ edge cases**: Keep `LoadDynamic`/`StoreDynamic` isolated in `COLD_TABLE` and verify full Test262 lexical/eval/with coverage.
4. **Stage D2 intrusive `unsafe` GC & peak RSS**: Land safe D1 first (captures >50% of `meriyah`'s GC win immediately); require Miri-clean unit tests and bounded iMac peak RSS for D2.
5. **Stage 19 merge coordination (`S19.4`/`S19.5`/`S19.6`)**: Stage 19 lands first on `main`; A1/A2/A3 rebase cleanly on top (`S19.4` orthogonal, `S19.5` slots into `COLD_TABLE`, `S19.6` either unified into or delivered by Stage B).
