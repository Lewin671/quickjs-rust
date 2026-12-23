# T086 Stage C layer C1 performance acceptance record

## Verdict

- **`decide --mode promotion` verdict**: **`rejected`** (exit 1; receipt
  `stage-c1-decision.json` sha256
  `4a71921cc31bcd42e135b5b0d360e702377bb0ebb693a66f1942df721660c4ff`).
- **Sole failure in `decide`**: the predeclared target
  `development/zod/validate` missed the `0.95` payoff ceiling (`0.9860x`
  `[0.9781, 0.9894]` formal, `0.9809x` natural, `0.9796x` K=6 aggregate,
  `0.9946x` natural / `0.9886x` K=6 instructions). Zero other failures exist
  across all 89 selection cases, all 5 selection lanes (`30/30` lane×layout
  cells pass), all 10 held-out cases (`0` events), formal precision (`0`
  continuations), RSS, or Test262 (`missing: []`).
- **Pre-measurement override explanation**: `development/zod/validate` was
  predeclared in [T086](../archive/T086-modern-call-paths.md) before any v9 case was
  timed. In the `c292c237` Policy v9 queue (`5591df86…`), `zod/validate` ranked
  `#2` in development (`1.3374x` QuickJS-NG, behind `#1 jsonata/transform` at
  `1.9242x`), and the exact-binary `c292c237` macOS `sample` profile (`2,395`
  samples, receipt `77e3dfd4…`) showed only `8.23%` (`197/2,395`) in the
  non-overlapping Stage-C1-reachable union inclusive of getter, callee, and
  constructor bodies (`invoke_cached_accessor` `4.09%`,
  `call_resolved_general_slow` `2.30%`, `vm_class::Vm::super_call` `1.54%`,
  residual `push_prepared_frame` `0.29%`; `function_prototype_call`/`apply`
  `0%`), whereas dominant costs were `Array.prototype.map` callback iteration
  (`20.29%`, Stage I), object spread/literals (`~9%`), cycle GC (`7.10%`), and
  `Function.prototype.bind` allocation (`2.71%`). The plan declared
  `"mode": "override"` before candidate measurement without altering the
  target, `0.95` ceiling, or gates.
- **T022 overall-first standing (frozen in the plan before measurement)**: all
  four overall gates pass and are strictly faster than base with entire 95%
  intervals below `1.000x` (`development` `0.9964x` `[0.9944, 0.9981]`,
  `external` `0.9969x` `[0.9958, 0.9982]`, `portfolio` `0.9980x`
  `[0.9974, 0.9988]`, `held-out` `0.9681x` `[0.9659, 0.9702]`, highlighted by
  `held-out/mobx/reactions` `0.8915x` wall / `0.8783x` instructions and
  `held-out/d3-array/aggregate` `0.8973x` wall / `0.9372x` instructions), RSS
  passes (`13/13 <= 1.10`, development geomean `1.003425 <= 1.05`), and Test262
  passes with zero gaps (`42,672/42,672`). Under
  [T022 overall-first](../T022-performance-priority-controller.md#overall-first-acceptance-user-rule-2026-10-22)
  (same precedent as [Stage P](T086-stage-p-acceptance.md) and
  [T069](../archive/T069-call-activation.md#lead-promotion-decision-2026-10-23)),
  Stage C1 satisfies every overall and correctness requirement; promotion/merge
  is a lead/user decision, leaving the frozen plan and `decide` receipt intact.

## Identity and frozen bindings

| Artifact | Value / SHA-256 |
| --- | --- |
| Branch | `agent/t086-stage-c/claude` |
| Base revision (`main` `d3144d2a`; formal bundle base `c292c237`, identical `crates/`, `Cargo.*`, `benchmarks/`, `tools/`) | `c292c2376f08264afa4b02c0608a23a5bbe0b8de` (binary `a1a0d62b8cd006ee595e129f7eb0d986f15e8d8c6cd46f97f1560e5fab9de3b0`) |
| Candidate code commit | `27cf2dbcee289de04e3ec6a3d4bd3c1d7acfb0f9` |
| Measured candidate commit (plan freeze; identical `crates/`) | `a78c8d0e9cad7ac2a129dc0a671e8e43eb1a4428` (binary `ca1698bc1971079658a297f3fcbcd46d373891e2a0f1c935a192806c9591f312`) |
| QuickJS-NG reference | `f7830186043e4488f2998759d60a514faf07cbc9` (binary `919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40`) |
| Frozen unit plan | [tasks/performance-units/t086-stage-c1.json](../performance-units/t086-stage-c1.json) (`3717ff37d1f9286520617e8f0e3f9fb8f0c0baf8f766c5c9645b1be7653cf1ba`) |
| Layout policy | [imac-x86_64-rust1.95-fat1-layout-v9.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v9.json) (`33c12b8511a3ab33bd3a173d7f29a5420a1a238a567d78d931781408d3e84e55`) |
| Base formal bundle | `20261222T124812Z-t086-stage-p-v9-formal` |
| Opportunity queue (`schema 4`) | `5591df8602ea864140c665e4c9ae3834de2d634df0abb91253820186d069000e` |
| Profile receipt (`zod/validate`) | `77e3dfd422ae2acdfed077cc690e617783b909eafeded12216e5c5b1796ab9da` (`profile.txt` `b96afe59…`, `workload.js` `76d22983…`) |
| Formal summary (`summary.json`) | `1785f533bac0909affa45db2b227e1128c79003e400234950a278737d85f8ce4` |
| K=6 panel (`complete.json` / `panel.json` / `verdict.json`) | `b5be646f54eae8f9c540c1bdf2e150a9e36d9d532f53811823aa67d81c1bd083` / `7411b8ed…` / `8694737289eb8d502bdfe81edb76a4b12aa52d4e8afa53e9c22bbef326c9758c` |
| Held-out 30-pair (`panel.json`) | `50e50322cb75ba70615dc90d3bf106136f88170f66a9a562326baf928f66fcfe` |
| Test262 burndown (`burndown-a78c8d0e.json`) | `8cdc9f5103a1d25bd3ebeb40948a92fd61d39ea0252fdf87370ad8ca16ba1457` (CI `51128962052`, Coverage `51133078361`) |
| RSS (`verdict.json` / `rss.json`) | `946203f15aaf4dffe6efa50a9a0f84214583bf1fa00cfc9b08ec69cd06c180bf` / `213fc0490813304bc0acbdaa8d0d2593d70dbdb108ed22ba4d26f97d10f6fcc8` |
| Promotion decision (`stage-c1-decision.json`) | `4a71921cc31bcd42e135b5b0d360e702377bb0ebb693a66f1942df721660c4ff` |
| Call attribution (`attribution.json`) | `99a316b5b6bda22b356f931d4f49cdaa34f00a3ee918d9cf80467d928c9fff1a` (`qjs.rust` `0d7ab5ff…`) |

## Job ledger (iMac, serialized one job at a time)

Every queued `command.sh` matched the local script byte count before waiting.
Build/source directories created by jobs were removed on completion; all
binaries and JSON evidence remain intact (`19 GiB` free on `/System/Volumes/Data`).
Zero jobs were disturbed and zero retries or continuations were needed.

| Step | Job ID | Bytes | Exit | Elapsed | Disturbance | Outcome |
| --- | --- | ---: | ---: | ---: | --- | --- |
| Queue + profile | `20261222T174932Z-t086-stage-c1-queue-profile` | 7,220 | 0 | 46 s | 0 samples | Queue `5591df86…` (`zod` #2 dev `1.3374x` NG); profile `77e3dfd4…` (`2,395` samples, `8.23%` Stage-C1-reachable) |
| Plan validation | `20261222T175412Z-t086-stage-c1-validate` | 451 | 0 | 0 s | no-timing | `validate-unit` `valid` (`override` mode) |
| K=6 panel | `20261222T175455Z-t086-stage-c1-v9-panel` | 1,439 | 3 | 3,142 s | 5 light, 0 heavy | `88/89` cases `pass`, `30/30` lane×layout cells `pass`; target `zod/validate` rejected (`0.9809x` nat / `0.9796x` K=6 vs `0.95`) |
| Formal 30-block | `20261222T184904Z-t086-stage-c1-v9-formal` | 476 | 0 | 1,859 s | 33 light, 0 heavy | `ready_for_unit_gates`, `imprecise_cases: []`, `0` continuations needed |
| Held-out 30-pair | `20261222T192129Z-t086-stage-c1-v9-heldout` | 752 | 0 | 567 s | 0 samples | `10/10` `pass`, `0.9681x` `[0.9659, 0.9702]`, `0` events, no K=6 needed |
| Promotion `decide` | `20261222T193331Z-t086-stage-c1-v9-decide` | 2,200 | 1 | 90 s | no-timing | `decision: rejected` solely on `zod/validate` target payoff (`missing: []`) |
| Peak RSS (15 pairs) | `20261222T193528Z-t086-stage-c1-v9-rss` | 5,309 | 0 | 535 s | no-timing | `13/13` `ok` (max `1.0164 <= 1.10`), dev geomean `1.003425 <= 1.05` (`PASS`) |
| Call attribution | `20261222T194446Z-t086-stage-c1-call-attr` | 362 | 0 | 1,543 s | 1 light, 0 heavy | Diagnostic only; all 9 Stage C1 forms faster (`0.26–0.93x` base), `apply_array`/`apply_arguments` flip `< 1x` NG |

## Overall gates (T022 overall-first) and lane summary

| Gate / lane | Kind | Formal cand/base (95% CI) | Ceiling | K=6 panel gm [min, max] | Formal cand/NG (base/NG) |
| --- | --- | ---: | ---: | ---: | ---: |
| **Development (13)** | **Overall** | **`0.9964x`** `[0.9944, 0.9981]` | `1.0145` | `0.9939x` `[0.9873, 0.9962]` | **`0.9494x`** 9/13 `<1` (`0.9530x` 9/13) |
| **External (45)** | **Overall** | **`0.9969x`** `[0.9958, 0.9982]` | `1.0097` | `0.9982x` `[0.9936, 1.0017]` | **`0.6812x`** 36/45 `<1` (`0.6826x` 36/45) |
| **Portfolio (89)** | **Overall** | **`0.9980x`** `[0.9974, 0.9988]` | `1.0153` | `0.9970x` `[0.9945, 0.9986]` | **`0.6766x`** 74/89 `<1` (`0.6776x` 75/89) |
| **Held-out (10)** | **Overall** | **`0.9681x`** `[0.9659, 0.9702]` | `1.0160` | 30-pair natural (0 events) | — |
| Broad (25) | Local | `0.9998x` `[0.9986, 1.0012]` | `1.0276` | `0.9972x` `[0.9920, 1.0044]` | `0.5389x` 24/25 `<1` (`0.5392x` 25/25) |
| Sentinel (6) | Local | `1.0026x` `[0.9992, 1.0061]` | `1.0167` | `0.9945x` `[0.9865, 1.0049]` | `0.7972x` 5/6 `<1` (`0.7932x` 5/6) |

## Development lane (13 cases)

| Case | Formal cand/base (95% CI) | K=6 wall | K=6 insns | Cand/NG | Base/NG |
| --- | ---: | ---: | ---: | ---: | ---: |
| `development/zod/validate` *(target)* | `0.9860x` `[0.9781, 0.9894]` | `0.9796x` | `0.9886x` | `1.3151x` | `1.3374x` |
| `development/jsonata/transform` | `0.9931x` `[0.9845, 1.0081]` | `0.9857x` | `0.9992x` | `1.9243x` | `1.9242x` |
| `development/lodash/transform` | `1.0060x` `[1.0015, 1.0139]` | `1.0070x` | `1.0001x` | `1.0468x` | `1.0399x` |
| `development/diff/compare` | `0.9761x` `[0.9699, 0.9844]` | `0.9802x` | `0.9864x` | `0.7188x` | `0.7341x` |
| `development/matter-js/simulate` | `0.9842x` `[0.9803, 0.9906]` | `0.9951x` | `0.9999x` | `0.8497x` | `0.8620x` |
| `development/papaparse/csv` | `0.9913x` `[0.9861, 0.9966]` | `0.9903x` | `0.9878x` | `0.7170x` | `0.7226x` |
| `development/meriyah/parse` | `0.9920x` `[0.9858, 1.0007]` | `0.9862x` | `0.9915x` | `0.9232x` | `0.9369x` |
| `development/immutable/persistent` | `0.9940x` `[0.9862, 1.0042]` | `0.9856x` | `0.9981x` | `1.1811x` | `1.1920x` |
| `development/d3-delaunay/tessellate` | `0.9965x` `[0.9883, 1.0009]` | `0.9989x` | `1.0002x` | `0.8992x` | `0.9055x` |
| `development/big.js/arith` | `0.9984x` `[0.9954, 1.0046]` | `0.9997x` | `1.0002x` | `0.7105x` | `0.7111x` |
| `development/moment/dates` | `1.0007x` `[0.9917, 1.0105]` | `0.9892x` | `0.9916x` | `0.8956x` | `0.9006x` |
| `development/js-yaml/document` | `1.0050x` `[0.9978, 1.0143]` | `1.0074x` | `1.0000x` | `0.9308x` | `0.9207x` |
| `development/graphlib/paths` | `1.0303x` `[1.0125, 1.0398]` | `1.0160x` | `1.0008x` | `0.7552x` | `0.7330x` |

## Held-out lane (10 cases, 30 natural pairs)

| Case | Wall ratio (95% CI) | Band | Insns | Status |
| --- | ---: | ---: | ---: | --- |
| `held-out/mobx/reactions` | **`0.8915x`** `[0.8883, 0.8943]` | `1.0492` | **`0.8783x`** | pass |
| `held-out/d3-array/aggregate` | **`0.8973x`** `[0.8943, 0.9024]` | `1.0739` | **`0.9372x`** | pass |
| `held-out/ramda/pipeline` | `0.9541x` `[0.9460, 0.9618]` | `1.0268` | `0.9622x` | pass |
| `held-out/handlebars/render` | `0.9665x` `[0.9602, 0.9759]` | `1.1142` | `0.9560x` | pass |
| `held-out/crypto-js/hash` | `0.9670x` `[0.9629, 0.9685]` | `1.0276` | `0.9847x` | pass |
| `held-out/acorn/parse` | `0.9825x` `[0.9751, 0.9868]` | `1.0268` | `0.9909x` | pass |
| `held-out/esprima/parse` | `0.9942x` `[0.9884, 1.0002]` | `1.0638` | `0.9976x` | pass |
| `held-out/marked/render` | `0.9982x` `[0.9927, 0.9999]` | `1.0268` | `0.9930x` | pass |
| `held-out/decimal.js/arith` | `1.0069x` `[1.0042, 1.0105]` | `1.0268` | `1.0010x` | pass |
| `held-out/mustache/render` | `1.0325x` `[1.0232, 1.0440]` | `1.0661` | `0.9856x` | pass |
| **Held-out geomean** | **`0.9681x`** `[0.9659, 0.9702]` | `1.0160` | — | **pass** |

## Local regressions (reported, non-blocking; zero persistent regressions)

- Two formal cases had natural-layout 30-block ratios above `wall_band`; both
  passed the K=6 panel as nonpersistent with flat instructions:
  - `broad/property_write`: formal `1.0389x` `[1.0307, 1.0463]` (`1.0113x` NG on
    variant 0) vs band `1.0275`; K=6 wall gm `1.0271x` (`3/6` layouts over band,
    `[0.9846, 1.0690]`, natural wall event resolved as nonpersistent), insns
    `1.0000x` (`pass`).
  - `development/graphlib/paths`: formal `1.0303x` `[1.0125, 1.0398]` vs band
    `1.0268`; K=6 wall gm `1.0160x` (`1/6` layout over band, `[0.9966, 1.0321]`),
    insns `1.0008x` (`pass`).
- One additional natural panel wall event resolved as nonpersistent across K=6:
  `broad/math_abs` (natural `1.0533x > 1.0423`, K=6 wall gm `1.0003x`, `2/6`
  over band, insns `1.0000x`, formal `1.0004x` `[0.9971, 1.0113]`, `pass`).
- Eighteen additional formal cases had `lower > 1.0` while staying inside their
  bands (`pass` on K=6): `broad/array_allocation` (`1.0519x`, K=6 `1.0196x`,
  insns `1.0000x`), `external/sunspider-1.0/date-format-xparb` (`1.0241x`, K=6
  `0.9971x`), `broad/many_locals_call` (`1.0218x`, K=6 `1.0064x`, insns
  `1.0000x`), `sentinel/polymorphic_call_site` (`1.0177x`, K=6 `0.9996x`),
  `sentinel/recursive_call_tree` (`1.0144x`, K=6 `0.9955x`),
  `external/sunspider-1.0/string-fasta` (`1.0143x`, K=6 `1.0134x`, insns
  `1.0075x < 1.01`), `external/sunspider-1.0/access-fannkuch` (`1.0133x`),
  `external/jetstream3-js-subset/raytrace-public-class-fields` (`1.0122x`),
  `external/sunspider-1.0/3d-raytrace` (`1.0121x`),
  `external/kraken-1.1/stanford-crypto-pbkdf2` (`1.0114x`),
  `external/kraken-1.1/imaging-gaussian-blur` (`1.0093x`),
  `broad/captured_write` (`1.0090x`), `sentinel/prototype_method_call`
  (`1.0087x`, K=6 `0.9973x`), `external/sunspider-1.0/regexp-dna` (`1.0071x`),
  `development/lodash/transform` (`1.0060x`, insns `1.0001x`),
  `broad/property_dynamic_read` (`1.0051x`),
  `external/jetstream3-js-subset/stanford-crypto-aes` (`1.0047x`), and
  `broad/plain_function_call` (`1.0045x`, insns `1.0000x`).
- Two external cases showed sub-floor instruction rises (`< 1.01` floor, `pass`):
  `external/sunspider-1.0/string-fasta` (`1.0075x` insns) and
  `external/sunspider-1.0/string-tagcloud` (`1.0061x` nat / `1.0058x` K=6 insns,
  wall `0.9959x` nat / `1.0028x` K=6).
- Zero panel lane×layout cells exceeded any lane ceiling (`30/30` pass).

## Peak RSS (15 alternating pairs, 13 development cases)

Rule: per-case median ratio `<= 1.10`, development geomean `<= 1.05`.
Result: **PASS** — `13/13` cases within `1.10`, development geomean **`1.003425`**.

| Case | Base median (B) | Cand median (B) | Ratio | Paired median [Q1, Q3] | Status |
| --- | ---: | ---: | ---: | ---: | --- |
| `development/big.js/arith` | 7,983,104 | 8,114,176 | `1.016419` | `1.0113` `[1.0046, 1.0180]` | ok |
| `development/papaparse/csv` | 56,922,112 | 57,511,936 | `1.010362` | `1.0026` `[0.9880, 1.0198]` | ok |
| `development/jsonata/transform` | 36,052,992 | 36,323,328 | `1.007498` | `1.0056` `[0.9952, 1.0185]` | ok |
| `development/js-yaml/document` | 19,308,544 | 19,431,424 | `1.006364` | `1.0059` `[1.0034, 1.0169]` | ok |
| `development/immutable/persistent` | 36,958,208 | 37,187,584 | `1.006206` | `1.0043` `[1.0003, 1.0201]` | ok |
| `development/d3-delaunay/tessellate` | 16,322,560 | 16,408,576 | `1.005270` | `1.0035` `[0.9952, 1.0547]` | ok |
| `development/moment/dates` | 19,185,664 | 19,279,872 | `1.004910` | `1.0058` `[1.0049, 1.0105]` | ok |
| `development/diff/compare` | 18,505,728 | 18,575,360 | `1.003763` | `1.0024` `[0.9900, 1.0186]` | ok |
| `development/graphlib/paths` | 24,580,096 | 24,666,112 | `1.003499` | `1.0035` `[1.0035, 1.0307]` | ok |
| `development/matter-js/simulate` | 23,973,888 | 24,002,560 | `1.001196` | `1.0012` `[1.0002, 1.0135]` | ok |
| `development/meriyah/parse` | 64,282,624 | 64,012,288 | `0.995795` | `1.0013` `[0.9900, 1.0123]` | ok |
| `development/zod/validate` | 198,713,344 | 197,419,008 | `0.993486` | `0.9941` `[0.9829, 1.0076]` | ok |
| `development/lodash/transform` | 55,193,600 | 54,644,736 | `0.990056` | `0.9901` `[0.9877, 0.9990]` | ok |

## Conformance and diagnostic call attribution

- **CI (`51128962052`)**: passed on `a78c8d0e` (as did `51088829019` on `27cf2dbc`).
- **Test262 Coverage (`51133078361`)**: **`42,672 / 42,672`** configured pass
  (`53,572` total, `10,900` NG-config-skipped, `0` fail, `0` timeout, `0`
  not-run, **`0` actionable gaps**, `70` rust-pass/NG-nonpass).
- **Call attribution (diagnostic only)**: full 33-case tables before (Stage P
  `c292c237`) and after (Stage C1 `a78c8d0e`) are recorded in
  [T086-call-attribution/README.md](T086-call-attribution/README.md). Every
  Stage C1 call form improved substantially (`super_method` `562.8 -> 148.6
  ns/op` `4.97x -> 1.31x` NG, `bound_call` `366.8 -> 132.5 ns/op` `5.94x ->
  2.15x` NG, `apply_array` `410.3 -> 157.4 ns/op` `2.12x -> 0.81x` NG, `setter`
  `397.4 -> 171.1 ns/op` `4.79x -> 2.06x` NG, `spread_call` `462.2 -> 237.2
  ns/op` `0.49x -> 0.25x` NG, `apply_arguments` `526.8 -> 287.6 ns/op` `1.16x
  -> 0.63x` NG, `getter` `172.1 -> 133.8 ns/op` `2.63x -> 2.04x` NG,
  `derived_construct` `1162.7 -> 978.0 ns/op` `2.79x -> 2.35x` NG, `call_js`
  `141.3 -> 131.1 ns/op` `1.81x -> 1.68x` NG), while control instruction ratios
  stayed identical (`0.59`, `0.85`, `0.84` vs NG).

## Lead merge decision (2026-12-22)

Stage C layer C1 merges to `main` under the T022 overall-first rule frozen in
its plan before measurement (same precedent as Stage P and T069). All four
overall gates pass and are strictly faster than base with full 95% confidence
intervals below `1.000x` (`development` `0.9964x`, `external` `0.9969x`,
`portfolio` `0.9980x`, `held-out` `0.9681x`), `30/30` panel lane×layout cells
pass with zero persistent local regressions, peak RSS passes (`13/13 <= 1.10`,
geomean `1.0034x`), and Test262 passes with zero gaps (`42,672/42,672`). The
frozen plan and `decide` receipt remain `rejected` solely because the
predeclared target `development/zod/validate` reached `0.9860x` formal /
`0.9796x` K=6 against `0.95x` (explained pre-measurement by the `8.23%`
Stage-C1-reachable profile union); no threshold, target, or plan was changed.
