(function () {
  var out = [];
  function walk(label, make, step) { var c = make(), seen = [], n = 0; for (var v of step(c)) { seen.push(String(v)); if (n++ < 3) { c.clear(); if (c.add) { c.add(n + 10); c.add(n + 20); } else { c.set(n + 10, "a"); c.set(n + 20, "b"); } } if (n > 20) break; } out.push(label + ":" + seen.join(" ")); }
  function set() { return new Set([1, 2]); }
  function map() { return new Map([[1, "x"], [2, "y"]]); }
  ["keys", "values", "entries"].forEach(function (k) { walk("set." + k, set, function (c) { return c[k](); }); walk("map." + k, map, function (c) { return c[k](); }); });
  var it = new Set([1, 2, 3]), i = it.values(); i.next(); i.next(); it.clear(); it.add(7); out.push(JSON.stringify([i.next(), i.next()])); it.add(8); out.push(JSON.stringify(i.next()));
  var m = new Map([[1, 1], [2, 2]]), e = m.entries(); e.next(); m.delete(1); m.delete(2); m.set(3, 3); out.push(JSON.stringify([e.next(), [...m], [...m.keys()]]));
  var only = new Set([1]), count = 0; only.forEach(function (v) { count++; only.delete(v); if (count < 5) only.add(v); }); out.push(count + ":" + only.size);
  var s = new Set([1, 2, 3]); out.push([...s.union(new Set([4]))].join() + s.isSubsetOf(new Set([1, 2, 3, 4])));
  var a = new Set([1, 2]); out.push([...a.difference({ size: 1, has: function (v) { if (v === 1) { a.clear(); a.add(9); } return v === 9; }, keys: function () { return [][Symbol.iterator](); } })].join());
  return out.join("\n");
})()
