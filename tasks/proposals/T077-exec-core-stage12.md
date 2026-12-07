# T077 Execution-Core Stage 12 Frozen Proposal: Zero-Dispatch-Pressure Call, Return, Binding, and Property-IC Streamlining (+ S11V Housekeeping)

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 12 fresh attribution](../diagnostics/T077-stage12-attribution/README.md) ([summary.json](../diagnostics/T077-stage12-attribution/summary.json)). **Analysis and frozen proposal only; zero runtime code exists on this branch.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every figure, screen, gate, and projection below uses **retired instructions and wall time only**. **Held-out was never read, listed, run, profiled, or used for scope selection.**

---

## 1. Frozen Source Base, Architectural Principle, and Exclusions

- **Frozen source base (`main` HEAD)**: `6db75ce4fa201621533c281869881e9e2c583883` (`6db75ce4`, post-R1 + post-S11V merge).
- **Standing formal 30-block ratios vs QuickJS-NG** (`20261206T211730Z-t077-s11v-formal-b30`): Development **`1.4065×`**, External **`0.9819×`** (faster than NG), Broad+Sentinel **`1.1589×`**, 86-case Portfolio **`1.0868×`**. Fixed rebuild baseline `6663738f`: dev `2.632×`, ext `0.911×`, selection `0.971×`, sentinel `1.046×`.
- **Two empirical laws from Part A governing Stage 12 selection**:
  1. **`Vm::dispatch::<false>` register-residency ceiling**: at `6db75ce4`, `Vm::dispatch::<false>` (`19,456 B`, `subq $344`, `524` `(%rbp)` ops) holds all four hot pointers in callee-saved registers (`pc=%r12`, `regs_ptr=%r13`, `code_ptr=%r14`, `inst_ptr=%r15`) with **zero spare callee-saved registers**. Three separate isolating iMac builds (`exp-fastret` `5ad9ba76`, `exp-fastret2` `319f4b5e`, `exp-int32-5` `1675be38`) proved that adding either a `Drop` return value across `enter_segment`, an extra `self`-live exit call, or dual `Int32`/`f64` hot arms evicts `regs_ptr` or `code_ptr` into a caller-saved register (`%rsi`, `%r11`, `%r10`), adding `+1.5% to +5.1%` retired instructions on tight loops and turning Development net negative even well below the `21,504 B` size ceiling.
  2. **Out-of-line headroom**: **`57.75%` of Development active-thread time** and **`86.9%` of Development's net excess vs QuickJS-NG** (`+4,214 ms / +4,849 ms`: `property_access +1,556 ms`, `calls_returns +1,531 ms`, `closures_captures_globals +1,127 ms`) live in `#[inline(never)]` helpers **outside `Vm::dispatch`**, where optimizations pay across all 4 lanes with **zero dispatch register-pressure risk** and **zero new `unsafe`**.
- **Explicit exclusions from Stage 12**:
  - **`Int32` (S11.2 + S11.5)**: rejected/parked; clean replay `1675be38` on `6db75ce4` still lost Development (`1.0046` wall, 8/10 cases lose) and External-14 (`1.0138` wall) via `77%` mixed/`f64` decode overhead (`matter-js +3.5%`, `imaging-* +8–10%`) plus `regs_ptr` eviction.
  - **`FastReturn(Value)` across `enter_segment`**: rejected; `5ad9ba76` lost Development (`1.0054` insns / `1.0050` wall) due to `regs_ptr` eviction.
  - **Build-flag alignment changes (`-align-all-functions=5`)**: excluded; `global_read 1.090` is a Comet Lake 32B JCC-erratum layout artifact, not a runtime regression to chase with linker flags.

---

## 2. Sub-Steps, Scope, and Measured / Estimated Gains

Every sub-step lands as a separate verified commit on the Stage 12 implementation branch; each sub-step's x86_64 codegen is checked against the proxy gates in §4 before moving on.

### S12.0 — S11V Review Follow-Ups (Housekeeping)

- **Files**: `crates/qjs-runtime/src/bytecode/{vm/unchecked.rs,vm/unchecked_tests.rs,vm.rs,linked_code.rs,reg_code.rs}`.
- **Changes**:
  1. Split `SegmentTag::OutOfBounds` into `SegmentTag::PcOutOfBounds` (`2`) and `SegmentTag::RegsTooShort` (`3`) (still 1-byte `#[repr(u8)]`), emitting distinct `RuntimeError` messages in `vm.rs` (`"bytecode instruction pointer out of bounds"` vs `"bytecode frame register window shorter than verified register count"`).
  2. Eliminate the double copy of `insts` in `LinkedCode::clone_with_fresh_domain_state` (`linked_code.rs:576`): store `insts: Rc<[RegInst]>` inside `VerifiedInsts` (zero-copy clone on foreign-domain IC instantiation; `VerifiedInsts::verify` still takes `Box<[RegInst]>` / converts once via `Rc::from`), or construct `RegCode` directly without cloning `self.reg_code.insts` first.
  3. Add runtime unit tests in `unchecked_tests.rs` exercising all four flag-dependent operand cases (`FieldKind::RegIfBIsNoReg`, `FieldKind::RegIfUpdateProducesValue`, `FieldKind::RegIfSetObjNotLocal`, `FieldKind::RegIfSetKeyNotLocal` — both flag-active valid/invalid and flag-inactive ignored-field cases) and invoke the `op_spec` const invariants inside a `#[test]` so `cargo check` / `cargo test` both verify them.
- **Expected gain**: neutral (`0.0%`, `0 B` change to `Vm::dispatch::<false>` hot body).

### S12.1 — Direct-Leaf Contiguous Parameter Staging & Slim `CallLocal` Prologue (C4a — Measured)

- **Files**: `crates/qjs-runtime/src/bytecode/{ir.rs,vm.rs,vm_call.rs,vm_call_fast.rs}`, `crates/qjs-runtime/src/binding/cell.rs`.
- **Changes**:
  1. Replace `DirectLeafTemplate::param_slots_are_identity: bool` with `contiguous_param_base: u16` (`NO_REG` sentinel when non-contiguous), eliminating `#[cold] stage_non_identity_direct_leaf_args` on `15.69M` Dev (`58.3%`), `7.79M` Ext (`45.1%`), and `12.80M` Sentinel (`98.5%`) direct-leaf calls (**100.0%** of all non-identity direct-leaf calls across all 86 cases).
  2. Slim `Vm::try_fast_call_local` (`#2` Dev symbol, `2.18%` pooled): replace the 40-insn `u128` bitmask shift chain with a combined `u64` fast mask (`(arg0_slot | arg1_slot) < 64`) plus `ALL_LOCALS_FAST_READ` short-circuit (`3,808 → 3,696 B`).
  3. Unify `BindingCell::with_value` to a single `read(value)` call site (`#[cfg_attr(debug_assertions, inline(never))]`).
- **Measured gain (9-pair iMac screen `20261206T232649Z-t077-s12-exp-c4param`, `def8acb9` vs `6db75ce4`)**:
  - **Development (10)**: **`-0.64%` insns / `-0.68%` wall** (`0.9936 / 0.9932`, 10/10 insns win; `immutable 0.9776`, `js-yaml 0.9846`, `moment 0.9858`, `lodash 0.9909`, `papaparse 0.9912`).
  - **External (14)**: **`-0.71%` insns / `-0.42%` wall** (`0.9929 / 0.9958`; `controlflow-recursive 0.9678`, `bitops-3bit-bits-in-byte 0.9701`, `math-spectral-norm 0.9759`).
  - **Broad+Sentinel (13)**: **`-0.90%` insns / `-1.13%` wall** (`0.9910 / 0.9887`; `captured_read 0.9294`, `plain_function_call 0.9626`, `recursive_call_tree 0.9748`, `capturing_closure_call 0.9707`).
  - **Dispatch impact**: **byte-identical `Vm::dispatch::<false>` (`19,456 B`, `%r12`–`%r15` untouched)**.

### S12.2 — Drop-Free `pop_clean_simple` & Streamlined `load_active_from_top` (In-Place Return Path, Zero `enter_segment` Change)

- **Files**: `crates/qjs-runtime/src/bytecode/{frame_bank.rs,frame_stack.rs,vm/frame_access.rs}`.
- **Changes**:
  1. Add drop-free `FrameStorage::pop_clean_simple(&mut self) -> u32` (checking `program.is_none() && cold.is_none() && service.owner.get().is_none()` before `mem::forget(frame)`, routing non-empty headers to `#[cold] drop_header_cold`) and call it inside existing `try_fast_return_to_caller` (`frame_stack.rs:108`) without touching `vm.rs` or `enter_segment`! Covers `94.9%` of Dev (`26.39M`), `92.6%` of Ext (`17.19M`), and `100.0%` of Broad+Sent (`14.00M`) returns.
  2. Streamline `Vm::load_active_from_top()` (`frame_access.rs:1048`): fast-path no-upvalue `CLEAN_SIMPLE` callers (skipping `upv_flags` / `initialized_mutable_upvalues` branches) and outline the non-`CLEAN_SIMPLE` / modified-`written` path into `#[cold] load_active_from_top_cold`.
- **Estimated gain**: Dev **`-0.4% to -0.8%`**, External **`-0.3% to -0.6%`**, Broad+Sentinel **`-0.8% to -1.5%`** (call/closure cases).
- **Guard**: must preserve all 4 callee-saved registers (`%r12`–`%r15`) in `Vm::dispatch::<false>` (proxy gate §4); if inlining `pop_clean_simple` into `try_fast_return_to_caller` perturbs `Vm::dispatch::<false>` residency, stop and repair or drop S12.2 cleanly.

### S12.3 — Out-of-Line Captured-Cell & `GlobalBindingCache` Streamlining (C4b + `try_captured_cell_load`)

- **Files**: `crates/qjs-runtime/src/bytecode/{vm/inline_data.rs,global_binding_cache.rs}`, `crates/qjs-runtime/src/binding/cell.rs`.
- **Changes** (all strictly outside `Vm::dispatch`, zero `vm.rs` / `try_binary_miss` edits):
  1. **Widen `try_captured_cell_load` (`#5` Dev symbol, `1.38%` pooled) / `try_captured_cell_load_slow` (`2,128 B`)**: allow non-`CLEAN_SIMPLE` `FAST_CAPTURED_CELLS` frames (e.g. `> 32` locals in `diff/compare` `6.99M` and `papaparse` `1.56M`) to load directly from `owner.upvalues[fast_received_index[slot]]` without falling into `#[cold] try_captured_cell_load_cold` (`1,680 B`), and outline `BindingState::LazyArguments` materialization in `BindingCell::copy_value_into` to `#[cold]`.
  2. **`GlobalBindingCache` (`#10` Dev symbol `try_fast_global_op` `0.85%`, `44.6%` `bitops-bitwise-and`, `30.2%` `math-partial-sums`, `172.94M` `RealmCell` loads / `0` `fast_layout_id` hits)**: outline `fast_layout_id` probes to `#[cold] #[inline(never)]` (preserving `global_binding_cache_fast_layout_and_dictionary_cold_paths_are_both_live`) and avoid `GlobalBindingCache`'s `RefCell::borrow()` on repeated `RealmCell` loads by separating the cached `RealmCell` entry behind a single-check load helper / slimming `try_fast_global_op` (`12,080 B → ~7–8 KiB`).
- **Estimated gain**: Dev **`-0.5% to -1.0%`** (`diff`, `papaparse`, `moment`, `lodash`, `immutable`), External **`-0.8% to -1.5%`** (`imaging-gaussian-blur`, `bitops-bitwise-and`, `math-partial-sums`, `audio-oscillator`, `imaging-darkroom`), Broad+Sentinel **`-0.3% to -0.8%`** (`captured_read`, `top_level_function_call`).

### S12.4 — Out-of-Line Named-Property IC Streamlining (`#1` Dev Excess Bucket)

- **Files**: `crates/qjs-runtime/src/bytecode/{vm/inline_props.rs,named_property_cache/mod.rs,named_property_cache/*.rs}`.
- **Changes** (all strictly inside `#[inline(never)]` property-IC helpers outside `Vm::dispatch`, covering `4.04%` Dev pooled self time across `#7`/`#8`/`#9`/`#15`):
  1. `inline_props::try_fast_get_named_same_reg` (`0.70%` Dev, `6.0%` `matter-js`) and `try_fast_get_method_named` (`1.20%` Dev, `3.1%` `js-yaml`): check the monomorphic own-shared `ObjectRef` layout-ID slot hit directly before entering the polymorphic/prototype `fast_get_named_hot_into` / `fast_get_named_method_into` ladder.
  2. `inline_props::try_fast_set_named` (`1.12%` Dev, `4.6%` `matter-js`, `3,984 B`): fast-path monomorphic same-shape own-data overwrites (`site.fast_layout_id == obj.layout_id`) before decoding captured-local / transition / prototype-setter paths (`#[cold]`).
  3. `CacheData::get_slow_into` (`1.02%` Dev, `3.0%` `diff`): split the 2–4 entry polymorphic linear hit loop from megamorphic/dictionary/prototype-chain fallback (`#[cold]`).
- **Estimated gain**: Dev **`-0.8% to -1.5%`** (`matter-js`, `js-yaml`, `diff`, `moment`, `graphlib`, `meriyah`), External **`-0.3% to -0.7%`** (`hash-map`, `3d-raytrace`, `imaging-desaturate`), Broad+Sentinel **`-0.5% to -1.2%`** (`property_read`, `property_write`, `method_call`, `prototype_method_call`, `heterogeneous_property_read`).

### Summary of Expected Stage 12 Value

| Sub-Step | `Vm::dispatch` Risk | Dev (10) | External (45) | Broad+Sent (31) | Evidence Basis |
|---|---|---:|---:|---:|---|
| **S12.0** S11V Housekeeping | None (`0 B`) | `0.0%` | `0.0%` | `0.0%` | Review follow-ups |
| **S12.1** C4a Contiguous Param + `CallLocal` | **None (`0 B`, byte-identical)** | **`-0.68%`** | **`-0.42%`** | **`-1.13%`** | **Measured** (`def8acb9`, 9p iMac) |
| **S12.2** `pop_clean_simple` + `load_active_from_top` | Low (verified by §4 gate) | `-0.4% to -0.8%` | `-0.3% to -0.6%` | `-0.8% to -1.5%` | `57.6M` eligible returns |
| **S12.3** Captured-Cell + `GlobalBindingCache` | **None** (OOL helpers) | `-0.5% to -1.0%` | `-0.8% to -1.5%` | `-0.3% to -0.8%` | `27M` captures, `173M` `RealmCell` |
| **S12.4** OOL Named-Property IC | **None** (OOL helpers) | `-0.8% to -1.5%` | `-0.3% to -0.7%` | `-0.5% to -1.2%` | `4.04%` Dev self (`#7/#8/#9/#15`) |
| **Cumulative Stage 12 Target** | **Zero dispatch eviction** | **`-2.3% to -4.0%`** | **`-2.1% to -3.2%`** | **`-2.5% to -4.5%`** | Portfolio **`-2.3% to -3.8%`** |

---

## 3. Correctness Plan

No correctness waiver or silent fallback; all new runtime code in S12.1–S12.4 is 100% safe Rust (S12.0 touches existing `unchecked.rs` only for the review follow-ups):
1. **Per sub-step**: `./scripts/check-touched.sh --staged --explain`, focused unit tests (`unchecked_tests` including all 4 flag-dependent operand cases for S12.0; `direct_leaf` + non-contiguous fallback tests for S12.1; `frame_stack` + construct/throw/unwind/GC-drop tests for S12.2; `global_binding_cache` incl. `fast_layout_id` + dictionary-mode + TDZ/eval/delete tests and captured-cell `> 32`-local tests for S12.3; IC monomorphic/polymorphic/prototype/setter/proxy/dictionary invalidation tests for S12.4).
2. **Miri & ASan (after S12.0 and before preview)**: Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked`; ASan release `./scripts/compare-qjs.sh` (`349/349`).
3. **Debug binding/poisoning stress & recursion depth**: dual debug stress (`QJS_BINDING_DEBUG_FORCE=1` / poisoning), debug callback depths (`forEach/map/reduce/yield_star >= 6db75ce4` [`1195/1158/1167/490`]), release `./scripts/compare-qjs.sh` (`349/349`), full `./scripts/check.sh`.
4. **Before formal acceptance**: complete configured Test262 `--exact --all` comparison with zero gaps / zero lost passes and no new exclusions.

---

## 4. x86_64 Codegen Proxy Gates (Stop for Lead Decision, Not Automatic Kill)

Measured via `./scripts/dispatch-size-report.sh` and `objdump` on the iMac canonical x86_64 release binary after each sub-step:
- `Vm::dispatch::<false>` total span `<= 21,504 B` (baseline `6db75ce4`: `19,456 B`; S12.1/S12.3/S12.4 target `<= 19,456 B`).
- **4-register callee-saved residency**: `pc`, `regs_ptr`, `code_ptr`, and `inst_ptr` all remain in callee-saved registers (`%r12`–`%r15` / `%rbx`) with zero eviction to caller-saved registers (`%rsi`, `%r10`, `%r11`).
- `prologue_subq <= 360 B` (baseline `344 B`), `(%rbp)` refs `<= 540` (baseline `524`), hot `panic_bounds_check == 0` (total `<= 12`).
- Debug `Vm::dispatch::<false>` / `<true>` stack frames `<= 2,368 B` (`6db75ce4`: `2,192 B` / `2,176 B`).

A failed proxy gate stops that sub-step for diagnosis / repair or a lead decision rather than triggering an automatic stage kill.

---

## 5. Stage Contract, Attempt Budget, and Kill Criteria

- **Stage acceptance contract** (against `main` `6db75ce4`):
  - **3-block preview** (before formal): Development, External, Broad+Sentinel, and 86-case Portfolio **all `< 1.000`** with `3/3` valid blocks and zero measurement issues.
  - **Formal 30-block + held-out** (run by the lead): Development, External, Broad+Sentinel, 86-case Portfolio, and held-out geomean **all `< 1.000`** under the formal precision/health protocol; report cumulative QuickJS-NG ratios and RSS.
- **Attempt budget**: **one implementation pass plus at most one repair round per sub-step** (S12.0–S12.4), gated on a 9-pair iMac screen vs the prior sub-step (or `6db75ce4` for S12.1).
- **Sub-step revert / kill criteria**:
  - Any sub-step (S12.1–S12.4) that fails to improve instructions on its target lane or regresses Development wall after its single repair round is **reverted immediately** before proceeding to the next sub-step (no cumulative masking of a losing sub-step).
  - If the 3-block preview of the combined retained sub-steps misses `< 1.000` on any of the four aggregates (Development, External, Broad+Sentinel, 86-case Portfolio), execute one stage-level diagnosis/repair or revert the offending sub-step; if still failing, execute fallback exit retaining only S12.0 housekeeping and verified winning sub-steps (or source-revert to `6db75ce4`). Never retain dual execution paths.

---

## 6. Lead Amendments (Approved 2026-12-07)

Recorded prior to the first runtime commit per `brief-stage12-go.md`:

1. **Order by risk**: execute in order **S12.0 → S12.1 → S12.4 → S12.3 → S12.2** so S12.2 (the only sub-step near `Vm::dispatch::<false>` residency) goes last and can be dropped cleanly if its gate fails after one repair round.
2. **Stricter dispatch codegen gate**: for S12.0, S12.1, S12.3, and S12.4, `Vm::dispatch::<false>` hot body must be byte-identical to the previous sub-step (or within `±64 B` with all four pointers in `%r12`–`%r15` and `(%rbp)` refs within `+4` if a shared type layout changes, e.g. `insts: Rc<[RegInst]>` in S12.0). Report `ASM_SUMMARY` for every sub-step.
3. **Layout-noise discipline**: judge sub-steps by lane geomeans (instructions first, wall second) of the 9-pair 40-case screen vs the previous sub-step, never on a single alignment-sensitive microbenchmark. Keep a sub-step if its target lane improves in instructions and no lane's wall geomean exceeds `1.003`; otherwise one repair round, then `git revert` (no history rewrite) and proceed.
4. **S12.4 evidence first**: before editing property ICs, record per-site hit breakdowns on all 10 Development cases for `try_fast_get_named_same_reg`, `try_fast_get_method_named`, `try_fast_set_named`, and `CacheData::get_slow_into` (monomorphic own-data, polymorphic 2–4, prototype, megamorphic/dictionary, and pre-hit checks); implement only branches with measured avoidable work and report dropped branches.
5. **S12.3**: keep `fast_layout_id` outlining only as part of the `RealmCell` single-borrow change, not as a standalone claim.
6. **`other` bucket**: do not add a sub-step; break down the `+1,211 ms` Development `other` bucket by top 8 symbols and carrying cases in the final report for Stage 13.
