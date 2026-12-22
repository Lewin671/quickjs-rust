set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
# T086 call-attribution: per-form cost against QuickJS-NG on the iMac (x86_64).
# Diagnostic only; no figure here decides a promotion.
REV=${REV:?set REV to the revision to measure}
cd "$HOME/Code/co-work-space/projects/quickjs-rust"
W="$BENCH_OUT/attr"; mkdir -p "$W"
df -h /System/Volumes/Data | tail -1

echo "=== BUILD qjs-rust ($REV), canonical recipe ==="
d="$W/src"; mkdir -p "$d"
git archive "$REV" | tar -x -C "$d"
( cd "$d" && \
  CARGO_INCREMENTAL=0 \
  CARGO_ENCODED_RUSTFLAGS=$'-Csymbol-mangling-version=v0\x1f-Cllvm-args=-align-all-functions=4' \
  CARGO_TARGET_DIR="$W/build" \
  cargo build --locked --release -p qjs-cli --features agents \
    --config=profile.release.opt-level=3 \
    '--config=profile.release.lto="fat"' \
    --config=profile.release.codegen-units=1 \
    '--config=profile.release.panic="abort"' )
cp "$W/build/release/qjs" "$W/qjs.rust"
shasum -a 256 "$W/qjs.rust"

echo "=== BUILD quickjs-ng (pinned submodule) ==="
cmake -S third_party/quickjs-ng -B "$W/ng-build" \
  -DCMAKE_BUILD_TYPE=Release -DBUILD_QJS_LIBC=ON > "$W/ng-cmake.log" 2>&1
cmake --build "$W/ng-build" --target qjs_exe -j 4 > "$W/ng-make.log" 2>&1
cp "$W/ng-build/qjs" "$W/qjs.ng"
shasum -a 256 "$W/qjs.ng"
git -C third_party/quickjs-ng rev-parse HEAD
rm -rf "$W/build" "$W/src"
df -h /System/Volumes/Data | tail -1

echo "=== CHECKSUM AGREEMENT (both engines must agree before any number counts) ==="
python3 - "$W" <<'AGREE_EOF'
import json, subprocess, sys
from pathlib import Path
w = Path(sys.argv[1])
man = json.loads(Path('benchmarks/call-attribution-manifest.json').read_text())
wl = 'benchmarks/workloads/call-attribution.js'
def run(cmd, case):
    out = subprocess.run(cmd + [case, '3'], capture_output=True, text=True)
    for line in out.stdout.splitlines():
        if line.startswith('QJS_BENCH_RESULT'):
            return json.loads(line.split(' ', 1)[1])
    raise SystemExit(f'{case}: no result line; stderr={out.stderr[-300:]}')
bad = []
for c in man['cases']:
    r = run([str(w / 'qjs.rust'), '--raw', wl], c['id'])
    n = run([str(w / 'qjs.ng'), wl], c['id'])
    exp = c['operations_per_iteration'] * 3
    if r['checksum'] != n['checksum'] or r['operations'] != n['operations'] or r['operations'] != exp:
        bad.append(c['id'])
    print(f"  {c['id']:24s} ops={r['operations']:6d} rust={r['checksum']:16d} ng={n['checksum']:16d}"
          f" {'ok' if c['id'] not in bad else 'MISMATCH'}")
if bad:
    raise SystemExit(f'ATTRIBUTION ABORTED: engines disagree on {bad}')
print('AGREEMENT ok: all cases identical on both engines, operations match the manifest')
AGREE_EOF

echo "=== ATTRIBUTION: 33 cases, two engines, 30 blocks ==="
python3 -m tools.benchmark \
  --manifest benchmarks/call-attribution-manifest.json \
  --candidate "$W/qjs.rust" --candidate-adapter qjs-rust-raw \
  --quickjs-ng "$W/qjs.ng" --quickjs-ng-adapter qjs-file \
  --blocks 30 --output "$BENCH_OUT/attribution.json"
df -h /System/Volumes/Data | tail -1
echo T086_CALL_ATTR_DONE
