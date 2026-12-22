#!/usr/bin/env bash
# T086 Policy v9 Qualification -- Phase 1: rebuild the image matrix, 13-case development A2
# and 10-case held-out A2, freeze the development seed.
#
# Rebuilds v8's qualified image (94efda72, natural sha a8d4526f...) with the six layout
# offsets at the REF checkout: T081's matrix records a host identity that predates the
# held-out manifest entry, so A2 collection would refuse it. The natural hash must come out
# identical or the job stops before any timing. Then collects both six-placement x
# five-pair A2 packets (workers=4, no in-process retries) and freezes seed.json.
#
# Invocation (REF = the commit that carries the manifest entries):
#   scripts/imac-bench.sh run --ref $REF --with 94efda72 --timing --name t086-v9-phase1 -- \
#     "$(cat tasks/diagnostics/T086-v9-qualification/phase1.sh)"
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
export GIT_OPTIONAL_LOCKS=0

: "${BENCH_OUT:?must run under scripts/imac-bench.sh with BENCH_OUT set}"
: "${BENCH_QUEUE:?must run under scripts/imac-bench.sh with BENCH_QUEUE set}"

PARENT_POLICY="benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v8.json"
PARENT_SHA256="639016daf92c61fb3b4c4c16030148127627fa819bf4441465313cf5701bebb5"
SOURCE_REV="94efda729e128cefdeda204dd12e67490ee49fbf"
EXPECTED_IMAGE_SHA256="a8d4526fa7b1b8e564d457ed98d6e47681f3d885d56cdf59c856127d5a782e1e"
FORMAL_REV="${FORMAL_REV:-94efda729e128cefdeda204dd12e67490ee49fbf}"
MAX_LOAD_REPLACEMENTS=0

# Preflight: v8 is loaded as an archived inventory, and the live host must equal v8's host
# with exactly the held-out manifest digest moved. No timing happens before this passes.
python3 - "$PARENT_POLICY" "$PARENT_SHA256" "$FORMAL_REV" <<'PY'
import subprocess, sys
from pathlib import Path
from tools.benchmark.build_cache import RUST_RECIPE
from tools.benchmark.development import MANIFEST_PATH, opportunity_ids
from tools.benchmark.held_out import MANIFEST_PATH as HELD_MANIFEST, opportunity_ids as held_ids
from tools.benchmark.layout_held_out_policy import grown_host
from tools.benchmark.layout_identity import OFFSETS, digest, host_identity
from tools.benchmark.layout_policy import HELD_OUT_RULE, load_policy

parent_path, parent_sha, formal_rev = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
parent = load_policy(parent_path, parent_sha, live=False, live_development=False)
assert parent['host']['recipe'] == RUST_RECIPE, 'RUST_RECIPE differs from the v8 fat1 recipe'
assert parent['offsets'] == list(OFFSETS) == [0, 16, 32, 240, 512, 1008], 'OFFSETS mismatch'
assert parent['measurement_schedule'] == {'kind': 'case-shards-v1', 'workers': 4}, 'schedule mismatch'
assert parent['formal_lane_schedule'] == 'workers-4' and parent['held_out_rule'] == HELD_OUT_RULE
live, grown = host_identity(), grown_host(parent['host'])
assert live == grown, 'live host differs from v8 beyond the held-out manifest digest: ' + str(
    sorted(k for k in set(live) | set(grown) if live.get(k) != grown.get(k)))
assert live['manifests']['benchmarks/held-out-preview.json'] != parent['host']['manifests']['benchmarks/held-out-preview.json']
dev, held = sorted(opportunity_ids()), sorted(held_ids())
assert len(dev) == 13 and 'development/zod/validate' in dev and 'development/jsonata/transform' in dev, dev
assert len(held) == 10 and 'held-out/mobx/reactions' in held, held
assert set(parent['held_out']) < set(held) and len(parent['cases']) == 87
subprocess.run(['git', 'rev-parse', '--verify', f'{formal_rev}^{{commit}}'], check=True, stdout=subprocess.DEVNULL)
print(f'preflight ok: dev_manifest={digest(MANIFEST_PATH)} held_manifest={digest(HELD_MANIFEST)} dev={len(dev)} held={len(held)}')
PY

# Rebuild the six-variant matrix at the live host identity; stop if the natural image differs.
python3 -m tools.benchmark.layout_variants --revision "$SOURCE_REV" --output "$BENCH_OUT/matrix"
rm -rf "$BENCH_OUT/matrix/build" "$BENCH_OUT/matrix/source"
MATRIX_PATH="$BENCH_OUT/matrix/identity.json"

python3 - "$MATRIX_PATH" "$EXPECTED_IMAGE_SHA256" "$PARENT_POLICY" "$PARENT_SHA256" "$SOURCE_REV" "$FORMAL_REV" "$MAX_LOAD_REPLACEMENTS" <<'PY'
import json, os, sys
from pathlib import Path
from tools.benchmark.case_health import exit_status, require_healthy
from tools.benchmark.layout_development_a2 import bands, collect, replay
from tools.benchmark.layout_development_qualification import replay_original
from tools.benchmark.layout_identity import digest, write_json
from tools.benchmark.layout_panel import matrix
from tools.benchmark.layout_policy import load_policy
from tools.benchmark.layout_schedule_calibration import retry

matrix_path, expected_sha, parent_path, parent_sha, source_rev, formal_rev, max_retries = sys.argv[1:8]
matrix_path = Path(matrix_path)
out = Path(os.environ['BENCH_OUT']).resolve()

verified = matrix(matrix_path)
assert verified['revision'] == source_rev, f"matrix revision {verified['revision']} != {source_rev}"
assert verified['variants'][0]['sha256'] == expected_sha, (
    'rebuilt natural image differs from the qualified image: ' + verified['variants'][0]['sha256'])

parent = load_policy(Path(parent_path), parent_sha, live=False, live_development=False)
original_path = Path(parent['evidence']['portfolio-a2']['path'])
assert original_path.is_file(), f'missing v7 portfolio-a2: {original_path}'
original = replay_original(parent, original_path)   # proves the file is the parent's evidence

def collect_lane(name, lane):
    root = out / name
    root.mkdir()
    path = retry(root, int(max_retries), lambda target: collect(matrix_path, target, expected_sha, lane, 4))
    data = json.loads(path.read_text())
    status = exit_status(data)
    if status:
        raise SystemExit(status)
    require_healthy(data)
    return path

a2_path = collect_lane('a2', 'development')
held_a2_path = collect_lane('held-a2', 'held-out')

a2_packet, dev_raw = replay(a2_path, expected_sha, 'development')
held_packet, _ = replay(held_a2_path, expected_sha, 'held-out')
assert a2_packet['host'] == held_packet['host'], 'development and held-out A2 hosts differ'
rebuilt = bands(parent, original, dev_raw)
seed = {
    'schema_version': 1,
    'artifact_type': 'quickjs-development-a2-bands',
    'parent_policy_sha256': parent_sha,
    'a2_sha256': digest(a2_path),
    'original_a2_sha256': digest(original_path),
    'formal_source_revision': formal_rev,
    'source_revision': a2_packet['source']['revision'],
    'calibration_binary_sha256': expected_sha,
    'measurement_schedule': a2_packet['measurement_schedule'],
    **rebuilt,
}
seed_path = out / 'seed.json'
write_json(seed_path, seed)
binary_path = Path(a2_packet['binaries']['0']['base'])
assert digest(binary_path) == expected_sha, 'copied natural binary sha256 mismatch'

new_ids = sorted(set(seed['cases']) - set(parent['cases']))
assert new_ids == ['development/jsonata/transform', 'development/zod/validate'], new_ids
assert all(seed['cases'][n] == v for n, v in parent['cases'].items()), 'retained v8 case band changed'
summary = {
    'phase': 1,
    'parent_policy': parent_path,
    'parent_sha256': parent_sha,
    'a2_path': str(a2_path), 'a2_sha256': digest(a2_path),
    'held_out_a2_path': str(held_a2_path), 'held_out_a2_sha256': digest(held_a2_path),
    'original_a2_path': str(original_path), 'original_a2_sha256': digest(original_path),
    'seed_path': str(seed_path), 'seed_sha256': digest(seed_path),
    'matrix_path': str(matrix_path),
    'binary_path': str(binary_path), 'binary_sha256': expected_sha,
    'source_revision': source_rev, 'formal_source_revision': formal_rev,
    'new_case_bands': {n: seed['cases'][n] for n in new_ids},
    'lanes': seed['lanes'], 'v8_lanes': parent['lanes'],
}
write_json(out / 'result.json', summary)
print(json.dumps(summary, indent=2, sort_keys=True))
PY
