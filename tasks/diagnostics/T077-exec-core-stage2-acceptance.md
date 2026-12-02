# T077 execution-core Stage 2 acceptance

Lead decision (2026-12-02): **accepted as a payoff stage** and integrated on `main`.
Candidate runtime `a41830c1` on `agent/t077-exec-core-s2/agy` (docs head `90f03a49`); preceding
milestone Stage 1 on `main` (`64b59cad`). Stage 2 slims the dispatch loop
([proposal and disassembly receipt](../proposals/T077-exec-core-stage2.md),
[attribution](T077-stage2-attribution/README.md)).

## History before acceptance

The first implementation `e14f724b` cut instructions but regressed a 3-block preview (development
1.006, external 1.095, broad+sentinel 1.112). The single allowed repair round `a41830c1`, attributed
by an IPC bisect on the iMac, removed overlapping 15-byte `Value` stores (store-forwarding stalls),
a nested bitwise jump table and compare-jump BTB aliasing. An independent Claude review of
`64b59cad..a41830c1` found no defects; it surfaced two pre-existing array write bugs fixed separately.

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261202T071508Z-t077-s2-formal-b30` (`a41830c1` vs `64b59cad` and QuickJS-NG), not disturbed,
ready for unit gates with no imprecise cases.

| Aggregate | Candidate/Stage 1 | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9535** | 2.2431 |
| External (45) | **0.8886** | 1.4452 |
| Broad + sentinel (31) | **0.9093** | 1.6753 |

Local regressions (reported, not vetoes): external `kraken-1.1/json-parse-financial` 1.189,
`sunspider-1.0/controlflow-recursive` 1.094, `jetstream3/hash-map` 1.036, `bitops-bitwise-and` 1.028,
`string-unpack-code` 1.021; broad/sentinel `recursive_call_tree` 1.050, `method_call` 1.024;
development `moment/dates` 1.025.

## Held-out acceptance

Job `20261202T071509Z-t077-s2-heldout`: six layouts × 30 pairs, 1,620 valid attempts, 0 heavy
samples. Geomean of medians **0.9722** wall (instructions 0.9700); per-layout 0.9686–0.9754.
Improved: d3-array 0.907, decimal.js 0.919, crypto-js 0.926, mustache 0.971, handlebars 0.997,
ramda 0.999. Slightly slower: esprima 1.020, acorn 1.017, marked 1.001.

## Correctness

At `a41830c1`: `check.sh`, `compare-qjs.sh` (default and `QJS_DISABLE_IC=1`), 0-warning release
build, complete configured Test262 `--all` 42,672/42,672 with 0 actionable gaps (burndown
recorded), depth probe 28/28 vs Stage 1 with 0 `stack-abort` and higher depth on every probe,
binding fuzz 8,000 seeds with 0 REGR/INCONS/CHANGED, debug stress 2,306/2,306 with and without
`QJS_FORCE_EVAL_EXPOSURE`. Release x86_64: `dispatch::<false>` 20,128 B, combined 41,104 B,
frame 440 B (target 192 B not met), one `poll_interrupt_slow`, one inline `Rc::drop_slow`.
