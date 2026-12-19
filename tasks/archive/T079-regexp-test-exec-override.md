# T079: `RegExp.prototype.test` `exec` Override Conformance

- Status: closed-landed
- Implementation: present (`02c1e5dc` mechanical test split; `57c55534` unified `RegExpExec` in `regexp/exec.rs` across `test`/`Symbol.match`/`Symbol.replace`/`Symbol.search`/`Symbol.split`/`Symbol.matchAll` and fast-path guard).
- Verified at: `57c55534` (base `d946c14d`, 2026-12-19): `cargo test -p qjs-runtime` (2,624/2,624), `./scripts/find-qjsng-gaps.sh --exact --all --filter test/built-ins/RegExp/prototype/` (0 gaps), `./scripts/compare-qjs.sh` (all fixtures pass), `./scripts/test262-subset.sh` (5,222/5,222 incl. 45 upstream `RegExp/prototype/test/*.js`), and `./scripts/check.sh`.
- Evidence: `crates/qjs-runtime/src/regexp.rs`, `crates/qjs-runtime/src/regexp/exec.rs`, `crates/qjs-runtime/src/regexp/{symbol_match,symbol_replace,symbol_search,symbol_split,match_all}.rs`, `crates/qjs-runtime/src/tests/regexp.rs`, `crates/qjs-runtime/src/bytecode/vm_fast_native_tests.rs`, `tests/fixtures/compare-qjs/regexp-test-exec-override.js`, `tests/test262/cases/regexp-test-exec-override.js`, `tests/test262/allowlist.txt`.
- Unresolved: none
- Next action: none

## Goal

Bring `RegExp.prototype.test` into conformance with **ES2025 22.2.6.16** (`RegExp.prototype.test(S)`), which invokes `RegExpExec(R, string)` (**ES2025 22.2.7.1**) and must therefore perform `Get(R, "exec")` and call a callable own or inherited `exec` property.

## Finding

Discovered during T077 Stage 17 independent review (pre-existing, engine-wide, unrelated to T077 Stage 17; intentionally not fixed inside Stage 17):

- `crates/qjs-runtime/src/regexp.rs:508` (`native_regexp_prototype_test`) matches directly against the internal RegExp VM and never performs `Get(R, "exec")`.
- `crates/qjs-runtime/src/regexp.rs:576` (`fast_regexp_prototype_test_in_realm`, called from `crates/qjs-runtime/src/bytecode/vm_fast_native.rs:494`) likewise executes `vm::exec_test` directly without checking whether `exec` was overridden on the receiver or `RegExp.prototype`. Note: per `vm_fast_native.rs`'s module invariant, any fast-path bailout for overridden `exec` must return `None` (never re-enter JS from inside `eval_fast_native_in_place`).
- Existing test coverage at `crates/qjs-runtime/src/regexp/vm/tests.rs:1250` pins `exec` override behavior only through `String.prototype.split`, leaving `RegExp.prototype.test` unpinned.

## Scope

- Allowed paths: `crates/qjs-runtime/src/regexp.rs`, `crates/qjs-runtime/src/regexp/`, `crates/qjs-runtime/src/bytecode/vm_fast_native.rs`, `tests/test262/`
- Forbidden paths: `third_party/`

## Acceptance

- [x] `RegExp.prototype.test` honors callable own and inherited `exec` overrides (and non-callable / throwing `exec` getters) per ES2025 22.2.6.16 and 22.2.7.1.
- [x] `fast_regexp_prototype_test_in_realm` bails out (`None`) whenever `exec` is not the unmodified built-in `%RegExp.prototype.exec%` (preserving `vm_fast_native.rs`'s no-user-JS-reentry invariant).
- [x] Focused unit tests and Test262 `built-ins/RegExp/prototype/test/` cases pass.

## Verification

```sh
cargo test -p qjs-runtime regexp
./scripts/test262-subset.sh --filter test/built-ins/RegExp/prototype/test/
./scripts/check.sh
```
