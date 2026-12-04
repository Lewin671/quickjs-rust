# T077 execution-core Stage 6 acceptance

Lead decision (2026-12-04): **accepted as a payoff stage** and integrated on `main`.
Measured candidate runtime `22979fda` on `agent/t077-exec-core-s6/agy`; later branch commits add only
receipts, the resume block and this record. Preceding milestone: `main` `58a7a980` (Stage 5).
[Proposal, lead amendments and receipts](../proposals/T077-exec-core-stage6.md),
[attribution](T077-stage6-attribution/README.md).

Stage 6 adds:
- **S6.1a:** `JsString::property_key_lease` on string-keyed object, array and function lookups
  (development `property_text_probes` 15.49M → 9.27M); non-index `StringWrapper` layouts
  (`String.prototype`) admitted to the monomorphic IC; one copy of `try_fast_get_method_named`
  (7,056 B → 2,304 B).
- **S6.1b:** `MONO_MEGA_SENTINEL`, a generalized `SharedPoly` (own data, missing and inherited-constant
  ways), a `SharedPoly` write fast path with two `AddEntry` recipes, and removal of redundant IC re-probing
  in `prop_ops.rs` (development `ic_object_misses` 3.74M → 1.53M).
- **S6.2:** `Cell` fast fields on `GlobalBindingCache`, an out-of-line compare slow path
  (`try_compare_jump_false_general` 7,824 B → 1,584 B), warm `realm_binding_slots` in captured-cell loads,
  and one `with_captured_local_ref` helper that keeps captured-local receivers on the property fast paths.
- **S6.3:** `store_into_undefined_slot`, one `push_borrowed_leaf_frame` shared by `CallLocal`/`CallGlobal`,
  `FAST_CALL_CLEAN_SIMPLE`, in-place `ActiveFrameCache` population, and no `compute_fast_local_flags`
  recomputation when every local is written (`try_fast_direct_leaf_call` 5,024 B → 3,120 B).

## History before acceptance

- The lead amended the frozen proposal:
  - S6.1 was split into two separately screened sub-steps.
  - The `MegaTable` resize had to be justified by counters first. The counters showed no conflict misses
    on `moment`; the misses came from five-fold IC re-probing. The table stayed at 1,024 entries.
  - The unfrozen `ColdFrame` item was dropped.
  - Each sub-step was screened on both instructions and cycles.
- The pre-repair preview (`3d35be51`, `20261204T040927Z-t077-s6-preview`) was only marginal: development
  0.9942, external 0.9994. The single repair round (`22979fda`) did three things:
  - outlined the captured-local slow paths;
  - dropped `&meta` from the dense hot paths;
  - packed `SharedPoly` kinds into slot bits 29–31.
- An independent review of `58a7a980..22979fda` found it mergeable with no bugs. It ran:
  - new IC/global/captured-receiver and call fuzzers: about 12,000 release seeds and 2,000 debug seeds;
  - the Stage 4 and 5 reviewer fuzzers;
  - 27,406 Test262 cases;
  - 2,380/2,380 debug-stress tests in both exposure modes.

  Head-vs-base differences were 0.

## Formal comparison (iMac, 30 blocks, wall time)

Job `20261204T054210Z-t077-s6-formal-b30` compares `22979fda` with `58a7a980` and QuickJS-NG. It was not
disturbed (light background activity in 1 sample), it is ready for unit gates, and no case is imprecise.

| Aggregate | Candidate/`58a7a980` | Candidate/NG |
| --- | ---: | ---: |
| Development (10) | **0.9802** | 1.8999 |
| External (45) | **0.9891** | 1.2432 |
| Broad + sentinel (31) | **0.9882** | 1.4551 |
| Equal-case selection portfolio (86) | **0.9877** | — |

The three Stage 5 regressions: `string_slice` and `top_level_function_call` recovered (preview 0.922 and
0.929). `array_allocation` was not above 1.02 in the formal run.

Local regressions are reported here; they are not vetoes:
- broad:
  - `property_dynamic_read` 1.129, attributed to the `property_key_lease` memo cost on freshly built
    string keys;
  - `array_write` 1.105;
  - `many_locals_call` 1.039;
  - `property_write` 1.022.
- external:
  - `imaging-desaturate` 1.056;
  - `bitops-nsieve-bits` 1.037;
  - `audio-fft` 1.036;
  - `audio-beat-detection` 1.030;
  - `access-fannkuch` 1.024;
  - `audio-dft` 1.022.
- development: `big.js/arith` 1.029.

The array and numeric cases are not yet diagnosed and are the first item for the next attribution.

## Held-out acceptance

Job `20261204T054211Z-t077-s6-heldout` ran six layouts × 30 pairs: 1,620 valid attempts and 0 heavy
samples (light background activity in 3 samples).
- Geomean of medians: **0.9595** wall (instructions 0.9676).
- Per layout: 0.9569–0.9616.
- All nine cases improved:
  - handlebars 0.917;
  - mustache 0.942;
  - acorn 0.943;
  - esprima 0.945;
  - d3-array 0.969;
  - ramda 0.974;
  - crypto-js 0.979;
  - decimal.js 0.983;
  - marked 0.986.

## Correctness

All checks below were run at `22979fda`:
- `check.sh`, with 2,380 `qjs-runtime` tests, 23 `runtime_drop` tests and a multi-realm
  `GlobalBindingCache` teardown test.
- `compare-qjs.sh`, both default and with `QJS_DISABLE_IC=1`.
- A 0-warning release build.
- The complete configured Test262 `--all --exact`: 42,672/42,672 with 0 gaps; results are unchanged.
- The depth probe: 28/28 vs `58a7a980`, with 0 lost depth.
- Binding fuzz with 8,000 seeds: 0 REGR, 0 INCONS and 0 CHANGED.
- Dual debug stress: 2,380/2,380, both with and without `QJS_FORCE_EVAL_EXPOSURE`.
- The Stage 4 and Stage 5 reviewer corpora and fuzzers: 0 diffs or crashes.

After the merge, the lead ran `compare-qjs` on `main`.

Release x86_64 `dispatch::<false>` measures 20,960 B, within the 21,504 B budget, and the `subq $456`
frame did not grow. Dev-lane max RSS geomean is 0.975.
