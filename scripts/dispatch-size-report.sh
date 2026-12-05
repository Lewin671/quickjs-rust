#!/usr/bin/env bash
# Report the code size of the RegCode dispatch function and its call helpers in
# a release binary, so the dispatch-size budget can be checked mechanically
# instead of by hand disassembly.
#
# The budget exists because `Vm::dispatch::<false>` is one function whose size
# decides whether hot paths stay inline: past T077 stages measured wall-time
# regressions from register spills and loop-header misalignment once it grew.
# Stage 10 recorded it as the binding constraint on the whole execution core,
# so every stage needs this number.
#
# usage: scripts/dispatch-size-report.sh [<binary>]
#   <binary> defaults to target/release/qjs. Build it first, e.g.
#   `cargo build --release -p qjs-cli`.
#
# Sizes come from the gap to the next symbol in address order, which is how a
# function's extent is recovered from a stripped-of-sizes Mach-O symbol table.
# The last symbol in the table has no successor and is reported as unknown.
set -euo pipefail

BIN="${1:-target/release/qjs}"
BUDGET_DISPATCH="${DISPATCH_SIZE_BUDGET:-21504}"

[ -f "$BIN" ] || { echo "error: no binary at $BIN; build it first" >&2; exit 2; }

command -v nm >/dev/null || { echo "error: nm not found" >&2; exit 2; }

# `nm -n` sorts by address; the demangled name comes from rustfilt when
# available and from the mangled form otherwise, so the script still works on a
# bare toolchain.
if command -v rustfilt >/dev/null; then DEMANGLE=(rustfilt); else DEMANGLE=(cat); fi

nm -n "$BIN" 2>/dev/null \
  | awk '$2 ~ /^[tT]$/ { print $1, $3 }' \
  > /tmp/.dispatch-size-syms.$$

python3 -I - "$BIN" "$BUDGET_DISPATCH" /tmp/.dispatch-size-syms.$$ <<'PY'
import subprocess, sys, shutil

binary, budget, symfile = sys.argv[1], int(sys.argv[2]), sys.argv[3]

syms = []
with open(symfile) as fh:
    for line in fh:
        addr, _, name = line.strip().partition(" ")
        if not name:
            continue
        syms.append((int(addr, 16), name))
syms.sort()

# Size is the distance to the next text symbol. Equal addresses (aliases) are
# collapsed so an alias does not report size 0 for the real function.
sizes = {}
for i, (addr, name) in enumerate(syms):
    nxt = next((a for a, _ in syms[i + 1:] if a > addr), None)
    sizes[name] = None if nxt is None else nxt - addr

if shutil.which("rustfilt"):
    names = list(sizes)
    out = subprocess.run(["rustfilt"], input="\n".join(names),
                         capture_output=True, text=True).stdout.splitlines()
    pretty = dict(zip(names, out))
else:
    pretty = {n: n for n in sizes}

def find(pred):
    return sorted(((pretty[n], sizes[n]) for n in sizes if pred(pretty[n])),
                  key=lambda x: -(x[1] or 0))

import platform
arch = platform.machine()
print(f"binary: {binary}")
print(f"host arch: {arch}")
print(f"text symbols: {len(syms)}")
# The budget is an x86_64 number, measured on the project's x86_64 measurement
# host. arm64 encodes every instruction in 4 bytes and has no 10-byte immediate
# loads, so the same function is markedly smaller there and comparing it against
# the x86_64 budget would invent headroom that does not exist. On arm64 the
# useful reading is the delta between two revisions, not the absolute figure.
if arch not in ("x86_64", "amd64"):
    print(f"note: the {budget:,} B budget is defined on x86_64; on {arch} read")
    print("      the delta between revisions, not the margin shown below")
print()

# `Vm::dispatch` is generic over a `const SLOW: bool`, and v0 mangling encodes
# that argument in the symbol: `8dispatchKb0_` is `dispatch::<false>` (the fast
# path the budget governs) and `Kb1_` is `dispatch::<true>`. Matching the
# mangled const argument identifies them exactly, so this does not depend on
# which instantiation happens to be larger. A demangling filter would erase the
# distinction, so the raw symbol is matched before any demangling.
WANT = {"8dispatchKb0_": "Vm::dispatch::<false>  (budgeted fast path)",
        "8dispatchKb1_": "Vm::dispatch::<true>   (slow path)"}

found = {}
for name, size in sizes.items():
    for key, label in WANT.items():
        if key in name:
            found[label] = (name, size)

print("dispatch instantiations:")
status = 0
if not found:
    print("  error: no Vm::dispatch instantiation found in the symbol table;")
    print("         the binary may be stripped or the function renamed")
    status = 2
for label in WANT.values():
    if label not in found:
        continue
    name, size = found[label]
    s_txt = "unknown" if size is None else f"{size:,} B"
    tag = ""
    if size is not None and "false" in label and arch in ("x86_64", "amd64"):
        head = size - budget
        tag = (f"   OVER BUDGET by {head:,} B" if head > 0
               else f"   {-head:,} B below the {budget:,} B budget")
        if head > 0:
            status = 1
    print(f"  {s_txt:>12}  {label}{tag}")

helpers = find(lambda p: any(k in p for k in
               ("call_direct_leaf", "try_fast_call", "push_direct_leaf",
                "try_captured_cell_load", "try_binary_miss", "try_binary_slow")))
if helpers:
    print("\ncall / miss helpers:")
    total = 0
    for name, size in helpers:
        s = "unknown" if size is None else f"{size:,} B"
        total += size or 0
        print(f"  {s:>12}  {name}")
    print(f"  {total:>10,} B  total")

sys.exit(status)
PY
rc=$?
rm -f /tmp/.dispatch-size-syms.$$
exit $rc
