# T086 Stage P performance acceptance record

## Verdict

- **`decide --mode promotion` verdict**: **`rejected`** (exit 1; receipt
  `stage-p-decision.json` sha256
  `690b6f7f7effb6cdb937ba282ea10710dbf2c0edc636af4555ac734d44a9d218`).
- **Sole failure in `decide`**: the predeclared target
  `development/jsonata/transform` missed the `0.95` payoff ceiling (`0.9804x`
  `[0.9746, 0.9913]` formal, `0.9864x` natural, `0.9943x` K=6 aggregate,
  `0.9933x` instructions). Zero other failures exist across all 89 selection
  cases, all 5 selection lanes, all 10 held-out cases, formal precision
  (`0` continuations), RSS, or Test262 (`missing: []`).
- **Pre-measurement override explanation**: `development/jsonata/transform` was
  predeclared in [T086](../archive/T086-modern-call-paths.md) before any v9 case was
  timed. The exact-binary `658397d8` macOS `sample` profile (`5,008` samples,
  receipt `ac1d6da5…`) showed `97.82%` of samples inside
  `drain_promise_jobs_with_mode` (`87.76%` `resume_generator_with_runtime`,
  `61.16%` `call_async_function`) and only `4.03%` (`202/5,008`) in the
  non-overlapping Stage-P-reachable union (`run_rare_op` `2.12%`, synchronous
  `push_prepared_frame` `1.70%`, `vm_try::return_value` `0.22%`;
  `enter_try`+`exit_try` `0.16%`). The plan declared `"mode": "override"` before
  candidate measurement without altering the target, `0.95` ceiling, or gates.
- **T022 overall-first standing (frozen in the plan before measurement)**: all
  four overall gates pass and are strictly faster than base (`development`
  `0.9652x`, `external` `0.9861x`, `portfolio` `0.9783x`, `held-out`
  `0.9648x`), RSS passes (`13/13 <= 1.10`, development geomean `1.0014 <= 1.05`),
  and Test262 passes with zero gaps (`42,672/42,672`). Under
  [T022 overall-first](../T022-performance-priority-controller.md#overall-first-acceptance-user-rule-2026-10-22)
  (same precedent as [T069](../archive/T069-call-activation.md#lead-promotion-decision-2026-10-23)),
  Stage P satisfies every overall and correctness requirement; promotion/merge
  is a lead/user decision, leaving the frozen plan and `decide` receipt intact.

## Identity and frozen bindings

| Artifact | Value / SHA-256 |
| --- | --- |
| Branch | `agent/t086-stage-p/claude` |
| Base revision (`v0.1.6`) | `658397d884582d5043191c1a9e5990a71dd3132e` (binary `77ed4f2a8618faeb3ebdcdd222fb4ee31c84758f39f0f9bcde2ae50e7ab5f161`) |
| Candidate code commit | `04887f780c0ee363999246b6097f45890616eccf` |
| Measured candidate commit (plan freeze; identical `crates/`) | `c292c2376f08264afa4b02c0608a23a5bbe0b8de` (binary `a1a0d62b8cd006ee595e129f7eb0d986f15e8d8c6cd46f97f1560e5fab9de3b0`) |
| QuickJS-NG reference | `f7830186043e4488f2998759d60a514faf07cbc9` (binary `919f7235f61412ba69faf6aa05b534869aa7d69d1583b3d7aab3cd5b67cd6f40`) |
| Frozen unit plan | [tasks/performance-units/t086-stage-p.json](../performance-units/t086-stage-p.json) (`d2bb1c4d9f41d874b665626ed864803eb56344825285140d10d8d4a0d84eb19b`) |
| Layout policy | [imac-x86_64-rust1.95-fat1-layout-v9.json](../../benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v9.json) (`33c12b8511a3ab33bd3a173d7f29a5420a1a238a567d78d931781408d3e84e55`) |
| Base formal bundle | `20261222T100127Z-rel-v016-vs-v015` |
| Opportunity queue (`schema 4`) | `8f21760b79b4295c7c7b0b7466069476b16f91ff682acf789444ea7b42b1e8eb` |
| Profile receipt (`jsonata/transform`) | `ac1d6da5044584588c677ed3a65da738f6cf70131684a0d6d4bd9ec75c81e9f8` (`profile.txt` `50c7beb7…`, `workload.js` `3ff56307…`) |
| Formal summary (`summary.json`) | `d123dc46aca4d0e5e08656f975a23477fbf561893ce35a11e5e1aa6a3abc00ec` |
| K=6 panel (`complete.json` / `verdict.json`) | `47e7ef6fc403cacf08332862e36567f6c3e44e2e9b7cc284959e3d3bc8615360` / `403fddf40dae4648a6153034781d5baa7ee653e859b522f55fd32a649f1730ad` |
| Held-out 30-pair (`panel.json`) | `941c1d5ff8a3d2fa3ed79659e9b6b0cf53e78ac1cbe6df5b150069bc5357d75e` |
| Test262 burndown (`burndown.json`) | `15293a1f7af7a2a58c20da9ae6f25e8038ab74ddb80f49319ab61eab662f38af` (CI `51050033438`, Coverage `51053655339`) |
| RSS (`verdict.json` / `rss.json`) | `778a4dcb2e01bb6913381c0c0092b90e609069ff2ff48c1c3a1c0f240f03823f` / `40f786eb8f50998ac117011faa91aaf6bf72230a25b1148fd83f8076738c9cb0` |
| Promotion decision (`stage-p-decision.json`) | `690b6f7f7effb6cdb937ba282ea10710dbf2c0edc636af4555ac734d44a9d218` |
| Call attribution (`attribution.json`) | `eff71c624d6a404ab73b7e663208d2280bae30086b5c0fcc94aa1761148016fb` (`qjs.rust` `81c3b24a…`) |

## Job ledger (iMac, serialized one job at a time)

Every queued `command.sh` matched the local script byte count before waiting.
Build/source directories created by jobs were removed on completion; all
binaries and JSON evidence remain intact (`20 GiB` free on `/System/Volumes/Data`).

| Step | Job ID | Bytes | Exit | Elapsed | Disturbance | Outcome |
| --- | --- | ---: | ---: | ---: | --- | --- |
| Queue + profile | `20261222T113903Z-t086-stage-p-queue-profile` | 6,519 | 0 | 52 s | 0 heavy | Queue `8f21760b…` (`jsonata` #1 dev `1.9478x` NG); profile `ac1d6da5…` (`5,008` samples, `4.03%` Stage-P-reachable) |
| Plan validation | `20261222T114333Z-t086-stage-p-validate` | 448 | 0 | 1 s | no-timing | `validate-unit` `valid` (`override` mode) |
| K=6 panel (aborted) | `20261222T114414Z-t086-stage-p-v9-panel` | 1,424 | 1 | 1,170 s | **DISTURBED** (`12:00:07 203.6% searchpartyuseragent`) | Tool aborted (`>20%` invalid pairs); build/source removed; immutable audited `base000`/`cand000` matrices retained |
| K=6 panel (replacement #1) | `20261222T120659Z-t086-stage-p-v9-panel-r2` | 2,307 | 3 | 2,294 s | 1 light, 0 heavy | 88/89 cases `pass`, 5/5 lanes `pass`; target `jsonata/transform` rejected (`0.9864x` nat / `0.9943x` K=6 vs `0.95`) |
| Formal 30-block | `20261222T124812Z-t086-stage-p-v9-formal` | 475 | 0 | 1,855 s | 2 light, 0 heavy | `ready_for_unit_gates`, `imprecise_cases: []`, `0` continuations needed |
| Held-out 30-pair | `20261222T132112Z-t086-stage-p-v9-heldout` | 748 | 0 | 592 s | 0 samples | 10/10 `pass`, `0.9648x` `[0.9629, 0.9673]`, 0 events, no K=6 needed |
| Promotion `decide` | `20261222T133414Z-t086-stage-p-v9-decide` | 2,191 | 1 | 92 s | no-timing | `decision: rejected` solely on `jsonata/transform` target payoff (`missing: []`) |
| Peak RSS (15 pairs) | `20261222T133607Z-t086-stage-p-v9-rss` | 5,307 | 0 | 544 s | no-timing | 13/13 `ok` (max `1.0457 <= 1.10`), dev geomean `1.001421 <= 1.05` (`PASS`) |
| Call attribution | `20261222T134544Z-t086-stage-p-call-attr` | 361 | 0 | 1,539 s | 1 light, 0 heavy | Diagnostic only; all 7 Stage P forms beat QuickJS-NG (`0.17–0.73x` net) |

## Overall gates (T022 overall-first) and lane summary

| Gate / lane | Kind | Formal cand/base (95% CI) | Ceiling | K=6 panel gm [min, max] | Formal cand/NG (base/NG) |
| --- | --- | ---: | ---: | ---: | ---: |
| **Development (13)** | **Overall** | **`0.9652x`** `[0.9639, 0.9671]` | `1.0145` | `0.9738x` `[0.9629, 0.9859]` | **`0.9530x`** 9/13 `<1` (`0.9857x` 8/13) |
| **External (45)** | **Overall** | **`0.9861x`** `[0.9851, 0.9871]` | `1.0097` | `0.9976x` `[0.9860, 1.0082]` | **`0.6826x`** 36/45 `<1` (`0.6919x` 36/45) |
| **Portfolio (89)** | **Overall** | **`0.9783x`** `[0.9778, 0.9790]` | `1.0153` | `0.9940x` `[0.9772, 1.0126]` | **`0.6776x`** 75/89 `<1` |
| **Held-out (10)** | **Overall** | **`0.9648x`** `[0.9629, 0.9673]` | `1.0160` | 30-pair natural (0 events) | — |
| Broad (25) | Local | `0.9713x` `[0.9706, 0.9720]` | `1.0276` | `0.9989x` `[0.9672, 1.0337]` | `0.5392x` 25/25 `<1` (`0.5567x` 24/25) |
| Sentinel (6) | Local | `0.9784x` `[0.9764, 0.9808]` | `1.0167` | `0.9915x` `[0.9701, 1.0167]` | `0.7932x` 5/6 `<1` (`0.8143x` 5/6) |

## Development lane (13 cases)

| Case | Formal cand/base (95% CI) | K=6 wall | K=6 insns | Cand/NG | Base/NG |
| --- | ---: | ---: | ---: | ---: | ---: |
| `development/jsonata/transform` *(target)* | `0.9804x` `[0.9746, 0.9913]` | `0.9943x` | `0.9933x` | `1.9242x` | `1.9478x` |
| `development/zod/validate` | `0.9453x` `[0.9395, 0.9564]` | `0.9456x` | `0.9474x` | `1.3374x` | `1.4116x` |
| `development/lodash/transform` | `0.9808x` `[0.9736, 0.9870]` | `0.9944x` | `1.0015x` | `1.0399x` | `1.0566x` |
| `development/meriyah/parse` | **`0.8163x`** `[0.8128, 0.8254]` | `0.8180x` | `0.8648x` | **`0.9369x`** | `1.1458x` |
| `development/d3-delaunay/tessellate` | `0.9446x` `[0.9404, 0.9474]` | `0.9538x` | `0.9565x` | `0.9055x` | `0.9594x` |
| `development/graphlib/paths` | `0.9569x` `[0.9495, 0.9684]` | `0.9713x` | `0.9996x` | `0.7330x` | `0.7628x` |
| `development/big.js/arith` | `0.9715x` `[0.9662, 0.9759]` | `1.0051x` | `1.0000x` | `0.7111x` | `0.7312x` |
| `development/js-yaml/document` | `0.9748x` `[0.9667, 0.9827]` | `0.9909x` | `0.9992x` | `0.9207x` | `0.9364x` |
| `development/papaparse/csv` | `0.9933x` `[0.9861, 0.9960]` | `0.9911x` | `1.0001x` | `0.7226x` | `0.7292x` |
| `development/moment/dates` | `0.9939x` `[0.9899, 1.0150]` | `0.9868x` | `1.0012x` | `0.9006x` | `0.9086x` |
| `development/matter-js/simulate` | `0.9947x` `[0.9893, 1.0000]` | `1.0131x` | `1.0005x` | `0.8620x` | `0.8688x` |
| `development/immutable/persistent` | `1.0037x` `[0.9946, 1.0114]` | `1.0041x` | `1.0004x` | `1.1920x` | `1.1911x` |
| `development/diff/compare` | `1.0083x` `[1.0014, 1.0202]` | `1.0086x` | `0.9986x` | `0.7341x` | `0.7254x` |

## Held-out lane (10 cases, 30 natural pairs)

| Case | Wall ratio (95% CI) | Band | Insns | Status |
| --- | ---: | ---: | ---: | --- |
| `held-out/d3-array/aggregate` | **`0.8016x`** `[0.7958, 0.8082]` | `1.0739` | `0.8298x` | pass |
| `held-out/mobx/reactions` | `0.9561x` `[0.9523, 0.9640]` | `1.0492` | `0.9812x` | pass |
| `held-out/marked/render` | `0.9685x` `[0.9627, 0.9758]` | `1.0268` | `0.9775x` | pass |
| `held-out/mustache/render` | `0.9801x` `[0.9677, 0.9889]` | `1.0661` | `0.9997x` | pass |
| `held-out/decimal.js/arith` | `0.9818x` `[0.9751, 0.9894]` | `1.0268` | `1.0001x` | pass |
| `held-out/crypto-js/hash` | `0.9882x` `[0.9829, 0.9921]` | `1.0276` | `0.9998x` | pass |
| `held-out/acorn/parse` | `0.9890x` `[0.9847, 0.9972]` | `1.0268` | `0.9987x` | pass |
| `held-out/esprima/parse` | `0.9936x` `[0.9845, 0.9995]` | `1.0638` | `1.0003x` | pass |
| `held-out/handlebars/render` | `1.0022x` `[0.9946, 1.0136]` | `1.1142` | `0.9987x` | pass |
| `held-out/ramda/pipeline` | `1.0054x` `[1.0002, 1.0114]` | `1.0268` | `0.9986x` | pass |
| **Held-out geomean** | **`0.9648x`** `[0.9629, 0.9673]` | `1.0160` | — | **pass** |

## Local regressions (reported, non-blocking; zero persistent regressions)

- Two formal cases had natural-layout 30-block CIs above `wall_band`; both
  passed the K=6 panel as nonpersistent with flat instructions:
  - `external/kraken-1.1/audio-fft`: formal `1.0639x` `[1.0599, 1.0667]` vs
    band `1.0268`, K=6 `1.0252x` (`pass`, insns `1.0001x`).
  - `external/sunspider-1.0/date-format-tofte`: formal `1.0292x`
    `[1.0115, 1.0370]` vs band `1.0268`, K=6 `1.0215x` (`pass`, insns `0.9997x`).
- Ten additional formal cases had `lower > 1.0` while staying inside their
  bands with flat/lower instructions (`0.9986–1.0005x`): `broad/string_slice`
  (`1.0111x`), `external/kraken-1.1/imaging-darkroom` (`1.0108x`),
  `external/kraken-1.1/ai-astar` (`1.0102x`, K=6 `1.0270x`),
  `external/sunspider-1.0/access-binary-trees` (`1.0100x`),
  `sentinel/string_key_map_churn` (`1.0095x`, K=6 `1.0230x`),
  `broad/method_call` (`1.0090x`, K=6 `1.0240x`), `development/diff/compare`
  (`1.0083x`), `external/kraken-1.1/audio-beat-detection` (`1.0059x`),
  `broad/array_read` (`1.0051x`), `broad/global_read` (`1.0047x`).
- One single panel layout cell exceeded its lane ceiling (`2/broad` `1.0337 >
  1.0276`), resolved as nonpersistent (`broad` K=6 gm `0.9989x`, formal
  `0.9713x`).

## Peak RSS (15 alternating pairs, 13 development cases)

Rule: per-case median ratio `<= 1.10`, development geomean `<= 1.05`.
Result: **PASS** — `13/13` cases within `1.10`, development geomean **`1.001421`**.

| Case | Base median (B) | Cand median (B) | Ratio | Paired median [Q1, Q3] | Status |
| --- | ---: | ---: | ---: | ---: | --- |
| `development/d3-delaunay/tessellate` | 16,408,576 | 17,158,144 | `1.045681` | `1.0457` `[0.9171, 1.1163]` | ok |
| `development/js-yaml/document` | 19,140,608 | 19,230,720 | `1.004708` | `0.9983` `[0.9873, 1.0124]` | ok |
| `development/graphlib/paths` | 24,506,368 | 24,580,096 | `1.003009` | `1.0030` `[0.9732, 1.0030]` | ok |
| `development/moment/dates` | 19,177,472 | 19,185,664 | `1.000427` | `1.0004` `[0.9985, 1.0026]` | ok |
| `development/diff/compare` | 18,509,824 | 18,505,728 | `0.999779` | `1.0007` `[0.9946, 1.0020]` | ok |
| `development/big.js/arith` | 7,995,392 | 7,983,104 | `0.998463` | `0.9985` `[0.9919, 1.0051]` | ok |
| `development/immutable/persistent` | 37,105,664 | 37,048,320 | `0.998455` | `0.9980` `[0.9930, 1.0079]` | ok |
| `development/zod/validate` | 197,939,200 | 197,386,240 | `0.997206` | `0.9927` `[0.9902, 1.0021]` | ok |
| `development/jsonata/transform` | 35,708,928 | 35,532,800 | `0.995068` | `0.9942` `[0.9745, 1.0136]` | ok |
| `development/meriyah/parse` | 63,909,888 | 63,590,400 | `0.995001` | `0.9979` `[0.9924, 1.0051]` | ok |
| `development/papaparse/csv` | 57,114,624 | 56,803,328 | `0.994550` | `0.9965` `[0.9941, 1.0148]` | ok |
| `development/matter-js/simulate` | 24,109,056 | 23,973,888 | `0.994393` | `0.9944` `[0.9937, 1.0065]` | ok |
| `development/lodash/transform` | 55,484,416 | 55,087,104 | `0.992839` | `0.9946` `[0.9859, 1.0009]` | ok |

## Conformance and diagnostic call attribution

- **CI (`51050033438`)**: `check` (including ELF layout audit), `compare-qjs`,
  `test262-subset`, and `value-repr-aarch64-linux` all passed on `c292c237`.
- **Test262 Coverage (`51053655339`)**: **`42,672 / 42,672`** configured pass
  (`53,572` total, `10,900` NG-config-skipped, `0` fail, `0` timeout, `0`
  not-run, **`0` actionable gaps**, `70` rust-pass/NG-nonpass).
- **Call attribution (diagnostic only)**: full 33-case before/after tables are
  recorded in [T086-call-attribution/README.md](T086-call-attribution/README.md).
  All seven Stage P forms flipped below QuickJS-NG (`try_in_loop` `10.06x ->
  0.60x`, `try_in_callee` `5.22x -> 0.48x`, `finally_in_callee` `5.99x ->
  0.71x`, `throw_catch` `0.26x -> 0.17x`, `default_param` `3.07x -> 0.62x`,
  `destructured_param` `6.90x -> 0.70x`, `rest_param` `1.67x -> 0.51x`).

## Lead merge decision (2026-12-22)

The lead merges Stage P. The plan named the overall and local gates before the
candidate was measured, and every overall gate, RSS and Test262 pass. The
target missed its payoff (`0.9804x` against `0.95x`) but is not slower, which is
the situation T069 was merged in. The `decide` receipt stays `rejected`; no
threshold, target or plan was changed. Stage P does not explain the remaining
`jsonata/transform` gap (`1.92x` QuickJS-NG): the profile puts `97.8%` of it in
promise jobs and generator resumption, which no T086 stage covers.
