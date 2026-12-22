(function () {
  var log = [];
  function show(value) { return typeof value === "symbol" ? "symbol" : typeof value === "object" && value !== null ? JSON.stringify(value) : String(value); }
  function record(label, run) {
    var out = [];
    for (var i = 0; i < 4; i++) {
      try { out.push(show(run(i))); } catch (e) { out.push("throw " + (e && e.name !== undefined ? e.name : show(e))); }
    }
    log.push(label + "=" + out.join("|"));
  }
  function add(a, b) { return a + b; }
  function self() { return this; }
  function boom(v) { throw v; }
  var strictSelf = function () { "use strict"; return this; };
  var bound = add.bind(null, 10), chain = bound.bind(null, 5), boundBoom = boom.bind(null, "bound");
  var boundMax = Math.max.bind(null, 3), boundAbs = Math.abs.bind(null), holder = { m: bound, abs: boundAbs, max: boundMax, boom: boundBoom };
  record("bound-local", function (i) { var f = bound; return f(i) + "," + f(i, 1) + "," + f(i + 1); });
  record("bound-captured", function (i) { let f = bound; var g = () => f(i); return g() + chain(); });
  record("bound-method", function (i) { return holder.m(i) + holder.abs(-i) + holder.max(i, 9); });
  record("bound-native", function (i) { var f = boundMax; var s = Symbol(); return [f(i), f(i, 7), f(), f(1, 2, 3, 4, 5), f("4"), boundAbs(-i), boundAbs({ valueOf() { return -i; } })].join(); });
  record("bound-native-throws", function () { var f = boundMax; return f(Symbol()); });
  record("bound-discarded", function (i) { var n = 0; var f = function (k) { n += k; return {}; }.bind(null, i); f(); f(5); holder.m(1); return n; });
  record("bound-throws", function (i) { var out = []; try { out.push(boundBoom()); } catch (e) { out.push(e); } finally { out.push(i); } try { holder.boom(); } catch (e) { out.push(e); } return out.join(); });
  record("bound-replaced", function (i) { var f = function () { f = add.bind(null, 100); return "first"; }.bind(null); return f() + f(i); });
  record("bound-method-replaced", function () { var o = {}; o.m = function (v) { o.m = function () { return "second"; }; return "first" + v; }.bind(null, 1); return o.m() + o.m(); });
  record("bound-receivers", function () { return [typeof self.bind(1)(), typeof strictSelf.bind(1)(), self.bind(null)() === globalThis, strictSelf.bind(null)() === null, self.bind(holder)() === holder].join(); });
  record("call", function (i) { return [add.call(null, i, 1), add.call(null, i), add.call(null), add.call(), add.call(null, i, 1, 2, 3), bound.call(0, i), chain.call()].join(); });
  record("call-receivers", function (i) { return [typeof self.call(i), typeof strictSelf.call(i), self.call() === globalThis, strictSelf.call(undefined) === undefined, self.call(holder) === holder, typeof self.call("s")].join(); });
  record("call-throws", function (i) { try { return boom.call(null, { i }); } catch (e) { return e.i + "caught"; } });
  record("call-target-kinds", function (i) { function* g(a) { yield a; } class C {} var out = [g.call(null, i).next().value, (() => i).call(), Math.abs.call(null, -i)]; try { C.call(null); } catch (e) { out.push(e.name); } return out.join(); });
  record("apply", function (i) { var list = [i, 2]; return [add.apply(null, list), add.apply(null, [i]), add.apply(null, []), add.apply(null, null), add.apply(), list.length, bound.apply(null, list), add.apply(null, [i, 1, 2, 3])].join(); });
  record("apply-list-kinds", function (i) { var holes = [i, , 3]; var getter = [1, 2]; Object.defineProperty(getter, 0, { get() { return i * 10; } }); return [add.apply(null, holes), add.apply(null, getter), add.apply(null, { length: 2, 0: i, 1: "x" })].join(); });
  record("apply-list-shared", function (i) { var list = [i, i]; function f(a, b) { list.length = 0; list.push("gone"); return a + b + list.length; } return f.apply(null, list); });
  record("reflect-apply", function (i) { return [Reflect.apply(add, null, [i, 1]), Reflect.apply(self, holder, []) === holder, Reflect.apply(bound, null, [i])].join() + Reflect.apply(add, null, [i, 1], 5); });
  record("reflect-apply-bad", function () { return Reflect.apply(add, null); });
  record("forward-arguments", function (i) { function g(a, b) { return add.apply(this, arguments); } return g(i, 1) + "," + g(i) + "," + g(i, 1, 2, 3); });
  record("forward-mapped", function (i) { function g(a, b) { a = "x"; return add.apply(null, arguments); } return g(i, 1) + g(i); });
  record("forward-strict", function (i) { function g(a, b) { "use strict"; a = "x"; return add.apply(null, arguments); } return g(i, 1); });
  record("forward-captured", function (i) { function g(a, b) { var get = () => a; a = i + 5; return add.apply(null, arguments) + "," + get(); } return g(i, 1); });
  record("forward-rest", function (i) { function r(...v) { return v.join("+"); } function g() { return r.apply(null, arguments); } return g(i, 1, 2, 3) + g(); });
  record("forward-throws", function (i) { function g() { try { return boom.apply(null, arguments); } catch (e) { return "caught" + e + arguments.length; } } return g(i, 2); });
  record("getter-unwinds", function (i) { var o = { get x() { if (i & 1) { throw "odd" + i; } return i; } }; var s = "kept"; for (var k = 0; k < 3; k++) { try { s = o.x; s += "ok"; } catch (e) { s += e; } finally { s += "f"; } } return s; });
  record("getter-method", function (i) { var o = { n: i, get f() { return function (v) { return this.n + v; }; } }; var t = { n: i * 2, get f() { return o.f; }, run() { return this.f(1) + this.f(2); } }; var s = 0; for (var k = 0; k < 3; k++) { s += o.f(k) + t.run(); } return s; });
  record("getter-method-throws", function () { var o = { get f() { return 1; } }; for (var k = 0; k < 3; k++) { try { o.f(); } catch (e) { if (k === 2) { return e.name; } } } });
  record("getter-uninitialized", function () { var o = { get x() { return 1; } }; var out = []; for (var k = 0; k < 3; k++) { try { v = o.x; let v; } catch (e) { out.push(e.name); } } return out.join(); });
  record("getter-captured", function (i) { var o = { get x() { return i; } }; let v = 0; var get = () => v; for (var k = 0; k < 3; k++) { v = o.x + k; } return get(); });
  record("getter-replaced", function () { var o = { get x() { Object.defineProperty(o, "x", { get() { return "new"; }, configurable: true }); return "old"; } }; Object.defineProperty(o, "x", { configurable: true }); var out = ""; for (var k = 0; k < 3; k++) { out += o.x; } return out; });
  record("setter-value", function (i) { var o = { set x(v) { this.y = v; return "ignored"; } }; var r = 0, q; for (var k = 0; k < 3; k++) { r += (o.x = i + k); q = o.x = k; } return r + "," + q + "," + o.y; });
  record("setter-throws", function (i) { var o = { set x(v) { throw "s" + v; } }; var s = "kept"; for (var k = 0; k < 3; k++) { try { s = (o.x = k); } catch (e) { s += e; } } return s; });
  record("setter-reassigns", function (i) { var o = { set x(v) { o = { x: "plain" }; v = null; } }; var kept = (o.x = i); return kept + "," + o.x; });
  record("setter-this", function (i) { function P() { this.v = i; this.w = i + 1; } Object.defineProperty(P.prototype, "v", { set(x) { this.u = x; } }); var p = new P(); return JSON.stringify(p) + Object.hasOwn(p, "v"); });
  record("super-members", function (i) { class A { m(v) { return this.n + v; } get g() { return this.n; } static s() { return this.k; } } class B extends A { constructor() { super(); this.n = i; } m(v) { return super.m(v) + super.g; } later() { return () => super.m(1); } static s() { return super.s() + 1; } } B.k = i; var b = new B(); var s = 0; for (var k = 0; k < 3; k++) { s += b.m(k) + b.later()() + B.s(); } return s; });
  record("super-swapped", function (i) { var base = { m() { return "a"; } }; var o = { __proto__: base, m() { return super.m() + super.x; } }; var out = ""; for (var k = 0; k < 3; k++) { out += o.m(); base.m = function () { return "b" + this.t; }; o.t = k; if (k === 1) { Object.setPrototypeOf(o, { m() { return "c"; }, get x() { return this.t; } }); } } return out; });
  record("super-null", function () { var o = { __proto__: null, m() { return super.x; } }; return o.m(); });
  record("private", function (i) { class P { #f = i; #m(v) { return this.#f + v; } get #g() { return this.#f * 2; } set #g(v) { this.#f = v; } static #s = 1; static bump() { return P.#s++ + P.#s; } run(o) { this.#f += 1; this.#g = this.#g + 1; var r = (this.#g = 7); this.#f ??= 5; return [this.#m(1), this.#g, r, o.#f, #f in o].join(); } } var p = new P(), q = new P(); return p.run(q) + P.bump() + q.run(p) + P.bump(); });
  record("private-errors", function (i) { class P { #f = 1; #m() {} get #g() { return 1; } set #s(v) {} static f(o) { return o.#f; } static w(o) { o.#f = 1; } static m(o) { o.#m = 1; } static g(o) { o.#g = 1; } static s(o) { return o.#s; } } var out = []; var p = new P(); [[P.f, {}], [P.f, 1], [P.w, {}], [P.w, null], [P.m, p], [P.g, p], [P.s, p], [P.f, new Proxy(p, {})]].forEach(function (c) { try { out.push(c[0](c[1])); } catch (e) { out.push(e.name); } }); return out.join(); });
  record("private-throws", function (i) { class P { #n = i; get #g() { throw this.#n; } set #g(v) { throw v; } run() { var s = ""; for (var k = 0; k < 3; k++) { try { s += this.#g; } catch (e) { s += "g" + e; } try { this.#g = k; } catch (e) { s += "s" + e; } } return s; } } return new P().run(); });
  record("private-nested", function (i) { class A { #x = i; #y = 1; inner() { var outer = this; return new (class B { #x = "b"; read() { return this.#x + outer.#y + (() => outer.#y)(); } })().read(); } own() { return this.#x; } } var a = new A(); return a.inner() + a.own(); });
  record("private-key-region", function (i) { class A { #x = "k" + i; make() { var self = this; return class B { #x = "inner"; [self.constructor.key(self)]() { return this.#x; } }; } static key(o) { return o.#x; } } var a = new A(); return Object.getOwnPropertyNames(a.make().prototype).join(); });
  record("recursion", function () { var depth = 0; var o = { get x() { depth++; return this.x; } }; try { return o.x; } catch (e) { return (e instanceof RangeError || e.name === "InternalError") && depth > 50; } });
  record("recursion-bound", function () { var depth = 0; var f = function () { depth++; return f(); }.bind(null); try { f(); } catch (e) { return (e instanceof RangeError || e.name === "InternalError") && depth > 50; } });
  record("recursion-call", function () { var depth = 0; function f() { depth++; return f.call(null); } try { f(); } catch (e) { var first = depth; depth = 0; try { var g = function () { depth++; return g.apply(null, []); }; g(); } catch (e2) { return first > 50 && depth > 50; } } });
  record("generator", function (i) { var o = { get x() { return i; }, set x(v) { i = v; } }; function* g() { for (var k = 0; k < 3; k++) { yield o.x + bound(k) + add.call(null, 1, 2) + add.apply(null, [k, k]); o.x = k; } } return [...g()].join(); });
  record("generator-method", function (i) { class A { m(v) { return v; } get p() { return i; } } class B extends A { #x = 2; *g() { yield super.m(1); yield super.p; yield this.#x; this.#x = 5; yield this.#x; } } return [...new B().g()].join(); });
  record("proxies", function (i) { var calls = 0; var p = new Proxy(add, { apply(t, r, a) { calls++; return a.length; } }); return [p.call(null, 1, 2), p.apply(null, [1]), p.bind(null, 1)(2), Reflect.apply(p, null, []), calls, add.apply(null, new Proxy([i, 1], {}))].join(); });
  record("proxied-accessor", function (i) { var o = new Proxy({ get x() { return this === o; } }, {}); var c = Object.create(o); return [o.x, o.x, c.x].join(); });
  record("sloppy-primitive", function () { Object.defineProperty(Number.prototype, "warm", { configurable: true, get: function () { return typeof this; }, set: function (v) { log.push("set " + typeof this); } }); try { var n = 5, out = []; for (var k = 0; k < 2; k++) { out.push(n.warm); n.warm = 1; } return out.join(); } finally { delete Number.prototype.warm; } });
  record("callback-mix", function (i) { var o = { k: i, get list() { return [3, 1, 2]; } }; return o.list.map(function (v) { return add.call(null, this.k, v); }, o).sort(function (a, b) { return Reflect.apply(function (x, y) { return x - y; }, null, [a, b]); }).join(); });
  return log.join("\n");
})()
