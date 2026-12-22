(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = "ok:" + String(run()); } catch (e) { outcome = "throw:" + (e && e.name !== undefined ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  record("later-default-tdz", function () { function f(a = b, b = 1) { return a; } return f(undefined, 2); });
  record("later-default-supplied", function () { function f(a = b, b = 1) { return a + b; } return f(5); });
  record("earlier-default", function () { function f(a = 1, b = a + 1, c = a + b) { return [a, b, c].join(); } return f() + "/" + f(4) + "/" + f(4, undefined, 9); });
  record("self-default-tdz", function () { function f(a = a) { return a; } return f(); });
  record("default-only-undefined", function () { function f(a = "d") { return String(a); } return [f(), f(null), f(0), f(undefined), f("")].join(); });
  record("body-var-copies-parameter", function () { function f(a, g = function () { return a; }) { var a; var before = a; a = 2; return before + ":" + a + ":" + g(); } return f(1); });
  record("destructure-defaults", function () { function f({ a, b = a * 2, ...rest }, [c, , d = c] = [7, 8]) { return [a, b, Object.keys(rest).join("+"), c, d].join(); } return f({ a: 1, x: 1, y: 2 }) + "/" + f({ a: 1, b: 5 }, [3, 4, 5]); });
  record("destructure-null", function () { function f({ a }) { return a; } return f(null); });
  record("destructure-order", function () {
    var order = [];
    function f({ [(order.push("k"), "p")]: v = (order.push("d"), 1) }, w = (order.push("w"), 2)) { order.push("body"); return order.join(); }
    return f({ get p() { order.push("g"); return undefined; } });
  });
  record("rest", function () { function f(a, ...r) { r.push("own"); return a + ":" + r.join() + ":" + arguments.length + ":" + Array.isArray(r); } return f() + "/" + f(1) + "/" + f(1, 2, 3); });
  record("rest-fresh", function () { function f(...r) { return r; } return f(1) !== f(1); });
  record("rest-pattern", function () { function f(...[a, b = 2]) { return a + b; } return f(1) + f(1, 1); });
  record("arguments-unmapped", function () { function f(a = 0) { a = 9; return arguments[0] + ":" + arguments.length; } return f(1) + "/" + f(); });
  record("length", function () { return [function (a, b = 1, c) {}, function (...r) {}, function ({ a }, b) {}].map(function (f) { return f.length; }).join(); });
  record("default-calls-this", function () { var o = { v: 4, m(a = this.v, b = () => this.v) { return a + b(); } }; return o.m(); });
  record("recursive-default", function () { function f(n, acc = n) { return n === 0 ? acc : f(n - 1, acc + n); } return f(5); });
  record("default-throws", function () { function f(a = (function () { throw new RangeError("x"); })()) { return 1; } return f(); });
  record("tdz-loop-closure", function () { var fs = []; function f(a = 1) { let x = a; fs.push(function () { return x++; }); } f(); f(5); return [fs[0](), fs[1](), fs[0]()].join(); });
  return log.join("|");
})()
