# T077 Execution-Core Stage 14 Frozen Proposal: In-Dispatch JS-to-JS Call/Return Frame Switching (Design B)

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 14 attribution & design study](../diagnostics/T077-stage14-attribution/README.md) ([summary.json](../diagnostics/T077-stage14-attribution/summary.json)). **Analysis, design, and frozen proposal only; zero runtime code exists on this branch.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every figure, screen, gate, and projection below uses **retired instructions and wall time only**. **Held-out was never read, listed, run, profiled, or used for scope selection.**

---

## 1. Frozen Source Base, Chosen Design, and Exclusions

- **Frozen source base (`main` HEAD)**: `da537c752eeca0437e76e357aa4c13a5088f2076` (`da537c75`, post-Stage-13 merge + lead hardening `81b5d43d`).
- **Standing formal 30-block ratios vs QuickJS-NG** (`20261207T155938Z-t077-s13-formal-b30`): Development **`1.3468×`**, External **`0.9603×`** (faster than NG), Broad+Sentinel **`1.112×`**, 86-case Portfolio **`1.053×`**.
- **Stage 13 `big.js/arith` `1.023` settled (Part A.1)**: Proven 100% pure Comet Lake 32-byte JCC/DSB code layout (`20261207T175254Z-t077-s14-bigjs-bisect`: `e68e9da6` shrank preceding `run_current_activation` by `-144 B`, shifting `Vm::dispatch::<false>` from `mod 32 = 16` to `mod 32 = 0` with identical 4,500 instructions and `-1.42%` retired instructions vs `3dd30fe9`).
- **Chosen design — Design B: Compact OOL `NonNull<FastFrame>` Trampoline + 8-Byte Zero-Copy `FrameMeta(&FastFrame)` + Static `clean_active` + Lazy `FrameHeader` Materialization**:
  - **Why Design B beat Designs A and C**:
    - Design A (inline `CallLocal`/`Return` + per-arm 72 B `FrameMeta`, Prototype 1 `72b3d2ae`, `20261207T182721Z-t077-s14-proto1`) blew `Vm::dispatch::<false>` to `23,424 B (+4,066 B)` and `676` `(%rbp)` spills (`+178`), regressing Dev/Ext/Broad to `1.10–1.16×` despite `-388` to `-510` insns/call on hit paths.
    - Design C (single-frame `'dispatch` + `'frame`-boundary optimizations) keeps 2× segment exit/entry (`~296` insns/call), capping pure call+return at `~470–540` insns.
    - **Design B (Prototype 2 `d54a37d0`, `20261207T184728Z-t077-s14-proto2-r2`)** kept `Vm::dispatch::<false>` **`-14 B` smaller than `main`** (`19,344 B` vs `19,358 B`, `rbp 440` vs `498` [`-58`], `pbc 3` vs `12`), cut pure empty call+return from **`892.6 → 358.4` insns (`-534.2i`, `0.402×`)**, beat QuickJS-NG outright on `plain_function_call` (**`0.807i / 0.787w`** vs NG), `method_call` (**`0.920w`** vs NG), and `captured_read` (**`0.963i / 0.907w`** vs NG), improved debug callback depths (`1277/1235/1244/503` vs `1195/1158/1167/490`), passed Miri (`11/11`) and `compare-qjs` (`349/349`), and won **all 4 benchmark groups outright** (`Dev10 0.9913i/0.9954w`, `Ext14 0.9449i/0.9476w`, `Broad13 0.9011i/0.8873w`, `Extra3 0.7417i/0.7062w`, **40-case Portfolio `0.9247i/0.9185w`**) even **before** closing its 3 diagnosed gaps (`regs_ptr` spill to `-56(%rbp)`, `realm_upvalue_slots != 0` gate, and `top_level_function_call` / `let`-local / multi-range coverage).
- **Explicit exclusions**:
  - No inline-assembly or JIT codegen; no dual execution engine (every non-fast call, throw, yield, await, interrupt, or binding fallback materializes pending `FastFrame`s into `storage.frames` via `#[cold] materialize_fast_frames` and runs the single existing cold handler).
  - No benchmark-shape recognizer; eligibility is determined strictly by immutable bytecode/function properties (`DirectLeafTemplate`, `CLEAN_SIMPLE`, `FAST_CALL_IN_DISPATCH`).
  - No `Int32` dual hot-arm specialization (still blocked by `77%` mixed/`f64` dual-decode tax).

---

## 2. Ordered Sub-Steps, Scope, and Prototype-Backed Expected Gains

Execute strictly in order **S14.0 → S14.1 → S14.2 → S14.3**. Every sub-step compiles cleanly and passes the full test suite + `compare-qjs` independently.

### S14.0 — Compile-Time Fast-Call Metadata & Drop-Free `FrameStorage::pop_clean_simple` (Zero `Vm::dispatch` Change)

- **Files**: `crates/qjs-runtime/src/bytecode/{ir.rs,frame_bank.rs,frame_stack.rs,vm_call_fast.rs}`.
- **Changes**:
  1. Extend `DirectLeafTemplate` (`ir.rs`) with immutable compile-time fast-call metadata: precomputed `clean_active: ActiveFrameCache`, `static_active_safe: bool` (`(local_init_mask & base_authoritative_slots) == base_authoritative_slots && !has_clear_local`), `written_ranges_inline: [(u16, u16); 2]` + `written_range_count: u8` (covering both 1-range plain functions and 2-range closures with a received-upvalue hole!), and `param_count: u16`.
  2. Add `FAST_CALL_IN_DISPATCH` (`0x20`) bit in `vm_call_fast.rs::classify_direct_leaf_kind` (memoized once per `Function` alongside `FAST_CALL_CLEAN_SIMPLE | FAST_CALL_NO_THIS`).
  3. Add safe drop-free `FrameStorage::pop_clean_simple(&mut self) -> u32` (used by existing `try_fast_return_to_caller` immediately and kept for depth-0 returns after S14.2): verifies `cold.is_none() && program.is_none() && service.owner.get().is_none()` on `&FrameHeader`, pops without running `drop_in_place<Option<Box<ColdFrame>>>` (`mem::forget` on the verified-empty popped header), routing non-empty headers to `#[cold] pop_header_cold`.
- **Expected gain**: Dev `-0.3% to -0.6%`, External `-0.2% to -0.5%`, Broad+Sent `-1.0% to -2.0%`; `Vm::dispatch::<false>` `span` and register allocation unchanged (`0 B` hot-body risk).

### S14.1 — `FastFrame` Infrastructure, 8-Byte `FrameMeta(&FastFrame)`, `ActiveAccess`, and Spill-Free Dispatch State

- **Files**: `crates/qjs-runtime/src/bytecode/{frame_bank.rs,vm/unchecked.rs,vm/unchecked_tests.rs,vm/inline_data.rs,vm/inline_props.rs,vm.rs}`.
- **Changes**:
  1. Add `FastFrame` (`#[repr(C)]`), `FrameStorage::fast_frames: Vec<FastFrame>`, branded `FrameRef<'s, 'c>` (`NonNull<FastFrame>`), `ActiveRef<'s, 'c>`, `ActiveAccess<'a>` (`Unique(&mut ActiveFrameCache)` vs `Shared(&ActiveFrameCache)`), `FastCtx<'c>`, `enter_fast_segment`, and `#[cold] materialize_fast_frames` in `unchecked.rs`.
  2. Shrink `FrameMeta<'r>` from 72 B to 8 B (`FrameMeta(&'r FastFrame)`), eliminating per-entry 25-store `FrameMeta` construction and improving debug stack frames.
  3. **Close Prototype 2's non-call spill gap BEFORE adding call trampolines**: structure `Vm::dispatch` so `regs_ptr` remains strictly callee-saved across `'dispatch` (never spilled to `(%rbp)` in the loop body) and cache `code_base` / `verified` in dispatch-local slots updated only on frame switch, so non-call hot ops (`GetPropNamed`, `SetPropNamed`, `LoadConst`, `LoadGlobal`, `empty_loop`) do **not** double-indirect through `frame -> verified -> table` (`empty_loop <= 1.005i`, `property_read / property_write <= 1.010i`).
  4. Keep `fast_frames` at depth `0` only in S14.1 (no call switching enabled yet), verifying zero regression on all 40 screen cases and verifying the register-allocation codegen gate cleanly in isolation before S14.2.
- **Expected gain**: Neutral to slight win (`0.0% to -0.5%` across lanes from eliminating 25-store `FrameMeta` per segment entry), with **zero** non-call loop regression (`empty_loop ~1.000i`, `property_read/write ~1.000i`, `matter-js ~1.000i`).

### S14.2 — Core OOL In-Dispatch Call/Return Trampolines (`CallLocal`, `CallGlobal`, `Call`, `CallResolved`, `Return`)

- **Files**: `crates/qjs-runtime/src/bytecode/{vm/unchecked.rs,vm/unchecked_tests.rs,vm.rs}`.
- **Changes**:
  1. Wire the 4 `#[inline(never)]` `FastCtx` trampolines (`try_fast_return`, `try_fast_call_local`, `try_fast_call_global`, `try_fast_call_or_resolved`) into `Vm::dispatch::<false>` (`!SLOW`), sharing the single 6-instruction frame-switch continuation tail (`frame = next; regs = next.regs_ptr; active = next.active_ptr; pc = next.resume_pc; verified = next.verified; continue 'dispatch;`).
  2. `try_fast_call_local`: borrow authoritative caller local (`FAST_BORROWED_CALLEE`, zero `Rc<Function>` clone/drop); also handle `READONLY_UPVALUES` received-upvalue callees.
  3. `try_fast_call_or_resolved`: move (`ptr::replace`) callee (and optional receiver for `CallResolved`) from caller scratch registers into callee `prefix[0..2]` (zero `Rc` clone); clear extra args when `argc > param_count`.
  4. `try_fast_return`: extract return value (`ptr::replace`), clear written register ranges (`written_ranges_inline`) + receiver + non-borrowed callee, decrement `js_frames`, write `ret_val` directly into `caller.regs_ptr[dst]`, return `Some(caller)`.
  5. Pre-reserve `fast_frames` dynamically (initial 64, growing up to `min(max_js_frames, 512)` on cold miss so deep recursion never repeatedly flushes at depth 64); grow `storage.registers` with headroom (`+max(needed, 256)`) on cold reserve so in-dispatch calls do not bounce on `regs_end` during ramp-up.
- **Expected gain** (Prototype 2 `d54a37d0` measured + S14.1 spill fix):
  - **Development (10)**: **`-2.5% to -4.0%`** (Prototype 2 already achieved `-0.87%i / -0.46%w` *despite* `+2.5–3.7%` spill drag on `matter-js`/`big.js`/`papaparse`!).
  - **External (45)**: **`-5.0% to -7.0%`** (Prototype 2 already achieved `-5.51%i / -5.24%w` on Ext14!).
  - **Broad+Sentinel (31)**: **`-10% to -14%`** (`plain_function_call ~0.50×`, `method_call ~0.55×`, `captured_read ~0.55×`, `capturing_closure_call ~0.63×`, `function_call_two_args ~0.57×`).

### S14.3 — Coverage Widening: Realm Upvalues (`ruv != 0`), Per-`FastFrame` Dynamic `local_init_mask` (`let` / `DIRECT_MUTABLE_UPVALUES`), and Global-Script Callers

- **Files**: `crates/qjs-runtime/src/bytecode/{ir.rs,vm_call_fast.rs,vm/unchecked.rs,vm/unchecked_tests.rs,vm/inline_data.rs}`.
- **Changes** (directly closing Prototype 2's 2 remaining diagnosed coverage misses):
  1. **Admit `func.realm_upvalue_slots != 0` (`recursive_call_tree`, `controlflow-recursive`, `graphlib`, `diff`, `meriyah`)**: store `realm_binding_slots: u128` + `realm_binding_generation: u64` (or an inline per-`FastFrame` `ActiveFrameCache` overlay populated only when `ruv != 0` or `!static_active_safe`!) on `FastFrame`, and remove the `func.realm_upvalue_slots == 0` block from `FAST_CALL_IN_DISPATCH`. `callTree`, `ack`, `fib`, `tak`, and top-level helper closures all immediately switch in-dispatch.
  2. **Admit `!static_active_safe` (`let`/`const` TDZ locals without `ClearLocal`) and `DIRECT_MUTABLE_UPVALUES`**: when a `FastFrame` owns its inline `ActiveFrameCache` (`FAST_OWNED_ACTIVE`), `ctx.active_access(frame, active_ref)` returns `ActiveAccess::Unique(&mut frame.inline_active)` (still Miri Tree-Borrows clean because `frame` is disjoint from `&tpl.clean_active`!). Admits `let`-heavy functions in `meriyah`, `diff`, `graphlib`, and `moment`, plus mutable-upvalue closures (`FAST_CALL_DIRECT_MUTABLE_UPVALUES`).
  3. **Admit global-script callers (`top_level_function_call`)** in `try_fast_call_global`: allow `CallGlobal` from a `HAS_GLOBAL_ROOT` frame when `arg0`/`arg1` are readable via `fast_global_guards` / cached global-slot read (or fall cleanly to `RegOp::Call` if uncached).
- **Expected gain (incremental over S14.2)**:
  - **Development (10)**: **`-1.5% to -3.0%`** (closes `graphlib +7.2%`, `diff +2.5%`, `meriyah +1.8%` misses and accelerates `let`/closure-heavy Dev code).
  - **External (45)**: **`-1.5% to -2.5%`** (flips `controlflow-recursive` from `1.196i` to `~0.50–0.60i`, plus `cdjs`/`hash-map`/`raytrace` closure wins!).
  - **Broad+Sentinel (31)**: **`-3.0% to -5.0%`** (flips `recursive_call_tree` from `1.196i` to **`~0.52–0.62i`** [beating or matching NG!] and `top_level_function_call` from `1.096i` to **`~0.65–0.75i`**).

### Summary of Expected Stage 14 Value

| Sub-Step | `Vm::dispatch` Risk | Dev (10) | External (45) | Broad+Sent (31) | Evidence Basis |
|---|---|---:|---:|---:|---|
| **S14.0** `DirectLeafTemplate` meta + `pop_clean_simple` | **None (`0 B`)** | `-0.3% to -0.6%` | `-0.2% to -0.5%` | `-1.0% to -2.0%` | Drop-free `57.6M` returns (Stage 13 §4) |
| **S14.1** `FastFrame` + 8 B `FrameMeta` (spill-free) | Planned (dedicated gate) | `0.0% to -0.5%` | `0.0% to -0.3%` | `0.0% to -0.5%` | Eliminates 25-store `FrameMeta`; fixes Proto 2 spill |
| **S14.2** Core OOL in-dispatch call/return trampolines | Planned (dedicated gate) | `-2.5% to -4.0%` | `-5.0% to -7.0%` | `-10.0% to -14.0%` | **Measured Proto 2** (`d54a37d0`: `-534i`/call, Ext14 `-5.5%`, Broad13 `-9.9%`) |
| **S14.3** `ruv!=0`, `let`-locals, `DIRECT_MUTABLE`, global caller | Low (OOL trampolines only) | `-1.5% to -3.0%` | `-1.5% to -2.5%` | `-3.0% to -5.0%` | Direct probe (`callTree ruv=1`, `top_level_function_call`, `ack` cap) |
| **Cumulative Stage 14 Target** | **Zero eviction** | **`-4.5% to -8.0%`** | **`-6.5% to -10.0%`** | **`-14.0% to -20.0%`** | Portfolio **`-8.0% to -12.0%`** (Dev **`~1.24–1.29×` NG**, Ext **`~0.87–0.90×` NG**) |

---

## 3. Correctness and `unsafe` Review Plan

No correctness waiver or silent fallback. Every new `unsafe` block stays strictly inside `crates/qjs-runtime/src/bytecode/vm/unchecked.rs` behind safe branded APIs (`FrameRef`, `ActiveRef`, `ActiveAccess`, `FastCtx`, `enter_fast_segment`, `materialize_fast_frames`).

### 3.1 `unsafe` Safety Invariants & Mandatory Independent Review Plan

Every `unsafe` block carries a `// SAFETY:` proof and matching `debug_assert!` covering 6 structural invariants:
1. **Disjoint aliasing & Tree Borrows (`ActiveAccess`)**: `ActiveAccess::Unique` is only ever handed out for depth-0 `vm_active` (exclusively borrowed by `enter_fast_segment`) or a fast frame's own `inline_active` (`FAST_OWNED_ACTIVE`); immutable `&tpl.clean_active` is strictly `ActiveAccess::Shared`, making `&mut` aliasing on `DirectLeafTemplate` unrepresentable.
2. **Non-overlapping register windows & provenance**: every `FastFrame::regs_ptr` is derived from `storage.registers.as_mut_ptr()` (never integer-to-pointer round-tripped), strictly monotonically increasing by `cur.width + PREFIX`, and bounded by `callee_regs_ptr + callee_width <= regs_end` before any write; `storage.registers` is never reallocated inside `enter_fast_segment`.
3. **Borrowed callee liveness (`FAST_BORROWED_CALLEE`)**: `callee_val_ptr` points to an authoritative, initialized local register in the caller's window (`< callee_regs_ptr`), which the callee cannot alias or overwrite; on cold `materialize_fast_frames`, borrowed callees are cloned into `prefix[0]` before any unwind/GC/caller-mutation can occur.
4. **Live `Bytecode` / `Realm` / `AtomDomain` pointers**: every fast callee's `Function` is kept alive either in `callee_regs_ptr - PREFIX` (`prefix[0]`) or in caller's `callee_val_ptr` for the entire lifetime of that `FastFrame`, keeping `func.bytecode` (`Rc<Bytecode>`), `func.creation_realm()` (`Rc<Realm>`), and `tpl.clean_active` valid for `'c`.
5. **Exact `js_frames` & `max_js_frames` parity**: every fast push increments `js_frames` only after `js_frames < max_js_frames`, and every fast return decrements `js_frames`; on cold exit, `materialize_fast_frames` leaves `js_frames` equal to the exact materialized frame count so `RangeError: Maximum call stack size exceeded` triggers at the exact same depth as `main`.
6. **Clean register teardown**: `try_fast_return` clears every written register in `written_ranges_inline`, `prefix[1]` (if `RECEIVER`), and `prefix[0]` (if `!FAST_BORROWED_CALLEE`) back to `Value::undefined()`, preserving `FrameStorage`'s "unoccupied tail is `Undefined`" invariant (also verified under `QJS_POISON_RELEASED_SCOPES=1` with `allow_fast_calls = false` and dedicated fast-path tail-cleanliness `debug_assert!`s).

**Independent `unsafe` review**: Before merging to `main`, `crates/qjs-runtime/src/bytecode/vm/unchecked.rs` (diff against `da537c75`) receives a dedicated independent review (different model) auditing all 6 invariants above alongside Miri output, identical to S11V and Stage 13.

### 3.2 Mandatory Verification Matrix

1. **Per sub-step (S14.0–S14.3)**: `./scripts/check-touched.sh --staged --explain` + dedicated unit tests in `unchecked_tests.rs` and `vm_call_fast.rs` exercising:
   - `FastFrame` push/pop across `CallLocal` (local borrowed + received upvalue), `CallGlobal` (0/1/2 args, global-root caller), `Call` (0/1/2/3/9 args, extra-arg discard, fewer-arg `undefined` fill), `CallResolved` (object receiver, primitive receiver fallback, `FAST_CALL_NO_THIS` receiver discard);
   - Nested fast calls throwing an exception (`try/catch/finally`), hitting an interrupt, triggering `RangeError` stack overflow at `max_js_frames`, calling a generator/async/native/bound/class/eval/with/arguments callee from inside a fast chain, and mutating a caller local after a fast callee materializes (`materialize_fast_frames` borrowed-callee clone proof!);
   - Recursive functions with `ruv != 0`, `let` TDZ locals (`!static_active_safe`), `DIRECT_MUTABLE_UPVALUES`, and 2-range `written_ranges`;
   - **Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`)** on `bytecode::vm::unchecked` (including new multi-frame `FastCtx` push/return/materialize/borrow tests!) before every screen touching `unchecked.rs`.
2. **Pre-preview full verification**: Miri on `bytecode::vm::unchecked`, ASan release `./scripts/compare-qjs.sh` (`349/349`), dual debug binding/poisoning stress (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` and `+ QJS_FORCE_EVAL_EXPOSURE=1`), debug & release recursion depth probe (`forEach/map/reduce/yield_star >= 1195/1158/1167/490`, release `4096` cap), release `./scripts/compare-qjs.sh` (`349/349`), full `./scripts/check.sh` (all feature sets incl. `portable-value` & `agents`).
3. **Before formal acceptance**: complete configured Test262 `--exact --all` comparison (`42,611/42,611` + `289/289` `Atomics` with `QJS_AGENTS=1`) with zero gaps, zero lost passes, and no new exclusions.

---

## 4. x86_64 Codegen Proxy Gates (Stop for Repair or Lead Decision)

Measured via `objdump` on the iMac canonical x86_64 release binary after each sub-step (`ASM_SUMMARY` reported for every sub-step):
- **S14.0**: `Vm::dispatch::<false>` hot body **byte-identical** to `da537c75` (`span = 19,358 B`, `insns = 4,500`, `subq = 344 B`, `rbp = 498`, `pbc = 12`).
- **S14.1 (spill-free infrastructure gate)**:
  - `Vm::dispatch::<false>` `span <= 19,500 B`, `subq <= 360 B`, `(%rbp)` refs `<= 498`, hot `panic_bounds_check == 0` (total `<= 12`);
  - `regs_ptr` and `pc` strictly in callee-saved registers (ZERO `%r11` eviction and ZERO `(%rbp)` spill of `regs_ptr` inside the `'dispatch` loop body);
  - `broad/empty_loop <= 1.005i`, `broad/property_read <= 1.010i`, `broad/property_write <= 1.010i`.
- **S14.2 & S14.3 (trampoline & coverage gates)**:
  - `Vm::dispatch::<false>` `span <= 19,800 B` (well under `21,504 B`; Prototype 2 measured `19,344 B`), `subq <= 400 B`, `(%rbp)` refs `<= 498` (Prototype 2 measured `440`), `pbc <= 6` (`0` hot);
  - `regs_ptr` remains callee-saved inside `'dispatch` (never evicted to `%r11` or spilled on non-call ops);
  - `broad/empty_loop <= 1.010i`, `broad/plain_function_call <= 0.56i`, `broad/method_call <= 0.65i`, `sentinel/capturing_closure_call <= 0.70i`; and after S14.3: `sentinel/recursive_call_tree <= 0.65i` and `external/sunspider-1.0/controlflow-recursive <= 0.65i`.
- **Debug stack-frame gate**: debug `forEach/map/reduce/yield_star >= 1195/1158/1167/490` (Prototype 2 measured `1277/1235/1244/503`).

---

## 5. Stage Contract, Attempt Budget, and Kill Criteria

- **Stage acceptance contract** (against `main` `da537c75`):
  - **3-block preview** (before formal): Development, External, Broad+Sentinel, and 86-case Portfolio **all `< 1.000`** with `3/3` valid blocks and zero measurement issues (plus final `N → 2N` per-call table for all 4 call cases).
  - **Formal 30-block + held-out** (run by the lead): Development, External, Broad+Sentinel, 86-case Portfolio, and held-out geomean **all `< 1.000`** under the formal precision/health protocol; report cumulative QuickJS-NG ratios and RSS.
- **Attempt budget**: **one implementation pass plus at most one repair round per sub-step** (S14.0–S14.3), gated on a 9-pair 40-case iMac screen vs the prior kept sub-step (judge by lane geomeans, instructions first, wall second: keep if target lane improves instructions and no lane wall exceeds `1.003`; exception for S14.1 enabling infrastructure which passes if all 4 lane instruction geomeans are `<= 1.003` and wall geomeans `<= 1.005` while passing its codegen gate, paid immediately by S14.2).
- **Kill criteria**:
  - If **S14.1** fails its spill-free codegen gate (`regs_ptr` still spilled inside non-call ops or `empty_loop > 1.010i`) after its repair round, **evaluate S14.1+S14.2 together once** (since Prototype 2 ALREADY won all 4 groups at `0.925i/0.919w` even with the spill!); if the combined S14.1+S14.2 screen still loses any lane geomean (`> 1.000i` or `> 1.003w`), stop and escalate to the lead (or fall back to S14.0 + Design C).
  - If **S14.3** fails its codegen gate or regresses any lane wall geomean above `1.003` after its single repair round, `git revert` S14.3 and proceed to 3-block preview with S14.0–S14.2.
  - If the 3-block preview of the combined retained sub-steps misses `< 1.000` on any of the four aggregates (Development, External, Broad+Sentinel, 86-case Portfolio), execute at most one stage-level diagnosis/repair round; if still failing, revert runtime to `da537c75` (retaining only verified S14.0 if independently winning) — never ship dual execution paths or relaxed gates.

---

## 6. Lead Amendments (Approved 2026-12-07)

Recorded prior to the first runtime commit per `brief-stage14-go.md`:

1. **Invariant 7 — Structural pointer lifetime across `Vec` growth/reallocation**: `FrameRef` points into `storage.fast_frames` and `FastFrame::regs_ptr` points into `storage.registers`. Any growth or reallocation of either `Vec` (growing `fast_frames` past the initial 64 entries or growing `storage.registers` headroom on cold miss) MUST happen only when no `FrameRef`/`regs_ptr` derived from the old buffer is live: materialize and leave the fast segment first, then grow, then re-enter (never reallocate inside `enter_fast_segment`). Enforce with `debug_assert!`s (checking `frame_base == storage.fast_frames.as_mut_ptr()`, `regs_end == storage.registers.as_mut_ptr().add(storage.registers.len())`, and buffer stability across the segment) and add Miri unit tests that grow **both** buffers mid-chain (deep recursion past the initial 64 frames, and a callee needing more registers than the initial headroom).
2. **Return-value store (`f = f()` aliasing & drop exactness)**: Writing `ret_val` into `caller.regs_ptr[dst]` must drop the previous value in `caller.regs_ptr[dst]` **exactly once** (via `store_slot` / drop-assignment, never `ptr::write` over a live value), including when `dst` holds the borrowed callee itself (`x = x(...)` where `x` is the `FAST_BORROWED_CALLEE` local — note `try_fast_return` no longer needs the callee after extracting `ret_val` and clearing callee slots, and storing into `caller.regs_ptr[dst]` safely drops the old `Value::Function` once). Add a dedicated unit test covering `x = x(...)` and drop-count verification.
3. **Observable state parity from inside a fast chain**: `Error.prototype.stack` / position information, sloppy `fn.caller` / `arguments.callee` behavior, `RangeError` recursion depth, and `finally` ordering when a nested fast callee throws must match `main` identically. Add these as `compare-qjs` fixtures (or unit tests where NG differs) before S14.2 lands.
4. **Differential fuzzing**: Before the 3-block preview, run the repository's differential fuzzer (the harness behind the `fuzzs8` seeds) on the final head for at least the same seed budget as its last recorded campaign, exercising calls, recursion, closures, and throws; report seeds run and any divergence against `main`.
5. **`unsafe` module size**: Keep `crates/qjs-runtime/src/bytecode/vm/unchecked.rs` well under `scripts/check-file-size.sh` limits by splitting the fast-frame code into a child module (`crates/qjs-runtime/src/bytecode/vm/unchecked/fast_frame.rs` with `unchecked/mod.rs`) that retains the `#[allow(unsafe_code)]` scope and the safe branded API; never spread `unsafe` into callers.
6. **S14.1 tolerance & S14.1+S14.2 stop rule**: S14.1's `<= 1.003i / <= 1.005w` per-lane tolerance is a sub-step gate only; the Stage contract (all 4 lanes `< 1.000` vs `main` `da537c75`) is unchanged. If **S14.1 + S14.2 together** do not beat `da537c75` on every lane at the 9-pair 40-case screen, stop and report instead of continuing to S14.3.
7. **Development per-case reporting & `perf-counters` diagnostics**: In every S14.x screen, report all 10 Development cases individually and, for any case losing by `> 1%`, identify the mechanism (spill, fallback rate, materialization count). Report per-Development-case fast-call hit, fallback, and materialization counts (via a `perf-counters` / `diagnostics` build) at the end of S14.2 and S14.3.
8. **Extended codegen gates**: All §4 gates stand, plus: (a) `Vm::dispatch::<true>` must not grow by more than `+1 KiB` vs `da537c75`, and (b) **zero** new `panic_bounds_check` calls in the four trampolines' (`try_fast_return`, `try_fast_call_local`, `try_fast_call_global`, `try_fast_call_or_resolved`) hot paths.

### Lead decision 1 (after S14.2 stop at `a2ca7a01`, 2026-12-07)

Recorded per `brief-stage14-decision1.md`:

1. **S14.2b — loop-invariant dispatch state (Option A)**: Make `regs_ptr`, the active pointer, and `pc` loop-invariant inside the hot inner dispatch loop (e.g., an `#[inline(never)]` per-frame inner dispatch taking them as parameters and returning a small `Copy` switch request to an outer loop that switches frames without rebuilding `FrameMeta` or exiting the segment). Gate: `(%rbp)` refs `<= 498`, `regs_ptr` and `pc` in callee-saved registers with no spill in non-call arms, `empty_loop`/`local_read`/`property_read <= 1.010i`, `matter-js`/`big.js <= 1.005i`, and call cases retaining `>= 80%` of S14.2's instruction gain. Budget: 1 implementation pass + 1 repair round.
2. **Materialization triggers**: Before S14.3, measure what triggers each materialization across all 10 Development cases (native/builtin call from a fast frame, throw, generator, getter/setter, interrupt, other) and report the table. If native/builtin calls from fast frames drive materializations, make that path non-materializing (or cheap) in S14.3 under the same invariants; otherwise explain the trigger and avoidability.
3. **S14.3**: Coverage widening (realm upvalues, `let`/TDZ via per-frame active state, `DIRECT_MUTABLE_UPVALUES`, global-script callers) plus item 2's fix. Budget: 1 implementation pass + 1 repair round.
4. **Stop rules**: If S14.2b misses its gate after its repair, continue to S14.3 and judge on the combined screen. After S14.3, if any lane's wall or instruction geomean vs `da537c75` is `>= 1.000`, stop and report with the per-case Development table and mechanisms instead of running the preview; otherwise run the full pre-preview suite (§3.2 + Amendments 3 & 4) and 3-block preview vs `da537c75`, and record receipts in §7.

### Lead decision 2 (after post-S14.3 stop at `43881e6b` / runtime `7ebce2e6`, 2026-12-07)

Recorded per `brief-stage14-decision2.md`:

- **S14.4 — one final cleanup round** (1 implementation pass + 1 repair round, nothing else):
  1. **Mechanism 1**: Restore direct `FAST_CAPTURED_CELLS` received-upvalue `CallLocal` through a shared `#[inline(never)] push_owned_borrowed_args_frame` (one `Function` clone, no `[Value; 2]` staging); target `plain_function_call`, `math-spectral-norm`, `many_locals_call` back to S14.2b-r1 instruction ratios (±1%).
  2. **Mechanism 2 (`moment/dates`)**: Bisect `d45c657c -> 7ebce2e6` on `moment/dates` (instructions and materialization count), name and fix/revert the edit that added `+60.7k` materializations, shrink `try_fast_call_global` back via the shared helper, and diagnose `NewFunction` (`744k`) — fixing it only if a clean general fix fits under existing invariants, else reporting what it would take.
  3. **Mechanism 3**: Hoisted top-level functions through `realm_binding_slots` / `local_upvalue_cell` preserving exact reassignment, deletion, cross-script shadowing, and sloppy/strict semantics, backed by a `compare-qjs` fixture reassigning a hoisted global function between calls from a fast frame and a loop.
  4. **Explain `big.js 1.0219i` and `matter-js 1.0220i`**: Identify the exact mechanism (unchanged since S14.2b); fix only if small and general, else report.
  5. **Wall vs instructions (`moment`, `immutable`)**: Diagnose whether `> 3%` wall-over-instructions gaps are layout (32-byte alignment / JCC erratum or padding probe) or microarchitectural (cache misses / branch mispredictions).
- **Gates & stop rule**: `run_frame_dispatch::<false>` `(%rbp) <= 316` and `pbc = 0`, trampolines `0 pbc`, combined slow delta `<= +1 KiB`; 40-case 9-pair screen vs `da537c75` must put every lane `< 1.000` in **both** instructions and wall. If any lane is `>= 1.000` after S14.4's repair, stop and report (no further round). If all pass, run the full pre-preview suite (§3.2 + Amendments 3 & 4 + differential fuzzing + complete Test262 `--all --exact` + `Atomics` agents) and 3-block preview vs `da537c75`, record receipts in §7, and report.


