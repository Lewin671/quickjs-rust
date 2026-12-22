(function () {
  var out = [];
  var { length: l, 0: z, "1": o, "a-b": d, toString: t } = "abc";
  out.push([l, z, o, d, typeof t].join());
  var { __proto__: p, constructor: c } = {};
  out.push([p === Object.prototype, c === Object].join());
  var { "\u{1F600}": e, "é": f, "\uD800": g, "": h, Infinity: i } = { "\u{1F600}": 1, "é": 2, "\uD800": 3, "": 4, Infinity: 5 };
  out.push([e, f, g, h, i].join());
  var reads = 0;
  var { x, ...r } = { get x() { return ++reads; }, y: 2 };
  out.push([x, reads, JSON.stringify(r)].join());
  ({ x: x, "y": reads } = { x: 7, y: 8 });
  out.push([x, reads].join());
  function shapes({ a, b: { c = 3 } = {} }) { return a + c; }
  out.push([{ a: 1 }, { b: { c: 1 }, a: 2 }, { z: 0, a: 3, b: {} }, Object.create({ a: 4 })].map(function (v) { return shapes(v); }).join());
  function primitive({ length }) { return length; }
  out.push([primitive("ab"), primitive([1]), primitive(5)].join());
  [null, undefined].forEach(function (v) { try { shapes(v); } catch (e) { out.push(e.name); } });
  return out.join("\n");
})()
