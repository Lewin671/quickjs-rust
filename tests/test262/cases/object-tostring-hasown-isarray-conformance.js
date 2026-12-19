// Derived from: test/built-ins/Object/prototype/toString/Object.prototype.toString.call-arguments.js
/*---
description: Object.create(arguments) toString tag, Proxy prototype on primitives, Object.hasOwn revoked Proxy, and unified IsArray (7.2.2) across Array.isArray, concat, flat, species, JSON.stringify, and JSON.parse
---*/
var argsObj = (function() { return arguments; })(1);
if (Object.prototype.toString.call(Object.create(argsObj)) !== '[object Object]') {
  throw new Error('Object.create(arguments) must be [object Object]');
}
if (Object.prototype.toString.call(argsObj) !== '[object Arguments]') {
  throw new Error('arguments itself must remain [object Arguments]');
}
var origProto = Object.getPrototypeOf(Number.prototype);
var receivers = [];
try {
  Object.setPrototypeOf(Number.prototype, new Proxy(origProto, {
    get: function(target, prop, receiver) {
      if (prop === Symbol.toStringTag) {
        receivers.push('tag:' + typeof receiver);
        return 'CustomNum';
      }
      if (prop === 'probe') {
        receivers.push('prop:' + typeof receiver);
        return 9;
      }
      return Reflect.get(target, prop, receiver);
    }
  }));
  if (Object.prototype.toString.call(1) !== '[object CustomNum]') {
    throw new Error('toString on primitive must invoke Proxy prototype get trap');
  }
  if ((1).probe !== 9) {
    throw new Error('primitive property get must invoke Proxy prototype get trap');
  }
  if (receivers.join(',') !== 'tag:object,prop:number') {
    throw new Error('unexpected receivers: ' + receivers.join(','));
  }
} finally {
  Object.setPrototypeOf(Number.prototype, origProto);
}
var rev = Proxy.revocable({ a: 1 }, {});
rev.revoke();
var threw = false;
try { Object.hasOwn(rev.proxy, 'a'); } catch (e) { threw = e instanceof TypeError; }
if (!threw) throw new Error('Object.hasOwn on revoked Proxy must throw TypeError');
if (Array.isArray(new Proxy(Array.prototype, {})) !== true) {
  throw new Error('Array.isArray(new Proxy(Array.prototype, {})) must be true');
}
if ([].concat(Array.prototype).length !== 0) {
  throw new Error('[].concat(Array.prototype).length must be 0');
}
if ([Array.prototype].flat().length !== 0) {
  throw new Error('[Array.prototype].flat().length must be 0');
}
if (JSON.stringify(Array.prototype) !== '[]') {
  throw new Error('JSON.stringify(Array.prototype) must be []');
}
if (JSON.stringify(new Proxy(Array.prototype, {})) !== '[]') {
  throw new Error('JSON.stringify(new Proxy(Array.prototype, {})) must be []');
}
var reviverKeys = [];
JSON.parse('{"a":1,"b":2}', function(k, v) {
  if (k === 'a') {
    this.b = Array.prototype;
  }
  if (k === 'b') {
    reviverKeys.push(Array.isArray(v) + ':' + v.length);
  }
  return v;
});
if (reviverKeys.join(',') !== 'true:0') {
  throw new Error('JSON.parse reviver must treat Array.prototype as IsArray, got: ' + reviverKeys.join(','));
}
var speciesCalled = false;
var origSpecies = Object.getOwnPropertyDescriptor(Array, Symbol.species);
try {
  Object.defineProperty(Array, Symbol.species, {
    configurable: true,
    get: function() { speciesCalled = true; return Array; }
  });
  Array.prototype.map.call(Array.prototype, function(x) { return x; });
} finally {
  Object.defineProperty(Array, Symbol.species, origSpecies);
}
if (!speciesCalled) {
  throw new Error('ArraySpeciesCreate must treat Array.prototype as IsArray');
}
