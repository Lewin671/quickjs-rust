# quickjs-rust

[![CI](https://github.com/Lewin671/quickjs-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/Lewin671/quickjs-rust/actions/workflows/ci.yml)
[![Test262 Coverage](https://github.com/Lewin671/quickjs-rust/actions/workflows/test262-coverage.yml/badge.svg)](https://github.com/Lewin671/quickjs-rust/actions/workflows/test262-coverage.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-stable-orange.svg)](rust-toolchain.toml)

**A Rust-native ECMAScript engine and embeddable bytecode runtime, faster than
QuickJS-NG on Kraken, JetStream and SunSpider.**

`quickjs-rust` is a Rust implementation of the ECMAScript language runtime. It
includes a span-preserving lexer and parser, bytecode compiler, virtual machine,
module linker, standard-library builtins, and a command-line host for local
execution.

The current normative target is ECMA-262 16th edition, June 2025
(ECMAScript 2025 / ES2025), corresponding to the `tc39/ecma262@es2025`
specification tag. TC39 living-draft features are tracked separately from the
default conformance baseline. Test262 does not publish edition-specific stable
tags; this repository therefore pins a concrete Test262 commit and evaluates it
against the ES2025 target and a pinned
[QuickJS-NG](https://github.com/quickjs-ng/quickjs) comparison baseline.

## ECMAScript Conformance

Conformance is tracked with pinned Test262 inputs and differential checks
against QuickJS-NG. CI runs Rust checks, QuickJS-NG comparison smoke tests,
curated Test262 subsets, and a sharded full Test262 coverage workflow.

Full-scan snapshots are recorded under
[`docs/conformance/burndown.jsonl`](docs/conformance/burndown.jsonl), including
the current pass counts and comparison details.

Active work is focused on production engineering, performance, broader
specification coverage, Temporal, and TC39 draft features beyond ES2025.

## Performance

`quickjs-rust` outruns QuickJS-NG across the classic JavaScript benchmark suites:

| Suite | Speedup vs. QuickJS-NG |
|---|---:|
| Kraken 1.1 | **1.74x faster** (14 / 14 tests) |
| JetStream 3 (JavaScript subset) | **1.48x faster** (5 / 5 tests) |
| SunSpider 1.0 | **1.32x faster** |
| Interpreter microbenchmarks | **1.84x faster** |

Highlights: JSON parsing **4.3x**, JSON serialization **3.5x**, object
allocation **4.4x** and string-heavy workloads up to **2.9x** faster. Real npm
libraries such as `diff`, `papaparse` and `big.js` run about **1.4x** faster.

Speedups are geometric means of wall time on x86_64; see
[`docs/performance-results.md`](docs/performance-results.md) for methodology.

## Runtime Surface

The runtime supports:

- Script and module execution, including dynamic `import()` and top-level
  `await`.
- Lexical bindings, closures, classes, private names, generators, async
  functions, promises, regular expressions, destructuring, and Annex B behavior.
- Typed arrays, ArrayBuffer and SharedArrayBuffer behavior, and Atomics.
- Core standard-library objects including `Object`, `Function`, `Array`,
  `Map`, `Set`, `WeakMap`, `WeakSet`, `String`, `Number`, `BigInt`, `Math`,
  `JSON`, `Date`, `RegExp`, `Promise`, `Reflect`, `Proxy`, symbols, iterator
  helpers, and resource-management builtins.
- Structured lexer, parser, compile, and runtime errors. Tokens and syntax
  nodes preserve byte-offset spans for diagnostics.

## Getting Started

Prebuilt `qjs-rust` CLI binaries are attached to
[GitHub Releases](https://github.com/Lewin671/quickjs-rust/releases) for
macOS and Linux on x86_64 and arm64. Install the latest release with:

```sh
curl -fsSL https://raw.githubusercontent.com/Lewin671/quickjs-rust/main/install.sh | sh
```

Run the installer again to update an existing installation; use
`sh -s -- --help` for version and destination options.

Then run:

```sh
qjs-rust --version
qjs-rust --raw -e 'JSON.stringify([1, 2, 3].toReversed())'
# [3,2,1]
qjs-rust
```

For source builds, install Rust with [`rustup`](https://rustup.rs), then:

```sh
git clone https://github.com/Lewin671/quickjs-rust.git
cd quickjs-rust
./scripts/bootstrap.sh   # fetches the pinned Test262 and QuickJS-NG submodules
```

Use the CLI for scripts, modules, or direct evaluation:
```sh
cargo run -p qjs-cli -- --raw -e 'JSON.stringify([1, 2, 3].toReversed())'
# [3,2,1]
cargo run -p qjs-cli -- --help
cargo run -p qjs-cli -- --interactive
cargo run -p qjs-cli -- --module path/to/module.mjs
cargo run -p qjs-cli -- path/to/script.js
```

Build the optimized standalone CLI:

```sh
cargo build --locked --release -p qjs-cli --features agents
```

Release builds use fat LTO, 16 codegen units and `panic=abort`, with the
target-default CPU. Rust panics end the process; JS exceptions retain normal
engine handling. Embedding applications choose their own Cargo profiles.

The runtime crate exposes persistent `Runtime`/`Realm` handles and `eval`:

```rust
use qjs_runtime::{Runtime, Value};

fn main() -> Result<(), qjs_runtime::RuntimeError> {
    let runtime = Runtime::new();
    runtime.main_realm().eval("let x = 20;")?;
    assert_eq!(runtime.main_realm().eval("x + 22")?, Value::Number(42.0));
    Ok(())
}
```

## Development

Run the standard local verification gate before submitting changes:

```sh
./scripts/check.sh
```

Additional harness commands are available for targeted conformance work:

```sh
./scripts/compare-qjs.sh                 # differential fixtures vs. pinned QuickJS-NG
./scripts/find-qjsng-gaps.sh             # discover comparison gaps against QuickJS-NG
./scripts/test262-subset.sh              # curated, deterministic Test262-derived cases
./scripts/test262-burndown.sh --help     # record full-scan conformance trend entries
```

See [`scripts/README.md`](scripts/README.md) for the full catalog and
[`docs/harness.md`](docs/harness.md) for harness flags and behavior.

For deeper context, see [`docs/architecture.md`](docs/architecture.md) for the
runtime architecture.

## License

This project is licensed under the [MIT license](LICENSE).
