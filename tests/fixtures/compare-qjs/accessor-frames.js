(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = String(run()); } catch (e) { outcome = "throw " + (e && e.name !== undefined ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  function twice(run) { return run() + "/" + run(); }
  var counter = { n: 0, get next() { return ++this.n; }, set next(v) { this.n = v; return "ignored"; } };
  record("read-forms", function () { counter.n = 0; var key = "next"; var { next } = counter; return [counter.next, counter[key], next, counter.next + counter.next, `${counter.next}`, -counter.next, counter?.next].join(); });
  record("operand-order", function () { counter.n = 0; var i = 10; return (i + counter.next) + "," + (counter.next - i) + "," + [i, counter.next, i].join() + "," + (counter.next < counter.next); });
  record("compound", function () { counter.n = 5; counter.next += 10; var a = counter.n; counter.next++; var b = counter.n; var old = counter.next--; return [a, b, old, counter.n, counter.next ||= 9, counter.n, counter.next &&= 40, counter.n].join(); });
  record("into-local", function () { let a; var b = 1; counter.n = 0; for (let i = 0; i < 3; i++) { a = counter.next; b = counter.next; } return a + "," + b; });
  record("into-parameter", function () { return (function (p) { p = counter.next; return p + arguments[0]; })(1) > 2; });
  record("into-const", function () { return twice(function () { const c = 1; try { c = counter.next; } catch (e) { return e.name + c; } }); });
  record("into-captured", function () { return twice(function () { let y = 1; var read = function () { return y; }; counter.n = 3; y = counter.next; return read() + "" + y; }); });
  record("into-uninitialized", function () { return twice(function () { var o = { get v() { return 1; } }; try { z = o.v; let z; } catch (e) { return e.name; } }); });
  record("into-global", function () { globalThis.accessorTarget = 0; counter.n = 6; accessorTarget = counter.next; var r = globalThis.accessorTarget; delete globalThis.accessorTarget; return r; });
  record("setter-value", function () { return twice(function () { var o = { set x(v) { this.y = v; return 99; } }; var r = (o.x = 7); var k = "x"; var q = (o[k] = 8); return [r, q, o.y].join(); }); });
  record("setter-aliases", function () { var o = { set x(v) { this.y = v; } }; var keep = o; o = (o.x = 3); return o + "," + keep.y; });
  record("setter-only", function () { return twice(function () { "use strict"; var o = { set x(v) {} }; o.x = 1; return o.x; }); });
  record("getter-only", function () { return twice(function () { var o = { get x() { return 1; } }; o.x = 2; return o.x; }) + (function () { "use strict"; var o = { get x() { return 1; } }; try { o.x = 2; } catch (e) { return e.name; } })(); });
  record("inherited", function () { class A { constructor() { this.v = 1; } get x() { return this.v; } set x(v) { this.v = v * 2; } } class B extends A {} class C extends B { get x() { return "C" + super.x; } } var b = new B(); b.x = 4; var c = new C(); c.x = 9; return b.x + "," + c.x + "," + Object.keys(b).join(); });
  record("shadowed", function () { var proto = { get x() { return "p"; }, set x(v) { this.hit = v; } }; var o = Object.create(proto); function put(o) { o.x = 1; return o.x; } var a = put(o); Object.defineProperty(o, "x", { value: 5, writable: true }); return [a, o.hit, put(o), o.hit].join(); });
  record("prototype-swap", function () { var o = Object.create({ get x() { return "a"; }, set x(v) { this.a = v; } }); function use() { o.x = 1; return o.x; } var out = [use(), use()]; Object.setPrototypeOf(o, { get x() { return "b"; }, set x(v) { this.b = v; } }); out.push(use()); Object.setPrototypeOf(o, {}); out.push(use()); return out.join() + Object.keys(o).join(); });
  record("redefines-itself", function () { var o = { get x() { Object.defineProperty(this, "x", { value: "fixed", configurable: true, writable: true }); return "first"; } }; function read() { return o.x; } return [read(), read(), read()].join(); });
  record("setter-redefines", function () { var o = { set x(v) { Object.defineProperty(this, "x", { value: v, writable: true, configurable: true }); } }; function put(v) { o.x = v; return o.x; } return [put(1), put(2)].join(); });
  record("deletes-holder", function () { var o = { get x() { delete this.x; return "x" in this; } }; return [o.x, o.x].join(); });
  record("receivers", function () {
    var own = { sloppy: { configurable: true, get: function () { return typeof this; }, set: function (v) { v.kind = typeof this; } }, strict: { configurable: true, get: function () { "use strict"; return typeof this; }, set: function (v) { "use strict"; v.kind = typeof this; } } };
    var seen = {};
    Object.defineProperties(Number.prototype, own); Object.defineProperties(String.prototype, own); Object.defineProperties(Symbol.prototype, own);
    try { return [5, "s", Symbol()].map(function (p) { var out = [p.sloppy, p.strict]; p.sloppy = seen; out.push(seen.kind); p.strict = seen; out.push(seen.kind); return out.join("."); }).join(); }
    finally { [Number, String, Symbol].forEach(function (c) { delete c.prototype.sloppy; delete c.prototype.strict; }); }
  });
  record("arguments", function () { var o = { get g() { return arguments.length; }, set s(v) { this.n = arguments.length + ":" + arguments[0]; } }; o.s = 4; return o.g + "," + o.n; });
  record("closures", function () { var o = { get g() { let n = 1; return () => ++n; }, set s(v) { this.f = () => v++; } }; var f = o.g; f(); o.s = 3; o.f(); return f() + "," + o.f() + "," + o.g(); });
  record("parameters", function () { var o = { set d(v = "dflt") { this.v = v; }, set p({ a, ...r }) { this.v = a + Object.keys(r).join(); } }; o.d = undefined; var x = o.v; o.p = { a: 1, b: 2 }; return x + "," + o.v; });
  record("throws", function () { var o = { get g() { throw "g"; }, set s(v) { throw v; } }; var out = []; for (var i = 0; i < 2; i++) { try { out.push(o.g); } catch (e) { out.push(e); } finally { out.push("f"); } try { o.s = i; } catch (e) { out.push(e); } } return out.join(); });
  record("finally-return", function () { var o = { get g() { try { return "try"; } finally { log.push("cleanup"); } } }; return o.g; });
  record("through-callbacks", function () { var o = { n: 1, get list() { return [1, 2].map(function (v) { return v + this.n; }, this); } }; return o.list.join(); });
  record("in-generator", function () { function* g() { yield counter.next; counter.next = 20; yield counter.next; } counter.n = 0; return [...g()].join(); });
  record("accessor-kinds", function () { var o = {}; Object.defineProperty(o, "bound", { get: function () { return this.v; }.bind({ v: "b" }) }); Object.defineProperty(o, "native", { get: Function.prototype.call.bind(Array.prototype.join, [1, 2]) }); Object.defineProperty(o, "arrow", { get: () => "a" }); return [o.bound, o.native, o.arrow].join("|"); });
  record("exotic-holders", function () { var p = new Proxy({ get x() { return this === p; } }, {}); var h = Object.create(p); return p.x + "," + h.x; });
  record("function-holder", function () { class S { static get x() { return this.v; } static set x(v) { this.v = v; } } class T extends S {} T.x = 5; return T.x + "," + S.x + "," + Object.hasOwn(T, "v"); });
  record("array-holder", function () { class L extends Array { get last() { return this[this.length - 1]; } set last(v) { this[this.length - 1] = v; } } var l = L.of(1, 2); l.last = 9; return l.last + "," + l.join(); });
  record("string-wrapper", function () { var s = new String("ab"); var hits = 0; Object.setPrototypeOf(s, { set length(v) { hits++; }, set 0(v) { hits++; }, set 5(v) { hits++; } }); s.length = 5; s[0] = "z"; var k = "0"; s[k] = "z"; k = "5"; s[k] = "z"; k = "length"; s[k] = 1; return hits + "," + s.length; });
  record("typed-array", function () { var t = new Uint8Array(2); var hits = 0; Object.setPrototypeOf(t, { set extra(v) { hits++; }, get extra() { return "e"; }, set Infinity(v) { hits++; } }); t.extra = 1; t.Infinity = 1; var k = "Infinity"; t[k] = 1; return hits + t.extra; });
  record("frozen", function () { var o = Object.freeze({ get x() { return 1; }, set x(v) { log.push("set" + v); } }); o.x = 2; return o.x; });
  record("symbol-key", function () { var s = Symbol(); var o = { get [s]() { return "sg"; }, set [s](v) { this.v = v; } }; o[s] = 1; return o[s] + o.v; });
  record("index-key", function () { var o = { get 0() { return "zero"; }, set 1(v) { this.v = v; } }; o[1] = 2; return o[0] + o.v; });
  record("polymorphic", function () { var shapes = [{ get x() { return 1; } }, { a: 1, get x() { return 2; } }, { b: 1, x: 3 }, { c: 1, d: 1, get x() { return 4; } }, { e: 1, f: 1, g: 1, get x() { return 5; } }, Object.create({ get x() { return 6; } })]; var sum = ""; for (var r = 0; r < 2; r++) { shapes.forEach(function (s) { sum += s.x; }); } return sum; });
  record("polymorphic-set", function () { var out = []; function put(o, v) { o.x = v; } var shapes = [{ set x(v) { out.push("a" + v); } }, { x: 0 }, { k: 1, set x(v) { out.push("b" + v); } }, {}, Object.create({ set x(v) { out.push("c" + v); } })]; for (var r = 0; r < 3; r++) { shapes.forEach(function (o) { put(o, r); }); } return out.join() + shapes[1].x + shapes[3].x; });
  return log.join("\n");
})()
