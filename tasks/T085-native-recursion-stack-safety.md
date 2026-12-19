# T085: Native Recursion and Drop Stack Safety

- Status: active
- Implementation: present
- Verified at: pending commit (base `d946c14d`, 2026-12-19), `./scripts/check.sh`, `./scripts/compare-qjs.sh`, `cargo test -p qjs-runtime --test small_stack_safety` (debug & release, 15/15)
- Evidence: `crates/qjs-runtime/tests/small_stack_safety.rs` (iMac formal & held-out comparison pending)
- Unresolved: iMac formal 30-block comparison (`t085-formal`) and held-out/natural panel (`t085-heldout`) pending.
- Next action: verify 5 release CLI repros, commit, run `t085-formal` + `t085-heldout` on iMac, confirm no hot-path regression, archive `T085`, and merge to `main`.

## Goal

Eliminate unguarded native Rust recursion across runtime execution, compilation, parsing, RegExp, modules, and object/closure/AST teardown (`Drop` / `Rc` chains) so deep inputs never abort the process (`fatal runtime error: stack overflow, aborting`):
- Iterative execution for all prototype-chain walks, bound-function forwarding, private environment lookups, and `Drop` / teardown worklists.
- `StackPolicy` budget checks (`RangeError`, or `SyntaxError` for parser boundaries) on remaining recursive paths.
- Regression coverage on 2 MiB OS worker threads (no wall-clock timeouts) proving embedder safety independent of the CLI's 16 MiB stack.
- Zero hot-path performance regression on iMac formal and held-out panels.

## Scope

- Allowed paths: `crates/qjs-ast/src/**`, `crates/qjs-parser/src/**`, `crates/qjs-parser/tests/**`, `crates/qjs-runtime/src/**`, `crates/qjs-runtime/tests/**`, `tasks/T085-native-recursion-stack-safety.md`, `tasks/README.md`.
- Forbidden paths: frozen performance units, `docs/conformance/burndown.jsonl`, `tasks/archive/**`.
- Base sha, branch and worktree: `d946c14d`, `agent/t085-stack-safety/agy`, `/Users/qingyingliu/Code/co-work-space/worktrees/quickjs-rust/t085-stack-safety`.

## Systematic Audit and Fixes

### Part A: Iterative Teardown (`Drop` / `Rc` Chains)
| Area | Finding | Fix |
| --- | --- | --- |
| `Function` / closures / upvalues / bound chains | `FunctionData::drop` & `drop_orphaned` dropped `upvalues`, `bound`, `native_captures`, `auxiliary.cold`, `creation.private` recursively. | `FunctionData::defer_all_children` + `teardown.rs` by-value `defer_*_if_last`, `BindingCell::release_into`, `NativeCaptures::release_into`, `CallOwner`/`LexicalCallContext::release_into`, `LazyArguments::release_into`, `ArrayFromAsyncState::release_into`. |
| Scopes & dynamic bindings | `ScopeLease` / `VarHolder` / `ScopeCursor` / `ResolvedReference` / `DynamicBindings` dropped chains recursively. | Iterative `impl Drop for ScopeLease` and `release_into` helpers (`binding/scope.rs`, `binding/table.rs`). |
| `PrivateEnvironment` & `PrivateState` | Recursive `Drop`, `resolve`, and `visible_names` over `outer` chain. | Iterative `resolve`/`visible_names`/`Drop` and `release_into`/`defer_children` (`private.rs`). |
| `ObjectColdData` & `BuiltinSlot` | `BuiltinSlot::defer_children` cloned Rc fields (inflating refcounts, causing eager recursive drop on Promise reactions, Map/Set iterators, DataView, FinalizationRegistry); `ObjectColdData` missed generator/async-generator/private/typed-array/namespace slots. | Rewrote `BuiltinSlot::defer_children` by value via `mem::replace`; wired `ObjectColdData::defer_children` via `OnceCell::take()` (`value/object/{cold,internal_slots,teardown}.rs`, `promise/jobs.rs`, `iterator/zip.rs`, `typed_array.rs`). |
| `Map` / `Set` teardown | Hash index held `Rc` keys while entries drained, preventing refcount-1 deferral. | Cleared `index` before draining `entries` in `drop`, `drop_orphaned`, `release_into`, `clear_cycle_edges`, `clear` (`value/{map,set}.rs`). |
| `Proxy` & VM `OwnerChunk` / `FrameStorage` | `ProxyData` dropped `private_state` eagerly; `OwnerChunk` linked-list `next` dropped recursively; suspended generator `FrameStorage` dropped eagerly. | Deferred `ProxyData.private_state`; iterative `impl Drop for OwnerChunk` + `FrameStorage::defer_children` (`proxy.rs`, `bytecode/frame_bank.rs`). |
| `qjs-ast` `Expr` / `Stmt` | Deep AST chains (`a+a+...`, nested blocks/statements) dropped recursively. | Zero-alloc-for-leaves iterative `impl Drop for Expr` and `Stmt` (`crates/qjs-ast/src/drop.rs`). |

### Part B: Iterative Traversals and `StackPolicy` Guards
| Area | Finding | Fix |
| --- | --- | --- |
| `Array.prototype.{join,toString,toLocaleString,flat}` | `array_join_array_like_seen` and `flatten_source_into_result` recursed without `check_call_entry`. | Added `env.check_call_entry()?` (`array/join.rs`, `array/flatten.rs`). |
| Prototype chain walks (`in`, `get`, `set`, `has`, `isPrototypeOf`, `instanceof`, `for-in`, descriptors, extensibility, keys) | Recursive hops across `Prototype`, `property/mod.rs`, `reflect/methods/set.rs`, `operations.rs`, `object/{prototype,enumeration,integrity,descriptor}.rs`, `property/prototype.rs`, `bytecode/vm_ops.rs`. | Unified iterative loops with periodic `poll_interrupt` every 256 hops (no per-hop `check_call_entry` overhead on ordinary hops). |
| Bound function chains (`call` / `construct`) | Recursive `call_with_arguments` / `construct_function_slice` unwrapping bound targets. | Iterative unwrap loop + forwarding step cap (`max_js_frames`) and periodic `poll_interrupt` (`function/call.rs`, `bytecode/vm_call.rs`). |
| Parser, bytecode compiler, RegExp, ES modules | Unbounded recursion on deep expressions/member chains/optional chains, RegExp group nesting, and module dependency/link/export graphs. | Wired `StackPolicy::active_stack_window` into `qjs-parser`, bytecode compiler (plus iterative binary/member/optional-chain flattening), iterative RegExp group parser/validator/emitter (`regexp/{validation,compiler,compiler/emit}.rs`), and iterative/guarded module link/resolve/export (`module/{mod,link}.rs`). |

## Acceptance

- [x] All 5 CLI repros pass without aborting (`String(a)` and `a.flat(Infinity)` throw catchable `RangeError`; closure chain, bound chain, and 300k prototype chain finish cleanly).
- [x] 15 regression tests in `crates/qjs-runtime/tests/small_stack_safety.rs` pass on 2 MiB OS worker threads in both debug and release builds (zero wall-clock timeouts).
- [x] `./scripts/check.sh` and `./scripts/compare-qjs.sh` pass with zero regressions.
- [ ] iMac formal 30-block comparison (`t085-formal`) and held-out/natural panel (`t085-heldout`) confirm no hot-path regression.

## Verification

```sh
cargo test -p qjs-runtime --test small_stack_safety
cargo test -p qjs-runtime --test small_stack_safety --release
./scripts/check.sh
./scripts/compare-qjs.sh
```
