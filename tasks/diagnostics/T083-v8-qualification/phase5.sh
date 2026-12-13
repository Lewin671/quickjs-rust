#!/usr/bin/env bash
# T083 Policy v8 Qualification — Phase 5: Replay & Policy v8 Publication Artifact
#
# Replays Phases 1-4 (v7 portfolio-a2, 11-case dev A2, seed.json, 30-pair dev A/A
# + continuations, 87-case formal A/A + continuations, host attestation, and formal
# load log) and writes $BENCH_OUT/imac-x86_64-rust1.95-fat1-layout-v8.json with its
# actual qualification state. Exit 0 iff qualified: true and failures: []; exit 3 if
# unqualified.
#
# Invocation:
#   scripts/imac-bench.sh run --ref 861bdbfe --timing --name t083-v8-phase5 -- \
#     "export PHASE1_JOB=<P1> PHASE2_JOB=<P2> PHASE3_JOB=<P3> PHASE4_JOB=<P4>"$'\n'"$(cat tasks/diagnostics/T083-v8-qualification/phase5.sh)"
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
export GIT_OPTIONAL_LOCKS=0

: "${BENCH_OUT:?must run under scripts/imac-bench.sh with BENCH_OUT set}"
: "${BENCH_QUEUE:?must run under scripts/imac-bench.sh with BENCH_QUEUE set}"

PHASE1_JOB="${PHASE1_JOB:-REPLACE_WITH_PHASE1_JOB_ID}"
PHASE2_JOB="${PHASE2_JOB:-REPLACE_WITH_PHASE2_JOB_ID}"
PHASE3_JOB="${PHASE3_JOB:-REPLACE_WITH_PHASE3_JOB_ID}"
PHASE4_JOB="${PHASE4_JOB:-REPLACE_WITH_PHASE4_JOB_ID}"

for var in PHASE1_JOB PHASE2_JOB PHASE3_JOB PHASE4_JOB; do
  val="${!var}"
  if [[ "$val" == REPLACE_WITH_* ]]; then
    echo "error: set $var to the finished job ID" >&2
    exit 2
  fi
done

P1_RESULT="$BENCH_QUEUE/$PHASE1_JOB/out/result.json"
P2_RESULT="$BENCH_QUEUE/$PHASE2_JOB/out/result.json"
P3_RESULT="$BENCH_QUEUE/$PHASE3_JOB/out/result.json"
P4_RESULT="$BENCH_QUEUE/$PHASE4_JOB/out/result.json"
for f in "$P1_RESULT" "$P2_RESULT" "$P3_RESULT" "$P4_RESULT"; do
  [ -f "$f" ] || { echo "error: missing phase result: $f" >&2; exit 2; }
done

python3 - "$P1_RESULT" "$P2_RESULT" "$P3_RESULT" "$P4_RESULT" <<'PY'
import json, os, subprocess, sys
from pathlib import Path
from tools.benchmark.layout_identity import digest, write_json
from tools.benchmark.layout_policy import load_policy

p1, p2, p3, p4 = [json.loads(Path(p).read_text()) for p in sys.argv[1:5]]
out = Path(os.environ['BENCH_OUT']).resolve()

# Cross-verify phase chain hashes before running the publisher.
assert digest(Path(p1['a2_path'])) == p1['a2_sha256'], 'Phase 1 a2 hash mismatch'
assert digest(Path(p1['seed_path'])) == p1['seed_sha256'], 'Phase 1 seed hash mismatch'
assert digest(Path(p1['original_a2_path'])) == p1['original_a2_sha256'], 'v7 portfolio-a2 hash mismatch'
assert digest(Path(p2['screen_path'])) == p2['screen_sha256'], 'Phase 2 screen hash mismatch'
assert digest(Path(p2['power_path'])) == p2['power_sha256'], 'Phase 2 power.json hash mismatch'
assert digest(Path(p3['summary_path'])) == p3['summary_sha256'], 'Phase 3 summary hash mismatch'
assert digest(Path(p3['host_attestation_path'])) == p3['host_attestation_sha256'], 'Phase 3 attestation hash mismatch'
assert digest(Path(p3['formal_load_log_path'])) == p3['formal_load_log_sha256'], 'Phase 3 load log hash mismatch'
assert digest(Path(p4['power_path'])) == p4['power_sha256'], 'Phase 4 power.json hash mismatch'
assert p3['bundle_dir'] == p4['bundle_dir'], 'Phase 4 bundle differs from Phase 3'
assert p1['formal_source_revision'] == p3['formal_source_revision'], 'formal revision mismatch between Phase 1 and 3'

policy_name = 'imac-x86_64-rust1.95-fat1-layout-v8.json'
policy_path = out / policy_name
cmd = [
    sys.executable, '-m', 'tools.benchmark.layout_development_qualification',
    '--parent-policy', p1['parent_policy'],
    '--parent-sha256', p1['parent_sha256'],
    '--seed', p1['seed_path'],
    '--a2', p1['a2_path'],
    '--original-a2', p1['original_a2_path'],
    '--portfolio', p2['screen_path'],
    '--formal-bundle', p3['bundle_dir'],
    '--formal-revision', p3['formal_source_revision'],
    '--host-attestation', p3['host_attestation_path'],
    '--formal-load-log', p3['formal_load_log_path'],
    '--output', str(policy_path),
]
for entry in json.loads(Path(p2['power_path']).read_text())['continuations']:
    assert digest(Path(entry['path'])) == entry['sha256'], f"Phase 2 continuation hash mismatch: {entry['path']}"
    cmd += ['--continuation', entry['path']]
for entry in json.loads(Path(p4['power_path']).read_text())['continuations']:
    assert digest(Path(entry['path'])) == entry['sha256'], f"Phase 4 continuation hash mismatch: {entry['path']}"
    cmd += ['--formal-continuation', entry['path']]

proc = subprocess.run(cmd)
if not policy_path.is_file():
    raise SystemExit(proc.returncode or 1)

policy_sha = digest(policy_path)
policy = json.loads(policy_path.read_text())
summary = {
    'phase': 5,
    'qualified': policy['qualified'],
    'failures': policy['failures'],
    'policy_path': str(policy_path),
    'policy_sha256': policy_sha,
    'cases_count': len(policy['cases']),
    'held_out_count': len(policy['held_out']),
    'new_case_bands': policy['cases']['development/d3-delaunay/tessellate'],
    'lanes': policy['lanes'],
    'parent_policy_sha256': policy['parent_policy_sha256'],
    'development_manifest_sha256': policy['development_manifest_sha256'],
}

if proc.returncode == 0 and policy['qualified']:
    # Prove the emitted v8 policy loads cleanly under live=True, live_development=True on this host.
    loaded = load_policy(policy_path, policy_sha, live=True, live_development=True)
    assert len(loaded['cases']) == 87 and len(loaded['held_out']) == 9
    sha_sidecar = out / 'imac-x86_64-rust1.95-fat1-layout-v8.sha256'
    sha_sidecar.write_text(f'{policy_sha}  {policy_name}\n', encoding='utf-8')
    summary['sha256_sidecar'] = str(sha_sidecar)
    summary['live_load_verified'] = True
else:
    summary['live_load_verified'] = False

write_json(out / 'result.json', summary)
print(json.dumps(summary, indent=2, sort_keys=True))
raise SystemExit(proc.returncode)
PY
