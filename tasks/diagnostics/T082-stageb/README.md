# T082 Stage B (`ExecFrame`) Fresh Attribution & Re-Pricing (`79e35502`)

- **Base revision**: `79e35502a75448739a15645b0fb38223dcd6332f` (`main`, containing Stage A1+Lex, Stage Iter, Stage T0a, T084, Stage D1, Policy v8, and `t082-tax-fix` R1–R3).
- **Companion plan**: [T077-structural-ng-gap.md](../../proposals/T077-structural-ng-gap.md) §3–§7, [T082-structural-ng-gap.md](../../T082-structural-ng-gap.md) (Lead Decision 1: fresh attribution & re-pricing at base revision before freezing Stage B).
- **Prior baselines compared**:
  - `64bb7ac5` attribution & counters: [T077-structural-ng-gap diagnostics](../T077-structural-ng-gap/README.md)
  - Policy v8 formal / J2 `Ext18` list & `t082-tax-fix` ASM: [T082-tax diagnostics](../T082-tax/README.md)

---

## 1. Method & Scope

### 1.1 Build Recipes & Exact Commands

1. **Directional `arm64` Release Build** (exact `tools/benchmark/build_cache.py` `RUST_RECIPE` at clean `79e35502`):
   ```sh
   env CARGO_INCREMENTAL=0 \
     CARGO_ENCODED_RUSTFLAGS=$'-Csymbol-mangling-version=v0\x1f-Cllvm-args=-align-all-functions=4' \
     CARGO_TARGET_DIR=/tmp/t082-stageb/target-arm64 \
     cargo build --locked --release -p qjs-cli --features agents \
       --config=profile.release.opt-level=3 \
       --config='profile.release.lto="fat"' \
       --config=profile.release.codegen-units=1 \
       --config='profile.release.panic="abort"'
   ```
   Compared against pinned QuickJS-NG (`third_party/quickjs-ng/build/qjs`, `f7830186`).
2. **Instrumented `perf-counters` Build (read-only scratch; reverted before commit)**:
   - Built into `/tmp/t082-stageb/target-perf` with `cargo build --locked --release -p qjs-cli --features agents,perf-counters` plus temporary `#[cfg(feature = "perf-counters")]` probes recording exact call-kind splits (`ordinary`, `capturing`, `arguments`, `new`, `super`, `receives_upvalues`), `T2`/`T4` entries, `install_owned_callee_active` vs `install_static_active_hits`, generator entries/resumes, `fast_segment_entries`, `loop_exits_miss`/`interrupt` + exit-opcode taxonomy, `try_fast_return_to_caller`, and `settle_return_to_caller`.
   - All temporary `crates/` probes were reverted immediately after building (`git diff --name-only 79e35502` touches only `tasks/diagnostics/T082-stageb/`).
3. **Measurement Protocol (35 Selection-Lane Workloads)**:
   - **Dev11** (all 11 cases in `benchmarks/development-preview.json`; reported as both **Dev10** excl. `d3-delaunay` and **Dev11** totals).
   - **Ext18** (exact 18 cases from J2 `T082-tax/README.md` §3: 3 JetStream-3, 5 Kraken 1.1, 10 SunSpider 1.0).
   - **Broad 3**: `broad/captured_write` (`10M` profile / `100k` counters), `broad/plain_function_call` (`15M` / `100k`), `broad/property_write` (`15M` / `100k`).
   - **Sentinel 3**: `sentinel/recursive_call_tree` (`100k` / `10k`), `sentinel/prototype_method_call` (`15M` / `100k`), `sentinel/capturing_closure_call` (`15M` / `100k`).
   - Retired instructions & cycles: median of 3 runs via `/usr/bin/time -l` after 1 warmup run.
   - CPU leaf stacks: macOS `/usr/bin/sample <pid> 30 1` (`3` repeats on Dev11/Broad3/Sentinel3; `2` repeats on Ext18 with multi-run wrappers for sub-100ms SunSpider cases, while retired instructions always measure the single canonical run).
   - **Zero `benchmarks/held-out*` files were read, run, profiled, or referenced.**

### 1.2 Provenance & Limitations

- **All local Apple Silicon (`arm64`) retired instructions, cycles, and `sample` shares below are directional `arm64` only.** They never constitute an acceptance gate.
- `x86_64` has only 5 callee-saved GPRs (vs 10+ on `arm64`) and exhibits much stronger spill/IPC amplification on `run_frame_dispatch::<false>` (`13,600 B`, `191 (%rbp)` at `t082-tax-fix` R3) and `big.js/arith` (`1.0474x` natural / `1.008–1.053x` K=6 on iMac). Authoritative `x86_64` iMac `sample` diff and Policy v8 Q2 formal queue numbers are reserved for **§6**.
- Dynamic event counters (`perf-counters`) are **architecture-independent and exact** (`arm64 == x86_64`).

---

## 2. Dynamic Event Counters at `79e35502` (vs `64bb7ac5` Baseline)

### 2.1 Dev10 Counter Progression (`64bb7ac5` → `79e35502`)

| Metric (Dev10 Total) | `64bb7ac5` | `79e35502` | Delta | What Moved It |
| --- | ---: | ---: | ---: | --- |
| `executed_ops` (M) | 1,233.22 | **1,066.51** | **-13.5%** | Lex (`FreshIterationScope`/`ClearLocal`) + T0a (`BindingBoundary` elision) |
| `in_dispatch_fast_calls` (`T0`) | 25,995,027 | **26,261,471** | +1.0% | T0a `REFERENCE_HOOKS` decoupling + R1–R3 call admission |
| `in_dispatch_fast_call_fallbacks` (`FC_FB`) | 1,079,799 | **813,355** | **-24.7%** | `meriyah` `143,064 → 3,908` (`-97.3%`), `lodash` `-32.5%`, `immutable` `-11.5%` |
| `direct_leaf_frames` (`DLF`, T0+T1+T4) | 28,786,065 | **28,786,065** | 0.0% | Call graph invariant |
| `generic_call_frames` (`GenFrm`, T2+T3) | 512,696 | **512,696** | 0.0% | Capturing (`338k`), `arguments` (`127k`), `super` (`37k`) untouched |
| `materialize_fast_frames` calls (`MatEv`) | 4,301,912 | **4,226,612** | **-1.8%** | Essentially unmoved (`meriyah` `-16.3%`, `moment`/`lodash`/`immutable` flat) |
| Flushed shadow frames (`MatFrm`) | 8,406,867 | **8,623,957** | **+2.6%** | Deeper T0 chains admitted before exiting (`immutable` `+8.7%`) |
| `native_calls` | 14,246,802 | **14,226,774** | -0.1% | Unchanged |
| `shared_stack_callback_entries` (`ShStk`, T4) | 1,503,289 | **1,503,289** | 0.0% | Unchanged (`1,498,334` via `eval_shared_stack_direct_leaf`) |
| `arguments_materializations` (`ArgMat`) | 126,974 | **126,974** | 0.0% | `immutable 50k`, `moment 43k`, `graphlib 34k` |
| `binding_cell_allocations` (`CellAl`) | 457,282 | **457,282** | 0.0% | Unchanged |
| `binding_boundary_events` (`BindBnd`) | 6,794,758 | **4,818,168** | **-29.1%** | T0a lock-free `BindingBoundary` elision |
| `property_text_probes` (`TxtPrb`) | 8,317,149 | **8,262,335** | -0.7% | Unchanged (`diff 4.15M`, `papaparse 2.59M`, `moment 803k`) |
| `gc_normal_collections` / `gc_snapshot_nodes` | *(double GC)* | **0 / 134,145** | **~-98%** | Stage D1 eliminated all mid-run & exit double-GC on Dev10 (`meriyah` GC `12.5% → 0.0%`) |

**Critical exact identity verified at `79e35502`**:
- On Dev10: `T0 (26,261,471) − R0 (17,637,514) = 8,623,957 == MatFrm (8,623,957)` **to the exact integer**.
- Every single one of those `8,623,957` materialized `FastFrame`s loses R0 eligibility and forces an extra `RegOp::Return` segment exit (`8.62M / 27.13M = 31.8%` of **all** Dev10 `Vm::dispatch` bounces) plus a `try_fast_return_to_caller` (R1) call (**`8.62M / 9.58M = 90.0%` of all R1 calls**)!

### 2.2 Call-Kind, Materialization, Segment-Exit & Return-Tier Table (All 35 Cases at `79e35502`)

*(Call kinds: `Ord` = plain ordinary non-construct/non-capturing/non-arguments/non-super JS call; `Cap` = `creates_capturing_closures()`; `Arg` = `needs_arguments_object()`; `New` = JS constructor call; `Sup` = `contains_super_operation() || is_derived_constructor`; `T4` = `shared_stack_callback_entries`; `Gen` = `generator_entries + resumes_slow + resumes_fast`. Note: a constructor can overlap `Cap`/`Arg`/`Sup`. `SegEn == ExMis` because every segment exits via `SegmentTag::Miss` with `0` interrupts across all 35 cases. `R0` = `FastCtx::try_fast_return`, `R1` = `Vm::try_fast_return_to_caller`, `R2` = `Vm::settle_return_to_caller`.)*

| Case | `Ord` | `Cap` | `Arg` | `New` | `Sup` | `T4` | `Gen` | `T0` | `FC_FB` | `GenFrm` | `MatEv` | `MatFrm` | `SegEn`/`ExMis` | `R0` | `R1` | `R2` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `dev/lodash/transform` | 4,917,005 | 41,036 | 58 | 13 | 0 | 562,520 | 0 | 4,313,683 | 83,372 | 41,094 | 685,341 | 1,369,786 | 3,753,178 | 2,943,897 | 1,410,532 | 41,163 |
| `dev/meriyah/parse` | 2,301,258 | 2,602 | 0 | 1 | 0 | 133,971 | 0 | 2,159,478 | 3,908 | 13,002 | 399,169 | 587,674 | 2,130,060 | 1,571,804 | 561,683 | 36,403 |
| `dev/immutable/persistent` | 5,062,015 | 212,617 | 50,001 | 129,833 | 0 | 362,254 | 0 | 4,207,685 | 512,965 | 237,618 | 884,302 | 2,088,629 | 5,585,667 | 2,119,056 | 2,710,537 | 237,619 |
| `dev/moment/dates` | 7,534,632 | 12,224 | 43,200 | 168,002 | 0 | 86,400 | 0 | 7,392,859 | 12,168 | 55,424 | 1,488,059 | 3,287,912 | 7,301,117 | 4,104,947 | 3,468,087 | 98,624 |
| `dev/js-yaml/document` | 3,526,699 | 39,293 | 3 | 19 | 0 | 171 | 0 | 3,526,041 | 50,448 | 39,293 | 244,781 | 481,499 | 1,147,817 | 3,044,542 | 482,019 | 39,266 |
| `dev/graphlib/paths` | 949,066 | 18,057 | 33,503 | 148 | 0 | 75,480 | 0 | 821,543 | 99,416 | 53,560 | 117,750 | 138,856 | 945,472 | 682,687 | 191,042 | 51,561 |
| `dev/diff/compare` | 2,412,315 | 12,419 | 2 | 16 | 37,448 | 70,753 | 0 | 2,317,238 | 49,221 | 72,285 | 54,910 | 57,514 | 2,246,871 | 2,259,724 | 59,436 | 72,277 |
| `dev/big.js/arith` | 20,718 | 2 | 0 | 10,517 | 0 | 0 | 0 | 20,697 | 1,523 | 2 | 17,408 | 18,305 | 250,900 | 2,392 | 28,843 | 2 |
| `dev/papaparse/csv` | 1,076,991 | 61 | 0 | 27 | 0 | 91,443 | 0 | 910,975 | 38 | 61 | 294,920 | 516,080 | 3,386,216 | 394,895 | 590,653 | 61 |
| `dev/matter-js/simulate` | 711,660 | 157 | 207 | 0 | 0 | 120,297 | 0 | 591,272 | 296 | 357 | 39,972 | 77,702 | 380,660 | 513,570 | 77,793 | 357 |
| **Dev10 Total** | **28,512,359** | **338,468** | **126,974** | **308,576** | **37,448** | **1,503,289** | **0** | **26,261,471** | **813,355** | **512,696** | **4,226,612** | **8,623,957** | **27,127,958** | **17,637,514** | **9,580,625** | **577,333** |
| `dev/d3-delaunay/tessellate` | 1,072,044 | 9 | 0 | 24,032 | 0 | 0 | 36,350† | 966,820 | 270 | 17 | 344,673 | 345,436 | 1,599,031 | 621,384 | 474,084 | 617 |
| **Dev11 Total** | **29,584,403** | **338,477** | **126,974** | **332,608** | **37,448** | **1,503,289** | **36,350** | **27,228,291** | **813,625** | **512,713** | **4,571,285** | **8,969,393** | **28,726,989** | **18,258,898** | **10,054,709** | **577,950** |
| `js3/hash-map` | 3,240,059 | 1 | 0 | 90,004 | 0 | 180,000 | 0 | 3,060,057 | 1 | 1 | 180,031 | 270,030 | 1,162,404 | 2,790,027 | 360,036 | 1 |
| `ss/access-fannkuch` | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 4 | 0 | 1 | 1 | 493 | 0 | 1 | 0 |
| `ss/string-validate-input` | 20,001 | 0 | 0 | 0 | 0 | 0 | 0 | 7,999 | 12,001 | 0 | 7,999 | 7,999 | 120,058 | 0 | 20,000 | 1 |
| `js3/raytrace-public-class-fields` | 1,410,847 | 0 | 0 | 799,192 | 90 | 178,926 | 0 | 1,232,009 | 1 | 180 | 717,120 | 782,589 | 2,560,633 | 449,420 | 1,581,603 | 90 |
| `krk/stanford-crypto-pbkdf2` | 344,342 | 7 | 0 | 32,794 | 0 | 0 | 0 | 344,340 | 5 | 7 | 81,991 | 147,556 | 312,452 | 196,784 | 180,352 | 7 |
| `ss/bitops-bits-in-byte` | 89,601 | 0 | 0 | 0 | 0 | 0 | 0 | 89,601 | 0 | 0 | 0 | 0 | 10 | 89,601 | 0 | 0 |
| `ss/date-format-xparb` | 36,033 | 0 | 2 | 0 | 0 | 2 | 0 | 28,011 | 8,002 | 2 | 28,011 | 28,011 | 179,200 | 0 | 36,033 | 2 |
| `ss/bitops-3bit-bits-in-byte` | 128,001 | 0 | 0 | 0 | 0 | 0 | 0 | 128,000 | 0 | 0 | 0 | 0 | 19 | 128,000 | 1 | 0 |
| `krk/stanford-crypto-ccm` | 232,647 | 20 | 0 | 1,002 | 0 | 0 | 0 | 232,632 | 18 | 20 | 14,330 | 20,211 | 73,647 | 212,421 | 21,218 | 30 |
| `krk/stanford-crypto-sha256-iter` | 32,534 | 24 | 0 | 1,003 | 0 | 0 | 0 | 32,520 | 19 | 24 | 7,026 | 9,276 | 42,413 | 23,244 | 10,293 | 24 |
| `ss/string-tagcloud` | 40,889 | 2 | 1 | 0 | 0 | 25,887 | 0 | 7,502 | 7,502 | 2 | 2 | 2 | 108,491 | 7,500 | 7,503 | 2 |
| `ss/string-fasta` | 56,005 | 0 | 0 | 0 | 0 | 0 | 0 | 56,004 | 1 | 0 | 5 | 5 | 236,998 | 55,999 | 5 | 1 |
| `krk/stanford-crypto-aes` | 299,313 | 7 | 0 | 16,626 | 0 | 0 | 0 | 299,311 | 4 | 7 | 15 | 16 | 133,553 | 299,295 | 16,644 | 7 |
| `ss/access-binary-trees` | 84,144 | 0 | 0 | 42,072 | 0 | 0 | 0 | 84,135 | 9 | 0 | 21,441 | 42,074 | 126,709 | 42,061 | 84,155 | 0 |
| `krk/imaging-desaturate` | 200 | 0 | 0 | 0 | 0 | 0 | 0 | 197 | 3 | 0 | 0 | 0 | 30 | 197 | 3 | 0 |
| `ss/string-unpack-code` | 101,756 | 8 | 0 | 0 | 0 | 81,466 | 0 | 9,748 | 8 | 8 | 9,748 | 9,748 | 158,692 | 0 | 20,290 | 8 |
| `ss/crypto-aes` | 10,080 | 0 | 0 | 0 | 0 | 134 | 0 | 9,946 | 0 | 0 | 4,767 | 4,936 | 28,779 | 5,010 | 4,936 | 0 |
| `js3/cdjs` | 2,568,596 | 18,038 | 0 | 291,443 | 0 | 0 | 0 | 2,529,050 | 18,024 | 18,038 | 290,774 | 414,473 | 1,315,055 | 2,114,577 | 745,462 | 18,038 |
| **Ext18 Total** | **8,695,049** | **18,107** | **3** | **1,274,136** | **90** | **466,415** | **0** | **8,151,063** | **45,602** | **18,289** | **1,363,261** | **1,736,927** | **6,559,636** | **6,414,136** | **3,088,535** | **18,211** |
| `broad/captured_write` (100k) | 100,004 | 1 | 0 | 0 | 0 | 0 | 0 | 100,002 | 4 | 1 | 1 | 1 | 91 | 100,001 | 3 | 1 |
| `broad/plain_function_call` (100k) | 100,004 | 0 | 0 | 0 | 0 | 0 | 0 | 100,001 | 4 | 0 | 1 | 1 | 90 | 100,000 | 4 | 0 |
| `broad/property_write` (100k) | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 3 | 0 | 1 | 1 | 95 | 1 | 3 | 0 |
| `sent/recursive_call_tree` (10k) | 1,270,004 | 0 | 0 | 0 | 0 | 0 | 0 | 1,270,003 | 2 | 0 | 2 | 3 | 70 | 1,270,000 | 4 | 0 |
| `sent/prototype_method_call` (100k) | 100,005 | 0 | 0 | 64 | 0 | 0 | 0 | 100,005 | 1 | 0 | 3 | 5 | 202 | 100,000 | 69 | 0 |
| `sent/capturing_closure_call` (100k) | 100,004 | 4 | 0 | 0 | 0 | 0 | 0 | 100,004 | 5 | 4 | 2 | 3 | 80 | 100,001 | 3 | 4 |

- †`d3-delaunay/tessellate` is the **only** case among all 35 with generator activity: `16,000` `generator_entries` + `20,350` `generator_resumes_slow` + `0` `generator_resumes_fast` (`0.00%` CPU sample share).
- Orthogonal upvalue-receiver count (`!func.upvalues.is_empty()`): `19,433,863` on Dev10 (`66.3%` of JS calls), `20,184,521` on Dev11, `4,768,869` on Ext18.

### 2.3 Dev11 Loop-Exit Opcode Taxonomy & `ActiveFrameCache` / T2 Counters (`79e35502`)

| Case | `ExMis` Total | `Return` | `Prop` | `BinCmp` | `Call`† | `Binding` | `New` | `Enum` | `Other` | `OwnAct` (128B copy) | `StaticAct` (0-copy) | `T2Idx` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `lodash/transform` | 3,753,178 | 2,014,216 | 82,964 | 1,288,405 | 124,330 | 201,750 | 23 | 6 | 41,484 | 602,870 | 3,710,813 | 50 |
| `meriyah/parse` | 2,130,060 | 732,058 | 1,008,388 | 45,507 | 11,878 | 44,430 | 1,306 | 85,806 | 200,687 | 679,950 | 1,479,528 | 0 |
| `immutable/persistent` | 5,585,667 | 3,310,411 | 348,641 | 866,573 | 779,784 | 29,678 | 179,302 | 0 | 71,278 | 604,093 | 3,603,592 | 0 |
| `moment/dates` | 7,301,117 | 3,653,112 | 1,206,692 | 811,313 | 1,095,732 | 89,613 | 288,005 | 144,020 | 12,630 | 96,002 | 7,296,857 | 43,200 |
| `js-yaml/document` | 1,147,817 | 521,457 | 38,884 | 316,809 | 187,588 | 20,190 | 25 | 0 | 62,864 | 72,837 | 3,453,204 | 0 |
| `graphlib/paths` | 945,472 | 318,084 | 69,954 | 305,693 | 197,595 | 53,119 | 148 | 3 | 876 | 20,808 | 800,735 | 0 |
| `diff/compare` | 2,246,871 | 202,467 | 1,640,345 | 159,700 | 117,512 | 33,187 | 9 | 0 | 93,651 | 2,929 | 2,314,309 | 0 |
| `big.js/arith` | 250,900 | 28,846 | 48,545 | 83,301 | 73,034 | 1,535 | 12,605 | 0 | 3,034 | 0 | 20,697 | 0 |
| `papaparse/csv` | 3,386,216 | 682,158 | 286,450 | 537,750 | 171,262 | 1,708,191 | 53 | 6 | 346 | 68,769 | 842,206 | 0 |
| `matter-js/simulate` | 380,660 | 198,448 | 71,915 | 69,803 | 6,106 | 33,552 | 1 | 351 | 484 | 0 | 591,272 | 0 |
| **Dev10 Total** | **27,127,958** | **11,661,257** *(43.0%)* | **4,802,778** *(17.7%)* | **4,484,854** *(16.5%)* | **2,764,821** *(10.2%)* | **2,215,245** *(8.2%)* | **481,477** *(1.8%)* | **230,192** *(0.8%)* | **487,334** *(1.8%)* | **2,148,258** *(8.2%)* | **24,113,213** *(91.8%)* | **43,250** |
| `d3-delaunay/tessellate` | 1,599,031 | 490,702 | 593,077 | 79,612 | 121,514 | 164,251 | 24,245 | 0 | 125,630 | 349,752 | 617,068 | 0 |
| **Dev11 Total** | **28,726,989** | **12,151,959** *(42.3%)* | **5,395,855** *(18.8%)* | **4,564,466** *(15.9%)* | **2,886,335** *(10.0%)* | **2,379,496** *(8.3%)* | **505,722** *(1.8%)* | **230,192** *(0.8%)* | **612,964** *(2.1%)* | **2,498,010** *(9.2%)* | **24,730,281** *(90.8%)* | **43,250** |

- †Of `2,764,821` Dev10 `Call` loop exits, only `813,355` are JS `FC_FB` fallbacks; the remaining **`1,951,466` (`70.6%`) are unadmitted native calls** (`moment` `1.08M`, `immutable` `267k`, `papaparse` `171k`, `js-yaml` `137k`).
- **Key finding on `ActiveFrameCache`**: Post-T0a/`t082-tax-fix`, `static_active_safe` already eliminates the `128 B` `ActiveFrameCache` copy on **`91.8%`** of Dev10 T0 calls (`24.11M / 26.26M`).
- **Key finding on non-Stage-B exits**: Even after eliminating `8.62M` materialized `Return` exits, `481k` `New` exits, and `~700k` JS `FC_FB` exits, **`~15.2M` (`56%`) of Dev10 `Vm::dispatch` bounces remain** (`Prop 4.80M`, `BinCmp 4.48M`, `Binding 2.22M`, `unadmitted natives 1.95M`, `Other 487k`, `Enum 230k`) until Stage L2 or inline helper expansion.

---

## 3. Directional `arm64` Rust-Side Absolute Cost Pools (`79e35502`)

> **Cross-engine comparability rule**: QuickJS-NG executes dispatch, inline JS→JS calls (`OP_call`), and returns (`OP_return`) inside one `JS_CallInternal` function, attributing nearly all NG call/return work to `dispatch/arith/control`. Therefore **only combined Execution Core (`dispatch/arith/control + call/return + frame/materialize`) is comparable across engines**. The three sub-rows indented beneath it are **Rust-side internal cost pools** (`0.0%` residual `other` on Dev10/Dev11).

### 3.1 Aggregate Cost Pools (M Retired Insns & % Share, Directional `arm64`)

| Category | Dev10 Rust (M / %) | Dev10 NG (M / %) | Dev10 `R−NG` (M) | Dev11 Rust (M / %) | Dev11 `R−NG` (M) | Top-4 Dev† Rust (M / %) | Top-4 `R−NG` (M) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Total Retired Insns** | **114,142.4** (`1.104×`) | **103,388.7** | **+10,753.7** | **123,021.7** (`1.130×`) | **+14,183.7** | **54,620.8** (`1.305×`) | **+12,759.6** |
| **Execution Core** (`disp + call + frame`) | **81,163.9 (71.1%)** | **68,537.4 (66.3%)** | **+12,626.5** | **86,256.4 (70.1%)** | **+13,072.1** | **37,956.6 (69.5%)** | **+9,840.8** |
| &nbsp;&nbsp;↳ `dispatch/arith/control` *(Rust pool)* | 61,424.7 (53.8%) | 66,841.1 (64.7%) | *(non-comparable)* | 65,901.7 (53.6%) | *(non-comparable)* | 22,867.1 (41.9%) | *(non-comparable)* |
| &nbsp;&nbsp;↳ `call/return` *(Rust pool)* | **13,341.1 (11.7%)** | 1,696.3 (1.6%) | *(non-comparable)* | **13,732.8 (11.2%)** | *(non-comparable)* | **10,108.9 (18.5%)** | *(non-comparable)* |
| &nbsp;&nbsp;↳ `frame/materialize` *(Rust pool)* | **6,398.1 (5.6%)** | 0.0 (0.0%) | *(non-comparable)* | **6,621.9 (5.4%)** | *(non-comparable)* | **4,980.7 (9.1%)** | *(non-comparable)* |
| `property/IC` | **13,606.2 (11.9%)** | 7,901.2 (7.6%) | **+5,705.1** | **16,077.9 (13.1%)** | **+7,794.4** | **6,654.4 (12.2%)** | **+3,309.3** |
| `GC/rc/alloc` *(Cycle GC = `43.4M / 0.04%`!)* | 6,591.3 (5.8%) | 18,204.6 (17.6%) | -11,613.3 | 6,721.9 (5.5%) | -11,482.8 | 3,422.7 (6.3%) | -5,038.8 |
| `builtin` | 4,464.8 (3.9%) | 4,496.6 (4.3%) | -31.8 | 5,453.5 (4.4%) | +569.2 | 1,501.2 (2.7%) | +732.3 |
| `string` | **4,392.0 (3.8%)** | 2,241.5 (2.2%) | **+2,150.5** | 4,392.0 (3.6%) | +2,150.5 | **2,670.1 (4.9%)** | **+1,937.6** |
| `binding/global` | 3,924.1 (3.4%) | 0.0 (0.0%) | +3,924.1 | 4,120.0 (3.3%) | +4,120.0 | 2,415.6 (4.4%) | +2,415.6 |
| `other` | 0.0 (0.0%) | 2,007.3 (1.9%) | -2,007.3 | 0.0 (0.0%) | -2,039.7 | 0.0 (0.0%) | -437.4 |

- †Top-4 lagging Dev cases: `immutable/persistent`, `lodash/transform`, `meriyah/parse`, `moment/dates`.
- **Progress vs `64bb7ac5`**: Dev10 retired insns dropped `119,461.1M → 114,142.4M` (`-4.5%`), shrinking the Dev10 net gap by **33.3%** (`+16,122.6M → +10,753.7M`; `1.156× → 1.104×` insns, `0.992× → 0.932×` arm64 cycles geomean). Adding `d3-delaunay` (`+3,430.0M`, `1.629×`) brings Dev11 to `1.130×` sum / `1.144×` geomean (`0.946×` arm64 cycles).
- **Ext18 Aggregate**: Rust `69,946.8M` vs NG `82,536.9M` (**`0.847×` sum / `0.837×` geomean insns**, `0.738×` arm64 cycles, `-12,590.1M` faster than NG).

### 3.2 Top-5 Cost Categories on Dev10, Dev11, Top-4 Lagging Dev, `d3-delaunay`, & Key Micro Cases

| Workload | Rust (M) / `R/NG` | #1 Category | #2 Category | #3 Category | #4 Category | #5 Category | `call + frame` Pool |
| --- | ---: | --- | --- | --- | --- | --- | ---: |
| **Dev10 Aggregate** | 114,142.4 / `1.104×` | `dispatch/arith` 61,425M (**53.8%**) | `property/IC` 13,606M (**11.9%**) | `call/return` 13,341M (**11.7%**) | `GC/rc/alloc` 6,591M (**5.8%**) | `frame/mat` 6,398M (**5.6%**) | **19,739M (17.3%)** |
| **Dev11 Aggregate** | 123,021.7 / `1.130×` | `dispatch/arith` 65,902M (**53.6%**) | `property/IC` 16,078M (**13.1%**) | `call/return` 13,733M (**11.2%**) | `GC/rc/alloc` 6,722M (**5.5%**) | `frame/mat` 6,622M (**5.4%**) | **20,355M (16.5%)** |
| **`immutable/persistent`** | 13,133.4 / **`1.550×`** | `dispatch/arith` 5,989M (**45.6%**) | **`call/return` 2,999M (22.8%)** | **`frame/mat` 1,649M (12.6%)** | `property/IC` 931M (**7.1%**) | `binding/global` 810M (**6.2%**) | **4,648M (35.4%)** |
| **`lodash/transform`** | 9,370.6 / **`1.457×`** | `dispatch/arith` 4,786M (**51.1%**) | **`call/return` 2,558M (27.3%)** | **`frame/mat` 816M (8.7%)** | `binding/global` 477M (**5.1%**) | `builtin` 422M (**4.5%**) | **3,374M (36.0%)** |
| **`meriyah/parse`** | 8,212.2 / **`1.358×`** | `dispatch/arith` 3,745M (**45.6%**) | **`property/IC` 1,411M (17.2%)** | `call/return` 1,058M (**12.9%**) | **`string` 798M (9.7%)** | `GC/rc/alloc` 487M (**5.9%**) | **1,520M (18.5%)** |
| **`moment/dates`** | 23,904.6 / **`1.143×`** | `dispatch/arith` 8,347M (**34.9%**) | **`property/IC` 4,202M (17.6%)** | `call/return` 3,494M (**14.6%**) | `GC/rc/alloc` 2,090M (**8.7%**) | `frame/mat` 2,054M (**8.6%**) | **5,548M (23.2%)** |
| **`d3-delaunay/tessellate`** | 8,879.3 / **`1.629×`** | `dispatch/arith` 4,477M (**50.4%**) | **`property/IC` 2,472M (27.8%)**† | `builtin` 989M (**11.1%**) | `call/return` 392M (**4.4%**) | `frame/mat` 224M (**2.5%**) | **616M (6.9%)** |
| **`sent/recursive_call_tree`** | 9,123.0 / **`1.404×`** | `dispatch/arith` 5,417M (**59.4%**) | **`call/return` 3,135M (34.4%)** | `binding/global` 571M (**6.3%**) | *(all others 0.0%)* | — | **3,135M (34.4%)** |
| **`broad/captured_write`** | 5,911.1 / `1.041×` | `dispatch/arith` 3,343M (**56.6%**) | **`call/return` 2,342M (39.6%)** | `binding/global` 226M (**3.8%**) | *(all others 0.0%)* | — | **2,342M (39.6%)** |

- †On `d3-delaunay/tessellate`, **`2,099M (23.6%)`** of `property/IC` is **TypedArray indexed element access** (`try_fast_get_prop` `12.2%` + `typed_array::element::get_view_element` `6.4%` + `read_element` `4.3%` + `write_element` `0.7%`), and `11.1%` is `builtin` (`pow` `5.0%` + `vm_fast_native` `6.1%`).

### 3.3 Full 35-Case Directional `arm64` Breakdown (% Share of Rust Retired Insns)

| Case | Rust (M) | NG (M) | `R/NG` ins | `R/NG` cyc | Gap (M) | `call` | `frame` | `prop/IC` | `bind` | `GC/rc` | `builtin` | `string` | `disp` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `dev/lodash/transform` | 9,370.6 | 6,429.3 | **1.46** | 1.09 | +2,941.3 | **27.3%** | **8.7%** | 1.2% | 5.1% | 1.5% | 4.5% | 0.7% | 51.1% |
| `dev/meriyah/parse` | 8,212.2 | 6,048.9 | **1.36** | 1.19 | +2,163.3 | 12.9% | 5.6% | **17.2%** | 2.6% | 5.9% | 0.5% | **9.7%** | 45.6% |
| `dev/immutable/persistent` | 13,133.4 | 8,474.3 | **1.55** | 1.33 | +4,659.1 | **22.8%** | **12.6%** | 7.1% | 6.2% | 5.4% | 0.4% | 0.0% | 45.6% |
| `dev/moment/dates` | 23,904.6 | 20,908.8 | **1.14** | 1.11 | +2,995.9 | **14.6%** | **8.6%** | **17.6%** | 3.8% | 8.7% | 4.1% | **7.6%** | 34.9% |
| `dev/js-yaml/document` | 8,704.0 | 7,258.1 | **1.20** | 0.99 | +1,445.8 | **16.4%** | 1.4% | 6.9% | 4.3% | 2.4% | 9.3% | 0.0% | 59.3% |
| `dev/graphlib/paths` | 3,763.1 | 4,370.0 | 0.86 | 0.75 | -606.9 | 9.8% | 4.9% | 18.0% | 0.0% | 8.3% | 0.0% | 0.0% | 59.0% |
| `dev/diff/compare` | 15,171.5 | 16,368.1 | 0.93 | 0.87 | -1,196.6 | 6.0% | 2.0% | 14.4% | 4.6% | 13.1% | 4.2% | 6.7% | 49.0% |
| `dev/big.js/arith` | 8,438.1 | 9,797.9 | 0.86 | 0.70 | -1,359.8 | 0.0% | 0.0% | 1.1% | 0.0% | 0.8% | 0.4% | 0.0% | 97.6% |
| `dev/papaparse/csv` | 8,597.5 | 9,917.1 | 0.87 | 0.81 | -1,319.6 | 4.7% | 8.9% | 15.7% | 4.6% | 7.0% | 17.2% | 8.1% | 33.8% |
| `dev/matter-js/simulate` | 14,847.4 | 13,816.3 | 1.07 | 0.71 | +1,031.1 | 0.9% | 0.3% | 13.7% | 0.3% | 0.0% | 0.0% | 0.0% | 84.8% |
| `dev/d3-delaunay/tessellate` | 8,879.3 | 5,449.3 | **1.63** | 1.10 | +3,430.0 | 4.4% | 2.5% | **27.8%** | 2.2% | 1.5% | **11.1%** | 0.0% | 50.4% |
| `js3/hash-map` | 5,898.1 | 3,923.8 | **1.50** | 1.10 | +1,974.2 | **24.2%** | 3.3% | 10.0% | 0.0% | 3.5% | 0.0% | 2.6% | 56.3% |
| `ss/access-fannkuch` | 437.4 | 714.3 | 0.61 | 0.44 | -276.9 | 0.0% | 0.0% | 7.1% | 0.0% | 0.0% | 1.0% | 0.0% | 91.9% |
| `ss/string-validate-input` | 322.8 | 290.5 | 1.11 | 1.03 | +32.3 | 1.8% | 8.1% | 4.8% | 6.6% | 12.5% | 8.8% | 15.0% | 42.5% |
| `js3/raytrace-public-class-fields` | 5,055.6 | 6,996.8 | 0.72 | 0.69 | -1,941.1 | **22.4%** | **19.3%** | 14.1% | 1.2% | 7.1% | 0.0% | 0.0% | 35.9% |
| `krk/stanford-crypto-pbkdf2` | 11,758.5 | 12,302.3 | 0.96 | 0.77 | -543.8 | 0.0% | 0.0% | 2.7% | 0.0% | 0.0% | 0.0% | 0.0% | 97.3% |
| `ss/bitops-bits-in-byte` | 268.4 | 191.7 | **1.40** | 1.06 | +76.7 | 4.3% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 95.7% |
| `ss/date-format-xparb` | 320.6 | 383.0 | 0.84 | 0.87 | -62.4 | 11.0% | 24.7% | 5.3% | 2.3% | 18.6% | 5.3% | 4.6% | 28.1% |
| `ss/bitops-3bit-bits-in-byte` | 210.6 | 134.5 | **1.57** | 1.60 | +76.1 | **29.9%** | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 70.1% |
| `krk/stanford-crypto-ccm` | 4,038.5 | 4,604.5 | 0.88 | 0.73 | -565.9 | 0.0% | 0.0% | 3.5% | 0.0% | 0.0% | 0.7% | 0.0% | 95.8% |
| `krk/stanford-crypto-sha256-iter` | 3,733.6 | 3,762.5 | 0.99 | 0.80 | -28.8 | 0.0% | 0.0% | 2.4% | 0.0% | 0.0% | 2.3% | 0.0% | 95.3% |
| `ss/string-tagcloud` | 359.3 | 707.1 | 0.51 | 0.51 | -347.8 | 2.6% | 10.9% | 0.0% | 0.0% | 23.8% | 17.6% | 0.0% | 32.1% |
| `ss/string-fasta` | 551.6 | 1,163.0 | 0.47 | 0.50 | -611.4 | 2.1% | 12.3% | 26.1% | 7.8% | 9.0% | 0.0% | 2.0% | 40.7% |
| `krk/stanford-crypto-aes` | 6,376.1 | 5,867.7 | 1.09 | 0.80 | +508.5 | 1.9% | 0.5% | 10.8% | 0.0% | 1.1% | 3.2% | 0.0% | 82.6% |
| `ss/access-binary-trees` | 246.0 | 273.5 | 0.90 | 0.92 | -27.4 | 15.5% | 22.8% | 18.5% | 2.3% | 7.3% | 0.0% | 0.0% | 33.6% |
| `krk/imaging-desaturate` | 24,165.5 | 32,889.3 | 0.73 | 0.38 | -8,723.8 | 0.0% | 0.0% | 18.4% | 0.0% | 1.1% | 5.9% | 0.0% | 71.4% |
| `ss/string-unpack-code` | 504.1 | 1,328.2 | 0.38 | 0.44 | -824.1 | 23.7% | 8.0% | 5.6% | 0.0% | 25.9% | 18.5% | 11.0% | 7.3% |
| `ss/crypto-aes` | 277.8 | 421.3 | 0.66 | 0.66 | -143.6 | 0.0% | 1.9% | 16.2% | 0.0% | 0.0% | 3.8% | 0.0% | 78.1% |
| `js3/cdjs` | 5,422.1 | 6,583.0 | 0.82 | 0.88 | -1,161.0 | 15.8% | 6.4% | 9.6% | 2.9% | 26.7% | 2.1% | 2.2% | 34.4% |
| `broad/captured_write` | 5,911.1 | 5,681.0 | 1.04 | 0.76 | +230.1 | **39.6%** | 0.0% | 0.0% | 3.8% | 0.0% | 0.0% | 0.0% | 56.6% |
| `broad/plain_function_call` | 6,506.4 | 8,962.3 | 0.73 | 0.58 | -2,455.9 | **46.9%** | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 53.1% |
| `broad/property_write` | 15,571.1 | 11,967.2 | **1.30** | 0.77 | +3,603.9 | 0.0% | 0.0% | **30.4%** | 0.0% | 0.0% | 0.0% | 0.0% | 69.6% |
| `sent/recursive_call_tree` | 9,123.0 | 6,498.9 | **1.40** | 1.17 | +2,624.1 | **34.4%** | 0.0% | 0.0% | 6.3% | 0.0% | 0.0% | 0.0% | 59.4% |
| `sent/prototype_method_call` | 14,888.2 | 13,518.6 | **1.10** | 0.74 | +1,369.6 | **25.9%** | 0.0% | 13.4% | 0.0% | 0.0% | 0.0% | 0.0% | 60.7% |
| `sent/capturing_closure_call` | 11,914.6 | 11,027.1 | **1.08** | 0.76 | +887.6 | **29.0%** | 1.6% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 69.5% |

*(Note: `parse/compile` is `3.2%` on `imaging-desaturate` and `17.1%` on `string-tagcloud` due to large data script parse/compile; `0.0%` on all Dev11 steady-state profiles.)*

---

## 4. Stage B (`ExecFrame`) Deletion Checklist Re-Pricing at `79e35502`

### 4.1 Item-by-Item Audit of `T077-structural-ng-gap.md` §3

Every item below was measured at `79e35502` by both source LOC and exact symbol-level `sample` attribution (directional `arm64`):

| Stage B Checklist Item (`file:lines`) | Size at `79e35502` | Dev10 Pool (M / %) | Top-4 Dev (M / %) | `rec_tree` / `cap_write` | Re-Pricing Verdict at `79e35502` |
| --- | --- | ---: | ---: | ---: | --- |
| **`FastFrame` + `FastCtx` call trampolines** (`fast_frame.rs:1-1866`, `fast_frame_entry.rs:1-233`, `fast_frame_tests.rs:1-445`) | **2,544 L** (`FastFrame` = **96 B**) | **5,799.3M (5.08%)** (`T0`: 26.26M) | **4,316.6M (7.90%)** | **20.4%** / **28.7%** | **Still high value**, but `~221 insns/call` is not trivially zeroed; compacting `96 B → <=64 B` `ExecFrame` + `FrameTemplate` realistically saves **25–45%** (`1.5–2.6B` Dev10). |
| **`FastCtx::try_fast_return`** (`fast_frame.rs:791-860`) | **70 L** | **2,689.6M (2.36%)** (`R0`: 17.64M) | **1,511.7M (2.77%)** | **11.2%** / **7.2%** | **High value**: `~152 insns/ret` today; compacting to `<=40–70 insns` saves **35–55%** (`0.9–1.5B` Dev10). |
| **`materialize_fast_frames` + forced R1 & `Vm::dispatch` bounce amplification** (`materialize.rs:1-133`, `frame_stack.rs:64-115`, `vm.rs:422-650`) | **133 L** (`materialize.rs`) + **52 L** (`R1`) | Direct: **593.9M (0.52%)**; **Amplified**: `90%` of `R1` (**2,850M**) + `31.8%` of `Vm::dispatch` (**1,787M**) = **~5,231M (4.58%)** | Direct: 593.9M (1.09%); Amplified: **~4,100M (7.5%)** | 0.0% / 0.0% | **#1 most certain Stage B win!** Direct leaf cost is only `0.52%`, but flushing `8.62M` frames forces `8.62M` `Return` exits (`90.0%` of all `try_fast_return_to_caller` calls). Pushing `ExecFrame` directly onto `storage.frames` recovers **`~3.7–4.4B` (`-3.2%..-3.9%` Dev10)** net of replacement R0 cost! |
| **`DirectLeafTemplate` & `FAST_CALL_*` + T1 outer call** (`ir.rs:588-630, 1071-1246`, `vm_call_fast.rs:1-1228`) | **1,447 L** | **50.6M (0.04%)** (T1 leaf) | 50.6M (0.09%) | 0.0% / 0.0% | Large code-complexity deletion (replaces 8 bitmasks + T1 outer path with `FrameTemplate`), minor direct runtime leaf cost (`moment` T1). |
| **`ActiveFrameCache` 128 B per-call copies (`install_owned_callee_active`)** (`frame_access.rs:67-88`, `fast_frame.rs:623-728`) | **96 L** (`ActiveFrameCache` = **128 B** rel) | **0.0M (0.00%)** (`OwnAct` 2.15M = **8.2%** of T0; `91.8%` already 0-copy!) | 0.0M (0.00%) | **2.76%** / **3.69%** | **RE-PRICED DOWN**: `static_active_safe` already eliminated `91.8%` of Dev10 copies! Remaining payoff is mostly on `recursive_call_tree` (`-2.8%`) and `captured_write` (`-3.7%`) plus deleting `fast_actives` storage. |
| **`enter_indexed_function_activation` (T2)** (`function/call.rs:1035-1071`, `vm_call.rs` 3 sites) | **~160 L** | **0.0M (0.00%)** (`43,250` calls, 100% in `moment`) | 0.0M (0.00%) | 0.0% / 0.0% | Pure cleanup; negligible dynamic cost at `79e35502`. |
| **`eval_shared_stack_direct_leaf` (T4)** (`vm.rs:159-316`) | **152 L** | **461.6M (0.40%)** (`1.50M` calls) | 461.6M (0.85%) (`lodash 3.13%`, `meriyah 1.43%`) | 0.0% / 0.0% | Modest Dev10 win (`-0.1%..-0.2%`), meaningful on `lodash` (`-1.0%..-1.5%`). Safe to defer to `B2`. |
| **In-dispatch `capturing` + `arguments` (`T2/T3 GenFrm` & `R2`)** (`vm_call.rs`, `vm_frame_init.rs:64-320`, `frame_stack.rs:255-324`) | **~3,400 L** touched (`513k` `GenFrm`) | **783.9M (0.69%)** (`589M` push + `195M` `R2`) | **735.1M (1.35%)** (**`immutable 689.2M / 5.25%`!**) | 0.0% / 0.0% | **Heavily concentrated in `immutable`** (`213k` capturing + `50k` `arguments` = `5.25%` of `immutable`!). Almost zero on other 10 Dev cases. |
| **In-dispatch `RegOp::New`** (`dispatch.rs:530`, `vm_call_fast.rs:664-850`) | **~220 L** | `481k` Dev10 exits (`~120M` bounce + mat trigger); **1.31M** Ext18 exits! | `immutable 179k`, `moment 288k` | 0.0% / 0.0% | High leverage on `immutable` & `moment` (as a **materialization trigger**) and huge on Ext18 (`raytrace-public-class-fields` `799k`, `cdjs` `291k`). |
| **In-dispatch `super` & `generator` unification** (`vm_call.rs:1263-1306`, `generator_fast.rs:1-323`) | **~370 L** | `super`: `37,448` calls (**100% in `diff`**, already `0.927×` NG); `gen`: **0** Dev10 / `0.00%` Dev11 | **0** / **0** | 0.0% / 0.0% | **DROP FROM STAGE B SCOPE!** Zero Top-4 Dev impact; unnecessary complexity & Miri surface. |
| **Non-Stage-B `Vm::dispatch` bounces (stays until Stage L2)** | — | **~3,150M (2.76%)** (`~15.2M` `Prop`/`BinCmp`/`Bind`/native exits) | **~2,200M (4.0%)** | 0.0% / 0.0% | **Explicitly NOT claimed by Stage B** — prevents double-counting with L2. |

**Total Stage B symbol pool at `79e35502`**: Dev10 **`19,228.3M` (`16.85%`)**, Dev11 **`19,843.9M` (`16.13%`)**, Top-4 **`14,619.4M` (`26.77%`)** — of which `~16.1B` (`14.1%` Dev10) is addressable by Stage B and `~3.15B` (`2.76%` Dev10) belongs to Stage L2.

### 4.2 Updated Realistic Stage B Reach Range at `79e35502` (vs `64bb7ac5` Plan)

| Workload | `64bb7ac5` Plan Reach | **`79e35502` Re-Priced Full Stage B Reach** | **`B1` Only** *(direct `ExecFrame` + zero materialize + compact R0)* | **`B2` Delta** *(in-dispatch `new`/capturing/`args` + `FrameTemplate` + T4)* |
| --- | :---: | :---: | :---: | :---: |
| **Dev10** (`114.1B`, `1.104×` NG) | `-7.1% .. -10.5%` | **`-5.6% .. -8.2%`** (`6.4–9.4B`) | `-4.0% .. -5.8%` | `-1.6% .. -2.4%` |
| **Dev11** (`123.0B`, `1.130×` NG) | *(N/A)* | **`-5.2% .. -7.7%`** (`6.4–9.5B`) | `-3.8% .. -5.5%` | `-1.4% .. -2.2%` |
| `immutable/persistent` (`1.550×`) | *(in Top-5)* | **`-14% .. -21%`** | `-9% .. -14%` | **`-5% .. -7%`** (`GenFrm` + `new`) |
| `lodash/transform` (`1.457×`) | *(in Top-5)* | **`-14% .. -20%`** | `-12% .. -17%` | `-2% .. -3%` (T4 + capturing) |
| `moment/dates` (`1.143×`) | *(in Top-5)* | **`-8% .. -12%`** | `-6.5% .. -9.5%` | `-1.5% .. -2.5%` (`new` + `args`) |
| `meriyah/parse` (`1.358×`) | *(in Top-5)* | **`-6% .. -10%`** | `-5% .. -8.5%` | `-1% .. -1.5%` (T4) |
| `d3-delaunay/tessellate` (`1.629×`) | *(N/A)* | **`-2.5% .. -4.0%`** | `-2.0% .. -3.2%` | `-0.5% .. -0.8%` |
| `sentinel/recursive_call_tree` (`1.404×`) | `-20% .. -30%` | **`-13% .. -21%`** | `-10% .. -16%` | `-3% .. -5%` |
| `broad/captured_write` (`1.041×`) | `-15% .. -25%` | **`-13% .. -22%`** | `-10% .. -17%` | `-3% .. -5%` |

*(Why Stage B reach tightened by ~20% vs `64bb7ac5`: (a) `ActiveFrameCache` copy is already 91.8% elided via `static_active_safe`; (b) `FC_FB` dropped 24.7%; (c) `T2`/`super`/`generator` carry near-zero Dev10 cost; (d) non-Stage-B `Vm::dispatch` exits (`56%` of `ExMis`) are explicitly reserved for L2.)*

### 4.3 Updated Effort & Concrete Risks Post-`t082-tax-fix`

- **Effort**:
  - Monolithic Stage B: **`4–6 eng-wk`** (unchanged; touches ~4,500–5,500 LOC across `vm/unchecked/`, `frame_bank.rs`, `frame_stack.rs`, `vm.rs`, `vm_call*.rs`, `vm_frame_init.rs`, `function/call.rs`).
  - **Recommended bisectable split**: **`B1`** (`2–3 eng-wk`: `ExecFrame` on `storage.frames`, delete `FastFrame` & `materialize_fast_frames`, compact R0 return, Invariant B7 under Miri) → **`B2`** (`1.5–2.5 eng-wk`: `FrameTemplate`, in-dispatch `New`/capturing/`arguments`, T4 unification; **skip `super` & `generator` unification**).
- **Concrete Architectural Risks at `79e35502`**:
  1. **`x86_64` `run_frame_dispatch::<false>` register pressure & `big.js` sensitivity**: `t082-tax-fix` R3 brought `run_frame_dispatch::<false>` to `13,600 B / 191 (%rbp)` (`big.js` still carries a layout-sensitive `1.0474x` residual). Any extra call-site live ranges or inlined `ExecFrame` push/pop logic inside `dispatch.rs` can spill `%r13–%r15` and regress `big.js` / `pbkdf2` / `matter-js` by `4–9%` wall! **Mitigation**: keep `try_push_inline` out-of-line (same call-site arity as today), keep `run_frame_dispatch::<false> <= 13,600 B` and `(%rbp) <= 191`, and preserve `generator_fast.rs`'s `Freeze`/unescaped `ExecCtx` invariant so LLVM keeps `NaN`-tag constants in registers.
  2. **Invariant B7 (`FrameStorage` capacity & growth under Miri)**: Direct push onto `storage.frames` + `storage.registers` requires pre-reserved headroom (`MIN_FRAME_HEADROOM`, `MIN_REG_HEADROOM`), hard pre-write bounds checks, commit-before-grow (`frames.set_len(new_len)` on Phase-1 exit), and zero `Vec` reallocation inside Phase 1. Mandatory `cargo +nightly miri test` covering forced `frames` and `registers` overflow + unwind + exception throw + `PROMOTED_GLOBALS`/`PROMOTED_RO_UPVALUES` demotion.
  3. **`unsafe` boundary (`AGENTS.md`)**: 100% of `#[allow(unsafe_code)]` must remain confined inside `crates/qjs-runtime/src/bytecode/vm/unchecked/` behind branded `#[inline(always)]` safe APIs; `dispatch.rs` stays 100% safe Rust.
  4. **Post-T0a `PROMOTED_GLOBALS` / `PROMOTED_RO_UPVALUES` & `generator_fast.rs` coupling**: `fast_frame_entry.rs` (`233 L`), `materialize.rs` (`demote_materialized_ro_upvalues`), and `generator_fast.rs` (`warm_fast_frame` on `storage.fast_frames[0]`) all assume `FastFrame` layout and `FAST_PROMOTED_GUARD`. Stage B1 must cleanly port `FAST_PROMOTED_GUARD` and `warm_fast_frame` onto `ExecFrame` (without losing `t082-tax-fix`'s `top_level_function_call` / `global_read` / `captured_write` / `iter4` wins).

---

## 5. Strategic Ordering Recommendation (Candid Assessment)

### 5.1 Blunt Data Verdict

1. **Stage B (`ExecFrame`) IS still the single largest absolute lever on Dev10 and the Top-4 lagging libraries (`immutable`, `lodash`, `moment`, `meriyah`)**: `call/return + frame/materialize` accounts for **`17.3%` of Dev10** and **`27.6%` of Top-4** (`36.0%` of `lodash`, `35.4%` of `immutable`, `23.2%` of `moment`, `18.5%` of `meriyah`), and `8.62M` `materialize_fast_frames` flushes still drive `90%` of all R1 returns and `32%` of all `Vm::dispatch` bounces. **You cannot close `immutable` (`1.55×` insns / `1.71×` iMac wall) or `lodash` (`1.46×` insns / `1.57×` iMac wall) below `1.00×` NG without `ExecFrame`.**
2. **HOWEVER, three major shifts since `64bb7ac5` change the optimal execution plan**:
   - **Shift A (`d3-delaunay` / Dev11)**: `d3-delaunay` (`1.629×` insns, `+3,430M` = **24% of the entire Dev11 net gap**) is **NOT** a call/frame workload (`call+frame = 6.9%`). **`23.6%` (`2,099M`) of `d3-delaunay` is TypedArray element access** (`try_fast_get_prop` → `get_view_element` → `read_element`)! A tiny, low-risk **TypedArray element fast path** (`0.5–1 eng-wk`) delivers **`-14% .. -19%` on `d3-delaunay` (`-1.2% .. -1.6%` on Dev11)** with **zero** `run_frame_dispatch` spill risk — the **highest ROI/eng-wk quick win** available right now.
   - **Shift B (`meriyah` post-D1 & Stage E)**: Stage D1 completely eliminated `meriyah`'s cycle GC (`12.5% → 0.0%`). **`GC_CycleGC_Only` across ALL Dev10 is now `43.4M (0.04%)` — Stage D2 is effectively 0% ROI and should be deferred/dropped.** Meanwhile, `meriyah`'s #2 remaining bottleneck is `hashbrown<JsString>` + `enumerate_keys` (`11.5%` of `meriyah`, `3.04B` across Dev10), making **Stage E (`1.5–2 eng-wk`, zero dispatch risk)** a cleaner, faster win on `meriyah` (`-6% .. -9%`) than Stage B.
   - **Shift C (Stage C shrank by half)**: After Lex + T0a, pure `binding/global` is down to **`3,924M (3.4% Dev10)`**, dropping Stage C's reach to `-1.5% .. -2.4%` for `3–4 eng-wk` (`0.5–0.7%` Dev10/eng-wk) — clearly behind Stage B, L1/L2, Stage E, and Property/IC.

### 5.2 ROI Comparison Matrix Across Candidate Next Stages (`79e35502`)

| Candidate Stage | Effort (eng-wk) | Dev10 Reach | Dev11 Reach | Top-4 / Key Case Lift | ROI (Dev11 % / wk) | Risk | Dispatch Spill Risk? |
| --- | :---: | :---: | :---: | --- | :---: | :---: | :---: |
| **New Quick Win: TypedArray Element Fast Path** *(inline `Int32`/`Uint32`/`Float64` in `inline_props.rs`)* | **0.5–1.0** | `-0.2% .. -0.4%` | **`-1.2% .. -1.6%`** | **`d3-delaunay -14% .. -19%`**, `imaging-desaturate` | **~1.6–2.4%** | **Low** | **None** (`inline_props` OOL) |
| **Stage B1 (Core `ExecFrame`)** *(delete `FastFrame` & `materialize`, direct `storage.frames` push, compact R0)* | **2.0–3.0** | **`-4.0% .. -5.8%`** | **`-3.8% .. -5.5%`** | `lodash -12..-17%`, `immutable -9..-14%`, `moment -6.5..-9.5%`, `rec_tree -10..-16%` | **~1.6–2.2%** | **Med-High** | **Med** (gated by ASM+Miri) |
| **Stage B (Full Monolithic)** *(`B1` + `B2` combined)* | 4.0–6.0 | `-5.6% .. -8.2%` | `-5.2% .. -7.7%` | `immutable -14..-21%`, `lodash -14..-20%`, `moment -8..-12%`, `rec_tree -13..-21%` | ~1.1–1.5% | **High** | **High** (large diff) |
| **Stage B2 (In-Dispatch `New`/Cap/`Args` + `FrameTemplate` + T4)** *(after B1)* | 1.5–2.5 | `-1.6% .. -2.4%` | `-1.4% .. -2.2%` | **`immutable -5..-7%`**, `raytrace-pub-fields`, `cdjs`, `lodash -2..-3%` | ~0.8–1.1% | Medium | Low-Med |
| **Stage E (`JsString` Cached `KeyId` + Poly `EnumerateKeysCache`)** | **1.5–2.0** | `-1.4% .. -2.1%` | `-1.3% .. -2.0%` | **`meriyah -6% .. -9%`**, `moment -2..-3.5%`, `diff -2..-3%` | **~0.8–1.1%** | **Low** | **None** |
| **Property/IC (`GetMethodNamed` + `SetNamed` + IC miss)** | 1.5–2.5 | `-1.8% .. -3.0%` | `-1.7% .. -2.8%` | `moment -3..-5%`, `meriyah -2..-4%`, **`property_write -12..-18%`**, `matter-js` | ~0.9–1.3% | Low-Med | Low |
| **Stage L1 + L2 (`DispatchCtx` + `COLD_TABLE` zero-exit)** *(strictly after B1/B2)* | 3.0–4.5 | `-2.5% .. -4.2%` *(+ x86 wall)* | `-2.3% .. -3.9%` *(+ x86 wall)* | Eliminates remaining `15.2M` bounces + `x86_64` `191→<=80` spills (`big.js`, `lodash`, `moment`) | ~0.7–1.0% *(+wall)* | Med-High | **Resolves** spill wall |
| **Stage C (Function Binding Opcodes)** | 3.0–4.0 | `-1.5% .. -2.4%` | `-1.4% .. -2.2%` | `immutable`, `lodash`, `diff`, `moment` (post-T0a `binding/global` is only `3.4%`) | ~0.4–0.6% | Med-High | Low (post-L2) |
| **Stage D2 (Intrusive `unsafe` Cycle GC)** | 2.0–3.0 | **`-0.02%`** | **`-0.02%`** | **Effectively 0% post-D1** (`GC_CycleGC_Only = 43.4M / 0.04%` Dev10) | **~0.01%** | High (unsafe) | None — **DEFER/DROP** |

### 5.3 Recommended Execution Order & Concrete Selection-Lane Targets

1. **Immediate Recommended Sequence**:
   - **Step 1 (Fast, zero-risk Dev11 lift — optional 1-week opener before B1, or parallelizable)**: **TypedArray Element Fast Path** (`0.5–1 eng-wk`) — directly attacks `d3-delaunay` (`1.629×` → `~1.35×` insns) with zero `dispatch.rs` changes and zero overlap with Stage B.
   - **Step 2 (Primary structural stage — split into 2 bisectable units)**:
     - **Stage B1 (`2–3 eng-wk`)**: Unified `ExecFrame` (`<= 64 B`) directly on `storage.frames`, deleting `FastFrame` and `materialize_fast_frames`, eliminating `8.62M` forced `Return` exits / `90%` of R1 returns, compacting R0 return, Miri-verified Invariant B7, `unsafe` strictly inside `vm/unchecked/`.
     - **Stage B2 (`1.5–2.5 eng-wk`)**: `FrameTemplate` + in-dispatch `RegOp::New`, capturing closures (`cell_init_range`), lazy `arguments` sentinel, and T4 shared-stack unification (**explicitly dropping `super` and `generator` unification**).
   - **Step 3 (Immediate follow-up to lock in x86_64 wall lift)**: **Stage L1 + L2** (`DispatchCtx` + hybrid `COLD_TABLE` on settled `ExecFrame`) to remove the remaining `15.2M` `Vm::dispatch` bounces and slash `x86_64` `run_frame_dispatch` stack spills (`191 → <= 80 (%rbp)`).
   - **Step 4 (Low-risk library closers)**: **Stage E** (`meriyah -6..-9%`, `moment`, `diff`) + **Property/IC** (`GetMethodNamed`, `SetNamed` / `property_write`, polymorphic IC).
   - **Step 5 (Defer)**: Re-evaluate **Stage C** only after B+L2+E; **drop/defer Stage D2** unless a real cyclic-heap workload triggers `gc_normal_collections > 0`.

2. **Concrete Target Candidates for Stage B1/B2 Unit Plans** *(strictly from selection lanes — zero `held-out`)*:
   - **Primary Dev targets**: `development/immutable/persistent`, `development/lodash/transform`, `development/moment/dates`, `development/meriyah/parse`
   - **Primary Sentinel / Broad / External targets**: `sentinel/recursive_call_tree`, `broad/captured_write`, `external/jetstream3-js-subset/hash-map`, `external/jetstream3-js-subset/raytrace-public-class-fields`
   - **Mandatory regression-watch controls**: `development/big.js/arith` (`x86_64` spill/layout sentinel), `broad/plain_function_call`, `sentinel/prototype_method_call`, `sentinel/capturing_closure_call`

---

## 6. Authoritative x86_64 iMac Q2 Formal Baseline & Sample Diff (vs QuickJS-NG)

### 6.1 Policy v8 Q2 Formal 30-Block Baseline (`20261213T140756Z-t082-q2-79e35502`)

- **Schedule & health**: `workers-4`, 30 paired blocks, `decision_readiness: ready_for_unit_gates`, `imprecise_cases: []`, `measurement_issues: []`, **ZERO host disturbance**.
- **Binary provenance**:
  - Candidate `79e35502` (D1 + `t082-tax-fix`): `371dd554ec0792aa2d151346a7d437b4ca123e052e7b58edf232a66a91fd487e`
  - Base `566b80be` (D1-only): `545b8faf96c404ff2674541525e1665b4e73a1d597e061b97a380bbd1da9bc8b`
  - QuickJS-NG `f7830186`: `919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40`
- **D1 + `t082-tax-fix` superposition verdict**: **PASSED (zero negative interaction)** — every lane at `79e35502` is faster than D1-only `566b80be` (`0.9753×–0.9916×`).

| Lane (`n`) | `79e35502` / Base `566b80be` (geomean) | `79e35502` / QuickJS-NG (geomean) | Notable Suite / Watch Notes |
| --- | ---: | ---: | --- |
| **Dev11** (`11`) | **0.9794×** | **1.1868×** | 9/11 faster than D1-only; only `big.js` (`1.0288×`, still `0.8727×` NG) & `d3-delaunay` (`1.0215×`) slightly above base |
| **Dev10** (`10`, excl. `d3-delaunay`) | **0.9753×** | **1.1481×** | — |
| **Ext45** (`45`) | **0.9916×** | **0.8301×** | JS3-5 `0.943×` NG (3/1), Kraken-14 `0.677×` NG (14/0), SunSpider-26 `0.904×` NG (13/13) |
| **Broad25** (`25`) | **0.9916×** | **0.6368×** | Only `broad/property_write` (`1.0811×` NG) remains `> 1.0×` NG (`broad/captured_write` = `0.8992×` NG) |
| **Sent6** (`6`) | **0.9824×** | **0.9382×** | Only `sentinel/recursive_call_tree` (`1.3250×` NG) remains `> 1.0×` NG |
| **All87** (`87`) | **0.9894×** | **0.8116×** | Overall selection-lane superposition gain `-1.06%` over D1-only |

- **Q2 Queue Rankings (`q2-queue.json`, SHA-256 `950f54f2e40f45e1349e2b6b52ab41d341439666b3e006cbf011b652d8204ee2`)**:
  - **Development (all 11 vs NG)**: `#1 immutable/persistent 1.7081×`, `#2 d3-delaunay/tessellate 1.6534×`, `#3 lodash/transform 1.5217×`, `#4 moment/dates 1.3821×`, `#5 meriyah/parse 1.3466×`, `#6 js-yaml/document 1.1267×`, `#7 graphlib/paths 1.0405×`, `#8 papaparse/csv 0.9548×`, `#9 matter-js/simulate 0.9421×`, `#10 diff/compare 0.8938×`, `#11 big.js/arith 0.8727×`.
  - **External (top 5 vs NG)**: `#1 sunspider-1.0/crypto-md5 1.6243×`, `#2 sunspider-1.0/date-format-tofte 1.6141×`, `#3 sunspider-1.0/math-partial-sums 1.5233×`, `#4 sunspider-1.0/bitops-3bit-bits-in-byte 1.4570×`, `#5 sunspider-1.0/crypto-sha1 1.4285×` (top JetStream3: `jetstream3-js-subset/hash-map 1.370×`).
  - **Sentinel `#1` vs NG**: `sentinel/recursive_call_tree 1.3250×` (`#2 prototype_method_call 0.9690×`, `#3 capturing_closure_call 0.9306×`).
  - **Broad `#1` vs NG**: `broad/property_write 1.0811×` (`#5 captured_write 0.8992×`).

### 6.2 Q2 Profile Receipts (`20261213T144439Z-t082-q2-prep2`)

10 of 13 receipts verified on iMac and fetched to `outputs/imac-bench/20261213T144439Z-t082-q2-prep2/out/profiles-q2/`:

| Case ID | Receipt Path (`profiles-q2/...`) | Receipt SHA-256 |
| --- | --- | --- |
| `development/immutable/persistent` | `dev-immutable-persistent/receipt.json` | `e332f2ebbce1e3efe401b531cf7f408564cd5826a85f6c9dee13ebc1b4aa9907` |
| `development/d3-delaunay/tessellate` | `dev-d3-delaunay-tessellate/receipt.json` | `d29de2c244f46225f3217d2d039177153740c947da20208b703c9c5b663a042a` |
| `development/lodash/transform` | `dev-lodash-transform/receipt.json` | `320a0a560bf7b622dbb0796135f5163138eda8e6d570f58001405a8cd2e35ab6` |
| `development/moment/dates` | `dev-moment-dates/receipt.json` | `664515c4f247bf4d64503a2aba769cc9892b1cd1649ab8a452d97723e790329c` |
| `development/meriyah/parse` | `dev-meriyah-parse/receipt.json` | `9541ccfb966d232ecf82ea7f6c64a69278ffa7926baa09b66aa98d431e45e5f1` |
| `development/js-yaml/document` | `dev-js-yaml-document/receipt.json` | `87f41afad10a54d381d416e8efc84d99e43cec497992f14a404bd5daab7203f1` |
| `sentinel/recursive_call_tree` | `sentinel-recursive_call_tree/receipt.json` | `d2ce133bb339daaf4bbd86839ba2c89b98201f52bd8d011c9262a895f7319d83` |
| `sentinel/prototype_method_call` | `sentinel-prototype_method_call/receipt.json` | `7fa030bbd37eab7d03ff00bf9fc5952c495e6567a38f46d1aa4f6a804b5e0576` |
| `broad/captured_write` | `broad-captured_write/receipt.json` | `71d27319fad5acbc24650020b6199cb75dc05f621c9b1029103024f58a07da1e` |
| `broad/property_write` | `broad-property_write/receipt.json` | `3dd17d8c61f30109dbc52ba3e4e6845be97176263f14863e0fd9dfd5d898eb05` |

- **Ext 前三名 receipt 缺失**: `external/sunspider-1.0/crypto-md5`, `external/sunspider-1.0/date-format-tofte`, and `external/sunspider-1.0/math-partial-sums` receipts are missing (`out/receipts-index.json` was not emitted after the script failed on `crypto-md5`). Single-run SunSpider processes complete in ~20 ms, exiting before macOS `/usr/bin/sample` attaches under both `<pid>` (`20261213T144253Z-t082-q2-prep`) and `sample qjs 5 1 -wait -mayDie` (`20261213T144439Z-t082-q2-prep2`). Future unit freezes must pick `target_ids` strictly from the 10 verified receipts above (or capture fresh receipts for longer-running External cases such as `jetstream3-js-subset/hash-map` if needed).

### 6.3 Authoritative x86_64 `sample` Diff vs QuickJS-NG (`20261213T144255Z-t082-stageb-x86-sample`)

- **Measurement health**: Exit 0, **ZERO host disturbance**; paired x86_64 retired instructions, wall time, and `/usr/bin/sample` stacks on the top-5 lagging Dev cases + `sentinel/recursive_call_tree`.
- **Classifier bug & exact top-20 reclassification mapping**: The raw `x86-sample-vs-ng.json` script had a substring-matching bug (`"vm8dispatch"` matched `run_frame_dispatch` and `"frame_stack"` matched `try_fast_return_to_caller` into `frame/materialize`, while NG's `nanov2_*` / `malloc*` fell into `other`). Because §1/§3 did not publish an explicit per-symbol classifier table for those symbols, we applied the following deterministic **top-20-only** correction (via read-only `tmp/t082-stageb-x86-audit.py`):
  - **Rust top-20**: `run_frame_dispatch` → `dispatch/arith/control`; `Vm::dispatch`, `try_fast_return_to_caller`, `handle_call_or_return_miss` → `call/return`; `prepare_full_frame_into_storage`, `materialize_fast_frames` → `frame/materialize`; `NamedStore::*` → `property/IC`; `hashbrown<String, BindingCell>` → `binding/global`; `hashbrown<JsString>` → `string`.
  - **NG top-20**: `nanov2_*`, `malloc*`, `_platform_mem*`, `free*` → `GC/rc/alloc`.
  - **Coverage caveat**: Only top-20 symbols were reclassified; the remaining tail samples (`100% − top20%`) keep the raw script's original bucket and may carry small residual error. Cross-engine comparisons below compare **only** the two valid aggregates: **Execution Core** (`dispatch + call + frame`) and **Alloc** (`GC/rc/alloc`).

| Case | x86 Insns `R/NG` | x86 Wall `R/NG` | Exec Core `R` / `NG` | Rust `call+frame` (x86 vs arm64 §3) | Rust `run_frame_dispatch` (disp tot) | Rust `prop/IC` (x86 vs arm64 §3) | Alloc `R` / `NG` | Top-20 Cov `R` / `NG` |
| --- | ---: | ---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `dev/immutable/persistent` | `1.440×` | **`1.698×`** | **72.5%** / 54.5% | **34.4%** (`35.4%`) | 25.3% (`38.0%`) | 9.1% (`7.1%`) | 7.6% / **37.6%** | 73.5% / 89.9% |
| `dev/d3-delaunay/tessellate` | `1.494×` | **`1.657×`** | **53.3%** / 78.2% | **10.6%** (`6.9%`) | 32.1% (`42.7%`) | **39.9%**† (`27.8%`) | 3.7% / 6.0% | 94.7% / 100.0% |
| `dev/lodash/transform` | `1.361×` | **`1.530×`** | **82.5%** / 74.9% | **34.4%** (`36.0%`) | 32.7% (`48.0%`) | 3.9% (`1.2%`) | 4.8% / **12.6%** | 83.3% / 98.1% |
| `dev/moment/dates` | `1.064×` | **`1.341×`** | **59.1%** / 47.8% | **21.0%** (`23.2%`) | 22.0% (`38.1%`) | **23.9%** (`17.6%`) | 7.7% / **33.2%** | 60.8% / 80.1% |
| `dev/meriyah/parse` | `1.289×` | **`1.368×`** | **58.9%** / 51.7% | **18.8%** (`18.5%`) | 32.4% (`40.1%`) | **24.8%** (`17.2%`) | 8.2% / **37.6%** | 76.9% / 89.0% |
| `sent/recursive_call_tree` | `1.262×` | **`1.235×`** | **91.0%** / 98.7% | **39.5%** (`34.4%`) | 51.5% (`51.5%`) | 0.0% (`0.0%`) | 0.0% / 0.0% | 100.0% / 100.0% |

- †On `d3-delaunay/tessellate`, the three TypedArray element read symbols alone account for **`27.17%`** of x86_64 samples (`try_fast_get_prop 13.29% + get_view_element 9.50% + read_element 4.38%`, even higher than arm64's `23.6%`; adding `write_element 1.10% + cached_typed_array_length 1.05%` reaches `29.32%`). Under the raw script's module-name matcher, `vm_fast_native` (`6.03%`) stays in `dispatch/arith/control` and `vm_props::fast_number_binary_rem_pow_f64` (`2.24%`) stays in `property/IC` (both grouped under `builtin` on arm64 §3).
- **x86_64 vs arm64 amplification findings**:
  1. **Directional agreement is 100%**: `call+frame` matches arm64 within `~1–5 pp` (`immutable 34.4% vs 35.4%`, `lodash 34.4% vs 36.0%`, `moment 21.0% vs 23.2%`, `meriyah 18.8% vs 18.5%`, `recursive_call_tree 39.5% vs 34.4%`), and `d3-delaunay` TypedArray access is even more dominant on x86_64 (`27.2% vs 23.6%`).
  2. **Strong x86_64 wall/IPC amplification on multi-exit Dev workloads**: Despite *lower* x86_64 retired-instruction ratios than arm64 on every case (`1.06–1.49×` vs `1.14–1.63×`), x86_64 wall ratios jump **`+6%` to `+26%`** above insns ratios across all 5 Dev cases (`moment 1.064× → 1.341×`, `immutable 1.440× → 1.698×`, `lodash 1.361× → 1.530×`, `d3-delaunay 1.494× → 1.657×`, `meriyah 1.289× → 1.368×`), whereas pure-loop `recursive_call_tree` shows *zero* amplification (`1.262× → 1.235×`) because it never bounces to `Vm::dispatch` or `R1`. On x86_64, Rust's `run_frame_dispatch::<false>` (`22.0–32.7%` alone, 5 callee-saved GPRs / `191 (%rbp)`), `Vm::dispatch` (`3.3–8.3%`), `try_fast_return_to_caller` (`1.9–6.6%`), and `property/IC` (`23.9–39.9%` on `moment`/`meriyah`/`d3-delaunay`) absorb the IPC penalty while Rust already beats QuickJS-NG by **3×–5× on allocator cost** (`7.6–8.2%` vs `33.2–37.6%` on `immutable`/`moment`/`meriyah`).

### 6.4 Verdict on §5 Recommended Ordering

- **No adjustment to §5's recommended ordering is needed**: authoritative x86_64 data confirms every ranking and further raises the urgency of both the low-risk **TypedArray element fast path** opener (`27.2%` x86_64 sample pool on `#2` Dev case `d3-delaunay`) and **Stage B1 → Stage B2** (`34.4%` x86_64 `call+frame` on `#1 immutable` and `#3 lodash`, `39.5%` on `#1` Sentinel `recursive_call_tree`), followed by **Stage L1+L2** to recover the x86_64 `run_frame_dispatch` spill / `Vm::dispatch` IPC penalty and **Stage E / Property-IC** (`24.8%` `prop/IC` on `meriyah`, `23.9%` on `moment`), while deferring **Stage C** and **Stage D2**. *(No runtime code modified; no unit plan frozen.)*

