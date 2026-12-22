#!/usr/bin/env bash
# T086 Policy v9 Qualification -- Phase 4: Sealed 89-Case 30-Block workers-4 Formal A/A
#
# Runs a canonical 30-block workers-4 three-engine A/A bundle (candidate == base == FORMAL_REV)
# across all 89 selection cases (25 broad + 6 sentinel + 45 external + 13 development),
# with sealed host-attestation.json, load.json, formal-load.log, and 0 in-process retries
# (resubmit whole job on DISTURBED: so intruders.log starts clean).
#
# Invocation:
#   scripts/imac-bench.sh run --ref $REF --with 94efda72 --timing --name t086-v9-phase4 -- \
#     "export PHASE1_JOB=<P1_JOB_ID>"$'\n'"$(cat tasks/diagnostics/T086-v9-qualification/phase4.sh)"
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
import json, os, platform, shutil, subprocess, sys
from pathlib import Path
from tools.benchmark.build_cache import RUST_RECIPE, recipe_cache_key
from tools.benchmark.bundle import development_report_path, verify
from tools.benchmark.development import MANIFEST_PATH
from tools.benchmark.layout_formal_raw import extract
from tools.benchmark.layout_held_out_policy import grown_host
from tools.benchmark.layout_identity import OFFSETS, digest, host_identity, write_json
from tools.benchmark.layout_policy import load_policy
from tools.benchmark.layout_qualification import verify_formal_identity
from tools.benchmark.layout_schedule_calibration import retry
from tools.benchmark.pair_disturbance import Monitor, quieting_preflight, verify_formal_load
from tools.benchmark.performance_evidence import replay_reports, validate_bundle, validate_development

p1_result_path, max_retries = Path(sys.argv[1]), int(sys.argv[2])
p1 = json.loads(p1_result_path.read_text())
out = Path(os.environ['BENCH_OUT']).resolve()

parent = load_policy(Path(p1['parent_policy']), p1['parent_sha256'], live=False, live_development=False)
assert host_identity() == grown_host(parent['host']), 'live host is not the parent host with the grown held-out manifest'
assert parent['host']['recipe'] == RUST_RECIPE, 'RUST_RECIPE differs from the v8 fat1 recipe'
assert parent['offsets'] == list(OFFSETS) == [0, 16, 32, 240, 512, 1008], 'OFFSETS mismatch'
assert digest(Path(p1['seed_path'])) == p1['seed_sha256'], 'Phase 1 seed.json changed'
seed = json.loads(Path(p1['seed_path']).read_text())
assert seed['development_manifest_sha256'] == digest(MANIFEST_PATH), 'development-preview.json changed since Phase 1'
formal_rev = seed['formal_source_revision']
subprocess.run(['git', 'rev-parse', '--verify', f'{formal_rev}^{{commit}}'], check=True, stdout=subprocess.DEVNULL)

def run_attempt(target: Path) -> Path:
    target.mkdir()
    monitor = Monitor.from_queue()
    attestation = {
        'host': host_identity(),
        'node': platform.node(),
        'started_at': monitor.anchor,
        'quieting': quieting_preflight(),
    }
    write_json(target / 'host-attestation.json', attestation)
    subprocess.run(
        ['./scripts/perf-compare.sh',
         '--base', formal_rev,
         '--candidate', formal_rev,
         '--blocks', '30',
         '--workers', '4',
         '--output-dir', str(target / 'bundle')],
        check=True,
    )
    snap = monitor.snapshot()
    write_json(target / 'load.json', snap)
    (target / 'formal-load.log').write_text(snap['text'], encoding='utf-8')
    verify_formal_load(snap['text'], snap['anchor'])
    return target / 'bundle' / 'summary.json'

formal_root = out / 'formal'
formal_root.mkdir()
build_rev_dir = Path('target/perf-loop') / recipe_cache_key() / 'build-rev'
try:
    summary_path = retry(formal_root, max_retries, run_attempt)
finally:
    # Clean up intermediate Cargo build dir while keeping cached rev-<sha>/qjs intact.
    if build_rev_dir.exists():
        shutil.rmtree(build_rev_dir)
bundle_dir = summary_path.parent
attempt_dir = bundle_dir.parent

# Verify the sealed 89-case bundle immediately.
verify(bundle_dir / 'summary.json', bundle_dir / 'report.json',
       bundle_dir / 'external-report.json', bundle_dir / 'sentinel-report.json')
dev = development_report_path(bundle_dir / 'summary.json')
assert dev is not None, 'sealed formal bundle missing development lane'
replay_reports(bundle_dir / 'report.json', bundle_dir / 'external-report.json',
               bundle_dir / 'sentinel-report.json', dev)
summary_doc = json.loads(summary_path.read_text())
assert summary_doc.get('lane_schedule') == 'workers-4', f"unexpected lane_schedule: {summary_doc.get('lane_schedule')}"
verify_formal_identity(summary_doc, formal_rev)
broad = json.loads((bundle_dir / 'report.json').read_text())
external = json.loads((bundle_dir / 'external-report.json').read_text())
sentinel = json.loads((bundle_dir / 'sentinel-report.json').read_text())
problems = validate_bundle(summary_doc, broad, external, sentinel)
problems += validate_development(json.loads(dev.read_text()), summary_doc['engines'], broad['run']['host'])
assert not problems, 'formal bundle unhealthy: ' + '; '.join(problems)
extracted = extract(bundle_dir, platform.node(), development=True)
assert len(extracted) == 89, f'expected 89 formal cases, got {len(extracted)}'

attestation_path = attempt_dir / 'host-attestation.json'
load_log_path = attempt_dir / 'formal-load.log'
result = {
    'phase': 4,
    'phase1_result': str(p1_result_path),
    'formal_source_revision': formal_rev,
    'bundle_dir': str(bundle_dir),
    'summary_path': str(summary_path),
    'summary_sha256': digest(summary_path),
    'host_attestation_path': str(attestation_path),
    'host_attestation_sha256': digest(attestation_path),
    'formal_load_log_path': str(load_log_path),
    'formal_load_log_sha256': digest(load_log_path),
    'cases_count': len(extracted),
}
write_json(out / 'result.json', result)
print(json.dumps(result, indent=2, sort_keys=True))
PY
