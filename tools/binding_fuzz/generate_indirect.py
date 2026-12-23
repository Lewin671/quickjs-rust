#!/usr/bin/env python3
"""Seeded generator: calls whose callee is not the value named at the call.

Random callees (sloppy and strict functions, arrows, methods, native
functions, proxies) are reached through bound functions and bounds of bounds,
`call`/`apply`/`Reflect.apply` with array, holey, accessor-bearing, array-like
and `arguments` lists, getters and setters on own, inherited and primitive
receivers, `super` members and `super(...)`. Results go to plain, captured,
uninitialised, property and destructuring destinations, inside loops,
closures, generators and try/catch/finally; callees throw, write `arguments`,
return closures, rebind lists and redefine the accessor that is running.

Two forms QuickJS-NG gets wrong are not generated: `super.member(...)` whose
member is a getter (it passes that getter the prototype instead of `this`) and
an array-like with a negative length (it raises instead of reading length 0).
usage: python3 -m tools.binding_fuzz.generate_indirect SEED > prog.js
"""
import random
import sys

PRELUDE = """var LOG = [];
function F(v) {
  if (typeof v === "string") return "'" + v + "'";
  if (typeof v === "function") return "fn";
  if (typeof v === "symbol") return "sym";
  if (v === globalThis) return "global";
  if (v instanceof Error) return v.name;
  if (Array.isArray(v)) return "[" + v.map(F).join() + "]";
  if (v && typeof v === "object") return v.tag !== undefined ? "<" + v.tag + ">" : typeof v.valueOf() === "object" ? "{" + Object.keys(v).join() + "}" : "box" + String(v);
  return Object.is(v, -0) ? "-0" : String(v);
}
function RUN(label, site, times) {
  for (var i = 0; i < times; i++) {
    var out;
    try { out = F(site(i)); } catch (e) { out = "throw " + F(e); }
    print(label + "_" + i + ": " + out + " " + LOG.splice(0).join("|"));
  }
}
"""


class IndirectGen:
    def __init__(self, seed):
        self.r = random.Random(seed * 6007 + 5)
        self.lines = []
        self.functions = []
        self.objects = []
        self.bounds = []

    def chance(self, p):
        return self.r.random() < p

    def pick(self, *options):
        return self.r.choice(options)

    # -- values -----------------------------------------------------------
    def atom(self, names=("i",)):
        r = self.r
        return r.choice([str(r.randrange(9)), '"s%d"' % r.randrange(4), "undefined", "null",
                         "-0", r.choice(names), r.choice(names) + " + 1", "true"])

    def receiver(self):
        return self.pick("null", "undefined", "7", '"str"', "T1", "T2", "globalThis", "this", "i")

    def args(self, names=("i",), most=4):
        return ", ".join(self.atom(names) for _ in range(self.r.randrange(most)))

    # -- callees ----------------------------------------------------------
    def body(self, params, own_arguments=True, own_this=True):
        """Statements and a return for a callee with the given parameters."""
        r, out = self.r, []
        names = params or ["1"]
        a = r.choice(names)
        if self.chance(.3):
            out.append('LOG.push("c" + F(%s));' % a)
        if own_arguments and self.chance(.25):
            out.append(self.pick('LOG.push("n" + arguments.length);', "arguments[0] = 40;",
                                 "delete arguments[0];", "var saved = arguments;"))
        if params and self.chance(.25):
            out.append("%s = %s;" % (a, self.pick("%s + 1" % a, "[%s]" % a, "0")))
        if self.chance(.2):
            out.append("if (%s === %s) throw %s;" % (a, r.randrange(4), self.pick('"boom"', "new RangeError()", a)))
        if self.chance(.2):
            out.append('for (let k = 0; k < 2; k++) { LOG.push(k); if (k === 1) %s; }' % self.pick("break", "continue"))
        parts = ["F(%s)" % n for n in params[:3]]
        if own_this and self.chance(.6):
            parts.append(self.pick("F(this)", "typeof this", "(this === globalThis)"))
        if own_arguments and self.chance(.35):
            parts.append(self.pick("arguments.length", "F(arguments[0])", "F([...arguments])",
                                   "F(arguments[arguments.length - 1])"))
        value = ' + "," + '.join(parts) or "i0"
        kind = r.randrange(9)
        if kind == 0 and params:
            out.append("var get = () => %s; %s = 5; return %s + F(get());" % (a, a, value))
        elif kind == 1:
            out.append('try { return %s; } finally { LOG.push("fin"); }' % value)
        elif kind == 2 and own_this:
            out.append("return (() => %s)();" % value)
        elif kind == 3:
            out.append("return %s;" % a)
        elif kind == 4:
            out.append("return { tag: %s };" % value)
        else:
            out.append("return %s;" % value)
        return " ".join(out).replace("i0", '"none"')

    def params(self):
        names = ["a", "b", "c"][:self.r.randrange(4)]
        text = list(names)
        if text and self.chance(.15):
            text[-1] += " = %d" % self.r.randrange(9)
        if self.chance(.15):
            text.append("...rest")
            names = names + ["rest"]
        return names, ", ".join(text), any("=" in t or "..." in t for t in text)

    def callee(self, index):
        names, text, complex_params = self.params()
        name = "f%d" % index
        kind = self.r.randrange(10)
        if kind == 0:
            self.lines.append("var %s = (%s) => { %s };" % (name, text, self.body(names, False, False)))
        else:
            strict = '"use strict"; ' if self.chance(.4) and not complex_params else ""
            self.lines.append("function %s(%s) { %s%s }" % (name, text, strict, self.body(names)))
        if self.chance(.12):
            self.lines.append("%s = new Proxy(%s, %s);" % (name, name, self.pick(
                "{}", '{ apply(t, self, list) { LOG.push("trap" + list.length); return Reflect.apply(t, self, list); } }')))
        self.functions.append(name)

    def function(self):
        return self.r.choice(self.functions + self.bounds)

    def bound(self, index):
        target = self.pick(self.function(), self.function(), self.function(),
                           "Math.max", "Function.prototype.call.bind(%s)" % self.r.choice(self.functions),
                           "Array.prototype.concat")
        args = ", ".join([self.pick("null", "7", "T1", "T2", "undefined")] +
                         [self.atom(("T1",)).replace("T1 + 1", "9") for _ in range(self.r.randrange(4))])
        self.lines.append("var b%d = (%s).bind(%s);" % (index, target, args))
        self.bounds.append("b%d" % index)

    # -- argument lists ---------------------------------------------------
    def list(self):
        return self.pick("[%s]" % self.args(), "[%s]" % self.args(), "SHARED", "[1, , i]", "[, i]", "ACC", "LIKE",
                         "null", "undefined", "new Array(3)", '"ab"' if self.chance(.1) else "[i]",
                         "Object.assign([i, 2], { extra: 1 })")

    def call(self):
        f, k = self.function(), self.r.randrange(12)
        if k == 0:
            return "%s(%s)" % (f, self.args())
        if k == 1:
            return "%s.call(%s)" % (f, ", ".join(filter(None, [self.receiver(), self.args()])))
        if k in (2, 3):
            return "%s.apply(%s, %s)" % (f, self.receiver(), self.list())
        if k == 4:
            return "%s.bind(%s, i)(%s)" % (f, self.receiver(), self.args())
        if k == 5:
            return "Reflect.apply(%s, %s, %s)" % (f, self.receiver(), self.pick("SHARED", "[i, 1]", "ACC", "LIKE"))
        if k == 6:
            return "%s(...%s)" % (f, self.pick("SHARED", "[i, 1, 2]", "[, 1]"))
        if k == 7:
            return "%s.call.call(%s, %s)" % (f, self.function(), ", ".join(filter(None, [self.receiver(), self.args()])))
        if k == 8:
            return "(function () { %sreturn %s.apply(%s, arguments); })(%s)" % (
                self.pick("", "", "arguments[1] = 8; ", "arguments.length = 1; "), f, self.pick("this", "T2"), self.args())
        if k == 9:
            return "Math.%s.apply(null, %s)" % (self.pick("max", "min"), self.pick("[i, 3]", "SHARED", "[1, , 2]"))
        if k == 10:
            return "HOST.m%d(%s)" % (self.r.randrange(3), self.args())
        return "[i, 2].map(%s)" % f

    # -- accessors --------------------------------------------------------
    def getter_body(self, prop, holder):
        out = [self.body([], True, True).replace('"none"', '"g%s"' % prop)]
        if self.chance(.15):
            out.insert(0, 'Object.defineProperty(%s, "%s", { get() { return "re" + F(this); }, configurable: true });'
                       % (holder, prop))
        if self.chance(.15):
            out.insert(0, "delete %s.%s;" % (holder, prop))
        if self.chance(.3):
            out.insert(0, 'if (this && this.stored !== undefined) return this.stored;')
        return " ".join(out)

    def setter_body(self):
        return self.pick("this.stored = v;", 'LOG.push("set" + F(v)); return 99;',
                         "var keep = () => v; v = 0; LOG.push(F(keep()));", 'throw "set" + F(v);',
                         'if (typeof this === "object") this.stored = [v, arguments.length]; else LOG.push(typeof this);',
                         'try { this.stored = v; } finally { LOG.push("sf"); }')

    def holder(self, index):
        name, members = "o%d" % index, []
        for prop in "xyz":
            if self.chance(.75):
                if self.chance(.9):
                    members.append("get %s() { %s }" % (prop, self.getter_body(prop, name)))
                if self.chance(.7):
                    members.append("set %s(v) { %s }" % (prop, self.setter_body()))
            else:
                members.append("%s: %d" % (prop, self.r.randrange(9)))
        self.lines.append('var %s = { tag: "%s", %s };' % (name, name, ", ".join(members)))
        kind = self.r.randrange(4)
        if kind == 0:
            self.lines.append('%s = Object.create(%s, { tag: { value: "k%d" } });' % (name, name, index))
        elif kind == 1:
            self.lines.append('%s = Object.create(Object.create(%s)); %s.tag = "kk%d";' % (name, name, name, index))
        elif kind == 2:
            self.lines.append("for (let p of ['x', 'y']) { let d = Object.getOwnPropertyDescriptor(%s, p); "
                              "if (d && (d.get || d.set)) Object.defineProperty(%s.prototype, 'q' + p, d); }"
                              % (name, self.pick("Number", "String")))
        self.objects.append(name)

    def place(self):
        o = self.r.choice(self.objects)
        return self.pick("%s.%s" % (o, self.r.choice("xyz")), "%s.%s" % (o, self.r.choice("xyz")),
                         '%s["%s"]' % (o, self.r.choice("xyz")), "(5).qx", '"s".qy', "%s?.%s" % (o, self.r.choice("xyz")))

    def target(self):
        return "%s.%s" % (self.r.choice(self.objects), self.r.choice("xyz"))

    # -- classes ----------------------------------------------------------
    def classes(self):
        r = self.r
        names, text, _ = self.params()
        members = ["%sm(%s) { %s }" % (self.pick("", ""), text, self.body(names)),
                   "get g() { %s }" % self.getter_body("g", "Base.prototype"),
                   "set s(v) { %s }" % self.setter_body(),
                   "static sm(a) { %s }" % self.body(["a"])]
        field = self.pick("", 'f = LOG.push("fa");', "f = this.tag;", "#h = 3; peek() { return this.#h; }")
        self.lines.append('class Base { %s tag = "base"; constructor(a, b) { %s } %s } Base.prototype.d = "dv"; Base.tag = "Base";' % (
            field, self.pick("this.a = a;", "this.nt = new.target === Mid;", 'LOG.push("n" + arguments.length);',
                             'if (a === 2) throw "ctor";', "return a === 1 ? { tag: 'other' } : a;",
                             "this.later = () => ++a; this.later();"), " ".join(members)))
        sup = lambda: self.pick("super.m(a, 1)", "super.m()", "super.m(...arguments)", "super.m.apply(this, arguments)",
                                "super.g", "super.d", 'super["g"]', "super.missing", "(super.s = a)", "(() => super.m(a))()",
                                "super.m.call(T1, a)", "[1, 2].map((e) => super.m(e))")
        self.lines.append("class Mid extends Base { %s m(a) { %s } get g() { return F(%s); } set s(v) { super.s = v; } "
                          "use(a) { %s } static sm(a) { return F(super.sm(a)) + F(super.tag); } }" % (
                              self.pick("", "", "f2 = this.tag;", "constructor(a, b) { super(%s); %s }" % (
                                  self.pick("a", "...arguments", "b, a"), self.pick("", 'this.tag = "mid";', "return;",
                                                                                   'try { super(); } catch (e) { LOG.push(e.name); }'))),
                              self.pick("return F(%s) + F(%s);" % (sup(), sup()), "try { return %s; } catch (e) { return F(e) + F(%s); } finally { LOG.push(\"mf\"); }" % (sup(), sup()),
                                        "const keep = () => a++; keep(); return F(%s) + keep();" % sup()),
                              self.pick("super.g", "super.d"),
                              self.pick("return F(%s);" % sup(), "let t = %s; const read = () => t; return F(read());" % sup(),
                                        "var acc = ''; for (let k = 0; k < 3; k++) { acc += F(%s); } return acc;" % sup())))
        self.lines.append("class Leaf extends Mid { %s }" % self.pick("", "m(a, b) { return F(super.m(b, a)); }",
                                                                       'constructor(...all) { super(...all); this.tag = "leaf"; }'))

    def member(self):
        c = self.pick("Base", "Mid", "Leaf")
        return self.pick("INST.%s.m(%s)" % (c, self.args()), "INST.%s.use(i)" % c if c != "Base" else "INST.Base.g",
                         "INST.%s.g" % c, "(INST.%s.s = i)" % c, "%s.sm(i)" % c, "new %s(%s)" % (c, self.args()),
                         "Reflect.construct(%s, [i], %s)" % (c, self.pick("Mid", "Leaf", "Object")),
                         "INST.%s.m.bind(T1, i)()" % c, "INST.%s.m.apply(T2, [i, i])" % c,
                         "new (%s.bind(null, i))(%s)" % (c, self.args()))

    def value(self):
        return self.r.choice([self.call, self.call, self.place, self.place, self.member])()

    # -- sites ------------------------------------------------------------
    def statement(self, depth=0):
        v, k = self.value(), self.r.randrange(17)
        if k <= 1:
            return "r = %s;" % v
        if k == 2:
            return "cap = %s; out.push(read());" % v
        if k == 3:
            return "{ let fresh = %s; const see = () => fresh; out.push(see()); }" % v
        if k == 4:
            return "%s = %s;" % (self.target(), self.atom(("i", "r")))
        if k == 5:
            return "r = (%s = %s);" % (self.target(), self.atom(("i",)))
        if k == 6:
            return "%s %s %s;" % (self.target(), self.pick("+=", "||=", "??=", "&&=", "*="), self.atom(("i",)))
        if k == 7:
            return "r = %s%s;" % (self.target(), self.pick("++", "--"))
        if k == 8:
            return "[%s, r] = [i, %s];" % (self.target(), v)
        if k == 9:
            return "({ x: r, y: cap = i } = %s);" % self.r.choice(self.objects)
        if k == 10:
            return "out.push(%s, %s);" % (v, self.value())
        if k == 11:
            return "if (%s) out.push(1); else out.push(0);" % v
        if depth < 2 and k in (12, 13):
            return 'try { %s %s } catch (e) { out.push("e" + F(e)); } %s' % (
                self.statement(depth + 1), self.statement(depth + 1),
                self.pick("", 'finally { out.push("f"); %s }' % self.statement(depth + 1)))
        if depth < 2 and k == 14:
            return "for (let j = 0; j < 3; j++) { %s if (j === 1) %s; }" % (
                self.statement(depth + 1), self.pick("continue", "break"))
        if depth < 1 and k == 15:
            return "out.push([...(function* () { yield %s; r = %s; yield r; })()]);" % (v, self.value())
        return "SHARED[%d] = %s; r = %s;" % (self.r.randrange(3), self.atom(("i",)), v)

    def site(self, index):
        # A guarded statement keeps an early throw from hiding the later ones.
        body = " ".join(self.pick("%s", 'try { %s } catch (e) { out.push(F(e)); }') % self.statement()
                        for _ in range(self.r.randrange(1, 5)))
        strict = '"use strict"; ' if self.chance(.3) else ""
        capture = "var cap; const read = () => cap;" if self.chance(.7) else "var cap; function read() { return i; }"
        self.lines.append("function site%d(i) { %svar r, out = []; %s %s return [r, cap, out]; }" % (
            index, strict, capture, body))
        self.lines.append('RUN("s%d", %s, %d);' % (index, self.pick("site%d", "site%d", "(i) => site%d.call(T1, i)",
                                                                    "site%d.bind(T2)") % index, self.r.randrange(3, 7)))

    def program(self):
        r = self.r
        self.lines.append('var T1 = { tag: "T1" }, T2 = { tag: "T2", valueOf() { LOG.push("vo"); return 4; } };')
        self.lines.append('var SHARED = [1, "two", 3];')
        self.lines.append('var ACC = [1, 2, 3]; Object.defineProperty(ACC, 1, { get() { LOG.push("el"); return %s; } });'
                          % self.pick("5", "ACC.length", "SHARED.pop()"))
        self.lines.append('var LIKE = { length: %s, 0: "l0", get 1() { LOG.push("l1"); return 1; } };'
                          % self.pick("2", "'3'", "2.9", "{ valueOf() { LOG.push('len'); return 2; } }", "NaN"))
        for index in range(r.randrange(3, 6)):
            self.callee(index)
        for index in range(r.randrange(2, 5)):
            self.bound(index)
        self.lines.append('var HOST = { tag: "HOST", m0: %s, m1: %s, m2: %s };' % (
            self.function(), r.choice(self.bounds), self.function()))
        for index in range(r.randrange(2, 4)):
            self.holder(index)
        self.classes()
        self.lines.append("var INST = {}; for (let [n, C] of [['Base', Base], ['Mid', Mid], ['Leaf', Leaf]]) "
                          "{ try { INST[n] = new C(); } catch (e) { INST[n] = Object.create(C.prototype); LOG.push(F(e)); } }")
        for index in range(r.randrange(4, 9)):
            self.site(index)
        return PRELUDE + "\n".join(self.lines) + "\n"


if __name__ == "__main__":
    sys.stdout.write(IndirectGen(int(sys.argv[1])).program())
