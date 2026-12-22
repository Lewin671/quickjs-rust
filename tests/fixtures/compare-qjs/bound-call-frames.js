(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = String(run()); } catch (e) { outcome = "throw " + (e && e.name !== undefined ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  function show(a, b, c) { return [a, b, c, arguments.length].join(); }
  record("order", function () { return [show.bind(null)(1), show.bind(null, 1)(2), show.bind(null, 1, 2)(3, 4), show.bind(null, 1, 2, 3, 4)()].join("|"); });
  record("chain", function () { return show.bind(null, 1).bind(null, 2).bind(null)(3, 4); });
  record("long-chain", function () { var f = show; for (var i = 0; i < 40; i++) { f = f.bind(null, i); } return f("tail"); });
  record("rest", function () { function f(a, ...r) { return a + ":" + r.join(); } return f.bind(null, 1, 2)(3, 4) + "/" + f.bind(null)(); });
  record("defaults", function () { function f(a, b = a + 1, { c = b } = {}) { return a + b + c; } return f.bind(null, 1)() + ":" + f.bind(null, 1)(undefined, { c: 5 }); });
  record("captured-parameter", function () { function f(a, b) { return () => a + b; } return f.bind(null, 1)(2)(); });
  record("mapped-arguments", function () { function f(a, b) { a = 9; arguments[1] = 8; return a + "," + arguments[0] + "," + b; } return f.bind(null, 1)(2); });
  record("duplicate-parameters", function () { return Function("a", "b", "a", "return a + '/' + b").bind(null, 1)(2, 3); });
  record("receivers", function () {
    function sloppy() { return typeof this; } function strict() { "use strict"; return typeof this; }
    return [sloppy.bind(1)(), strict.bind(1)(), sloppy.bind(null)(), strict.bind(null)(), sloppy.bind(Symbol())(), strict.bind()()].join();
  });
  record("outer-this-ignored", function () { function f() { return this.v; } var o = { v: "own", m: f.bind({ v: "bound" }) }; return o.m() + "," + f.bind({ v: 1 }).bind({ v: 2 })(); });
  record("arrow", function () { return (function () { return ((a) => this.v + a).bind({ v: 9 }, 1)(); }).call({ v: 3 }); });
  record("call-of-bound", function () { return show.bind(null, 1).call("ignored", 2) + "/" + show.bind(null, 1).apply("ignored", [2, 3]); });
  record("bound-call", function () { function f(a) { return this + a; } var uncurried = Function.prototype.call.bind(f); return uncurried("t", "a"); });
  record("bound-apply", function () { return Function.prototype.apply.bind(show, null)([1, 2]); });
  record("native", function () { return Math.max.bind(null, 3)(2, 5) + "," + [].slice.bind([1, 2, 3], 1)(); });
  record("new", function () { function P(a, b) { this.s = a + b; this.t = new.target === P; } var B = P.bind({}, 1).bind(null, 2); var p = new B(5); return p.s + "," + p.t + "," + (p instanceof B); });
  record("new-class", function () { class C { constructor(...a) { this.a = a.join(); this.n = new.target.name; } } class D extends C { constructor(a) { super(a, 1); } } return [new (C.bind(null, 1))(2).a, new (D.bind(null, 7))().a, new (D.bind(null, 7))().n].join("|"); });
  record("reflect-new-target", function () { function P() { this.t = new.target.name; } function Q() {} return Reflect.construct(P.bind(null), [], Q).t; });
  record("class-call", function () { return (class {}).bind(null)(); });
  record("proxy", function () { var p = new Proxy(show, { apply(t, self, args) { return "trap:" + self + ":" + args.join(); } }); return p.bind("s", 1)(2); });
  record("plain-proxy", function () { return new Proxy(show, {}).bind(null, 1)(2); });
  record("revoked", function () { var r = Proxy.revocable(show, {}); var b = r.proxy.bind(null, 1); r.revoke(); return b(2); });
  record("generator", function () { function* g(a, b) { yield a; yield b; } return [...g.bind(null, 1)(2)].join(); });
  record("async", function () { async function f(a) { throw a; } var p = f.bind(null, 1)(); p.catch(function () {}); return p instanceof Promise; });
  record("overflow", function () { function f(n) { return b(n + 1); } var b = f.bind(null); try { b(0); } catch (e) { return e instanceof RangeError || e.constructor.name; } });
  record("throw-through", function () { function f(a, b) { try { if (b) { throw a + b; } return "no"; } finally { a = 0; } } var g = f.bind(null, 1); try { g(0); return g(2); } catch (e) { return "caught " + e; } });
  record("finally-return", function () { function f(a) { try { return a; } finally { log.push("fin" + a); } } return f.bind(null, 4)(); });
  record("spread", function () { return show.bind(null, ...[1, 2])(...[3, 4]); });
  record("discarded", function () { var n = 0; function f(a) { n += a; return {}; } var g = f.bind(null, 2); for (var i = 0; i < 5; i++) { g(); } return n; });
  record("callback", function () { return [1, 2].map(function (a, b) { return this.k + a + b; }.bind({ k: 10 }, 1)).join(); });
  record("many-arguments", function () { var list = []; for (var i = 0; i < 300; i++) { list.push(i); } function f(a) { return a + arguments.length + arguments[299]; } return f.bind(null, ...list)(1, 2); });
  return log.join("\n");
})()
