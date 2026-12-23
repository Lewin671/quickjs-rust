# T086: Modern call paths

- Status: closed (2026-12-23).
- Implementation: complete for the landed stages. On `main`: callback register
  teardown fix (`e9b7bee2`), `call-attribution` diagnostic lane, Policy v9
  (`1714cee0`), Stage P (`d3144d2a`, code `04887f78`), Stage C layer C1
  (`f5a458bc`, code `27cf2dbc`), exotic-object private elements (`f8798c4f`),
  Stage I (`a0d82975`, code `42191408`), and debug-stress fixes (`53ca08c4`).
  Stage C layer C2 (`t086-stage-c2`, `agent/t086-stage-c2/claude`) was
  implemented, verified, and closed-rejected after `2/2` Policy v9 K=6 panel
  attempts without merging runtime code.
- Verified at: audit counters and instruction counts at `3de3bd31`, local
  arm64, directional only; iMac Policy v9 acceptance through Stage I
  (`a0d82975` / `eae6d8a2`) and Stage C2 K=6 rejection (`fd2fa767` vs `53ca08c4`).
- Evidence: tables below; iMac per-form baseline, Stage P, Stage C1, and Stage I
  attribution in [T086-call-attribution](../diagnostics/T086-call-attribution/README.md);
  Stage P Policy v9 acceptance record in
  [T086-stage-p-acceptance](../diagnostics/T086-stage-p-acceptance.md) (plan
  [t086-stage-p.json](../performance-units/t086-stage-p.json)); Stage C1 Policy v9
  acceptance record in
  [T086-stage-c1-acceptance](../diagnostics/T086-stage-c1-acceptance.md) (plan
  [t086-stage-c1.json](../performance-units/t086-stage-c1.json)); Stage I Policy v9
  acceptance record in
  [T086-stage-i-acceptance](../diagnostics/T086-stage-i-acceptance.md) (plan
  [t086-stage-i.json](../performance-units/t086-stage-i.json)); Stage C2 Policy v9
  rejection record in
  [T086-stage-c2-acceptance](../diagnostics/T086-stage-c2-acceptance.md) (plan
  [t086-stage-c2.json](../performance-units/t086-stage-c2.json)).
- Unresolved: none within T086. Derived-class construction (`super(...)` clean
  frames) was intentionally left out of scope, and Stage C layer C2 is parked on
  diagnostic branch `origin/agent/t086-stage-c2/claude` (no mechanism-family ban
  per T022). Remaining development workloads `>= 1.0x` QuickJS-NG on `main`
  (`53ca08c4`) are `#1 jsonata/transform` (`1.9196x`), `#2 zod/validate`
  (`1.3095x`), and `#3 immutable/persistent` (`1.1613x`).
- Next action: closed; follow-up performance work returns to the freshly
  generated Policy v9 opportunity queue under [T082](../T082-structural-ng-gap.md).

## Goal

In `quickjs-rust` (this Rust ECMA-262 JavaScript interpreter), make every
ordinary ES2015+ call form cost no more than the C reference JS engine
(`QuickJS-NG`), without slowing plain calls. Plain calls already win; the losses
are forms that leave the fast segment, usually into a `ColdFrame`, on every
execution.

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

One rule covers all stages: a call form pays for host work only when it needs
the host (dynamic scopes, suspension, throwing), never because of the shape of
the call. The design was reviewed by agy on 2026-12-22; its counterexamples are
the `compare-qjs` fixtures `protected-region-*`, `parameter-prologue-semantics`,
`indirect-call-semantics` and `native-iteration-callback-semantics`.

### Stage P: protected regions and parameter prologues on clean frames

- **Static regions.** Lowering turns the exact `EnterTry`/`ExitTry` nesting
  into a table of non-overlapping spans per handler: the protected span and the
  catch span are separate entries, each with its handler, `catch_scope_active`
  and base register. Code after an `ExitTry` is outside, even below the
  region's `end` (iterator close and rethrow in `for-of` and destructuring).
  Entering and leaving a span does nothing at run time.
- Unwinding looks up `ip - 1`, because `pc` is committed after the faulting
  instruction, including for a popped callee and a resumed `yield`. It builds
  the `TryFrame` stack, runs the existing algorithm once, and drops it.
- `with` and class-key bodies keep the run-time stack.
- Running finalizers are data, not position: `finally_stack` stays. A finalizer
  entered normally on a frame with no cold state, and no `using`, keeps none.
- `return` with an enclosing finalizer lowers to its own opcode, so the hot
  `Return` gains no test. A catch clause clears its bindings on entry.
- The passes that read `EnterTry` (written ranges, must-init, static locals,
  global isolation) read the table instead.
- **Parameter prologues.** `FunctionPrologueEnd` is elided whenever nothing can
  observe the separate variable environment. The raw-argument snapshot is
  elided when no initializer can read a later parameter. Destructured and rest
  parameters are admitted to templates; rest uses the raw argument tail.

### Stage C: indirect calls on clean frames

- C1, safe code only: bound targets, `apply` of a plain dense array, accessors
  and `super` methods push a `CLEAN_SIMPLE` frame from the slow path instead of
  a `ColdFrame`, an argument `Vec` or a nested host session.
- C2, only if C1's numbers still justify it: an out-of-line resolver between
  two dispatch-loop runs handles the hot subset without leaving the segment.
  It changes no caller register before it commits. The dispatch loop gains no
  arm and no live value.
- An accessor frame returns into a plain register only; a destination that is
  a local, and a setter used as an expression, keep today's path.
- Derived construction stays in the slow path; it only loses its cold frame.

### Stage I: one session per native iteration

- **One segment per loop.** A native loop is a state machine whose `step`
  consumes the last result and writes the next arguments into the callee's
  registers. It gets no `Context`, so it cannot run JS or move the frame stack,
  and can therefore run inside the fast segment. Entering and committing a
  segment, about 600 instructions, is paid once per loop, not per element.
- Whatever may run JS (getter, proxy, conversion of a comparator's result)
  leaves the session, which pops the frame; the owner does the work and runs the
  loop on. A callback that misses finishes in the general VM and the next call
  starts a new session, so nothing a cold operation changed is assumed.
- Arguments a callback does not declare are not staged.
- Between two calls the result is moved out, the written registers are cleared
  from the full range list, and the active cache, resume state and frame tail
  are restored.
- Not reused: frames with inline cells or lazy `arguments`, callees whose segment
  promotes upvalues or globals, a sloppy callback with a primitive receiver that
  uses `this`, a retained `with` scope, and any call under an armed interrupt
  handler.

## Acceptance

- Diagnostic: the `call-attribution` lane on the iMac, reported per form. It
  never decides a promotion.
- Promotion: policy v9, frozen plans, and the
  [overall-first rule](../T022-performance-priority-controller.md#overall-first-acceptance-user-rule-2026-10-22).
  Overall gates: development, external, portfolio and held-out. Local gates:
  single broad, sentinel or external cases, reported and not blocking.
- Predeclared 2026-12-22, before any run of the v9 cases on either engine:
  Stage P targets `development/jsonata/transform`; Stage C targets
  `development/zod/validate`; Stage I targets `development/lodash/transform`.
  Implementation may start before the v9 queue exists, but each JSON plan is
  frozen on the v9 base before its candidate is measured. If the v9 profile
  does not back a target, the plan says so and uses the override mode.
- Zero Test262 gaps, differential binding fuzz, Miri for `vm/unchecked`, and an
  independent review by a model other than the author.

- [x] Callback register teardown fix (`e9b7bee2`, agy review, full gate and 356-case comparison).
- [x] `call-attribution` lane (33 cases, agy review); iMac baseline at `9e253d21` in
  [T086-call-attribution](../diagnostics/T086-call-attribution/README.md).
- [x] Policy v9 with `zod`, `jsonata` and held-out `mobx`: 89 selection and 10
  held-out cases, qualified without a repeat or a continuation
  ([record](../diagnostics/T086-v9-qualification/README.md)).
- [x] Stage P: development `0.965x`, external `0.986x`, portfolio `0.978x`,
  held-out `0.965x`; target payoff missed, merged under overall-first.
- [x] Stage C layer C1: development `0.9964x`, external `0.9969x`, portfolio
  `0.9980x`, held-out `0.9681x`; target payoff missed, merged under
  overall-first.
- [x] Stage C layer C2 decision: closed-rejected after `2/2` Policy v9 K=6 panel
  attempts (`fd2fa767` vs `53ca08c4`, [T086-stage-c2-acceptance.md](../diagnostics/T086-stage-c2-acceptance.md));
  not merged to `main` (Attempt 2 restored byte-identical `run_frame_dispatch_fast`
  and `88/89` pass, but non-`Return` miss probing slowed all 5 lanes: Dev `1.0064x`,
  Ext `1.0032x`, Portfolio `1.0033x`; diagnostic branch retained).
- [x] Stage I: unconditional Policy v9 `retained` (`lodash/transform` `0.9337x`
  formal / `0.9904x` NG, development `0.9957x` 10/13 `<1` NG, external `0.9989x`,
  portfolio `1.0010x` formal / `0.9994x` K=6, held-out `0.9962x` with
  `ramda/pipeline` `0.9511x`, RSS `1.0051x`, Test262 `42,672/42,672` zero gaps).

## Log

- 2026-12-22: the audit found that native-callback frames with more written
  ranges than the packed encoding holds were not cleared on return, so a later
  callback read a stale value from a hoisted `var`. Present since Wave 11
  (`47e75965`), so releases `v0.1.0` to `v0.1.5` have it.
- 2026-12-22: verifying Stage P exposed three more defects on `main`, fixed
  there separately with tests: a host-entered frame with captured cells lost its
  initialized `let` bindings after a call that popped back into it (in
  `v0.1.0`, `v0.1.3` and `v0.1.5`), `arguments[i]` beyond the declared
  parameters was lost after an unwind (`v0.1.5`, not `v0.1.3`), and an array
  pattern stepped an iterator that had already reported done (all three
  releases). Fixed in `v0.1.6`.
- 2026-12-22: Stage I implemented on `agent/t086-stage-i/claude` (base
  `27cf2dbc`). Instructions per element over 100 elements, loop included, base /
  Stage I / NG:
  `forEach` 945 / 274 / 340, `map` 1,026 / 307 / 790, `filter` 1,051 / 372 / 679,
  `reduce` 970 / 300 / 396, `find` 989 / 322 / 386, comparator `sort` 3,455 /
  1,993 / 2,772, typed array `forEach` 978 / 327 / 350, `Map` 930 / 264 / 279,
  `Set` 1,195 / 245 / 261; a plain call 318 / 317 / 368.
  Loops over fewer than about 20 elements still cost more than in NG because of
  the fixed cost of a native method call: 2,590 against 1,010 instructions for a
  one-element `forEach` (2,490 before). Fixed on the way, both older than T086:
  `Map` and `Set` iteration ended early when the collection was emptied and
  refilled during it, and `Array.from` read a whole array-like before the first
  callback.
- 2026-12-23: Stage I accepted on iMac Policy v9 (`eae6d8a2` vs `main`
  `f8798c4f`, [T086-stage-i-acceptance.md](../diagnostics/T086-stage-i-acceptance.md)):
  unconditional `retained` (`80108a51…`), `development/lodash/transform`
  `0.9337x` formal / `0.9339x` K=6 (`1.0529x -> 0.9904x` NG), `string-tagcloud`
  `0.9483x`, `held-out/ramda/pipeline` `0.9511x`, RSS `1.0051x`, Test262
  `42,672/42,672` zero gaps, and iMac `call-attribution` cutting `array_foreach`
  `111.6 -> 47.4 ns/op` (`1.03x` NG), `array_map` `119.8 -> 54.2 ns/op`
  (`0.52x` NG), `array_reduce` `80.8 -> 25.0 ns/op` (`0.60x` NG), and
  `array_sort` `242.2 -> 130.3 ns/op` (`0.58x` NG). Merged to `main` (`a0d82975`),
  followed by pre-existing debug-stress fixes (`53ca08c4`).
- 2026-12-23: Stage C layer C2 closed-rejected after `2/2` Policy v9 K=6 panel
  attempts on base `53ca08c4` ([T086-stage-c2-acceptance.md](../diagnostics/T086-stage-c2-acceptance.md),
  frozen plan [t086-stage-c2.json](../performance-units/t086-stage-c2.json)):
  independent review fixed a bound fast-native `this_value` bug (`fa7c6ba5`),
  and Attempt 2 (`fd2fa767`) fixed three x86_64 codegen regressions from
  Attempt 1 (`ec2eba2b`), restoring exact `12,112 B / 2,955 insns / 190 spills /
  87 movabsq` on `run_frame_dispatch_fast`, `+0 B` on all `get_slow_into` /
  `inline_props` callers, `88/89` panel cases `pass`, `29/29` Miri, `3,100` fuzz
  seeds, and `42,672/42,672` Test262 zero gaps. Even so, `zod/validate` had only
  `2.06%` C2-reachable samples post-C1 and regressed to `1.0159x` wall (`0.9978x`
  insns), and probing `resume_after_miss` on every non-`Return` segment exit
  added `+0.5%–1.5%` instructions on miss-heavy non-C2 workloads (`jsonata`
  `1.0152x`, `string-validate-input` `1.0131x`), slowing all 5 lanes (`dev
  1.0064x`, `ext 1.0032x`, `port 1.0033x`). Runtime code not merged; diagnostic
  branch `origin/agent/t086-stage-c2/claude` retained. T086 closed.
