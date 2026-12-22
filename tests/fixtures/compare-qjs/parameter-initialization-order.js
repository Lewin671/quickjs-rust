(function () {
  var log = [];
  var x = "outer";
  function record(label, run) {
    var outcome;
    try { outcome = "ok:" + String(run()); } catch (e) { outcome = "throw:" + (e instanceof Error ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  record("default-missing-and-given", function () {
    function f(a = 1, b = 2) { return a + "," + b; }
    return [f(), f(undefined, 5), f(3), f(null, 0)].join("|");
  });
  record("default-reads-earlier", function () {
    return (function (a, b = a + 1, c = b * 2) { return [a, b, c]; })(3);
  });
  record("default-reads-later", function () { return (function (a = b, b = 2) { return a; })(undefined, 5); });
  record("default-given-skips-later", function () { return (function (a = b, b = 2) { return a + b; })(7, 5); });
  record("default-reads-itself", function () { return (function (a = a) { return a; })(); });
  record("default-assigns-later", function () { return (function (a = (b = 3), b) { return a; })(); });
  record("default-escaped-later-name", function () { return (function (a = \u0062, b) { return a; })(undefined, 3); });
  record("default-closure-reads-later", function () { return (function (a = () => b, b = 2) { return a(); })(); });
  record("default-closure-called-early", function () { return (function (a = () => b, c = a(), b) { return c; })(undefined, undefined, 3); });
  record("default-reads-outer-not-body-var", function () { return (function (a = x) { var x = 4; return a + x; })(); });
  record("default-throws", function () { return (function (a = (() => { throw "t"; })(), b = 1) { return a; })(); });
  record("body-var-copies-parameter", function () { return (function (a = 1) { var a; return a; })(5); });
  record("body-function-replaces-parameter", function () { return (function (a = 1) { function a() {} return typeof a; })(3); });
  record("pattern-reads-earlier-name", function () {
    return (function ({ a, b = a }, [c, d = b] = [1]) { return [a, b, c, d]; })({ a: 3 });
  });
  record("pattern-reads-later-name", function () { return (function ({ a = b, b }) { return [a, b]; })({ b: 3 }); });
  record("computed-key-reads-earlier", function () { return (function (k, { [k]: v }) { return v; })("z", { z: 4 }); });
  record("rest-after-default", function () { return (function (a = 9, ...r) { return a + ":" + r.length + ":" + r; })(undefined, 2, 3); });
  record("rest-read-early", function () { return (function (a = r, ...r) { return a; })(undefined, 2); });
  record("arguments-stay-raw", function () {
    return (function (a = arguments[1], b) { a = 0; b = 8; return [arguments[0], arguments[1], arguments.length, a, b]; })(undefined, 6);
  });
  record("arguments-write-does-not-reach-parameter", function () { return (function (a = 1) { arguments[0] = 5; return a; })(2); });
  record("body-arguments-var", function () { return (function (a = 1) { var arguments; return arguments.length; })(2, 3); });
  record("closure-over-parameter", function () {
    var pair = (function (a = 1, b) { return [() => a++ + b, () => a]; })(undefined, 10);
    return [pair[0](), pair[0](), pair[1]()];
  });
  record("closure-over-cleared-parameter", function () { return (function (a = b, b) { return () => b; })(undefined, 3)(); });
  record("eval-in-default", function () { return (function (a = eval("x"), b = 2) { return a + b; })(); });
  record("eval-reads-later", function () { return (function (a = eval("b"), b) { return a; })(undefined, 3); });
  record("eval-in-body", function () { return (function (a = 1) { var b = a; eval("a = 3; var c = 4"); return [a, b, c]; })(); });
  record("generator-prologue-runs-at-call", function () {
    var seen = [];
    function* g(a = seen.push("a"), b = a) { seen.push("body"); yield b; }
    var it = g();
    seen.push("called");
    it.next();
    return seen;
  });
  record("constructor-defaults", function () {
    class A { constructor(a = 1, { b } = { b: 2 }) { this.v = a + b; } }
    return [new A().v, new A(5, { b: 1 }).v];
  });
  record("length-stops-at-default", function () { return [(function (a, b = 1, c) {}).length, (function (...a) {}).length]; });
  return log.join("\n");
})()
