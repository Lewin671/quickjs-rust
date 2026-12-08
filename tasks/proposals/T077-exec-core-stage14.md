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

### Lead decision 3 (after formal pass / held-out wall failure at `098a7f58`, 2026-12-08)

Recorded per `brief-stage14-decision3.md`:

- **Context**: Formal 30-block (`20261208T010237Z-t077-s14-formal`) passed (`dev 0.9815`, `ext 0.9855`, `broad+sentinel 0.8371`, `portfolio 0.9288`; independent `unsafe` review found no soundness or semantic defect; Miri `15/15`), but held-out acceptance failed on wall (`instructions < 1.000`, `wall > 1.000` across every layout variant — real IPC regression, also visible in Dev `0.9533i/0.9808w` [`+2.75%`] and Ext `0.9087i/0.9305w` [`+2.18%`]).
- **S14.5 — one IPC sub-step** (1 implementation pass + 1 repair round):
  1. **Hardware counter attribution** (`da537c75` vs `098a7f58`) on iMac for at least `immutable`, `graphlib`, `matter-js`, `meriyah`, and two external cases with large wall-minus-instruction gaps (instructions, wall, L1D/L1I misses, branch & indirect-branch mispredictions, DSB/MITE uops, resource stalls as available); name mechanisms with numbers (testing `regs_ptr`/`active_ref` prologue spills, dispatch indirect-branch predictor history, trampoline call/return overhead, and `materialize_fast_frames`).
  2. **General fix**: restructure `run_frame_dispatch` (and any other counter-identified IPC bottleneck) so `regs_ptr` and `pc` remain in callee-saved registers through all arms with no stack reload in non-call arms. Optional if cheap: Miri-runnable end-to-end `run_frame_dispatch` test.
- **Gates & stop rule**:
  - Codegen: `regs_ptr` and `pc` in callee-saved registers in `run_frame_dispatch::<false>` with zero stack reload in non-call arms; `(%rbp)` refs `<= 316`; `pbc = 0`; trampolines `0 pbc`.
  - Screen vs `da537c75` (40 cases, 9 pairs): every lane `< 1.000` in instructions and wall, AND Dev wall-minus-instruction gap `<= +1.4%`, Ext wall-minus-instruction gap `<= +1.1%`. Fresh `perf-counters` on final head.
  - If gates pass: rerun `./scripts/check.sh`, release + ASan `compare-qjs`, Miri on `bytecode::vm::unchecked`, `fuzzcall`/`fuzzs8`, then 3-block preview vs `da537c75`, record receipts in §7, and report. If gates fail after repair, stop and report counter attribution.

### Lead decision 4

Recorded per `brief-stage14-decision4.md`:

- **Gap gate withdrawn**: Mechanism 3 (removing predictable frame-management code raises the share of dispatch-bound work on call-heavy cases) is accepted; wall time and non-call code neutrality govern instead.
- **S14.5-r2 — final runtime round of Stage 14** (1 implementation pass, no further repair):
  1. Remove the tail-merged `addq $12, %pc; jmp head` double-branch exits (Mechanism 1): restore a loop-header `pc` advance (or equivalent structure) so each bytecode costs at most the two taken branches of `da537c75`, while keeping `regs_ptr` and `pc` in callee-saved registers.
  2. Try to keep `active_ref` in a register for `fast_local_flags` checks (Mechanism 2); if register pressure forces a choice between `active_ref` and `regs_ptr`/`pc`, keep `regs_ptr`/`pc` and record why.
  3. Keep `pin_dispatch_regs` only if codegen needs it, gated to `x86_64` release with a `SAFETY` comment (zero instructions, `nomem, nostack, preserves_flags`), and explicitly noted as a register-allocation hint that a compiler upgrade can invalidate, guarded by `ASM_SUMMARY`.
- **Gates & stop rule**:
  - Codegen: `regs_ptr` and `pc` callee-saved with no stack reload in non-call arms; `(%rbp)` refs `<= 316`; `pbc = 0`; trampolines `0 pbc`; no shared double-branch exit stubs in hot arms (report count before and after).
  - Screen vs `da537c75` (40 cases, 9 pairs): every lane `< 1.000` in instructions and wall; Dev10 wall `<= 0.9750` and Ext14 wall `<= 0.9000`; non-call cases (`local_read`, `property_read`, `heterogeneous_property_read`, `empty_loop`, `global_read`, `property_write`, `branch_arithmetic`) **`<= 1.010`** in both instructions and wall.
  - If all gates pass: run full pre-preview suite (`./scripts/check.sh`, release + ASan `compare-qjs`, Miri on `bytecode::vm::unchecked`, `fuzzcall` + `fuzzs8`, complete Test262 `--all --exact`), then 3-block preview vs `da537c75`, record §7 receipts, and stop and report. If any gate fails, stop and report without further runtime rounds.

### Lead decision 5

Recorded per `brief-stage14-decision5.md`:

- **Disposition**: S14.5-r2 stop verified against raw JSON of `20261208T050349Z-t077-s145-r2-screen`. No more runtime rounds in Stage 14. Across the three non-held-out screen heads vs `da537c75` (`b559c807` Dev `0.9808` / Ext14 `0.9305` / Broad13 `0.8330`, `b33dda59` `0.9719` / `0.8936` / `0.8242`, `b957a0b4` `0.9723` / `0.9143` / `0.8116`), **`b957a0b4` (S14.5-r2)** beats S14.4 on every lane and has the fewest non-call losses of the two S14.5 heads, so **`b957a0b4` is selected as the Stage 14 acceptance candidate** (selected from non-held-out screens alone; the Stage contract of four lanes and held-out `< 1.000` governs).
- **Required verification & preview (no runtime changes)**: on `b957a0b4` (docs commits on top allowed), run the full pre-preview suite (`./scripts/check.sh`, release + ASan `compare-qjs`, Miri on `bytecode::vm::unchecked`, dual debug binding/poisoning stress, debug depth probe `forEach/map/reduce/yield_star >= 1195/1158/1167/490`, `fuzzcall` + `fuzzs8` + `binding_fuzz` at the S14.4 seed budgets, and complete Test262 `--all --exact` with the `Atomics` agents run), then run a 3-block preview vs `da537c75`, record receipts in §7, and stop and report the preview lanes and final head SHA. If any correctness check fails, fix only that failure without touching performance-relevant code.

---

## 7. Stage 14 Receipts (S14.0–S14.5-r2, `c2b6056f`–`b957a0b4` atop `main` `da537c75`)

### 7.1 Sub-Step Progression, Codegen, and Decisions

All screens compare against `main` `da537c75` (`Vm::dispatch::<false>` `span=19,358 B`, `insns=4,500`, `subq=344 B`, `rbp=498`, `pbc=12`; slow `Vm::dispatch::<true>` `19,214 B`) on the canonical x86_64 iMac host (40 cases, 9 pairs). Commits `26dd6445` (`#[cfg(feature = "perf-counters")]`-only diagnostic counts) and `b559c807` (`#[cfg(test)]`-only poisoning/eval-forcing guard in `fast_frame_tests.rs`) leave the non-`perf-counters` release binary byte-identical to `e542df48`.

| Sub-step | Commit(s) | iMac Job | Hot Dispatch Codegen (`span / insns / subq / rbp / pbc`) | Slow Combined vs `da537c75` | Dev10 (`i / w`) | Ext14 (`i / w`) | Broad13 (`i / w`) | Extra3 (`i / w`) | Decision |
|---|---|---|---|---|---:|---:|---:|---:|---|
| **S14.0** + r1 | `c2b6056f`, `8714a29c` | `20261207T193105Z-t077-s140-r1-asm` | `Vm::dispatch::<false>` byte-identical (`19,358 B / 4,500 / 344 / 498 / 12`) | `0 B` | — | — | — | — | **Kept** (ASM gate) |
| **S14.1** + r1 | `c3ead807`, `b1a33f99` | `20261207T200417Z-t077-s141-r1-screen` | `19,358 B` (no spill regressions); split `unchecked/{mod,fast_frame}.rs` | `0 B` | — | — | — | — | **Kept** (infra) |
| **S14.2** + r1 + r2 | `6161ff61`..`a2ca7a01` | `20261207T212239Z-t077-s142-r2-screen` | `18,896 B / 4,591 / 360 / 513 / 3`; 4 trampolines `0 pbc` | `-1,918 B` | `0.9983 / 1.0117` | `0.9420 / 0.9483` | `0.9129 / 0.8860` | `0.7514 / 0.7026` | **Stop → Lead Dec 1** (Dev10 wall `>= 1.000`, non-call spill) |
| **S14.2b** + r1 | `7a76381d`, `23dd228a` | `20261207T221056Z-t077-s142b-r1-screen` | `run_frame_dispatch::<false>` `15,392 B / 3,703 / 136 / 308 / 0`; `Vm::dispatch::<false>` `3,550 B` | `-1,502 B` | `1.0018 / 1.0164` | `0.9553 / 0.9659` | `0.9137 / 0.8890` | `0.7786 / 0.7517` | **Kept → S14.3** (`empty_loop 0.9999i`, `rbp 308 <= 498`) |
| **S14.3** | `d45c657c` | `20261207T224343Z-t077-s143-screen` | `run_frame_dispatch::<false>` `15,392 B / 3,703 / 136 / 308 / 0`; `Vm::dispatch::<false>` `4,368 B` | `-612 B` | `0.9925 / 1.0082` | `0.9209 / 0.9395` | `0.9100 / 0.8929` | `0.7884 / 0.7659` | Repair 1 |
| **S14.3 r1** | `7ebce2e6` | `20261207T231141Z-t077-s143-r1-screen` | `run_frame_dispatch::<false>` `15,568 B / 3,714 / 136 / 316 / 0`; `try_fast_call_global` `735` insns | `-612 B` | `0.9704 / 1.0082` | `0.9236 / 0.9524` | `0.9172 / 0.9167` | `0.7943 / 0.7765` | **Stop → Lead Dec 2** (`moment` `+60.7k` mat_ev held Dev10 wall `>= 1.000`) |
| **S14.4** (formal PASS, held-out wall FAIL) | `e542df48` (+ `26dd6445`, `b559c807`) | `20261207T235628Z-t077-s144-screen` | `run_frame_dispatch::<false>` `15,536 B / 3,737 / 136 / 316 / 0` (`<= 316`, `0 pbc`); 4 trampolines `0 pbc` (`ret 190`, `loc 404`, `glob 542`, `call 434`) | **`-654 B`** (`<= +1 KiB`) | **`0.9533 / 0.9808`** (`+2.75%`) | **`0.9087 / 0.9305`** (`+2.18%`) | **`0.8584 / 0.8330`** | **`0.7943 / 0.7597`** | **Formal PASS → Lead Dec 3 (S14.5)** |
| **S14.5** Pass 1 | `40b50f4a` | `20261208T031707Z-t077-s145-screen` | `run_frame_dispatch::<false>` `15,568 B / 3,722 / 152 / 127 / 0`; `regs_ptr=%r11` (caller-saved), `pc=%r14`, `0x1003b933a: js` JCC 32B hit, `movq 8(%r12), %rbx` per op | `+364 B` | `0.9357 / 0.9797` (`+4.40%`) | `0.8755 / 0.9133` (`+3.78%`) | `0.8210 / 0.8488` | `0.7415 / 0.7551` | Repair 1 (codegen + gap fail) |
| **S14.5** Repair 1 | `b33dda59` | `20261208T041519Z-t077-s145-r1-screen` | `run_frame_dispatch::<false>` **`15,614 B / 3,695 / 152 / 237 / 0`**; **`regs_ptr=%rbx` (129 refs, callee-saved, 0 stack reloads)**, **`pc=%r15` (callee-saved)**, 16B-aligned 7-insn head, 0 JCC 32B; trampolines `0 pbc`; `8` double-branch stubs (`50` exits) | `+366 B` (`<= +1 KiB`) | **`0.9326 / 0.9719`** (`+3.93%` > `+1.4%`) | **`0.8697 / 0.8936`** (`+2.39%` > `+1.1%`) | **`0.8173 / 0.8242`** | **`0.7371 / 0.7344`** | **STOP per Lead Dec 3** (codegen PASS, all lanes `< 1.000`, gap gate FAIL) |
| **S14.5-r2** (final round) | `b957a0b4` | `20261208T050349Z-t077-s145-r2-screen` | `run_frame_dispatch::<false>` **`14,768 B / 3,461 / 152 / 215 / 0`**; **`regs_ptr=%rbx` (110 refs, 0 reloads)**, **`pc=%r12` (0 reloads)**; trampolines `0 pbc`; **`0` double-branch stubs (`0` exits)** | **`-454 B`** (`<= +1 KiB`) | **`0.9433 / 0.9723`** (`<= 0.9750` PASS) | **`0.8867 / 0.9143`** (`> 0.9000` **FAIL**) | **`0.8317 / 0.8116`** (4/7 non-call `> 1.010` **FAIL**) | **`0.7551 / 0.7375`** | **STOP per Lead Dec 4** (codegen PASS, Ext14 wall & 4/7 non-call gates FAIL; Stage 14 ends) |

### 7.2 Development Per-Case Table, Fast-Call Counters, and Mechanism Attribution (S14.4 `e542df48` / `b559c807`)

| Development Case | Screen `i / w` (`s144-screen`) | 3-Block Preview `w` vs `da537c75` (`vs NG`) | Ord Calls | Fast Calls (`%`) | Fast Returns | Fallbacks | Mat. Events (`Mat. Frames`) |
|---|---:|---:|---:|---:|---:|---:|---:|
| `lodash/transform` | `0.9432 / 0.9672` | **`0.9757`** (`1.6388×`) | `4,958,112` | `4,273,473` (`86.2%`) | `2,862,604` | `123,582` | `726,532` (`1,410,869`) |
| `meriyah/parse` | `0.9603 / 0.9868` | **`0.9970`** (`1.7211×`) | `2,303,861` | `1,774,604` (`77.0%`) | `1,219,496` | `388,782` | `477,120` (`555,108`) |
| `immutable/persistent` | `0.9588 / 1.0120` | `1.0119` (`1.7523×`) | `5,429,466` | `4,140,942` (`76.3%`) | `2,219,051` | `579,708` | `880,196` (`1,921,891`) |
| `moment/dates` | `0.9440 / 0.9845` | **`0.9849`** (`1.5396×`) | `7,758,058` | `7,248,844` (`93.4%`) | `3,668,050` | `156,183` | `1,768,942` (`3,580,794`) |
| `diff/compare` | `0.9669 / 1.0015` | **`0.9974`** (`1.2046×`) | `2,462,190` | `2,311,889` (`93.9%`) | `2,253,644` | `54,570` | `56,650` (`58,245`) |
| `papaparse/csv` | `0.9476 / 0.9547` | **`0.9577`** (`0.9683×`) | `1,077,052` | `909,491` (`84.4%`) | `393,436` | `1,522` | `294,899` (`516,055`) |
| `js-yaml/document` | `0.8995 / 0.9271` | **`0.9308`** (`1.2268×`) | `3,565,998` | `3,501,683` (`98.2%`) | `2,864,903` | `74,806` | `339,824` (`636,780`) |
| `big.js/arith` | `1.0218 / 1.0109` | `1.0058` (`1.0214×`) | `31,237` | `18,302` (`58.6%`) | `0` | `3,918` | `17,404` (`18,302`) |
| `matter-js/simulate` | `1.0223 / 1.0249` | `1.0242` (`1.1147×`) | `712,017` | `591,021` (`83.0%`) | `510,109` | `547` | `43,183` (`80,912`) |
| `graphlib/paths` | `0.8780 / 0.9428` | **`0.9278`** (`1.2515×`) | `1,000,770` | `821,358` (`82.1%`) | `682,525` | `99,601` | `117,728` (`138,833`) |

- **S14.4 Lead Decision 2 findings**:
  1. **Mechanism 1 (`FAST_CAPTURED_CELLS` received-upvalue `CallLocal`)**: Restored inline in `try_fast_call_local` via shared `#[inline(never)] push_owned_borrowed_args_frame` (`1` `Function::clone()`, zero `[Value; 2]` staging); `plain_function_call` recovered `0.7949i -> 0.6337i` (`0.5659w` in preview, **`0.9129×` NG**), `math-spectral-norm 0.8588i -> 0.7877i`, `many_locals_call 0.8726i -> 0.8551i`, `lodash 0.9751i -> 0.9432i`.
  2. **Mechanism 2 (`moment/dates` bisection + `NewFunction`)**: Exact bisection of `d45c657c -> 7ebce2e6` isolated `inline_props.rs` (`try_fast_set_string_prop` called `object.set_js_string` [`lookup.define`] instead of `object.write_or_create_computed_data_key` [`lookup.define_dynamic`], fracturing `Moment` layouts and adding `+68,078` named-property IC misses and `+60,679` materializations; also removed accidental line-985 call in `try_fast_set_prop_captured`). Switching to `write_or_create_computed_data_key`, shrinking `try_fast_call_global` (`735 -> 542` insns) via the shared helper, and adding zero-capture `frame_meta::try_fast_new_function` (`743,943` / `98.4%` of `moment`'s `NewFunction`s have `loc=0, upv=0, oth=0, lex=false, gen=false, asy=false, sc=false, hdr=0x6030`) moved `moment/dates` from `1.0309i/1.1100w` to **`0.9440i/0.9845w`** (`0.9849` in 3-block preview).
  3. **Mechanism 3 (Hoisted global functions)**: `try_fast_call_local_slow` resolves `realm_binding_slots` via `meta.local_upvalue_cell(callee_slot)` guarded by `binding_cells().generation() == active.realm_binding_generation` and `fast_global_guards`, taking `broad/top_level_function_call` from `1.2162i` (`0%` fast calls) to **`0.6999i/0.6994w`** (`99.9%` fast calls, `0` materializations); verified by `tests/fixtures/compare-qjs/fast-call-hoisted-global-reassignment.js`.
  4. **`big.js` (`1.0218i` screen, `1.0058w` preview) & `matter-js` (`1.0223i` screen, `1.0242w` preview)**: `objdump` on iMac (`20261207T234434Z-t077-s144-asm-diag2/3`) showed LLVM spilling `regs_ptr` (`%rdi -> -48(%rbp)`, 127 reloads) and `active_ref` (`%rsi -> -56(%rbp)`, 54 reloads) in `run_frame_dispatch::<false>`'s prologue across Tier B calls (`property_read 1.0369i`, `property_write 1.0237i`, `local_read 1.0159i`), whereas `da537c75` kept `regs_ptr` in callee-saved `%r14`; `big.js` also executes only `31k` calls (`58.6%` fast, 100% materialized inside `New`/native math). Left unpatched as an LLVM live-range split rather than a source bug.
  5. **Wall vs instructions gap (`moment +4.1%`, `immutable +5.3%`, `graphlib +6.5%`, `diff +3.5%`)**: x86_64 symbol alignment (`20261207T234333Z-t077-s144-asm-diag`, `20261208T005622Z-t077-s14-final-n2n`) confirmed `da537c75`'s `Vm::dispatch::<false>` landed at `mod32=0, mod64=0` (`0x1000c2d40`) whereas `b559c807`'s `run_frame_dispatch::<false>` landed at `mod32=16, mod64=48` (`0x1000bdab0`, `155/1,045 = 14.8%` JCC 32B boundary hits), explaining the single-layout screen wall gap; layout-neutralized 3-block preview still clears all 4 aggregates `< 1.000`.

### 7.3 Pre-Preview Verification Gates (All Passed on Final Head `b559c807`, Byte-Identical Release to `e542df48`)

1. **Full Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked`**: **15/15 PASS, 0 UB** (`325.29s`), covering all 4 new `fast_frame` tests (depth-0/owned `ActiveAccess`, `fast_frames` + `fast_actives` + `registers` mid-chain `Vec` growth past 32/256, `x = x(...)` self-overwrite drop exactness, borrowed-callee clone on `materialize_fast_frames`, S14.3/S14.4 widening + hoisted global reassignment) plus all 11 prior `unchecked` tests.
2. **`./scripts/check.sh`**: **PASS** (`format`, `clippy` default / `agents` / `perf-counters` / `portable-value`, `check-file-size` all `< 2,000` lines, `check-context`, all workspace unit & integration tests `2,454/2,454`, `12/12` `perf-counters` `tests::diagnostics`, `21/21` `agents` tests, and `5,176/5,176` Test262 curated subset).
3. **Release `./scripts/compare-qjs.sh`**: **351/351 PASS** (exact QuickJS-NG parity including `fast-call-chain-observable-state.js` and `fast-call-hoisted-global-reassignment.js`).
4. **ASan release (`-Zsanitizer=address` `aarch64-apple-darwin`)**: `compare-qjs.sh` **351/351 PASS**, plus ASan differential fuzzer slices (`fuzzcall` 100, `fuzzs8` 100, `recfuzz` 40) — **0 ASan reports, 0 semantic diffs**.
5. **Dual debug binding/poisoning stress**: **2,454/2,454 PASS** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1`) and **2,454/2,454 PASS** (`+ QJS_FORCE_EVAL_EXPOSURE=1`).
6. **Recursion depth probe (`tasks/diagnostics/T077-s3a-depth-probe.py`, cap `4096`)**: **PASS** — debug `forEach=1237` (`>= 1195`, `+42`), `map=1197` (`>= 1158`, `+39`), `reduce=1206` (`>= 1167`, `+39`), `yield_star=497` (`>= 490`, `+7`), all 10 other debug cases `4096 cap`; release **14/14 `4096 cap`**.
7. **Differential fuzzing vs `da537c75` (Amendment 4)**: **0 divergences across 2,150 main seeds + 240 ASan seeds + 2,400 `binding_fuzz` runs**:
   - `tools.binding_fuzz.run`: **400/400 seeds** (`100` × 4 profiles × 6 modes = **`2,400` runs**), `MATCH: 260, PRE: 140, REGR: 0, INCONS: 0, CHANGED: 0` (`no_new_regressions_or_mode_failures: true`).
   - Stage 4–8 differential fuzzers (`2,150` main + `240` ASan seeds): `fuzz.py` 200 rel (`0` diffs), `fuzzcall.py` 500 rel + 100 dbg + 100 ASan (`0` diffs), `fuzzic.py` 400 rel (`0` diffs), `fuzzcb.py` 300 rel (`0` diffs), `recfuzz.py` 150 rel + 40 ASan (`0` diffs), `fuzzs8.py` 400 rel + 100 dbg (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`) + 100 ASan (`0` `H!=B` diffs; 59/11/13 pre-existing identical `Rc`-cycle `LEAK/NOFIN`).
8. **Complete Test262 `--all --exact`** (release, `b559c807`): **42,610 / 42,610** eligible pass (`0` fail, `0` timeout, `0` engine gaps; 1 case `Script_Extensions_-_Buginese.js` flagged `skipped, agent` in the full scan verified directly `1/1` pass, `0` gaps) + `QJS_CLI_PROFILE=release QJS_AGENTS=1` `test/built-ins/Atomics/`: **289 / 289** pass (`0` fail, `0` gaps) → **42,672 / 42,672 configured pass, zero gaps, zero lost passes**.

### 7.4 3-Block Preview (`20261208T004004Z-t077-s14-preview`, `b559c807` vs `da537c75`, `--workers 4`)

- **Health**: `3/3` valid blocks across all 86 cases (`90` Dev, `405` Ext, `225` Broad, `54` Sentinel measurement records), `measurement_issues: []`.
- **Aggregates (all four `< 1.000`, portfolio faster than QuickJS-NG)**:
  - **Development (10 cases, `7/10` win)**: **`0.9808`** vs `da537c75` (**`1.3155×` QuickJS-NG**; `graphlib 0.9278`, `js-yaml 0.9308`, `papaparse 0.9577` [`0.9683×` NG], `lodash 0.9757`, `moment 0.9849`, `meriyah 0.9970`, `diff 0.9974`, `big.js 1.0058`, `immutable 1.0119`, `matter-js 1.0242`).
  - **External (45 cases, `16/45` win)**: **`0.9867`** vs `da537c75` (**`0.9456×` QuickJS-NG**; `controlflow-recursive 0.7493`, `math-spectral-norm 0.8324`, `crypto-sha1 0.8654`, `hash-map 0.8742`, `crypto-md5 0.8901`, `imaging-darkroom 0.8905`, `bitops-bits-in-byte 0.9013`, `math-cordic 0.9033`, `bitops-3bit-bits-in-byte 0.9112`).
  - **Broad+Sentinel (31 cases, `21/31` win)**: **`0.8393`** vs `da537c75` (**`0.9325×` QuickJS-NG**) — Broad **`0.8544`** (`16/25` win; `plain_function_call 0.5659` [`0.9129×` NG], `function_call_reordered 0.5699` [`0.9190×` NG], `function_call_two_args 0.5934`, `method_call 0.5994`, `captured_read 0.6169`, `dynamic_method_call 0.6503`, `top_level_function_call 0.7073`, `captured_write 0.7369`), Sentinel **`0.7795`** (`5/6` win; `polymorphic_call_site 0.6959`, `prototype_method_call 0.7076`, `capturing_closure_call 0.7101`, `string_key_map_churn 0.7736`, `recursive_call_tree 0.7845`).
  - **86-case Portfolio (`44/86` win)**: **`0.9302`** vs `da537c75` (**`0.9777×` QuickJS-NG**).

### 7.5 Final `N → 2N` Per-Call Scaling (`20261208T005622Z-t077-s14-final-n2n`, `b559c807` vs `da537c75` & QuickJS-NG)

| Case | `da537c75` Base (`insns / ns`) | Final `b559c807` (`insns / ns`) | Delta vs `da537c75` | QuickJS-NG (`insns / ns`) | Final Rust / NG (`insns / wall`) |
|---|---:|---:|---:|---:|---:|
| `broad/plain_function_call` | `1,141.78` / `68.76 ns` | **`723.45`** / **`40.27 ns`** | **`-418.34i` (`-36.6%`)** | `734.51` / `43.94 ns` | **`0.985×` / `0.917×`** |
| `broad/function_call_two_args` | `1,275.02` / `76.38 ns` | **`863.52`** / `46.95 ns` | **`-411.49i` (`-32.3%`)** | `757.52` / `45.41 ns` | `1.140×` / `1.034×` |
| `broad/method_call` | `1,338.88` / `81.60 ns` | **`924.52`** / `49.77 ns` | **`-414.36i` (`-30.9%`)** | `789.55` / `47.43 ns` | `1.171×` / `1.049×` |
| `sentinel/capturing_closure_call` | `1,615.14` / `100.20 ns` | **`1,194.89`** / `71.00 ns` | **`-420.25i` (`-26.0%`)** | `952.57` / `56.31 ns` | `1.254×` / `1.261×` |
| `sentinel/recursive_call_tree` | `1,334.22` / `89.39 ns` | **`961.00`** / `67.79 ns` | **`-373.22i` (`-28.0%`)** | `629.24` / `42.15 ns` | `1.527×` / `1.608×` |
| `external/sunspider-1.0/controlflow-recursive` | `1,207.56` / `76.19 ns` | **`827.80`** / `53.75 ns` | **`-379.76i` (`-31.4%`)** | `549.75` / `35.41 ns` | `1.506×` / `1.518×` |

### 7.6 S14.5 IPC Sub-Step, Attribution, and Stop-Rule Report (`40b50f4a` → `b33dda59`)

1. **PMU availability & attribution of `da537c75` vs `b559c807` (`20261208T024415Z`–`20261208T025025Z-t077-s145-attr2`)**:
   - The iMac host (macOS 12.6, Intel Core i7-10700 Comet Lake) has CommandLineTools only (no Xcode `xctrace`), no `sudo`, and unprivileged `kpc_set_thread_counting(3)` returns `-1` (`EPERM`). Attribution therefore used `proc_pid_rusage` instructions/wall (`insns/ns` effective IPC), macOS `sample` CPU-time stacks, and x86_64 `objdump`.
   - Effective IPC (`insns/ns`, `da537c75 → b559c807`): `graphlib/paths 10.181 → 9.405 (-7.62%)`, `meriyah/parse 9.059 → 8.644 (-4.58%)`, `immutable/persistent 10.400 → 9.968 (-4.16%)`, `diff/compare 10.981 → 10.579 (-3.67%)`, `moment/dates 7.452 → 7.194 (-3.47%)`, `lodash/transform 11.910 → 11.564 (-2.90%)`, `matter-js/simulate 13.609 → 13.695 (+0.63%, pure instruction spill)`, `bitops-3bit-bits-in-byte 13.437 → 12.020 (-10.55%)`, `math-spectral-norm 12.768 → 11.800 (-7.58%)`, `controlflow-recursive 13.107 → 12.162 (-7.21%)`, `broad/plain_function_call 16.225 → 17.255 (+6.35%)`.
   - `sample` CPU stacks (excluding `__ulock_wait`) showed outer `Vm::dispatch::<false>` (per-call/return `callq run_frame_dispatch` + 7-way `FrameStep` indirect jump at `1000ca8a0: jmpq *%rax`) consumed **`8.1%`** of `immutable/persistent` (`178` samples), **`5.2%`** of `meriyah/parse` (`107` samples), and **`5.0%`** of `graphlib/paths` (`36` samples). `objdump` showed `regs_ptr` (`-48(%rbp)`) reloaded `126×` and `active_ref` (`-56(%rbp)`) reloaded `55×` in `run_frame_dispatch::<false>`.
2. **S14.5 Pass 1 (`40b50f4a`) and Repair 1 (`b33dda59`) changes & verification**:
   - Split `run_frame_dispatch` into `crates/qjs-runtime/src/bytecode/vm/dispatch.rs`, switched frames directly inside `run_frame_dispatch` (deleting `FrameStep`, outer `Vm::dispatch` 7-way jump, and per-call/return prologue/epilogue), removed eager `after_pc` (`Pc::fetch` + `NonTermInst`), nested `'dispatch` inside `'frame` with loop-carried `active_ref`, and added a zero-instruction `x86_64` release loop-header register pin (`unchecked::pin_dispatch_regs(&regs)`, `nomem, nostack, preserves_flags`) so `RAGreedy` keeps `regs_ptr` in callee-saved **`%rbx`** (`129` scaled-8 refs, `0` stack reloads) alongside `pc` in callee-saved **`%r15`**.
   - Added end-to-end Miri test `end_to_end_run_frame_dispatch_chain_materialize_and_fast_return_under_miri` in `fast_frame_tests.rs` (Miri strict-provenance + tree-borrows **`5/5` PASS** on `b33dda59`, `0` UB; caught and fixed a Tree Borrows `&ActiveFrameCache` reborrow across `ActiveAccess::Unique` before committing); `./scripts/check-touched.sh --staged --explain` PASS (`2,455/2,455` `qjs-runtime` tests, `65/65` Test262 subset).
   - Fresh `--features perf-counters` on `b33dda59` across all 10 Development cases matched S14.4 counts identically (`lodash 4,273,473 / 2,862,604 / 123,582 / 726,532 (1,410,869)`, `meriyah 1,774,604 / 1,219,496 / 388,782 / 477,120 (555,108)`, `immutable 4,140,942 / 2,219,051 / 579,708 / 880,196 (1,921,891)`, `moment 7,248,844 / 3,668,050 / 156,183 / 1,768,942 (3,580,794)`, `diff 2,311,889 / 2,253,644 / 54,570 / 56,650 (58,245)`, `papaparse 909,491 / 393,436 / 1,522 / 294,899 (516,055)`, `js-yaml 3,501,683 / 2,864,903 / 74,806 / 339,824 (636,780)`, `big.js 18,302 / 0 / 3,918 / 17,404 (18,302)`, `matter-js 591,021 / 510,109 / 547 / 43,183 (80,912)`, `graphlib 821,358 / 682,525 / 99,601 / 117,728 (138,833)`).
3. **Why S14.5 Repair 1 (`b33dda59`) improved wall substantially yet hit the Lead Decision 3 stop rule**:
   - **Codegen gate PASSED**, and wall improved vs S14.4 (`b559c807`) on all 4 lanes: Dev10 `0.9808 → 0.9719` (`big.js 1.0109 → 0.9641`, `matter-js 1.0249 → 1.0076`, `graphlib 0.9428 → 0.9282`, `js-yaml 0.9271 → 0.9172`, `moment 0.9845 → 0.9766`, `immutable 1.0120 → 1.0016`), Ext14 `0.9305 → 0.8936` (`-3.69%`; `imaging-darkroom 0.7918`, `math-spectral-norm 0.7776`, `controlflow-recursive 0.7072`, `bitops-3bit-bits-in-byte 0.8638`, `imaging-desaturate 0.9852`), Broad13 `0.8330 → 0.8242` (`empty_loop 0.9823`, `plain_function_call 0.5308`, `method_call 0.5825`, `many_locals_call 0.8232`, `recursive_call_tree 0.6809`), Extra3 `0.7597 → 0.7344`.
   - **Gap gate FAILED**: Dev10 `0.9326i / 0.9719w` (`+3.93% > +1.4%`), Ext14 `0.8697i / 0.8936w` (`+2.39% > +1.1%`). Three distinct measured mechanisms account for the remaining gap:
     1. **Tail-merged `addq $12, %r15; jmp loop_head` stubs (double taken branch per sequential bytecode)**: removing loop-header `cur_pc = pc; pc += 12` caused LLVM to tail-merge **50** sequential arm exits (including `LoadLocal`, `GetPropNamed`, `StoreLocal`, `Add`, `Binary`) into **8** shared `addq $12, %r15; jmp 0x1003e2be0` stubs (`3` taken branches per bytecode vs `2` in `da537c75`/S14.4). That explains why zero-call `broad/local_read` jumped from `+1.26%` gap in S14.4 to **`+11.93%`** (`0.9843i / 1.1036w`) and `broad/property_read` from `-0.39%` to **`+4.69%`** (`1.0231i / 1.0700w`), directly inflating `immutable (+5.98%)`, `diff (+5.08%)`, `lodash (+4.94%)`, `moment (+4.92%)`, `meriyah (+4.36%)`.
     2. **`active_ref` stack reload (`-56(%rbp)`, `67×`) in hot non-call arms**: `30/33` `125(%reg)` (`active.fast_local_flags`) checks reload `active_ref` from `-56(%rbp)` (`da537c75` kept `active` in `%r11`, only `4/35` from `(%rbp)`), adding a dependent L1D load chain on every `LoadLocal`/`StoreLocal`/`GetPropNamed`/`Add`/`Binary`.
     3. **Structural Amdahl's-law IPC shift on call-heavy benchmarks**: deleting `15–36%` of linear, 100%-predictable Rust `FrameHeader` push/pop/drop code (`~18–25 insns/ns`) leaves a higher fraction of indirect-branch-bound bytecode dispatch (`jmpq *%rax`, `~9–11 insns/ns`), producing a persistent `+4.7–9.1%` `w - i` ratio gap on `bitops-3bit-bits-in-byte (+9.11%)`, `controlflow-recursive (+6.56%)`, `graphlib (+6.41%)`, `math-spectral-norm (+5.78%)`, `crypto-md5 (+5.53%)`, `crypto-sha1 (+4.73%)` even as wall drops `-4.5%` to `-7.7%` (whereas the 8 non-call-heavy Ext14 cases average `-0.4%` `w - i` gap and `big.js` is `-0.37%`).
   - **Stopped per Lead Decision 3** after 1 implementation pass + 1 repair round (no further runtime edits, no preview/formal/held-out run) awaiting lead decision.

### 7.7 S14.5-r2 Final Runtime Round (`b957a0b4`) and Stage 14 Stop-Rule Report

1. **Changes (`b957a0b4`)**:
   - Added verified non-terminator `PcStep<'s>` (`unchecked/mod.rs`) and routed all 49 sequential arm exits in `dispatch.rs` through a single `'seq` fall-through block (`pc = step.advance(); continue 'dispatch;`), placing one `addq $12, %r12` immediately above the dispatch header instead of per-arm `after_pc()` calls.
   - Added `FrameRef::domain(&self)` (`unchecked/fast_frame.rs`), hoisted `let domain = frame.domain()` once per `'frame: loop`, and passed `domain` to `try_fast_get_named_op` (`inline_props.rs`), removing the 4-load `frame → realm → inner → atoms → domain` pointer chase from `GetPropNamed` ordinary-object hits.
   - Updated `unchecked_tests.rs` to exercise `PcStep::advance()` under Miri.
2. **Codegen verification & register-allocation checks (all codegen gates PASSED)**:
   - **Double-branch `addq+jmp` exit stubs**: reduced from **`8 stubs / 50 exits`** (`b33dda59`) to **`0 stubs / 0 exits`** (`b957a0b4`, iMac `inner_cand.asm`: single fall-through `0x100194349: addq $12, %r12` targeted by `66` direct jumps/branches).
   - **iMac `INNER_ASM_SUMMARY` (`20261208T050349Z-t077-s145-r2-screen`)**: `run_frame_dispatch::<false>` **`14,768 B`** (`-4,590 B` vs `da537c75`), `3,461` insns (`-1,039`), `subq = 152 B` (`-192 B`), `rbp = 215` (`<= 316`), `pbc = 0`, `regs_ptr = %rbx` (`110` scaled-8 refs, `0` `(%rbp)` reloads), `pc = %r12` (`0` `(%rbp)` reloads); slow combined `18,760 B` (`-454 B`); all 4 trampolines `0 pbc` (`try_fast_return 190/0`, `try_fast_call_local 404/0`, `try_fast_call_global 542/0`, `try_fast_call_or_resolved 434/0`).
   - **`pin_dispatch_regs` necessity (Check A) & compiler-hint note**: removing `pin_dispatch_regs(&regs)` immediately demoted `regs_ptr` from callee-saved `%rbx` to caller-saved `%r11` (`98` scaled-8 refs) and raised `(%rbp)` refs `215 → 235` (`-0x30(%rbp)` `67 → 89`). Kept `pin_dispatch_regs(&regs)` gated to `#[cfg(all(not(miri), not(debug_assertions), target_arch = "x86_64"))]` with `options(nomem, nostack, preserves_flags)` (zero emitted instructions) and a `// SAFETY:` comment; noted in `unchecked/mod.rs` and here that it is an LLVM register-allocation hint that a compiler upgrade can invalidate, verified by `ASM_SUMMARY`.
   - **`active_ref` register pressure (Check B)**: passing `active_ref` into `pin_dispatch_regs(&regs, active_ref)` did not win a callee-saved register (`RAGreedy` reserves `%r13/%r14/%r15` across call boundaries); instead LLVM emitted `movq -0x38(%rbp), %rcx` inside the loop header on every bytecode and split `regs_ptr` across `%rbx` (59), `%r13` (19), `%r15` (15), `%r14` (5) (`insns 3,477 → 3,522`, `rbp 215 → 220`). Kept `regs_ptr`/`pc` in callee-saved registers and left `active_ref` at `-0x38(%rbp)` per Lead Decision 4.
3. **Local verification on `b957a0b4`**:
   - Full Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked`: **`16/16 PASS`** (`356.51s`, `0` UB).
   - `./scripts/check-touched.sh --staged --explain`: **PASS** (`2,455/2,455` `qjs-runtime` tests, `65/65` Test262 subset, clippy, fmt, file-size, check-context).
   - Fresh `--features perf-counters` across all 10 Development cases verified exact executed-op counts (`lodash 75,409,447`, `meriyah 63,881,720`, `immutable 86,297,468`, `moment 153,089,756`, `diff 140,049,838`, `papaparse 39,827,849`, `js-yaml 92,111,240`, `big.js 189,083,667`, `matter-js 229,348,352`, `graphlib 25,573,904`).
4. **Screen vs `da537c75` (`20261208T050349Z-t077-s145-r2-screen`, 40 cases, 9 pairs) & Gate Verdict**:
   - **Lanes**: Dev10 **`0.9433i / 0.9723w`** (`<= 0.9750` PASS; `lodash 0.9691w`, `meriyah 0.9943w`, `immutable 0.9854w`, `moment 0.9703w`, `diff 1.0002w`, `papaparse 0.9702w`, `js-yaml 0.9234w`, `big.js 0.9867w`, `matter-js 0.9874w`, `graphlib 0.9394w`); Ext14 **`0.8867i / 0.9143w`** (**FAIL** `> 0.9000`); Broad13 **`0.8317i / 0.8116w`** (`-1.26%w` vs `b33dda59`); Extra3 **`0.7551i / 0.7375w`**.
   - **Non-call 7-case gate (`<= 1.010` in both `i` and `w`) — 3/7 PASS, 4/7 FAIL**:
     | Case | `b33dda59` (`i / w`) | `b957a0b4` (`i / w`) | Gate `<= 1.010` |
     |---|---:|---:|---|
     | `broad/empty_loop` | `0.9922 / 0.9457` | `1.0086 / 0.9292` | **PASS** (`-1.65%w`) |
     | `broad/global_read` | `0.9928 / 0.9609` | `1.0030 / 0.9400` | **PASS** (`-2.09%w`) |
     | `sentinel/heterogeneous_property_read` | `0.9966 / 1.0619` | `1.0000 / 0.9804` | **PASS** (`-8.15%w`) |
     | `broad/local_read` | `0.9843 / 1.1036` | `1.0040 / 1.0765` | **FAIL** (`w`; `-2.71%w`, still `-0x38(%rbp)` `active_ref`) |
     | `broad/property_read` | `1.0231 / 1.0700` | `1.0200 / 1.0267` | **FAIL** (`i & w`; `-4.33%w`) |
     | `broad/branch_arithmetic` | `0.9963 / 0.9447` | `1.0265 / 0.9407` | **FAIL** (`i`; `w` PASS) |
     | `broad/property_write` | `1.0204 / 0.9604` | `1.0245 / 0.9578` | **FAIL** (`i`; `w` PASS) |
   - **Root cause of the mixed outcome (`Broad13 w -1.26%` vs `Ext14 w +2.07%` and `+1.1–2.0%i` across all lanes)**: Eliminating the 8 double-branch exit stubs and hoisting `frame.domain()` improved wall time on **all 7** non-call Broad cases (`-0.26%` to `-8.15%`) and on `matter-js` (`1.0076w → 0.9874w`) / `immutable` (`1.0016w → 0.9854w`). However, merging `'seq` (`PcStep`, `%r12`) and `'branch` (`target`, `%r8`) at the dispatch head caused LLVM to emit a redundant 2-instruction register round-trip (`0x10019434d: movq %r12, %r8; 0x100194350: movq %r8, %r12`) immediately after `0x100194349: addq $12, %r12`, with no 16B header alignment and `0x10019435f: leaq` crossing the `0x100194360` 32B boundary. Those `+2` instructions/uops per sequential op inflated instruction ratios `+1.1%`–`+2.0%` (`branch_arithmetic 0.9963 → 1.0265i`, `bitops-bitwise-and 1.0287i`, `math-partial-sums 1.0263i`) and slowed tight External loops (`crypto-md5 0.8714w`, `crypto-sha1 0.8546w`, `bitops-3bit-bits-in-byte 0.9202w`, `controlflow-recursive 0.7307w`), pushing External wall above `0.9000`. Meanwhile `broad/local_read` remained `1.0765w` because x86_64 register pressure prevented keeping `active_ref` in a callee-saved register alongside `regs_ptr` and `pc`.
   - **Stopped per Lead Decision 4**: No further runtime rounds, no pre-preview suite, and no 3-block preview were run. Stage 14 ends here on the recorded evidence (`b559c807` formal-pass / held-out-wall-fail, `b33dda59` S14.5-r1 `Dev 0.9719w / Ext 0.8936w / Broad 0.8242w`, and `b957a0b4` S14.5-r2 `Dev 0.9723w / Ext 0.9143w / Broad 0.8116w`, `0` double-branch stubs).

### 7.8 Lead Decision 5 Acceptance-Candidate Verification & 3-Block Preview (`b957a0b4` / `3d85ea33`)

Zero runtime changes after `b957a0b4` (`git diff b957a0b4..3d85ea33 -- crates/` is empty; candidate binary `sha256: 8b3186db3d36ab3779aca04d6491a30b5f88f782b7cec5ce759ed4a87634d008`, base `da537c75` `sha256: 6138fc1da3dd29c38d4e3eec3cd12605a9cd0471a0c479aca2214bede14fe6c8`).

1. **Full pre-preview verification suite (all PASS on `b957a0b4` / `3d85ea33`)**:
   - `./scripts/check.sh`: **PASS** (`4m38s`: `format`, `clippy` default / `agents` / `perf-counters` / `portable-value`, `21/21` `agents` tests, `12/12` `perf-counters` `tests::diagnostics`, all workspace unit & integration tests `2,455/2,455`, `check-file-size`, `check-context`, and `5,176/5,176` Test262 curated subset).
   - **Release `./scripts/compare-qjs.sh`**: **351/351 PASS**.
   - **ASan release (`-Zsanitizer=address` `aarch64-apple-darwin`) `./scripts/compare-qjs.sh`**: **351/351 PASS**, `0` ASan errors.
   - **Full Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked`** (`b957a0b4`): **16/16 PASS** (`356.51s`, `0` UB), including `end_to_end_run_frame_dispatch_chain_materialize_and_fast_return_under_miri` and `PcStep::advance`.
   - **Dual debug binding/poisoning stress**: **2,455/2,455 PASS** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1`) and **2,455/2,455 PASS** (`+ QJS_FORCE_EVAL_EXPOSURE=1`).
   - **Recursion depth probe (`tasks/diagnostics/T077-s3a-depth-probe.py`, cap `4096`)**: **PASS** — debug `forEach=1237` (`>= 1195`, `+42`), `map=1197` (`>= 1158`, `+39`), `reduce=1206` (`>= 1167`, `+39`), `yield_star=497` (`>= 490`, `+7`), all 10 other debug cases `4096 cap`; release **14/14 `4096 cap`**.
   - **Differential fuzzing vs `da537c75` at S14.4 seed budgets**: **0 diffs across all campaigns**:
     - `fuzzcall.py`: `500` rel + `100` dbg + `100` ASan (`700/700`, `0` diffs, `0` ASan).
     - `fuzzs8.py`: `400` rel + `100` dbg (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`) + `100` ASan (`600/600`, `0` `H!=B`, `0` ASan; `59/11/13` pre-existing identical `Rc`-cycle `LEAK/NOFIN`).
     - `tools.binding_fuzz.run`: `400/400` seeds (`100` × 4 profiles × 6 modes = `2,400` runs), `MATCH: 260, PRE: 140, REGR: 0, INCONS: 0, CHANGED: 0` (`no_new_regressions_or_mode_failures: true`).
   - **Complete Test262 `--all --exact`** (release): **`42,611 / 42,611`** eligible pass (`0` fail, `0` timeout, `0` engine gaps; `61` `not_run` all `Atomics` `agent` cases) + `QJS_CLI_PROFILE=release QJS_AGENTS=1` `test/built-ins/Atomics/`: **`289 / 289`** pass (`0` fail, `0` gaps) → **`42,672 / 42,672` configured pass, zero gaps, zero lost passes**.
2. **3-block iMac preview (`20261208T060122Z-t077-s145-r2-preview`, `3d85ea33` / runtime `b957a0b4` vs `da537c75`, `--blocks 3 --workers 4`)**:
   - **Health**: `3/3` valid blocks across all 86 cases (`0` intruders, `measurement_issues: []`, linearity `75/75` Broad & `18/18` Sentinel pass).
   - **Aggregates (all four `< 1.000`, every lane improves over S14.4 preview `20261208T004004Z-t077-s14-preview`)**:
     - **Development (10 cases, `9/10` win)**: **`0.9779`** vs `da537c75` (**`1.3084×` QuickJS-NG**; `js-yaml 0.9350`, `lodash 0.9571`, `graphlib 0.9627`, `papaparse 0.9672`, `moment 0.9762`, `big.js 0.9888`, `matter-js 0.9926`, `meriyah 0.9962`, `diff 1.0000`, `immutable 1.0060`).
     - **External (45 cases, `25/45` win)**: **`0.9707`** vs `da537c75` (**`0.9326×` QuickJS-NG**; `controlflow-recursive 0.7197`, `math-spectral-norm 0.7798`, `crypto-sha1 0.8376`, `hash-map 0.8520`, `crypto-md5 0.8653`, `math-cordic 0.8734`, `imaging-darkroom 0.8878`, `bitops-bits-in-byte 0.9028`, `bitops-3bit-bits-in-byte 0.9065`).
     - **Broad+Sentinel (31 cases, `22/31` win)**: **`0.8148`** vs `da537c75` (**`0.9085×` QuickJS-NG**) — Broad **`0.8364`** (`16/25` win, `0.8683×` NG; `function_call_reordered 0.5094` [`0.8316×` NG], `plain_function_call 0.5456` [`0.8830×` NG], `method_call 0.5711`, `function_call_two_args 0.5769`, `captured_read 0.5946`, `dynamic_method_call 0.5997`, `top_level_function_call 0.6767`, `captured_write 0.7135`, `empty_loop 0.9327`, `global_read 0.9351`, `branch_arithmetic 0.9366`, `property_write 0.9624`, `property_read 1.0261`, `local_read 1.0773`), Sentinel **`0.7307`** (**`6/6` win**, `1.0974×` NG; `polymorphic_call_site 0.6434`, `prototype_method_call 0.6593`, `capturing_closure_call 0.6750`, `recursive_call_tree 0.6879`, `string_key_map_churn 0.7792`, `heterogeneous_property_read 0.9919`).
     - **86-case Portfolio (`56/86` win)**: **`0.9121`** vs `da537c75` (**`0.9610×` QuickJS-NG**).





## 8. Lead Acceptance (2026-12-08)

- Accepted head `0348007d` (runtime `b957a0b4` plus the lead fix `0348007d`, which ties
  `Pc::inst_ref`'s returned lifetime to the brand `'s`). The independent review of
  `098a7f58..b957a0b4` found the free lifetime parameter and reproduced it in isolation under Miri.
  The call sites were transient and the fix is signature-only.
- Formal 30-block vs `da537c75` (`20261208T061709Z-t077-s14r2-formal`):
  - development `0.9691`, with all 10 cases winning;
  - external `0.9712`;
  - broad+sentinel `0.8161`;
  - 86-case portfolio `0.9119`;
  - vs QuickJS-NG: development `1.3058`, external `0.9318`.
- Held-out (`20261208T061710Z-t077-s14r2-heldout`, 6 layout variants, 54 panel cases):
  - instructions `0.9766`, wall `0.9985`;
  - the earlier candidate `098a7f58` (S14.4) failed held-out wall at `1.0049`. Lead decisions 3–5
    followed from that.
- I chose the acceptance candidate from the non-held-out screens alone (Lead decision 5).
- Independent reviews, by a model other than the implementer:
  - `da537c75..098a7f58`: no soundness or semantic defect.
  - `098a7f58..b957a0b4`: one latent soundness hole (`inst_ref`), now fixed. Probes for cross-realm
    calls, exceptions, generators and recursion were identical to the base.
- Merged to `main` as `d99523e8`.
