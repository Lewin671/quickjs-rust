#!/usr/bin/env bash
# T083 Policy v8 Qualification — Phase 2: 30-Pair Development A/A + Automatic Power Continuation
#
# Runs 30 alternating natural/natural pairs over all 11 development suites (workers=4)
# using Phase 1's verified qualified fat1 image (a8d4526f...), with automatic
# power continuation for any case with relative_half_width > 3%.
#
# Invocation:
#   scripts/imac-bench.sh run --ref 861bdbfe --timing --name t083-v8-phase2 -- \
#     "export PHASE1_JOB=<P1_JOB_ID>"$'\n'"$(cat tasks/diagnostics/T083-v8-qualification/phase2.sh)"
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
export GIT_OPTIONAL_LOCKS=0

: "${BENCH_OUT:?must run under scripts/imac-bench.sh with BENCH_OUT set}"
: "${BENCH_QUEUE:?must run under scripts/imac-bench.sh with BENCH_QUEUE set}"

PHASE1_JOB="${PHASE1_JOB:-REPLACE_WITH_PHASE1_JOB_ID}"
if [[ "$PHASE1_JOB" == REPLACE_WITH_* ]]; then
  echo "error: set PHASE1_JOB to the finished Phase 1 job ID" >&2
  exit 2
fi

PHASE1_RESULT="$BENCH_QUEUE/$PHASE1_JOB/out/result.json"
[ -f "$PHASE1_RESULT" ] || { echo "error: missing Phase 1 result: $PHASE1_RESULT" >&2; exit 2; }

EXPECTED_IMAGE_SHA256="a8d4526fa7b1b8e564d457ed98d6e47681f3d885d56cdf59c856127d5a782e1e"
MAX_LOAD_REPLACEMENTS=0

python3 - "$PHASE1_RESULT" "$EXPECTED_IMAGE_SHA256" "$MAX_LOAD_REPLACEMENTS" <<'PY'
import json, os, sys
from pathlib import Path
from tools.benchmark.build_cache import RUST_RECIPE
from tools.benchmark.case_health import exit_status, require_healthy
from tools.benchmark.development import MANIFEST_PATH, opportunity_ids
from tools.benchmark.layout_calibration import collect
from tools.benchmark.layout_identity import OFFSETS, digest, write_json
from tools.benchmark.layout_policy import load_policy
from tools.benchmark.layout_qualification import replay_calibration
from tools.benchmark.layout_schedule_calibration import retry

p1_result_path, expected_sha, max_retries = Path(sys.argv[1]), sys.argv[2], int(sys.argv[3])
p1 = json.loads(p1_result_path.read_text())
out = Path(os.environ['BENCH_OUT']).resolve()

# Verify Phase 1 seed/binary and live v7 fat1 recipe before timing.
parent = load_policy(Path(p1['parent_policy']), p1['parent_sha256'], live=True, live_development=False)
assert parent['host']['recipe'] == RUST_RECIPE, 'RUST_RECIPE differs from v7 fat1 recipe'
assert parent['offsets'] == list(OFFSETS) == [0, 16, 32, 240, 512, 1008], 'OFFSETS mismatch'
assert digest(Path(p1['seed_path'])) == p1['seed_sha256'], 'Phase 1 seed.json changed'
seed = json.loads(Path(p1['seed_path']).read_text())
assert seed['development_manifest_sha256'] == digest(MANIFEST_PATH), 'development-preview.json changed since Phase 1'
assert len(opportunity_ids()) == 11, 'expected 11 development suites'
binary_path = Path(p1['binary_path'])
assert binary_path.is_file() and digest(binary_path) == expected_sha, 'Phase 1 binary missing or hash mismatch'

cal_root = out / 'calibration'
cal_root.mkdir()
screen_path = retry(cal_root, max_retries,
                    lambda target: collect(binary_path, expected_sha, 'development', target, 4))
screen_data = json.loads(screen_path.read_text())
status = exit_status(screen_data)
if status:
    raise SystemExit(status)
require_healthy(screen_data)

replay_calibration(screen_path, expected_sha)
power_path = screen_path.parent / 'power.json'
power = json.loads(power_path.read_text())

summary = {
    'phase': 2,
    'phase1_result': str(p1_result_path),
    'screen_path': str(screen_path),
    'screen_sha256': digest(screen_path),
    'power_path': str(power_path),
    'power_sha256': digest(power_path),
    'continuations_count': len(power['continuations']),
    'continuations': power['continuations'],
}
write_json(out / 'result.json', summary)
print(json.dumps(summary, indent=2, sort_keys=True))
PY
