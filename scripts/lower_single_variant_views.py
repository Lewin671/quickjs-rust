#!/usr/bin/env python3
"""Lower single-variant `ValueView` / `ValueOwned` checks to direct single-tag
accessors (`as_number`, `as_object`, `is_undefined`, `into_function`, etc.) so
hot VM/runtime paths never construct a 12-variant `ValueView` enum just to test
one tag.
"""

from __future__ import annotations

import os
import re
import sys

VIEW_ACCESSORS = {
    "Number": "as_number",
    "Boolean": "as_boolean",
    "String": "as_js_string",
    "Object": "as_object",
    "Array": "as_array",
    "Function": "as_function",
    "Map": "as_map",
    "Set": "as_set",
    "Proxy": "as_proxy",
    "BigInt": "as_bigint",
}

OWNED_ACCESSORS = {
    "Number": "as_number",
    "Boolean": "as_boolean",
    "String": "into_string",
    "Object": "into_object",
    "Array": "into_array",
    "Function": "into_function",
    "Map": "into_map",
    "Set": "into_set",
    "Proxy": "into_proxy",
    "BigInt": "into_bigint",
}

PRED_MAP = {
    "Undefined": "is_undefined",
    "Null": "is_null",
    "Number(_)": "is_number",
    "Boolean(_)": "is_boolean",
    "String(_)": "is_string",
    "BigInt(_)": "is_bigint",
}


def transform(src: str) -> tuple[str, int]:
    count = 0

    # 1. `matches!(expr.view(), crate::ValueView::Null | crate::ValueView::Undefined)` (or reversed)
    def repl_nullish(m: re.Match) -> str:
        nonlocal count
        count += 1
        return f"{m.group(1)}.is_nullish()"

    src = re.sub(
        r"matches!\(\s*([^,\n]+?)\.view\(\)\s*,\s*(?:crate::ValueView::Null\s*\|\s*crate::ValueView::Undefined|crate::ValueView::Undefined\s*\|\s*crate::ValueView::Null)\s*,?\s*\)",
        repl_nullish,
        src,
    )

    # 2. `matches!(expr.view(), crate::ValueView::<Pred>)` (no `if` guard)
    for pat_tail, method in PRED_MAP.items():
        rx = re.compile(
            rf"matches!\(\s*([^,\n]+?)\.view\(\)\s*,\s*crate::ValueView::{re.escape(pat_tail)}\s*,?\s*\)"
        )
        src, n = rx.subn(rf"\1.{method}()", src)
        count += n

    # 3. `let crate::ValueView::<Var>(ident) = <expr>.view()` -> `let Some(ident) = <expr>.<as_var>()` (multi-line aware)
    for var, method in VIEW_ACCESSORS.items():
        rx = re.compile(
            rf"\blet\s+crate::ValueView::{var}\((\w+)\)\s*=\s*([^;{{]+?)\.view\(\)"
        )
        src, n = rx.subn(rf"let Some(\1) = \2.{method}()", src)
        count += n

    # 4. `let crate::ValueOwned::<Var>(ident) = <expr>.into_owned()` -> `let Some(ident) = <expr>.<into_var>()`
    for var, method in OWNED_ACCESSORS.items():
        rx = re.compile(
            rf"\blet\s+crate::ValueOwned::{var}\((\w+)\)\s*=\s*([^;{{]+?)\.into_owned\(\)"
        )
        src, n = rx.subn(rf"let Some(\1) = \2.{method}()", src)
        count += n

    # 5. Pair of numbers:
    rx_pair = re.compile(
        r"\blet\s*\(\s*crate::ValueView::Number\((\w+)\)\s*,\s*crate::ValueView::Number\((\w+)\)\s*,?\s*\)\s*=\s*\(\s*([^,;]+?)\.view\(\)\s*,\s*([^;]+?)\.view\(\)\s*,?\s*\)"
    )
    src, n = rx_pair.subn(r"let (Some(\1), Some(\2)) = (\3.as_number(), \4.as_number())", src)
    count += n

    # 6. `(crate::ValueView::Number(l), Some(crate::ValueView::Number(r)))`
    rx_pair_opt = re.compile(
        r"\blet\s*\(\s*crate::ValueView::Number\((\w+)\)\s*,\s*Some\(crate::ValueView::Number\((\w+)\)\)\s*,?\s*\)\s*=\s*\(\s*([^,;]+?)\.view\(\)\s*,\s*([^,;]+?)\.as_ref\(\)\.map\(\|v\|\s*v\.view\(\)\)\s*,?\s*\)"
    )
    src, n = rx_pair_opt.subn(
        r"let (Some(\1), Some(\2)) = (\3.as_number(), \4.and_then(crate::Value::as_number))",
        src,
    )
    count += n

    # 7. `let Some(crate::ValueView::<Var>(ident)) = <expr>.as_ref().map(|v| v.view())`
    for var, method in VIEW_ACCESSORS.items():
        rx = re.compile(
            rf"\blet\s+Some\(crate::ValueView::{var}\((\w+)\)\)\s*=\s*([^;{{]+?)\.as_ref\(\)\.map\(\|v\|\s*v\.view\(\)\)"
        )
        src, n = rx.subn(rf"let Some(\1) = \2.and_then(crate::Value::{method})", src)
        count += n

    # 8. Collapse `let Some(ident) = <expr> else { return None; };` -> `let ident = <expr>?;`
    # so lowering single-variant `let ... else` checks stays clippy::question_mark clean.
    rx_qmark = re.compile(
        r"\blet\s+Some\((\w+)\)\s*=\s*([^;]+?)\s+else\s*\{\s*return\s+None;\s*\};"
    )
    src, n = rx_qmark.subn(r"let \1 = \2?;", src)
    count += n

    return src, count


def main() -> int:
    total = 0
    changed = 0
    for root_path in sys.argv[1:]:
        paths = []
        if os.path.isdir(root_path):
            for r, _, fs in os.walk(root_path):
                for fn in sorted(fs):
                    if fn.endswith(".rs"):
                        paths.append(os.path.join(r, fn))
        else:
            paths.append(root_path)
        for p in paths:
            if p.endswith(("value/mod.rs", "value/access.rs")):
                continue
            orig = open(p, encoding="utf-8").read()
            new, n = transform(orig)
            if new != orig:
                open(p, "w", encoding="utf-8").write(new)
                changed += 1
                total += n
    print(f"Lowered {total} single-variant view/owned checks across {changed} files.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
