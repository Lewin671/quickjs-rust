# T082 gap 3: the iteration protocol

Owned by [T082](../../T082-structural-ng-gap.md), measured by the lead on
2026-12-11 at the Stage 19 head (`f3ffb695`). Every number is local `arm64`
directional, `/usr/bin/time -l` retired instructions, never an acceptance
gate. Scope: Stage `Iter`.

## Per-element cost, inside a function

480,000 element steps, a 512-element array unless stated, instructions per
element:

| construct | NG | rust | ratio |
|---|---:|---:|---:|
| `for (var k = 0; k < a.length; k++)` | `405` | `455` | `1.13x` |
| `for (var v of a)` | `429` | `7,454` | **`17.37x`** |
| `for (let v of a)` | `458` | `8,002` | `17.47x` |
| `for (const v of a)` | `458` | `8,016` | `17.49x` |
| `for (const v of set)` | `325` | `5,896` | `18.14x` |
| `[...a]` spread | `361` | `6,617` | `18.32x` |
| `for (const c of string)` | `1,099` | `5,996` | `5.46x` |
| `for (const v of generator())` | `1,296` | `10,053` | `7.76x` |

## What the controls establish

- **Not lexical binding.** `var`, `let` and `const` differ by `8%`, so the
  per-iteration scope accounts for `~550` of the `~7,500`, not the rest. The
  indexed-loop row is the second control: without the iterator protocol we are
  at parity.
- **Per step, not per iterator.** Per-element cost barely moves with array
  length: `8,874` at `len=8`, `8,073` at `len=64`, `8,021` at `len=512`, with
  `60,000`, `7,500` and `938` iterators created respectively.
- **No fast path per kind.** Our absolute cost is nearly flat across sources
  (`5,900`-`8,000`) while NG's varies `325`-`1,296`. A custom object iterator
  is only `1.53x` precisely because NG has no fast path there either.
- **Measured at top level the numbers are contaminated.** The same four
  programs at script top level read `4.99x`-`11.28x` because the top-level
  `var` penalty adds to them; all rows above are inside a function.

## Mechanism

`RegOp::IteratorStep` is handled in `bytecode/vm/rare_ops.rs:141` and listed
in `bytecode/vm/unchecked/mod.rs:116`, so **every element of every `for-of`
exits the inner dispatch loop**. The step itself runs the fully generic
protocol (`iterator/protocol.rs:24`): a generic `call_function` for `next`
with a freshly heap-allocated `Vec` of arguments, then a **string-keyed**
`property_value(result, "done")` lookup, per element.

A `sample` profile of the array `for-of` loop confirms the exit directly:
`4003` of `4010` samples sit in `Vm::dispatch::<false>`, the **outer** bounce
loop, and `6` in `run_frame_dispatch::<false>`, the inner loop where ordinary
work runs. For this construct the inner loop is effectively unused.

## Reach

`for-of`, spread, array and object destructuring from iterables,
`Array.from`, `yield*`, and `Map`/`Set` iteration -- most of how modern
JavaScript loops. `0/86` portfolio cases exercise it hot, which is why
eighteen stages of this campaign never saw it.
