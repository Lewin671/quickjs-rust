#!/usr/bin/env bash
# T086 Policy v9 Qualification -- Phase 6: replay Phases 1-5 and write policy v9.
#
# Replays v7's portfolio A2, both fresh A2s, both seeds, the development and held-out
# qualification A/As with continuations, the 89-case formal A/A with continuations, the host
# attestation and the formal load log, and writes
# $BENCH_OUT/imac-x86_64-rust1.95-fat1-layout-v9.json with its actual qualification state.
# Exit 0 iff qualified: true and failures: []; exit 3 if unqualified.
#
# Invocation:
#   scripts/imac-bench.sh run --ref $REF --timing --name t086-v9-phase6 -- \
#     "export PHASE1_JOB=<P1> PHASE2_JOB=<P2> PHASE3_JOB=<P3> PHASE4_JOB=<P4> PHASE5_JOB=<P5>"$'\n'"$(cat tasks/diagnostics/T086-v9-qualification/phase6.sh)"
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
export GIT_OPTIONAL_LOCKS=0

: "${BENCH_OUT:?must run under scripts/imac-bench.sh with BENCH_OUT set}"
: "${BENCH_QUEUE:?must run under scripts/imac-bench.sh with BENCH_QUEUE set}"

for n in 1 2 3 4 5; do
  var="PHASE${n}_JOB"
  val="${!var:-REPLACE_WITH_PHASE${n}_JOB_ID}"
  if [[ "$val" == REPLACE_WITH_* ]]; then echo "error: set $var to the finished job ID" >&2; exit 2; fi
  f="$BENCH_QUEUE/$val/out/result.json"
  [ -f "$f" ] || { echo "error: missing phase result: $f" >&2; exit 2; }
  eval "P${n}_RESULT=\$f"
done

python3 - "$P1_RESULT" "$P2_RESULT" "$P3_RESULT" "$P4_RESULT" "$P5_RESULT" <<'PY'
import json, os, subprocess, sys
from pathlib import Path
from tools.benchmark.layout_identity import digest, write_json
from tools.benchmark.layout_policy import load_policy

p1, p2, p3, p4, p5 = [json.loads(Path(p).read_text()) for p in sys.argv[1:6]]
out = Path(os.environ['BENCH_OUT']).resolve()

# Cross-verify the phase chain before running the publisher.
for label, phase, keys in (
        ('Phase 1', p1, ('a2', 'held_out_a2', 'original_a2', 'seed')),
        ('Phase 2', p2, ('band_aa', 'held_out_seed')),
        ('Phase 3', p3, ('screen', 'power', 'held_out_screen', 'held_out_power')),
        ('Phase 4', p4, ('summary', 'host_attestation', 'formal_load_log')),
        ('Phase 5', p5, ('power',))):
    for key in keys:
        assert digest(Path(phase[key + '_path'])) == phase[key + '_sha256'], f'{label} {key} hash mismatch'
assert p4['bundle_dir'] == p5['bundle_dir'], 'Phase 5 bundle differs from Phase 4'
assert p1['formal_source_revision'] == p4['formal_source_revision'], 'formal revision mismatch between Phase 1 and 4'

policy_name = 'imac-x86_64-rust1.95-fat1-layout-v9.json'
policy_path = out / policy_name
cmd = [
    sys.executable, '-m', 'tools.benchmark.layout_development_qualification',
    '--parent-policy', p1['parent_policy'],
    '--parent-sha256', p1['parent_sha256'],
    '--seed', p1['seed_path'],
    '--a2', p1['a2_path'],
    '--original-a2', p1['original_a2_path'],
    '--portfolio', p3['screen_path'],
    '--formal-bundle', p4['bundle_dir'],
    '--formal-revision', p4['formal_source_revision'],
    '--host-attestation', p4['host_attestation_path'],
    '--formal-load-log', p4['formal_load_log_path'],
    '--held-out-seed', p2['held_out_seed_path'],
    '--held-out-a2', p1['held_out_a2_path'],
    '--held-out-aa', p2['band_aa_path'],
    '--held-out-qualification-aa', p3['held_out_screen_path'],
    '--output', str(policy_path),
]
for flag, entries in (('--continuation', json.loads(Path(p3['power_path']).read_text())['continuations']),
                      ('--held-out-continuation', json.loads(Path(p3['held_out_power_path']).read_text())['continuations']),
                      ('--formal-continuation', json.loads(Path(p5['power_path']).read_text())['continuations'])):
    for entry in entries:
        assert digest(Path(entry['path'])) == entry['sha256'], f"continuation hash mismatch: {entry['path']}"
        cmd += [flag, entry['path']]

proc = subprocess.run(cmd)
if not policy_path.is_file():
    raise SystemExit(proc.returncode or 1)

policy_sha = digest(policy_path)
policy = json.loads(policy_path.read_text())
parent = load_policy(Path(p1['parent_policy']), p1['parent_sha256'], live=False, live_development=False)
summary = {
    'phase': 6,
    'qualified': policy['qualified'],
    'failures': policy['failures'],
    'policy_path': str(policy_path),
    'policy_sha256': policy_sha,
    'cases_count': len(policy['cases']),
    'held_out_count': len(policy['held_out']),
    'new_development_bands': {n: policy['cases'][n] for n in sorted(set(policy['cases']) - set(parent['cases']))},
    'new_held_out_bands': {n: policy['held_out'][n] for n in sorted(set(policy['held_out']) - set(parent['held_out']))},
    'lanes': policy['lanes'],
    'v8_lanes': parent['lanes'],
    'parent_policy_sha256': policy['parent_policy_sha256'],
    'development_manifest_sha256': policy['development_manifest_sha256'],
    'held_out_manifest_sha256': policy['held_out_manifest_sha256'],
    'retained_cases_identical': all(policy['cases'][n] == v for n, v in parent['cases'].items()),
    'retained_held_out_identical': all(policy['held_out'][n] == v for n, v in parent['held_out'].items()),
}

if proc.returncode == 0 and policy['qualified']:
    # Prove the emitted policy loads under live=True, live_development=True on this host.
    loaded = load_policy(policy_path, policy_sha, live=True, live_development=True)
    assert len(loaded['cases']) == 89 and len(loaded['held_out']) == 10
    assert summary['retained_cases_identical'] and summary['retained_held_out_identical']
    assert all(loaded['lanes'][n] == parent['lanes'][n] for n in ('broad', 'sentinel', 'external'))
    sha_sidecar = out / 'imac-x86_64-rust1.95-fat1-layout-v9.sha256'
    sha_sidecar.write_text(f'{policy_sha}  {policy_name}\n', encoding='utf-8')
    summary['sha256_sidecar'] = str(sha_sidecar)
    summary['live_load_verified'] = True
else:
    summary['live_load_verified'] = False

write_json(out / 'result.json', summary)
print(json.dumps(summary, indent=2, sort_keys=True))
raise SystemExit(proc.returncode)
PY
