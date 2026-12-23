(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = String(run()); } catch (e) { outcome = "throw " + (e && e.name !== undefined ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  function show(a, b, c) { return [a, b, c, arguments.length].join(); }
  function tail(a, ...r) { return a + ":" + r.join(); }
  function two(a, b) { return a + "" + b; }
  record("lengths", function () { return [show.apply(null, []), show.apply(null, [1]), show.apply(null, [1, 2, 3, 4]), tail.apply(null, [1, 2, 3]), two.apply(null, [1, 2, 3])].join("|"); });
  record("no-list", function () { return [show.apply(), show.apply(null), show.apply(null, null), show.apply(null, undefined), show.call()].join("|"); });
  record("extra-operands", function () { return show.apply(null, [1], 2, 3); });
  record("holes", function () {
    Object.defineProperty(Array.prototype, 1, { configurable: true, get: function () { return "proto"; } });
    try { return show.apply(null, [1, , 3]); } finally { delete Array.prototype[1]; }
  });
  record("element-getter", function () { var a = [1, 2, 3]; Object.defineProperty(a, 1, { get: function () { a[2] = "late"; return "got"; } }); return show.apply(null, a); });
  record("shrinking-getter", function () { var a = [1, 2, 3]; Object.defineProperty(a, 0, { get: function () { a.length = 1; return "got"; } }); return show.apply(null, a); });
  record("iterator-unused", function () { var a = [1, 2]; a[Symbol.iterator] = function () { throw new Error("not iterable"); }; return show.apply(null, a); });
  record("subclass", function () { class L extends Array {} return show.apply(null, L.of(4, 5)); });
  record("array-like", function () { return show.apply(null, { length: 2, 0: "a", 1: "b" }) + "|" + show.apply(null, new Uint8Array([7, 8])); });
  record("bad-lists", function () { return [1, "ab", true, Symbol()].map(function (list) { try { return show.apply(null, list); } catch (e) { return e.name; } }).join(); });
  record("aliased-list", function () { var a = [1, 2]; function f(x, y) { a[0] = "changed"; a.length = 0; return x + "," + y; } return f.apply(null, a); });
  record("list-kept", function () { var a = [{ n: 1 }]; function f(x) { x.n++; x = null; } f.apply(null, a); return a[0].n + "," + a.length; });
  record("receivers", function () {
    function sloppy() { return typeof this; } function strict() { "use strict"; return typeof this; }
    return [sloppy.apply(1), strict.apply(1), sloppy.apply(null, []), strict.apply(null, []), sloppy.call("s", 1), strict.call("s", 1)].join();
  });
  record("arrow", function () { return (function () { return [((a) => this.v + a).call({ v: 9 }, 1), ((a) => this.v + a).apply({ v: 9 }, [2])].join(); }).call({ v: 3 }); });
  record("class", function () { return (class {}).apply(null, []); });
  record("not-callable", function () { return Function.prototype.apply.call({}, null, []); });
  record("own-apply", function () { function f() { return "f"; } f.apply = function (t, l) { return "own" + l.length; }; f.call = function () { return "call" + arguments.length; }; return f.apply(null, [1]) + f.call(1, 2); });
  record("nested", function () { return Function.prototype.apply.call(show, null, [1, 2]) + "|" + Function.prototype.call.apply(show, [null, 3]) + "|" + Reflect.apply(show, null, [4, 5]); });
  record("proxy", function () { return new Proxy(show, {}).apply(null, [1]) + "|" + new Proxy(show, { apply() { return "trap"; } }).call(null, 1); });
  record("generator", function () { function* g(a, b) { yield a + b; } return g.apply(null, [1, 2]).next().value + g.call(null, 3, 4).next().value; });
  record("throw", function () { function f(a) { try { throw a; } finally { a = 0; } } try { f.apply(null, [5]); } catch (e) { return "caught " + e; } });
  record("arguments", function () { function g() { return show.apply(this, arguments); } return [g(), g(1), g(1, 2, 3, 4)].join("|"); });
  record("arguments-rest", function () { function g(a) { return tail.apply(this, arguments); } return g(1, 2, 3); });
  record("arguments-mapped", function () { function g(a, b) { a = "x"; return show.apply(null, arguments); } return g(1, 2, 3); });
  record("arguments-strict", function () { function g(a, b) { "use strict"; a = "x"; return show.apply(null, arguments); } return g(1, 2, 3); });
  record("arguments-long", function () { function g() { return show.apply(null, arguments); } return g(1, 2, 3, 4, 5, 6, 7, 8, 9, 10); });
  record("arguments-materialized", function () { function g(a) { arguments[0] = "w"; arguments.length = 1; return show.apply(null, arguments); } return g(1, 2); });
  record("arguments-shadowed", function () { function g() { var arguments = [7]; return show.apply(null, arguments); } return g(1, 2); });
  record("arguments-this", function () { function m() { return this.v + arguments.length; } var o = { v: 1, m() { return m.apply(this, arguments); } }; return o.m(1, 2); });
  return log.join("\n");
})()
