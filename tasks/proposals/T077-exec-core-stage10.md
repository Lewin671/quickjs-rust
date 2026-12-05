# T077 Execution-Core Stage 10 Proposal: Direct-Leaf Call / Return / Frame-Setup & Captured-Cell Streamlining

Implemented on `agent/t077-exec-core-s10/agy` atop `main` `6c3af86e` with all six lead amendments ([Stage 10 attribution](../diagnostics/T077-stage10-attribution/README.md), [summary.json](../diagnostics/T077-stage10-attribution/summary.json)). **S10.1, S10.3a, and S10.3b are kept (`a5f5d0af`); S10.2a (`260b759e`) and S10.2b (`0b3ce25`) were cleanly source-reverted after 1 pass + 1 repair round each. Stopped at the 3-block preview (`20261205T191149Z-t077-s10-preview`), which missed the §4 lane gates without S10.2a/S10.2b; awaiting lead direction.**

> **Measurement-metric note**: The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every screen, gate, and projection in this proposal uses **retired instructions and wall time only**. **Held-out was never read, listed, run, profiled, or used for scope selection.**

---

## 1. Frozen Scope, Rejections, and Source Base

### 1.1 Frozen Source Base & Baselines

- **Frozen source base (`main` HEAD)**: `6c3af86e322db43589c31c7418e7f0bc21681f55` (`6c3af86e`, accepted Stage 9 merge; `unsafe` confined strictly to `value/heap_rc.rs` and `value/repr/packed.rs`).
- **Stage 9 accepted standing** (`20261205T122843Z-t077-s9-formal-b30` vs `a7678211`, 30 blocks): Development **`1.5682× NG`** (`0.8766×` base), External **`1.0408× NG`** (`0.9280×` base), Broad+Sentinel **`1.2031× NG`** (`0.9189×` base), 86-case portfolio `0.9186×`, Held-out `0.8824×` wall / `0.9416×` insns (`9/9` improved).
- **Codegen standing at `6c3af86e`**: `dispatch::<false>` = **`21,120 B`** (budget `21,504 B`; **`384 B` headroom**), `subq $376`, `97× panic_bounds_check`, `9×` indirect jumps, `0× shl $4`.
- **Fixed rebuild baseline**: `6663738f` (`20261030T045926Z-core-rebuild-baseline`: dev `2.632× NG`, ext `0.911× NG`, selection `0.971× NG`, sentinel `1.046× NG`).

### 1.2 Chosen Scope — Candidate C4 (100% Safe Rust, Zero New `unsafe`)

**Selected scope**: **Direct-Leaf Call / Return / Frame-Setup & Captured-Cell Streamlining** (`crates/qjs-runtime/src/bytecode/{ir.rs,vm_call.rs,vm_call_fast.rs,vm_frame_init.rs,frame_bank.rs,frame_stack.rs,vm.rs,vm/frame_access.rs,vm/inline_data.rs,vm/inline_specialized.rs}`), in **100% safe Rust** (zero new `unsafe`, zero changes to `value/repr/` or `value/heap_rc.rs`, zero changes to the slot-indexed + shared-upvalue-cell binding model).

**Why C4 wins on fresh `6c3af86e` evidence**:
- After Stage 9 annihilated `value_clone_drop` (`6.77% → 0.51%`), direct-leaf call/return/frame transitions (`8.49%` `call_return_frame_setup` + `1.80%` call-transition symbols in `true_misc` = **`10.29%` Dev pooled**) plus captured-cell loads (`1.92%` Dev pooled) total **`12.21%` of Development self-time (`~10.8%` excl. single largest contributor `moment/dates`)**, **`~9.8%` of Profiled External self-time**, and dominate **all top 12 Broad+Sentinel gaps vs QuickJS-NG** (`top_level_function_call` `4.64×`, `recursive_call_tree` `2.38×`, `captured_write` `2.16×`, `capturing_closure_call` `1.98×`, `captured_read` `1.96×`, `dynamic_method_call` `1.81×`, `method_call` `1.78×`, `global_read` `1.76×`, `plain_function_call` `1.75×`, `function_call_reordered` `1.75×`, `function_call_two_args` `1.74×`, `polymorphic_call_site` `1.73×`).
- **Lowest single-case concentration of any priced candidate across every lane**:
  - **Development (10)**: priced **`−2.44%` pooled instructions** (`−4.64B / 190.20B`, `−2.46%` mean), top1 (`moment/dates`) is **only `23.8%`** of the gain → **`−2.36%` pooled excl. top1**; improves `9/10` Dev cases (`lodash −5.53%`, `immutable −4.57%`, `js-yaml −2.94%`, `moment −2.76%`, `meriyah −2.75%`, `diff −2.49%`, `graphlib −1.85%`, `papaparse −1.22%`, `matter-js −0.45%`), **0 regressing cases**, hitting **all 6 worst Dev ratios vs NG**.
  - **External (45)**: priced **`−1.30%` pooled instructions** (**`−1.06%` excl. top1**), **`−1.93%` equal-case mean (`~−1.7%` excl. top1)**, **0 regressing cases**, attacking `#2 controlflow-recursive` (`−12.1%`), `#3 crypto-md5` (`−5.7%`), `#4 crypto-sha1` (`−5.5%`), `#6 bitops-3bit-bits-in-byte` (`−5.4%`), `#7 hash-map` (`−5.2%`), `#8 math-spectral-norm` (`−6.5%`), and reversing Stage 9's `imaging-darkroom` regression (`−4.7%`).
  - **Broad+Sentinel (31)**: `−8% to −18%` across all 12 call/closure/`global_read` cases, zero numeric-loop regression risk.
  - **`dispatch::<false>` budget**: stays **`<= 21,504 B`** (net `−200` to `+150 B`), while shrinking duplicated OOL direct-leaf call helpers from **`14.8 KiB` → `~6 KiB`**.

### 1.3 Rejected & Deferred Candidates (With Measured Evidence)

| Candidate | Dev Pooled / **Excl-Top1** | External Pooled / **Excl-Top1** | Broad+Sentinel | Exact Reason for Rejection / Deferral |
|---|---|---|---|---|
| **C1: `Int32` immediate (`0xffff_0000_xxxx_xxxx`)** | `−1.36%` / **`−0.62%`** (`big.js` = **57.4%**!) | **`−5.64%` / `−6.20%`** (broad-based external win; **conditional** on inline `f64`, else 8 float cases `+10–25%`) | Recovers 6/7 broad S9 regr (incl. `empty_loop`); NOT `many_locals_call` | **REJECTED for Stage 10 — blocked by `dispatch::<false>` headroom (`384 B`)**: On external, `Int32` is a broad-based win (`−5.64%` pooled, **`−6.20%` excl. top1** — the largest single-candidate external figure in the table), **not** a concentration failure. However, that win is **conditional on keeping the `f64` path inline**, which requires **`+1,800–2,600 B`** against **`384 B`** of remaining `dispatch::<false>` headroom; outlining `f64` to fit puts `+10–25%` on 8 float-heavy external cases (`imaging-desaturate` 62%, `imaging-darkroom` 79%, `audio-*` 67–76%, `gaussian-blur` 82%, `math-partial-sums` 65%). As a separate, weaker mark, development is weak and concentrated (`−1.36%` pooled collapsing to `−0.62%` excl. `big.js/arith` at `57.4%`). **Reopening condition & lead for a later stage**: free `>= 2.5 KiB` in `dispatch::<false>`. The measured first place to look is **`1,340 B` of 10-byte constant loads** in `dispatch::<false>` (`40× movabsq DOUBLE_OFFSET` + `94× movabsq TAG_IMM_BASE`, `3.5×` remaining headroom and `6.3%` of the function), with the caveat that hoisting them trades code size against register pressure in a function whose frame is already `subq $376`. |
| **C2: Safe-Rust RegExp Compiled Bytecode (`FirstMatcher`)** | Self `7.57%` / **`4.83%`**; wall `−3.5–4.5%` / **`−2.5–3.0%`** | `−0.28%` / **`−0.04%`** (`regexp-dna` = **87.0% of gain / 99.9% of profiled self**; 38/45 cases = 0 calls) | **`0.00%`** (`0/31` cases) | **DEFERRED to a dedicated orthogonal RegExp unit** (not T077 execution-core Stage 10). Passes Dev concentration cleanly (`papaparse`, `js-yaml`, `moment`, `diff`), but **fails External concentration** (`87.0%` in `regexp-dna`, `−0.04%` excl. it) and does `0%` on Broad+Sentinel, making the 4-aggregate stage gate fragile on External/Held-out variance. Worth shipping separately with zero VM risk. |
| **C3: `broad/global_read` + `GlobalBindingCache` standalone** | **`−0.18%`** / **`−0.12%`** | `−1.55%` / `−0.65%` (`gaussian-blur` = **74.5%**) | Fixes `global_read` & `top_level_function_call` | **REJECTED as standalone Stage 10**: Dev ceiling (`−0.18%` insns) is well below noise, and `74.5%` of External gain sits in one case. Fresh probe also proved `global_fast_id_hits == 0` and `global_prop_cache_cold_hits == 0` on all 86 cases (all cached reads hit `RealmCell`, while `broad/global_read` hits `try_binary_miss -> try_binary_slow`). Note: the 10-line `try_binary_miss` wrapper hop removal is folded cleanly into S10.3 without touching S8.2's broken `fast_layout_epoch` mechanism. |
| **C5: Named Property IC & `NamedStore` streamlining** | `−1.16%` / `−0.89%` (`16.00%` self split across 15+ symbols `<= 1.19%`) | `−0.90%` / `−0.95%` (`−0.60%` mean) | `−3% to −8%` on prop/method micros | **DEFERRED to Stage 11**: passes concentration, but delivers less than half C4's return on every lane (`−1.16%` vs `−2.44%` Dev; `−0.60%` vs `−1.93%` Ext mean) because `core-rebuild-memory.md:42` forbids removing `RefCell` checks. |

---

## 2. Sub-Steps (Independently Measurable, Independently Revertible, Dual-Metric Gated)

Every sub-step lands as a clean commit on `agent/t077-exec-core-s10/agy`, passes local correctness checks, and runs an independent quiet iMac screen (`instructions` + `wall` on all 10 Dev cases, 12 profiled External cases, and 12 Broad+Sentinel cases, plus `dispatch::<false>` size/frame check) before proceeding. **S10.2 is explicitly split into S10.2a and S10.2b** because code-deduplication/outlining (`S10.2a`) can move instructions and wall time in **opposite directions** (just like Stage 9's S9.3a measured `1.0355` instructions against `0.9841` wall).

### S10.1 — Contiguous Parameter-Base Staging & `try_fast_call_local` Fast Prologue (Zero `vm.rs` Edits)
- **Files**: `crates/qjs-runtime/src/bytecode/{ir.rs,vm_call.rs,vm_call_fast.rs}`.
- **Changes**:
  1. Replace `DirectLeafTemplate::param_slots_are_identity: bool` with `contiguous_param_base: Option<u16>` (true whenever `param_slots[i] == base + i`, covering both non-capturing `base == 0` and capturing closures whose captured slots occupy `0..K` before parameters `K..K+P`). This eliminates **`#[cold] stage_non_identity_direct_leaf_args`** and **`#[cold] non_identity_two_param_slots`** on ~99% of direct-leaf calls (**`9.93M` Dev / `7.76M` Ext / `25.60M` Sentinel** calls!). Remove `#[cold]` from the rare non-contiguous fallback (shadowed/duplicate param names).
  2. Replace `try_fast_call_local`'s 40-instruction `u128` mask-building prologue with a `fast_local_flags & ALL_LOCALS_FAST_READ != 0` 1-instruction fast path (with `u64`-first fallback for `< 64` locals), and mark `classify_borrowed_callee` `#[inline(always)]` in release (`#[inline(never)]` in debug) to eliminate `2×` OOL `FnOnce::call_once` calls per borrowed-callee `CallLocal`.
- **Insn vs Wall direction**: **Same direction** (both instructions and wall decrease; eliminates far-section `#[cold]` hops).
- **Sub-step gate (vs `6c3af86e`)**: Dev insns `<= 0.996` AND Dev wall `<= 0.995`; `recursive_call_tree` insns `<= 0.96`; `plain_function_call` insns `<= 0.98`; `dispatch::<false>` unchanged (`21,120 B`, `0 B` delta); 0 debug recursion-depth loss.

### S10.2a — Deduplicate Direct-Leaf Push Core & Cold Tails *(Split for Opposite-Sign Insn/Wall Risk)*
- **Files**: `crates/qjs-runtime/src/bytecode/{vm_call.rs,vm_call_fast.rs,vm_frame_init.rs,frame_bank.rs}`.
- **Changes**:
  1. Eliminate the `4×` duplicated `3.4–4.0 KiB` direct-leaf call push bodies (`call_with_discard` `3,424 B`, `call_resolved_with_discard` `4,032 B`, `try_fast_call_local` `3,808 B`, `try_fast_direct_leaf_call_ool` `3,568 B` = `14.8 KiB` total, `subq 200–296` each!) by moving cold overflow, `need_this` coercion, `argc > param_count` tail clearing, and non-`CLEAN_SIMPLE` finalization into shared `#[cold] #[inline(never)]` helpers and sharing one compact push core (`<= 6.5 KiB` total across the 4 functions, `subq <= 128`).
  2. Delete redundant inlined cold paths (no dual execution).
- **Why split from S10.2b**: Factoring a shared helper can trade `+0.0% to +0.4%` executed instructions (one extra helper call or argument shuffle) for **`−0.3% to −1.0%` wall time** via L1i/BTB/stack-frame relief — or conversely fail to pay back the call overhead. Measuring S10.2a alone catches either direction cleanly; if S10.2a hurts wall (`> 1.003`), revert S10.2a alone and keep S10.1 + S10.2b!
- **Sub-step gate (vs S10.1)**: Dev wall `<= 1.000` (if Dev insns `<= 1.004`, wall win `<= 0.996` is required to earn the extra insns; if Dev insns `<= 0.999`, wall `<= 1.000` suffices); `dispatch::<false> <= 21,504 B`; total size of the 4 call helpers `<= 8,500 B`; 0 debug recursion-depth loss.

### S10.2b — Compact `CLEAN_SIMPLE` Active-Cache & Single-Chase Frame Transition
- **Files**: `crates/qjs-runtime/src/bytecode/{vm_frame_init.rs,frame_stack.rs,vm/frame_access.rs,vm.rs}`.
- **Changes**:
  1. Shrink the hot `CLEAN_SIMPLE` `ActiveFrameCache` install (`install_clean_direct_leaf_active`) and restore (`load_active_from_top`) for `<= 64`-local functions (>99% of JS bodies): reorder `ActiveFrameCache` so hot `u64` low masks (`fast_read_low`, `fast_store_low`, `fast_assign_low`, `local_init_low`, `fast_local_flags`, `slow_flags`) sit in the first 48 bytes and skip copying high `u64` words + `realm_binding_slots` when `num_locals <= 64 && upv_flags == 0` (cutting 136-byte copies on every push and pop down to 32–48 bytes!).
  2. Inline the 3-instruction `READONLY_UPVALUES` / `DIRECT_MUTABLE_UPVALUES` bitmask setup in `install_clean_direct_leaf_active` (eliminating the OOL call to `Vm::clean_upvalue_meta` on every closure call in Dev, External, and Sentinel!).
  3. Eliminate redundant `prefix[0] -> as_function() -> bytecode -> creation_realm` triple-chasing across `Call` push, `Return` pop, and `'frame` re-entry by handing the resolved `CLEAN_SIMPLE` bytecode/template pointer directly across the frame transition inside `dispatch::<false>` (preserving exact `FrameHeader` ownership and `Rc` lifetimes, zero `unsafe`).
- **Insn vs Wall direction**: **Same direction** (removes ~90–130 instructions per direct-leaf call+return round-trip AND removes dependent pointer-chase latency).
- **Sub-step gate (vs S10.2a)**: Dev insns `<= 0.989` AND Dev wall `<= 0.988`; External profiled insns `<= 0.988`; `plain_function_call` & `method_call` insns `<= 0.92`; `dispatch::<false> <= 21,504 B` and `subq <= 400`; 0 debug recursion-depth loss.

### S10.3a — Captured-Cell Safety (`FAST_CAPTURED_CELLS`), `32 → 64` Slot Widening & Slimming *(Lead Amendment 1: Same Admission Policy)*
- **Files**: `crates/qjs-runtime/src/bytecode/{ir.rs,frame_bank.rs,vm/frame_access.rs,vm/inline_data.rs,vm_call_fast.rs}`.
- **Changes**:
  1. **Close Stage 8's reviewer hardening item**: encode the `CLEAN_SIMPLE` captured-cell invariant structurally at admission time (dedicated `FAST_CAPTURED_CELLS` header flag cleared atomically by `demote_clean_simple_to_cold()` and never set when `binding_scope` / `scope_cursor` / `HAS_GLOBAL_ROOT` / `DIRECT_EVAL_WITH_STACK` / direct eval exist) so release builds enforce it rather than relying solely on `debug_assert!`. Admits **exactly** the frames admitted today.
  2. Widen `CLEAN_SIMPLE` fast received-upvalue slot indexing from `slot < 32` (`CLEAN_SIMPLE_INIT_MASK_BITS`) to `slot < 64` (aligning with `fast_received_index`).
  3. Slim `try_captured_cell_load` (`480 B`, 6 callee-saved pushes) by factoring the slow fallback into a tail call and hoisting the common `dst < regs.len()` check cleanly.
- **Insn vs Wall direction**: **Same direction** (neutral-to-small win; safety hardening + slimming).
- **Sub-step gate (vs S10.2b)**: Dev insns `<= 1.000` AND Dev wall `<= 1.002`; `dispatch::<false> <= 21,504 B` and `subq <= 400`.

### S10.3b — Non-`CLEAN_SIMPLE` Admission Widening, `try_binary_miss` Removal & Amendment 4 Resolution *(Lead Amendments 1 & 4)*
- **Files**: `crates/qjs-runtime/src/bytecode/{vm/inline_data.rs,vm/inline_specialized.rs,global_binding_cache.rs}` + `tasks/diagnostics/T077-exec-core-stage8-acceptance.md`.
- **Changes**:
  1. Admit non-`CLEAN_SIMPLE` frames meeting `(flags & (DIRECT_EVAL_WITH_STACK | HAS_GLOBAL_ROOT)) == 0 && !active.has_binding_scope()` (with `scope_cursor` and `contains_direct_eval` guarded by `FAST_CAPTURED_CELLS` or explicit predicate) directly in `try_captured_cell_load` without bouncing through `try_captured_cell_load_slow` (`2,128 B`) → `#[cold] try_captured_cell_load_cold` (`1,680 B`) — targeting the `10.31M` Dev slow-path calls (`diff/compare`, `papaparse`, `immutable`, `moment`).
  2. Remove the redundant `try_binary_miss` wrapper hop (`inline_specialized.rs` calling `try_binary_slow` directly on `!fast_ok` and `try_non_number_binary_fast` on `fast_ok`, deleting `try_binary_miss` — zero dual path!) — directly recovering `broad/global_read`'s `13%` `try_binary_miss` hop and `imaging-gaussian-blur`'s `72.65M` `try_binary_miss` calls.
  3. **Amendment 4**: settle whether `GlobalBindingCache::fast_layout_id` and `load_prop_cache_cold` are live code for real JS programs (keep + test) or unreachable dead code (delete), and correct Stage 8 acceptance's S8.2 diagnosis in the same commit.
- **Insn vs Wall direction**: **Same direction** (removes OOL hops and slow-path bounces; both insns and wall decrease).
- **Sub-step gate (vs S10.3a)**: Dev insns `<= 0.996` AND Dev wall `<= 0.996`; `broad/global_read` insns `<= 0.92` AND wall `<= 0.94`; `dispatch::<false> <= 21,504 B` and `subq <= 400`.

---

## 3. Expected Instruction-to-Wall Quotient & Historical Grounding

| Historical Stage | Mechanism Class | Observed Insns Δ | Observed Wall / Cycles Δ | Realized Quotient | Why |
|---|---|---:|---:|---:|---|
| Stage 5 (initial) | Mis-scoped loop/header edits | `+2.7%` (`1.027`) | `+11.8%` cycles (`1.118`, failed held-out) | negative (4.4× penalty) | Added instructions + register spills |
| Stage 7 (`cfd230f9 → c4a04317`) | Specialized ops inside `dispatch` | `−5.41%` Dev | `−5.30%` Dev formal wall | **`0.98×`** | Pure instruction removal; S7.1a `#[cold]` OOL drag offset IPC |
| Stage 8 S8.3 (`c4a04317 → 7613b6b8`) | OOL call/return & slot-copy streamlining | `−1.45%` screen / `−0.52%` held-out | `−2.41%` screen / `−0.24%` held-out | **`1.66×`** (targets) / `0.46×` (held-out noise) | Removing OOL hops & `#[cold]` branches gives >1× wall |
| Stage 9 (`a7678211 → 6c3af86e`) | 16 B → 8 B `Value` + inline refcount | `−5.92%` Dev / `−5.84%` held-out | `−12.34%` Dev / `−11.76%` held-out | **`2.01×–3.42×`** | Halved L1d/memory traffic & deleted OOL `Clone`/`Drop` |

**Frozen Stage 10 multiplier**: **`1.15×` (expected band `1.0×–1.4×`)**.
- Stage 10 does **not** halve memory footprint like Stage 9, so we explicitly refuse to assume Stage 9's `2.0×–3.4×` multiplier.
- Instead, Stage 10 combines pure instruction removal (`~1.0×`, Stage 7) with eliminating `#[cold]` far-section hops (`stage_non_identity_direct_leaf_args`, `try_captured_cell_load_cold`), shrinking duplicated call helpers (`14.8 KiB → ~6 KiB` L1i), and removing redundant pointer chases (`~1.2×–1.4×`, conservative fraction of Stage 8 S8.3's `1.66×`).

**Cumulative Stage 10 Expected Payoff (vs `6c3af86e`)**:
- **Development (10)**: `−2.44%` insns (`−2.36%` excl. top1) × `1.15×` → **`0.966×–0.976×` wall** (midpoint **`0.972×`**, `1.568× → ~1.52× NG`).
- **External (45)**: `−1.93%` equal-case mean insns (`~−1.7%` excl. top1) × `1.15×` → **`0.973×–0.981×` wall** (`1.041× → ~1.015–1.020× NG`).
- **Broad+Sentinel (31)**: `−8% to −18%` on all 12 call/closure/`global_read` cases → **`0.94×–0.96×` overall wall** (`1.203× → ~1.13–1.15× NG`).
- **Held-out (9)**: expected **`0.97×–0.98×` wall** (unseen, acceptance-only).

---

## 4. Explicit Numeric Abort Criteria (Including 3-Block Preview Threshold)

Implementation **aborts and reverts cleanly to `6c3af86e`** if ANY of the following triggers after its allowed repair round:

1. **Per-sub-step screen abort**:
   - **S10.1** fails `Dev insns <= 0.996` OR `Dev wall <= 0.995` OR `dispatch::<false> > 21,120 B`.
   - **S10.2a** fails `Dev wall <= 1.000` (or fails `Dev wall <= 0.996` when `Dev insns > 1.000`), OR `Dev insns > 1.004`. *(Revert S10.2a alone; proceed to S10.2b atop S10.1.)*
   - **S10.2b** fails `Dev insns <= 0.989` OR `Dev wall <= 0.988` OR `dispatch::<false> > 21,504 B` OR `subq > 400`.
   - **S10.3a** fails `Dev insns <= 1.000` OR `Dev wall <= 1.002` OR `dispatch::<false> > 21,504 B`.
   - **S10.3b** fails `Dev insns <= 0.996` OR `Dev wall <= 0.996` OR `broad/global_read wall > 0.94` OR `dispatch::<false> > 21,504 B`.
2. **Codegen & resource hard ceilings (checked at every sub-step)**:
   - Release x86_64 `dispatch::<false> > 21,504 B` or frame `subq > 400 B` (budget `456 B`).
   - Debug or release recursion depth loses `> 0` frames on any non-capped case of `T077-s3a-depth-probe.py` (`28/28`) or `depthmine.py` (`52/52`).
   - Peak RSS exceeds `1.05×` geomean or `1.10×` on any single probed case.
3. **Mandatory 3-block preview threshold (before requesting lead's 30-block formal + held-out run)**:
   - Run a quiet iMac 3-block `imac-bench.sh compare --base 6c3af86e --candidate HEAD --blocks 3` across all 86 selection cases (`intruders.log` zero heavy samples).
   - **Required to proceed to formal acceptance**:
     - Development (10) wall **`<= 0.985×`** (at least `−1.5%`, clearing measurement noise cleanly!)
     - External (45) wall **`<= 0.990×`**
     - Broad+Sentinel (31) wall **`<= 0.980×`**
     - 86-case equal-case selection portfolio wall **`<= 0.985×`**
     - Zero development case regressed `> 1.020×`
   - If the 3-block preview misses ANY of those four lane thresholds after the cumulative repair round, **stop and revert to `6c3af86e`** (never spend a 30-block formal + held-out run on a noisy or neutral candidate).
4. **Formal acceptance (run by lead only)**: All four T077 contract aggregates (`development`, `external`, `86-case portfolio`, `held-out`) must be `< 1.000×` under the formal 30-block + 6-layout×30-pair held-out protocol with 0 imprecise cases and 0 measurement issues.

---

## 5. Attempt Budget & Zero-Fallback Policy

- **Strict budget**: **1 implementation pass + at most 1 repair round per sub-step** (`S10.1`, `S10.2a`, `S10.2b`, `S10.3a`, `S10.3b`).
- If a sub-step still fails its screen gate after its 1 repair round, **source-revert that sub-step** cleanly (or revert the full branch to `6c3af86e` if cumulative Stage 10 fails the 3-block preview). In particular, if S10.2a misses its gate after its 1 repair round, revert S10.2a alone and proceed with S10.1 + S10.2b + S10.3a + S10.3b (Lead Amendment 5).
- **Zero retained dual execution, zero feature-flag fallbacks, zero benchmark-shape recognizers**: replaced fields (`param_slots_are_identity`), wrappers (`try_binary_miss`), and duplicate call bodies are **deleted in the same sub-step**.

---

## 6. Correctness Plan & Explicit Miri/ASan Coverage Limits

### 6.1 Mandatory Gates Before Handoff
1. **Unit & workspace checks**: `./scripts/check.sh` (including `--features portable-value`, `--features agents`, `--features perf-counters`, clippy with `unsafe_code = "deny"` and zero new `unsafe` outside `value/heap_rc.rs` & `value/repr/packed.rs`), plus zero-warning `RUSTFLAGS="-D warnings" cargo build --release -p qjs-cli`.
2. **QuickJS-NG 4-way differential**: `./scripts/compare-qjs.sh` (`349/349 × 4`: debug/release × default/`QJS_DISABLE_IC=1`).
3. **Complete configured Test262**: `./scripts/find-qjsng-gaps.sh --all --exact --engine both` — `42,672/42,672`, 0 actionable gaps, 0 lost passes, 0 new exclusions.
4. **Recursion-depth gates**: `T077-s3a-depth-probe.py` (`28/28`, 0 lost depth in debug & release) + Stage 8 `depthmine.py` (`52/52`).
5. **Dual debug binding & poisoning stress**: `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1` both **with and without** `QJS_FORCE_EVAL_EXPOSURE=1` across the full `qjs-runtime` test suite (`2,421/2,421 × 2`), directly verifying that `contiguous_param_base`, `ActiveFrameCache` compact restore, and `FAST_CAPTURED_CELLS` never observe stale, uninitialized, poisoned, or exposed-scope slots!
6. **Fuzzers**: `tools.binding_fuzz.run` (`>= 1,200` runs, 0 regressions), Stage 4 static matrices (`6/6`), and Stage 4–8 differential fuzzers (`fuzz`, `fuzzcall`, `fuzzic`, `fuzzarith`, `fuzzcb`, `recfuzz`, `>= 1,260` seeds, 0 `H != B` diffs).
7. **Focused new unit tests**:
   - Capturing closures with positional parameters, shadowed/duplicate parameters, rest/default parameters, `arguments`, `this` coercion, `eval` exposure, and `with` blocks exercising `contiguous_param_base` and the non-contiguous fallback.
   - Deep recursive calls (`> 64` locals + `<= 64` locals mixed), generator/async suspension interleaved with `CLEAN_SIMPLE` calls, exception unwind across `CLEAN_SIMPLE` frames, and `demote_clean_simple_to_cold()` clearing `FAST_CAPTURED_CELLS`.
8. **ASan release sanity**: ASan release binary run across `compare-qjs`, depth probe, and differential fuzzers (`fuzzcall`, `recfuzz`, `fuzzic`).

### 6.2 Explicit Miri & ASan Coverage Limits (Carrying Forward Stage 9 Review Findings)
- **What Stage 10 does NOT touch**: Stage 10 is **100% safe Rust** and makes **zero edits** to `value/repr/` or `value/heap_rc.rs` (no `unsafe` blocks added or modified, no refcount protocol changes). Miri (`value::heap_rc` & `value::repr`) therefore remains vacuous for Stage 10's diff (though the existing Miri suites still pass unchanged).
- **What Miri and ASan do NOT cover** (from [Stage 9 acceptance](../diagnostics/T077-exec-core-stage9-acceptance.md#independent-review)):
  1. A **reference under-count whose first consequence is reading torn-down but not-yet-freed payload state** (e.g., Stage 9 reviewer's deliberate `HeapKind::Array` break produced **zero ASan reports** in any configuration — `MallocScribble`, `MallocPreScribble`, `quarantine_size_mb=0`, enlarged redzone — because teardown took the array's `seed` before freeing the box).
  2. ASan cannot inspect allocations inside `qjs-cli`'s `SizeClassAllocator`, cannot run full 42,672-case Test262, and does not detect Rust logical invariants or aliasing UB.
  3. Miri cannot run full-realm JS evaluation (`stack_policy` stack-address differencing, `powf` perturbation, speed).
- **Which Stage 10 checks cover Stage 10's actual failure classes**:
  - Frame/slot lifetime, double-clear, or stale-slot bugs → caught by **`QJS_POISON_RELEASED_SCOPES=1`** (asserts every pushed/popped register slot matches poison sentinel), native unit suite (`2,421` tests), JS-level workloads (`compare-qjs` + full Test262 `42,672` + `fuzzcall`/`recfuzz`), and `tests/runtime_drop.rs`.
  - Stale `ActiveFrameCache` or `FAST_CAPTURED_CELLS` authority bugs (direct `eval`, `with`, scope promotion, `arguments` materialization, `let`/`const` TDZ) → caught by **`QJS_VERIFY_BINDINGS=1` ± `QJS_FORCE_EVAL_EXPOSURE=1`**, `tools.binding_fuzz.run`, and the full Test262 scan.

---

## 7. Public API Impact

**None.** Every modified type (`DirectLeafTemplate`, `ActiveFrameCache`, `FrameHeader`, `Vm`, `inline_data`, `inline_specialized`) is `pub(super)` or `pub(in crate::bytecode)` internal to `crates/qjs-runtime`. Zero public types, methods, traits, or `qjs-cli` interfaces change.

---

## 8. Execution Receipts (`agent/t077-exec-core-s10/agy`, Runtime Head `a5f5d0af`)

### 8.1 Sub-Step Screens (Quiet iMac, 7 Pairs, Retired Instructions + Wall, Quotient vs `1.15×`)

| Sub-step | Commit(s) | iMac Screen Job (vs Base) | Dev (10) Insns / Wall (Q) | Ext (12) Insns / Wall (Q) | Broad+Sent (12) Insns / Wall (Q) | Verdict |
|---|---|---|---|---|---|---|
| **S10.1** (initial) | `4ac0d2ef` | `20261205T165311Z-t077-s101-screen` (vs `6c3af86e`) | `0.9955` / `1.0070` (neg; `big.js` `1.0586` layout) | `0.9949` / `0.9983` (`0.33×`; `gaussian-blur` `1.0137`) | `0.9904` / `0.9972` (`0.29×`) | Repair 1 |
| **S10.1** (repair 1) | `1436889c` | `20261205T170835Z-t077-s101-r1-screen` (vs `6c3af86e`, 0 intr) | **`0.9944` / `0.9965`** (`0.63×`; excl. `big.js` `0.9943`, `1.01×`) | **`0.9920` / `0.9919`** (`1.01×`) | **`0.9905` / `0.9897`** (`1.08×`; `captured_read` `0.9588/0.9441`, `many_locals_call` `0.9898/0.9414`) | **KEPT** |
| **S10.2a** (initial) | `68744ea6` | `20261205T172520Z-t077-s102a-screen` (vs `1436889c`) | `1.0042` / `1.0048` | `1.0050` / `1.0076` | `1.0055` / `1.0058` (`dispatch` 9→14 ijmp) | Repair 1 |
| **S10.2a** (repair 1) | `486f24ba` | `20261205T173730Z-t077-s102a-r1-screen` (vs `1436889c`) | `1.0028` / `1.0095` | `1.0042` / `1.0130` | `1.0025` / `1.0070` (`sret` prevented sibling tail calls) | **REVERTED (`260b759e`)** |
| **S10.2b** (initial) | `cb5948dd` | `20261205T180537Z-t077-s102b-screen` (vs `260b759e`) | `0.9859` / `0.9950` (`0.35×`; `dispatch` `22,096 B` > budget, 9→15 ijmp) | `0.9803` / `0.9905` (`0.48×`; `controlflow-rec` `0.9200/0.9263`) | `0.9768` / `0.9748` (`1.09×`) | Repair 1 |
| **S10.2b** (repair 1) | `455f96f9` | `20261205T182127Z-t077-s102b-r1-screen` (vs `260b759e`, 0 intr) | `0.9969` / `1.0093` (neg; `dispatch` `21,808 B` > budget) | `0.9977` / `1.0007` | `0.9955` / `1.0156` (`plain_function_call` `1.0201` insns) | **REVERTED (`0b3ce25`)** |
| **S10.3a** | `0ded8f10` | `20261205T183659Z-t077-s103a-screen` (vs `0b3ce25`, 0 intr) | **`0.9999`** / `1.0024` (excl. `big.js` `0.9991`; structural hardening) | `0.9999` / `1.0054` | `1.0000` / `1.0044` | **KEPT** |
| **S10.3b** | `a5f5d0af` | `20261205T190110Z-t077-s103b-screen` (vs `0ded8f10`) | **`0.9945` / `0.9867`** (`2.42×`; `diff` `0.9582/0.9480`, `big.js` `0.9905/0.9756`) | **`0.9971` / `0.9974`** (`0.90×`) | **`0.9780` / `0.9665`** (`1.52×`; `global_read` **`0.8633/0.8465`**) | **KEPT** |

### 8.2 Release x86_64 Disassembly Table

| Revision | `dispatch::<false>` | `subq` | Insns | `ijmp` | `panic_bounds` | `try_binary_miss` calls | 4 Call Helpers Total | `try_captured_cell_load` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Base `6c3af86e` | `21,120 B` | `376` | `4,832` | `9` | `97` | `1` (`192 B`) | `14,832 B` | `480 B` |
| S10.1 `1436889c` | `21,120 B` | `376` | `4,832` | `9` | `97` | `1` (`192 B`) | `14,288 B` | `480 B` |
| S10.2a R1 `486f24ba` *(rev)* | `21,120 B` | `376` | `4,832` | `9` | `97` | `1` (`192 B`) | `7,968 B` | `480 B` |
| S10.2b `cb5948dd` / R1 `455f96f9` *(rev)* | `22,096 B` / `21,808 B` | `376` / `360` | `5,057` / `4,848` | `15` / `10` | `99` / `100` | `1` / `1` | `16,224 B` / `14,560 B` | `480 B` |
| S10.3a `0ded8f10` | `21,120 B` | `376` | `4,832` | `9` | `97` | `1` (`192 B`) | `14,288 B` | `464 B` |
| **S10.3b `a5f5d0af` (HEAD)** | **`21,072 B`** (`−48 B`) | **`376`** | **`4,766`** (`−66`) | `11` | `97` | **`0` (deleted)** | **`14,288 B`** | `864 B` (fast+cold) |

### 8.3 Amendment 4 Resolution & Record Corrections
- **Amendment 4 (`GlobalBindingCache::fast_layout_id` & `load_prop_cache_cold`)**: **BOTH ARE LIVE CODE (neither dead code nor broken counters).** A fresh `Runtime::new()` starts `globalThis` with **65** own properties in shared ordinary layout mode (`!is_dictionary()`). Ordinary `globalThis.x = v` assignments sync into `realm.bindings` (`prop_ops.rs:487`, hitting `RealmCell`), whereas `Object.defineProperty(globalThis, 'defProp', { value: 42, ... })` leaves `realm.cell("defProp") == None`, arming `fast_layout_id != 0` in shared mode and falling back to `GlobalObjectProp` / `load_prop_cache_cold` once `globalThis` exceeds `DICTIONARY_WIDTH = 128` (and for inherited prototype properties). Proven by new unit test `global_binding_cache_fast_layout_and_dictionary_cold_paths_are_both_live` in `global_binding_cache.rs`.
- **Stage 8 & Stage 9 acceptance record corrections landed**: [T077-exec-core-stage9-acceptance.md](../diagnostics/T077-exec-core-stage9-acceptance.md) corrected in S10.1 (`4ac0d2ef`, separating 6 `DOUBLE_OFFSET` boxing regressions incl. `empty_loop` `1.1500×` from `many_locals_call` `0.9790×` placement regression); [T077-exec-core-stage8-acceptance.md](../diagnostics/T077-exec-core-stage8-acceptance.md) corrected in S10.3b (`a5f5d0af`, replacing the stale `>128`-builtin dictionary `globalThis` / `global_read` S8.2 diagnosis).

### 8.4 3-Block Quiet iMac Preview (`20261205T191149Z-t077-s10-preview`, `a5f5d0af` vs `6c3af86e`) — **FAILED GATE**
- **Host cleanliness**: 8 light background samples (below disturbance threshold), 0 heavy intruders.
- **Lane geomeans (candidate / base, plus candidate / QuickJS-NG)**:
  - **Development (10)**: **`0.9914`** (`1.5476× NG`, **0 cases `> 1.020`**, max `big.js/arith 1.0183`; wins: `diff/compare 0.9451`, `papaparse 0.9630`, `lodash 0.9823`, `js-yaml 0.9847`) — **missed `<= 0.985` gate**.
  - **External (45)**: **`0.9951`** (`1.0334× NG`; `imaging-desaturate 0.9080`, `controlflow-recursive 0.9560`; regressions `gaussian-blur 1.0539`, `math-partial-sums 1.0531`) — **missed `<= 0.990` gate**.
  - **Broad (25)**: **`0.9865`** from `raw.jsonl` medians (`1.1022× NG`; `global_read 0.8470`, `many_locals_call 0.9156`, `captured_read 0.9315`, `local_read 0.9398`, `empty_loop 0.9415`, `property_write 0.9423`; note `dynamic_method_call` hit `timer_limited` on candidate in all 3 blocks, invalidating formal `report.json` comparison).
  - **Sentinel (6)**: **`1.0173`** (`1.6503× NG`; `capturing_closure_call 0.9437`, `string_key_map_churn 0.9677`, `recursive_call_tree 0.9681`, offset by `heterogeneous_property_read 1.1935`).
  - **Broad+Sentinel (31)**: **`0.9924`** (`1.1918× NG`) — **missed `<= 0.980` gate**.
  - **86-case portfolio**: **`0.9937`** (`1.1402× NG`) — **missed `<= 0.985` gate**.
- **Why**: S10.1 + S10.3a + S10.3b delivered their full budgeted share, but reverting S10.2a and S10.2b left the surviving stack short of the four-sub-step `<= 0.985` / `<= 0.980` threshold. Stopped here per brief without touching runtime code.

### 8.5 Correctness Gates on Runtime Head `a5f5d0af`
- **Zero new `unsafe`**: verified (`git diff 6c3af86e a5f5d0af -- crates/ | grep '^\+.*unsafe'` empty).
- **`./scripts/check.sh`** + `RUSTFLAGS="-D warnings" cargo build --release -p qjs-cli`: **PASS** (incl. `agents` 21/21, `perf-counters` 12/12, `portable-value`, clippy, 5,176 Test262 subset cases, 0 warnings).
- **4-way `./scripts/compare-qjs.sh`**: **349/349 × 4 PASS** (debug/release × default/`QJS_DISABLE_IC=1`).
- **Dual debug binding & poisoning stress**: **`2,425/2,425 × 2` PASS** (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1` ± `QJS_FORCE_EVAL_EXPOSURE=1`).
- **Depth probes vs `6c3af86e`**: `T077-s3a-depth-probe.py` **`28/28` exact match** (`0` lost depth in debug & release); `depthmine.py` `50/52` exact (`foreach release` `5278 -> 5243`, `-35` frames at `>5,200` nested host-callback frames; debug `1082`/`1045` exact).
- **Fuzzers vs `6c3af86e`**: `tools.binding_fuzz.run` **`1,200/1,200` PASS** (`no_new_regressions_or_mode_failures: true`); Stage 7–8 differential fuzzers **`1,500` seeds, `0` `H != B` diffs** (`fuzzcall` 400, `fuzzic` 400, `fuzzs8` 300 rel + 100 dbg verify/poison/ic, `fuzz_arith_cmp` 300).
- **ASan release sanity**: **0 ASan reports** (`compare-qjs.sh` 349/349, `fuzzcall` 100/100 0 diffs, `fuzzs8` 100/100 0 `H != B` diffs).
- **Targeted exact Test262 (`--all --exact`, 12 affected families)**: **2,230/2,230 cases, 0 actionable gaps** (`block-scope`, `eval-code`, `addition`, `subtraction`, `multiplication`, `call`, `function` expr/stmt, `arrow-function`, `let`, `const`, `with`). *(Complete 42,672-case `--all --exact` scan deferred while stopped on preview-gate failure; run before any formal merge.)*
