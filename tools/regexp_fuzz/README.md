# RegExp Differential Fuzzer (`tools/regexp_fuzz`)

Deterministic seeded differential fuzzer comparing `quickjs-rust` against the pinned `third_party/quickjs-ng` binary over generated patterns, inputs, and flag combinations (`exec`, `test`, `Symbol.match`, `Symbol.search`, `Symbol.replace`, `Symbol.split`, captures, named `groups`, `indices`, and `lastIndex`).

## Usage

```bash
python3 tools/regexp_fuzz/fuzz.py --seeds 2500 \
  --rust-bin target/release/qjs \
  --ng-bin third_party/quickjs-ng/build/qjs

# Optional: compare all flags including ES2024 /v (unicodeSets) against Node/V8
# (pinned third_party/quickjs-ng does not enable full Unicode mode under /v).
python3 tools/regexp_fuzz/fuzz.py --seeds 2500 \
  --rust-bin target/release/qjs \
  --node-bin "$(which node)"
```
