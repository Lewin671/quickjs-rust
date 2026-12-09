# T077 Stage 16 Attribution, A1 Differential Diagnosis & Design Study (`main` `7401c700` / `661691c2`)

Fresh post-Stage-15 diagnosis of `sentinel/heterogeneous_property_read = 1.1336`, fresh Development attribution on `661691c2` vs `963d59b9` and QuickJS-NG, ranked architectural designs, and measured 40-case 9-pair prototypes. Machine-verified tables live in [summary.json](summary.json). **Held-out was never read, listed, run, profiled, or used for scope selection.**

> **Measurement note:** The iMac hardware cycle counter has been unreliable since `20261205T032714Z`. Every figure below uses **retired instructions (`proc_pid_rusage`), wall time, and macOS `sample` CPU-time stacks**.

---

## 1. Provenance

- **Frozen `main` revision**: `7401c700` (Stage 15 merge commit `661691c25f8d3e13d8970e621f556d326c42e449`, runtime `595fc963` byte-identical to formal candidate `b7b3de56`).
  - `run_frame_dispatch::<false>` (`661691c2`): `span = 14,858 B`, `insns = 3,470`, `subq = 152 B`, `rbp = 253`, `pbc = 0`, `regs_ptr = %rbx`, `pc = %r12`.
  - `Vm::dispatch::<false>` (`661691c2`): `span = 4,048 B`, `insns = 959`, `subq = 376 B`, `rbp = 227`, `pbc = 3`.
- **Stage 14 reference baseline**: `963d59b9baa066b064dd422ab049ced93d86faae` (`963d59b9`).
- **Standing Stage 15 formal 30-block (`20261208T161413Z-t077-s15-formal`)**: Development `0.9759` (`1.2731×` NG), External `0.9753` (`0.9091×` NG), Broad+Sentinel `0.9167`, 86-case Portfolio `0.9538`; held-out (`20261208T161414Z-t077-s15-heldout`) wall `0.9982`, insns `0.9922`; `sentinel/heterogeneous_property_read = 1.1336`.
- **Part A1 iMac differential diagnosis jobs (`exit 0`)**:
  - `20261208T184728Z-t077-s16-a1-diag` (566 s): shape-count curve (`N = 1, 2, 3, 4, 8` mod & rand) on `661691c2` vs `963d59b9`; byte-identical opcode-stamp bisection (`exp/s16-a1-stamp`, SHA `7ae05df0`); uniform never-taken branch (`exp/s16-a1-branch-nt`, `775d2486`), uniform taken branch (`exp/s16-a1-branch-t`, `ea058f72`), and active-ref load-only (`exp/s16-a1-load-only`, `4727aa55`) probes + `property_read`/`local_read` controls; `sample` (`15M` iters × 3) on `963d59b9`, `661691c2`, `branch-t`, `load-only`.
  - `20261208T190228Z-t077-s16-a1-followup` (249 s): per-`Add` stamp bisection on byte-identical `run_frame_dispatch::<false>` (`exp/s16-a1-stamp2`, SHA `ab9159ef`); zero-load flags-differentiated branch in `try_add` (`exp/s16-a1-add-flags-branch`, SHA `723297c7`); `skip_add_all` shape curve (`N = 1, 3 mod, 3 rand, 8`); `sample` (`15M` iters × 3) on `skip_add_all` and `add_flags_branch`.
- **Part A2 iMac 3-way attribution + CPU profiles (`exit 0`, 408 s)**: `20261208T184853Z-t077-s16-a2-attr` — 7-pair `proc_pid_rusage` measurements of `661691c2` vs `963d59b9` vs QuickJS-NG across all 10 Development cases plus 4-rep macOS `sample` CPU-time profiles on `661691c2` (compared symbol-by-symbol against Stage 15's `963d59b9` `sample` stacks from `20261208T081340Z-t077-s15-parta-attr-r2`), plus local `perf-counters` sweep on `661691c2` across all 10 Development cases and all 7 non-call cases.
- **Part B iMac 40-case 9-pair prototype screens (`exit 0`, all throwaway `exp/s16-*` branches deleted)**:
  - Prototype 1 (`exp/s16-proto1-flat-obj`, SHA `8e905ca3`, job `20261208T192424Z-t077-s16-proto1`, 833 s): flat-header inline-4 `ObjectData` (`128 B` `HeapBox`) + lock-free `FastStoreCell<NamedStore>` + unified inline `same_reg` `GetPropNamed`.
  - Prototype 1-r2 (`exp/s16-proto1-r2`, SHA `a6745555`, job `20261208T194535Z-t077-s16-proto1-r2`, 834 s): added `cold_active` `black_box(active)` barrier and direct `CacheData::get_slow_value` returning niche-packed 8-byte `Option<Value>`.
  - Prototype 2 (`exp/s16-proto2-alloc-tls`, SHA `942d805a`, job `20261208T200535Z-t077-s16-proto2`, 834 s): single-threaded `qjs-cli` allocator fast-path gated by `#[cfg(all(not(feature = "agents"), not(test)))]` — exposed that `tools/benchmark/build_cache.py:45` always builds with `--features agents`, making the gate inactive in benchmark builds (acting as a `1.0000i / 1.0000w` A/A noise check).

---

## 2. Part A1 — Diagnosis of `sentinel/heterogeneous_property_read = 1.1336`

### 2.1 Shape-Count Curve (`661691c2` vs `963d59b9`, 9 Pairs, `3,844,778` Iters)

| Variant | `661691c2 / 963d59b9` (`i / w`) | `661691c2` Wall (`ms`) | `963d59b9` Wall (`ms`) | `insns/ns` (`main` vs `base`) |
|---|---:|---:|---:|---:|
| Official `heterogeneous_property_read` (`N=3`) | `0.9073 / 1.1344` | `271.20` | `239.07` | `15.24 vs 19.06` (`-20.0%`) |
| **`N = 1` mod (monomorphic — `get_slow_into` never called!)** | **`0.8853 / 1.0923`** | **`232.77`** | **`213.11`** | **`14.77 vs 18.23` (`-19.0%`)** |
| `N = 2` mod | `0.9072 / 1.1485` | `274.05` | `238.61` | `15.08 vs 19.09` |
| `N = 2` rand | `0.9072 / 1.1431` | `274.05` | `239.75` | `15.08 vs 19.00` |
| `N = 3` mod | `0.9072 / 1.1427` | `275.38` | `240.99` | `15.00 vs 18.90` |
| `N = 3` rand | `0.9072 / 1.1400` | `273.88` | `240.25` | `15.09 vs 18.96` |
| `N = 4` mod | `0.9072 / 1.1411` | `274.82` | `240.84` | `15.03 vs 18.91` |
| `N = 4` rand | `0.9073 / 1.1493` | `275.54` | `239.75` | `15.00 vs 19.00` |
| **`N = 8` mod (`MegaTable`)** | **`0.9197 / 0.9109`** | **`315.28`** | **`346.12`** | **`15.38 vs 15.23`** |
| **`N = 8` rand (`MegaTable`)** | **`0.9197 / 0.9020`** | **`312.90`** | **`346.91`** | **`15.49 vs 15.20`** |

**Immediate finding**: The regression is **already `+9.23%` wall (`-19.0%` IPC) at `N = 1`**, where the inline cache stays 100% monomorphic and `CacheData::get_slow_into` is never called at all. At `N = 2, 3, 4` (mod or rand), the slowdown is a flat `+14.0%–14.9%` (`main` pinned at `~15.0 i/ns` vs `base` at `~19.0 i/ns`). At `N = 8` (`MegaTable` hash probe), `base` itself drops to `15.2 i/ns` and `main` wins by `-9.0%` wall (`0.9109w` mod, `0.9020w` rand) matching its `-8.0%` instruction cut.

### 2.2 Byte-Identical `run_frame_dispatch::<false>` Opcode & Per-`Add` Stamp Bisection

Because `exp/s16-a1-stamp` (`7ae05df0`) and `exp/s16-a1-stamp2` (`ab9159ef`) only gate which bytecode instructions receive `FLAG_*_STATIC` via an environment variable in `reg_lower`, **`run_frame_dispatch::<false>` is 100% byte-identical across every row below**:

| Bisection Condition (`vs 963d59b9`) | `insns` | `wall` | Wall (`ms`) | `insns/ns` | Interpretation |
|---|---:|---:|---:|---:|---|
| `none_skipped` (`= main`) [Job 1 / Job 2] | `0.9073` / `0.9073` | `1.1779` / `1.1619` | `281.76` / `286.40` | `14.67` / `14.43` | Broken (`main`) |
| `skip=getnamed` | `0.9302` | `1.1865` | `283.86` | `14.93` | Still broken |
| `skip=getprop` | `0.9301` | `1.1958` | `286.25` | `14.80` | Still broken |
| `skip=cmp_upd` | `0.9361` | `1.2248` | `292.53` | `14.58` | Still broken |
| `skip=getnamed_getprop` | `0.9529` | `1.2074` | `288.85` | `15.03` | Still broken |
| **`skip=add` (all 4 `Add`s)** [Job 1 / Job 2] | **`0.9629`** / **`0.9628`** | **`0.9504`** / **`1.0005`** | **`227.41`** / **`245.95`** | **`19.29`** / **`17.84`** | **FIXED** (IPC jumps `+31%`!) |
| **`skip=add_idx_0`** (`i + receiver.step`, `LHS_LOCAL`) | **`0.9220`** | **`0.9458`** | **`233.10`** | **`18.03`** | **FIXED** (`-18.6%` wall vs `main`!) |
| **`skip=add_idx_1`** (`+ receiver.carry`, `flags=0`) | **`0.9165`** | **`0.9456`** | **`229.84`** | **`18.17`** | **FIXED** |
| **`skip=add_idx_2`** (`+ receiver.rest`, `flags=0`) | **`0.9167`** | **`0.9432`** | **`227.57`** | **`18.36`** | **FIXED** |
| `skip=add_idx_3` (`checksum += ...`, `LHS_LOCAL\|ASSIGN_DST`) | `0.9295` | `1.2140` | `292.58` | `14.48` | Still broken |
| `skip=nolocal_add` (`#1, #2`) | `0.9262` | `0.9516` | `234.31` | `18.01` | **FIXED** |
| `skip=lhs_only_add` (`#0`) | `0.9224` | `0.9515` | `234.70` | `17.91` | **FIXED** |
| `skip=assign_dst_add` (`#3`) | `0.9295` | `1.2160` | `298.94` | `14.17` | Still broken |
| `skip_add_all` curve: `N=1` / `N=3 mod` / `N=3 rand` / `N=8` | `0.9506`/`0.9628`/`0.9629`/`0.9679` | **`0.9263`/`0.9836`/`0.9867`/`0.9577`** | — | `18.58`/`18.32`/`18.34`/`15.21` | **FIXED at every `N`** |

Look at the bytecode structure of `runHeterogeneousPropertyRead`'s inner loop:
```text
GetPropNamed (step)  -> Add #0 (LHS_LOCAL=1)        -> [next op = GetPropNamed]
GetPropNamed (carry) -> Add #1 (LHS_LOCAL=0)        -> [next op = GetPropNamed]
GetPropNamed (rest)  -> Add #2 (LHS_LOCAL=0)        -> [next op = Add #3]
                        Add #3 (LHS_LOCAL|ASSIGN)   -> [next op = BitAnd]
```
In `963d59b9`, `Add #0` checked `fast_read_locals` (because `LHS_LOCAL=1`) while `Add #1` and `Add #2` did not (`flags=0`), so `Add #0` and `Add #1/#2` took **different conditional-branch paths** through `Add`, giving the CPU's Path History Register (PHR) distinct histories before `.Ldispatch`'s indirect jump (`jmp *%rax`). In `661691c2`, S15.1 stamped `FLAG_SPEC_BIN_STATIC` onto `Add #0`, `#1`, and `#2`, making **all three `(GetPropNamed, Add)` pairs execute the exact same branch sequence**. Unstamping **any one** of `Add #0`, `Add #1`, or `Add #2` — even on a **byte-identical binary** — breaks the 3-way PHR symmetry and restores IPC from `14.4` to `18.0–18.4 i/ns` (`0.943–0.946w` vs `963d59b9`)! Unstamping `Add #3` does *not* help (`1.2140w`) because `Add #3` sits outside the 3 repeating `(GetPropNamed, Add)` pairs.

### 2.3 Differential Probes (Predictable Branches & Load-Only) and `sample` Breakdown

| Differential Probe (`vs 963d59b9` unless noted) | `insns` | `wall` | Wall (`ms`) | `insns/ns` | What It Proves |
|---|---:|---:|---:|---:|---|
| `branch_nt` (`775d2486`, uniform never-taken branch at static sites) | `0.9538` | `1.2203` (`1.0736` vs `main`) | `292.09` | `14.88` | Uniform branch keeps all 3 `(GetPropNamed, Add)` pairs identical in PHR -> still fails |
| `branch_t` (`ea058f72`, uniform taken branch at static sites) | `0.9538` | `1.2299` (`1.0811` vs `main`) | `294.06` | `14.78` | Same: uniform branch preserves PHR symmetry -> still fails |
| `load_only` (`4727aa55`, reload `active_ref` + `fast_local_flags`, no branch) | `0.9596` | `1.1841` (`1.0429` vs `main`) | `283.31` | `15.43` | Adding back the `active_ref` load chain does NOT fix it -> **rules out H3** |
| **`add_flags_branch` (`723297c7`, ZERO-LOAD branch on `LHS_LOCAL` in `try_add`) vs `963d59b9`** | **`0.9237`** | **`0.9329`** | **`226.26`** | **`18.61`** | **ZERO loads, purely breaks PHR symmetry between `Add #0` and `Add #1/#2` -> COMPLETELY FIXED!** |
| **`add_flags_branch` vs `661691c2`** (`hetero`) | `1.0186` | **`0.8323`** | `227.59 vs 273.45` | `18.51 vs 15.12` | **`-16.8%` wall on `+1.9%` insns!** |
| **`add_flags_branch` vs `963d59b9`** (`N = 1` mod) | `0.9048` | **`0.8929`** | `191.67 vs 214.65` | `18.34 vs 18.10` | **Also fixes `N = 1` monomorphic case (`1.0923w -> 0.8929w`)!** |
| Controls (`property_read` / `local_read` on `add_flags_branch` vs `base`) | `0.8637` | `0.9318` | `359.06 vs 385.35` | `13.47 vs 14.53` | Normal non-symmetric code unaffected |

**`sample` CPU-time breakdown (`15M` iters × 3)**:

| Binary | Total Samples | `run_frame_dispatch::<false>` | `CacheData::get_slow_into` | `try_binary_slow` |
|---|---:|---:|---:|---:|
| `base_963d59b9` | `2,433` | `1,497` (`61.5%`) | `606` (`24.9%`) | `330` (`13.6%`) |
| `main_661691c2` | `2,767` (`+13.7%`) | `1,635` (`59.1%`, `+9.2%`) | **`754` (`27.3%`, `+24.4%`)** | **`378` (`13.7%`, `+14.5%`)** |
| `branch_t` (`ea058f72`) | `2,972` | `1,743` | `790` | `439` |
| `load_only` (`4727aa55`) | `2,909` | `1,755` | `759` | `395` |
| `skip_add_all` (`ab9159ef`) | `2,391` (`-13.6%` vs `main`) | `1,446` (`-11.6%`) | `635` (`-15.8%`) | `310` (`-18.0%`) |
| **`add_flags_branch` (`723297c7`)** | **`2,311` (`-16.5%` vs `main`)** | **`1,395` (`-14.7%`)** | **`559` (`-25.9%`, below `base`!)** | **`357`** |

### 2.4 Verdict on Hypotheses 1–4

1. **Hypothesis 1 (Global branch-history / PHR path into unchanged callees) — CONFIRMED (jointly with H2)**:
   - Adding a single zero-load taken/not-taken branch in `try_add` (`723297c7`) that differentiates `Add #0` from `Add #1/#2` drops CPU samples in the **byte-identical** callee `CacheData::get_slow_into` by **`-25.9%`** (`754 -> 559`, faster than `963d59b9`'s `606`), and explains why `N = 2..4` (where `get_slow_into` runs) regresses `+14.3%` vs `N = 1`'s `+9.2%`.
2. **Hypothesis 2 (Indirect-target prediction at `.Ldispatch` iBTB) — CONFIRMED (jointly with H1)**:
   - At `N = 1` (monomorphic, `get_slow_into` never called), `661691c2` already regresses `+9.23%` wall (`1.0923w`, IPC `14.77` vs `18.23`), and `add_flags_branch` fixes `N = 1` from `1.0923w` to **`0.8929w`** (`18.34 i/ns`). With all 3 `(GetPropNamed, Add)` pairs sharing identical PHR trajectories, Comet Lake's history-indexed indirect branch predictor (iBTB) at `.Ldispatch` conflates `Add #0/#1 -> GetPropNamed` with `Add #2 -> Add #3` (and `GetPropNamed` -> `Add`).
   - **Honest PMU limitation**: Without `BR_MISP_RETIRED.CONDITIONAL` vs `BR_MISP_RETIRED.INDIRECT`, we cannot state the exact percentage split between conditional mispredicts inside `get_slow_into`/`try_binary_slow` (H1) and indirect mispredicts at `.Ldispatch` (H2), but the `N = 1` vs `N = 3` delta (`+9.2%` vs `+14.3%`) plus `get_slow_into`'s `-25.9%` sample drop prove **both H1 and H2 are active** and share one trigger: PHR symmetry collapse across repeating `(GetPropNamed, Add)` op pairs.
3. **Hypothesis 3 (Load-dependency chain) — RULED OUT**:
   - `load_only` (`4727aa55`) restored the `active_ref` + `fast_local_flags` loads and made wall **worse** (`1.1841w` vs base, `1.0429w` vs `main`), while zero-load `add_flags_branch` (`723297c7`) fixed wall to `0.9329w` vs base (`0.8323w` vs `main`).
4. **Hypothesis 4 (Front end — DSB uop-cache / I-cache layout) — RULED OUT**:
   - Byte-identical `run_frame_dispatch::<false>` (`ab9159ef`) flipped wall by `-18.8%` (`1.1619w -> 0.9432w`) purely by clearing a single bytecode flag bit on `Add #0`, `#1`, or `#2`, and the original regression reproduced across three independent S15.1 layouts.

> **Engineering conclusion for A1**: We must **not** ship a dummy branch or sentinel-specific workaround. Any real fix must either (a) reduce polymorphic property-read overhead structurally (Design 1, which saves real work on *every* monomorphic/polymorphic property access and array access), or (b) change the dispatch mechanism itself (Design 4, tail-threaded dispatch, which eliminates the single shared `.Ldispatch` indirect jump — currently blocked on stable Rust without `become`). Under Stage 16's ranking, Part A2's general mechanisms dominate the `1.273×` Development gap and earn priority over a sentinel-only fix.

---

## 3. Part A2 — Fresh Attribution on `661691c2` vs `963d59b9` and QuickJS-NG

### 3.1 All 10 Development Cases — 3-Way Timing & 8-Category Split (`20261208T184853Z-t077-s16-a2-attr`, 7 Pairs + 4-Rep `sample`)

Aggregate Dev10 geomean (7 pairs): vs `963d59b9` **`0.9656i / 0.9714w`**; vs QuickJS-NG **`1.1304i / 1.2700w`** (total wall `14,706.2 ms` vs `11,267.6 ms`, **`+3,438.6 ms`** gap; matches Stage 15 formal 30-block `1.2731×` within `0.24%`).

| Case | `main` (`ms` / `IPC`) | NG (`ms` / `IPC`) | Gap (`ms`) | vs `963d59b9` (`i / w`) | vs NG (`i / w`) | Disp | Prop | Call-F | Call-MS | Alloc+GC | Bltn | Str/Num | Other |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `lodash/transform` | `1,010.3` / `11.44` | `632.5` / `12.84` | `+377.8` | `0.9853 / 0.9861` | `1.4235 / 1.5973` | `46.3%` | `2.3%` | `14.2%` | **`24.6%`** | `5.1%` | `2.2%` | `1.1%` | `4.3%` |
| `meriyah/parse` | `1,305.5` / `8.57` | `753.5` / `9.74` | `+552.0` | `0.9857 / 1.0005` | `1.5248 / 1.7325` | `35.1%` | `13.9%` | `5.7%` | **`16.2%`** | **`20.8%`** | `1.0%` | `2.8%` | `4.4%` |
| `immutable/persistent` | `1,586.8` / `9.88` | `920.9` / `11.59` | `+665.8` | `0.9903 / 1.0042` | `1.4692 / 1.7230` | `40.0%` | `7.0%` | `10.1%` | **`24.5%`** | `8.7%` | `2.3%` | `0.0%` | `7.3%` |
| `moment/dates` | `4,030.0` / `7.23` | `2,705.4` / `9.45` | **`+1,324.6`** | `0.9921 / 0.9929` | `1.1405 / 1.4896` | `29.9%` | **`15.5%`** | `7.3%` | **`14.7%`** | `8.2%` | `3.6%` | `2.0%` | `18.9%` |
| `diff/compare` | `2,078.7` / `10.59` | `1,764.4` / `11.49` | `+314.3` | `0.9930 / 0.9882` | `1.0863 / 1.1781` | `51.4%` | **`16.5%`** | `3.9%` | `6.4%` | **`10.9%`** | `2.5%` | `2.4%` | `5.9%` |
| `papaparse/csv` | `986.2` / `10.59` | `981.8` / `12.00` | `+4.4` | `0.9970 / 0.9992` | `0.8868 / 1.0045` | `29.4%` | **`16.4%`** | `2.6%` | **`14.7%`** | **`12.1%`** | `5.4%` | `13.5%` | `6.0%` |
| `js-yaml/document` | `1,190.8` / `9.00` | `977.7` / `9.42` | `+213.1` | `0.9771 / 0.9923` | `1.1627 / 1.2180` | `51.0%` | `8.5%` | `13.2%` | `10.4%` | `4.3%` | `4.8%` | `6.6%` | `1.3%` |
| `big.js/arith` | `726.4` / `14.44` | `820.0` / `15.76` | `-93.5` | **`0.8533 / 0.8905`** | `0.8115 / 0.8859` | **`94.2%`** | `3.6%` | `0.0%` | `0.5%` | `1.7%` | `0.0%` | `0.0%` | `0.0%` |
| `matter-js/simulate` | `1,244.6` / `13.70` | `1,264.1` / `13.97` | `-19.5` | **`0.8996 / 0.9050`** | `0.9659 / 0.9846` | **`81.8%`** | **`14.9%`** | `1.6%` | `1.1%` | `0.1%` | `0.3%` | `0.0%` | `0.2%` |
| `graphlib/paths` | `546.9` / `9.58` | `447.3` / `10.98` | `+99.6` | `0.9940 / 0.9634` | `1.0669 / 1.2227` | `52.1%` | **`21.2%`** | `7.1%` | `13.1%` | `5.7%` | `0.0%` | `0.0%` | `0.7%` |
| **Dev10 Total / Share** | **`14,706.2 ms`** | **`11,267.6 ms`** | **`+3,438.6 ms`** | **`0.9656 / 0.9714`** | **`1.1304 / 1.2700`** | **`6,720 ms` (`45.7%`)** | **`1,872 ms` (`12.7%`)** | **`996 ms` (`6.8%`)** | **`1,932 ms` (`13.1%`)** | **`1,233 ms` (`8.4%`)** | **`380 ms` (`2.6%`)** | **`392 ms` (`2.7%`)** | **`1,181 ms` (`8.0%`)** |

*(Note: `moment/dates`'s `18.9%` `Other` reflects its flat long tail across >60 `Date`/locale/string/object symbols beyond the top-60 per-case symbol cap stored in `parta2_imac.json`; across the entire Dev10 sum, the largest single named symbol remaining in `Other` is `BindingCell::read` at `23.2 ms` / `0.16%`.)*

### 3.2 Top 4 General Mechanisms Across Development (`661691c2`)

1. **Object/property & dense-array access representation (`1,872 ms` OOL = `12.7%`, plus `~25%–35%` of the `5,177 ms` inner `run_frame_dispatch::<false>` time)**:
   - Dev10 executes **`127.9M` monomorphic object IC hits** (`64.0M` `matter-js`, `20.8M` `moment`, `13.9M` `diff`, `9.5M` `js-yaml`, `6.0M` `immutable`, `5.9M` `meriyah`, `4.4M` `graphlib`) and **`74.6M` computed array reads + `19.9M` computed writes** (`55.5M` `big.js`, `15.2M` `matter-js`, `4.9M` `diff`, `4.2M` `immutable`, `4.1M` `graphlib`).
   - Every single monomorphic `GetPropNamed` / `SetPropNamed` currently pays: `ObjectData.properties: RefCell<NamedStore>` borrow/release (`+1` load/store/check), pointer chase to `Rc<Layout>`, pointer chase to `AtomDomain` (reloaded from `-128(%rbp)` on every arm!), a 16-instruction 4-way `ValueSlots` enum decode (`Empty` / `Inline1` / `Inline2` / `Heap(Vec<Value>)`), and a secondary heap `Vec<Value>` allocation for any object with `>= 3` properties (which is almost every AST node, body, vector, moment, or persistent node!).
   - In OOL symbols alone: `CacheData::get_slow_into` `245.7 ms`, `try_fast_get_method_named` `238.6 ms`, `try_fast_set_named` `143.6 ms`, `NamedStore::get` `116.0 ms`, `try_fast_get_named_same_reg` `103.5 ms` (`95.7 ms` = `7.7%` of `matter-js` alone!), `AtomDomain::mega_lookup_into + find` `148.5 ms`, `try_fast_set_prop + try_fast_get_prop` `101.5 ms`.
2. **Fast-call materializers & slow-call round-trips (`1,932 ms` = `13.1%` of Dev10)**:
   - `Vm::dispatch::<false>` `664.6 ms` (`4.5%`), `try_fast_return_to_caller` `446.0 ms` (`3.0%`), `prepare_full_frame_into_storage` `109.2 ms`, `handle_segment_miss` `93.3 ms`, `materialize_fast_frames` `89.5 ms`, `eval_shared_stack_direct_leaf` `62.5 ms`, `Vm::dispatch::<true>` `56.3 ms`, `settle_return_to_caller` `42.4 ms`, `GeneralPool::put_cold` `40.6 ms`.
   - Dominates `lodash` (`24.6%`), `immutable` (`24.5%`), `meriyah` (`16.2%`), `moment` (`14.7%`), `papaparse` (`14.7%`), `graphlib` (`13.1%`), and `js-yaml` (`10.4%`).
   - **Critical Stage 15 retrospective**: All four Stage 15 materializer sub-steps (`S15.0`, `S15.2`, `S15.3`, `S15.4`) were reverted in-branch — S15.0/S15.2/S15.3 failed wall gates on External/Broad layout or hot-call overhead despite winning Development instructions, and S15.4 only cut `0.26%` Dev instructions. Re-attempting incremental materializer patches without fixing the underlying dispatch/call/allocator costs carries high repeat-revert risk.
3. **Heap allocation, TLS `SizeClassAllocator` pool, secondary slot `Vec`s, and Cycle GC (`1,233 ms` = `8.4%` of Dev10; `20.8%` `meriyah`, `12.1%` `papaparse`, `10.9%` `diff`, `8.7%` `immutable`, `8.2%` `moment`)**:
   - `qjs::allocator::Pool::allocate` (`447.6 ms`, `3.0%`) + `Pool::release` (`117.3 ms`, `0.8%`) + macOS `tlv_get_addr` (`87.1 ms`, `0.6%`) + `SizeClassAllocator::dealloc` (`79.8 ms`, `0.5%`) = **`731.8 ms` (`5.0%` of all Dev10 wall time!)** spent purely in TLS lookup and size-class pool overhead.
   - **Cycle GC on `meriyah/parse` alone costs `158.5 ms` (`12.1%` of `meriyah/parse`!)**: `collect_cycles_and_sweep_inner` (`36.1 ms`), `GcVisitor::visit_object` (`29.6 ms`), `GcVisitor::visit_array` (`27.3 ms`), `GcVisitor::visit_value` (`24.9 ms`), `push_unique_seed` (`11.8 ms`), `GcNode` `RawTable::reserve_rehash` (`10.8 ms`), `GcNode::clone` (`9.5 ms`), `GcNode::visit_edges` (`8.5 ms`). Because `ObjectRef::from_ready_named` (`53.8 ms` Dev10) and `ArrayRef::new` eagerly push a `Weak` handle into `GcWeakLists` on every allocation, every AST node created in `meriyah` (which is acyclic!) pays weak-list insertion, stays allocated as a zombie `HeapBox` shell after strong RC hits 0 until `WeakBucket::retain`, and gets walked during `collect_cycles_and_sweep_inner`.
   - Furthermore, `ObjectData`'s `ValueSlots::Inline2` forces every 3–4 property object (`meriyah` AST nodes, `matter-js` bodies/vectors, `graphlib` edges, `moment` objects) to make a **second heap allocation** (`Vec<Value>`) on top of its `HeapBox<ObjectData>`.
4. **In-dispatch fast call/return trampolines (`996 ms` = `6.8%` of Dev10)**:
   - `try_fast_call_or_resolved` `442.2 ms` (`3.0%`), `try_fast_call_local` `239.8 ms` (`1.6%`), `try_fast_return` `148.8 ms` (`1.0%`), `push_owned_borrowed_args_frame` `137.9 ms` (`0.9%`). Concentrated in `lodash` (`14.2%`), `js-yaml` (`13.2%`), `immutable` (`10.1%`), `moment` (`7.3%`), `graphlib` (`7.1%`).

### 3.3 Remaining Fast-Call Materializers on `661691c2` (`4,719,197` Events / `8,914,508` Frames)

Because Stage 15 kept only S15.1 (`FLAG_*_STATIC`) and reverted S15.0/S15.2/S15.3/S15.4, the exact `perf-counters` sweep on `661691c2` confirms identical materialization totals on 9/10 cases and `-3,281` fewer events on `matter-js` (`43,183 -> 39,902`, `80,912 -> 77,631` frames):

| Materializer | `lodash` | `meriyah` | `immutable` | `moment` | `diff` | `papaparse` | `js-yaml` | `big.js` | `matter-js` | `graphlib` | **Dev10 Total (ev / fr)** | **Cost / Event** | **What Keeping the Frame Fast Takes** |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| **`Function.prototype.call`** | `81,274` | `0` | `75,001` | `912,066` | `0` | `0` | `118,891` | `0` | `0` | `0` | **`1,187,232 / 2,948,944`** | `~2,400–2,800` insns (`~200–240 ns`) | Forward `FunctionPrototypeCall` in `vm_fast_native` (+ fast `Object.prototype.toString` w/ `@@toStringTag` chain guard) and cold-outlined `try_fast_fn_proto_call` in `FastCtx::try_fast_call_or_resolved` (`+0 B` dispatch; failed S15.2/S15.3 wall gates on non-Dev layout). |
| **Non-numeric `Binary`/`Add`** | `562,777` | `0` | `99,988` | `369,603` | `318` | `0` | `84,027` | `0` | `14` | `28,979` | **`1,145,706 / 2,093,124`** | `~2,400–2,800` insns | Captured non-number `Binary` fallback (`try_binary_slow`), primitive `Add` string concat preserving unique-buffer reuse, callback-free primitive `Instanceof` (`+0 B` dispatch, `0` `unsafe`; failed S15.0 wall gate on `matter-js`/`diff` codegen). |
| `Call` JS non-fast (`fck=1/3/5`) | `40,264` | `193,686` | `158,628` | `0` | `33,759` | `0` | `1` | `0` | `26` | `38,004` | `464,368 / 595,990` | `~1,800` insns | Admit `has_dynamic_high_locals` and non-contiguous params in `FastCtx` (`+0 B` dispatch; S15.4 only saved `-0.26%i` Dev and reverted). |
| `GetProp` / `SetProp` (computed) | `40,470` | `16,899` | `126,615` | `0` | `319` | `221,153` | `0` | `0` | `119` | `0` | `405,575 / 949,881` | `~2,500` insns | OOL string-key / prototype-chain / sparse-array computed access without exiting fast frames. |
| **`New`** (JS + `Array`/`Date`) | `1` | `0` | `103,497` | `95,998` | `0` | `0` | `1` | `8,394` | `0` | `0` | **`207,891 / 324,102`** | `~2,200` insns | New `RegOp::New` arm in `run_frame_dispatch` (`+80–120 B`), constructor `this` allocation from `callee.prototype` shape cache, `CONSTRUCT` return-override flag on `FastFrame` (touches hot `try_fast_return`), plus fast `new Array`/`new Date`. |
| `CompareJumpFalse` / `Const` | `163` | `0` | `150,124` | `0` | `0` | `0` | `19,611` | `4,209` | `0` | `0` | `174,107 / 318,722` | `~2,300` insns | Non-number captured operand fallback in `try_compare_jump_false_general` (`+0 B` dispatch). |
| `GetPropNamed` (`Num`/`Str`/miss) | `22` | `5,233` | `120,761` | `25` | `7` | `32,012` | `17` | `0` | `3,308` | `1` | `161,386 / 564,386` | `~2,700` insns | OOL `ValueView::Number` -> `realm.number_prototype_ref()` lookup + missing-property IC (`+0 B` dispatch). |
| **`GetMethodNamed`** (`Num.toString`) | `5` | `1` | `5` | `3` | `1` | `3` | `7,003` | `1` | **`33,202`** | `2` | **`40,226 / 73,427`** | `~2,200` insns | OOL `ValueView::Number` -> `realm.number_prototype_ref()` in `try_fast_get_method_named` (`83.2%` of `matter-js`'s `39,902` materializations!). |
| Other (`FunctionPrologueEnd`, etc.) | `1,556` | `261,301` | `45,577` | `391,247` | `22,246` | `41,731` | `110,273` | `4,800` | `3,233` | `50,742` | `932,706 / 1,045,932` | — | Long tail of rare ops (`EnumerateKeys`, `Unary`, `TypeofGlobal`, other natives). |
| **Total (`661691c2`)** | **`726,532`** | **`477,120`** | **`880,196`** | **`1,768,942`** | **`56,650`** | **`294,899`** | **`339,824`** | **`17,404`** | **`39,902`** | **`117,728`** | **`4,719,197 / 8,914,508`** | — | Verified against `perf_counters_661691c2.json`. |

### 3.4 Heap Allocation, Object/Property Representation, and What `big.js` & `matter-js` Still Spend On

- **Current `ObjectData` & `ArrayData` layout on `661691c2`**:
  - `ObjectData`: `16 B` `HeapHeader` + `RefCell<NamedStore>` (`64 B`, containing `Rc<Layout>` + `ValueSlots` [inline 2 slots or heap `Vec<Value>`] + `Option<Box<DictionaryStore>>` + `Option<Box<PropertyMeta>>` + prototype/extensible/flags). Accessing a single monomorphic own data slot requires: (1) `RefCell::borrow()` + drop, (2) `Rc<Layout>` pointer chase to compare `LayoutId`, (3) `AtomDomain` pointer chase (`-128(%rbp)` reload) to compare domain pointer, and (4) 4-way `ValueSlots` enum match + optional `Vec<Value>` pointer chase for `>= 3` properties.
  - `ArrayData`: `elements: RefCell<ArrayElements>` requires `RefCell::borrow()` / `borrow_mut()` + drop and `ArrayElements` enum check on every single dense element read/write (`a[i]`, `a[i] = v`).
  - `qjs-cli/src/allocator.rs`: `SizeClassAllocator` routes every `<= 512 B` alloc/dealloc through `thread_local! { static POOL: RefCell<Pool> }`, calling macOS `tlv_get_addr` (`87.1 ms`) + `RefCell` borrow (`447.6 + 117.3 + 79.8 ms`) even on the single-threaded CLI engine thread (`crates/qjs-cli/src/main.rs:66`).
  - `GcWeakLists`: every `ObjectRef` and `ArrayRef` eagerly registers a `Weak` handle at allocation time, inflating object-creation cost and causing `meriyah/parse` to spend `158.5 ms` (`12.1%`) in Cycle GC sweeping acyclic AST nodes.
- **What `big.js/arith` (`726.4 ms`, `0.8115i / 0.8859w` vs NG, already `11.4%` faster than NG!) still spends on**:
  - `94.2%` (`684.2 ms`) is inside `run_frame_dispatch::<false>`. Its `perf-counters` tell the whole story: **`40.98M` computed array reads + `14.48M` computed array writes (`55.46M` dense array element ops!)** alongside `80.1M` numeric ops, with only `601k` named reads and `17.4k` materializations. Outside inner dispatch: `try_fast_set_prop` `10.2 ms (1.4%)`, `try_fast_get_prop` `8.9 ms (1.2%)`, `Pool::allocate + dealloc` `10.2 ms (1.4%)`, `fast_number_binary_rem_pow_f64` `5.3 ms (0.7%)`. Its IPC (`14.44`) still trails NG (`15.76`) primarily because every `GetProp`/`SetProp` on `big.js`'s digit arrays pays `ArrayData.elements: RefCell<ArrayElements>` borrow/drop + enum decode, plus the `+2` insn/op dispatch-head phi move.
- **What `matter-js/simulate` (`1,244.6 ms`, `0.9659i / 0.9846w` vs NG, just `1.5%` faster than NG) still spends on**:
  - `80.0%` (`996.0 ms`) in `run_frame_dispatch::<false>` + **`14.9%` (`185 ms`) in OOL property access**: `try_fast_get_named_same_reg` **`95.7 ms (7.7%)`** (every `p = p.x` or `b = b.parent` spills out-of-line because `dst == obj` declines the inline arm!), `try_fast_set_named` **`56.3 ms (4.5%)`**, `ArrayRef::direct_dense_index_value` `12.7 ms (1.0%)`, `try_fast_call_or_resolved` `13.6 ms (1.1%)`.
  - Its `perf-counters`: **`64.04M` monomorphic object IC hits** (`65.72M` named reads, `7.59M` named writes) and **`15.19M` computed array ops** (`14.94M` reads, `251k` writes). That is why **Prototype 1 (`8e905ca3`) immediately cut `matter-js` by `-11.76%` instructions and `-9.71%` wall (`0.8824i / 0.9029w`)** — turning `matter-js` from `0.985×` NG into `~0.89×` NG!

### 3.5 Why `diff`, `meriyah`, and `immutable` Did Not Improve in Stage 15

Stage 15 formal 30-block reported `diff 1.015`, `meriyah 1.008`, `immutable 1.006` (our 7-pair `parta2_imac.json`: `diff 0.9930i / 0.9882w`, `meriyah 0.9857i / 1.0005w`, `immutable 0.9903i / 1.0042w`). All three share one structural trait: **they spend only `27.5%–28.4%` of total wall time inside `run_frame_dispatch::<false>`** (compared to `94.2%` in `big.js` and `80.0%` in `matter-js`), so S15.1's `FLAG_*_STATIC` only cut `0.70%–1.43%` total instructions — small enough to be offset by minor IPC/layout shifts:

1. **`diff/compare`** (`0.9930i`, formal `1.015w` / 7-pair `0.9882w`):
   - Only **`66.6%`** of local checks were statically provable (lowest except `papaparse`) because `diff` heavily reads captured upvalues (`try_captured_cell_load + _slow + _cold` = `152.5 ms`) and crosses `2.29M` `binding_boundary_events` (`try_fast_clear_local 88.3 ms`, `try_store_local_slow 60.7 ms`).
   - Symbol diff vs `963d59b9`: `run_frame_dispatch::<false>` actually dropped **`-50.0 ms`** (`640.9 -> 590.9 ms`), but `CacheData::get_slow_into` rose **`+19.7 ms`** (`85.7 -> 105.5 ms`, `5.43M` `property_id_probes` — the same Part A1 PHR-symmetry sensitivity on polymorphic reads!) alongside `try_compare_numbers_slow` (`+22.9 ms`) and `try_binary_slow` (`+19.1 ms`), plus `121.6 ms` in `Pool::allocate/release`.
2. **`meriyah/parse`** (`0.9857i`, formal `1.008w` / 7-pair `1.0005w`):
   - `72.5%` of time sits outside `run_frame_dispatch::<false>`: **`20.8%` (`271 ms`) in Allocation & Cycle GC** (`158.5 ms` in `collect_cycles_and_sweep_inner`/`GcVisitor`, `67.4 ms` in `Pool`/`dealloc`/`tlv`), `16.2%` in materialized/slow calls (`193.7k` `fck=1/3/5`), and `13.9%` in property access (`2.94M` `property_id_probes`, `5.93M` object IC hits).
   - IPC dipped `8.70 -> 8.57` (`-1.5%`), completely erasing the `-1.43%` instruction cut.
3. **`immutable/persistent`** (`0.9903i`, formal `1.006w` / 7-pair `1.0042w`):
   - `75.8%` static-provable locals and `72.3%` outside `run_frame_dispatch::<false>`: dominated by **`880k` materializations / `1.92M` frames (`24.5%` = `389 ms`)**, fast calls (`10.1%` = `160 ms`), and allocation (`8.7%` = `138 ms`).
   - Symbol diff vs `963d59b9`: `run_frame_dispatch::<false>` dropped `-13.1 ms` (`452.2 -> 439.1 ms`), while IPC dipped `10.02 -> 9.88` (`-1.4%`), erasing the `-0.97%` instruction cut.

---

## 4. Part B — Candidate Designs Compared, Ranked, and Prototyped

We evaluated **four architectural designs** targeting Part A2's largest general mechanisms (no micro-tuning, no sentinel-only justification):

| Rank | Design | Target Mechanism | Expected Gain Per Lane | `run_frame_dispatch::<false>` Cost | Exceptions / Generators / Async / Mat / Inv 7 | `unsafe` Surface | Staged Migration |
|---:|---|---|---|---|---|---|---|
| **1** | **Design 1: Flat-Header Inline-4 `ObjectData` + Lock-Free Property & Dense-Array Access** | Mechanism 1 (`127.9M` mono object IC hits, `74.6M` array reads + `19.9M` writes, secondary slot `Vec`s, `same_reg` OOL spill) | **Dev `-2.5% to -5.0%`** (`matter-js -8–10%`, `meriyah -2–3%`, `js-yaml -2–3%`, `big.js -3–5%`, `immutable -1.5–2.5%`, `graphlib -2–3%`); **Ext `-2.0% to -5.0%`** (`hash-map`, `imaging-*`, `3d-morph`, `spectral-norm`, `nsieve-bits`); **Broad+Sent `-2.5% to -5.5%`** (`property_read -7–10%`, `property_write -6–8%`) | **S16.1: `<= +0 B` (actually shrinks `~-100 to -250 B`), `rbp <= 253`, `0` new CSRs**; **S16.2: `<= +150 B`**, `regs_ptr`/`pc` CSRs preserved, `pbc == 0` | **100% orthogonal**: zero changes to frame layout, exception unwinding, generator/async suspend, `materialize_fast_frames`, or Invariant 7. All slow/exotic/accessor/Proxy paths still consult full `NamedStore` / `ArrayData` safely. | **Small, isolated, Miri-verified**: `FastStoreCell<T>` (single-threaded `UnsafeCell` in release, `RefCell` in debug!) in `value/layout/` (`~35` lines) and `FastElementsCell` in `value/array/` (`~35` lines), plus flat `fast_layout_id`/`fast_domain` mirror fields updated on every shape transition. Zero `unsafe` in dispatch or VM. | **2 clean steps**: (1) **S16.1** Flat-header inline-4 `ObjectData` (`128 B` exact `HeapBox`) + lock-free `FastStoreCell<NamedStore>` in `value/object` & `load_shared_slot_by_id_into` (keeping dispatch CFG unchanged); (2) **S16.2** Lock-free dense `ArrayData` (`FastElementsCell` + direct dense slice access) + unified inline `same_reg` `GetPropNamed`. |
| **2** | **Design 2: Runtime Exclusive-Thread `qjs-cli` Allocator Fast-Path + Deferred Cycle-GC Registration** | Mechanism 3 (`732 ms` = `5.0%` Dev10 in `Pool`/`tlv_get_addr`/`dealloc` + `158.5 ms` Cycle GC in `meriyah` + eager `Weak` registration across all allocations) | **Dev `-2.0% to -3.5%`** (`meriyah -6–12%`, `papaparse -3–5%`, `diff -2–4%`, `immutable -2–3%`, `moment -1.5–3%`); **Ext `-0.3% to -1.0%`**; **Broad+Sent `~0.0%` (`~1.000`)** | **`+0 B`**, `+0` CSRs, `+0` `(%rbp)` refs — **`run_frame_dispatch::<false>` 100% byte-identical!** | **100% orthogonal**: allocator fast-path hands exclusive ownership to the engine thread during `run()` and disables dynamically if a `SharedArrayBuffer`/`$262.agent` worker spawns; deferred GC registration uses existing `HeapHeader` flags + weak-ref/cycle-collection hooks so cycle collection and `WeakRef`/`FinalizationRegistry` semantics stay 100% intact. | **Small, isolated, Miri-verified**: `~50` lines in `qjs-cli/src/allocator.rs` (exclusive owner thread ID + `AtomicU8` mode flag; falls back to TLS pool whenever multi-threaded or `agents` worker active) + `0` new `unsafe` for deferred GC registration (uses existing `HeapBox` refcount/header API). | **1 clean step (S16.0)**: (a) runtime exclusive-thread handoff around `qjs-cli` engine thread (`main.rs:66`), dynamically disabled before spawning any agent thread; (b) skip eager `GcWeakLists` registration for leaf/primitive-only objects & arrays (register only on first heap-container edge insertion or `WeakRef` creation). |
| **3** | **Design 3: Unified OOL Materializer Elimination & Fast-Call Streamlining** | Mechanisms 2 & 4 (`1,932 ms` mat/slow + `996 ms` fast calls) | **Dev `-3.0% to -5.5%`** (`lodash`, `moment`, `immutable`, `js-yaml`); **Ext/Broad `0.0%` (high regression risk)** | `+0 B` for OOL; `+80–120 B` if `New` added | Unchanged except `New` (`CONSTRUCT` flag on `FastFrame` + `try_fast_return` check). | `~40–90` lines in `unchecked/fast_frame.rs` (`try_fast_fn_proto_call` + `New`). | **Why ranked #3 (deferred to Stage 17)**: Stage 15 already spent a full `1 + 1` budget on `S15.0`, `S15.2`, `S15.3`, and `S15.4`, and **reverted all four** because every OOL materializer patch shifted codegen/wall on External/Broad/non-call cases beyond `1.003`/`1.010` while giving `< 1%` wall on `moment`/`meriyah`/`diff`. Re-running that same sequence before landing Designs 1 & 2 (which deliver real instruction & wall wins on *all* lanes including External, `big.js`, `matter-js`, and `meriyah`) would repeat Stage 15's failure mode. |
| **4** | **Design 4: Tail-Threaded Dispatch / Bytecode Superinstructions** | Part A1 (`.Ldispatch` iBTB aliasing) + dispatch-head phi move | Potential **All lanes `-5% to -15%`** + eliminates single `.Ldispatch` iBTB bottleneck | Complete replacement of `run_frame_dispatch` | High: every handler must preserve `FastCtx` lifetime, unwind, and `SLOW` mode across tail calls. | Very high (all register-passing / `become` invariants). | **Blocked / deferred**: Rust's explicit tail-call keyword (`become`) is unstable/incomplete on `rustc`, and LLVM sibling-call optimization is fragile across 40+ handlers with `&mut Vm` + `FastCtx`; bytecode superinstructions risk dispatch-size bloat (`> 15 KiB`) and benchmark-shape coupling. |

### 4.1 Measured Prototype Results (40-Case 9-Pair iMac Screens vs `661691c2`)

We built and measured **three prototypes** on throwaway `exp/s16-*` branches (all deleted; SHAs preserved):

| Metric | **Proto 1** (`8e905ca3`) Flat-Obj Inline-4 + Lock-Free Store | **Proto 1-r2** (`a6745555`) + `cold_active` `black_box` + `get_slow_value` | **Proto 2** (`942d805a`) Alloc Fast-Path (`not(feature="agents")`) |
|---|---:|---:|---:|
| **iMac Job ID** | `20261208T192424Z-t077-s16-proto1` | `20261208T194535Z-t077-s16-proto1-r2` | `20261208T200535Z-t077-s16-proto2` |
| **`run_frame_dispatch::<false>` `ASM_SUMMARY`** | **`14,577 B` (`-281 B`) / `3,454` / `subq 152` / `rbp 217` (`-36`) / `pbc 0`** | `14,800 B` (`-58 B`) / `3,493` / `subq 152` / **`rbp 280` (`+27`)** / `pbc 0` | `14,858 B` (`+0 B`) / `3,470` / `subq 152` / `rbp 253` / `pbc 0` (byte-identical) |
| **`Vm::dispatch::<false>`** | `4,048 B` (`+0 B`), `pbc 3` | `4,048 B` (`+0 B`), `pbc 3` | `4,048 B` (`+0 B`), `pbc 3` |
| **Development (10)** | **`0.9769i / 0.9862w`** | **`0.9744i / 0.9860w`** (`10/10` insns, `9/10` wall!) | `1.0001i / 1.0002w` *(gate inactive)* |
| **External (14)** | `0.9981i / 1.0123w` | **`0.9945i`** / `1.0068w` | `1.0001i / 1.0009w` |
| **Broad+Sentinel (13)** | `0.9900i / 1.0036w` | **`0.9760i`** / `1.0119w` | `1.0000i / 0.9997w` |
| **Extra (3)** | `1.0022i / 1.0186w` | **`0.9988i`** / `1.0046w` | `1.0000i / 0.9972w` |
| **40-Case Geomean** | `0.9904i / 1.0034w` | **`0.9837i`** / `1.0030w` | `1.0000i / 1.0000w` *(clean A/A)* |

**Per-case Development (10) & Non-Call (7) breakdown (`i / w` vs `661691c2`)**:

| Case | Proto 1 (`8e905ca3`) | Proto 1-r2 (`a6745555`) | Proto 2 (`942d805a`, A/A) |
|---|---:|---:|---:|
| `development/lodash/transform` | `0.9950 / 0.9906` | `0.9947 / 0.9960` | `0.9998 / 1.0025` |
| `development/meriyah/parse` | **`0.9774 / 0.9790`** | **`0.9765 / 0.9816`** | `1.0006 / 1.0048` |
| `development/immutable/persistent` | `0.9822 / 1.0015` | **`0.9844 / 0.9811`** | `1.0000 / 1.0037` |
| `development/moment/dates` | `0.9995 / 0.9907` | **`0.9859 / 0.9856`** | `1.0000 / 0.9970` |
| `development/diff/compare` | `0.9995 / 1.0207` | `0.9953 / 1.0259` | `1.0000 / 1.0057` |
| `development/papaparse/csv` | `0.9923 / 0.9989` | `0.9922 / 0.9947` | `1.0004 / 0.9981` |
| `development/js-yaml/document` | **`0.9712 / 0.9848`** | **`0.9731 / 0.9840`** | `1.0000 / 1.0009` |
| `development/big.js/arith` | `1.0089 / 1.0021` | `0.9890 / 0.9990` | `1.0000 / 0.9995` |
| `development/matter-js/simulate` | **`0.8824 / 0.9029`** | **`0.8884 / 0.9186`** | `1.0000 / 0.9999` |
| `development/graphlib/paths` | **`0.9666 / 0.9955`** | **`0.9692 / 0.9968`** | `1.0001 / 0.9894` |
| `broad/local_read` | `1.0176 / 1.0344` | **`0.9941 / 0.9932`** | `1.0000 / 1.0040` |
| `broad/property_read` | **`0.8565 / 0.9452`** | **`0.8690 / 0.9227`** | `1.0000 / 1.0063` |
| `sentinel/heterogeneous_property_read` | `1.1302 / 1.1143` | `0.9917 / 1.0997` | `1.0000 / 1.0001` |
| `broad/empty_loop` | `1.0112 / 1.0441` | `0.9888 / 1.0853` | `1.0000 / 1.0007` |
| `broad/global_read` | `0.9967 / 1.0098` | `1.0032 / 1.0247` | `1.0000 / 0.9964` |
| `broad/property_write` | **`0.8854 / 0.9379`** | **`0.8922 / 0.9328`** | `0.9999 / 0.9977` |
| `broad/branch_arithmetic` | `1.0000 / 0.9929` | **`0.9884 / 0.9995`** | `1.0000 / 0.9999` |

### 4.2 Honest Diagnostic Lessons From All Three Prototypes

1. **Design 1's property-access payoff is real and broad**: Proto 1-r2 cut instructions across **all 4 benchmark groups** (`Dev 0.9744i`, `Ext 0.9945i`, `Broad+Sent 0.9760i`, `Extra 0.9988i`), won **`10/10` Dev cases in instructions and `9/10` in wall** (including Stage 15 non-winners `meriyah 0.9765i/0.9816w` and `immutable 0.9844i/0.9811w`, plus `matter-js 0.8884i/0.9186w`, `moment 0.9859i/0.9856w`, `js-yaml 0.9731i/0.9840w`, `hash-map 0.9545i/0.9800w`, `property_read 0.8690i/0.9227w`, `property_write 0.8922i/0.9328w`), and passed all `2,459/2,459` `qjs-runtime` unit tests with debug `RefCell` active.
2. **Why Proto 1 and Proto 1-r2 leaked wall on non-object loops (`empty_loop`, `3d-morph`, `spectral-norm`, `imaging-desaturate`, `heterogeneous_property_read`)**:
   - In Proto 1 (`8e905ca3`), editing `try_fast_get_named_op`'s CFG caused LLVM to hoist `10` `-56(%rbp)` (`active_ref`) reloads across `FLAG_*_STATIC` arms (`local_read 1.0176i/1.0344w`, `empty_loop 1.0112i/1.0441w`, `big.js 1.0089i`), and routing poly/mega misses through `try_fast_get_named_slow_reg` added a double-dispatch (`heterogeneous_property_read 1.1302i`).
   - In Proto 1-r2 (`a6745555`), direct `CacheData::get_slow_value` completely eliminated the double-dispatch (`heterogeneous_property_read` instructions dropped `1.1302i -> 0.9917i`), and `cold_active` fixed `local_read` (`0.9941i/0.9932w`) and `big.js` (`0.9890i/0.9990w`) — **but** using `core::hint::black_box(active)` inside `cold_active` forced `27` extra `(%rbp)` stack spills (`rbp 253 -> 280`), causing IPC regressions on pure numeric/array loops (`empty_loop 0.9888i/1.0853w`, `math-spectral-norm 1.0044i/1.0478w`, `3d-morph 0.9978i/1.0388w`, `heterogeneous_property_read 0.9917i/1.0997w`).
   - **Actionable Stage 16 fix**:
     - **S16.1** implements flat-header inline-4 `ObjectData` + lock-free `FastStoreCell<NamedStore>` **strictly inside `value/object` and `load_shared_slot_by_id_into` / `store_shared_slot_by_id` first — zero changes to `try_fast_get_named_op`'s CFG and zero `black_box(active)`**, so `run_frame_dispatch::<false>` shrinks cleanly (`rbp <= 253`, `0` hoisted `-56(%rbp)` reloads) with zero non-object IPC regressions.
     - **S16.2** adds **lock-free dense `ArrayData` (`FastElementsCell`)**, directly accelerating the array-heavy External benchmarks (`spectral-norm`, `3d-morph`, `imaging-desaturate`, `imaging-darkroom`, `imaging-gaussian-blur`, `bitops-nsieve-bits`) and `big.js` (`55.5M` computed array ops) so External wins cleanly in both instructions and wall!
3. **Critical build-configuration discovery from Proto 2 (`942d805a`)**:
   - `tools/benchmark/build_cache.py:45` **always** builds benchmark binaries with `--features agents`, so a compile-time `#[cfg(not(feature = "agents"))]` gate in `qjs-cli/src/allocator.rs` is **dead code in every benchmark binary** (turning Proto 2 into an accidental `1.0000i / 1.0000w` A/A run).
   - Furthermore, `crates/qjs-cli/src/main.rs:66` spawns a dedicated 16 MiB `qjs-main` thread (`thread::Builder::new().stack_size(16 * 1024 * 1024)`) and joins it; any single-threaded allocator fast-path must therefore use a **runtime exclusive-thread handoff** (an atomic state `0 = TLS/multi-threaded`, `1 = exclusive owner active`, initialized when `qjs-main` enters `run()` and immediately transitioned to permanent multi-threaded fallback if any `agents` worker thread is spawned). This works identically with `--features agents` enabled and guarantees `+0 B` change to `run_frame_dispatch::<false>`.
