# T077 Structural QuickJS-NG Gap Closure — Design Draft (`64bb7ac5`)

- **Status**: **DRAFT (not frozen — Phase 0 inventory & design proposal only; zero runtime code changes)**
- **Base revision**: `64bb7ac5fe96a4cc044589c57fe0900dca8f1d07` (`main`)
- **Evidence packet**: [T077-structural-ng-gap diagnostics](../diagnostics/T077-structural-ng-gap/README.md)
- **Protected boundary**: [env-model-rewrite.md](../../docs/design/env-model-rewrite.md) (slot-indexed locals + shared upvalue `BindingCell`s; never reintroduce per-call name-keyed snapshots)
- **Formal gate authority**: [imac-x86_64-rust1.95-fat1-layout-v7.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json) (`codegen-units=1`, `lto="fat"`, `opt-level=3`, `panic="abort"`, `--features agents`). All local `aarch64` profiles cited below are **directional only** and establish **zero acceptance gates**.
- **Stage 19 coordination**: [Stage 19](T077-exec-core-stage19.md) owns `S19.4` (dynamic-append shared-transition promotion), `S19.5` (out-of-line `GetProp`/`GetPropNamed`), and `S19.6` (`RegOp::New` trampoline). This draft does **not** assume `S19.6` is cancelled; Stage B below absorbs `S19.6` if it lands or subsumes it if skipped.

---

## 1. Executive Diagnosis: Why Micro-Fixes Cannot Close the NG Gap

Stage 17 iMac formal standing vs QuickJS-NG (`rust/NG` wall time, `>1` slower): Dev10 `~1.27×` (`immutable 1.73`, `meriyah 1.72`, `lodash 1.60`, `moment 1.48`, `graphlib 1.23`, `js-yaml 1.20`, `diff 1.19`), Ext45 `~0.91×` with severe tail outliers (`bitops-bitwise-and 3.0`, `math-partial-sums 1.91`, `crypto-md5 1.70`, `controlflow-recursive 1.46`), Broad (`top_level_function_call 3.15`, `global_read 1.50`, `captured_write 1.34`), Sentinel (`recursive_call_tree 1.45`).

Fresh `64bb7ac5` local `aarch64` attribution (`profile_gap.py --profile --sample-repeats 3`, **directional only**; full 23-case matrix in [diagnostics §5](../diagnostics/T077-structural-ng-gap/README.md#5-directional-rust-vs-ng-attribution-64bb7ac5-task-2)) shows why:

| Execution Bucket (Dev10, `64bb7ac5` arm64 directional) | Rust (M insns) | NG (M insns) | `Rust − NG` (M) | Share of Net Gap (`+16.12B`) |
| --- | ---: | ---: | ---: | ---: |
| `call_return` (5 call tiers + 3 return tiers) | 12,705.2 | 1,795.6 | **+10,909.6** | **+67.7%** |
| `loop_exits` (`Vm::dispatch` + `materialize_fast_frames`) | 7,524.5 | 0.0 | **+7,524.5** | **+46.7%** |
| `binding_slow` (runtime-decided local/cell/global/boundary) | 7,953.0 | 1,797.3 | **+6,155.8** | **+38.2%** |
| `property_ic` (IC misses + non-object / keyed overhead) | 11,485.0 | 8,014.8 | **+3,470.2** | **+21.5%** |
| `strings_keys` (`EnumerateKeys` + `JsString` hashing) | 4,787.4 | 1,749.8 | **+3,037.6** | **+18.8%** |
| `gc` (double-GC on exit + 3-pass `HashMap` cycle collector) | 1,518.7 | 663.4 | **+855.2** | **+5.3%** (`26.5%` on `meriyah`) |
| `builtins` + `other` | 4,694.4 | 6,964.0 | -2,269.6 | -14.1% |
| `dispatch_core` (hot inner loop) | 62,513.3 | 64,717.7 | -2,204.3 | -13.7% |
| `allocation` (heap allocation) | 6,279.7 | 17,635.8 | **-11,356.2** | **-70.4%** |

*(Top-5 slower Dev library-load parse/compile measured separately via `/usr/bin/time -l`: `1,609M` vs `627M` = `+982M`, only `6.1%` of the `+15,994M` Top-5 gap. Steady-state execution is ~94% of the gap.)*

Three structural walls explain why T077 Stages 11–19 hit diminishing returns:
1. **Fragmented execution & dual frame stacks**: `FastFrame` (shadow stack inside `run_frame_dispatch`) vs `FrameHeader` + `ActiveFrameCache` + `ColdFrame` (outer `Vm::dispatch`) creates 5 call tiers, 3 return tiers, `4.30M` Dev10 materialization events flushing `8.41M` frames, `0` in-dispatch calls from top-level scripts (`SLOW = true`), and even Tier-0 calls running ~34% heavier than NG's `JS_CallInternal` (`recursive_call_tree 1.38×`).
2. **Saturated `x86_64` register allocation & wide-arity helper ABI**: `run_frame_dispatch::<false>` is `14,880 B` (`subq 152`, `229/230 (%rbp)` refs, `86 callq` sites including `27×` inlined `drop_erased_header`). Only `%rbx` (`regs_ptr`) and `%r12` (`pc`) stay loop-carried; `%r13/%r14/%r15` are overwritten as call-surviving temps across the 86 calls, forcing `active_ref` (`80` refs) and `frame` (`66` refs) to spill (`63.8%` of all `(%rbp)` accesses). Meanwhile `try_fast_global_op` (10 args), `try_binary_slow` (8 args), and `try_compare_jump_false_general` (8 args) exceed the 6 System V x86_64 GPR parameter registers, pushing stack args and blocking sibling tail calls (`S18.3`, `S19.2` Part B).
3. **Runtime-decided bindings + non-intrusive GC + uncached string keys**: `LoadLocal`/`StoreLocal` probe up to 12 runtime flags for facts `BindingPlan` already knows; `BindingBoundary` runs in loops with no escaping closures (`bitops-bitwise-and 3.52×`, `math-partial-sums 2.12×`); `meriyah` runs two back-to-back 3-pass `HashMap` cycle collections on exit (`~14.2%` of total runtime) plus `NameSet<JsString>` key hashing (`~10%`).

QuickJS-Rust already **beats NG by `-11.36B` on `allocation`** and matches NG on hot micro-ops. Lifting these structural ceilings moves Dev10, Ext, Broad, and Sentinel decisively **below `1.00×` NG**.

---

## 2. Axis 1: Zero-Exit Dispatch Loop Fitted to `x86_64`'s 16 Registers

**Why this lands first**: Every subsequent improvement (unified calls, rare ops staying in-loop, specialized binding opcodes) fails if `run_frame_dispatch::<false>` cannot hold its loop state in registers on `x86_64`. Copying NG's one-giant-function `JS_CallInternal` shape is the exact pattern that caused four rollbacks (`S12.0`, `S12.2`, `S13.4`, Stage 11).

### 2.1 Concrete `x86_64` Root Cause (`64bb7ac5`, v7 `RUST_RECIPE`)

Measured from `run_frame_dispatch::<false>` disassembly ([diagnostics §4.2](../diagnostics/T077-structural-ng-gap/README.md#42-why-run_frame_dispatchfalse-spills-on-x86_64)):
- **Cause 1 (27× inlined `drop_erased_header`)**: Every inline register write (`dst = val`) expands a refcount-decrement + cold `callq drop_erased_header` branch inside the dispatch body, fragmenting basic blocks and extending live ranges of operand temporaries across call sites.
- **Cause 2 (Wide scalar call signatures)**: Calling `try_fast_global_op` (10 args), `try_binary_slow` (8 args), `try_compare_jump_false_general` (8 args), and 30+ other multi-arg helpers forces LLVM to reserve `%r13/%r14/%r15` as per-arm spill-free call temps instead of pinning loop state.
- **Cause 3 (Separate `Vm::dispatch` bounce loop)**: Returning `FrameExit::SlowInst(pc)` to `Vm::dispatch::<false>` (`4,384 B`, `subq 376`) triggers `materialize_fast_frames` (`199i`), saves/reloads `ActiveFrameCache` (`136 B`), runs one op, and re-enters `run_frame_dispatch`.

### 2.2 Uniform Low-Arity Execution Context (`ExecState`)

Introduce a single pinned runtime context struct passed by `&mut ExecState` (**1 GPR: `%rdi`**) to every out-of-line handler:

```rust
#[repr(C)]
struct ExecState<'vm> {
    vm: &'vm mut Vm,           // runtime, global caches, frame_bank, call stack
    regs: *mut RawValue,       // current frame base pointer (synced only on slow/call)
    code: *const RegInst,      // current bytecode instruction array
    pc: u32,                   // synced before cold/call handlers, reloaded on return
    frame_idx: u32,            // index into unified frame_bank (no separate FastFrame!)
}

enum Step { Continue, ReturnTop, Throw }
```

Every out-of-line handler has the **identical 2-argument System V ABI**:
`fn(&mut ExecState, RegInst) -> Step` (`%rdi = &mut ExecState`, `%rsi = inst` — 2 registers, **zero stack args**, **100% sibling tail-call eligible**!).
- **Directly solves the S18.3 / S19.2 Part B `try_binary_slow` wall** (8 args → 2 args; `try_binary_slow_strict_eq`, `try_binary_slow_numeric`, `try_binary_slow_instanceof` become clean sibling tail calls with `0` stack pushes).
- **Directly solves the `try_compare_jump_false_general` saturation wall** (8 args → 2 args; separate 2-arg entry for captured operands).
- **Directly solves `try_fast_global_op`'s 4-stack-push call site** (10 args → 2 args).
- **Never exits the dispatch loop for rare ops**: `EnumerateKeys`, `ForInKeyIsEnumerable`, `New`, `Throw` (caught), `Typeof`, `DeleteProp`, `NewObject`, `Iterator*`, etc. all execute as `fn(&mut ExecState, RegInst) -> Step` and return `Step::Continue` directly to the inner loop (updating `state.pc`/`state.regs`/`state.code` only if a call/return/catch changed frame). The outer `Vm::dispatch` bounce loop is **deleted**; only top-level return / uncaught exception returns `Step::ReturnTop` / `Step::Throw` to `Vm::run_completion`.

### 2.3 Comparing Dispatch Loop Structures on Stable Rust 1.95

*(Constraints: stable Rust 1.95 only — no nightly `become` guaranteed tail calls, no C/FFI, no inline asm.)*

| Option | Loop Shape | Hot-Op Dispatch Cost | `x86_64` Frame / Spill Behavior | Verdict |
| --- | --- | --- | --- | --- |
| **A. Minimal-inline `match` + 2-arg handlers** | Single `match inst.op` with ~20 hot arms inline; ~120 cold arms each call `handler(&mut state, inst)` | 1 indirect jump (`jmp *table(%rip, op, 4)`) | Each of ~120 arms still sits in the same LLVM CFG; 120 distinct `callq` sites still force LLVM to compute liveness across a ~140-arm CFG (`subq` ~96–136). | Viable, but fragile as opcodes are added in Stage C. |
| **B. Full 256-entry handler table** | `loop { let inst = *code.add(pc); match TABLE[inst.op](&mut state, inst) { ... } }` | 1 indirect `callq` + `ret` on **every** op (including `Add`, `LoadLocal`, `Jump`) | Dispatch loop is ~12 instructions (`subq <= 32`, `(%rbp) <= 4`) — **`152/230` bound becomes completely irrelevant**. Risk: +3–6 cycles/op on tight ALU loops (`big.js`, `matter-js`, `empty_loop`). | Clean **automatic fallback** if Option C fails x86 ASM gate. |
| **C. Hybrid: Tiny inline `match` + `_ => TABLE[op]` (Recommended)** | `match inst.op` handles **only** the ~16–20 ultra-hot ops inline (zero-call or 1 shared cold `drop_value_cold` call); **all remaining ~120 ops collapse into ONE `_ =>` arm**: `match COLD_TABLE[op](&mut state, inst) { ... }` | **Zero-call indirect jump** on ~75–85% of dynamic ops; 1 indirect call on cold/rare ops (which already paid a function call or loop exit!) | **Concrete x86_64 proof**: The dispatch CFG collapses from `187` arms / `86 callq`s (`14,880 B`) to **~20 arms / `<= 6 callq`s (`~3.5–5.0 KB`)**! Only 1 `callq *COLD_TABLE` + 1 out-of-line `drop_value_cold(raw)` + 2–3 inline fast-call/IC misses exist in the entire function. | **Primary design.** Gives Option A's hot-op speed AND Option B's permanent immunity to opcode-count bloat. |

**Concrete `x86_64` register-allocation argument for Option C**:
1. With only ~20 small inline arms (mostly register-only ALU/local/branch/load-const + monomorphic `GetPropNamed`) and **1** `_ => COLD_TABLE[op](&mut state, inst)` arm:
   - Loop-carried values pinned to the 5 callee-saved GPRs: `%rbx = regs`, `%r12 = pc`, `%r13 = code`, `%r14 = &mut state`, `%r15 = cached_frame_meta / scratch` (zero `(%rbp)` spills on the hot path!).
   - Replacing `27×` inlined `drop_erased_header` with a single `#[cold] #[inline(never)] fn overwrite_drop(slot: *mut RawValue, new: RawValue)` (or cold `drop_raw_cold(bits: u64)` taking 1 arg `%rdi`) removes 26 call sites and hundreds of live-range-splitting blocks.
   - Expected `x86_64` ASM: `run_frame_dispatch` shrinks from `14,880 B / subq 152 / 230 rbp` to **`~4,000–5,500 B / subq <= 80 / rbp <= 40`** — cutting spill traffic by `>80%` and permanently eliminating the S12.0/S12.2/S13.4/Stage 11 spill ceiling.
   - Adding 20 new compile-time binding opcodes in Stage C adds **zero** code to `run_frame_dispatch` for cold variants (they are just entries in `COLD_TABLE`) and only ~5 tiny register-only inline arms for `LoadPrivateLocal`/`LoadUpvalue`/`LoadLocalCell`/`LoadGlobalFast`.
   - **Pre-gate**: Cross-compile `x86_64-apple-darwin` locally with v7 `RUST_RECIPE` and verify `subq <= 96 && rbp <= 80` (strictly tighter than `152 / 230`) and `regs`/`pc`/`code`/`state` in callee-saved GPRs before any iMac run. If LLVM still spills, fall back directly to Option B (full handler table) or move 2–3 inline arms into `COLD_TABLE`.

---

## 3. Axis 2: One Uniform Compile-Time Call & Return Protocol

Addresses `+10,910M` `call_return` + `+7,525M` `loop_exits` = **`+18,434M`** on Dev10 (`+15,176M` on Top-5 Dev, `94.9%` of Top-5 gap), plus `broad/top_level_function_call` (`3.71×`), `sentinel/recursive_call_tree` (`1.38×`), `ext/controlflow-recursive` (`1.46×`), and `broad/captured_write` (`1.39×`).

### 3.1 Compile-Time Fixed Frame Descriptor (`FrameTemplate`)

Replace `DirectLeafTemplate` + `FAST_CALL_*` ad-hoc bitmasks with one immutable `FrameTemplate` stored directly on `Bytecode` (computed once at compile time):

```rust
struct FrameTemplate {
    reg_count: u16,            // total register window width (params + locals + temps)
    param_count: u16,          // formal parameter count
    param_base: u16,           // contiguous parameter slot base (or NO_REG if pattern/rest)
    this_slot: u16,            // fixed slot for `this` (or NO_REG if !uses_this)
    arguments_slot: u16,       // fixed slot holding lazy ArgumentsRecipe / object (or NO_REG)
    cell_init_range: (u16, u16), // contiguous slots that need fresh BindingCells on entry
    flags: FrameFlags,         // STRICT, CONSTRUCT_BASE, CONSTRUCT_DERIVED, ARROW_LEXICAL_THIS,
                               // HAS_HOME_OBJECT, HAS_REST_OR_DEFAULTS, NEEDS_DYNAMIC_SCOPE (eval/with)
}
```

### 3.2 Single Unified Frame Stack (Deleting `FastFrame` & Materialization)

Today, `frame_bank` holds `FrameHeader`s while `FastCtx` holds a parallel array of shadow `FastFrame`s that must be materialized (`materialize_fast_frames`, `8.41M` frames/Dev10) on every non-fast op.

Under the unified protocol, **every JS frame — fast or cold, leaf or capturing, `new` or method, top-level or nested — is a single compact `ExecFrame` (`<= 64 B`) pushed onto `frame_bank` directly inside dispatch**:
- `ExecFrame` fields: `base: u32`, `reg_count: u16`, `caller_dst: u16`, `saved_pc: u32`, `flags: u16` (`CONSTRUCT`, `CONSTRUCT_DERIVED`, `HAS_CELLS`, `HAS_AUX`), `argc: u16`, `callee: *const FunctionData` (strong ref kept in a dedicated `regs[base + CALLEE_SLOT]` or frame-owned slot), `upvalues_ptr: *const UpvalueCellPtr` (directly borrowed from `callee.upvalues`, **zero `Vec` clone!**), `aux_idx: u32` (`NONE` for 99% of frames; index into side-table `ColdFrameAux` only for `eval`/`with`/generator/rest-args).
- **Zero `ActiveFrameCache` 136-byte copies**: `ExecState` caches only the 4 hot pointers (`regs`, `code`, `upvalues_ptr`, `frame_idx`); switching frames updates 4 words instead of copying a 136-byte `ActiveFrameCache` (`install_owned_callee_active`) and flushing/reloading `FrameHeader`!

### 3.3 Every Ordinary JS Call & Return Inside Dispatch

1. **Ordinary & method calls (including `SLOW`-caller → fast-callee)**:
   - Remove `allow_fast_calls = !SLOW` (`vm.rs:443`). Top-level scripts (`bitops`, `top_level_function_call`) call JS functions via the exact same in-dispatch call handler, immediately eliminating `100,002` outer-loop bounces on `top_level_function_call` (`3.71×` → `~1.0×`).
   - One `push_js_frame(&mut ExecState, callee, this_val, args_span, caller_dst, is_construct) -> Step` fast path:
     - Checks `callee` is JS `Function` (not native/proxy), `!flags.contains(NEEDS_DYNAMIC_SCOPE | HAS_REST_OR_DEFAULTS)`, stack depth + `frame_bank` capacity.
     - Reserves `reg_count` pre-cleared `Undefined` slots (using `frame_bank`'s existing high-water / zeroed-window invariant), copies `min(argc, param_count)` args directly into `base + param_base`, writes `this` (coercing sloppy `this` only when `!STRICT && uses_this && !is_object`), and sets `state.{regs, code, pc=0, frame_idx}`.
2. **Capturing closures (`k0x01`, `75.8%` of `k0x01` fallbacks)**:
   - Because `ExecFrame` borrows `callee.upvalues` directly (zero `Vec` clone) and `FrameTemplate.cell_init_range` names the contiguous local slots that must be boxed into `BindingCell`s, the in-dispatch push simply initializes those 1–3 slots with fresh `BindingCell`s (from a slab/free-list or `HeapRc`) and sets `HAS_CELLS`. No `prepare_full_frame_into_storage` (`3,850i`), no `Box<ActivationContext>`, no `Box<ColdFrame>`.
3. **`arguments` (`14.6%` of `k0x01`, `127k` Dev10 `ArgMat`)**:
   - When `arguments_slot != NO_REG`, the callee's raw arguments stay in the caller's contiguous arg slice (or a lightweight `frame_bank` arg-spill slice of length `argc`) while `regs[base + arguments_slot]` holds a sentinel `ArgumentsUnmaterialized` tag; only an actual `GetArguments` op materializes the JS `arguments` object lazily (unmapped in strict mode, aliased to param slots/cells in sloppy mode).
4. **`new` / `Construct` (Stage 19 `S19.6` coordination)**:
   - `RegOp::New` routes through `COLD_TABLE` (zero `run_frame_dispatch` bloat!) into `op_new(&mut ExecState, inst) -> Step`.
   - For ordinary JS constructors and base classes with static/direct fields, `op_new` allocates the receiver using the constructor's cached `prototype` + initial `Layout` (the same fast path as `try_fast_direct_construct` / `S19.6`), calls `push_js_frame(..., is_construct = true)` with `CONSTRUCT` set on `ExecFrame`, and returns `Step::Continue`.
   - Derived constructors set `CONSTRUCT_DERIVED` (`this` initialized to TDZ sentinel until `SuperCall`).
   - **Stage 19 boundary**: If Stage 19 lands `S19.6`, Stage B replaces its separate trampoline with `op_new` inside the unified protocol; if Stage 19 skips `S19.6`, Stage B delivers the `1.31M` materialization win automatically.
5. **`super` (`9.3%` of `k0x01`)**:
   - `home_object` lives directly on `FunctionData` (already immutable per method closure); `SuperGetProp`/`SuperCall` handlers read `frame.callee.home_object` via `&mut ExecState` without ever needing `Box<ColdFrame>` or `ActivationContext`.
6. **Unified Return**:
   - Hot inline `RegOp::Return` (when `frame_idx > boundary_depth && flags == 0`, i.e., non-construct, no cells/aux): reads return value from `regs[src]`, drops written register range via `frame_bank` fast clear, pops `ExecFrame`, writes caller `caller_dst`, restores `regs`/`code`/`pc` in ~25–35 instructions (vs current `190i` `FastCtx::try_fast_return` + `642i` `try_fast_return_to_caller`).
   - Cold return (construct object-check, `CONSTRUCT_DERIVED`, `HAS_AUX`, or `frame_idx == boundary_depth`): calls 2-arg `return_slow(&mut state, ret_val) -> Step`.
7. **Native calls & T4 callbacks (`14.25M` `Native`, `1.50M` `ShStk`)**:
   - `vm_fast_native` stays in `COLD_TABLE` via 2-arg handler; general native calls run directly from `op_call` without materializing any JS frames (`0` `materialize_fast_frames`!).
   - T4 (`eval_shared_stack_direct_leaf`) becomes simply pushing an `ExecFrame` at `boundary_depth = current_depth` and calling the **same** `run_frame_dispatch(&mut state)` — deleting the separate direct-leaf shared-stack setup path.

### 3.4 Explicit Deletions Enabled by Axes 1 + 2

- Delete `FastFrame`, `FastCtx`, `materialize_fast_frames`, and all 6 `FastCtx::try_fast_call_*` / `push_owned_*` / `install_owned_callee_active` functions (`crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs`, ~1,800 lines).
- Delete `DirectLeafTemplate` and the `FAST_CALL_IN_DISPATCH` / `FAST_CALL_UNKNOWN` / `FAST_CALL_SLOPPY_DIRECT` multi-tier flag maze (`vm_call_fast.rs`, ~1,075 lines).
- Delete the outer `Vm::dispatch` bounce loop (`vm.rs:420-820`) and `ActiveFrameCache` 136-byte per-call flush/reload machinery.
- Delete `enter_indexed_function_activation` vs `enter_function_activation` duplication (`vm_call.rs:1026-1365`) and collapse `prepare_full_frame_into_storage` (`17,904 B`) into a cold-only `push_dynamic_scope_frame` used solely for `eval`/`with`/rest/default-param frames.
- Delete `eval_shared_stack_direct_leaf` special-casing (`vm.rs:159-316`).

---

## 4. Axis 3: Compile-Time Binding & Operand Decisions

Addresses `+6,156M` `binding_slow` on Dev10 (`+4,006M` Top-5 Dev, `+2,426M` `diff`, `+1,850M` `immutable`, `+1,164M` `moment`), plus **`bitops-bitwise-and` (`3.52×`, `84.5%` in `binding_slow`)**, **`math-partial-sums` (`2.12×`, `74.0%`)**, **`broad/global_read` (`1.50×`)**, **`broad/captured_write` (`1.39×`)**, and `broad/top_level_function_call`.

### 4.1 Distinct Compile-Time Opcodes (Eliminating Runtime Flag Probes)

`BindingPlan` already knows the exact storage class of every variable reference at compile time. Emit distinct opcodes instead of overloading `LoadLocal`/`StoreLocal`/`LoadGlobal` with runtime flags:

| Compile-Time Storage Class | New Distinct Opcodes | Runtime Execution (Zero Dynamic Classification!) |
| --- | --- | --- |
| **Private local register** (un-captured, non-TDZ) | `LoadReg`, `StoreReg`, `MoveReg` (inline in Option C `match`) | Direct `regs[slot]` read/write. Zero `FLAG_*_STATIC` check, zero `fast_read_slot_hot` bitmask check! |
| **Received upvalue** (fixed index `u` in `callee.upvalues`) | `LoadUpvalue(dst, u)`, `StoreUpvalue(u, src)` (inline or 2-arg handler) | Direct `(*state.upvalues_ptr.add(u)).get()` / `.set(val)` (1 pointer deref; optional `LoadUpvalueTdz` only when `BindingPlan` cannot prove initialization). |
| **Own captured cell** (fixed local cell slot `c`) | `LoadCell(dst, c)`, `StoreCell(c, src)` | Direct `regs[c].as_cell().get()` / `.set(val)`. Zero `try_captured_cell_load_slow` / `load_local_slow` 12-guard cascade. |
| **Clean global binding** (no `eval`/`with`/imports/sloppy-fallback in lexical chain) | `LoadGlobalCached(dst, site)`, `StoreGlobalCached(site, src)` | Single guard: `site.global_shape == realm.global_shape` → direct `global_obj.slot[site.offset]` read/write (3 instructions vs `try_fast_global_op`'s `2,776i` / 10 args!). Miss calls 2-arg `global_ic_miss(&mut state, inst)`. |
| **Dynamic scope** (`eval` / `with` / module live binding) | `LoadDynamic(dst, name)`, `StoreDynamic(name, src)` (`COLD_TABLE`) | Full spec lookup ONLY for functions that statically contain `eval`/`with` or module imports. |
| **Static-operand ALU / Compare / Branch** | Existing `Add`/`Sub`/`Mul`/`BitAnd`/`BitOr`/`BitXor`/`CmpLtJumpFalse`/`StrictEq` require register operands; compiler inserts `LoadUpvalue`/`LoadCell` into a temp register before ALU/Compare (or emits `CmpStrictEqReg` on private regs). | Eliminates all `fast_read_*_hot` bitmask tests in `Binary`, `CompareJumpFalse`, `Unary`, `GetMethodNamed`, `CallLocal`, and `Return`. Also adds inline `BitAnd`/`BitOr`/`BitXor`/`Shl`/`Shr`/`Ushr` fast int32 paths (closing `crypto-md5 1.65×` and `bitops-bitwise-and`). |
| **Static property flags** | Split `GetLength(dst, obj)` from `GetPropNamed`; encode `obj_is_this` / `discard_res` statically where hot. | Removes per-op `site.is_length` and 5-flag branching in `SetPropNamed`. |
| **Loop `BindingBoundary` elision** | Compiler omits `BindingBoundary` whenever a loop creates no closures capturing per-iteration `let`/`const` bindings and contains no `eval`/`with`. | Eliminates `1.80M` `BindBnd` on `bitops-bitwise-and`, `762k` on `math-partial-sums`, `300k` on `captured_write`, and majority of `6.79M` Dev10 `BindBnd`. |

### 4.2 Protected Architectural Boundary Proof (`docs/design/env-model-rewrite.md`)

**This design strictly preserves and strengthens the protected environment/binding model**:
- Local bindings remain **slot-indexed registers** in the frame window; captured bindings remain **shared `BindingCell`s** referenced by fixed upvalue indices (`callee.upvalues[u]`).
- **Zero per-call name-keyed snapshots, zero name maps on normal calls, zero legacy applyback.**
- `BindingPlan` remains the single source of truth; moving the branch from runtime (`load_local_slow`) to compile-time opcode selection simply executes the exact same slot/cell semantics without re-discovering the binding's kind on every dynamic access.
- `eval` / `with` remain isolated to `LoadDynamic` / `StoreDynamic` + `ColdFrameAux` only when statically present, preserving full ECMA-262 conformance.

---

## 5. Later Stages: Cycle GC & Property-Key / Enumeration Representation

These two units are cleanly decoupled from Axes 1–3 and close the remaining gaps on `meriyah/parse` (`+814M` GC + `+847M` strings/keys = `54%` of `meriyah`'s gap!), `moment/dates` (`+1,588M` strings/keys), `diff/compare` (`+764M` strings/keys), `papaparse` (`+377M` GC), and `cdjs` (`+432M` GC).

### 5.1 Stage D — Cycle GC Trigger & Intrusive Collector

Root cause from [diagnostics §6.1](../diagnostics/T077-structural-ng-gap/README.md#61-cycle-gc-attribution-meriyahparse-142-vs-ng-5): `meriyah/parse` spends ~14.2% in GC (vs NG ~5%) because (a) `drain_promise_jobs_with_mode` (`promise/jobs.rs:174`) runs a full GC against fixed `AUTO_GC_DEBT_THRESHOLD = 32_768` while the entire AST is live (`~8.3%`), then `RuntimeServices::drop` (`context/services.rs:270`) runs a second full GC milliseconds later (`~5.9%`), and (b) `collect_cycles_and_sweep_inner` (`13,664 B`) does 3 full passes cloning `GcNode`s and probing `hashbrown::HashMap` (`GcIdentityMap`) on every edge across 6 `WeakBucket` Vecs.

**Two-part structural fix**:
1. **Part D1 (Trigger & Teardown Hygiene — safe Rust)**:
   - Replace fixed `AUTO_GC_DEBT_THRESHOLD = 32_768` with a live-heap-proportional threshold matching NG (`quickjs.c:1583-1602`): `gc_threshold = max(MIN_THRESHOLD, live_objects + live_objects / 2)` (recomputed after each collection based on surviving tracked objects). Prevents futile GC storms when building large live graphs (`meriyah` AST, `cdjs`, `papaparse`).
   - Suppress the redundant quiescent `drain_promise_jobs_with_mode` collection when the runtime is tearing down (or skip `teardown_when_orphaned` when a full collection just ran with zero intervening allocations — eliminating the back-to-back double GC on CLI exit).
2. **Part D2 (Intrusive `HeapHeader` Cycle Collector — confined `unsafe` + Miri)**:
   - Embed intrusive doubly-linked list links (`prev`/`next`) + `gc_trial_rc: u32` + `gc_color: u8` directly in the unified `HeapHeader` (`heap_rc.rs` / `gc.rs`) for cycle-capable heap objects (`Object`, `Array`, `Function`, `Proxy`, `Map`, `Set`).
   - **Deletes**: 6 `WeakBucket` Vecs, per-allocation `Weak::downgrade` + `Vec::push`, `Weak::upgrade` during GC, and the `GcIdentityMap` `hashbrown::HashMap` (zero hash probes, zero auxiliary allocations during GC — matching NG's intrusive `JSGCObjectHeader` algorithm in `quickjs.c:6958-7089`).
   - **Safety discipline (`AGENTS.md`)**: Confined to a small `gc_list` / `heap_rc` module behind a safe API, `#[allow(unsafe_code)]` scoped strictly to that module, every `unsafe` block carrying `// SAFETY:`, `debug_assert!` invariant checks on link/unlink/mark transitions, and full unit-test coverage under **Miri**.

### 5.2 Stage E — Cached-Atom `JsString` & `KeyId`-Native Enumeration

Root cause from [diagnostics §6.2](../diagnostics/T077-structural-ng-gap/README.md#62-property-key--enumeration-attribution-strings_keys-30376m-dev10-8471m-meriyah-15883m-moment-7640m-diff): `8.32M` Dev10 `property_text_probes` re-hash `JsString` bytes on dynamic `obj[str]`, and `EnumerateKeys` (`228.6k` Dev10 exits) builds a `BTreeMap` + `NameSet<JsString>` on every polymorphic miss, then `ForInKeyIsEnumerable` hashes each `JsString` back through `AtomTable`.

**Structural fix**:
1. **Cached `KeyId` / atom tag + cached hash on `JsString`** (matching NG's `JSString.atom_type` + inline `hash`):
   - Add an atomic/interior-mutable `Cell<u32>` `cached_key_id` (0 = uncached; nonzero = `KeyId` valid for the owning `AtomTable` / realm epoch) + cached 32-bit hash on heap `JsString`s (inline small strings compute a cheap 32-bit hash or intern directly).
   - Dynamic `obj[str]` (`GetProp`/`SetProp`) checks `str.cached_key_id()` in 1 load; on hit, bypasses `AtomTable` byte hashing completely (`property_text_probes` → direct `KeyId` lookup on `diff 4.15M`, `papaparse 2.59M`, `moment 803k`, `js-yaml 336k`).
2. **`KeyId`-Native `EnumerateKeys` + Polymorphic Cache**:
   - Upgrade `EnumerateKeysCache` from 1-entry monomorphic to a small 4-entry polymorphic `(LayoutId, proto_epoch) -> Arc<[KeyId]>` cache, staying inside dispatch via `COLD_TABLE` (zero loop exit).
   - On cache miss, walk `Layout`'s `KeyId` slice directly. When the prototype chain has 0 enumerable keys (tracked by a single realm/proto-chain flag, true for `Object.prototype`), **skip `NameSet<JsString>` allocation and string hashing entirely**; when prototypes do have enumerable keys, deduplicate by `KeyId` (`u32` bitset/small vec) instead of hashing `JsString` bytes.
   - `ForInKeyIsEnumerable` takes the cached `(KeyId, JsString)` pair directly, checking `Layout` by `KeyId` without re-interning.

---

## 6. Staged Migration Plan, Expected Reach & Verification

All reach numbers below are **estimated ranges** derived from the directional `64bb7ac5` arm64 attribution ([diagnostics §5](../diagnostics/T077-structural-ng-gap/README.md#5-directional-rust-vs-ng-attribution-64bb7ac5-task-2)) — **never** M1 acceptance gates. Every stage requires its own frozen performance unit plan (`tasks/performance-units/`) and iMac v7 6-layout formal verification before closing.

| Stage | Scope | Key Deletions | Directional Expected Reach vs `64bb7ac5` Gap (Est. Range) | Correctness Gates | What iMac v7 Must Measure |
| --- | --- | --- | --- | --- | --- |
| **Stage A**: `ExecState` + Hybrid Zero-Exit Dispatch (Axis 1) | Introduce `&mut ExecState` 2-arg handler ABI; move `run_frame_dispatch` to Hybrid Option C (~18 inline ops + `_ => COLD_TABLE[op]`); collapse `27× drop_erased_header` into 1 cold helper; route rare ops (`EnumerateKeys`, `ForInKeyIsEnumerable`, `Binary`/`Compare` slow, `Global` slow) via `COLD_TABLE` without exiting; rebase on whatever Stage 19 (`S19.4`/`S19.5`) landed. | Outer `Vm::dispatch` bounce loop for rare ops; 8–10 arg scalar signatures on `try_binary_slow`, `try_compare_jump_false_general`, `try_fast_global_op`; `27×` inline drop stubs. | **Dev10**: `-4.5% .. -8.5%` (`~5.5B..10B` insns: eliminates majority of `loop_exits` + x86_64 spill penalty on `lodash`/`moment`/`immutable`). **iMac x86 wall lift expected larger than M1** because `subq 152 / 230 rbp` drops to `<= 80 / <= 40`. | `./scripts/check.sh`, `./scripts/compare-qjs.sh`, focused Test262 subsets + full burndown. | Local x86 ASM pre-gate (`subq <= 96`, `rbp <= 80`, `regs`/`pc`/`code`/`state` in callee-saved GPRs); iMac v7 6-layout formal (Dev10, Ext45, Broad, Sentinel, Held-out non-regression). |
| **Stage B**: Uniform Compile-Time Call & Return Protocol (Axis 2) | Compile-time `FrameTemplate`; single `ExecFrame` stack on `frame_bank`; in-dispatch push/pop for ordinary JS, capturing closures (`cell_init_range`), lazy `arguments`, `new` (absorbing/subsuming `S19.6`), `super`, methods, and `SLOW`-caller → fast-callee; unify T4 shared-stack callbacks. | `FastFrame` / `FastCtx` / `materialize_fast_frames`; `DirectLeafTemplate` & `FAST_CALL_*` flags; `ActiveFrameCache` 136 B per-call copies; `enter_indexed_*` split; `eval_shared_stack_direct_leaf`. | **Dev10**: `-6.5% .. -10.5%` (`~7.5B..12.5B` insns; Top-5 Dev `-11% .. -17%`). **Broad/Sentinel/Ext**: `top_level_function_call` `3.71× → ~1.05×`; `recursive_call_tree` `1.38× → ~0.95×`; `controlflow-recursive` `1.46× → ~0.95×`; `captured_write` `1.39× → ~1.00×`. | Same + Test262 `language/expressions/call`, `new`, `super`, `arguments-object`, `function`, `class`, `eval-code` + stack-overflow / recursion-limit tests. | iMac v7 6-layout formal across all lanes; verify `MatEv == 0` (deleted) and `GenFrm` drops `>90%` on Dev10; confirm `run_frame_dispatch` ASM stays within Stage A bound. |
| **Stage C**: Compile-Time Binding & Operand Opcodes (Axis 3) | Distinct opcodes (`LoadReg`/`StoreReg`, `LoadUpvalue`/`StoreUpvalue`, `LoadCell`/`StoreCell`, `LoadGlobalCached`/`StoreGlobalCached`, `LoadDynamic`/`StoreDynamic`); static `GetLength`; int32 bitwise fast ops (`BitAnd`/`BitOr`/`BitXor`/shifts); dead loop `BindingBoundary` elision. | `FLAG_*_STATIC` runtime checks; `fast_read_*_hot` bitmask checks on static ops; 12-guard `load_local_slow` hot path; `try_fast_global_op` 8-guard cascade; dead `BindingBoundary` emissions. | **Dev10**: `-3.5% .. -6.0%` (`~4B..7B` insns: `diff`, `immutable`, `moment`, `lodash`). **Ext/Broad**: `bitops-bitwise-and` `3.52× → ~0.95×`; `math-partial-sums` `2.12× → ~1.05×`; `crypto-md5` `1.65× → ~1.00×`; `global_read` `1.50× → ~0.85×`. | Same + Test262 `language/statements/{let,const,var,with,for}`, `eval-code/direct`, `module-code`, `strict-mode`; explicit env-model invariant tests. | iMac v7 6-layout formal; verify `BindBnd` drops `>90%` on `bitops`/`math-partial-sums`/`captured_write`; verify `run_frame_dispatch` ASM stays within Stage A bound. |
| **Stage D**: GC Trigger Hygiene + Intrusive `HeapHeader` Collector | D1: live-heap-proportional GC threshold + eliminate double-GC on exit. D2: intrusive linked list + inline mark/trial-rc in `HeapHeader`, deleting `WeakBucket` Vecs & `GcIdentityMap` `HashMap`. | Fixed `32_768` debt constant; double exit GC; 6 `WeakBucket` Vecs; `GcIdentityMap` `HashMap` + `Weak::upgrade` pass. | **Dev10**: `-0.7% .. -1.3%` overall, concentrated in **`meriyah/parse` `-8% .. -12%`**, `papaparse` `-3% .. -5%`, `cdjs` `-5% .. -8%`. | Same + dedicated cycle-GC stress tests (`WeakRef`/`FinalizationRegistry`/cross-realm cycles) + **Miri** on intrusive `HeapHeader` module. | iMac v7 6-layout formal + peak RSS check (ensure live-proportional threshold keeps peak RSS bounded on all lanes). |
| **Stage E**: Cached-Atom `JsString` + `KeyId`-Native Enumeration | Cached `KeyId` + hash on `JsString`; 4-entry polymorphic `EnumerateKeysCache`; `KeyId`-only `enumerable_keys` (skipping `NameSet<JsString>` when proto has 0 enumerable keys); `KeyId` `ForInKeyIsEnumerable`. | `NameSet<JsString>` allocation on clean-proto `for..in`; `AtomTable` re-hashing on repeated dynamic `obj[str]` & `ForInKeyIsEnumerable`. | **Dev10**: `-2.0% .. -3.5%` (`~2.5B..4.2B` insns: **`meriyah/parse` `-7% .. -10%`**, `moment/dates` `-5% .. -7%`, `diff/compare` `-4% .. -6%`, `papaparse` `-2% .. -4%`). | Same + Test262 `language/statements/for-in`, `built-ins/Object/keys`, Proxy `ownKeys`, prototype mutation during `for..in`. | iMac v7 6-layout formal; verify `property_text_probes` drops `>70%` on `diff`/`papaparse`/`moment`. |

**Cumulative Directional Reach (Stages A–E)**:
- **Dev10**: `-17% .. -27%` cumulative reduction from `64bb7ac5` (moving directional `1.156×` insns → `~0.85–0.95×` NG, and closing iMac's `1.27×` wall gap — where x86_64 spill removal in Stage A adds extra wall lift beyond instruction count — toward **`<= 0.95×` NG**).
- **Top-5 Slower Dev** (`lodash`, `meriyah`, `immutable`, `moment`, `js-yaml`): every case has its dominant buckets directly targeted (`lodash`/`immutable`/`js-yaml`: Stages A+B+C; `meriyah`: Stages A+B+D+E; `moment`: Stages A+B+C+E).
- **Ext45 / Broad / Sentinel**: All current `>1.2×` NG outliers (`bitops-bitwise-and`, `math-partial-sums`, `crypto-md5`, `controlflow-recursive`, `top_level_function_call`, `global_read`, `captured_write`, `recursive_call_tree`) are directly resolved by Stages A–C.

---

## 7. Key Risks & Concrete Mitigations

1. **Risk 1 — Stage A Hybrid `match + COLD_TABLE` still spills on `x86_64`**:
   - *Mitigation*: Mandatory local `x86_64-apple-darwin` v7 ASM pre-gate (`subq <= 96`, `(%rbp) <= 80`, `regs`/`pc`/`code`/`state` in callee-saved GPRs) before any iMac submission. Concrete escape hatches: (i) move the heaviest 2–4 inline ops into `COLD_TABLE` (shrinking inline set from 18 → 12 ops), or (ii) switch to Option B (full 256-entry handler table, `subq <= 32`) and compare on iMac.
2. **Risk 2 — Stage B `ExecFrame` adds per-call overhead on micro-benchmarks (`recursive_call_tree`)**:
   - *Mitigation*: Keep `ExecFrame` `<= 64 B` (`#[repr(C)]`), keep the hot `flags == 0` return path inline (~25–35 insns), and check `recursive_call_tree` + `controlflow-recursive` on the very first Stage B screen before adding `arguments`/`new`/`super` handling.
3. **Risk 3 — Stage C opcode proliferation bloats bytecode size or regresses `eval`/`with` edge cases**:
   - *Mitigation*: Keep `RegInst` fixed-width (no instruction widening); route `LoadDynamic`/`StoreDynamic` cleanly through `COLD_TABLE`; verify full Test262 `eval-code`, `with`, `let`/`const` TDZ, and `for (let i...)` per-iteration closure semantics before freezing.
4. **Risk 4 — Stage D intrusive `HeapHeader` `unsafe` complexity or RSS regression**:
   - *Mitigation*: Split D1 (safe threshold + double-GC fix, capturing >50% of `meriyah`'s GC win immediately) from D2 (intrusive `HeapHeader` collector). D2 ships only with 100% Miri-clean unit tests and bounded peak RSS on iMac.
5. **Risk 5 — Stage 19 merge conflicts (`S19.4`/`S19.5`/`S19.6`)**:
   - *Mitigation*: Stage 19 lands first on `main`. Stage A rebases cleanly on post-Stage 19 `main`; `S19.4` (layout transition promotion) is completely orthogonal, `S19.5` (out-of-line `GetProp`) slots straight into `COLD_TABLE`, and `S19.6` (`RegOp::New`) either lands in Stage 19 and is unified into Stage B or is delivered by Stage B.
