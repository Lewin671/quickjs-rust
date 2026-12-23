(function () {
  var log = [];
  function record(label, run) {
    var outcome;
    try { outcome = String(run()); } catch (e) { outcome = "throw " + (e instanceof Error ? e.name : String(e)); }
    log.push(label + "=" + outcome);
  }
  function numbers(n, spread) { var a = [], x = 12345; for (var i = 0; i < n; i++) { x = (x * 1103515245 + 12345) % 2147483648; a.push({ k: Math.floor(x / 65536) % spread, i: i }); } return a; }
  function text(a) { return a.map(function (v) { return v.k + "." + v.i; }).join(" "); }
  record("stable for every length", function () { for (var n = 0; n < 80; n++) for (var s = 1; s < 50; s += 12) { var a = numbers(n, s), b = a.slice().sort(function (x, y) { return x.k - y.k; }), e = a.map(function (v) { return v.k * 1000 + v.i; }).sort(function (x, y) { return x - y; }); if (b.map(function (v) { return v.k * 1000 + v.i; }).join() !== e.join()) return "wrong at " + n + "/" + s; } return "ok"; });
  record("descending order", function () { return text(numbers(20, 5).sort(function (x, y) { return y.k - x.k; })); });
  record("reversed input", function () { return [9, 8, 7, 6, 5, 4, 3, 2, 1].sort(function (a, b) { return a - b; }) + "|" + [3, 3, 2, 2, 1, 1].map(function (k, i) { return { k: k, i: i }; }).sort(function (a, b) { return a.k - b.k; }).map(function (v) { return v.i; }); });
  record("holes and undefined", function () { var n = 0, a = [3, , undefined, 1, , 2, undefined]; a.sort(function (x, y) { if (x === undefined || y === undefined) n++; return x - y; }); return [n, a.length, 4 in a, 5 in a, a.slice(0, 5)].join(); });
  record("result conversions", function () { return [[3, 1, 2].sort(function (a, b) { return String(a - b); }), [3, 1, 2].sort(function (a, b) { return { valueOf: function () { return a - b; } }; }), [3, 1, 2].sort(function () { return NaN; }), [3, 1, 2].sort(function () { }), [3, 1, 2].sort(function (a, b) { return a > b; }), [1, 2, 3].sort(function (a, b) { return a < b ? Infinity : -Infinity; })].join("|"); });
  record("symbol result", function () { return [3, 1].sort(function () { return Symbol(); }); });
  record("bigint result", function () { return [3n, 1n].sort(function (a, b) { return a - b; }); });
  record("throw leaves the array", function () { var a = [4, 3, 2, 1], n = 0; try { a.sort(function (x, y) { if (++n === 3) throw "stop"; return x - y; }); } catch (e) { return e + a; } });
  record("conversion throws", function () { var a = [2, 1]; try { a.sort(function () { return { valueOf: function () { throw "conv"; } }; }); } catch (e) { return e + a; } });
  record("array changed by the comparator", function () { var a = [5, 3, 4, 1, 2], done = false; a.sort(function (x, y) { if (!done) { done = true; a[0] = 99; a.push(7); } return x - y; }); return a; });
  record("array truncated by the comparator", function () { var a = [5, 3, 4, 1, 2]; a.sort(function (x, y) { a.length = 1; return x - y; }); return a; });
  record("nested sort", function () { return [[3, 1], [2, 9], [0, 5]].sort(function (a, b) { return a.sort(function (x, y) { return x - y; })[0] - b.slice().sort(function (x, y) { return x - y; })[0]; }).join("|"); });
  record("same comparator nested", function () { var depth = 0; function cmp(a, b) { var r = a - b; if (depth === 0) { depth = 1; [2, 1, 3].sort(cmp); depth = 0; } return r; } return [3, 1, 2].sort(cmp); });
  record("comparator with captures", function () { var fs = []; [3, 1, 2].sort(function (a, b) { var d = a - b; fs.push(function () { return d === a - b; }); return d; }); return fs.every(function (f) { return f(); }); });
  record("comparator forms", function () { return [[2, 1].sort(new Proxy(function (a, b) { return a - b; }, {})), [1, 2].sort(function (a, b) { return this.s * (a - b); }.bind({ s: -1 })), ["b", "a"].sort(function () { return arguments[0] < arguments[1] ? -1 : 1; }), [2, 1].sort(function (a, b) { "use strict"; return this === undefined ? a - b : 0; }), ["b", "a", "c"].sort(Function.prototype.call.bind(String.prototype.localeCompare))].join("|"); });
  record("toSorted", function () { var a = [3, , 1]; var r = a.toSorted(function (x, y) { return x - y; }); return r + "|" + r.length + (1 in a) + (2 in r); });
  record("array-like", function () { var o = { length: 4, 0: "d", 2: "a", 3: "b" }; Array.prototype.sort.call(o, function (x, y) { return x < y ? -1 : 1; }); return JSON.stringify(o); });
  record("getter elements", function () { var a = [3, 2, 1], sets = []; Object.defineProperty(a, 1, { get: function () { return 2; }, set: function (v) { sets.push(v); } }); a.sort(function (x, y) { return x - y; }); return a; });
  record("typed array", function () { var a = new Float64Array([3, NaN, -0, 0, 1]), n = 0; a.sort(function (x, y) { n++; return x - y || 0; }); return Array.from(a, function (v) { return Object.is(v, -0) ? "-0" : v; }); });
  record("typed array default order", function () { return Array.from(new Float64Array([3, NaN, 0, -0, -Infinity, 1]).sort(), function (v) { return Object.is(v, -0) ? "-0" : v; }); });
  record("typed array throws", function () { var a = new Int8Array([3, 2, 1]); try { a.sort(function () { throw "t"; }); } catch (e) { return e + a; } });
  return log.join("\n");
})()
