(function () {
  /* Hoisted global function reassignment, deletion, accessor shadowing, and fast-frame calls. */
  globalThis.__s144_log = [];

  /* 1. Top-level script loop calling a hoisted function and reassigning it mid-loop,
        plus calling from inside a fast frame and reassigning from inside a fast frame. */
  var rSloppy = (0, eval)(
    "function hAdd(x) { return x + 1; } " +
    "function hSwap() { hAdd = function (x) { return x + 100; }; } " +
    "function fastCaller(n) { return hAdd(n) + hAdd(n + 1); } " +
    "var sum = 0; " +
    "for (var i = 0; i < 6; i++) { " +
    "  if (i === 2) hAdd = function (x) { return x + 10; }; " +
    "  if (i === 4) hSwap(); " +
    "  sum += hAdd(i) + fastCaller(i); " +
    "} " +
    "globalThis.hAdd = function (x) { return x * 3; }; " +
    "var afterGlobalProp = hAdd(7) + fastCaller(2); " +
    "var getterHits = 0; " +
    "Object.defineProperty(globalThis, 'hAdd', { " +
    "  configurable: true, " +
    "  get: function () { getterHits++; return function (x) { return x + 1000; }; } " +
    "}); " +
    "var afterGetter = hAdd(5) + fastCaller(1); " +
    "var delOk = delete globalThis.hAdd; " +
    "var afterDel = ''; " +
    "try { hAdd(1); } catch (e) { afterDel = e.name; } " +
    "[sum, afterGlobalProp, afterGetter, getterHits, delOk, afterDel].join(':')"
  );

  /* 2. Later script shadowing/replacing a prior script's hoisted function. */
  (0, eval)("function hCross(x) { return x + 2; }");
  var cross1 = (0, eval)("var s = 0; for (var j = 0; j < 4; j++) s += hCross(j); s");
  (0, eval)("function hCross(x) { return x + 20; }");
  var cross2 = (0, eval)("var s = 0; for (var j = 0; j < 4; j++) s += hCross(j); s");
  delete globalThis.hCross;

  /* 3. Strict-mode script hoisted function reassignment inside loop and fast frame. */
  var rStrict = (0, eval)(
    "'use strict'; " +
    "function sFn(x) { return x + 5; } " +
    "function sWrap(x) { return sFn(x); } " +
    "var acc = 0; " +
    "for (var k = 0; k < 4; k++) { " +
    "  if (k === 2) sFn = function (x) { return x + 50; }; " +
    "  acc += sFn(k) + sWrap(k); " +
    "} " +
    "acc"
  );

  delete globalThis.__s144_log;
  return [rSloppy, cross1, cross2, rStrict].join("|");
})()
