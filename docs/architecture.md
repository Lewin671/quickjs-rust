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
- `qjs-unicode`: compact UCD 17.0.0 Unicode property tables (`data.rs`,
  `tables.rs`), `normalize` (NFC/NFD/NFKC/NFKD via `norm_data.rs`), RegExp
  `case_fold`, and canonical WTF-16 string/lexer boundary helpers (`wtf16`).
- `qjs-lexer`: UTF-8 source to tokens (`scanner`, `token`, `error`). Every
  token carries a byte span.
- `qjs-parser`: tokens to AST (`expression`, `statement`, `cursor`) with bounded
  nesting depth (`MAX_PARSE_DEPTH`) and an optional caller-provided
  `ParseOptions::stack_window` (`StackWindow`) so parsing shares the runtime's
  `StackPolicy` native stack ceiling. Deterministic and side-effect-free.
- `qjs-runtime`: compiles the AST to verified register bytecode (`RegCode`) and
  executes it on a single VM. Core engine subsystems stay at `src/` root:
  `value/` (values, canonical strings, objects, internal slots), `property/`
  (canonical ES2025 MOP, `AtomDomain`, `PropertyKey`, `mega_cache`),
  `operations/` (ECMAScript binary/unary/comparison/`instanceof`/BigInt ops),
  `conversion.rs`, `error.rs` (cold `RuntimeError` constructors & intrinsic
  errors), `function/` (function identity, calls, arguments, typed native
  captures), `native/` (`entry.rs` & `families.rs` parameterized native
  dispatchers), `binding/`, `context/`, `private.rs`, `module/`, `gc/`
  (submodules for trial-deletion cycle collection and ephemerons), `host.rs`
  (`Runtime`, `Realm`), `stack_policy.rs`, and `diagnostics.rs`. Standard JS
  built-in families live under `builtins/`, and the bytecode subsystem is
  layered under `bytecode/`.
- `qjs-cli`: thin command-line host using `allocator.rs` (`SizeClassAllocator`),
  `build.rs` hot-code layout pinning (`hot-functions*.order` on macOS,
  `hot-sections-elf.ld` on Linux ELF) and a 16 MiB main-thread stack on macOS
  (`-Wl,-stack_size,0x1000000`, skipping worker-thread spawn; explicit 16 MiB
  engine thread elsewhere), plus one-shot CLI exit teardown skip for fast cold
  start. Release packaging strips the binary (`.github/workflows/release.yml`).

`third_party/quickjs-ng` (behavioural oracle and reference) and
`third_party/test262` (conformance input) are pinned submodules outside the
Cargo workspace. They are read-only and never a build dependency.

## Execution

Paths are relative to `crates/qjs-runtime/src/`.

**Bytecode 5-layer pipeline (`bytecode/`).**
1. `bytecode/compiler/` compiles scripts, modules, and functions to transient
   stack `Op`s alongside binding, scope, reference, and positional protected
   region (`compiler/try_regions.rs`) analysis.
2. `bytecode/ir/` holds `Bytecode`, stack `Op`s, `FrameTemplate`, immutable
   12-byte `RegInst`/`RegCode` (`ir/reg_code.rs`, with locals in
   `regs[0..num_locals]`, expression temporaries above, 3-address arithmetic,
   and fused compare-branch/subscript/call ops), and per-domain name linking
   (`ir/linked_code.rs`).
3. `bytecode/lower/` (`reg_lower`) verifies stack discipline and lowers stack
   `Op`s to `RegCode`, lowering finalizer exits (`lower/exits.rs`) into plain
   completion-register stores and jumps so only throws need the unwinder.
4. `bytecode/ic/` owns per-site inline caches: `named_property_cache` (mono,
   4-way poly, shared-own poly keyed by layout/generations),
   `global_binding_cache`, and `enumerate_keys_cache`; see
   [object contract](design/core-rebuild-objects.md).
5. `bytecode/vm.rs`, `bytecode/vm/`, `frame_bank.rs`, `frame_stack.rs` (pinned
   `.qjs_hot.*` dispatch loops and inline fast paths) plus `bytecode/vm_support/`
   (`call/`, `fast_native.rs`, `frame_pool.rs`, `string_append.rs`, `props/`,
   `set.rs`, `generator.rs`, etc.) form the sole bytecode executor.

**Explicit JS activation stack & stack guards.** Synchronous JS→JS calls,
method calls, bound forwarding, `Function.prototype.{call,apply}`,
`Reflect.{apply,construct}`, and plain/base/derived constructors push 64-byte
`FrameHeader` records onto contiguous `FrameStorage` (`bytecode/frame_bank.rs`,
`bytecode/frame_stack.rs`), running in $O(1)$ Rust stack up to
`RuntimeOptions::max_js_frames`. Clean simple frames store zero heap state;
cold frames (`with`/`using`/captured cells/generators) attach pooled
`Box<ColdFrame>` records via `StackPool`/`GeneralPool`
(`bytecode/vm_support/frame_pool.rs`). Generators detach `FrameStorage` into a
boxed `SuspendedActivation` and re-attach on resume. Parameter lists with
defaults/patterns bind in place (`bytecode/compiler/params.rs`); rest calls
stage raw arguments behind callee registers (`bytecode/vm_support/call/`).
Bound calls, dense `apply`, JS accessors (`bytecode/vm/accessor_ops.rs`), and
native callback loops (`bytecode/vm/callback_session.rs`) all share clean
frames. Host evaluation anchors `StackPolicy` (`enter_host`) across parsing,
compilation, RegExp compilation, module linking, and re-entry, raising
catchable intrinsic `RangeError` before touching the OS guard page.

**Built-ins, lazy AutoInit & native dispatch.** `builtins/mod.rs` installs
Tier-A core intrinsics (`Object`, `Function`, `Symbol`, core globals) eagerly
and arms Tier-B lazy realization (`builtins/lazy.rs`, 32-bit pending bitmask
over 30 families realized once on first global or intrinsic access with zero
hot-path tax). `builtins/install.rs` installs static `BuiltinMethod`/accessor
tables in single-batch `Layout` builds across all 31 builtin families under
`builtins/` (including shared TypedArray/DataView/Atomics primitive codecs in
`builtins/typed_array/codec.rs`). `native/entry.rs` and `native/families.rs`
bind folded parameterized dispatchers; hot VM native calls take the zero-copy
slice fast path in `bytecode/vm_support/fast_native.rs`. `property/` owns the
canonical ES2025 MOP (`[[Get]]`, `[[Set]]`, `[[Delete]]`, `[[GetPrototypeOf]]`,
`[[SetPrototypeOf]]`, `[[OwnPropertyKeys]]`, `GetPrototypeFromConstructor`,
`GetFunctionRealm`), which `builtins/object/`, `builtins/reflect/`, and
`bytecode/vm_support/set.rs` all delegate to.

**In-place string append.** Before compound string assignment, the VM detaches
its own extra references so a uniquely held `JsString` extends in place
(upgrading `Latin1` to `Wide` on demand) while shared aliases stay immutable
(`bytecode/vm_support/string_append.rs`).

## State

**Bindings.** Capture/eval exposure moves a private slot into one shared cell;
canonical realm/module cells retain identity. Init/Assign/Read check typed
state; object-cache invalidation is distinct from lexical TDZ. See
[design/env-model-rewrite.md](design/env-model-rewrite.md).

**Suspended frames.** Generator/async/TLA bodies retain their boxed frame
across suspension and resume; see
[design/generator-suspension.md](design/generator-suspension.md).

### Value, string, object, and GC representation

Defined in `value/`, `gc/{mod,registry,node,collect,visitor,weak_sweep}.rs`,
`builtins/weak_*.rs`, and `builtins/finalization_registry.rs`.

- `Value` (`value/mod.rs`, `value/repr/`) is an opaque handle: on 64-bit targets
  (default) an 8-byte JSC-style pure-IEEE-754 NaN-boxed word
  (`size_of::<Value>() == 8`, `size_of::<Option<Value>>() == 8`) storing
  untagged `NonNull<HeapHeader>` pointers backed by intrusive 12-byte
  `HeapHeader`/`HeapRc`/`HeapWeak` (`value/heap_rc.rs`), immediate tags, and
  canonicalized `f64` numbers; `--features portable-value` selects a safe
  16-byte enum fallback with identical semantics. All `unsafe` is confined to
  `value/heap_rc.rs` and `value/repr/packed.rs` under workspace
  `unsafe_code = "deny"`. External callers use `value/access.rs` constructors,
  `ValueKind`, predicates, and typed accessors.
- `JsString` (`value/js_string/`, 56-byte `StringData`) stores exact UTF-16
  code units in canonical width (`Latin1(Vec<u8>)` when all units `<= 0xFF`,
  `Wide(Vec<u16>)` otherwise), giving $O(1)$ `len_units`/`unit_at` and direct
  `StringUnits` execution across `builtins/string/`, `builtins/regexp/`, and
  `builtins/json/`.
- `ObjectData` (88 bytes packed; 96 bytes under `portable-value`) owns
  `NamedStore` (`value/layout/`, 24-byte `ValueSlots`), packed flags (including
  combined special-object mask guarding outlined cold lazy/exotic paths), index
  count, and cold `OnceCell<ColdPayload>`. Built-in internal slots live in
  typed Rust storage (`value/object/internal_slots.rs`), never in `NamedStore`;
  `'\0'` is an ordinary JS property character.
- Acyclic values free immediately via `HeapRc` + iterative `value/teardown.rs`.
  `gc/` (`registry.rs`, `node.rs`, `visitor.rs`, `collect.rs`, `weak_sweep.rs`)
  runs strictly per-`AtomDomain` safe Bacon-Rajan trial deletion + $O(V + E)$
  `WeakMap` ephemeron marking (`Runtime::collect_garbage`, `$262.gc`, and
  quiescent allocation-debt checkpoints, including `CHILD_REALM_DEBT`),
  reclaiming cycles (including unreachable child `RealmState`s) and queuing
  `WeakRef`/`FinalizationRegistry` cleanup jobs (`builtins/promise/jobs.rs`).
- Dropping the last embedder service handle (`Runtime`, `Realm`, `HostRoot`, or
  `EvalOutcome`) drops `RuntimeGroup::live_services` to zero, clears queued
  jobs and `kept_alive`, tears down global environments, detaches dead-domain
  IC/shape/template caches from bound `Bytecode`s (pruned at 4096), demotes
  `ModuleGraph` cached namespaces to weak handles, and runs orphan cycle
  collection (`gc/`, `host.rs`, `context/services.rs`). Host-held `Value`s
  outliving their `Runtime` stay memory-safe with intact data/prototypes/syntax
  (except global identifier lookups throw `ReferenceError` and `typeof
  globalThis === "undefined"`), arming `orphan_sweep` on `*Data::drop` with
  zero hot-path `Value::drop` tax. Known limits: host-held self-cycles not
  rooted through a global, a `Realm::global_this()` handle held past
  `Runtime::drop`, and host callbacks capturing a `Realm` clone; drop those
  handles before `Runtime`.

## Errors and spans

Malformed JavaScript never panics: each layer returns a structured error, with
a source span where it has one. A panic is acceptable only for an internal
invariant that indicates an engine bug. Spans are byte offsets into the
original UTF-8 source.

## File shape

Add a language feature vertically: token, AST type, parser test, bytecode
lowering, runtime behaviour, focused test. Split a file by semantic
responsibility before it approaches the `scripts/check-file-size.sh` limits;
those are an upper bound, not a target. `scripts/source-size-report.sh`
reports first-party file sizes, and vendored ones only with `--vendor`.
