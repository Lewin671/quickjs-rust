(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = "ok:" + String(run()); } catch (e) { outcome = "throw:" + (e && e.name !== undefined ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  function boom(value) { throw value; }
  record("before-region", function () {
    const x = boom("before");
    try { return 1; } catch (e) { return "caught:" + e; }
  });
  record("after-region", function () {
    try { log.length; } catch (e) { return "caught:" + e; }
    return boom("after");
  });
  record("last-op", function () {
    var r = "none";
    try { r = "in"; boom("last"); } catch (e) { r = "caught:" + e; }
    return r;
  });
  record("in-catch", function () {
    try { boom("a"); } catch (e) { boom("b" + e); }
  });
  record("in-catch-with-finally", function () {
    var seen = [];
    try { try { boom("a"); } catch (e) { boom("b" + e); } finally { seen.push("f"); } } catch (e) { seen.push(e); }
    return seen.join();
  });
  class Base {}
  class Bad extends Base { constructor() { super(); return 1; } }
  record("derived-return", function () {
    try { new Bad(); } catch (e) { return e.name; }
  });
  record("nested-loop", function () {
    var out = [];
    for (var i = 0; i < 4; i++) {
      try {
        if (i === 1) continue;
        try { if (i === 2) boom("i" + i); out.push("n" + i); } finally { out.push("f" + i); }
      } catch (e) { out.push("c" + e); continue; }
      if (i === 3) break;
    }
    return out.join();
  });
  record("catch-binding-per-iteration", function () {
    var readers = [];
    for (var i = 0; i < 3; i++) { try { throw i; } catch (e) { readers.push(function () { return e; }); } }
    return readers.map(function (f) { return f(); }).join();
  });
  record("catch-block-tdz", function () {
    var out = [];
    for (var i = 0; i < 2; i++) {
      try { throw i; } catch (e) { if (e === 1) { try { out.push(late); } catch (x) { out.push(x.name); } } let late = "v" + e; out.push(late); }
    }
    return out.join();
  });
  record("switch-tdz-finally", function () {
    function f(k, fail) {
      switch (k) { case 0: let x = 1; case 1: try { if (fail) throw 1; } finally { if (k === 1) return x; } }
    }
    return f(1, true);
  });
  record("registers-across-throw", function () {
    function f(a, b) { try { return [a, b, boom("r")].length; } catch (e) { return a + b + e; } }
    return f(1, 2) + f("x", "y");
  });
  record("rethrow-chain", function () {
    function level(n) { try { return n === 0 ? boom("deep") : level(n - 1); } catch (e) { throw e + n; } }
    return level(4);
  });
  return log.join("|");
})()
