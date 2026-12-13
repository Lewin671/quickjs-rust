# T082 Stage Iter + Stage T0a Regression Attribution (J1)

- **Job**: `20261213T044153Z-t082-tax-j1` (iMac x86_64, v7 `fat1` recipe, exit `0`, **zero disturbance** — 45 light samples below threshold).
- **Revisions**: `BASE = 65018e9b812b4df669a3cf77dca428017779a910` vs `CAND = 4b376ddf75afa6f1e2d28f50a37cf59d0facd41c` vs pinned `quickjs-ng` (`f7830186`).
- **Evidence**: `outputs/imac-bench/20261213T044153Z-t082-tax-j1/out/` (`dev-vs-ng`, `external-vs-ng`, `dev-screen-symbols40.json`, `x86_sample_attribution.json`, preserved `bins/{BASE.qjs,CAND.qjs,qjs.ng}`).

## 1. Headline Verdict

The slowdown suspected in R9's noisy 5-pair screen is **confirmed on a clean 30-block zero-disturbance iMac run** and violates the campaign's overall-first bar on the development lane:

- **Dev11 wall geomean (`CAND/BASE`)**: **`1.0423x`** (`+4.23%`; Dev10 excl. `d3-delaunay`: **`1.0486x`**). **10 / 11** development cases regressed with narrow, healthy 95% CIs; 3 cases exceed `1.05x` (`immutable 1.1002x`, `big.js 1.0937x`, `moment 1.0609x`).
- **Dev11 retired instructions geomean (`CAND/BASE`, 5-pair screen)**: **`1.0157x`** (`+1.57%`; Dev10: **`1.0195x`**), led by `immutable` **`1.0603x`** (`+6.03%`).
- **Dev11 vs QuickJS-NG**: **`1.2536x`** wall geomean (Dev10: **`1.2211x`**); `immutable` widened to **`1.8675x`**, `d3-delaunay` **`1.6304x`**, `lodash` **`1.5981x`**, `meriyah` **`1.5814x`**, `moment` **`1.4734x`**.
- **External 45 (15 blocks)**: overall geomean **`0.9819x` BASE / `0.8436x` NG** (pulled down by `bitops-bitwise-and 0.399x`, `3d-morph 0.631x`, `math-partial-sums 0.806x`), but **18 / 45** unrelated external cases regressed `> 1.02x` (up to `1.0486x`).

---

## 2. Development 11 Cases (`CAND/BASE` and `CAND/NG`)

Wall ratios are 30-block `workers-4` medians (all 11 `healthy`). Instruction ratios are 5-pair natural-layout screen medians (`dev-screen-symbols40.json`).

| Case | `CAND/BASE` Wall (95% CI) | `CAND/BASE` Insns | `CAND/NG` Wall (95% CI) |
| --- | ---: | ---: | ---: |
| `development/immutable/persistent` | **1.1002x** [1.083, 1.108] | **1.0603x** | 1.8675x [1.854, 1.889] |
| `development/big.js/arith` | **1.0937x** [1.090, 1.099] | 1.0077x | 0.8868x [0.882, 0.890] |
| `development/moment/dates` | **1.0609x** [1.056, 1.063] | **1.0249x** | 1.4734x [1.456, 1.482] |
| `development/matter-js/simulate` | **1.0478x** [1.045, 1.051] | 1.0224x | 0.9690x [0.966, 0.972] |
| `development/js-yaml/document` | **1.0421x** [1.029, 1.055] | 1.0162x | 1.1741x [1.155, 1.179] |
| `development/graphlib/paths` | **1.0396x** [1.031, 1.043] | 1.0198x | 1.1321x [1.119, 1.139] |
| `development/diff/compare` | **1.0371x** [1.031, 1.047] | 0.9986x | 0.9249x [0.917, 0.938] |
| `development/lodash/transform` | **1.0232x** [1.019, 1.032] | 1.0139x | 1.5981x [1.592, 1.604] |
| `development/meriyah/parse` | **1.0231x** [1.011, 1.036] | 1.0143x | 1.5814x [1.574, 1.604] |
| `development/papaparse/csv` | **1.0212x** [1.016, 1.031] | 1.0185x | 1.0037x [0.996, 1.009] |
| `development/d3-delaunay/tessellate` | 0.9815x [0.978, 0.986] | 0.9784x | 1.6304x [1.624, 1.638] |
| **Dev11 Geomean** | **1.0423x** | **1.0157x** | **1.2536x** |
| **Dev10 Geomean (excl. d3-delaunay)** | **1.0486x** | **1.0195x** | **1.2211x** |

---

## 3. External 45 Cases with `CAND/BASE > 1.02` (18 / 45, 15 blocks)

Suite geomeans (`CAND/BASE` / `CAND/NG`): JetStream-3 subset `1.028x` / `0.956x`; Kraken 1.1 `1.016x` / `0.690x`; SunSpider 1.0 `0.956x` / `0.918x`.

| Case | `CAND/BASE` Wall (95% CI) | `CAND/NG` Wall |
| --- | ---: | ---: |
| `jetstream3-js-subset/hash-map` | **1.0486x** [1.044, 1.057] | 1.4186x |
| `sunspider-1.0/access-fannkuch` | **1.0486x** [1.039, 1.052] | 0.5331x |
| `sunspider-1.0/string-validate-input` | **1.0479x** [1.030, 1.056] | 1.1633x |
| `jetstream3-js-subset/raytrace-public-class-fields` | **1.0464x** [1.038, 1.058] | 0.7122x |
| `kraken-1.1/stanford-crypto-pbkdf2` | **1.0446x** [1.039, 1.051] | 0.8550x |
| `sunspider-1.0/bitops-bits-in-byte` | **1.0421x** [1.036, 1.053] | 1.2039x |
| `sunspider-1.0/date-format-xparb` | **1.0389x** [1.022, 1.049] | 1.1662x |
| `sunspider-1.0/bitops-3bit-bits-in-byte` | **1.0369x** [1.016, 1.042] | 1.5091x |
| `kraken-1.1/stanford-crypto-ccm` | **1.0344x** [1.023, 1.044] | 0.8090x |
| `kraken-1.1/stanford-crypto-sha256-iterative` | **1.0331x** [1.027, 1.035] | 0.9167x |
| `sunspider-1.0/string-tagcloud` | **1.0318x** [1.022, 1.049] | 0.5724x |
| `sunspider-1.0/string-fasta` | **1.0316x** [1.021, 1.045] | 0.4508x |
| `kraken-1.1/stanford-crypto-aes` | **1.0299x** [1.020, 1.036] | 0.9420x |
| `sunspider-1.0/access-binary-trees` | **1.0291x** [1.027, 1.043] | 0.8868x |
| `kraken-1.1/imaging-desaturate` | **1.0287x** [1.017, 1.032] | 0.6103x |
| `sunspider-1.0/string-unpack-code` | **1.0283x** [0.992, 1.045] | 0.3891x |
| `sunspider-1.0/crypto-aes` | **1.0272x** [1.017, 1.031] | 0.6687x |
| `jetstream3-js-subset/cdjs` | **1.0270x** [1.011, 1.035] | 0.8827x |

---

## 4. macOS `sample` Hotspot Deltas (x86_64, `BASE` vs `CAND`, Top 5 `+` / `-` per Case)

Symbols are normalized across `BASE.qjs`/`CAND.qjs` binary names and crate disambiguator hashes. Note that `materialize_fast_frames` moved module (`unchecked::fast_frame::materialize_fast_frames` → `unchecked::materialize::materialize_fast_frames`) and `try_fast_global_op` was split into a 32 B trampoline calling `global::try_fast_global_op_unpromoted`.

### `development/immutable/persistent` (BASE 4,533 vs CAND 5,033 samples, 4 reps; `+11.0%` raw samples)
- **Top +**:
  1. `+1.59%` (`0 → 80`, moved from `fast_frame::materialize_fast_frames` `56 → 0`; net **`56 → 80`, `+43%`**): `vm::unchecked::materialize::materialize_fast_frames`
  2. `+1.57%` (`0 → 79`, split from `try_fast_global_op` `66 → 0`; net **`66 → 79`, `+20%`**): `vm::inline_data::global::try_fast_global_op_unpromoted`
  3. `+0.68%` (`0 → 34`): `frame_pool::put_cold`
  4. `+0.64%` (`0 → 32`): `core::str::pattern::is_contained_in`
  5. `+0.60%` (`0 → 30`): `function::value::new_user_compiled_inner`
- **Top -**:
  1. `-1.46%` (`66 → 0`, renamed/split): `vm::inline_data::try_fast_global_op`
  2. `-1.32%` (`28.33% / 1,284 → 27.00% / 1,359`; raw **`+5.8%`**): `vm::dispatch::run_frame_dispatch<false>`
  3. `-1.24%` (`56 → 0`, moved): `vm::unchecked::fast_frame::materialize_fast_frames`
  4. `-0.64%` (`76 → 52`): `FastCtx::push_owned_borrowed_args_frame`
  5. `-0.64%` (`211 → 202`): `FastCtx::try_fast_call_or_resolved`

### `development/big.js/arith` (BASE 1,995 vs CAND 2,195 samples, 4 reps; `+10.0%` raw samples)
- **Top +**:
  1. `+1.14%` (`91.98% / 1,835 → 93.12% / 2,044`; raw **`+11.4%`**): `vm::dispatch::run_frame_dispatch<false>`
  2. `+0.59%` (`21 → 36`): `vm::inline_props::try_fast_set_prop`
  3. `+0.27%` (`0 → 6`): `vm::inline_data::try_compare_jump_false_general`
  4. `+0.23%` (`0 → 5`): `Vm::try_fast_return_to_caller`
  5. `+0.23%` (`0 → 5`): `vm::inline_props::try_fast_get_index<false>`
- **Top -**:
  1. `-0.41%` (`29 → 23`): `vm_props::fast_number_binary_rem_pow_f64`
  2. `-0.38%` (`13 → 6`): `allocator::Pool::with::allocate`
  3. `-0.37%` (`12 → 5`): `_platform_memmove$VARIANT$Haswell`
  4. `-0.35%` (`7 → 0`): `array::has_hole`
  5. `-0.25%` (`5 → 0`): `SetValZST::insert`

### `development/moment/dates` (BASE 12,770 vs CAND 13,509 samples, 4 reps; `+5.8%` raw samples)
- **Top +**:
  1. `+2.07%` (`0 → 279`, split from `try_fast_global_op` `288 → 0`): `vm::inline_data::global::try_fast_global_op_unpromoted`
  2. `+0.82%` (`0 → 111`, moved from `fast_frame::materialize_fast_frames` `99 → 0`; net `+12%`): `vm::unchecked::materialize::materialize_fast_frames`
  3. `+0.59%` (`2.23% / 285 → 2.82% / 381`; raw **`+33.7%`**): `vm::inline_data::try_captured_cell_load`
  4. `+0.53%` (`0 → 71`, split from `try_inline_general_op`): `vm::inline_data::try_inline_general_op_other`
  5. `+0.44%` (`0 → 59`): `repr::packed::view`
- **Top -**:
  1. `-2.26%` (`288 → 0`, split): `vm::inline_data::try_fast_global_op`
  2. `-0.91%` (`22.80% / 2,912 → 21.89% / 2,957`): `vm::dispatch::run_frame_dispatch<false>`
  3. `-0.78%` (`99 → 0`, moved): `vm::unchecked::fast_frame::materialize_fast_frames`
  4. `-0.47%` (`619 → 591`): `Vm::dispatch<false>`
  5. `-0.41%` (`52 → 0`): `NameHasher::contains_key`

### `development/js-yaml/document` (BASE 3,289 vs CAND 3,429 samples, 4 reps; `+4.3%` raw samples)
- **Top +**:
  1. `+0.90%` (`0 → 31`): `vm::promoted_globals::try_promote_ro_upvalues_slice`
  2. `+0.82%` (`0 → 28`, vs `try_fast_global_op` `21 → 0`; net `+33%`): `vm::inline_data::global::try_fast_global_op_unpromoted`
  3. `+0.67%` (`0 → 23`): `named_property_cache::get_function_into`
  4. `+0.61%` (`72 → 96`; raw **`+33%`**): `FastCtx::try_fast_return`
  5. `+0.50%` (`139 → 162`): `vm::inline_props::try_fast_get_method_named`
- **Top -**:
  1. `-0.64%` (`26 → 5`): `layout::storage::probe`
  2. `-0.64%` (`21 → 0`, split): `vm::inline_data::try_fast_global_op`
  3. `-0.52%` (`67 → 52`): `NameHasher::get`
  4. `-0.51%` (`36 → 20`): `vm::inline_data::try_compare_jump_false_general`
  5. `-0.46%` (`15 → 0`): `Vm::eval_assign_local_op`

### `development/matter-js/simulate` (BASE 3,888 vs CAND 4,049 samples, 4 reps; `+4.1%` raw samples)
- **Top +**:
  1. `+1.11%` (`0 → 45`): `core::str::pattern::is_contained_in`
  2. `+0.86%` (`0 → 35`, vs `try_fast_global_op` `14 → 0`; net `+150%`): `vm::inline_data::global::try_fast_global_op_unpromoted`
  3. `+0.56%` (`175 → 205`): `vm::inline_props::try_fast_set_named<false>`
  4. `+0.41%` (`6 → 23`): `allocator::Pool::with::allocate`
  5. `+0.38%` (`15 → 31`; raw **`+107%`**): `FastCtx::try_fast_return`
- **Top -**:
  1. `-3.31%` (`80.02% / 3,111 → 76.71% / 3,106`): `vm::dispatch::run_frame_dispatch<false>`
  2. `-0.55%` (`26 → 5`): `vm::inline_props::try_fast_get_index<false>`
  3. `-0.36%` (`14 → 0`, split): `vm::inline_data::try_fast_global_op`
  4. `-0.15%` (`6 → 0`): `array::sort::sorted_array_values`
  5. `-0.13%` (`5 → 0`): `reg_lower::verify_and_lower`

### `external/jetstream3-js-subset/hash-map` (BASE 1,260 vs CAND 1,320 samples, 4 reps; `+4.8%` raw samples)
- **Top +**:
  1. `+0.92%` (`17 → 30`): `allocator::Pool::with::allocate`
  2. `+0.89%` (`69 → 84`; raw **`+22%`**): `FastCtx::try_fast_return`
  3. `+0.83%` (`0 → 11`): `Vm::get_named_prop_of_value_result`
  4. `+0.83%` (`0 → 11`): `_platform_memmove$VARIANT$Haswell`
  5. `+0.63%` (`14 → 23`): `vm::inline_props::try_fast_get_named_same_reg`
- **Top -**:
  1. `-1.03%` (`13 → 0`): `Vm::op_get_prop`
  2. `-0.87%` (`11 → 0`): `Object::from_ready_named`
  3. `-0.83%` (`48.17% / 607 → 47.35% / 625`): `vm::dispatch::run_frame_dispatch<false>`
  4. `-0.63%` (`28 → 21`): `vm::inline_props::try_fast_set_named_this`
  5. `-0.60%` (`18 → 11`): `Vm::op_get_prop_named`

### `external/jetstream3-js-subset/raytrace-public-class-fields` (BASE 1,504 vs CAND 1,565 samples, 4 reps; `+4.1%` raw samples)
- **Top +**:
  1. `+2.06%` (`32.31% / 486 → 34.38% / 538`; raw **`+10.7%`**): `vm::dispatch::run_frame_dispatch<false>`
  2. `+1.24%` (`14 → 34`): `_platform_memmove$VARIANT$Haswell`
  3. `+1.21%` (`0 → 19`, moved from `fast_frame::materialize_fast_frames` `18 → 0`): `vm::unchecked::materialize::materialize_fast_frames`
  4. `+0.89%` (`0 → 14`): `tlv_get_addr`
  5. `+0.84%` (`20 → 34`): `vm::inline_props::try_fast_set_named<false>`
- **Top -**:
  1. `-1.20%` (`18 → 0`, moved): `vm::unchecked::fast_frame::materialize_fast_frames`
  2. `-0.83%` (`75 → 65`): `call::install`
  3. `-0.69%` (`21 → 11`): `construction::direct_instance_receiver`
  4. `-0.66%` (`10 → 0`): `object::construction::with_constructor_layout`
  5. `-0.66%` (`31 → 22`): `layout::slots::defer_children`

### `external/kraken-1.1/stanford-crypto-pbkdf2` (BASE 3,159 vs CAND 3,300 samples, 4 reps; `+4.5%` raw samples)
- **Top +**:
  1. `+0.52%` (`91.42% / 2,888 → 91.94% / 3,034`; raw **`+5.1%`**): `vm::dispatch::run_frame_dispatch<false>`
  2. `+0.42%` (`22 → 37`): `vm::inline_props::try_fast_get_method_named`
  3. `+0.41%` (`31 → 46`): `conversion::to_uint32_number_slow`
  4. `+0.33%` (`0 → 11`): `array::try_overwrite_dense_index`
  5. `+0.21%` (`0 → 7`): `symbol::well_known_symbol`
- **Top -**:
  1. `-0.50%` (`35 → 20`): `Vm::try_fast_return_to_caller`
  2. `-0.47%` (`15 → 0`): `atom::find_symbol`
  3. `-0.30%` (`17 → 8`): `Vm::dispatch<false>`
  4. `-0.19%` (`6 → 0`): `Vm::try_zero_copy_general_native_call`
  5. `-0.16%` (`5 → 0`): `array::sequence::concat_array_item`

### `external/sunspider-1.0/access-fannkuch`
- Captured `0` CPU samples across 30 reps (~36 ms/run exited before `sample` attached); wall regression is **`1.0486x`**.

---

## 5. Symbol Size Changes (Top 15 + Key Dispatch Symbols)

From `tools.benchmark.screen --symbols 40` (408 symbols changed total):

| Base B | Cand B | Delta B | Symbol |
| ---: | ---: | ---: | --- |
| 0 | 57,904 | +57,904 | `Bytecode::build_from_ops` (re-mangled closure instance; paired with `-57,280` below, net `+624`) |
| 57,280 | 0 | -57,280 | `Bytecode::build_from_ops` (previous mangling) |
| 64,544 | 77,216 | **+12,672** | `reg_lower::operand_resolve::lower_with_operand_resolution` |
| 12,064 | 0 | -12,064 | `vm::inline_data::try_fast_global_op` (split into 32 B trampoline + `global::*`) |
| 8,704 | 0 | -8,704 | `reg_lower::single_op::lower_single_op.specialized.2` |
| 4,096 | 12,288 | +8,192 | `__mh_execute_header` |
| 0 | 5,744 | **+5,744** | `vm::inline_data::try_binary_miss_cold` |
| 0 | 5,440 | **+5,440** | `Vm::try_promote_clean_global_slots` |
| 0 | 4,064 | **+4,064** | `vm::inline_data::global::try_fast_global_op_unpromoted` |
| 0 | 3,856 | **+3,856** | `vm::inline_data::global::try_binary_global_promoted` |
| 0 | 3,840 | **+3,840** | `Vm::finish_segment_promotion_slow` |
| 0 | 3,696 | **+3,696** | `vm::inline_data::global::try_binary_global_op` |
| 0 | 3,552 | **+3,552** | `FastCtx::try_fast_call_...` |
| 0 | 3,536 | **+3,536** | `vm::inline_data::global::try_binary_global_inplace` |
| 0 | 3,392 | **+3,392** | `vm_iter_fast::try_fast_get_iterator` |

Key hot-path `objdump` comparison (`BASE.qjs` vs `CAND.qjs`):
- `Vm::dispatch::<false>`: `4,384 B → 5,072 B` (**`+688 B`**, `subq 376 → 392`, `(%rbp) 169 → 203`, `callq 23 → 34`).
- `run_frame_dispatch::<false>`: `13,952 B → 13,808 B` (`subq 152 → 152`, `(%rbp) 191 → 196` **`+5` spills**, address shifted `0x10040a070 → 0x100417120`).
- `try_captured_cell_load`: `304 B → 928 B` (**`3.05x` size**, `subq 0 → 24`, `callq 4 → 7`).
- `FastCtx::try_fast_return`: `640 B → 736 B` (**`+96 B`**, `callq 6 → 7`).
- `try_inline_general_op`: `832 B` → `48 B` trampoline + `1,104 B` `try_inline_general_op_other`.
- `try_fast_global_op`: `12,064 B` → `32 B` trampoline + `4,064 B` `try_fast_global_op_unpromoted` + `2,752 B` `try_fast_global_op_promoted`.

---

## 6. Mechanism Diagnosis

The regression is **not** a single-benchmark artifact; it is the combination of **two common-cause regressions** introduced by Stage T0a (R5–R9) and Stage Iter (`6273f5fd`) on top of an already register-saturated x86_64 dispatch core:

1. **Real retired-instruction & call-overhead tax (`Dev10 +1.95%` insns; `immutable +6.03%`, `moment +2.49%`, `matter-js +2.24%`, `graphlib +1.98%`, `js-yaml +1.62%`) — driven by Stage T0a segment-promotion & helper-splitting overhead on ordinary unpromoted code**:
   - **Segment-scoped promotion hooks (`PROMOTED_RO_UPVALUES` + `CLEAN_GLOBAL_SCRIPT`)** added `try_enter_segment_promotion` / `finish_segment_promotion` to `Vm::dispatch::<false>` (`+688 B`, `+11` calls) and demotion checks to `FastCtx::try_fast_return` (`640 → 736 B`, directly hotter in `js-yaml +33%`, `hash-map +22%`, `matter-js +107%`). In `js-yaml`, `try_promote_ro_upvalues_slice` directly appears as the #1 hotspot increase (`+0.90%`). In `immutable`, extra segment/materialization churn drove `materialize_fast_frames` (`+43%` raw samples) and `+6.03%` retired instructions.
   - **Bloated/chained out-of-line hot helpers**: `try_captured_cell_load` tripled (`304 → 928 B`, `subq 0 → 24`, hitting `moment/dates` `+33.7%` raw samples); `try_fast_global_op` became a 32 B trampoline forwarding to `try_fast_global_op_unpromoted` (hitting `immutable +20%`, `js-yaml +33%`, `matter-js +150%`); and `try_inline_general_op` became a 48 B trampoline + `try_inline_general_op_other` (hitting `moment` `0 → 71` samples).
   - **Compile-time lowering growth**: `lower_with_operand_resolution` grew `+12.7 KB` (`+19.6%`), adding parse/compile cost to whole-process scripts.
2. **x86_64 IPC / spill / code-layout amplification (`Dev10 +1.95%` insns → `+4.86%` wall; `big.js +0.77%` insns → `+9.37%` wall; `diff -0.14%` insns → `+3.71%` wall; `pbkdf2 +4.46%` wall)**:
   - `run_frame_dispatch::<false>` gained `+5` `(%rbp)` spills (`191 → 196`) while `.text` shifted ~53 KB (`0x10040a070 → 0x100417120`). Tight dispatch-dominated loops (`big.js` 93.1% in dispatch, `pbkdf2` 91.9% in dispatch, `raytrace-public-class-fields` 34.4% in dispatch) show `+5%` to `+11.4%` raw sample increases inside `run_frame_dispatch::<false>` despite near-flat retired instructions.
   - Whether `big.js`/`diff`/`pbkdf2`'s wall jump is primarily the `+5` spills + extra `PROMOTED_GLOBALS`/`REFERENCE_HOOKS` flag tests in `dispatch.rs`, or code-layout sensitivity on top of them, requires multi-offset screening (or isolating R5–R9 commits) once the planner decides the remediation scope.


---

## 7. J2 Per-Commit Instruction & x86_64 ASM Attribution (`65018e9b..4b376ddf`)

- **Job**: `20261213T052834Z-t082-tax-j2` (iMac x86_64, v7 `fat1` recipe, exit `0`, zero disturbance — 95 light samples below threshold).
- **Evidence**: `outputs/imac-bench/20261213T052834Z-t082-tax-j2/out/per-commit.json` (all 9 binaries built/reused with verified SHA-256; 3-rep median retired instructions across 38 cases).
- **Log-delta share on Dev10 (`65018e9b → 4b376ddf`, total `1.01971x`)**:
  - **Stage T0a R4–R9 (`3ffa9c77..4b376ddf`)**: **`71.35%`** (`1.00561x → 1.01971x`).
  - **Stage Iter (`7bfb7ce4..6273f5fd`)**: **`28.65%`** (`1.00000x → 1.00561x`; note on `Ext18`, Stage Iter alone accounts for `+0.84%` while R4–R9 net is `-0.03%`).
- **Primary mechanism confirmed**: R8's backoff (`f6464242`) alone reclaimed **`-1.98%`** on Dev10 (`1.0401x → 1.0196x`), proving the dominant cost is **repeated promotion-attempt / flush work on unbenefited frames** introduced in R6 (`+1.65%`) and R7 (`+0.91%`), compounded by R4's `try_captured_cell_load` bloat (`304 → 1,088 B`, `subq 0 → 24`), R5's `immutable`/`matter-js` hit, R7's trampoline/return hops (`try_fast_return 640 → 736 B`), and Iter-1/2's dispatch register-pressure & `try_inline_general_op` overhead.

### 7.1 Per-Commit Step & Cumulative Instruction Ratios (vs `65018e9b`)

| Commit | Description | Step Dev10 | Cum Dev10 | Cum Dev11 | Cum Ext18 | `top_level_fn` | `global_read` | `captured_write` | `iter4` |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `65018e9b` | base (`d3-delaunay`) | 1.0000 | 1.0000 | 1.0000 | 1.0000 | 1.000 | 1.000 | 1.000 | 1.000 |
| `7bfb7ce4` | Iter-1 in-dispatch iter/spread | 1.0027 | 1.0027 | 0.9999 | 1.0039 | 1.003 | 1.006 | 1.004 | **0.099** |
| `6273f5fd` | Iter-2 merge `IteratorStep` + gen | 1.0029 | 1.0056 | 1.0029 | 1.0084 | 1.003 | 1.006 | 1.005 | **0.084** |
| `3ffa9c77` | T0a-R4 `CachedNumber` + `REF_HOOKS` | 1.0039 | 1.0095 | 1.0068 | 1.0086 | 0.745 | 0.923 | 1.027 | 0.085 |
| `64091f44` | T0a-R5 `CLEAN_GLOBAL` + dispatch | 1.0045 | 1.0140 | 1.0106 | 1.0049 | 0.646 | 0.796 | **0.781** | 0.082 |
| `d4dd8ed6` | T0a-R6 promote clean globals | **1.0165** | 1.0308 | 1.0259 | 1.0103 | **0.344** | 0.736 | 0.786 | 0.080 |
| `2adf147d` | T0a-R7 RO-upvalue + trampoline | **1.0091** | 1.0401 | 1.0356 | 1.0268 | 0.638 | **0.458** | 0.775 | 0.079 |
| `f6464242` | T0a-R8 backoff + adaptive RO | **0.9802** | 1.0196 | 1.0158 | 1.0080 | 0.357 | 0.458 | 0.764 | 0.079 |
| `4b376ddf` | T0a-R9 sloppy `extra_slots` | 1.0001 | 1.0197 | 1.0159 | 1.0081 | 0.357 | 0.458 | 0.764 | 0.079 |

### 7.2 Per-Case Dev11 Instruction Milestones (vs `65018e9b`)

| Case | Iter-2 (`6273f5fd`) | R4 (`3ffa9c77`) | R5 (`64091f44`) | R6 (`d4dd8ed6`) | R7 (`2adf147d`) | R8 (`f6464242`) | R9 (`4b376ddf`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `development/lodash/transform` | 1.0081 | 1.0074 | 1.0066 | 1.0151 | 1.0704 | 1.0148 | 1.0147 |
| `development/meriyah/parse` | 1.0040 | 1.0080 | 1.0061 | 1.0187 | 1.0556 | 1.0153 | 1.0156 |
| `development/immutable/persistent` | 1.0044 | 1.0213 | **1.0505** | 1.0711 | 1.0914 | **1.0600** | **1.0603** |
| `development/moment/dates` | 1.0030 | 1.0152 | 1.0153 | **1.0793** | 1.0450 | 1.0250 | 1.0250 |
| `development/diff/compare` | 0.9972 | 0.9973 | 0.9985 | 1.0033 | 1.0032 | 0.9985 | 0.9986 |
| `development/papaparse/csv` | 1.0080 | 1.0101 | 1.0104 | 1.0316 | 1.0197 | 1.0177 | 1.0180 |
| `development/js-yaml/document` | 1.0036 | 1.0020 | 1.0042 | 1.0165 | 1.0551 | 1.0162 | 1.0163 |
| `development/big.js/arith` | 1.0136 | 1.0134 | 1.0094 | 1.0137 | 1.0083 | 1.0076 | 1.0076 |
| `development/matter-js/simulate` | 1.0098 | 1.0099 | **1.0264** | 1.0244 | 1.0279 | 1.0224 | 1.0224 |
| `development/graphlib/paths` | 1.0045 | 1.0109 | 1.0139 | 1.0368 | 1.0283 | 1.0196 | 1.0197 |
| `development/d3-delaunay/tessellate` | 0.9762 | 0.9797 | 0.9774 | 0.9785 | 0.9914 | 0.9781 | 0.9782 |

### 7.3 x86_64 ASM Progression Across Commits

| Commit | `run_frame_dispatch::<false>` (B / `subq` / `(%rbp)` / `callq`) | `Vm::dispatch::<false>` (B / `subq` / `(%rbp)` / `callq`) | `try_captured_cell_load` (B / `subq`) | `FastCtx::try_fast_return` (B / `callq`) |
| --- | --- | --- | --- | --- |
| `65018e9b` | 13,952 / 152 / 191 / 87 | 4,384 / 376 / 169 / 23 | 304 / 0 | 640 / 6 |
| `7bfb7ce4` | 14,080 / 152 / 181 / 86 | 4,640 / 376 / 174 / 28 | 304 / 0 | 640 / 6 |
| `6273f5fd` | 14,032 / **168** / **216** / 100 | 4,736 / 360 / 177 / 27 | 304 / 0 | 640 / 6 |
| `3ffa9c77` | 14,048 / 168 / 220 / 104 | 4,784 / 376 / 187 / 27 | **1,088 / 24** | 640 / 6 |
| `64091f44` | 13,856 / 152 / 191 / 110 | 4,768 / 376 / 182 / 28 | 928 / 24 | 640 / 6 |
| `d4dd8ed6` | 13,840 / 152 / 192 / 105 | **5,040 / 504 / 202 / 32** | 928 / 24 | 640 / 6 |
| `2adf147d` | 13,808 / 152 / **196** / 93 | **5,376 / 504 / 234 / 33** | 928 / 24 | **736 / 7** |
| `f6464242` | 13,808 / 152 / 196 / 93 | 5,072 / 392 / 203 / 34 | 928 / 24 | 736 / 7 |
| `4b376ddf` | 13,808 / 152 / 196 / 93 | 5,072 / 392 / 203 / 34 | 928 / 24 | 736 / 7 |

---

## 8. Q1 Formal 30-Block `workers-4` Confirmation (`65018e9b → 00b4a03b`)

- **Jobs**:
  - `20261213T070509Z-t082-q1-00b4a03b` (`perf-compare --base 65018e9b --candidate 00b4a03b --blocks 30 --workers 4`, exit `0`, zero disturbance; candidate binary SHA-256 `8a51ebfabde25c161159aa686779b130b16b29cd2f6b02ad219da47e7be539cd`, imprecise cases: `broad/array_allocation`).
  - `20261213T081733Z-t082-decision-prep` (iMac non-timing job): generated `q1-queue.json` (`cfa0719e281cd066825038641fec090c1e4cbea1e7c12f22dfd624bfcc0c12ce`) and `q0-queue.json` (`8a7aa1adc21ba8bfabbee6d9f5e7e06e234280bd2cf835a3b7f01c80bbffb801`, byte-identical to local Q0 queue) plus verified `tools.benchmark.profile` receipts on exact cached Q0/Q1 candidate binaries.
- **Formal 30-block lane geomeans (`00b4a03b` vs `65018e9b`, confirming J1 to `< 0.05%`)**:
  - **Development 11**: **`1.0426x`** vs base / `1.2539x` vs NG (**Dev10 excl. `d3-delaunay`**: **`1.0489x`** / `1.2215x` NG; 10/11 regressed with narrow healthy 95% CIs: `immutable 1.0987x`, `big.js 1.0906x`, `moment 1.0569x`, `diff 1.0497x`, `matter-js 1.0459x`, `js-yaml 1.0398x`, `graphlib 1.0329x`, `lodash 1.0289x`, `papaparse 1.0246x`, `meriyah 1.0234x`; `d3-delaunay 0.9816x`).
  - **External 45**: `0.9803x` vs base / `0.8440x` vs NG (`18/45` cases `> 1.02x`; JetStream `1.024x`, Kraken `1.016x`, SunSpider `0.954x`).
  - **Broad 25**: `0.9023x` vs base / `0.6409x` vs NG (`top_level_function_call 0.2832x` / `0.8590x` NG, `global_read 0.4372x` / `0.6411x` NG, `captured_write 0.7325x` / `0.9323x` NG).
  - **Sentinel 6**: `0.9911x` vs base / `0.9555x` vs NG.
  - **All 87**: `0.9654x` vs base / `0.8269x` vs NG.
- **Tooling pitfall recorded**: `performance-decision.sh`'s raw-replay check requires bit-exact floating-point equality (`rebuilt == report`). Replaying an iMac x86_64 (Python 3.13) bundle on arm64 macOS (Python 3.15) can fail by 1 ULP in `libm` (observed on Q1 `broad/array_dynamic_read` `confidence_interval.upper`: `...828` vs `...829`). All `performance-decision.sh` commands (`queue`, `validate-unit`, `decide`) must run on the iMac that produced the bundle (via non-timing queued jobs).

---

## 9. `t082-tax-fix` Formal Policy v8 Promotion (`65018e9b → 9b51fcae`, Retained)

- **Unit**: `tasks/performance-units/t082-tax-fix.json` (schema 3, `leaf`, `mode: queue`, base `65018e9b`, Q0 queue `8a7aa1ad...`, Policy v8 `639016da...`, combined formal adjudication of Stage Iter + Stage T0a + `t082-tax-fix` R1–R3, includes T084 `1b4bf41b`, excludes Stage D1).
- **Authoritative iMac Policy v8 evidence (all zero disturbance)**:
  - **R3 x86_64 instruction & ASM screen** (`20261213T113913Z-t082-tax-fix-r3-screen`): Dev10 insns **`0.9971x`** (Dev11 **`0.9950x`**), Ext18 insns **`0.9980x`**, Iter4 insns **`0.0791x`**; `run_frame_dispatch::<false>` **`13,600 B`** (`-352 B` vs BASE, `code=12,852 B`, `to_retq=12,654 B`, `rbp=191`), `Vm::dispatch::<false>` **`2,832 B`**, `try_captured_cell_load` **`304 B / subq 0`**.
  - **K=6 Layout Panel** (`20261213T120212Z-t082-taxfix-v8-panel`): `passed: True`, `failures: []`. Targets (6-layout agg): `top_level_function_call` **`0.2848x`**, `global_read` **`0.4418x`**, `captured_write` **`0.6999x`**. **K=6 Dev11 lane ratios**: `[1.0010, 0.9952, 0.9982, 0.9975, 1.0072, 0.9980]` (**6-layout geomean `0.9995x`**, 4/6 layouts `< 1.000x`, all well below v8 ceiling `1.0120x`).
  - **30-Block `workers-4` Formal** (`20261213T125355Z-t082-taxfix-v8-formal`) + **Continuation** (`20261213T133610Z-t082-taxfix-v8-cont` for `sentinel/polymorphic_call_site`):
    - **Ext45**: **`0.9648x`** vs base / **`0.8293x`** vs NG.
    - **Broad25**: **`0.8869x`** vs base / **`0.6291x`** vs NG (`top_level_function_call` **`0.8398x` NG**, `global_read` **`0.6386x` NG**, `captured_write` **`0.9188x` NG** — all 3 `< 1.0x` NG).
    - **Sentinel6**: **`0.9691x`** vs base / **`0.9374x`** vs NG.
    - **All87**: **`0.9465x`** vs base / **`0.8098x`** vs NG.
    - **Dev11 (single natural layout 0)**: **`1.0015x`** vs base (down from Q1 `1.0426x`: repaid 96.5% of single-layout wall regression and >100% of instruction regression; 10 non-`big.js` Dev cases geomean **`0.9970x`**).
  - **30-Pair Held-Out** (`20261213T125356Z-t082-taxfix-v8-heldout`): **`0.9062x`** (`-9.4%`, 9/9 `pass`, 0 events).
  - **Test262 Coverage** (CI run `49112033106`): **42,672 / 42,672**, `actionable_gap: 0`.
  - **Official Decision** (`20261213T134205Z-t082-taxfix-v8-decide`, iMac native): **`decision = "retained"`**, `reasons: []`, SHA-256 `90518dac792529cd4d3b64f7b4ba8bf093d60a124eefd0fbd523b2f2fdbef93c`.
- **Ruling & residual**: Recovery obligation is **paid** (K=6 Dev11 `0.9995x`, Dev11 insns `0.9950x`, Ext45 `0.9648x`, All87 `0.9465x`, Held-out `0.9062x`, `decide == retained`). Residual to watch in Stage B: `development/big.js/arith` (`1.0474x` natural / `1.0084–1.0526x` across K=6 layouts on `1.0065x` insns — layout-sensitive, already `0.8443x` NG).
