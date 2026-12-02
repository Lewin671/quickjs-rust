(function () {
  var saved = {
    Object: Object,
    ObjectProto: Object.prototype,
    Array: Array,
    ArrayProto: Array.prototype,
    ArrayIsArray: Array.isArray,
    ArrayProtoValues: Array.prototype.values,
    Function: Function,
    FunctionProto: Function.prototype,
    BooleanProto: Boolean.prototype,
    NumberProto: Number.prototype,
    StringProto: String.prototype,
    BigInt: BigInt,
    BigIntProto: BigInt.prototype,
    Symbol: Symbol,
    SymbolProto: Symbol.prototype,
    SymbolFor: Symbol.for,
    SymbolKeyFor: Symbol.keyFor,
    SymbolIterator: Symbol.iterator,
    SymbolSplit: Symbol.split,
    SymbolReplace: Symbol.replace,
    SymbolSpecies: Symbol.species,
    RegExp: RegExp,
    RegExpProto: RegExp.prototype,
    Promise: Promise,
    PromiseProto: Promise.prototype,
    AggregateError: AggregateError,
    Map: Map,
    MapProto: Map.prototype,
    MapGroupBy: Map.groupBy,
    Set: Set,
    SetProto: Set.prototype,
    ArrayBuffer: ArrayBuffer,
    ArrayBufferProto: ArrayBuffer.prototype,
    SharedArrayBuffer: SharedArrayBuffer,
    SharedArrayBufferProto: SharedArrayBuffer.prototype,
    Uint8Array: Uint8Array,
    Uint8ArrayProto: Uint8Array.prototype,
    Iterator: Iterator,
    IteratorProto: Iterator.prototype,
    IteratorFrom: Iterator.from,
    DisposableStack: DisposableStack,
    DisposableStackProto: DisposableStack.prototype,
    AsyncDisposableStack: AsyncDisposableStack,
    AsyncDisposableStackProto: AsyncDisposableStack.prototype,
    getPrototypeOf: Object.getPrototypeOf,
    getOwnPropertyDescriptor: Object.getOwnPropertyDescriptor,
    protoGetter: Object.getOwnPropertyDescriptor(Object.prototype, "__proto__").get,
    sym: Symbol("desc"),
    throwTypeError: Object.getOwnPropertyDescriptor(Function.prototype, "callee" in Function.prototype ? "callee" : "arguments").get
  };

  var ab = new ArrayBuffer(4);
  new Uint8Array(ab).set([1, 2, 3, 4]);
  var abForTransfer = new ArrayBuffer(4);
  new Uint8Array(abForTransfer).set([5, 6, 7, 8]);
  var sab = new SharedArrayBuffer(4);
  new Uint8Array(sab).set([9, 10, 11, 12]);
  var ta = new Uint8Array([10, 20, 30, 40]);
  var s1 = new Set([1, 2]);
  var s2 = new Set([2, 3]);
  var m = new Map([["a", 1], ["b", 2]]);
  var ds = new DisposableStack();
  var ads = new AsyncDisposableStack();
  var p = Promise.resolve(42);
  p.constructor = undefined;
  var pFin = Promise.resolve(42);

  var names = [
    "Object", "Array", "Function", "Boolean", "Number", "String", "BigInt",
    "Symbol", "RegExp", "Promise", "Error", "TypeError", "AggregateError",
    "Map", "Set", "ArrayBuffer", "SharedArrayBuffer", "Uint8Array", "Int32Array",
    "Iterator", "DisposableStack", "AsyncDisposableStack"
  ];
  for (var i = 0; i < names.length; i++) {
    delete globalThis[names[i]];
  }

  var out = [];

  /* Literals, templates, classes */
  var obj = { a: 1 };
  var arr = [1, 2];
  var re = /a(b)/g;
  var execRes = re.exec("xaby");
  out.push(saved.getPrototypeOf(obj) === saved.ObjectProto);
  out.push(saved.getPrototypeOf(arr) === saved.ArrayProto);
  out.push(saved.getPrototypeOf(re) === saved.RegExpProto);
  out.push(execRes[0] + ":" + execRes[1]);
  var tpl = (function (s, v) {
    return s[0] + v + ":" + saved.ArrayIsArray(s) + ":" + saved.ArrayIsArray(s.raw);
  })`k=${7}`;
  out.push(tpl);
  class Base { m() { return 1; } }
  class Sub extends Base { m() { return super.m() + 1; } }
  out.push(new Sub().m());

  /* Spread, for-of, destructuring, built-in iterators */
  var spread = [...[1, 2], ..."ab"];
  var sum = 0;
  for (var x of [3, 4, 5]) sum += x;
  var [d1, d2] = [6, 7];
  var mapKeys = [...m.keys()];
  var setVals = [...s1.values()];
  var matchAll = [..."ab1ab2".matchAll(/ab(\d)/g)].map(function (r) { return r[1]; });
  out.push(spread.join(","));
  out.push(sum + ":" + d1 + ":" + d2);
  out.push(mapKeys.join(",") + ":" + setVals.join(",") + ":" + matchAll.join(","));
  out.push(saved.getPrototypeOf(saved.getPrototypeOf([][saved.SymbolIterator]())) === saved.IteratorProto);
  out.push(saved.getPrototypeOf(saved.getPrototypeOf("a"[saved.SymbolIterator]())) === saved.IteratorProto);
  out.push(saved.getPrototypeOf(saved.getPrototypeOf(m.keys())) === saved.IteratorProto);
  out.push(saved.getPrototypeOf(saved.getPrototypeOf(s1.values())) === saved.IteratorProto);

  /* Generators, async functions, async generators */
  function* gen() { yield 10; yield 20; }
  var g1 = gen();
  out.push([...g1].join(","));
  var genIntrinsicProto = saved.getPrototypeOf(gen.prototype);
  gen.prototype = null;
  out.push(saved.getPrototypeOf(gen()) === genIntrinsicProto);
  async function af() { return 1; }
  async function* agen() { yield 1; }
  var agenIntrinsicProto = saved.getPrototypeOf(agen.prototype);
  agen.prototype = null;
  out.push(saved.getPrototypeOf(agen()) === agenIntrinsicProto);
  out.push(typeof af === "function");

  /* String & RegExp intrinsic resolution */
  out.push("hello123".match("\\d+")[0]);
  out.push("hello123".search("\\d+"));
  out.push([..."a1b2".matchAll("\\d")].map(function (r) { return r[0]; }).join(","));
  var customRe = /-/;
  customRe.constructor = undefined;
  out.push("a-b-c".split(customRe).join("|"));
  out.push("a-b".replace(/-/g, "_"));

  /* Primitive prototypes via Object.getPrototypeOf and __proto__ */
  out.push(saved.getPrototypeOf(true) === saved.BooleanProto);
  out.push(saved.getPrototypeOf(1) === saved.NumberProto);
  out.push(saved.getPrototypeOf("s") === saved.StringProto);
  out.push(saved.getPrototypeOf(1n) === saved.BigIntProto);
  out.push(saved.getPrototypeOf(saved.sym) === saved.SymbolProto);
  out.push(saved.protoGetter.call(1n) === saved.BigIntProto);
  out.push(saved.getPrototypeOf(saved.Object(1n)) === saved.BigIntProto);

  /* Symbol registry */
  var regSym = saved.SymbolFor("deleted-global-key");
  out.push(saved.SymbolKeyFor(regSym) === "deleted-global-key");
  out.push(saved.SymbolFor("deleted-global-key") === regSym);

  /* ArrayBuffer, SharedArrayBuffer, TypedArray */
  ab.constructor = undefined;
  var abSlice = ab.slice(1, 3);
  out.push(saved.getPrototypeOf(abSlice) === saved.ArrayBufferProto && abSlice.byteLength === 2);
  var abMoved = abForTransfer.transfer();
  out.push(saved.getPrototypeOf(abMoved) === saved.ArrayBufferProto && abMoved.byteLength === 4 && abForTransfer.detached);
  sab.constructor = undefined;
  var sabSlice = sab.slice(1, 3);
  out.push(saved.getPrototypeOf(sabSlice) === saved.SharedArrayBufferProto && sabSlice.byteLength === 2);
  ta.constructor = undefined;
  var taSlice = ta.slice(1, 3);
  var taSub = ta.subarray(1, 3);
  var taRev = ta.toReversed();
  out.push(saved.getPrototypeOf(taSlice) === saved.Uint8ArrayProto && taSlice.join(",") === "20,30");
  out.push(saved.getPrototypeOf(taSub) === saved.Uint8ArrayProto && taSub.join(",") === "20,30");
  out.push(saved.getPrototypeOf(taRev) === saved.Uint8ArrayProto && taRev.join(",") === "40,30,20,10");

  /* Iterator helpers & Iterator.from & Iterator.prototype.constructor */
  out.push(saved.IteratorProto.constructor === saved.Iterator);
  var setterThrew = false;
  try { saved.IteratorProto.constructor = 1; } catch (e) { setterThrew = true; }
  out.push(setterThrew);
  var wrapped = saved.IteratorFrom({ next: function () { return { value: 9, done: true }; } });
  out.push(saved.getPrototypeOf(saved.getPrototypeOf(wrapped)) === saved.IteratorProto);
  out.push([1, 2, 3].values().map(function (v) { return v * 2; }).toArray().join(","));

  /* Map.groupBy, Set.prototype.union, AggregateError */
  var grouped = saved.MapGroupBy([1, 2, 3, 4], function (v) { return v % 2; });
  out.push(saved.getPrototypeOf(grouped) === saved.MapProto && grouped.get(0).join(",") === "2,4");
  var unioned = s1.union(s2);
  out.push(saved.getPrototypeOf(unioned) === saved.SetProto && [...unioned].join(",") === "1,2,3");
  var agg = new saved.AggregateError(new saved.Set([7, 8]), "boom");
  out.push(saved.ArrayIsArray(agg.errors) && agg.errors.join(",") === "7,8");

  /* DisposableStack.prototype.move & AsyncDisposableStack.prototype.move */
  var ds2 = ds.move();
  var ads2 = ads.move();
  out.push(saved.getPrototypeOf(ds2) === saved.DisposableStackProto);
  out.push(saved.getPrototypeOf(ads2) === saved.AsyncDisposableStackProto);

  /* Promise.prototype.then / finally default species */
  var p2 = p.then(function (v) { return v; });
  var p3 = pFin.finally(function () {});
  out.push(saved.getPrototypeOf(p2) === saved.PromiseProto);
  out.push(saved.getPrototypeOf(p3) === saved.PromiseProto);

  /* Strict arguments intrinsics */
  (function strictArgs() {
    "use strict";
    out.push(arguments[saved.SymbolIterator] === saved.ArrayProtoValues);
    out.push(saved.getOwnPropertyDescriptor(arguments, "callee").get === saved.throwTypeError);
  })(1, 2);

  return out.join("|");
})()
