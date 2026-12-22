(function () {
  var log = [];
  var S = JSON.stringify;
  function record(label, run) {
    var outcome;
    try { outcome = "ok:" + String(run()); } catch (e) { outcome = "throw:" + (e instanceof Error ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  function mid(a, ...r) { return S([a, r]); }
  function many(a, b, c, d, e, f, g, h, ...r) { return S([a, h, r]); }
  record("rest-counts", function () { return [mid(), mid(1), mid(1, 2), mid(1, 2, 3, 4, 5, 6, 7, 8, 9, 10), many(1), many(1, 2, 3, 4, 5, 6, 7, 8, 9)].join(); });
  record("rest-is-fresh-array", function () {
    function f(...r) { r.push("x"); return r; }
    var a = f(1), b = f(1);
    return [a !== b, Array.isArray(a), S(a), S(b)];
  });
  record("rest-captured", function () {
    function f(a, ...r) { r.push(a); return () => (r.push(a++), r); }
    var g = f(7, 8);
    g();
    return S(g());
  });
  record("rest-retained-over-calls", function () {
    var held = [];
    function f(...r) { return { v: r }; }
    for (var i = 0; i < 6; i++) held.push(f(i, { i }));
    return S(held);
  });
  record("rest-assigned", function () { return (function (...r) { r = 5; return r; })(1); });
  record("rest-with-arguments", function () {
    return (function (...r) { arguments[0] = 9; return S([r, arguments.length, arguments[0]]); })(1, 2);
  });
  record("rest-recursion", function () {
    function f(...r) { return r.length ? f(...r.slice(1)) + r[0] : 0; }
    return f(1, 2, 3, 4);
  });
  record("rest-forwarding", function () {
    function target(a, b) { return S([a, b, arguments.length]); }
    function byApply(...r) { return target.apply(null, r); }
    function bySpread(...r) { return target(...r); }
    return [byApply(1), bySpread(1, 2, 3), byApply(), bySpread(undefined)];
  });
  record("rest-pattern", function () {
    function f(...[x, y = x, ...z]) { return S([x, y, z]); }
    return [f(1), f(1, 2, 3, 4)];
  });
  record("rest-in-loop", function () {
    var s = 0, o = { m(...r) { return r[1]; } }, h = (...r) => r[0];
    for (var i = 0; i < 300; i++) s += Number(mid(i, 1).length) + o.m(i, 2) + h(i, i, i);
    return s;
  });
  record("rest-call-forms", function () {
    return [mid.call(null, 1, 2), mid.apply(null, [1, 2, 3]), mid.bind(null, 5)(6), S([3, 4].map((...r) => r.length))];
  });
  record("rest-constructors", function () {
    class K { constructor(...r) { this.r = r; } m(...r) { return this.r.concat(r); } static s(a, ...r) { return r.length + a; } }
    class L extends K { constructor(...r) { super(...r, "l"); } }
    class M extends K {}
    function F(...r) { this.n = r.length; }
    return S([new K(1, 2).m(3), K.s(1, 2, 3), new L(1), new M(1, 2), new F(1, 2)]);
  });
  record("rest-thrown-and-finalized", function () {
    function thrown(...r) { try { throw r; } catch (e) { return e === r; } }
    function finalized(...r) { try { return r; } finally { r.push("f"); } }
    return [thrown(1), S(finalized(1))];
  });
  record("rest-generator", function () { function* g(...r) { yield* r; } return S([...g(1, 2, 3)]); });
  record("rest-eval", function () { return (function (...r) { return eval("r.length"); })(1, 2); });
  record("pattern-object", function () {
    function f({ a, b = 3, ...o }) { return S([a, b, o]); }
    return [f({ a: 1 }), f({ a: 1, b: 2, c: 4, d: 5 }), f("s")];
  });
  record("pattern-missing-argument", function () { return (function ({ a }) { return a; })(); });
  record("pattern-null-argument", function () { return (function ({ a } = {}) { return a; })(null); });
  record("pattern-default-object", function () { return (function ({ a = 1, b: { c = 2 } = {} } = {}) { return a + c; })(); });
  record("pattern-array-closes-iterator", function () {
    var seen = [];
    var it = { [Symbol.iterator]() { return this; }, next() { seen.push("n"); return { value: 4, done: false }; }, return() { seen.push("r"); return {}; } };
    var r = (function ([a, b]) { return a + b; })(it);
    return r + ":" + seen.join("");
  });
  record("pattern-array-throwing-default", function () {
    var seen = [];
    var it = { [Symbol.iterator]() { return this; }, next() { return { value: undefined, done: false }; }, return() { seen.push("r"); return {}; } };
    try { (function ([a = (() => { throw "d"; })()]) {})(it); } catch (e) { seen.push(e); }
    return seen;
  });
  record("pattern-captured", function () {
    var f = (function ({ a }, [b]) { return [() => a++ + b, () => a]; })({ a: 1 }, [10]);
    return [f[0](), f[0](), f[1]()];
  });
  record("pattern-caught-in-body", function () {
    function f({ a }) { try { return a.b.c; } catch (e) { return e.name; } }
    return [f({ a: { b: { c: 1 } } }), f({ a: {} })];
  });
  record("pattern-leaves-argument", function () {
    return (function ({ a }, b) { a = 2; arguments[1] = 7; return S([arguments[0], arguments[1], b]); })({ a: 1 }, 5);
  });
  return log.join("\n");
})()
