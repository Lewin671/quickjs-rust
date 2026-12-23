# Architecture

Where does execution and state live today? This file is the map; detail lives
in the module headers it names and in invariant notes:
[design/clean-core.md](design/clean-core.md) (clean-core consolidation),
[design/env-model-rewrite.md](design/env-model-rewrite.md) (bindings) and
[design/generator-suspension.md](design/generator-suspension.md)
(suspension). How to verify a change is in [harness.md](harness.md).

```text
source text -> qjs-lexer (tokens with spans) -> qjs-parser (qjs-ast)
            -> qjs-runtime (compiler, RegCode VM, GC, builtins) -> qjs-cli
```

## Crates

- `qjs-ast`: syntax and span types (`expression`, `statement`, `class`,
  `span`). Depends on no other workspace crate. Public `Expr` and `Stmt` types
  implement iterative `Drop` (`drop.rs`) so deeply nested AST chains release
  without overflowing the native stack; consequently their fields cannot be
  moved out by value.
- `qjs-unicode`: Unicode tables and lexer WTF-16 boundary helpers (`wtf16`).
- `qjs-lexer`: UTF-8 source to tokens (`scanner`, `token`, `error`). Every
  token carries a byte span.
- `qjs-parser`: tokens to AST (`expression`, `statement`, `cursor`) with bounded
  nesting depth (`MAX_PARSE_DEPTH`) and an optional caller-provided
  `ParseOptions::stack_window` (`StackWindow`) so parsing shares the runtime's
  `StackPolicy` native stack ceiling. Deterministic and side-effect-free.
- `qjs-runtime`: compiles the AST to verified register bytecode (`RegCode`) and
  executes it on a single VM. `value` holds values, canonical Latin-1/UTF-16
  strings, objects and internal slots; `gc` implements safe trial-deletion cycle
  collection and ephemerons; `function` owns function identity, calls and typed
  native captures; `host` exposes persistent `Runtime`, `RuntimeOptions`,
  interrupt hooks and multi-`Realm` handles; `stack_policy` enforces safe stack
  and JS-frame budgets; `context` owns creation and activation metadata.
- `qjs-cli`: thin command-line host running on an explicit 16 MiB engine thread.

`third_party/quickjs-ng` (behavioural oracle and reference) and
`third_party/test262` (conformance input) are pinned submodules outside the
Cargo workspace. They are read-only and never a build dependency.

## Execution

Paths are relative to `crates/qjs-runtime/src/`.

**Pipeline.** `bytecode/compiler*.rs` compile a parsed script, module or
function into transient stack `Op`s and immediately verify and lower them in
`bytecode/reg_lower.rs` (and `reg_lower/single_op.rs`) into immutable `RegCode`
(`bytecode/reg_code.rs`): flat 12-byte `RegInst` instructions (`regs[0..num_locals]`
for locals and `regs[num_locals..num_registers]` for expression temporaries,
including 3-address local/const/global arithmetic, fused compare-branch, and
fused subscript/call opcodes) plus compact side tables for cold payloads. `Vm`
(`bytecode/vm.rs`, with inline fast paths in `vm/inline_data.rs`, `vm/prop_ops.rs`,
`vm_call_fast.rs`, and `vm_fast_native.rs`) is the sole bytecode executor; all
legacy leaf/compact/wide/loop/virtual-object sidecar tiers are retired.

**Explicit JS activation stack & stack guards.** Synchronous JS→JS calls,
method calls, bound forwarding, `Function.prototype.{call,apply}`,
`Reflect.{apply,construct}`, and plain/base/derived constructors push 64-byte
`FrameHeader` records onto the VM's contiguous `FrameStorage` register bank
(`bytecode/frame_bank.rs`, `bytecode/frame_stack.rs`), executing in $O(1)$ Rust
stack up to `RuntimeOptions::max_js_frames`. Clean simple frames store zero
heap state; cold frames (`with`/`using`/captured cells/generators) attach
pooled `Box<ColdFrame>` records recycled alongside `FrameStorage` via
`StackPool` and `GeneralPool` (`bytecode/frame_pool.rs`). Generators detach
their owning `FrameStorage` into a boxed `SuspendedActivation` and re-attach to
the single concrete `Vm` on resume.
Protected regions are positional (`bytecode/try_regions.rs`): lowering drops
`EnterTry`/`ExitTry` and records `TrySpan`s, so entering a region executes
nothing and a throw finds the live handlers from the program counter. Every
entry to a finalizer stores a completion kind (and value) in two ordinary
registers; a `return` or jump that crosses finalizers is lowered to those
stores and plain jumps (`reg_lower/exits.rs`), and only a throw needs the
unwinder. Bodies with `with` or class scopes keep the run-time `try_stack`.
Parameter lists with defaults and patterns bind in place: raw arguments move
aside only when an initializer could look at a parameter that is not bound yet
(`bytecode/compiler_params.rs`), and `FunctionPrologueEnd` is emitted only for
generators and where the body's own variable environment can be observed. A
direct call to a function with a rest parameter stages the raw arguments behind
the callee's registers, as for a deferred `arguments` object, and the body's
first operation collects them (`bytecode/vm_call_lazy_args.rs`).
Bound functions, `call`, `apply` with a dense array or an unmaterialized
`arguments`, accessors, `super.x` and private members run on the same clean
frames, with each argument placed straight into the callee's registers. An opcode
of these that misses goes to the miss resolver (`vm/unchecked/miss_resolver.rs`)
once before the segment ends: it enters the callee, finishes the opcode, or
declines without a change. `vm_call_indirect.rs` and `vm/accessor_ops.rs` then push
the frame outside the segment, except for a getter into a captured or uninitialized
local. A `super.x` site caches by the layout of the home object's prototype.
Native loops over a callback (`forEach`, `reduce`, comparator sorts) run no JS
themselves, so one clean frame and one fast segment serve all their calls
(`bytecode/vm/callback_session.rs`). Host script and module evaluation
establish a `StackPolicy` host stack anchor (`enter_host`); native/Proxy/getter/JSON/RegExp
re-entry, loop backedges, `qjs-parser`, bytecode compilation, RegExp
compilation, and module linking all share that same `StackPolicy` stack window
and optional host interrupt callback, raising catchable intrinsic `RangeError`
before touching the OS guard page.

**Native entries.** `native/entry.rs` binds each operation at installation.
`CallInfo` borrows callee/receiver and records construct mode;
`Context`/`NativeSite` switch to the callee's owning `Realm` and construct
errors from that realm's intrinsics. Hot native calls from `Vm` take the
zero-copy slice fast path in `bytecode/vm_fast_native.rs`. Constructible
built-ins resolve prototypes via `GetPrototypeFromConstructor` and
`GetFunctionRealm` (`property/prototype.rs`).

**In-place string append.** Before a compound string assignment the VM detaches
its own extra references to the target so a uniquely held `JsString` buffer
extends in place (upgrading `Latin1` to `Wide` on demand); shared aliases stay
immutable (`bytecode/vm_string_append.rs`).

**Named operands & per-site caches.** Named opcodes index the body's pool and
link once per `AtomDomain` (`bytecode/linked_code.rs`). ASCII keys probe an
inline `&str` table without allocation; non-ASCII keys probe canonical UTF-16
`JsString` entries (`property/atom.rs`). `bytecode/named_property_cache.rs`
caches reads, writes, and appends per site (mono, 4-way poly, shared-own poly)
keyed by receiver layout and validity generations; `bytecode/global_binding_cache.rs`
caches global identifier loads, stores, and numeric updates per site; see
[object contract](design/core-rebuild-objects.md).

## State

**Bindings.** Capture/eval exposure moves a private slot into one shared cell;
canonical realm/module cells retain identity. Init/Assign/Read check typed state;
object-cache invalidation is distinct from lexical TDZ. See
[design/env-model-rewrite.md](design/env-model-rewrite.md).

**Suspended frames.** Generator/async/TLA bodies retain their boxed frame across
suspension and resume; see [design/generator-suspension.md](design/generator-suspension.md).

### Value, string, object, and GC representation

Defined in `value/`, `gc.rs`, `weak_*.rs`, and `finalization_registry.rs`.

- `Value` (`value/mod.rs`, `value/repr/`) is an opaque handle: on 64-bit targets
  (default) an 8-byte JSC-style pure-IEEE-754 NaN-boxed word
  (`size_of::<Value>() == 8`, `size_of::<Option<Value>>() == 8`) storing
  untagged `NonNull<HeapHeader>` pointers backed by intrusive 12-byte
  [`HeapHeader`]/`HeapRc`/`HeapWeak` (`value/heap_rc.rs`), immediate tags, and
  canonicalized `f64` numbers; `--features portable-value` selects a safe
  16-byte enum fallback with identical semantics. All `unsafe` is confined to
  `value/heap_rc.rs` and `value/repr/packed.rs` under workspace
  `unsafe_code = "deny"`. External callers use `value/access.rs` constructors,
  `ValueKind`, predicates, and typed accessors rather than matching enum
  variants.
- `JsString` (`value/js_string.rs`, 56-byte `StringData`) stores exact UTF-16
  code units in canonical width (`Latin1(Vec<u8>)` when all units `<= 0xFF`,
  `Wide(Vec<u16>)` otherwise), giving $O(1)$ `len_units`/`unit_at` and direct
  `StringUnits` execution across `string/`, `regexp/`, and `json/` with zero
  sentinel ambiguity.
- `ObjectData` (88 bytes packed; 96 bytes under `portable-value`) owns
  `NamedStore` (`value/layout/`, with 24-byte `ValueSlots`), packed flags
  (including `Error` branding), index count, and cold `OnceCell<ColdPayload>`.
  All built-in internal slots (`Promise`, `RegExp`, `DataView`, wrappers,
  iterators, `DisposableStack`, `WeakMap`, `WeakSet`, `WeakRef`,
  `FinalizationRegistry`) live in typed Rust storage (`value/object/internal_slots.rs`),
  never in `NamedStore`; `'\0'` is an ordinary JS property character.
- Acyclic values free immediately via `HeapRc` (and `Rc` for non-value runtime
  metadata) + iterative `value/teardown.rs`.
  `gc.rs` runs strictly per-`AtomDomain` safe Bacon-Rajan trial deletion +
  $O(V + E)$ `WeakMap` ephemeron marking (`Runtime::collect_garbage`, `$262.gc`,
  and quiescent allocation-debt checkpoints; each non-first realm adds
  `CHILD_REALM_DEBT` so `$262.createRealm`-heavy runs do a full GC roughly
  every 8 realms at job boundaries), reclaiming reference cycles (including
  unreachable child `RealmState`s) and driving `WeakRef` `KeptAlive` and
  `FinalizationRegistry` microtask cleanup jobs (`promise/jobs.rs`).
- Dropping the last embedder service handle (`Runtime`, `Realm`, `HostRoot`, or
  `EvalOutcome`) drops `RuntimeGroup::live_services` to zero (note: any host
  callback capturing a `Realm` clone keeps `live_services > 0`), clears queued
  jobs and `kept_alive`, tears down each realm's global environment (emptying
  global own properties while preserving prototype chains, global bindings, and
  realm caches), detaches dead-domain IC/shape/template caches from bound
  `Bytecode`s (bounded weak registration pruned at 4096), demotes `ModuleGraph`
  cached namespaces to weak handles, and runs orphan cycle collection (`gc.rs`,
  `host.rs`, `context/services.rs`). Host-held `Value`s outliving their
  `Runtime` stay memory-safe with their own data and prototype chain: held
  functions keep working (syntax and realm intrinsics stay intact), except that
  global identifier references throw `ReferenceError`, and `globalThis` as an
  identifier is gone, so `typeof globalThis` is `"undefined"`. Acyclic external
  roots arm `orphan_sweep` on `*Data::drop` (zero hot-path `Value::drop`
  overhead) and cross-runtime references sweep orphaned foreign domains on
  collection/teardown. Known limits: directly host-held self-cycles not rooted
  through a global (e.g. `class K { static s = K }`), a `Realm::global_this()`
  handle held past `Runtime::drop` (retaining `global -> prototype ->
  intrinsics -> RealmState -> global` because `RealmState.global_this` stays a
  plain `Option<ObjectRef>` without `RefCell`), and host callbacks capturing a
  `Realm` clone; drop those handles before `Runtime`.

## Errors and spans

Malformed JavaScript never panics: each layer returns a structured error,
with a source span where it has one. A panic is acceptable only for an
internal invariant that indicates an engine bug. Spans are byte offsets into
the original UTF-8 source.

## File shape

Add a language feature vertically: token, AST type, parser test, bytecode
lowering, runtime behaviour, focused test. Split a file by semantic
responsibility before it approaches the `scripts/check-file-size.sh` limits;
those are an upper bound, not a target. `scripts/source-size-report.sh`
reports first-party file sizes, and vendored ones only with `--vendor`.
