# T077 execution-core Stage 0 acceptance

Lead decision (2026-12-01): **accepted as a payoff stage** and integrated on `main`.
Candidate runtime `7ca41ff5` on `agent/t077-exec-core/agy`; preceding milestone `427b8714`.
The independent review fix `30dc9d81` (prologue-stop debug invariant, scanned-distance
Latin-1 search budget) landed after collection; it touches only a debug assertion and the
periodic-input KMP fallback point, so the measured binary stands for the stage.

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261201T195513Z-t077-s0-formal-b30` (`7ca41ff5` vs `427b8714` and QuickJS-NG), not
disturbed. Geomeans of per-case ratios:

| Aggregate | Candidate/base | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9480** | 2.5158 |
| External (45) | **0.9697** | 1.6457 |
| Broad + sentinel (31) | **0.9445** | 1.9491 |

No development case regressed beyond 2%. External cases above 1.02: `kraken-1.1/json-parse-financial`
1.078, `sunspider-1.0/3d-morph` 1.035, `kraken-1.1/audio-dft` 1.026 (local, reported, not vetoes
under the overall-first rule). The selection portfolio improves because every contributing lane does.

`broad/object_allocation` was imprecise (0.9972 [0.9917, 1.0627]); the formal continuation
`20261201T204146Z-t077-s0-formal-continuation` reached the 240-block cap still imprecise
(1.0097 [1.0022, 1.0499]), so it is recorded as imprecise on this host and is diagnostic only.

## Held-out acceptance

Job `20261201T195513Z-t077-s0-heldout`: six-layout panel, 30 pairs each (1,620 valid attempts,
0 invalid; one heavy background sample from `searchpartyuseragent`, below the panel's invalid cap).
All nine held-out cases improved; geomean of medians **0.9759** wall (instructions 0.9772); every
layout's geomean lies in 0.9727–0.9795.

## Correctness

At `7ca41ff5`: `check.sh`, `compare-qjs.sh`, complete configured Test262 `--all` (42,672/42,672,
0 actionable gaps, burndown recorded), depth probe 28/28 with 0 `stack-abort`, binding fuzz
8,000 seeds with 0 REGR/INCONS/CHANGED. At `30dc9d81`: `check.sh` green. An independent Claude
review of `427b8714..7ca41ff5` found no correctness defect; its should-fix and nits are `30dc9d81`.
