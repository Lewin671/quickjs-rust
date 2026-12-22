#!/usr/bin/env bash
# T086 Policy v9 Qualification -- Phase 3: qualification A/As, development and held-out.
#
# Two fresh 30-pair natural/natural runs of the qualified image (workers=4), each with its
# automatic power continuation: all 13 development programs, then all 10 held-out programs.
# The held-out run must be a different run from Phase 2's band-source A/A.
#
# Invocation:
#   scripts/imac-bench.sh run --ref $REF --timing --name t086-v9-phase3 -- \
#     "export PHASE1_JOB=<P1> PHASE2_JOB=<P2>"$'\n'"$(cat tasks/diagnostics/T086-v9-qualification/phase3.sh)"
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
export GIT_OPTIONAL_LOCKS=0

: "${BENCH_OUT:?must run under scripts/imac-bench.sh with BENCH_OUT set}"
: "${BENCH_QUEUE:?must run under scripts/imac-bench.sh with BENCH_QUEUE set}"

PHASE1_JOB="${PHASE1_JOB:-REPLACE_WITH_PHASE1_JOB_ID}"
PHASE2_JOB="${PHASE2_JOB:-REPLACE_WITH_PHASE2_JOB_ID}"
for var in PHASE1_JOB PHASE2_JOB; do
  if [[ "${!var}" == REPLACE_WITH_* ]]; then echo "error: set $var to the finished job ID" >&2; exit 2; fi
done
P1_RESULT="$BENCH_QUEUE/$PHASE1_JOB/out/result.json"
P2_RESULT="$BENCH_QUEUE/$PHASE2_JOB/out/result.json"
for f in "$P1_RESULT" "$P2_RESULT"; do [ -f "$f" ] || { echo "error: missing phase result: $f" >&2; exit 2; }; done
MAX_LOAD_REPLACEMENTS=0

python3 - "$P1_RESULT" "$P2_RESULT" "$MAX_LOAD_REPLACEMENTS" <<'PY'
import json, os, sys
from pathlib import Path
from tools.benchmark.case_health import exit_status, require_healthy
from tools.benchmark.development import MANIFEST_PATH, opportunity_ids
from tools.benchmark.layout_calibration import collect
from tools.benchmark.layout_held_out_policy import grown_host
from tools.benchmark.layout_identity import digest, host_identity, write_json
from tools.benchmark.layout_policy import load_policy
from tools.benchmark.layout_qualification import replay_calibration
from tools.benchmark.layout_schedule_calibration import retry

p1_path, p2_path, max_retries = Path(sys.argv[1]), Path(sys.argv[2]), int(sys.argv[3])
p1, p2 = json.loads(p1_path.read_text()), json.loads(p2_path.read_text())
out = Path(os.environ['BENCH_OUT']).resolve()
image = p1['binary_sha256']

parent = load_policy(Path(p1['parent_policy']), p1['parent_sha256'], live=False, live_development=False)
assert host_identity() == grown_host(parent['host']), 'live host is not the parent host with the grown held-out manifest'
assert digest(Path(p1['seed_path'])) == p1['seed_sha256'], 'Phase 1 seed.json changed'
assert digest(Path(p2['held_out_seed_path'])) == p2['held_out_seed_sha256'], 'Phase 2 held-out-seed.json changed'
seed = json.loads(Path(p1['seed_path']).read_text())
assert seed['development_manifest_sha256'] == digest(MANIFEST_PATH), 'development-preview.json changed since Phase 1'
assert len(opportunity_ids()) == 13
binary = Path(p1['binary_path'])
assert binary.is_file() and digest(binary) == image, 'Phase 1 binary missing or hash mismatch'

def run(name, lane):
    root = out / name
    root.mkdir()
    path = retry(root, max_retries, lambda target: collect(binary, image, lane, target, 4))
    data = json.loads(path.read_text())
    status = exit_status(data)
    if status:
        raise SystemExit(status)
    require_healthy(data)
    replay_calibration(path, image)
    power = path.parent / 'power.json'
    return path, power, json.loads(power.read_text())['continuations']

dev_path, dev_power, dev_cont = run('dev-aa', 'development')
held_path, held_power, held_cont = run('held-qual-aa', 'held-out')
assert digest(held_path) != p2['band_aa_sha256'], 'qualification A/A is the band-source A/A'

summary = {
    'phase': 3, 'phase1_result': str(p1_path), 'phase2_result': str(p2_path),
    'screen_path': str(dev_path), 'screen_sha256': digest(dev_path),
    'power_path': str(dev_power), 'power_sha256': digest(dev_power),
    'continuations_count': len(dev_cont), 'continuations': dev_cont,
    'held_out_screen_path': str(held_path), 'held_out_screen_sha256': digest(held_path),
    'held_out_power_path': str(held_power), 'held_out_power_sha256': digest(held_power),
    'held_out_continuations_count': len(held_cont), 'held_out_continuations': held_cont,
}
write_json(out / 'result.json', summary)
print(json.dumps(summary, indent=2, sort_keys=True))
PY
