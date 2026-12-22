# T086: Modern call paths

- Status: active.
- Implementation: partial. The callback register teardown fix is on `main`
  (`e9b7bee2`); the diagnostic lane, policy v9 and the runtime stages are in progress.
- Verified at: audit counters and instruction counts at `3de3bd31`, local
  arm64, directional only.
- Evidence: tables below; acceptance evidence comes from the iMac per stage.
- Unresolved: every stage below.
- Next action: land the `call-attribution` lane and policy
  v9; then generate a fresh v9 queue and freeze Stages P, C and I.

## Goal

Every ordinary ES2015+ call form costs no more than QuickJS-NG, without slowing
plain calls. Plain calls already win; the losses are forms that leave the fast
segment, usually into a `ColdFrame`, on every execution.

## Measured gap at `3de3bd31`

Retired instructions per operation, empty loop subtracted, ours / NG:

| Form | Ours | NG | Why it leaves the segment |
| --- | ---: | ---: | --- |
| plain call | 216 | 263 | it does not |
| `try {}` in a loop | 1,399 | 49 | `EnterTry` and `ExitTry` are rare ops |
| `try` in callee | 2,788 | 314 | the same, plus a `ColdFrame` per call |
| `finally` in callee | 3,715 | 311 | the same, plus the finalizer stack |
| default parameter | 2,311 | 477 | `FunctionPrologueEnd`, dynamic active state |
| destructured parameter | 5,558 | 485 | no `FrameTemplate` entry, `ColdFrame` |
| rest parameter | 5,529 | 2,697 | no `FrameTemplate` entry, `ColdFrame` |
| bound function | 3,746 | 430 | cold call path |
| `f.call` / `f.apply` to JS | 1,543 / 4,061 | 526 / 1,294 | native forwarding |
| getter / setter | 1,880 / 4,223 | 447 / 523 | accessor runs as a host callback |
| `super.m()` | 5,411 | 1,057 | super bodies are refused a plan |
| derived `new` | 11,311 | 3,663 | the same, twice |
| `forEach`, per element | 943 | 339 | one segment entry per element |

Dev11 at the same revision: 28.3M in-dispatch calls, 1.42M host callbacks,
8.34M segment exits. `try`, bound functions and accessors are nearly absent,
so that portfolio can neither reward this work nor catch a regression in it.

## Target architecture

One rule covers all stages: a call form leaves the fast segment only when it
needs the host (allocation of dynamic scopes, suspension, throwing), never
because of the shape of the call.

### Stage P: protected regions and parameter prologues on clean frames

- **Static regions.** `try` regions nest statically, so a frame's handler
  stack is a function of its pc. Entering and leaving a region does nothing at
  run time. When an error, a `return` through a finalizer or an abrupt jump
  needs handlers, the VM builds the `TryFrame` stack from the pc, runs the
  existing unwinding algorithm once, and drops it.
- The proof is per body and made at compile time. A body whose handler state is
  not a function of its pc (`with`, class-key regions) keeps the run-time stack.
- `return` inside a region that has an enclosing finalizer lowers to its own
  opcode, so the hot `Return` gains no test.
- **Catch and block bindings** that no closure can see and that every path
  stores before reading count as initialized, as the non-TDZ proof already does
  outside `try`; the proof gains exact exception edges.
- **Parameter prologues.** Default, destructured and rest parameters run on a
  template frame. `FunctionPrologueEnd` does no work unless the body has a
  separate variable environment that something can observe.
- Invariants: handler choice, finalizer order, completion values, TDZ errors,
  generator resumption and error origins are unchanged.

### Stage C: calls resolved inside the segment

- Between two dispatch-loop runs, `DispatchSegment::run` gets one out-of-line
  resolver for a missed instruction. It either pushes a frame or finishes the
  operation, then re-enters the loop; otherwise the segment exits as today.
  The dispatch loop gains no arm and no live value.
- It covers bound targets, `call`/`apply` with a JS target, accessors,
  `super` methods, and later derived construction.
- Invariants: `ExecFrame` Invariant B7 (no growth inside a segment), the
  `js_frames` limit, receiver coercion, observable argument-list reads.

### Stage I: one session per native iteration

- Array iteration methods use a pinned callback frame for the whole loop, as
  `sort` does now, extended to any argument count.
- Re-entry of a pinned frame skips work that cannot have changed since the
  previous element.
- Invariants: a callback that throws, suspends, exposes its frame or reaches
  the interrupt check unpins before host code observes the frame.

## Acceptance

- Diagnostic: the `call-attribution` lane on the iMac, reported per form. It
  never decides a promotion.
- Promotion: policy v9, frozen plans, and the
  [overall-first rule](T022-performance-priority-controller.md#overall-first-acceptance-user-rule-2026-10-22).
  Overall gates: development, external, portfolio and held-out. Local gates:
  single broad, sentinel or external cases, reported and not blocking.
- Zero Test262 gaps, differential binding fuzz, Miri for `vm/unchecked`, and an
  independent review by a model other than the author.

- [x] Callback register teardown fix (`e9b7bee2`, agy review, full gate and 358-case comparison).
- [ ] `call-attribution` lane.
- [ ] Policy v9 with `zod`, `jsonata` and held-out `mobx`.
- [ ] Stage P.
- [ ] Stage C.
- [ ] Stage I.

## Log

- 2026-12-22: the audit found that native-callback frames with more written
  ranges than the packed encoding holds were not cleared on return, so a later
  callback read a stale value from a hoisted `var`. Present since Wave 11
  (`47e75965`), so releases `v0.1.0` to `v0.1.5` have it.
