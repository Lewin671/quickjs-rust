(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = String(run()); } catch (e) { outcome = "throw " + (e instanceof Error ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  record("map entries", function () { var m = new Map([["a", 1], ["b", 2]]), seen = []; var r = m.forEach(function (v, k, o) { seen.push(k + v + (o === m) + this.t + arguments.length); }, { t: "T" }); return seen + String(r); });
  record("set values", function () { var m = new Set(["a", "b"]), seen = []; m.forEach(function (v, k, o) { seen.push(k + v + (o === m) + typeof this); }, 5); return seen; });
  record("map changed while iterating", function () { var m = new Map([[1, 1], [2, 2], [3, 3]]), seen = []; m.forEach(function (v, k) { seen.push(k); if (k === 1) { m.delete(2); m.set(4, 4); } if (k === 3) { m.delete(1); m.set(1, "again"); } if (k === 4) m.delete(4); }); return seen + "|" + [...m.keys()]; });
  record("set changed while iterating", function () { var s = new Set([1, 2, 3]), seen = []; s.forEach(function (v) { seen.push(v); s.delete(v); if (seen.length < 7) s.add(v); }); return seen + "|" + s.size; });
  record("cleared while iterating", function () { var m = new Map([[1, 1], [2, 2]]), s = new Set([1, 2]), seen = []; m.forEach(function (v) { seen.push(v); m.clear(); if (seen.length < 3) m.set(v + 5, v + 5); }); s.forEach(function (v) { seen.push(v); s.clear(); }); return seen; });
  record("nested and reentrant", function () { var s = new Set([1, 2]), n = 0, seen = []; s.forEach(function f(v) { seen.push(v); if (n++ < 2) s.forEach(f); }); return seen; });
  record("throws", function () { var s = new Set([1, 2]), seen = []; try { s.forEach(function (v) { seen.push(v); throw v; }); } catch (e) { seen.push("c" + e); } s.forEach(function (v) { var u; seen.push(typeof u); }); return seen; });
  record("bad receivers", function () { return [function () { Map.prototype.forEach.call(new Set(), function () { }); }, function () { new Set().forEach(); }, function () { new Map().forEach({}); }].map(function (f) { try { f(); return "none"; } catch (e) { return e.name; } }); });
  var kinds = [Int8Array, Uint8ClampedArray, Uint16Array, Int32Array, Float32Array, Float64Array, BigInt64Array];
  kinds.forEach(function (K) {
    var big = K === BigInt64Array, of = function () { return K.from([3, 1, 2, 250], big ? BigInt : Number); }, one = big ? 1n : 1;
    record(K.name, function () {
      var a = of(), seen = [];
      a.forEach(function (v, i, o) { seen.push(v + ":" + i + (o === a)); });
      return [seen, a.map(function (v) { return v + one; }), a.filter(function (v) { return v > one; }), a.some(function (v) { return v === one; }), a.every(function (v) { return v; }), a.find(function (v) { return v > one; }), a.findIndex(function (v) { return v === one; }), a.findLast(function (v) { return v > one; }), a.findLastIndex(function () { }), a.reduce(function (s, v) { return s + v; }), a.reduceRight(function (s, v, i) { return s + "," + v + i; }, ""), a.toSorted(function (x, y) { return x < y ? 1 : -1; }), a.sort(function (x, y) { return Number(x - y); })].join("|");
    });
  });
  record("typed array written while iterating", function () { var a = new Int8Array([1, 2, 3]); return a.map(function (v, i) { a[i + 1] = v * 100; return v; }) + "|" + a; });
  record("shrunk while iterating", function () { var b = new ArrayBuffer(4, { maxByteLength: 8 }), a = new Uint8Array(b), seen = []; a.set([1, 2, 3, 4]); a.forEach(function (v, i) { seen.push(String(v)); if (i === 1) b.resize(3); }); b.resize(8); a.forEach(function (v, i) { seen.push(v); if (i === 0) b.resize(2); if (i === 4) b.resize(8); }); return seen; });
  record("detached while iterating", function () { var a = new Uint8Array([1, 2, 3]), seen = []; a.forEach(function (v, i) { seen.push(String(v)); if (i === 0) a.buffer.transfer(); }); return seen; });
  record("map result conversions", function () { var order = []; var r = new Uint8Array(3).map(function (v, i) { return { valueOf: function () { order.push(i); return i * 2; } }; }); return r + "|" + order; });
  record("map result throws", function () { return new Uint8Array(3).map(function (v, i) { return i ? 1n : 1; }); });
  record("typed species", function () { class T extends Uint8Array { static get [Symbol.species]() { return Uint16Array; } } var r = new T([200, 2]).map(function (v) { return v * 2; }); return r.constructor.name + r; });
  record("array from", function () { return [Array.from({ length: 3, 1: "x" }, function (v, i) { return this.p + v + i; }, { p: "p" }), Array.from(new Set([1, 2]), function (v, i) { var u = w; var w = v; return u + "" + v + i + arguments.length; }), Array.from("ab", function (c) { return c + c; }), Uint8Array.from([1, 2], function (v) { return v * 3; }), Uint8Array.from({ length: 2, 0: 4, 1: 5 }, function (v, i) { return v + i; })].join("|"); });
  record("array from reads and maps in turn", function () { var seen = [], like = { length: 3, get 0() { seen.push("g0"); return 5; }, get 2() { seen.push("g2"); return 6; } }; var r = Array.from(like, function (v, i) { seen.push("c" + i + arguments.length); if (i === 0) like[1] = "late"; return v; }); return r + "|" + seen; });
  record("array from closes", function () { var closed = 0, it = { [Symbol.iterator]: function () { return { next: function () { return { value: 1, done: false }; }, return: function () { closed++; return {}; } }; } }; try { Array.from(it, function () { throw new RangeError(); }); } catch (e) { return e.name + closed; } });
  return log.join("\n");
})()
