#!/usr/bin/env python3
"""Seeded generator: callbacks run by native loops.

Random callbacks go through the iteration methods of arrays, array-likes,
typed arrays, `Map` and `Set`, `Array.from`, `flatMap` and the sorts. Each call
must start with fresh locals whatever the previous one did, so callbacks read
`var`s before writing them, capture parameters and block bindings, use
`arguments`, `this` and direct eval, return early, throw and catch, call other
functions and start loops of their own; they also change the collection being
walked, install getters on it, and change globals and captured variables.

Not generated, because engines may or do differ: comparators whose answers are
inconsistent or whose calls are counted (the order of comparisons is free),
collections changed by a comparator, and elements appended to an array made by
`new Array(n)` (QuickJS-NG then reads its holes as numbers). Additions to a
walked `Map` or `Set` are bounded, as such a loop need not end.
usage: python3 -m tools.binding_fuzz.generate_iteration SEED > prog.js
"""
import random
import sys

PRELUDE = """var LOG = [], DEPTH = 0, G = 1;
function F(v, d) {
  if (typeof v === "string") return "'" + v + "'";
  if (typeof v === "function") return "fn";
  if (typeof v === "bigint") return v + "n";
  if (v === globalThis) return "global";
  if (v instanceof Error) return v.name;
  if (d > 3) return "deep";
  if (Array.isArray(v) || ArrayBuffer.isView(v)) { var s = []; for (var i = 0; i < v.length && i < 20; i++) s.push(i in v ? F(v[i], (d | 0) + 1) : ""); return "[" + s.join() + "]"; }
  if (v instanceof Map || v instanceof Set) return "{" + [...v].map((e) => F(e, (d | 0) + 1)).join() + "}";
  if (v && typeof v === "object") return v.tag !== undefined ? "<" + v.tag + ">" : "{" + Object.keys(v).join() + "}";
  return Object.is(v, -0) ? "-0" : String(v);
}
function NOTE(v) { if (LOG.length < 200) LOG.push(v); }
function RUN(label, site, times) {
  for (var i = 0; i < times; i++) {
    var out;
    DEPTH = 0;
    try { out = F(site(i)); } catch (e) { out = "throw " + F(e); }
    print(label + "_" + i + ": " + out + " " + LOG.splice(0).join("|"));
  }
}
"""

ARRAY_METHODS = ["forEach", "map", "filter", "some", "every", "find", "findIndex", "findLast",
                 "findLastIndex", "flatMap"]
TYPED_METHODS = ARRAY_METHODS[:-1]


class IterationGen:
    def __init__(self, seed):
        self.r = random.Random(seed * 7919 + 11)
        self.lines = []
        self.callbacks = []

    def chance(self, p):
        return self.r.random() < p

    def pick(self, *options):
        return self.r.choice(options)

    # -- collections ------------------------------------------------------
    def element(self):
        return self.pick("1", "2", "3.5", '"s"', "null", "undefined", "-0", "[1, 2]", '{ tag: "e" }', "7", "0")

    def array(self):
        kind = self.r.randrange(9)
        elements = [self.element() for _ in range(self.r.randrange(7))]
        if kind == 0:
            elements = [self.pick(e, "") for e in elements] + ["4"]
        if kind == 1:
            return "Array.from({ length: %d }, (_, k) => k * 2)" % self.r.randrange(1, 30)
        if kind == 2:
            return "Object.setPrototypeOf([%s, , 5, , ], PROTO)" % (elements[0] if elements else "1")
        return "[%s]" % ", ".join(elements)

    def array_like(self, proxied=True):
        # QuickJS-NG's Array.from reads a proxy's Symbol.iterator twice.
        return self.r.choice(['{ length: 3, 0: "a", 2: "c" }', '"xyz"', "{ length: 2, get 1() { NOTE('l1'); return i; } }",
                         "(function () { return arguments; })(i, 2, 3)",
                         "new Proxy([1, i, 3], { get(t, k, o) { NOTE('g' + String(k)); return Reflect.get(t, k, o); } })"][:None if proxied else -1])

    def typed(self):
        return "%s.from([3, 1, 2, i])" % self.pick("Int8Array", "Uint8Array", "Float64Array", "Int32Array", "Float32Array")

    # -- callbacks --------------------------------------------------------
    def change(self, kind, coll, index):
        """A change to the collection being walked."""
        if kind == "array":
            return self.pick("%s.pop();" % coll, "%s.length = 2;" % coll, "if (%s.length < 12) %s.push(DEPTH);" % (coll, coll),
                             "%s[%s] = 'new';" % (coll, index), "delete %s[%s + 1];" % (coll, index), "%s.length = 0;" % coll,
                             "%s.shift();" % coll, "%s[3] = 1.5;" % coll,
                             "if (%s === 1) Object.defineProperty(%s, 2, { get() { NOTE('get'); return %s; }, configurable: true });" % (
                                 index, coll, self.pick("G++", "this.length", "[1, 2].map((e) => e + G).join('+')", "typeof (this.length = 3)")))
        if kind == "typed":
            return "%s[%s + 1] = 9;" % (coll, index)
        if kind == "map":
            return self.pick("%s.delete(%s);" % (coll, index), "if (%s.size < 8 && G++ < 60) %s.set(%s.size + 20, DEPTH);" % (coll, coll, coll),
                             "%s.clear();" % coll, "if (G++ < 60) %s.set(%s, 'over');" % (coll, index))
        if kind == "set":
            return self.pick("%s.delete(%s);" % (coll, index), "if (%s.size < 8 && G++ < 60) %s.add(%s.size + 20);" % (coll, coll, coll),
                             "%s.clear();" % coll)
        return ""

    def statement(self, names, kind, coll, index, regular):
        a, r = self.r.choice(names), self.r
        options = [
            "NOTE(F(kept)); if (%s) var kept = { v: %s };" % (self.pick("G % 2", "typeof %s === 'number'" % a, "DEPTH === 1"), a),
            "NOTE(typeof late); if (%s) { G++; %s } var late = %s;" % (self.pick("G % 3 === 0", "%s === 2" % a), self.result(names), a),
            "{ let block = %s; const see = () => block; block = F(see()); NOTE(block); }" % a,
            "var out = () => %s; %s = %s; NOTE(F(out()));" % (a, a, self.pick("G", "[%s]" % a, "'w'")),
            "for (let k = 0; k < 3; k++) { if (k === %d) %s; KEEP.push(() => k + F(%s)); }" % (r.randrange(3), self.pick("break", "continue"), a),
            "G += %s;" % self.pick("1", "DEPTH", "typeof %s === 'number' ? 1 : 2" % a),
            "local = F(local) + 1; NOTE(local.length);",
            "if (%s === %s) throw %s;" % (a, self.pick("2", "'s'", "3", "undefined"), self.pick("'boom'", a, "new RangeError()")),
            "try { if (%s) throw %s; NOTE('t'); } catch (e) { NOTE('c' + F(e)); } finally { NOTE('f'); }" % (self.pick("G % 2", a), a),
            "NOTE(F(HELP(%s, %s)));" % (a, self.pick("1", "G", a)),
            "if (DEPTH < 2) { DEPTH++; try { %s } finally { DEPTH--; } }" % self.nested(a),
            "delete GONE.x; GONE.x = %s;" % a,
            "if (typeof extra === 'undefined') globalThis.extra = 1; else delete globalThis.extra;",
        ]
        if regular:
            options += ["NOTE(arguments.length + F(arguments[0]));", "arguments[0] = 'arg'; NOTE(F(%s));" % a,
                        "KEEP.push(((args) => () => F(args[0]))(arguments));", "NOTE(F(this) + typeof this);",
                        "NOTE(eval('typeof late + F(%s)'));" % a, "eval('var dyn = 1; G += dyn');"]
        if coll:
            options += [self.change(kind, coll, index)] * 3
        return r.choice(options)

    def nested(self, a):
        return self.pick("NOTE([5, 6].map(%s).length);" % self.callback_name(), "NOTE(F([3, 1, 2].sort((x, y) => x - y)));",
                         "NOTE(F([%s, 1].reduce((s, v) => s + F(v), '')));" % a, "new Set([1, %s]).forEach((v) => NOTE(F(v)));" % a,
                         "[1, 2].forEach((v) => { G += v; });")

    def callback_name(self):
        return self.r.choice(self.callbacks) if self.callbacks else "HELP"

    def result(self, names):
        a = self.r.choice(names)
        return self.pick("return %s;" % a, "return F(%s);" % a, "return { tag: F(%s) };" % a, "return G %% 2;", "return;",
                         "return () => %s;" % a, "return [%s, [%s]];" % (a, a), "return %s === 2;" % a, "return typeof %s;" % a).replace("%%", "%")

    def callback(self, kind="", reduce=False, coll=True):
        """The text of a callback; `kind` is what the collection parameter is."""
        r = self.r
        names = (["acc"] if reduce else []) + ["v", "i", "all"]
        names = names[:r.randrange(1, len(names) + 1)]
        has_collection = "all" in names and kind and coll
        parameters = list(names)
        shape = r.randrange(12)
        if shape == 0:
            parameters[-1] += " = 8"
        elif shape == 1:
            parameters.append("...rest")
        elif shape == 2:
            parameters.append("absent")
        regular = r.randrange(3) != 0
        usable = [n for n in names if n != "all"]
        body = " ".join(self.statement(usable, kind, "all" if has_collection else "", "i", regular)
                        for _ in range(r.randrange(4)))
        body += " " + self.result(usable)
        text = "(%s) %s{ %s }" % (", ".join(parameters), "" if regular else "=> ", body)
        if regular:
            strict = self.chance(.3) and shape not in (0, 1)
            text = "function " + text
            if strict:
                text = text.replace("{ ", '{ "use strict"; ', 1).replace("eval('var dyn = 1; G += dyn');", "")
        wrap = r.randrange(16)
        if wrap == 0:
            return "(%s).bind(T1)" % text
        if wrap == 1:
            return "new Proxy(%s, {})" % text
        if wrap == 2 and regular:
            return "function* (v) { NOTE('gen'); yield v; }"
        return text

    # -- sites ------------------------------------------------------------
    def receiver(self):
        return self.pick("", "", "", ", T1", ", 5", ", null", ", 'str'")

    def comparator(self):
        key = "(typeof x === 'number' ? x : 50)"
        other = key.replace("x", "y")
        minus = "%s - %s" % (key, other)
        if self.chance(.5):
            minus = "%s - %s" % (other, key)
        return self.pick("(x, y) => %s", "function (x, y) { var d = %s; const see = () => d; return see(); }",
                         "function (x, y) { if (G %% 2) var kept = 1; return kept === 5 ? 0 : %s; }",
                         "(x, y) => ({ valueOf() { return %s; } })", "(x, y) => String(%s)", "(x, y) => HELP2(%s)",
                         "function () { var x = arguments[0], y = arguments[1]; return %s; }",
                         "(x, y) => { [2, 1].sort((a, b) => a - b); return %s; }",
                         "(x, y) => { if (x === 7 || y === 7) throw 'seven'; return %s; }") % minus

    def loop(self):
        k = self.r.randrange(20)
        if k < 6:
            return "%s.%s(%s%s)" % (self.array(), self.r.choice(ARRAY_METHODS), self.callback("array"), self.receiver())
        if k < 8:
            return "%s.%s(%s%s)" % (self.array(), self.pick("reduce", "reduceRight"), self.callback("array", reduce=True),
                                    self.pick("", ", 0", ", ''", ", {}"))
        if k == 8:
            return "Array.prototype.%s.call(%s, %s)" % (self.r.choice(ARRAY_METHODS), self.array_like(), self.callback())
        if k in (9, 10):
            method = self.r.choice(TYPED_METHODS)
            callback = self.callback("typed")
            if method == "map":
                callback = "(v, i, all) => { %s return %s; }" % (self.change("typed", "all", "i"), self.pick("v + 1", "i", "G", "({ valueOf() { return v; } })"))
            return "%s.%s(%s%s)" % (self.typed(), method, callback, self.receiver())
        if k == 11:
            return "%s.%s((acc, v, i) => acc + v * i, 0)" % (self.typed(), self.pick("reduce", "reduceRight"))
        if k == 12:
            return "new Map([[0, 'a'], [1, i], [2, 'c']]).forEach(%s%s)" % (self.callback("map"), self.receiver())
        if k == 13:
            return "new Set([0, 1, i, 3]).forEach(%s%s)" % (self.callback("set"), self.receiver())
        if k == 14:
            return "Array.from(%s, %s%s)" % (self.pick(self.array(), self.array_like(False), "new Set([1, i])", '"abc"'), self.callback(), self.receiver())
        if k in (15, 16):
            return "%s.%s(%s)" % (self.pick(self.array(), "Array.from({ length: %d }, (_, k) => k * 7 %% 13)" % self.r.randrange(40)),
                                  self.pick("sort", "toSorted"), self.comparator())
        if k == 17:
            return "%s.%s((x, y) => %s)" % (self.typed(), self.pick("sort", "toSorted"), self.pick("x - y", "y - x", "0"))
        name = self.callback_name()
        return "%s.%s(%s%s)" % (self.array(), self.pick("forEach", "map", "filter", "some"), name, self.receiver())

    def site(self, index):
        body = []
        for _ in range(self.r.randrange(1, 4)):
            text = self.pick("out.push(%s);", "r = %s;", "try { out.push(%s); } catch (e) { out.push(e); }",
                             "for (let n = 0; n < 2; n++) out.push(%s);") % self.loop()
            body.append(text)
        if self.chance(.2):
            body.append("out.push([...(function* () { yield %s; })()]);" % self.loop())
        self.lines.append("function site%d(i) { var r, local, out = []; %s return [r, out, local]; }" % (index, " ".join(body)))
        self.lines.append('RUN("s%d", site%d, %d);' % (index, index, self.r.randrange(2, 5)))
        self.lines.append('print("k%d: " + G + " " + KEEP.splice(0).slice(0, 20).map((f) => f()).join());' % index)

    def program(self):
        self.lines.append('var KEEP = [], GONE = { x: 1, y: 2 }, local, T1 = { tag: "T1" };')
        self.lines.append('var PROTO = Object.create(Array.prototype, { 1: { value: "p1" }, 3: { get() { NOTE("p3"); return G; } } });')
        self.lines.append("function HELP2(d) { return d < 0 ? -1 : d > 0 ? 1 : 0; }")
        self.lines.append("function HELP(a, b) { %s return [a, b]; }" % self.pick(
            "", "if (b === 3) throw 'help';", "var c = () => a; a = 1; NOTE(c());", "NOTE(arguments.length);", "with (GONE) { NOTE(F(y)); }"))
        for index in range(self.r.randrange(1, 4)):
            self.lines.append("var cb%d = %s;" % (index, self.callback()))
            self.callbacks.append("cb%d" % index)
        for index in range(self.r.randrange(4, 9)):
            self.site(index)
        return PRELUDE + "\n".join(self.lines) + "\n"


if __name__ == "__main__":
    sys.stdout.write(IterationGen(int(sys.argv[1])).program())
