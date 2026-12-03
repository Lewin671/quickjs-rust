(function () {
  /* Left-to-right evaluation order when Pop, StoreLocal, Dup, or multi-operand
     consumers materialize a non-stable operand (global accessor, TDZ local,
     derived this) above another deferred unstable operand. */
  var log = [];
  function run(label, fn) {
    log.length = 0;
    var out;
    try {
      out = JSON.stringify(fn());
    } catch (e) {
      out = "threw:" + (e && e.name);
    }
    return label + "=" + out + "[" + log.join(",") + "]";
  }

  Object.defineProperty(globalThis, "G1", {
    get: function () {
      log.push("G1");
      return { p: 1 };
    },
    configurable: true,
  });
  Object.defineProperty(globalThis, "G2", {
    get: function () {
      log.push("G2");
      return 2;
    },
    configurable: true,
  });
  var vo = {
    valueOf: function () {
      log.push("vo");
      return 5;
    },
  };

  var results = [
    run("destr_add", function () {
      var y;
      return G2 + ({ p: y } = G1).p;
    }),
    run("destr_comma", function () {
      var y;
      return G2 + (({ p: y } = G1), 1);
    }),
    run("comma_add", function () {
      return G2 + (G1, 1);
    }),
    run("comma_double", function () {
      return G2 + (G1, G1, 1);
    }),
    run("array_comma", function () {
      return [G2, (G1, 1)];
    }),
    run("call_comma", function () {
      function f(a, b) {
        return a + b;
      }
      return f(G2, (G1, 1));
    }),
    run("assign_comma", function () {
      var y;
      return G2 + ((y = G1), 1);
    }),
    run("void_add", function () {
      return G2 + void G1;
    }),
    run("stmt_discard", function () {
      var y = 0;
      G2 + (G1, 1);
      return y;
    }),
    run("comma_vo", function () {
      var x = vo;
      return G2 + (G1, x);
    }),
    run("dup_nullish", function () {
      return G2 + (G1 ?? 1).p;
    }),
    run("arrow_comma", () => G2 + (G1, 1)),
    run("strict_call_comma", function () {
      "use strict";
      function f(a, b) {
        return a + b;
      }
      return f(G2, (G1, 1));
    }),
    run("tdz_after_global_comma", function () {
      return G1 + (c, 1);
      let c = 1;
    }),
    run("tdz_after_global_comma_g2", function () {
      return G1 + (c, G2);
      let c = 1;
    }),
    run("tdz_after_global_destr", function () {
      var y;
      return G1 + ({ p: y } = c).p;
      let c = { p: 1 };
    }),
    run("tdz_left_before_right_comma", function () {
      return a + (c, 1);
      let a = 1,
        c = 2;
    }),
    run("top_level_order", function () {
      var r1 = G2 + (G1, 1);
      var r2 = [G2, (G1, 1)];
      return [r1, r2];
    }),
  ];

  delete globalThis.G1;
  delete globalThis.G2;
  return results.join(" | ");
})()
