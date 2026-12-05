"""Lightweight Rust tokenizer and token-stream helpers for mechanical source rewrites."""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import Dict, List, Optional, Set, Tuple

UNIT_VARIANTS = {
    "Undefined": "undefined",
    "Null": "null",
}

TUPLE_VARIANTS = {
    "Number": "number",
    "Boolean": "boolean",
    "String": "string",
    "Object": "object",
    "Array": "array",
    "Function": "function",
    "Map": "map",
    "Set": "set",
    "Proxy": "proxy",
    "BigInt": "bigint_ref",
}

ALL_VARIANTS = set(UNIT_VARIANTS) | set(TUPLE_VARIANTS)
COPY_PRIMITIVE_VARIANTS = {"Number", "Boolean"}

# Tokens that can precede a unary `*` (deref) rather than binary multiplication.
UNARY_STAR_PREV = {
    "(", "[", "{", ",", ";", ":", "=", "==", "!=", "<", "<=", ">", ">=",
    "+", "-", "*", "/", "%", "&", "&&", "|", "||", "^", "!", "=>", "..",
    "..=", "return", "if", "while", "match", "let", "in", "as", "else",
    "Some", "Ok", "Err",
}


@dataclass(frozen=True)
class Tok:
    kind: str  # IDENT, PUNCT, STRING, COMMENT, WS, NUM, CHAR
    text: str
    start: int
    end: int


def tokenize_rust(src: str) -> List[Tok]:
    """Tokenize Rust source preserving exact byte spans and trivia."""
    toks: List[Tok] = []
    n = len(src)
    i = 0
    while i < n:
        c = src[i]
        if c.isspace():
            j = i + 1
            while j < n and src[j].isspace():
                j += 1
            toks.append(Tok("WS", src[i:j], i, j))
            i = j
            continue
        if c == "/" and i + 1 < n and src[i + 1] == "/":
            j = src.find("\n", i + 2)
            j = n if j == -1 else j
            toks.append(Tok("COMMENT", src[i:j], i, j))
            i = j
            continue
        if c == "/" and i + 1 < n and src[i + 1] == "*":
            depth = 1
            j = i + 2
            while j < n and depth > 0:
                if src[j] == "/" and j + 1 < n and src[j + 1] == "*":
                    depth += 1
                    j += 2
                elif src[j] == "*" and j + 1 < n and src[j + 1] == "/":
                    depth -= 1
                    j += 2
                else:
                    j += 1
            toks.append(Tok("COMMENT", src[i:j], i, j))
            i = j
            continue
        if c in ("r", "b", "c"):
            m = re.match(r'(?:br|cr|r)(#*)"', src[i:])
            if m:
                hashes = m.group(1)
                start_q = i + len(m.group(0))
                end_seq = '"' + hashes
                end_pos = src.find(end_seq, start_q)
                j = n if end_pos == -1 else end_pos + len(end_seq)
                toks.append(Tok("STRING", src[i:j], i, j))
                i = j
                continue
        if c in ("b", "c") and i + 1 < n and src[i + 1] == '"':
            j = i + 2
            while j < n:
                if src[j] == "\\":
                    j += 2
                elif src[j] == '"':
                    j += 1
                    break
                else:
                    j += 1
            toks.append(Tok("STRING", src[i:j], i, j))
            i = j
            continue
        if c == '"':
            j = i + 1
            while j < n:
                if src[j] == "\\":
                    j += 2
                elif src[j] == '"':
                    j += 1
                    break
                else:
                    j += 1
            toks.append(Tok("STRING", src[i:j], i, j))
            i = j
            continue
        if c == "b" and i + 1 < n and src[i + 1] == "'":
            j = i + 2
            if j < n and src[j] == "\\":
                j += 2
                while j < n and src[j] != "'":
                    j += 1
            elif j < n:
                j += 1
            if j < n and src[j] == "'":
                j += 1
            toks.append(Tok("CHAR", src[i:j], i, j))
            i = j
            continue
        if c == "'":
            if i + 2 < n and src[i + 1] == "\\":
                j = i + 3
                while j < n and src[j] != "'":
                    j += 1
                if j < n:
                    j += 1
                toks.append(Tok("CHAR", src[i:j], i, j))
                i = j
                continue
            if i + 2 < n and src[i + 2] == "'" and src[i + 1] != "'":
                toks.append(Tok("CHAR", src[i : i + 3], i, i + 3))
                i += 3
                continue
            j = i + 1
            while j < n and (src[j].isalnum() or src[j] == "_"):
                j += 1
            toks.append(Tok("IDENT", src[i:j], i, j))
            i = j
            continue
        if c == "r" and i + 1 < n and src[i + 1] == "#":
            j = i + 2
            while j < n and (src[j].isalnum() or src[j] == "_"):
                j += 1
            toks.append(Tok("IDENT", src[i:j], i, j))
            i = j
            continue
        if c.isalpha() or c == "_":
            j = i + 1
            while j < n and (src[j].isalnum() or src[j] == "_"):
                j += 1
            toks.append(Tok("IDENT", src[i:j], i, j))
            i = j
            continue
        if c.isdigit():
            j = i + 1
            while j < n and (src[j].isalnum() or src[j] == "_"):
                j += 1
            toks.append(Tok("NUM", src[i:j], i, j))
            i = j
            continue
        if i + 2 < n and src[i : i + 3] in ("..=", "..."):
            toks.append(Tok("PUNCT", src[i : i + 3], i, i + 3))
            i += 3
            continue
        if i + 1 < n and src[i : i + 2] in (
            "::", "=>", "->", "&&", "||", "==", "!=", "<=", ">=", "..",
            "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<", ">>",
        ):
            toks.append(Tok("PUNCT", src[i : i + 2], i, i + 2))
            i += 2
            continue
        toks.append(Tok("PUNCT", c, i, i + 1))
        i += 1
    return toks


def code_indices(toks: List[Tok]) -> List[int]:
    return [idx for idx, t in enumerate(toks) if t.kind not in ("WS", "COMMENT")]


def find_matching_delim(
    toks: List[Tok], cidx: List[int], open_ci: int, open_ch: str, close_ch: str
) -> int:
    depth = 0
    for ci in range(open_ci, len(cidx)):
        t = toks[cidx[ci]].text
        if t == open_ch:
            depth += 1
        elif t == close_ch:
            depth -= 1
            if depth == 0:
                return ci
    raise ValueError(f"Unclosed {open_ch} at byte {toks[cidx[open_ci]].start}")


def is_value_variant_at(toks: List[Tok], cidx: List[int], ci: int) -> Optional[str]:
    if ci + 2 >= len(cidx):
        return None
    t0, t1, t2 = toks[cidx[ci]], toks[cidx[ci + 1]], toks[cidx[ci + 2]]
    if t0.kind == "IDENT" and t0.text == "Value" and t1.text == "::" and t2.kind == "IDENT" and t2.text in ALL_VARIANTS:
        return t2.text
    return None


def span_has_value_variant(toks: List[Tok], cidx: List[int], ci_a: int, ci_b: int) -> bool:
    return any(is_value_variant_at(toks, cidx, ci) is not None for ci in range(ci_a, ci_b))


def split_top_level(
    toks: List[Tok], cidx: List[int], ci_a: int, ci_b: int, sep: str
) -> List[Tuple[int, int]]:
    parts: List[Tuple[int, int]] = []
    depth = 0
    start = ci_a
    for ci in range(ci_a, ci_b):
        t = toks[cidx[ci]].text
        if t in ("(", "[", "{"):
            depth += 1
        elif t in (")", "]", "}"):
            depth -= 1
        elif depth == 0 and t == sep:
            parts.append((start, ci))
            start = ci + 1
    parts.append((start, ci_b))
    return parts


def parse_fn_scopes(toks: List[Tok], cidx: List[int], src: str) -> List[Tuple[int, int, Set[str], Set[str]]]:
    """Return `(body_start_byte, body_end_byte, borrowed_params, owned_params)` per `fn`."""
    scopes: List[Tuple[int, int, Set[str], Set[str]]] = []
    n = len(cidx)
    for ci in range(n):
        if toks[cidx[ci]].kind == "IDENT" and toks[cidx[ci]].text == "fn":
            # Find parameter list `(` and body `{`
            p_open = None
            for k in range(ci + 1, min(ci + 10, n)):
                tt = toks[cidx[k]].text
                if tt == "(":
                    p_open = k
                    break
                if tt in (";", "{"):
                    break
            if p_open is None:
                continue
            try:
                p_close = find_matching_delim(toks, cidx, p_open, "(", ")")
            except ValueError:
                continue
            body_open = None
            for k in range(p_close + 1, n):
                tt = toks[cidx[k]].text
                if tt == "{":
                    body_open = k
                    break
                if tt == ";":
                    break
            if body_open is None:
                continue
            try:
                body_close = find_matching_delim(toks, cidx, body_open, "{", "}")
            except ValueError:
                continue
            params_text = src[toks[cidx[p_open]].end : toks[cidx[p_close]].start]
            borrowed: Set[str] = set()
            owned: Set[str] = set()
            for m in re.finditer(r"\b([a-zA-Z_][a-zA-Z0-9_]*)\s*:\s*([^,\n]+)", params_text):
                name = m.group(1)
                ty = " ".join(m.group(2).split())
                if re.match(r"^&(?:'[a-z_]+\s+)?(?:mut\s+)?(?:crate::)?Value\b", ty):
                    borrowed.add(name)
                elif re.match(r"^Option<&(?:'[a-z_]+\s+)?(?:mut\s+)?(?:crate::)?Value\b", ty):
                    borrowed.add(name)
                elif re.match(r"^&(?:'[a-z_]+\s+)?Option<(?:crate::)?Value\b", ty):
                    borrowed.add(name)
                elif re.match(r"^(?:crate::)?Value\b", ty):
                    owned.add(name)
                elif re.match(r"^(?:Option|Result)<(?:crate::)?Value\b", ty):
                    owned.add(name)
            body_text = src[toks[cidx[body_open]].start : toks[cidx[body_close]].end]
            for m in re.finditer(r"\blet\s+(?:mut\s+)?([a-zA-Z_][a-zA-Z0-9_]*)\s*=\s*&", body_text):
                name = m.group(1)
                if name not in owned:
                    borrowed.add(name)
            for m in re.finditer(r"\blet\s+Some\(\s*([a-zA-Z_][a-zA-Z0-9_]*)\s*\)\s*=\s*[^;\n]*\.(?:get|get_mut|first|last|slot_value|slot_value_mut|data_value|data_value_mut|thrown_value|as_deref)\s*\(", body_text):
                name = m.group(1)
                if name not in owned:
                    borrowed.add(name)
            for m in re.finditer(r"\bfor\s+([a-zA-Z_][a-zA-Z0-9_]*)\s+in\s+(?:&|[a-zA-Z_][a-zA-Z0-9_.]*\.iter\s*\()", body_text):
                name = m.group(1)
                if name not in owned:
                    borrowed.add(name)
            scopes.append((toks[cidx[body_open]].start, toks[cidx[body_close]].end, borrowed, owned))
    return scopes


def params_at(scopes: List[Tuple[int, int, Set[str], Set[str]]], byte_pos: int) -> Tuple[Set[str], Set[str]]:
    """Return `(borrowed, owned)` for the innermost `fn` containing `byte_pos`."""
    best: Optional[Tuple[int, Set[str], Set[str]]] = None
    for s, e, b, o in scopes:
        if s <= byte_pos <= e:
            span = e - s
            if best is None or span < best[0]:
                best = (span, b, o)
    return (best[1], best[2]) if best is not None else (set(), set())


def classify_pattern_shape(
    toks: List[Tok], cidx: List[int], pat_a: int, pat_b: int
) -> Tuple[str, Optional[str], Optional[List[bool]]]:
    if not span_has_value_variant(toks, cidx, pat_a, pat_b):
        return ("none", None, None)
    branches = [(a, b) for (a, b) in split_top_level(toks, cidx, pat_a, pat_b, "|") if a < b]
    if len(branches) == 1:
        a, b = branches[0]
        if toks[cidx[a]].text == "[" and toks[cidx[b - 1]].text == "]":
            if (
                b - a >= 6
                and is_value_variant_at(toks, cidx, a + 1) == "Number"
                and toks[cidx[a + 4]].text == "("
                and toks[cidx[b - 2]].text == ")"
            ):
                return ("slice_num", None, None)

    has_tuple = False
    tuple_arity: Optional[int] = None
    tuple_mask: Optional[List[bool]] = None
    all_tuple_or_wild = True
    for a, b in branches:
        if toks[cidx[a]].text == "(" and toks[cidx[b - 1]].text == ")":
            if find_matching_delim(toks, cidx, a, "(", ")") == b - 1:
                elems = [(ea, eb) for (ea, eb) in split_top_level(toks, cidx, a + 1, b - 1, ",") if ea < eb]
                if len(elems) >= 2:
                    has_tuple = True
                    if tuple_arity is None:
                        tuple_arity = len(elems)
                        tuple_mask = [False] * len(elems)
                    if len(elems) == tuple_arity:
                        for idx, (ea, eb) in enumerate(elems):
                            if span_has_value_variant(toks, cidx, ea, eb):
                                tuple_mask[idx] = True
                        continue
        if b - a == 1 and toks[cidx[a]].text == "_":
            continue
        all_tuple_or_wild = False
    if has_tuple and all_tuple_or_wild and tuple_mask is not None:
        return ("tuple", None, tuple_mask)

    wrappers: Set[str] = set()
    for a, b in branches:
        if not span_has_value_variant(toks, cidx, a, b):
            continue
        t0 = toks[cidx[a]].text
        # Skip `ident @` prefix to check the real pattern head.
        head = a + 2 if (a + 1 < b and toks[cidx[a + 1]].text == "@") else a
        ht = toks[cidx[head]].text
        if ht == "(" and head + 1 < b:
            # Grouped OR pattern like `value @ (Value::Array(_) | ...)`
            inner_b = find_matching_delim(toks, cidx, head, "(", ")")
            inner_sh, _, _ = classify_pattern_shape(toks, cidx, head + 1, inner_b)
            if inner_sh == "direct":
                wrappers.add("DIRECT")
            else:
                return ("none", None, None)
        elif ht in ("Some", "Ok") and head + 1 < b and toks[cidx[head + 1]].text == "(":
            inner_b = find_matching_delim(toks, cidx, head + 1, "(", ")")
            inner_sh, _, _ = classify_pattern_shape(toks, cidx, head + 2, inner_b)
            if inner_sh == "direct":
                wrappers.add(ht)
            else:
                return ("none", None, None)
        elif is_value_variant_at(toks, cidx, head) is not None or (
            head + 2 < b and ht == "crate" and toks[cidx[head + 1]].text == "::" and is_value_variant_at(toks, cidx, head + 2) is not None
        ):
            wrappers.add("DIRECT")
        else:
            # Nested inside some other enum/struct (e.g. `BindingState::Initialized(Value::...)`)
            return ("none", None, None)
    if wrappers and wrappers <= {"Some"}:
        return ("wrapper", "Some", None)
    if wrappers and wrappers <= {"Ok"}:
        return ("wrapper", "Ok", None)
    if wrappers and wrappers <= {"DIRECT"}:
        return ("direct", None, None)
    return ("none", None, None)


def collect_copy_prim_bindings(toks: List[Tok], cidx: List[int], pat_a: int, pat_b: int) -> Set[str]:
    names: Set[str] = set()
    ci = pat_a
    while ci < pat_b:
        v = is_value_variant_at(toks, cidx, ci)
        if v in COPY_PRIMITIVE_VARIANTS and ci + 3 < pat_b and toks[cidx[ci + 3]].text == "(":
            close_ci = find_matching_delim(toks, cidx, ci + 3, "(", ")")
            inner = [toks[cidx[k]] for k in range(ci + 4, close_ci)]
            if len(inner) == 1 and inner[0].kind == "IDENT" and inner[0].text != "_":
                names.add(inner[0].text)
            elif len(inner) == 2 and inner[0].text in ("mut", "ref") and inner[1].kind == "IDENT":
                names.add(inner[1].text)
            ci = close_ci + 1
            continue
        ci += 1
    return names


def body_derefs_any(toks: List[Tok], cidx: List[int], ci_a: int, ci_b: int, names: Set[str]) -> bool:
    if not names:
        return False
    for ci in range(ci_a, ci_b - 1):
        if toks[cidx[ci]].text == "*":
            nxt = toks[cidx[ci + 1]]
            if nxt.kind == "IDENT" and nxt.text in names:
                prev_text = toks[cidx[ci - 1]].text if ci > 0 else "("
                if prev_text in UNARY_STAR_PREV:
                    return True
    return False


def pattern_binds_heap_var(toks: List[Tok], cidx: List[int], pat_a: int, pat_b: int) -> bool:
    """Return True iff the pattern binds a non-wildcard identifier for a heap Value variant."""
    ci = pat_a
    while ci < pat_b:
        v = is_value_variant_at(toks, cidx, ci)
        if v is not None and v not in COPY_PRIMITIVE_VARIANTS and v not in UNIT_VARIANTS:
            if ci + 3 < pat_b and toks[cidx[ci + 3]].text == "(":
                close_ci = find_matching_delim(toks, cidx, ci + 3, "(", ")")
                inner = [toks[cidx[k]] for k in range(ci + 4, close_ci)]
                if any(t.kind == "IDENT" and t.text not in ("_", "ref", "mut") for t in inner):
                    return True
                ci = close_ci + 1
                continue
        ci += 1
    return False


def scrutinee_looks_borrowed(expr_text: str, borrowed: Set[str], owned: Set[str]) -> bool:
    s = expr_text.strip()
    if s.startswith("&") or s.endswith("]"):
        return True
    if re.search(r"\.(first|last|as_deref|as_ref|peek|receiver|callee|thrown_value|slot_value_mut|data_value_mut|get|get_mut)\s*\([^()]*\)\??\s*$", s):
        return True
    if re.match(r"^[a-zA-Z_][a-zA-Z0-9_]*$", s):
        if s in borrowed:
            return True
        if s in owned:
            return False
    return False


def has_tok(toks: List[Tok], cidx: List[int], pat_a: int, pat_b: int, text: str) -> bool:
    return any(toks[cidx[ci]].text == text for ci in range(pat_a, pat_b))


def wrap_expr(expr: str) -> str:
    s = expr.strip()
    if re.match(r"^[a-zA-Z_][a-zA-Z0-9_]*(?:(?:\.[a-zA-Z_][a-zA-Z0-9_]*|\([^()]*\)|\[[^\[\]]*\]))*$", s):
        return s
    return f"({s})"


def strip_leading_amp(expr: str) -> Tuple[str, bool]:
    s = expr.strip()
    if s.startswith("&mut "):
        return s[5:].strip(), True
    if s.startswith("&") and not s.startswith("&&"):
        return s[1:].strip(), True
    return s, False


def find_owned_rebind_names(toks: List[Tok], cidx: List[int], pa: int, pb: int, wrapper: Optional[str]) -> List[Tuple[str, bool]]:
    """Return `[(ident_name, is_wrapper_value)]` for catch-all or `@`-bound vars
    in an owned `ValueOwned` match arm that must be converted back to `Value`."""
    res: List[Tuple[str, bool]] = []
    # Top-level catch-all `other` or `mut other`
    if pb - pa == 1 and toks[cidx[pa]].kind == "IDENT" and toks[cidx[pa]].text not in ("_", "None"):
        res.append((toks[cidx[pa]].text, wrapper is not None))
        return res
    if pb - pa == 2 and toks[cidx[pa]].text == "mut" and toks[cidx[pa + 1]].kind == "IDENT":
        res.append((toks[cidx[pa + 1]].text, wrapper is not None))
        return res
    # `Some(other)` / `Ok(other)` catch-all when wrapper is Some/Ok
    if wrapper and pb - pa == 4 and toks[cidx[pa]].text == wrapper and toks[cidx[pa + 1]].text == "(" and toks[cidx[pa + 3]].text == ")":
        t = toks[cidx[pa + 2]]
        if t.kind == "IDENT" and t.text != "_":
            res.append((t.text, False))
            return res
    # `@`-bindings: `name @ ...`
    for ci in range(pa + 1, pb):
        if toks[cidx[ci]].text == "@" and toks[cidx[ci - 1]].kind == "IDENT":
            res.append((toks[cidx[ci - 1]].text, False))
    return res


def parse_match_arms(
    toks: List[Tok], cidx: List[int], open_ci: int, close_ci: int
) -> List[Tuple[int, int, Optional[int], int, int]]:
    arms, ci = [], open_ci + 1
    while ci < close_ci:
        while ci < close_ci and toks[cidx[ci]].text == "#" and ci + 1 < close_ci and toks[cidx[ci + 1]].text == "[":
            ci = find_matching_delim(toks, cidx, ci + 1, "[", "]") + 1
        if ci >= close_ci:
            break
        pat_a, depth, guard_ci, arrow_ci = ci, 0, None, None
        while ci < close_ci:
            tt = toks[cidx[ci]].text
            if tt in ("(", "[", "{"):
                depth += 1
            elif tt in (")", "]", "}"):
                depth -= 1
            elif depth == 0 and tt == "if" and guard_ci is None:
                guard_ci = ci
            elif depth == 0 and tt == "=>":
                arrow_ci = ci
                break
            ci += 1
        if arrow_ci is None:
            break
        pat_b, body_a = (guard_ci if guard_ci is not None else arrow_ci), arrow_ci + 1
        b_ci, depth = body_a, 0
        if b_ci < close_ci and toks[cidx[b_ci]].text == "{":
            b_ci = find_matching_delim(toks, cidx, b_ci, "{", "}") + 1
            body_b = b_ci
            ci = b_ci + 1 if b_ci < close_ci and toks[cidx[b_ci]].text == "," else b_ci
        else:
            while b_ci < close_ci:
                tt = toks[cidx[b_ci]].text
                if tt in ("(", "[", "{"):
                    depth += 1
                elif tt in (")", "]", "}"):
                    depth -= 1
                elif depth == 0 and tt == ",":
                    break
                b_ci += 1
            body_b = b_ci
            ci = b_ci + 1 if b_ci < close_ci and toks[cidx[b_ci]].text == "," else b_ci
        arms.append((pat_a, pat_b, guard_ci, body_a, body_b))
    return arms


def expand_rust_paths(paths: List[str], skip_files: Set[str]) -> List[str]:
    import glob as _glob
    import os as _os

    result: List[str] = []
    for p in paths:
        if _os.path.isdir(p):
            for root, _, files in _os.walk(p):
                for fn in sorted(files):
                    if fn.endswith(".rs"):
                        result.append(_os.path.join(root, fn))
        elif _os.path.isfile(p):
            result.append(p)
        else:
            result.extend(sorted(_glob.glob(p, recursive=True)))
    norm, seen = [], set()
    for f in result:
        rel = _os.path.relpath(f, ".").replace("\\", "/")
        if rel not in seen and rel not in skip_files:
            seen.add(rel)
            norm.append(rel)
    return sorted(norm)
