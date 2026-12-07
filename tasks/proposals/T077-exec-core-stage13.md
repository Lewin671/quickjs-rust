# T077 Execution-Core Stage 13 Frozen Proposal: `diff` Fix, Avoidable `other`-Bucket Wins, Call-Path Streamlining, and Dispatch Register-Budget Unlock (+ Housekeeping)

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) and [Stage 13 fresh attribution](../diagnostics/T077-stage13-attribution/README.md) ([summary.json](../diagnostics/T077-stage13-attribution/summary.json)). **Analysis and frozen proposal only; zero runtime code exists on this branch.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every figure, screen, gate, and projection below uses **retired instructions and wall time only**. **Held-out was never read, listed, run, profiled, or used for scope selection.**

---

## 1. Frozen Source Base, Architectural Principle, and Exclusions

- **Frozen source base (`main` HEAD)**: `3dd30fe9c23092b13866df2ad0986df66ef19601` (`3dd30fe9`, post-Stage-12 merge).
- **Standing formal 30-block ratios vs QuickJS-NG** (`20261207T101827Z-t077-s12-formal-b30`): Development **`1.3756×`**, External **`0.9665×`** (faster than NG), Broad+Sentinel **`1.132×`**, 86-case Portfolio **`1.066×`**.
- **Two structural insights from Part A governing Stage 13**:
  1. **Zero-dispatch-risk OOL wins first (S13.0 → S13.1 → S13.2)**: Part A identified four concrete, high-count avoidable overheads strictly outside `Vm::dispatch` (`diff/compare` `warm_captured_cell` `+104M–+161M` insns; `matter-js` `1.88M` `slot 64..127` `GetPropNamed` segment misses; `moment` `1.49M` `fn == null` `eval_binary_without_env` misses + `2.07M` `Function` `GetPropNamed` misses; `9.62M` out-of-line `classify_borrowed_callee::call_once` + `5.18M` `READONLY_UPVALUES` `clean_upvalue_meta` `sret` calls; `9.25M` `#[cold]` `strict_eq_distinct_heap_cold` where `61.9%` reject on kind/length). Landing these first preserves byte-identical `Vm::dispatch::<false>` codegen.
  2. **Planned register-budget unlock (S13.3 → S13.4)**: Converting `Pc<'s>` from `usize` index to `*const RegInst` pointer in `unchecked.rs` (measured in `20261207T123220Z-t077-s13-exp-regbudget`, `26c9fc0b`) frees `code_ptr` from the fetch loop, cuts `(%rbp)` stack spills by `-26` (`524 → 498`), shrinks `Vm::dispatch::<false>` by `-96 B`, wins all 3 measured lanes outright (`Dev 0.9964i/0.9905w`, `Ext8 0.9924i/0.9942w`, `BS10 0.9979i/0.9856w`), and **unblocks Stage 12's reverted S12.2** (`#[inline(never)] try_fast_return_to_caller` + drop-free `pop_clean_simple`, shrinking `Vm::dispatch` by `~2.4 KiB` and eliminating the unconditional `drop_in_place<Option<Box<ColdFrame>>>` call on `57.6M` returns).
- **Explicit exclusions (deferred to Stage 14 or rejected)**:
  - **Structural call-frame redesign (`~480` insns/call vs NG)**: Part A.1 proved empty call+return is `923.5` Rust insns vs `310.3` NG insns (`+613.2` insns/call), of which `~480` insns come from 136 B `ActiveFrameCache` flush/reload, 2× `'frame` segment entry/exit (`FrameMeta` 25 stack stores × 2), 64 B `FrameHeader` push/pop, and `Rc<Function>` clone/drop. S13.2 + S13.4 trim `~100–130` insns/call cleanly; lifting the remaining `~480` insn structural ceiling (caller-borrowed callee, light call frame, in-segment call/return) belongs to a dedicated Stage 14 architectural proposal.
  - **`Rc<[RegInst]>` (old S12.0)**: rejected; `Box<[RegInst]>` keeps `noalias`/direct-ptr in `enter_segment`, and S13.0 removes the double copy in `clone_with_fresh_domain_state` while keeping `Box<[RegInst]>`.
  - **`GeneralPool::put_cold` / `ColdFrame` widening (`0.28%` Dev self time)** and **`FastReturn` across `enter_segment`**: deferred to Stage 14 (keep Stage 13 focused and cleanly falsifiable).

---

## 2. Sub-Steps, Scope, and Measured / Estimated Gains

Execute strictly in risk order **S13.0 → S13.1 → S13.2 → S13.3 → S13.4** so every zero-dispatch-risk win lands and is verified before the planned register-budget change (S13.3) and unblocked return outlining (S13.4).

### S13.0 — Housekeeping: S11V Follow-Ups (Without `Rc<[RegInst]>`) & `FAST_CAPTURED_CELLS` Enforcement

- **Files**: `crates/qjs-runtime/src/bytecode/{vm/unchecked.rs,vm/unchecked_tests.rs,vm.rs,linked_code.rs,vm_frame_init.rs}`, `crates/qjs-runtime/src/context/activation_borrow.rs`, `crates/qjs-runtime/src/bytecode/vm/inline_data_tests.rs`.
- **Changes**:
  1. Split `SegmentTag::OutOfBounds` into `SegmentTag::PcOutOfBounds` (`2`) and `SegmentTag::RegsTooShort` (`3`) (`#[repr(u8)]`), outlining `RuntimeError` formatting in `vm.rs` to `#[cold] #[inline(never)] fn segment_oob_error(tag: SegmentTag) -> RuntimeError` so `Vm::dispatch::<false>` hot body stays **byte-identical**.
  2. Eliminate the double copy of `insts` in `LinkedCode::clone_with_fresh_domain_state` (`linked_code.rs:576`) **without `Rc<[RegInst]>`**: construct `RegCode` directly from `self.reg_code`'s fields using `self.reg_code.insts.clone_with_fresh_caches()` once instead of calling `self.clone()` first, keeping `VerifiedInsts::insts: Box<[RegInst]>`.
  3. Add runtime unit tests in `unchecked_tests.rs` exercising all 4 flag-dependent operand cases (`FieldKind::RegIfBIsNoReg`, `FieldKind::RegIfUpdateProducesValue`, `FieldKind::RegIfSetObjNotLocal`, `FieldKind::RegIfSetKeyNotLocal` — both flag-active valid/invalid and flag-inactive ignored) plus a `#[test]` evaluating the `op_spec` const invariants.
  4. Enforce the `FAST_CAPTURED_CELLS` invariant structurally (Stage 12 independent review note): clear `storage.frames[*idx].flags &= !FAST_CAPTURED_CELLS` inside `ActivationBorrow::ensure_mut` whenever `service.owner` is materialized (immutable `ActivationBorrow::ensure` cannot mutate `ActivationContext.scopes`, which has no interior mutability), enforce `!bytecode.has_dynamic_scope_tree() && !bytecode.contains_direct_eval()` when setting `FAST_CAPTURED_CELLS` on cold direct-leaf frames in `vm_frame_init.rs`, and add a unit test proving `ActivationBorrow::ensure_mut` clears `FAST_CAPTURED_CELLS`.
- **Expected gain**: neutral (`0.0%`, `0 B` change to `Vm::dispatch::<false>` hot body).

### S13.1 — `diff/compare` Fix + Avoidable `other`-Bucket Quick Wins (OOL, Zero Dispatch Risk)

- **Files**: `crates/qjs-runtime/src/bytecode/vm/{inline_data.rs,inline_props.rs}`, `crates/qjs-runtime/src/operations.rs`, `crates/qjs-runtime/src/value/repr/packed.rs`.
- **Changes** (all strictly outside `Vm::dispatch`, zero `vm.rs` edits):
  1. **Fix `diff/compare` (`1.013` formal loss; proven `+104M–+161M` insns from `warm_captured_cell`)**: stop re-checking `FAST_CAPTURED_CELLS` inside `try_captured_cell_load_slow` (already tested in `try_captured_cell_load`), and check `meta.indexed_cell_slots()` **only on the fallback branch** when `active.has_binding_scope() || meta.bytecode.contains_direct_eval() || !meta.scope_cursor_is_none()` is true (skipping `6.96M` cold-frame pointer chases on `diff/compare` where line 380 already returns `local_upvalue_cell(slot)`). Also shrink `try_binary_slow` (`4,672 → ~3,800 B`) by keeping the `indexed_cell_slots` fallback out of the hot inline path.
  2. **Eliminate `matter-js`'s `1.88M` `GetPropNamed` segment misses (`13.8%` of Dev `handle_segment_miss` + `34.6%` of `NamedTarget::load_matched_data`)**: in `#[inline(never)] try_fast_get_named_captured_local` (`inline_props.rs:92`), handle authoritative local slots `64..127` (`slot >= 64 && slot < 128 && (active.fast_read_locals & (1_u128 << slot)) != 0`) directly via `fast_get_named_hot_into` without falling into `with_captured_local_ref -> handle_segment_miss`.
  3. **Eliminate `moment`'s `1.49M` `fn == null` misses in `eval_binary_without_env` (`11.1%` of Dev `eval_binary_without_env`)**: handle `(ValueView::Function(_), Null | Undefined)` and `(Null | Undefined, ValueView::Function(_))` directly via `crate::html_dda::is_html_dda(...)` (read-only, zero `env` needed).
  4. **Fast-reject `strict_eq_distinct_heap_cold` (`9.25M` Dev calls, `54.6%` `String:ne_diff_len` + `7.3%` non-String)**: remove `#[cold]` (keep `#[inline(never)]` so `Vm::dispatch` stays byte-identical), reject `left_kind != HeapKind::String || right_kind != HeapKind::String` (routing `BigInt` to `#[cold]`), and compare `len_units()` before comparing bytes.
- **Estimated gain**: Dev **`-1.0% to -1.8%`** (`diff/compare -1.5% to -2.5%`, `matter-js -1.5% to -2.5%`, `moment -1.0% to -1.8%`, `papaparse -0.5%`), External **`-0.2% to -0.5%`**, Broad+Sentinel **`0.0% to -0.3%`**.

### S13.2 — Out-of-Line Call-Path & Function-Target Property Streamlining (Zero Dispatch Risk)

- **Files**: `crates/qjs-runtime/src/bytecode/{vm_call_fast.rs,vm_frame_init.rs,vm/inline_props.rs,named_property_cache.rs}`, `crates/qjs-runtime/src/binding/cell.rs`.
- **Changes** (all strictly outside `Vm::dispatch`, zero `vm.rs` edits):
  1. **Inline `classify_borrowed_callee` (`9.62M` Dev calls, `64.6 ms` / `0.40%` Dev)**: eliminate the out-of-line `<classify_borrowed_callee as FnOnce>::call_once` (`224 B`, `72` insns) invocation in `classify_borrowed_received_upvalue` (`vm_call_fast.rs:281`) and `handle_call_global` (`vm_call_fast.rs:388`) via a dedicated `#[cfg_attr(not(debug_assertions), inline(always))]` borrowed-callee helper.
  2. **Inline `READONLY_UPVALUES` (`k3`) metadata in `install_clean_direct_leaf_active` (`5.18M` Dev calls, `53.9%` of borrowed-callee calls + `capturing_closure_call` + `captured_read`)**: compute `(ims = 0, rbs = func.realm_upvalue_slots & tpl.received_upvalue_mask, flags = READONLY_UPVALUES | FAST_CAPTURED_CELLS)` inline instead of calling out-of-line `clean_upvalue_meta` (48 B `sret` return, `~55–65` insns/call).
  3. **Fast-path `ValueView::Function` monomorphic own-data reads (`2.93M` Dev `NamedTarget::load_matched_data` calls, `53.9%`, `moment 2.07M`)**: handle `ValueView::Function` inside `#[inline(never)]` `fast_get_named_hot_into` / `get_hot_own_shared_into` (outside `Vm::dispatch`) so `fn.prop` reads stay in-segment instead of bouncing through `handle_segment_miss -> op_get_prop_named -> CacheData::cached`.
- **Estimated gain**: Dev **`-0.8% to -1.5%`** (`moment`, `lodash`, `js-yaml`, `immutable`), External **`-0.2% to -0.5%`**, Broad+Sentinel **`-1.0% to -2.0%`** (`captured_read -4% to -6%`, `capturing_closure_call -3% to -5%`).

### S13.3 — Planned Register-Budget Unlock: Pointer `Pc<'s>` (`*const RegInst`) in `Vm::dispatch` (Measured)

- **Files**: `crates/qjs-runtime/src/bytecode/vm/{unchecked.rs,unchecked_tests.rs}`, `crates/qjs-runtime/src/bytecode/vm.rs`.
- **Changes**:
  1. Convert `Pc<'s>` and `AfterPc<'s>` from `usize` index to verified `*const RegInst` pointer (`code.base.add(pc)`), freeing `code_ptr` from the `'dispatch` fetch loop and computing `offset_from(code.base)` only at segment exit (`SegmentExit::Interrupt` / `SegmentExit::Miss`).
  2. In the implementation pass, also evaluate collapsing `raw = after_pc.sub(1)` to free `%r15` (second spare callee-saved register) if Miri + x86_64 codegen confirm strictly fewer spills and equal or better instructions than `26c9fc0b`; otherwise keep the exact measured `26c9fc0b` representation.
- **Measured gain (`20261207T123220Z-t077-s13-exp-regbudget`, `26c9fc0b` vs `3dd30fe9`, 5 pairs)**:
  - **Development (10)**: **`-0.36%` insns / `-0.95%` wall** (`0.9964 / 0.9905`, `9/10` insns win).
  - **External (8)**: **`-0.76%` insns / `-0.58%` wall** (`0.9924 / 0.9942`, `math-partial-sums 0.9677i`).
  - **Broad+Sentinel (10)**: **`-0.21%` insns / `-1.44%` wall** (`0.9979 / 0.9856`).
  - **Dispatch codegen**: `span 19,360 B` (`-96 B`), `(%rbp)` refs `498` (`-26` spills), `code_ptr` freed from fetch loop.

### S13.4 — Unblocked Call/Return Win: Out-of-Line `try_fast_return_to_caller` + Drop-Free `pop_clean_simple` + Streamlined `load_active_from_top`

- **Files**: `crates/qjs-runtime/src/bytecode/{frame_bank.rs,frame_stack.rs,vm/frame_access.rs,vm.rs}`.
- **Changes** (unblocked by S13.3's freed callee-saved register):
  1. Mark `try_fast_return_to_caller` `#[inline(never)]` (shrinking `Vm::dispatch::<false>` by `~2.4 KiB` and cutting `pbc` from `12 → 2`).
  2. Add drop-free `FrameStorage::pop_clean_simple(&mut self) -> u32` (checking `program.is_none() && cold.is_none() && service.owner.get().is_none()` in-place on `&FrameHeader` before `set_len(top)` — eliminating both the 64 B `FrameHeader` stack copy and the unconditional `callq drop_in_place<Option<Box<ColdFrame>>>` on **100% of `CLEAN_SIMPLE` returns**: `26.39M` Dev, `17.19M` Ext, `14.00M` Broad+Sent; routing non-empty headers to `#[cold] pop_header_cold`).
  3. Streamline `load_active_from_top()`: fast-path no-upvalue `CLEAN_SIMPLE` callers (skipping `upv_flags` / `initialized_mutable_upvalues` checks) and keep dynamic/cold restores `#[cold]`.
- **Estimated gain**: Dev **`-0.5% to -1.0%`** (`lodash`, `moment`, `immutable`, `graphlib`, `diff`), External **`-0.4% to -0.8%`** (`controlflow-recursive`, `hash-map`, `cdjs`), Broad+Sentinel **`-1.5% to -3.0%`** (`plain_function_call`, `method_call`, `capturing_closure_call`, `recursive_call_tree`).

### Summary of Expected Stage 13 Value

| Sub-Step | `Vm::dispatch` Risk | Dev (10) | External (45) | Broad+Sent (31) | Evidence Basis |
|---|---|---:|---:|---:|---|
| **S13.0** Housekeeping (S11V + `FAST_CAPTURED_CELLS`) | None (`0 B`) | `0.0%` | `0.0%` | `0.0%` | Review follow-ups |
| **S13.1** `diff` Fix + `other` Quick Wins | **None (`0 B`, byte-identical)** | `-1.0% to -1.8%` | `-0.2% to -0.5%` | `0.0% to -0.3%` | Bisect `+104M`, `1.88M` + `1.49M` + `5.72M` |
| **S13.2** OOL Call & `Function` Prop Fast Path | **None (`0 B`, byte-identical)** | `-0.8% to -1.5%` | `-0.2% to -0.5%` | `-1.0% to -2.0%` | `9.62M` + `5.18M` + `2.93M` Dev hits |
| **S13.3** Pointer `Pc<'s>` Register Unlock | Planned (dedicated gate) | **`-0.36%i / -0.95%w`** | **`-0.76%i / -0.58%w`** | **`-0.21%i / -1.44%w`** | **Measured** (`26c9fc0b`, 5p iMac) |
| **S13.4** OOL `try_fast_return` + `pop_clean_simple` | Low after S13.3 (dedicated gate) | `-0.5% to -1.0%` | `-0.4% to -0.8%` | `-1.5% to -3.0%` | `57.6M` returns (`-2.4 KiB` dispatch) |
| **Cumulative Stage 13 Target** | **Zero eviction** | **`-2.6% to -4.8%`** | **`-1.5% to -2.6%`** | **`-2.7% to -5.5%`** | Portfolio **`-2.2% to -4.0%`** (Dev `~1.31–1.34×` NG) |

---

## 3. Correctness Plan

No correctness waiver or silent fallback; only S13.0 and S13.3 touch existing `unsafe` in `bytecode/vm/unchecked.rs` (S13.1, S13.2, and S13.4 are 100% safe Rust except `pop_clean_simple`'s drop-free `mem::forget` pattern, or safe `pop()` + `mem::forget` with zero new `unsafe`):
1. **Per sub-step**: `./scripts/check-touched.sh --staged --explain` plus focused unit tests:
   - S13.0: all 4 flag-dependent operand verifier tests + `op_spec` const-invariant test + `ActivationBorrow::ensure_mut` clears `FAST_CAPTURED_CELLS` test + `clone_with_fresh_domain_state` test.
   - S13.1: `diff`-shape non-`FAST_CAPTURED_CELLS` captured-cell + `indexed_cell_slots` tests; `> 64`-local `GetPropNamed` tests; Annex B `IsHTMLDDA == null/undefined` + ordinary `function == null` tests; `strict_eq` distinct-string/BigInt/object tests.
   - S13.2: borrowed-callee global/upvalue tests; `READONLY_UPVALUES` closure + realm-upvalue tests; `Function` own-property IC add/delete/transition/prototype invalidation tests.
   - S13.3: all `unchecked_tests` + segment-reallocation / jump / interrupt / OOB tests + **Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`)** on `bytecode::vm::unchecked` (strict provenance + pointer-`Pc` offset bounds!).
   - S13.4: `frame_stack` construct / throw / unwind / GC-drop / `ColdFrame` / materialized-owner tests.
2. **Pre-preview full verification**: Miri on `bytecode::vm::unchecked`, ASan release `./scripts/compare-qjs.sh` (`349/349`), dual debug binding/poisoning stress (`QJS_BINDING_DEBUG_FORCE=1`), debug callback recursion depths (`forEach/map/reduce/yield_star >= 3dd30fe9`), release `./scripts/compare-qjs.sh` (`349/349`), full `./scripts/check.sh`.
3. **Before formal acceptance**: complete configured Test262 `--exact --all` comparison with zero gaps / zero lost passes and no new exclusions.

---

## 4. x86_64 Codegen Proxy Gates (Stop for Repair or Lead Decision)

Measured via `objdump` on the iMac canonical x86_64 release binary after each sub-step (`ASM_SUMMARY` reported for every sub-step):
- **S13.0, S13.1, S13.2 (Stage 12 Amendment 2 rule)**: `Vm::dispatch::<false>` hot body must be **byte-identical** to `3dd30fe9` (`span = 19,456 B`, `insns = 4,455`, `subq = 344 B`, `rbp = 524`, `pbc = 12`, `pc=%r12`, `regs_ptr=%r13`, `code_ptr=%r14`, `inst_ptr=%r15`).
- **S13.3 (dedicated register-budget gate)**:
  - `Vm::dispatch::<false>` `span <= 19,600 B` (measured `26c9fc0b`: `19,360 B`), `subq <= 344 B`, `(%rbp)` refs `<= 510` (measured `498`, `<= -14` vs `524`), hot `panic_bounds_check == 0` (total `<= 12`);
  - `regs_ptr` and `pc`/`inst_ptr` strictly in callee-saved `%r12`–`%r15` (zero caller-saved eviction to `%rsi`/`%r10`/`%r11`), and `code_ptr` removed from the fetch loop.
- **S13.4 (dedicated unblocked-return gate)**:
  - `Vm::dispatch::<false>` `span <= 18,000 B` (shrinking by `~2.4 KiB` vs S13.3), `subq <= 344 B`, `(%rbp)` refs `<= 498` (no spill increase vs S13.3), hot `panic_bounds_check == 0` (total `<= 4`);
  - `regs_ptr` and `pc`/`inst_ptr` strictly in callee-saved `%r12`–`%r15` (ZERO eviction to `%r11`/`%r10`/`%rsi`).
- **Debug stack-frame gate**: debug `Vm::dispatch::<false>` / `<true>` stack frames `<= 2,368 B`.

---

## 5. Stage Contract, Attempt Budget, and Kill Criteria

- **Stage acceptance contract** (against `main` `3dd30fe9`):
  - **3-block preview** (before formal): Development, External, Broad+Sentinel, and 86-case Portfolio **all `< 1.000`** with `3/3` valid blocks and zero measurement issues (and `diff/compare < 1.000` recovering Stage 12's lone Dev loss).
  - **Formal 30-block + held-out** (run by the lead): Development, External, Broad+Sentinel, 86-case Portfolio, and held-out geomean **all `< 1.000`** under the formal precision/health protocol; report cumulative QuickJS-NG ratios and RSS.
- **Attempt budget**: **one implementation pass plus at most one repair round per sub-step** (S13.0–S13.4), gated on a 9-pair 40-case iMac screen vs the prior sub-step (with Amendment 3 layout-noise discipline: judge by lane geomeans, instructions first, wall second; keep if target lane improves instructions and no lane wall exceeds `1.003`).
- **Sub-step revert / kill criteria**:
  - Any sub-step (S13.1–S13.4) that fails its codegen gate, fails to improve instructions on its target lane, or regresses any lane wall geomean above `1.003` after its single repair round is **reverted immediately** (`git revert`, no history rewrite) before proceeding to the next sub-step.
  - If the 3-block preview of the combined retained sub-steps misses `< 1.000` on any of the four aggregates (Development, External, Broad+Sentinel, 86-case Portfolio), execute one stage-level diagnosis/repair or revert the offending sub-step; if still failing, retain only S13.0 housekeeping and verified winning sub-steps (or source-revert to `3dd30fe9`). Never retain dual execution paths.

---

## 6. Lead Amendments (Approved 2026-12-07)

Recorded prior to the first runtime commit per `brief-stage13-go.md`:

1. **Order and dependency**: execute strictly in order **S13.0 → S13.1 → S13.2 → S13.3 → S13.4**. Attempt S13.4 only if S13.3 is kept; if S13.3 is reverted, skip S13.4 and record that decision.
2. **S13.1, `diff/compare`**: fix the `warm_captured_cell` regression by removing the redundant `FAST_CAPTURED_CELLS` check and the eager `indexed_cell_slots()` probe from the hot order (or probing it only after the `local_upvalue_cell` path misses), and confirm in the S13.1 screen that Stage 12 S12.3 wins (`papaparse`, `imaging-gaussian-blur`, `captured_read`) are preserved.
3. **S13.1, `Function == null`**: preserve exact Annex B `IsHTMLDDA` semantics — the new path must still call `html_dda::is_html_dda` (or prove the value cannot be the HTMLDDA object). Run the Annex B `IsHTMLDDA` Test262 cases explicitly and name them in the report.
4. **S13.3 (`unsafe` pointer `Pc<'s>`)**: preserve branded guarantees — every pointer stays inside the verified instruction slice or one past its end, derived from the slice base with provenance intact (no integer-to-pointer round trips); recompute the segment-exit index with `offset_from` in one place checked by `debug_assert!`. Include `// SAFETY:` comments, unit tests for first/last instruction, jumps to index `0` and the last instruction, and segment exit at every exit kind. Run Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked` before the S13.3 screen; keep the change confined to `unchecked.rs` and its callers for independent review.
5. **Codegen gates**:
   - **S13.0–S13.2**: `Vm::dispatch::<false>` must be byte-identical to the previous kept sub-step.
   - **S13.3**: `span <=` base (`19,456 B`), `(%rbp)` refs `<= 510`, `regs_ptr` and `inst_ptr` callee-saved, and one callee-saved register free.
   - **S13.4**: on top of S13.3, zero callee-saved eviction and `(%rbp)` refs `<=` S13.3's `+8`. Report `ASM_SUMMARY` per sub-step.
6. **Per-sub-step decision rule**: 9-pair 40-case iMac screen against the previous kept sub-step; keep if the target lane improves in instructions and no lane's wall geomean exceeds `1.003`; otherwise one repair round, then `git revert`. Judge lanes, not single microbenchmarks.
7. **Before preview & final report**: run full `./scripts/check.sh`, release `./scripts/compare-qjs.sh`, Miri on `bytecode::vm::unchecked`, ASan release `compare-qjs`, dual debug binding/poisoning stress, debug depths (`forEach/map/reduce/yield_star >= 1195/1158/1167/490`), complete Test262 `--all --exact` once on the final head, 3-block preview vs `main` `3dd30fe9` (all 4 aggregates `< 1.000`), and final `N → 2N` per-call instruction counts for the 4 call cases; record receipts in §7 (docs commit).

---

## 7. Stage 13 Execution Receipts (2026-12-07)

- **Branch / final runtime head**: `agent/t077-exec-core-s13/agy` at `e68e9da69ab0617884af372bda625476412e7ffd` atop `main` `3dd30fe9c23092b13866df2ad0986df66ef19601` (kept: **S13.0, S13.1, S13.2, S13.3** + portable-value clippy gate `6c4f643a` + debug-depth restoration `e68e9da6`; reverted: **S13.4** in `5efc3bac`). **Held-out was never run or read.**

### 7.1 Per-Sub-Step Codegen, 9-Pair 40-Case iMac Screens, and Decisions

| Sub-step | Commit(s) | iMac Job | `Vm::dispatch::<false>` `ASM_SUMMARY` | Dev10 (`i / w`) | Ext14 (`i / w`) | Broad13 (`i / w`) | Extra3 (`i / w`) | Decision |
|---|---|---|---|---:|---:|---:|---:|---|
| Base (`main`) | `3dd30fe9` | `20261207T155528Z-t077-s13-final-n2n-r2` | `span=19456 B, insns=4455, subq=344 B, rbp=524, pbc=12, scaled8_top=[('%r13',60),('%rcx',26),('%r15',24)]` | — | — | — | — | Base |
| S13.0 att. 1 | `141d5646` | `20261207T125813Z-t077-s130-asm` | `span=20032 B (+576), rbp=584 (+60), regs_ptr -> %rdx` (FAIL) | — | — | — | — | Repair 1 |
| **S13.0 rep. 1** | `84c8ffcc` | `20261207T130308Z-t077-s130-r1-asm` | `span=19456 B (+0), insns=4455 (+0), subq=344 B, rbp=524 (+0), pbc=12 (+0), structurally_identical=True` | — (ASM gate) | — | — | — | **KEEP** |
| **S13.1** | `4c9f8fe0` | `20261207T131454Z-t077-s131-screen` | `span=19456 B (+0), insns=4455 (+0), rbp=524 (+0), pbc=12 (+0), structurally_identical=True` | `0.9937 / 0.9925` | `0.9993 / 1.0012` | `0.9982 / 1.0008` | `0.9990 / 0.9963` | **KEEP** |
| **S13.2** | `b7846fd7` | `20261207T133803Z-t077-s132-screen` | `span=19456 B (+0), insns=4455 (+0), rbp=524 (+0), pbc=12 (+0), structurally_identical=True` | `0.9925 / 0.9896` | `0.9928 / 0.9868` | `0.9911 / 0.9885` | `0.9898 / 0.9897` | **KEEP** |
| **S13.3** | `e81d83b8` | `20261207T140552Z-t077-s133-screen` | `span=19360 B (-96), insns=4500 (+45), subq=344 B, rbp=498 (-26), pbc=12 (+0), scaled8_top=[('%r14',43),('%r15',26),('%r13',25)], step12=[('%r12',1)]` | `0.9966 / 0.9957` | `0.9924 / 0.9979` | `0.9976 / 0.9968` | `0.9973 / 0.9907` | **KEEP** |
| S13.4 att. 1 | `97e77eed` | `20261207T142436Z-t077-s134-screen` (cancelled after Dev10) | `span=16992 B (-2368), insns=4063, rbp=440 (-58), pbc=2, scaled8_top=[('%r11',134)]` (**FAIL**: `regs_ptr` evicted to caller-saved `%r11`) | `1.0039 / 1.0102` | — | — | — | Repair 1 |
| S13.4 rep. 1 | `540e5b17` | `20261207T143311Z-t077-s134-r1-screen` (cancelled after Dev10) | `span=19200 B (-160), insns=4544, subq=360 B, rbp=471 (-27), pbc=11, scaled8_top=[('%r11',134)]` (**FAIL**: `regs_ptr` still evicted to `%r11`) | `0.9944 / 1.0038` | — | — | — | **REVERT** (`5efc3bac`) |
| **Final head** | `e68e9da6` | `20261207T155528Z-t077-s13-final-n2n-r2` | `span=19360 B (-96 vs 3dd30fe9), insns=4500, subq=344 B, rbp=498 (-26), pbc=12, scaled8_top=[('%r14',43),('%r15',26),('%r13',25)], step12=[('%r12',1)]` | See §7.3 | See §7.3 | See §7.3 | See §7.3 | **PREVIEW PASS** |

- **Amendment 2 confirmation (S13.1 screen `20261207T131454Z-t077-s131-screen`)**: `development/diff/compare` improved (`0.9946i`), `matter-js/simulate` `0.9673i / 0.9632w`, `moment/dates` `0.9820i / 0.9844w`, and Stage 12 S12.3 wins stayed intact and improved further (`papaparse/csv` `0.9984i`, `imaging-gaussian-blur` `0.9970i`, `broad/captured_read` `0.9961i`).
- **Amendment 3 Annex B `IsHTMLDDA` explicit Test262 verification (18/18 PASS)**:
  - `test/annexB/built-ins/Object/is/emulates-undefined.js`
  - `test/annexB/language/expressions/equals/emulates-undefined.js`
  - `test/annexB/language/expressions/does-not-equals/emulates-undefined.js`
  - `test/annexB/language/expressions/strict-equals/emulates-undefined.js`
  - `test/annexB/language/expressions/strict-does-not-equals/emulates-undefined.js`
  - `test/annexB/language/expressions/coalesce/emulates-undefined.js`
  - `test/annexB/language/expressions/conditional/emulates-undefined.js`
  - `test/annexB/language/expressions/logical-and/emulates-undefined.js`
  - `test/annexB/language/expressions/logical-or/emulates-undefined.js`
  - `test/annexB/language/expressions/logical-not/emulates-undefined.js`
  - `test/annexB/language/expressions/logical-assignment/emulates-undefined-{and,coalesce,or}.js`
  - `test/annexB/language/expressions/typeof/emulates-undefined.js`
  - `test/annexB/language/expressions/assignment/dstr/{array,object}-pattern-emulates-undefined.js`
  - `test/annexB/language/expressions/yield/star-iterable-{return,throw}-emulates-undefined-throws-when-called.js`

### 7.2 Pre-Preview Verification Gates (All Run on Final Head `e68e9da6`)

1. **`./scripts/check.sh`**: PASS (`fmt`, `clippy` default/`agents`/`perf-counters`/`portable-value`, `check-file-size`, `check-context`, all workspace unit & integration tests `2,446/2,446`, Test262 curated subset).
2. **Release `./scripts/compare-qjs.sh`**: PASS (`349/349` exact parity with QuickJS-NG).
3. **Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked`**: PASS (`11/11`, including `pointer_pc_handles_boundary_fetches_jumps_and_all_segment_exits`; also verified prior to the S13.3 screen on `e81d83b8`).
4. **ASan release `./scripts/compare-qjs.sh`** (`RUSTFLAGS="-Zsanitizer=address" cargo +nightly build --release --target aarch64-apple-darwin -p qjs-cli`): PASS (`349/349`).
5. **Dual debug binding/poisoning stress**: PASS (`2,446/2,446` with `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1` and `2,446/2,446` with `+ QJS_FORCE_EVAL_EXPOSURE=1`).
6. **Recursion depth probe (`tasks/diagnostics/T077-s3a-depth-probe.py`)**: PASS — debug `forEach=1195`, `map=1158`, `reduce=1167`, `yield_star=490` (exact match to `>= 1195/1158/1167/490`, 0 lost frames after moving `refine_segment_oob_error(&mut RuntimeError)` out of `Vm::run_current_activation` in `e68e9da6`); release `4096/4096/4096/4096 cap`.
7. **Complete Test262 `--all --exact`** (release, `e68e9da6`): **42,611 / 42,611** eligible pass (`0` fail, `0` timeout, `0` gaps; 61 skipped `$262.agent` `Atomics/{wait,notify}` cases verified separately with `QJS_CLI_PROFILE=release QJS_AGENTS=1`: **289 / 289** `test/built-ins/Atomics/` pass, `0` fail, `0` gaps -> **42,672 / 42,672** configured).

### 7.3 3-Block Preview (`20261207T154251Z-t077-s13-preview`, `e68e9da6` vs `3dd30fe9`, `--workers 4`)

- **Health**: `3/3` valid blocks across all 86 cases (`225/225` Broad records, `54/54` Sentinel records), `measurement_issues: []`.
- **Aggregates (all four `< 1.000`)**:
  - **Development (10 cases, 7/10 win)**: **`0.9869`** vs `3dd30fe9` (`1.3518×` QuickJS-NG) — `moment` `0.9568`, `matter-js` `0.9646`, `js-yaml` `0.9655`, `diff` `0.9775` (Stage 12 regression recovered), `immutable` `0.9830`, `meriyah` `0.9933`, `lodash` `0.9948`, `graphlib` `1.0057`, `papaparse` `1.0075`, `big.js` `1.0224`.
  - **External (45 cases, 23/45 win)**: **`0.9947`** vs `3dd30fe9` (`0.9589×` QuickJS-NG).
  - **Broad+Sentinel (31 cases, 24/31 win)**: **`0.9833`** vs `3dd30fe9` (`1.1117×` QuickJS-NG) — Broad `0.9816` (`21/25` win; `captured_read` `0.9285`, `global_read` `0.9541`, `plain_function_call` `0.9741`, `method_call` `0.9877`), Sentinel `0.9904` (`recursive_call_tree` `0.9449`, `capturing_closure_call` `0.9671`, `heterogeneous_property_read` `0.9927`).
  - **86-case Portfolio (54/86 win)**: **`0.9897`** vs `3dd30fe9` (`1.0526×` QuickJS-NG).

### 7.4 Final `N → 2N` Per-Call Retired Instructions (`20261207T155528Z-t077-s13-final-n2n-r2`, `e68e9da6`)

| Case | `3dd30fe9` (insns / ns) | Final `e68e9da6` (insns / ns) | Delta vs `3dd30fe9` | QuickJS-NG (insns / ns) | Final Rust / NG (`insns / wall`) |
|---|---:|---:|---:|---:|---:|
| `broad/plain_function_call` | `1,174.2` / `71.8 ns` | **`1,141.7`** / `67.6 ns` | **`-32.5` insns** (`-2.77%`) | `734.5` / `44.2 ns` | `1.554×` / `1.528×` |
| `broad/method_call` | `1,340.9` / `81.9 ns` | **`1,338.9`** / `81.6 ns` | `-2.0` insns (`-0.15%`) | `789.6` / `47.3 ns` | `1.696×` / `1.724×` |
| `sentinel/capturing_closure_call` | `1,663.9` / `104.4 ns` | **`1,615.1`** / `100.4 ns` | **`-48.8` insns** (`-2.93%`) | `952.7` / `56.9 ns` | `1.695×` / `1.764×` |
| `sentinel/recursive_call_tree` | `1,373.3` / `93.5 ns` | **`1,334.2`** / `87.7 ns` | **`-39.1` insns** (`-2.85%`) | `629.3` / `42.5 ns` | `2.120×` / `2.065×` |

---

## 8. Lead Acceptance (2026-12-07)

- **Formal 30-block** vs `3dd30fe9` (`20261207T155938Z-t077-s13-formal-b30`, head `47f6c011`): development `0.9783` (`big.js/arith 1.023` the only loss), external `0.9943`, broad+sentinel `0.9832`, 86-case portfolio `0.9884`; vs QuickJS-NG development `1.3468`, external `0.9603`.
- **Held-out** (`20261207T155939Z-t077-s13-heldout`): wall `0.9920`, instructions `0.9922`.
- **Independent review** (different model): pointer `Pc<'s>`/`AfterPc<'s>` sound (provenance from the verified slice, in bounds or one past the end, brand invariant, `offset_from` same allocation; Miri strict provenance and tree borrows 11/11; no malformed `RegCode` passes `verify` into an out-of-bounds access); no semantic bug in S13.0–S13.2. Hardening applied by the lead on merge: `ActivationBorrow::ensure_mut` clears `FAST_CAPTURED_CELLS` on every call, not only on first materialization (cold path, `Context::caller_mut` only).
