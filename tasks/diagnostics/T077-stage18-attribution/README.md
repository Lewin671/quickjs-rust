# T077 Execution-Core Stage 18 — Fresh Attribution (`35c690bd`)

- **Frozen base**: `35c690bd1b8d09419c824f43db3fa23118e7175c` (`main` after Stage 17 merge `105e8f25` and the dispatch-span bookkeeping fix `35c690bd`; Stage 17 86-case cross-layout vs `b4aaa565`: external `0.9927i / 0.9927w`, development `0.9829i / 0.9842w`, broad `0.9999i / 1.0025w`, sentinel `0.9997i / 1.0026w`, portfolio `0.9942i / 0.9952w`, held-out `0.9945w / 0.9911i`, `9/9` pass).
- **Measurement scope (strictly non-timed, local, zero iMac jobs, zero held-out access)**:
  1. Isolated `x86_64-apple-darwin` ASM-only baseline (`git archive 35c690bd`, exact `tools/benchmark/build_cache.py:43-58` `cgu=16` recipe plus `cgu=1` control) measured on **local `aarch64-apple-darwin` cross-compiling `x86_64-apple-darwin` (`rustc 1.95.0 / LLVM 22.1.2`)**.
  2. Complete 86-case local `--features agents,perf-counters` sweep (`86/86` OK, 147 counters/case: Dev10 + Ext45 + Broad25 + Sentinel6).
  3. Complete 86-case local `--features agents,alloc-counters` sweep (`86/86` OK, 7 counters/case).
  4. Provenance-verified throwaway `/tmp` probe on `35c690bd` measuring exact `HeapRc<T>` vs `SizeClassAllocator` size-class breakdown, `JsString` length distribution, exact `slow_inst.op` fast-frame materialization causes, `try_fast_call_or_resolved` bailout flags, `prepare_full_frame_into_storage` call counts, and `moment/dates` monomorphic IC overwrite causes.
  5. Directional local `aarch64` macOS `sample` leaf-stack check on Dev10 (`35c690bd`; directional only, never substituted for `x86_64` timing).
  6. Machine-readable data: [summary.json](summary.json).

---

## 1. ASM-Only Baseline at `35c690bd` (Exact `build_cache.py:43-58` Recipe)

Every span below is measured on **local `aarch64-apple-darwin` host cross-compiling `x86_64-apple-darwin` (`rustc 1.95.0 / LLVM 22.1.2`)** from clean `git archive 35c690bd`. Both **exact code bytes** (excluding trailing `nop`/`int3` alignment padding) and **16-byte-padded symbol span** (`next_sym - start` under `-Cllvm-args=-align-all-functions=4`) are reported so local and iMac span bookkeeping stay reconcilable (`run_frame_dispatch::<false>`: `14,856 B` non-pad / `14,858 B` iMac symbol size / `14,864 B = 929 × 16` padded span).

| Symbol | `cgu=16` (`insns` / exact B / padded B) | `cgu=16` `subq` / `rbp` / `pbc` | `cgu=1` (`insns` / exact B / padded B) | `cgu=1` `subq` / `rbp` / `pbc` |
| --- | ---: | :---: | ---: | :---: |
| `run_frame_dispatch::<false>` | `3,466` / `14,856` / `14,864` | `152` / `253` / `0` | `3,469` / `14,872` / `14,880` | `152` / **`230`** / `0` |
| `run_frame_dispatch::<true>` | `3,586` / `15,232` / `15,232` | `120` / `236` / `1` | `3,566` / `15,220` / `15,232` | `120` / **`198`** / `1` |
| `Vm::dispatch::<false>` | `959` / `4,048` / `4,048` | `376` / `227` / `3` | `975` / `4,380` / `4,384` | `376` / **`169`** / `3` |
| `inline_data::try_binary_slow` | `1,137` / `4,808` / `4,816` | `72` / `80` / `3` | `1,137` / `4,808` / `4,816` | `72` / `80` / `3` |
| `prepare_full_frame_into_storage` | `3,731` / `17,084` / `17,088` | `616` / `747` / `41` | `3,850` / `17,904` / `17,904` | `648` / `745` / `41` |
| `can_use_direct_mutable_full_upvalues` | `66` / `209` / `224` | `None` / `1` / `0` | `66` / `209` / `224` | `None` / `1` / `0` |
| `SizeClassAllocator::alloc` | `56` / `198` / `208` | `16` / `3` / `0` | `56` / `198` / `208` | `16` / `3` / `0` |
| `SizeClassAllocator::dealloc` | `51` / `191` / `192` | `None` / `10` / `0` | `51` / `191` / `192` | `None` / `10` / `0` |
| `FastCtx::try_fast_call_or_resolved` | `434` / `1,935` / `1,936` | `184` / `121` / `0` | `434` / `1,935` / `1,936` | `184` / `121` / `0` |
| `FastCtx::try_fast_call_local` | `404` / `1,653` / `1,664` | `120` / `60` / `0` | `404` / `1,653` / `1,664` | `120` / `60` / `0` |
| `FastCtx::try_fast_return` | `190` / `646` / `656` | `40` / `14` / `0` | `190` / `646` / `656` | `40` / `14` / `0` |
| `Vm::try_fast_return_to_caller` | `642` / `2,914` / `2,928` | `184` / `92` / `10` | `642` / `2,914` / `2,928` | `184` / `92` / `10` |
| `CacheData::get_slow_into` | `486` / `1,936` / `1,936` | `None` / `0` / `0` | `408` / `1,560` / `1,568` | `None` / `0` / `0` |
| `ObjectLiteralShape::linked_layout` | `406` / `1,708` / `1,712` | `280` / `64` / `0` | `379` / `1,524` / `1,536` | `120` / `43` / `0` |
| `try_fast_global_op` | `2,776` / `12,224` / `12,224` | `120` / `253` / `19` | `2,776` / `12,224` / `12,224` | `120` / `253` / `19` |
| `typed_array_is_out_of_bounds` | `142` / `453` / `464` | `None` / `0` / `0` | `142` / `453` / `464` | `None` / `0` / `0` |

Release build cost at `35c690bd` (local cross-compile): `cgu=16` `52.95 s` (`6.0 MB` binary) vs `cgu=1` `72.0 s` (`5.7 MB` binary, `+19 s` / `+36%`). Under `cgu=1`, `run_frame_dispatch::<false>` also drops `-23` `(%rbp)` spills (`253 -> 230`) and `Vm::dispatch::<false>` drops `-58` spills (`227 -> 169`).

---

## 2. Testing the Three Carry-Forward Hypotheses on `35c690bd`

### 2.1 Hypothesis 1 — S17.3 Single-Threaded Hot Slab in `qjs-runtime` (**Reach Ceiling Only `29.72%`!**)

Total Dev10 `SizeClassAllocator` volume on `35c690bd` is **`33,651,050` block allocations** vs `33,710,895` on `b4aaa565` (`0.9982×`; only `diff/compare` dropped by `-59,850` from S17.4-r1). The `3.79%` mean Dev10 active CPU allocator cost (`b4aaa565` `x86_64` `sample`; directional `35c690bd` `aarch64` `sample` confirms `_tlv_get_addr` + `Pool::with(allocate)` alone at `2.50%` before `release`/wrappers) therefore still holds on `35c690bd`.

However, exact type- and size-class attribution across Dev10 (`33,651,061` total `block_allocs` in the probe run) exposes a **hard reach ceiling** for a library-level `HeapRc<T>` slab:

| Allocation Bucket | Dev10 Count | Share of All `block_allocs` | `HeapBox<T>` Size |
| --- | ---: | ---: | ---: |
| **All 8 `HeapRc<T>` types combined** | **`10,001,950`** | **`29.72%`** | `48–208 B` |
| — `HeapRc<String>` (`StringData`) | `4,928,458` | `14.65%` | `72 B` (`c4(80)`) |
| — `HeapRc<Object>` (`ObjectData`) | `3,252,742` | `9.67%` | `104 B` (`c6(112)`) |
| — `HeapRc<Function>` (`FunctionData`) | `931,497` | `2.77%` | `208 B` (`c10(224)`) |
| — `HeapRc<Array>` (`ArrayData`) | `889,243` | `2.64%` | `72 B` (`c4(80)`) |
| — `Map` / `Set` / `Proxy` / `BigInt` | `10` | `0.00%` | `48–128 B` |
| **Non-`HeapRc` `std` backing buffers (`Vec`/`Box`/`Rc`/etc.)** | **`23,649,111`** | **`70.28%`** | — |
| — `c1(32 B)` class | `7,875,864` | `23.40%` | — |
| — `c0(16 B)` class | `7,146,290` | `21.24%` | — |
| — `c3(64 B)` + `c2(48 B)` classes | `4,505,364` | `13.39%` | — |

**Conclusion**:
1. A library-level `HeapRc<T>` slab inside `qjs-runtime` can reach at most **`29.72% × 3.79% = ~1.13%` gross Dev10 CPU** (`~0.5%–0.8%` realistic net after slab freelist/TLS bookkeeping), while introducing new `unsafe` code, Miri strict-provenance + tree-borrows qualification, ASan, Cycle-GC sweep integration, and RSS risk.
2. Meanwhile, **`44.64%` (`15.02M`) of all Dev10 allocations are `<= 32 B` `std` backing buffers**, and **`StringData::from_storage` (`4,928,455` calls in Dev10) allocates a separate `Vec<u8>` buffer on every non-empty string even though `96.9%` (`~4.65M`!) are Latin-1 `<= 22 B`** (`len 0`: `106,922` / `2.17%`; `len 1..=8`: `3,798,589` / `77.07%`; `len 9..=16`: `779,299` / `15.81%`; `len 17..=24`: `101,135` / `2.05%`; `wide`: `492` / `0.01%`). Inlining short Latin-1 strings (`<= 22 B`) inside `UnitStorage` (`24 B`, zero struct growth, **zero `unsafe`**, **lower RSS**) eliminates **`~4.65M` allocations + `~4.65M` frees** (`13.9%` of all Dev10 allocations — `25.5%` in `diff/compare`!) with none of the `unsafe` slab risk. **S17.3 (`unsafe` `HeapRc` slab) is deferred; `JsString` inline-SSO replaces it in Stage 18.**

### 2.2 Hypothesis 2 — `DIRECT_MUTABLE_UPVALUES` Split Out of `prepare_full_frame_into_storage` (**FALSIFIED**)

Measured exact call counts of `prepare_full_frame_into_storage` on `35c690bd`:
- **Dev10 total**: **`555,956` calls** (`59,850` `DIRECT_MUTABLE_UPVALUES`, `36,050` `READONLY_UPVALUES`, `460,056` other) out of `29,298,761` ordinary call attempts (`1.90%` of calls): `immutable 237,619`, `moment 98,625`, `diff 72,286` (`59,850` `direct_mut`), `graphlib 53,561`, `lodash 41,145`, `js-yaml 39,294`, `meriyah 13,003`, `matter-js 358`, `papaparse 62`, `big.js 3`.
- **`external/jetstream3-js-subset/hash-map`**: **exactly `2` calls** (and `cdjs`: `18,039`; `raytrace`: `181`; `gaussian-blur`: `3`). This proves `hash-map`'s `1.0013i` in Stage 17 S17.4-r1 was `codegen-units=16` CGU drift inside the `1.0069` band, **not** `prepare_full_frame_into_storage` growing `+194` instructions.
- At `0.64%` Dev10 CPU (`b4aaa565`), trimming `~5%` of `prepare_full_frame_into_storage` has a `<= 0.03%` Dev10 ceiling. **Hypothesis 2 is falsified and dropped.**

### 2.3 Hypothesis 3 — `codegen-units=1` Recipe Migration (Full Cost Stated Plainly)

- **Benefit**: Proven in Stage 17 §8.11 (`771` / `693` non-TA changed symbols under `cgu=16` -> `61` / `13` non-TA direct-caller symbols under `cgu=1`), eliminating pre-link CGU-collision instruction drift (the root cause of the `1.0069` `fat16` instruction band) while also trimming `-23` spills in `run_frame_dispatch::<false>` and `-58` spills in `Vm::dispatch::<false>` on `35c690bd`.
- **Mandatory cost (`docs/performance-workflow.md:162`)**:
  1. `+19 s` (`+36%`) release build time per build (`72 s` vs `53 s` locally).
  2. Full fresh **A/A calibration** on the iMac (30-block formal A/A + development A2 + held-out A2 + 6-layout panels across all 86 + 9 cases = multiple hours of serialized iMac time) and a **new policy artifact version** (`imac-x86_64-rust1.95-fat1-layout-v1.json`).
  3. **Hard comparability break**: no Stage ≤ 17 figure remains comparable once `build_cache.py` switches; requires a fresh `35c690bd` vs QuickJS-NG baseline under `cgu=1` to bridge cumulative NG ratios.
- **`tools/benchmark/build_cache.py` is untouched.** Stage 18's proposal presents `cgu=1` as an explicit lead-gated infrastructure choice (`S18.0` before runtime work vs dedicated post-Stage-18 infra milestone).

---

## 3. What the Three Hypotheses Missed — Fresh `35c690bd` 86-Case Discovery

On `35c690bd`, Dev10 still executes **`4,719,197` fast-frame materialization events** (`8,914,508` materialized frames) and Ext45 executes **`1,947,626` materializations** (`cdjs 862k`, `raytrace 717k`, `hash-map 180k`, `pbkdf2 82k`). Directional `35c690bd` `aarch64` `sample` confirms outer-dispatch bounce + materialization (`Vm::dispatch::<false>` `4.63%`, `try_fast_return_to_caller` `2.33%`, `materialize_fast_frames` `0.44%` = **`7.40%` Dev10 CPU**, matching `7.14%` on `x86_64` `b4aaa565`) remains the #1 non-dispatch bucket, dominating the **four slowest Dev10 benchmarks** (`immutable 1.73×`, `meriyah 1.71×`, `lodash 1.61×`, `moment 1.47×`).

### 3.1 Exact `slow_inst.op` Breakdown of All `4,719,197` Dev10 Materializations

| Exiting `slow_inst.op` | Dev10 Events | Share | Primary Cases & Exact Root Cause |
| --- | ---: | ---: | --- |
| `CallResolved` | **`1,441,217`** | **`30.54%`** | **`1,369,587` native** (`FunctionPrototypeCall = 1,187,232` [86.7%!]: `moment 912k`, `js-yaml 119k`, `lodash 81k`, `immutable 75k`; `RegExpPrototypeExec 52k`, `DateUtc 48k`, `StringPrototypeReplace 43k`, `ToUpperCase 14k`) + `71,630` JS. Plus Ext45 **`cdjs`**: **`596,718` `StringPrototypeLocaleCompare`**, **`pbkdf2`**: `65,558` `ArrayPrototypeConcat`. |
| `Binary` | **`990,092`** | **`20.98%`** | **`Binary::StrictNe = 562,517`** (`lodash 562.5k`), **`Binary::Instanceof = 326,600`** (`moment 326.4k`), **`Binary::StrictEq = 99,989`** (`immutable 100.0k`). |
| `GetProp` | `405,574` | `8.59%` | `papaparse 221k`, `immutable 127k`, `lodash 40k`, `meriyah 17k` (+ Ext `hash-map 90k`). |
| `Call` | `392,737` | `8.32%` | `meriyah 194k`, `immutable 159k`, `lodash 40k`. |
| `New` | `207,891` | `4.41%` | `immutable 103k`, `moment 96k`, `big.js 8.4k` (+ Ext **`raytrace 717k`**, **`cdjs 198k`**, **`hash-map 90k`** = **`1.21M`** total!). |
| `CompareJumpFalse` | `173,947` | `3.69%` | **`StrictNe = 150,926`** (`immutable 150.0k`), **`StrictEq = 23,021`** (`js-yaml 19.6k`, `big.js 3.3k`). |
| `FunctionPrologueEnd` | `168,818` | `3.58%` | **`meriyah 167,700`** (`35.1%` of all `meriyah` materializations!). |
| `GetPropNamed` | `158,105` | `3.35%` | `immutable 121k`, `papaparse 32k`. |
| `Add` | `155,614` | `3.30%` | `js-yaml 84k`, `graphlib 28k` (string concat). |
| `EnumerateKeys` | `146,691` | `3.11%` | `moment 144k`. |
| `Unary` / `TypeofGlobal` / `CallGlobal` / `SetPropNamed` | `396,841` | `8.41%` | `moment` (`TypeofGlobal 113k`, `Unary 72k`), `meriyah` (`SetPropNamed 79k`), `graphlib` (`CallGlobal 48k`), `js-yaml` (`CallGlobal 31k`). |

### 3.2 Exact `try_fast_call_or_resolved` Bailout Causes (`969,197` Dev10 Fallbacks)

`99.999%` (`969,191 / 969,197`) are JS functions lacking `FAST_CALL_IN_DISPATCH`:
- **`0x05` (`FAST_CALL_SLOPPY_DIRECT`)**: **`403,396` (`41.6%`)** — `meriyah 245,718`, `moment 143,999`, `js-yaml 6,097`, `diff 3,359`, `big.js 2,399`. Excluded solely because `tpl.has_sloppy_global_fallback == true`.
- **`0x01` (`FAST_CALL_INELIGIBLE`)**: `383,388` (`39.6%`) — `immutable 208,635`, `graphlib 51,396`, `diff 48,087`, `lodash 40,761`, `js-yaml 19,618`.
- **`0x03` (`DIRECT_MUTABLE_UPVALUES` without `IN_DISPATCH`)**: **`140,590` (`14.5%`)** — **`meriyah 139,102`**, `diff 1,488`.
- **`0x00` (`FAST_CALL_UNKNOWN`)**: `41,817` (`4.3%`) — `lodash 40,158` (newly created closures called once before `fast_call_kind` is populated!).

### 3.3 `moment/dates` Monomorphic IC Thrash (`1,368,060` Mono Misses)

In `moment/dates`, `ic_misses_mono_site` fires **`1,368,060` times** (`99.97%` of all Dev10 mono IC misses!), with `1,295,986` hitting `named_property_cache.rs:739` (`data_value_slow`) on ordinary objects (`named_kind == Some(0)`) while stuck in `Entries::Mono(_)`. `Entries::record` overwrites `Entries::Mono` **`719,980` times** strictly via `!old.version.is_alive()` (`stale_ver = 719,980`, `same_guard = 0`, `stale_chain = 0`): ephemeral objects with non-shared `Version`s die between iterations so `Entries::Mono` keeps thrashing instead of stabilizing. Recorded for focused Stage 19 follow-up.

---

## 4. Binding Policy Audit (`imac-x86_64-rust1.95-fat16-layout-v6.json`)

Direct inspection of `benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v6.json` clarifies two details from the Stage 18 opening brief:
- **Per-case `instruction_band`**: `1.0069` for **84 of 86** cases, **`1.0121`** for `external/kraken-1.1/audio-beat-detection`, and **`1.0163`** for `external/sunspider-1.0/regexp-dna` (note `tools/benchmark/layout_rule.py:56` applies `max(1.01, policy_band)` in automated panels).
- **Per-case `wall_band`**: range **`1.0501` (`broad/array_allocation`) to `1.1132` (`broad/global_read`)**.
- **Lane wall ceilings**: `broad 1.0168`, `sentinel 1.0187`, `development 1.0093`, `external 1.0058`, `held-out 1.0187`, `portfolio 1.0068`.
