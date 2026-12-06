#!/usr/bin/env python3
"""Deterministic differential RegExp fuzzer: quickjs-rust vs Node/V8 or QuickJS-NG.

Generates seeded RegExp patterns x multiple inputs x flag combinations covering
literals, anchors, word boundaries, character classes (ranges, negated,
shorthands, Unicode \\p/\\P properties), capturing/non-capturing/named groups
with quantifiers at depth 0, alternations, greedy/lazy/counted quantifiers,
positive/negative lookahead and lookbehind, numeric and named backreferences,
and case-folding / surrogate edge cases (ſ, K, ß, σ/ς/Σ, ǅ, astral chars, and
lone surrogates).

Runs both engines in batched JS scripts across `exec`, `test`, `Symbol.match`,
`Symbol.replace`, `Symbol.split`, and `Symbol.search`, comparing match arrays,
captures, `groups`, `indices` + `indices.groups`, final `lastIndex`, and thrown
error class.
"""

from __future__ import annotations

import argparse
import json
import random
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_NG = ROOT / "third_party/quickjs-ng/build/qjs"
DEFAULT_RUST = ROOT / "target/release/qjs"

NON_ASCII_CHARS = [
    "\u00e9",  # é
    "\u00c9",  # É
    "\u00df",  # ß
    "\u1e9e",  # ẞ
    "\u0130",  # İ
    "\u0131",  # ı
    "\u017f",  # ſ (Latin small letter long s -> folds to s/S in u/v)
    "\u212a",  # K (Kelvin sign -> folds to k/K in u/v)
    "\u01c4",  # Ǆ
    "\u01c5",  # ǅ (Titlecase Lt)
    "\u01c6",  # ǆ
    "\u03a3",  # Σ
    "\u03c2",  # ς
    "\u03c3",  # σ
    "\U0001f600",  # 😀 (astral)
    "\U00010400",  # 𐐀 (Deseret capital)
    "\U00010428",  # 𐐨 (Deseret small)
    "\u2028",  # LINE SEPARATOR
    "\u2029",  # PARAGRAPH SEPARATOR
]
LONE_SURROGATES = ["\ud800", "\ud83d", "\udc00", "\ude00"]
SHORTHANDS = [r"\d", r"\D", r"\w", r"\W", r"\s", r"\S", "."]
ASSERTIONS = ["^", "$", r"\b", r"\B"]
PROPS = [
    r"\p{Lu}",
    r"\P{Lu}",
    r"\p{Ll}",
    r"\P{Ll}",
    r"\p{Lt}",
    r"\P{Lt}",
    r"\p{Lowercase}",
    r"\P{Lowercase}",
    r"\p{ASCII}",
    r"\P{ASCII}",
    r"\p{Letter}",
    r"\P{Letter}",
    r"\p{Number}",
    r"\P{Number}",
    r"\p{Script=Greek}",
    r"\P{Script=Greek}",
]
FLAG_SETS = [
    "",
    "i",
    "m",
    "s",
    "g",
    "y",
    "d",
    "u",
    "gi",
    "gm",
    "gs",
    "gy",
    "gd",
    "iu",
    "gu",
    "giu",
    "gdsu",
    "gimy",
]
FLAG_SETS_WITH_V = FLAG_SETS + ["v", "dv", "iv", "gv", "giv", "gdv", "gdsv"]
DEPTH0_GROUP_QUANTS = ["", "", "?", "*", "+", "*?", "+?", "{0,2}", "{1,3}", "{2}", "{2,}", "{0,2}?"]


def escape_lit(ch: str) -> str:
    if ch in r"\^$.*+?()[]{}|/":
        return "\\" + ch
    if ch == "\n":
        return r"\n"
    if ch == "\r":
        return r"\r"
    if ch == "\t":
        return r"\t"
    return ch


def gen_class(rng: random.Random, unicode_mode: bool, v_mode: bool) -> str:
    neg = "^" if rng.random() < 0.4 else ""
    parts = []
    n = rng.randint(1, 3)
    for _ in range(n):
        kind = rng.randrange(5)
        if kind == 0:
            ch = rng.choice(["a", "b", "c", "k", "s", "A", "K", "S", "x", "0", "9", "_", " "])
            parts.append(ch)
        elif kind == 1:
            lo, hi = rng.choice(
                [("a", "f"), ("a", "z"), ("A", "F"), ("A", "Z"), ("0", "5"), ("0", "9")]
            )
            parts.append(f"{lo}-{hi}")
        elif kind == 2:
            parts.append(rng.choice([r"\d", r"\w", r"\s", r"\D", r"\S"]))
        elif kind == 3 and unicode_mode:
            parts.append(rng.choice(PROPS))
        else:
            parts.append(
                rng.choice([r"\x41", r"\u0062", r"\n", r"\t"]) if not v_mode else r"\x41"
            )
    return f"[{neg}{''.join(parts)}]"


class PatternGen:
    def __init__(self, rng: random.Random, unicode_mode: bool, v_mode: bool):
        self.rng = rng
        self.unicode_mode = unicode_mode
        self.v_mode = v_mode
        self.captures = 0
        self.named: list[str] = []

    def quant(self, allow_lazy: bool = True) -> str:
        r = self.rng.random()
        if r < 0.55:
            return ""
        q = self.rng.choice(["?", "*", "+", "{0,2}", "{1,3}", "{2}", "{1,}", "{0,1}"])
        if allow_lazy and self.rng.random() < 0.35:
            q += "?"
        return q

    def gen_disj(self, depth: int, in_lookbehind: bool = False) -> str:
        n_alts = 1 if self.rng.random() < 0.65 else self.rng.randint(2, 3)
        return "|".join(self.gen_seq(depth, in_lookbehind) for _ in range(n_alts))

    def gen_seq(self, depth: int, in_lookbehind: bool = False) -> str:
        n_terms = self.rng.randint(1, 4 if depth == 0 else 3)
        return "".join(self.gen_term(depth, in_lookbehind) for _ in range(n_terms))

    def gen_term(self, depth: int, in_lookbehind: bool = False) -> str:
        # Pick atom kind
        max_choice = 9 if depth < 2 else 5
        kind = self.rng.randrange(max_choice)
        if kind == 0:
            ch = self.rng.choice(
                ["a", "b", "c", "k", "s", "A", "K", "S", "x", "0", "1", " ", "\n"]
            )
            return escape_lit(ch) + self.quant()
        if kind == 1:
            lit = "".join(
                self.rng.choice(["a", "b", "c", "k", "s", "1"])
                for _ in range(self.rng.randint(2, 3))
            )
            return lit
        if kind == 2:
            return self.rng.choice(SHORTHANDS) + self.quant()
        if kind == 3:
            return gen_class(self.rng, self.unicode_mode, self.v_mode) + self.quant()
        if kind == 4:
            if self.unicode_mode and self.rng.random() < 0.55:
                return self.rng.choice(PROPS) + self.quant()
            return self.rng.choice(ASSERTIONS)
        if kind == 5:
            # Non-capturing group (quantified at depth 0; unquantified deeper to avoid blowup)
            body = self.gen_disj(depth + 1, in_lookbehind)
            q = "" if depth >= 1 else self.rng.choice(DEPTH0_GROUP_QUANTS)
            return f"(?:{body}){q}"
        if kind == 6:
            # Capturing or named capturing group (quantified at depth 0)
            if self.rng.random() < 0.35 and len(self.named) < 3:
                name = f"g{len(self.named)}"
                self.named.append(name)
                self.captures += 1
                body = self.gen_disj(depth + 1, in_lookbehind)
                q = "" if depth >= 1 else self.rng.choice(DEPTH0_GROUP_QUANTS)
                return f"(?<{name}>{body}){q}"
            self.captures += 1
            body = self.gen_disj(depth + 1, in_lookbehind)
            q = "" if depth >= 1 else self.rng.choice(DEPTH0_GROUP_QUANTS)
            return f"({body}){q}"
        if kind == 7:
            # Lookaround (positive/negative lookahead or lookbehind)
            neg = "!" if self.rng.random() < 0.5 else "="
            if not in_lookbehind and self.rng.random() < 0.4:
                body = self.gen_disj(depth + 1, in_lookbehind=True)
                return f"(?<{neg}{body})"
            body = self.gen_disj(depth + 1, in_lookbehind=False)
            return f"(?{neg}{body})"
        # kind == 8: backreference (only if capture exists and not inside lookbehind)
        if self.captures > 0 and not in_lookbehind:
            if self.named and self.rng.random() < 0.5:
                return f"\\k<{self.rng.choice(self.named)}>"
            return f"\\{self.rng.randint(1, self.captures)}"
        return self.rng.choice(["a", "b", "s", "k", r"\d"]) + self.quant()


def gen_input(rng: random.Random, unicode_mode: bool, variant: int) -> str:
    # Keep inputs compact (<= 14 code points) so quantified depth-0 groups stay fast.
    if variant == 0:
        alphabet = list("abcksABCKSxyz0129_ \n\r-")
        if unicode_mode or rng.random() < 0.35:
            alphabet.extend(NON_ASCII_CHARS)
        n = rng.randint(0, 14)
        return "".join(rng.choice(alphabet) for _ in range(n))
    if variant == 1:
        # Case-folding and Unicode property torture input
        alphabet = list("aAbBsSkK09 ") + NON_ASCII_CHARS
        n = rng.randint(1, 10)
        return "".join(rng.choice(alphabet) for _ in range(n))
    # Surrogates + mixed ASCII/non-ASCII
    alphabet = list("abksABKS1 ") + NON_ASCII_CHARS[:8] + LONE_SURROGATES
    n = rng.randint(0, 12)
    return "".join(rng.choice(alphabet) for _ in range(n))


JS_HARNESS = r'''
function serialize(val) {
  if (val === null) return null;
  if (val === undefined) return "__undef__";
  if (typeof val === "boolean" || typeof val === "number" || typeof val === "string") return val;
  if (Array.isArray(val)) {
    const out = { arr: val.map(serialize) };
    if ("index" in val) out.index = val.index;
    if ("input" in val) out.input = val.input;
    if ("groups" in val) out.groups = val.groups === undefined ? "__undef__" : serialize(val.groups);
    if ("indices" in val) out.indices = serialize(val.indices);
    return out;
  }
  const obj = {};
  for (const k of Object.keys(val).sort()) {
    obj[k] = serialize(val[k]);
  }
  return obj;
}

function advanceStringIndex(s, idx, unicode) {
  if (!unicode || idx + 1 >= s.length) return idx + 1;
  const first = s.charCodeAt(idx);
  if (first < 0xD800 || first > 0xDBFF) return idx + 1;
  const second = s.charCodeAt(idx + 1);
  if (second < 0xDC00 || second > 0xDFFF) return idx + 1;
  return idx + 2;
}

function runCase(c) {
  const [seed, pat, flags, input, startIdx] = c;
  let re;
  try {
    re = new RegExp(pat, flags);
  } catch (e) {
    return { seed, err: e.name };
  }
  const res = { seed };
  const fullUnicode = re.unicode || re.unicodeSets;
  // exec (up to 3 steps for g/y)
  re.lastIndex = startIdx;
  const execs = [];
  for (let i = 0; i < 3; i++) {
    const m = re.exec(input);
    execs.push([serialize(m), re.lastIndex]);
    if (m === null || (!re.global && !re.sticky)) break;
    if (m[0] === "") re.lastIndex = advanceStringIndex(input, re.lastIndex, fullUnicode);
  }
  res.execs = execs;
  // test
  re.lastIndex = startIdx;
  res.test = [re.test(input), re.lastIndex];
  // Symbol.match
  re.lastIndex = 0;
  res.match = serialize(input.match(re));
  // Symbol.search
  res.search = input.search(re);
  // Symbol.replace
  re.lastIndex = 0;
  res.replace = input.replace(re, "[$&|$1]");
  // Symbol.split (limit 4)
  re.lastIndex = 0;
  res.split = input.split(re, 4).map(serialize);
  return res;
}

for (const c of CASES) {
  print("@@RES@@" + JSON.stringify(runCase(c)));
}
'''


def run_batch(binary: Path, mode: str, cases: list) -> list[dict]:
    printer = "console.log" if mode == "node" else "print"
    # ensure_ascii=True keeps lone surrogates as valid \ud8xx JS escapes in UTF-8 files
    script = (
        f"const CASES = {json.dumps(cases, ensure_ascii=True)};\n"
        f"{JS_HARNESS.replace('print(', printer + '(')}\n"
    )
    with tempfile.NamedTemporaryFile("w", encoding="ascii", suffix=".js", delete=False) as tf:
        tf.write(script)
        tf_path = Path(tf.name)
    try:
        if mode == "ng":
            argv = [str(binary), "--script", str(tf_path)]
        elif mode == "node":
            argv = [str(binary), str(tf_path)]
        else:
            argv = [str(binary), "--raw", str(tf_path)]
        r = subprocess.run(argv, capture_output=True, text=True, timeout=120)
        if r.returncode != 0:
            raise RuntimeError(
                f"engine failed ({binary}): rc={r.returncode}\nstderr={r.stderr[:400]}"
            )
        return [
            json.loads(line[7:])
            for line in r.stdout.split("\n")
            if line.startswith("@@RES@@")
        ]
    finally:
        tf_path.unlink(missing_ok=True)


def utf16_valid_starts(s: str, unicode_mode: bool) -> list[int]:
    """Return valid UTF-16 code-unit start offsets (skipping trail surrogates of pairs in u/v)."""
    units: list[int] = []
    for ch in s:
        cp = ord(ch)
        if cp > 0xFFFF:
            cp -= 0x10000
            units.append(0xD800 + (cp >> 10))
            units.append(0xDC00 + (cp & 0x3FF))
        else:
            units.append(cp)
    starts = [0]
    for i in range(1, len(units) + 1):
        if (
            unicode_mode
            and i < len(units)
            and 0xD800 <= units[i - 1] <= 0xDBFF
            and 0xDC00 <= units[i] <= 0xDFFF
        ):
            continue
        starts.append(i)
    return starts


def resolve_reference(args: argparse.Namespace) -> tuple[str, Path]:
    if args.node_bin is not None:
        return "node", args.node_bin
    if args.ref == "ng":
        return "ng", args.ng_bin
    if args.ref == "node":
        node = shutil.which("node")
        if node is None:
            raise FileNotFoundError("node not found on PATH")
        return "node", Path(node)
    # auto: prefer node when available (covers /v and avoids NG capture-reset bugs)
    node = shutil.which("node")
    if node is not None:
        return "node", Path(node)
    return "ng", args.ng_bin


def main() -> int:
    ap = argparse.ArgumentParser(description="Differential RegExp fuzzer vs Node or QuickJS-NG")
    ap.add_argument("--seeds", type=int, default=8000, help="Number of seeded patterns")
    ap.add_argument("--inputs-per-seed", type=int, default=3, help="Inputs tested per pattern")
    ap.add_argument("--start-seed", type=int, default=1, help="First seed")
    ap.add_argument("--batch-size", type=int, default=300, help="Cases per engine invocation")
    ap.add_argument("--rust-bin", type=Path, default=DEFAULT_RUST)
    ap.add_argument("--ng-bin", type=Path, default=DEFAULT_NG)
    ap.add_argument("--node-bin", type=Path, default=None, help="Explicit Node binary path")
    ap.add_argument(
        "--ref",
        choices=("auto", "node", "ng"),
        default="auto",
        help="Reference engine (default: auto -> Node when on PATH, else QuickJS-NG)",
    )
    ap.add_argument("--max-diffs", type=int, default=40)
    args = ap.parse_args()

    if not args.rust_bin.is_file():
        print(f"error: rust binary not found: {args.rust_bin}", file=sys.stderr)
        return 2
    try:
        ref_mode, ref_bin = resolve_reference(args)
    except FileNotFoundError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    if not ref_bin.is_file():
        print(f"error: reference binary not found: {ref_bin}", file=sys.stderr)
        return 2

    flag_pool = FLAG_SETS_WITH_V if ref_mode == "node" else FLAG_SETS
    cases = []
    for seed in range(args.start_seed, args.start_seed + args.seeds):
        rng = random.Random(seed)
        flags = rng.choice(flag_pool)
        u_mode = ("u" in flags) or ("v" in flags)
        v_mode = "v" in flags
        pat = PatternGen(rng, u_mode, v_mode).gen_disj(0)
        for v in range(args.inputs_per_seed):
            inp = gen_input(rng, u_mode, v % 3)
            valid_starts = utf16_valid_starts(inp, u_mode)
            start_idx = 0 if rng.random() < 0.7 else rng.choice(valid_starts)
            cases.append([f"{seed}:{v}", pat, flags, inp, start_idx])

    diffs = 0
    checked = 0
    for i in range(0, len(cases), args.batch_size):
        batch = cases[i : i + args.batch_size]
        rust_out = run_batch(args.rust_bin, "rust", batch)
        ref_out = run_batch(ref_bin, ref_mode, batch)
        if len(rust_out) != len(batch) or len(ref_out) != len(batch):
            print(
                f"error: output count mismatch in batch {i}: rust={len(rust_out)} ref={len(ref_out)}",
                file=sys.stderr,
            )
            return 1
        for c, ro, no in zip(batch, rust_out, ref_out):
            checked += 1
            if ro != no:
                diffs += 1
                if diffs <= args.max_diffs:
                    print(f"DIFF seed={c[0]} /{c[1]}/{c[2]} input={c[3]!r} start={c[4]}")
                    print(f"  RUST: {json.dumps(ro, ensure_ascii=True)}")
                    print(f"  REF:  {json.dumps(no, ensure_ascii=True)}")
                if diffs >= args.max_diffs:
                    break
        if diffs >= args.max_diffs:
            break

    print(
        f"regexp_fuzz ({ref_mode}): seeds={args.seeds} cases={checked}/{len(cases)} diffs={diffs}"
    )
    return 0 if diffs == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
