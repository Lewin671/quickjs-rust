(function () {
  var log = [];
  function t(label, run) { var outcome; try { outcome = String(run()); } catch (e) { outcome = "throw " + e.name; } log.push(label + "=" + outcome); }
  class Always { static [Symbol.hasInstance](value) { return this === Always && value !== 1; } }
  function F() {}
  function keys(iterator) { return { size: 0, has() { return false; }, keys() { return iterator; } }; }
  function yielding(value, extra) { return Object.assign({ next() { return { done: false, value: value }; } }, extra); }
  t("bound", () => ({}) instanceof Always.bind());
  t("boundTwice", () => ({}) instanceof Always.bind().bind());
  t("boundPrimitive", () => 1 instanceof Always.bind());
  t("boundIntrinsicCall", () => Function.prototype[Symbol.hasInstance].call(Always.bind(), {}));
  t("boundOrdinary", () => (new F()) instanceof F.bind().bind());
  t("boundOwnMethod", () => { var b = F.bind(); Object.defineProperty(b, Symbol.hasInstance, { value: () => true }); return 1 instanceof b.bind(); });
  t("boundProxy", () => { var seen = []; var p = new Proxy(F, { get(o, k) { seen.push(String(k)); return o[k]; } }); var b = Function.prototype.bind.call(p); seen.length = 0; return ((new F()) instanceof b) + ":" + seen.join(); });
  t("boundBadMethod", () => { var g = function () {}; Object.defineProperty(g, Symbol.hasInstance, { value: 1 }); return 1 instanceof g.bind(); });
  t("boundArrow", () => ({}) instanceof (() => 1).bind());
  t("chain", () => { var b = F; for (var i = 0; i < 50; i++) b = Function.prototype.bind.call(b); return (new F()) instanceof b; });
  t("returnNull", () => new Set([1, 2]).isSupersetOf(keys(yielding(9, { return: null }))));
  t("returnUndefined", () => new Set([1, 2]).isDisjointFrom(keys(yielding(1))));
  t("returnPrimitive", () => new Set([1, 2]).isDisjointFrom(keys(yielding(1, { return() { return 1; } }))));
  t("returnNotCallable", () => new Set([1, 2]).isSupersetOf(keys(yielding(9, { return: 1 }))));
  t("returnObject", () => { var n = 0; var r = new Set([1, 2]).isSupersetOf(keys(yielding(9, { return() { n++; return {}; } }))); return r + ":" + n; });
  t("arrayKeys", () => new Set([1]).union(keys([1, 2])).size);
  t("primitiveKeys", () => new Set([1]).union(keys(5)).size);
  t("primitiveStep", () => new Set([1]).union(keys({ next() { return 1; } })).size);
  t("generatorKeys", () => [...new Set([1]).union(keys((function* () { yield 2; yield 3; })()))].join());
  t("functionIterator", () => new Set([1]).isSupersetOf(keys(Object.assign(function () {}, { next() { return { done: true }; } }))));
  return log.join("\n");
})()
