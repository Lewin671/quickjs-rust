#!/usr/bin/env bash
# T083 Policy v8 Qualification — Phase 1: 11-Case Development A2 + Frozen Seed
#
# Collects 6-placement x 5-pair A2 over all 11 development suites with workers=4
# using v7's exact qualified fat1 image (94efda72, a8d4526f...), replays v7's
# portfolio-a2 (76 cases), and freezes $BENCH_OUT/seed.json.
#
# Invocation (from quickjs-rust checkout at a commit containing the v7->v8 tooling fix 861bdbfe):
#   scripts/imac-bench.sh run --ref 861bdbfe --with 94efda72 --timing --name t083-v8-phase1 -- \
#     "$(cat tasks/diagnostics/T083-v8-qualification/phase1.sh)"
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
export GIT_OPTIONAL_LOCKS=0

: "${BENCH_OUT:?must run under scripts/imac-bench.sh with BENCH_OUT set}"
: "${BENCH_QUEUE:?must run under scripts/imac-bench.sh with BENCH_QUEUE set}"

PARENT_POLICY="benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json"
PARENT_SHA256="ac5ce05494576fb902d3b8097f2de1fa3d99dd2af3f277a7ce596d87b34fe941"
SOURCE_REV="94efda729e128cefdeda204dd12e67490ee49fbf"
EXPECTED_IMAGE_SHA256="a8d4526fa7b1b8e564d457ed98d6e47681f3d885d56cdf59c856127d5a782e1e"
FORMAL_REV="${FORMAL_REV:-94efda729e128cefdeda204dd12e67490ee49fbf}"
EXISTING_MATRIX="${EXISTING_MATRIX:-$BENCH_QUEUE/20261210T102952Z-t081-build-matrix-r2/out/matrix/identity.json}"
ORIGINAL_A2="${ORIGINAL_A2:-$BENCH_QUEUE/20261210T105838Z-t081-a2-portfolio/out/attempt0/a2.json}"
MAX_LOAD_REPLACEMENTS=0

# Verify exact v7 fat1 recipe, offsets, 11-suite manifest, and parent evidence before timing.
python3 - "$PARENT_POLICY" "$PARENT_SHA256" "$ORIGINAL_A2" "$FORMAL_REV" "$SOURCE_REV" "$EXPECTED_IMAGE_SHA256" <<'PY'
import json, subprocess, sys
from pathlib import Path
from tools.benchmark.build_cache import RUST_RECIPE
from tools.benchmark.development import MANIFEST_PATH, opportunity_ids
from tools.benchmark.layout_identity import OFFSETS, digest
from tools.benchmark.layout_policy import load_policy

parent_path, parent_sha, orig_a2_path, formal_rev, source_rev, expected_sha = (
    Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]), sys.argv[4], sys.argv[5], sys.argv[6]
)
parent = load_policy(parent_path, parent_sha, live=True, live_development=False)
assert parent['host']['recipe'] == RUST_RECIPE, 'RUST_RECIPE differs from v7 fat1 recipe'
assert parent['offsets'] == list(OFFSETS) == [0, 16, 32, 240, 512, 1008], 'OFFSETS mismatch'
assert parent['measurement_schedule'] == {'kind': 'case-shards-v1', 'workers': 4}, 'schedule mismatch'
ids = sorted(opportunity_ids())
assert len(ids) == 11 and 'development/d3-delaunay/tessellate' in ids, f'unexpected dev ids: {ids}'
assert orig_a2_path.is_file(), f'missing v7 portfolio-a2: {orig_a2_path}'
assert digest(orig_a2_path) == parent['evidence']['portfolio-a2']['sha256'], 'v7 portfolio-a2 hash mismatch'
formal_summary = Path(parent['evidence']['formal-summary']['path'])
assert formal_summary.is_file(), f'missing v7 formal-summary: {formal_summary}'
assert digest(formal_summary) == parent['evidence']['formal-summary']['sha256'], 'v7 formal-summary hash mismatch'
eng = json.loads(formal_summary.read_text())['engines']['candidate']
assert eng['source_revision'] == source_rev and eng['binary_sha256'] == expected_sha, (
    f"v7 formal-summary candidate mismatch: got ({eng.get('source_revision')}, {eng.get('binary_sha256')}), "
    f"expected ({source_rev}, {expected_sha})"
)
subprocess.run(['git', 'rev-parse', '--verify', f'{formal_rev}^{{commit}}'], check=True, stdout=subprocess.DEVNULL)
print(f'preflight ok: dev_manifest={digest(MANIFEST_PATH)} cases={len(ids)} formal_rev={formal_rev}')
PY

# Reuse T081's audited 6-variant fat1 matrix if present; otherwise rebuild 94efda72 and verify exact natural hash.
MATRIX_PATH="$EXISTING_MATRIX"
BUILT_LOCAL_MATRIX=0
if [ ! -f "$MATRIX_PATH" ]; then
  echo "phase1: existing T081 matrix not found at $MATRIX_PATH; rebuilding $SOURCE_REV with fat1 recipe" >&2
  python3 -m tools.benchmark.layout_variants --revision "$SOURCE_REV" --output "$BENCH_OUT/matrix"
  rm -rf "$BENCH_OUT/matrix/build" "$BENCH_OUT/matrix/source"
  MATRIX_PATH="$BENCH_OUT/matrix/identity.json"
  BUILT_LOCAL_MATRIX=1
fi

# Collect 11-case development A2 (workers=4, 0 in-process retries; resubmit whole job on DISTURBED:) and freeze seed.json.
python3 - "$MATRIX_PATH" "$EXPECTED_IMAGE_SHA256" "$PARENT_POLICY" "$PARENT_SHA256" "$ORIGINAL_A2" "$SOURCE_REV" "$FORMAL_REV" "$MAX_LOAD_REPLACEMENTS" "$BUILT_LOCAL_MATRIX" <<'PY'
import json, os, sys
from pathlib import Path
from tools.benchmark.case_health import exit_status, require_healthy
from tools.benchmark.layout_development_a2 import bands, collect, original_metrics, replay
from tools.benchmark.layout_identity import digest, write_json
from tools.benchmark.layout_panel import matrix
from tools.benchmark.layout_policy import load_policy
from tools.benchmark.layout_schedule_calibration import retry

(matrix_path, expected_sha, parent_path, parent_sha, orig_a2_path,
 source_rev, formal_rev, max_retries, built_local) = sys.argv[1:10]
matrix_path = Path(matrix_path)
orig_a2_path = Path(orig_a2_path)
out = Path(os.environ['BENCH_OUT']).resolve()

verified = matrix(matrix_path)
assert verified['revision'] == source_rev, f"matrix revision {verified['revision']} != {source_rev}"
assert verified['variants'][0]['sha256'] == expected_sha, 'matrix natural binary sha256 mismatch'

a2_root = out / 'a2'
a2_root.mkdir()
a2_path = retry(a2_root, int(max_retries),
                lambda target: collect(matrix_path, target, expected_sha, 'development', 4))
a2_data = json.loads(a2_path.read_text())
status = exit_status(a2_data)
if status:
    raise SystemExit(status)
require_healthy(a2_data)

a2_packet, dev_raw = replay(a2_path, expected_sha, 'development')
parent = load_policy(Path(parent_path), parent_sha, live=True, live_development=False)
orig_hash = json.loads(orig_a2_path.read_text())['source']['variants'][0]['sha256']
orig_packet, orig_raw = replay(orig_a2_path, orig_hash, 'portfolio')
rebuilt = bands(parent, original_metrics(orig_raw), dev_raw)

seed = {
    'schema_version': 1,
    'artifact_type': 'quickjs-development-a2-bands',
    'parent_policy_sha256': parent_sha,
    'a2_sha256': digest(a2_path),
    'original_a2_sha256': digest(orig_a2_path),
    'formal_source_revision': formal_rev,
    'source_revision': a2_packet['source']['revision'],
    'calibration_binary_sha256': expected_sha,
    'measurement_schedule': a2_packet['measurement_schedule'],
    **rebuilt,
}
seed_path = out / 'seed.json'
write_json(seed_path, seed)

# Record the immutable copied natural binary inside a2/attempt<k>/base0/variant0/qjs for Phase 2.
binary_path = Path(a2_packet['binaries']['0']['base'])
assert digest(binary_path) == expected_sha, 'copied natural binary sha256 mismatch'

summary = {
    'phase': 1,
    'parent_policy': parent_path,
    'parent_sha256': parent_sha,
    'a2_path': str(a2_path),
    'a2_sha256': digest(a2_path),
    'original_a2_path': str(orig_a2_path),
    'original_a2_sha256': digest(orig_a2_path),
    'seed_path': str(seed_path),
    'seed_sha256': digest(seed_path),
    'binary_path': str(binary_path),
    'binary_sha256': expected_sha,
    'source_revision': source_rev,
    'formal_source_revision': formal_rev,
    'built_local_matrix': bool(int(built_local)),
    'new_case_bands': seed['cases']['development/d3-delaunay/tessellate'],
    'lanes': seed['lanes'],
    'v7_lanes': parent['lanes'],
}
write_json(out / 'result.json', summary)
print(json.dumps(summary, indent=2, sort_keys=True))
PY
