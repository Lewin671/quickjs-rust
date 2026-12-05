# T077 Stage 10 Fresh Attribution (`main` `6c3af86e`), Stage 9 Regression Audit, and 5-Candidate Pricing

Fresh post-Stage-9 attribution of `main` (`6c3af86e`, accepted Stage 9 opaque 8-byte NaN-boxed `Value` + 12-byte `HeapHeader`/`HeapRc`/`HeapWeak`), paired instruction/wall regression audit vs Stage 8 (`a7678211`), QuickJS-NG (`f7830186`) gap breakdown, x86_64 release disassembly, and fresh 86-case deterministic `perf-counters` & type-distribution probes driving the frozen [Stage 10 proposal](../../proposals/T077-exec-core-stage10.md). Compact machine-verified data lives in [summary.json](summary.json); raw `.sample` captures, receipts, and `.asm` dumps stay in `outputs/imac-bench/20261205T151214Z-t077-s10-main-profile/out/`. **Held-out was never read, listed, run, profiled, or used for scope selection.**

> **Cycle-counter note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every hardware-counter figure in this report uses **retired instructions and wall time only**.

---

## 1. Provenance & Method

- **Measured `main` revision**: `6c3af86e322db43589c31c7418e7f0bc21681f55` (`6c3af86e`, Stage 9 merge), canonical release binary via `qjs_build_revision` (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Binary identities**: `6c3af86e` `SHA-256 = f8249e4abfeb7e4e170470c5c051a9d0adfd133110b617b7202027e3a22ab3d1` (`6,125,700 B`); Stage 8 base `a7678211` `SHA-256 = 8025a924b0d9a164dc07ae76b6fa8a8f2b8ea98b11ff344f1ff6d3a34ed6ce1f` (`6,185,804 B`); QuickJS-NG `f7830186` `SHA-256 = 919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40` (`1,447,872 B`), `rustc 1.95.0 (59807616e 2026-04-14)`.
- **Quiet iMac job**: `20261205T151214Z-t077-s10-main-profile` (`--timing`, Intel Core i7-10700 @ 2.90 GHz, 32 KiB L1i, macOS 12.6 `21.6.0`, exit 0 after 600 s, **0 lines in `intruders.log`**).
  - `/usr/bin/sample` at 1 ms across **34 cases** on `6c3af86e` (all 10 development, 12 external [top 8 vs NG + 2 Stage 9 regressions + `gaussian-blur` + `regexp-dna`], 12 broad+sentinel [all 7 Stage 9 broad regressions + top call gaps]), plus QuickJS-NG samples on all 10 dev + 12 external cases. **100.00% self-sample conservation** verified on every single `.sample` capture (`17,073` Rust dev, `10,905` Rust profiled ext, `40,705` Rust profiled broad+sentinel).
  - Single-shot retired instructions + wall across **all 45 external cases** (`6c3af86e` vs QuickJS-NG).
  - **5 alternating pairs** (`6c3af86e` vs `a7678211`) on retired instructions + wall across all 10 Stage 9 regressions.
  - **N→2N op-family instruction & wall increments** (`6c3af86e` vs `a7678211` vs QuickJS-NG) across 15 `broad-micro` cases.
  - Full symbol tables (`4,739` symbols) and 57 candidate / 11 base x86_64 `.asm` disassemblies.
- **Fresh 86-case local deterministic probes**: Built locally at `6c3af86e` with `--features perf-counters` plus throwaway instrumentation across **all 86 selection cases** (10 dev, 45 external, 25 broad, 6 sentinel; zero timing; `crates/` reverted cleanly immediately after capture).

---

## 2. How Stage 9 Reshaped the Profile (`c4a04317` → `6c3af86e`)

### 2.1 Self-Time Bucket Share Across All Three Selection Lanes (100.0% Conserved)

| Bucket | Dev Mean % (`6c3af86e`) | Dev Pooled % | **Dev Excl-Top1 Pooled %** | Dev Top1 Share | Δ Dev Mean vs S8 (`c4a04317`, pp) | Prof Ext (12) Mean / Pooled / **Excl-Top1** | Prof Broad+Sent (12) Mean / Pooled |
|---|---:|---:|---:|---|---:|---|---|
| `dispatch_loop_body` | **41.03%** | 36.58% | **39.42%** | `moment` (23.0%) | +2.62 | 59.70% / 59.91% / **58.32%** | 77.45% / 75.49% |
| `named_property_ic` | **13.87%** | **16.00%** | **13.62%** | `moment` (39.1%) | +1.35 | 2.20% / 1.74% / **1.00%** | 2.59% / 1.31% |
| `call_return_frame_setup`\* | **7.98%** | **8.49%** | **7.79%** | `moment` (34.4%) | −1.72 | **8.57% / 7.23% / 6.61%** | **9.27% / 15.81%** |
| `builtins_natives` | **7.33%** | **8.61%** | **5.77%** | `papaparse` (39.3%) | +0.25 | 8.26% / 7.01% / **0.07%** (`regexp-dna` 99.1%) | 0.00% / 0.00% |
| `allocation` | 4.87% | 5.15% | 5.20% | `moment` (27.8%) | +0.12 | 0.81% / 0.93% / 0.80% | 0.27% / 0.42% |
| `keyed_array_access` | 2.92% | 2.47% | 2.11% | `diff` (25.8%) | +0.65 | 6.54% / 8.72% / **5.45%** | 0.00% / 0.00% |
| `gc_weak` | 2.21% | 1.75% | 1.07% | `meriyah` (43.3%) | +0.68 | 0.12% / 0.17% / 0.12% | 0.03% / 0.01% |
| `string_ops` | 1.02% | 1.19% | 1.07% | `moment` (35.8%) | 0.00 | 0.11% / 0.08% / 0.05% | 0.00% / 0.00% |
| **`value_clone_drop`** | **0.51%** | **0.64%** | **0.47%** | `moment` (47.7%) | **−6.26** | **0.13% / 0.13% / 0.09%** | **0.00% / 0.00%** |
| `parser_compile` | 0.48% | 0.41% | 0.34% | `lodash` (22.9%) | −0.13 | 0.90% / 1.81% / 1.06% | 0.00% / 0.00% |
| `other` (all sub-buckets) | **17.77%** | **18.71%** | **18.30%** | `moment` (30.1%) | +2.42 | 12.66% / 12.29% / **7.63%** | 10.39% / 6.96% |

- \*`other` sub-breakdown on Development (Mean / Pooled): `bindings_cells_globals` **`6.07% / 5.97%`**, `vm_ool_arith_cmp_unary` **`2.95% / 3.17%`**, `run_general_rare_dispatch` `0.58% / 0.63%`, `true_misc` `8.16% / 8.93%` (which still contains `1.80%` pooled of call/return transition helpers: `try_zero_copy_general_native_call` `0.56%`, `handle_call_or_return_miss` `0.32%`, `load_active_from_cold` `0.28%`, `clone_current_bytecode` `0.22%`, `resolve_frame_bytecode_and_realm` `0.21%`, `settle_return_to_caller` `0.21%` — bringing total call/return/frame self-time to **`10.29%` Dev pooled / `~9.5%` excl top1**!).
- **Headline post-Stage-9 shift**: `value_clone_drop` collapsed from `6.77%` mean (`6.88%` pooled, #2/#3/#11 overall symbols) to **`0.51%` mean (`0.64%` pooled)** (`−6.26 pp`). Total Dev retired instructions fell `202.16B → 190.20B` (**−5.92%**; `173.8` insns/op vs `184.7`), quiet Dev wall fell `20,838 ms → 18,117 ms` (**−13.06%**), and formal 30-block Dev vs NG improved `1.7897× → 1.5682×`. On all 45 External cases, pooled retired instructions are `432.30B` vs QuickJS-NG `397.74B` (`1.0869×` pooled, `1.0575×` geomean insns, `1.0408×` formal wall).

### 2.2 Top 25 Development Symbols at `6c3af86e` (10 Cases, 17,073 Self Samples)

| Rank | Symbol | Size | Self Mean % | Self Pooled % | **Excl-Top1 Pooled %** | Incl Mean % | Top1 Case (% of Sym) | Bucket |
|---:|---|---:|---:|---:|---:|---:|---|---|
| 1 | `Vm::dispatch::<false>` | `21,120 B` | **40.36%** | 35.92% | **38.66%** | 91.52% | `moment` (23%) | Dispatch Body |
| 2 | `allocator::Pool::with::<allocate>` | — | 2.05% | 2.34% | 2.30% | 2.31% | `moment` (30%) | Allocation |
| 3 | `FirstMatcher::match_pattern` | `6,112 B` | **1.84%** | 2.23% | **1.25%** | **5.69%** | `papaparse` (49%) | Builtins (RegExp) |
| 4 | `Vm::try_fast_call_local` | `3,808 B` | **1.81%** | **1.85%** | **1.71%** | 2.22% | `moment` (34%) | Call/Frame |
| 5 | `regexp::matcher::atom_end` | `1,168 B` | **1.21%** | 1.37% | **0.70%** | 1.31% | `papaparse` (53%) | Builtins (RegExp) |
| 6 | `FirstMatcher::match_group_once_to` | `1,872 B` | **1.16%** | 1.42% | **0.85%** | 3.20% | `papaparse` (46%) | Builtins (RegExp) |
| 7 | `Vm::call_with_discard` | `3,424 B` | **1.15%** | **1.22%** | **1.13%** | 1.71% | `moment` (34%) | Call/Frame |
| 8 | `inline_data::try_captured_cell_load` | `480 B` | **1.02%** | **1.13%** | **1.00%** | 1.74% | `moment` (37%) | Bindings/Cells |
| 9 | `inline_props::try_fast_get_method_named` | `1,744 B` | 0.91% | 1.19% | **0.92%** | 1.43% | `moment` (45%) | Named Prop IC |
| 10 | `inline_props::try_fast_set_named` | `3,984 B` | 0.86% | 0.80% | 0.47% | 1.24% | `matter-js` (46%) | Named Prop IC |
| 11 | `Vm::call_resolved_with_discard` | `4,032 B` | **0.81%** | **0.86%** | **0.84%** | 0.98% | `moment` (30%) | Call/Frame |
| 12 | `allocator::Pool::with::<release>` | — | 0.80% | 0.79% | 0.84% | 0.99% | `moment` (24%) | Allocation |
| 13 | `inline_props::try_fast_get_named_same_reg` | `816 B` | 0.68% | 0.57% | 0.20% | 0.79% | `matter-js` (68%) | Named Prop IC |
| 14 | `Vm::dispatch::<true>` | `22,608 B` | 0.67% | 0.66% | 0.30% | 12.55% | `papaparse` (58%) | Dispatch Body |
| 15 | `inline_data::try_fast_global_op` | `12,080 B` | 0.64% | 0.90% | 0.70% | 0.65% | `moment` (45%) | Bindings/Globals |
| 16 | `inline_data::try_store_local_slow` | `592 B` | 0.64% | 0.42% | 0.22% | 0.64% | `diff` (54%) | Bindings/Cells |
| 17 | `inline_data::try_fast_clear_local` | `240 B` | 0.63% | 0.59% | 0.19% | 0.85% | `diff` (72%) | Bindings/Cells |
| 18 | `Vm::eval_load_local_op` | `1,552 B` | 0.62% | 0.43% | 0.38% | 0.62% | `immutable` (20%) | Bindings/Cells |
| 19 | `Vm::load_local_slow` | `4,960 B` | 0.61% | 0.58% | 0.47% | 0.62% | `immutable` (27%) | Bindings/Cells |
| 20 | `vm_frame_init::prepare_full_frame_into_storage` | `17,184 B` | 0.61% | 0.56% | 0.38% | 1.56% | `immutable` (40%) | Call/Frame |
| 21 | `eval_shared_stack_direct_leaf` | `5,536 B` | 0.54% | 0.39% | 0.26% | 21.46% | `lodash` (37%) | Call/Frame |
| 22 | `NamedStore::read_data_slot` | — | 0.53% | 0.47% | 0.46% | 0.53% | `moment` (31%) | Named Prop IC |
| 23 | `NamedStore::get` | — | 0.53% | 0.65% | 0.63% | 0.96% | `moment` (31%) | Named Prop IC |
| 24 | `_platform_memcmp$VARIANT$Base` | — | 0.52% | 0.53% | 0.53% | 0.52% | `moment` (28%) | Misc |
| 25 | `Vm::handle_segment_miss::<false>` | `4,656 B` | 0.52% | 0.57% | 0.48% | 13.60% | `moment` (40%) | Rare Dispatch |

### 2.3 Remaining Development Gap vs QuickJS-NG (`18,117.0 ms` vs `11,239.3 ms`, `+6,877.7 ms` Net Excess)

| Bucket | Rust Mean % | NG Mean % | Rust (ms) | NG (ms) | Excess (ms) | Share of Net Gap |
|---|---:|---:|---:|---:|---:|---:|
| `other` (Bindings/Cells/Globals + Call-misc + OOL) | 17.77% | 7.79% | 3,381.0 | 948.3 | **+2,432.7** | **+35.4%** |
| `named_property_ic` | 13.87% | 9.35% | 2,883.9 | 880.7 | **+2,003.1** | **+29.1%** |
| `call_return_frame_setup` | 7.98% | 0.66% | 1,526.0 | 86.1 | **+1,439.9** | **+20.9%** |
| `dispatch_loop_body` | 41.03% | 48.66% | 6,658.3 | 5,244.6 | **+1,413.6** | **+20.6%** |
| `builtins_natives` (mostly RegExp) | 7.33% | 2.67% | 1,561.8 | 343.4 | **+1,218.4** | **+17.7%** |
| `gc_weak` + `keyed_array` + `val` + `parser` + `string` | 7.14% | 5.43% | 1,174.5 | 472.7 | +701.8 | +10.2% |
| `allocation` | 4.87% | 25.94% | 931.5 | 3,263.4 | **−2,331.9** | **−33.9%** |

---

## 3. Audit of All 10 Stage 9 Regressions (`6c3af86e` vs `a7678211`) — Refuting One Brief Premise

Five alternating quiet iMac pairs (`s9-regressions-insns.json`; N→2N increments on internal broad cases) separate real `DOUBLE_OFFSET` boxing instruction regressions from pure code-placement effects:

| Case | Formal S9 Wall | 5-Pair Median Insns (`6c3af86e`/`a7678211`) | Exact Δ Insns | 5-Pair Median Wall | Classification | Would `Int32` Fix It? |
|---|---:|---:|---:|---:|---|---|
| **`broad/empty_loop`** | 1.1114 | **`1.1500×`** `[1.1498, 1.1500]` | **`+18.01 insns/it`** | `1.1128×` | **REAL boxing cost** (`120.07 → 138.07` insns/it) | **Yes** (`−18` insns/it) — **contradicts brief!** |
| `broad/local_read` | 1.1262 | **`1.1439×`** `[1.1438, 1.1440]` | **`+38.02 insns/it`** | `1.1331×` | **REAL boxing cost** (`264.14 → 302.18`) | **Yes** (`−38` insns/it) |
| `broad/global_read` | 1.0626 | **`1.1091×`** `[1.1090, 1.1091]` | **`+36.01 insns/it`** | `1.0917×` | **REAL boxing cost** (+ pre-existing `try_binary_miss/slow` 49%) | **Partial** (`−36` insns/it; `try_binary_slow` stays) |
| `broad/property_read` | 1.0995 | **`1.1014×`** `[1.1012, 1.1014]` | **`+69.03 insns/it`** | `1.0982×` | **REAL boxing cost** (`681.52 → 750.54`) | **Yes** (`−69` insns/it) |
| `broad/branch_arithmetic` | 1.0669 | **`1.0683×`** `[1.0681, 1.0687]` | **`+25.04 insns/it`** | `1.0909×` | **REAL boxing cost** (`366.70 → 391.75`) | **Yes** (`−51` insns/it incl. bitwise) |
| `broad/property_write` | 1.0474 | **`1.0318×`** `[1.0318, 1.0319]` | **`+44.06 insns/it`** | `1.0623×` | **REAL boxing cost** (`1,383.93 → 1,428.03`) | **Partial** (checksum overflows `i32` at `i=65,536` → >99% mixed!) |
| `kraken/imaging-desaturate` | 1.0899 | **`1.0354×`** `[1.0352, 1.0361]` | **`+1,142.32 M insns`** | `1.0859×` | **REAL boxing cost** (192M numeric + 128M computed-prop) | **Mixed** (`128M` arr index wins; **`61%` of 171M arith is `f64`**!) |
| `kraken/imaging-darkroom` | 1.0159 | `1.0076×` `[1.0069, 1.0089]` | `+192.00 M insns` | `1.0075×` | Mild boxing cost | **No — REGRESSES** (`79%` mixed+f64!) |
| `ss/bitops-bitwise-and` | 1.0231 | `1.0058×` `[1.0057, 1.0060]` | `+5.46 M insns` | `1.0236×` | Tiny boxing cost + placement (43% `try_fast_global_op`) | **Tiny** (`−1.6%` insns; dominated by `try_fast_global_op`) |
| **`broad/many_locals_call`** | 1.0526 | **`0.9790×`** `[0.9789, 0.9791]` | **`−59.17 insns/it`** | `1.0302×` | **PURE placement/IPC** (fewer insns than Stage 8!) | **No** (already `−2.1%` insns!) |

**Direct refutation of brief premise**: The brief stated "`empty_loop` at `1.111` with `1.0000` instructions is a placement effect, not a boxing cost". That `1.0000` instruction ratio was **Stage 8 vs Stage 7** (`1.037` wall at `1.0000` insns), NOT Stage 9. In Stage 9, `empty_loop` genuinely increased by **`+18.01` instructions/iter (`1.1500×`)**! Disassembly of `01-_b0__.asm` (`1000cadf4–1000cae6f`) proves why: `UpdateLocal` (`i++`) emits **five 10-byte `movabsq` instructions** (`+DOUBLE_OFFSET`, `-DOUBLE_OFFSET`, `CANON_NAN`, `TAG_IMM_BASE`, `+DOUBLE_OFFSET`) plus `ucomisd`/`jp` and GPR↔XMM transfers (`+12` insns vs Stage 8), and `CmpLtJumpFalse` adds `+6` insns (`12 + 6 = +18` exact!). Meanwhile, **`broad/many_locals_call`** is the regression that actually retired **fewer** instructions (`0.9790×`, `−59.17` insns/it) and is pure placement/IPC.

**`dispatch::<false>` disassembly audit (`6c3af86e`)**: `21,120 B` (**only `384 B` below `21,504 B` budget**), `subq $376`, `4,832` insns, `40×` `movabsq DOUBLE_OFFSET` + `94×` `movabsq TAG_IMM_BASE` (`1,340 B` of 10-byte constant loads!), `52× ucomisd`, `12× jp`, `97× panic_bounds_check`, `9×` indirect jumps, `0× shl $4`.

---

## 4. Fresh Numeric/Type Distributions Across All 86 Selection Cases (`6c3af86e`)

Measured fresh on `6c3af86e` (never reusing Stage 9's numbers):

| Lane | Add/Sub/Mul Total | Both `i32` (`i32_ok`) | Mixed (`i32`, `f64`) | Both `f64` | Update (`i32_ok`) | Cmp (`both_i32`) | Bitwise (`both_i32`) | `array_index` (`hit_i32`) | `store_num` (`is_i32` / `-0.0` / `NaN`) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| **Dev (10)** | `88.99M` | 52.5% (**51.9%**) | **23.1%** | **24.4%** | `20.55M` (100%) | `66.74M` (76.0%) | `5.65M` (85.8%) | `110.63M` (95.7%; **`66.4%` `big.js`**) | `128.92M` (70.7% / `2.52M` / `130`) |
| **External (45)** | `1,255.39M` | 53.7% (**53.3%**) | **9.7%** | **36.6%** | `137.95M` (100%) | `188.84M` (94.7%) | `236.77M` (95.5%) | `737.97M` (100%; `28.8%` `gauss-blur`) | `1,599.81M` (63.7% / `3.38M` / `212K`) |
| **Broad (25)** | `32.20M` | 88.3% (88.3%) | 11.7%\* | 0.0% | `12.70M` (100%) | `12.90M` (100%) | `1.20M` (100%) | `4.00M` (100%) | `34.00M` (88.9% / `0` / `0`) |
| **Sentinel (6)** | `78.45M` | 99.1% (99.1%) | 0.9% | 0.0% | `1.20M` (100%) | `26.60M` (100%) | `1.00M` (100%) | `1.00M` (100%) | `79.45M` (99.2% / `0` / `0`) |

\*At formal iteration counts (`5M–15M`), triangular-checksum broad micros (`property_write`, `array_write`, `plain_function_call`, `method_call`, `captured_read`) overflow `i32::MAX` at `i = 65,536`, making `>99.5%` of their checksum additions mixed `(f64, i32)`. On Development, `matter-js/simulate` (`54.63M` arith = `61.4%` of Dev!) is `23%` `i32_ok`, `37%` mixed, `40%` both-`f64` (`77%` non-`i32`!). On External, **8 major float-heavy cases** are `52%–82%` mixed+`f64`: `imaging-desaturate` (`62%`), `imaging-darkroom` (`79%`), `audio-oscillator` (`71%`), `audio-fft` (`75%`), `audio-dft` (`67%`), `audio-beat-detection` (`75%`), `jetstream3/gaussian-blur` (`82%`), `math-partial-sums` (`65%`).

---

## 5. Five Candidates Priced Separately (With Single-Largest-Contributor-Excluded Figures)

Every candidate is priced from exact `6c3af86e` dynamic counts (`probe_counters_86.json`) and x86_64 instruction deltas (`disasm/*.asm`), reporting both pooled and **excluding single largest contributor**:

| Candidate | Type-Dependent? | Dev (10) Priced Insns (Pooled / **Excl-Top1**) | Dev Top1 (% of Gain) | External (45) Priced Insns (Pooled / **Excl-Top1** / Mean) | Broad+Sentinel (31) Impact | `dispatch::<false>` Size (`384 B` Headroom) | Verdict |
|---|---|---|---|---|---|---|---|
| **C1: `Int32` immediate (`0xffff_0000_xxxx_xxxx`)** | **Yes** (`51.9%` Dev / `53.3%` Ext arith `i32_ok`; `47.5%`/`46.3%` mixed+f64) | **`−1.36%`** / **`−0.62%`** (`−1.69%` mean) | **`big.js/arith` (57.4%!)** | **`−5.64%`** / **`−6.20%`** / `−5.27%` mean (**broad external win**, conditional on inline `f64`; **8+ float cases risk `+10–25%`** if `f64` outlined!) | Recovers 6/7 broad S9 regr (`empty_loop` −13%, `local_read` −13%, `property_read` −9%, `branch_arith` −13%); **NOT `many_locals_call`** | **BLOWS BUDGET (`+1,800–2,600 B`)** — 4–6× over `384 B` headroom! | **REJECT** (blocked by `dispatch::<false>` `384 B` headroom forcing an unacceptable trade-off against inline `f64`; Dev concentration is a secondary mark) |
| **C2: Safe-Rust RegExp Compiled Bytecode (`FirstMatcher`)** | No (pattern syntax) | Self: `6.35%` mean / `7.57%` pool (**`4.83%` excl `papaparse`**); Priced wall **`−3.5% to −4.5%`** (**`−2.5% to −3.0%` excl-top1**); insn floor `−1.76%` / `−1.15%` | `papaparse/csv` (42.2% of self) | **`−0.28%`** pooled / **`−0.04%` excl-top1** (`−1.78%` mean; **38/45 cases = 0 calls!**; **`regexp-dna` = 87.0% of gain / 99.9% of profiled self!**) | **`0.00%`** (`0/31` cases) | `0 B` (orthogonal to VM) | **DEFER as orthogonal RegExp unit** (fails External concentration `87%` in 1 case; `0%` Broad+Sent) |
| **C3: `broad/global_read` + `GlobalBindingCache` / `try_binary_miss`** | No (binding kind) | **`−0.18%`** / **`−0.12%`** (`−0.14%` mean) — below noise! | `moment/dates` (45.8%) | **`−1.55%`** / **`−0.65%`** (`−0.50%` mean; **`imaging-gaussian-blur` = 74.5%!**) | Fixes `global_read` (`−13–20%`), `top_level_function_call` (`−15–25%`) | `0` to `−200 B` | **REJECT standalone** (Dev ceiling `−0.18%` below noise; `try_binary_miss` folded into S10.3) |
| **C4: Direct-Leaf Call / Return / Frame-Setup + Captured-Cell Streamlining** | **No** (JS calls & upvalues across all types) | **`−2.44%`** / **`−2.36%`** (`−2.46%` mean; **9/10 cases win, 0 regress!**); wall **`−2.4% to −3.4%`** (**`−2.3% to −3.3%` excl-top1**) | `moment/dates` (**only 23.8%!**) | **`−1.30%`** / **`−1.06%`** (**`−1.93%` equal-case mean, `~−1.7%` excl-top1; 0 regress!**; hits #2–#4, #6–#8 vs NG + reverses `imaging-darkroom`!) | **Hits ALL TOP 12 Broad+Sentinel gaps vs NG** (`−8% to −18%` on calls/closures/global_read; **0 numeric-loop risk!**) | **`−200` to `+150 B`** (stays `<= 21,504 B`; shrinks 4× call helpers `14.8 KiB → ~6 KiB`!) | **SELECT FOR STAGE 10** (broadest general win across all 4 lanes; 100% safe Rust!) |
| **C5: Named Property IC & `NamedStore` Streamlining** | Mild (shape/proto) | **`−1.16%`** / **`−0.89%`** (`−0.98%` mean; fragmented across 15+ symbols `<= 1.19%` each) | `matter-js` (32.5%) | **`−0.90%`** / **`−0.95%`** (`−0.60%` mean) | `−3% to −8%` on `property_read/write`, `method_call`, `heterogeneous_property_read` | `0` to `−300 B` | **DEFER to Stage 11** (half C4's return on every lane without forbidden `RefCell` removal) |

### Key Structural Root Causes Found Inside C3 & C4 at `6c3af86e`

1. **Why 66%–98.5% of direct-leaf calls hit `#[cold] stage_non_identity_direct_leaf_args` (C4)**: `compiler_function.rs:31-34` declares captured lexical slots at `0..K` *before* `compile_function` declares parameters at `K..K+P`. Because `param_slots_are_identity` checks `slot == idx`, **every capturing closure in every real library** misses the inline path and calls a `#[cold]` far-section helper (`9.93M` Dev / `7.76M` Ext / `25.60M` Sentinel = `3.04%` of `recursive_call_tree` alone!) that re-chases `prefix[0] -> as_function -> bytecode -> direct_leaf_template -> param_slots`. Generalizing to `contiguous_param_base: Option<u16>` makes ~99% of calls a single contiguous slice move!
2. **Why `try_fast_call_local` is #4 overall on Dev (`1.85%` pooled, `3.29%` Ext, `4.57%` Broad)**: Its prologue burns **40 x86_64 instructions** (`shldq`/`shlq`/`cmovneq` × 3) constructing `u128` bitmasks before checking `ALL_LOCALS_FAST_READ`, calls `classify_borrowed_callee::call_once` OOL twice, and duplicates a `3.8 KiB` (`subq 280`) push body alongside `call_with_discard` (`3,424 B`), `call_resolved_with_discard` (`4,032 B`), and `try_fast_direct_leaf_call_ool` (`3,568 B`) = **`14.8 KiB` of duplicated call code**.
3. **Why a `plain_function_call` round-trip still retires `~935` insns vs QuickJS-NG's `~485`**: Every `CLEAN_SIMPLE` call/return copies `136 B` (`7× u128`) into `ActiveFrameCache` on push, calls `clean_upvalue_meta` OOL on closures, copies `136 B` back in `load_active_from_top`, and chases `prefix[0] -> as_function -> bytecode -> realm` **three times** across push, pop, and `'frame` re-entry.
4. **Why `GlobalBindingCache`'s `fast_layout_id` has `0` hits across all 86 cases (C3)**: `global_fast_id_hits == 0` and `global_prop_cache_cold_hits == 0` on all 86 selection cases! Every cached global read (`9.96M` Dev, `162.81M` Ext) takes `GlobalLoadEntry::RealmCell`, while `broad/global_read` doesn't hit `GlobalBindingCache` at all (`glob_op = 7`) — it hits `try_binary_miss` (`13%`) → `try_binary_slow` (`36%`) `1,000,000` times because `broadGlobalOne` is a `received_upvalue`.
5. **Why `38%` of Dev captured-cell loads miss `try_captured_cell_load` (`10.31M / 27.09M`, C4)**: `CLEAN_SIMPLE_INIT_MASK_BITS = 32` and non-`CLEAN_SIMPLE` frames (`diff/compare` `6.99M`, `papaparse` `1.56M`) miss the fast prefix and fall into `try_captured_cell_load_slow` (`2,128 B`) → `#[cold] try_captured_cell_load_cold` (`1,680 B`).
