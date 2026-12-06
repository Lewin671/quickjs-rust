# T077 Stage 11 Diagnostic Attribution (Part A)

Date: 2026-12-06
Comparison endpoints: `base = c2f42874` (`main`), `R1+R3 = 81622252`, `S11.1-r1 = 1c4c201b`, `cand (S11.1+S11.2) = 3b23b5ac`.
Host & metrics: iMac `x86_64-apple-darwin` (i7-10700, `rustc 1.95.0`, exact `build_cache.py` `RUST_RECIPE`, 9-pair screens per experiment).
Cycle-free note: the iMac cycle counter has been unreliable since `20261205T032714Z`, and `tools/benchmark/counters.py` uses macOS `proc_pid_rusage(RUSAGE_INFO_V4)` which exposes only `ri_instructions` and `ri_cycles` (no hardware branch-miss counter). All conclusions below rely on instructions, wall time (with 9-pair `[min, max]` intervals compared against `imac-x86_64-rust1.95-fat16-layout-v6.json` wall bands), dynamic VM op counters ([dynamic-counts.json](dynamic-counts.json)), and `x86_64`/`aarch64` disassembly. Raw iMac screen medians are recorded in [summary.json](summary.json).

## 1. Isolating Experiments Run

| Label | Job / Source | What it isolates | `Vm::dispatch::<false>` codegen audit |
| --- | --- | --- | --- |
| **A (R1+R3)** | `20261206T082854Z-t077-s11-diag-decomp` (`81622252` vs `c2f42874`) | S11.1 R1+R3 codegen headroom only | `%r15` `regs_ptr` |
| **B (S11.1-r1)** | `20261206T082854Z-t077-s11-diag-decomp` (`1c4c201b` vs `81622252`) | S11.1 R4 outlining (`is_truthy_heap`, `try_load_this`, R4.4) | `%rbx` `regs_ptr`, `473` stack ops |
| **C (S11.2)** | `20261206T082854Z-t077-s11-diag-decomp` (`3b23b5ac` vs `1c4c201b`) | S11.2 `Int32` immediate encoding & numeric paths | `%r15` `regs_ptr`, `444` stack ops, `mod32=28`, `8` `blendvpd` |
| **H1-OOL** | `20261206T083617Z-t077-s11-diag-h1-h2-h4` (throwaway `7c73f765`, deleted) | Branchy 3-way numeric decode with `#[inline(never)]` mixed helper | **`[FAIL]` `regs_ptr` SPILLED (6th historic spill!)**, `428` stack ops |
| **H1-inline** | `20261206T094222Z-t077-s11-diag-h1inline-h4clean-r3` (throwaway `045aa42e`, deleted) | Branchy 3-way numeric decode (`ii` -> `ff` -> inline `if`/`fi`), zero new calls | **All 5 gates PASS**: `%r15` `regs_ptr`, `432` stack ops, `344 B` frame, `blendvpd: 8 -> 2` |
| **H2-const** | `20261206T083617Z-t077-s11-diag-h1-h2-h4` (throwaway `a022849e`, deleted) | Compile-time `FLAG_CONST_INT32` + `RegCode::const_f64` for `*Const` | **Confounded**: `prologue_subq` `344 -> 392 B`, loop-top jumped `+652 -> +12,467 B`, `+4.9%..+9.7%` insns on `Int32` `*Const` |
| **H4-clean** | `20261206T094222Z-t077-s11-diag-h1inline-h4clean-r3` (`3b23b5ac` + exact `RUST_RECIPE` + `--align-loops=32`) | Pure loop-top alignment (`mod32=28 -> 12`) with identical source & flags | **All 5 gates PASS**: `%r15` `regs_ptr`, `444` stack ops, `344 B` frame, `13,940 B` hot body (+16 B pad) |
| **Counters** | Local instrumented throwaway (deleted); [dynamic-counts.json](dynamic-counts.json) | Exact dynamic `RR`/`RC`/`RCar_fi` operand types, per-site type stability, and S11.1 hit counts | — |

### Development 10-case aggregate decomposition (`insn / wall` geomean)

- **A (R1+R3 vs Base)**: `1.0032 / 1.0014`
- **B (S11.1-r1 vs R1+R3)**: `1.0078 / 1.0003` (S11.1 outlining adds `+0.78%` insns, **net `+0.03%` wall**)
- **C (S11.2 vs S11.1-r1)**: `0.9904 / 1.0169` (**~91% of Development's `1.0195` preview wall loss is in S11.2** despite `-0.96%` fewer instructions!)
- Product `A * B * C = 1.0013 / 1.0186` (matches 3-block preview `1.0195` within `0.0009`).
- **H1-inline vs `3b23b5ac`**: `0.9990 / 0.9925` (`-0.75%` Dev wall from removing 6 of 8 `blendvpd` sites alone).
- **H4-clean vs `3b23b5ac`**: `1.0008 / 1.0026` (alignment alone does not recover Development).

## 2. Per-Case Attribution Table (10 Dev + 5 External Drags + Sentinel)

All ratios are `candidate / base` medians across 9 pairs (`insn / wall`). `Preview` column is the 3-block preview wall ratio (`3b23b5ac` vs `c2f42874`). Known layout wall band (`v6`) is `1.0501` except `lodash` (`1.0677`), `immutable` (`1.0762`), `meriyah` (`1.0719`), `diff` (`1.0991`), `imaging-gaussian-blur` (`1.0507`).

| Case | Preview wall | A (R1+R3) i/w | B (S11.1) i/w | C (S11.2) i/w | H1-inline i/w | H4-clean i/w | Dynamic profile (`RR% ii/ff/mx [mono]`, `RCar_fi%`) | Primary step & mechanism |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |
| `development/matter-js/simulate` | `1.0985` | `0.9980/0.9939` | `1.0128/1.0065` | **`1.0290/1.1009`** | **`0.9860/0.9296`** | `1.0001/0.9846` | `32.5%` RR (`14/85/2`, `86.1%` mono), `0.08%` RCar_fi | **S11.2 (100%): H1 `blendvpd` chain (~7.0% wall)** + **H4 alignment (~1.5% wall)** + `+1.5%` remaining tag/decode overhead. H1-inline recovers `-7.04%` wall (`[0.9214,0.9363]`). |
| `development/lodash/transform` | `1.0396` | `1.0067/1.0136` | `1.0077/0.9861` | **`0.9971/1.0408`** | **`1.0016/0.9852`** | `1.0004/1.0040` | `7.0%` RR (`47/53/0`, `57.9%` mono), `2.67%` R4.4 | **S11.2 (100% of net loss; S11.1 B improved wall `0.9861`!)**: ~1.5% from **H1 `blendvpd`** (`0.9852` `[0.9722,0.9944]`), remainder (~2.5%) is S11.2 microarchitectural/branch-layout drift inside `v6` band (`1.0677`). |
| `development/immutable/persistent` | `1.0277` | `1.0076/1.0110` | `1.0077/0.9967` | **`0.9944/1.0179`** | `1.0001/1.0034` | `1.0014/1.0025` | `7.0%` RR (`63/19/19`), `2.50%` JmpHeap, `0.80%` LdThis | **Split R1+R3 (`+1.1%`) + S11.2 (`+1.8%` despite `-0.56%` insns)**; S11.1 B was flat (`0.9967`) despite `2.50%` JmpHeap. Neither H1 nor H4 recovers it; sits well inside `v6` band (`1.0762`). |
| `development/papaparse/csv` | `1.0181` | `1.0019/0.9941` | **`1.0016/1.0207`** | `0.9987/0.9988` | `1.0005/0.9997` | `1.0013/0.9961` | `4.9%` RR (`49/9/42`, `99.5%` mono), ~`0%` S11.1 hits | **S11.1-r1 (100%, `[1.0166,1.0482]`)** via code layout/regalloc shift (`%r15 -> %rbx` in `1c4c201b`), NOT S11.1 outlining call hits (`0.03%` JmpHeap, `0.00%` LdThis/R4.4). |
| `development/meriyah/parse` | `1.0160` | **`1.0039/1.0162`** | `1.0047/0.9837` | `0.9977/1.0078` | `1.0003/0.9960` | `1.0011/1.0142` | `2.7%` RR, `9.4%` RC (`40/0/60`, `84.2%` mono), `0.83%` RCar_fi | **Small net drift (`+0.7%` product)** well inside `v6` band (`1.0719`); R1+R3 (`+1.6%`) offset by S11.1 (`-1.6%`). S11.1 outlining did NOT hurt `meriyah`. |
| `development/moment/dates` | `1.0124` | `1.0044/1.0102` | `1.0059/0.9973` | `0.9979/1.0122` | `1.0005/1.0078` | `1.0010/1.0188` | `1.7%` RR, `1.23%` LdThis, `1.05%` R4.4 | Small R1+R3 (`+1.0%`) + S11.2 (`+1.2%`) layout drift well inside `v6` band (`1.0501`). |
| `development/diff/compare` | `0.9965` | `1.0014/1.0015` | `1.0061/0.9868` | `0.9908/1.0031` | `1.0011/1.0119` | `1.0007/1.0171` | `4.4%` RR (`98%` ii), `2.49%` JmpHeap | Neutral/slightly faster (`0.9965`); S11.2 `-0.92%` insns. |
| `development/js-yaml/document` | `0.9960` | `1.0030/0.9952` | `1.0070/1.0041` | `0.9954/0.9956` | `1.0010/0.9986` | `1.0008/0.9906` | `2.8%` RR (`73%` ii), `8.6%` RC (`97%` ii) | Neutral/slightly faster (`0.9960`). |
| `development/big.js/arith` | `1.0080` | `0.9969/0.9726` | **`1.0209/1.0185`** | **`0.9176/1.0101`** | `0.9995/0.9970` | **`1.0001/0.9831`** | `10.0%` RR (`14/75/11`, `13.5%` mono), **`2.61%` RCar_fi** | **S11.1 (`+1.85%` wall, `+2.09%` insns) + S11.2 (`-8.24%` insns yet `+1.01%` wall)**. H4-clean recovers `-1.69%` wall (`[0.9808,0.9943]`), explaining S11.2's wall drag; H1-inline is flat because `big.js` RR sites are polymorphic (`13.5%` mono). |
| `development/graphlib/paths` | `0.9969` | `1.0082/1.0063` | `1.0041/1.0033` | `0.9895/0.9868` | `0.9998/0.9986` | `1.0007/1.0161` | `3.4%` RR (`74%` ff), `4.6%` RC (`95%` ii) | Neutral/slightly faster (`0.9969`). |
| `external/sunspider-1.0/bitops-bitwise-and` | `1.0782` | `1.0119/1.0112` | **`1.0149/1.0318`** | **`0.9989/1.0235`** | `1.0000/1.0090` | **`0.9999/0.9868`** | `0.0%` inline RR/RC (top-level `var` globals via `try_fast_global_op` / `try_binary_slow`) | **Split across all 3 steps** (A `+1.1%`, B `+3.2%`, C `+2.4%`, product `1.0679`). Zero inline RR/RC ops; H4-clean recovers `-1.32%` (`[0.8621,0.9893]`), remainder is `try_fast_global_op` / `try_binary_slow` codegen & `Int32` boxing in global helper. |
| `external/sunspider-1.0/math-partial-sums` | `1.0717` | **`1.0117/1.0666`** | `0.9951/0.9660` | **`1.0101/1.0211`** | **`0.9953/0.9638`** | `0.9998/0.9966` | `23.0%` RR (`39/48/13`, `56.5%` mono), `0%` RCar_fi | **R1+R3 (`+6.66%` wall, partially offset by B `0.9660`) + S11.2 (`+2.11%` wall)**. **H1-inline recovers `-3.62%` wall (`[0.9290,0.9869]`)**, eliminating all of S11.2's float drag. |
| `external/sunspider-1.0/3d-morph` | `1.0655` | `0.9903/0.9636` | `1.0137/1.0263` | **`1.0396/1.0736`** | `0.9883/1.0106` | `1.0002/0.9940` | **`24.1%` RR (`0/28/72` mix!)**, **`6.88%` RCar_fi (`100%` mono)** | **S11.2 (`+3.96%` insns, `+7.36%` wall)**: `Int32` literals & loop indices collide with `f64` arrays (`72%` mixed RR + `6.88%` `RCar_fi`). H1-inline cuts `-1.17%` insns but adds `+1.06%` wall because `ff` vs `mix` alternates on the shared `Mul`/`Add` arm. |
| `external/kraken-1.1/imaging-gaussian-blur` | `1.0569` | `1.0025/0.9497` | `1.0108/1.0156` | **`1.0466/1.0956`** | `0.9843/1.0107` | `1.0001/1.0077` | **`26.1%` RR (`0/46/54` mix!)**, **`5.08%` RCar_fi (`100%` mono)** | **S11.2 (`+4.66%` insns, `+9.56%` wall)**: same mechanism as `3d-morph` (`54%` mixed RR + `5.08%` `RCar_fi`, turning BASE's uniform `f64/f64` loop into mixed `f64/Int32` ops). H1-inline cuts `-1.57%` insns but pays `+1.07%` wall from `ff`/`mix` branch alternation. |
| `external/sunspider-1.0/date-format-xparb` | `1.0529` | `1.0056/1.0155` | `1.0041/0.9966` | `1.0013/0.9882` | `0.9997/0.9756` | `1.0006/0.9827` | `3.5%` RR (`75%` mix), `2.05%` RCar_fi, `2.09%` LdThis, `3.67%` R4.4 | **Short-run preview noise**: 9-pair product `A*B*C = 1.0001` wall (`+1.10%` insns); H1-inline `-2.44%`, H4-clean `-1.73%` (all inside `[0.93, 1.02]`). |
| `sentinel/heterogeneous_property_read` | `1.2128` | `0.9954/0.9918` | **`1.0092/1.0571`** | **`0.9758/1.1524`** | `1.0008/1.0725` *(H1-OOL: `0.9118`)* | `1.0001/1.0304` | `41.6%` RR (`80%` ii / `20%` mix), `0%` S11.1 hits, `0%` RC | **S11.1 (`+5.71%` with `0%` S11.1 hits) + S11.2 (`+15.24%` with `-2.42%` insns; product `1.2082`)**: see §4 below (loop-carried `f64 + Int32` `blendvpd` latency + acute front-end/BTB layout sensitivity). |

## 3. Verdicts on Hypotheses H1–H5

1. **H1 (Branchless `blendvpd` mixed-number path adds latency where branches predict) — CONFIRMED on pure-float / low-mix workloads; REFINED on heavy-mix workloads.**
   - Disassembly (`dispatch_base.asm` vs `dispatch_cand.asm`) proves `3b23b5ac` contains **8 vectorized SSE4.1 `blendvpd` sequences** (`0` in `c2f42874`). In `Add` (`1000cc150..1000cc19b`), LLVM lowered `decode_number_unchecked` × 2 into an **18-instruction serial chain** (`movq`, `movq`, `punpcklqdq`, `xorl`, `cmpq`, `seta`, `pshufd`, `paddq`, `xorl`, `cmpq`, `seta`, `cvtdq2pd`, `movd`, `pinsrb $8`, `psllq $63`, `blendvpd`, `movapd`, `unpckhpd` — ~14c decode latency vs BASE's 5-insn ~4c `addq + movq`).
   - Removing 6 of 8 `blendvpd` sites via 3-way inline `decode_float_pair_branchy` (**H1-inline**, all 5 structural gates green, `%r15` `regs_ptr`) recovered **`-7.04%` wall on `matter-js/simulate`** (`0.9296 [0.9214, 0.9363]`, `85% ff / 2% mix`, `86.1%` mono), **`-3.62%` on `math-partial-sums`** (`0.9638`), and **`-1.48%` on `lodash/transform`** (`0.9852`, `53% ff / 0% mix`).
   - **Critical refinement**: on `3d-morph` (`28% ff / 72% mix`) and `imaging-gaussian-blur` (`46% ff / 54% mix`), H1-inline cut `-1.17%..-1.57%` instructions yet regressed wall `+1.06%..+1.07%` because `ff` and `mix` alternate on the **same shared dispatch arm**, mispredicting the interpreter's `ff`-vs-`mix` branch. And putting the mixed branch behind an OOL call (**H1-OOL**) caused a **6th historic `regs_ptr` spill** (`regs_ptr_callee_saved: False`) and regressed `3d-morph` `+4.03%` / `imaging-gaussian-blur` `+7.86%`.
2. **H2 (Integer literals as `Int32` force the mixed path in float code) — FREQUENCY CONFIRMED; A/B RECOVERY UNSETTLED (confounded).**
   - [dynamic-counts.json](dynamic-counts.json) confirms `*Const` arithmetic meeting `f64` operands with `Int32` constants (`RCar_fi`) is **huge and 100% monomorphic** on `3d-morph` (`6.88%` of all ops), `imaging-gaussian-blur` (`5.08%`), `big.js/arith` (`2.61%`), and `date-format-xparb` (`2.05%`), while negligible on `matter-js` (`0.08%`), `lodash` (`0.11%`), `papaparse` (`0.10%`), and `heterogeneous_property_read` (`0.00%`).
   - The throwaway `H2-const` build (`a022849e`) could not cleanly isolate the wall recovery because replacing `NumericWords` (16 B) with `NumPair` (24 B) + adding `FLAG_CONST_INT32` checks in the saturated `Vm::dispatch` pushed `prologue_subq` to `392 B`, moved loop-top from `+652 B` to `+12,467 B`, and added `+4.9%..+9.7%` instructions on `Int32/Int32` `*Const` ops (`bitops-3bit-bits-in-byte 1.0970`, `crypto-sha1 1.0490`). Cleanly measuring static `*Const` specialization requires the Part B dispatch refactor first.
3. **H3 (S11.1 outlining costs `lodash`/`immutable`/`meriyah`) — REFUTED for `lodash`/`immutable`/`meriyah`; CONFIRMED only for `papaparse/csv` (+2.07%, via layout shift), `big.js` (+1.85%), `bitops-bitwise-and` (+3.18%), and part of `heterogeneous_property_read` (+5.71%).**
   - Measuring `S11.1-r1` (`1c4c201b`) vs `R1+R3` (`81622252`) directly shows S11.1 **improved wall** on `lodash/transform` (`0.9861`) and `meriyah/parse` (`0.9837`) and was **neutral** on `immutable/persistent` (`0.9967`) and `date-format-xparb` (`0.9966`), yielding a **10-case Development wall geomean of `1.0003`** despite `+0.78%` instructions!
4. **H4 (Loop-top alignment `mod32=28` vs `0`) — REFUTED as primary cause; CONFIRMED as ~1.5% secondary effect on tight numeric loops.**
   - `H4-clean` (exact `RUST_RECIPE` + `--align-loops=32`, identical source `3b23b5ac`, `regs_ptr=%r15`, `stack_ops=444`, moving loop-top `mod32=28 -> 12`) yields `1.0022` overall wall geomean (`1.0026` Dev) with **zero cases moving beyond known `v6` wall bands (`1.0501+`)**. However, tight all-9-pair wins on `matter-js/simulate` (`0.9846 [0.9743, 0.9922]`), `big.js/arith` (`0.9831 [0.9808, 0.9943]`), and `bitops-bitwise-and` (`0.9868 [0.8621, 0.9893]`) show loop-top alignment accounts for `~1.5%` of `matter-js` and all of `big.js`'s `+1.01%` S11.2 wall drift.
5. **H5 (`sentinel/heterogeneous_property_read 1.2128`) — DECOMPOSED into S11.1 (`1.0571`) + S11.2 (`1.1524`); TWO interacting mechanisms (see §4).**

## 4. Disassembly Attribution of `sentinel/heterogeneous_property_read` (`1.2128`)

The hot loop executes 2,883,584 iterations of `checksum += i + receiver.step + receiver.carry + receiver.rest` (`3× GetPropNamed` -> `CacheData::get_slow_into`, `4× Add (ii)`, `1× Add (fi)`, `1× CmpLtJumpFalse`).

1. **Loop-carried `blendvpd` critical path (S11.2)**: `checksum` overflows `i32` at `i = 65,536` (2.3% into the run), so for **97.7% of iterations** the loop-carried `checksum += ...` executes mixed `(f64, Int32)` `RegOp::Add`.
   - **BASE (`c2f42874`, `dispatch_base.asm:2440-2445`)**: 5 instructions (`movabsq`, `addq`, `movq`, `addq`, `movq`, `addsd`) = ~10 cycles loop-carried `checksum` latency.
   - **CAND (`3b23b5ac`, `dispatch_cand.asm:2560-2578`)**: **18 instructions** (`movq`, `movq`, `punpcklqdq`, `xorl`, `cmpq`, `seta`, `pshufd`, `paddq`, `xorl`, `cmpq`, `seta`, `cvtdq2pd`, `movd`, `pinsrb $8`, `psllq $63`, `blendvpd`, `movapd`, `unpckhpd`, `addsd`) = **~19 cycles** loop-carried latency (~2× slower!).
   - Additionally, in `CAND`'s `GetPropNamed`, LLVM temporarily overwrites `%r13` (`code_len`) via `movzwl 4(%r12), %r13d` and reloads `-72(%rbp)` on same-reg misses (`CacheData::get_slow_into` itself shrank `726 -> 659` instructions).
2. **Acute front-end / branch-layout sensitivity inside 19.2 KiB `Vm::dispatch`**: Proven because:
   - `S11.1-r1` regressed `heterogeneous_property_read` **`+5.71%`** (`1.0571`) despite **`0` hits** on `LoadThis`, `JumpIf*` heap, and R4.4;
   - `H2-const` regressed it **`+13.74%`** (`1.1374`) despite **`0` `*Const` ops**;
   - `H4-clean` shifted it **`+3.04%`** (`1.0304`) with **zero source change**;
   - `H1-OOL` recovered **`-8.82%`** (`0.9118 [0.8760, 0.9146]`) while `H1-inline` regressed **`+7.25%`** (`1.0725`, introducing an alternating `4× ii / 1× fi` branch inside the shared `Add` arm at `1000cb0d7`).
   - Without a hardware branch-miss / DSB counter on the iMac, the exact split between the ~9-cycle `blendvpd` latency penalty and BTB/DSB/branch-aliasing layout inside `Vm::dispatch` cannot be pinned to a single percentage, though both are independently proven.

## 5. Debug Stack-Frame Growth (`c2f42874` vs `3b23b5ac`, `aarch64` Debug Build)

Disassembling debug prologues across the entire `forEach` / `map` / `reduce` / `yield*` recursion chain isolates 100% of the debug depth regression (`forEach 1043 -> 1006`, `-3.55%`; `yield* 474 -> 467`, `-1.48%`) to `Vm::dispatch`:

| Frame in debug call chain | `c2f42874` (base) | `3b23b5ac` (S11) | Delta |
| --- | ---: | ---: | ---: |
| **`Vm::dispatch::<false>`** | **`3,264 B`** | **`3,664 B`** | **`+400 B`** |
| **`Vm::dispatch::<true>`** | **`3,680 B`** | **`4,112 B`** | **`+432 B`** |
| `call_function` | `144 B` | `144 B` | `+0 B` |
| `iterator::eager::for_each` (and all other chain frames) | `1,232 B` | `1,232 B` | `+0 B` |

Arithmetic check: `+400 B / ~10.9 KiB` per debug `forEach` recursion cycle = `+3.68%` (matches `1043 -> 1006`), and `+400 B / ~26 KiB` per `yield*` cycle = `+1.54%` (matches `474 -> 467`). Root cause: in `opt-level = 0` debug builds, rustc allocates non-overlapping stack slots for every `let` binding and `NumericWords` temporary in every arm of the 48-arm `match` (even though release `Vm::dispatch::<false>` shrank `376 B -> 344 B` and gained `+109` release `depthmine foreach` frames). Resolving this cleanly is addressed structurally by Design 2 in [T077-dispatch-architecture.md](../../proposals/T077-dispatch-architecture.md).

## 6. What the Evidence Refused to Settle

1. **Exact static `*Const` wall recovery (H2)** on `3d-morph` (`6.88% RCar_fi`), `imaging-gaussian-blur` (`5.08%`), and `big.js` (`2.61%`): confounded by `prologue_subq` growth (`344 -> 392 B`), loop-top relocation (`+652 -> +12,467 B`), and `Int32` `*Const` regression in the saturated dispatch loop. Must be re-tested cleanly atop Part B's two-level dispatch loop.
2. **Exact split on `sentinel/heterogeneous_property_read` (`1.2128`)** between `blendvpd` loop-carried latency (~9c/iter) vs BTB/DSB/branch-aliasing sensitivity inside the 19.2 KiB `Vm::dispatch`, and the remaining `~2.5%` S11.2 wall drift on `lodash/transform` and `~1.8%` on `immutable/persistent` (both inside `v6` wall bands with negative instruction deltas): cannot be narrowed further without a hardware branch-miss / DSB counter or shrinking `Vm::dispatch` first (Part B).
