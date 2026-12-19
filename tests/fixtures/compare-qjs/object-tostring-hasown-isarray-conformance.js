(function() {
  var argsObj = (function() { return arguments; })(1);
  var childTag = Object.prototype.toString.call(Object.create(argsObj));
  var argsTag = Object.prototype.toString.call(argsObj);
  var origNumProto = Object.getPrototypeOf(Number.prototype);
  var primTag, primProp, seen = [];
  try {
    Object.setPrototypeOf(Number.prototype, new Proxy(origNumProto, {
      get: function(t, p, r) {
        if (p === Symbol.toStringTag) { seen.push(typeof r); return 'NumProxy'; }
        if (p === 'x') { seen.push(typeof r); return 42; }
        return Reflect.get(t, p, r);
      }
    }));
    primTag = Object.prototype.toString.call(1);
    primProp = (1).x;
  } finally {
    Object.setPrototypeOf(Number.prototype, origNumProto);
  }
  var rev = Proxy.revocable({}, {});
  rev.revoke();
  var revErr = false;
  try { Object.hasOwn(rev.proxy, 'a'); } catch (e) { revErr = e instanceof TypeError; }
  var proxyArrProto = Array.isArray(new Proxy(Array.prototype, {}));
  var concatLen = [].concat(Array.prototype).length;
  var flatLen = [Array.prototype].flat().length;
  var jsonDirect = JSON.stringify(Array.prototype);
  var jsonProxy = JSON.stringify(new Proxy(Array.prototype, {}));
  var reviverSeen = [];
  JSON.parse('{"a":1,"b":2}', function(k, v) {
    if (k === 'a') { this.b = Array.prototype; }
    if (k === 'b') { reviverSeen.push(Array.isArray(v) + ':' + v.length); }
    return v;
  });
  var speciesSeen = false;
  var origSpecies = Object.getOwnPropertyDescriptor(Array, Symbol.species);
  try {
    Object.defineProperty(Array, Symbol.species, {
      configurable: true,
      get: function() { speciesSeen = true; return Array; }
    });
    Array.prototype.map.call(Array.prototype, function(x) { return x; });
  } finally {
    Object.defineProperty(Array, Symbol.species, origSpecies);
  }
  return [
    childTag, argsTag, primTag, primProp, seen.join(','), revErr,
    proxyArrProto, concatLen, flatLen, jsonDirect, jsonProxy,
    reviverSeen.join(','), speciesSeen
  ].join('|');
})()
