#!/usr/bin/env bash
# T086 Policy v9 Qualification -- Phase 5: Retained Formal Case Continuation
#
# Scans all 89 cases in Phase 4's sealed formal A/A bundle and automatically
# continues any case with relative_half_width > 3% under the bootstrap A/A
# power rule (up to cap 240, with up to 4 whole-segment load retries per stage).
# Writes $BENCH_OUT/power/power.json (empty continuations list if all 89 are precise).
#
# Invocation:
#   scripts/imac-bench.sh run --ref $REF --timing --name t086-v9-phase5 -- \
#     "export PHASE4_JOB=<P4_JOB_ID>"$'\n'"$(cat tasks/diagnostics/T086-v9-qualification/phase5.sh)"
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
export GIT_OPTIONAL_LOCKS=0

: "${BENCH_OUT:?must run under scripts/imac-bench.sh with BENCH_OUT set}"
: "${BENCH_QUEUE:?must run under scripts/imac-bench.sh with BENCH_QUEUE set}"

PHASE4_JOB="${PHASE4_JOB:-REPLACE_WITH_PHASE4_JOB_ID}"
if [[ "$PHASE4_JOB" == REPLACE_WITH_* ]]; then
  echo "error: set PHASE4_JOB to the finished Phase 4 job ID" >&2
  exit 2
fi

PHASE4_RESULT="$BENCH_QUEUE/$PHASE4_JOB/out/result.json"
[ -f "$PHASE4_RESULT" ] || { echo "error: missing Phase 4 result: $PHASE4_RESULT" >&2; exit 2; }

python3 - "$PHASE4_RESULT" <<'PY'
import json, os, subprocess, sys
from pathlib import Path
from tools.benchmark.build_cache import RUST_RECIPE
from tools.benchmark.layout_identity import digest, host_identity, write_json

p4_result_path = Path(sys.argv[1])
p4 = json.loads(p4_result_path.read_text())
out = Path(os.environ['BENCH_OUT']).resolve()

summary_path = Path(p4['summary_path'])
assert summary_path.is_file() and digest(summary_path) == p4['summary_sha256'], 'Phase 4 summary changed'
att = json.loads(Path(p4['host_attestation_path']).read_text())
assert att['host']['recipe'] == RUST_RECIPE and host_identity() == att['host'], 'host/recipe changed since Phase 4'

bundle_dir = Path(p4['bundle_dir'])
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
    'phase': 5,
    'phase4_result': str(p4_result_path),
    'bundle_dir': str(bundle_dir),
    'power_path': str(power_path),
    'power_sha256': digest(power_path),
    'continuations_count': len(power['continuations']),
    'continuations': power['continuations'],
}
write_json(out / 'result.json', result)
print(json.dumps(result, indent=2, sort_keys=True))
PY
