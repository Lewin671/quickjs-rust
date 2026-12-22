(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = "ok:" + String(run()); } catch (e) { outcome = "throw:" + (e && e.message !== undefined ? e.name + "/" + e.message : String(e)); }
    log.push(label + "=" + outcome);
  }
  record("primitive-this-is-fresh", function () { var seen = [], leaks = []; [1, 2].forEach(function () { leaks.push(typeof this.leaked); this.leaked = true; seen.push(this); }, 42); return (seen[0] !== seen[1]) + ":" + leaks.join() + ":" + typeof seen[0]; });
  record("getter-installed-mid-loop", function () {
    var a = [1, 2, 3], n = 0;
    try { a.forEach(function (v, i) { n++; if (i === 0) Object.defineProperty(a, 1, { get: function () { throw new Error("boom"); } }); }); } catch (e) { return e.message + n + [4, 5].map(function (x) { var u; return u === undefined ? x : "stale"; }).join(); }
  });
  record("getter-reenters", function () {
    var a = [1, 2, 3];
    var r = a.map(function (v, i) { if (i === 0) Object.defineProperty(a, 1, { get: function () { return [10, 20].map(function (z) { return z + 1; }).join("+"); } }); return v; });
    return r.join();
  });
  record("shrink-and-grow", function () { var a = [1, 2, 3, 4], seen = []; a.forEach(function (v, i) { seen.push(v); if (i === 0) a.length = 2; if (i === 1) a.push(9, 9, 9); }); return seen.join(); });
  record("holes-and-prototype", function () { var a = [1, , 3], seen = []; Array.prototype[1] = "p"; try { a.forEach(function (v, i) { seen.push(i + ":" + v); }); } finally { delete Array.prototype[1]; } a.forEach(function (v, i) { seen.push(i); }); return seen.join(); });
  record("captured-parameters", function () { return [10, 20, 30].map(function (x) { return function () { return x; }; }).map(function (f) { return f(); }).join(); });
  record("captured-locals", function () { var fs = []; [1, 2].forEach(function (x) { var y = x * 2; let z = y + 1; fs.push(function () { return y++ + z; }); }); return [fs[0](), fs[1](), fs[0]()].join(); });
  record("early-exits", function () { return [[1, 2, 3].some(function (x) { return x === 2; }), [1, 2].every(function (x) { return x < 2; }), [1, 2, 3].find(function (x) { return x > 1; }), [1, 2, 3].findIndex(function (x) { return x > 5; }), [1, 2, 3].findLast(function (x) { return x < 3; })].join(); });
  record("callback-throws", function () { var n = 0; try { [1, 2, 3].forEach(function (x) { n += x; if (x === 2) throw new RangeError("stop"); }); } catch (e) { return e.name + n; } });
  record("callback-reenters-itself", function () { function f(x) { return x <= 0 ? 0 : x + [x - 1].map(f)[0]; } return [3, 4].map(f).join(); });
  record("reduce-arguments", function () { var seen = []; var r = ["a", "b", "c"].reduce(function (acc, v, i, all) { seen.push(i + ":" + all.length + ":" + arguments.length); return acc + v; }); return r + seen.join(); });
  record("reduce-right", function () { return [1, 2, 3].reduceRight(function (acc, v) { return acc + "" + v; }, "s"); });
  record("species-proxy", function () {
    class Sub extends Array { static get [Symbol.species]() { return function () { return new Proxy([], { defineProperty: function (t, k, d) { if (k === "1") throw new Error("trap"); return Reflect.defineProperty(t, k, d); } }); }; } }
    var s = new Sub(); s.push(1, 2, 3);
    return s.map(function (x) { return x * 2; });
  });
  record("callback-uses-arguments", function () { return [5, 6].map(function () { return arguments.length + ":" + arguments[1]; }).join(); });
  record("callback-default-parameter", function () { return [5, undefined].map(function (a = 1, b = a) { return a + ":" + b; }).join(); });
  record("callback-is-bound", function () { return [1, 2].map(function (k, x) { return this.b + k + x; }.bind({ b: 1 }, 10)).join(); });
  record("sort-throws", function () { try { [3, 1, 2].sort(function () { throw new Error("cmp"); }); } catch (e) { return e.message + [2, 1].sort(function (a, b) { return a - b; }).join(); } });
  record("depth", function () { function deep(n) { return n === 0 ? 0 : 1 + [n].map(function (x) { return deep(x - 1); })[0]; } return deep(50); });
  return log.join("|");
})()
