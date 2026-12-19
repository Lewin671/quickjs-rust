# T085: Native Recursion and Drop Stack Safety

- Status: active
- Implementation: present
- Verified at: `c5c1d0c5` (base `87549970`, 2026-12-19): `./scripts/check.sh` (pass: `qjs-ast` 2/2, `qjs-parser` 276+59, `qjs-runtime --lib` 2,621/2,621, `small_stack_safety` 18/18 debug, Test262 subset 5,223/5,223), `./scripts/compare-qjs.sh` (100% pass), `cargo test -p qjs-runtime --test small_stack_safety --release` (18/18 pass, 0.45s), 6 release `./target/release/qjs` CLI repros (`R1:RangeError`, `R2:RangeError`, `R3:ok`, `R4:ok`, `R5:false`, `R6:true`); 最终代码性能尚未在 iMac 重测（未验证）。
- Evidence: `crates/qjs-runtime/tests/small_stack_safety.rs`, `crates/qjs-ast/src/drop.rs`, `crates/qjs-parser/src/tests/expressions.rs`, `crates/qjs-runtime/src/bytecode/reg_lower/tests.rs`（iMac 最终代码正式对比 `t085-r2-formal` 与留出集/自然面板 `t085-r2-heldout` 未验证）。
- Unresolved: iMac 最终代码（`c5c1d0c5` vs `87549970`）30-block 正式对比（`t085-r2-formal`）与 6-variant 留出集/自然面板（`t085-r2-heldout`）未验证。
- Next action: 在 iMac 上用最终代码 `c5c1d0c5` 对基线 `87549970` 跑完 `t085-r2-formal` 与 `t085-r2-heldout`，确认无热路径回退后归档 `T085`、推远端过 CI 并合入 `main`。

## Goal

Eliminate unguarded native Rust recursion across runtime execution, compilation, parsing, RegExp, modules, and object/closure/AST teardown (`Drop` / `Rc` chains) so deep inputs never abort the process (`fatal runtime error: stack overflow, aborting`):
- Iterative execution for all prototype-chain walks, bound-function forwarding, private environment lookups, and `Drop` / teardown worklists.
- `StackPolicy` budget checks (`RangeError`, or `SyntaxError` for parser boundaries) on remaining recursive paths.
- Regression coverage on 2 MiB OS worker threads (no wall-clock timeouts) proving embedder safety independent of the CLI's 16 MiB stack.
- Zero hot-path performance regression on iMac formal and held-out panels.

## Scope

- Allowed paths: `crates/qjs-ast/src/**`, `crates/qjs-parser/src/**`, `crates/qjs-parser/tests/**`, `crates/qjs-runtime/src/**`, `crates/qjs-runtime/tests/**`, `docs/architecture.md`, `tasks/T085-native-recursion-stack-safety.md`, `tasks/README.md`.
- Forbidden paths: frozen performance units, `docs/conformance/burndown.jsonl`, `tasks/archive/**`.
- Base sha, branch and worktree: `87549970` (rebased onto T079+T080 from `d946c14d`), `agent/t085-stack-safety/agy`, `/Users/qingyingliu/Code/co-work-space/worktrees/quickjs-rust/t085-stack-safety`.

## Systematic Audit and Fixes

### Part A: Iterative Teardown (`Drop` / `Rc` Chains)
| Area | Finding | Fix |
| --- | --- | --- |
| `Function` / closures / upvalues / bound chains | `FunctionData::drop` & `drop_orphaned` dropped `upvalues`, `bound`, `native_captures`, `auxiliary.cold`, `creation.private` recursively. | `FunctionData::defer_all_children` guarded by inline `has_deferrable_children()` + `#[cold] drop_slow()` + `BindingCell::needs_iterative_teardown()`, plus `teardown.rs` by-value `defer_*_if_last`, `BindingCell::release_into`, `NativeCaptures::release_into`, `CallOwner`/`LexicalCallContext::release_into`, `LazyArguments::release_into`, `ArrayFromAsyncState::release_into`. |
| Scopes & dynamic bindings | `ScopeLease` / `VarHolder` / `ScopeCursor` / `ResolvedReference` / `DynamicBindings` dropped chains recursively. | Iterative `impl Drop for ScopeLease` and `release_into` helpers (`binding/scope.rs`, `binding/table.rs`). |
| `PrivateEnvironment` & `PrivateState` | Recursive `Drop`, `resolve`, and `visible_names` over `outer` chain. | Iterative `resolve`/`visible_names`/`Drop` and `release_into`/`defer_children` (`private.rs`). |
| `ObjectColdData` & `BuiltinSlot` | `BuiltinSlot::defer_children` cloned Rc fields (inflating refcounts, causing eager recursive drop on Promise reactions, Map/Set iterators, DataView, FinalizationRegistry); `ObjectColdData` missed generator/async-generator/private/typed-array/namespace slots. | Rewrote `BuiltinSlot::defer_children` by value via `mem::replace`; wired `ObjectColdData::defer_children` via `OnceCell::take()` (`value/object/{cold,internal_slots,teardown}.rs`, `promise/jobs.rs`, `iterator/zip.rs`, `typed_array.rs`). |
| `Map` / `Set` teardown | Hash index held `Rc` keys while entries drained, preventing refcount-1 deferral. | Cleared `index` before draining `entries` in `drop`, `drop_orphaned`, `release_into`, `clear_cycle_edges`, `clear` (`value/{map,set}.rs`). |
| `Proxy` & VM `OwnerChunk` / `FrameStorage` | `ProxyData` dropped `private_state` eagerly; `OwnerChunk` linked-list `next` dropped recursively; suspended generator `FrameStorage` dropped eagerly. | Deferred `ProxyData.private_state`; iterative `impl Drop for OwnerChunk` + `FrameStorage::defer_children` (`proxy.rs`, `bytecode/frame_bank.rs`). |
| `qjs-ast` `Expr` / `Stmt` | Deep AST chains (`a+a+...`, nested blocks/statements) dropped recursively. | Non-allocating depth-1 fast drop (`expr_has_compound_child` / `stmt_has_compound_child`) + iterative worklist `impl Drop for Expr` and `Stmt` (`crates/qjs-ast/src/drop.rs`). |

### Part B: Iterative Traversals and `StackPolicy` Guards
| Area | Finding | Fix |
| --- | --- | --- |
| `Array.prototype.{join,toString,toLocaleString,flat}` | `array_join_array_like_seen` and `flatten_source_into_result` recursed without `check_call_entry`. | Added `env.check_call_entry()?` (`array/join.rs`, `array/flatten.rs`). |
| Prototype chain walks (`in`, `get`, `set`, `has`, `isPrototypeOf`, `instanceof`, `for-in`, descriptors, extensibility, keys) | Recursive hops across `Prototype`, `property/mod.rs`, `reflect/methods/set.rs`, `operations.rs`, `object/{prototype,enumeration,integrity,descriptor}.rs`, `property/prototype.rs`, `bytecode/vm_ops.rs`. | Unified iterative loops with periodic `poll_interrupt` every 256 hops (no per-hop `check_call_entry` overhead on ordinary hops). |
| Bound function chains (`call` / `construct`) | Recursive `call_with_arguments` / `construct_function_slice` unwrapping bound targets. | Iterative unwrap loop without extra `function.clone()` on non-bound calls + forwarding step cap (`max_js_frames`) and periodic `poll_interrupt` (`function/call.rs`, `bytecode/vm_call.rs`). |
| Parser, bytecode compiler, RegExp, ES modules | Unbounded recursion on deep expressions/call/member/tagged-template/optional chains, RegExp group nesting, and module dependency/link/export graphs; inconsistent parser stack-overflow errors. | Unified `qjs_parser::{StackWindow, ParseMode, ParseOptions, parse_with_options}` keeping local nesting (`SyntaxError`) orthogonal from external `StackWindow` exhaustion (`RangeError`, unifying static `--module` & dynamic `import()`); typed `CompileErrorKind`; iterative `compile_postfix_chain` (`Call`/`Member`/`TaggedTemplate`/`Optional*`) and flattened binary chains with constant-prefix folding; iterative RegExp group parser/validator/emitter; iterative/guarded module link/resolve/export + host anchor (`module/{mod,link,records}.rs`). |

## Acceptance

- [x] Release CLI repros pass at `c5c1d0c5` via `cargo build --release -p qjs-cli && ./target/release/qjs -e ...` (6/6: `R1:RangeError`, `R2:RangeError`, `R3:ok`, `R4:ok`, `R5:false`, and 20,000-call `o.f()` chain `R6:true`, zero aborts).
- [x] Small-stack & crate unit regression tests pass at `c5c1d0c5` on 2 MiB OS worker threads (zero wall-clock timeouts): `cargo test -p qjs-runtime --test small_stack_safety` (18/18 debug, 15/18 using default `Runtime::new()`), `cargo test -p qjs-runtime --test small_stack_safety --release` (18/18 in 0.45s), `cargo test -p qjs-ast -q` (2/2), `cargo test -p qjs-parser -q` (276+59).
- [x] Full local gates pass at `c5c1d0c5`: `./scripts/check.sh` (`qjs-runtime --lib` 2,621/2,621, Test262 subset 5,223/5,223, clippy/fmt/agents/perf-counters/portable-value/scripts/context/file-size all green) and `./scripts/compare-qjs.sh` (100% pass).
- [ ] iMac 最终代码（`c5c1d0c5` vs `87549970`）30-block 正式对比（`t085-r2-formal`）与 6-variant 留出集/自然面板（`t085-r2-heldout`）确认无热路径回退：未验证（重测进行中）。

## Verification

```sh
cargo test -p qjs-runtime --test small_stack_safety
cargo test -p qjs-runtime --test small_stack_safety --release
./scripts/check.sh
./scripts/compare-qjs.sh
```
