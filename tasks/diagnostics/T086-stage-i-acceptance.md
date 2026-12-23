# T086 Stage I performance acceptance record

## Verdict

- **`decide --mode promotion` verdict**: **`retained`** (exit 0 with
  `--require-retained`; receipt `stage-i-decision.json` sha256
  `80108a514189cda1600e06553ec3332d99f078a560a071e9261b2b075d0f2a55`,
  `decision_readiness.status: ready_for_unit_gates`, `reasons: []`,
  `layout_verdict.label: pass`, `failures: []`, `missing: []`, `events: {}`).
- **Predeclared target (`development/lodash/transform <= 0.95`)**: **PASS** —
  `0.9337x` (`[0.9307, 0.9371]` 95% CI; `[0.9283, 0.9379]` 97.5% two-look CI)
  formal, `0.9276x` natural, `0.9339x` K=6 target aggregate, `0.9388x` K=6
  instructions; flipped below QuickJS-NG (`1.0529x -> 0.9904x` NG, raising
  development `< 1.00x` NG from `9/13` to **`10/13`**).
- **Pre-measurement override explanation**: `development/lodash/transform` was
  predeclared in [T086](../archive/T086-modern-call-paths.md) before any v9 case was
  timed. In the `f8798c4f` Policy v9 queue (`e0e9cd9b…`), `lodash/transform`
  ranked `#4` in development (`1.0529x` QuickJS-NG, behind `#1 jsonata/transform`
  at `1.9037x`, `#2 zod/validate` at `1.3220x`, and `#3 immutable/persistent` at
  `1.1842x`), while the exact-binary `f8798c4f` macOS `sample` profile (`561`
  samples, receipt `12374d73…`) showed `380/561` (`67.74%`) inside
  `array_prototype_sort -> sorted_array_values` and `375/561` (`66.84%`) in
  `eval_shared_stack_direct_leaf_pair`. The plan declared `"mode": "override"`
  solely for rank `#4 > 1`, keeping the predeclared target, `0.95` ceiling,
  Policy v9, and all gates unchanged.
- **Overall gates, controls, RSS, and correctness**: all four overall gates
  pass (`development` `0.9957x` `[0.9941, 0.9973]`, `external` `0.9989x`
  `[0.9978, 0.9999]`, `portfolio` `1.0010x` `[1.0002, 1.0017]` formal /
  `0.9994x` K=6, `held-out` `0.9962x` `[0.9947, 0.9990]` with
  `held-out/ramda/pipeline` `0.9511x` wall / `0.9426x` instructions); `89/89`
  selection cases and `10/10` held-out cases pass with `0` events and `0`
  persistent regressions (one formal precision continuation on
  `sentinel/heterogeneous_property_read` resolved cleanly at `1.0024x`
  `[1.0009, 1.0036]` over 240 blocks); peak RSS passes (`13/13 <= 1.10`,
  development geomean `1.005098 <= 1.05`); Test262 passes with zero gaps
  (`42,672/42,672`).

## Identity and frozen bindings

| Artifact | Value / SHA-256 |
| --- | --- |
| Branch | `agent/t086-stage-i/claude` |
| Base revision (`main`) | `f8798c4f370f4326a3cd6ebd81a18707b4297030` (binary `39a88bad84a554e9fd429f2358f73a26e92784bb66bb727f01dfb950f7b7e3b8`) |
| Candidate code commit | `421914083c6f9bef52c860696c052f0e2bdce918` |
| Measured candidate commit (plan freeze; identical `crates/`) | `eae6d8a24cf49cb885653163d7a75c60e4b495b9` (binary `ca71260a36a78f15402d0d401afb236a1afb760a7cc5a559aa577be99d5f0baa`) |
| QuickJS-NG reference | `f7830186043e4488f2998759d60a514faf07cbc9` (binary `919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40`) |
| Frozen unit plan | [tasks/performance-units/t086-stage-i.json](../performance-units/t086-stage-i.json) (`2e6fd24d3457475a5268b3eeb58447b135ec3a0137286ae5a6efdb48c4fb06b0`) |
| Layout policy | [imac-x86_64-rust1.95-fat1-layout-v9.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v9.json) (`33c12b8511a3ab33bd3a173d7f29a5420a1a238a567d78d931781408d3e84e55`) |
| Base formal bundle | `20261223T025102Z-t086-main-f8798c4f-v9-formal` |
| Opportunity queue (`schema 4`) | `e0e9cd9b00c921b4fbcdb955052dfd2522565015b737d65bdc83b1fd83f10c51` |
| Profile receipt (`lodash/transform`) | `12374d7374a5487247f9774df04ac691b3ac209569610a1daa35f7abc77457c8` (`profile.txt` `cd648a8c…`, `workload.js` `991439c4…`) |
| Formal summary (`summary.json`) | `b623bfc7bb008c3d97aa5f95b474de11986b1a9eef3d8c4fb5d6f58c74850b64` |
| Formal continuation (`sentinel/heterogeneous_property_read`) | `45283c7a9d33db6a862cbeb9df8ac14843c75422b4ad2927382cf0e52f275000` (`stage0-attempt0` `72e89b3a…`, `power.json` `4a851e76…`) |
| K=6 panel (`complete.json` / `panel.json` / `verdict.json`) | `a2489a9af1a62aaa22f4377ce0fce752c69e3fab178f5bfbb79fd514ea58ae81` / `07d46ba5…` / `4fb0ef32a503bc2cf53e0d07a3d3437ca874bf6cfa65f606545d8b778b5a8307` |
| Held-out 30-pair (`panel.json`) | `7ad6ffc9ed371f06b0e665c9e8829c9b013174e1414e2dbc8bee3508fe17f50e` |
| Test262 burndown (`burndown-eae6d8a2.json`) | `795e146fd3c4b26fc82ae2d3f5e1d87700fe07cd6c1b358fcbd3f2b97c552d58` (CI `51237643048`, Coverage `51240499475`) |
| RSS (`verdict.json` / `rss.json`) | `229fa565ce60f844e282b3d58a87fa34eab8e136cb2a71f96602059bd65ce643` / `f660c45b151720085b6cfb045c75aef5e32274d7ba349efad5f8dd8bb50e5ece` |
| Promotion decision (`stage-i-decision.json`) | `80108a514189cda1600e06553ec3332d99f078a560a071e9261b2b075d0f2a55` |
| Call attribution (`attribution.json`) | `002aee23140de89897500464d0328410460d711276aae9f25e02dc9ab9446725` (`qjs.rust` `3c66930d…`) |

## Job ledger (iMac, serialized one job at a time)

Every queued `command.sh` matched the local script byte count before waiting.
Build/source directories created by jobs were removed on completion; all
binaries and JSON evidence remain intact (`17 GiB` free on `/System/Volumes/Data`).
Zero jobs were disturbed and zero retries were needed.

| Step | Job ID | Bytes | Exit | Elapsed | Disturbance | Outcome |
| --- | --- | ---: | ---: | ---: | --- | --- |
| Base formal (`f8798c4f`) | `20261223T025102Z-t086-main-f8798c4f-v9-formal` | 184 | 0 | 1,840 s | 1 light, 0 heavy | Clean 30-block v9 baseline for `main` `f8798c4f` (`39a88bad…`) |
| Queue + profile | `20261223T032330Z-t086-stage-i-queue-profile` | 7,988 | 0 | 42 s | 0 samples | Queue `e0e9cd9b…` (`lodash` #4 dev `1.0529x` NG); profile `12374d73…` (`561` samples, `67.74%` sort / `66.84%` `eval_shared_stack_direct_leaf_pair`) |
| Plan validation | `20261223T032640Z-t086-stage-i-validate` | 446 | 0 | 0 s | no-timing | `validate-unit` `valid` (`override` mode) |
| K=6 panel | `20261223T032727Z-t086-stage-i-v9-panel` | 1,424 | 0 | 3,139 s | 2 light, 0 heavy | **`pass`**: `89/89` cases `pass`, `0` events, target `lodash/transform` `0.9276x` nat / `0.9339x` K=6 (`0.9388x` insns) |
| Formal 30-block | `20261223T042125Z-t086-stage-i-v9-formal` | 475 | 0 | 1,847 s | 2 light, 0 heavy | `lodash/transform` `0.9337x` (`0.9904x` NG); 1 v9 precision continuation required (`sentinel/heterogeneous_property_read`) |
| Held-out 30-pair | `20261223T045507Z-t086-stage-i-v9-heldout` | 586 | 0 | 552 s | 0 samples | `10/10` `pass`, `0.9962x` `[0.9947, 0.9990]`, `0` events, `ramda/pipeline` `0.9511x` wall / `0.9426x` insns |
| Formal continuation | `20261223T050626Z-t086-stage-i-v9-continuation` | 578 | 0 | 239 s | 0 samples | `sentinel/heterogeneous_property_read` resolved at 240 blocks: `1.0024x` `[1.0009, 1.0036]`, `precise: true` |
| Promotion `decide` | `20261223T051151Z-t086-stage-i-v9-decide` | 2,608 | 0 | 90 s | no-timing | **`decision: retained`** (`ready_for_unit_gates`, `reasons: []`, `failures: []`, `missing: []`) |
| Peak RSS (15 pairs) | `20261223T051340Z-t086-stage-i-v9-rss` | 5,307 | 0 | 533 s | no-timing | `13/13` `ok` (max `1.0742 <= 1.10`), dev geomean `1.005098 <= 1.05` (`PASS`) |
| Call attribution | `20261223T052330Z-t086-stage-i-call-attr` | 393 | 0 | 1,542 s | 2 light, 0 heavy | Diagnostic only; all 4 Stage I array callback forms cut `1.86–3.23x`, `map`/`reduce`/`sort` flip `< 1x` NG (`0.52–0.60x`) |

## Overall gates (T022 overall-first) and lane summary

| Gate / lane | Kind | Formal cand/base (95% CI) | Ceiling | K=6 panel gm [min, max] | Formal cand/NG (base/NG) |
| --- | --- | ---: | ---: | ---: | ---: |
| **Development (13)** | **Overall** | **`0.9957x`** `[0.9941, 0.9973]` | `1.0145` | `0.9964x` `[0.9930, 1.0003]` | **`0.9475x`** 10/13 `<1` (`0.9508x` 9/13) |
| **External (45)** | **Overall** | **`0.9989x`** `[0.9978, 0.9999]` | `1.0097` | `0.9985x` `[0.9953, 1.0025]` | **`0.6821x`** 36/45 `<1` (`0.6828x` 36/45) |
| **Portfolio (89)** | **Overall** | **`1.0010x`** `[1.0002, 1.0017]` | `1.0153` | `0.9994x` `[0.9961, 1.0016]` | **`0.6801x`** 75/89 `<1` (`0.6793x` 74/89) |
| **Held-out (10)** | **Overall** | **`0.9962x`** `[0.9947, 0.9990]` | `1.0160` | 30-pair natural (0 events) | — |
| Broad (25) | Local | `1.0052x` `[1.0045, 1.0060]` | `1.0276` | `1.0011x` `[0.9954, 1.0087]` | `0.5472x` 24/25 `<1` (`0.5441x` 24/25) |
| Sentinel (6) | Local | `1.0108x` `[1.0011, 1.0156]` | `1.0167` | `1.0053x` `[0.9987, 1.0185]` | `0.8025x` 5/6 `<1` (`0.7948x` 5/6) |

## Development lane (13 cases)

| Case | Formal cand/base (95% CI) | K=6 wall | K=6 insns | Cand/NG | Base/NG |
| --- | ---: | ---: | ---: | ---: | ---: |
| `development/lodash/transform` *(target)* | **`0.9337x`** `[0.9307, 0.9371]` | **`0.9339x`** | **`0.9388x`** | **`0.9904x`** | `1.0529x` |
| `development/immutable/persistent` | `0.9916x` `[0.9850, 0.9977]` | `0.9819x` | `0.9717x` | `1.1699x` | `1.1842x` |
| `development/d3-delaunay/tessellate` | `0.9929x` `[0.9895, 0.9959]` | `0.9976x` | `1.0000x` | `0.9046x` | `0.9106x` |
| `development/papaparse/csv` | `0.9931x` `[0.9904, 0.9991]` | `1.0009x` | `0.9953x` | `0.7173x` | `0.7214x` |
| `development/diff/compare` | `0.9983x` `[0.9952, 1.0043]` | `1.0034x` | `0.9980x` | `0.7132x` | `0.7141x` |
| `development/meriyah/parse` | `0.9990x` `[0.9933, 1.0057]` | `1.0035x` | `0.9989x` | `0.9240x` | `0.9259x` |
| `development/graphlib/paths` | `0.9994x` `[0.9926, 1.0059]` | `0.9980x` | `0.9980x` | `0.7442x` | `0.7364x` |
| `development/js-yaml/document` | `0.9994x` `[0.9942, 1.0040]` | `1.0000x` | `0.9998x` | `0.9337x` | `0.9327x` |
| `development/zod/validate` | `1.0001x` `[0.9926, 1.0069]` | `0.9998x` | `0.9944x` | `1.3187x` | `1.3220x` |
| `development/big.js/arith` | `1.0005x` `[0.9981, 1.0023]` | `1.0089x` | `1.0000x` | `0.7363x` | `0.7376x` |
| `development/jsonata/transform` | `1.0052x` `[0.9980, 1.0118]` | `1.0088x` | `0.9981x` | `1.9176x` | `1.9037x` |
| `development/matter-js/simulate` | `1.0067x` `[1.0039, 1.0096]` | `0.9974x` | `0.9981x` | `0.8508x` | `0.8466x` |
| `development/moment/dates` | `1.0275x` `[1.0157, 1.0348]` | `1.0212x` | `1.0048x` | `0.9094x` | `0.8879x` |

Notable non-target speedups in external/broad:
`external/sunspider-1.0/string-tagcloud` formal **`0.9483x`** `[0.9428, 0.9573]`
(K=6 wall `0.9593x`, insns **`0.9385x`**),
`external/sunspider-1.0/date-format-xparb` formal `0.9798x` `[0.9733, 0.9907]`,
and `broad/string_slice` formal `0.9820x` `[0.9780, 0.9843]`.

## Held-out lane (10 cases, 30 natural pairs)

| Case | Wall ratio (95% CI) | Band | Insns | Status |
| --- | ---: | ---: | ---: | --- |
| `held-out/ramda/pipeline` | **`0.9511x`** `[0.9498, 0.9593]` | `1.0268` | **`0.9426x`** | pass |
| `held-out/marked/render` | `0.9926x` `[0.9870, 0.9996]` | `1.0268` | `0.9998x` | pass |
| `held-out/crypto-js/hash` | `0.9947x` `[0.9917, 1.0019]` | `1.0276` | `0.9995x` | pass |
| `held-out/d3-array/aggregate` | `0.9978x` `[0.9886, 1.0012]` | `1.0739` | `0.9946x` | pass |
| `held-out/mustache/render` | `0.9990x` `[0.9882, 1.0100]` | `1.0661` | `0.9995x` | pass |
| `held-out/esprima/parse` | `1.0016x` `[0.9969, 1.0102]` | `1.0638` | `0.9996x` | pass |
| `held-out/acorn/parse` | `1.0023x` `[0.9949, 1.0064]` | `1.0268` | `0.9996x` | pass |
| `held-out/handlebars/render` | `1.0043x` `[1.0005, 1.0204]` | `1.1142` | `0.9939x` | pass |
| `held-out/decimal.js/arith` | `1.0078x` `[1.0049, 1.0137]` | `1.0268` | `0.9995x` | pass |
| `held-out/mobx/reactions` | `1.0116x` `[1.0062, 1.0167]` | `1.0492` | `0.9967x` | pass |
| **Held-out geomean** | **`0.9962x`** `[0.9947, 0.9990]` | `1.0160` | — | **pass** |

## Local regressions (reported, non-blocking; zero persistent regressions)

- **Zero formal cases exceeded `wall_band` (`0/89`)** and **zero panel events
  occurred (`0/89` selection, `0/10` held-out)**.
- `29/30` panel lane×layout cells stayed below lane ceilings; a single layout
  cell (`4/sentinel` `1.0185x` vs `1.0167`) exceeded its ceiling while `5/6`
  sentinel layouts were below ceiling and K=6 sentinel geomean was `1.0053x`
  (`pass`).
- One case showed a sub-floor instruction rise (`< 1.01` floor, `pass`):
  `development/moment/dates` (`1.0048x` nat / `1.0048x` K=6 insns, formal
  `1.0275x` `[1.0157, 1.0348]` within band `1.0383`, K=6 wall `1.0212x`).
- Twenty-three formal cases had `lower > 1.0` while staying strictly within
  their bands (`pass` on K=6; broad/sentinel controls at `1.0000x` insns):
  `broad/dynamic_method_call` (`1.0420x`, K=6 `1.0240x`), `broad/method_call`
  (`1.0374x`, K=6 `1.0154x`), `broad/many_locals_call` (`1.0283x`, K=6
  `1.0085x`), `development/moment/dates` (`1.0275x`, K=6 `1.0212x`),
  `sentinel/recursive_call_tree` (`1.0232x`, K=6 `1.0004x`),
  `external/kraken-1.1/imaging-gaussian-blur` (`1.0222x`, K=6 `1.0085x`),
  `sentinel/prototype_method_call` (`1.0218x`, K=6 `1.0203x`),
  `broad/top_level_function_call` (`1.0167x`, K=6 `0.9958x`),
  `external/sunspider-1.0/string-validate-input` (`1.0141x`, K=6 `1.0015x`),
  `broad/array_read` (`1.0141x`, K=6 `1.0047x`),
  `external/sunspider-1.0/math-cordic` (`1.0132x`, K=6 `1.0009x`),
  `external/sunspider-1.0/access-nbody` (`1.0118x`, K=6 `0.9994x`),
  `broad/function_call_two_args` (`1.0104x`, K=6 `1.0085x`),
  `external/sunspider-1.0/3d-raytrace` (`1.0099x`, K=6 `0.9960x`),
  `broad/array_write` (`1.0093x`, K=6 `0.9921x`),
  `external/sunspider-1.0/controlflow-recursive` (`1.0092x`, K=6 `0.9940x`),
  `development/matter-js/simulate` (`1.0067x`, K=6 `0.9974x`, insns `0.9981x`),
  `sentinel/string_key_map_churn` (`1.0059x`, K=6 `1.0079x`),
  `external/kraken-1.1/stanford-crypto-pbkdf2` (`1.0057x`, K=6 `1.0070x`),
  `broad/function_call_reordered` (`1.0047x`, K=6 `1.0040x`),
  `external/sunspider-1.0/access-fannkuch` (`1.0046x`, K=6 `0.9944x`),
  `broad/array_allocation` (`1.0033x`, K=6 `0.9885x`), and
  `broad/plain_function_call` (`1.0031x`, K=6 `1.0089x`).

## Peak RSS (15 alternating pairs, 13 development cases)

Rule: per-case median ratio `<= 1.10`, development geomean `<= 1.05`.
Result: **PASS** — `13/13` cases within `1.10`, development geomean **`1.005098`**.

| Case | Base median (B) | Cand median (B) | Ratio | Paired median [Q1, Q3] | Status |
| --- | ---: | ---: | ---: | ---: | --- |
| `development/d3-delaunay/tessellate` | 16,678,912 | 17,915,904 | `1.074165` | `0.9997` `[0.9813, 1.0756]` | ok |
| `development/papaparse/csv` | 57,131,008 | 57,552,896 | `1.007385` | `1.0028` `[0.9928, 1.0112]` | ok |
| `development/lodash/transform` | 54,984,704 | 55,230,464 | `1.004470` | `0.9995` `[0.9995, 1.0107]` | ok |
| `development/graphlib/paths` | 24,645,632 | 24,702,976 | `1.002327` | `1.0023` `[0.9949, 1.0105]` | ok |
| `development/meriyah/parse` | 64,192,512 | 64,274,432 | `1.001276` | `1.0003` `[0.9915, 1.0105]` | ok |
| `development/immutable/persistent` | 37,117,952 | 37,158,912 | `1.001104` | `1.0032` `[0.9866, 1.0200]` | ok |
| `development/zod/validate` | 197,177,344 | 197,378,048 | `1.001018` | `1.0046` `[0.9921, 1.0119]` | ok |
| `development/diff/compare` | 18,567,168 | 18,579,456 | `1.000662` | `1.0007` `[0.9998, 1.0118]` | ok |
| `development/matter-js/simulate` | 23,982,080 | 23,973,888 | `0.999658` | `0.9997` `[0.9875, 1.0003]` | ok |
| `development/moment/dates` | 19,259,392 | 19,251,200 | `0.999575` | `0.9996` `[0.9996, 1.0030]` | ok |
| `development/big.js/arith` | 8,105,984 | 8,089,600 | `0.997979` | `0.9980` `[0.9960, 1.0046]` | ok |
| `development/js-yaml/document` | 19,484,672 | 19,390,464 | `0.995165` | `0.9905` `[0.9817, 1.0122]` | ok |
| `development/jsonata/transform` | 36,388,864 | 35,811,328 | `0.984129` | `0.9850` `[0.9715, 1.0172]` | ok |

## Conformance, review, and diagnostic call attribution

- **Independent review (Gemini Neon XHigh on Claude Opus 5.6 implementation)**:
  `APPROVE` on all engine runtime changes (`callback_session.rs`,
  `callback_segment.rs`, `element_loop.rs`, `comparator_sort.rs`, `array/`,
  `typed_array/`, `map.rs`, `set.rs`, `value/{map,set}.rs`, `vm.rs`). Fixed one
  fuzz-generator guard bug in `tools/binding_fuzz/generate_iteration.py`
  (`5f1c4810`), verified `2,000` iteration seeds (`1929 MATCH / 62 FIXED / 9
  PRE / 0 TIMEOUT / 0 REGR / 0 CRASH`), Miri `under_miri` PASS, full
  `./scripts/check.sh` and `./scripts/compare-qjs.sh` PASS.
- **CI (`51237643048`)**: passed on `eae6d8a2` (including ELF hot-code layout
  audit).
- **Test262 Coverage (`51240499475`)**: **`42,672 / 42,672`** configured pass
  (`53,572` total, `10,900` NG-config-skipped, `0` fail, `0` timeout, `0`
  not-run, **`0` actionable gaps**, `70` rust-pass/NG-nonpass).
- **Call attribution (diagnostic only)**: full 33-case table at `eae6d8a2` is
  recorded in [T086-call-attribution/README.md](T086-call-attribution/README.md).
  All four Stage I array callback forms improved sharply (vs Stage C1
  `a78c8d0e`), flipping `array_map`, `array_reduce`, and `array_sort` well below
  QuickJS-NG: `array_foreach` `111.6 -> 47.4 ns/op` (`2.42x -> 1.03x` NG, instr
  `2.50 -> 1.20`), `array_map` `119.8 -> 54.2 ns/op` (`1.15x -> 0.52x` NG,
  instr `1.29 -> 0.63`), `array_reduce` `80.8 -> 25.0 ns/op` (`1.93x -> 0.60x`
  NG, instr `2.03 -> 0.67`), and `array_sort` `242.2 -> 130.3 ns/op` (`1.07x ->
  0.58x` NG, instr `1.14 -> 0.61`), while all four controls kept identical
  instruction ratios (`0.64`, `0.59`, `0.85`, `0.84` vs NG).

## Promotion decision (2026-12-23)

Stage I passes `decide --mode promotion --require-retained` unconditionally
(`retained`, exit 0, `reasons: []`, `failures: []`, `missing: []`, `events: {}`),
passes peak RSS (`13/13 <= 1.10`, geomean `1.0051 <= 1.05`), passes Test262
with zero gaps (`42,672/42,672`), and passed independent review, Miri, and
2,000-seed iteration fuzzing. Approved for merge to `main`.
