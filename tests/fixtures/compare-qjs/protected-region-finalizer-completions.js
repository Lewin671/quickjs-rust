(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = "ok:" + String(run()); } catch (e) { outcome = "throw:" + (e && e.message !== undefined ? e.name + "/" + e.message : String(e)); }
    log.push(label + "=" + outcome);
  }
  record("inner-finally-keeps-outer-return", function () {
    try { return 1; } finally { try {} finally {} }
  });
  record("finally-return-wins", function () {
    try { return 1; } finally { try {} finally {} return 2; }
  });
  record("finally-swallows-throw", function () {
    try { throw "x"; } finally { return "kept"; }
  });
  record("finally-break-swallows", function () {
    var n = 0;
    for (;;) { try { n++; return "lost"; } finally { if (n < 3) continue; break; } }
    return "n" + n;
  });
  record("return-value-before-finally", function () {
    var v = 1;
    try { return v; } finally { v = 2; }
  });
  record("return-from-catch", function () {
    var seen = [];
    var r = (function () { try { throw 1; } catch (e) { return "c" + e; } finally { seen.push("f"); } })();
    return r + seen.join();
  });
  record("nested-order", function () {
    var seen = [];
    (function () { try { try { return; } finally { seen.push(1); } } finally { seen.push(2); } })();
    return seen.join();
  });
  record("throw-in-finally", function () {
    try { throw "first"; } finally { throw "second"; }
  });
  record("labelled-exit", function () {
    var seen = [];
    outer: for (var i = 0; i < 3; i++) { for (var j = 0; j < 3; j++) { try { if (j === 1) continue outer; if (i === 2) break outer; seen.push(i + "" + j); } finally { seen.push("f"); } } }
    return seen.join();
  });
  function closing(returnFails) {
    var state = { closes: 0 };
    state.iterable = {
      [Symbol.iterator]() { return this; },
      next() { return { value: 1, done: false }; },
      return() { state.closes++; if (returnFails) throw new Error("close"); return {}; }
    };
    return state;
  }
  record("destructure-close-throws", function () {
    var s = closing(true);
    try { const [a] = s.iterable; } catch (e) { return e.message + s.closes; }
  });
  record("destructure-default-throws", function () {
    var s = closing(true);
    try { const [a = (function () { throw new Error("orig"); })()] = { [Symbol.iterator]() { return { next() { return { value: undefined, done: false }; }, return() { return s.iterable.return(); } }; } }; } catch (e) { return e.message + s.closes; }
  });
  record("for-of-body-throws", function () {
    var s = closing(true);
    try { for (const x of s.iterable) throw new Error("body"); } catch (e) { return e.message + s.closes; }
  });
  record("for-of-return", function () {
    var s = closing(false);
    var r = (function () { for (const x of s.iterable) return x; })();
    return r + ":" + s.closes;
  });
  record("for-of-return-close-throws", function () {
    var s = closing(true);
    var r = (function () { for (const x of s.iterable) return x; })();
    return r;
  });
  record("generator-throw-positions", function () {
    function* g() { yield 1; try { yield 2; } catch (e) { yield "c" + e; } finally { yield "f"; } return "end"; }
    var out = [];
    var a = g(); a.next(); try { a.throw("early"); } catch (e) { out.push(e); }
    var b = g(); b.next(); b.next(); out.push(b.throw("mid").value, b.next().value, b.next().value);
    var c = g(); c.next(); c.next(); out.push(c.return("r").value, c.next().value);
    return out.join();
  });
  record("generator-region-edges", function () {
    function* g() { try { yield 1; } catch (e) { return "caught:" + e; } yield 2; }
    var a = g(); a.next(); var first = a.throw("in").value;
    var b = g(); b.next(); b.next(); var second; try { b.throw("out"); } catch (e) { second = e; }
    return first + "/" + second;
  });
  return log.join("|");
})()
