# T077 Stage 12 Fresh Attribution (`main` `6db75ce4`) and Isolating Measurements

Fresh post-R1 / post-S11V attribution of `main` (`6db75ce4`: compiled RegExp matcher + verifier-proven register/code/table views in `Vm::dispatch`), QuickJS-NG (`f7830186`) gap breakdown across all three selection lanes, 86-case deterministic `perf-counters` & representation probes, and five isolating x86_64 iMac experiments settling Items 1–4 for the frozen [Stage 12 proposal](../../proposals/T077-exec-core-stage12.md). Machine-verified data lives in [summary.json](summary.json). **Held-out was never read, listed, run, profiled, or used for scope selection.**

> **Cycle-counter note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every hardware-counter figure below uses **retired instructions and wall time only**.

---

## 1. Provenance & Standing vs QuickJS-NG (`6db75ce4`)

- **Measured `main` revision**: `6db75ce4fa201621533c281869881e9e2c583883` (`6,154,564 B`, `rustc 1.95.0 (59807616e 2026-04-14)`), canonical release build (`opt-level=3`, `lto="fat"`, `codegen-units=16`, `panic="abort"`, `-Csymbol-mangling-version=v0`, `-Cllvm-args=-align-all-functions=4`).
- **Quiet iMac profile job**: `20261206T231024Z-t077-s12-main-profile` (`--timing`, Intel Core i7-10700 @ 2.90 GHz, macOS 12.6, exit 0 after 507 s, **`0 B` in `intruders.log`**): `/usr/bin/sample` at 1 ms across all 10 Development + 12 top External + 14 Broad+Sentinel cases on `6db75ce4`, plus QuickJS-NG (`f7830186`) on all 10 Development + 12 External cases; single-shot retired instructions + wall across all 45 External cases (`402.96B` vs NG `397.95B` pooled = `1.0126×`, geomean **`0.9670×`** insns / `0.9807×` wall); 15 `broad-micro` N→2N instruction/wall increments; full x86_64 symbol tables and disassemblies (`6db75ce4` & `1b3ed6e3`).
- **Standing formal 30-block ratios vs QuickJS-NG** (`20261206T211730Z-t077-s11v-formal-b30`):
  - **Development (10)**: **`1.4065×`** (10/10 slower than NG; `immutable 1.866×`, `meriyah 1.793×`, `lodash 1.743×`, `moment 1.659×`, `js-yaml 1.408×`, `graphlib 1.376×`, `diff 1.229×`, `matter-js 1.163×`, `papaparse 1.099×`, `big.js 1.030×`)
  - **External (45)**: **`0.9819×`** (**faster than QuickJS-NG overall**; 23/45 slower than NG; worst: `bitops-bitwise-and 3.118×`, `controlflow-recursive 2.199×`, `crypto-md5 2.109×`, `math-partial-sums 1.956×`, `crypto-sha1 1.918×`, `bitops-3bit-bits-in-byte 1.784×`, `hash-map 1.648×`)
  - **Broad+Sentinel (31)**: **`1.1589×`** (Broad `1.0791×`, Sentinel `1.5602×`; top 13 slowest vs NG are all calls, closures, or globals: `top_level_function_call 4.672×`, `recursive_call_tree 2.322×`, `captured_write 2.140×`, `capturing_closure_call 1.964×`, `captured_read 1.953×`, `global_read 1.914×`, `method_call 1.824×`, `function_call_two_args 1.783×`, `dynamic_method_call 1.748×`, `plain_function_call 1.737×`, `function_call_reordered 1.736×`, `prototype_method_call 1.661×`, `polymorphic_call_site 1.634×`)
  - **Portfolio (86)**: **`1.0868×`**

---

## 2. Active-Thread Attribution vs QuickJS-NG by Mechanism (`6db75ce4`)

Active execution thread only (`qjs-main`, excluding the idle CLI parent thread's `__ulock_wait`; 100.0% conserved over `15,104` Rust Dev, `10,399` NG Dev, `10,097` Rust Ext12, `9,747` NG Ext12, and `41,477` Rust Broad+Sent14 self samples):

### 2.1 Development (10 Cases: Rust `16,080.4 ms` vs NG `11,231.0 ms`, Net Gap `+4,849.4 ms`)

| Mechanism | Rust Mean % | Rust Pool % | Rust (ms) | NG Mean % | NG (ms) | Excess vs NG (ms) | Share of Net Gap | Top Carrying Cases (Rust Self %) |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `property_access` | 15.35% | 17.04% | 2,723.4 | 11.95% | 1,167.0 | **+1,556.4** | **+32.1%** | `graphlib` (24.1%), `moment`, `matter-js`, `js-yaml` |
| `calls_returns` | 9.73% | 10.08% | 1,618.8 | 0.64% | 87.4 | **+1,531.3** | **+31.6%** | `lodash` (17.3%), `moment`, `immutable`, `graphlib`, `diff` |
| `other` (segment miss, rare ops, misc) | 10.88% | 11.93% | 1,907.8 | 6.00% | 697.2 | +1,210.6 | +25.0% | `moment` (15.9%), `graphlib`, `meriyah` |
| `dispatch` | 42.25% | 38.93% | 6,279.3 | 47.85% | 5,127.5 | **+1,151.8** | **+23.8%** | `big.js` (83.7%), `matter-js`, `diff` |
| `closures_captures_globals` | 7.19% | 7.06% | 1,143.6 | 0.10% | 16.8 | **+1,126.8** | **+23.2%** | `graphlib` (13.6%), `diff`, `lodash`, `immutable`, `moment` |
| `numbers` (OOL arith/cmp/math) | 2.05% | 2.26% | 357.2 | 0.63% | 83.1 | +274.0 | +5.7% | `diff` (3.6%), `immutable`, `matter-js` |
| `builtins` (RegExp, Array, etc.) | 4.19% | 4.04% | 650.9 | 3.53% | 433.7 | +217.2 | +4.5% | `papaparse` (12.2%), `js-yaml` (down from `+1,218 ms` pre-R1) |
| `strings` | 2.40% | 2.58% | 411.9 | 3.65% | 413.2 | **-1.2** | **0.0%** | `papaparse` (5.1%), `meriyah` (parity with NG) |
| `allocation_gc` | 5.95% | 6.09% | 987.5 | 25.64% | 3,205.0 | **-2,217.5** | **-45.7%** | `meriyah` (14.7%) (3.2× faster than NG `nanov2`) |

### 2.2 External (12 Profiled) and Broad+Sentinel (14 Profiled)

| Mechanism | Ext12 Rust Mean % (ms) | Ext12 NG Mean % (ms) | Ext12 Excess (ms) | Ext12 Top Case | Broad+Sent14 Rust Mean / Pool % | Broad+Sent14 Top Case |
|---|---:|---:|---:|---|---:|---|
| `dispatch` | 56.89% (3,375.9) | 77.41% (4,397.9) | **-1,022.0** | `bitops-3bit-bits-in-byte` (87.2%) | 72.48% / 69.96% | `local_read` (100.0%) |
| `calls_returns` | 9.50% (356.6) | 0.76% (23.3) | **+333.3** | `controlflow-recursive` (27.5%) | **12.30% / 19.93%** | `plain_function_call` (28.9%) |
| `builtins` | 11.40% (553.9) | 6.97% (106.6) | **+447.3** | `regexp-dna` (92.3%) | 0.00% / 0.00% | — |
| `property_access` | 5.43% (631.2) | 3.83% (474.9) | +156.3 | `imaging-desaturate` (18.9%) | 2.59% / 1.37% | `property_write` (29.0%) |
| `closures_captures_globals` | 8.07% (120.8) | 0.00% (0.0) | +120.8 | `bitops-bitwise-and` (44.6%) | 5.51% / 6.56% | `top_level_function_call` (41.8%) |
| `numbers` (OOL) | 4.05% (188.8) | 5.07% (393.7) | -204.9 | `math-partial-sums` (16.0%) | 5.90% / 1.59% | `global_read` (58.4%) |
| `allocation_gc` / `strings` / `other` | 4.66% (509.7) | 5.96% (382.2) | +127.5 | `hash-map` / `imaging-darkroom` | 1.22% / 0.58% | `top_level_function_call` (10.0%) |

### 2.3 Top 15 Non-Dispatch Active-Thread Symbols on Development (`6db75ce4`, 15,104 Samples)

`Vm::dispatch::<false>` is `#1` (`38.17%` pooled, `19,456 B`, `2,048 B` headroom, `%r12`/`%r13`/`%r14`/`%r15` all callee-saved). Directly behind it, **every top non-allocator hot symbol is `#[inline(never)]` outside `Vm::dispatch`**:

| Rank | Symbol | Pooled % | Top Case (%) | Mechanism |
|---:|---|---:|---|---|
| 2 | `Vm::try_fast_call_local` (`3,808 B`) | **2.18%** | `lodash` (7.5%) | `calls_returns` |
| 3 | `allocator::Pool::with::<alloc>` | 2.00% | `diff` (3.5%) | `allocation_gc` |
| 4 | `Vm::call_with_discard` (`3,424 B`) | **1.53%** | `lodash` (3.7%) | `calls_returns` |
| 5 | `inline_data::try_captured_cell_load` (`464 B`) | **1.38%** | `lodash` (2.4%) | `closures_captures_globals` |
| 6 | `Vm::call_resolved_with_discard` (`4,032 B`) | **1.26%** | `graphlib` (4.5%) | `calls_returns` |
| 7 | `inline_props::try_fast_get_method_named` | **1.20%** | `js-yaml` (3.1%) | `property_access` |
| 8 | `inline_props::try_fast_set_named` (`3,984 B`) | **1.12%** | `matter-js` (4.6%) | `property_access` |
| 9 | `CacheData::get_slow_into` | **1.02%** | `diff` (3.0%) | `property_access` |
| 10 | `inline_data::try_fast_global_op` (`12,080 B`) | **0.85%** | `immutable` (1.6%) | `closures_captures_globals` |
| 11 | `allocator::Pool::with::<release>` | 0.79% | `diff` (1.4%) | `allocation_gc` |
| 12 | `Vm::dispatch::<true>` (`19,200 B`) | 0.76% | `papaparse` (7.5%) | `dispatch` |
| 13 | `Vm::handle_segment_miss::<false>` | 0.72% | `graphlib` (1.3%) | `other` |
| 14 | `Vm::load_local_slow` | **0.70%** | `papaparse` (2.9%) | `closures_captures_globals` |
| 15 | `inline_props::try_fast_get_named_same_reg` | **0.70%** | `matter-js` (6.0%) | `property_access` |

86-case dynamic `perf-counters` at `6db75ce4`: Development executes `1,094.7M` ops (`23.0%` branch/return, `17.6%` numeric, `14.9%` named prop, `12.6%` local binding, `10.0%` stack, `9.9%` computed prop, `3.8%` call/construct, `1.1%` global); External executes `4,408.9M` ops (`38.6%` numeric, `16.5%` computed prop, `10.3%` branch/return, `9.9%` named prop, `8.8%` local binding, `4.7%` global, `4.0%` call/construct).

---

## 3. Answers to Items 1–4 (Isolating iMac Measurements)

### Item 1: `global_read` (`1.090`) and `math-partial-sums` (`1.034`) in S11V Formal

Both retired **fewer** instructions in `6db75ce4` than `1b3ed6e3` (`0.9400` and `0.9878` on 9 pairs). Disassembly + alignment isolation (`20261206T232234Z-t077-s12-item1-align`, building `6db75ce4` with `-Cllvm-args=-align-all-functions=5` vs canonical `=4` against `1b3ed6e3`, 9 pairs) settles both:

| Case | `6db75ce4` (`align=4`) vs `1b3ed6e3` (`insns / wall`) | `6db75ce4` (`align=5`) vs `1b3ed6e3` (`insns / wall`) | Mechanism |
|---|---:|---:|---|
| `broad/global_read` | `0.9400` / **`1.0876`** | `0.9398` / **`0.9609`** | **100% Comet Lake 32B JCC-erratum layout artifact** (`-11.6%` wall swing at identical insns!). `try_binary_miss` (`65` insns, `0` diffs, `12.2%` samples) and `try_binary_slow` (`1,013` insns, `46.3%` samples) shifted from `addr % 32 == 0` (`0x10028be20`/`0x10028bee0`) to `addr % 32 == 16` (`0x1002f5b30`/`0x1002f5bf0`), landing `try_binary_miss`'s hot `je` on `0x1002f5b7e..0x1002f5b80` (`end % 32 == 0`) and adding `+11` 32B-boundary branches (`36 → 47`) in `try_binary_slow`. Structurally, `global_read` is `1.91×` vs NG because `broadGlobalOne` is a `received_upvalue` (`glob_op = 7`), missing `Add`'s fast local mask into `try_binary_miss → try_binary_slow`. |
| `external/sunspider-1.0/math-partial-sums` | `0.9878` / **`1.0398`** | `0.9860` / **`1.0237`** | **50/50 split between 32B alignment (`+1.6%`) and `Vm::dispatch::<true>` tail-chaining (`+2.4%`)**. Implicit globals (`a2..a9, k3, sk, ck`) put `math-partial-sums` in `Vm::dispatch::<true>` (`47.1%` samples) + `try_fast_global_op` (`30.2%`, `793,665` global ops). Moving `try_fast_global_op` (`2,726` insns) from `mod 32 == 16 → 0` recovers `-1.6%` wall; the remaining `+2.4%` comes from `Vm::dispatch::<true>` chaining two unconditional jumps after `callq try_fast_global_op` (`0x1000c86eb → jmp 0x1000c93bc → jmp 0x1000c867d`) instead of `1b3ed6e3`'s direct fall-through (confirmed independently in `exp-fastret2`, where `callq try_fast_global_op` fell through directly and `math-partial-sums` dropped to **`0.9458` wall**). |

### Item 2: `FastReturn(Value)` on `6db75ce4` (`2,048 B` Dispatch Headroom)

Local 86-case probe confirms `94.9%` of Dev returns (`26.39M / 27.80M`), `92.6%` of Ext returns (`17.19M / 18.57M`), and `100.0%` of Broad+Sent returns (`14.00M / 14.00M`) are `CLEAN_SIMPLE && !CONSTRUCT`. Two isolating iMac screens on `6db75ce4` reveal a **binding register-residency constraint** sharper than code size:

| Experiment (vs `6db75ce4`) | `dispatch::<false>` | `subq` / `(%rbp)` / `pbc` | Residency (`pc / regs / code / inst`) | Dev (10) (`insns / wall`) | Ext (14) (`insns / wall`) | Broad+Sent (13) (`insns / wall`) |
|---|---:|---:|---|---:|---:|---:|
| `main` `6db75ce4` | `19,456 B` | `344 B` / `524` / `12` | `%r12 / %r13 / %r14 / %r15` (all 4 callee-saved) | `1.0000 / 1.0000` | `1.0000 / 1.0000` | `1.0000 / 1.0000` |
| `exp-fastret` (`5ad9ba76`, 9p, `FastReturn(Value)` returning 4-tuple across `enter_segment`) | `20,176 B` (`-1,328 B` headroom) | `392 B` / **`613 (+89)`** / `10` | **`regs_ptr` evicted to `%rsi`** | **`1.0054 / 1.0050`** (`matter-js 1.0333`) | `0.9975 / 0.9912` | `1.0136 / 0.9874` (`local_read 1.0511`, `plain_call 0.9825/0.9532`) |
| `exp-fastret2` (`319f4b5e`, 5p, `Copy` segment exit + `#[inline(never)]` `try_fast_return_to_caller` + `pop_clean_simple`) | `17,552 B` (`-3,952 B` headroom) | `328 B` / `527` / **`2`** | **`code_ptr` evicted to `%r11`** | **`1.0065 / 1.0007`** (`big.js 1.0207`, `matter-js 1.0161`) | `1.0038 / 0.9961` (`math-partial-sums 0.9458`) | `1.0148 / 0.9895` (`empty_loop 1.0345`) |

**Finding**: `6db75ce4` occupies all 4 callee-saved registers (`%r12`–`%r15`) for `pc`, `regs_ptr`, `code_ptr`, and `inst_ptr` with **zero spare callee-saved registers**. Returning a `Drop` `Value` across `enter_segment` (`5ad9ba76`) wins call cases (`-1.0% to -1.8%` insns / `-1.7% to -6.7%` wall), **but** evicting `regs_ptr` (`5ad9ba76`) or `code_ptr` (`319f4b5e`) adds `+1.5% to +5.1%` instructions to zero-call/low-call hot loops (`matter-js`, `big.js`, `local_read`, `empty_loop`, `heterogeneous_property_read`), making `FastReturn(Value)` across `enter_segment` **net negative on Development**. Only return-path streamlining that preserves all 4 callee-saved pointers (`pop_clean_simple()` + `load_active_from_top()` streamlining without changing `enter_segment` or `Vm::dispatch` CFG) is viable.

### Item 3: `Int32` (S11.2 + S11.5) Per-Case Cost on Library Code

Local 86-case representation probe on `6db75ce4` plus a clean isolating 5-pair iMac replay (`20261206T234642Z-t077-s12-exp-int32-5`, `1675be38`: pure S11.2+S11.5 on `6db75ce4`, **without** S11.1's `overwrite_heap_slot_cold`, **without** old S11.4's call-path bug, and **with** non-number-first `strict_eq`, `0` intruders) settles every component of `d1b942ce`'s Development deficit:

| Dev Case | `ovw_heap` (S11.1 `overwrite_heap_slot_cold` hits) | Spec Arith (`i32` / `mixed` / `f64` / `non-num`) | `strict_eq` (`i32` / `non-num`) | `d1b942ce` Formal Wall vs `1b3ed6e3` | Clean `Int32` (`1675be38`) vs `6db75ce4` (`insns / wall`) |
|---|---:|---|---|---:|---:|
| `big.js/arith` | `0.7M` (0.5%) | `12.6 / 0.0 / 0.0 / 0.0M` | `0.0 / 0.0M` | `0.867` | **`0.9267 / 0.9384`** |
| `matter-js/simulate` | **`30.8M` (20.1%)** | **`12.0 / 19.8 / 21.2 / 0.1M` (77.2% non-`i32`!)** | `0.5 / 0.0M` | `1.026` | **`1.0318 / 1.0348`** |
| `moment/dates` | **`28.0M` (19.0%)** | `1.3 / 0.3 / 0.0 / 0.3M` | `0.0 / 2.8M` | `1.026` | **`1.0054 / 1.0277`** |
| `graphlib/paths` | **`6.7M` (22.7%)** | `0.1 / 0.0 / 0.0 / 0.1M` | `0.0 / 0.0M` | `1.024` | `0.9948 / 1.0189` |
| `meriyah/parse` | `9.8M` (14.8%) | `1.0 / 0.1 / 0.0 / 0.0M` | `3.8 / 1.9M` | `1.012` | **`1.0061 / 1.0120`** |
| `papaparse/csv` | `7.2M` (18.1%) | `0.2 / 0.0 / 0.0 / 0.1M` | `0.1 / 1.9M` | `1.040` | `0.9989 / 1.0067` |
| `diff/compare` | `20.7M` (15.8%) | `9.3 / 0.0 / 0.0 / 0.1M` | `0.0 / 0.0M` | `0.972` | `0.9999 / 1.0052` |
| `lodash/transform` | `14.2M` (16.7%) | `0.7 / 0.0 / 0.0 / 0.0M` | `0.0 / 1.2M` | `1.025` | **`1.0077 / 1.0046`** |
| `js-yaml/document` | `13.6M` (14.4%) | `1.4 / 0.0 / 0.0 / 0.3M` | `5.0 / 1.7M` | `1.011` | **`1.0058 / 1.0025`** |
| `immutable/persistent` | `19.5M` (19.2%) | `2.4 / 0.0 / 0.0 / 0.0M` | `0.2 / 0.6M` | `1.021` | `1.0042 / 0.9983` |
| **Dev (10) Geomean** | **`151.2M` (15.3%)** | `49.2% / 24.2% / 25.4% / 1.2%` | `49.0% / 51.0%` | **`1.0012`** | **`0.9978 / 1.0046`** (**8/10 lose wall!**) |

- **External (14) on clean `Int32` (`1675be38`)**: **`0.9970` insns / `1.0138` wall** — huge integer wins (`bitops-nsieve-bits 0.7548/0.7753`, `bitops-3bit-bits-in-byte 0.8259/0.8577`, `crypto-md5 0.9271/0.9334`, `crypto-sha1 0.9234/0.9337`) are **outweighed** by float/mixed regressions (`imaging-gaussian-blur 1.0612/1.0990`, `imaging-desaturate 1.0227/1.0930`, `bitops-bitwise-and 1.0253/1.0812`, `imaging-darkroom 1.0498/1.0805`, `3d-morph 1.0455/1.0635`, `gaussian-blur 1.0294/1.0428`, `math-partial-sums 1.0314/1.0307`, `controlflow-recursive 1.0423/1.0311`). Broad+Sent (13): `0.9779 / 0.9533` (`branch_arithmetic 0.7897`, `empty_loop 0.8368`, `local_read 0.8523`, but `property_write 1.0670/1.1147` from `i=65,536` overflow, `property_read 1.0365/1.0084`).
- **Two intrinsic mechanisms proven**: (1) **Mixed/`f64` dual-encoding tax** (`77.2%` of `matter-js` arith, `52–82%` of float External cases, `>99%` of `property_write`) fails `(lb & rb) >= INT32_TAG` and runs 3-way `decode_float_pair_branchy` + `cvtsi2sd`; (2) **Register eviction**: adding dual `Int32`/`f64` paths inside `Vm::dispatch::<false>` (`20,384 B`, `+922 B`, `+380` insns) **evicts `regs_ptr` from `%r13` → caller-saved `%r10`**, taxing non-numeric library cases (`lodash`, `meriyah`, `js-yaml`, `moment`, `immutable`, `property_read`) by `+0.4% to +3.7%` instructions!
- **Can a value-level `Int32` design keep library code neutral?** **No** inside the universal `Vm::dispatch` interpreter on x86_64: keeping `f64` inline evicts `regs_ptr` and adds dual-tag checks to every float/mixed op, while outlining `f64` regresses float workloads by `+10–25%`. Integer specialization belongs in S4 typed/scalar loop lowering or a future baseline compiler, not a value-level dual encoding in Stage 12.

### Item 4: C4 Call/Return Items (`param_slots_are_identity` & `GlobalBindingCache`)

1. **4a — Capture-before-parameter slot order defeating `param_slots_are_identity`**:
   - **86-case probe**: `58.3%` of Dev (`15.69M / 26.94M`), `45.1%` of Ext (`7.79M / 17.26M`), and `98.5%` of Sentinel (`12.80M / 13.00M`) direct-leaf calls miss `param_slots_are_identity` and call `#[cold] stage_non_identity_direct_leaf_args` — and **100.0% (`0` non-contiguous across all 86 cases!)** are contiguous (`base..base+argc`).
   - **Measured 9-pair iMac screen** (`20261206T232649Z-t077-s12-exp-c4param`, `def8acb9`: `contiguous_param_base: u16` + slim `u64` `CallLocal` prologue + single-site `BindingCell::with_value`):
     - **Development (10)**: **`0.9936` insns / `0.9932` wall** (10/10 insns win; `immutable 0.9883/0.9776`, `js-yaml 0.9892/0.9846`, `moment 0.9945/0.9858`, `lodash 0.9844/0.9909`, `papaparse 0.9925/0.9912`).
     - **External (14)**: **`0.9929` insns / `0.9958` wall** (`controlflow-recursive 0.9703/0.9678`, `bitops-3bit-bits-in-byte 0.9833/0.9701`, `math-spectral-norm 0.9841/0.9759`, `hash-map 0.9918/0.9928`, `imaging-darkroom 0.9884/0.9945`).
     - **Broad+Sentinel (13)**: **`0.9910` insns / `0.9887` wall** (`captured_read 0.9584/0.9294`, `plain_function_call 0.9766/0.9626`, `recursive_call_tree 0.9711/0.9748`, `capturing_closure_call 0.9818/0.9707`, `many_locals_call 0.9885/0.9797`).
     - **Codegen**: **`Vm::dispatch::<false>` is 100% byte-identical (`19,456 B`, `subq 344 B`, `(%rbp) 524`, `regs_ptr = %r13`)**; `try_fast_call_local` shrinks `-112 B` (`3,808 → 3,696 B`); zero new `unsafe`.
2. **4b — `GlobalBindingCache` `fast_layout_id` (`0` hits)**:
   - **86-case probe**: `fast_layout_id = 0` hits and `prop_cold = 0` hits across all 86 cases (`0 / 172.94M` loads); **100.0%** of cached global loads (`9.96M` Dev, `162.88M` Ext — `141.5M` `imaging-gaussian-blur`, `8.2M` `audio-oscillator`, `5.8M` `imaging-darkroom`, `4.5M` `moment`, `2.4M` `bitops-bitwise-and`) take `GlobalLoadEntry::RealmCell`.
   - **Measured 5-pair iMac screen** (`20261206T234259Z-t077-s12-exp-c4gbc5`, `a1005e37`, outlining only `fast_layout_id` to `#[cold]`): Dev `0.9999` insns, Ext14 `0.9991` insns (`bitops-bitwise-and 0.9930`, `math-partial-sums 0.9971`), Broad+Sent `1.0000` insns. Outlining `fast_layout_id` alone is negligible because `try_fast_global_op` is only `0.85%` of Dev and the real per-load cost on `RealmCell` is the **double `RefCell::borrow()`** (`GlobalBindingCache.state.borrow()` + `BindingCell.0.state.borrow()`). Worth folding into a broader out-of-line binding/capture streamlining sub-step (eliminating the `GlobalBindingCache` `RefCell` borrow on `RealmCell` loads alongside `try_captured_cell_load` widening), not as a standalone stage.
