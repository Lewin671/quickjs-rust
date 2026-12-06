# T077 Design 2 Validation Experiment, Attempt 2 — Result (KILLED at Step (a2))

Date: 2026-12-06  
Branch: `agent/t077-exec-core-s12/agy` (continued from `1488d58f`, reusing `DispatchCtx` and [hot-set.json](hot-set.json); base runtime `3b23b5ac`; unpushed)  
Authorizing spec: [T077-dispatch-architecture.md](../../proposals/T077-dispatch-architecture.md) §4 + Lead amendments + Lead amendments, attempt 2 (`db610ac9`).  
Raw data: [attempt2-summary.json](attempt2-summary.json), [hot-set.json](hot-set.json), [Attempt 1 README](README.md).

## 1. Verdict: KILLED at Step (a2)

Attempt 2 removed all three root causes identified by Attempt 1:
- **Step (a1)** (`c2c07b04`, 100% safe Rust): separated `'frame` into `Vm::run_frame_loop` and replaced `dispatch_other` with 34–36 direct 4–5-register handlers (`0` second switch, `0` `sret`).
- **Step (a2)** (`2f208315`, `#[allow(unsafe_code)]` confined to `crates/qjs-runtime/src/bytecode/vm/unchecked.rs`): removed `code.len()`, `regs.len()`, `constants.len()`, and `named_get_sites.len()` from `'dispatch` via 8-byte release `CodeRef` / `RegWindow` / `VerifiedTables` views backed by a single zero-allocation linear construction check (`VerifiedInsts::verify`), pre-resolved `this_receiver` out of `Vm::dispatch`, and inlined `get_slow_into_inline_body` into `try_fast_get_named_miss`.

**Step (a2) still triggered Kill Criterion 1 AND Kill Criterion 2** (and missed Confirm 1c, 1d, and 3). Execution stopped after Step (a2); Steps (b) and (c) and the 3-block preview were not run.

| Criterion (§4.3 + Amendment 2) | Threshold | Step (a1) (`c2c07b04`) | Step (a2) (`2f208315`) | Verdict |
| --- | --- | --- | --- | --- |
| **Kill 1a / Confirm 1a**: `regs_ptr` callee-saved | `True` (not spilled) | `False` (`%r11`, `-48(%rbp)` 58×) | **`False`** (`%r10`, `-48(%rbp)` 57×; `active` `-56(%rbp)` 42×; `ctx` `-64(%rbp)` 21×) | **KILLED (Kill 1)** |
| **Confirm 1b / Kill 1b**: `(%rbp)` stack ops | Confirm `<= 200`, Kill `> 260` | `236 rbp` (`238` total) | **`167 rbp`** (`169` total; `-62.4%` vs `444`) | PASS (`<= 200`) |
| **Confirm 1c**: `dispatch::<false>` hot body | `<= 8,500 B` | `11,475 B` (`13,216 B` total) | **`11,386 B`** (`12,224 B` total) | FAIL (`> 8,500 B`) |
| **Confirm 1d**: hot `callq` sites & stack args | `<= 12` hot calls, `0` stack args | `36` handlers + `27` cold/panic; `2` IPCP `(%rsp)` calls | **`34` handlers + `26` cold/panic; `2` IPCP `(%rsp)` calls** | FAIL |
| **Confirm 3**: debug `dispatch::<false>` frame & `forEach` | `<= 2,200 B`, `forEach >= 1,043` | `1,056 B`, `forEach 1153` | `2,576 B` (debug 16 B `RegWindow` temps), `forEach 1092` | FAIL frame / PASS depth |
| **Confirm 4 / Kill 2**: Development (10) insns / wall | Confirm `<= 1.005`, Kill `> 1.015` | `1.0520 / 1.0582` | **`1.0240 / 1.0310`** | **KILLED (Kill 2)** |
| **Confirm 4 / Kill 2**: External (14 / 12 S11) insns / wall | Confirm `<= 1.005`, Kill `> 1.015` | `1.0669 / 1.0919` (`1.0734` S11-12) | **`1.0280 / 1.0480`** (**`1.0360 / 1.0546`** S11-12) | **KILLED (Kill 2)** |
| **Confirm 4 / Kill 2 (Amend. 2)**: Broad+Sent (13) insns / wall | Confirm `<= 1.005`, Kill `> 1.015` | `1.0535 / 1.1135` | **`0.9984 / 1.0282`** | PASS insns |

## 2. Pre-Measurement Correctness & Safety Verification

- **Step (a1) (`c2c07b04`)**:
  - `./scripts/check.sh`: **PASSED** (format, clippy default/agents/perf-counters, unit/integration tests, 5,176 Test262 subset, file-size, context).
  - `QJS_CLI_PROFILE=release ./scripts/compare-qjs.sh`: **349/349 PASSED**.
- **Step (a2) (`2f208315`)**:
  - `./scripts/check.sh`: **PASSED** (all 2,433 workspace tests, 21 agents, 12 perf-counters, 5,176 Test262 subset).
  - `QJS_CLI_PROFILE=release ./scripts/compare-qjs.sh`: **349/349 PASSED**.
  - Release-mode malformed-`RegCode` rejection tests (`cargo test --release -p qjs-runtime --lib bytecode::vm::unchecked`): **6/6 PASSED** (missing terminator, operand `>= num_registers`, jump target `>= len`, OOB const/site, undersized window / OOB `entry_pc`, segment-break window re-formation across `Vec` reallocation).
  - Miri (`MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows -Zmiri-symbolic-alignment-check" cargo +nightly miri test -p qjs-runtime --lib bytecode::vm::unchecked`): **6/6 PASSED** (`0.86s`), including the reallocation-across-segment-break test.
  - ASan release (`RUSTFLAGS="-Z sanitizer=address" cargo +nightly build --release -p qjs-cli --target aarch64-apple-darwin` -> `QJS_CLI_BIN=.../qjs ./scripts/compare-qjs.sh`): **349/349 PASSED** (`0` ASan errors).

## 3. Codegen & Debug Stack Report (`x86_64` Release + `aarch64` Debug)

| Metric (`Vm::dispatch::<false>` unless noted) | `3b23b5ac` | Step (a1) (`c2c07b04`) | Step (a2) (`2f208315`) |
| --- | ---: | ---: | ---: |
| Total span (`<false>` / `<true>`) | `19,248 B` / — | `13,216 B` / `13,184 B` | **`12,224 B` / `12,384 B`** |
| Hot body bytes | `13,924 B` | `11,475 B` | **`11,386 B`** |
| Prologue / `'frame` entry bytes | — | `993 B` | **`144 B`** (`-85.5%`) |
| `prologue_subq` | `344 B` | `184 B` | **`136 B`** |
| Stack ops (`(%rbp)` + `(%rsp)`) | `444` | `238` (`236 rbp, 2 rsp`) | **`169` (`167 rbp, 2 rsp`)** |
| `panic_bounds_check` / `reg_index_oob` | — | `1` / `1` | **`0` / `0`** |
| `real_indirect_jumps` | `2` | `2` | **`2`** |
| `pc` residency | `%r12` | `%rbx` (callee-saved) | **`%rbx` (callee-saved, 0 spills)** |
| `code_ptr` residency | `%rbx` | `%r12` (callee-saved) | **`%r15` (callee-saved, 0 spills)** |
| `regs_ptr` residency | `%r14` | `%r11` (caller-saved; `-48(%rbp)` 58×) | **`%r10` (caller-saved; `-48(%rbp)` 57×)** |
| `active` / `ctx` residency | spilled (`-56(%rbp)`) | `%r14` / `-64(%rbp)` 38×; `ctx` `-72(%rbp)` 22× | **`active` `-56(%rbp)` 42×; `ctx` `-64(%rbp)` 21×** |
| `callq` sites (handlers + cold/panic) | `53` hot (`19` stack args) | `63` (`36` + `27`; `2` IPCP `(%rsp)`) | **`60` (`34` + `26`; `2` IPCP `(%rsp)`)** |
| Debug `dispatch::<false>` / `<true>` (`aarch64`) | `3,664 B` / `4,112 B` | `1,056 B` / `1,056 B` | `2,576 B` / `2,576 B` |
| Debug `run_frame_loop::<false>` (`aarch64`) | — (merged) | `2,576 B` | `3,184 B` |
| Debug depth `forEach / map / reduce / yield_star` | `1006 / — / — / —` (`main`: `1043 / 1014 / 1058 / 474`) | `1153 / 1118 / 1126 / 488` | `1092 / 1061 / 1068 / 476` |

Disassembly notes (`dispatch_step_a2.asm`):
- **Why `regs_ptr` is still in `%r10`**: `%r13` holds `&code[pc]` across calls, and LLVM gave `%r12` and `%r14` to arm-local live ranges that cross cold `Value` leaf calls (`11× overwrite_heap_slot_cold`, `8× encoded_canon_nan_cold`, `2× strict_eq_distinct_heap_cold`), placing `regs_ptr` in caller-saved `%r10` (zero reloads in call-free hot loops, `-48(%rbp)` reload after each of the 34 handler calls).
- **Why 2 calls still wrote `(%rsp)`**: Despite 4-argument Rust signatures `(active, ctx, regs, inst)`, LLVM's internal-linkage IPCP/ArgumentPromotion unpacked `&DispatchCtx` into 7 scalar arguments at `handle_get_prop_index` and `handle_require_coercible`, spilling the 7th scalar to `(%rsp)` and keeping 8 `ctx` field loads in the `144 B` prologue.

## 4. iMac 9-Pair Screen vs `3b23b5ac` (37 Cases)

Jobs: Step (a1) `20261206T112822Z-t077-s12-exp-step-a1` (load `1.40–1.76`, 1 intruder notice in Broad+Sent); Step (a2) `20261206T123814Z-t077-s12-exp-step-a2` (load `1.21–1.57`, 0 intruders).

| Lane / Case | Step (a1) insn / wall | Step (a2) insn / wall | Delta `(a2)/(a1)` insn / wall |
| --- | ---: | ---: | ---: |
| **Development (10-case geomean)** | `1.0520 / 1.0582` | **`1.0240 / 1.0310`** | **`0.9734 / 0.9743`** |
| **External (14-case incl. named)** | `1.0669 / 1.0919` | **`1.0280 / 1.0480`** | **`0.9635 / 0.9598`** |
| **External (12-case S11)** | `1.0734 / 1.0960` | **`1.0360 / 1.0546`** | **`0.9652 / 0.9622`** |
| **Broad+Sentinel (13-case geomean)** | `1.0535 / 1.1135` | **`0.9984 / 1.0282`** | **`0.9477 / 0.9234`** |
| `development/big.js/arith` | `1.0285 / 1.0459` | **`0.9439 / 0.9289`** | `0.9177 / 0.8881` |
| `development/matter-js/simulate` | `1.0436 / 1.0822` | **`0.9645 / 0.9966`** | `0.9242 / 0.9209` |
| `development/js-yaml/document` | `1.0399 / 1.0464` | `1.0189 / 1.0403` | `0.9798 / 0.9942` |
| `development/papaparse/csv` | `1.0274 / 1.0398` | `1.0244 / 1.0313` | `0.9971 / 0.9918` |
| `development/meriyah/parse` | `1.0520 / 1.0424` | `1.0327 / 1.0340` | `0.9816 / 0.9919` |
| `development/diff/compare` | `1.0607 / 1.0765` | `1.0363 / 1.0557` | `0.9769 / 0.9807` |
| `development/graphlib/paths` | `1.0619 / 1.0694` | `1.0462 / 1.0415` | `0.9853 / 0.9739` |
| `development/moment/dates` | `1.0666 / 1.0504` | `1.0514 / 1.0657` | `0.9857 / 1.0146` |
| `development/immutable/persistent` | `1.0668 / 1.0612` | `1.0618 / 1.0808` | `0.9952 / 1.0184` |
| `development/lodash/transform` | `1.0739 / 1.0687` | `1.0673 / 1.0437` | `0.9938 / 0.9766` |
| `external/kraken-1.1/imaging-gaussian-blur` | `1.0376 / 1.1058` | **`0.9796 / 1.0261`** | `0.9441 / 0.9279` |
| `external/sunspider-1.0/3d-morph` | `1.0201 / 1.0314` | **`0.9833 / 0.9923`** | `0.9639 / 0.9621` |
| `external/sunspider-1.0/math-partial-sums` | `1.1001 / 1.0868` | `1.0504 / 1.0213` | `0.9548 / 0.9397` |
| `external/sunspider-1.0/controlflow-recursive` | `1.1349 / 1.1505` | `1.1375 / 1.1135` | `1.0023 / 0.9679` |
| `broad/branch_arithmetic` | `0.9874 / 1.0846` | **`0.8736 / 0.9175`** | `0.8847 / 0.8459` |
| `broad/property_read` | `0.9742 / 1.0466` | **`0.8746 / 0.9709`** | `0.8977 / 0.9277` |
| `broad/local_read` | `0.9922 / 1.1029` | **`0.8984 / 0.9048`** | `0.9055 / 0.8204` |
| `broad/empty_loop` | `0.9828 / 1.0444` | **`0.9138 / 0.9582`** | `0.9298 / 0.9175` |
| `broad/plain_function_call` | `1.0934 / 1.1776` | `1.1058 / 1.1429` | `1.0113 / 0.9705` |
| `broad/method_call` | `1.0993 / 1.1627` | `1.1029 / 1.1285` | `1.0033 / 0.9706` |
| `broad/captured_read` | `1.0915 / 1.0979` | `1.1085 / 1.0988` | `1.0155 / 1.0008` |
| `sentinel/recursive_call_tree` | `1.1021 / 1.1798` | `1.0916 / 1.0972` | `0.9905 / 0.9300` |
| `sentinel/heterogeneous_property_read` | `1.2494 / 1.2552` | `1.1232 / 1.1910` | `0.8990 / 0.9488` |

## 5. Isolated Construction-Check Cost (`VerifiedInsts::verify`)

Measured separately in release mode (`aarch64`) on `2f208315` by timing `VerifiedInsts::verify` across every compiled `RegCode` body vs whole-workload wall time (temporary local timing probe, immediately reverted):

| Workload | Bodies verified | `RegInst`s scanned | `verify` time (µs) | Total time (ms) | `verify` share | ns / inst |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `development/meriyah/parse` | `481` | `50,511` | `598.0` | `2,718.60` | **`0.022%`** | `11.84` |
| `development/lodash/transform` | `2,995` | `81,242` | `456.3` | `2,819.78` | **`0.016%`** | `5.62` |
| `development/js-yaml/document` | `253` | `16,962` | `108.7` | `3,295.41` | **`0.003%`** | `6.41` |
| `eval` direct (`5,000` small evals) | `5,001` | `30,027` | `203.0` | `335.80` | **`0.060%`** | `6.76` |
| `new Function` (`2,000` loop fns) | `2,001` | `38,031` | `114.2` | `136.79` | **`0.084%`** | `3.00` |
| `eval` medium (`500` loop fns) | `1,001` | `15,529` | `52.1` | `20.06` | **`0.260%`** | `3.35` |

On the iMac screen, `development/meriyah/parse` also **improved `-1.84%` instructions** from Step (a1) (`1.0520`) to Step (a2) (`1.0327`), completely avoiding S8.1's `+5.28%` verifier regression.

## 6. Assessment: What Is Still Worth Pursuing on the Evidence

Splitting `'frame` out of `Vm::dispatch` and routing 34 secondary/miss opcodes through `#[inline(never)]` handlers (`a1`) is **not** worth pursuing further in stable Rust 1.95: the cross-function `run_frame_loop <-> dispatch` boundary and `DispatchCtx` setup impose a structural `+5%` to `+14%` instruction penalty on call-heavy workloads (`controlflow-recursive 1.1375`, `plain_function_call 1.1058`, `method_call 1.1029`, `recursive_call_tree 1.0916`, `lodash 1.0673`), OOL handler calls still tax `captured_read` (`1.1085`) and `heterogeneous_property_read` (`1.1232`), and even with zero lengths LLVM still puts `regs_ptr` in caller-saved `%r10` across the 34-call switch while IPCP promotes two internal handlers back onto `(%rsp)`. By contrast, **one specific component from Step (a2) is clearly worth pursuing on the evidence**: applying the zero-bookkeeping, length-free verified views (`crates/qjs-runtime/src/bytecode/vm/unchecked.rs`: `VerifiedInsts` + 8-byte `CodeRef` + `RegWindow` + `VerifiedTables`) **directly inside the existing single-function `'frame`/`'dispatch` loop on `3b23b5ac`/`main`** (without splitting `'frame` or outlining hot/mid-tier ops). Comparing Step (a2) directly against Step (a1) isolates that change cleanly: for a negligible `0.003%–0.022%` single-pass construction cost (`<= 0.26%` even under synthetic `eval`/`new Function` loops, with zero `FetchStep`/`pc*12` overhead), it eliminated all bounds-check pads, cut `(%rbp)` ops by `30%` (`236 -> 167`), and delivered **`-2.66%` Development / `-3.65%` External-14 / `-5.23%` Broad+Sentinel instructions** (`big.js -8.23%`, `matter-js -7.58%`, `branch_arithmetic -11.53%`, `property_read -10.23%`, `local_read -9.45%`, `empty_loop -7.02%`) — gains that should land directly atop `3b23b5ac` without `(a1)`'s call/handler tax while freeing two live length registers inside the existing loop where `regs_ptr` is already callee-saved (`%r14`).
