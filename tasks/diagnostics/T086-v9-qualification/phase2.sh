#!/usr/bin/env bash
# T086 Policy v9 Qualification -- Phase 2: fresh 30-pair held-out A/A (band source) and the
# frozen held-out growth seed.
#
# Runs one 30-pair natural/natural held-out A/A of the qualified image (workers=4), then
# replays Phase 1's held-out A2 with it and freezes held-out-seed.json: the new program's
# B_i/I_i and the held-out ceiling over the grown inventory. Retained held-out bands are
# copied from v8. This A/A is a band source only; the qualification A/A is Phase 3's.
#
# Invocation:
#   scripts/imac-bench.sh run --ref $REF --timing --name t086-v9-phase2 -- \
#     "export PHASE1_JOB=<P1_JOB_ID>"$'\n'"$(cat tasks/diagnostics/T086-v9-qualification/phase2.sh)"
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
MAX_LOAD_REPLACEMENTS=0

python3 - "$PHASE1_RESULT" "$MAX_LOAD_REPLACEMENTS" <<'PY'
import json, os, sys
from pathlib import Path
from tools.benchmark.case_health import exit_status, require_healthy
from tools.benchmark.held_out import MANIFEST_PATH as HELD_MANIFEST
from tools.benchmark.layout_calibration import collect
from tools.benchmark.layout_development_a2 import replay
from tools.benchmark.layout_development_qualification import replay_original
from tools.benchmark.layout_held_out_policy import grown_host, growth_inputs
from tools.benchmark.layout_identity import digest, host_identity, write_json
from tools.benchmark.layout_policy import load_policy
from tools.benchmark.layout_qualification import replay_calibration
from tools.benchmark.layout_schedule_calibration import retry

p1_path, max_retries = Path(sys.argv[1]), int(sys.argv[2])
p1 = json.loads(p1_path.read_text())
out = Path(os.environ['BENCH_OUT']).resolve()
image = p1['binary_sha256']

parent = load_policy(Path(p1['parent_policy']), p1['parent_sha256'], live=False, live_development=False)
host = grown_host(parent['host'])
assert host_identity() == host, 'live host is not the parent host with the grown held-out manifest'
for key in ('seed', 'a2', 'held_out_a2', 'original_a2'):
    assert digest(Path(p1[key + '_path'])) == p1[key + '_sha256'], f'Phase 1 {key} changed'
binary = Path(p1['binary_path'])
assert binary.is_file() and digest(binary) == image, 'Phase 1 binary missing or hash mismatch'

root = out / 'held-aa'
root.mkdir()
screen_path = retry(root, max_retries, lambda target: collect(binary, image, 'held-out', target, 4))
data = json.loads(screen_path.read_text())
status = exit_status(data)
if status:
    raise SystemExit(status)
require_healthy(data)
replay_calibration(screen_path, image)

original = replay_original(parent, Path(p1['original_a2_path']))
_, dev_raw = replay(Path(p1['a2_path']), image, 'development')
seed = growth_inputs(parent, p1['parent_sha256'], Path(p1['held_out_a2_path']), original, p1['original_a2_sha256'],
                     dev_raw, p1['a2_sha256'], screen_path, image, host)
seed_path = out / 'held-out-seed.json'
write_json(seed_path, seed)
assert seed['held_out_manifest_sha256'] == digest(HELD_MANIFEST)
assert all(seed['held_out'][n] == v for n, v in parent['held_out'].items()), 'retained held-out band changed'

summary = {
    'phase': 2, 'phase1_result': str(p1_path),
    'band_aa_path': str(screen_path), 'band_aa_sha256': digest(screen_path),
    'held_out_seed_path': str(seed_path), 'held_out_seed_sha256': digest(seed_path),
    'added': seed['held_out_added'],
    'new_case_bands': {n: seed['held_out'][n] for n in seed['held_out_added']},
    'held_out_lane': seed['held_out_lane'], 'v8_held_out_lane': parent['lanes']['held-out'],
}
write_json(out / 'result.json', summary)
print(json.dumps(summary, indent=2, sort_keys=True))
PY
