# T077 Execution-Core Stage 11 Frozen Proposal: Dispatch Headroom Reclamation, `Int32` Immediate, and `FastReturn(Value)`

Frozen implementation brief per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only), [Stage 10 attribution](../diagnostics/T077-stage10-attribution/README.md) ([summary.json](../diagnostics/T077-stage10-attribution/summary.json)), and the Stage 11 x86_64 codegen audit ([Stage 11 codegen summary](../diagnostics/T077-stage11-codegen/summary.json)). **Analysis and frozen proposal only; zero runtime code exists at this commit.**

> **Measurement-metric note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every figure, screen, gate, and projection below uses **retired instructions and wall time only**. **Held-out was never read, listed, run, profiled, or used for scope selection.**

---

## 1. Frozen Source Base, Standing Ratios, and Exact `dispatch::<false>` Byte Audit

- **Frozen source base (`main` HEAD)**: `c2f42874` (Stage 9 `6c3af86e` + Stage 10 fallback exit: structural `FAST_CAPTURED_CELLS` + 64-slot `fast_received_index` + `scripts/dispatch-size-report.sh`; `dispatch::<false>` is **byte-identical** to `6c3af86e`).
- **Current ratios vs QuickJS-NG** (formal 30-block `20261205T122843Z-t077-s9-formal-b30`): Development **`1.5682×`**, External **`1.0408×`**, Broad+Sentinel **`1.2031×`**. Fixed rebuild baseline `6663738f`: dev `2.632×`, ext `0.911×`, selection `0.971×`, sentinel `1.046×`.
- **Exact 100.0%-accounted CFG breakdown of x86_64 `Vm::dispatch::<false>` at `6c3af86e` / `c2f42874`** (`01-_b0__.asm`, `20261205T151214Z-t077-s10-main-profile`, **`21,122 B` span**, `4,832` insns, `subq $376`, `530` `(%rbp)` stack ops, `%r12 = regs_ptr`, `0x1000ca920` loop top `%32 = 0`):

| Region of `Vm::dispatch::<false>` | Bytes | Share | `movabsq` | `(%rbp)` | Nature / Hotness |
|---|---:|---:|---:|---:|---|
| Prologue & `'frame` entry (`0xca690..0xca8df`) | `591 B` | 2.8% | 1 | 18 | Frame-entry only |
| Main `'dispatch` loop top (`0xca920..0xca964`) | `68 B` | 0.3% | 0 | 2 | **Hot (every op)** |
| Exclusive inline opcode arms (43 distinct jump targets) | `12,948 B` | 61.3% | 127 | 282 | **Hot + warm mix** |
| Shared opcode tails (e.g. `finish_num_bin_hot` `805 B`) | `1,215 B` | 5.8% | 23 | 22 | **Hot + warm** |
| Jump / backedge / interrupt check (`0xcddc5..0xce0e0`) | `106 B` | 0.5% | 0 | 3 | **Hot (branches)** |
| `segment_break` router + call dispatch (`0xce0e0..0xce37c`) | `668 B` | 3.2% | 5 | 44 | Warm (calls/misses) |
| **`try_fast_return_to_caller` inlined (`0xce37c..0xcebe9`)** | **`2,157 B`** | **10.2%** | **15** | **62** | **Out-of-loop (`'frame`), includes `FrameHeader` drop glue** |
| OOB `pc` error & epilogue (`0xcebe9..0xced20`) | `313 B` | 1.5% | 7 | 12 | Cold / exit |
| Non-bounds panic pads (`slice_index_fail`/`expect`/`fmt`) | `479 B` | 2.3% | 1 | 7 | Cold (never taken) |
| **`97× panic_bounds_check` pads (`0xcef00..0xcf560`)** | **`1,631 B`** | **7.7%** | **1** | **38** | **Cold (unique `Location` blocks merging)** |
| Embedded jump tables (`0xcf560..0xcf912`, 7 tables) | `946 B` | 4.5% | — | — | Read-only jump data |
| **Total (`100.0%` accounted)** | **`21,122 B`** | **100.0%** | **187 (`1,870 B`)** | **530** | **Hot `'dispatch` body = `14,928 B`** |

- **Exact classification of all `187` `movabsq` loads (`1,870 B`, up from `19` in Stage 8)**:
  - `79×` (`790 B`): `TAG_IMM_BASE` (`0x0001_0000_0000_0000`) for `is_heap()` / `is_primitive()` (LLVM MachineLICM hoisted `0x1000000000000` inside `'dispatch`, then Greedy RegAlloc rematerialized it 79 times instead of emitting `shrq $48` or `cmpw $0, 6(%dst)`).
  - `40×` (`400 B`) `+DOUBLE_OFFSET` (`0x0002_0000_0000_0000`) + `20×` (`200 B`) `-DOUBLE_OFFSET`: LLVM split `checked_sub(DOUBLE_OFFSET)` into `movabsq +C; cmpq; jb; movabsq -C; addq`.
  - `21×` (`210 B`): immediate literals (`undefined`, `boolean`, `null`, `is_nullish`, `poison`).
  - `14×` (`140 B`): `f64` sign/abs masks (`0x8000...`/`0x7fff...`); `7×` (`70 B`): `ENCODED_CANON_NAN` (LTO IPSCCP constant-propagated `encoded_canon_nan_cold()`!); `5×` (`50 B`): ASCII panic literals; `1×` other.

---

## 2. Audit of the `21,504 B` Budget & What Actually Caused Stage 10's Failures

### 2.1 Historical Codegen Evidence Across Stages 2–10 (Machine-Parsed from Saved `.asm`)

| Revision / Stage | Total Span | Code Excl. JT | `subq` | `(%rbp)` Ops | `pbc` | `movabsq` | **Real `ijmp` (Raw Disasm)** | Loop Top `%32` | `%r12 = regs_ptr` | Measured Wall Outcome |
|---|---:|---:|---:|---:|---:|---:|---|---:|:---:|---|
| S2 final (`1ad0109c`) | `20,128 B` | `19,120 B` | `$440` | 687 | 86 | 26 | **17** (22) | 12 | Yes | Accepted big win (slimmed from S1 `35.5 KiB`) |
| S4 final (`f258f872`) | `21,456 B` | — | `$456` | — | 88 | — | — | — | Yes | Accepted big win (`48 B` below `21,504 B`) |
| S5 final (`58a7a980`) | `21,088 B` | `19,864 B` | `$456` | 731 | 87 | 30 | **18** (25) | 0 | Yes | Accepted win |
| S7 final (`c4a04317`) | `20,048 B` | `18,876 B` | `$440` | 580 | 97 | 19 | **13** (19) | 4 | Yes | Accepted big win (`−4.9%` Dev, `−9.6%` Ext) |
| S8 final (`a7678211`) | `20,112 B` | `18,948 B` | `$440` | 585 | 97 | 19 | **13** (15) | 4 | Yes | Accepted thin win |
| **S9 / `main` (`6c3af86e`/`c2f42874`)** | **`21,122 B`** | **`20,176 B`** | **`$376`** | **`530`** | **97** | **187** | **7** (9) | **0 / 3** | **Yes** | Accepted huge win (`−12.3%` Dev, `−7.2%` Ext) |
| S10.2a init (`68744ea6`, rev) | `21,234 B` | `20,288 B` | `$344` | **578 (+48)** | 97 | 187 | **7** (14!) | 5 | Yes | **Regressed wall** (`1.0048` Dev, `1.0076` Ext) |
| S10.2b init (`cb5948dd`, rev) | `22,096 B` | — | `$376` | — | 99 | — | *(raw 15)* | — | — | Insns `0.9859`/`0.9803`/`0.9768`; wall `0.9950`/`0.9905`/`0.9748` |
| S10.2b R1 (`455f96f9`, rev) | `21,808 B` | — | `$360` | — | 100 | — | *(raw 10)* | — | — | **Removed `FastReturn`, kept `LowLocalMasks`**: wall **`1.0093` Dev / `1.0156` Broad+Sent** |
| S10.3a (`0ded8f10`, kept) | `21,122 B` | `20,176 B` | `$376` | 530 | 97 | 187 | **7** (9) | 19 | Yes | Neutral (`0.9999` Dev insns) |
| **S10.3b (`a5f5d0af`, rev)** | **`21,073 B` (−49 B!)** | **`20,132 B`** | **`$376`** | **`583 (+53)`** | **97** | **187** | **7** (11!) | **2** | **NO (evicted!)** | **Severe wall regression** (`hetero_prop +15.8–19.4%`, `math-partial-sums +5.8%`) |

### 2.2 Three Conclusions Settled by Existing Data (Including Two Corrections to the Brief)

1. **No measured wall-time cliff at `21,504 B` exists in Stages 2–10 — register spills (`(%rbp)`) and `%r12 = regs_ptr` eviction caused Stage 10's regressions even when `dispatch::<false>` *shrank*.**
   - `21,504 B` originated in Stage 2 (`20 KiB`) / Stage 3 (`21 KiB`) as a qualitative proxy against Stage 1's `35.5 KiB` L1i overflow (`32 KiB` L1i on i7-10700). Stage 4 shipped at `21,456 B` cleanly.
   - In Stage 10, **S10.3b (`a5f5d0af`) shrank `dispatch::<false>` by `−49 B` (`21,122 → 21,073 B`)**, yet regressed `heterogeneous_property_read` by `+15.8%–19.4%` and `math-partial-sums` by `+5.8%` solely because LLVM increased `(%rbp)` ops `530 → 583` (`+53`) and **evicted `%r12 = regs_ptr` to `-56(%rbp)`**. S10.2a (`68744ea6`) also stayed below `21,504 B` (`21,234 B`) yet regressed wall (`1.0048`/`1.0076`) when `(%rbp)` ops jumped `530 → 578` (`+48`).
2. **Contradiction #1 to the brief / Stage 10 receipts — "`9 → 15` indirect jumps" was a disassembly-parsing bug.**
   - Scanning raw `objdump` output for `jmpq *` counted random bytes inside the **`946 B` embedded jump-table data region (`0x1000cf560..0x1000cf912`)** that happened to decode as `ff e1` (`jmpq *%rcx`) or `ff 22`!
   - Across `6c3af86e`, S10.2a (`68744ea6`, reported `9 → 14`), and S10.3b (`a5f5d0af`, reported `9 → 11`), the **true code-region indirect-jump count was invariant at `7`** (main dispatch, `CompareJumpFalse` ×2, `CompareConstJumpFalse`, `num_bin`, `jt4`, `segment_break`). `cb5948dd` added zero jump tables inside `'dispatch`.
3. **Contradiction #2 to the Stage 10 summary — S10.2b's wall failure was confounded by `LowLocalMasks`, not caused by `FastReturn(Value)`.**
   - `cb5948dd` bundled **`FastReturn(Value)`** + **`LowLocalMasks`** (`u64` low / `HighLocalMasks` split): `dispatch` `+976 B` (`22,096 B`), Dev `0.9859` insns / `0.9950` wall, Ext `0.9803` / `0.9905`, Broad+Sent `0.9768` / `0.9748`.
   - Repair `455f96f9` **deleted `FastReturn(Value)` completely** and kept ONLY `LowLocalMasks`: `dispatch` STILL grew **`+688 B` (`21,808 B`)**, Dev insns fell to `0.9969`, and wall **regressed to `1.0093` Dev / `1.0156` Broad+Sent**!
   - The implied pure `FastReturn(Value)` delta (`cb5948dd / 455f96f9`) was only **`+288 B`**, **`~0.989` Dev insns / `~0.986` Dev wall (`1.3×` Q)**, and **`~0.981` Broad+Sent insns / `~0.960` wall (`2.1×` Q)**!

### 2.3 What Existing Data Does NOT Settle — And the Smallest Experiment If Wanted

Existing data does **not** isolate whether crossing `~22–25 KiB` of **active** code triggers an L1i (32 KiB 8-way) or Decoded Stream Buffer (1,536-uop DSB) wall cliff on multi-opcode JS apps (`dispatch` + ~10 KiB of hot OOL helpers ≈ 32 KiB). Note also that `21,122 B` today includes `2,110 B` of never-taken panic pads, `946 B` of jump tables, and `2,157 B` of out-of-loop `try_fast_return_to_caller` — so the **hot `'dispatch` body is only `14,928 B`**.

- **Smallest controlled experiment (optional, before relaxing any size ceiling)**: On unmodified `c2f42874`, insert a never-taken `#[cold]` padding block of `+2,048 B` and `+4,096 B` (moving `dispatch::<false>` to `23.1 KiB` and `25.1 KiB`) while verifying `(%rbp) == 530`, `%r12 = regs_ptr`, `real_ijmp == 7`, and identical loop-top `%32 == 0`; measure 5 alternating iMac pairs on Broad (25) + Development (10).
- **Recommended lead decision on the gate**: **Keep `<= 21,504 B` total** (S11.1 reclaims `~5.9 KiB`, so Stage 11 finishes at `~18.0–19.0 KiB`, cleanly below `21,504 B` without needing to move the ceiling!), **AND add the five mechanical structural gates in §5** (`hot_body <= 16,500 B`, `(%rbp) <= 545`, `%r12 = regs_ptr`, `real_ijmp <= 7`, `subq <= 400`, loop-top alignment report) because size alone failed to catch S10.3b's `%r12` eviction.

---

## 3. Frozen Scope, Byte Ledger, Priced Instruction Effects (Incl. Excl-Top1), and Rejections

One payoff stage with three independently measurable, independently revertible sub-steps (`S11.1 → S11.2 → S11.3`), verified on `rustc 1.95.0 (59807616e 2026-04-14) --target x86_64-apple-darwin -C opt-level=3` codegen probes:

### 3.1 S11.1 — Reclaim Headroom & Lower Register Pressure (No New Fast Paths)

Files: `crates/qjs-runtime/src/value/repr/packed.rs`, `value/repr/portable.rs`, `value/mod.rs`, `conversion.rs`, `bytecode/frame_bank.rs`, `bytecode/frame_stack.rs`, `bytecode/vm.rs`, `bytecode/vm/inline_data.rs`, `bytecode/vm/inline_props.rs`, `bytecode/vm/inline_specialized.rs`, `scripts/dispatch-size-report.sh`.

Four clean, zero-new-`unsafe` mechanisms (existing `unsafe` stays confined to `value/repr/packed.rs` and `value/heap_rc.rs`):
- **R1 — Collapse verified bounds-check panic pads (100% safe Rust)**: Index `regs` inside `dispatch` / `inline_*` via `#[inline(always)] fn reg_ref` / `reg_mut` using `.get()` / `.get_mut()` backed by one `#[cold] #[inline(never)] fn reg_index_oob() -> !` (no `#[track_caller]`). Verified on `rustc 1.95 x86_64`: all bounds checks emit identical `cmpq; jae` (**`0` extra hot insns**) and collapse `97` private `Location` panic pads into one 5-byte `callq reg_index_oob` (**`−1,550` to `−1,750 B` total**, `0 B` hot-body, **`−35` to `−42` `(%rbp)` ops**, shorter `%idx`/`%len` live ranges).
- **R2 — Outline `try_fast_return_to_caller` + drop-free `pop_clean_simple`**: Change `try_fast_return_to_caller` from `#[inline(always)]` to `#[inline(never)]` (it executes outside `'dispatch`, right beside `try_fast_call_local` and `call_with_discard`) and add `FrameStorage::pop_clean_simple()` which routes non-empty `FrameHeader` drops (`cold`/`program`/`owner`) through `#[cold] #[inline(never)] fn drop_header_cold(FrameHeader)`. Reclaims **`−1,950` to `−2,050 B`** (`'frame` tail) and **`−55` to `−60` `(%rbp)` ops**, directly preparing S11.3. Temporary instruction cost before S11.3: `+2` insns (`call+ret`) per return (`+0.04%` Dev / `+0.02%` Ext / `+0.15%` call micros) — **eliminated when S11.3 lands**.
- **R3 — Memory-first `is_heap()` slot overwrites + NaN/offset cleanup (`value/repr/packed.rs`, `frame_bank.rs`)**: In `store_number_slot`, `store_bool_slot`, `clear_slot`, `store_slot`, `copy_value_into_slot`, and `copy_reg_slot_fast`, test `dst.is_heap()` **before** overwriting (calling `#[cold] #[inline(never)] store_slot_drop_cold` when `dst.is_heap()` and overwriting directly otherwise). Verified on `rustc 1.95 x86_64`: emits **`cmpw $0, 6(%r11,%rbx,8); je store_drop_cold; movq %val, (%r11,%rbx,8)`** (**10 B, `0` `movabsq`, `0` old-value load, `0` inline `drop_erased_header` calls** vs `27 B` today!). Also block LTO constant propagation on `encoded_canon_nan_cold` (`−70 B`, `7× movabsq`) and express `as_number()` cleanly to eliminate redundant `movabsq −DOUBLE_OFFSET` pairs. Reclaims **`−550` to `−850 B` of HOT `'dispatch` body**, lowers hot register pressure, and **saves `−0.3% to −0.8%` retired instructions across all lanes**!
- **R4 — Hot-body deduplication & genuinely rare arm slimming**:
  1. Merge `RegOp::JumpIfFalse | RegOp::JumpIfTrue` into one arm (`let want = inst.op == RegOp::JumpIfTrue;`, `−250 B`, `−4 movabsq`, `0` hot insns).
  2. Slim `is_truthy` (`conversion.rs`): check `is_heap()` once + `header.kind()` instead of `3×` redundant `is_heap()` calls (`−180 B` across `JumpIf*` + `Unary`).
  3. Merge the two duplicate `eval_number_compare_code` jump-table arms in `try_compare_jump_false` (`−350 B`, **`−1` real `ijmp` (`7 → 6`)**, `−44 B` JT data, `0` hot insns).
  4. Drop `eval_primitive_compare_fast` (`RawValue::view` + `RawValue::strict_eq`) from non-`StrictEq` `try_compare_const_jump_false` (all remaining `CompareConstJumpFalse` combined are `< 0.95%` of dev ops after `CmpConstStrictEqJumpFalse` specialization; **`−500 B`**, **`−22` `(%rbp)` ops**).
  5. Replace `regs[src].view()` in `try_fast_to_property_key_for_access` with direct `as_number` / `as_js_string` checks (`−180 B`, `0` insn cost, keeps `big.js` `r[rl]-=bt[rl]` inline).
  6. Keep `LoadThis` prefix fast path inline and outline cold `resolve_frame_initialized_receiver` (`−180 B`, `0` insn cost); move rare non-local `Update` and `ToNumeric` (`UpdateLocal` covers local `i++`) to in-segment `#[inline(never)]` (`−240 B`, `−9 movabsq`, `< 0.02%` insns).
  - **R4 total**: **`−1,400` to `−1,800 B` of HOT `'dispatch` body**, **`−35` to `−50` `(%rbp)` ops**, **`−1` real `ijmp` (`7 → 6`)**.

- **Total S11.1 Headroom Reclaimed**: **`−5,400` to `−6,400 B` total** (`21,122 B → ~14,700–15,700 B`, opening **`~5.8–6.8 KiB`** under `21,504 B`), including **`−1,950` to `−2,650 B` of HOT `'dispatch` body** (`14,928 B → ~12,300–13,000 B`), **`−140` to `−170` `(%rbp)` ops** (`530 → ~360–390`), `real_ijmp 7 → 6`, net insns **`−0.2% to −0.6%`** across all lanes.
- **Contingency if S11.1 reclaims less than needed**: If after S11.1 (+ 1 repair round) `dispatch::<false> > 18,500 B` or `(%rbp) > 470` (i.e., `< 3.0 KiB` headroom under `21,504 B`), **stop before S11.2** and escalate to the lead with the post-S11.1 disassembly rather than forcing `Int32` over budget or outlining `f64`.

### 3.2 S11.2 — `Int32` Immediate (`0xffff_ffff_xxxx_xxxx`) With Inline `f64` & Branchless Mixed `(i32, f64)`

Files: `crates/qjs-runtime/src/value/repr/packed.rs`, `value/repr/portable.rs`, `value/mod.rs`, `value/hash.rs` (or `map.rs`/`set.rs` key hash), `conversion.rs`, `bytecode/compiler_values.rs` (or constant interner), `bytecode/vm_props.rs`, `bytecode/vm/inline_data.rs`, `bytecode/vm/inline_props.rs`, `bytecode/vm/inline_specialized.rs`, `bytecode/vm.rs`.

- **Encoding inside `value/repr/packed.rs` (zero change to `Heap`, `Imm`, `f64`, or `portable-value` external behavior)**:
  - `0x0000_0000_0000_0000`: `Option<Value>::None` niche; `0x0000_0000_0000_0008..=0x0000_ffff_ffff_fff8`: untagged `NonNull<HeapHeader>` (`is_heap() = (bits >> 48) == 0`).
  - `0x0001_0000_0000_000{0..4}`: `False`, `True`, `Null`, `Undefined`, `DebugPoison`.
  - `0x0002_0000_0000_0000..=0xfff2_0000_0000_0000`: canonical `f64` (`bits + DOUBLE_OFFSET`).
  - **`0xffff_ffff_0000_0000..=0xffff_ffff_ffff_ffff`**: **`Int32(i32)`** (`INT32_TAG | (v as u32 as u64)`). Disjoint from every canonical encoded `f64` (max `0xfff2_0000_0000_0000`).
  - **Why `0xffff_ffff_xxxx_xxxx` beats `0xffff_0000_xxxx_xxxx` (verified on `rustc 1.95 x86_64`)**:
    1. `is_number()` (`f64 | Int32`) stays **one check** (`(bits >> 49) != 0`).
    2. Both-`Int32` check `(((lb & rb) as i64) >> 32) == -1` emits **one `movabsq $-4294967297, %rax` + `andq` + `cmpq` + `jbe`** (all-ones high-32 property!) AND **reuses `%rax` to re-box via `leaq 1(%rax,%rcx), %rdx`** — 1 fewer instruction and 1 fewer `movabsq` than `0xffff_0000`!
    3. Inline `f64` + mixed `(i32, f64)` fallback auto-vectorizes on `rustc 1.95 x86_64` to branchless SSE4.1 `cvtdq2pd` + `paddq` + `blendvpd` + `addsd`/`subsd`/`mulsd`: **0 branch mispredictions** across `(f64, f64)`, `(i32, f64)`, and `(f64, i32)`, and only `+3–4` insns over Stage 9's pure `(f64, f64)` path (avoiding the `+10–25%` OOL penalty!).
- **Exact JS semantics covered (never assumed)**:
  - **Constant interning**: Numeric constants satisfying `n.to_bits() == f64::from(n as i32).to_bits()` (automatically excluding `-0.0` and `NaN`) are stored as `Value::int32(n as i32)`.
  - **`Add` / `Sub` / `AddConst` / `UpdateLocal`**: `checked_add`/`checked_sub`; signed overflow promotes to `Value::number(f64::from(l) ± f64::from(r))` (inline `f64` fallback handles subsequent mixed `(f64, i32)` iterations — critical for the 5 broad triangular-checksum micros overflowing `i32::MAX` at `i = 65,536`!).
  - **`Mul`**: `checked_mul`; if `prod == 0 && (l | r) < 0` → **`Value::number(-0.0)`** (`matter-js` produces `2.52M` `-0.0`s!). Overflow promotes to `f64`.
  - **`Unary(Minus)`**: `0 → Value::number(-0.0)`, `i32::MIN → Value::number(2147483648.0)`, else `Int32(-v)`.
  - **Bitwise (`&`, `|`, `^`, `<<`, `>>`, `~`)**: direct 32-bit `Int32` ops with zero `to_int32_number` / `cvttsd2si`! **`>>>`**: `Int32(u as i32)` when `(u as i32) >= 0`, else **`Value::number(f64::from(u))`** (handles `probe_bitwise_bin_ushr_high` in crypto).
  - **Comparisons & Equality**: `CmpLtJumpFalse`, `CompareJumpFalse`, `CompareConstJumpFalse`, `StrictEqConst`, `CmpConstStrictEqJumpFalse` take direct 32-bit `cmpl` when both `Int32`; mixed `(Int32, f64)` falls through inline to `f64`. `strict_eq` (`===`) checks `lb == rb` for both-`Int32` and `f64` equality for mixed (`Int32(5) === 5.0` true, `Int32(0) === -0.0` true). `same_value` (`Object.is`) compares `f64::to_bits` on mixed (`Object.is(Int32(0), -0.0)` **false**, `Object.is(Int32(5), 5.0)` **true**). `same_value_zero` and **`Map`/`Set` key hashing** normalize `Int32(x)` and `f64(x as f64)` to identical hashes!
  - **Array indexing (`GetProp` / `SetProp` / `ToPropertyKeyForAccess`)**: `Int32` with `v >= 0` is an immediate 1-instruction `usize` index (`0` `cvttsd2si`/`cvtsi2sd`/`ucomisd` across `110.6M` Dev + `738.0M` Ext array index ops!).
  - **`portable-value` parity**: `RawValue::int32(n)` stores `Number(f64::from(n))`; `as_int32()` checks exact `to_bits()` match — **byte-identical behavior**.
- **Priced `dispatch::<false>` cost**: **`+1,800` to `+2,400 B`** (`+1,800..+2,400 B` hot-body; `~17,000–18,100 B` total post-S11.2, still **`3.4–4.5 KiB` below `21,504 B`**!), `(%rbp)` `+40..+65` (`~415–455`, still well below baseline `530`).
- **Priced instruction effect per lane & per-case distribution (from `6c3af86e` 86-case type counts)**:
  - **Development (10)**: **`−1.36%` pooled** (`−2.59B / 190.20B`), **`−1.69%` mean**, **0 regressing cases**; top1 `big.js/arith` (`−10.68%`, `57.4%` of Dev gain), **excl. top1 = `−0.62%` pooled** (`immutable −1.20%`, `diff −1.02%`, `graphlib −1.00%`, `matter-js −0.84%` despite `77%` non-`i32` arith + `2.52M` `-0.0`s, `lodash −0.76%`, `meriyah −0.62%`, `js-yaml −0.38%`, `papaparse −0.25%`, `moment −0.18%`).
  - **External (45)**: **`−5.64%` pooled** (`−24.40B / 432.30B`), **`−5.27%` mean**; top1 `kraken/imaging-gaussian-blur` (`−4.79%`, `33.6%` of Ext gain), **excl. top1 = `−6.20%` pooled** (`pbkdf2 −18.81%`, `sha256 −18.11%`, `ccm −14.47%`, `aes −13.07%`, `audio-fft −9.61%`, `audio-beat −8.33%`, `imaging-desaturate −7.62%`, `audio-dft −5.91%`, `ai-astar −4.05%`). Minor regression exposure (`+0.5% to +2.0%`) bounded to 3 pure-float cases (`imaging-darkroom` 79% non-`i32`, `math-partial-sums` 65%, `audio-oscillator` 71%) because `f64` + mixed stay inline.
  - **Broad+Sentinel (31)**: Recovers **6 of 7** Stage 9 broad regressions (`empty_loop −13%`, `local_read −13%`, `property_read −9%`, `branch_arithmetic −13%`, `global_read −8%`, `property_write −3%` net despite `i=65,536` overflow); **does not** touch `many_locals_call` (placement-only in S9).

### 3.3 S11.3 — `FastReturn(Value)` Re-Derived Without `LowLocalMasks`

Files: `crates/qjs-runtime/src/bytecode/{vm.rs,frame_stack.rs,vm/frame_access.rs}`.
- **Clean re-derivation from `cb5948dd` (strictly EXCLUDING `LowLocalMasks`!)**:
  - Handle `RegOp::Return` for `!SLOW && !is_root && (header_flags & (CLEAN_SIMPLE | CONSTRUCT | CONSTRUCT_DERIVED)) == CLEAN_SIMPLE` directly inside `'dispatch`: take `ret_val`, call `clear_written(regs, &reg_code.written_ranges, storage_poison)`, break `'dispatch` with `DispatchBreak::FastReturn(ret_val)`, call drop-free `pop_clean_simple()` (from S11.1 R2), store `ret_val` into caller `dst`, call compact `load_active_from_top_clean()` (keeping existing `u128` `ActiveFrameCache` layout — **NO `LowLocalMasks` split!**), and `continue 'frame`.
  - Also removes `authority_at_entry` live range from `dispatch::<false>` (`#[cfg(debug_assertions)]` / `SLOW` only).
- **Priced `dispatch::<false>` cost**: **`+350` to `+550 B`** (taking final `dispatch::<false>` to **`~17,500–18,700 B`**, still **`~2.8–4.0 KiB` below `21,504 B`**!), `(%rbp)` `+10..+25` (`~430–480`, well below `530`), `real_ijmp = 6` (`<= 7`).
- **Priced instruction effect per lane (anchored to measured `cb5948dd / 455f96f9` delta)**:
  - **Development (10)**: **`−1.10%` pooled** (`~−2.1B`), top1 `moment/dates` (`~24%` share), **excl. top1 = `~−1.05%` pooled**, **0 regressing cases** — directly complements S11.2 on all 9 call-heavy Dev apps (`lodash`, `immutable`, `moment`, `meriyah`, `js-yaml`, `diff`, `graphlib`, `papaparse`, `matter-js`)!
  - **External (45)**: **`−1.65%` pooled**, **excl. top1 `~−1.45%` pooled** (`controlflow-recursive −7–8%`, `crypto-md5`/`sha1`/`hash-map`/`cdjs`/`raytrace`/`imaging-darkroom` `−2% to −5%`, offsetting S11.2's float exposure on `imaging-darkroom`!).
  - **Broad+Sentinel (31)**: **`−1.8%` pooled** (`plain_function_call`, `method_call`, `recursive_call_tree`, `capturing_closure_call`, `many_locals_call` `−6% to −14%`).

### 3.4 Rejected Candidates (With Evidence)

| Rejected Candidate | Reason |
|---|---|
| **X1: Low-tag immediates (`2..=6`, JSC-style)** | Saves only `~190 B` of immediate literals while breaking single-check `is_heap()` (`(bits >> 48) == 0 && (bits & 7) == 0` adds a check to every `Clone`/`Drop`, regressing `+0.5–1.0%` insns). |
| **X2: High-tag immediates (`-8..-4`, `0xffff_ffff_ffff_fff8..`)** | Overlaps `bits >= DOUBLE_OFFSET`, breaking single-check `is_number()` (`f64 | Int32`) into a two-sided range check. |
| **X3: Pinning `TAG_IMM_BASE` / `DOUBLE_OFFSET` in callee-saved regs** | Steals 2 of 5 callee-saved regs, evicting `%r12 = regs_ptr` / `%r13 = pc` (`+53` spills, `+15–19%` regression as S10.3b proved). |
| **X4: Outlining `finish_num_bin_hot` (`Binary`/`BinaryConst`) or `GetProp`/`SetProp` dense paths** | Directly regresses bitwise/div/array External benchmarks (`crypto-*`, `bitops-*`, `imaging-*`, `audio-*`) by `+5–15%`. |
| **X5: Re-trying S8.1 `unsafe` unchecked indexing** | Rejected on measurement in Stage 8 (`+4.95%` insns, `+3.12%` wall) and disallowed by brief; safe R1 reclaims the exact same `~1,650 B` with `0` cursor overhead. |
| **X6: Outlining `f64` or mixed `(i32, f64)` in S11.2** | Puts `+10–25%` on 8+ float-heavy External cases (`gaussian-blur` 82%, `imaging-darkroom` 79%, `audio-*` 67–76%, `math-partial-sums` 65%) and `matter-js` (77% non-`i32`). |
| **X7: Re-importing `LowLocalMasks` from `cb5948dd`** | Independently measured in `455f96f9` at `+688 B` dispatch bloat and `+0.93%` Dev / `+1.56%` Broad+Sent wall regression. |

---

## 4. Sub-Step Dual-Metric Gates (Instructions + Wall) & Opposite-Sign Risk Flags

Each sub-step lands as a clean commit on `agent/t077-exec-core-s11/agy`, passes local correctness + §5 codegen gates, and is screened on a quiet iMac (7 alternating pairs, **retired instructions + wall**, 0 heavy intruders) across all 10 Dev cases, 12 profiled External cases (incl. float controls `imaging-darkroom`, `math-partial-sums`, `imaging-desaturate`, `gaussian-blur`, plus `pbkdf2`, `controlflow-recursive`, `crypto-md5`), and 12 Broad+Sentinel cases (incl. all 7 Stage 9 regressions + `heterogeneous_property_read`, `plain_function_call`, `recursive_call_tree`):

| Sub-Step | Base for Screen | Insn vs Wall Sign Risk | Mandatory Screen Gate (Insns & Wall) | Mandatory Codegen Gate (§5) |
|---|---|---|---|---|
| **S11.1** (R1–R4) | `c2f42874` | **OPPOSITE-SIGN RISK** on call micros (R2 OOL return adds `+0.1–0.3%` insns until S11.3, while R1–R4 cut `−5.9 KiB` / `−156 rbp` / L1i; R3 cuts insns `−0.3–0.8%` overall) | Dev insns `<= 1.002` AND Dev wall `<= 1.002` (expected `0.994–0.998` insns, `0.990–1.000` wall); Ext insns `<= 1.002` AND wall `<= 1.002`; Broad+Sent wall `<= 1.005`; `heterogeneous_property_read` wall `<= 1.020` | `dispatch::<false> <= 17,500 B` (reclaimed `>= 3,600 B`, hard abort if `> 18,500 B`), `hot_body <= 13,500 B`, `(%rbp) <= 440`, `%r12 = regs_ptr`, `real_ijmp <= 6`, `subq <= 376` |
| **S11.2** (`Int32`) | Post-S11.1 | **OPPOSITE-SIGN RISK** on 3 pure-`f64` cases (`imaging-darkroom`, `math-partial-sums`, `audio-oscillator`: `+0.5–2%` insns on pure `f64` check); **same direction** (big win) on `i32` / mixed / indexed workloads | Dev insns `<= 0.990` AND Dev wall `<= 0.992`; Ext (12) insns `<= 0.960` AND wall `<= 0.965`; Broad+Sent (12) insns `<= 0.945` AND wall `<= 0.950`; `empty_loop` & `local_read` insns `<= 0.90`; `imaging-darkroom` & `math-partial-sums` wall `<= 1.035`; `matter-js` wall `<= 1.015` | `dispatch::<false> <= 20,500 B`, `hot_body <= 16,200 B`, `(%rbp) <= 520`, `%r12 = regs_ptr`, `real_ijmp <= 6`, `subq <= 400` |
| **S11.3** (`FastReturn`) | Post-S11.2 | **Same direction** (both insns and wall decrease; no `LowLocalMasks`) | Dev insns `<= 0.993` AND Dev wall `<= 0.993`; Ext (12) insns `<= 0.990` AND wall `<= 0.992`; Broad+Sent (12) insns `<= 0.985` AND wall `<= 0.985`; `plain_function_call` & `recursive_call_tree` insns `<= 0.95` | `dispatch::<false> <= 21,504 B`, `hot_body <= 16,500 B`, `(%rbp) <= 545`, `%r12 = regs_ptr`, `real_ijmp <= 6`, `subq <= 400` |

---

## 5. Mechanical Codegen Gates (`scripts/dispatch-size-report.sh` Extension)

During S11.1 (tooling-only extension to `scripts/dispatch-size-report.sh`, using `objdump -d` when available on x86_64), extend the script to report and mechanically gate all six metrics on `Vm::dispatch::<false>`:

| Metric | Baseline (`c2f42874`) | Post-S11.1 Target | Final Stage 11 Gate | How Checked Mechanically |
|---|---:|---:|---:|---|
| Total `dispatch::<false>` span | `21,122 B` | `<= 17,500 B` (exp. `~15.2 KiB`) | **`<= 21,504 B`** | `nm -n` symbol gap |
| Hot `'dispatch` body span (before `segment_break` / jump tables) | `14,928 B` | `<= 13,500 B` (exp. `~12.7 KiB`) | **`<= 16,500 B`** | `objdump` code bytes before `segment_break` |
| Prologue stack frame (`subq $N, %rsp`) | `376 B` | `<= 376 B` | **`<= 400 B`** | Prologue `subq` parse |
| Stack-frame memory ops (`(%rbp)` / `(%rsp)`) | `530` | `<= 440` (exp. `~374`) | **`<= 545`** (hard `<= 560`) | Code-region `(%rbp)` count |
| Callee-saved `regs_ptr` residency (`%r12`) | `True` | `True` | **`True`** | Loop-top `movq %r12, %r11` or `(%r12,` scan |
| Loop-top alignment (`%32` / `%64`) | `0` (`0x...920`) | Reported | Reported (warn if off 16B) | Most-frequent backward-edge target address |
| Real code-region indirect jumps (excl. JT data!) | `7` *(raw 9)* | `<= 6` | **`<= 7`** (target `<= 6`) | `jmpq *` strictly before min JT address |
| `movabsq` loads / `panic_bounds_check` calls | `187` / `97` | `<= 135` / `<= 5` | Reported | Code-region mnemonic & call scan |

---

## 6. Expected Instruction-to-Wall Quotient & Cumulative Payoff

| Historical Anchor | Mechanism | Insns Δ | Wall Δ | Quotient |
|---|---|---:|---:|---:|
| Stage 7 (`cfd230f9 → c4a04317`) | Specialized inline dispatch ops | `−5.41%` Dev | `−5.30%` Dev | **`0.98×`** |
| Stage 8 S8.3 (`c4a04317 → 7613b6b8`) | OOL call/return & slot-copy streamlining | `−1.45%` screen | `−2.41%` screen | **`1.66×`** |
| Stage 9 (`a7678211 → 6c3af86e`) | 16 B → 8 B `Value` + inline refcount | `−5.92%` Dev | `−12.34%` Dev | **`2.08×`** |
| Stage 10 S10.2b delta (`cb5948dd / 455f96f9`) | Pure `FastReturn(Value)` without `LowLocalMasks` | `−1.1%` Dev / `−1.9%` B+S | `−1.4%` Dev / `−4.0%` B+S | **`1.3×` / `2.1×`** |

- **Frozen Stage 11 quotients** (refusing to assume Stage 9's `2×+` footprint halving):
  - **S11.1**: headroom + L1i/spill relief (`−0.2% to −0.6%` insns → `0.990×–1.000×` wall).
  - **S11.2 (`Int32`)**: **`1.05×` (band `0.90×–1.25×`)** — removes GPR↔XMM transfers, `ucomisd`/`jp`, `cvttsd2si`, and 5 `movabsq`s per numeric op without changing heap allocation footprint.
  - **S11.3 (`FastReturn(Value)`)**: **`1.25×` (band `1.0×–1.6×`)** — removes OOL call/return hop and pointer chases.
- **Combined Stage 11 Expected Payoff (vs `c2f42874`)**:
  - **Development (10)**: `−2.7% to −3.1%` insns (**`−1.9% to −2.2%` excl. top1**) → **`0.962×–0.974×` wall** (`1.568× → ~1.51–1.53× NG`).
  - **External (45)**: `−7.2% to −7.8%` insns (**`−7.6%` excl. top1**) → **`0.915×–0.935×` wall** (`1.041× → ~0.95–0.97× NG`, crossing faster than QuickJS-NG!).
  - **Broad+Sentinel (31)**: `−6% to −10%` insns → **`0.905×–0.930×` wall** (`1.203× → ~1.09–1.12× NG`).
  - **86-case portfolio**: **`0.920×–0.940×` wall**.
  - **Held-out (9)**: expected **`0.95×–0.97×` wall** (unseen, acceptance-only).

---

## 7. Explicit Numeric Abort Criteria & Final Stage Verdict

1. **Per-sub-step screen abort**: Any sub-step failing its §4 instruction, wall, or §5 codegen gate after its 1 allowed repair round is **source-reverted cleanly**:
   - If **S11.1** fails (`dispatch > 18,500 B`, `(%rbp) > 470`, `%r12` evicted, or Dev/Ext wall `> 1.002`): **abort Stage 11 and revert to `c2f42874`**.
   - If **S11.2** fails after repair: source-revert S11.2; evaluate whether S11.1 + S11.3 alone meets the preview threshold, or revert to `c2f42874`.
   - If **S11.3** fails after repair: source-revert S11.3 alone and take S11.1 + S11.2 to the 3-block preview if S11.1 + S11.2 clears the preview threshold.
2. **Resource & recursion hard ceilings (every sub-step)**:
   - Zero lost frames on any non-capped case of `T077-s3a-depth-probe.py` (`28/28`) or `depthmine.py` (`52/52`) in debug and release.
   - Peak RSS `<= 1.05×` geomean and `<= 1.10×` max single case.
3. **Mandatory 3-block quiet iMac preview threshold** (`imac-bench.sh compare --base c2f42874 --candidate HEAD --blocks 3`, all 86 selection cases, `3/3` valid blocks per lane, `0` heavy intruders):
   - **Development (10) wall `<= 0.985×`** (zero Dev case `> 1.020×`);
   - **External (45) wall `<= 0.960×`** (or `<= 0.985×` if S11.2 was reverted);
   - **Broad+Sentinel (31) wall `<= 0.960×`**;
   - **86-case equal-case portfolio wall `<= 0.965×`**.
   - Missing ANY threshold after the allowed repair round → **stop and revert to `c2f42874`** (never spend a 30-block formal + held-out run on a failed preview).
4. **Final stage verdict (run by lead only)**: Formal 30-block + 6-layout×30-pair held-out per [T077 "Stage acceptance"](../T077-core-rebuild.md#stage-acceptance-overrides-ordinary-unit-gates-for-t077-only) — **all four aggregates (`development`, `external`, `86-case portfolio`, `held-out`) must be `< 1.000×`** with 0 imprecise cases and 0 measurement issues.

---

## 8. Attempt Budget & Zero-Fallback Policy

- **Strict budget**: **1 implementation pass + at most 1 repair round per sub-step** (`S11.1`, `S11.2`, `S11.3`).
- Failed sub-steps are **source-reverted cleanly**.
- **Zero retained dual execution, zero runtime feature-flag fallbacks, zero benchmark-shape recognizers**: replaced helpers, duplicate arms, and superseded code paths are deleted in the same sub-step. (`portable-value` remains the existing compile-time Cargo feature for non-48-bit-VA / portability builds, byte-identical in JS behavior.)

---

## 9. Correctness Plan & Explicit Miri / ASan Coverage Limits

### 9.1 Mandatory Verification Matrix Before Handoff
1. **Workspace & feature gates**: `./scripts/check.sh` (fmt, clippy with `unsafe_code = "deny"` and `unsafe` strictly confined to `value/heap_rc.rs` & `value/repr/packed.rs`, `--features portable-value`, `--features agents`, `--features perf-counters`, 5,176-case Test262 subset, `check-context.py`, `check-file-size.sh`), plus zero-warning `RUSTFLAGS="-D warnings" cargo build --release -p qjs-cli`.
2. **QuickJS-NG 4-way differential**: `./scripts/compare-qjs.sh` (`349/349 × 4`: debug/release × default/`QJS_DISABLE_IC=1`), plus `--features portable-value` differential run (`349/349`).
3. **Complete configured Test262**: `./scripts/find-qjsng-gaps.sh --all --exact --engine both` (`42,672/42,672`, `0` actionable gaps, `0` lost passes, `0` new exclusions; append burndown only if counts change).
4. **22-case number matrix & canonical-NaN tripwire** (extended in S11.2):
   - All 22 existing NaN / `-0.0` / `±Inf` / subnormal / `±2^53` / `u32::MAX` / `i32` boundary cases, PLUS explicit `Int32` boundary matrix: `i32::MIN` (`-2147483648`), `i32::MAX` (`2147483647`), `i32::MAX + 1`, `i32::MIN - 1`, `i32::MIN * -1`, `-i32::MIN`, `-(0)` → `-0.0`, `(-1) * 0` → `-0.0`, `0 * (-1)` → `-0.0`, `(-1) >>> 0` → `4294967295` (`f64`), `Int32(5) === f64(5.0)` (`true`), `Int32(0) === f64(-0.0)` (`true`), `Object.is(Int32(0), f64(-0.0))` (`false`), `Object.is(Int32(5), f64(5.0))` (`true`), `Map`/`Set` key lookup & hashing equivalence across `Int32(k)` and `f64(k as f64)` (e.g. `10 / 2` vs `5`, `-0` vs `0`), `i = 65,536` triangular checksum overflow, `JSON.stringify`, `TypedArray`, `String` indexing, and release/debug canonical-NaN bit-pattern tripwire asserting every `RawValue` word satisfies the tight validity predicate.
5. **Miri on `value::heap_rc` and `value::repr`**: `MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check" cargo +nightly miri test -p qjs-runtime --lib value::repr` and `value::heap_rc` (including new `Int32` encode/decode/equality/drop/clone/overwrite tests and `RawValue` memory-first `is_heap()` overwrite tests).
6. **ASan release sanity**: ASan release binary run on `compare-qjs.sh` (`349/349`), depth probe, and differential fuzzers (`fuzz_arith_cmp`, `fuzzcall`, `fuzzs8`, `recfuzz`).
7. **Dual debug binding & poisoning stress**: `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1` both **with and without** `QJS_FORCE_EVAL_EXPOSURE=1` across the full `qjs-runtime` test suite (`2,425+ × 2`), directly verifying S11.3 `FastReturn(Value)` + `clear_written` + `pop_clean_simple`.
8. **Fuzzers**: `tools.binding_fuzz.run` (`>= 1,200` runs, `0` regressions) AND Stage 4–9 arithmetic, comparison, call, IC, and recursion differential fuzzers (`fuzz_arith_cmp.py`, `fuzz`, `fuzzcall`, `fuzzic`, `fuzzs8`, `recfuzz`, `>= 1,500` seeds, `0` `H != B` diffs).
9. **Recursion-depth gates**: `T077-s3a-depth-probe.py` (`28/28`) + `depthmine.py` (`52/52`), `0` lost depth in debug and release.

### 9.2 Explicit Miri & ASan Coverage Limits
- **What Miri and ASan do NOT cover** (proven in [Stage 9 acceptance](../diagnostics/T077-exec-core-stage9-acceptance.md#independent-review)):
  1. A **reference under-count whose first effect is reading torn-down-but-not-yet-freed payload state** is **NOT caught by ASan** (Stage 9's deliberate `HeapKind::Array` under-count break produced `0` ASan reports even with `MallocScribble`, `MallocPreScribble`, `quarantine_size_mb=0`, and enlarged redzones, because teardown emptied payload state before freeing the box).
  2. ASan cannot inspect allocations inside `qjs-cli`'s `SizeClassAllocator`, cannot run the full 42,672-case Test262 suite, and does not detect Rust logical invariants or aliasing UB.
  3. Miri cannot run full-realm JS evaluation (`stack_policy` stack-address differencing, `powf` perturbation, speed).
- **What DOES cover those failure classes for Stage 11**:
  - Slot-overwrite refcount bugs in S11.1 R3 (`store_slot_drop_cold` / `overwrite_non_heap`) and S11.3 (`FastReturn` `clear_written` / `pop_clean_simple`) → covered by **native unit `Rc` strong-count & drop-accounting matrix tests** (every `(old_kind × new_kind)` transition including `Heap → Int32`, `Int32 → Heap`, `Heap → f64`, `Heap → Heap`), **`QJS_POISON_RELEASED_SCOPES=1`**, `tests/runtime_drop.rs`, and full JS-level workloads (`compare-qjs` + full 42,672 Test262 + `fuzzcall`/`fuzzs8`/`fuzz_arith_cmp`).
  - `Int32` / `f64` semantic divergence (`-0`, overflow, `>>>`, `Object.is`, `Map`/`Set` hashing) → covered by the extended 22+ case number matrix, `fuzz_arith_cmp.py`, 4-way `compare-qjs`, `portable-value` differential tests, and complete Test262.

---

## 10. Public API Impact

**None.** Every modified type (`RawValue`, `ActiveFrameCache`, `FrameStorage`, `Vm`, `inline_data`, `inline_props`, `inline_specialized`, `vm_props`) is `pub(crate)`, `pub(super)`, or `pub(in crate::bytecode)` internal to `crates/qjs-runtime`. Public `Value` methods, `qjs-cli`, and `--features portable-value` observable semantics remain 100% unchanged.

---

## 11. Lead Amendments (Recorded Before Implementation)

Accepted by lead review with the following binding amendments (superseding any conflicting details in §§1–8):

1. **Budget decision**: Both corrections in §2.2 are accepted (raw indirect-jump count included jump-table data; S10.2b's wall failure was `LowLocalMasks`, not `FastReturn`). The `21,504 B` total stays as a reported ceiling, while the **binding gates are structural**: `%r12 = regs_ptr` at loop top, code-region `(%rbp)`/`(%rsp)` ops, hot-body span, real code-region indirect jumps (jump-table data excluded), and prologue `subq`. No cold-padding experiment (post-S11.1 sizes make it moot). Fix `scripts/dispatch-size-report.sh` to report and gate these mechanically as the first commit of S11.1, and include its output for base and every sub-step in the receipts.
2. **Amendment 1 — re-cut the sub-steps (`R2` moves to `S11.3`)**:
   - **S11.1 = report-script commit + R1 + R3 + R4**, each of R1, R3, R4 in its own commit. If S11.1 misses a gate, bisect by R-item and revert only the failing item(s) within the one repair round; abort Stage 11 only if the surviving items leave `hot_body > 13,800 B` or `(%rbp) > 470`.
   - **S11.2 = `Int32`** as proposed, on top of S11.1.
   - **S11.3 = R2 + `FastReturn(Value)`**, screened together against post-S11.2 with the S11.3 gates.
3. **Amendment 2 — R4.4 per-case guard**: Dropping `eval_primitive_compare_fast` from non-`StrictEq` `try_compare_const_jump_false` removes a fast path covering up to ~0.95% of dev ops. Report the per-case dynamic count of that path before and after, and treat any selection case whose wall worsens by more than its band in the S11.1 screen as an R4.4 failure (revert R4.4 alone).
4. **Amendment 3 — `Int32` semantics audit before code + missing cases + differential fuzzing**:
   - Before writing S11.2 code, commit an exhaustive `rg`-based mechanical audit at `tasks/diagnostics/T077-stage11-codegen/int32-audit.md` listing, with `file:line`, every place that (a) compares or hashes `RawValue` bits or uses bit identity as equality or cache/IC key (`strict_eq`, `same_value`, `same_value_zero`, `Map`/`Set` hashing, constant pools/interning, switch/`case` lowering, IC and global-binding caches keyed on values, `Array.prototype.includes`/`indexOf`/`lastIndexOf`, property-key caches, number-to-string caches, `JSON`, `sort`), and (b) reads the `f64` payload after an `is_number()`/tag test without going through an `Int32`-aware conversion, stating how each handles both encodings.
   - Additional cases required in S11.2 implementation and number matrix:
     - `%` (remainder): `Int32 % Int32` with negative dividend and zero remainder yields `-0` (`-4 % 2`), `x % 0` yields `NaN`, `i32::MIN % -1` yields `-0`.
     - Division stays `f64` (`6 / 2` stays `f64 3.0`); every downstream fast path must accept integral `f64` with no performance cliff (for doubles coming from division, `parseInt`, `JSON.parse`, `Math.floor`).
     - `Math.*` builtins, `Number.prototype.toString`/`toFixed`, typed-array stores, and `DataView` receive `Int32` through normal conversion with identical output.
     - `<`, `<=`, `>`, `>=` with `NaN` on the mixed path.
   - Extend `fuzz_arith_cmp.py` (or sibling) with `Int32`-boundary-biased generators (`±2^31`, `-0`, `NaN`, integral doubles from division, loop overflow transitions, mixed `Int32`/`f64` across all arithmetic/bitwise/shift/comparison/equality ops, and `Map`/`Set` keys), run `>= 1,500` seeds differentially against QuickJS-NG **and** the `portable-value` build with 0 diffs.
5. **Amendment 4 — SSE4.1 and portability**: Correctness must not depend on `blendvpd` or SSE4.1, and no `target-cpu`/`target-feature` flags may be added. State the measured target in receipts and confirm cross-target correctness (locally arm64 macOS `check.sh` minimum; CI covers Linux x86_64/aarch64).
6. **Amendment 5 — preview and stopping rule**: The 3-block preview (`compare --base c2f42874 --candidate <final>`, all 86 selection cases) must show **all four lanes `< 1.000`** (development, external, broad+sentinel, 86-case portfolio) with valid blocks and no heavy intruders. The tighter §7 thresholds (dev `<= 0.985`, ext `<= 0.960`, broad+sent `<= 0.960`, portfolio `<= 0.965`) are reported against, not automatic revert triggers: if all four are `< 1.000` but a tighter threshold is missed, stop and report to lead; if any lane is `>= 1.000` after the repair round, stop and report without reverting the branch (lead decides). Formal 30-block and held-out remain lead-only; never run held-out.

---

## 12. Stage 11 Execution Receipts (Through 3-Block Preview)

- **Branch & base**: `agent/t077-exec-core-s11/agy` atop `main` `c2f42874`. Never pushed to `origin`; held-out untouched.
- **Measured target platform (Amendment 4)**: All performance screens, codegen audits, and the 3-block preview were measured on `x86_64-apple-darwin` (iMac i7-10700, `rustc 1.95.0`). Zero `target-cpu` / `target-feature` flags were added. Cross-target correctness was verified locally on `aarch64-apple-darwin` (full `./scripts/check.sh` and §9 matrix below).
- **Counter caveat**: The iMac hardware cycle counter has been unreliable since `20261205T032714Z`; every screen and preview judgement below uses **retired instructions and wall time only**.
- **Amendment 3 mechanical audit**: Committed before S11.2 code at [int32-audit.md](../diagnostics/T077-stage11-codegen/int32-audit.md) (`2a44dab5`).
- **Amendment 2 R4.4 dynamic counts**: Committed at [r44-counts.json](../diagnostics/T077-stage11-codegen/r44-counts.json) (`efb5f99f`); 9/86 selection cases non-zero, top `date-format-xparb` `2.62%` and `lodash/transform` `1.87%`. In S11.1-r1 (`1c4c201b`), `lodash/transform` wall was `0.9976` and `moment/dates` `1.0046` (no R4.4 band regression).

### 12.1 Commits Per Sub-Step (on `agent/t077-exec-core-s11/agy`)

| Sub-step | Commits | Summary |
|---|---|---|
| Freeze & Amendments | `b341faba`, `300ce855` | Frozen proposal + lead amendments |
| S11.1 (headroom) | `2083d133`, `4f7a97ad` (R1), `81622252` (R3), `efb5f99f` (R4), `1c4c201b` (S11.1 repair) | Structural codegen gates in `dispatch-size-report.sh`; safe cold OOB target; `is_heap()` pre-check + NaN LTO fence; hot-body dedup + R4.4; register-residency repair (`try_load_this` OOL, `JumpIfFalse`/`JumpIfTrue` split + `is_truthy_heap` OOL) |
| S11.2 (`Int32`) | `2a44dab5` (audit + gate), `bb0689ab` (S11.2 pass 1), `efaed692` (S11.2 repair) | Mechanical `Int32` audit; `Int32` immediate tag + fast paths + number matrix Cases 23–26; repair: single `store_slot`, branchless zero-JT compares, `NumericWords`, canonical builtin ints |
| S11.3 (`R2` + `FastReturn`) — **reverted** | `0c803039` (pass 1), `395ce371` (repair + `>= 60` gate), `676a753f` (**clean source-revert of S11.3**) | Outlined `try_fast_return_to_caller`, `pop_clean_simple`, `FastReturn(Value)`; repair moved `clear_written` out of `'dispatch`, still failed `regs_ptr_callee_saved` (`idx=40`, `stack_ops=525`) and Broad+Sent gates -> source-reverted S11.3 alone in `676a753f` (keeping the tightened `>= 60` `regs_ptr` gate in `scripts/dispatch-size-report.sh`; runtime byte-identical to `efaed692`) |

### 12.2 Structural Codegen Progression (`scripts/dispatch-size-report.sh` on `x86_64-apple-darwin`)

| Revision / Step | iMac Job | Total B | Hot B (`<=16,500`) | Stack ops (`<=545`) | `regs_ptr` (`==True`) | Real ijmp (`<=7`) | `subq` (`<=400`) | `movabsq` / `pbc` | Loop-top align |
|---|---|---:|---:|---:|---|---:|---:|---:|---|
| Base `c2f42874` | `20261206T050218Z-t077-s111-screen` | `21,120` | `14,272` | `529` | PASS (`%r12` top) | `7` (raw 9) | `376` | `187` / `97` | `mod32=0` |
| S11.1-R1 `4f7a97ad` | `20261206T051323Z-t077-s111-bisect` | `19,664` | `14,240` | `525` | PASS (`%r12` top) | `7` (raw 7) | `376` | `187` / `5` | `mod32=0` |
| S11.1-R3 `81622252` | `20261206T051323Z-t077-s111-bisect` | `19,712` | `14,288` | `488` | PASS (`%r13` top) | `7` (raw 7) | `376` | `177` / `5` | `mod32=0` |
| S11.1-R4 `efb5f99f` | `20261206T050218Z-t077-s111-screen` | `18,240` | `12,904` | `529` | **FAIL** (spilled, `idx=14`) | `5` (raw 8) | `344` | `152` / `5` | `mod32=24` |
| **S11.1-r1 `1c4c201b`** | `20261206T052029Z-t077-s111-r1-screen` | `17,952` | `12,656` | `473` | **PASS** (`%rbx`, `idx=88`) | `5` (raw 8) | `344` | `151` / `5` | `mod64=0` |
| S11.2-p1 `bb0689ab` | `20261206T060338Z-t077-s112-screen` | `22,096` | `10,875`* | **683 (FAIL)** | **FAIL** (spilled, `idx=11`) | **8 (FAIL)** | `392` | `195` / `5` | `mod32=24` |
| **S11.2-r1 `efaed692` / `676a753f`** | `20261206T062143Z-t077-s112-r1-screen` | **`19,248`** | **`13,924`** | **`444`** | **PASS** (`%r15`, `idx=87`) | **`3`** (raw 4) | **`344`** | `168` / `5` | `mod32=28` |
| S11.3-p1 `0c803039` (reverted) | `20261206T063503Z-t077-s113-screen` | `19,232` | `14,195` | `524` | **FAIL** (spilled, scratch `%r13` `idx=40`) | `3` (raw 3) | `344` | `163` / `5` | `mod32=29` |
| S11.3-r1 `395ce371` (reverted) | `20261206T065326Z-t077-s113-r1-screen` | `19,232` | `14,192` | `525` | **FAIL** (spilled, `idx=40`) | `3` (raw 4) | `328` | `163` / `5` | `mod32=0` |

*\*In `bb0689ab`, `prologue` was misclassified at `6,232 B` due to a cold loop-top target; normal partitioning restored in `efaed692`.*

### 12.3 Quiet iMac Screen Results (7 pairs each; retired instructions / wall; cycles ignored)

| Step (Cand vs Base) | iMac Job | Dev (10) insns / wall | Ext (12–13) insns / wall | Broad+Sent (13) insns / wall | Key Gate Cases (insns / wall) |
|---|---|---|---|---|---|
| S11.1-p1 `efb5f99f` vs `c2f42874` | `20261206T050218Z-t077-s111-screen` | `1.0114` / `1.0150` | `1.0036` / `1.0066` | `1.0058` / `1.0098` | `lodash 1.0162/1.0133`, `big.js 1.0309/1.0391` |
| S11.1-r1 `1c4c201b` vs `c2f42874` | `20261206T052029Z-t077-s111-r1-screen` | `1.0113` / `1.0030` | `1.0052` / `0.9942` | `1.0039` / `1.0140` | `lodash 1.0146/0.9976`, `moment 1.0103/1.0046`, `imaging-darkroom 0.9938/0.9446` |
| S11.2-p1 `bb0689ab` vs `1c4c201b` | `20261206T060338Z-t077-s112-screen` | `1.0033` / `1.0432` | `0.9978` / `1.0344` | `1.0234` / `1.0718` | `3bit 0.8761/0.8961`, `sha1 0.9500/0.9813`, `matter-js 1.0346/1.1560` |
| **S11.2-r1 `efaed692` vs `1c4c201b`** | `20261206T062143Z-t077-s112-r1-screen` | **`0.9905`** / `1.0175` | **`0.9762`** / `1.0066` | **`0.9501` / `0.9523`** | `3bit 0.8081/0.8318`, `sha1 0.9062/0.9505`, `md5 0.9106/0.9537`, `empty_loop 0.8284/0.7781`, `branch_arith 0.8012/0.8187`, `local_read 0.8647/0.8428`, `big.js 0.9176/1.0076`, `matter-js 1.0290/1.1009` |
| S11.3-p1 `0c803039` vs `efaed692` (reverted) | `20261206T063503Z-t077-s113-screen` | `0.9992` / `0.9916` | `0.9941` / `0.9937` | `1.0070` / `1.0131` | `plain_call 0.9590/0.9862`, `rec_tree 0.9695/0.9992`, `local_read 1.0664/1.0508`, `empty_loop 1.0603/1.0821` |
| S11.3-r1 `395ce371` vs `efaed692` (reverted) | `20261206T065326Z-t077-s113-r1-screen` | `1.0007` / `0.9882` | `0.9977` / `0.9902` | `1.0094` / `1.0145` | `plain_call 0.9656/0.9487`, `rec_tree 0.9749/0.9785`, `local_read 1.0664/1.0497`, `empty_loop 1.0603/1.0790` |

### 12.4 3-Block Quiet iMac Preview (`20261206T070705Z-t077-s11-preview`)

- **Command**: `imac-bench.sh compare --base c2f42874 --candidate 676a753f --blocks 3 --name t077-s11-preview` (all 86 selection cases; `3/3` valid blocks on every lane; `0` heavy intruders; `measurement_issues: []`).
- **Results & Amendment 5 stopping rule**:

| Lane | Cases | Cand / Base (`c2f42874`) Wall | Cand / QuickJS-NG Wall | Amendment 5 (`< 1.000`) | §7 Tighter Target |
|---|---:|---:|---:|---|---|
| **Development** | 10 | **`1.0195`** | `1.5876` | **FAIL (`>= 1.000`)** | `<= 0.985` |
| **External** | 45 | **`0.9797`** | `1.0243` | PASS (`< 1.000`) | `<= 0.960` |
| **Broad + Sentinel** | 31 | **`0.9804`** | `1.1780` | PASS (`< 1.000`) | `<= 0.960` |
| **86-case Portfolio** | 86 | **`0.9845`** | `1.1336` | PASS (`< 1.000`) | `<= 0.965` |

- **Development per-case wall (`676a753f / c2f42874`)**: `moment/dates 0.9862`, `diff/compare 0.9943`, `js-yaml/document 1.0032`, `big.js/arith 1.0066`, `graphlib/paths 1.0090`, `meriyah/parse 1.0160`, `papaparse/csv 1.0181`, `immutable/persistent 1.0277`, `lodash/transform 1.0396`, `matter-js/simulate 1.0985`.
- **External highlights**: `bitops-nsieve-bits 0.7492`, `stanford-crypto-pbkdf2 0.8229`, `bitops-bits-in-byte 0.8253`, `stanford-crypto-sha256-iterative 0.8258`, `bitops-3bit-bits-in-byte 0.8292`, `access-fannkuch 0.8825`, `stanford-crypto-aes 0.9127`, `stanford-crypto-ccm 0.9176`; worst float/layout drags: `bitops-bitwise-and 1.0782`, `math-partial-sums 1.0717`, `3d-morph 1.0655`, `imaging-gaussian-blur 1.0569`, `date-format-xparb 1.0529`.
- **Broad+Sentinel highlights**: `empty_loop 0.8012`, `branch_arithmetic 0.8019`, `local_read 0.8222`, `many_locals_call 0.8833`, `array_allocation 0.9306`, `string_key_map_churn 0.9411`; worst drag: `sentinel/heterogeneous_property_read 1.2128`.
- **Stopping-rule action**: Per **Amendment 5**, because Development is `1.0195 >= 1.000` after the allowed repair rounds, **stopped and reported to the lead without reverting the branch**.
- **Root-cause diagnosis of Development `1.0195`**:
  1. **S11.1 Dev overhead**: `1c4c201b` added `+1.13%` Dev insns (`+0.30%` wall) from outlining `try_load_this`, `is_truthy_heap`, and R4.4 `try_compare_const_jump_false_general`.
  2. **S11.2 float-heavy tag check (`matter-js/simulate 1.0985`)**: `f64` binary ops now check `!is_int32_pair` before taking the `f64` path (`+2.90%` insns / `+10.09%` wall on `matter-js/simulate` alone, ~`+1%` on the 10-case Dev geomean).
  3. **Unlucky loop-top alignment**: `efaed692` / `676a753f` landed at `0x1000c975c (mod32=28)` vs `0x1000ca940 (mod32=0)` in base `c2f42874` — `S11.2-r1` cut Dev instructions `-0.95%` (`0.9905`) yet Dev wall rose `+1.75%`, and when `S11.3-r1` happened to realign the loop top to `mod32=0`, Dev wall dropped `-1.18%` (`0.9882`) despite `+0.07%` more instructions.

### 12.5 §9 Correctness Matrix Results on Final Head (`676a753f`, `aarch64-apple-darwin`)

1. **Workspace & feature gates**:
   - `./scripts/check.sh` — **PASS** (`format`, `clippy`, `clippy --features agents`, 21 `agents` tests, `clippy --features perf-counters`, 12 `perf-counters` tests, `clippy --features portable-value`, 2,427 `qjs-runtime` tests incl. number matrix Cases 1–26, 5,176/5,176 Test262 subset, `check-context.py`, `check-file-size.sh`).
   - `RUSTFLAGS="-D warnings" cargo build --release -p qjs-cli` — **PASS** (0 warnings).
   - `unsafe` confinement (`rg -n "unsafe_code|unsafe\s*\{" crates/qjs-runtime/src/`) — **PASS** (strictly confined to `crates/qjs-runtime/src/value/repr/packed.rs` and `crates/qjs-runtime/src/value/heap_rc.rs`).
2. **QuickJS-NG 5-way differential (`349/349 × 5`)**:
   - `./scripts/compare-qjs.sh` (debug default): **349/349 PASS**.
   - `QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh` (debug no-IC): **349/349 PASS**.
   - `QJS_CLI_PROFILE=release ./scripts/compare-qjs.sh` (release default): **349/349 PASS**.
   - `QJS_CLI_PROFILE=release QJS_DISABLE_IC=1 ./scripts/compare-qjs.sh` (release no-IC): **349/349 PASS**.
   - `cargo build --release -p qjs-cli --features qjs-runtime/portable-value --target-dir target/portable-check && QJS_CLI_BIN=.../qjs ./scripts/compare-qjs.sh`: **349/349 PASS**.
3. **Complete configured Test262 (`42,672 / 42,672`)**:
   - 8 parallel shards (`--shard 1/8`..`8/8`) of `QJS_CLI_PROFILE=release QJS_AGENTS=1 ./scripts/test262-baseline.sh --engine both --all --no-fail` (`42,611/42,611` non-agent cases pass, 0 fail, 0 timeout) + `cargo build --release -p qjs-cli --features agents` & `QJS_CLI_PROFILE=release QJS_AGENTS=1 ./scripts/test262-baseline.sh --engine both --all --filter test/built-ins/Atomics/` (`289/289` pass, 0 fail, 0 timeout): **`42,672 / 42,672` quickjs-rust PASS, `0` fail, `0` timeout, `0` actionable gaps, `0` lost passes, `0` new exclusions** (matches `docs/conformance/burndown.jsonl`, no burndown edit).
4. **Extended number matrix (Cases 1–26) & canonical-NaN tripwire**:
   - `value::repr::number_matrix_tests::*` (including new Cases 23–26 covering Amendment 3 `%`, division, integral `f64` downstream, overflow/unary/mixed-NaN comparisons, `Math.*`/`toString`/`toFixed`/TypedArray/`DataView`, heap overwrite drop accounting, and `CollectionKey` hashing): **26/26 + tripwire PASS**.
5. **Miri strict provenance / tree borrows / alignment**:
   - `MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check" cargo +nightly miri test -p qjs-runtime --lib value::heap_rc` (**9/9 PASS**) + `packed_encoded_number_tripwire` (**PASS**) + `case_21` (**PASS**) + `case_23` (**PASS**).
   - *Coverage limit (§9.2)*: Miri does not cover full-realm JS evaluation (`eval_script` tests, 42,672 Test262) or `SizeClassAllocator` OS pages; those are covered by native unit tests, dual debug stress, ASan, and differential fuzzers.
6. **ASan release sanity (`RUSTFLAGS="-Z sanitizer=address" cargo +nightly build --release -p qjs-cli --target aarch64-apple-darwin`)**:
   - `compare-qjs.sh`: **349/349 PASS**, 0 ASan reports.
   - `T077-s3a-depth-probe.py` (14 release cases at depth 80): **14/14 PASS**, 0 ASan reports.
   - Differential fuzzers under ASan: `fuzz_int32_matrix.py` (100 seeds, `portable_diffs=0, ng_diffs=0`), `fuzz_arith_cmp.py` (100 seeds, `base_diffs=0`), `fuzzcall.py` (100 seeds, 0 diffs), `fuzzs8.py` (100 seeds, 0 `H!=B` diffs, 13 pre-existing `LEAK/NOFIN`), `recfuzz.py` (40 seeds, `bad=0`) — **0 ASan reports**.
   - *Coverage limit (§9.2)*: ASan does not inspect `SizeClassAllocator` internals, does not run full 42,672 Test262, and does not detect refcount under-counts whose first effect is reading torn-down-but-not-freed payloads or Rust aliasing UB (covered by Miri + native refcount/drop matrix tests + `QJS_POISON_RELEASED_SCOPES=1`).
7. **Dual debug binding & poisoning stress**:
   - `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1 cargo test -p qjs-runtime -q`: **2,427/2,427 PASS**.
   - `QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1 QJS_FORCE_EVAL_EXPOSURE=1 cargo test -p qjs-runtime -q`: **2,427/2,427 PASS**.
8. **Differential fuzzers (`5,700` total runs/seeds, `0` regressions vs `c2f42874`)**:
   - `python3 -m tools.binding_fuzz.run --start 0 --count 300` (4 profiles × 300 = **1,200 runs**): `MATCH=779, PRE=421, no_new_regressions_or_mode_failures=true`.
   - `fuzz_int32_matrix.py` (**1,500 seeds** vs `portable-value` & QuickJS-NG): **`portable_diffs=0, ng_diffs=0`**.
   - `fuzz_arith_cmp.py` (**1,500 seeds** vs `c2f42874` & QuickJS-NG): **`base_diffs=0`** (222 pre-existing `H == B != NG` diffs).
   - Stage 4–8 reviewer fuzzers vs `c2f42874` (**1,500 seeds**): `fuzz.py` 200 (`0` diffs), `fuzzcall.py` 400 (`0` diffs), `fuzzic.py` 400 (`0` diffs), `fuzzs8.py` 300 release + 100 debug (`QJS_VERIFY_BINDINGS=1 QJS_POISON_RELEASED_SCOPES=1 QJS_VERIFY_IC=1`) (`0` `H!=B` diffs; 47 rel / 14 dbg pre-existing identical `LEAK/NOFIN`), `recfuzz.py` 100 (`bad=0`).
9. **Recursion-depth gates (vs `c2f42874`)**:
   - `T077-s3a-depth-probe.py`: **Release `14/14` exact `4096` cap** (`0` lost depth). **Debug `10/14` exact `4096` cap**, while **4 unoptimized debug host-callback/generator cases lost 1.5–3.5% frames** (`forEach 1043→1006`, `map 1014→980`, `reduce 1058→1023`, `yield_star 474→467`) due to extra unoptimized `Int32`/`NumericWords` debug stack slots in `Vm::dispatch`.
   - Stage 8 `depthmine.py` (`52` cases): **Release `26/26` with `0` lost frames** (`24/26` exact `199998–200001`; `foreach` release & release+FORCE went **`+109` frames deeper**, `5278→5387`, reflecting the `376 B → 344 B` release `Vm::dispatch` frame reduction). **Debug `24/26` exact**, `foreach` debug `1082→1046` (`-36`) and debug+FORCE `1045→1008` (`-37`).

---

## Lead decision after Design 2

Recorded from lead review (`2026-12-06`) following Attempt 2 of the Design 2 validation experiment ([attempt2.md](../diagnostics/T077-dispatch-exp/attempt2.md)):

- **Design 2 (two-level / `'frame`-split dispatch) is parked.** Branch `agent/t077-exec-core-s12/agy` (`fec8e038`) is kept intact as reference for `unchecked.rs`.
- **Stage 11 continues as one repair round** on `agent/t077-exec-core-s11/agy` (from `8bd1d0a6` / runtime `3b23b5ac`; never push to `origin`; never merge `main`):
  1. **S11.4 — Sound typed-index verified views inside the existing single-function `'frame`/`'dispatch` loop**:
     - Port the length-free verified views into `Vm::dispatch` as it stands at `3b23b5ac` (no `'frame` split, no `DispatchCtx`, no new out-of-line handlers, no `this_receiver` / `get_slow_into_inline_body` riding along).
     - **True safe API**: unchecked accessors take branded/typed newtypes (`Reg`, `Pc`, `ConstIdx`, `SiteIdx`) constructible only inside the single `#[allow(unsafe_code)]` module from verifier-established facts (operand read from a verified instruction, verified jump target, or successor of a non-terminator); anything outside a verified field uses a checked accessor.
     - **One exhaustive operand-kind table** (no `_ =>` wildcard, covering every `RegOp` including flag-dependent `SetProp` and `UpdateLocal`) driving both the verifier and the typed accessors, plus a unit test walking every `RegOp`.
     - AGENTS.md `unsafe` rules: single `#[allow(unsafe_code)]` module, `// SAFETY:` on every block, `debug_assert!` mirrors, Miri tests (including segment-break window re-formation across storage reallocation), release-mode malformed-`RegCode` rejection tests, ASan release `compare-qjs.sh`, zero per-instruction bookkeeping beyond the fetch, and separate construction-check cost measurement on `meriyah/parse` and eval-heavy cases.
     - **Debug depth recovery**: resolve the `3b23b5ac` debug-depth regression so debug `forEach`/`map`/`reduce`/`yield_star` are all `>=` `main` (`1043`/`1014`/`1058`/`474`).
     - **Gate before measuring**: codegen report vs `3b23b5ac` — `regs_ptr` stays callee-saved, `(%rbp)` ops do not rise, hot size / calls / stack-argument count do not rise, zero bounds-check pads in the hot loop. Then 9-pair iMac screen vs `3b23b5ac` on the 37 cases.
  2. **S11.5 — H1 branchy 3-way numeric path** on top of S11.4 (both `Int32`, then `f64`/`f64`, then mixed; replacing S11.2's branchless `blendvpd` mixed-number path). Codegen report + 9-pair screen vs S11.4. `S11.3 FastReturn` stays out of this round.
  3. **Preview & stopping rule**: 3-block preview of the final head against current `origin/main` (recording exact base SHA) — development, external, broad+sentinel, and 86-case portfolio all `< 1.000`, valid blocks, no heavy intruders; plus complete Test262 `--all --exact --engine both` once on the final head (`0` gaps, `0` lost passes). Never run held-out; stop and report if any gate or the preview fails (do not revert, do not start another design).

---

## S11.4 Implementation & Codegen-Gate Stop (`6a1047b3`)

- **Commit**: `6a1047b3` (`Add sound branded verified views inside Vm::dispatch (S11.4)`), built directly atop `3b23b5ac` (`dec22458` docs) with zero `'frame` split, zero `DispatchCtx`, zero new out-of-line handlers, and zero extra refactors (`this_receiver` / `get_slow_into_inline_body` omitted).
- **Typed-index API** (`crates/qjs-runtime/src/bytecode/vm/unchecked.rs`, sole `#[allow(unsafe_code)]` module; tests in `#![deny(unsafe_code)]` `unchecked_tests.rs`):
  - Single exhaustive `const fn op_spec(op: RegOp) -> OpSpec` (137 variants, zero wildcards) driving both `VerifiedInsts::verify` and compile-time `const { assert!(...) }` checks in `OpInst<'s, 'c, const OP: u8>`, `StoreOrAssignInst<'s, 'c>`, and `GetNamedInst<'s, 'c>`.
  - Invariant lifetime brand `Brand<'s>` minted once per `enter_segment` call after checking `entry_pc < insts.len()`, `regs.len() >= num_registers`, and all verified table lengths; produces 8-byte release `CodeRef<'s, 'c>`, 8-byte `RegWindow<'s, 'r>`, `VerifiedTables<'s, 'c>`, and `Pc<'s>`.
  - Unchecked accessors accept only module-minted branded newtypes (`Pc<'s>`, `AfterPc<'s>`, `Reg<'s>`, `ConstIdx<'s>`, `NamedGetSiteIdx<'s>`, `NamedSetSiteIdx<'s>`, `GlobalCacheIdx<'s>`); computed indices (`CallResolved`'s `b + 1`) use checked `RegWindow::get_checked`.
  - Single `match fetched.op()` jump table with `fetched.narrow::<OP>()` (all 40 single-op narrow checks + `narrow_store_or_assign` constant-fold to zero instructions in release; 3 multi-op arms retain cold mismatch pads), advancing `after_pc = pc + 1` once up front (`AfterPc<'s>`) and exiting `'dispatch` via `SegmentExit<'s>` + one `code.inst_copy_prev(after)` outside the loop.
- **Debug frame & depth recovery**: `enter_segment` and `DispatchSegment::run` carry `#[cfg_attr(debug_assertions, inline(never))] #[cfg_attr(not(debug_assertions), inline(always))]`, popping the unoptimized `'dispatch` frame before `'frame` invokes recursive callbacks in debug builds while staying 100% single-function (`outlined: (none)`) in release:
  - Debug `Vm::dispatch::<false>`: **`2,480 B`** (`-1,184 B` vs `3b23b5ac`'s `3,664 B`, `-784 B` vs `main`'s `3,264 B`); `Vm::dispatch::<true>`: **`2,464 B`** (`-1,648 B` vs `4,112 B`).
  - Debug depths (`6a1047b3`): **`forEach 1163`** (`main` `1043`), **`map 1128`** (`1014`), **`reduce 1138`** (`1058`), **`yield_star 491`** (`474`) — all `>= main`. Release depths: `5278 / 5010 / 5107 / 4519`.
- **iMac `x86_64` codegen gate (`20261206T160351Z-t077-s114-codegen6`, `6a1047b3` vs `3b23b5ac` `20261206T155536Z-t077-s114-codegen5`) — FAILED on `regs_ptr_callee_saved`**:
  - `total span`: **`18,608 B`** (`-640 B` vs `19,248 B`); `hot_body_bytes`: **`13,144 B`** (`-780 B` vs `13,924 B`); `prologue_subq`: `360 B` (`+16 B` vs `344 B`).
  - `(%rbp)` stack ops: **`430`** (`-14` vs `444`; hot loop `263` vs `277`); `pushq` stack args: **`50` hot / `64` total** (`-3` vs `53` / `67`); hot `callq`: `63` vs `61` (`+3` `encoded_canon_nan_cold` moved into hot span, `+1` `eval_float_binary_code_ool`, `-1` `try_binary_const_miss`, `-1` `try_fast_get_named_same_reg`).
  - Hot-loop bounds-check pads: **`0`** (all 5 `panic_bounds_check` + 1 `reg_index_oob` + 4 `slice_index_fail` are exclusively in the `'frame` outer tail).
  - Residency at loop top (`0x1000c86c8`, `-2` insns vs `3b23b5ac`): `pc = %r13` (callee-saved), `code_ptr = %r14` (callee-saved), `inst_ptr = %rbx` (callee-saved), `%r12` and `%r15` free at loop top, **`regs_ptr = %r11` (CALLER-SAVED, SPILLED to `-48(%rbp)`, `[FAIL]` `regs_ptr_callee_saved: False`)**.
  - **Root cause**: Once `regs_len` (previously `%r11`) and `code_len` (previously `%r13`) are removed, LLVM 22's `RAGreedy` consistently splits loop-invariant `regs_ptr` (reload-only, 0 stores) into caller-saved `%r10`/`%r11` + `-48(%rbp)` (`76` hot reloads, including clobbering `%r11` with `movabsq $INT32_TAG, %r11` and reloading `movq -48(%rbp), %r11` on every `CmpLtJumpFalse` / `CompareJumpFalse` iteration) while giving `%r12` (`70` writes) and `%r15` (`79` writes) to arm-local temporaries across calls. Reproduced across 5 S11.4 builds (`46f758fc`, `bef2068e`, `148f0301`, `6a1047b3`, `c50bb63f`) as well as Design 2 Attempt 2 (`2f208315`).
- **Isolated `VerifiedInsts::verify` construction cost** (`aarch64` release, `46f758fc`, same `op_spec` verifier as `6a1047b3`): `meriyah/parse` `0.021%` (`336.2 µs` / `1,570.2 ms`, `481` bodies, `50,511` insts, `6.66 ns/inst`), `lodash/transform` `0.058%` (`529.4 µs`, `2,995` bodies), `js-yaml/document` `0.013%` (`144.8 µs`), `eval` direct (5,000 small) `0.396%` (`108.2 µs`), `new Function` (2,000 loop fns) `0.351%` (`103.7 µs`), `eval` medium (500 loop fns) `0.312%` (`43.0 µs`).
- **Correctness verified at `6a1047b3`**: `./scripts/check.sh` PASS; `QJS_CLI_PROFILE=release ./scripts/compare-qjs.sh` 349/349 PASS; Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check`) on `bytecode::vm::unchecked` 7/7 PASS; `cargo test --release -p qjs-runtime --lib bytecode::vm::unchecked` 7/7 PASS; ASan release `compare-qjs.sh` 349/349 PASS (0 errors).
- **Stopping rule**: Stopped before S11.4 iMac screen, S11.5, 3-block preview, and full Test262 scan; `6a1047b3` retained unpushed on `agent/t077-exec-core-s11/agy` for lead decision.

---

## Lead Gate Waiver, S11.4 Screen, S11.5 (H1), Merge & 3-Block Preview (`147c91a6`)

- **Lead waiver (`2026-12-06`)**: Lead waived the two failed S11.4 pre-measurement codegen gate items (`regs_ptr_callee_saved`, hot `callq +2`) **for measurement only** — rationale: the codegen gate is a proxy for the measured result, Design 2 `(a2)` also had caller-saved `regs_ptr` while still delivering `-2.7%` development instructions, and S11.4 reduced total `(%rbp)` ops (`444 -> 430`) and shrank the hot span (`-780 B`). Option 1 selected: screen S11.4 (`6a1047b3` vs `3b23b5ac`), then if all 3 instruction geomeans `< 1.000` and no wall geomean `> 1.005`, add S11.5 on top, merge `main` (`1b3ed6e3`), run the 3-block preview vs `1b3ed6e3`, and run complete Test262 once on the final head.
- **S11.4 9-pair iMac screen (`20261206T162910Z-t077-s114-screen`, `6a1047b3` vs `3b23b5ac`, 37 cases + `bitops-nsieve-bits`) — PASS on all 3 lanes**:
  - **Development (10)**: insns **`0.9795`** / wall **`0.9833`** (`big.js 0.9409/0.9119`, `matter-js 0.9414/0.9661`, `lodash 0.9918/0.9768`, `diff 0.9820/0.9731`, `meriyah 0.9863/1.0001`, `immutable 0.9932/0.9910`, `js-yaml 0.9793/0.9987`, `moment 0.9916/1.0080`, `papaparse 0.9992/1.0085`, `graphlib 0.9917/1.0031`).
  - **External (14)**: insns **`0.9791`** / wall **`0.9831`** (`math-partial-sums 0.9810/0.9622`, `imaging-darkroom 0.9659/0.9236`, `imaging-desaturate 0.9553/0.9499`, `3d-morph 0.9686/0.9745`, `imaging-gaussian-blur 0.9739/1.0168`, `controlflow-recursive 1.0072/1.0507`); extra `bitops-nsieve-bits`: **`0.9086` insns / `0.9120` wall**.
  - **Broad+Sentinel (13)**: insns **`0.9561`** / wall **`0.9839`** (`branch_arithmetic 0.8816/0.9333`, `local_read 0.9179/0.9471`, `empty_loop 0.9397/1.0003`, `heterogeneous_property_read 0.9391/0.7781`, `plain_function_call 1.0107/1.0750`, `recursive_call_tree 0.9955/1.0437`).
- **S11.5 (`27606c8c`, `Use branchy 3-way numeric pair decoding on mixed Int32/f64 path (S11.5)`)**:
  - Replaced S11.2's two independent `decode_number_unchecked` selects in `NumericWords::decode` and `RawValue::as_number_pair` (`crates/qjs-runtime/src/value/repr/packed.rs`) with `decode_float_pair_branchy` (both `Int32` -> both `f64` -> `Int32`/`f64` -> `f64`/`Int32`), plus `case_27_branchy_number_pair_decode_all_combinations` in `number_matrix_tests.rs`.
  - **Correctness**: `./scripts/check.sh` PASS, release `compare-qjs.sh` 349/349 PASS, Miri on `case_27` PASS.
  - **x86_64 codegen (`20261206T165939Z-t077-s115-screen/out/dispatch_s115.asm`)**: total span `19,072 B` (`+464 B` vs S11.4, `-176 B` vs `3b23b5ac`), hot span `13,616 B` (`loop_top 0x1000c86c0`, `mod32=0`), `prologue_subq 360 B`, `(%rbp)` `453` (`283` hot), `blendvpd 8 -> 2`, raw indirect jumps `6 -> 3`, `pc=%r13`, `code_ptr=%r14`, `inst_ptr=%rbx`, `regs_ptr` spilled (`-48(%rbp)`, `95` hot reloads across `%rcx/%r8/%r9/%rdi/%rdx`), hot `callq 78`, hot `pushq 49` (`62` total), `0` hot bounds-check pads.
  - **9-pair iMac screen (`20261206T165939Z-t077-s115-screen`, `27606c8c` vs S11.4 `6a1047b3`)**:
    - **Development (10)**: insns `1.0006` / wall `1.0019` (`matter-js 0.9855/0.9615`, `big.js 1.0076/0.9846`, `lodash 1.0037/1.0268`, `graphlib 1.0004/1.0168`, `moment 1.0010/1.0115`).
    - **External (14)**: insns **`0.9966`** / wall **`0.9914`** (`imaging-gaussian-blur 0.9785/0.9473`, `imaging-desaturate 0.9978/0.9311`, `gaussian-blur 0.9860/0.9792`, `math-partial-sums 0.9961/0.9918`, `3d-morph 0.9888/1.0109`, `controlflow-recursive 1.0000/1.0010`); extra `bitops-nsieve-bits`: `1.0277/1.0075`.
    - **Broad+Sentinel (13)**: insns `1.0014` / wall **`0.9840`** (`branch_arithmetic 1.0358/0.9392`, `property_read 0.9759/0.9260`, `global_read 1.0030/0.9528`, `local_read 1.0127/1.0118`, `empty_loop 1.0092/1.0016`, `plain_function_call 0.9975/0.9921`, `recursive_call_tree 1.0053/1.0015`, `heterogeneous_property_read 0.9926/1.0023`).
- **Merge `main` (`1b3ed6e3`) -> `147c91a6`**: single merge commit resolving only `tasks/T077-core-rebuild.md`.
  - **Correctness on `147c91a6`**: `./scripts/check.sh` PASS (`2,442` runtime tests, `5,176` Test262 subset); release `./scripts/compare-qjs.sh` 349/349 PASS; complete Test262 (`QJS_CLI_PROFILE=release QJS_AGENTS=1 ./scripts/test262-baseline.sh --engine both --all --no-fail`): **`42,672 / 42,672` quickjs-rust PASS, `0` fail, `0` timeout, `0` gaps (`quickjs-ng.pass.quickjs-rust.nonpass: 0`), `0` lost passes** (`quickjs-ng: 42,602 pass / 70 fail`).
  - **Final debug frames & 4 recursion depths (`147c91a6`, `aarch64`)**: `Vm::dispatch::<false>` `2,480 B`, `Vm::dispatch::<true>` `2,464 B`; debug **`forEach 1163`** (`main 1043`), **`map 1128`** (`1014`), **`reduce 1136`** (`1058`), **`yield_star 490`** (`474`) — all `>= main`; release all 4 reach `4096 cap`.
- **3-block quiet iMac preview (`20261206T173003Z-t077-s11-repair-preview`, `147c91a6` vs `main` `1b3ed6e3`)**:
  - `3/3` valid blocks on every lane, `0` heavy intruders (`intruders.log = 0 B`), `measurement_issues: []`:
    - **Development (10)**: **`1.0019`** (`1.4504×` QuickJS-NG) — **MISSES `< 1.000` by `+0.0019`** (`big.js 0.8595`, `diff 0.9597`, `meriyah 0.9949`, `js-yaml 1.0134`, `matter-js 1.0228`, `lodash 1.0263`, `immutable 1.0284`, `moment 1.0337`, `graphlib 1.0389`, `papaparse 1.0572`).
    - **External (45)**: **`0.9520`** (**`0.9675×` QuickJS-NG**) — **PASS** (`bitops-nsieve-bits 0.6604`, `math-partial-sums 1.0201`, `3d-morph 1.0246`, `imaging-gaussian-blur 1.0658`, `controlflow-recursive 1.0697`).
    - **Broad+Sentinel (31)**: **`0.9650`** (`broad 0.9527`, `sentinel 1.0177`; `1.1606×` QuickJS-NG) — **PASS** (`branch_arithmetic 0.6657`, `local_read 0.7820`, `empty_loop 0.8001`, `heterogeneous_property_read 0.9218`, `plain_function_call 1.0282`, `recursive_call_tree 1.0475`).
    - **86-case Portfolio**: **`0.9623`** (`1.0829×` QuickJS-NG) — **PASS**.
  - **Stopping rule**: Stopped and reported to lead without reverting (`147c91a6` retained unpushed on `agent/t077-exec-core-s11/agy`; held-out untouched). Note that S11.5 vs S11.4 was `+0.0019` on Development wall (`1.0019`, with `lodash 1.0268` and `graphlib 1.0168`) while External was `-0.86%` (`0.9914`) and Broad+Sent `-1.60%` (`0.9840`).

---

## Formal 30-Block Result & Lead Decision (`d1b942ce` vs `main` `1b3ed6e3`)

- **Formal 30-block (`20261206T182804Z-t077-s11-formal-b30`) — FAILED Stage contract on Development**:
  - **Development (10)**: **`1.0012`** (8/10 cases lose with tight intervals: `lodash 1.025`, `immutable 1.021`, `moment 1.026`, `papaparse 1.040`, `matter-js 1.026`, `graphlib 1.024`, `meriyah 1.012`, `js-yaml 1.011`; only `big.js 0.867` and `diff 0.972` win).
  - **External (45)**: `0.9518`; **Broad+Sentinel (31)**: `0.9600`; **86-case Portfolio**: `0.9604`.
  - **Call/closure & float regressions across lanes**: `controlflow-recursive 1.063`, `recursive_call_tree 1.049`, `captured_read 1.069`, `capturing_closure_call 1.057`, `function_call_two_args 1.043`, `imaging-gaussian-blur 1.060`, `bitops-bitwise-and 1.052`.
- **Lead decision (`2026-12-06`)**:
  - **Stage 11 is NOT merged**; `agent/t077-exec-core-s11/agy` is retained intact as historical record (`Int32` S11.2 + S11.5 parked until S11V lands).
  - **Next unit S11V (`agent/t077-exec-core-s11v/agy` from `main` `1b3ed6e3`)**: port **verified views alone** (S11V.1 verified views + S11V.2 debug-frame fix, without S11.1/S11.2/S11.5), settle the call-path wall loss on `main` via 9-pair screen + disassembly + one repair round if present, and run a 3-block preview against `1b3ed6e3`.




