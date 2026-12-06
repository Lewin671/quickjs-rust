# RegExp Differential Fuzzer (`tools/regexp_fuzz`)

Deterministic seeded differential fuzzer comparing `quickjs-rust` against Node/V8 (default when `node` is on `PATH`) or the pinned `third_party/quickjs-ng` binary over generated patterns, multiple inputs per pattern, and flag combinations (`exec`, `test`, `Symbol.match`, `Symbol.search`, `Symbol.replace`, `Symbol.split`, captures, named `groups`, `indices`, and `lastIndex`).

Generator coverage includes quantified depth-0 capturing and non-capturing groups, `\p`/`\P` Unicode properties (`Lu`, `Ll`, `Lt`, `Lowercase`, `ASCII`, `Letter`, `Number`, `Script=Greek`) both standalone and inside `[...]`/`[^...]` under `u`/`iu`/`v`/`iv`, case-folding edge cases (`ſ`, `K`, `ß`, `ẞ`, `İ`, `ı`, `σ`/`ς`/`Σ`, `ǅ`, Deseret astral pairs), and lone surrogates.

## Usage

```bash
# Default: 8,000 seeds x 3 inputs/seed against Node/V8 (falls back to QuickJS-NG if node is absent)
python3 tools/regexp_fuzz/fuzz.py --seeds 8000 \
  --rust-bin target/release/qjs

# Explicitly compare against pinned QuickJS-NG (skips ES2024 /v flags)
python3 tools/regexp_fuzz/fuzz.py --seeds 8000 \
  --ref ng \
  --rust-bin target/release/qjs \
  --ng-bin third_party/quickjs-ng/build/qjs
```
