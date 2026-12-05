#!/usr/bin/env python3
"""Mechanical, auditable rewrite of direct `Value::<Variant>` sites to the
opaque `Value` facade (`Value::*` constructors, `ValueView`, `ValueOwned`).

Every transformation belongs to a named pattern in `PATTERN_INVENTORY` and is
counted per pattern so reviewers can audit and mutation-test every pattern.
"""

from __future__ import annotations

import argparse
import collections
import glob
import json
import os
import re
import sys
from typing import Dict, List, Optional, Sequence, Set, Tuple

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rust_lexer import (
    TUPLE_VARIANTS,
    UNARY_STAR_PREV,
    UNIT_VARIANTS,
    body_derefs_any,
    classify_pattern_shape,
    code_indices,
    collect_copy_prim_bindings,
    find_matching_delim,
    has_tok,
    is_value_variant_at,
    params_at,
    parse_fn_scopes,
    scrutinee_looks_borrowed,
    span_has_value_variant,
    split_top_level,
    strip_leading_amp,
    to_owned_expr,
    to_view_expr,
    to_wrapper_owned_expr,
    to_wrapper_view_expr,
    tokenize_rust,
    wrap_expr,
)

PATTERN_INVENTORY = {
    "P01_CTOR_UNIT": "Value::Undefined / Value::Null -> Value::undefined() / Value::null()",
    "P02_CTOR_TUPLE": "Value::<Variant>(...) / Value::<Variant> -> Value::<ctor>(...)",
    "P03_MATCHES_DIRECT": "matches!(expr, Value::...) -> matches!((expr).view(), crate::ValueView::...)",
    "P04_MATCHES_WRAPPER": "matches!(expr, Some/Ok(Value::...)) -> matches!((expr).as_ref().map(|v| v.view()), ...)",
    "P05_MATCHES_TUPLE": "matches!((e1, e2), (Value::..., ...)) -> matches!(((e1).view(), ...), ...)",
    "P06_LET_DIRECT_VIEW": "if/while/&&/let Value::... = borrowed -> crate::ValueView::... = (expr).view()",
    "P07_LET_DIRECT_OWNED": "if/while/&&/let Value::... = owned -> crate::ValueOwned::... = (expr).into_owned()",
    "P08_LET_WRAPPER_VIEW": "let Some/Ok(Value::...) = borrowed -> Some/Ok(crate::ValueView::...) = (expr).as_ref().map(|v| v.view())",
    "P09_LET_WRAPPER_OWNED": "let Some/Ok(Value::...) = owned -> Some/Ok(crate::ValueOwned::...) = (expr).map(Value::into_owned)",
    "P10_LET_TUPLE": "if/let (Value::..., ...) = (e1, e2) -> tuple element .view() / .into_owned()",
    "P11_LET_SLICE_NUMBER": "if let [Value::Number(x)] = slice -> if let [__qjs_v0] = slice && let Some(x) = __qjs_v0.as_number()",
    "P12_MATCH_DIRECT_VIEW": "match borrowed { Value::... => ... } -> match (expr).view() { crate::ValueView::... => ... }",
    "P13_MATCH_DIRECT_OWNED": "match owned { Value::... => ... } -> match (expr).into_owned() { crate::ValueOwned::... => ... }",
    "P14_MATCH_WRAPPER_VIEW": "match borrowed_opt_res { Some/Ok(Value::...) => ... } -> .as_ref().map(|v| v.view())",
    "P15_MATCH_WRAPPER_OWNED": "match owned_opt_res { Some/Ok(Value::...) => ... } -> .map(Value::into_owned)",
    "P16_MATCH_TUPLE": "match (e1, e2) { (Value::..., ...) => ... } -> tuple element .view() / .into_owned()",
    "P17_MUT_SLOT_WRITE": "Mutable slot overwrite / in-place string append -> overwrite_if_number / overwrite_if_boolean / as_js_string_mut",
}

SKIP_FILES = {
    "crates/qjs-runtime/src/value/mod.rs",
    "crates/qjs-runtime/src/value/access.rs",
}

# Explicit mode overrides `(rel_path, anchor_substring) -> mode` where local
# syntax alone cannot tell owned `Value` from `&Value` (cross-fn return types).
MODE_OVERRIDES: Dict[Tuple[str, str], str] = {}


class Rewriter:
    def __init__(self, rel_path: str, src: str, counts: collections.Counter) -> None:
        self.rel_path = rel_path
        self.src = src
        self.toks = tokenize_rust(src)
        self.cidx = code_indices(self.toks)
        self.fn_scopes = parse_fn_scopes(self.toks, self.cidx, src)
        self.counts = counts
        self.edits: List[Tuple[int, int, str]] = []
        self.handled_value_ci: Set[int] = set()
        self.strip_star_ci: Set[int] = set()
        self.strip_ref_ci: Set[int] = set()
        self.skip_ranges: List[Tuple[int, int]] = []
        self.active_copy_prims: List[Tuple[int, int, Set[str]]] = []

    def in_skipped(self, byte_pos: int) -> bool:
        return any(s <= byte_pos < e for s, e in self.skip_ranges)

    def add_edit(self, start: int, end: int, repl: str) -> None:
        self.edits.append((start, end, repl))

    def mark_strip_derefs(self, ci_a: int, ci_b: int, names: Set[str]) -> None:
        if not names:
            return
        self.active_copy_prims.append((self.toks[self.cidx[ci_a]].start, self.toks[self.cidx[min(ci_b, len(self.cidx) - 1)]].end, names))
        for ci in range(ci_a, ci_b - 1):
            if self.toks[self.cidx[ci]].text == "*":
                nxt = self.toks[self.cidx[ci + 1]]
                if nxt.kind == "IDENT" and nxt.text in names:
                    # Drop redundant `let x = *x;` (which becomes `let x = x;`)
                    if (
                        ci >= 3
                        and ci + 2 < ci_b
                        and self.toks[self.cidx[ci - 3]].text == "let"
                        and self.toks[self.cidx[ci - 2]].text == nxt.text
                        and self.toks[self.cidx[ci - 1]].text == "="
                        and self.toks[self.cidx[ci + 2]].text == ";"
                    ):
                        s = self.toks[self.cidx[ci - 3]].start
                        e = self.toks[self.cidx[ci + 2]].end
                        self.add_edit(s, e, "")
                        continue
                    prev_text = self.toks[self.cidx[ci - 1]].text if ci > 0 else "("
                    if prev_text in UNARY_STAR_PREV:
                        self.strip_star_ci.add(ci)

    def strip_active_derefs_in_text(self, text: str, byte_pos: int) -> str:
        active: Set[str] = set()
        for s, e, names in self.active_copy_prims:
            if s <= byte_pos <= e:
                active |= names
        for name in active:
            text = re.sub(rf"\*{re.escape(name)}\b", name, text)
        return text

    def rewrite_pattern_variants(self, pat_a: int, pat_b: int, target_enum: str, strip_ref: bool = False) -> None:
        for ci in range(pat_a, pat_b):
            if is_value_variant_at(self.toks, self.cidx, ci) is not None:
                self.handled_value_ci.add(ci)
                val_tok = self.toks[self.cidx[ci]]
                if ci >= 2 and self.toks[self.cidx[ci - 1]].text == "::" and self.toks[self.cidx[ci - 2]].text == "crate":
                    repl = target_enum.removeprefix("crate::")
                else:
                    repl = target_enum
                self.add_edit(val_tok.start, val_tok.end, repl)
            elif strip_ref and self.toks[self.cidx[ci]].text == "ref":
                self.strip_ref_ci.add(ci)

    def check_override(self, snippet: str) -> Optional[str]:
        for (path, anchor), mode in MODE_OVERRIDES.items():
            if path == self.rel_path and anchor in snippet:
                return mode
        return None

    def run(self) -> str:
        n = len(self.cidx)
        for ci in range(n):
            t = self.toks[self.cidx[ci]]
            if self.in_skipped(t.start):
                continue
            if t.kind == "IDENT" and t.text == "matches" and ci + 2 < n:
                if self.toks[self.cidx[ci + 1]].text == "!" and self.toks[self.cidx[ci + 2]].text == "(":
                    close_ci = find_matching_delim(self.toks, self.cidx, ci + 2, "(", ")")
                    self.handle_matches_macro(ci + 2, close_ci)
            elif t.kind == "IDENT" and t.text == "match":
                self.handle_match_expr(ci)
            elif t.kind == "IDENT" and t.text == "let":
                self.handle_let_pat(ci)

        for sci in sorted(self.strip_star_ci):
            tok = self.toks[self.cidx[sci]]
            if not self.in_skipped(tok.start):
                self.add_edit(tok.start, tok.end, "")

        for rci in sorted(self.strip_ref_ci):
            tok = self.toks[self.cidx[rci]]
            if not self.in_skipped(tok.start):
                end = tok.end + (1 if tok.end < len(self.src) and self.src[tok.end] == " " else 0)
                self.add_edit(tok.start, end, "")

        for ci in range(n):
            if ci in self.handled_value_ci:
                continue
            v = is_value_variant_at(self.toks, self.cidx, ci)
            if v is None:
                continue
            v_tok = self.toks[self.cidx[ci + 2]]
            if self.in_skipped(v_tok.start):
                continue
            if v in UNIT_VARIANTS:
                self.add_edit(v_tok.start, v_tok.end, f"{UNIT_VARIANTS[v]}()")
                self.counts["P01_CTOR_UNIT"] += 1
            else:
                self.add_edit(v_tok.start, v_tok.end, TUPLE_VARIANTS[v])
                self.counts["P02_CTOR_TUPLE"] += 1

        return self.apply_edits()

    def handle_matches_macro(self, open_ci: int, close_ci: int) -> None:
        parts = split_top_level(self.toks, self.cidx, open_ci + 1, close_ci, ",")
        if len(parts) < 2:
            return
        expr_a, expr_b = parts[0]
        pat_a, pat_b = parts[1][0], close_ci
        if pat_b > pat_a and self.toks[self.cidx[pat_b - 1]].text == ",":
            pat_b -= 1
        guard_ci = None
        depth = 0
        for ci in range(pat_a, pat_b):
            tt = self.toks[self.cidx[ci]].text
            if tt in ("(", "[", "{"):
                depth += 1
            elif tt in (")", "]", "}"):
                depth -= 1
            elif depth == 0 and tt == "if":
                guard_ci = ci
                break
        pat_only_b = guard_ci if guard_ci is not None else pat_b
        shape, wrapper, tuple_mask = classify_pattern_shape(self.toks, self.cidx, pat_a, pat_only_b)
        if shape == "none":
            return

        expr_start = self.toks[self.cidx[expr_a]].start
        expr_end = self.toks[self.cidx[expr_b - 1]].end
        expr_text = self.src[expr_start:expr_end]

        if shape == "direct":
            self.add_edit(expr_start, expr_end, to_view_expr(expr_text))
            self.rewrite_pattern_variants(pat_a, pat_only_b, "crate::ValueView", strip_ref=True)
            self.counts["P03_MATCHES_DIRECT"] += 1
        elif shape == "wrapper" and wrapper is not None:
            self.add_edit(expr_start, expr_end, to_wrapper_view_expr(expr_text))
            self.rewrite_pattern_variants(pat_a, pat_only_b, "crate::ValueView", strip_ref=True)
            self.counts["P04_MATCHES_WRAPPER"] += 1
        elif shape == "tuple" and tuple_mask is not None:
            if self.rewrite_tuple_scrutinee(expr_a, expr_b, tuple_mask, ["view"] * len(tuple_mask)):
                self.rewrite_pattern_variants(pat_a, pat_only_b, "crate::ValueView", strip_ref=True)
                self.counts["P05_MATCHES_TUPLE"] += 1
            else:
                return
        else:
            return

        if guard_ci is not None:
            self.mark_strip_derefs(guard_ci + 1, pat_b, collect_copy_prim_bindings(self.toks, self.cidx, pat_a, pat_only_b))

    def rewrite_tuple_scrutinee(self, expr_a: int, expr_b: int, mask: List[bool], modes: List[str]) -> bool:
        if self.toks[self.cidx[expr_a]].text != "(" or self.toks[self.cidx[expr_b - 1]].text != ")":
            return False
        if find_matching_delim(self.toks, self.cidx, expr_a, "(", ")") != expr_b - 1:
            return False
        elems = [(a, b) for (a, b) in split_top_level(self.toks, self.cidx, expr_a + 1, expr_b - 1, ",") if a < b]
        if len(elems) != len(mask):
            return False
        for idx, (ea, eb) in enumerate(elems):
            if not mask[idx]:
                continue
            s, e = self.toks[self.cidx[ea]].start, self.toks[self.cidx[eb - 1]].end
            txt = self.src[s:e]
            fn = {
                "view": to_view_expr,
                "owned": to_owned_expr,
                "wrapper_view": to_wrapper_view_expr,
                "wrapper_owned": to_wrapper_owned_expr,
            }.get(modes[idx])
            if fn:
                self.add_edit(s, e, fn(txt))
        return True

    def try_handle_mut_slot_let(
        self, let_ci: int, pat_a: int, pat_b: int, expr_a: int, expr_b: int, is_cond_let: bool, body_open_ci: Optional[int], body_close_ci: Optional[int]
    ) -> bool:
        pat_txt = self.src[self.toks[self.cidx[pat_a]].start : self.toks[self.cidx[pat_b - 1]].end].strip()
        expr_txt = self.src[self.toks[self.cidx[expr_a]].start : self.toks[self.cidx[expr_b - 1]].end].strip()

        m_str = re.fullmatch(r"Value::String\((\w+)\)", pat_txt)
        if m_str and "_mut(" in expr_txt:
            for ci in range(pat_a, pat_b):
                if is_value_variant_at(self.toks, self.cidx, ci) is not None:
                    self.handled_value_ci.add(ci)
            # If `let Value::String(x) = expr else { return None; };`, use `?` to keep clippy clean.
            if not is_cond_let and expr_b + 1 < len(self.cidx) and self.toks[self.cidx[expr_b]].text == "else" and self.toks[self.cidx[expr_b + 1]].text == "{":
                ec = find_matching_delim(self.toks, self.cidx, expr_b + 1, "{", "}")
                ebody = " ".join(self.toks[self.cidx[k]].text for k in range(expr_b + 2, ec))
                if ebody == "return None ;":
                    end_pos = self.toks[self.cidx[ec]].end
                    self.add_edit(self.toks[self.cidx[pat_a]].start, end_pos, f"{m_str.group(1)} = ({expr_txt}).as_js_string_mut()?")
                    self.counts["P17_MUT_SLOT_WRITE"] += 1
                    return True
            self.add_edit(self.toks[self.cidx[pat_a]].start, self.toks[self.cidx[pat_b - 1]].end, f"Some({m_str.group(1)})")
            self.add_edit(self.toks[self.cidx[expr_a]].start, self.toks[self.cidx[expr_b - 1]].end, f"({expr_txt}).as_js_string_mut()")
            self.counts["P17_MUT_SLOT_WRITE"] += 1
            return True

        m_opt_str = re.fullmatch(r"Some\(Value::String\((\w+)\)\)", pat_txt)
        if m_opt_str and "_mut(" in expr_txt:
            for ci in range(pat_a, pat_b):
                if is_value_variant_at(self.toks, self.cidx, ci) is not None:
                    self.handled_value_ci.add(ci)
            self.add_edit(self.toks[self.cidx[pat_a]].start, self.toks[self.cidx[pat_b - 1]].end, f"Some({m_opt_str.group(1)})")
            self.add_edit(self.toks[self.cidx[expr_a]].start, self.toks[self.cidx[expr_b - 1]].end, f"({expr_txt}).and_then(Value::as_js_string_mut)")
            self.counts["P17_MUT_SLOT_WRITE"] += 1
            return True

        if not is_cond_let or body_open_ci is None or body_close_ci is None:
            return False
        body_inner = self.src[self.toks[self.cidx[body_open_ci]].end : self.toks[self.cidx[body_close_ci]].start]

        m_prim = re.fullmatch(r"Value::(Number|Boolean)\((\w+)\)", pat_txt)
        if m_prim:
            kind, name = m_prim.group(1), m_prim.group(2)
            assign_m = re.match(rf"\s*\*{re.escape(name)}\s*=\s*([^;]+);(.*)\Z", body_inner, re.DOTALL)
            if assign_m:
                start_b = self.toks[self.cidx[let_ci]].start
                end_b = self.toks[self.cidx[body_close_ci]].end
                rhs_expr = self.strip_active_derefs_in_text(assign_m.group(1).strip(), start_b)
                rest = self.strip_active_derefs_in_text(assign_m.group(2), start_b)
                method = "overwrite_if_number" if kind == "Number" else "overwrite_if_boolean"
                tgt, _ = strip_leading_amp(expr_txt)
                self.skip_ranges.append((start_b, end_b))
                for ci in range(pat_a, pat_b):
                    if is_value_variant_at(self.toks, self.cidx, ci) is not None:
                        self.handled_value_ci.add(ci)
                self.add_edit(start_b, end_b, f"{wrap_expr(tgt)}.{method}({rhs_expr}) {{{rest}}}")
                self.counts["P17_MUT_SLOT_WRITE"] += 1
                return True

        m_pair = re.fullmatch(r"\(\s*Value::Number\((\w+)\)\s*,\s*Value::Number\((\w+)\)\s*\)", pat_txt)
        if m_pair:
            dst_name, src_name = m_pair.group(1), m_pair.group(2)
            assign_m = re.match(rf"\s*\*{re.escape(dst_name)}\s*=\s*\*?{re.escape(src_name)}\s*;(.*)\Z", body_inner, re.DOTALL)
            if assign_m and self.toks[self.cidx[expr_a]].text == "(":
                elems = [(a, b) for (a, b) in split_top_level(self.toks, self.cidx, expr_a + 1, expr_b - 1, ",") if a < b]
                if len(elems) == 2:
                    t_txt = self.src[self.toks[self.cidx[elems[0][0]]].start : self.toks[self.cidx[elems[0][1] - 1]].end].strip()
                    v_txt = self.src[self.toks[self.cidx[elems[1][0]]].start : self.toks[self.cidx[elems[1][1] - 1]].end].strip()
                    t_inner = strip_leading_amp(t_txt)[0].lstrip("*").strip()
                    v_inner = strip_leading_amp(v_txt)[0]
                    start_b = self.toks[self.cidx[let_ci]].start
                    end_b = self.toks[self.cidx[body_close_ci]].end
                    self.skip_ranges.append((start_b, end_b))
                    for ci in range(pat_a, pat_b):
                        if is_value_variant_at(self.toks, self.cidx, ci) is not None:
                            self.handled_value_ci.add(ci)
                    self.add_edit(
                        start_b,
                        end_b,
                        f"let Some({src_name}) = {wrap_expr(v_inner)}.as_number() && {wrap_expr(t_inner)}.overwrite_if_number({src_name}) {{{assign_m.group(1)}}}",
                    )
                    self.counts["P17_MUT_SLOT_WRITE"] += 1
                    return True
        return False

    def handle_let_pat(self, let_ci: int) -> None:
        n = len(self.cidx)
        depth, eq_ci = 0, None
        for ci in range(let_ci + 1, n):
            tt = self.toks[self.cidx[ci]].text
            if tt in ("(", "[", "{"):
                depth += 1
            elif tt in (")", "]", "}"):
                if depth == 0:
                    return
                depth -= 1
            elif depth == 0 and tt == "=":
                eq_ci = ci
                break
            elif depth == 0 and tt == ";":
                return
        if eq_ci is None:
            return
        pat_a, pat_b = let_ci + 1, eq_ci
        shape, wrapper, tuple_mask = classify_pattern_shape(self.toks, self.cidx, pat_a, pat_b)
        if shape == "none":
            return

        prev_text = self.toks[self.cidx[let_ci - 1]].text if let_ci > 0 else ""
        is_cond_let = prev_text in ("if", "while", "&&")
        expr_a, expr_b, depth = eq_ci + 1, None, 0
        for ci in range(expr_a, n):
            tt = self.toks[self.cidx[ci]].text
            if tt in ("(", "["):
                depth += 1
            elif tt in (")", "]"):
                if depth == 0:
                    return
                depth -= 1
            elif tt == "{":
                if depth == 0 and is_cond_let:
                    expr_b = ci
                    break
                depth += 1
            elif tt == "}":
                depth -= 1
            elif depth == 0 and is_cond_let and tt == "&&":
                expr_b = ci
                break
            elif depth == 0 and not is_cond_let and tt in ("else", ";"):
                expr_b = ci
                break
        if expr_b is None or expr_b <= expr_a:
            return

        body_open_ci = body_close_ci = None
        body_a = body_b = expr_b
        if is_cond_let:
            b_depth = 0
            for ci in range(expr_b, n):
                tt = self.toks[self.cidx[ci]].text
                if tt in ("(", "["):
                    b_depth += 1
                elif tt in (")", "]"):
                    b_depth -= 1
                elif tt == "{" and b_depth == 0:
                    body_open_ci = ci
                    body_close_ci = find_matching_delim(self.toks, self.cidx, ci, "{", "}")
                    body_a, body_b = expr_b, body_close_ci
                    break
        else:
            b_depth = 0
            for ci in range(expr_b, n):
                tt = self.toks[self.cidx[ci]].text
                if tt == "{":
                    b_depth += 1
                elif tt == "}":
                    if b_depth == 0:
                        body_a, body_b = expr_b, ci
                        break
                    b_depth -= 1

        if self.try_handle_mut_slot_let(let_ci, pat_a, pat_b, expr_a, expr_b, is_cond_let, body_open_ci, body_close_ci):
            return

        expr_start, expr_end = self.toks[self.cidx[expr_a]].start, self.toks[self.cidx[expr_b - 1]].end
        expr_text = self.src[expr_start:expr_end]
        borrowed, owned = params_at(self.fn_scopes, expr_start)
        prim_names = collect_copy_prim_bindings(self.toks, self.cidx, pat_a, pat_b)
        derefs_prim = body_derefs_any(self.toks, self.cidx, body_a, body_b, prim_names)
        override = self.check_override(self.src[self.toks[self.cidx[let_ci]].start : expr_end])

        if shape == "slice_num":
            name = next(iter(prim_names))
            for ci in range(pat_a, pat_b):
                if is_value_variant_at(self.toks, self.cidx, ci) is not None:
                    self.handled_value_ci.add(ci)
            self.add_edit(self.toks[self.cidx[pat_a]].start, self.toks[self.cidx[pat_b - 1]].end, "[__qjs_v0]")
            self.add_edit(expr_end, expr_end, f" && let Some({name}) = __qjs_v0.as_number()")
            self.mark_strip_derefs(body_a, body_b, prim_names)
            self.counts["P11_LET_SLICE_NUMBER"] += 1
            return

        if shape == "direct":
            use_view = (override == "view") if override else (
                derefs_prim or scrutinee_looks_borrowed(expr_text, borrowed, owned) or has_tok(self.toks, self.cidx, pat_a, pat_b, "ref")
            )
            if use_view:
                self.add_edit(expr_start, expr_end, to_view_expr(expr_text))
                self.rewrite_pattern_variants(pat_a, pat_b, "crate::ValueView", strip_ref=True)
                self.mark_strip_derefs(body_a, body_b, prim_names)
                self.counts["P06_LET_DIRECT_VIEW"] += 1
            else:
                self.add_edit(expr_start, expr_end, to_owned_expr(expr_text))
                self.rewrite_pattern_variants(pat_a, pat_b, "crate::ValueOwned")
                self.counts["P07_LET_DIRECT_OWNED"] += 1
            return

        if shape == "wrapper" and wrapper is not None:
            use_view = (override == "view") if override else (
                derefs_prim or scrutinee_looks_borrowed(expr_text, borrowed, owned) or has_tok(self.toks, self.cidx, pat_a, pat_b, "ref")
            )
            if use_view:
                self.add_edit(expr_start, expr_end, to_wrapper_view_expr(expr_text))
                self.rewrite_pattern_variants(pat_a, pat_b, "crate::ValueView", strip_ref=True)
                self.mark_strip_derefs(body_a, body_b, prim_names)
                self.counts["P08_LET_WRAPPER_VIEW"] += 1
            else:
                self.add_edit(expr_start, expr_end, to_wrapper_owned_expr(expr_text))
                self.rewrite_pattern_variants(pat_a, pat_b, "crate::ValueOwned")
                self.counts["P09_LET_WRAPPER_OWNED"] += 1
            return

        if shape == "tuple" and tuple_mask is not None:
            pat_elems = [(a, b) for (a, b) in split_top_level(self.toks, self.cidx, pat_a + 1, pat_b - 1, ",") if a < b]
            expr_elems = [(a, b) for (a, b) in split_top_level(self.toks, self.cidx, expr_a + 1, expr_b - 1, ",") if a < b]
            if len(pat_elems) != len(expr_elems):
                return
            modes: List[str] = []
            for idx, ((pa, pb), (ea, eb)) in enumerate(zip(pat_elems, expr_elems)):
                if not tuple_mask[idx]:
                    modes.append("none")
                    continue
                esub = self.src[self.toks[self.cidx[ea]].start : self.toks[self.cidx[eb - 1]].end]
                eshape, _, _ = classify_pattern_shape(self.toks, self.cidx, pa, pb)
                ep = collect_copy_prim_bindings(self.toks, self.cidx, pa, pb)
                use_v = (override == "view") if override else (
                    body_derefs_any(self.toks, self.cidx, body_a, body_b, ep)
                    or scrutinee_looks_borrowed(esub, borrowed, owned)
                    or has_tok(self.toks, self.cidx, pa, pb, "ref")
                )
                modes.append(("wrapper_view" if use_v else "wrapper_owned") if eshape == "wrapper" else ("view" if use_v else "owned"))
            if self.rewrite_tuple_scrutinee(expr_a, expr_b, tuple_mask, modes):
                for idx, (pa, pb) in enumerate(pat_elems):
                    if not tuple_mask[idx]:
                        continue
                    is_v = modes[idx] in ("view", "wrapper_view")
                    self.rewrite_pattern_variants(pa, pb, "crate::ValueView" if is_v else "crate::ValueOwned", strip_ref=is_v)
                    if is_v:
                        self.mark_strip_derefs(body_a, body_b, collect_copy_prim_bindings(self.toks, self.cidx, pa, pb))
                self.counts["P10_LET_TUPLE"] += 1

    def parse_match_arms(self, open_ci: int, close_ci: int) -> List[Tuple[int, int, Optional[int], int, int]]:
        arms, ci = [], open_ci + 1
        while ci < close_ci:
            while ci < close_ci and self.toks[self.cidx[ci]].text == "#" and ci + 1 < close_ci and self.toks[self.cidx[ci + 1]].text == "[":
                ci = find_matching_delim(self.toks, self.cidx, ci + 1, "[", "]") + 1
            if ci >= close_ci:
                break
            pat_a, depth, guard_ci, arrow_ci = ci, 0, None, None
            while ci < close_ci:
                tt = self.toks[self.cidx[ci]].text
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
            if b_ci < close_ci and self.toks[self.cidx[b_ci]].text == "{":
                b_ci = find_matching_delim(self.toks, self.cidx, b_ci, "{", "}") + 1
                body_b = b_ci
                ci = b_ci + 1 if b_ci < close_ci and self.toks[self.cidx[b_ci]].text == "," else b_ci
            else:
                while b_ci < close_ci:
                    tt = self.toks[self.cidx[b_ci]].text
                    if tt in ("(", "[", "{"):
                        depth += 1
                    elif tt in (")", "]", "}"):
                        depth -= 1
                    elif depth == 0 and tt == ",":
                        break
                    b_ci += 1
                body_b = b_ci
                ci = b_ci + 1 if b_ci < close_ci and self.toks[self.cidx[b_ci]].text == "," else b_ci
            arms.append((pat_a, pat_b, guard_ci, body_a, body_b))
        return arms

    def fix_view_catchall_arm(self, expr_text: str, pa: int, pb: int, ba: int, bb: int) -> None:
        if pb - pa != 1:
            return
        tok = self.toks[self.cidx[pa]]
        if tok.kind != "IDENT" or tok.text == "_":
            return
        name = tok.text
        simple_scrut, _ = strip_leading_amp(expr_text)
        is_simple_ident = bool(re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_]*", simple_scrut))
        replaced_with_scrut = False
        kept_binding = False
        for ci in range(ba, bb):
            t = self.toks[self.cidx[ci]]
            if t.kind == "IDENT" and t.text == name:
                if (
                    ci + 3 < bb
                    and self.toks[self.cidx[ci + 1]].text == "."
                    and self.toks[self.cidx[ci + 2]].text == "clone"
                    and self.toks[self.cidx[ci + 3]].text == "("
                ):
                    c_tok = self.toks[self.cidx[ci + 2]]
                    self.add_edit(c_tok.start, c_tok.end, "to_value")
                    kept_binding = True
                elif is_simple_ident and (ci + 1 >= bb or self.toks[self.cidx[ci + 1]].text != "."):
                    self.add_edit(t.start, t.end, simple_scrut)
                    replaced_with_scrut = True
                else:
                    kept_binding = True
        if replaced_with_scrut and not kept_binding:
            self.add_edit(tok.start, tok.end, "_")

    def handle_match_expr(self, match_ci: int) -> None:
        n, depth, open_ci = len(self.cidx), 0, None
        for ci in range(match_ci + 1, n):
            tt = self.toks[self.cidx[ci]].text
            if tt in ("(", "["):
                depth += 1
            elif tt in (")", "]"):
                depth -= 1
            elif tt == "{":
                if depth == 0:
                    open_ci = ci
                    break
                depth += 1
            elif tt == "}":
                depth -= 1
        if open_ci is None or open_ci == match_ci + 1:
            return
        close_ci = find_matching_delim(self.toks, self.cidx, open_ci, "{", "}")
        arms = self.parse_match_arms(open_ci, close_ci)
        if not arms or not any(span_has_value_variant(self.toks, self.cidx, pa, pb) for pa, pb, _, _, _ in arms):
            return

        shapes, wrappers, tuple_mask = set(), set(), None
        for pa, pb, _, _, _ in arms:
            sh, wr, tm = classify_pattern_shape(self.toks, self.cidx, pa, pb)
            if sh != "none":
                shapes.add(sh)
                if wr:
                    wrappers.add(wr)
                if tm is not None:
                    tuple_mask = list(tm) if tuple_mask is None else [a or b for a, b in zip(tuple_mask, tm)]

        expr_a, expr_b = match_ci + 1, open_ci
        expr_start, expr_end = self.toks[self.cidx[expr_a]].start, self.toks[self.cidx[expr_b - 1]].end
        expr_text = self.src[expr_start:expr_end]
        borrowed, owned = params_at(self.fn_scopes, expr_start)
        override = self.check_override(self.src[self.toks[self.cidx[match_ci]].start : min(len(self.src), self.toks[self.cidx[open_ci]].end + 60)])
        any_deref = any(
            body_derefs_any(self.toks, self.cidx, (gci + 1 if gci is not None else ba), bb, collect_copy_prim_bindings(self.toks, self.cidx, pa, pb))
            for pa, pb, gci, ba, bb in arms
        )

        if shapes == {"direct"}:
            has_at = any(has_tok(self.toks, self.cidx, pa, pb, "@") for pa, pb, _, _, _ in arms)
            has_ref = any(has_tok(self.toks, self.cidx, pa, pb, "ref") for pa, pb, _, _, _ in arms)
            use_view = (override == "view") if override else ((any_deref or scrutinee_looks_borrowed(expr_text, borrowed, owned) or has_ref) and not has_at)
            if use_view:
                self.add_edit(expr_start, expr_end, to_view_expr(expr_text))
                for pa, pb, gci, ba, bb in arms:
                    self.rewrite_pattern_variants(pa, pb, "crate::ValueView", strip_ref=True)
                    pnames = collect_copy_prim_bindings(self.toks, self.cidx, pa, pb)
                    if gci is not None:
                        self.mark_strip_derefs(gci + 1, ba - 1, pnames)
                    self.mark_strip_derefs(ba, bb, pnames)
                    self.fix_view_catchall_arm(expr_text, pa, pb, ba, bb)
                self.counts["P12_MATCH_DIRECT_VIEW"] += 1
            else:
                self.add_edit(expr_start, expr_end, to_owned_expr(expr_text))
                for pa, pb, _, _, _ in arms:
                    self.rewrite_pattern_variants(pa, pb, "crate::ValueOwned")
                self.counts["P13_MATCH_DIRECT_OWNED"] += 1
            return

        if shapes == {"wrapper"} and len(wrappers) == 1:
            has_at = any(has_tok(self.toks, self.cidx, pa, pb, "@") for pa, pb, _, _, _ in arms)
            has_ref = any(has_tok(self.toks, self.cidx, pa, pb, "ref") for pa, pb, _, _, _ in arms)
            use_view = (override == "view") if override else ((any_deref or scrutinee_looks_borrowed(expr_text, borrowed, owned) or has_ref) and not has_at)
            if use_view:
                self.add_edit(expr_start, expr_end, to_wrapper_view_expr(expr_text))
                for pa, pb, gci, ba, bb in arms:
                    self.rewrite_pattern_variants(pa, pb, "crate::ValueView", strip_ref=True)
                    pnames = collect_copy_prim_bindings(self.toks, self.cidx, pa, pb)
                    if gci is not None:
                        self.mark_strip_derefs(gci + 1, ba - 1, pnames)
                    self.mark_strip_derefs(ba, bb, pnames)
                self.counts["P14_MATCH_WRAPPER_VIEW"] += 1
            else:
                self.add_edit(expr_start, expr_end, to_wrapper_owned_expr(expr_text))
                for pa, pb, _, _, _ in arms:
                    self.rewrite_pattern_variants(pa, pb, "crate::ValueOwned")
                self.counts["P15_MATCH_WRAPPER_OWNED"] += 1
            return

        if shapes == {"tuple"} and tuple_mask is not None:
            if self.toks[self.cidx[expr_a]].text != "(" or self.toks[self.cidx[expr_b - 1]].text != ")":
                return
            expr_elems = [(a, b) for (a, b) in split_top_level(self.toks, self.cidx, expr_a + 1, expr_b - 1, ",") if a < b]
            if len(expr_elems) != len(tuple_mask):
                return
            slot_wrapper, slot_ref, slot_deref = [False] * len(tuple_mask), [False] * len(tuple_mask), [False] * len(tuple_mask)
            for pa, pb, gci, ba, bb in arms:
                for ba_br, bb_br in split_top_level(self.toks, self.cidx, pa, pb, "|"):
                    if ba_br < bb_br and self.toks[self.cidx[ba_br]].text == "(" and find_matching_delim(self.toks, self.cidx, ba_br, "(", ")") == bb_br - 1:
                        pe = [(a, b) for (a, b) in split_top_level(self.toks, self.cidx, ba_br + 1, bb_br - 1, ",") if a < b]
                        if len(pe) == len(tuple_mask):
                            for idx, (ea, eb) in enumerate(pe):
                                if classify_pattern_shape(self.toks, self.cidx, ea, eb)[0] == "wrapper":
                                    slot_wrapper[idx] = True
                                if has_tok(self.toks, self.cidx, ea, eb, "ref"):
                                    slot_ref[idx] = True
                                if body_derefs_any(self.toks, self.cidx, (gci + 1 if gci is not None else ba), bb, collect_copy_prim_bindings(self.toks, self.cidx, ea, eb)):
                                    slot_deref[idx] = True
            modes = []
            for idx, (ea, eb) in enumerate(expr_elems):
                if not tuple_mask[idx]:
                    modes.append("none")
                    continue
                esub = self.src[self.toks[self.cidx[ea]].start : self.toks[self.cidx[eb - 1]].end]
                use_v = (override == "view") if override else (slot_deref[idx] or scrutinee_looks_borrowed(esub, borrowed, owned) or slot_ref[idx])
                modes.append(("wrapper_view" if use_v else "wrapper_owned") if slot_wrapper[idx] else ("view" if use_v else "owned"))
            if self.rewrite_tuple_scrutinee(expr_a, expr_b, tuple_mask, modes):
                for pa, pb, gci, ba, bb in arms:
                    for ba_br, bb_br in split_top_level(self.toks, self.cidx, pa, pb, "|"):
                        if ba_br < bb_br and self.toks[self.cidx[ba_br]].text == "(" and find_matching_delim(self.toks, self.cidx, ba_br, "(", ")") == bb_br - 1:
                            pe = [(a, b) for (a, b) in split_top_level(self.toks, self.cidx, ba_br + 1, bb_br - 1, ",") if a < b]
                            if len(pe) == len(tuple_mask):
                                for idx, (ea, eb) in enumerate(pe):
                                    if not tuple_mask[idx]:
                                        continue
                                    is_v = modes[idx] in ("view", "wrapper_view")
                                    self.rewrite_pattern_variants(ea, eb, "crate::ValueView" if is_v else "crate::ValueOwned", strip_ref=is_v)
                                    if is_v:
                                        pnames = collect_copy_prim_bindings(self.toks, self.cidx, ea, eb)
                                        if gci is not None:
                                            self.mark_strip_derefs(gci + 1, ba - 1, pnames)
                                        self.mark_strip_derefs(ba, bb, pnames)
                self.counts["P16_MATCH_TUPLE"] += 1

    def apply_edits(self) -> str:
        if not self.edits:
            return self.src
        out, cursor = [], 0
        for start, end, repl in sorted(set(self.edits), key=lambda e: (e[0], e[1])):
            if start < cursor:
                raise RuntimeError(f"Overlapping edit in {self.rel_path}: ({start}, {end}, {repl!r}) vs cursor {cursor}")
            out.append(self.src[cursor:start])
            out.append(repl)
            cursor = end
        out.append(self.src[cursor:])
        return "".join(out)


def expand_paths(paths: Sequence[str]) -> List[str]:
    result: List[str] = []
    for p in paths:
        if os.path.isdir(p):
            for root, _, files in os.walk(p):
                for fn in sorted(files):
                    if fn.endswith(".rs"):
                        result.append(os.path.join(root, fn))
        elif os.path.isfile(p):
            result.append(p)
        else:
            result.extend(sorted(glob.glob(p, recursive=True)))
    norm, seen = [], set()
    for f in result:
        rel = os.path.relpath(f, ".").replace("\\", "/")
        if rel not in seen and rel not in SKIP_FILES:
            seen.add(rel)
            norm.append(rel)
    return sorted(norm)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("paths", nargs="+", help="Files or directories to rewrite")
    ap.add_argument("--dry-run", action="store_true", help="Do not modify files")
    ap.add_argument("--json-report", help="Write per-pattern counts JSON to path")
    args = ap.parse_args()

    files = expand_paths(args.paths)
    counts: collections.Counter = collections.Counter()
    changed_files = 0
    for rel in files:
        with open(rel, "r", encoding="utf-8") as fh:
            src = fh.read()
        new_src = Rewriter(rel, src, counts).run()
        if new_src != src:
            changed_files += 1
            if not args.dry_run:
                with open(rel, "w", encoding="utf-8") as fh:
                    fh.write(new_src)

    print(f"Processed {len(files)} files, modified {changed_files} files.")
    print(f"Total pattern applications: {sum(counts.values())}")
    for pid, desc in PATTERN_INVENTORY.items():
        print(f"  {pid:24s}: {counts[pid]:6d}  ({desc})")
    if args.json_report:
        with open(args.json_report, "w", encoding="utf-8") as fh:
            json.dump({"files": len(files), "modified": changed_files, "counts": dict(counts)}, fh, indent=2)
    return 0


if __name__ == "__main__":
    sys.exit(main())
