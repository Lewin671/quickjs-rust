(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = String(run()); } catch (e) { outcome = "throw " + (e && e.name !== undefined ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  class A {
    constructor(v) { this.v = v; }
    m(...a) { return "A" + this.v + a.join(""); }
    get g() { return "g" + this.v; }
    set s(x) { this.v = x; return "ignored"; }
    get fn() { return function (a) { return "fn" + this.v + a; }; }
    static s() { return "S" + this.tag; }
    static get sg() { return "sg" + this.tag; }
  }
  A.prototype.data = "d"; A.tag = "a";
  class B extends A {
    m(a, b) { return "B" + super.m(a, b); }
    only() { return super.m(); }
    get g() { return "B" + super.g; }
    set s(x) { super.s = x + 1; }
    fn2(a) { return super.fn(a); }
    read() { return [super.data, super.missing, super.g, super.constructor === A].join(); }
    computed(k) { return super[k] + super[k].length; }
    computedCall(k) { return super[k](1); }
    write() { super.fresh = 5; return Object.hasOwn(this, "fresh") + "," + A.prototype.fresh; }
    compound() { super.data += "x"; return this.data + super.data; }
    arrow() { return [1, 2].map((n) => super.m(n)).join(); }
    nested() { return (() => () => super.g)()(); }
    args() { return super.m(...arguments); }
    forward() { return super.m.apply(this, arguments); }
    captured(a) { const f = () => a++; f(); return super.m(a) + f(); }
    guarded(o) { try { return super.boom(o); } catch (e) { return "caught" + e + super.m(); } finally { this.v += "f"; } }
    withDefault(a = super.m("p")) { return a; }
    static s() { return "B" + super.s() + super.sg + super.name; }
    *gen() { yield super.m(1); yield super.g; }
  }
  B.tag = "b";
  A.prototype.boom = function (o) { throw o + this.v; };
  function twice(name) { return function () { var out = []; for (var i = 0; i < 2; i++) { var b = new B(i); out.push(b[name].apply(b, [].slice.call(arguments))); } return out.join("/"); }; }
  record("method", function () { return twice("m")(1, 2); });
  record("no-this-operand", function () { return twice("only")(); });
  record("getter", function () { return new B(3).g; });
  record("setter", function () { var b = new B(3); b.s = 10; return b.v; });
  record("method-from-getter", function () { return twice("fn2")("z"); });
  record("reads", function () { return twice("read")(); });
  record("computed", function () { return twice("computed")("data") + twice("computedCall")("m"); });
  record("write", function () { return twice("write")(); });
  record("compound", function () { return twice("compound")(); });
  record("arrow", function () { return twice("arrow")() + twice("nested")(); });
  record("arguments", function () { return twice("args")(1, 2, 3) + twice("forward")(4, 5); });
  record("captured", function () { return twice("captured")(7); });
  record("guarded", function () { var b = new B("t"); return b.guarded("o") + b.v; });
  record("default", function () { return twice("withDefault")(); });
  record("static", function () { return B.s() + "," + B.s.call({ tag: "x" }); });
  record("generator", function () { return [...new B(1).gen()].join(); });
  record("borrowed", function () { return B.prototype.only.call({ v: "free" }) + "," + B.prototype.only.bind(new A("bound"))(); });
  record("primitive-receiver", function () { return typeof B.prototype.only.call(5) + (function () { try { return B.prototype.only.call(undefined); } catch (e) { return e.name; } })(); });
  record("retargeted", function () { class C extends A { m() { return super.m(); } } var c = new C(2); var out = [c.m(), c.m()]; Object.setPrototypeOf(C.prototype, { m() { return "new" + this.v; } }); out.push(c.m()); Object.setPrototypeOf(C.prototype, null); try { c.m(); } catch (e) { out.push(e.name); } return out.join(); });
  record("redefined", function () { class C { m() { return 1; } } class D extends C { m() { return super.m(); } } var d = new D(); var out = [d.m(), d.m()]; C.prototype.m = function () { return 2; }; out.push(d.m()); delete C.prototype.m; try { d.m(); } catch (e) { out.push(e.name); } return out.join(); });
  record("object-literal", function () { var base = { hi() { return "hi" + this.n; } }; var o = { __proto__: base, n: 1, hi() { return "o" + super.hi(); }, sloppy() { return typeof this + typeof super.hi; } }; var f = o.sloppy; return o.hi() + "," + o.sloppy.call(3) + "," + f(); });
  record("base-super", function () { class C { constructor() { this.k = super.toString === Object.prototype.toString; } t() { return super.toString(); } } return new C().k + new C().t(); });
  record("fields", function () { class C extends A { f = super.m("!"); h = () => super.g; } var c = new C(4); return c.f + c.h(); });
  record("deep-chain", function () { class C extends B { m(a) { return "C" + super.m(a); } } class D extends C { m(a) { return "D" + super.m(a); } } return new D(1).m(2); });
  record("this-in-constructor", function () { class C extends A { constructor() { super(1); this.w = super.m(2) + super.g; } } class E extends A { constructor() { super.m(); super(1); } } var out = new C().w; try { new E(); } catch (e) { out += e.name; } return out; });
  record("not-callable", function () { class C extends A { m() { return super.data(); } } return new C(1).m(); });
  return log.join("\n");
})()
