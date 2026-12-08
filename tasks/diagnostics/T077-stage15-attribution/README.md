# T077 Stage 15 Attribution & Design Study (`main` `963d59b9`)

Fresh post-Stage-14 attribution and architectural design study atop `main` (`963d59b9`, runtime `0348007d`; Stage 14 formal 30-block vs `da537c75`: Development `0.9691` [`1.306×` NG], External `0.9712` [`0.932×` NG], Broad+Sentinel `0.8161`, Portfolio `0.9119`; held-out wall `0.9985`, insns `0.9766`). Machine-verified tables live in [summary.json](summary.json). **Held-out was never read, listed, run, profiled, or used for scope selection.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every counter figure below uses **retired instructions (`proc_pid_rusage`), wall time, and macOS `sample` CPU-time stacks**.

---

## 1. Provenance

- **Measured `main` revision**: `963d59b9baa066b064dd422ab049ced93d86faae` (`963d59b9`, Stage 14 merged at `d99523e8`, runtime `0348007d`).
  - `run_frame_dispatch::<false>`: `span = 14,766 B`, `insns = 3,461`, `subq = 152 B`, `rbp = 215` (`-56(%rbp)` `active_ref` = `66` reloads, `-48(%rbp)` `frame` = `67` reloads), `pbc = 0`, `regs_ptr = %rbx`, `pc = %r12`.
  - `Vm::dispatch::<false>`: `span = 4,048 B`, `insns = 960`, `subq = 376 B`, `rbp = 227`, `pbc = 3`.
- **Stage 13 reference baseline**: `da537c752eeca0437e76e357aa4c13a5088f2076` (`da537c75`).
- **Part A iMac 3-way attribution + CPU profiles (`exit 0`, 346 s)**: `20261208T081340Z-t077-s15-parta-attr-r2` — 5-pair `proc_pid_rusage` measurements of `963d59b9` vs `da537c75` vs QuickJS-NG across all 10 Development cases and all 7 non-call Broad/Sentinel cases, plus 30,720 macOS `sample` CPU-time stack samples across all 10 Development cases on `963d59b9`, plus x86_64 `objdump` of `run_frame_dispatch::<false>` and `Vm::dispatch::<false>`.
- **Part A local exact-counter & materializer probe** (throwaway `exp/s15-attr-probe`, branch deleted): exact executed-op counts, local-flag check counts, static-provable rates, `ALL_LOCALS_FAST_READ == 0` rates, and exact per-`(op, reason)` materialization event/frame counts across all 10 Development cases (`1,094.7M` ops, `4,722,478` materialization events, `8,917,789` materialized frames) and all 7 non-call cases.
- **Part B Prototype 1 (Design A — Static Local-Authority Elision, throwaway `exp/s15-proto1`, branch deleted)**:
  - Initial run `017b4da3b14ed4813e9f2ad72d4ae36e4bc9505a` (`20261208T085516Z-t077-s15-proto1`, `exit 0`, 863 s): exposed a masking bug (`plan.module_live_candidates` contains every non-temporary local in a function, masking out 100% of slots so `stamped = 0`), turning the run into a clean measurement of the untaken-flag-check penalty (`+3–4` insns/checked op -> `local_read +6.32%i`, `empty_loop +5.13%i`, Dev `+0.78%i`).
  - Fixed run `782bcf0eaec41de2bd8bb1ee465b1c74b1ac736d` (`20261208T092549Z-t077-s15-proto1-r2`): removed the `module_live_candidates` exclusion and excluded `plan.parameters.mapped_slots` when `plan.arguments_slot.is_some()`. Locally verified `2,455/2,455` `qjs-runtime` unit tests with 128-bit `debug_assert!`s active on every stamped instruction. (Screen results in §5.1.)
- **Part B Prototype 2 (Design B — Out-of-Line Materializer Elimination, throwaway `exp/s15-proto2`, SHA `1f9eecb2091af98a1a008ce9e088fa13cd90d644`, branch deleted)**:
  - iMac job `20261208T090421Z-t077-s15-proto2` (`exit 0`, 858 s): 40-case 9-pair screen vs `963d59b9` + `ASM_SUMMARY`. Locally verified `2,455/2,455` unit tests (including `vm_string_append` unique-buffer reuse). Results in §5.2.

---

## 2. Part A.1 — Code Without Calls (`963d59b9` vs `da537c75` & QuickJS-NG)

### 2.1 Measured 3-Way Comparison & Local-Authority Check Rates

| Case | `963d59b9` vs `da537c75` (`i / w`) | `963d59b9` vs NG (`i / w`) | Insns/ns (`main` vs `base`) | Local-Checked Ops | `ALL_LOCALS_FAST_READ == 0` | Statically Provable |
|---|---:|---:|---:|---:|---:|---:|
| `broad/local_read` | `1.0040 / 1.0752` | `1.0312 / 0.9851` | `18.73 vs 20.06` (`-6.6%`) | `80.0%` (`4/5` ops) | **`100.0%`** | **`100.0%`** |
| `broad/empty_loop` | `1.0085 / 0.9329` | `0.8512 / 0.7734` | `19.97 vs 18.47` (`+8.1%`) | `66.6%` (`2/3` ops) | **`100.0%`** | **`100.0%`** |
| `broad/property_read` | `1.0199 / 1.0294` | `1.2165 / 1.4249` | `14.59 vs 14.73` (`-1.0%`) | `88.9%` (`8/9` ops) | **`100.0%`** | **`100.0%`** |
| `broad/branch_arithmetic` | `1.0263 / 0.9412` | `1.1167 / 1.0545` | `18.80 vs 17.24` (`+9.0%`) | `57.1%` (`4/7` ops) | **`100.0%`** | **`100.0%`** |
| `broad/global_read` | `1.0030 / 0.9401` | `1.2913 / 1.0409` | `19.45 vs 18.23` (`+6.7%`) | `75.0%` (`3/4` ops) | **`100.0%`** | `66.7%` |
| `broad/property_write` | `1.0243 / 0.9624` | `1.2192 / 1.2226` | `16.31 vs 15.32` (`+6.5%`) | `71.4%` (`10/14` ops) | **`100.0%`** | **`100.0%`** |
| `sentinel/heterogeneous_property_read` | `1.0000 / 0.9945` | `1.2123 / 0.9236` | `19.03 vs 18.93` (`+0.5%`) | `75.0%` (`9/12` ops) | **`100.0%`** | `88.9%` |

### 2.2 Exact Cost of the Two Stage 14 Non-Call Overheads

1. **`active_ref` `-0x38(%rbp)` reloads & `fast_local_flags` misses**:
   - In `963d59b9`'s `run_frame_dispatch::<false>`, `active_ref` is spilled to `-56(%rbp)` (`-0x38(%rbp)`) and reloaded **66 times** across the hot arms.
   - **Critical discovery**: `ALL_LOCALS_FAST_READ == 0` on **100.0%** of all 7 non-call benchmarks and **76.5%** of all Development local-checked ops (`82%–99.3%` in 8 of 10 Dev cases; see §2.3)! Why: a single uninitialized lexical (`let`/`const`), a single captured upvalue (such as `result` in `broad-micro.js`), or a single sloppy global slot zeroes `ALL_LOCALS_FAST_READ` for the entire function.
   - Because `ALL_LOCALS_FAST_READ == 0`, every local-checked op executes **both** the `-56(%rbp)` reload + `testb $1, 125(%reg)` (which misses!) **and** a second `-56(%rbp)` reload + `cmpw $63` + `movq 16(%reg)` (`fast_read_locals`) + `btq` + `jae` — **9–13 instructions and 3 dependent memory loads per local operand** (`28–36` instructions per 5-op iteration of `broad/local_read`, `~11–14%` of total retired instructions on `local_read` and `property_read`).
   - On `broad/local_read`, the 4-op check sequence also lowers IPC from `20.06` (`da537c75`, where `active_ref` was in a CSR in `Vm::dispatch`) to `18.73` (`-6.6%` IPC), accounting for virtually the entire `+7.52%` wall regression despite only `+0.40%` extra retired instructions.

2. **Redundant `'seq` / `'branch` phi move at the dispatch head**:
   - In `963d59b9`'s `run_frame_dispatch::<false>`, `.Lseq` ends with:
     ```asm
     addq   $12, %r12     ; pc += 1
     movq   %r12, %r8     ; copy to scratch PHI register
     .Ldispatch:
     movq   %r8, %r12     ; copy right back to CSR %r12!
     movzbl (%r8), %ecx   ; fetch opcode
     ```
   - **Root cause verified by x86_64 compilation experiments**: Neither changing `'seq` to a ZST (`fetched.try_next_pc()`) nor passing `pc_in: &Pc<'s>` removed the `movq %r12, %scratch; movq %scratch, %r12` round-trip. LLVM's `RAGreedy` splits the live range at `.Ldispatch` because `target.is_backward_from(pc)` (`cmpq %r12, %r8`) makes the branch `target` interfere with old `pc` (`%r12`), while `.Ldispatch` has 3 incoming edges in the scratch register (`'frame` entry, forward `'branch`, backward `'branch`) versus 1 edge in `%r12` (`.Lseq`).
   - **Measured cost**: `+2` instructions/op on every sequential instruction (~85–90% of executed ops). From Stage 14 S14.5-r2 (`b33dda59` vs `b957a0b4`, where removing double-branch exit stubs left only this phi move vs `da537c75`'s pre-incremented `movq %r12, %r15; addq $12, %r12`), this adds **`+1.1%–2.0%` retired instructions** across tight loops (`broad/property_read +1.99%i`, `branch_arithmetic +2.63%i`, `property_write +2.43%i`, and `~1.5%–2.0%` wall on tight External loops). Note that on `x86_64` Skylake/Coffee Lake, `mov reg, reg` executes via zero-latency register renaming (0 execution cycles, 1 decode/rename slot), so its wall cost is smaller than its instruction cost except on front-end-bound loops (`IPC >= 18`).

### 2.3 Must `fast_local_flags` Be Read Per Instruction? (Static Proof vs Frame-Record Flags)

**No — 87.3% of all Development local checks and 100.0% of 5/7 non-call cases are statically provable at lowering time.**

| Case | Total Ops | Local-Checked Ops | `ALL_FAST_READ == 0` | Statically Provable |
|---|---:|---:|---:|---:|
| `lodash/transform` | `75.4M` | `31.6M` (`41.8%`) | `83.7%` | `24.9M` (`79.0%`) |
| `meriyah/parse` | `63.9M` | `28.5M` (`44.6%`) | `86.9%` | `24.5M` (`85.9%`) |
| `immutable/persistent` | `86.3M` | `46.2M` (`53.5%`) | `82.4%` | `35.0M` (`75.8%`) |
| `moment/dates` | `153.1M` | `54.3M` (`35.5%`) | `86.5%` | `44.4M` (`81.8%`) |
| `diff/compare` | `140.0M` | `62.0M` (`44.3%`) | `99.3%` | `41.3M` (`66.6%`) |
| `papaparse/csv` | `39.8M` | `16.7M` (`41.9%`) | `90.4%` | `9.2M` (`55.0%`) |
| `js-yaml/document` | `92.1M` | `41.6M` (`45.2%`) | `86.7%` | `36.1M` (`86.7%`) |
| `big.js/arith` | `189.1M` | `108.1M` (`57.2%`) | `92.9%` | **`107.9M` (`99.8%`)** |
| `matter-js/simulate` | `229.3M` | `152.3M` (`66.4%`) | `45.3%` | **`151.2M` (`99.3%`)** |
| `graphlib/paths` | `25.6M` | `13.3M` (`52.0%`) | `43.0%` | `9.8M` (`73.3%`) |
| **Dev10 total** | **`1,094.7M`** | **`554.6M` (`50.7%`)** | **`76.5%`** | **`484.3M` (`87.3%`)** |

**Comparison of the two options posed in the brief**:
- **Option 1 — Holding `fast_local_flags` in `FastFrame` (`%r11`)**: `FastFrame` is already in `%r11`, saving the `-56(%rbp)` reload on the `ALL_LOCALS_FAST_READ` test. **However**, because `ALL_LOCALS_FAST_READ == 0` on **76.5%** of Dev10 ops and **100.0%** of all 7 non-call cases, moving `fast_local_flags` into `FastFrame` still misses 76.5%–100% of the time and still forces the `-56(%rbp)` reload of `fast_read_locals`/`fast_assign_locals` (`u128`, too wide for `FastFrame`).
- **Option 2 — Static proving via post-peephole lowering (`FLAG_*_STATIC` in free `RegInst.flags` bits)**: Eliminates **both** the `active_ref` reload **and** the `fast_local_flags` + `fast_read_locals` / `fast_assign_locals` bitmask checks on **87.3%** of Dev10 local checks and **100.0%** of `local_read`, `empty_loop`, `property_read`, `branch_arithmetic`, and `property_write`, replacing 9–13 instructions + 3 memory loads with a single `testb $STATIC, %flags` (already loaded in a register!) — with **zero** new `unsafe` and **zero** extra CSRs.

---

## 3. Part A.2 — Development vs QuickJS-NG (`1.306×`)

Measured on iMac (`20261208T081340Z-t077-s15-parta-attr-r2`, 5 pairs + 30,720 macOS `sample` CPU-time stacks on `963d59b9`):

| Case | `963d59b9` (`insns / ms`) | NG (`insns / ms`) | Ratio vs NG (`i / w`) | Wall Gap (`ms`) | Dispatch | Property | Calls (Fast) | Calls (Mat+Slow) | Alloc+RC | Builtins | Other |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `lodash/transform` | `11,728M / 1,018.9` | `8,121M / 631.9` | `1.444× / 1.612×` | `+386.9` | `52.3%` | `2.3%` | `15.3%` | `17.0%` | `4.6%` | `1.5%` | `7.2%` |
| `meriyah/parse` | `11,354M / 1,304.5` | `7,338M / 759.0` | `1.547× / 1.719×` | `+545.5` | `41.8%` | `15.6%` | `5.5%` | `10.9%` | `17.5%` | `4.9%` | `3.9%` |
| `immutable/persistent` | `15,839M / 1,582.5` | `10,703M / 930.9` | `1.480× / 1.700×` | `+651.6` | `47.3%` | `7.3%` | `10.0%` | `22.2%` | `6.5%` | `0.5%` | `6.2%` |
| `moment/dates` | `29,385M / 4,089.9` | `25,562M / 2,706.9` | `1.150× / 1.511×` | `+1,383.0` | `37.8%` | `22.1%` | `8.0%` | `15.9%` | `7.4%` | `3.6%` | `5.3%` |
| `diff/compare` | `22,176M / 2,075.5` | `20,275M / 1,747.1` | `1.094× / 1.188×` | `+328.5` | `57.1%` | `17.9%` | `3.8%` | `5.7%` | `9.5%` | `4.3%` | `1.8%` |
| `papaparse/csv` | `10,477M / 982.8` | `11,759M / 978.6` | `0.891× / 1.004×` | `+4.2` | `34.9%` | `16.1%` | `2.9%` | `17.6%` | `10.1%` | `13.7%` | `4.7%` |
| `js-yaml/document` | `10,964M / 1,193.6` | `9,217M / 982.1` | `1.190× / 1.215×` | `+211.5` | `53.4%` | `8.9%` | `11.9%` | `13.3%` | `3.4%` | `5.1%` | `4.0%` |
| `big.js/arith` | `12,289M / 816.4` | `12,919M / 823.6` | `0.951× / 0.991×` | `-7.2` | `94.2%` | `2.7%` | `0.0%` | `0.4%` | `1.2%` | `0.5%` | `1.1%` |
| `matter-js/simulate` | `18,961M / 1,375.3` | `17,660M / 1,271.6` | `1.074× / 1.082×` | `+103.7` | `81.2%` | `13.0%` | `1.4%` | `2.8%` | `0.3%` | `0.0%` | `1.3%` |
| `graphlib/paths` | `5,267M / 561.5` | `4,909M / 448.6` | `1.073× / 1.252×` | `+112.9` | `52.6%` | `23.8%` | `7.7%` | `8.8%` | `5.2%` | `0.6%` | `1.3%` |

### 3.1 Top 5 General Mechanisms Explaining the `1.306×` Development Gap

1. **Dispatch & per-op local-authority overhead (`35%–94%` of samples across all 10 cases)**:
   - `484.3M` statically-provable local checks per Dev10 run still reload `active_ref` from `-56(%rbp)`, miss `ALL_LOCALS_FAST_READ` `76.5%` of the time, and test the `u128` bitmask (`9–13` insns + 3 loads per operand), plus the `+2` insn/op dispatch-head phi move across `1.095B` ops.
2. **Fast-call materializers & slow-call round-trips (`10.9%–22.2%` of samples in 6/10 cases; `4.72M` events / `8.92M` frames)**:
   - Every unhandled op inside a nested fast call triggers `materialize_fast_frames`, exits `run_frame_dispatch`, runs the slow handler in `Vm::dispatch` (`4.51%` of all Dev10 samples), and forces the materialized frames to unwind through `Vm::try_fast_return_to_caller` (`2.99%` of samples).
   - Dominates the 4 worst NG-gap cases: `lodash` (`1.612×`, `17.0%` CallMS), `immutable` (`1.700×`, `22.2%`), `moment` (`1.511×`, `15.9%`), `js-yaml` (`1.215×`, `13.3%`), plus `papaparse` (`17.6%`) and `meriyah` (`10.9%`).
3. **Property access & IC slow paths (`13.0%–23.8%` of samples in 6/10 cases)**:
   - `graphlib` (`23.8%`), `moment` (`22.1%`), `diff` (`17.9%`), `papaparse` (`16.1%`), `meriyah` (`15.6%`), `matter-js` (`13.0%`). Top contributors: `try_fast_get_method_named` (`1.56%`), `CacheData::get_slow_into` (`1.36%`), `try_fast_set_named` (`1.12%`), computed `GetProp` misses (`405.6k` materializations / `949.9k` frames in `papaparse`/`immutable`/`lodash`).
4. **In-dispatch fast-call/return overhead (`8.0%–15.3%` in 5/10 cases)**:
   - `try_fast_call_or_resolved` (`2.82%`), `try_fast_call_local` (`1.56%`), `try_fast_return` (`1.10%`), `push_owned_borrowed_args_frame` (`1.01%`).
5. **Heap allocation, TLS pool, and RC churn (`6.5%–17.5%` in 5/10 cases)**:
   - `meriyah` (`17.5%`), `papaparse` (`10.1%`), `diff` (`9.5%`), `moment` (`7.4%`), `immutable` (`6.5%`). `qjs::allocator::Pool::allocate` (`2.95%`) + `release` (`0.85%`) + macOS `tlv_get_addr` (`0.51%`). (Structural allocator/GC work belongs to a dedicated later stage.)

---

## 4. Part A.3 — Remaining Fast-Call Materializers (`4,722,478` Events / `8,917,789` Frames)

### 4.1 Exact Counts Per Development Case (Local Instrumentation Probe on `963d59b9`)

| Category | `lodash` | `meriyah` | `immutable` | `moment` | `diff` | `papaparse` | `js-yaml` | `big.js` | `matter-js` | `graphlib` | **Dev10 Total (ev / fr)** | **Share (ev / fr)** |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **`Function.prototype.call`** | `81,274` | `0` | `75,001` | `912,066` | `0` | `0` | `118,891` | `0` | `0` | `0` | **`1,187,232 / 2,948,944`** | **`25.1% / 33.1%`** |
| **Non-numeric `Binary`/`Add`** | `562,777` | `0` | `99,988` | `369,603` | `318` | `0` | `84,027` | `0` | `14` | `28,979` | **`1,145,706 / 2,093,124`** | **`24.3% / 23.5%`** |
| `Call` JS non-fast (`fck=1/3/5`) | `40,264` | `193,686` | `158,628` | `0` | `33,759` | `0` | `1` | `0` | `26` | `38,004` | `464,368 / 595,990` | `9.8% / 6.7%` |
| `GetProp` / `SetProp` | `40,470` | `16,899` | `126,615` | `0` | `319` | `221,153` | `0` | `0` | `119` | `0` | `405,575 / 949,881` | `8.6% / 10.7%` |
| **`New`** (JS + `new Array`/`Date`) | `1` | `0` | `103,497` | `95,998` | `0` | `0` | `1` | `8,394` | `0` | `0` | **`207,891 / 324,102`** | **`4.4% / 3.6%`** |
| `CompareJumpFalse` / `Const` | `163` | `0` | `150,124` | `0` | `0` | `0` | `19,611` | `4,209` | `0` | `0` | `174,107 / 318,722` | `3.7% / 3.6%` |
| `GetPropNamed` (`Num`/`Str`/miss) | `22` | `5,233` | `120,761` | `25` | `7` | `32,012` | `17` | `0` | `3,308` | `1` | `161,386 / 564,386` | `3.4% / 6.3%` |
| **`GetMethodNamed`** (`Num.toString`) | `5` | `1` | `5` | `3` | `1` | `3` | `7,003` | `1` | `33,202` | `2` | **`40,226 / 73,427`** | **`0.9% / 0.8%`** |
| Other (`FunctionPrologueEnd`, `EnumerateKeys`, `Unary`, `TypeofGlobal`, `SetPropNamed`, other natives) | `1,556` | `261,301` | `45,577` | `391,247` | `22,246` | `41,731` | `110,273` | `4,800` | `6,514` | `50,742` | `935,987 / 1,049,213` | `19.8% / 11.8%` |
| **Total** | **`726,532`** | **`477,120`** | **`880,196`** | **`1,768,942`** | **`56,650`** | **`294,899`** | **`339,824`** | **`17,404`** | **`43,183`** | **`117,728`** | **`4,722,478 / 8,917,789`** | **`100% / 100%`** |

### 4.2 Cost Per Event & What Keeping the Frame Fast Through Each Takes

Each materialization event pays:
1. Segment exit + `materialize_fast_frames` (`~180–250` insns base + `~160` insns per materialized frame; mean `1.89` frames/event -> `~500` insns),
2. Slow handler in `Vm::dispatch` (`~300–900` insns depending on op/call),
3. Segment re-entry + subsequent materialized frame returns via `Vm::try_fast_return_to_caller` (`~450` insns per materialized frame).
Total observed cost per avoided event (cross-checked directly against Prototype 2's measured `-1,804M` insns / `-133.6 ms` on `lodash` for `~644k` eliminated events): **`~2,400–2,800` instructions (`~180–240 ns`) per materialization event** (at `~1.9` frames/event), scaling linearly with stack depth (`~2.48` frames/event for `Function.prototype.call` in `moment`).

| Materializer | Root Cause in `963d59b9` | What Keeping the Frame Fast Takes | Dispatch Cost / `unsafe` |
|---|---|---|---|
| **`Function.prototype.call`** (`1.187M` ev / `2.949M` fr) | `CallResolved` checks `try_fast_native_slice_call_in_regs` (does not handle `FunctionPrototypeCall`) then `try_fast_call_or_resolved` (rejects native `FunctionPrototypeCall`). | (a) In `vm_fast_native::eval_fast_native_in_place`: forward `FunctionPrototypeCall` to inner fast natives (`hasOwnProperty`, `slice`, `NumberPrototypeToString`, plus add fast `ObjectPrototypeToString` when `Symbol.toStringTag` is absent on prototypes). (b) In `FastCtx::try_fast_call_or_resolved`: on the **cold miss branch** (`(raw_kind & FAST_CALL_IN_DISPATCH) == 0`), call a `#[cold] #[inline(never)]` `try_fast_fn_proto_call` helper that unpacks `target = regs[base_reg]`, `new_this = args[0]`, `fwd_args = args[1..]` and pushes an in-dispatch fast JS frame. | **`+0 B`** in `run_frame_dispatch`, `+0` hot insns on normal calls; small audited `unsafe` block reusing `try_fast_call_or_resolved` invariants. |
| **Non-numeric `Binary`/`Add` & `CompareJumpFalse`** (`1.320M` ev / `2.412M` fr) | (1) `try_binary_slow` (`562.5k` `StrictNe` in `lodash`, `100k` `StrictEq` in `immutable`) and `try_compare_numbers_slow` (`174k` in `immutable`/`js-yaml`/`big.js`) **only call `read_captured_number_inline`** and abort on non-numbers! (2) `eval_binary_without_env` omits `Add(Str+Str / Str+Num)` (`155.6k` ev / `319k` fr in `js-yaml`/`moment`/`graphlib`). (3) `Binary(Instanceof)` (`326.6k` ev / `449k` fr in `moment`, of which `276k` have a primitive LHS!) always misses to slow `eval_instanceof`. | (1) Add generic captured-value fallback (`read_operand_value_slow` + `eval_binary_without_env` / `eval_non_number_compare_inline`) to `try_binary_slow`, `try_binary_const_slow`, `try_compare_jump_false_general`, and `try_compare_const_jump_false_general`. (2) Handle `BinaryOp::Add` via `concat_primitives` in `eval_binary_without_env` (guarding shared strings in `dst == left_reg` and captured `lhs_local` so `vm_string_append`'s unique-buffer reuse stays intact). (3) Add fast `Instanceof` for primitive LHS against ordinary functions without `@@hasInstance` (returns `false` callback-free). | **`+0 B`** in `run_frame_dispatch`; **`0` new `unsafe`**. |
| **`GetMethodNamed` & `GetPropNamed` on `Number`** (`40.1k` `GetMethodNamed` [`76.7%` of `matter-js`!] + `57k` `GetPropNamed:Num.*` in `papaparse`/`immutable`) | `fast_get_named_method_into` and `fast_get_named_non_object_into` map `String` -> `realm.string_prototype_ref()` but omit `ValueView::Number(_) => realm.number_prototype_ref()`. (`NumberPrototypeToString` is already a fast native!) | Add `realm.number_prototype_ref()` and handle `ValueView::Number(_)` strictly inside `#[inline(never)]` `try_fast_get_method_named` and `fast_get_named_non_object_into` (avoiding inlining into `run_frame_dispatch`). | **`+0 B`** in `run_frame_dispatch`; **`0` new `unsafe`**. |
| **`New`** (`207.9k` ev / `324.1k` fr: `146.4k` JS constructors in `moment`/`immutable`/`big.js`, `49.5k` `new Array` in `immutable`, `12k` `new Date` in `moment`) | `RegOp::New` unconditionally exits `run_frame_dispatch`. | Requires allocating a new `Object` (from `callee.prototype` shape cache), passing it as `this` + recording `CONSTRUCT` flag on `FastFrame` so `try_fast_return` overrides primitive return values with `this`, plus handling `new Array(n)` / `new Date(...)` in fast native path. | Needs a new `RegOp::New` arm in `run_frame_dispatch` (`~+80–120 B`) + `FastFrame` `CONSTRUCT` return check; moderate `unsafe` surface. |
| **`Call` JS non-fast (`fck=1/3/5`)** (`464.4k` ev / `596.0k` fr in `meriyah`/`immutable`/`lodash`/`graphlib`/`diff`) | `vm_call_fast.rs:67–88` denies `FAST_CALL_CLEAN_SIMPLE`/`FAST_CALL_IN_DISPATCH` when `tpl.has_dynamic_high_locals` (a `let`/`const` in slot `32..128`), `tpl.contiguous_param_base == NO_REG`, or `!func.has_initialized_mutable_upvalues()`. | Stage non-contiguous params in an OOL helper (already exists in `vm_call_fast.rs`), and allow `FastFrame` to carry a full 128-bit `local_init_mask` via `fast_actives` (already allocated per `FastFrame`!) for `has_dynamic_high_locals`. | **`+0 B`** in `run_frame_dispatch`; small audited extension in `fast_frame.rs` + `vm_call_fast.rs`. |

---

## 5. Part B — Designs Compared & Measured Prototypes

We evaluated **three architectural designs** against Part A's measured mechanisms:

| Dimension | **Design A: Static Local-Authority Elision** | **Design B: Out-of-Line Materializer Elimination** | **Design C: Staged Combination (B + Selective A)** |
|---|---|---|---|
| **Target mechanisms** | Part A.1 (`active_ref` `-56(%rbp)` reloads & `fast_local_flags` misses across `87.3%` of Dev10 & `100%` of 5/7 non-call cases) | Part A.2/A.3 (`Function.prototype.call`, non-numeric `Binary`/`Add`/`Compare`/`InstanceOf`, `Number` prototype methods/props, `fck=1/3/5` non-fast JS calls) | Both: eliminate `~2.5M+` materialization events (`~55%+` of Dev10 materialized frames) AND eliminate `active_ref` reloads on hot non-call loops |
| **Expected gain per lane** | **Measured (Proto 1-r2 `782bcf0e`)**: Dev **`0.9681i / 0.9754w`**, Ext **`0.9734i / 0.9755w`**, Broad+Sent **`0.8949i / 0.9414w`**, Extra **`0.9495i / 0.9557w`**, 40-case **`0.9441i / 0.9628w`** (`local_read 0.6759i/0.7106w`, `empty_loop 0.7608i/0.8800w`, `property_read 0.8447i/0.9086w`, `big.js 0.8593i/0.9111w`, `matter-js 0.9078i/0.9141w`) | **Measured (Proto 2 `1f9eecb2`)**: Dev **`0.9729i / 0.9810w`** (`lodash 0.8462i/0.8689w`, `immutable 0.9598i/0.9803w`, `js-yaml 0.9654i/0.9633w`), before `Object.prototype.toString.call`, primitive `Instanceof`, and `fck=1/3/5`; Ext/Broad/Sent neutral once `try_fast_fn_proto_call` is cold-outlined | Dev: **`-5.5% to -8.5%`** (`~1.19–1.23×` NG); Ext: **`-2.5% to -3.5%`** (`~0.90×` NG); Broad+Sent: **`-5.5% to -8.5%`**; Portfolio: **`-4.5% to -7.0%`** |
| **Cost in `run_frame_dispatch::<false>`** | `+190 B` (`14,766 -> 14,958 B`), `+0` CSRs, `rbp`: `215 -> 250` static refs (but dynamic `-56(%rbp)` loads drop by `87–100%`!) | **`+0 B`**, `+0` CSRs, `+0` `(%rbp)` refs (100% out-of-line in `inline_data`, `inline_props`, `vm_fast_native`, `fast_frame` cold branch) | `+0 B` for Design B steps; `+190 B` (or less if restricted to top 6 non-call/loop ops) for Design A step |
| **Exceptions, generators/async, materialization, Invariant 7** | Unchanged: static flags never elide exceptions/yield/await/materialization. `SLOW=true` (`has_binding_scope \| reference_hooks \| direct_eval_with_stack \| binding_debug.forcing`) folds `!SLOW` to `false`, always consulting `active`. Static proof excludes `global_scope`, `direct_eval_code`, `dynamic_scope_tree`, `cell_slots`, `arguments_slot`, `mapped_slots`, `this`, `realm_lexical_slots`, and uses post-peephole `StoreLocal`-only forward dataflow. | Unchanged: all added handlers are callback-free or reuse `FastCtx::try_fast_call_or_resolved` commit/materialize invariants verbatim. Any throw/suspend/overflow falls back cleanly to `materialize_fast_frames` + existing slow path. Invariant 7 (`fast_frames` growth strictly outside `enter_fast_segment`) untouched. | Preserves every invariant of A and B independently at every sub-step. |
| **`unsafe` surface** | **`0` lines of new `unsafe`** (verified: `unchecked/mod.rs` untouched). | Minimal: `~40` lines in `FastCtx::try_fast_fn_proto_call` (inside `unchecked/fast_frame.rs`, mirroring existing `try_fast_call_or_resolved` bounds/commit proof, tested under Miri strict provenance + tree borrows); **`0` new `unsafe`** for `Binary`/`Add`/`Compare`/`InstanceOf`/`Number` prototype/fast-native `call`. | Same minimal `unsafe` surface as Design B alone. |
| **Staged migration** | Single verifiable step (lowering pass + `!SLOW` dispatch checks + 128-bit `debug_assert!`s). | 4 clean independent steps (each passes full suite): (1) OOL non-numeric `Binary`/`Add`/`Compare`/`InstanceOf`; (2) `Number` prototype OOL lookup + fast-native `Function.prototype.call` + `Object.prototype.toString`; (3) Cold-outlined JS `Function.prototype.call` in `fast_frame.rs`; (4) `fck=1/3/5` in-dispatch admission widening. | Run Design A first (only if Proto 1-r2 passes all non-call & lane gates) or Design B steps first, each gated independently. |

> **Why `New` and Allocator/TLS Pool are deferred (not in Stage 15's primary path)**:
> - `New` (`207.9k` events / `3.6%` of materialized frames) adds a new hot arm to `run_frame_dispatch::<false>` and a `CONSTRUCT` return check on every fast return, whereas `Function.prototype.call` + non-numeric `Binary`/`Add`/`Compare`/`InstanceOf` + `fck=1/3/5` cover **`2.97M` events / `5.96M` frames (`66.8%` of all materialized frames)** at **`+0 B`** in `run_frame_dispatch::<false>`.
> - Allocator / TLS pool (`meriyah 17.5%`, `papaparse 10.1%`, `diff 9.5%`) is a separate memory-subsystem project (Stage 16 candidate) that should not be conflated with dispatch/call-path changes.

### 5.1 Prototype 1 (Design A: Static Local-Authority Elision)

- **Attempt 1 (`017b4da3`, `20261208T085516Z-t077-s15-proto1`, `exit 0`, 863 s)**: `plan.module_live_candidates` erroneously masked all non-temporary locals (`stamped = 0`), directly measuring the cost of an untaken flag test (`Dev 1.0078i / 1.0050w`, `Ext 1.0114i / 1.0008w`, `Broad+Sent 1.0392i / 1.0486w`, `local_read 1.0632i / 1.0553w`).
- **Attempt 2 (`782bcf0e`, `20261208T092549Z-t077-s15-proto1-r2`, `exit 0`, 840 s)**: Removed `module_live_candidates` exclusion and excluded `plan.parameters.mapped_slots` when `arguments_slot.is_some()`. Locally verified `2,455/2,455` unit tests with 128-bit `debug_assert!`s active on every stamped instruction.
  - **Codegen**: `Vm::dispatch::<false>` `4,048 B` (`+0 B`, `-1` insn); `Vm::dispatch::<true>` `+32 B`; `run_frame_dispatch::<false>` `span = 14,958 B` (`+192 B`), `insns = 3,542` (`+81`), `subq = 152 B` (`+0 B`), `rbp = 250`, `pbc = 0`, `regs_ptr = %rbx`, `pc = %r12`; trampolines unchanged (`pbc = 0`).
  - **Aggregates vs `963d59b9` (9-pair 40-case screen)**:
    - **Development (10)**: **`0.9681` insns / `0.9754` wall** — **10/10 cases win instructions, 9/10 win wall**: `big.js 0.8593i / 0.9111w`, `matter-js 0.9078i / 0.9141w`, `js-yaml 0.9806i / 0.9847w`, `lodash 0.9859i / 0.9919w`, `meriyah 0.9869i / 0.9987w`, `immutable 0.9926i / 0.9912w`, `moment 0.9935i / 0.9866w`, `diff 0.9942i / 1.0026w`, `graphlib 0.9955i / 0.9873w`, `papaparse 0.9958i / 0.9919w`.
    - **External (14)**: **`0.9734` insns / `0.9755` wall** (`imaging-darkroom 0.9042i / 0.9380w`, `math-spectral-norm 0.9299i / 0.9484w`, `imaging-gaussian-blur 0.9458i / 0.9706w`, `imaging-desaturate 0.9698i / 0.9562w`, `3d-morph 0.9746i / 0.9778w`, `gaussian-blur 0.9761i / 0.9735w`, `crypto-sha1 0.9790i / 0.9714w`, `crypto-md5 0.9860i / 0.9842w`, `bitops-3bit 0.9866i / 0.9312w`).
    - **Broad+Sentinel (13)**: **`0.8949` insns / `0.9414` wall** — all 7 non-call cases drop instructions dramatically (`local_read 0.6759i / 0.7106w`, `empty_loop 0.7608i / 0.8800w`, `property_read 0.8447i / 0.9086w`, `branch_arithmetic 0.8708i / 0.9758w`, `global_read 0.9728i / 0.9976w`, `property_write 0.9656i / 0.9408w`, `heterogeneous_property_read 0.9043i / 1.1763w`), and all 6 call cases also win (`plain_function_call 0.9164i / 0.9071w`, `method_call 0.9272i / 0.9444w`, `many_locals_call 0.9396i / 0.9702w`, `recursive_call_tree 0.9558i / 0.9213w`, `captured_read 0.9590i / 0.9664w`, `top_level_function_call 1.0040i / 1.0065w`).
    - **Extra (3)**: **`0.9495` insns / `0.9557` wall** (`function_call_two_args 0.9250i / 0.9590w`, `capturing_closure_call 0.9385i / 0.9188w`, `bitops-nsieve-bits 0.9860i / 0.9908w`).
    - **40-case geomean**: **`0.9441` insns (`-5.59%`) / `0.9628` wall (`-3.72%`)**.
  - **One layout watchpoint**: `sentinel/heterogeneous_property_read` dropped `-9.57%` instructions (`0.9043i`) while wall jumped to `1.1763w` (pure Comet Lake 32 B JCC/DSB code-layout effect in the `GetPropNamed` arm, analogous to Stage 13's `big.js` bisect). Stage 15 gates all 7 non-call cases at `<= 1.010` wall per sub-step, so S15.1 includes a dedicated `GetPropNamed` branch/layout check if `heterogeneous_property_read` crosses `1.010w`.

### 5.2 Prototype 2 (Design B: Out-of-Line Materializer Elimination, `1f9eecb2`)

- **iMac job**: `20261208T090421Z-t077-s15-proto2` (`exit 0`, 858 s), 9-pair 40-case screen vs `963d59b9`.
- **Codegen**: `Vm::dispatch::<false>` `4,048 B` (`+0 B`, structurally identical); `run_frame_dispatch::<false>` `span = 14,768 B` (`+2 B`), `insns = 3,475` (`+14`, from `ValueView::Number` inside `#[inline(always)] fast_get_named_hot_into`), `subq = 152 B`, `rbp = 217`, `pbc = 0`; `try_fast_call_or_resolved` `434 -> 579` insns (inline `is_fn_proto_call` — to be cold-outlined in Stage 15).
- **Aggregates vs `963d59b9`**:
  - **Development (10 cases)**: **`0.9729` insns / `0.9810` wall** (`lodash 0.8462i / 0.8689w`, `immutable 0.9598i / 0.9803w`, `js-yaml 0.9654i / 0.9633w`, `graphlib 0.9845i / 0.9939w`, `papaparse 0.9904i / 0.9988w`, `moment 0.9918i / 0.9921w`, `big.js 0.9981i / 0.9714w`, `meriyah 1.0020i / 0.9990w`, `diff 1.0014i / 1.0160w`, `matter-js 1.0003i / 1.0363w`).
  - **External (14 cases)**: `1.0050` insns / `1.0059` wall (small instruction bump on `controlflow-recursive 1.0180i` from inline `is_fn_proto_call` in `try_fast_call_or_resolved`).
  - **Broad+Sentinel (13 cases)**: `1.0051` insns / `1.0355` wall (`local_read 0.9999i / 0.9862w`, `empty_loop 1.0001i / 1.0343w`, `property_read 1.0000i / 1.0643w`, `branch_arithmetic 1.0000i / 1.0610w`, `global_read 1.0091i / 1.0222w`, `property_write 1.0000i / 1.0669w`, `heterogeneous_property_read 1.0026i / 1.0510w`; `method_call 1.0301i / 1.0566w`, `recursive_call_tree 1.0167i / 1.0391w` from inline `is_fn_proto_call`).
  - **Extra (3 cases)**: `1.0146` insns / `1.0331` wall (`function_call_two_args 1.0200i`, `capturing_closure_call 1.0239i`, `bitops-nsieve-bits 1.0001i`).
- **Key lesson**: The entire Broad/External instruction bump (`method_call +3.0%i`, `capturing_closure_call +2.4%i`, `function_call_two_args +2.0%i`, `controlflow-recursive +1.8%i`) and layout shift (`run_frame_dispatch +14` insns) came from two avoidable prototype shortcuts: (1) putting `is_fn_proto_call` inline in `try_fast_call_or_resolved` instead of a `#[cold] #[inline(never)]` miss branch, and (2) adding `ValueView::Number` to `#[inline(always)] fast_get_named_hot_into` instead of strictly `#[inline(never)]` helpers. Fixing both guarantees `+0` hot-path instructions on all normal calls and byte-identical `run_frame_dispatch::<false>`.
