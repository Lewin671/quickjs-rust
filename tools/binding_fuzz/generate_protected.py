#!/usr/bin/env python3
"""Seeded programs for protected regions and parameter prologues.

Nested try/catch/finally with every abrupt exit (throw, return, labelled
break/continue) crossing them, inside loops, switches, iterator loops and
destructuring, in plain, method, generator, async and closure bodies; and
default, destructured and rest parameters whose initializers read other
parameters, create closures, throw or use `arguments`. Unlike `generate.py`,
most bodies are free of direct eval and `with`, so the static paths run.
Every loop test burns shared fuel, so a finalizer that overrides an exit cannot
make a program run forever.
usage: python3 -m tools.binding_fuzz.generate_protected SEED > prog.js
"""
import json
import random
import sys

PRELUDE = r'''
var __fuel = 4000, __log = [];
function __s(v) {
  if (typeof v === 'string') return JSON.stringify(v);
  if (typeof v === 'function') return 'fn';
  if (v instanceof Error) return v.constructor.name;
  if (Array.isArray(v)) return '[' + v.map(__s).join(',') + ']';
  if (v && typeof v === 'object') return '{' + Object.keys(v).map(function (k) { return k + ':' + __s(v[k]); }).join(',') + '}';
  return String(v);
}
function t(x) { __log.push(__s(x)); if (__log.length > 400) __log.length = 400; return x; }
function boom(x) { t('!' + x); throw x; }
function more() { return --__fuel > 0; }
function it(n, tag, bad) {
  var i = 0;
  return { [Symbol.iterator]() { return this; },
    next() { t(tag + 'n' + i); if (bad === 1 && i === 1) throw tag + 'next'; return { value: i++, done: i > n }; },
    return(v) { t(tag + 'r'); if (bad === 2) throw tag + 'ret'; if (bad === 3) return 1; return {}; } };
}
function res(tag, bad) {
  function dispose() { t('~' + tag); if (bad) throw tag + 'x'; }
  return { [Symbol.dispose]: dispose, [Symbol.asyncDispose]: dispose };
}
var fs = [];
function run(label, f) {
  __log = []; var r;
  try { r = 'ok ' + __s(f()); } catch (e) { r = 'throws ' + __s(e); }
  print(label + ': ' + r + ' | ' + __log.join(' '));
  __log = [];
  var c = fs; fs = [];
  print(label + 'c: ' + c.slice(0, 40).map(function (g) { try { return __s(g()); } catch (e) { return 'T' + __s(e); } }).join(' '));
}
'''


class Scope:
    def __init__(self, kind, names, labels=(), loops=(), depth=0, breakable=False):
        self.kind, self.names, self.labels, self.loops = kind, names, labels, loops
        self.depth, self.breakable = depth, breakable

    def child(self, names=(), **changes):
        scope = Scope(self.kind, self.names + tuple(names), self.labels, self.loops,
                      self.depth + 1, self.breakable)
        for key, value in changes.items():
            setattr(scope, key, value)
        return scope


class ProtectedGen:
    def __init__(self, seed):
        self.r = random.Random(seed)
        self.n = 0

    def fresh(self, prefix):
        self.n += 1
        return f"{prefix}{self.n}"

    def chance(self, p):
        return self.r.random() < p

    # ---------------- expressions ----------------
    def expr(self, s, d=0):
        k = self.r.randrange(18 if d < 2 else 7)
        name = self.r.choice(s.names) if s.names else "0"
        if k < 2:
            return str(self.r.randrange(9))
        if k < 5:
            return name
        if k == 5:
            return json.dumps(self.r.choice("pqr"))
        if k == 6:
            return "undefined"
        if k == 7:
            return f"({self.expr(s, d + 1)} + {self.expr(s, d + 1)})"
        if k in (8, 9):
            return f"t({self.expr(s, d + 1)})"
        if k == 10:
            return f"boom({self.expr(s, d + 1)})"
        if k == 11:
            return f"[{self.expr(s, d + 1)}, {self.expr(s, d + 1)}]"
        if k == 12:
            return f"(() => {self.expr(Scope('arrow', s.names), d + 1)})()"
        if k == 13 and s.names:
            return f"({name} = {self.expr(s, d + 1)})"
        if k == 14:
            return f"(fs.push(() => {name}), {name})"
        if k == 15 and s.kind in ("generator", "asyncgen"):
            return f"(yield {self.expr(s, d + 1)})"
        if k == 15 and s.kind == "async":
            return f"(await {self.expr(s, d + 1)})"
        if k == 16 and s.kind != "arrow":
            return self.r.choice(["arguments.length", "arguments[0]"])
        if k == 17 and s.kind == "generator":
            return f"(yield* it(2, 'd', {self.r.randrange(4)}))"
        return f"({name} ? {self.expr(s, d + 1)} : {self.expr(s, d + 1)})"

    # ---------------- statements ----------------
    def block(self, s, count=None):
        # Hoist-free lexicals: earlier statements may read them in their TDZ.
        declared = []
        if self.chance(0.45):
            declared = [self.fresh("l") for _ in range(self.r.randrange(1, 3))]
        inner = s.child(declared)
        body = [self.stmt(inner) for _ in range(count or self.r.randrange(1, 4))]
        for name in declared:
            where = self.r.randrange(len(body) + 1) if self.chance(0.3) else 0
            keyword = self.r.choice(["let", "const", "let"])
            body.insert(where, f"{keyword} {name} = {self.expr(s, 1)};")
        if declared and self.chance(0.5):
            body.append(f"fs.push(() => {declared[0]});")
        return "{ " + " ".join(body) + " }"

    def exit(self, s):
        k = self.r.randrange(10)
        guard = "" if self.chance(0.4) else f"if ({self.expr(s, 1)}) "
        if k < 3:
            return f"{guard}return {self.expr(s)};"
        if k < 5:
            return f"{guard}throw {self.expr(s, 1)};"
        if k == 5 and s.breakable:
            return guard + "break;"
        if k == 6 and s.loops:
            return guard + "continue;"
        if k == 7 and s.labels:
            return guard + f"break {self.r.choice(s.labels)};"
        if k == 8:
            loops = [label for label in s.loops if label]
            if loops:
                return guard + f"continue {self.r.choice(loops)};"
        return f"t({self.expr(s)});"

    def pattern(self, names, visible=None):
        """A binding pattern over `names`, with defaults reading `visible`."""
        s = Scope("arrow", tuple(visible or names))
        items = [name + (f" = {self.expr(s, 1)}" if self.chance(0.5) else "") for name in names]
        if self.chance(0.5):
            if self.chance(0.3):
                items[-1] = "..." + names[-1]
            return "[" + ", ".join(items) + "]"
        items = [(f"[t({json.dumps(name)})]: " if self.chance(0.2) else f"{name}: " if self.chance(0.4) else "") + item
                 for name, item in zip(names, items)]
        if self.chance(0.2):
            items[-1] = "..." + names[-1]
        return "{" + ", ".join(items) + "}"

    def source_value(self, s):
        return self.r.choice([
            f"[{self.expr(s, 1)}, {self.expr(s, 1)}]",
            f"it({self.r.randrange(4)}, 'p', {self.r.randrange(4)})",
            f"{{ length: {self.expr(s, 1)}, a: 1, b: undefined }}",
            "null" if self.chance(0.3) else "[]"])

    def try_stmt(self, s):
        out = "try " + self.block(s)
        form = self.r.randrange(5)
        if form < 4:
            k = self.r.randrange(4)
            if k == 0:
                out += " catch " + self.block(s)
            elif k == 1:
                names = [self.fresh("c"), self.fresh("c")]
                out += f" catch ({self.pattern(names)}) " + self.block(s.child(names))
            else:
                name = self.fresh("c")
                out += f" catch ({name}) " + self.block(s.child([name]))
        if form in (0, 2, 4):
            out += " finally " + self.block(s)
        return out

    def stmt(self, s):
        if s.depth > 6:
            return self.exit(s)
        k = self.r.randrange(24)
        if k < 7:
            return self.try_stmt(s)
        if k < 11:
            return self.exit(s)
        if k < 13:
            return f"t({self.expr(s)});"
        if k == 13:
            return self.block(s)
        if k == 14:
            return f"if ({self.expr(s)}) {self.block(s)} else {self.block(s)}"
        if k == 15:
            label = self.fresh("b")
            return f"{label}: " + self.block(s.child(labels=s.labels + (label,)))
        label = self.fresh("w") if self.chance(0.5) else ""
        head = f"{label}: " if label else ""
        loop = {"labels": s.labels + ((label,) if label else ()), "loops": s.loops + (label,), "breakable": True}
        if k in (16, 17):
            name = self.fresh("i")
            keyword = self.r.choice(["let", "var"])
            return f"{head}for ({keyword} {name} = 0; {name} < 3 && more(); {name}++) " + self.block(s.child([name], **loop))
        if k in (18, 19):
            names = [self.fresh("o")]
            target = names[0]
            keyword = self.r.choice(["let", "const", "var"])
            if self.chance(0.2):
                names.append(self.fresh("o"))
                target = self.pattern(names)
            source = f"it({self.r.randrange(1, 4)}, 'f', {self.r.randrange(4)})" if self.chance(0.7) else "[[1, 2], [3]]"
            return f"{head}for ({keyword} {target} of {source}) " + self.block(s.child(names, **loop))
        if k == 20:
            return f"{head}do {self.block(s.child(**loop))} while ({self.expr(s)} && more());"
        if k == 21:
            name = self.fresh("l")
            inner = s.child([name], breakable=True)
            return (f"switch ({self.r.randrange(3)}) {{ case 0: let {name} = {self.expr(s, 1)}; {self.stmt(inner)} "
                    f"case 1: {self.try_stmt(inner)} {self.exit(inner)} default: {self.stmt(inner)} }}")
        if k == 22:
            names = [self.fresh("d"), self.fresh("d")]
            return f"{{ {self.r.choice(['let', 'const'])} {self.pattern(names)} = {self.source_value(s)}; {self.stmt(s.child(names))} }}"
        if self.chance(0.3):
            name = self.fresh("u")
            keyword = "await using" if s.kind in ("async", "asyncgen") and self.chance(0.7) else "using"
            used = f"{keyword} {name} = res({json.dumps(name)}, {self.r.randrange(2)});"
            return f"{{ {used} {self.stmt(s.child())} {self.exit(s)} }}"
        return f"(function () {self.block(Scope('plain', s.names, depth=s.depth + 2))})();"

    # ---------------- functions ----------------
    def params(self):
        """Returns (source, bound names, call arguments)."""
        parts, names, arguments = [], [], []
        everything = [self.fresh("a") for _ in range(4)]
        # Initializers see every name, or in half of the lists only bound ones.
        ordered, all_names = self.chance(0.5), tuple(everything)
        plain = Scope("arrow", ())
        while everything and len(parts) < 3 and self.chance(0.8):
            k = self.r.randrange(6)
            visible = (tuple(names) or ("undefined",)) if ordered else all_names
            reader, arrow = Scope("plain", visible), Scope("arrow", visible)
            if k < 2 or len(everything) < 2:
                names.append(everything.pop(0))
                default = ""
                if self.chance(0.6):
                    default = " = " + self.r.choice([
                        self.expr(reader, 1), self.expr(arrow, 1),
                        str(self.r.randrange(9)), f"() => {self.r.choice(arrow.names)}"])
                parts.append(names[-1] + default)
                arguments.append(self.expr(plain, 1))
            else:
                used = [everything.pop(0), everything.pop(0)]
                names += used
                parts.append(self.pattern(used, visible if ordered else used) + (self.r.choice([" = {}", " = []", " = [4, 5]"]) if self.chance(0.4) else ""))
                arguments.append(self.source_value(plain))
        if self.chance(0.3) and everything:
            names.append(everything.pop(0))
            rest = "..." + names[-1]
            if everything and self.chance(0.3):
                names.append(everything.pop(0))
                rest = f"...[{names[-2]}, {names[-1]}]"
            parts.append(rest)
        arguments = arguments[:self.r.randrange(len(arguments) + 1)] if self.chance(0.4) else arguments
        for _ in range(self.r.randrange(3)):
            arguments.append(self.expr(plain, 1))
        return ", ".join(parts), tuple(names), ", ".join(arguments)

    def function(self):
        kind = self.r.choice(["plain"] * 4 + ["arrow", "method", "captured", "captured", "generator", "generator", "async", "asyncgen", "class", "construct"])
        params, names, arguments = self.params()
        scope_kind = {"arrow": "arrow", "generator": "generator", "async": "async", "asyncgen": "asyncgen"}.get(kind, "plain")
        s = Scope(scope_kind, names or ("undefined",))
        if not names:
            s.names = ()
        local = self.fresh("v")
        s = s.child([local])
        extra = "eval('0'); " if self.chance(0.06) else ""
        body = f"{{ {extra}var {local} = {self.expr(s, 1)}; " + " ".join(self.stmt(s) for _ in range(self.r.randrange(1, 4)))
        body += f" return [{', '.join((local,) + names)}]; }}"
        f, label = self.fresh("F"), self.fresh("R")
        calls = 2 if self.chance(0.5) else 1
        if kind == "arrow":
            source, call = f"var {f} = ({params}) => {body};", f"{f}({arguments})"
        elif kind == "method":
            source, call = f"var {f} = {{ m({params}) {body} }};", f"{f}.m({arguments})"
        elif kind == "class":
            source = f"class {f} {{ static m({params}) {body} }}"
            call = f"{f}.m({arguments})"
        elif kind == "construct":
            source, call = f"function {f}({params}) {body}", f"new {f}({arguments})"
        elif kind == "captured":
            # Stable sibling calls inside the regions take the fused call path.
            source = (f"function {f}(z) {{ function h(x, y) {{ return x; }} function g({params}) "
                      f"{{ h(1); h(2, z); {body} }} return g({arguments}); }}")
            call = f"{f}(3)"
        elif kind == "generator":
            source = f"function* {f}({params}) {body}"
            steps = [self.r.choice([".next(1)", ".next(2)", ".next()", ".throw('T')", ".return('Q')"]) for _ in range(5)]
            drive = " ".join(f"try {{ out.push(g{step}); }} catch (e) {{ out.push('T' + __s(e)); }}" for step in steps)
            call = f"(function () {{ var g = {f}({arguments}), out = []; {drive} return out; }})()"
        else:
            star = "*" if kind == "asyncgen" else ""
            source = f"async function{star} {f}({params}) {body}"
            if star:
                steps = [self.r.choice([".next(1)", ".next()", ".throw('T')", ".return('Q')"]) for _ in range(4)]
                promises = f"var g = {f}({arguments}); " + " ".join(f"ps.push(g{step});" for step in steps)
            else:
                promises = f"ps.push({f}({arguments}));"
            tail = (f"ps.forEach(function (p, i) {{ p.then(function (v) {{ print({json.dumps(label)} + 'p' + i + ': ' + __s(v)); }}, "
                    f"function (e) {{ print({json.dumps(label)} + 'p' + i + ': rejects ' + __s(e)); }}); }});")
            call = f"(function () {{ var ps = []; {promises} {tail} }})()"
        return source + "\n" + "\n".join(f"run({json.dumps(label + 'x' * i)}, function () {{ return {call}; }});" for i in range(calls))

    def program(self):
        strict = '"use strict";\n' if self.chance(0.3) else ""
        return strict + PRELUDE + "\n".join(self.function() for _ in range(self.r.randrange(3, 7))) + "\n"


if __name__ == "__main__":
    sys.stdout.write(ProtectedGen(int(sys.argv[1])).program())
