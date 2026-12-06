# T077 Part B: Dispatch Loop Architecture Proposal (`Vm::dispatch` Register Pressure)

Date: 2026-12-06
Base revision analyzed: `3b23b5ac` (`agent/t077-exec-core-s11/agy`, Stage 11 S11.1 + S11.2 atop `main` `c2f42874`)
Target toolchain: stable Rust 1.95 (`x86_64-apple-darwin`, `aarch64-apple-darwin`)
Constraints: no nightly `become`/explicit tail calls, no inline assembly, no FFI, no Rust `async`; safe Rust unless a measured bottleneck needs `unsafe` under `AGENTS.md` rules; general optimizations only.

## 1. Inventory of Live State Across `'dispatch` at `3b23b5ac`

Disassembly source: `dispatch_cand.asm` (`x86_64-apple-darwin` release build of `3b23b5ac`, `Vm::dispatch::<false>`, `19,248 B` total, `13,924 B` hot body, `4,531` instructions, `344 B` frame, `49` distinct `(%rbp)` slots, `444` total `(%rbp)` ops / `287` hot, `116` `callq` sites: `53` hot + `63` cold).

### 1.1 Callee-saved register allocation (5 / 5 saturated, 0 spare)

SysV x86-64 provides five allocatable callee-saved GPRs (`%rbx`, `%r12`, `%r13`, `%r14`, `%r15`; `%rbp` is the frame pointer). Because `'dispatch` contains **53 hot `callq` sites** across **40 distinct out-of-line targets**, every value that must survive an arm's helper call or the loop back-edge competes for those 5 registers:

| Register | Value at `3b23b5ac` | Stack mirror & ops (total / hot) | Why it occupies a callee-saved GPR |
| --- | --- | --- | --- |
| `%rbx` | `pc: usize` | none | Mutated and bounds-checked on every op (`0x1000c975c`) |
| `%r12` | `inst: &RegInst` | none | Kept live across arm-internal calls (`inst.a/b/c/imm/flags`) |
| `%r13` | `code.len(): usize` | `-72(%rbp)` (`23` / `20`) | Checked every op by `code.get(pc)`; temporarily clobbered & reloaded in `GetPropNamed` and other arms |
| `%r14` | `code.as_ptr(): *const RegInst` | none | Instruction fetch `(%r14, %rax, 4)` every op |
| `%r15` | `regs.as_mut_ptr(): *mut Value` | `-64(%rbp)` (`40` / `30`) | 87 indexed operand loads/stores; **still mirrored to stack** for multi-arg helper calls |

One additional hot value lives in a caller-saved register between calls:
- `%r11` = `regs.len(): usize` — clobbered by every one of the 53 hot `callq` sites and reloaded from `-48(%rbp)` **`57` times total (`39` hot)**.

### 1.2 Stack-spilled segment-invariant & loop-carried state (`(%rbp)` slots)

Every remaining value initialized before `'dispatch` (`crates/qjs-runtime/src/bytecode/vm.rs:379-421`) spills to the stack:

| Stack slot(s) | Rust value | Ops (total / hot) | Duplication / liveness cause |
| --- | --- | --- | --- |
| `-56(%rbp)` | `self: &mut Vm` / `active: &mut ActiveFrameCache` | **84 / 76** | Most-accessed value in `'dispatch`; evicted because all 5 callee-saved GPRs are full |
| `-48(%rbp)` | `regs.len(): usize` | **57 / 39** | Fat slice length passed to ~40 helpers + bounds checks |
| `-64(%rbp)` | `regs.as_mut_ptr()` mirror | **40 / 30** | Reloaded around calls/temp uses of `%r15` |
| `-208..-152(%rbp)` | `meta: FrameMeta` (56 B: `prefix` 16B, `header`, `bytecode`, `realm`, `domain`, `root_env`, `is_root`) | **39 / 27** (`leaq`) + field init | Passed by pointer to 27 hot OOL call sites |
| `-72(%rbp)` | `code.len()` mirror | **23 / 20** | Reloaded when arms borrow `%r13` |
| `-88(%rbp)`, `-80(%rbp)` | `constants: &[Value]` (`ptr`, `len`) | **40 / 34** (20+20 / 17+17) | Used by 9 constant-bearing arms (`LoadConst`, `*Const*`, `*Global`) |
| `-96(%rbp)` | `bytecode: &Bytecode` | **16 / 10** | **Duplicates `meta.bytecode` (`-184(%rbp)`)** |
| `-104(%rbp)` | `realm: &Realm` | **14 / 9** | **Duplicates `meta.realm` (`-176(%rbp)`)** |
| `-144(%rbp)` | `top_idx: usize` | **10 / 5** | Only needed outside `'dispatch` (`vm.rs:1127`) and OOB error (`vm.rs:433`) |
| `-128(%rbp)` | `sret` (`Result<FrameExit, RuntimeError>`) | **8 / 1** | Only needed on function return |
| `-132(%rbp)` | `header_flags: u32` | **6 / 5** | Used by 3 arms (`ClearLocal`, `LoadThis`, `GetPropNamed`) |
| `-224(%rbp)`, `-272(%rbp)`, `-280(%rbp)` | `domain`, `header`, `&prefix[1]` | **8+ / 4+** | **All three duplicate fields already inside `meta` (`-208..-168(%rbp)`)** |
| `-256..-248(%rbp)` | `authority_at_entry: u128` (16 B) | **6 / 2** | Only read outside `'dispatch` (`vm.rs:1193,1205`) in release; live across entire loop |
| `-312(%rbp)` | `interrupt_state: &Cell<u8>` | **2 / 1** | Only read on backward branches (`target < pc`) |
| `-320(%rbp)` | `reg_code: &RegCode` | **2+ / 2+** | Derived from `bytecode`; passed to `*Global` and `try_inline_general_op` |

Remaining slots (`-116..-114`, `-216`, `-232`, `-240`, `-264`, `-352`, etc.) hold frame-exit state (`boundary_depth`, `prefix_base`, `top_idx * 64`) and per-arm temporary spills.

### 1.3 Which arms extend live ranges and cause the five historic `regs_ptr` spills

`Vm::dispatch` matches **61 of `RegOp`'s 137 variants across 48 match arms** (`vm.rs:450-1096`):

1. **15 pure thin-wrapper arms** already make an `#[inline(never)]` OOL call on their fast path (`ClearLocal`, `LoadThis`, 6 `*Global` ops, `GetThisMethodNamed`, `GetMethodNamed`, `SetPropNamed`, `GetPropIndex`, `SetPropIndex`, `Call`, `CallResolved`, `CallResolvedGuardedMathUnary`, `ToNumeric`, `Update`, `CompareGlobalConstJumpFalse`, and 6 `try_inline_general_op` ops). Every one of these arms adds a jump-table entry, a call-clobber barrier, and multi-argument marshaling inside `'dispatch` without executing any fast path inline.
2. **19 of the 53 hot `callq` sites spill 1–5 extra arguments onto `(%rsp)`** because SysV x86-64 passes only 6 integer arguments in registers (`%rdi..%r9`), while our helpers take 7–11 scalar/slice-pair arguments:
   - **5 stack args (11 ABI args)**: `try_fast_get_index` (`+1986`)
   - **4 stack args (10 ABI args)**: `try_fast_set_index`, `try_compare_const_jump_false_general` (×2), `try_binary_const_slow`
   - **3 stack args (9 ABI args)**: `try_fast_global_op`, `try_fast_set_prop`, `try_fast_native_slice_call_in_regs`, `try_store_const_local_slow`
   - **2 stack args (8 ABI args)**: `try_fast_get_method_named`, `try_binary_const_non_number`, `try_compare_jump_false_general`, `try_binary_slow`, `try_fast_get_prop`
   - **1 stack arg (7 ABI args)**: `try_compare_global_const_numbers`, `try_binary_const_miss` (×2), `try_private_store_local_src`, `try_fast_get_named_captured_local`
3. **Why all six `regs_ptr` spills happened (S10.3b, S11.1-R4, S11.2-p1, S11.3-p1, S11.3-r1, and Part A H1-OOL `7c73f765`)**: With **5/5 callee-saved GPRs saturated (0 spare)**, **53 call-clobber barriers** inside `'dispatch`, and **19 stack-arg marshaling blocks**, any arm that adds one live value across a branch/call (or adds one more arm/block in `'dispatch` — even a single `#[inline(never)]` mixed-number helper in [Part A](../diagnostics/T077-stage11-diag/README.md)) tips LLVM `RegAllocGreedy`'s global spill-weight heuristic. Because `regs_ptr` is already mirrored at `-64(%rbp)` for helper calls, `RegAllocGreedy` frequently chooses to evict `regs_ptr` globally instead of splitting `pc`/`code_ptr`/`inst`, inserting a `-64(%rbp)` reload into every hot arm.

### 1.4 Why unoptimized debug stack frames grew (`3,264 B → 3,664 B`)

In unoptimized debug builds (`opt-level = 0`), rustc/LLVM does not share stack slots across disjoint `match` arms or inline blocks inside `Vm::dispatch`. Every new `let` binding, temporary `NumericWords`/`Option<...>` return, or inlined helper inside any arm of the 48-arm `match` permanently inflates `Vm::dispatch`'s debug frame. S11.2 added `+400 B` to `Vm::dispatch::<false>` (`3,264 B → 3,664 B`) and `+432 B` to `Vm::dispatch::<true>` (`3,680 B → 4,112 B`), while every other frame in the `forEach`/`map`/`reduce`/`yield*` recursion chain changed by `+0 B` (accounting for the full `forEach 1043 → 1006` debug depth drop).

---

## 2. How Mature Interpreters Avoid This — and Stable Rust 1.95 Feasibility

| Engine / Mechanism | How it eliminates register pressure | Expressible in **stable Rust 1.95**? | Debug stack-depth & release guarantees |
| --- | --- | --- | --- |
| **QuickJS-NG** (`JS_CallInternal`, `third_party/quickjs-ng/quickjs.c:17550-17650`) | Single C `switch`/computed-goto loop, but keeps only **4–5 live locals** (`pc`, `sp`, `var_buf`, `ctx`, `b`) and passes **2–4 args** (`ctx, sf, ...`) to cold helpers (`noinline`). All frame metadata lives behind `sf` (`JSStackFrame*`) and `b` (`JSFunctionBytecode*`). | **Yes (except computed goto).** Safe Rust expresses the minimal live-state struct pointer + uniform 2–3-arg `#[inline(never)]` helpers cleanly; LLVM lowers dense `match` on `u8` discriminant to a single jump table. | **Strong in release** (frees 1–2 callee-saved GPRs, zero stack-arg pushes). **Partial in debug** unless cold arms are also moved out of `dispatch` into an OOL helper (otherwise the giant `match` still inflates the debug frame). |
| **CPython 3.14** tail-call interpreter (`PEP`/Clang `musttail`) | Each opcode is a tiny function `(frame, stack_pointer, tstate, next_instr, oparg)` that tail-calls the next handler via `[[clang::musttail]]`. Every opcode gets its own isolated regalloc scope with pinned argument registers. | **No.** Stable Rust 1.95 has no `become` / guaranteed tail-call elimination (`explicit_tail_calls` is unstable nightly). | **Unacceptable in debug** (ordinary calls overflow the stack on loops) and **unguaranteed in release** (LLVM may decline sibling-call TCO whenever stack frames/ABIs mismatch). |
| **wasm3 / M3** threaded tail-call handlers | Same pinned-argument-register continuation-passing model (`_r0`, `_fp0`, `pc`, `sp`, `mem`), relying on guaranteed TCO in C/Clang. | **No** (same lack of guaranteed TCO in stable Rust 1.95). | Same as CPython 3.14: stack overflow in debug, fragile/unguaranteed TCO in release. |
| **LuaJIT / JSC LLInt** (`dynasm` / `offlineasm`) | Handwritten assembly interpreter with fixed architectural registers (`PC`, `BASE`, `DISPATCH`, `KBASE`) and custom non-SysV calling convention to C slow paths. | **No.** Forbidden by project rules (no inline assembly, no FFI). | N/A. |
| **Two-level loop in stable Rust** (Tiny hot `match` + single uniform `#[inline(never)]` OOL dispatcher) | Combines QuickJS-NG's minimal live-state pointer with structural isolation: only the hottest ~15–20 inline ops stay inside `'dispatch` (with ~0 OOL calls on their fast paths); all other ops and slow misses route through **one uniform 3-arg `#[inline(never)]` function** `(ctx, regs, inst) -> StepAction`. | **Yes — 100% safe stable Rust 1.95.** | **Strong in BOTH release and debug.** Release gets a ~5–7 KiB hot loop with 1–2 spare callee-saved GPRs and zero stack-arg spills. Debug `Vm::dispatch` frame drops from `3,664 B` to `<1,800 B`, and because `Call`/`Return` return `SegmentBreak` *out* of `dispatch_other` before invoking callbacks, `dispatch_other`'s debug frame is **never live on recursive JS/host stacks**. |

---

## 3. Candidate Designs (Least to Most Invasive)

### Design 1 (Least invasive): Minimal Live-State Contract (`DispatchCtx` pointer)

**Shape**: Keep the existing 48-arm `match inst.op` in `Vm::dispatch`, but bundle all segment-invariant state (`active`, `meta`, `reg_code`, `constants`, `header_flags`, `interrupt_state`, `authority_at_entry`, `top_idx`) into a single stack struct `DispatchCtx<'ctx>` initialized once per `'frame` iteration. Keep only **4–5 locals** across `'dispatch`: `pc`, `code_ptr`, `code_len`, `regs: &mut [Value]`, and `ctx: &mut DispatchCtx<'_>`. Rewrite the ~25 OOL helpers called from `'dispatch` to take uniform `<= 5`-register signatures `(ctx: &mut DispatchCtx<'_>, regs: &mut [Value], inst: RegInst)` (or a `u16`/`usize` index) — zero stack-pushed arguments.

- **Live state & spills**: Eliminates all 19 stack-arg call marshaling sequences and all duplicate stack slots (`-96`, `-104`, `-224`, `-272`, `-280`, `-256..-248`, `-320`). `ctx` occupies 1 register (replacing `-56(%rbp)` `active` + `-208(%rbp)` `meta`), cutting `(%rbp)` ops from `444` to `~220–260`. However, all **53 hot `callq` clobber barriers** remain inside `'dispatch`'s CFG, so LLVM must still allocate across a 16+ KiB, 48-arm CFG with 40 call targets.
- **Per-op instruction cost**: **-1 to -2 insns** on arms that previously reloaded `active`/`meta`/`constants` and pushed stack args; **+1 load** (`ctx->constants` or `ctx->header_flags`) on arms that read cold fields from `ctx` (already loaded from `(%rbp)` today, so net ~0!).
- **Code size**: `Vm::dispatch::<false>` shrinks modestly from `19.2 KiB` to `~15–16 KiB` (removes arg-push code, keeps all 48 arms).
- **Existing fast paths**: Stay in place; only helper parameter lists change.
- **Debug frame depth**: **Minimal improvement (`~3,664 B → ~3,200 B`)** — all 48 arms and their local temporaries remain in `Vm::dispatch`, so it does **not** structurally fix the debug depth budget.
- **Migration size**: Small-medium (~3–5 days, mechanical signature cleanup across `vm.rs`, `inline_data.rs`, `inline_props.rs`, `inline_specialized.rs`).
- **Risks**: Leaves a 15+ KiB, 53-call single function; the next 2–3 opcodes or S11.3 `FastReturn` can still trigger `RegAllocGreedy` instability. Does not fix debug stack depth.

### Design 2 (Recommended): Two-Level Dispatch Loop (Tiny Hot Core + Uniform OOL Mid/Slow Dispatcher)

**Shape**: Split `Vm::dispatch` structurally along the natural hot/mid/cold boundary, using `DispatchCtx<'ctx>` from Design 1:

1. **Level 1 — Tiny Hot Core (`'dispatch` inside `Vm::dispatch`)**:
   - Retains **only the ~16–20 hottest inline-only opcodes** whose fast paths require **zero OOL calls**:
     - Locals/data: `LoadConst`, `Dup`, `ClearReg`, `LoadLocal`, `StoreLocal`, `AssignLocal`, `StoreConstLocal`
     - Arithmetic & comparisons: `Add`, `Sub`, `Mul`, `AddConst`, `StrictEqConst`, `Binary`, `BinaryConst`, `UpdateLocal`, `Unary`
     - Control flow: `Jump`, `JumpIfFalse`, `JumpIfTrue`, `JumpIfNotNullish`, `CmpLtJumpFalse`, `CmpConstStrictEqJumpFalse`, `CompareJumpFalse`, `CompareConstJumpFalse`
     - Hot property fast paths: `GetPropNamed`/`GetThisPropNamed` (monomorphic shape-hit inline), `GetProp`/`SetProp` (dense-array inline)
     - Optional: `BindingBoundary` (no-op in `SLOW=false`)
   - **Critical rule**: Every inline fast path executes **with ZERO `callq` inside its arm**. On any cache miss, non-number fallback, captured cell, heap truthiness, or non-hot opcode (`ClearLocal`, `LoadThis`, `*Global`, `GetMethodNamed`, `SetPropNamed`, `GetPropIndex`, `SetPropIndex`, `Call*`, `New`, `ToNumeric`, `Update`, `Typeof`, `NewArray`, `NewObject*`, `Return`, etc.), the arm breaks/jumps to **ONE shared exit point** at the bottom of `'dispatch` that calls ONE uniform `#[inline(never)]` 5-register function:
     ```rust
     #[inline(never)]
     fn dispatch_other(
         ctx: &mut DispatchCtx<'_>,
         regs: &mut [Value],
         inst: RegInst,
     ) -> StepAction // Continue | Branch(usize) | SegmentBreak
     ```
     (`ctx`=`%rdi`, `regs.ptr`=`%rsi`, `regs.len`=`%rdx`, `inst`=`%rcx,%r8` → **5 regs, 0 stack args**; `StepAction` is 16 bytes → returns in `%rax,%rdx`, **0 sret**!)
   - **Bonus invariant (optional in Phase 2, zero bytecode breakage)**: Append a trailing `RegOp::EndOfCode` sentinel to every `RegCode::insts` (and bounds-check `target < code_len` only inside `'branch`). Linear `pc += 1` can then never overrun `code`, freeing `%r13` (`code.len()`) completely! Even **without** the sentinel, removing `inst` from callee-saved residency across 53 calls already frees `%r12` for `ctx` (`&mut DispatchCtx`), and keeping `code_len` in `ctx` (or freeing `%r13` via sentinel) gives **1–2 guaranteed spare callee-saved GPRs**.
2. **Level 2 — Uniform Mid-Tier Dispatcher (`dispatch_other`)**:
   - Handles all 15 previously thin-wrapper arms (`SetPropNamed`, `GetMethodNamed`, `GetPropIndex`, `SetPropIndex`, `*Global`, `Call`/`CallResolved` fast native, `LoadThis`, `ClearLocal`, `NewArray`/`NewObject*`, etc.) AND all secondary fast-path misses (`try_binary_slow`, `try_non_number_binary_fast`, `try_compare_*_general`, `try_fast_get_prop` slow, `CacheData::get_slow_into`, `is_truthy_heap`, `try_captured_cell_*`).
   - Returns `StepAction::Continue` (resume `'dispatch` at next `pc`), `StepAction::Branch(target)` (take branch with backedge interrupt check), or `StepAction::SegmentBreak` (exit `'dispatch` to `'frame` for `Return`, JS `Call*`, `New`, throw, or binding-authority change).
   - Because `Call*`/`New`/`Return` return `StepAction::SegmentBreak`, **`dispatch_other` pops its stack frame BEFORE entering any recursive JS or host callback (`forEach`/`map`/`reduce`/`yield*`)**!
3. **Level 3 — Segment Break (`'frame` loop)**:
   - Unchanged (`try_fast_return_to_caller`, `try_fast_call_local`, `handle_call_or_return_miss`, `handle_segment_miss`), except now `Vm::dispatch` has enough codegen headroom that `S11.3` (`FastReturn` / `CallLocal` direct-leaf) can be evaluated cleanly without evicting `regs_ptr`.

- **Live state & spills**:
  - Live across `'dispatch`: `pc` (`%rbx`), `code_ptr` (`%r14`), `regs_ptr` (`%r15`), `ctx` (`%r12`), and either `code_len` or `regs_len` (`%r13`). **5/5 or 4/5 with 1 spare callee-saved GPR!**
  - Hot `callq` sites inside `'dispatch`: drops from **53 (`19` with stack args) → ~3–6 total (`0` with stack args)** (just `dispatch_other` + rare cold NaN/drop helpers if not merged into `dispatch_other`).
  - `(%rbp)` stack ops: drops from **`444` (`287` hot) → `< 150` (`< 80` hot)**.
  - `regs_ptr` eviction becomes **structurally prevented**: no hot arm has a call clobber barrier, and `ctx` holds all cold/medium fields behind one pointer.
- **Per-op instruction cost**:
  - **Hot inline ops (~80–90% of dynamic ops)**: **-2 to -6 insns/op** (eliminates `-56(%rbp)` `active` reloads via `(%r12)`, eliminates `regs_ptr` reloads, tighter I-cache footprint `~5–7 KiB` fits inside L1i + uOp cache / DSB!).
  - **Mid-tier ops already OOL today (`SetPropNamed`, `GetPropIndex`, `*Global`, `LoadThis`, etc.)**: **neutral to -3 insns/op**! Today they ALREADY pay an OOL `callq` PLUS 1–5 stack-arg pushes and a `-48(%rbp)` reload; routing them through `dispatch_other` replaces a 10-arg call with a 5-reg call + one small inner switch.
  - **Rare inline-miss ops** (e.g. `GetPropNamed` shape miss, `Binary` non-number, `JumpIfFalse` on heap object): **+3–5 insns** (one extra switch inside `dispatch_other`), negligible because these paths already execute 50–300+ instructions.
- **Code size**: `Vm::dispatch::<false>` hot body drops from **`13,924 B` → `~5,500–7,500 B`** (`total` from `19,248 B → ~9,000–11,000 B`), cutting total dispatch I-cache footprint roughly in half and improving loop-top / hot-arm DSB residency.
- **Existing fast paths**: Every hot inline fast path (`LoadLocal`, `StoreLocal`, `Add`/`Sub`/`Mul`, `Binary`, `CompareJumpFalse`, `GetPropNamed` mono-hit, `GetProp`/`SetProp` dense-array) stays inline in Level 1 with **zero semantic change**. All 15 thin OOL arms and ~25 slow-miss calls move cleanly into `dispatch_other`.
- **Debug frame depth**: `Vm::dispatch::<false>` debug frame drops from **`3,664 B` → `~1,400–1,900 B`** (saving `~1.8–2.2 KiB` per recursive `forEach`/`map`/`reduce`/`yield*` cycle), turning the Stage 11 debug depth regression (`1043 → 1006`) into a **net +150–250 frame improvement over `main`**.
- **Migration size**: Medium (~1–1.5 weeks total, staged cleanly: Step 1 `DispatchCtx`, Step 2 move the 15 thin OOL arms into `dispatch_other`, Step 3 collapse secondary slow-miss calls from hot arms into `dispatch_other`, Step 4 optional `EndOfCode` sentinel if `%r13` headroom is still desired).
- **Risks**:
  1. Moving a secretly hot mid-tier op (`SetPropNamed`, `GetMethodNamed`, `GetPropIndex`) behind an extra inner switch inside `dispatch_other` could add ~3–4 instructions/op on property-write-heavy cases (`lodash`, `immutable`, `papaparse`). Mitigation: keep `dispatch_other`'s inner `match` dense/small, or promote any single op proven >3% dynamic share + inlineable (`SetPropNamed` mono-hit) into Level 1 — which Level 1 now has headroom to absorb safely.
  2. `DispatchCtx` aliasing with `regs`: easily avoided by keeping `regs: &mut [Value]` outside `DispatchCtx` (passed as the 2nd arg to `dispatch_other`), 100% safe Rust.
  3. Monomorphization of `dispatch::<true>` vs `dispatch::<false>`: keep `dispatch_other` **non-generic** (handles `SLOW` via a flag in `ctx` or only called from `SLOW=false` fast paths) so we don't duplicate code size.

### Design 3 (Most invasive): Handler-Table Dispatch with Trampoline

**Shape**: Replace `match inst.op` with a static function-pointer table `[fn(&mut DispatchCtx<'_>, &mut [Value], RegInst) -> StepAction; 137]` invoked from a ~30-byte trampoline loop:
```rust
loop {
    let inst = *code.get(pc)?;
    pc += 1;
    match HANDLERS[inst.op as usize](&mut ctx, regs, inst) { ... }
}
```

- **Live state & spills**: Completely eliminates cross-opcode regalloc interference (`0` global spills in the trampoline, each handler has its own independent LLVM regalloc scope).
- **Per-op instruction cost**: **Severe regression (+10–25 insns / +15–40% wall on tight arithmetic/local loops).** Without guaranteed tail calls in stable Rust 1.95, **every single opcode** pays: an indirect `callq *(%table,%op,8)`, callee prologue/epilogue (`push`/`pop` or stack frame), return, branch on `StepAction`, and re-reading `regs`/`ctx` in the next handler. For 4-instruction ops (`LoadLocal`, `Dup`, `Add`, `Jump`, `CmpLtJumpFalse`), the call/return round-trip triples the per-op cost and defeats CPU return-stack / BTB throughput compared to a single loop jump table.
- **Code size**: Trampoline is `<200 B`, total binary size grows modestly from 137 separate prologues/epilogues.
- **Existing fast paths**: Every single arm must be refactored into a standalone `fn` with uniform signature.
- **Debug frame depth**: Best possible (`Vm::dispatch` `< 500 B`), though Design 2 already solves debug depth cleanly without paying per-op indirect-call overhead.
- **Migration size**: Large (~2–3 weeks).
- **Risks**: Structurally uncompetitive in stable Rust 1.95 without `become` / `musttail` (only becomes viable if Rust stabilizes explicit tail calls). **Not recommended.**

### Comparison Summary

| Criterion | Current (`3b23b5ac`) | Design 1 (`DispatchCtx` only) | **Design 2 (Two-Level Core, Recommended)** | Design 3 (Handler Table) |
| --- | --- | --- | --- | --- |
| Live callee-saved GPRs needed | 5/5 (+ `active` spilled!) | 5/5 (0 spare, `ctx` resident) | **4–5/5 (1 spare w/ sentinel; `ctx`+`regs_ptr` resident)** | 3/5 in trampoline |
| Hot `callq` sites in `'dispatch` | 53 (19 w/ stack args) | ~53 (0 w/ stack args) | **~3–6 (0 w/ stack args)** | 1 indirect call **per op** |
| `(%rbp)` stack ops (total / hot) | 444 / 287 | ~240 / ~140 | **<150 / <80** | <40 in trampoline |
| Hot body size (`dispatch::<false>`) | 13,924 B (19.2 KiB total) | ~11,500 B (~15.5 KiB total) | **~5,500–7,500 B (~9.5–11 KiB total)** | <300 B + 137 handlers |
| Per-op cost (hot arithmetic/local) | Baseline | ~0 to -2 insns | **-2 to -6 insns (DSB-friendly)** | **+10–25 insns (regression)** |
| Debug `dispatch::<false>` frame | 3,664 B (`forEach` 1006) | ~3,200 B (~1050) | **~1,400–1,900 B (`forEach` ~1200+)** | ~500 B |
| Safe stable Rust 1.95 | Yes | Yes | **Yes** | Yes (slow w/o `become`) |
| Migration effort | — | 3–5 days | **1–1.5 weeks (staged)** | 2–3 weeks |

---

## 4. Minimal 1–2 Day Validation Experiment (Design 2)

Before committing to a full migration, validate **Design 2** on a throwaway branch (`exp/t077-dispatch-two-level`) atop `3b23b5ac` in **1–2 days** with zero semantic changes and zero `unsafe`:

### 4.1 Experiment Scope (minimal slice proving all structural claims)

1. Introduce `struct DispatchCtx<'ctx>` in `crates/qjs-runtime/src/bytecode/vm/inline_data.rs` holding `active: &'ctx mut ActiveFrameCache`, `meta: FrameMeta<'ctx>`, `reg_code: &'ctx RegCode`, `constants: &'ctx [Value]`, `header_flags: u32`, `interrupt_state: &'ctx Cell<u8>`.
2. Keep `pc`, `code`, `regs`, and `ctx: &mut DispatchCtx<'_>` in `Vm::dispatch::<false>`.
3. Move **all 15 pure thin-wrapper arms** PLUS **the 12 multi-arg secondary miss calls** (`try_binary_slow`, `try_non_number_binary_fast`, `try_binary_const_slow`, `try_binary_const_non_number`, `try_binary_miss`, `try_binary_const_miss`, `try_compare_jump_false_general`, `try_compare_const_jump_false_general`, `try_store_const_local_slow`, `try_fast_get_prop`, `try_fast_set_prop`, `CacheData::get_slow_into` / `fast_get_named_non_object_into`) out of `'dispatch` behind **one** `#[inline(never)] fn dispatch_other(ctx: &mut DispatchCtx<'_>, regs: &mut [Value], inst: RegInst) -> StepAction` (5 ABI register args, 0 stack args, 16 B return in `%rax/%rdx`).
4. Leave the ~20 hot inline arms (`LoadConst`, `Dup`, `ClearReg`, `LoadLocal`, `StoreLocal`, `AssignLocal`, `StoreConstLocal`, `GetPropNamed`/`GetThisPropNamed` mono-hit, `GetProp`/`SetProp` dense-hit, `Unary`, `UpdateLocal`, `Add`, `Sub`, `Mul`, `AddConst`, `StrictEqConst`, `Binary`, `BinaryConst`, `CmpLtJumpFalse`, `CmpConstStrictEqJumpFalse`, `CompareJumpFalse`, `CompareConstJumpFalse`, `Jump`, `JumpIfFalse`, `JumpIfTrue`, `JumpIfNotNullish`, `RequireObjectCoercible`, `RequireCallable`) inline in `'dispatch` — **zero** fast-path calls inside those arms (on any miss, jump to the single `dispatch_other` call site).
5. **Stress-test headroom on the same branch (or immediate 2nd commit)**: re-apply the branchy 3-way numeric path (Part A H1) **and** `S11.3 FastReturn` on top of the two-level loop to verify whether the architecture actually holds `regs_ptr` in a callee-saved register under the exact changes that previously broke it!

### 4.2 Measurement Protocol (iMac `x86_64-apple-darwin` + local `aarch64` debug probe)

1. Run `scripts/dispatch-size-report.sh` + `objdump -d` disassembly audit of `Vm::dispatch::<false>` on iMac release binary.
2. Measure debug stack frame size (`objdump` prologue of `Vm::dispatch::<false>` & `<true>`) and run `depthmine foreach` / `yield_star` in debug mode.
3. Run 9-pair iMac screen (`tools.benchmark.screen`) vs `3b23b5ac` across all 10 Development cases + 7 External/Sentinel cases (instructions + wall, cycle-free).

### 4.3 Explicit Confirm & Kill Criteria

**Confirm (proceed to full migration + Stage 11 repair atop Design 2)** — ALL of:
1. **Structural register relief**: `regs_ptr_callee_saved == True` AND `ctx` (`&mut DispatchCtx`) stays in a callee-saved register (`-56(%rbp)` `active` spill eliminated), hot `callq` sites in `'dispatch` `<= 12` with **`0` stack-passed arguments**, total `(%rbp)` stack ops **`<= 200`** (down from `444`), and `dispatch::<false>` hot body **`<= 8,500 B`** (down from `13,924 B`).
2. **Headroom under real load**: Applying H1 (branchy 3-way numeric) + `S11.3 FastReturn` atop the two-level loop **preserves `regs_ptr_callee_saved == True`** without any local outlining hack.
3. **Debug depth recovery**: Debug `Vm::dispatch::<false>` frame drops **`<= 2,200 B`** (down from `3,664 B`), restoring debug `depthmine foreach` to **`>= 1,043`** (at or above `main` `c2f42874`).
4. **No net instruction or wall regression** from the structural refactor alone (against `3b23b5ac` before H1/H2): Development instruction geomean **`<= 1.005`** and Development wall geomean **`<= 1.005`** (not worse than `3b23b5ac`), External instruction geomean **`<= 1.005`**.

**Kill (stop Design 2 and fall back to Design 1 or re-scope)** — ANY of:
1. LLVM still spills `regs_ptr` or keeps `(%rbp)` stack ops **`> 260`** after moving the 15 thin wrappers and 12 secondary miss calls out of `'dispatch`.
2. `DispatchCtx` indirection or the extra inner switch in `dispatch_other` regresses Development or External instruction geomean by **`> 1.5%` (`> 1.015`)** against `3b23b5ac` (after verifying no single hot op like `SetPropNamed` was accidentally demoted — allow one 1-hour check promoting a single >3% dynamic op back to Level 1 before declaring kill).
3. Adding H1 + `S11.3 FastReturn` atop the validated two-level core still triggers a `regs_ptr` spill without outlining.

## Lead amendments

Recorded from lead review (`2026-12-06`) authorizing the Design 2 validation experiment on real branch `agent/t077-exec-core-s12/agy` (branched from `8bd1d0a6`; never push to `origin`; never merge `main`):

1. **Hot-set rule.** The Level-1 opcode set must be chosen by a stated, general rule — pooled dynamic opcode frequency across the development, external, and broad+sentinel selection lanes, plus the requirement that the arm's fast path has no out-of-line call — and must be shown stable when the single largest contributing case is excluded. Commit the counts and the rule under `tasks/diagnostics/T077-dispatch-exp/hot-set.json`. No opcode is included or excluded because of one benchmark.
2. **Measure the lane that broke.** The 9-pair iMac screen covers all 10 development cases, the 12 external Stage 11 screen cases plus named `3d-morph` and `imaging-gaussian-blur`, and the 13 broad+sentinel Stage 11 screen cases (including `heterogeneous_property_read`, `empty_loop`, `local_read`, `plain_function_call`, `recursive_call_tree`, `matter-js`, `math-partial-sums`, `3d-morph`, `imaging-gaussian-blur`). Kill criterion 2 (`> 1.5%` instruction geomean regression) also applies to the broad+sentinel instruction geomean.
3. **Correct engine before measuring.** Each measured head passes `./scripts/check.sh` and `QJS_CLI_PROFILE=release ./scripts/compare-qjs.sh` first; record the exact commands.
4. **Order.** One commit per step, each verified and measured before advancing:
   - **(a)** structural refactor alone (`DispatchCtx` + Level-1 hot core + single uniform `dispatch_other`) → codegen report + debug frame sizes + 9-pair screen vs `3b23b5ac`;
   - **(b)** H1 branchy 3-way numeric path → codegen report + debug frame sizes + 9-pair screen;
   - **(c)** `S11.3 FastReturn` → codegen report + debug frame sizes + 9-pair screen.
   Evaluate confirm/kill against §4.3 plus Amendment 2.
5. **Stop after the experiment.** Whether it confirms or kills, stop and report; do not start the full migration, the 3-block preview, or remaining Stage 11 repairs. Safe Rust only (stop and report if the borrow structure appears to need `unsafe`); no FFI, no inline assembly, no `async`, general optimizations only, held-out never touched.

## Lead amendments, attempt 2

Recorded from lead review (`2026-12-06`) after Step (a) (`43628fb3`) was killed at `1488d58f` (Kill 1: `regs_ptr` evicted to `%r11`, `327` `(%rbp)` ops; Kill 2: Dev `1.0857`, Ext `1.1062`/`1.1126`, Broad+Sent `1.0693`). One final attempt is authorized on `agent/t077-exec-core-s12/agy` (continuing from `1488d58f`, reusing `DispatchCtx` and `hot-set.json`; never push to `origin`; never merge `main`), removing all three root causes proven by Step (a):

1. **One call per miss, no second switch.** Every Level-1 miss and every non-Level-1 opcode calls its own handler directly with a uniform `<= 5`-argument-register signature (`active`, `&ctx`, register window, `inst` → `StepAction`), zero stack arguments, zero `sret`, and zero redundant preamble re-checks. The opcode's arm in `'dispatch` is the only switch. Cold `Value` leaf calls (`overwrite_heap_slot_cold`, `encoded_canon_nan_cold`, …) may stay.
2. **`'frame` out of `Vm::dispatch`.** Calls, returns, and segment misses live in a separate outer function; `Vm::dispatch` contains the `'dispatch` loop only.
3. **No lengths in the loop (Step (a2)).** Establish invariants once at `RegCode` construction (single linear pass: register operands `< num_registers`, jump targets `< len`, last instruction is a terminator, constant/site indices in bounds; measure compile-time cost separately on `meriyah/parse` and eval-heavy cases, avoiding S8.1's `FetchStep` / `pc * 12` bookkeeping and heavyweight verifier) and at segment entry (`regs.len() >= num_registers`, `pc < code.len()`). Confine `#[allow(unsafe_code)]` to one small module (`bytecode/vm/unchecked.rs`) exposing safe `VerifiedCode` / `RegWindow` APIs with `// SAFETY:` proofs, `debug_assert!` mirrors, Miri tests (including segment-break window re-formation across storage growth), ASan release `compare-qjs`, and release-mode malformed-`RegCode` rejection tests.
4. **Steps & gates.**
   - **(a1)** constraints 1 + 2 only (100% safe Rust) → `./scripts/check.sh`, release `./scripts/compare-qjs.sh`, codegen report, debug frame sizes, 9-pair iMac screen vs `3b23b5ac` on the same 37 cases.
   - **(a2)** add constraint 3 (no lengths in `'dispatch`) → `./scripts/check.sh`, release `./scripts/compare-qjs.sh`, Miri on `unchecked.rs`, ASan release `compare-qjs`, release malformed-`RegCode` rejection test, construction-check cost measurement, codegen report, debug frames, 9-pair screen vs `3b23b5ac`.
   - **Only if (a2) meets every confirm criterion of §4.3 (with Amendment 2)**: **(b)** H1 branchy 3-way numeric path → verify + codegen + screen; **(c)** `FastReturn(Value)` → verify + codegen + screen.
   - Kill criteria unchanged (§4.3 + Amendment 2). Stop after the last step reached and report; do not run the preview. If (a2) is killed, state in one paragraph whether any part of this direction is still worth pursuing on the evidence.


