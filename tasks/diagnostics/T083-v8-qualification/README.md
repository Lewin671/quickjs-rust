# T083 Policy v8 Qualification Chain & Publication Plan

## Executed Qualification Record (2026-12-13 — QUALIFIED, 0 Failures)

All five serialized `--timing` phases ran on iMac (`x86_64`, `fat1` `codegen-units=1` recipe, `workers-4`, tool fix `861bdbfe`) with **zero disturbance** and **zero retries**:

| Phase | Job ID | Elapsed | Outcome / Key Artifact |
| :---: | --- | ---: | --- |
| **1** | `20261213T050944Z-t083-v8-phase1` | 408 s | `seed.json` (`1055b72e3181b6d3a7a0b646aa75cfbb9a124a16d88a48274000147e2c10c6d1`), 87 cases (86 retained v7 identical) |
| **2** | `20261213T052934Z-t083-v8-phase2` | 313 s | 30-pair Dev11 A/A (`screen_sha256` `1a8f4d8a...`), **0 continuations** |
| **3** | `20261213T055818Z-t083-v8-phase3` | 1,804 s | 87-case 30-block `workers-4` formal A/A (`summary_sha256` `40584806...`), **0 intruder samples** (`formal-load.log` empty) |
| **4** | `20261213T064830Z-t083-v8-phase4` | 189 s | 1 continuation (`broad/array_allocation`, `power_sha256` `40f03369...`) |
| **5** | `20261213T065257Z-t083-v8-phase5` | 87 s | **`qualified: true`, `failures: []`, `live_load_verified: true`** |

- **Published policy**: `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v8.json`
- **Policy SHA-256**: `639016daf92c61fb3b4c4c16030148127627fa819bf4441465313cf5701bebb5`
- **Parent policy**: `imac-x86_64-rust1.95-fat1-layout-v7.json` (`ac5ce05494576fb902d3b8097f2de1fa3d99dd2af3f277a7ce596d87b34fe941`)
- **New case bands (`development/d3-delaunay/tessellate`)**: `instruction_band = 1.0008`, `wall_band = 1.0191759280929193`
- **Lane ceilings (`v7` vs `v8`)**:

| Lane | v7 Ceiling | v8 Ceiling | Delta |
| --- | ---: | ---: | --- |
| `broad` | `1.027583` | `1.027583` | unchanged |
| `sentinel` | `1.016718` | `1.016718` | unchanged |
| `external` | `1.009730` | `1.009730` | unchanged |
| `held-out` | `1.012834` | `1.012834` | unchanged |
| `development` | `1.006196` (10 cases) | `1.012004` (11 cases) | updated from 11-case A2 |
| `portfolio` | `1.014857` (86 cases) | `1.014655` (87 cases) | updated from 87-case A2 |

---

**Target policy**: `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v8.json`  
**Parent policy**: `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json` (`ac5ce05494576fb902d3b8097f2de1fa3d99dd2af3f277a7ce596d87b34fe941`)  
**Base commit audited**: `00b4a03b` (`main`, with `b61bbd12` and `65018e9b` already merged)  
**Recipe (unchanged from v7 `fat1`)**:
- `cargo_args`: `--locked --release -p qjs-cli --features agents --config=profile.release.opt-level=3 --config=profile.release.lto="fat" --config=profile.release.codegen-units=1 --config=profile.release.panic="abort"`
- `environment`: `CARGO_INCREMENTAL=0`, `CARGO_ENCODED_RUSTFLAGS="-Csymbol-mangling-version=v0\x1f-Cllvm-args=-align-all-functions=4"`
- `OFFSETS`: `(0, 16, 32, 240, 512, 1008)`
- `measurement_schedule`: `{"kind": "case-shards-v1", "workers": 4}`
- `formal_lane_schedule`: `"workers-4"`
- `held_out_rule`: `"six-layout-persistence-v4"` (9 held-out cases inherited unchanged from v7)
- `formal_precision_rule`: `"threshold-median-v2"` (inherited unchanged from v7)

---

## 0. Prerequisite Tooling Fix (Commit Before Queueing Phase 1)

Auditing `tools/benchmark/layout_development_a2.py` and `tools/benchmark/layout_development_qualification.py` at `00b4a03b` exposed **four root-cause blockers** that prevent the 5-phase chain from extending `v7` (the first already-development-enabled, workers-4, schedule-calibrated parent policy):

1. **`layout_development_qualification.py:123-125` hardcoded T055's v2 `a2-bands.json` fixture hash (`13e2148e...`)**: `v7` was calibrated under T081 `fat1` `workers-4` and records its 76-case portfolio A2 in `parent['evidence']['portfolio-a2']` (`0fe64158...`), not in T055's serial `fat16` `a2-bands.json`.
   - **Fix**: When `'portfolio-a2' in parent.get('evidence', {})`, verify `digest(args.original_a2) == parent['evidence']['portfolio-a2']['sha256']`, cryptographically replay `args.original_a2` via `layout_development_a2.replay(..., 'portfolio')`, verify host/node/schedule match, and extract per-case A2 medians via `layout_development_a2.original_metrics(orig_raw)`. Preserve the legacy `a2-bands.json` path untouched for v2 parents.
2. **`layout_development_a2.bands()` assumed `parent` has 0 development cases**: it checked `set(old) != set(parent['cases'])` (failing because `v7` has 86 cases while `portfolio-a2` has 76) and overwrote `cases[n]` for all 11 development cases (including the 10 retained v7 development cases), immediately causing `qualify()` to fail `development extension changes parent case/lane contracts`.
   - **Fix**: Compare `set(old)` against `{n for n in parent['cases'] if not n.startswith('development/')}` (76 cases for both v2 and v7), populate `paired[n]` for all 11 development cases from the fresh A2 run for consistent 11-case `development` and 87-case `portfolio` lane ceilings, and only write `cases[n]` when `n not in parent['cases']` (preserving all 86 retained v7 case bands byte-identically).
3. **`layout_development_qualification.qualify()` line 38 rejected any new `lanes['development']`**: `if n != 'portfolio'` assumed `parent` had no `'development'` lane (true for v2, false for v7). When the development lane grows from 10 to 11 cases, both `lanes['development']` and `lanes['portfolio']` must come from the 11-case / 87-case A2 estimator while `broad`, `sentinel`, `external`, and `held-out` remain identical to `parent['lanes']`.
   - **Fix**: Guard retained lane ceilings with `if n not in ('development', 'portfolio')`.
4. **Missing `formal_lane_schedule` check & stale `parent_policy_sha256`**: `main()` did not verify `summary.get('lane_schedule') == parent['formal_lane_schedule']` (`"workers-4"`) and left `policy['parent_policy_sha256']` pointing to v6 (`be123f7c...`) instead of v7 (`ac5ce054...`).
   - **Fix**: Enforce `summary.get('lane_schedule') == parent['formal_lane_schedule']` when set, and set `policy['parent_policy_sha256'] = args.parent_sha256`.

**No measurement protocol file and no archived policy (`v1..v7`) is modified.** Because `layout_development_a2.py` and `layout_development_qualification.py` are among the 72 files hashed by `benchmarks/performance-policy.json` (`hosted_implementation.aggregate_sha256`), that aggregate is re-pinned from `f94d96f8...` to `af1f3e61eccd10ce44a0a17f489e0bc50b075f4860d43bb5305d40f52c18a20f` (just as `b61bbd12` re-pinned it).

> **Action before Phase 1 (completed as `861bdbfe`)**: The 4-file prerequisite tooling fix (`tools/benchmark/layout_development_a2.py`, `tools/benchmark/layout_development_qualification.py`, `tools/benchmark/tests/test_development_policy.py`, `benchmarks/performance-policy.json`) landed on `main` as `861bdbfe`, and Phases 1–5 ran with `--ref 861bdbfe`.

---

## 1. Five-Phase Serialized iMac Qualification Chain

All 5 jobs are submitted strictly sequentially from a `quickjs-rust` checkout using `/Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh` (`IMAC`). Every job uses `--timing`.

| Phase | Script | Job Name | Consumes | Primary Outputs (`$BENCH_OUT/`) | Est. iMac Wall Time | Disk Impact |
| :---: | --- | --- | --- | --- | ---: | --- |
| **1** | `phase1.sh` | `t083-v8-phase1` | v7 policy, v7 `portfolio-a2` (`20261210T105838Z-t081-a2-portfolio`), T081 matrix (`20261210T102952Z-t081-build-matrix-r2`, or rebuilds `94efda72` and deletes `build`/`source`) | `a2/attempt<k>/a2.json`, `seed.json`, `result.json` | **~25–45 min** (+8 min only if matrix rebuilds) | ~80 MiB net (~1.4 GiB peak only if rebuilding matrix) |
| **2** | `phase2.sh` | `t083-v8-phase2` | `PHASE1_JOB` (`result.json`, `seed.json`, copied `base0/variant0/qjs`) | `calibration/attempt<k>/screen.json`, `power.json`, `result.json` | **~25–45 min** (+2–10 min if any case continues) | ~25 MiB net |
| **3** | `phase3.sh` | `t083-v8-phase3` | `PHASE1_JOB` (`seed.json` → `formal_source_revision`, default `94efda72`) | `formal/attempt<k>/bundle/`, `host-attestation.json`, `load.json`, `formal-load.log`, `result.json` | **~40–65 min** (`94efda72` already cached under `recipe-9ed3ca6e3e43`; cleans `build-rev/` if rebuilt) | ~45 MiB net |
| **4** | `phase4.sh` | `t083-v8-phase4` | `PHASE3_JOB` (`result.json` → `bundle_dir`) | `power/power.json`, `power/<case>/continuation.json` (if any), `result.json` | **~0.5–5 min** (0 continuations in T081; up to ~20 min if a case extends to 240) | <10 MiB net |
| **5** | `phase5.sh` | `t083-v8-phase5` | `PHASE1_JOB`..`PHASE4_JOB` (`result.json` from all 4 phases) | `imac-x86_64-rust1.95-fat1-layout-v8.json`, `imac-x86_64-rust1.95-fat1-layout-v8.sha256`, `result.json` | **~1–3 min** (+1 min `--timing` quiet wait) | ~1 MiB net |

**Total estimated iMac wall time**: **~1.6 – 2.8 hours** (assuming 0 load replacements and T081-like 0–1 power continuations; budget up to ~4 hours worst case with load retries or cap-240 continuations).  
**Total net iMac disk usage**: **~150 MiB** (well within the ~40+ GiB free on iMac).

---

## 2. Exact Phase Invocations & Pre-Advancement Verification Gates

Set helpers locally before starting:
```bash
IMAC="/Users/qingyingliu/Code/co-work-space/scripts/imac-bench.sh"
SCRIPTS="tasks/diagnostics/T083-v8-qualification"
REF="861bdbfe"   # commit containing the prerequisite tooling fix above
```

### Phase 1 — 11-Case Development A2 + Frozen `seed.json`
```bash
P1="$("$IMAC" run --ref "$REF" --with 94efda72 --timing --name t083-v8-phase1 -- "$(cat "$SCRIPTS/phase1.sh")")"
echo "P1=$P1"
"$IMAC" wait "$P1"
"$IMAC" fetch "$P1"
```
**Verify before advancing to Phase 2**:
```bash
python3 - "$P1" <<'PY'
import json, sys
from pathlib import Path
res = json.loads(Path(f"/Users/qingyingliu/Code/co-work-space/outputs/imac-bench/{sys.argv[1]}/out/result.json").read_text())
seed = json.loads(Path(f"/Users/qingyingliu/Code/co-work-space/outputs/imac-bench/{sys.argv[1]}/out/seed.json").read_text())
v7 = json.loads(Path("benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json").read_text())
assert len(seed["cases"]) == 87, len(seed["cases"])
assert all(seed["cases"][k] == v for k, v in v7["cases"].items()), "retained v7 case band changed!"
assert all(seed["lanes"][l] == v7["lanes"][l] for l in ("broad", "sentinel", "external", "held-out"))
print("d3-delaunay bands:", seed["cases"]["development/d3-delaunay/tessellate"])
print("v7 lanes:", v7["lanes"])
print("v8 seed lanes:", seed["lanes"])
print("seed_sha256:", res["seed_sha256"])
PY
```
- Confirm exit status `0`, no `DISTURBED:` abort, `development/d3-delaunay/tessellate` has finite `wall_band >= 1.0` and `instruction_band >= 1.0`, all 86 retained v7 cases are identical, and `seed.json` is frozen (never edited or widened afterward).

### Phase 2 — 30-Pair Development A/A + Automatic Power Continuation
```bash
P2="$("$IMAC" run --ref "$REF" --timing --name t083-v8-phase2 -- "export PHASE1_JOB=$P1"$'\n'"$(cat "$SCRIPTS/phase2.sh")")"
echo "P2=$P2"
"$IMAC" wait "$P2"
"$IMAC" fetch "$P2"
```
**Verify before advancing to Phase 3**:
```bash
python3 - "$P2" <<'PY'
import json, sys
from pathlib import Path
res = json.loads(Path(f"/Users/qingyingliu/Code/co-work-space/outputs/imac-bench/{sys.argv[1]}/out/result.json").read_text())
print("screen_sha256:", res["screen_sha256"])
print("power continuations:", res["continuations_count"], [c["path"] for c in res["continuations"]])
PY
```
- Confirm exit status `0`, `replay_calibration` passed (already asserted inside `phase2.sh`), and `continuations_count` matches expectations.

### Phase 3 — Sealed 87-Case 30-Block `workers-4` Formal A/A
```bash
P3="$("$IMAC" run --ref "$REF" --with 94efda72 --timing --name t083-v8-phase3 -- "export PHASE1_JOB=$P1"$'\n'"$(cat "$SCRIPTS/phase3.sh")")"
echo "P3=$P3"
"$IMAC" wait "$P3"
"$IMAC" fetch "$P3"
```
**Verify before advancing to Phase 4**:
```bash
python3 - "$P3" <<'PY'
import json, sys
from pathlib import Path
res = json.loads(Path(f"/Users/qingyingliu/Code/co-work-space/outputs/imac-bench/{sys.argv[1]}/out/result.json").read_text())
assert res["cases_count"] == 87, res
print("formal summary_sha256:", res["summary_sha256"])
print("formal_load_log_sha256:", res["formal_load_log_sha256"])
PY
```
- Confirm exit status `0`, `cases_count == 87`, `lane_schedule == "workers-4"`, and zero heavy load samples (already asserted via `verify_formal_load` inside `phase3.sh`).

### Phase 4 — Retained Formal Case Continuation
```bash
P4="$("$IMAC" run --ref "$REF" --timing --name t083-v8-phase4 -- "export PHASE3_JOB=$P3"$'\n'"$(cat "$SCRIPTS/phase4.sh")")"
echo "P4=$P4"
"$IMAC" wait "$P4"
"$IMAC" fetch "$P4"
```
**Verify before advancing to Phase 5**:
```bash
python3 - "$P4" <<'PY'
import json, sys
from pathlib import Path
res = json.loads(Path(f"/Users/qingyingliu/Code/co-work-space/outputs/imac-bench/{sys.argv[1]}/out/result.json").read_text())
print("formal continuations:", res["continuations_count"], [c["path"] for c in res["continuations"]])
PY
```
- Confirm exit status `0` and `power.json` present.

### Phase 5 — Full Replay & Policy v8 Emission
```bash
P5="$("$IMAC" run --ref "$REF" --timing --name t083-v8-phase5 -- "export PHASE1_JOB=$P1 PHASE2_JOB=$P2 PHASE3_JOB=$P3 PHASE4_JOB=$P4"$'\n'"$(cat "$SCRIPTS/phase5.sh")")"
echo "P5=$P5"
"$IMAC" wait "$P5"
"$IMAC" fetch "$P5"
```
**Verify Phase 5 output before publication**:
```bash
python3 - "$P5" <<'PY'
import json, sys
from pathlib import Path
from tools.benchmark.layout_identity import digest
from tools.benchmark.layout_policy import load_policy

out = Path(f"/Users/qingyingliu/Code/co-work-space/outputs/imac-bench/{sys.argv[1]}/out")
res = json.loads((out / "result.json").read_text())
p = out / "imac-x86_64-rust1.95-fat1-layout-v8.json"
sha = digest(p)
assert res["qualified"] is True and res["failures"] == [], res
assert sha == res["policy_sha256"]
loaded = load_policy(p, sha, live=False, live_development=True)
assert len(loaded["cases"]) == 87 and len(loaded["held_out"]) == 9
print("QUALIFIED v8 sha256:", sha)
print("d3-delaunay bands:", loaded["cases"]["development/d3-delaunay/tessellate"])
print("v8 lanes:", loaded["lanes"])
PY
```
- **Contract**: Publish v8 **only** if Phase 5 exits `0` with `qualified: true`, `failures: []`, and `live_load_verified: true`. If Phase 5 exits `3` (`qualified: false`), **never** widen `seed.json` or rerun favorably; diagnose the failure and record the unqualified artifact.

---

## 3. Final v8 Publication Commit Plan

Once Phase 5 exits `0` (`qualified: true, failures: []`), publish v8 in a single reviewable commit containing:

### 3.1 Files to Add
1. `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v8.json`
   - Copied verbatim from `outputs/imac-bench/$P5/out/imac-x86_64-rust1.95-fat1-layout-v8.json`.
   - Must satisfy `load_policy(..., live=False, live_development=True)` locally and `load_policy(..., live=True, live_development=True)` on iMac.
   - Because `imac-bench.sh prune` scans `benchmarks/policies/*.json` for `/tmp/bench-queue/<job>`, committing this file automatically protects all Phase 1–5 evidence jobs on iMac.
2. `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v8.sha256`
   - Copied verbatim from `outputs/imac-bench/$P5/out/imac-x86_64-rust1.95-fat1-layout-v8.sha256`:
     `<64-hex-sha256>  imac-x86_64-rust1.95-fat1-layout-v8.json`
   - Verify with `(cd benchmarks/policies && shasum -a 256 -c imac-x86_64-rust1.95-fat1-layout-v8.sha256)`.
3. `tasks/diagnostics/T083-v8-qualification/README.md` (this record, accompanied by the 5 retained phase scripts `phase1.sh`..`phase5.sh`):
   - Records all 5 job IDs (`P1..P5`), the v8 SHA-256, `development/d3-delaunay/tessellate` `wall_band` and `instruction_band`, the 6 lane ceilings (`v7` vs `v8`), and power continuations.

### 3.2 Files Already Complete on `main` (`00b4a03b`) — Verify Only (No Edits Needed)
1. **`benchmarks/development-preview.json`**: Already committed at `65018e9b` with all 11 suites (`sha256`: `5a72c0e596723a4f888ccb216d392956451feca00acc9d989ab628ff3e668094`). All 11 driver SHA-256 digests, package integrity/tarball hashes, expected checksums (`edf5e468` for `d3-delaunay/tessellate`), and reference timeout policy entries (`60s`, `reference_median_ns: 850000000.0`) verified valid.
2. **`tools/benchmark/tests/test_development.py`**: Already updated at `65018e9b` for all three manifest content guards:
   - `EXPECTED_IDS` (lines 66–80): includes `"development/d3-delaunay/tessellate"` (11 IDs).
   - `len(manifest.suites) == 11` (line 112).
   - `sum(len(suite.cases) for suite in manifest.suites) == 11` (line 113).
   - **No further change needed in `test_development.py` for v8 publication** (optionally add a regression test in `test_development_policy.py` asserting committed `imac-x86_64-rust1.95-fat1-layout-v8.json` loads under `load_policy(..., live=False, live_development=True)` with 87 cases and 9 held-out cases).
3. **`benchmarks/performance-policy.json` (`hosted_implementation.aggregate_sha256`)**:
   - **Definitive check**: Neither `benchmarks/development-preview.json` nor `benchmarks/policies/*.json` is among the 72 files in `PREVIEW_IMPLEMENTATION_FILES` (`_implementation_sha256(ROOT, PREVIEW_IMPLEMENTATION_FILES)` verified locally).
   - Therefore, **the final v8 policy publication commit itself needs NO `aggregate_sha256` re-pin** (assuming the prerequisite tooling fix in §0 was already committed with its own re-pin to `af1f3e61...`). Only if the tooling fix and v8 publication were squashed together would `aggregate_sha256` change — and that change comes solely from editing `layout_development_a2.py` and `layout_development_qualification.py`, never from adding the v8 policy file.
4. **Archived policies `v1..v7`**: **Do NOT touch.** All remain frozen immutable historical artifacts.

### 3.3 Documentation & Task Updates in the v8 Publication Commit
1. **`docs/layout-policy-artifacts.md`**:
   - Update line 15 (`86 with development` → `87 with development`) and line 332 (`exact ten-case inventory` → `exact development inventory`).
   - Add a short paragraph under `## Recipe fat1, policy v7` (or `## Recipe fat1, policies v7 and v8`) documenting `imac-x86_64-rust1.95-fat1-layout-v8.json` as the additive `fat1` successor adding `development/d3-delaunay/tessellate` (87 selection cases, 9 held-out inherited unchanged, same `fat1` recipe and `OFFSETS`).
2. **`tasks/archive/T083-es2015-portfolio-coverage.md`** (archived from `tasks/T083-es2015-portfolio-coverage.md`):
   - Resume block and acceptance checkboxes updated to `closed-landed` and archived under `tasks/archive/` with `tasks/README.md` updated.
3. **Check `v7` references that must stay unchanged (historical records)**:
   - `tasks/archive/T081-cgu1-layout-policy-v7.md`, `tasks/diagnostics/T081-*`, `tasks/diagnostics/T077-stage19-*`, `tasks/proposals/T077-exec-core-stage19.md`, `tasks/T077-core-rebuild.md` (Stage 19 verification record), `tasks/performance-units/*.json` (frozen plans), `tools/benchmark/quick_triage.py` (frozen v5 instrument): **leave all historical v7/v6/v5 citations untouched.**
   - Active forward-looking tasks (`tasks/T082-structural-ng-gap.md` / future Stage plans): new schema-3 unit plans frozen after v8 publication must bind `benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v8.json` and its exact SHA-256.

### 3.4 Publication Gate Commands
```bash
(cd benchmarks/policies && shasum -a 256 -c imac-x86_64-rust1.95-fat1-layout-v8.sha256)
./scripts/performance-policy-audit.sh
./scripts/check-context.py
./scripts/check.sh
```
