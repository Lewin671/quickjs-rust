(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = String(run()); } catch (e) { outcome = "throw " + (e && e.name !== undefined ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  var order = [];
  function note(x) { order.push(x); return x; }
  function drain() { return order.splice(0).join(""); }
  class A {
    a = note("f");
    #p = 1;
    constructor(v, ...rest) { note("b"); this.v = v; this.rest = rest.length; this.nt = new.target && new.target.name; }
    peek() { return this.#p + this.v + this.nt + this.rest; }
  }
  class B extends A { c = note("g") + this.v; constructor(v) { note("s"); super(v, 1, 2); note("e"); } }
  class C extends B {}
  record("order", () => { var c = new C("x"); return drain() + c.peek() + c.c + (Object.getPrototypeOf(c) === C.prototype); });
  record("keys", () => Object.keys(new C(1)).join() + drain());

  function returning(value) { return function () { this.own = 1; return value; }; }
  [undefined, null, 1, "s", Symbol.iterator, 1n].forEach((value, i) => {
    record("primitive" + i, () => { class D extends returning(value) {} var d = new D(); return d.own + "," + (d instanceof D); });
  });
  [{ o: 1 }, [1], function f() {}, new Map(), new Proxy({}, {})].forEach((value, i) => {
    record("object" + i, () => { class D extends returning(value) { x = 2; } var d = new D(); return (d === value) + "," + d.x + "," + (d instanceof D); });
  });

  record("twice", () => { var count = 0; class P { constructor() { count++; } } class D extends P { constructor() { super(); try { super(); } catch (e) { this.e = e.name; } } } return new D().e + count; });
  record("tdz", () => { class D extends A { constructor() { try { this.x; } catch (e) { note(e.name); } super(); } } new D(); return drain(); });
  record("never", () => { class D extends A { constructor() {} } new D(); });
  record("throwing", () => { class P { constructor(v) { throw v; } } class D extends P { constructor(v) { try { super(v); } catch (e) { note(e); super(e + 1); } finally { note("F"); } } } try { new D("t"); } catch (e) { note(e); } return drain(); });
  record("fieldthrow", () => { class P { x = (() => { throw "field"; })(); constructor() { note("never"); } } class D extends P {} try { new D(); } catch (e) { return e + drain(); } });
  record("arrow", () => { class P { constructor() { this.get = () => this.v + new.target.name; this.v = 3; } } class D extends P { constructor() { var init = () => super(); init(); } } return new D().get(); });
  record("arguments", () => { function P(a) { arguments[0] = 9; this.n = arguments.length + "," + a; } class D extends P { constructor(...all) { super(...all); } } return new D(1, 2, 3).n; });
  record("captured", () => { class P { constructor(a) { this.inc = () => ++a; } } class D extends P {} var x = new D(1), y = new D(5); x.inc(); return [x.inc(), y.inc()].join(); });

  record("reflect", () => { function T() {} T.prototype = { tag: "T" }; var o = Reflect.construct(A, ["r"], T); return o.tag + o.nt + o.v + drain(); });
  record("reflectfn", () => { function F() { return new.target === G; } function G() {} return Reflect.construct(F, [], G) instanceof G; });
  record("protochange", () => { class P { constructor() { this.nt = new.target.prototype === Object.getPrototypeOf(this); } } class D extends P {} function N() {} N.prototype = null; return new D().nt + "," + (Object.getPrototypeOf(Reflect.construct(P, [], N)) === Object.prototype); });
  record("reparent", () => { class P { constructor() { this.k = "P"; } } class Q { constructor() { this.k = "Q"; } } class D extends P {} var a = new D().k; Object.setPrototypeOf(D, Q); return a + new D().k; });
  record("bound", () => { class P { constructor(a, b) { this.s = a + b + new.target.name; } } var BP = P.bind(null, "x"); BP.prototype = P.prototype; class D extends BP { constructor() { super("y"); } } return new D().s; });
  record("boundreflect", () => { class P { constructor(a, b) { this.s = a + b + (new.target === P); } } return Reflect.construct(P.bind(null, 1), [2]).s; });
  record("proxied", () => { var P = new Proxy(class { constructor(v) { this.v = v; } }, {}); class D extends P {} return new D(4).v; });
  record("nested", () => { class P { constructor(n) { this.n = n > 0 ? new D(n - 1).n + 1 : 0; } } class D extends P {} return new D(40).n; });
  record("overflow", () => { class P { constructor() { new D(); } } class D extends P {} new D(); });
  return log.join("\n");
})()
