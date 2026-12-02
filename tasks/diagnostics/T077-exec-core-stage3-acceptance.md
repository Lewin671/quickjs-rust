# T077 execution-core Stage 3 acceptance

Lead decision (2026-12-02): **accepted as a payoff stage** and integrated on `main`.
Measured candidate runtime `6bd86f03` on `agent/t077-exec-core-s3/agy`; branch head `c47174c1`
adds the lead's review fix (template sharing across IC clones, in-use clones never evicted, dead
primary reuses an existing clone), which touches only closure creation and template literal cold
paths. Preceding milestone Stage 2 on `main` (`1ad0109c`).
[Proposal and receipts](../proposals/T077-exec-core-stage3.md), [attribution](T077-stage3-attribution/README.md).

## History before acceptance

- `b14b9f65` (call-trampoline repair, Latin-1 atoms, `LayoutId` IC flattening keeping `RefCell`,
  `MegaTable`) measured development 0.9354 / external 0.9564 / broad+sentinel 0.9394
  (`20261202T120000Z-t077-s3-formal-b30`, informational). The `RefCell` split (S3.b) was skipped:
  after flattening the borrow costs seven scalar instructions.
- Independent review 1 found per-domain `LayoutId`s aliasing when one compiled body runs under
  several `AtomDomain`s (S3 regression) and a pre-existing Wide-atom bug (`JsString` atom-flag
  inequality made dead Wide keys un-removable; non-Latin-1 property keys vanished after re-intern).
  Repair `9094be7e..37b6f144` added the `IcDomainGuard` and content-keyed Wide atoms.
- Review 2 found the guard cloned the whole body per closure in later domains (memory blow-up) and
  copied `template_objects` (broken template identity). Repair `6bd86f03` rebinds dead domains in
  place, caches one clone per live domain and keys templates by (site, realm).
- Review 3 found FIFO eviction past four live domains and a dead primary ignoring an existing clone
  broke template identity; the lead fixed both in `c47174c1`. Review 3 also confirmed a pre-existing
  leak: a dropped `Runtime` keeps its realms and domain alive (≈0.76 MB per runtime).

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261202T151019Z-t077-s3r2-formal-b30` (`6bd86f03` vs `1ad0109c` and QuickJS-NG), not
disturbed, ready for unit gates with no imprecise cases.

| Aggregate | Candidate/Stage 2 | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9337** | 2.1003 |
| External (45) | **0.9491** | 1.3672 |
| Broad + sentinel (31) | **0.9384** | 1.5824 |

No development case regressed beyond 2%. Local regressions (reported, not vetoes): broad
`plain_function_call` 1.035, `function_call_reordered` 1.031, `array_dynamic_read` 1.024; external
`kraken-1.1/imaging-desaturate` 1.022.

## Held-out acceptance

Job `20261202T151021Z-t077-s3r2-heldout`: six layouts × 30 pairs, 1,620 valid attempts, 0 heavy
samples. Geomean of medians **0.9650** wall (instructions 0.9596); per-layout 0.9591–0.9682.
Improved: esprima 0.895, acorn 0.947, d3-array 0.955, crypto-js 0.957, mustache 0.969, ramda 0.974,
marked 0.982, decimal.js 0.997; handlebars 1.015.

## Correctness

At `6bd86f03`: `check.sh`, `compare-qjs.sh` (default and `QJS_DISABLE_IC=1`), 0-warning release
build, complete configured Test262 `--all` 42,672/42,672 with 0 actionable gaps (burndown recorded),
depth probe 28/28 vs Stage 2 with 0 lost depth, binding fuzz 8,000 seeds with 0 REGR/INCONS/CHANGED,
debug stress 2,326/2,326 with and without `QJS_FORCE_EVAL_EXPOSURE`. At `c47174c1`: 2,328 unit
tests and `check.sh` green. Release x86_64 dispatch is byte-identical to `b14b9f65`
(`dispatch::<false>` 20,976 B, combined 42,784 B).
