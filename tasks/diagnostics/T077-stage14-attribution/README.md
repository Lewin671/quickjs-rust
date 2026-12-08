# T077 Stage 14 Attribution & Call-Path Design (`main` `da537c75`)

Fresh post-Stage-13 attribution and structural call-path design study atop `main` (`da537c75`, Development `1.3468×` QuickJS-NG, External `0.9603×` NG), settling Part A (`big.js/arith` bisect and call-path anatomy) and Part B (three architectural designs and two measured prototypes) for the frozen [Stage 14 proposal](../../proposals/T077-exec-core-stage14.md). Machine-verified data lives in [summary.json](summary.json). **Held-out was never read, listed, run, profiled, or used for scope selection.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every hardware-counter figure below uses **retired instructions and wall time only**.

---

## 1. Provenance

- **Measured `main` revision**: `da537c752eeca0437e76e357aa4c13a5088f2076` (`da537c75`, post-Stage-13 merge + lead hardening `81b5d43d`; `Vm::dispatch::<false>`: `span=19,358 B`, `insns=4,500`, `subq=344 B`, `rbp=498`, `pbc=12`, `scaled8_top=[('%r14',43),('%r15',26),('%r13',25),('%rcx',22)]`).
- **Part A.1 iMac job (`--timing`, exit 0)**: `20261207T175254Z-t077-s14-bigjs-bisect` — 9 interleaved rounds of `development/big.js/arith` across all 7 Stage 13 commits (`3dd30fe9` → `da537c75`) with `Vm::dispatch::<false>` address/alignment/JCC-boundary audit.
- **Part B Prototype 1 (Design A, throwaway `exp/s14-indispatch-call`, SHA `72b3d2aeb849846da3dd68486015e5424b140696`, branch deleted)**: iMac job `20261207T182721Z-t077-s14-proto1` (exit 0, 926 s) — `ASM_SUMMARY`, `N → 2N` call/loop table vs `da537c75` & QuickJS-NG, and 9-pair 40-case screen; locally verified `2,446/2,446` unit tests, `349/349` release `compare-qjs`, `11/11` Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`), debug depths `1277/1235/1244/503`.
- **Part B Prototype 2 (Design B, throwaway `exp/s14-trampoline-call`, SHA `d54a37d0718be024833bec7810badca482cb8b77`, branch deleted)**: iMac job `20261207T184728Z-t077-s14-proto2-r2` (exit 0, 778 s; rerun of `20261207T184008Z-t077-s14-proto2` after fixing a bash-heredoc regex escaping typo in the `subq` parser) — `ASM_SUMMARY`, `N → 2N` call/loop table vs `da537c75` & QuickJS-NG, and 9-pair 40-case screen; locally verified `2,446/2,446` unit tests, `349/349` release `compare-qjs`, `11/11` Miri (`strict-provenance` + `tree-borrows` + `symbolic-alignment-check`), debug depths `1277/1235/1244/503`.

---

## 2. Part A.1 — `development/big.js/arith` `1.023` Bisect

In the Stage 13 formal run (`da537c75` vs `3dd30fe9`), `development/big.js/arith` regressed to `1.023` wall despite winning `0.9859i / 0.9793w` in the S13.3 screen. Bisecting every Stage 13 sub-step on the iMac (9 interleaved rounds, `20261207T175254Z-t077-s14-bigjs-bisect`):

| Step | Commit | Median Insns | Insns vs Base | Median Wall (ms) | Wall vs Base `[min, max]` | `Vm::dispatch::<false>` Addr | `mod 32` | Insns | 32B JCC |
|---|---|---:|---:|---:|---:|---|---:|---:|---:|
| Base | `3dd30fe9` | `12.6121B` | `1.0000` | `813.04` | `1.0000 [1.0000, 1.0000]` | `0x1000c3050` | `16` | `4,455` | `175` |
| S13.0 | `84c8ffcc` | `12.6108B` | `0.9999` | `812.88` | `0.9968 [0.9878, 1.0515]` | `0x1000c3fd0` | `16` | `4,455` | `175` |
| S13.1 | `4c9f8fe0` | `12.6105B` | `0.9999` | `813.64` | `1.0000 [0.9932, 1.0099]` | `0x1000c2390` | `16` | `4,455` | `175` |
| S13.2 | `b7846fd7` | `12.6106B` | `0.9999` | `812.89` | `1.0000 [0.9961, 1.0562]` | `0x1000c2dd0` | `16` | `4,455` | `175` |
| **S13.3** | `e81d83b8` | **`12.4333B`** | **`0.9858`** | **`797.63`** | **`0.9818 [0.9741, 0.9934]`** | `0x1000c2dd0` | **`16`** | `4,500` | `181` |
| **S13 final** | `e68e9da6` | **`12.4335B`** | **`0.9858`** | **`830.90`** | **`1.0232 [1.0155, 1.0499]`** | `0x1000c2d40` | **`0`** | `4,500` | `167` |
| `main` | `da537c75` | **`12.4335B`** | **`0.9858`** | **`834.43`** | **`1.0246 [1.0148, 2.0896]`** | `0x1000c2d40` | **`0`** | `4,500` | `167` |

**Verdict: 100% pure Comet Lake 32-byte JCC/DSB code layout.**
- S13.3 (`e81d83b8`) legitimately cut `big.js/arith` instructions by **`-1.42%`** (`12.612B → 12.433B`) and wall time by **`-1.82%`** (`0.9818`).
- `e68e9da6` (the debug-depth fix that moved cold `refine_segment_oob_error(&mut RuntimeError)` out of `Vm::run_current_activation`, which precedes `Vm::dispatch::<false>` in `.text`) shrank `run_current_activation` by `-144 B` (`-0x90`), shifting `Vm::dispatch::<false>` from `0x1000c2dd0` (`mod 32 = 16`) to `0x1000c2d40` (`mod 32 = 0`).
- All `4,500` instructions of `Vm::dispatch::<false>` are mnemonic-for-mnemonic identical and retired instructions are identical (`12.4333B` vs `12.4335B`, `+0.001%`), yet the 16-byte shift across the 32-byte Comet Lake DSB/JCC-erratum window moved wall time by `+4.17%` (`0.9818 → 1.0232`). There is no semantic or algorithmic regression in `big.js/arith`.

---

## 3. Part A.2 — Call-Path Anatomy (`da537c75` vs Target Minimum)

At `da537c75`, pure empty JS call+return (`call_empty_fn - empty_loop`) costs **`892.6` retired instructions** (`1,008.7 - 116.1`) vs QuickJS-NG's **`310.3`** (`448.3 - 138.0`), an excess of **`+582.3` instructions per call (`2.88×`)**. On the four reference call benchmarks (`20261207T184728Z-t077-s14-proto2-r2` base `da537c75` vs NG):
- `broad/plain_function_call`: `1,141.8i / 69.2 ns` vs NG `734.5i / 44.2 ns` (`+407.3i`, `1.555× / 1.566×`)
- `broad/method_call`: `1,338.9i / 79.4 ns` vs NG `789.6i / 47.3 ns` (`+549.3i`, `1.696× / 1.679×`)
- `sentinel/capturing_closure_call`: `1,615.1i / 99.9 ns` vs NG `952.7i / 56.9 ns` (`+662.4i`, `1.695× / 1.756×`)
- `sentinel/recursive_call_tree`: `1,334.2i / 87.4 ns` vs NG `629.3i / 42.5 ns` (`+704.9i`, `2.120× / 2.056×`)

### 3.1 Semantic Minimum vs Current `da537c75` Work (Common Case vs General Case)

**Common case definition**: plain JS callee (`!bound && !class_constructor && !native && !generator && !async && direct_leaf_template`), `CLEAN_SIMPLE`, no `arguments` object, no closures created, no `eval`/`with` or live dynamic scope, contiguous parameter slots, and `lexical_scope_proof == 0` (no unverified dynamic lexical scope).

| State Component | Minimum Required (Common Case) | Current `da537c75` Cost | Excess Paid Today | General Case (Slow Fallback) |
|---|---|---|---|---|
| **1. Dispatch loop boundary** | **0 exits**: stay inside `'dispatch`, save caller `resume_pc` into frame record, switch `(frame, regs_ptr, active_ptr, pc)` | **2 segment exits + 2 segment re-entries** (`Call` exits `'dispatch` -> `'frame` -> `enter_segment`; `Return` exits `'dispatch` -> `'frame` -> `enter_segment`) | **`~296` insns** (`48 + 102 + 44 + 102`: reload `RegInst`, `offset_from` div-by-12, switch `SegmentTag`+`op`, rebuild 25-store `FrameMeta` twice) | Segment exit -> `handle_call_or_return_miss` / `call_with_discard_fallback` / `finish_frame` |
| **2. Callee reference & liveness** | **0 `Rc` ops** when caller's local register keeps callee alive (`CallLocal` authoritative local) or moved from caller scratch (`Call`/`CallResolved` `ptr::replace`, no refcount bump!); borrow `callee_val_ptr` | `Rc<Function>::clone` on `CallLocal`/`CallGlobal` + `Rc<Function>::drop` (`decl`) on `storage.pop()` | **`~50` insns** (`incl`/`decl` + zero-check + drop glue) | Owned `Value::Function` in `prefix[0]` for bound/global/upvalue/dynamic callees |
| **3. Frame record & stack bounds** | Push compact `FastFrame` slot on pre-sized `fast_frames` (`frame_ptr < frame_limit`), check `callee_regs_ptr + callee_width <= regs_end` & `js_frames < max_js_frames` | `FrameStorage::reserve`, 13-store 64 B `FrameHeader` push onto `Vec<FrameHeader>`, 64 B `FrameHeader` copy on `Vec::pop()`, **unconditional `callq drop_in_place<Option<Box<ColdFrame>>>`** | **`~120` insns** (64 B copy + `ColdFrame` drop call + `Vec` push/pop length traffic) | Materialize `FrameHeader`s lazily on any `Miss`/`Interrupt`/`Throw`/`Suspend`; full `push()` + `ColdFrame` when needed |
| **4. `ActiveFrameCache` (136 B)** | **0 copy on call, 0 copy on return**: read `&tpl.clean_active` directly (pointer load!) for static-active callees (`static_active_safe`), restore caller's `active_ptr` on return | `flush_active_to_top()` (`~30` insns) + `install_clean_direct_leaf_active()` (136 B writes) + `load_active_from_top()` (re-unbox `prefix[0]` -> `bc` -> `tpl` + 136 B writes) | **`~170` insns** | Per-frame mutable `ActiveFrameCache` on `vm_active` / materialized `FrameHeader` for TDZ `let` (`ClearLocal`/`StoreLocal`), `eval`/`with`, or dynamic scopes |
| **5. `this` / arguments / return value** | Copy `argc.min(param_count)` args (`clone_local_value` for `CallLocal`/`CallGlobal`, `ptr::replace` move for `Call`/`CallResolved`); skip `this` when `FAST_CALL_NO_THIS`; write `ret_val` directly to `caller.regs_ptr[dst]` | Same copies + `split_at_mut` bounds checks + `store_slot` / `clear_written` nested slice loop over `&[Range<u16>]` | **`~45` insns** (nested range slice iteration + bounds checks when `written_ranges` is 1 contiguous range) | Non-contiguous `param_slots`, default/rest params, `arguments` object, sloppy `this` boxing (`receiver_for_used_this`), `new.target` / `CONSTRUCT` return override |
| **6. Exceptions, generators, async, interrupts** | **0 work on normal path**; check `interrupt_state == 0` once on call; if an op misses/throws/yields/awaits/interrupts inside a nested fast frame, exit `'dispatch` and call `#[cold] materialize_fast_frames` to commit `FastFrame[1..=d]` to `storage.frames` before the existing unwinder/suspender runs | Same unwind/suspend machinery runs on `storage.frames` | **`0` insns** (amortized only on cold exits) | Full `unwind_to`, `try_catch`, `GeneratorSuspension`, `AsyncSuspension`, `Debug` hooks, stack overflow `RangeError` |
| **Total pure empty call + return** | **Target: `~320–380` insns** (within `+10–70` insns of NG's `310`) | **`893` insns** (`da537c75`) | **`~510–570` insns removable structurally** | Existing `vm_call.rs` / `frame_stack.rs` slow paths (zero semantic duplication) |

---

## 4. Part B — Three Structural Designs Compared

All three designs preserve the protected slot/shared-cell binding model (`docs/design/env-model-rewrite.md`), avoid dual execution engines (slow calls materialize into the single `FrameStorage` and use the existing cold handlers), and maintain full ES2025 / Test262 semantics.

### Design A — Inline In-Dispatch Call/Return Switch + Per-Arm `FrameMeta` (Prototyped: `72b3d2ae`)

- **Mechanism**: Push/pop `FastFrame` on `FrameStorage::fast_frames` **inline** inside `Vm::dispatch`'s `CallLocal` and `Return` arms (and OOL for `Call`/`CallResolved`); construct `FrameMeta` (`72 B`) per op arm from `*frame`.
- **Expected vs measured per-call insns**: `~340–420` pure call+return insns on inline paths; measured `captured_read` **`736.5i / 42.0 ns`** (`0.591i / 0.541w`, beating NG `739.5i / 44.5 ns`), `method_call` `944.6i / 53.7 ns` (`0.706i / 0.658w`), `capturing_closure_call` `1,226.8i / 72.9 ns` (`0.760i / 0.729w`).
- **`Vm::dispatch::<false>` cost (FATAL)**: **Measured `span = 23,424 B (+4,066 B, 1,920 B OVER the 21,504 B budget!)`, `insns = 5,296 (+796)`, `rbp = 676 (+178 spills!)`**. Per-arm 72 B `FrameMeta` construction + inline call/return arms caused `+25–36%` instruction blowup on non-call loops (`empty_loop 1.267i`, `local_read 1.337i`, `matter-js 1.309i`), dragging all three main lanes to **`1.10–1.16×`**.
- **Exceptions / generators / `arguments` / depths / `unsafe`**: Lazy `materialize_fast_frames` on `SegmentExit`; debug depths improved to `1277/1235/1244/503`; `unsafe` confined to `unchecked.rs` (Miri 11/11 PASS).
- **Verdict**: **REJECTED** by Prototype 1. Proved the in-dispatch frame-switch saves `-510` insns/call, but proved that inlining call/return setup into `'dispatch` OR constructing a 72 B `FrameMeta` per arm blows the dispatch codegen budget.

### Design B — Compact OOL `NonNull<FastFrame>` Trampoline + 8-Byte Zero-Copy `FrameMeta(&FastFrame)` + Static `clean_active` + Lazy Materialization (Prototyped: `d54a37d0`) — **RECOMMENDED**

- **Mechanism**:
  1. `FrameMeta<'r>` becomes a single 8-byte reference `FrameMeta(&'r FastFrame)` — **zero** stack construction in any hot op arm.
  2. All four fast frame-switchers (`try_fast_call_local`, `try_fast_call_global`, `try_fast_call_or_resolved`, `try_fast_return`) are `#[inline(never)]` methods on `FastCtx`, taking `frame: FrameRef` **by value** (never taking `&mut` of dispatch locals `regs`/`pc`/`active`/`frame`!) and returning `Option<FrameRef>` (`NonNull<FastFrame>` niche = single `%rax` register).
  3. On `Some(next_frame)`, `'dispatch` runs a single shared 6-instruction tail (`frame = next; regs = next.regs_ptr; active = next.active_ptr; pc = next.resume_pc; continue 'dispatch;`) shared across all four call/return arms! On `None`, `'dispatch` breaks with `SegmentExit::Miss(after_pc)`.
  4. `DirectLeafTemplate` embeds precomputed immutable `clean_active: ActiveFrameCache` (guarded by `ActiveAccess::Shared(&ActiveFrameCache)` vs `ActiveAccess::Unique(&mut ActiveFrameCache)` so `&mut` aliasing on static templates is structurally impossible and Miri Tree-Borrows clean).
  5. `CallLocal` (authoritative local) borrows the caller's register (`FAST_BORROWED_CALLEE`, zero `Rc<Function>` clone/drop); `Call`/`CallResolved` move (`ptr::replace`) the callee from the caller's scratch register into `prefix[0]` (zero `Rc` clone!).
  6. `FrameHeader`s for fast depths `1..=d` are **never** written on the fast path; `#[cold] materialize_fast_frames` constructs them into `storage.frames` only if a nested fast frame exits via `Miss` or `Interrupt`.
  7. **Fix for Prototype 2's register-spill & coverage gaps (in Stage 14 S14.1–S14.3)**:
     - Keep `regs_ptr` callee-saved across the OOL fast-switch calls and cache `code_base`/`verified` in dispatch-local slots updated only in the shared 6-instruction frame-switch tail (eliminating Prototype 2's `-56(%rbp)` `regs_ptr` spill and double-indirection on `GetPropNamed`/`SetPropNamed`/`empty_loop`).
     - Support `func.realm_upvalue_slots != 0` via a per-`FastFrame` `realm_binding_slots`/`realm_binding_generation` (or per-`FastFrame` compact `local_init_mask` + dynamic `fast_frames` growth up to `min(max_js_frames, 512)`), immediately admitting recursive top-level functions (`recursive_call_tree`, `controlflow-recursive`, `graphlib`, `diff`, `meriyah`) and global-script callers (`top_level_function_call`).
- **Measured per-call insns (Prototype 2, before closing the 3 gaps)**:
  - Pure empty call+return (`call_empty_fn - empty_loop`): **`358.4` insns** (`477.4 - 119.0`) vs `892.6` on `main` (**`-534.2` insns/call, `0.402×`**, within `+48i` of NG's `310.3`!).
  - `broad/plain_function_call`: **`592.4i / 34.5 ns`** (**`0.519i / 0.499w`** vs `main`, **`0.807i / 0.787w` FASTER THAN NG**!).
  - `broad/method_call`: **`822.5i / 43.3 ns`** (**`0.614i / 0.546w`** vs `main`, **`0.920w` FASTER THAN NG**!).
  - `broad/captured_read`: **`712.5i / 40.2 ns`** (**`0.571i / 0.547w`** vs `main`, **`0.963i / 0.907w` FASTER THAN NG**!).
  - `sentinel/capturing_closure_call`: **`1,090.7i / 62.5 ns`** (**`0.675i / 0.626w`** vs `main`, `1.101×` NG wall).
- **`Vm::dispatch::<false>` cost**: **Measured `span = 19,344 B (-14 B vs main!)`, `insns = 4,674 (+174)`, `rbp = 440 (-58 spills!)`, `pbc = 3 (-9)`**. Zero budget blowout; removing `try_fast_return_to_caller` from `run_current_activation` keeps `dispatch` strictly smaller than `main`.
- **Exceptions, generators/async, `arguments`, debug/release depths**:
  - Exceptions / `throw` / `try-catch`: `Throw` and any throwing op exit `'dispatch` via `SegmentExit::Miss`; `materialize_fast_frames` populates `storage.frames[top+1..=top+d]` with exact `pc`, `base`, `width`, `dst`, `argc`, `flags`, `prefix[0]` (cloning borrowed callees on cold materialization), and `vm_active`, after which existing `unwind_to` runs unchanged.
  - Generators / async / `arguments` / `eval` / `with`: ineligible for `FAST_CALL_IN_DISPATCH` (fall back immediately on `raw_kind` bitmask check) and never pushed as fast frames; a generator/async caller at depth 0 CAN still invoke plain fast JS callees in-dispatch and returns cleanly before any `Yield`/`Await` (and if a callee throws or yields via an inner call, `materialize_fast_frames` reconstructs the full frame chain).
  - Debug/release stack depths: **improved** over `main` (`forEach=1277, map=1235, reduce=1244, yield_star=503` vs `1195/1158/1167/490`, because `FrameMeta` shrank from 72 B to 8 B and `DispatchSegment` shrank!); release `4096/4096/4096/4096` cap (`js_frames` cell enforces `max_js_frames` identically on every fast push/pop).
- **`unsafe` budget**: Confined exclusively to `crates/qjs-runtime/src/bytecode/vm/unchecked.rs` behind branded `FrameRef<'s, 'c>` / `ActiveRef<'s, 'c>` / `ActiveAccess<'a>` / `FastCtx<'c>`. All invariants checked by `debug_assert!` and verified under Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`: **11/11 PASS** on Prototype 2).
- **Incremental migration path**: Cleanly splits into 4 suite-passing sub-steps (S14.0 → S14.1 → S14.2 → S14.3; see [Stage 14 proposal](../../proposals/T077-exec-core-stage14.md)).

### Design C — Loop-Invariant `'dispatch` + Rebuilt `'frame` Boundary (Zero-Copy Active + Drop-Free `pop_clean_simple` + Borrowed Callee + `SegmentTag::Return`)

- **Mechanism**: Keep `'dispatch` strictly single-frame (0 changes to `Vm::dispatch` register pressure or `FrameMeta` lifetime) and optimize the `'frame` loop outside `'dispatch`: add `SegmentTag::Return(u16)` so `Return` passes the return register without reloading `RegInst`, store `ActiveFrameCache` by pointer (`&tpl.clean_active`), use `FrameStorage::pop_clean_simple()`, and skip `Rc<Function>` clone on `CallLocal`.
- **Expected per-call insns**: **`~470–540` pure insns/call** (`-350 to -420` insns vs `893`), because it **cannot** remove the 2× `'dispatch` segment exit/re-entry pair (`~296` insns) or the `'frame` loop `enter_segment` setup/teardown.
- **`Vm::dispatch::<false>` cost**: Minimal (`~0 B`, zero risk to non-call loops), **except** Stage 12 S12.2 and Stage 13 S13.4 already proved that touching `Return` inside `run_current_activation`/`dispatch` easily triggers `regs_ptr → %r11` eviction unless done via a narrow niche-packed value return.
- **`unsafe` budget**: Zero new `unsafe` in `unchecked.rs` (only safe `FrameStorage::pop_clean_simple` using `mem::forget` after checking `cold.is_none() && program.is_none() && owner.is_none()`).
- **Verdict**: **REJECTED** as primary design (kept as the conceptual fallback only if Design B's register-spill repair fails). Prototype 2 already demonstrated Design B achieves **`358.4` pure insns/call** (`-534` insns/call, `-14 B` smaller `Vm::dispatch`, `-58` `(%rbp)` spills, and wins all 4 groups outright even before fixing its register spill and `ruv!=0` gate).

---

## 5. Measured Prototype Results (Prototype 1 vs Prototype 2 vs `da537c75`)

### 5.1 `Vm::dispatch::<false>` Codegen (`ASM_SUMMARY`)

| Build | `span` | `insns` | `subq` | `(%rbp)` refs | `pbc` | `scaled8_top` | Debug Depths (`forEach/map/reduce/yield*`) |
|---|---:|---:|---:|---:|---:|---|---|
| `main` (`da537c75`) | `19,358 B` | `4,500` | `344 B` | `498` | `12` | `%r14(43), %r15(26), %r13(25), %rcx(22)` | `1195 / 1158 / 1167 / 490` |
| **Proto 1 (Design A, `72b3d2ae`)** | `23,424 B` (`+4,066`) | `5,296` (`+796`) | n/a | `676` (`+178`) | `4` | `%r14(47), %rbx(29), %rdi(14), %r15(12)` | `1277 / 1235 / 1244 / 503` |
| **Proto 2 (Design B, `d54a37d0`)** | **`19,344 B` (`-14 B`)** | `4,674` (`+174`) | `392 B` | **`440` (`-58`)** | **`3`** | **`%r12(118)`** (spilled across OOL calls at `-56(%rbp)`) | **`1277 / 1235 / 1244 / 503`** |

### 5.2 Per-Call `N → 2N` Retired Instructions & Wall Time (`da537c75` vs Proto 1 vs Proto 2 vs QuickJS-NG)

| Case | `main` `da537c75` (`i / ns`) | Proto 1 `72b3d2ae` (`i / ns`, vs base) | **Proto 2 `d54a37d0` (`i / ns`, vs base)** | QuickJS-NG (`i / ns`) | **Proto 2 / NG (`i / w`)** |
|---|---:|---:|---:|---:|---:|
| `broad/plain_function_call` | `1,141.8 / 69.2` | `1,429.0 / 89.4` (`1.252i / 1.297w`) | **`592.4 / 34.5` (`0.519i / 0.499w`, `-549.4i`)** | `734.5 / 44.2` | **`0.807× / 0.787×`** |
| `broad/method_call` | `1,338.9 / 79.4` | `944.6 / 53.7` (`0.706i / 0.658w`) | **`822.5 / 43.3` (`0.614i / 0.546w`, `-516.5i`)** | `789.6 / 47.3` | **`1.042× / 0.920×`** |
| `sentinel/capturing_closure_call` | `1,615.1 / 99.9` | `1,226.8 / 72.9` (`0.760i / 0.729w`) | **`1,090.7 / 62.5` (`0.675i / 0.626w`, `-524.4i`)** | `952.7 / 56.9` | **`1.145× / 1.101×`** |
| `sentinel/recursive_call_tree` | `1,334.2 / 87.4` | `1,771.9 / 123.7` (`1.328i / 1.420w`) | `1,596.1 / 107.7` (`1.196i / 1.232w`, `+261.8i` — `ruv=1` miss!) | `629.3 / 42.5` | `2.536× / 2.546×` |
| `broad/captured_read` | `1,246.7 / 73.6` | `736.5 / 42.0` (`0.591i / 0.541w`) | **`712.5 / 40.2` (`0.571i / 0.547w`, `-534.3i`)** | `739.5 / 44.5` | **`0.963× / 0.907×`** |
| *Control: `broad/empty_loop`* | `116.1 / 6.0` | `147.1 / 7.4` (`1.267i / 1.245w`) | `119.0 / 5.7` (`1.025i / 0.949w`, `+2.9i`) | `138.1 / 7.4` | **`0.862× / 0.772×`** |
| *Control: `call_empty_fn`* | `1,008.7` | `1,241.9` (`1.231i`) | **`477.4` (`0.473i`, `-531.3i`)** | `448.3` | `1.065×` |
| *Pure empty call+return* | `892.6` | `1,094.8` | **`358.4` (`0.402×`, `-534.2i`)** | `310.3` | **`1.155×`** |

### 5.3 40-Case 9-Pair Screen vs `da537c75`

| Group | Proto 1 `72b3d2ae` (`insns / wall`) | **Proto 2 `d54a37d0` (`insns / wall`)** | Notable Proto 2 Winners / Remaining Misses |
|---|---:|---:|---|
| **Development (10)** | `1.1203 / 1.1341` | **`0.9913 / 0.9954`** | Wins: `lodash 0.894i/0.932w`, `js-yaml 0.909i/0.942w`, `moment 0.968i`, `immutable 0.971i`; Misses/spill drag: `graphlib 1.072i`, `matter-js 1.037i`, `big.js 1.027i/0.956w`, `diff 1.025i`, `meriyah 1.018i` |
| **External (14)** | `1.1032 / 1.1011` | **`0.9449 / 0.9476`** | Wins: `math-spectral-norm 0.715i/0.768w`, `crypto-sha1 0.779i/0.811w`, `bitops-3bit-bits-in-byte 0.784i/0.840w`, `hash-map 0.844i/0.847w`, `crypto-md5 0.876i/0.908w`, `imaging-darkroom 0.956i/0.922w`; Miss: `controlflow-recursive 1.196i/1.180w` (`ruv!=0` + 64-frame cap!) |
| **Broad+Sentinel (13)** | `1.1647 / 1.1998` | **`0.9011 / 0.8873`** | Wins: `plain_function_call 0.519i/0.497w`, `captured_read 0.571i/0.558w`, `method_call 0.614i/0.536w`, `many_locals_call 0.827i/0.886w`; Misses: `recursive_call_tree 1.196i`, `top_level_function_call 1.096i`, `property_write 1.077i`, `property_read 1.074i` |
| **Extra (3)** | `0.8277 / 0.8140` | **`0.7417 / 0.7062`** | Wins: `function_call_two_args 0.596i/0.568w`, `capturing_closure_call 0.675i/0.628w`; `bitops-nsieve-bits 1.014i/0.988w` |
| **40-Case Portfolio** | `1.1031 / 1.1151` | **`0.9247 / 0.9185`** | **All 4 groups win outright (`-7.53%` insns, `-8.15%` wall)** even before closing the 3 diagnosed prototype gaps below |

### 5.4 Verified Root Causes of Prototype 2's 3 Remaining Gaps (Targets for Stage 14 S14.1–S14.3)

1. **`func.realm_upvalue_slots != 0` rejected `FAST_CALL_IN_DISPATCH` (+ 64-frame cap)**: Direct probe on `callTree` confirmed `raw_kind = 0x53` (`CLEAN_SIMPLE | NO_THIS | READONLY_UPVALUES`) with `ruv = 1` — rejected solely by `proto2`'s `func.realm_upvalue_slots == 0` guard! Every recursive top-level function (`callTree`, `ack`, `fib`, `tak`) and every module/script helper referencing top-level bindings (`graphlib`, `diff`, `meriyah`) captures its own top-level binding as a realm upvalue (`ruv != 0`). Additionally, `ack(3, 8)` exceeds `proto2`'s fixed 64-frame `fast_frames` cap. **Fix (S14.3)**: carry `realm_binding_slots` / `realm_binding_generation` on `FastFrame` (or a small per-`FastFrame` `ActiveFrameCache` overlay) and grow `fast_frames` lazily up to `min(max_js_frames, 512)`.
2. **Non-call loop & property-op spill drag (`empty_loop 1.026i`, `property_read 1.074i`, `property_write 1.077i`, `matter-js 1.037i`, `big.js 1.027i`)**: Disassembly of `proto2`'s `Vm::dispatch::<false>` (`dispatch_cand.asm` line 2147–2150) confirmed `regs_ptr` was spilled to `-56(%rbp)` and `active_ptr` to `-64(%rbp)` across the OOL trampoline calls (while `%r13` held constant `0x1000000000000` and `%r10`/`%r11` held `frame`/`pc`), AND every property/global/const op double-indirected `frame -> verified -> table`. **Fix (S14.1)**: pin `regs_ptr` in a callee-saved register across `'dispatch` and cache `verified`/`bytecode` in dispatch-local slots updated only inside the shared 6-instruction frame-switch tail.
3. **Top-level global-script caller & `let`-local / multi-range callees (`top_level_function_call 1.096i`, `diff`, `meriyah`, `graphlib`)**: Direct probe on `top_level_function_call` confirmed `addOne(topLevelIndex)` compiles to `RegOp::CallGlobal` where `topLevelIndex` is a global-hoisted local (`fast_read_locals == 0`), missing `try_fast_call_global`; and functions with `let` TDZ locals (`!static_active_safe`), `DIRECT_MUTABLE_UPVALUES`, or `written_ranges.len() > 1` (e.g., closures with a received upvalue splitting `written_ranges`) missed `FAST_CALL_IN_DISPATCH`. **Fix (S14.3)**: embed a small mutable `ActiveFrameCache` / `local_init_mask` per `FastFrame` (or clear multi-range `[Range<u16>; 2]` + `DIRECT_MUTABLE_UPVALUES` + global-root `CallGlobal` argument read).
