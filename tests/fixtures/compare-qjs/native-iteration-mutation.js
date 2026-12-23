(function () {
  var log = [];
  function show(v) { return typeof v === "string" ? "'" + v + "'" : Array.isArray(v) ? "[" + Array.from(v, show).join() + "]" : typeof v === "function" ? "fn" : v && typeof v === "object" ? "{" + Object.keys(v).join() + "}" : Object.is(v, -0) ? "-0" : String(v); }
  var methods = {
    forEach: function (a, f) { return a.forEach(f); }, map: function (a, f) { return a.map(f); }, filter: function (a, f) { return a.filter(f); },
    some: function (a, f) { return a.some(function (v, i, o) { f(v, i, o); return false; }); }, every: function (a, f) { return a.every(function (v, i, o) { f(v, i, o); return true; }); },
    find: function (a, f) { return a.find(function (v, i, o) { f(v, i, o); return i === 5; }); }, findIndex: function (a, f) { return a.findIndex(function (v, i, o) { f(v, i, o); }); },
    findLast: function (a, f) { return a.findLast(function (v, i, o) { f(v, i, o); }); }, findLastIndex: function (a, f) { return a.findLastIndex(function (v, i, o) { f(v, i, o); return i === 0; }); },
    flatMap: function (a, f) { return a.flatMap(function (v, i, o) { return [f(v, i, o), [i]]; }); },
    reduce: function (a, f) { return a.reduce(function (s, v, i, o) { return s + show(f(v, i, o)); }, ""); }, reduceRight: function (a, f) { return a.reduceRight(function (s, v, i, o) { return s + show(f(v, i, o)); }, ""); },
    reduceBare: function (a, f) { return a.reduce(function (s, v, i, o) { return show(s) + show(f(v, i, o)); }); }
  };
  var changes = {
    none: function () {}, shrink: function (a) { a.length = 2; }, clear: function (a) { a.length = 0; }, grow: function (a) { a.push("new"); }, pop: function (a) { a.pop(); }, shift: function (a) { a.shift(); }, unshift: function (a) { a.unshift("front"); },
    "delete": function (a, i) { delete a[i + 1]; delete a[1]; }, convert: function (a, i) { a[i] = "x" + i; a[3] = 1.5; }, sparse: function (a) { a[5000000] = 1; a.length = 6; },
    getter: function (a, i) { if (i === 1) Object.defineProperty(a, 3, { get: function () { a.length = 5; return "got" + (this === a); }, configurable: true, enumerable: true }); },
    thrower: function (a, i) { if (i === 1) Object.defineProperty(a, 2, { get: function () { throw new RangeError("get"); }, configurable: true }); },
    freeze: function (a) { Object.freeze(a); }, prototype: function (a) { Object.setPrototypeOf(a, { __proto__: Array.prototype, 1: "proto1", 4: "proto4" }); delete a[4]; },
    named: function (a) { a.extra = 1; a["-1"] = 2; }, own: function (a) { a.push = a.map = null; }
  };
  var sources = {
    numbers: function () { return [1, 2, 3, 4, 5, 6]; }, mixed: function () { return [1, "b", null, {}, 5.5, undefined]; }, holes: function () { return [, 1, , 3, , 5]; }, empty: function () { return []; }, one: function () { return ["only"]; },
    wide: function () { return new Array(6); }, like: function () { return { length: 6, 0: "a", 2: "c", 5: "f", __proto__: { 1: "inherited" } }; }
  };
  for (var m in methods) for (var c in changes) for (var s in sources) {
    if (s === "wide" && c === "grow") continue;
    var seen = [], out, target = sources[s](), call = methods[m];
    if (s === "like") { if (/shrink|clear|grow|pop|shift/.test(c)) continue; for (var k in methods) if (Array.prototype[k]) Object.defineProperty(target, k, { value: Array.prototype[k], configurable: true }); }
    try {
      out = show(call(target, function (v, i, o) { seen.push(i + show(v) + (o === target ? "" : "?")); if (i % 2 === 0) changes[c](o, i); return v; }));
    } catch (e) { out = "throw " + e.name; }
    log.push(m + "/" + c + "/" + s + ":" + out + "<" + seen.join() + ">" + target.length);
  }
  var hash = 7, text = log.join("\n");
  for (var n = 0; n < text.length; n++) hash = (hash * 31 + text.charCodeAt(n)) % 4294967291;
  return log.length + ":" + hash + "\n" + log.filter(function (l) { return /getter|prototype|sparse/.test(l) && /holes|numbers/.test(l); }).join("\n");
})()
