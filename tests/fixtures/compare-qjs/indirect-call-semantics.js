(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = "ok:" + String(run()); } catch (e) { outcome = "throw:" + (e && e.name !== undefined ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  var accessor = { get x() { return 42; }, set x(v) { this.last = v; return 999; }, get self() { return this; } };
  record("getter-into-const", function () { const c = 1; c = accessor.x; return c; });
  record("getter-into-captured", function () { let y = 1; const read = () => y; y = accessor.x; return read(); });
  record("getter-into-tdz", function () { (function () { z = accessor.x; let z; })(); });
  record("getter-receiver", function () { var child = Object.create(accessor); return child.self === child; });
  record("setter-value", function () { var r = (accessor.x = 7); var o = accessor; o = (accessor.x = o); return r + ":" + (accessor.last === accessor) + ":" + (o === accessor); });
  record("getter-throws-caught", function () { var o = { get p() { throw new TypeError("p"); } }; try { return o.p; } catch (e) { return e.message; } });
  record("strict-accessor-primitive", function () {
    "use strict";
    Object.defineProperty(Number.prototype, "guardKind", { configurable: true, get: function () { "use strict"; return typeof this; } });
    try { return (5).guardKind; } finally { delete Number.prototype.guardKind; }
  });
  record("sloppy-accessor-primitive", function () {
    Object.defineProperty(Number.prototype, "guardKind", { configurable: true, get: Function("return typeof this") });
    try { return (5).guardKind; } finally { delete Number.prototype.guardKind; }
  });
  record("bound", function () { function sloppy(a, b) { return [typeof this, arguments.length, a, b].join(); } return sloppy.bind(42, "first")("second") + "/" + sloppy.bind(null)(1, 2, 3); });
  record("bound-chain", function () { function f() { return this.v + [].slice.call(arguments).join(""); } return f.bind({ v: 1 }, 2).bind({ v: 9 }, 3)(4); });
  record("bound-new", function () { function P(a, b) { this.s = a + b; } var B = P.bind({}, 1); var p = new B(2); return p.s + ":" + (p instanceof P); });
  record("call-receivers", function () { function sloppy() { return typeof this; } function strict() { "use strict"; return typeof this; } return [sloppy.call(1), strict.call(1), sloppy.call(null), strict.call(null), strict.call()].join(); });
  record("call-of-call", function () { function f(a) { return this + a; } return Function.prototype.call.call(f, "t", "u"); });
  record("apply-holes", function () {
    Object.defineProperty(Array.prototype, 1, { configurable: true, get: function () { return "proto"; } });
    try { return (function (a, b, c) { return [a, b, c].join("-"); }).apply(null, [10, , 30]); } finally { delete Array.prototype[1]; }
  });
  record("apply-shapes", function () { function f() { return arguments.length + ":" + [].join.call(arguments); } return [f.apply(null), f.apply(null, null), f.apply(null, { length: 2, 0: "a" }), f.apply(null, "")].join("/"); });
  record("apply-shapes-ok", function () { function f() { return arguments.length + ":" + [].join.call(arguments); } return [f.apply(null), f.apply(null, null), f.apply(null, { length: 2, 0: "a" }), f.apply(null, [1, 2])].join("/"); });
  record("apply-arguments", function () { function f(a, b) { return a + b; } function g() { return f.apply(this, arguments); } return g(3, 4); });
  record("not-callable", function () { return Function.prototype.call.call(1); });
  class A { constructor(v) { this.v = v; } m() { return "A" + this.v; } get g() { return "g" + this.v; } static s() { return "S" + (this === B); } }
  class B extends A { f = this.v + 1; constructor(v, twice) { super(v); if (twice) super(v); } m() { return "B" + super.m() + super.g; } static s() { return super.s(); } }
  record("super-method", function () { return new B(1).m() + B.s(); });
  record("super-retargeted", function () { class C extends A { m() { return super.m(); } } var c = new C(2); var first = c.m(); Object.setPrototypeOf(C.prototype, { m() { return "new" + this.v; } }); return first + c.m(); });
  record("derived-fields", function () { var b = new B(3); return b.f + ":" + Object.keys(b).join(); });
  record("super-twice", function () { return new B(1, true); });
  record("derived-returns", function () { class C extends A { constructor(r) { super(1); return r; } } var o = {}; var out = [new C(o) === o, new C(undefined).v]; try { new C(1); } catch (e) { out.push(e.name); } return out.join(); });
  record("this-before-super", function () { class C extends A { constructor() { this.x = 1; super(); } } return new C(); });
  record("super-in-arrow", function () { class C extends A { constructor() { const init = () => super(5); init(); } m() { return (() => super.m())(); } } return new C().m(); });
  record("new-target", function () { class P { constructor() { this.t = new.target.name; } } class Q extends P {} return new Q().t + new P().t; });
  return log.join("|");
})()
