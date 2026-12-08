(function () {
  var log = [];

  function leafThrow(n) {
    if (n <= 0) {
      throw new TypeError("boom:" + n);
    }
    return leafThrow(n - 1);
  }

  function midFinally(n) {
    try {
      return innerFinally(n);
    } finally {
      log.push("mid-finally:" + n);
    }
  }

  function innerFinally(n) {
    try {
      return leafThrow(n);
    } finally {
      log.push("inner-finally:" + n);
    }
  }

  var caught = "";
  try {
    midFinally(5);
  } catch (e) {
    caught = e.name + "|" + e.message + "|" + (e instanceof TypeError);
  }

  /* Method call chain with finally and throw. */
  var obj = {
    step: 10,
    run: function (x) {
      return this.inner(x + this.step);
    },
    inner: function (y) {
      try {
        if (y > 20) throw new RangeError("hi:" + y);
        return y * 2;
      } finally {
        log.push("method-finally:" + y);
      }
    },
  };
  var mOk = obj.run(3);
  var mErr = "";
  try {
    obj.run(15);
  } catch (e) {
    mErr = e.name + "|" + e.message;
  }

  /* Borrowed callee overwritten by its own return value (`x = x(...)`). */
  function selfReplaceTest() {
    var fn = function (v) {
      return v + 100;
    };
    fn = fn(42);
    return fn;
  }
  var selfReplaced = selfReplaceTest();

  /* Sloppy arguments.callee called from inside a fast call chain. */
  function usesCallee(n) {
    if (n <= 0) return 1;
    return n + arguments.callee(n - 1);
  }
  function fastCallerOfCallee(n) {
    return usesCallee(n) + 1;
  }
  var calleeSum = fastCallerOfCallee(5);

  /* Strict function .caller throws TypeError when read from inside a fast chain. */
  function strictFn(x) {
    "use strict";
    return x + 1;
  }
  function readStrictCaller() {
    strictFn(1);
    try {
      return strictFn.caller;
    } catch (e) {
      return e.name;
    }
  }
  var strictCaller = readStrictCaller();

  /* Deep recursion past 64 frames (and recovery after RangeError). */
  function sumDown(n) {
    if (n <= 0) return 0;
    return 1 + sumDown(n - 1);
  }
  var deep80 = sumDown(80);

  function infinite(n) {
    return 1 + infinite(n + 1);
  }
  var overflowName = "";
  try {
    infinite(0);
  } catch (e) {
    overflowName = e.name;
  }
  var afterOverflow = sumDown(10);

  return [
    caught,
    log.join(","),
    mOk,
    mErr,
    selfReplaced,
    calleeSum,
    strictCaller,
    deep80,
    overflowName,
    afterOverflow,
  ].join(";");
})()
