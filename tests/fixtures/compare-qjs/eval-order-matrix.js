(function () {
  /* Evaluation-order matrix covering global getters, valueOf/toString coercions,
     TDZ reads, unary/binary/comparison/member/update/compound-assign/computed-key
     expressions, comma/destructuring/ternary/template/spread/instanceof/void/this. */
  var LOG = [];
  function ev(name, fn) {
    LOG.length = 0;
    var result;
    try {
      result = JSON.stringify(fn());
    } catch (e) {
      result = "threw:" + (e && e.name);
    }
    return name + "=" + result + "[" + LOG.join(",") + "]";
  }

  Object.defineProperty(globalThis, "G1", {
    get: function () {
      LOG.push("G1");
      return 1;
    },
    configurable: true,
  });
  Object.defineProperty(globalThis, "G2", {
    get: function () {
      LOG.push("G2");
      return 2;
    },
    configurable: true,
  });
  var vo = {
    valueOf: function () {
      LOG.push("vo");
      return 5;
    },
  };
  function thr() {
    LOG.push("thr");
    throw new Error("x");
  }

  var out = [
    ev("g1", function () { return G1 + (c, 1); let c; }),
    ev("g2", function () { return G1 + (c, G2); let c; }),
    ev("g3", function () { return G1 + (vo + vo); }),
    ev("g4", function () { return G1 + (vo + 1); }),
    ev("g5", function () { return G1 + -vo; }),
    ev("g6", function () { return G1 + (vo < 3); }),
    ev("g7", function () { var o = {}; return G1 + (o.x = vo); }),
    ev("g8", function () { var o = {}; return [G1, o.x]; }),
    ev("g9", function () { var x = vo; return G1 + x++; }),
    ev("g10", function () { var x = vo; return G1 + (x += 1); }),
    ev("g11", function () { var x = vo; var y = G1 + x; return y; }),
    ev("g12", function () { var x = vo; var y = G1 + (x = x + 1); return y; }),
    ev("g13", function () { var x = vo; var y; y = G1 + x * 2; return y; }),
    ev("g14", function () { var x = vo; var y; y = (x * 2) + G1; return y; }),
    ev("g15", function () { var x = vo; var y; y = G2 + G1 + x; return y; }),
    ev("g16", function () { var x = vo; var y; y = G2 + (G1 + x); return y; }),
    ev("g17", function () { var x = vo; return G2 + (G1, x); }),
    ev("g18", function () { var x = vo; return G2 + (x, G1); }),
    ev("g19", function () { var x = vo; return G2 + (x, x); }),
    ev("g20", function () { var x = vo; return G2 < x; }),
    ev("g21", function () { var x = vo; if (G2 < x) return 1; return 0; }),
    ev("g22", function () { var x = vo; if (G2 < (x, G1)) return 1; return 0; }),
    ev("g23", function () { var x = vo; return G2 in {} || x; }),
    ev("g24", function () { var x = vo; return typeof G2 + x; }),
    ev("g25", function () { var x = vo; return !G2 + x; }),
    ev("g26", function () { var x = vo; return G2 + (x ? 1 : thr()); }),
    ev("g27", function () { var x = vo; return G2 + thr(); }),
    ev("g28", function () { var x = vo; return G2 + (thr(), 1); }),
    ev("g29", function () { var x = vo; return G2 + new thr(); }),
    ev("g30", function () { var x = vo; return G2 + x.y.z; }),
    ev("g31", function () { var x = vo; return G2 + undefined.y; }),
    ev("g32", function () { var x = vo; return G2 + (x.y)(); }),
    ev("g33", function () { var x = vo; return G2 + `${x}`; }),
    ev("g34", function () { var x = vo; return G2 + [x, ...[1]].length; }),
    ev("g35", function () { var x = vo; return G2 + { a: x }.a; }),
    ev("g36", function () { var x = vo; return G2 + delete x.y; }),
    ev("g37", function () { var x = vo; return G2 + void x; }),
    ev("g38", function () { var x = vo; return G2 + (x instanceof Object); }),
    ev("g39", function () { var x = vo; return G2 + (G1 instanceof x); }),
    ev("g40", function () { var x = vo; return G2 + +x; }),
    ev("g41", function () { var x = vo; return G2 + ~x; }),
    ev("g42", function () { var x = vo; var y = G2 + x; return G1 + y; }),
    ev("g43", function () { var x = vo, y = vo; return G2 + x * y; }),
    ev("g44", function () { var x = vo, y = vo; return G2 + (x < y ? 1 : 2); }),
    ev("g45", function () { var x = vo, y = vo; return (G2 < x) + (G1 < y); }),
    ev("g46", function () { var x = vo, y = vo; return G2 + (x === y) + G1; }),
    ev("g47", function () { var x = vo, y = vo; return G2 + (x == y) + G1; }),
    ev("g48", function () { var x = vo, y = vo; return G2 + (x == 5) + G1; }),
    ev("g49", function () { var x = vo, y = vo; return G2 + (x < 5) + G1; }),
    ev("g50", function () { var x = vo; return G2 ** x; }),
    ev("g51", function () { var x = vo; return G2 + (x |= 1); }),
    ev("g52", function () { var x = vo; return G2 + (x **= 1); }),
    ev("g53", function () { var x = vo; return G2 + (x >>> 1); }),
    ev("g54", function () { var x = vo; return (G2, x >>> G1); }),
    ev("g55", function () { var x = vo; return G2 + x >>> G1; }),
    ev("g56", function () { return G2 + this.x; }),
    ev("g57", function () { var o = { get a() { LOG.push("a"); return 1; } }; return G2 + o.a; }),
    ev("g58", function () { var o = { get a() { LOG.push("a"); return 1; } }; return G2 + o["a"]; }),
    ev("g59", function () { var o = { get a() { LOG.push("a"); return 1; } }, k = "a"; return G2 + o[k]; }),
    ev("g60", function () { var o = { get a() { LOG.push("a"); return 1; }, set a(v) { LOG.push("sa"); } }, k = "a"; return G2 + (o[k] = 3); }),
    ev("g61", function () { var o = { set a(v) { LOG.push("sa"); } }, k = "a"; o[k] = G2; }),
    ev("g62", function () { var o = { set a(v) { LOG.push("sa"); } }, k = "a"; o.a = G2 + vo; }),
    ev("g63", function () { var o = { set a(v) { LOG.push("sa"); } }; function gk() { LOG.push("k"); return "a"; } o[gk()] = G2; }),
    ev("g64", function () { var o = { set a(v) { LOG.push("sa"); } }; function gk() { LOG.push("k"); return "a"; } o[gk()] = G2 + vo; }),
    ev("g65", function () { var o = { a: 1 }, k = { toString: function () { LOG.push("k"); return "a"; } }; return G2 + o[k]; }),
    ev("g66", function () { var o = { a: 1 }, k = { toString: function () { LOG.push("k"); return "a"; } }; return o[k] + G2; }),
    ev("g67", function () { var o = { a: 1 }, k = { toString: function () { LOG.push("k"); return "a"; } }; o[k] += G2; return o.a; }),
    ev("g68", function () { var o = { a: 1 }, k = { toString: function () { LOG.push("k"); return "a"; } }; o[k]++; return o.a; }),
    ev("g69", function () { var o = { a: 1 }, k = { toString: function () { LOG.push("k"); return "a"; } }; return G2 + o[k]++; }),
  ];

  delete globalThis.G1;
  delete globalThis.G2;
  return out.join(" | ");
})()
