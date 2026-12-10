# T081 Runnable Recalibration Job Plan — `codegen-units=1` & Layout Policy v7

**Base revision**: `main` `240ddcd0` (`crates/` unchanged since Stage 18 merge `94efda72`).
**Target policy**: `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json` (`codegen-units=1`, `OFFSETS = (0, 16, 32, 240, 512, 1008)`, `measurement_schedule = case-shards-v1 / workers=4`, `formal_lane_schedule = workers-4`, `held_out_rule = six-layout-persistence-v4`, `formal_precision_rule = threshold-median-v2`).
**Host verified read-only (2026-12-10)**: `iMac20,1` (`192.168.7.165`), `45 GiB` free on `/System/Volumes/Data` (`44.6 GiB` post-prune), Spotlight `Indexing disabled.`, `com.apple.photoanalysisd => true`, `com.apple.mediaanalysisd => true`.

---

## 0. Audit of T081 Decisions & Pre-Queue Code Prerequisites (Read Before Queueing)

### 0.1 Offset `32` & `mod 64` Phase Argument — Verified Valid & Strictly Better
- **Legality**: `layout_variants.py:64-68` emits `.p2align 4` followed by `_qjs_layout_noise_pad: .space 32, 0x90`. Because `-Cllvm-args=-align-all-functions=4` aligns every function to 16 bytes, `32` produces an exact 32-byte section-relative shift with zero alignment rounding. `layout_variant_audit.py:122-124` requires `text_shift % 4096 == 0`, `pad <= relative_shift < pad + 32`, `shift % 16 == 0`, and `padding_bytes[:pad] == b'\x90' * pad` (reading `max(OFFSETS) = 1008` bytes). Offset `32` satisfies every check.
- **Phase balance (`mod 64`, `mod 32`, and Comet Lake DSB 32B half-line parity)**:
  - Old `(0, 16, 64, 240, 512, 1008)`: `mod 64` = `{0, 16, 0, 48, 0, 48}` (counts `3/1/0/2`, phase `32` absent); `mod 32` = `3/3`; 32-byte half-line bit `(offset // 32) % 2` = **`4/2`** (`0, 16, 64, 512` vs `240, 1008`).
  - New `(0, 16, 32, 240, 512, 1008)`: `mod 64` = `{0, 16, 32, 48, 0, 48}` (counts `2/1/1/2`, all four phases covered); `mod 32` = `3/3`; 32-byte half-line bit = **`3/3`** (`0, 16, 512` vs `32, 240, 1008`).
  - Minor precision note: `64` was not *strictly* identical to `0` on L1I/DSB set indexing (`+1` cache line vs `+0`), but `512` (`+8` lines at `mod 64 == 0`), `240` (`+3` lines), and `1008` (`+15` lines) already cover multi-set shifts while `mod 64 == 32` had zero coverage. `64 -> 32` is strictly the right swap.

### 0.2 Pipeline Choice: Use `layout_schedule_calibration.py` (T060 Workers-4), NOT `layout_qualification.py`
`tools/benchmark/layout_qualification.py` is the legacy **v2 serial 76-case** qualifier: it omits `development`, writes v2-only held-out bands (no `instruction_band`, no `held_out_rule`), and rejects an 86-case formal bundle (`set(formal) != set(seed['cases'])` at line 55). Policy v7 **must** use the T060 workers-4 86+9-case pipeline: `layout_schedule_calibration.py` → `layout_schedule_bands.py` → `layout_schedule_publish.py` → `layout_schedule_qualification.py`.

### 0.3 Six Landmines Found by Audit & Scratch Dry Run (Must Land on Calibration Branch Before Job 0)
All six were confirmed against `240ddcd0` before touching the iMac. Fixing them on the calibration branch `agent/t081-cgu1-policy-v7/<owner>` (commit `<CAL_SHA>`) prevents silent mis-measurement and post-4-hour qualification crashes:

1. **`scripts/lib.sh:122` — stale `cgu=16` binary cache collision (CRITICAL)**:
   `qjs_build_revision` caches executables solely by directory name: `cache="$root/target/perf-loop/compiler-fat16-abort-v1"`, returning early if `rev-$sha/qjs` exists without checking `RUST_RECIPE`. If `94efda72` (or any revision) is cached there from a `cgu=16` build, `perf-compare.sh` inside `--stage formal` will **silently measure a `cgu=16` binary** under a `cgu=1` host attestation. **Fix**: bump to `compiler-fat1-abort-v1` on `<CAL_SHA>`.
2. **`tools/benchmark/layout_schedule_publish.py:47` — `--stage qualify` crash after 4.5 h (CRITICAL)**:
   `parent = load_policy(Path(plan['parent_policy']), plan['parent_sha256'])` uses the default `live=True`. That worked in T060 only because v4 and v5 shared `OFFSETS` and `RUST_RECIPE`. On v6 → v7, `load_policy(..., live=True)` will crash with `layout policy offsets mismatch` AND `layout policy host/recipe mismatch`. **Fix**: pass `live=False`.
3. **`tools/benchmark/layout_policy.py:102` — historical v1–v6 policies unloadable under new `OFFSETS`**:
   `if policy.get('offsets') != list(OFFSETS):` runs unconditionally even when `live=False`, breaking 5 unit tests and every historical v1–v6 policy load. **Fix**: require `policy.get('offsets') == list(OFFSETS)` when `live=True`, and allow `in (list(OFFSETS), [0, 16, 64, 240, 512, 1008])` when `live=False`.
4. **`tools/benchmark/layout_schedule_qualification.py:65-67` & `layout_schedule_publish.py:97-100` — v6 `formal_precision_rule` & output filename**:
   `layout_schedule_qualification.qualify` currently emits the v5 schema *without* `"formal_precision_rule": "threshold-median-v2"` and `"formal_precision_validation": "tasks/archive/T062-formal-precision-rule.md"`, and `layout_schedule_publish.py:99-100` writes `policy-v5.json`/`.sha256` with `compare_bands` keys `'v4'`/`'v5'`. **Fix**: carry forward `formal_precision_rule` + `formal_precision_validation` (confirming v7 keeps v6's two-look exact median formal rule) and parameterize or update the output filename/comparison keys (`policy-v7.json` / `.sha256`, `v6` / `v7`).
5. **`Cargo.toml:38` vs `tools/benchmark/tests/test_build_cache.py:107-117`**:
   `test_hosted_overrides_match_workspace_release_recipe` asserts `RUST_RECIPE["cargo_args"]` matches `Cargo.toml` `[profile.release]`. Switching `build_cache.py:48` to `codegen-units=1` fails this test (`AssertionError: 1 != 16 : codegen-units`) unless `Cargo.toml:38` is also updated to `codegen-units = 1` (recommended, preserving T047's workspace/harness parity) or the test is explicitly relaxed.
6. **Protocol aggregate hashes (`benchmarks/analysis.json`, `benchmarks/resource-analysis.json`, `benchmarks/performance-policy.json`, `tools/benchmark/tests/test_resource_schema.py:88`)**:
   Because `tools/benchmark/layout_identity.py` is listed in `analysis.json:21`, `resource-analysis.json:14`, and `performance-policy.json:95`, editing `OFFSETS` in `layout_identity.py` invalidates all three `aggregate_sha256` digests, all three `gates.{nightly,release,pr_sentinel}.activation_prerequisites.required_protocol_sha256` blocks in `performance-policy.json`, and the hardcoded SHA-256 literal at `test_resource_schema.py:88`. (Expand `tasks/T081-cgu1-layout-policy-v7.md` §Scope to include `Cargo.toml`, `benchmarks/analysis.json`, `benchmarks/resource-analysis.json`, and `benchmarks/performance-policy.json`.)

> **Branch setup before Job 0**: Create `agent/t081-cgu1-policy-v7/<owner>` from `240ddcd0`, commit the six prerequisites above + `build_cache.py` (`codegen-units=1`) + `layout_identity.py` (`OFFSETS = (0, 16, 32, 240, 512, 1008)`) as **`<CAL_SHA>`**. Do **not** touch any of the 5 files hashed by `host_identity()['manifests']` (`benchmarks/manifest.json`, `benchmarks/generic-sentinels-manifest.json`, `benchmarks/external-preview.json`, `benchmarks/held-out-preview.json`, `rust-toolchain.toml`).

---

## 1. Ordered Job List (Fail-Fast Sequence)

All commands run from a quickjs-rust checkout with `/Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh` (abbreviated `IMAC=./../scripts/imac-bench.sh` or full path `/Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh`).

### Why `imac-bench.sh run` (Not `compare`) for Every Job — Including Formal A/A
`imac-bench.sh compare` only runs `scripts/perf-compare.sh` and writes `$BENCH_OUT/bundle`. It does **not** write `host-attestation.json` (containing `host_identity()`, `platform.node()`, `monitor.anchor`, and `quieting_preflight()`), does **not** seal `load.json` via `Monitor.from_queue()` + `verify_formal_load`, does **not** write `result.json`, and does **not** wrap `max_load_replacements=3`. `layout_schedule_calibration --stage formal` (via `layout_schedule_publish.formal_stage`) performs all of those around `./scripts/perf-compare.sh --base 94efda72 --candidate 94efda72 --blocks 30 --workers 4`. Therefore **every** job uses `imac-bench.sh run`.

### Single Band-Source Revision (`94efda72`)
T060 used two matrices (`153c1fe5` + `4c9f959e`) solely to reproduce v4's legacy serial band sources. Under `cgu=1` + new `OFFSETS`, no prior `cgu=1` matrix exists. Using a single frozen engine revision **`94efda7229...`** (`git rev-parse 94efda72`, identical `crates/` to `240ddcd0`) for `portfolio_source_revision`, `npm_source_revision`, and `formal_revision` means one reproducible 6-variant matrix feeds all three A2 lanes and all three pilots.

### Summary Schedule, Wall-Clock, Disk, & `--timing` Table

Wall-clock estimates come from the measured T060 workers-4 run on this exact `iMac20,1` (`20261018T044114Z..044649Z`), with build times adjusted `+19 s/variant` (`72 s` vs `53 s`) for `cgu=1`. Disk estimates come from `du -sh` / `df -h` on `20261018T044*` and `20261210T053635Z`/`063517Z`.

| # | Job Name | `--timing` | Tool / Stage | Consumes | Est. Wall | Peak Disk | Net Disk (pre-prune) |
| --- | --- | :---: | --- | --- | ---: | ---: | ---: |
| 0 | `t081-build-matrix` | **NO** | `layout_variants` (`94efda72`) | `<CAL_SHA>` + `94efda72` | ~8 min | ~1.35 GiB | ~0.66 GiB (`build`/`source` rm'd) |
| — | *(local commit)* | — | Commit `tasks/calibration-plans/T081.json` → `<PLAN_SHA>` | Job 0 `<IMG_SHA>` | 1 min | 0 | 0 |
| 1 | `t081-prepare` | **NO** | `layout_schedule_calibration --stage prepare` | Job 0 `matrix` | ~8 min | ~1.45 GiB | ~0.77 GiB (`build`/`source` rm'd) |
| 2 | `t081-a2-heldout` | **YES** | `--stage a2 --lane held-out` (workers=4, 5 pairs × 6) | Job 1 | ~19 min | ~85 MiB | ~71 MiB |
| 3 | `t081-heldout-estimator` | **YES** | `--stage estimator --lane held-out` (workers=4, 30 pairs) | Job 1 | ~18 min | ~20 MiB | ~14 MiB |
| 4 | `t081-a2-portfolio` | **YES** | `--stage a2 --lane portfolio` (workers=4, 5 pairs × 6) | Job 1 | ~36 min | ~115 MiB | ~96 MiB |
| 5 | `t081-a2-development` | **YES** | `--stage a2 --lane development` (workers=4, 5 pairs × 6) | Job 1 | ~41 min | ~90 MiB | ~72 MiB |
| 6 | `t081-seed` | **NO** | `--stage seed` | Jobs 2, 3, 4, 5 | ~5 s | <1 MiB | ~40 KiB |
| 7 | `t081-pilot-held-out` | **YES** | `--stage pilot --lane held-out` (workers=4, 30 pairs + power) | Jobs 1, 6 | ~18 min | ~20 MiB | ~14 MiB |
| 8 | `t081-pilot-portfolio` | **YES** | `--stage pilot --lane portfolio` (workers=4, 30 pairs + power) | Jobs 1, 6 | ~24 min | ~45 MiB | ~35 MiB |
| 9 | `t081-pilot-development` | **YES** | `--stage pilot --lane development` (workers=4, 30 pairs + power) | Jobs 1, 6 | ~39 min | ~25 MiB | ~15 MiB |
| 10 | `t081-formal-aa` | **YES** | `--stage formal` (`perf-compare.sh`, 30 blocks, workers=4) | Job 6 | ~60 min | ~0.75 GiB (1st `cgu=1` cache build) | ~41 MiB (+~0.65 GiB shared target cache) |
| 11 | `t081-formal-power` | **YES** | `--stage formal-power` (`layout_formal_continuation`) | Jobs 6, 10 | 0.5–5 min | ~10 MiB | <1 MiB |
| 12 | `t081-qualify` | **NO** | `--stage qualify` (`layout_schedule_publish.qualify_stage`) | Jobs 2–11 | ~2 min | ~5 MiB | ~300 KiB |
| 13a | `t081-bridge-xlayout` | **YES** | 7-offset fixed-offset `screen.py` (`cgu=1` vs `cgu=16`, 86 cases × 5 pairs) | Job 0 + `94efda72` | ~70 min | ~1.50 GiB | ~0.75 GiB (`build`/`source`/`binaries` rm'd) |
| 13b | `t081-bridge-formal-ng` *(opt.)* | **YES** | 30-block `cycle_trust compare` (`cgu=1` vs `cgu=16` vs `quickjs-ng`) | Job 0 `v0` + `cgu=16` `v0` | ~59 min | ~45 MiB | ~35 MiB |

**Totals**:
- **Core recalibration (Jobs 0–12)**: **~4.5 hours** wall-clock (`~274 min`, assuming 0 load replacements and T060-like power continuations); cumulative net disk **~2.45 GiB** (peak transient **~3.2 GiB** during Job 10's `compiler-fat1-abort-v1` cache build).
- **With Bridge (Jobs 13a + optional 13b)**: **~5.7 h** (13a only) or **~6.7 h** (13a + 13b); total cumulative net disk **~3.2 GiB** (peak **~4.0 GiB**).
- **Disk safety vs `44.6 GiB` free**: **No step threatens disk space** (total worst-case peak is <10% of the `44.6 GiB` free). Note that `imac-bench.sh prune --apply` after qualification will leave the v7 evidence jobs protected (cited in `policy-v7.json`) and reclaim only unprotected `.asm` files (Job 0 and Job 1 are not cited directly by `policy-v7.json` because `a2` copies binaries into `attempt0/{base0,cand0}`, so ~0.6 GiB of `.asm` from Jobs 0/1/13a is reclaimable after qualification).

---

### Exact Copy-Pasteable Invocations

Let `IMAC=/Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh`, `BASE=94efda72` (resolve full 40-char SHA first: `BASE_FULL=$(git rev-parse 94efda72)`), and `V6_SHA=$(cat benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v6.sha256)`.

#### Job 0 — `t081-build-matrix` (fail-fast `cgu=1` + offset-`32` build & static audit)
```sh
$IMAC run --ref <CAL_SHA> --with 94efda72 --name t081-build-matrix -- \
  'python3 -m tools.benchmark.layout_variants --revision 94efda72 --output "$BENCH_OUT/matrix" && rm -rf "$BENCH_OUT/matrix/build" "$BENCH_OUT/matrix/source"'
```
- **Check on exit 0**: Verify `variant2` has `"pad_bytes": 32`, `"section_relative_shift": 32`, `"declared_nops_verified": true`, `"body_drift": 0`, `"address_drift": 0`, and record:
  - `J0=<returned job id>`
  - `IMG_SHA=<variants[0].sha256 from $BENCH_QUEUE/$J0/out/matrix/identity.json>`

#### Local Step (between Job 0 and Job 1) — Freeze `tasks/calibration-plans/T081.json`
Commit `tasks/calibration-plans/T081.json` on top of `<CAL_SHA>` → **`<PLAN_SHA>`** (touches no file in `host_identity()['manifests']`, so `host_identity()` is byte-identical between `<CAL_SHA>` and `<PLAN_SHA>`):
```json
{
  "schema_version": 1,
  "measurement_schedule": {"kind": "case-shards-v1", "workers": 4},
  "parent_policy": "benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v6.json",
  "parent_sha256": "<V6_SHA>",
  "portfolio_source_revision": "<40-char SHA of 94efda72>",
  "portfolio_image": "<IMG_SHA>",
  "npm_source_revision": "<40-char SHA of 94efda72>",
  "npm_image": "<IMG_SHA>",
  "npm_matrix": "<J0>/out/matrix/identity.json",
  "formal_revision": "<40-char SHA of 94efda72>",
  "formal_lane_schedule": "workers-4",
  "max_load_replacements": 3
}
```

#### Job 1 — `t081-prepare` (reproducibility proof + equal-length role copies)
```sh
$IMAC run --ref <PLAN_SHA> --with 94efda72 --name t081-prepare -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage prepare && rm -rf "$BENCH_OUT/portfolio-matrix/build" "$BENCH_OUT/portfolio-matrix/source"'
```
- Record `J1=<returned job id>`. Confirms deterministic `cgu=1` build (`portfolio-matrix/variants[0].sha256 == IMG_SHA`) before spending any timing minutes.

#### Jobs 2–5 — Three Frozen A2 Lane Sources + Independent Held-Out 30-Pair Estimator (Shortest First)
```sh
# Job 2 (~19 min) — shortest A2 lane; fail-fast on quieting/monitor/counters
$IMAC run --ref <PLAN_SHA> --timing --name t081-a2-heldout -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage a2 --lane held-out --inputs "$BENCH_QUEUE/<J1>/out"'

# Job 3 (~18 min) — independent 30-pair held-out A/A envelope estimator (+ automatic power)
$IMAC run --ref <PLAN_SHA> --timing --name t081-heldout-estimator -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage estimator --lane held-out --inputs "$BENCH_QUEUE/<J1>/out"'

# Job 4 (~36 min) — 76-case broad/sentinel/external A2 (5 pairs x 6 layouts)
$IMAC run --ref <PLAN_SHA> --timing --name t081-a2-portfolio -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage a2 --lane portfolio --inputs "$BENCH_QUEUE/<J1>/out"'

# Job 5 (~41 min) — 10-case development A2 (5 pairs x 6 layouts)
$IMAC run --ref <PLAN_SHA> --timing --name t081-a2-development -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage a2 --lane development --inputs "$BENCH_QUEUE/<J1>/out"'
```
Record `J2`, `J3`, `J4`, `J5`.

#### Job 6 — `t081-seed` (Replay A2 + Estimator & Freeze v7 Bands BEFORE Qualification)
```sh
$IMAC run --ref <PLAN_SHA> --name t081-seed -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage seed \
    --a2 "$BENCH_QUEUE/<J4>/out" --a2 "$BENCH_QUEUE/<J5>/out" --a2 "$BENCH_QUEUE/<J2>/out" \
    --estimator "$BENCH_QUEUE/<J3>/out"'
```
Record `J6`. **Inspect `$BENCH_QUEUE/<J6>/out/seed.json` before queueing Jobs 7–12**: verify `cases[*].instruction_band` collapsed from `1.0069` toward `1.000–1.001` (below the `1.01` floor in `layout_rule.py:56`), and confirm every wall band and lane ceiling is sane. Once frozen, `seed.json` is never modified or widened.

#### Jobs 7–9 — Fresh 30-Pair Qualification A/A Pilots (Automatic Power Continuation Inside Each Job)
```sh
# Job 7 (~18 min)
$IMAC run --ref <PLAN_SHA> --timing --name t081-pilot-held-out -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage pilot --lane held-out \
    --inputs "$BENCH_QUEUE/<J1>/out" --seed "$BENCH_QUEUE/<J6>/out/seed.json"'

# Job 8 (~24 min)
$IMAC run --ref <PLAN_SHA> --timing --name t081-pilot-portfolio -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage pilot --lane portfolio \
    --inputs "$BENCH_QUEUE/<J1>/out" --seed "$BENCH_QUEUE/<J6>/out/seed.json"'

# Job 9 (~39 min)
$IMAC run --ref <PLAN_SHA> --timing --name t081-pilot-development -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage pilot --lane development \
    --inputs "$BENCH_QUEUE/<J1>/out" --seed "$BENCH_QUEUE/<J6>/out/seed.json"'
```
Record `J7`, `J8`, `J9`.

#### Jobs 10–11 — Canonical 30-Block Workers-4 Formal A/A & Automatic Formal Power Continuation
```sh
# Job 10 (~60 min) — requires --with 94efda72 so perf-compare.sh can build 94efda72
$IMAC run --ref <PLAN_SHA> --with 94efda72 --timing --name t081-formal-aa -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage formal \
    --seed "$BENCH_QUEUE/<J6>/out/seed.json"'

# Job 11 (~0.5-5 min) — automatic continuation for any formal case with h > 3%
$IMAC run --ref <PLAN_SHA> --timing --name t081-formal-power -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage formal-power \
    --seed "$BENCH_QUEUE/<J6>/out/seed.json" --formal "$BENCH_QUEUE/<J10>/out"'
```
Record `J10`, `J11`.

#### Job 12 — `t081-qualify` (Full Raw Replay & Policy Emission)
```sh
$IMAC run --ref <PLAN_SHA> --name t081-qualify -- \
  'python3 -m tools.benchmark.layout_schedule_calibration --plan tasks/calibration-plans/T081.json --stage qualify \
    --seed "$BENCH_QUEUE/<J6>/out/seed.json" \
    --formal "$BENCH_QUEUE/<J10>/out" --formal-power "$BENCH_QUEUE/<J11>/out" \
    --estimator "$BENCH_QUEUE/<J3>/out" \
    --pilot "$BENCH_QUEUE/<J8>/out" --pilot "$BENCH_QUEUE/<J9>/out" --pilot "$BENCH_QUEUE/<J7>/out" \
    --a2 "$BENCH_QUEUE/<J4>/out" --a2 "$BENCH_QUEUE/<J5>/out" --a2 "$BENCH_QUEUE/<J2>/out"'
```
- Exit `0` iff `qualified: true` and `failures: []`; exit `3` if unqualified. Fetch `$BENCH_QUEUE/<J12>/out/` and inspect `qualification.json` + `band-comparison.json`. Publish `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json` (+ `.sha256`) only on exit `0`, in the same commit that switches `build_cache.py`, `Cargo.toml`, `layout_identity.py`, `scripts/lib.sh`, `layout_policy.py`, `layout_schedule_publish.py`/`layout_schedule_qualification.py`, and the hash manifests.

---

## 2. `--timing` Specification per Job

`imac-bench.sh run` defaults to `TIMED=0` (no 60-second quiet-host wait, and **no `intruders.log` created**). Every collector that calls `pair_disturbance.Monitor.from_queue()` reads `$BENCH_OUT/../intruders.log` at `snapshot()` time; running without `--timing` causes a guaranteed `FileNotFoundError` *after* wasting the entire measurement window (the exact failure mode of `20261210T063517Z-t077-s18-heldout`).

| Job(s) | `--timing` | Reason |
| --- | :---: | --- |
| `t081-build-matrix`, `t081-prepare` | **NO** | Pure build + Mach-O static audit (`layout_variants.py`, `clone_matrix`); never instantiates `Monitor` or reads `intruders.log`. |
| `t081-seed`, `t081-qualify` | **NO** | Pure offline replay + bootstrap statistics on already-sealed files; never instantiates `Monitor`. |
| `t081-a2-heldout`, `t081-a2-portfolio`, `t081-a2-development` | **YES** | Calls `layout_development_a2.collect` → `Monitor.from_queue()` + `verify_run`. |
| `t081-heldout-estimator`, `t081-pilot-held-out`, `t081-pilot-portfolio`, `t081-pilot-development` | **YES** | Calls `layout_calibration.collect` → `Monitor.from_queue()` + `verify_run`, and automatically runs `layout_continuation.collect` (which also calls `Monitor.from_queue()`). |
| `t081-formal-aa` | **YES** | Calls `formal_stage` → `Monitor.from_queue()` + `verify_formal_load` (any heavy sample invalidates the whole formal run). |
| `t081-formal-power` | **YES** | If any formal case has `h > 3%`, `layout_formal_continuation.collect` calls `Monitor.from_queue()` + `verify_formal_load`. **Must pass `--timing`** even though it exits quickly if 0 cases extend. |
| `t081-bridge-xlayout`, `t081-bridge-formal-ng` | **YES** | Produces published v6→v7 wall conversion figures; needs quiet-host gating and `intruders.log` audit trail. |

---

## 3. `--band-context`, `--screen-context`, and `--pilot-context`

### Why `--band-context` and `--screen-context` Do Not Appear on the v7 CLI
1. `--band-context` and `--screen-context` are CLI flags of **`tools/benchmark/layout_qualification.py`** (the legacy v2 serial 76-case qualifier). As shown in §0.2, `layout_qualification.py` cannot qualify v7 (it excludes `development` and `held_out_rule`).
2. The workers-4 v5/v7 pipeline (`layout_schedule_bands.py` + `layout_schedule_publish.py` + `layout_schedule_qualification.py`) does **not** accept `--band-context` or `--screen-context`; it enforces direct exact equality `p['host'] == packets[0]['host']` (`layout_schedule_bands.py:67-71`), `pilot['host'] == seed['host']` (`layout_schedule_qualification.py:18`), and `host['host'] == seed['host']` (`layout_schedule_qualification.py:91`).

### Where `verify_host_inputs(..., context)` *Does* Run in v7, and What the Revision Must Be
`layout_continuation.collect` (`layout_continuation.py:88-92`) calls `verify_host_inputs(identity['host'], host, context)`, where `context` is `--pilot-context`:
- When invoked automatically inside `layout_calibration.collect` (`layout_calibration.py:74`), `context` is set automatically to `git rev-parse HEAD` — i.e., **`<PLAN_SHA>`**.
- When invoked manually (e.g., resuming an interrupted screen continuation), `--pilot-context` must be **`<PLAN_SHA>`**.

**Why it must be `<PLAN_SHA>` (and why `verify_host_inputs` cannot bridge a recipe change)**:
Look at `layout_qualification.py:151-181`:
1. Line 154–156 compares **every non-`manifests` key** directly: `{k: v for k, v in recorded.items() if k != 'manifests'} != {k: v for k, v in current.items() if k != 'manifests'}`. That includes `recipe` (`codegen-units=1`), `rustc`, `cargo`, `linker`, `os`, `cpu`, `memory`, `build_environment`, and `cargo_configuration`. No `--*-context` revision can bridge a `cgu=16` vs `cgu=1` difference — it immediately raises `host attestation differs from calibration host`.
2. Line 159–181 iterates over `recorded['manifests']` (`benchmarks/manifest.json`, `benchmarks/generic-sentinels-manifest.json`, `benchmarks/external-preview.json`, `benchmarks/held-out-preview.json`, `rust-toolchain.toml`). If `sha == current['manifests'][name]`, it continues immediately without calling `git show`. Only if a manifest SHA differs does it replay `git show <context>:<name>` and verify the recorded SHA matches `<context>` and that only allowed metadata fields (`protocol` or external v2→v3 hang-detector metadata) changed.
3. Because every v7 job runs at `--ref <PLAN_SHA>` with identical `recipe` and untouched benchmark manifests, `recorded == current` holds identically across Jobs 0–12. If any `--band-context`, `--screen-context`, or `--pilot-context` flag is ever passed explicitly, it must be **`<PLAN_SHA>`** (a committed revision on the runner containing the exact manifests active during A2 and pilot collection).

---

## 4. Resumability & Failure-Recovery Matrix

| Failure At | Built-In Retry? | What Must Be Re-Run | Upstream Preserved? |
| --- | --- | --- | --- |
| Job 0 (`build-matrix`) | None | Fix build/audit issue, re-run Job 0. | Nothing spent yet (~8 min). |
| Job 1 (`prepare`) | None | Fix plan/reproducibility issue, re-run Job 1. | Job 0 preserved if image unchanged. |
| Job 2, 3, 4, or 5 (`a2-*` / `estimator`) | Automatic up to **3 load-only** replacements (`attempt0..attempt3`) inside the job for `DISTURBED:`. Non-load or >3 disturbed attempts fail the job. | Re-run **only that single failed job** (fresh job ID); pass new job ID to Job 6 (`seed`). | All other A2/estimator jobs and Jobs 0–1 remain valid. |
| Job 6 (`seed`) | None (3 s replay) | Fix invocation / re-run only the offending A2 or estimator job, then re-run Job 6. | All valid A2/estimator jobs remain valid. |
| Job 7, 8, or 9 (`pilot-*`) | Automatic up to **3 load-only** replacements for the pilot. If interrupted mid-power continuation, resume single case via `layout_continuation --previous ...` or re-run that single pilot job. | Re-run **only that single failed pilot job** (fresh job ID); pass new job ID to Job 12 (`qualify`). | Jobs 0–6 and the other two pilots remain valid. |
| Job 10 (`formal-aa`) | Automatic up to **3 whole-run load-only** replacements (`DISTURBED:` from `verify_formal_load`). | Re-run **only Job 10**, then Job 11 (`formal-power`) and Job 12 (`qualify`). | Jobs 0–9 remain valid. |
| Job 11 (`formal-power`) | Automatic up to **4 attempts per stage** (`stage{0,1}-attempt{0..3}`) per deficient case for `DISTURBED:`. | Re-run **only Job 11** (or resume a single case with `layout_formal_continuation --bundle ... --case <id> --previous <latest>`), then Job 12. | Jobs 0–10 remain valid. |
| Job 12 (`qualify`) — *infrastructure / replay error* | None (2 min replay) | Fix the broken input job only and re-run Job 12. | All other jobs remain valid. |
| Job 12 (`qualify`) — **`qualified: false` (valid A/A failure)** | **NEVER rerun favorably or widen `seed.json`.** | Record the unqualified artifact and diagnose the failure (e.g., lane escape, instruction event, or incomplete continuation). | Per contract, frozen seed is immutable. |
| **Host/manifest drift mid-run** (OS/rustc/Xcode upgrade or manifest edit) | None | **Full restart from Job 0** (`host_identity()` changed). | Nothing from the old host identity can mix with the new. |
| **Editing `T081.json` after Job 6** | None | Re-run **Job 6 (`seed`) + Jobs 7–12** (all check `seed['calibration_plan']` hash). | Jobs 0–5 remain valid if `source_images` are unchanged. |

---

## 5. Power & Continuation Procedure

### Trigger & Allocation Rule (`tools/benchmark/layout_power.py`)
Every qualification A/A case (screen pilots, held-out estimator, and canonical formal A/A) uses the bootstrap precision rule (**never** v6's `threshold-median-v2`, which `layout_formal_continuation.py:205` explicitly refuses for A/A bundles):
- Compute the 95% joint-block bootstrap CI (`20,000` draws, seed `0`) on the `base_n = 30` pilot paired ratios.
- A case is **deficient** iff `relative_half_width = max(ratio/lower - 1, upper/ratio - 1) > 0.03` (3%).
- **Stage 0 (predicted count)**: `n_pred = min(240, max(30, ceil(30 * (h / 0.03)^2)))`. Append exactly `n_pred - 30` new pairs/blocks using the original immutable binaries, original iteration calibration, original case shard, and absolute attempt/block index, retaining all 30 pilot observations.
- **Stage 1 (cap escalation)**: If after `n_pred` pairs `h` is still `> 0.03` and `n_pred < 240`, append `240 - n_pred` pairs/blocks to reach `CAP = 240`.
- **At `CAP = 240`**: If still `h > 0.03`, `precision_record` sets `status = 'imprecise on this host'`. **This does NOT fail `qualify`** — `layout_schedule_qualification.py:35-36` fails only when `record is None` or `record['status'] == 'needs cap continuation'`. Instead, that case's wall band becomes diagnostic-only and forces `K=6` panels on every unit measuring it.
- **Lane statistics**: Always keep the original joint 30-pair / 30-block cohort (extended pairs update only per-case precision and instruction guards, never lane cohorts).

### What Continuation Jobs Look Like
1. **Screen pilots (`t081-heldout-estimator`, `t081-pilot-{held-out,portfolio,development}`)**: **Automatic inside the pilot job.** `layout_calibration.collect:75-89` finds all deficient cases, runs `layout_continuation.complete` in parallel (`workers=4`), writes each chain to `attempt<k>/power/<case>/continuation.json`, and seals `attempt<k>/power.json`. No separate queue job is needed unless interrupted mid-continuation; to manually finish a single interrupted case:
   ```sh
   $IMAC run --ref <PLAN_SHA> --timing --name t081-cont-case -- \
     'python3 -m tools.benchmark.layout_continuation \
       --pilot "$BENCH_QUEUE/<PILOT_JOB>/out/attempt0/screen.json" \
       --case "<lane/case_id>" \
       --previous "$BENCH_QUEUE/<PILOT_JOB>/out/attempt0/power/<case>/stage0/continuation.json" \
       --pilot-context <PLAN_SHA> --output "$BENCH_OUT/cont"'
   ```
2. **Formal A/A (`t081-formal-power`)**: **One dedicated automatic job** (Job 11 above) calling `layout_formal_continuation --bundle <formal>/bundle --output $BENCH_OUT/power` with `--timing`. It scans all 86 formal cases, runs Stage 0 (and Stage 1 to 240 if needed, with up to 4 whole-segment load retries per stage) for every case with `h > 0.03`, and writes `$BENCH_OUT/power/power.json` (empty `{"continuations": []}` if all 86 cases are already precise at 30 blocks).

### Expected Continuation Budget (from T060 Precedent on This Host)
- **T060 actuals** (`2026-10-18`, same `iMac20,1`, `workers=4`):
  - Screen pilots: **2 / 95 cases** extended (`broad/dynamic_method_call` `30 -> 38`, `sentinel/string_key_map_churn` `30 -> 39`); **0** held-out cases, **0** development cases, **0** cap-240 fallbacks; `< 2 min` extra inside `pilot-portfolio`.
  - Formal A/A: **1 / 86 cases** extended (`external/sunspider-1.0/bitops-3bit-bits-in-byte`, pilot `h = 3.59%`, `30 -> 44` blocks, final `h = 1.43%`); **29 seconds** total in `t060-formal-power`; **0** cap-240 fallbacks.
- **Budget for T081**: `cgu=1` eliminates cross-build CGU drift, not per-process OS jitter, so expect similar noise: **0–3 screen cases** (automatic inside Jobs 7–9, `+1–5 min`) and **0–2 formal cases** (automatic inside Job 11, **`~1–5 min`** typical; budget up to **`+15 min`** if one short case escalates to Stage 1 / cap 240). **Budget `1` formal-power job (Job 11) and `0` extra manual continuation jobs** in the normal path, with at most `1` replacement job if Job 11 hits >3 heavy-load clusters.

---

## 6. Bridge Measurement (`94efda72` Under v6 vs v7)

### Methodological Decision: Hold Offsets Fixed Using the 7-Offset Union `{0, 16, 32, 64, 240, 512, 1008}`
**Argument**:
1. **Never pair mismatched offsets (`cgu=1 @ 32` vs `cgu=16 @ 64`) in one ratio.** Pairing two different offsets injects a 32-byte alignment phase shift into `variant2` on top of the recipe change, making the v6→v7 ratio unattributable (especially on tight loops whose wall time swings 5–11% across `mod 32`/`mod 64` boundaries).
2. **Do not rely on natural offset `0` alone for wall conversion.** `cgu=1` changes function sizes and `-23/-58` spills in `run_frame_dispatch`/`Vm::dispatch`, so at offset `0` alone the two binaries sit at unrelated `mod 32`/`mod 64` alignments.
3. **Measure the 7-offset union `{0, 16, 32, 64, 240, 512, 1008}` on BOTH recipes** (`base = 94efda72 @ cgu=16`, `candidate = 94efda72 @ cgu=1`), pairing **matched offset `k` against matched offset `k`** (`0 vs 0`, `16 vs 16`, `32 vs 32`, `64 vs 64`, `240 vs 240`, `512 vs 512`, `1008 vs 1008`):
   - **Pure recipe conversion (offsets held fixed)**: compute per-case and per-lane medians over `new6 = {0, 16, 32, 240, 512, 1008}` AND independently over `old6 = {0, 16, 64, 240, 512, 1008}`. Both hold offsets strictly fixed; any disagreement between them isolates the exact `64 -> 32` offset-set sensitivity!
   - **Pure instruction conversion**: retired instructions are offset-invariant (verified by `layout_variant_audit`), so all 7 offsets give 7 independent checks of the exact `cgu=1 / cgu=16` instruction conversion factor per case and per lane.
   - **Incremental cost of 7 offsets vs 6**: only **+1** build (`~72 s` + `~53 s`) and **+1** screen pass (`~8 min`), i.e., **~10 min extra** to completely separate the recipe effect from the `64 -> 32` offset swap!
4. **Why `layout_panel.py` and `scripts/perf-compare.sh` cannot run the bridge directly**:
   - `layout_panel.py:46` raises `layout build host/recipe differs from measurement host` whenever `base['host'] != candidate['host']` (and `cgu=16 != cgu=1`).
   - `scripts/perf-compare.sh:79-80` builds both `--base` and `--candidate` using the current checkout's `RUST_RECIPE`, so passing `94efda72` to both builds two `cgu=1` binaries.
   - Therefore the bridge must build the `cgu=16` 7-variant set using `240ddcd0`'s `cgu=16` recipe (with a 1-line `OFFSETS` override in the job's inline python) and the `cgu=1` 7-variant set using `<PLAN_SHA>`'s `cgu=1` recipe (reusing Job 0's 6 variants + building only `64`, or building all 7 cleanly in equal-length directories `$W/cgu16` and `$W/cgu01`), then run **`tools.benchmark.screen`** (5 pairs × 86 cases × 7 offsets) — which takes arbitrary equal-length `--base`/`--candidate` paths without requiring matching recipes.

### Exact Bridge Invocations

#### Job 13a — `t081-bridge-xlayout` (Required: 86-Case × 7-Offset Matched-Offset Bridge, `cgu=1` vs `cgu=16`)
```sh
$IMAC run --ref <PLAN_SHA> --with 94efda72 --timing --name t081-bridge-xlayout -- '
set -euo pipefail
W="$BENCH_OUT/bridge"; mkdir -p "$W"
python3 - <<PY
from pathlib import Path
import tools.benchmark.build_cache as bc
import tools.benchmark.layout_identity as li
import tools.benchmark.layout_variants as lv

UNION = (0, 16, 32, 64, 240, 512, 1008)
li.OFFSETS = lv.OFFSETS = UNION

# 1. Build cgu=1 (candidate) 7-variant matrix at 94efda72
lv.build("94efda72", Path("$W/cgu01"))

# 2. Switch in-process recipe to cgu=16 and build cgu=16 (base) 7-variant matrix at 94efda72
bc.RUST_RECIPE["cargo_args"] = [
    a.replace("codegen-units=1", "codegen-units=16") for a in bc.RUST_RECIPE["cargo_args"]
]
lv.build("94efda72", Path("$W/cgu16"))
PY
rm -rf "$W/cgu01/build" "$W/cgu01/source" "$W/cgu16/build" "$W/cgu16/source"
for k in 0 1 2 3 4 5 6; do
  EXTRA=""; [ "$k" = "0" ] && EXTRA="--symbols 25"
  python3 -m tools.benchmark.screen \
    --base "$W/cgu16/binaries/variant${k}/qjs" \
    --candidate "$W/cgu01/binaries/variant${k}/qjs" \
    --pairs 5 $EXTRA --case broad --case sentinel --case external --case development \
    --json "$BENCH_OUT/bridge_v${k}.json"
done
# Retain variant0 binaries only if running Job 13b next; otherwise remove all binaries after screen:
rm -rf "$W/cgu01/binaries/variant"[1-6] "$W/cgu16/binaries/variant"[1-6]
'
```
- Note: `cgu01` and `cgu16` have **equal filesystem path length** (5 bytes each), preventing argv-length stack-address skew.
- Wall-clock: **~70 min** (7 × ~72 s + 7 × ~53 s ≈ 15 min builds + 7 × ~7.5 min 86-case 5-pair screens ≈ 53 min). Peak disk: **~1.5 GiB** (sequential builds if `rm -rf build source` runs right after each `lv.build`); net disk: **~0.75 GiB**.

#### Job 13b — `t081-bridge-formal-ng` (Optional: 30-Block Formal + QuickJS-NG Anchor at Offset `0`)
If you also want exact 30-block `cgu=1 / quickjs-ng` vs `cgu=16 / quickjs-ng` ratios measured in the same blocks (for converting Stage <= 18 NG-relative headline numbers):
```sh
$IMAC run --ref <PLAN_SHA> --timing --name t081-bridge-formal-ng -- '
set -euo pipefail
BASE_BIN="$BENCH_QUEUE/<J13A>/out/bridge/cgu16/binaries/variant0/qjs"
CAND_BIN="$BENCH_QUEUE/<J13A>/out/bridge/cgu01/binaries/variant0/qjs"
NG_BIN="$PWD/third_party/quickjs-ng/build/qjs"
SHA="$(git rev-parse 94efda72)"
NG_SHA="$(python3 -c "import json; print(json.load(open(\"benchmarks/manifest.json\"))[\"reference_engine\"][\"revision\"])")"
MANIFESTS=(); while IFS= read -r m; do MANIFESTS+=("$m"); done < <(python3 -m tools.benchmark.host_manifest)
R="$BENCH_OUT/receipts"; mkdir -p "$R"
python3 -m tools.benchmark.local_receipt --identity qjs-rust --revision "$SHA" --binary "$CAND_BIN" --manifest "${MANIFESTS[0]}" --output "$R/candidate.json" >/dev/null
python3 -m tools.benchmark.local_receipt --identity qjs-rust --revision "$SHA" --binary "$BASE_BIN" --manifest "${MANIFESTS[0]}" --output "$R/base.json" >/dev/null
python3 -m tools.benchmark.local_receipt --identity quickjs-ng --revision "$NG_SHA" --binary "$NG_BIN" --manifest "${MANIFESTS[0]}" --output "$R/quickjs-ng.json" >/dev/null
python3 -m tools.benchmark.cycle_trust compare \
  --candidate "$CAND_BIN" --candidate-receipt "$R/candidate.json" \
  --base "$BASE_BIN" --base-receipt "$R/base.json" \
  --quickjs-ng "$NG_BIN" --quickjs-ng-receipt "$R/quickjs-ng.json" \
  --manifest "${MANIFESTS[0]}" --sentinel-manifest "${MANIFESTS[1]}" \
  --blocks 30 --workers 4 --output-dir "$BENCH_OUT/bundle"
'
```
- Wall-clock: **~59 min**; peak/net disk: **~35–45 MiB**. (Skip if Job 13a's 86-case cross-layout ratios multiplied against Stage 18's `35c690bd`/`94efda72` NG numbers suffice.)

---

## 7. Local Dry Run & Exhaustive Audit of Hardcoded Offsets / `len == 6` / `cgu=16`

### 7.1 Scratch-Clone Dry-Run Results (Outside Repo in `/tmp/t081-dryrun*`, Cleaned Up After)
All runs used a clean `git clone --shared` of `main` `240ddcd0` — zero repo files were modified or committed:

| Dry-Run Configuration | `tools/benchmark/tests` (`unittest`) | `performance-policy-audit.sh` | `check-unit` (104 plans) | Findings |
| --- | --- | --- | --- | --- |
| **Baseline (`240ddcd0` unmodified)** | **`767/767` OK** (`92.8 s`) | OK | `104/104` pass | Clean baseline. |
| **`OFFSETS = (0, 16, 32, 240, 512, 1008)` only** | **`FAILED (failures=8, errors=65)`** (763 ran; 4 skipped in `TriageTests`) | **FAIL** (`analysis.protocol.aggregate_sha256` mismatch) | `104/104` pass | Exposed **two** real blockers: (1) `layout_policy.py:102` rejects historical v2–v6 policies with `ValueError: layout policy offsets mismatch` (5 errors: `test_v2_policy_bytes_and_inventory_remain_loadable`, `test_version_is_explicit_and_host_policy_bands_unchanged`, `test_published_v4_is_qualified_and_succeeds_v2_v3_held_out_gates`, `test_t058_screen1_natural_packet_is_a_lane_event_needing_the_panel`, `TriageTests.setUpClass`); (2) `layout_identity.py` is hashed by `benchmarks/analysis.json` (32 errors + 6 fails) and `benchmarks/resource-analysis.json` (26 errors) and `benchmarks/performance-policy.json` (2 fails). |
| **`OFFSETS` + `codegen-units=1` (`build_cache.py` + `Cargo.toml`) + `layout_policy.py:102` `live` guard + hash updates in `analysis.json`, `resource-analysis.json`, `performance-policy.json`** | **`766/767` pass, 1 failure** (`123.2 s`) | **OK** | **`104/104` pass** | The **sole** remaining failure is `tools/benchmark/tests/test_resource_schema.py:88`, which hardcodes the old `resource-analysis.json` SHA-256 literal `"3e266bed5136ec4bc29374df55d1b5a08e02996e69b7073138e822a3ac66eed3"`. Updating that literal yields **767/767 OK**. Note also that without updating `Cargo.toml:38`, `test_build_cache.py:107` (`test_hosted_overrides_match_workspace_release_recipe`) fails with `AssertionError: 1 != 16 : codegen-units`. |

**`tests/fixtures/layout-policy/a2-bands.json` check**: `a2-bands.json` contains `codegen-units=16` at line 357 (and no `offsets` key), and **passes every test untouched** because tests load it with `live=False` / mocked `host_identity()`. Do not edit `a2-bands.json`.

### 7.2 Complete Inventory: Hardcoded Offsets, `len(OFFSETS) == 6`, and `cgu=16` / `v5`

#### Places hardcoding the offset values `(0, 16, 64, 240, 512, 1008)` or individual offsets
| File & Line | What It Hardcodes | Action for T081 |
| --- | --- | --- |
| `tools/benchmark/layout_identity.py:18` | `OFFSETS = (0, 16, 64, 240, 512, 1008)` — **single source of truth in code** | Change `64 -> 32`; keep historical `(0, 16, 64, 240, 512, 1008)` tuple for `layout_policy.py` `live=False`. |
| `tools/benchmark/tests/test_layout_rule.py:308-316` | Uses `1008` in `test_section_page_relocation_preserves_declared_padding_and_function_bodies` | Safe (`1008` is unchanged). |
| `docs/layout-policy-artifacts.md:31` | Prose: `The fixed NOP sizes are natural/16/64/240/512/1008` | Update doc in Step 6 commit. |
| `benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v{1..6}.json` | Frozen `"offsets": [0, 16, 64, 240, 512, 1008]` | **Never edit** (immutable historical artifacts); guarded by `live=False` in `layout_policy.py:102`. |

#### Places assuming `len(OFFSETS) == 6` (Safe for T081 since `len` stays `6`, listed for completeness)
- `tools/benchmark/layout_development_a2.py:79, 94, 121, 156, 166, 168, 174` (`range(6)`, `range(1, 6)`, `len(value['panels']) != 6`)
- `tools/benchmark/layout_evidence.py:23, 39` (`len(evidence['panels']) not in (1, 6)`, `len(matrix['variants']) != 6`)
- `tools/benchmark/layout_formal.py:37, 41, 49, 97, 105, 118, 134, 145, 149` (`len(panels) != 6`)
- `tools/benchmark/layout_held_out_policy.py:40, 55, 57, 61` (`range(6)`, `range(1, 6)`)
- `tools/benchmark/layout_iteration.py:31` (`len(packets) == 6`)
- `tools/benchmark/layout_panel.py:26, 51, 78-79, 84, 90` (`len(variants) != 6`, `len(binaries) != 12`, `range(1, 6)`, `binaries[6+k]`, `variant[1-5]`)
- `tools/benchmark/layout_rule.py:26-27, 44, 158` (`len(panel) != 6`, `len(held_out_panel) != 6`)
- `tools/benchmark/layout_schedule_bands.py:20, 30, 32, 44` (`range(6)`, `range(1, 6)`)
- Tests: `test_case_health.py:64-72, 265-267`, `test_layout_evidence.py`, `test_layout_rule.py:332`, `test_layout_schedule_policy.py:38`.

#### Places hardcoding `codegen-units=16`, `fat16`, or `policy-v5`
| File & Line | What It Hardcodes | Action for T081 |
| --- | --- | --- |
| `tools/benchmark/build_cache.py:48` | `"--config=profile.release.codegen-units=16"` | Change to `codegen-units=1`. |
| `Cargo.toml:38` | `codegen-units = 16` (checked by `test_build_cache.py:107-117`) | Change to `codegen-units = 1` (or explicitly update test). |
| `scripts/lib.sh:122` | `compiler-fat16-abort-v1` revision-build cache path | **Must** bump to `compiler-fat1-abort-v1` before Job 10 (`formal-aa`). |
| `tools/benchmark/layout_schedule_publish.py:47, 97-100` | `load_policy(..., live=True)` default; writes `policy-v5.json`/`.sha256` | **Must** pass `live=False` at line 47; update output filename to `policy-v7.json`/`.sha256`. |
| `tools/benchmark/layout_schedule_qualification.py:65-67, 99` | Omits `formal_precision_rule`; `compare_bands` labels `v4`/`v5` | Carry forward `formal_precision_rule: threshold-median-v2` + `formal_precision_validation`; generalize `compare_bands` labels. |
| `tools/benchmark/quick_triage.py:25` | `POLICY = 'benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v5.json'` | Optional follow-up after v7 publishes (still loads cleanly once `layout_policy.py:102` allows historical offsets on `live=False`). |
| `tools/benchmark/precision_validation.py:91` | References frozen `v5` policy for T062 Monte Carlo study | Leave untouched (historical validation script). |
| `tools/benchmark/tests/test_resource_schema.py:88` | Literal SHA-256 of `benchmarks/resource-analysis.json` | Update to new digest after `layout_identity.py` changes. |
