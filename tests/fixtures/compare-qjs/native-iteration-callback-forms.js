(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = String(run()); } catch (e) { outcome = "throw " + (e instanceof Error ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  record("hoisted var is fresh in every call", function () { return [1, 2, 3].map(function (v) { if (v === 2) var kept = v; return typeof kept; }); });
  record("hoisted var after an early return", function () { return [1, 2, 3, 4].map(function (v) { var seen = local; if (v % 2) { var local = { v: v }; return seen === undefined; } local = v; return seen; }); });
  record("closures capture their own bindings", function () { return [1, 2, 3].map(function (v, i) { var w = v * 2; let x = w + i; const y = x + 1; return function () { return [v++, w++, x++, y].join("."); }; }).map(function (f) { f(); return f(); }).join("|"); });
  record("closures in a loop in the callback", function () { var fs = []; [1, 2].forEach(function (v) { for (let i = 0; i < 2; i++) fs.push(function () { return v * 10 + i; }); }); return fs.map(function (f) { return f(); }); });
  record("captured by eval", function () { return [1, 2, 3].map(function (v) { var w = v + 1; return eval("w += v; (function () { return w; })")(); }); });
  record("eval declares a var", function () { return [1, 2, 3].map(function (v) { var before = typeof added; if (v === 1) eval("var added = v"); return before + typeof added; }); });
  record("with scope", function () { var o = { v: "scope", n: 0 }, r = []; with (o) { [1, 2].forEach(function (x) { r.push(v + n); n++; }); } delete o.v; return r.join() + o.n; });
  record("arguments", function () { return [5, 6].map(function (a) { arguments[0] = a + 1; return [a, arguments.length, arguments[1], typeof arguments[2], arguments.callee.name].join("."); }); });
  record("kept arguments", function () { var kept = []; [5, 6].forEach(function (a) { kept.push(arguments); a = "changed"; }); return kept.map(function (k) { return k[0] + k[1] + (k[2].length); }); });
  record("strict arguments", function () { return [5, 6].map(function (a) { "use strict"; a = 9; return arguments[0] + typeof this; }, "t"); });
  record("more parameters than arguments", function () { return [1, 2].map(function (a, b, c, d, e) { var r = [a, b, c.length, d, e].join("."); d = e = a; return r; }); });
  record("rest and defaults", function () { return [undefined, 2].map(function (a = 7, ...rest) { return a + ":" + rest.length + rest[0]; }); });
  record("destructuring", function () { return [{ a: 1 }, { a: undefined, b: 3 }, null].map(function ({ a = 5, b } = {}) { return a + "" + b; }); });
  record("this", function () { var o = { n: 2 }; return [[1, 2].map(function (v) { return v * this.n; }, o), [1].map(function () { return this === globalThis; }), [1].map(function () { "use strict"; return this; }, 0), [1, 2].map(function () { return typeof this + (this == 4); }, 4), [1].map(() => this === undefined)].join("|"); });
  record("method, bound, native, proxy, class", function () {
    var trapped = [], proxy = new Proxy(function (v) { return v * 3; }, { apply: function (t, self, args) { trapped.push(args.length + typeof self); return t.apply(self, args); } });
    var results = [[1, 2].map(proxy), ["1", "2", "3"].map(parseInt), [1, 4].map(Math.sqrt), [1, 2].map({ m(v) { return v + 1; } }.m), [1, 2].map(function (a, b) { return this.k + a + b; }.bind({ k: "k" }, 3)), trapped];
    try { [1].map(class { }); } catch (e) { results.push(e.name); }
    return results.join("|");
  });
  record("generator callbacks", function () { return [1, 2].map(function* (v) { yield v; yield v * 2; }).map(function (g) { return [...g].join("+"); }); });
  record("async callbacks", function () { return [1, 2].map(async function (v) { await v; return v; }).map(function (p) { return p instanceof Promise; }); });
  record("in a generator", function () { function* g() { var seen = []; for (var i = 0; i < 2; i++) { [1, 2].forEach(function (v) { seen.push(v + i); }); yield seen.join("."); } } return [...g()]; });
  record("generator resumed in callbacks", function () { var g = (function* () { var n = 0; for (;;) n += yield n; })(); g.next(); return [1, 2, 3].map(function (v) { return g.next(v).value; }); });
  record("nested with the same callback", function () { var depth = 0; function f(v) { var own = v; if (depth < 3) { depth++; [v * 10, v * 10 + 1].forEach(f); depth--; } total.push(own + ":" + v); } var total = []; [1, 2].forEach(f); return total.length + total.slice(0, 9).join(); });
  record("recursion with reduce", function () { function sum(t) { return Array.isArray(t) ? t.reduce(function (s, x) { return s + sum(x); }, 0) : t; } return sum([1, [2, [3, [4, [5]]]], [[[[6]]]]]); });
  record("runaway recursion", function () { var n = 0; function f() { n++; [1].forEach(f); } try { f(); } catch (e) { return (e instanceof RangeError || e.name === "InternalError") + ":" + (n > 20) + [1, 2].map(function (v) { var u; return typeof u + v; }); } });
  record("throw and go on", function () { var seen = [], cb = function (v) { var t = seen.length; if (v === 2) throw { v: v }; seen.push(t + v); }; for (var i = 0; i < 3; i++) try { [1, 2, 3].forEach(cb); } catch (e) { seen.push("c" + e.v); } return seen; });
  record("try and finally", function () { var out = []; return [1, 2, 3].map(function (v) { try { if (v === 2) throw v; return "r" + v; } catch (e) { return "c" + e; } finally { out.push("f" + v); } }) + "|" + out; });
  record("finally overrides a throw", function () { return [1, 2].map(function (v) { try { throw v; } finally { return "over" + v; } }); });
  record("callback replaces itself", function () { var f = function (v) { f = null; return v; }; return [1, 2].map(function (v) { return f ? f(v) : "gone"; }) + "|" + [1, 2, 3].map(f = function (v) { f = undefined; return v; }); });
  record("captured counter", function () { var n = 0, m = 0; [1, 2, 3].forEach(function (v) { n += v; m++; }); [1, 2].forEach(function (v) { n = n * v + m; }); return n + ":" + m; });
  record("captured counter changed by a getter", function () { var n = 1, o = { get g() { return n *= 2; } }; [1, 2, 3].forEach(function () { n += o.g; }); return n; });
  record("temporal dead zone", function () { return [1, 2].map(function (v) { try { return late; } catch (e) { return e.name; } let late = v; }); });
  record("result kinds", function () { return [[0, 1, "", "a", null, {}, NaN, 1n, 0n].filter(function (v) { return v; }).length, [1, 2].every(function () { return "yes"; }), [1].some(function () { }), [3, 4].find(function (v) { return v === 4 ? {} : 0; }), [1, 2].flatMap(function (v) { return v === 1 ? [] : [[v], v]; }).length].join(); });
  record("species", function () { class S extends Array { static get [Symbol.species]() { return this.k || Array; } } var s = S.from([1, 2, 3]); var a = s.map(function (v) { return v; }) instanceof S; S.k = S; var b = s.filter(function (v) { return v > 1; }); S.k = function (n) { return { made: n }; }; var c = s.map(function (v) { return v + 1; }); return [a, b instanceof S, b.length, JSON.stringify(c)].join(); });
  record("species changed in the callback", function () { var a = [1, 2, 3]; a.constructor = { [Symbol.species]: function () { return Object.defineProperty([], 1, { get: function () { return "fixed"; }, configurable: false }); } }; return a.map(function (v) { return v; }); });
  record("proxy receiver", function () { var ops = [], p = new Proxy([1, , 3], { get: function (t, k, r) { ops.push("g" + String(k)); return Reflect.get(t, k, r); }, has: function (t, k) { ops.push("h" + String(k)); return k in t; } }); var r = Array.prototype.map.call(p, function (v, i, o) { ops.push("c" + i + (o === p)); return v; }); Array.prototype.reduceRight.call(p, function (s, v) { return s + v; }); return r + "|" + ops; });
  record("strings and arguments as receivers", function () { return [Array.prototype.map.call("abc", function (c, i, o) { return c + i + typeof o; }), (function () { return Array.prototype.filter.call(arguments, function (v) { return v > 1; }); })(1, 2, 3)].join("|"); });
  record("length read once", function () { var reads = 0, seen = 0, o = { get length() { reads++; return 3; }, 0: 0, 1: 1, 2: 2 }; ["forEach", "map", "some", "every", "reduce", "findLast"].forEach(function (m) { Array.prototype[m].call(o, function () { seen++; return m === "every"; }); }); return reads + ":" + seen; });
  record("not callable", function () { return ["forEach", "map", "filter", "some", "every", "find", "findLast", "reduce", "reduceRight", "flatMap", "sort"].map(function (m) { try { [][m]({}); return m; } catch (e) { return e.name; } }); });
  record("reduce of nothing", function () { return [[], [, ,]].map(function (a) { return ["reduce", "reduceRight"].map(function (m) { var n = 0; try { a[m](function () { n++; }); } catch (e) { return e.name + n; } }); }); });
  record("reduce first value", function () { return [[7].reduce(function () { return "never"; }), [, 7, , 8].reduce(function (a, b, i) { return a + ":" + b + ":" + i; }), [7, , 8, ,].reduceRight(function (a, b, i) { return a + ":" + b + ":" + i; }), [1, 2].reduce(function (a, b) { return a; }, undefined)].join("|"); });
  record("large sparse", function () { var a = []; a[3] = "x"; a[1000000] = "far"; a[90000] = "y"; var seen = []; a.forEach(function (v, i) { seen.push(i + v); }); return seen + "|" + a.some(function (v) { return v === "far"; }); });
  return log.join("\n");
})()
