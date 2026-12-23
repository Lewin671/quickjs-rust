# Tasks

Active and blocked tasks open with a resume block; historical records live under `archive/`. For a new task, copy [TEMPLATE.md](TEMPLATE.md). One slice of a task is one
reviewable unit: verify it with its focused command before and after, and
update the resume block in the commit that lands it. When a task closes, move it to `archive/` with `git mv` and move its row below.

## Active
| Task | Status | What it is |
| --- | --- | --- |
| [T077](T077-core-rebuild.md) core rebuild | active | Execution-core Stages 0–19 on `main` ([log](archive/T077-core-rebuild-log.md)); `S19.1`/`S19.2` accepted and merged (`f3ffb695`), `S19.3` skipped, `S19.5`/`S19.6` deferred into T082; keeps `S19.4` and the standing rules. Structural NG-gap work moved to [T082](T082-structural-ng-gap.md). |
| [T082](T082-structural-ng-gap.md) structural NG gap | active | Structural QuickJS-NG gap closure under Policy v8: A1+Lex ([log](archive/T082-log.md)), Iter, T0a, `t082-tax-fix`, D1, B1e, B2, Waves 3–12 (`56193581`, `72/87 < 1.0x` NG) on `main`; 15 cases `>= 1.00x` NG remain for Wave 13+. |
| [T018](T018-broad-performance.md) broad performance | active | The performance campaign contract and its targets against QuickJS-NG. Start performance work here, then follow [the workflow](../docs/performance-workflow.md). |
| [T022](T022-performance-priority-controller.md) priority controller | active | The rules that select and stop performance units ([staged-migration rationale](archive/T022-staged-migration-rationale.md)); iMac Policy v8 binds. |
| [T017](T017-performance-benchmark-system.md) benchmark system | active | The measurement platform; iMac `cgu=1` Policy v8 and layout pinning are active, fixed-hardware CI milestones M6/M7 remain open. |
| [T013](T013-temporal-campaign.md) Temporal | blocked | Not started. Temporal is outside ES2025 and the reference engine's Test262 configuration skips it. |

Current complete scans pass every configured case; historical invalid CLI-agent pins are documented in [T077 verification](diagnostics/T077-s2-r2-agent-pin-verification.md) (see
[conformance records](../docs/conformance/README.md)); [T043 history](archive/T043-derived-constructor-eval-context.md) records
two remaining baseline programs outside that standing. Take broader conformance work from `./scripts/find-qjsng-gaps.sh`.

Performance entries record scope and outcomes, not priority. T077 follows its authorized rebuild stages; other units use a freshly generated opportunity queue. Reopening a closed proposal needs a new profile and a newly frozen plan; a rejected implementation does not ban its whole mechanism family (T022 states the rule).

## Closed

Each file is under `archive/` with a resume block; outcomes record what happened.

| Task | Outcome |
| --- | --- |
| [T086 modern call paths](archive/T086-modern-call-paths.md) | Completed (2026-12-23): callback register teardown fix (`e9b7bee2`), `call-attribution` diagnostic lane, Policy v9 (`1714cee0`), Stage P (`d3144d2a`, overall-first: Dev `0.965x`, Ext `0.986x`, All89 `0.978x`, Held-out `0.965x`), Stage C layer C1 (`f5a458bc`, overall-first: Dev `0.9964x`, Ext `0.9969x`, All89 `0.9980x`, Held-out `0.9681x`), exotic private elements (`f8798c4f`), Stage I (`a0d82975`, unconditional Policy v9 `retained`: `lodash/transform` `0.9337x` / `0.9904x` NG raising Dev `<1x` NG to `10/13`, `ramda/pipeline` `0.9511x`), and debug-stress fixes (`53ca08c4`) landed on `main`; Stage C layer C2 (`t086-stage-c2`) closed-rejected after `2/2` K=6 panel attempts without merging runtime code (Attempt 2 restored byte-identical `run_frame_dispatch_fast` and `88/89` pass, but probing `resume_after_miss` on non-`Return` exits slowed all 5 lanes: Dev `1.0064x`, Ext `1.0032x`, All89 `1.0033x`; diagnostic branch `origin/agent/t086-stage-c2/claude` retained). |
| [T085 native recursion & drop stack safety](archive/T085-native-recursion-stack-safety.md) | Completed (2026-12-19): iterative `Drop`/`Rc`/AST teardown, iterative prototype/bound/postfix-chain handling, unified `StackPolicy` `RangeError` guards (join/flat/parser/compiler/RegExp/modules), 18/18 2 MiB small-stack tests, and layout-neutral iMac verification (`1.0002x` insns / `0.9994x` wall natural87, `1.0014x` insns / `0.9998x` wall held-out9). |
| [T080 Object toString / hasOwn / isArray conformance](archive/T080-object-tostring-hasown-conformance.md) | Completed (2026-12-19): closed all four ES2025 gaps (`Object.create(arguments)` tag, Proxy prototype `get` trap on primitives, `Object.hasOwn(revokedProxy, k)` `TypeError`, cross-realm/Proxy `Array.isArray(Array.prototype)`) and `vm_fast_native` Invariant 3 cleanup; 0 NG gaps. |
| [T079 RegExp.prototype.test exec override](archive/T079-regexp-test-exec-override.md) | Completed (2026-12-19): `native_regexp_prototype_test` routes through `Get(R, "exec")` / `RegExpExec` (ES2025 22.2.6.16 & 22.2.7.1) and `fast_regexp_prototype_test_in_realm` bails unless `%RegExp.prototype.exec%` is unmodified; 0 NG gaps on `built-ins/RegExp/prototype/test`. |
| [T084 top-level `for (let)` global lexical conflict](archive/T084-top-level-for-let-global-lexical-conflict.md) | Completed on `main` (`1b4bf41b`, 2026-12-13): `lexical_declared_names` scopes `for`/`for-in`/`for-of`/`switch` locally and `collect_hoisted_locals` guards Annex B; 1,542/1,542 upstream Test262 pass with 0 NG gaps. |
| [T083 ES2015+ portfolio coverage & policy v8](archive/T083-es2015-portfolio-coverage.md) | Completed on `main` (2026-12-13): `d3-delaunay` 6.0.6 added as the 11th development suite (`65018e9b`), additive `v7 -> v8` publisher fix landed (`861bdbfe`), and `imac-x86_64-rust1.95-fat1-layout-v8.json` (`639016da...`, 87 selection + 9 held-out) qualified with zero failures ([record](diagnostics/T083-v8-qualification/README.md)). |
| [T081 cgu=1 recipe & layout policy v7](archive/T081-cgu1-layout-policy-v7.md) | Completed on `main` (`ae81b4fb`): the measurement recipe is `codegen-units=1` and `fat1-layout-v7` binds. Per-case instruction bands tightened `8.6x` on median to the `1.01` floor, so a ratio off `1.000` now means changed work. No figure converts across the recipe boundary; the offset `64 -> 32` swap was measured to buy nothing. |
| [T078 clean core](archive/T078-clean-core-architecture.md) | Completed on `main` (`22e8f8a6`): `Runtime`/`Realm` API, typed internal slots, real multi-Realm, recursion guards + single `RegCode` VM (-8 accelerators), safe-Rust cycle GC + weak tables, and `Latin1 \| Wide` `JsString`. |
| [T073 local-read bimodality](archive/T073-local-read-bimodal.md) | Diagnosis complete: candidate text-layout CPU tails; case-health containment adopted in T017. |
| [T057 string code units](archive/T057-string-code-units.md) | Stage 1 & UTF-16 fix (`b419d71e`) landed; stage 2 abandoned; `Latin1 \| Wide` `JsString` landed in T078 (`22e8f8a6`). |
| [T045 boxed demand provenance](archive/T045-typed-loop-boxed-demand-provenance.md) | Superseded: pre-T078 typed-loop candidate never promoted; typed-loop tiers removed in T078 (`22e8f8a6`). |
| [T040 x86_64 general optimization](archive/T040-imac-general-performance.md) | Superseded: 2026-10-16 campaign closed at `153c1fe5`; current x86_64 general optimization runs under [T082](T082-structural-ng-gap.md). |
| [T038 audio-dft variance](archive/T038-audio-dft-variance.md) | Closed-deprioritized: diagnostic complete, no engine variance fix implemented; audio-dft/Gaussian placement variance remains unresolved and deprioritized. |
| [T037 integration batch 1](archive/T037-integration-batch-1.md) | Closed-landed (`af4d0d3c`/`dbf98c55`): both batch-1 promotions retained under lead amendment; audio-dft placement variance remains unresolved and deprioritized ([T038](archive/T038-audio-dft-variance.md)). |
| [T036 mixed-call migration](archive/T036-mixed-call-execution-design.md) | Superseded: four-stage migration not approved; superseded by T078/T077/T082. |
| [T033 wide-tier interpreter exits](archive/T033-wide-tier-interpreter-exits.md) | Rejected & superseded: frozen unit rejected; wide/compact tiers replaced by single `RegCode` VM in T078 (`22e8f8a6`). |
| [T074 direct eval scope](archive/T074-direct-eval-scope-model.md) | Implemented and verified on main via T077 S3b; T043/T074 direct-eval repros pass at `9d1a4bb5`. |
| [T076 executor bundle](archive/T076-executor-bundle.md) | Lead review: all three units missed frozen gates; closed, candidates preserved on their branches, no retry. |
| [T075 executor anatomy](archive/T075-executor-anatomy.md) | Diagnosis retained; incremental proposal queue superseded by T077. |
| [T068 post-T066 profiles](archive/T068-post-t066-profile.md) | Revision-bound attribution retained; incremental proposal queue superseded by T077. |
| [T065 interpreter core v3](archive/T065-interpreter-core-v3.md) | Lead/user 2026-10-29 supersedes no-rewrite decision with T077; v3 target/migration retired. |
| [T056 interpreter core v2](archive/T056-interpreter-core-v2.md) | Remaining work superseded by T077; failed attempts/evidence preserved without retries. |
| [T072 live property proof](archive/T072-live-property-proof.md) | Closed without promotion under the lead decision: both unchanged-candidate screens incomplete on collection failures; triage 0.949774 and exact zero gaps remain, full performance standing unavailable. |
| [T071 lexical context](archive/T071-lexical-context-gaps.md) | Parked by the lead, not integrated: deferred class-key fixes pass correctness but cost ordinary code up to +3% instructions after three repair rounds; [review](archive/T071-lexical-context-review.md); folded into T074 design. Branch `agent/t071-lexical-context-gaps/codex` retained. |
| [T070 ownership transfer](archive/T070-value-transport.md) | Closed without promotion: attempt 1 declined; broader triage 0.975245 misses <=0.97; one screen unused; implementation retained on owner branch. |
| `T069-call-activation.md` | Promoted by the lead under overall-first: formal development 0.957, external 0.998, portfolio 0.992, held-out 0.930, zero Test262 gaps; deferred-key receiver regression found in review and repaired. |
| `T067-x86-resource-manifest.md` | Resource lane derives a qualified manifest for the measuring host (iMac x86_64 fat16-abort); base-vs-base qualification size 1.0, fresh 0.990, RSS 1.0. |
| `T066-size-class-allocator.md` | Promoted under the lead decision: CLI size-class allocator, development 0.898× main (NG 3.07×→2.75×), held-out 0.72–0.96; sentinel lane cost accepted by the user; resource gate unsatisfiable on x86 (tooling gap). |
| [T064 kernel isolation](archive/T064-kernel-isolation.md) | Static Darwin x86_64 `.text` symbol-layout check for the `quickjs-rust` JavaScript bytecode interpreter's hot dispatch functions ("kernel" here means JS interpreter dispatch code, not an OS kernel or AI accelerator compute kernel). Stage K aborted before timing: K1/Repair 1 static and correctness gates pass, same 46/86 instruction cases block; outlining abandoned; [plan closure/ledger](archive/T064-kernel-layout-authority-closure.md), M1 A/B blocked, T056 moves to M2. |
| `T063-string-canonical.md` | Surrogate pairs stored canonically at construction; instruction repair; regression screen passed (lanes 0.998-1.008); integrated ([correctness](archive/T063-correctness-verification.md), [instructions](archive/T063-instruction-diagnosis.md)). |
| `T058-regexp-lazy-quantifiers.md` | Fixed-candidate v6 unit retained: papaparse/csv 0.0806 at formal, 86/86 selection and 9/9 held-out pass, Test262 42,672/42,672; candidate `736200aa`, integration pending. |
| `T062-formal-precision-rule.md` | Prospective v6 two-look exact-median formal gates; v5 measurement/bands retained; historical attempts unchanged. |
| `T061-quick-triage.md` | Queue-only v5 fixed-subset diagnostics; T058 validation took 9.01 min, verdict unclear, no acceptance changes. |
| `T060-parallel-layout-policy-v5.md` | Workers-4 policy v5 qualified (SHA-256 `f3e8ef40...`): case-sharded collection, screens and K=6 panels 2.55x faster than serial. |
| `T059-held-out-layout-policy-v4.md` | Policy v4 qualified (SHA-256 `1eb7de46...`): six-layout held-out bands, held-out and lane events resolved by K=6, candidate formal continuation. |
| `T054-execution-layout-regions.md` | Original page residues all preserved, but one control and sentinel lane failed sole neutrality screen; no production build change retained. |
| `T052-general-performance-command-code.md` | Structural symbol matching/raw audit, canonical scan recipe and byte-identical natural order; full gates pass, no runtime optimization retained. |
| `T053-ordinary-own-slot-hot-read-fat-lto.md` | Target -8.3% but six controls failed; sole budget exhausted, runtime restored and exact original binary rebuilt. |
| `T051-counter-collection-smoke-contract.md` | Collector smoke test checks positive cycles without a nonportable absolute floor; fast/full gates passed on iMac. |
| `T050-vm-layout-causality.md` | Isolated sampled typed-loop placement reproduces the 8-13% control regressions; stale x86 runtime order symbols confirmed; no runtime change retained. |
| `T049-property-access-path-study.md` | Current-recipe 30-block baseline and path-cost study; single-probe candidate failed its only complete-portfolio screen and was reverted; no runtime optimization retained. |
| `T048-preview-cargo-config-compatibility.md` | Fixed preview rejection of the audited previous Rust-flag order; main CI, full Test262 coverage and hosted preview passed. |
| `T047-compiler-recipe-adoption.md` | Adopted fat LTO/16 units/abort for CLI release and performance builds; exact measured binary reproduced; correctness gates passed. |
| `T046-compiler-configuration-study.md` | Completed same-source CLI compiler study; fat LTO/16 units/abort recommended on x86_64 macOS; production defaults unchanged. |
| `T044-selected-stream-virtual-bank-typed-loops.md` | Two failed screens; runtime/layout reverted, generic tools and semantic coverage retained. |
| `T043-derived-constructor-eval-context.md` | Shared derived-this cell and arrow owner verified; two unrelated baseline gaps remain recorded. |
| `T042-prepared-readonly-eval.md` | Two failed screens exhausted the budget; runtime reverted, general measurement fixes retained. |
| `T041-own-data-cache-hot-answers.md` | Frozen x86_64 screen rejected the implementation; runtime reverted, owner commit retained for diagnosis. |
| `T001-lexer-coverage.md`, `T002-parser-expressions.md`, `T003-runtime-values.md`, `T004-quickjs-comparison.md`, `T005-test262-subset.md` | Bootstrap work items. |
| `T006-class-campaign.md` | Landed. |
| `T007-async-foundation-campaign.md` | Landed. |
| `T008-destructuring-completion-campaign.md` | Landed. |
| `T009-typedarray-buffers-campaign.md` | Landed. |
| `T010-generators-iteration-campaign.md` | Landed. |
| `T011-call-performance.md` | Superseded by T016. |
| `T012-modules-campaign.md` | Landed. |
| `T014-var-closure-binding-staleness.md` | Superseded by T016. |
| `T015-explicit-resource-management-campaign.md` | Landed. |
| `T016-environment-model-rewrite.md` | Landed. Slot-indexed locals and shared upvalue cells; the protected binding model. Invariants: [env-model-rewrite](../docs/design/env-model-rewrite.md). |
| `T019-object-layout-rewrite.md` | Boxing the cold dynamic property payload and the 32-byte `Property` landed; bit packing and the weak-count slices were rejected. |
| `T020-realm-binding-cell-unification.md` | Landed. One name-to-cell map per realm. |
| `T021-single-vm-frame-stack.md` | The compact register tier landed; the single-VM frame stack and virtual stack were reverted. Log: `T021-single-vm-frame-stack-log.md`. |
| `T023-realm-object-arena.md` | Rejected and reverted. A realm-local object arena regressed its frozen gate. |
| `T024-general-register-core.md` | Rejected. The dispatch-preamble split is kept; it moved the external corpus by about one percent, which falsified dispatch overhead as the main cost. |
| `T025-allocation-free-regexp-backtracking.md` | Stopped at stage 3 when a control crossed its regression budget; the earlier stages are present. |
| `T026-compact-hot-op-error-abi.md` | Rejected and reverted. |
| `T027-frame-verified-direct-local-opcodes.md` | Rejected and reverted. |
| `T028-discarded-binary-branch-superinstruction.md` | Rejected and reverted. |
| `T029-compilation-graph-static-property-names.md` | Rejected and reverted. |
| `T030-packed-typed-loop-scalars.md` | Rejected and reverted. |
| `T031-realm-code-unit-strings.md` | Retained, then removed when String wrapper index properties became lazy. |
| `T032-shaped-prototype-slot-reads.md` | Retained. |
## Other Records In `archive/`
- T077 S1: [foundation](archive/T077-s1-foundation.md), [index](archive/T077-s1-index.md), [owner migration](archive/T077-s1-owner-migration.md), [cutover](archive/T077-s1-cutover.md), [exotic hooks](archive/T077-s1-exotic-hooks.md), [verification](archive/T077-s1-verification.md), [review repairs](archive/T077-s1-review-fixes.md). T077 S2 initial: [verification](archive/T077-s2-verification.md), [first counters](archive/T077-s2-counters.md), [creation replay](archive/T077-s2-creation-counters.md), [initial round-1 counters](archive/T077-s2-round1-counters.md). T077 S2 round 1: [verification](archive/T077-s2-round1-verification.md), [measurements](archive/T077-s2-round1-measurements.md), [final counters](archive/T077-s2-round1-final-counters.md), [source](archive/T077-s2-round1-source.md). S2 follow-up: [iterations and interrupted runs](archive/T077-s2-followup-iterations.md), [round-2 iterations](archive/T077-s2fu-r2-iterations.md), [late iterations](archive/T077-s2fu-r2-late-iterations.md).
- T071: [review verification](archive/T071-review-verification.md), [dd312dac evidence](archive/T071-dd312dac-verification.md), [flat iterations](archive/T071-flat-correctness-iterations.md), [narrowing attempts](archive/T071-narrowing-evidence.md). T069: [receiver repair](archive/T069-call-context-fix.md), [measurements](archive/T069-final-evidence.md), [first candidate](archive/T069-first-candidate.md). T070: [triage](archive/T070-triage.md), [ownership producers](archive/T070-producer-attribution.md), [first screen](archive/T070-screen-attempt1.md), [broader triage](archive/T070-broader-transport.md). T068: [per-program profiles and receipt manifest](archive/T068-profile-evidence.md). T065: [rounds 1–3 ablation](archive/T065-ablation-r1.md), [gap anatomy and both-engine instruction baseline](archive/T065-gap-anatomy.md), [independent design review](archive/T065-design-review.md); T066: [allocator evidence](archive/T066-allocator-evidence.md), [remote-free test diagnosis](archive/T066-remote-free-test.md).
- T064: [K1/Repair 1 evidence](archive/T064-k1-record.md), [K0 checker](archive/T064-k0-checker.md), [successor inputs](archive/T064-successor-plan-inputs.md), [lead review](proposals/T064-successor-review.md), [old-plan closure](archive/T064-layout-edges-closure.md), [spike](archive/T064-causal-outlining-spike.md), [isolation/cost inputs](archive/T064-kernel-isolation-inputs.md).
- T058: [fixed-candidate v6 promotion](archive/T058-regexp-lazy-quantifiers.md), [attempt 1 incomplete closure](archive/T058-attempt1-incomplete.md), [attempt 2 inconclusive](archive/T058-attempt2-inconclusive.md), [v6 rejection](archive/T058-v6-rejection.md), [instruction diagnosis](archive/T058-instruction-diagnosis.md).
- T057: [linear-search repair](archive/T057-search-linear.md), [stage-1 promotion evidence](archive/T057-stage1-evidence.md), [preliminary development baseline](archive/T057-development-baseline.md) [policy v3 qualification](archive/T057-development-policy.md) and [pre-stage-1 log](archive/T057-log.md).
- T056: [unit 0 part 1 evidence](archive/T056-unit0-part1-evidence.md) (standing, attribution limits, RSS, ABI probes), [part 2](archive/T056-unit0-part2-evidence.md) (mechanism counters, development profiles, first-unit ranking and plan binding) [M1 stage 1](archive/T056-m1-stage1-evidence.md) (atom linking and Value facade), [M1.2 rejection](archive/T056-m1-stage2-evidence.md), [M1.2 diagnosis](archive/T056-m1-stage2-diagnosis.md) (rejected layout shape: mechanisms and ablations) [design inputs](archive/T056-design-inputs.md) [M2 design inputs](archive/T056-m2-design-inputs.md) (development-lane call/frame and compact-driver costs), [M2 plan inputs](archive/T056-m2-plan-inputs.md) (draft targets, reach, budgets and exact-M receipts) and [task history](archive/T056-task-history.md) (owner notes, unit 0 summary, M1 stage 1, design checklist).
- T055: [qualified policy adoption](archive/T055-layout-noise-control.md), [feedback-2 record](archive/T055-feedback-2-qualification.md), [feedback-1 record](archive/T055-feedback-1-qualification.md), [complete A2 data](archive/T055-phase-a2-data.md) and [B frozen plans/blocked qualification log](archive/T055-phase-b-plan-and-log.md).
- T055 phase A: [superseded frozen plan](archive/T055-phase-a-plan.md) and [results](archive/T055-phase-a-log.md); static/correctness pass, invalid retired-sampler timing.
- [T050 complete diagnostic tables](archive/T050-vm-layout-diagnostic-data.md), including the unattributed dynamic-read regression.
- First batch-1 formal decisions: `T037-first-formal-decision.md`; Audio DFT one-factor diagnostics: `T038-audio-dft-diagnostic-data.md`; [Gaussian engine tails](archive/T038-gaussian-wall-tail-data.md); design measurement record: [T036-mixed-call-execution-measurements.md](archive/T036-mixed-call-execution-measurements.md).
- Executable launch controls: `T017-launch-preflight-diagnostic.md`; resource-lane launch admission: [T017-resource-launch-admission](archive/T017-resource-launch-admission.md); loaded-host test failures: [T017-test-wall-timeouts](archive/T017-test-wall-timeouts.md) and [follow-up](archive/T017-git-lock-and-race-tests.md); case-level formal standing: `T018-af4d0d3c-case-standing.md`, prior: `T018-e54e33eb-standing.md`, batch 1 leaf handoffs: `T018-batch-1-leaf-screens.md`.
- Experiment logs split out of task files: `T017-performance-benchmark-system-log.md`, `T018-broad-performance-log.md`, `T033-screen-log.md`.
- Plans and measurements moved out of current documents: `design-env-model-migration.md`, `design-generator-suspension-plan.md`, `design-object-layout-plan.md`, `design-realm-object-arena-plan.md`, `benchmarking-history.md`, `performance-observations.md`, `source-comment-measurements.md`, `harness-convergence-risks.md`, `task-index-2026-10-09.md`.
- Frozen unit plans and their outcomes are indexed in [performance-units/README.md](performance-units/README.md).

Search before repeating an experiment: `grep -rn -i "<mechanism>" tasks/`. Records describe their named revisions and never establish current priority.
Historical S3a submission: [initial report](archive/T077-s3a-initial-results.md) (rejected by independent review; current evidence stays in T077).
