# T077 Execution-Core Stage 1: Contiguous `FrameStorage`, 64-Byte `FrameHeader`, and `Vm<F>` De-monomorphization

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only), the architect decisions for Phase 2, and [Phase 1 attribution](../diagnostics/T077-exec-core-attribution/README.md). No Stage 1 runtime code exists at this commit.

---

## 1. Frozen Source Base and Stage Boundary

- **Frozen source base (Stage 0 HEAD)**: `1ed520d65a4d0ecbd64727688cbd6261a96619e2` (`1ed520d6`; Stage 0 runtime code commit `7ca41ff52fb621dd93358338192092f30297c866`, branched from `427b8714644533a8e4c28bcabc39770d9e560986`).
- **Baseline reference (30-block iMac formal)**:
  - Post-T083 formal baseline: `20261201T175042Z-t077-post-t083-baseline-b30` (`427b8714` vs `6663738f` vs QuickJS-NG: development 2.649× NG, external 1.698× NG).
  - Fixed rebuild baseline: `20261030T045926Z-core-rebuild-baseline` (`6663738f`: development 2.632× NG, external 0.911× NG, selection 0.971× NG, sentinel 1.046× NG).
  - Preceding milestone endpoint: Stage 0 accepted HEAD (once formally measured by the lead).
- **Stage 1 scope boundary (strict)**:
  - **In scope**: Wire contiguous `FrameStorage` (`registers: Vec<Value>`, `frames: Vec<FrameHeader>`) into `Vm`, switch ordinary synchronous calls/constructs/returns onto 64-byte `FrameHeader` windows with lazy `ActivationContext` materialization, move suspendable frames onto owned `FrameStorage` records, and de-monomorphize `Vm<F>` (`VmFrame<'a>` / `InlineFrame<'a>` / `Box<FrameState>` removed).
  - **Explicitly out of scope (deferred to later stages)**:
    - Stage 2: `Vm::dispatch` L1i slimming (<= 20 KiB / <= 192 B stack frame), `ALL_LOCALS_FAST` mask elision, amortized backedge interrupt polling, inlining dense-array and non-number primitive fast paths.
    - Stage 3: Named-property IC flattening (`ObjectRef::load_shared_slot` inlining, megamorphic shape×atom cache on `AtomDomain` with non-reused layout identity, direct Latin-1 atom lookup).
    - Stage 4: General operand-source resolution in `reg_lower.rs` and compile-time `BindingBoundary` elision.
    - Stage 5: Shared-stack native→JS callbacks (`NativeBoundary` reusing `FrameStorage` across callbacks) and conditional `Value::Int32`.
    - Unchecked register indexing remains forbidden (`unsafe_code = "deny"` stays intact).

---

## 2. Files in Scope

| Path | Stage 1 Responsibility |
| --- | --- |
| `crates/qjs-runtime/src/bytecode/frame_bank.rs` | Remove `#![allow(dead_code)]` and dead-code anchors; wire `FrameStorage`, 64 B `FrameHeader`, `FrameContext`, `StackPool`, `RootActivation`, `written_ranges`, and `clear_written` as the live VM stack owner. |
| `crates/qjs-runtime/src/bytecode/vm.rs` | De-monomorphize `Vm<'a, 's>` (remove `F: VmFrame<'a>`); replace `current: F`, `callers`, `local_regs`, `pending_frame_entry` with `storage: FrameStorage`, root bytecode/activation handles, and active-frame mask cache; bind `regs: &mut [Value]` once per non-reentrant `'frame` segment; gate `verify_binding_authority()` on debug/verifying mode. |
| `crates/qjs-runtime/src/bytecode/frame_stack.rs` | Replace `SuspendedFrame<F>`, `FrameContinuation`, `push_frame`, `recycle_current_frame`, and `try_fast_return_to_caller` with contiguous `FrameStorage` push/pop, `clear_written`, construct-flag settlement, and unwind over `storage.frames`. |
| `crates/qjs-runtime/src/bytecode/frame_owner.rs` | Delete `VmFrame<'a>`, `InlineFrame<'a>`, and `into_suspendable`; remove file from `bytecode/mod.rs`. |
| `crates/qjs-runtime/src/bytecode/frame_pool.rs` | Delete `LocalRegPool`; retain `GeneralPool` strictly for bounded `StackPool` + `ColdFrame` capacity accounting (per [frame-storage-pool.md](../../docs/design/frame-storage-pool.md)). |
| `crates/qjs-runtime/src/bytecode/frame_program.rs` | Derive `FrameProgramView<'_>` by borrow from `FrameHeader::program` / `Vm::root_bytecode` without per-call `Rc<Bytecode>` refcount churn. |
| `crates/qjs-runtime/src/bytecode/vm_call.rs` & `vm_call_fast.rs` | Push direct-leaf, ordinary, bound, spread, and constructor frames directly onto `self.storage` (`FrameStorage::push` + `move_arguments` / in-place parameter seeding); store `instance` in prefix slot 1 for `PlainConstruct`/`BaseClassConstruct`; remove `FrameState` / `FrameContinuation` construction. |
| `crates/qjs-runtime/src/bytecode/vm_frame_init.rs` | Initialize root and generic frames directly in `FrameStorage` (`FrameHeader` + register window + optional `ColdFrame`), removing 288 B `FrameState` allocation and per-call `ActivationContext` construction for unexposed calls. |
| `crates/qjs-runtime/src/bytecode/vm_generator.rs` | Back `SuspendedActivation` with an owned `FrameStorage` (single `FrameHeader` + register window + `ColdFrame`), moving it into/out of the single concrete `Vm<'a, 's>` on attach/suspend. |
| `crates/qjs-runtime/src/bytecode/vm/{inline_data,general_ops,rare_ops,prop_ops}.rs` & `vm_{bindings,binding_debug,capture,scopes,try,references,fast_native,class,class_region,dispose,iter,props,set,string_append,with}.rs` | Remove `<F: VmFrame<'a>>` generic parameter; access registers through the bound `regs: &mut [Value]` window (hot) or active `FrameStorage` window (cold helpers), and read lazy `Context` via `FrameHeader::service`. |
| `crates/qjs-runtime/src/bytecode/reg_code.rs` & `reg_lower.rs` | Compute and store `written_ranges: Box<[Range<u16>]>` on `RegCode` (via `frame_bank::written_ranges`) so return clears only compiler-declared written slots. |
| `crates/qjs-runtime/src/context/{activation,call_owner,mod}.rs` & `crates/qjs-runtime/src/function/call.rs` | Complete lazy `ActivationContext` materialization via `FrameContext` / `ActivationBorrow::Indexed`; wire root entry calls to `runtime.frame_stacks: StackPool`. |
| `crates/qjs-runtime/src/bytecode/*tests*.rs` & `crates/qjs-runtime/src/tests/` | Update internal VM unit tests for concrete `Vm<'a, 's>` and add Stage 1 stack/unwind/poison/re-entry/suspension semantic tests. |

---

## 3. Exact Deletions (Zero Dual Paths at Stage Exit)

Every replaced mechanism is deleted within Stage 1; no fallback to the old `FrameState` stack or `LocalRegPool` may remain:

1. **`Vm::callers: Vec<SuspendedFrame<F>>` and `SuspendedFrame<F>`** (`vm.rs`, `frame_stack.rs`): deleted. Callers live in `FrameStorage::frames: Vec<FrameHeader>`.
2. **Per-call 288-byte `FrameState` construction and `std::mem::replace` swapping** (`vm.rs`, `frame_stack.rs`, `vm_call.rs`, `vm_call_fast.rs`, `vm_frame_init.rs`): deleted. `FrameState` is replaced by `FrameStorage` + 64-byte `FrameHeader` + on-demand `ColdFrame` + active-segment scalar cache on `Vm`.
3. **`FrameContinuation` enum** (`frame_stack.rs`): deleted. Return destination lives in `FrameHeader::dst`; construct mode (`PlainConstruct`, `BaseClassConstruct`, `DerivedClassConstruct`) lives in `FrameHeader::flags` + prefix slots.
4. **`LocalRegPool` and `GeneralPool::registers`** (`frame_pool.rs`): deleted. Register capacity is owned contiguously by `FrameStorage::registers` and recycled as whole cleared stacks through `StackPool` (bounded to 64 records, 256 KiB total, 16 KiB/record).
5. **`VmFrame<'a>` trait, `InlineFrame<'a>`, `frame_owner.rs`, and `Vm<Box<FrameState>>` instantiation** (`frame_owner.rs`, `vm.rs`, `vm_generator.rs`): deleted. `Vm<'a, 's>` is a single concrete non-generic struct, reducing `Vm::dispatch` from 4 instantiations (165.3 KiB) to 2 (`SLOW = false` and `SLOW = true`).
6. **Per-entry `FrameBytecode::clone()` inside `Vm::dispatch`** (`vm.rs:576`): deleted. Root and stacked code owners stay pinned on `Vm` / `FrameStorage::frames` across each segment.
7. **`#![allow(dead_code)]` and dead-code anchor `const _` blocks in `frame_bank.rs`**: deleted.
8. **Unconditional `verify_binding_authority()` in release `Vm::dispatch`**: gated strictly on `#[cfg(debug_assertions)]` (or `binding_debug.verifying()` cold check).

---

## 4. Target Mechanics on the Contiguous Stack

### 4.1 64-Byte `FrameHeader` and Contiguous Register Windows

`FrameStorage` (`frame_bank.rs`) owns:
- `registers: Vec<Value>`: contiguous register array holding prefix slots `[base - 4 .. base]` (`0 = callee`, `1 = receiver / constructed instance`, `2 = new.target`, `3 = home / derived-this`) and frame window `[base .. base + width]` (`0 .. num_locals` locals, `num_locals .. width` temporaries).
- `frames: Vec<FrameHeader>`: exact 64-byte `#[repr(C)]` headers (`size_of == 64`, `align_of == 8`, compile-time assertions verified on both `x86_64` and `aarch64`):
  - `service: FrameContext` (24 B: `owner: ContextOwner`, `routes: CallRoutes`, `base: u32`)
  - `program: Option<Rc<Bytecode>>` (8 B: `None` for root borrowed script or when borrowed from `prefix[0]` callee `Function`; `Some(Rc<Bytecode>)` when independent code ownership is required)
  - `cold: Option<Box<ColdFrame>>` (8 B: allocated only when the frame uses `try`/`catch`/`finally`, `with`, `using`, class keys, references, suspension, `> 32` locals, captured/upvalue cells, or dynamic scopes)
  - `width: u32` (4 B), `written: u32` (4 B: low 32 bits of the live `local_init_mask` for `CLEAN_SIMPLE` frames; higher bits equal the `DirectLeafTemplate` mask, see `vm/frame_access.rs`), `pc: u32` (4 B), `dst: u32` (4 B: caller return register or `NO_REG`), `argc: u32` (4 B), `flags: u32` (4 B: `CONSTRUCT_BASE`, `CONSTRUCT_DERIVED`, `TARGET`, `RECEIVER`, `CLEAN_SIMPLE`, `SLOW_MODE`, `REFERENCE_HOOKS`, `STOP_AT_PROLOGUE`, `DIRECT_EVAL_WITH_STACK`).

On a `CLEAN_SIMPLE` direct-leaf call (no `ColdFrame`; after the phase-4 repair this also admits realm upvalues, direct-mutable upvalues and high hoisted locals initialized at entry):
- Caller saves `pc` and its 32-bit `local_init_mask` into its `FrameHeader` in place (8 bytes written, zero `memcpy`).
- `FrameStorage::push` reserves `[callee_start .. callee_base + width]` (amortized O(1) once high-water mark is reached), writes callee/receiver prefix slots, and pushes one 64-byte `FrameHeader`.
- Arguments move directly from caller's registers into callee's parameter slots via `split_at_mut(callee_base)` (zero `Vec<Value>` allocation or resize).
- On `Return`, `clear_written(&mut registers[base..base + width], &reg_code.written_ranges, poison)` clears only compiler-declared written slots, `FrameStorage::pop()` clears active prefix slots and pops the 64-byte header, and the caller rebinds its `regs` slice and restores its scalar masks from `DirectLeafTemplate` + `header.written`.
- For read-only upvalue closures (`FAST_CALL_READONLY_UPVALUES`), `prefix[0]` (`Value::Function`) already owns the upvalue array, avoiding `Function::clone()` and `ColdFrame` allocation.
- Frames needing `> 32` locals, mutable captured cells, binding scopes, `with`, `try`, or `eval` store their extended binding state (`local_init_mask: u128`, `authoritative_slots: u128`, `local_upvalues`, `initialized_mutable_slots`, `realm_binding_slots`, `realm_binding_generation`, `binding_scope_raw`, `active_reference_count`, `ext`) inside pooled `FrameHeader::cold: Option<Box<ColdFrame>>`.

### 4.2 Generators, Async Functions, Async Generators, and TLA

- Statically known suspendable bodies (`is_generator`, `is_async`, TLA module) never start on a caller's inline `FrameStorage`. `prepare_suspended_start` allocates a dedicated `FrameStorage` (1 `FrameHeader` + its register window + `ColdFrame` + root `ActivationContext`) and wraps it in `SuspendedActivation`.
- `SuspendedActivation::attach(runtime)` constructs the single concrete `Vm<'a, 's>` by moving that `FrameStorage` directly into `Vm.storage` (24-byte `Vec` move; zero register copying, zero mask reconstruction, zero second `Vm` monomorphization).
- Synchronous JS calls made from inside a generator/async body push and pop `FrameHeader`s above `storage.frames[0]` identically to any other call.
- On `Yield` / `Await` / `PrologueEnd`, `storage.frames.len() == 1`; `Vm::into_record` detaches `Vm.storage` back into `SuspendedActivation`, preserving cells, `ColdFrame` try/finally/disposal/resume state, and `pc`.
- Stop-at-prologue, generator, and async paths preserve Stage 0's `FunctionPrologueEnd` elision contract (`is_generator` bodies retain `RegOp::FunctionPrologueEnd`; non-generator bodies without `enter_function_body` work omit it, with `stop_at_prologue` returning `Completion::PrologueEnd` at entry when `prologue_end.is_none()`).
- Abandonment drops `SuspendedActivation` cleanly, unwinding `storage.registers` and releasing `ColdFrame` without running `finally`.
- Targeted §4.2 ownership tests verify attach/detach of a suspended record across synchronous JS calls made inside the generator, `throw`/`return` injected during suspension, and abandonment without running `finally`.

### 4.3 Native Callbacks Re-entering JS

- Before invoking any native entry (leaf or re-entrant), the active `'frame` dispatch segment has already ended its `regs: &mut [Value]` borrow and flushed `pc`/`written` into `storage.frames.last_mut()`.
- **Zero-copy native argument slices are preserved** (matching `5cdc7652`): because Stage 1 runs any native→JS callback in a separate `Vm` with its own `FrameStorage` taken from `runtime.frame_stacks: StackPool`, the caller's `storage.registers` is neither resized nor mutated during the callback. Both in-place fast natives (`vm_fast_native.rs`) and general native entries (`vm_call.rs`) borrow `&storage.registers[arg_start..arg_start + argc]` immutably while `Context` borrows `&mut self.runtime` mutably (disjoint fields of `Vm`), clearing the caller's temporary argument registers after the native returns.
- Copying arguments into a buffer or `Vec` is allowed **only** where the borrow checker or language semantics genuinely require it (e.g., spread iterator materialization, bound-function prepended argument concatenation, or when `callee`/`this` values must be moved out of overlapping slots), and every such site is documented in its module header.
- `Context` borrows `(&mut self.runtime, ActivationBorrow::Indexed { state: &mut header.service, seed })` (with `seed.prefix` referencing the pinned immutable caller prefix slice in `self.storage.registers[base - PREFIX..base]`). No `RefCell` borrow of `FrameStorage` is held across JS.

### 4.4 Direct `eval`, `with`, and Binding Authority

- `FrameContext::owner` (`ContextOwner`) lazily materializes `ActivationContext` on first exposure (`eval`, `with`, capturing closure, `Context` continuation retention, or `QJS_FORCE_EVAL_EXPOSURE=1`).
- Before invoking direct `eval`, the VM flushes `pc`/`written`, materializes `ActivationContext` + `ScopeCursor` + `PrivateEnvironment`, and calls `eval` with no live register-slice borrow.
- If `eval` introduces/exposes bindings or mutates authority, `authoritative_slots` / `binding_scope` updates in `ColdFrame`, and returning to dispatch triggers `FrameExit::RefreshBindings` / `SwitchMode` (reloading `ActiveMasks` and transitioning to `dispatch::<true>` if needed).
- Binding-model invariant ([env-model-rewrite.md](../../docs/design/env-model-rewrite.md)): cells, `ScopeLease`s, mapped `arguments`, and closures own independent `Rc` handles and **never** point into `FrameStorage::registers` or `FrameStorage::frames`. `QJS_POISON_RELEASED_SCOPES=1`, `FrameStorage::poison`, `QJS_VERIFY_BINDINGS=1`, and `QJS_FORCE_EVAL_EXPOSURE=1` remain strictly enforced (`QJS_POISON_RELEASED_ACTIVATIONS` has had no reader since `70992089`; register-window poisoning is `FrameStorage::poison`).

### 4.5 Class Constructors (`PlainConstruct`, `BaseClassConstruct`, `DerivedClassConstruct`)

- `PlainConstruct` and `BaseClassConstruct` set `CONSTRUCT_BASE` in `FrameHeader::flags` and place the newly allocated `Value::Object(instance)` in the callee's prefix slot `registers[base - PREFIX + 1]` (which is also the constructor's `this` binding). On return, if `!is_constructor_return_object(&return_val)`, the driver returns the `Value::Object(instance)` moved out of `prefix[1]` instead of `return_val` (honoring `NO_REG` when the construct result is discarded).
- `DerivedClassConstruct` sets `CONSTRUCT_DERIVED` in `FrameHeader::flags` and keeps the `derived_this_cell: BindingCell` in the constructor's `FrameContext` / materialized `ActivationContext`. On return, if the returned value is an object, it wins; if `Undefined`, `derived_this_cell.read()` returns the initialized `this` or throws `ReferenceError`; if any other primitive, it throws `TypeError` (with `NO_REG` discard safety preserved).
- Abrupt throws unwind `FrameStorage::frames` frame-by-frame, running `try`/`finally`/disposal handlers on frames that have `ColdFrame` and calling `clear_written` + `storage.pop()` on every popped frame so no `Rc` value leaks into pooled storage.

### 4.6 Stack-Depth Guards

- `StackPolicy::try_push_js_frame` / `pop_js_frame` exclusively owns JS frame depth (`max_js_frames`), and `StackPolicy::enter_host` keeps the runtime-wide native stack-pointer anchor across native→JS→native boundaries.
- `FrameStorage::reserve` drops the magic `frames.len() < 200_000` cap and keeps only the `u32` register-index overflow check (`needed <= u32::MAX`) returning a structured `RangeError: Maximum call stack size exceeded`.
- Qualified in both debug and release on the default CLI main-thread stack using `tasks/diagnostics/T077-s3a-depth-probe.py --baseline` (0 `stack-abort`, 0 lost depth across all 14 cases × 2 profiles = 28 probes).

### 4.7 Sub-Step Landing Sequence

Stage 1 lands as compiling, `./scripts/check-touched.sh`-passing commits on `agent/t077-exec-core-s1/agy` (temporary coexistence between sub-steps is allowed only inside branch history; zero dual paths remain at stage exit):

1. Proposal amendments (`tasks/proposals/T077-exec-core-stage1.md`).
2. De-monomorphize `Vm<'a, 's>` (delete `VmFrame<'a>`, `InlineFrame<'a>`, `frame_owner.rs`, and the `Box<FrameState>` `Vm` instantiation) + compute `RegCode::written_ranges` + drop magic `200_000` cap in `frame_bank.rs`.
3. Wire contiguous `FrameStorage` + 64-byte `FrameHeader` + bound `regs: &mut [Value]` dispatch window into `Vm` for synchronous calls, constructs, returns, and unwinds, deleting `Vm::callers`, `SuspendedFrame`, `FrameContinuation`, and `LocalRegPool` while preserving zero-copy native slice calls.
4. Move suspendable records (`SuspendedActivation` in `vm_generator.rs`) onto owned `FrameStorage`, delete `FrameState` and `#![allow(dead_code)]` on `frame_bank.rs`, and add §4.2 ownership tests.
5. Disassembly verification, Stage 1 gates, Test262 burndown, and T077 resume block update.

---

## 5. Avoiding the T021 1.27× Regression — Mandatory Release Assembly Checks

[T021](../archive/T021-single-vm-frame-stack.md) regressed **1.2678×** when moving to a windowed register stack because every register read/write indexed `storage.registers[base + r]` (adding a base reload + addition + offset bounds check on every hot opcode) and copied large frame aggregates across switches.

Stage 1 enforces three structural rules to prevent T021's regression:

1. **Single slice bind per segment**: At the top of `'frame` in `Vm::dispatch`, bind `let regs: &mut [Value] = &mut self.storage.registers[base..base + width];` (rebound only after a call push, return pop, or stack-mutating cold exit). Every inline opcode addresses `regs[r]` directly — **never** `self.storage.registers[base + r]` and **never** reloads `self.storage.frames.last()`.
2. **Zero large-aggregate swaps**: Call/return writes only `pc: u32` and `written: u32` (8 bytes) into the caller's 64-byte `FrameHeader` and pushes/pops a 64-byte header — zero 288 B / 304 B `FrameState`/`SuspendedFrame` `memcpy` or `rep movsq`.
3. **De-monomorphization**: Eliminating `Vm<Box<FrameState>>` halves `Vm::dispatch` code size immediately, improving instruction-cache locality before Stage 2 shrinks the body further.

**Mandatory release x86_64 disassembly checks (must pass before formal timing, produced via a no-timing iMac job `scripts/imac-bench.sh run --ref <sha> --name ... -- <cmd>` without `--timing` or via local `--target x86_64-apple-darwin` build using the exact canonical perf recipe)**:

| Check | Tool / Artifact | Required Condition |
| --- | --- | --- |
| Dispatch instantiation count | `nm` / `symbols.json` | Exactly **2** `Vm::dispatch` symbols (`false`, `true`); **0** `Vm<Box<FrameState>>` symbols; combined dispatch text <= **85 KiB** (down from 165.3 KiB at `427b8714`). |
| `FrameHeader` layout | Compile-time `const _` asserts | `size_of::<FrameHeader>() == 64`, `align_of == 8`, `size_of::<FrameContext>() == 24` on both `x86_64` and `aarch64`. |
| Hot register addressing | `objdump -d` on `Vm::dispatch::<false>` | Hot arms (`LoadLocal`, `StoreLocal`, `AssignLocal`, `UpdateLocal`, `BinaryLocals`, `CompareLocalsJumpFalse`) index directly from bound `regs.ptr` (`r << 4`); **no** `storage.registers[base + r]` base add and **no** `storage.frames.last()` reload inside `'dispatch`. |
| Call/return copy elimination | `objdump -d` on `try_fast_call_local`, `try_fast_direct_leaf_call`, `try_fast_return_to_caller` | **Zero** `memcpy`/`_platform_memmove`/`rep movsq` of 288 B or 304 B frames; **zero** `LocalRegPool::take` or `Vec<Value>::resize` calls on the steady-state call/return path. |
| Dispatch stack frame ceiling | Prologue `subq $N, %rsp` of `Vm::dispatch::<false>` | Stack frame does not grow above Stage 0's `1,016` bytes (slimming to <= 192 B is Stage 2). |

---

## 6. Case Inventories, Verification Gates, and Aggregate Comparison Rule

### 6.1 Case Inventories

- **Development lane (10 cases, `benchmarks/development-preview.json`)**: `lodash/transform`, `meriyah/parse`, `immutable/persistent`, `moment/dates`, `diff/compare`, `papaparse/csv`, `js-yaml/document`, `big.js/arith`, `matter-js/simulate`, `graphlib/paths`.
- **External lane (45 cases, `benchmarks/external-corpora.json`)**: JetStream3 JS subset (5), Kraken 1.1 (14), SunSpider 1.0 (26).
- **Broad microbenchmark lane (25 cases, `benchmarks/manifest.json`)** & **Generic sentinel lane (6 cases, `benchmarks/generic-sentinels-manifest.json`)**: combined with development and external for the equal-case selection portfolio (86 public cases total).
- **Held-out lane (`benchmarks/held-out/`)**: acceptance-only; never read, listed, run, or profiled during development; evaluated solely by the lead on the frozen candidate.

### 6.2 Correctness Gates (All Required Before Formal Timing)

1. `./scripts/check.sh` (format, clippy default/`agents`/`perf-counters`, `agents` & `perf-counters` tests, workspace tests, benchmark-tool tests, context & file-size checks, Test262 subset).
2. `./scripts/compare-qjs.sh` (all QuickJS-NG comparison fixtures green).
3. Complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, release binary): **42,672 / 42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps vs QuickJS-NG; record entry in `docs/conformance/burndown.jsonl`.
4. `tasks/diagnostics/T077-s3a-depth-probe.py` debug and release with `--baseline` against Stage 0's complete 14-case matrix: **28/28 pass**, **0 `stack-abort`**, **0 lost depth**.
5. `tools/binding_fuzz` default 8,000-seed 6-mode run (`binding`, `binding-simple`, `receiver`, `global-store`) against Stage 0 HEAD and QuickJS-NG: **0 REGR**, **0 INCONS**, **0 CHANGED**, **0 panics/crashes/timeouts**.
6. Debug stress checks: `QJS_VERIFY_BINDINGS=1`, `QJS_FORCE_EVAL_EXPOSURE=1`, `QJS_POISON_RELEASED_SCOPES=1`, `QJS_POISON_RELEASED_ACTIVATIONS=1`, `FrameStorage::poison` unit tests, and IC-off runtime tests.
7. Clean release build (0 warnings) and Section 5 x86_64 release disassembly checks.

### 6.3 Aggregate Comparison Rule (T077 Payoff Stage)

Stage 1 is a **payoff stage** targeting the 14.5% equal-weight mean `call_return_frame_setup` bucket on the development lane (28.8% `lodash`, 26.9% `immutable`, 18.8% `js-yaml`, 18.2% `moment`, 16.5% `graphlib`, 15.7% `meriyah`; 56.8% `broad/plain_function_call`).

- **Endpoints measured (30-block formal iMac protocol + held-out acceptance by lead)**:
  1. Frozen Stage 1 candidate vs **preceding accepted milestone** (Stage 0 accepted HEAD).
  2. Frozen Stage 1 candidate vs **fixed rebuild baseline** (`6663738f`, `20261030T045926Z-core-rebuild-baseline`) and post-T083 formal baseline (`427b8714`, `20261201T175042Z-t077-post-t083-baseline-b30`), reporting cumulative Rust/NG ratios across all lanes.
- **Acceptance condition**: All **four** formal aggregates — **development geomean**, **external aggregate**, **equal-case selection portfolio**, and **held-out geomean** — must improve (`< 1.0` under the existing formal 30-block precision/health protocol) vs the preceding accepted milestone. Local lane/case/microbenchmark and RSS thresholds (per-case 1.10×, geomean 1.05×) are diagnostic reports, not vetoes when all four overall aggregates improve.
- **Stop / fallback rule**: If Stage 1 fails to improve all four formal aggregates, stop before Stage 2, attribute the miss on the development lane and release disassembly, and repair or source-revert to Stage 0 HEAD (`1ed520d6`). Never retain dual `FrameState` / `FrameStorage` execution paths.

---

## 7. Verification and Phase 4 Regression-Repair Evidence (`0f2c0502`)

Initial Stage 1 preview (`20261201T230044Z-t077-s1-fix-preview`, `973f8b8a` vs Stage 0 `7ca41ff5`) regressed development (1.079×), external (1.035×), and `recursive_call_tree` (1.31×). Quiet iMac attribution (`20261201T233109Z-t077-s1-regression-attr2`, `20261202T000915Z-t077-s1-repair-attr5b`) and `--features perf-counters` identified four structural causes, repaired in `1446ad49`–`0f2c0502` while preserving all §3 deletions and `unsafe_code = "deny"`:

1. **`CLEAN_SIMPLE` rejection & stale `DirectLeafTemplate::initialized_mutable_cells` (`1446ad49`)**: Admitted realm-upvalue, direct-mutable-upvalue, and `>32` hoisted-local direct-leaf frames into `CLEAN_SIMPLE`, memoized `needs_ref_hooks` per `Function`, raised `MAX_COLD` to 32 (within the 256 KiB pool bound), and refreshed `DirectLeafTemplate::initialized_mutable_cells` after `binding_writes::propagate` (`controlflow-recursive` cold-frame requests 245,490→1; `captured_write` initialized-mutable writes 0→1,000).
2. **Segment breaks & `clone_current_bytecode()` on misses (`cd8acc8f`)**: Kept `ClearLocal`, `ToPropertyKeyForAccess`, `RequireObjectCoercible`, `RequireCallable`, `Typeof`, dense `NewArray`, `NewConstArray`, `NewObjectLiteral`, and `NewObjectDataLiteral` inside `'segment`; dispatched non-`reg_code` segment misses without cloning `Rc<Bytecode>`; fused `'frame` bytecode/realm resolution.
3. **ColdFrame `Vec` reuse, sloppy-global direct calls, pure `const`/eq/not/`for-in` ops, and `vm_scopes` hoisting (`83e1ffe0`)**: Switched `ColdFrame` upvalue/extra buffers from `Box<[_]>` to pooled `Vec<_>`, admitted sloppy-global direct-leaf calls (`FAST_CALL_SLOPPY_DIRECT`), handled uninitialized authoritative `const` stores, `UnaryOp::Not`/`Void`, `eval_binary_without_env` comparisons, and ordinary `ForInKeyIsEnumerable` in `'segment`, and hoisted `clone_current_bytecode()` / frame lookups in `vm_scopes.rs`.
4. **Compact `Vm::dispatch` frame (`0f2c0502`)**: Outlined `SegmentFrame::try_inline_general_op` and method-get IC helpers so x86_64 `Vm::dispatch::<false>` `sub_rsp` stays at **1,000 B** (<= 1,016 B) and combined `Vm::dispatch` text drops to **72,816 B (71.1 KiB)** (<= 85 KiB).

### Gate and Preview Summary at `0f2c0502`

- **iMac hardware instructions (`20261202T002701Z-t077-s1-repair-insns3`, `0f2c0502` vs `7ca41ff5`)**: `recursive_call_tree` **0.9430×** (was 1.3378×), `controlflow-recursive` **0.9155×** (was 1.3766×), `bitops-nsieve-bits` **0.9477×** (was 1.1781×), `string-fasta` **0.9847×**, `big.js` **0.9307×** (was 1.1958×), `diff` **0.9262×** (was 1.2730×), `graphlib` **0.9067×** (was 1.2965×), `meriyah` **0.9363×** (was 1.1941×), `captured_write` **0.6774×** (was 1.2442×), `array_allocation` **0.9667×** (was 1.1515×), `plain_function_call` **0.9011×**, `method_call` **0.9413×**, `empty_loop` **0.9822×**, `date-format-tofte` 1.1413× (down from 1.2794×).
- **3-block iMac preview (`20261202T002910Z-t077-s1-repair-preview`, `0f2c0502` vs `7ca41ff5`)**: Development **0.9296×** (9/10 < 1.0: `lodash` 0.867×, `diff` 0.891×, `meriyah` 0.902×, `immutable` 0.909×, `js-yaml` 0.911×, `graphlib` 0.915×, `moment` 0.936×, `big.js` 0.944×, `matter-js` 0.998×, `papaparse` 1.035×); External **0.9905×** (JetStream3 0.939×, SunSpider 0.993×, Kraken 1.004×; `controlflow-recursive` 0.853×); Sentinels **0.9431×** (`recursive_call_tree` 0.9373×); Broad **0.9470×** (`captured_write` 0.6703×, `plain_function_call` 0.7451×).
- **§5 x86_64 release disassembly (`20261202T002701Z-t077-s1-repair-insns3`)**: 2 `Vm::dispatch` symbols (`35,552 B` + `37,264 B` = **72,816 B / 71.1 KiB <= 85 KiB**), `Vm::dispatch::<false>` `sub_rsp` = **1,000 B <= 1,016 B**, 0 legacy symbols, 0 forbidden copy/resize/pool calls.
- **Correctness gates at `0f2c0502`**: `./scripts/check.sh` green; `./scripts/compare-qjs.sh` & `QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh` green; `RUSTFLAGS="-D warnings" cargo build --release --workspace` 0 warnings; debug stress (`QJS_VERIFY_BINDINGS=1 QJS_FORCE_EVAL_EXPOSURE=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`) 2,301/2,301 pass; complete configured Test262 `--all --engine both` (`QJS_AGENTS=1`, 10-shard release CLI) **42,672/42,672 pass**, 0 fail, 0 timeout, 0 not-run, 0 actionable gaps (burndown recorded in `docs/conformance/burndown.jsonl`); depth probe **28/28 pass**, 0 `stack-abort`, 0 lost depth vs Stage 0 `t077-s0-depth.json`; `tools/binding_fuzz` 8,000-seed 6-mode run vs `30dc9d81` and QuickJS-NG: 5,256 MATCH, 2,744 PRE, 0 REGR/INCONS/CHANGED, `stable_inputs: true`.
