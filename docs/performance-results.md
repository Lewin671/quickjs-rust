# Performance results

A dated snapshot of `quickjs-rust` against the pinned QuickJS-NG baseline, for
readers of the [README](../README.md). It is a measurement at one revision on
one machine, not a claim about later revisions. What each lane measures and how
the harness works is in [benchmarking.md](benchmarking.md).

## Snapshot

- `quickjs-rust` commit `95fb0fbb` against QuickJS-NG `v0.15.0-3-gf783018`
  (`third_party/quickjs-ng`).
- One Intel Core i7-10700 iMac, x86_64, macOS 12. Not measured on arm64.
- 30 paired, interleaved blocks per case (`scripts/perf-compare.sh --blocks
  30`), wall time.
- Ratios are `quickjs-rust` time / QuickJS-NG time: below `1.00x` is faster.
  A suite row is the geometric mean over that suite's own cases; suites are
  never pooled into one score.

| Suite | Faster than QuickJS-NG | Time vs. QuickJS-NG | What is timed |
|---|---:|---:|---|
| Kraken 1.1 | 14 / 14 | 0.57x | whole process |
| JetStream 3 (JavaScript subset) | 5 / 5 | 0.67x | whole process |
| SunSpider 1.0 | 17 / 26 | 0.76x | whole process |
| Real-world npm libraries | 8 / 11 | 0.89x | whole process |
| Interpreter microbenchmarks (broad) | 24 / 25 | 0.54x | per operation |
| Generic-path sentinels | 5 / 6 | 0.80x | per operation |

"Whole process" includes startup, parsing, execution and exit. Kraken,
JetStream and SunSpider run as pinned shell ports, so the rows are not
official suite scores. The library suite runs unmodified pinned releases of
`lodash`, `immutable`, `meriyah`, `moment`, `diff`, `papaparse`, `js-yaml`,
`big.js`, `matter-js`, `graphlib` and `d3-delaunay`.

## Where QuickJS-NG is still faster

| Case | Time vs. QuickJS-NG |
|---|---:|
| SunSpider `crypto-md5` | 1.34x |
| SunSpider `access-nbody` | 1.21x |
| library `immutable` | 1.19x |
| SunSpider `crypto-sha1` | 1.15x |
| SunSpider `math-partial-sums` | 1.14x |
| library `meriyah` | 1.13x |
| SunSpider `controlflow-recursive` | 1.12x |
| SunSpider `bitops-3bit-bits-in-byte` | 1.11x |
| SunSpider `bitops-nsieve-bits` | 1.10x |
| SunSpider `3d-raytrace` | 1.10x |
| library `lodash` | 1.05x |
| SunSpider `bitops-bits-in-byte` | 1.04x |
| sentinel `recursive_call_tree` | 1.02x |
| microbenchmark `property_write` | 1.01x |
