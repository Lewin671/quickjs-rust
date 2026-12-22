(function () {
  function source(count) {
    var i = 0;
    var it = {
      calls: 0,
      returned: 0,
      [Symbol.iterator]() { return it; },
      next() { it.calls++; return i++ < count ? { value: i, done: false } : { value: "x", done: true }; },
      return() { it.returned++; return {}; }
    };
    return it;
  }
  function report(it, values) { return values.map(String).join() + "/" + it.calls + "/" + it.returned; }
  var out = [];
  function check(count, run) { var it = source(count); out.push(report(it, run(it))); }
  check(1, function (it) { var [a, b, c] = it; return [a, b, c]; });
  check(1, function (it) { var [a, b = "d", c = "e"] = it; return [a, b, c]; });
  check(1, function (it) { var [a, , , b, ...r] = it; return [a, b, r.length]; });
  check(1, function (it) { let a, b; [a, , , b] = it; return [a, b]; });
  check(1, function (it) { let a, b, c; [a, b, c] = it; return [() => a, a, b, c].slice(1); });
  check(3, function (it) { var [a] = it; return [a]; });
  check(0, function (it) { return (function ([a, b]) { return [a, b]; })(it); });
  check(2, function (it) { var n = []; for (var x of it) n.push(x); return n; });
  var generated = 0;
  function* g() { try { yield 1; } finally { generated++; } }
  var [p, q, s] = g();
  out.push([p, q, s, generated].join());
  return out.join("\n");
})()
