# T077 Stage 13 Attribution (`main` `3dd30fe9`) — Per-Call Cost, Register Budget, `other` Bucket, and `diff/compare`

Fresh post-Stage-12 attribution of `main` (`3dd30fe9`, Development `1.3756×` QuickJS-NG, External `0.9665×` NG) settling Part A questions 1–4 for the frozen [Stage 13 proposal](../../proposals/T077-exec-core-stage13.md). Machine-verified data lives in [summary.json](summary.json). **Held-out was never read, listed, run, profiled, or used for scope selection.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every hardware-counter figure below uses **retired instructions and wall time only**.

---

## 1. Provenance

- **Measured `main` revision**: `3dd30fe9c23092b13866df2ad0986df66ef19601` (post-Stage-12 merge; `Vm::dispatch::<false>` byte-identical to `6db75ce4`: `19,456 B`, `4,455` insns, `subq $344`, `524` `(%rbp)` refs, `12` `pbc` [`0` hot], `pc=%r12`, `regs_ptr=%r13`, `code_ptr=%r14`, `inst_ptr=%r15`).
- **iMac diagnostic job (`--timing`, exit 0, 123 s)**: `20261207T121208Z-t077-s13-parta-diag` — 3-repeat median `N → 2N` retired instructions & wall for 11 call/loop cases + 7 inline controls (`3dd30fe9` vs QuickJS-NG `f7830186`), x86_64 disassembly of 31 candidate / 16 base / 4 NG symbols, and 3 alternating `diff/compare` pairs + 1 ms `/usr/bin/sample` on `6db75ce4` vs `3dd30fe9`.
- **iMac register-budget isolating job (`--timing`, exit 0)**: `20261207T123220Z-t077-s13-exp-regbudget` — throwaway `exp/s13-regbudget` (`26c9fc0b`, pointer-`Pc<'s>`, branch deleted after measurement) vs `3dd30fe9`: x86_64 `dispatch.asm` comparison + 5-pair 28-case screen (10 Dev, 8 Ext, 10 Broad+Sent).
- **Local deterministic probes**: 10-case Development trigger counts for the top 6 `other`-bucket symbols and `diff/compare` captured-cell paths, plus a 5-build local `proc_pid_rusage` hunk bisect of Stage 12 S12.3 (`7797f560..8d4e055e`) on `diff/compare` (all run on a throwaway branch deleted afterward).

---

## 2. Part A.1 — Per-Call Cost Against QuickJS-NG (`3dd30fe9` vs NG)

### 2.1 Measured `N → 2N` Retired Instructions and Wall Time per Call

| Case | Calls / Iter | Rust `3dd30fe9` (insns / ns) | QuickJS-NG (insns / ns) | Excess vs NG (insns) | Rust / NG (`insns / wall`) |
|---|---:|---:|---:|---:|---:|
| `broad/plain_function_call` (`addOne(i)`) | 1 | `1,174.2` / `71.8 ns` | `734.5` / `45.1 ns` | **`+439.7`** | `1.599×` / `1.592×` |
| `broad/method_call` (`receiver.addOne(i)`) | 1 | `1,340.9` / `81.9 ns` | `789.5` / `47.1 ns` | **`+551.4`** | `1.698×` / `1.737×` |
| `sentinel/capturing_closure_call` (`closures[i&3](0)`) | 1 | `1,663.9` / `104.4 ns` | `952.6` / `57.6 ns` | **`+711.3`** | `1.747×` / `1.813×` |
| `sentinel/recursive_call_tree` (`callTree(6, i)`) | 127 | `1,373.3` / `93.5 ns` | `629.2` / `41.4 ns` | **`+744.1`** | `2.183×` / `2.261×` |
| *Control: `broad/empty_loop`* | 1 | `116.1` / `6.1 ns` | `138.1` / `7.4 ns` | `-22.0` | `0.840×` / `0.825×` |
| *Control: `inline_add_one` (`s += i + 1`)* | 1 | `189.1` / `10.7 ns` | `401.3` / `23.8 ns` | `-212.2` | `0.471×` / `0.450×` |
| *Control: `call_empty_fn` (`function f(){}`)* | 1 | `1,039.6` / `65.6 ns` | `448.4` / `27.7 ns` | **`+591.1`** | `2.318×` / `2.372×` |
| *Control: `broad/captured_read`* | 1 | `1,282.9` / `77.7 ns` | `739.5` / `44.5 ns` | **`+543.4`** | `1.735×` / `1.749×` |
| *Pure empty call+return (`call_empty_fn - empty_loop`)* | 1 | **`923.5`** / **`59.5 ns`** | **`310.3`** / **`20.3 ns`** | **`+613.2`** | **`2.976×`** / **`2.931×`** |

Our loop and arithmetic body (`inline_add_one`: `189.1` vs NG `401.3`) is **2.12× faster** than NG, which masks `212` insns of our pure call+return deficit: subtracting `inline_add_one` from `plain_function_call` yields **`985.1` Rust insns vs `333.2` NG insns (`2.96×`, `+651.9` insns/call)**.

### 2.2 Step-by-Step x86_64 Instruction Breakdown (Empty Call + Return = `924` Rust vs `310` NG)

From `3dd30fe9` (`dispatch.asm`, `try_fast_call_local.asm`, `call_resolved_with_discard.asm`, `call_with_discard.asm`) vs `ng_JS_CallInternal.asm`:

| Call / Return Step | Rust `3dd30fe9` (insns) | QuickJS-NG (insns) | What NG Does Not Do At All |
|---|---:|---:|---|
| 1. Caller call op + segment exit (reload `RegInst`, store `header.pc`, switch `SegmentTag` + `op`) | `48` | `26` (`OP_call` + `argv`) | **No segment exit** — NG calls `JS_CallInternal` directly inside `OP_call` |
| 2. Callee lookup, classification, lexical-scope guard & `Rc<Function>` clone (`try_fast_call_local` / `classify_borrowed_callee`) | `78` | `42` (tag + `class_id` check) | **No `Rc<Function>` refcount bump**, no `lexical_scope_proof_holds` check (NG borrows `cur_func` from caller's stack) |
| 3. `stack_policy.try_push_js_frame` + `flush_active_to_top` + `install_clean_direct_leaf_active` (136 B `ActiveFrameCache` copy) | `115` | `0` | **No `ActiveFrameCache`** — NG has no per-frame binding-authority bitmask cache |
| 4. Frame allocation (`FrameStorage::reserve`, `prefix[0..3]` writes, 64 B `FrameHeader` 13-store push) | `72` | `58` (`alloca` + `sf` init) | **No heap `Vec` reserve / 64 B `FrameHeader` push** — NG uses single `sub %rsp` `alloca` |
| 5. Argument staging (`split_at_mut`, `clone_local_value`, `store_into_undefined_slot`) + helper epilogue | `58` | `0` (`argc >= arg_count`) | **Zero-copy `argv`** — NG sets `arg_buf = (JSValue*)argv` pointing directly at caller's stack! |
| 6. Callee `'frame` segment entry (`enter_segment` checks + 25 stack stores of `FrameMeta` + `prefix[0]` unbox) | `102` | `0` | **No segment re-entry or `FrameMeta` reconstruction** — NG enters `restart:` straight from prologue |
| 7. Callee `Return` op + segment exit | `44` | `12` (`OP_return` -> `done:`) | **No segment exit** on `Return` |
| 8. Return value extract (`mem::replace`) + `clear_written` nested range loop | `82` | `32` (`for pval < sp` free) | NG frees only `var_count + live sp` (`0` iterations when `var_count == 0`, e.g. `addOne`!) |
| 9. `storage.pop()`: 64 B `FrameHeader` stack copy + `prefix[0]` `Rc<Function>` `decl` + **unconditional `callq drop_in_place<Option<Box<ColdFrame>>>`** + `pop_js_frame` | `118` | `48` (pop `sf->prev_frame` + `retq`) | **No `FrameHeader` copy/drop, no `Rc<Function>` drop, no `Option<Box<ColdFrame>>` drop call!** |
| 10. Caller `dst` store + `load_active_from_top` (re-unbox caller `prefix[0]` -> `bc` -> `tpl` + 136 B `ActiveFrameCache` reload) | `105` | `92` (caller `JS_FreeValue` loop + next dispatch) | **No `load_active_from_top` / 136 B reload** — caller's `b`, `var_buf`, `arg_buf`, `pc`, `sp` stay intact across C recursion |
| 11. Caller `'frame` segment re-entry (`enter_segment` + 25 `FrameMeta` stack stores) | `102` | `0` | **No segment re-entry** on return — `JS_CallInternal` returns directly to `OP_call` continuation |
| **Pure empty call + return total** | **`924`** | **`310`** | **`+614` insns/call excess (`2.98×`); `~480` insns structural (Steps 3, 6, 9, 10, 11)** |

**Extra per-call costs on the other 3 cases**:
- **`method_call` (`+166.7` Rust vs `+55.0` NG over `plain_function_call`)**: `GetMethodNamed` (`try_fast_get_method_named`, ~105 insns incl. receiver + callee write) + `call_resolved_with_discard` (`RECEIVER` prefix write + receiver `Rc` drop on `storage.pop()`).
- **`capturing_closure_call` (`+489.7` Rust vs `+218.1` NG over `plain_function_call`)**: `GetProp` table load + `call_with_discard` + **out-of-line `clean_upvalue_meta` (48 B `sret` call, ~60 insns!)** + `try_captured_cell_load` (`RefCell::borrow()` on `BindingCell`, ~40 insns; compare `broad/captured_read` vs `plain_function_call`: **`+108.7` Rust vs `+5.0` NG**!).
- **`recursive_call_tree` (`1,373.3` Rust vs `629.2` NG, `2.18×`)**: 2-arg `CallLocal` (`+104` insns vs 1-arg for extra arg staging + `clear_written` over 2 params + 2 locals) with **zero loop-body amortization** (`127` calls per loop iteration, exposing the full `~2.2–3.0×` call/return gap!).

---

## 3. Part A.2 — Dispatch Register Budget (`Vm::dispatch::<false>`)

### 3.1 Redundancy Audit on `3dd30fe9`

At `3dd30fe9`, `Vm::dispatch::<false>` occupies all 4 callee-saved registers `%r12`–`%r15` inside `'dispatch`:
- `%r12` = `pc: usize` (**only `25` mentions** across 4,455 insns; only 4 inside `'dispatch`: `leaq (%r12,%r12,2), %rcx`, `incq %r12`, `cmpq %rsi, %r12`, `movq %rsi, %r12`)
- `%r13` = `regs_ptr: *mut Value` (`235` mentions, `123` memory accesses)
- `%r14` = `code_ptr: *const RegInst` (`65` mentions — **used inside `'dispatch` ONLY by `fetch` to compute `code_ptr + pc * 12`!**)
- `%r15` = `inst_ptr: *const RegInst` (`336` mentions — literally `code_ptr + pc * 12`)

**Answer**: **Yes — both `code_ptr` (`%r14`) and the duplicate index `pc` (`%r12`) are redundant inside `'dispatch`.** Replacing `Pc<'s>(usize)` with `Pc<'s>(*const RegInst)`:
1. Eliminates `code_ptr` from the fetch loop entirely (`movq %r12, %r15; addq $12, %r12; movzbl (%r15), %eax` instead of `leaq x3` + `movzbl` + `incq` + `leaq x4`), moving `code_ptr` to `-320(%rbp)` where it is loaded **only on taken jumps and segment exit**.
2. Frees 1 full callee-saved register immediately (`regs_ptr` moves to `%r14`, `%r13` becomes free scratch across `'dispatch`). A follow-up collapse (`raw = after_pc.sub(1)` reading `-12(%r12)..-4(%r12)`) can free `%r15` too (2 spare callee-saved regs).

### 3.2 Measured Isolating Build (`20261207T123220Z-t077-s13-exp-regbudget`, `26c9fc0b` vs `3dd30fe9`, 5 Pairs)

| Metric | `main` `3dd30fe9` | `exp/s13-regbudget` (`26c9fc0b`) | Delta |
|---|---:|---:|---:|
| `Vm::dispatch::<false>` span / insns | `19,456 B` / `4,455` | **`19,360 B`** / `4,500` | **`-96 B`** |
| `subq` / `(%rbp)` stack refs / `pbc` | `344 B` / `524` / `12` | `344 B` / **`498`** / `12` | **`-26` spills** |
| Fetch loop (`pc`, `code_ptr`, `inst_ptr`) | 4 insns (`leaq x3`, `movzbl`, `incq`, `leaq x4`) | **3 insns** (`movq`, `addq $12`, `movzbl`) | `code_ptr` freed from fetch |
| **Development (10)** (`insns / wall`) | `1.0000 / 1.0000` | **`0.9964 / 0.9905`** (`9/10` insns win) | **`-0.36% i / -0.95% w`** |
| **External (8)** (`insns / wall`) | `1.0000 / 1.0000` | **`0.9924 / 0.9942`** (`math-partial-sums 0.9677i`) | **`-0.76% i / -0.58% w`** |
| **Broad+Sentinel (10)** (`insns / wall`) | `1.0000 / 1.0000` | **`0.9979 / 0.9856`** (`empty_loop 0.9417w`) | **`-0.21% i / -1.44% w`** |

*Cost*: `+3–5` insns on segment exit (`offset_from(code.base)` divide-by-12 magic multiply: `plain_function_call 1.0042i / 0.9895w`, `controlflow-recursive 1.0037i / 0.9818w`) and 1 stack load of `code_ptr` on taken jumps.

### 3.3 Which Blocked Items This Unblocks

- **Unblocks out-of-line `try_fast_return_to_caller` + `pop_clean_simple()` (Stage 12's reverted S12.2)**: S12.2 r1 (`f3ed5fe7`) shrank `Vm::dispatch` by `-2,402 B` (`19,456 → 17,054 B`, `pbc 12 → 2`, `rbp -65`) and failed *solely* because zero spare callee-saved regs caused `regs_ptr` to evict to `%r11`. With 1–2 freed callee-saved regs, S12.2 is directly unblocked (**S13.4**).
- **Potentially unblocks `FastReturn` across `enter_segment` (future Stage 14)**: with 1–2 spare callee-saved regs and `-2.4 KiB` dispatch headroom, returning a `Copy` `RawValue` (not `Drop` `Value`) across `enter_segment` becomes viable, though S13.4 should land and be verified first.
- **Does NOT justify `Rc<[RegInst]>` (S12.0)**: `Box<[RegInst]>` remains strictly better (`noalias` direct pointer), and `clone_with_fresh_domain_state` can eliminate its double copy while keeping `Box<[RegInst]>` (**S13.0**).
- **Does NOT unblock `Int32` dual hot arms**: still blocked by the `77%` mixed/`f64` dual-decode tax on `matter-js` and float External cases (Stage 12 Item 3).

---

## 4. Part A.3 — The `other` Bucket Top-6 Triggers and Avoidability (`10` Development Cases)

Deterministic 10-case Development counts (`3dd30fe9`):

| Symbol (`6db75ce4` Dev Self) | Total Dev Calls | Top Triggers & Carrying Cases | Avoidable? |
|---|---:|---|---|
| `Vm::handle_segment_miss::<false>` (`116.0 ms`, `0.72%`) | `21.77M` | `GetProp` `3.13M` (`14.4%`, `moment`/`diff`), **`GetPropNamed` `3.00M` (`13.8%`, `matter-js 1.88M`!)**, `SetProp` `2.13M` (`graphlib`/`diff`), `Binary` `1.90M` (`lodash 1.17M`), `LoadLocal` `1.60M` (`papaparse 1.29M`), `Add` `1.06M`, `FreshIterationScope` `936K` (`diff`), `NewFunction` `925K` (`moment`), `CompareJumpFalse` `909K`, `GetMethodNamed` `887K` | **Partially — high win**: `matter-js`'s **`1.88M` `GetPropNamed` misses** are caused by `slot 64..127` missing `fast_read_slot_hot` (`< 64`) in `try_fast_get_named_op` -> `try_fast_get_named_captured_local` (1-line fix, **S13.1**)! `moment`/`diff` `Function` `GetPropNamed` (`2.93M` `load_matched`) is also avoidable (**S13.2**). |
| `operations::eval_binary_without_env` (`80.7 ms`, `0.50%`) | `13.41M` | `Eq:String:String:hit` `3.20M` (`23.8%`, `lodash 2.94M`), **`Eq:Object:Null:miss` `1.49M` (`11.1%`, `moment 1.49M`!)**, `StrictEq/Ne` on non-Number (`Boolean`/`String`/`Undefined`/`Object`: `6.20M`, `46.2%`), `Add:String:String:miss` `796K` (`js-yaml`/`moment`), `Instanceof:*:miss` `530K` (`moment`) | **Yes (`moment` `1.49M`!)**: `Eq:Object:Null:miss` is **`ValueView::Function == null`**, excluded at `operations.rs:412` for Annex B `IsHTMLDDA`, even though `html_dda::is_html_dda(func)` is read-only and needs **zero `env`**! Handling `Function == null/undefined` inline eliminates `1.49M` `eval_binary`/`abstract_eq` fallbacks (**S13.1**). |
| `vm_call_fast::classify_borrowed_callee` (`64.6 ms`, `0.40%`) | `9.62M` | **`95.2%` `JsLeaf`** (`k3` `5.18M` [`moment 1.60M`, `lodash 1.13M`], `k2` `3.72M` [`js-yaml 1.22M`, `lodash 1.21M`], `k4` `255K`), `4.7%` `Native` (`452K`), `0.06%` `NotFast` (`5.4K`) | **Yes**: LLVM emitted `<classify_borrowed_callee as FnOnce>::call_once` (`224 B`, `72` insns) out-of-line because it is passed as an fn-item to `with_value` / `with_loaded_value`! Inlining the helper eliminates `9.62M` out-of-line calls, and inlining `clean_upvalue_meta` for `k3` (`READONLY_UPVALUES`) eliminates `5.18M` 48 B `sret` calls (**S13.2**). |
| `NamedTarget::load_matched_data` (`54.2 ms`, `0.34%`) | `5.44M` | **`Function:hit` `2.93M` (`53.9%`, `moment 2.07M`, `immutable 242K`)**, **`Object:hit` `2.36M` (`43.4%`, `matter-js 1.88M`, `papaparse 395K`)**, `Object:miss` `144K` (`moment`) | **Yes (`97.3%` avoidable!)**: `matter-js`'s `1.88M` `Object:hit` is the exact `slot 64..127` miss in `try_fast_get_named_captured_local` (**S13.1**), and `moment`'s `2.07M` `Function:hit` comes from `GetPropNamed` lacking an OOL `ValueView::Function` monomorphic layout-ID fast path (**S13.2**). |
| `GeneralPool::put_cold` (`44.2 ms`, `0.28%`) | `1.10M` (`2.20M` take+put) | `dl:sloppy_direct` `403K` (`36.6%`, `meriyah 246K`, `moment 144K`), `full:creates_closures` `338K` (`30.7%`, `immutable 213K`), `full:has_tpl_other` `217K` (`19.7%`, `moment 86K`, `diff 60K`), `dl_nonclean:high_locals` `141K` (`12.8%`, `meriyah 139K`); `83.2%` have non-empty `local_upvalues` | **Defer to Stage 14**: requires widening `CLEAN_SIMPLE` eligibility (sloppy direct / `>32` locals) or redesigning `ColdFrame` ownership; low value/risk vs S13.1–S13.4 (`0.28%` total Dev self time). |
| `RawValue::strict_eq_distinct_heap_cold` (`37.3 ms`, `0.24%`) | `9.25M` | **`String:ne_diff_len` `5.05M` (`54.6%`, `moment 2.36M`, `papaparse 1.11M`)**, `String:ne_same_len` `2.77M` (`30.0%`, `js-yaml 740K`, `diff 657K`), `String:eq` `751K` (`8.1%`), non-String (`Object`/`Function`/`Array`) `679K` (`7.3%`), `BigInt` **`0`** | **Yes**: `#[cold]` places it in the cold text section (`0x1004a7380`) despite `9.25M` calls, and `61.9%` (`5.72M`) reject immediately on `kind != String` or `len_units != len_units`. Moving out of `#[cold]` (keeping `#[inline(never)]`) with kind+length-first fast reject cuts I-cache misses and work (**S13.1**). |

---

## 5. Part A.4 — Root Cause of `diff/compare` Regression (`1.013×` in Stage 12 Formal)

Stage 12 per-sub-step 9-pair iMac screens isolate the regression cleanly to **S12.3 repair 1 (`8d4e055e`)**:
- **S12.1** (`9c19d37c` vs `6db75ce4`): `diff/compare` = **`0.9955` insns / `0.9996` wall** (win).
- **S12.4 r1** (`7797f560` vs `9c19d37c`): `diff/compare` = **`0.9967` insns / `0.9833` wall** (strong win).
- **S12.3 r1** (`8d4e055e` vs `7797f560`): `diff/compare` = **`1.0069` insns (`+161M` insns!) / `1.0356` wall** (entire regression! Note cumulative product `0.9955 × 0.9967 × 1.0069 = 0.99907` matches our 3-pair iMac check `0.9990` insns / `1.013` formal wall to 4 decimal places!).

**Local 5-build hunk bisect of `7797f560..8d4e055e` on `diff/compare`** (`proc_pid_rusage`):
- `binding/cell.rs` (`copy_value_into` outlining `LazyArguments`): **`-79,280,611` insns** (net win).
- `vm_frame_init.rs` (setting `FAST_CAPTURED_CELLS` on non-`CLEAN_SIMPLE` direct-leaf frames): `+10,788,096` insns.
- **`vm/inline_data.rs` (`warm_captured_cell`)**: **`+104,180,838` insns** (`+161M` on x86_64 fat-LTO) — **100% the culprit!**

**Exact mechanism**:
1. On `diff/compare`, `try_captured_cell_load` runs `7,195,240` times, of which **`6,982,899` (`97.0%`)** execute in a frame with `FAST_CAPTURED_CELLS == 0` (`tccl:no_fast_flag`), falling into `try_captured_cell_load_slow -> warm_captured_cell`.
2. S12.3 added two checks at the top of `#[inline(always)] warm_captured_cell`: (a) a redundant `FAST_CAPTURED_CELLS` check (already tested in `try_captured_cell_load` 5 instructions earlier), and (b) an eager `if (meta.indexed_cell_slots() & bit) != 0` check that dereferences `meta.header.cold -> cold.indexed_cell_slots` (`u128` load + shift + mask + branch) **`6.98M` times**, **missing `99.65%` of the time** (`24,490 / 6,982,899`) before falling through to the exact same `meta.local_upvalue_cell(slot)` at line 380!
3. Because `warm_captured_cell` is `#[inline(always)]` in 4 callers (`try_captured_cell_load_slow`, `with_captured_local_ref`, and `read_captured_number_inline` ×2 in `try_binary_slow`), it bloated `try_binary_slow` (`4,336 → 4,672 B`, `+71` insns) and `try_captured_cell_load_slow` (`2,128 → 2,288 B`, `+33` insns) and added `+15–23` insns/call across `6.98M` captured loads (`~+104M–+161M` insns).
4. **Fix (S13.1)**: stop re-checking `FAST_CAPTURED_CELLS` inside `try_captured_cell_load_slow`, and probe `meta.indexed_cell_slots()` **only on the fallback branch** when `active.has_binding_scope() || meta.bytecode.contains_direct_eval() || !meta.scope_cursor_is_none()` is true (the only case where line 380 does not already load `local_upvalue_cell(slot)`!). This recovers the full `+1.3%` loss and turns `diff/compare` net negative (`-1.5% to -2.5%`).
