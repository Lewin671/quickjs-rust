#!/usr/bin/env bash
# T083 Policy v8 Qualification — Phase 4: Retained Formal Case Continuation
#
# Scans all 87 cases in Phase 3's sealed formal A/A bundle and automatically
# continues any case with relative_half_width > 3% under the bootstrap A/A
# power rule (up to cap 240, with up to 4 whole-segment load retries per stage).
# Writes $BENCH_OUT/power/power.json (empty continuations list if all 87 are precise).
#
# Invocation:
#   scripts/imac-bench.sh run --ref 861bdbfe --timing --name t083-v8-phase4 -- \
#     "export PHASE3_JOB=<P3_JOB_ID>"$'\n'"$(cat tasks/diagnostics/T083-v8-qualification/phase4.sh)"
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
export GIT_OPTIONAL_LOCKS=0

: "${BENCH_OUT:?must run under scripts/imac-bench.sh with BENCH_OUT set}"
: "${BENCH_QUEUE:?must run under scripts/imac-bench.sh with BENCH_QUEUE set}"

PHASE3_JOB="${PHASE3_JOB:-REPLACE_WITH_PHASE3_JOB_ID}"
if [[ "$PHASE3_JOB" == REPLACE_WITH_* ]]; then
  echo "error: set PHASE3_JOB to the finished Phase 3 job ID" >&2
  exit 2
fi

PHASE3_RESULT="$BENCH_QUEUE/$PHASE3_JOB/out/result.json"
[ -f "$PHASE3_RESULT" ] || { echo "error: missing Phase 3 result: $PHASE3_RESULT" >&2; exit 2; }

python3 - "$PHASE3_RESULT" <<'PY'
import json, os, subprocess, sys
from pathlib import Path
from tools.benchmark.build_cache import RUST_RECIPE
from tools.benchmark.layout_identity import digest, host_identity, write_json

p3_result_path = Path(sys.argv[1])
p3 = json.loads(p3_result_path.read_text())
out = Path(os.environ['BENCH_OUT']).resolve()

summary_path = Path(p3['summary_path'])
assert summary_path.is_file() and digest(summary_path) == p3['summary_sha256'], 'Phase 3 summary changed'
att = json.loads(Path(p3['host_attestation_path']).read_text())
assert att['host']['recipe'] == RUST_RECIPE and host_identity() == att['host'], 'host/recipe changed since Phase 3'

bundle_dir = Path(p3['bundle_dir'])
power_dir = out / 'power'
subprocess.run(
    [sys.executable, '-m', 'tools.benchmark.layout_formal_continuation',
     '--bundle', str(bundle_dir),
     '--output', str(power_dir)],
    check=True,
)
power_path = power_dir / 'power.json'
power = json.loads(power_path.read_text())

result = {
    'phase': 4,
    'phase3_result': str(p3_result_path),
    'bundle_dir': str(bundle_dir),
    'power_path': str(power_path),
    'power_sha256': digest(power_path),
    'continuations_count': len(power['continuations']),
    'continuations': power['continuations'],
}
write_json(out / 'result.json', result)
print(json.dumps(result, indent=2, sort_keys=True))
PY
