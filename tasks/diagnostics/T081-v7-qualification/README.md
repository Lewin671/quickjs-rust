# T081: layout policy v7 qualification record

Produced by `20261210T131723Z-t081-qualify` on the iMac, 2026-12-10, from the
twelve jobs named in [T081](../../archive/T081-cgu1-layout-policy-v7.md). The frozen
inputs are [calibration-plans/T081.json](../../calibration-plans/T081.json) and
the [job plan](../T081-jobplan/README.md).

## Summary

`benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json`, sha256
`ac5ce05494576fb902d3b8097f2de1fa3d99dd2af3f277a7ce596d87b34fe941`, qualified on
the first attempt with `failures: []`, carrying v6's `held_out_rule`
(`six-layout-persistence-v4`) and `formal_precision_rule`
(`threshold-median-v2`) forward. No power continuation was needed at any stage:
all three pilots exited `0` and the formal power manifest is
`{"continuations": []}`.

**Instruction bands — the point of the exercise.** Per-case `instruction_band`
median `1.00690 -> 1.00080`, an `8.6x` tightening, and **`85` of `86` cases now
sit at or below the `1.01` floor that `layout_rule.py:56` already applied**.
Held-out is `1.00690 -> 1.00080` with `9/9` under the floor.

That last fact is about resolution, **not about the gate**, and an earlier
wording here claimed otherwise. `layout_rule.py:56` takes
`max(1.01, instruction_band)`; the band exceeded `1.01` for `2` of `86` cases
under v6 and for `1` under v7, so the effective per-case instruction gate was
`1.01` before and is `1.01` now. The `1.0069` median was never the gate for the
other `84` cases. What changed is what a sub-`1%` figure *means*.

In practice: a per-case instruction ratio off `1.000` by more
than `0.08%` now means changed work. Under v6 anything under `0.69%` was
unattributable, and establishing that twice cost a day each
([Stage 17](../../proposals/T077-exec-core-stage17.md)'s `hash-map 1.0013i`,
[Stage 18](../../proposals/T077-exec-core-stage18.md)'s `array_allocation 1.00860i`).

**Wall bands tightened too, against first appearances.** The summary statistic
is misleading: the maximum rose (`1.11317 -> 1.27602`) while the **median fell**
(`1.05013 -> 1.03412`), and only `5` of `86` widened by more than `2%`. The
maximum is one case: `broad/array_allocation 1.0501 -> 1.2760`. The largest
tightenings are `external/kraken-1.1/audio-dft 1.1117 -> 1.0268` and
`broad/global_read 1.1132 -> 1.0454` — the latter being the case Stages 15-17
repeatedly had to carry.

| lane ceiling | v6 | v7 |
| --- | ---: | ---: |
| broad | `1.01681` | `1.02758` |
| sentinel | `1.01867` | `1.01672` |
| development | `1.00935` | `1.00620` |
| external | `1.00580` | `1.00973` |
| portfolio | `1.00685` | `1.01486` |
| held-out | `1.01869` | `1.01283` |

`broad`, `external` and `portfolio` loosened; `sentinel`, `development` and
`held-out` tightened. The loosening traces to the handful of widened cases,
chiefly `array_allocation`, whose placement sensitivity is now `27.6%` across
layouts. That is the same case whose Stage 18 drift the lead first misattributed
and whose real cause is `ArrayRef::with_storage` constructing and dropping an
always-empty `holes: BTreeSet` on every array literal (`2.88M` times). Removing
that is now worth doing for a second reason: it is what sets the `broad` lane's
wall ceiling.

**What this data cannot say.** The recipe and the offsets changed in one
calibration, deliberately, so the wall changes are not attributable to either
alone from these numbers. Only the bridge separates them.

**Two deliberate consequences, not oversights.** The nine frozen
`tasks/performance-units/*.json` plans still name v6 and cannot run under the
new recipe: `load_policy(live=True)` raises `host/recipe mismatch:
recalibration required`, which is a loud and correct failure, and those plans
are frozen evidence that must not be edited. `tools/benchmark/quick_triage.py`
stays pinned to v5 for the same reason — its controls were fixed before its
first run, so it is a frozen instrument, and repointing it would destroy its own
comparability.

**Cost, measured.** Twelve jobs, about `2.4 h` of host time against the plan's
`4.5 h` estimate. Build time `46 s` per variant under `cgu=1`.

**Two findings worth more than the bands.** `scripts/lib.sh` cached built
binaries under a directory *labelled* `fat16` that nothing validated against
`RUST_RECIPE`, so the first `cgu=1` formal A/A would have silently measured a
cached `cgu=16` binary under a `cgu=1` attestation. The cache is now keyed on a
recipe digest; the host run proves it, building under
`recipe-9ed3ca6e3e43` with no `fat16` directory present. And the first build
matrix failed on `body_drift` in `atomics_notify`, which turned out to be
`otool` mis-decoding data as an `xbegin` whose absolute operand the normalizer
left raw; `xbegin` completes the closed set of mnemonics whose absolute operand
is a code target.


## Per-case band comparison, v6 -> v7

| case | insn v6 | insn v7 | wall v6 | wall v7 |
| --- | ---: | ---: | ---: | ---: |
| `broad/array_allocation` | `1.0069` | `1.0008` | `1.0501` | `1.2760` |
| `broad/array_dynamic_read` | `1.0069` | `1.0008` | `1.0501` | `1.0505` |
| `broad/array_index_of` | `1.0069` | `1.0008` | `1.0501` | `1.0657` |
| `broad/array_read` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `broad/array_write` | `1.0069` | `1.0008` | `1.0537` | `1.0268` |
| `broad/branch_arithmetic` | `1.0069` | `1.0008` | `1.0501` | `1.0833` |
| `broad/captured_read` | `1.0069` | `1.0008` | `1.0501` | `1.0422` |
| `broad/captured_write` | `1.0069` | `1.0008` | `1.0501` | `1.0418` |
| `broad/closure_allocation_call` | `1.0069` | `1.0008` | `1.0501` | `1.0667` |
| `broad/dynamic_method_call` | `1.0069` | `1.0008` | `1.1124` | `1.0884` |
| `broad/empty_loop` | `1.0069` | `1.0008` | `1.1117` | `1.1011` |
| `broad/function_call_reordered` | `1.0069` | `1.0008` | `1.0501` | `1.0378` |
| `broad/function_call_two_args` | `1.0069` | `1.0008` | `1.0582` | `1.0619` |
| `broad/global_read` | `1.0069` | `1.0008` | `1.1132` | `1.0454` |
| `broad/local_read` | `1.0069` | `1.0008` | `1.0870` | `1.0446` |
| `broad/many_locals_call` | `1.0069` | `1.0008` | `1.0501` | `1.1446` |
| `broad/math_abs` | `1.0069` | `1.0008` | `1.0501` | `1.0423` |
| `broad/method_call` | `1.0069` | `1.0008` | `1.0501` | `1.0670` |
| `broad/object_allocation` | `1.0069` | `1.0008` | `1.0501` | `1.0763` |
| `broad/plain_function_call` | `1.0069` | `1.0008` | `1.0501` | `1.0372` |
| `broad/property_dynamic_read` | `1.0069` | `1.0008` | `1.0880` | `1.0268` |
| `broad/property_read` | `1.0069` | `1.0008` | `1.0501` | `1.0422` |
| `broad/property_write` | `1.0069` | `1.0008` | `1.0501` | `1.0275` |
| `broad/string_slice` | `1.0069` | `1.0008` | `1.0817` | `1.0490` |
| `broad/top_level_function_call` | `1.0069` | `1.0008` | `1.0501` | `1.0541` |
| `development/big.js/arith` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `development/diff/compare` | `1.0069` | `1.0008` | `1.0991` | `1.0481` |
| `development/graphlib/paths` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `development/immutable/persistent` | `1.0069` | `1.0008` | `1.0762` | `1.0315` |
| `development/js-yaml/document` | `1.0069` | `1.0008` | `1.0501` | `1.0282` |
| `development/lodash/transform` | `1.0069` | `1.0008` | `1.0677` | `1.0268` |
| `development/matter-js/simulate` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `development/meriyah/parse` | `1.0069` | `1.0013` | `1.0719` | `1.0286` |
| `development/moment/dates` | `1.0069` | `1.0008` | `1.0501` | `1.0383` |
| `development/papaparse/csv` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/jetstream3-js-subset/cdjs` | `1.0069` | `1.0026` | `1.0501` | `1.0268` |
| `external/jetstream3-js-subset/gaussian-blur` | `1.0069` | `1.0008` | `1.0501` | `1.0323` |
| `external/jetstream3-js-subset/hash-map` | `1.0069` | `1.0008` | `1.0501` | `1.0358` |
| `external/jetstream3-js-subset/raytrace-public-class-fields` | `1.0069` | `1.0008` | `1.0501` | `1.0682` |
| `external/jetstream3-js-subset/stanford-crypto-aes` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/kraken-1.1/ai-astar` | `1.0069` | `1.0008` | `1.0630` | `1.0441` |
| `external/kraken-1.1/audio-beat-detection` | `1.0121` | `1.0019` | `1.0501` | `1.0564` |
| `external/kraken-1.1/audio-dft` | `1.0069` | `1.0008` | `1.1117` | `1.0268` |
| `external/kraken-1.1/audio-fft` | `1.0069` | `1.0008` | `1.0721` | `1.0268` |
| `external/kraken-1.1/audio-oscillator` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/kraken-1.1/imaging-darkroom` | `1.0069` | `1.0013` | `1.0703` | `1.0461` |
| `external/kraken-1.1/imaging-desaturate` | `1.0069` | `1.0010` | `1.0643` | `1.0789` |
| `external/kraken-1.1/imaging-gaussian-blur` | `1.0069` | `1.0008` | `1.0507` | `1.0495` |
| `external/kraken-1.1/json-parse-financial` | `1.0069` | `1.0010` | `1.0501` | `1.0505` |
| `external/kraken-1.1/json-stringify-tinderbox` | `1.0069` | `1.0127` | `1.0501` | `1.0286` |
| `external/kraken-1.1/stanford-crypto-aes` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/kraken-1.1/stanford-crypto-ccm` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/kraken-1.1/stanford-crypto-pbkdf2` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/kraken-1.1/stanford-crypto-sha256-iterative` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/3d-cube` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/3d-morph` | `1.0069` | `1.0008` | `1.0501` | `1.0299` |
| `external/sunspider-1.0/3d-raytrace` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/access-binary-trees` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/access-fannkuch` | `1.0069` | `1.0008` | `1.0501` | `1.0341` |
| `external/sunspider-1.0/access-nbody` | `1.0069` | `1.0008` | `1.0501` | `1.0674` |
| `external/sunspider-1.0/access-nsieve` | `1.0069` | `1.0010` | `1.0501` | `1.0519` |
| `external/sunspider-1.0/bitops-3bit-bits-in-byte` | `1.0069` | `1.0008` | `1.0501` | `1.0414` |
| `external/sunspider-1.0/bitops-bits-in-byte` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/bitops-bitwise-and` | `1.0069` | `1.0008` | `1.0501` | `1.0351` |
| `external/sunspider-1.0/bitops-nsieve-bits` | `1.0069` | `1.0008` | `1.0501` | `1.0526` |
| `external/sunspider-1.0/controlflow-recursive` | `1.0069` | `1.0008` | `1.0501` | `1.0416` |
| `external/sunspider-1.0/crypto-aes` | `1.0069` | `1.0010` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/crypto-md5` | `1.0069` | `1.0008` | `1.0501` | `1.0315` |
| `external/sunspider-1.0/crypto-sha1` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/date-format-tofte` | `1.0069` | `1.0013` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/date-format-xparb` | `1.0069` | `1.0009` | `1.0501` | `1.0374` |
| `external/sunspider-1.0/math-cordic` | `1.0069` | `1.0008` | `1.0501` | `1.0363` |
| `external/sunspider-1.0/math-partial-sums` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/math-spectral-norm` | `1.0069` | `1.0008` | `1.0501` | `1.0342` |
| `external/sunspider-1.0/regexp-dna` | `1.0163` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/string-base64` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/string-fasta` | `1.0069` | `1.0008` | `1.0501` | `1.0270` |
| `external/sunspider-1.0/string-tagcloud` | `1.0069` | `1.0023` | `1.0501` | `1.0268` |
| `external/sunspider-1.0/string-unpack-code` | `1.0069` | `1.0043` | `1.0501` | `1.0402` |
| `external/sunspider-1.0/string-validate-input` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `sentinel/capturing_closure_call` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `sentinel/heterogeneous_property_read` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `sentinel/polymorphic_call_site` | `1.0069` | `1.0008` | `1.0501` | `1.0795` |
| `sentinel/prototype_method_call` | `1.0069` | `1.0008` | `1.0501` | `1.0269` |
| `sentinel/recursive_call_tree` | `1.0069` | `1.0008` | `1.0501` | `1.0432` |
| `sentinel/string_key_map_churn` | `1.0069` | `1.0008` | `1.0822` | `1.0289` |
| `held-out/acorn/parse` | `1.0082` | `1.0009` | `1.0501` | `1.0268` |
| `held-out/crypto-js/hash` | `1.0069` | `1.0008` | `1.0501` | `1.0276` |
| `held-out/d3-array/aggregate` | `1.0069` | `1.0008` | `1.0501` | `1.0739` |
| `held-out/decimal.js/arith` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
| `held-out/esprima/parse` | `1.0069` | `1.0052` | `1.0571` | `1.0638` |
| `held-out/handlebars/render` | `1.0069` | `1.0008` | `1.0665` | `1.1142` |
| `held-out/marked/render` | `1.0069` | `1.0034` | `1.0501` | `1.0268` |
| `held-out/mustache/render` | `1.0069` | `1.0008` | `1.0678` | `1.0661` |
| `held-out/ramda/pipeline` | `1.0069` | `1.0008` | `1.0501` | `1.0268` |
