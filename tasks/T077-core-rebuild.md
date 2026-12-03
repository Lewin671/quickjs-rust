# T077: In-place core rebuild

- Status: active overall task; T078 clean core (`22e8f8a6`), post-T078 `RegCode` optimizations (`aee01f17`–`427b8714`), and execution-core **Stages 0–4** are on `main` ([Stage 0](diagnostics/T077-exec-core-stage0-acceptance.md)–[Stage 4](diagnostics/T077-exec-core-stage4-acceptance.md) acceptance). **Stage 5** initial pass (`6107cbed`) passed all public formal 30-block lanes (`20261203T103401Z-t077-s5-formal-b30`) with 0 review bugs, but failed held-out acceptance (geomean > 1 on all layouts). The single allowed **Stage 5 repair round** is implemented and preview-verified on `agent/t077-exec-core-s5/agy` (runtime head `e2a7aab4`), awaiting lead review and formal 30-block + held-out acceptance.
- Implementation: Stage 5 (`dc3e6139`–`e2a7aab4` on `agent/t077-exec-core-s5/agy` atop `main` `2aa0bd35`): **S5.3** (`1abcab87`, `35029df9`) deduplicates `try_fast_call_local` (8,224 B → 5,008 B), flattens non-number compare & captured-cell cold loads, and adds dual global compare; **S5.2** (`628cddec`) packs `MONO_PROTO_CONST_BIT` into `mono_slot_flags` with `LayoutId`-checked prototype-method IC, zero-clone same-register `GetPropNamed`, and merged `SetPropNamed`; **S5.1 + repair** (`bfe8a005`, `1d557c74`, `6107cbed`, `b950e20f`, `a08db9fc`, `e2a7aab4`) keeps `FrameStorage` permanently at offset 0 of `RuntimeServices::active_storage` (shrinking `Vm` by 56 B), replaces `ParkedVmContext` / `ActivationBorrow::Indexed` / `is_non_reentrant_call` with zero-move `ActivationBorrow::Frame(top_idx)` and unified `Vm::context()` (0 `FrameStorage`/`FrameContext`/`PREFIX` moves, 0 `ActiveFrameCache` flush/reload on VM↔Rust crossings, 0 `drop_in_place<Value>` on native-call arg setup, stack-backed `3..=8`-arg path, and `<=2`-arg construct fast path).
- Verified at: Stage 5 repair runtime `e2a7aab4` (`agent/t077-exec-core-s5/agy`) vs `2aa0bd35`: pre-preview gate `20261203T133440Z-t077-s5r-screen3` + `20261203T134448Z-t077-s5r-gate-confirm` (`moment/dates` `0.9926` insns / `0.9931` cycles, `diff/compare` `0.9952` insns / `0.9832` cycles); 3-block iMac preview `20261203T134831Z-t077-s5-repair-preview` (dev **0.9672** / **1.9347× NG**, ext **0.9585** / **1.2524× NG**, broad+sentinel **0.9690** / **1.4683× NG**, portfolio **0.9633**; worst of 86 cases `1.0234`); §5 x86_64 disassembly (`dispatch::<false>` 21,088 B / `subq $456`, `try_fast_call_local` 5,008 B, `try_zero_copy_general_native_call` 2,112 B, 0 forbidden symbols); `perf-counters` (`nested_vm_constructions` **10**, `shared_stack_callback_entries` **1,503,289**); `check.sh` (2,374 `qjs-runtime` tests + 23 `runtime_drop` tests, 5,176 Test262 subset); `compare-qjs.sh` default & `QJS_DISABLE_IC=1`; 0-warning release workspace build; Test262 `--all --exact` (`QJS_CLI_PROFILE=release QJS_AGENTS=1`) **42,672/42,672** (0 gaps); depth probe **28/28** vs `2aa0bd35` (0 lost depth; `debug yield_star` 415, `release yield_star` 3950); `binding_fuzz` 8,000-seed 6-mode (`5258 MATCH / 2742 PRE`, 0 REGR/INCONS/CHANGED); dual debug stress 2,374/2,374 with and without `QJS_FORCE_EVAL_EXPOSURE=1`; Stage 4 reviewer 111 repros + 10,500 fuzz seeds (`0` diffs); Stage 5 reviewer `recfuzz.py` (300 rel + 100 dbg, `0` bad) + `fuzzcb.py` (5,000 rel + 5,000 dbg, `0` crashes/diffs).
- Evidence: [Stage 5 proposal & receipts](proposals/T077-exec-core-stage5.md), [Stage 5 fresh attribution](diagnostics/T077-stage5-attribution/README.md), [Stage 4 acceptance](diagnostics/T077-exec-core-stage4-acceptance.md), [Stage 4 proposal & receipts](proposals/T077-exec-core-stage4.md), [Stage 4 fresh attribution](diagnostics/T077-stage4-attribution/README.md), [Stage 3 acceptance](diagnostics/T077-exec-core-stage3-acceptance.md), [Stage 3 proposal & receipt](proposals/T077-exec-core-stage3.md), [Stage 3 fresh attribution](diagnostics/T077-stage3-attribution/README.md), [Stage 2 acceptance](diagnostics/T077-exec-core-stage2-acceptance.md), [Stage 2 proposal & receipt](proposals/T077-exec-core-stage2.md), [Stage 2 regression attribution](diagnostics/T077-stage2-attribution/README.md), [Stage 1 acceptance](diagnostics/T077-exec-core-stage1-acceptance.md), [Stage 0 acceptance](diagnostics/T077-exec-core-stage0-acceptance.md), [Phase 1 execution-core attribution](diagnostics/T077-exec-core-attribution/README.md), [Stage 1 proposal](proposals/T077-exec-core-stage1.md), [T078 archive](archive/T078-clean-core-architecture.md), [clean-core design](../docs/design/clean-core.md), [pre-existing review round 2](diagnostics/T077-preexisting-round2.md), [round-2 instructions](diagnostics/T077-preexisting-round2-instructions.md), [pre-existing review round 1](diagnostics/T077-preexisting-round1.md), [pre-existing semantic repairs](diagnostics/T077-preexisting-fixes.md), [S3c acceptance](diagnostics/T077-s3c-acceptance.md), [S3c final receipt](diagnostics/T077-s3c5-final/README.md), [depth repair](diagnostics/T077-s3c-r4/README.md), [C2 attribution](diagnostics/T077-s3c-c2/attribution/README.md), [S3b acceptance](diagnostics/T077-s3b-acceptance.md), [target](../docs/design/core-rebuild.md), [baseline](diagnostics/T077-baseline.md), [S3 plan](proposals/T077-s3-plan.md).
- Unresolved: Lead review and formal 30-block + held-out acceptance for Stage 5 repair (`e2a7aab4`). Runtime teardown known limits remain documented in `host.rs`. `broad/object_allocation` is imprecise on the iMac. `for..in` emits custom-descriptor array indices after dense indices. Pre-existing minor conformance items: switch-case function declarations at CaseBlock entry; `AsyncIteratorClose` `await return()`; direct-eval caching may return one template object for repeated `eval("t`x`")` (unverified).
- Next action: lead review of `agent/t077-exec-core-s5/agy` (`e2a7aab4`), followed by formal 30-block iMac comparison and held-out acceptance vs `2aa0bd35`.

## Authority and scope

The lead supersedes the 2026-10-23 no-rewrite decision on 2026-10-29 after the
user authorizes large refactoring: correct, fast, advanced/reasonable/clear.
Route: in-place staged replacement inside qjs-runtime on main; no second engine,
tracing GC, FFI, Rust async, benchmark-specific recognizers or old-path fallback.
Keep slot/shared-cell identity. Delete replaced code within its replacement stage.

The [target design](../docs/design/core-rebuild.md) owns architecture. The lead owns integration/formal timing; this owner may merge main into its branch only when directed. Global/shared API changes have one owner.

## Stage acceptance (overrides ordinary unit gates for T077 only)

Every S1–S7 landing requires focused semantic tests, full `check.sh`, all NG fixtures and a complete configured `--exact --all` Test262 comparison with zero
gaps/no lost passes, no new exclusions; append the complete scan's burndown.
Curated slices alone cannot authorize a landing. Use debug stress modes below,
default/agents/perf-counters configurations and both production targets where
representation changes. No correctness waiver or silent fallback.

Freeze each stage's exact source base, deletions, APIs, case inventories and aggregate comparison rule **before code** in its implementation brief.
This is not a schema-3 leaf plan: T022's 5% payoff, finite attempt budgets and
instruction pre-gates do not govern rebuild stages. Existing collectors are
reused; their strict local rejection label is retained alongside lead decisions.
They do not yet encode this complete contract; never label it automated retained.

Measure development geomean, external aggregate, equal-case selection portfolio and held-out geomean against the preceding accepted milestone and fixed rebuild
baseline. A payoff stage improves **all four** (<1 with the existing formal
precision/health protocol); report cumulative NG ratios too. Local lane/case/
microbenchmark and RSS limits (per-case 1.10, geomean 1.05) are reports, not vetoes
when all overall aggregates improve. Missing/unhealthy evidence is not a waiver.
Held-out remains acceptance-only: no reading/profiling or scope selection; freeze
the candidate before collection, and report a failure to the lead without tuning
against individual held-out inputs.

An enabling stage may be neutral (no unresolved overall aggregate loss) only with its named payer. Development must improve at least every second
stage: S2 vs baseline, S4 vs S2, S6 vs S4, S7 vs S5. For these pairs compare the
unchanged accepted pair endpoints, not multiplied ratios from unrelated runs.
If a payer misses, stop the dependent sequence, diagnose on development and
repair/re-scope the stage for lead review; do not close on promised later gains.
Do not change the predeclared contract to fit results. A stage fallback is a
source revert to the last verified main milestone, never retained dual execution.

Rebuild baseline ([receipt](diagnostics/T077-baseline.md)): job `20261030T045926Z-core-rebuild-baseline`, source `6663738f`, 30 blocks: Rust/NG development **2.632**, external 0.911, selection 0.971, sentinel 1.046; A/A 1.000.
Bind its exact source/binary/corpus/recipe hashes when the lead records it.
T018's 2×-faster-than-NG per-case target stays open; architectural completion
plus aggregate improvement is progress, not proof of that campaign target.

## S1 — Atom/shape authority for ordinary objects

- Scope: `property/{atom,key}.rs`, `value/object*`, new `value/layout/`, linked code and ordinary-object constructor sites.
- Delete: all four PropertyStorage forms, Dynamic/literal text indexes and ordinary cold symbol table; preserve literal input-slot metadata.
- Preconditions: owning Value unchanged; explicit domain API agreed before family
  ports. [Implementation brief](proposals/T077-s1-property-authority.md) is ready.
- Correctness: descriptor/order/prototype/exotic NG comparisons, debug layout/slot consistency and key/transition churn.
- Payoff: one keyless authority; T056 M1.2 failed on overlays/construction costs. S1 may be neutral; **S2 pays**.
- Exit: all ordinary creation paths share domain/edges; one ID probe; append-hit
  field-copy/intern counts zero; old stores absent; common stage gates pass.
- Size: **5–8 engineer-weeks**, high construction/API breadth.
- Parallel: owner A `property/{atom,key}.rs` + `value/layout/`; owner B
  `value/object/` storage/tests after API freeze; lead owns `value/object.rs`,
  linked code and family constructor ports. No two owners edit shared headers.
- Risk/fallback: layout growth, atom retention, compiler layout drift; bound caches,
  measure full portfolio; revert this stage if authority/neutrality cannot hold.

Foundation inventory, sizes and verification: [milestone evidence](archive/T077-s1-foundation.md).

### S1 design corrections

The [lead decision](proposals/T077-s1-fallibility.md) replaces monotonic keys
with lease-safe recycling and allocation-error abort. [Object invariants](../docs/design/core-rebuild-objects.md)
record prototype-sensitive identities, dictionary versions and incremental data-write checks. [Cutover evidence](archive/T077-s1-cutover.md) records reasons;
no error ABI, fallback store or correctness waiver was introduced.
Array.prototype needs array length/index [[DefineOwnProperty]] before NamedStore: the previous raw length/index setter and cache writes could
bypass validation/shrink semantics. The correction routes interpreter, compact,
Reflect and descriptor writes through one hook; creation/slot-write caches decline
this receiver. No second index store or array snapshot.

## S2 — All named stores and shape ICs

- Scope: `function/value*`, `value/array*`, `property/`, property builtin call
  sites; `bytecode/{named_property_cache,enumerate_keys_cache,vm_props,vm_set}`
  and compact/typed property consumers. Use [object contract](../docs/design/core-rebuild-objects.md).
- Delete: function/array text/symbol named tables, payload indexes and old
  exact-value/receiver cache forms; wrappers/exotics use the same NamedStore.
- Preconditions: S1 accepted; layout/key API fixed. Exotics keep index/length hooks.
- Correctness: IC-off complete run; debug cached-vs-generic data probes; inherited invalidation, setters/Proxy/super, lazy properties, namespaces, detach/resize.
- Payoff: shape-ID/live-slot hits remove repeated storage/descriptor routing over
  all receiver families. T065 non-Object frequency and T068 14.19% envelope
  motivate reach, not a forecast; text-elision oracle alone was nearly flat.
- Exit: no named-store bypass, stale-value cache or strong receiver pin; bounded mono/four-way ICs/prototype dependencies; all four aggregates improve.
- Size: **4–7 weeks**. Parallel: array owner `value/array*` + `property/array.rs`;
  function owner `function/value*` + `property/function.rs`; lead cache/property
  integration and shared APIs. Each consumes S1 NamedStore, returns semantic hooks.
- Risk/fallback: lazy/exotic order and invalidation omissions; source-revert S2,
  then repair with uncached shape lookup in the same core, never old storage.
### S2 design corrections

The [round-1 correction](proposals/T077-s2-prototype-layout.md) replaces shared-layout subscriptions and implicit prototypes: layouts include prototype identity, shared shapes have no epochs, and private prototype states own uncapped weak user graphs with cascading validity generations. Arrays/functions retain explicit realm intrinsics and lazy storage; missing/accessor outcomes cache pure proofs. [Object contract](../docs/design/core-rebuild-objects.md#inline-caches) owns implemented invariants.

## S3 — Universal bytecode, frames, calls and native ABI

- Contract: [execution](../docs/design/core-rebuild-execution.md); [approved five-stage plan](proposals/T077-s3-plan.md); [frozen S3b implementation brief](proposals/T077-s3b-brief.md) with typed Context, complete ports, binding structures, B1–B6 commits and verification matrix. S3a is integrated; S3b owner standing is in the resume block.
- Landings: S3a direct native entries/slices; S3b typed Context and T074
  binding authority; S3c owning activations/suspension; S3d explicit JS stack and
  callee argument writes; S3e universal register Code and executor deletion.
- Every landing takes the common full/NG/complete exact zero-gap gates above;
  no partial-language backend or old-path fallback. Payers/endpoints as in the
  plan (approved); the S4-versus-S2 payer obligation remains.
- Lead decision 2026-10-29: split approved. S3a may land ahead of S1/S2 on its
  disjoint paths (whichever lands second rebases). S3b–e need accepted S2, T074
  approval before S3b and frozen per-stage APIs/deletions/test maps. The S3e brief
  must price growing the existing wide register tier (62.5% of routed entries,
  most executed ops) into universal Code against a fresh lowering.
- Exit remains: universal Code; no CallEnv/nested JS Vm/ordinary argument Vec,
  stack/leaf/compact/numeric-plan/wide/caller-env/virtual executable streams or
  cached admissions. Typed/mutation loops consume common frames/Code exit maps
  until S4 removes them. [Retirement](../docs/design/core-rebuild-retirement.md).
- Evidence: [ten-program deterministic path counts](diagnostics/T077-s3-counts.md)
  price reach, not savings: 78,693,537 native-family declines, 24,987,337 CallEnv
  constructions/clones and 2,137,517 frame/VM constructions. No timing claim.
- Proposed size: 13–21 engineer-weeks plus 1–2 weeks for review and unpriced repairs;
  original 12–20-week estimate needs lead reconciliation. Largest landing is
  S3e (4–6 weeks); all detailed boundaries, tests and risks live in the plan.
- Risk/fallback: cell/context/re-entry/suspension correctness and wide/scalar
  throughput; revert a failed stage/payer pair to the last verified milestone,
  never retain a compatibility interpreter. S4 still pays for neutral S3e.

S3d owns the pre-existing deep Rust-stack crash (including native callbacks): one runtime-wide stack anchor with a host-configured budget,
a CLI engine thread with an explicit stack size, and frame-counted JS depth after JS stops recursing in Rust.
S3a preserves base depth behavior and adds no limit. Its rejected per-realm guard missed JS frames before the anchor and did not establish overflow protection.

## S4 — One scalar/escape optimizer; finish executor deletion

- Scope: Code optimizer, existing `typed_loop/`, `vm_numeric_mutation_loop/`,
  `virtual_object/`, frame scalar/materialization maps; [retirement matrix](../docs/design/core-rebuild-retirement.md).
- Delete: region executors, backedge admission/decline masks, private override
  plans and every remaining tier driver; consolidate virtual-object analysis.
- Preconditions: S3 universal semantics and frame/state-map contract verified.
- Correctness: optimizer-off full run; guard failures after effects, scalar/boxed
  alias/CFG joins, holes/prototypes/detachment, callback mutation, capture and
  exact materialization before throw/suspend. Compare optimized/unoptimized/NG.
- Payoff: scalar instruction chains reduce transport and preserve useful suite
  work with one loop; T075 transport envelope 7.9273%, not predicted savings.
  **Pays for S3**, all four aggregates improve and development beats S2.
- Exit: one PC/dispatcher/activation ABI, source/counter inventory finds no old
  executor or ordinary-call admission ladder; full common gates pass.
- Size: **6–10 weeks**. Parallel: analysis owner `bytecode/optimizer/scalar/`,
  escape owner `bytecode/optimizer/escape/`; lead Code op definitions, dispatcher,
  materialization and deletion. New directories are proposed path boundaries.
- Risk/fallback: lost kernel throughput/recovery errors; use boxed operations
  where proof is absent, repair general optimization or revert S4/S3 pair.

## S5 — Opaque owning value and custom counted header

- Scope: `value/access.rs`, `value/repr/` and all Value/typed-handle consumers;
  [memory contract](../docs/design/core-rebuild-memory.md). No new collector yet.
- Delete: public enum-pattern dependency, std Rc JS payload wrappers and their
  variant drop glue; keep non-Copy ownership, weak identity and iterative release.
- Preconditions: S4; complete facade/owner inventory, public API migration and packed-target/provenance qualification.
- Correctness: enum during mechanical port, then one representation per build;
  Miri/sanitizers/count/weak/COW/NaN/bit-pattern/deep-drop tests, both targets and
  host escapes; no raw word is a safe persistent handle.
- Payoff: smaller values/count-tag paths; leaking 0.913 oracle is not its price; NG uses 16-byte values. All aggregates must improve.
- Exit: size/ownership proofs, no new unsafe outside audited repr, same common
  gates, measured allocation/transport reduction and real wall gain.
- Size: **8–12 weeks**. Lead owns representation/handle APIs; parallel family ports use existing builtin directories after facade freeze; no shared-type edits.
- Risk/fallback: pointer portability, provenance, weak teardown and broad API
  churn; revert representation source, not runtime fallback to a legacy engine.

## S6 — Backup cycle collection and real weak semantics

- Scope: heap edge visitors/registry, weak collections/refs/finalization, cells/contexts/code/jobs/suspensions; delete strong weak-target stand-ins.
- Preconditions: S5 common header and complete edge inventory; no engine-owned strong cycle mistaken for host ownership.
- Correctness: trial-count oracle, boundary stress, cycle/ephemeron/kept-alive/finalizer/host-escape suites and poisoned weak reuse.
- Payoff: cycles stop leaking; throughput improvement unpriced. May be neutral;
  **S7 pays**. Report live/retained bytes and pause p50/p99/max, not only RSS.
- Exit: all cycle families return to live-node baseline; no precise roots or JS
  during collection; common gates and neutrality, development S6 beats S4 via S5.
- Size: **4–7 weeks**. Lead owns collector/header contract; separate owner
  `weak_map*`/`weak_set*`; another `weak_ref*`/`finalization_registry*`, using typed
  strong/weak/ephemeron visitor operations. Edges in shared payloads serialized.
- Risk/fallback: missed edges, premature weak death, retention/pauses; leave last
  verified RC stage in main while repairing, never ship a disabled partial collector.

## S7 — Primary Latin-1/UTF-16 strings

- Scope: JsString, String/RegExp, atom backing and host text boundaries;
  [string contract](../docs/design/core-rebuild-strings.md). Delete runtime sentinel
  UTF-8 authority, mode-specific matcher views and byte-prefix coordinate scans.
- Preconditions: S6 accepted; S5 ownership/COW API fixed; T057 semantics preserved. No repeat of the abandoned lazy-view experiment.
- Correctness: both encodings, every surrogate/sentinel form, interior-pair RegExp,
  key/hash/order/COW/host round trips; work-count and full common gates.
- Payoff: direct code-unit operations, shared prepared subjects and less duplicate
  storage; T068 RegExp visible 4.24% but inlined/string/startup reach is not bounded.
  **Pays for S6**: all aggregates improve, development beats S5; report NG gap.
- Exit: single string authority, explicit host conversions, no stale Deref/Borrow
  dependency; final cumulative portfolio, correctness and memory evidence complete.
- Size: **5–8 weeks**. Lead owns JsString/atom/hash API; parallel String and RegExp
  owners in `string/` and `regexp/`, using borrowed Units and identical coordinates.
- Risk/fallback: coordinates/host source break; source-revert S7, retain correctness repairs, re-scope without runtime dual storage.

## Throughput and verification

Stage estimates remain planning ranges, not measured throughput; re-estimate after S2/S3. No T022 attempt budget governs these rebuild stages.

Lead serializes iMac timing (~9 min triage/~25 min 30-block comparison); retain
K=6, complete formal precision/health evidence, held-out 30 pairs and RSS >=15
alternating pairs using qualified host manifests. While an exact candidate is
measuring, implementers run correctness and design the next stage on isolated
branches; no source/result drift, host timing overlap or cancellation of others.
Every stage receipt records hashes, both relative baselines, deletions, counters,
all local regressions, aggregate results and the lead decision in the repository.
