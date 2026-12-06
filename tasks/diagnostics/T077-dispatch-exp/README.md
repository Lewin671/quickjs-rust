# T077 Design 2 Validation Experiment — Result (KILLED at Step (a))

Date: 2026-12-06
Branch: `agent/t077-exec-core-s12/agy` (from `8bd1d0a6`; base runtime `3b23b5ac`; unpushed)
Authorizing spec: [T077-dispatch-architecture.md](../../proposals/T077-dispatch-architecture.md) §4 + Lead amendments 1–5.
Raw data: [hot-set.json](hot-set.json), [summary.json](summary.json).  
Follow-up (lead-directed final attempt): [Attempt 2 result (KILLED at Step (a2))](attempt2.md), [attempt2-summary.json](attempt2-summary.json).

## 1. Verdict: KILLED at Step (a)

Step (a) (`43628fb3`, structural refactor alone: `DispatchCtx` + 28-op Level-1 hot core + single uniform 5-register `#[inline(never)] fn dispatch_other`) **decisively triggered BOTH Kill Criterion 1 AND Kill Criterion 2 across all three selection lanes**. Per Lead Amendment 5, execution stopped immediately after Step (a); Steps (b) and (c) were not run, and the branch is held at `43628fb3` + this report for lead review.

| Criterion (§4.3 + Amendment 2) | Threshold | Step (a) (`43628fb3`) Measured | Status |
| --- | --- | --- | --- |
| **Kill 1a**: `regs_ptr` callee-saved | Must stay `True` | **`False`** (evicted to caller-saved `%r11`, mirrored at `-64(%rbp)`) | **KILLED** |
| **Kill 1b**: `(%rbp)` stack ops | Kill `> 260` (Confirm `<= 200`) | **`327`** (from `444`; `code.len()` spilled at `-120(%rbp)`, `regs.len()` `81` ops at `-48(%rbp)`) | **KILLED** |
| **Kill 2 (Development 10 insns)** | Kill `> 1.015` (Confirm `<= 1.005`) | **`1.0857`** (`+8.57%`; wall **`1.1018`**) | **KILLED** |
| **Kill 2 (External 12 / 14 insns)** | Kill `> 1.015` (Confirm `<= 1.005`) | **`1.1062` (12-case) / `1.1126` (14-case)**; wall `1.1243` / `1.1311` | **KILLED** |
| **Kill 2 (Broad+Sentinel 13 insns)** | Kill `> 1.015` (Amendment 2) | **`1.0693`** (`+6.93%`; wall **`1.1171`**) | **KILLED** |
| **Confirm 1**: hot body / calls / stack args | `<= 8,500 B`, `<= 12` hot calls, `0` stack args | `11,294 B` hot body (`15,824 B` total, `-3,424 B`); `24` `'dispatch` calls (`1` `dispatch_other` + `23` `Value` cold leaf calls, **`0` stack args**) | Failed (`11,294 B > 8,500 B`) |
| **Confirm 3**: debug frame & `forEach` depth | `<= 2,200 B` & `forEach >= 1,043` | `forEach = 1051` (**PASS**, above `main` `1043`), `map = 1022` (above `main` `1014`); `Vm::dispatch::<false>` `3,616 B` (`-48 B`), `Vm::dispatch::<true>` `3,616 B` (`-496 B`), `dispatch_other` `1,840 B` | Partial (`forEach` passed, frame size missed) |

## 2. Hot-Set Rule & Counts (Amendment 1)

Committed in [hot-set.json](hot-set.json) (`7c4e8590`) before writing any code.
- **Rule**: Admit a `RegOp` to Level-1 iff **(1)** its fast path executes with **zero out-of-line calls** (32 eligible of 137 `RegOp`s), AND **(2)** its pooled 3-lane mean dynamic share (equal-case mean within each of Development [10], External [14], and Broad+Sentinel [13], averaged equally across the 3 lanes) remains **`>= 0.25%` when its single largest contributing case is excluded (`loo_min_3lane_pct >= 0.25%`)**. Four segment-exit opcodes (`CallGlobal`, `CallLocal`, `New`, `Return`) break directly to `'frame` with zero inline work.
- **Selected Level-1 set (`28` ops)**: `Add`, `AddConst`, `AssignLocal`, `Binary`, `BinaryConst`, `BindingBoundary`, `ClearReg`, `CmpConstStrictEqJumpFalse`, `CmpLtJumpFalse`, `CompareConstJumpFalse`, `CompareJumpFalse`, `Dup`, `GetProp`, `GetPropNamed`, `GetThisPropNamed`, `Jump`, `JumpIfFalse`, `JumpIfTrue`, `LoadConst`, `LoadLocal`, `Mul`, `SetProp`, `StoreConstLocal`, `StoreLocal`, `StrictEqConst`, `Sub`, `Unary`, `UpdateLocal`.
- **Stability**: **4.7× cliff** separating lowest admitted LOO (`Dup`, `0.2793%`) from highest excluded zero-OOL LOO (`RequireObjectCoercible`, `0.0598%`; `ToPropertyKeyForAccess`, `0.0419%`, both single-case artifacts of `big.js/arith`). Zero admitted ops drop below `0.25%` under leave-one-case-out across all 37 cases. Dynamic coverage: **Dev `80.31%`, Ext `82.33%`, Broad+Sentinel `86.05%` (`82.90%` pooled)**.

## 3. Step (a) Correctness, Codegen & Screen Receipts

- **Commit**: `43628fb3` (`Split Vm::dispatch into 28-op Level-1 hot core and uniform dispatch_other (Step a)`), 100% safe Rust.
- **Pre-measurement verification (Amendment 3)**:
  - `./scripts/check.sh` — **PASSED** (format, clippy, agents, perf-counters incl. `dispatched_opcode_families_partition_the_register_loop`, unit/integration tests, file-size, context, Test262 subset, Python tools).
  - `QJS_CLI_PROFILE=release ./scripts/compare-qjs.sh` — **349/349 PASSED**.
- **iMac job**: `20261206T104905Z-t077-s12-exp-step-a` (9 pairs per case vs `3b23b5ac`, quiet load `1.37–1.77`).

### Named Cases & Lane Geomeans (`43628fb3` vs `3b23b5ac`, 9 pairs)

| Lane / Case | Instructions `[min, max]` | Wall `[min, max]` |
| --- | ---: | ---: |
| **Development (10-case geomean)** | **`1.0857`** | **`1.1018`** |
| **External (12-case S11 geomean)** | **`1.1062`** | **`1.1243`** |
| **External (14-case incl. named)** | **`1.1126`** | **`1.1311`** |
| **Broad+Sentinel (13-case geomean)** | **`1.0693`** | **`1.1171`** |
| `development/matter-js/simulate` | `1.0797 [1.0796, 1.0797]` | `1.1091 [1.1007, 1.1109]` |
| `external/sunspider-1.0/math-partial-sums` | `1.2204 [1.2203, 1.2209]` | `1.1555 [1.1165, 1.1905]` |
| `external/sunspider-1.0/3d-morph` | `1.1030 [1.1029, 1.1031]` | `1.1202 [1.1010, 1.1309]` |
| `external/kraken-1.1/imaging-gaussian-blur` | `1.2035 [1.2034, 1.2036]` | `1.2276 [1.2247, 1.2297]` |
| `broad/empty_loop` | `1.0259 [1.0258, 1.0260]` | `1.1161 [1.0997, 1.1330]` |
| `broad/local_read` | `1.0195 [1.0194, 1.0196]` | `1.0560 [1.0330, 1.0819]` |
| `broad/plain_function_call` | `1.0115 [1.0112, 1.0116]` | `1.0177 [0.9219, 1.1124]` |
| `sentinel/recursive_call_tree` | `1.0823 [1.0822, 1.0826]` | `1.0953 [1.0700, 1.1713]` |
| `sentinel/heterogeneous_property_read` | `1.3422 [1.3421, 1.3423]` | `1.3911 [1.3101, 1.4202]` |

## 4. Disassembly Root-Cause Diagnosis of Why Design 2 Failed

Inspecting `dispatch_step_a.asm` explains **both** Kill 1 and Kill 2 completely:

1. **Why Kill 1 failed (`regs_ptr` evicted to `%r11`, `327` `(%rbp)` ops, `11,294 B` hot body)**:
   - Even after reducing `'dispatch` to **1** `callq dispatch_other` (`0` stack args!), `Vm::dispatch::<false>` still contains **23 `#[cold]` `Value` leaf calls** (`13× overwrite_heap_slot_cold`, `5× encoded_canon_nan_cold`, `3× drop_erased_header`, `2× strict_eq_distinct_heap_cold`) plus the **`13` `'frame` loop calls** (`try_fast_call_local`, `call_with_discard`, `handle_segment_miss`, etc.) and `11,294 B` of hot body (`28` arms + `8` `blendvpd` chains).
   - Because `'dispatch` had few hot calls, LLVM put **`regs_ptr` in caller-saved `%r11`** (`-64(%rbp)` reload after every cold call) and **`active` in caller-saved `%r9`** (`-56(%rbp)` reload), kept `%r12`/`%r15` as arm-local temporaries, and **spilled BOTH `code.len()` (`cmpq -120(%rbp), %rbx` on EVERY dispatched op!) and `regs.len()` (`81` accesses at `-48(%rbp)`, up from `57`!)**. That directly added `+2.59%` insns / `+11.61%` wall on `broad/empty_loop` and `+1.95%` / `+5.60%` on `broad/local_read` even with zero `dispatch_other` calls!
2. **Why Kill 2 failed (`+6.9%`–`+11.3%` instruction regression across all 3 lanes)**:
   - **Double OOL call chain (`dispatch` -> `dispatch_other` -> `#[inline(never)] try_fast_*`)**: All 15 mid-tier helpers (`try_fast_global_op`, `try_fast_set_named`, `try_fast_get_method_named`, `try_fast_get_prop`, `try_fast_set_prop`, etc.) remained `#[inline(never)]`, so routing them through `#[inline(never)] dispatch_other` turned 1 OOL call into **2 nested OOL calls + a second 137-entry switch** on every `SetPropNamed` (`broad/property_write +11.56%`), `LoadGlobal` (`broad/global_read +12.72%`, `bitops-bitwise-and +28.24%`), `GetMethodNamed` (`broad/method_call +7.70%`), and TypedArray `GetProp`/`SetProp` (`imaging-desaturate +22.21%` insns / `+46.66%` wall, `imaging-gaussian-blur +20.35%`).
   - **Redundant preamble re-execution on Level-1 misses**: On `sentinel/heterogeneous_property_read` (`+34.22%` insns), every `GetPropNamed` missed `try_fast_get_named_inline`, jumped to `dispatch_other`, and then called `try_fast_get_named_op`, which re-executed the entire `GetPropNamed` guard/bounds/mono-IC preamble a second time before finally reaching `CacheData::get_slow_into`. The same double-check hit `Binary`/`BinaryConst` (`f64 %`/bitwise) and `UpdateLocal` (`f64`).
3. **Architectural takeaway for lead review**:
   - Putting a second-level `#[inline(never)]` wrapper (`dispatch_other`) in front of existing `#[inline(never)]` helpers fails both ways: it adds double-call + double-switch + double-preamble overhead on the ~17% mid-tier ops and misses (`+7%..+11%` insns), **and** does not prevent LLVM from spilling `code.len()`/`regs.len()`/`regs_ptr` as long as `Vm::dispatch` still holds the 28-arm `11.3 KiB` loop, 23 `Value` cold calls, and the `'frame` call/return tail in the same function.
   - Note what *did* work: `DispatchCtx` eliminated **100% of stack-passed arguments** inside `'dispatch` (`19 -> 0`) and recovered debug `forEach` depth (`1006 -> 1051`, above `main`'s `1043`).
