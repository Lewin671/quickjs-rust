(function () {
  var saved = {
    ObjectProto: Object.prototype,
    ArrayProto: Array.prototype,
    BooleanProto: Boolean.prototype,
    NumberProto: Number.prototype,
    StringProto: String.prototype,
    BigIntProto: BigInt.prototype,
    SymbolProto: Symbol.prototype,
    RegExpProto: RegExp.prototype,
    PromiseProto: Promise.prototype,
    MapProto: Map.prototype,
    SetProto: Set.prototype,
    ArrayBufferProto: ArrayBuffer.prototype,
    SharedArrayBufferProto: SharedArrayBuffer.prototype,
    Uint8ArrayProto: Uint8Array.prototype,
    Iterator: Iterator,
    IteratorProto: Iterator.prototype,
    DisposableStackProto: DisposableStack.prototype,
    AsyncDisposableStackProto: AsyncDisposableStack.prototype,
    MapGroupBy: Map.groupBy,
    AggregateError: AggregateError,
    Set: Set,
    SymbolFor: Symbol.for,
    SymbolKeyFor: Symbol.keyFor,
    getPrototypeOf: Object.getPrototypeOf,
    sym: Symbol("s")
  };

  var ab = new ArrayBuffer(4);
  new Uint8Array(ab).set([1, 2, 3, 4]);
  ab.constructor = undefined;
  var sab = new SharedArrayBuffer(4);
  new Uint8Array(sab).set([5, 6, 7, 8]);
  sab.constructor = undefined;
  var ta = new Uint8Array([3, 1, 2]);
  ta.constructor = undefined;
  var s1 = new Set([1]);
  var s2 = new Set([2]);
  var ds = new DisposableStack();
  var ads = new AsyncDisposableStack();
  var p = Promise.resolve(1);
  p.constructor = undefined;
  var customRe = /-/;
  customRe.constructor = undefined;

  var hostileCalls = 0;
  function Hostile() {
    hostileCalls += 1;
    throw new saved.AggregateError([], "hostile constructor invoked");
  }
  Hostile.prototype = { hostile: true };
  Hostile.iterator = saved.sym;

  var names = [
    "Object", "Array", "Boolean", "Number", "String", "BigInt", "Symbol",
    "RegExp", "Promise", "AggregateError", "Map", "Set", "ArrayBuffer",
    "SharedArrayBuffer", "Uint8Array", "Iterator", "DisposableStack",
    "AsyncDisposableStack"
  ];
  for (var i = 0; i < names.length; i++) {
    globalThis[names[i]] = Hostile;
  }

  /* Also shadow RegExp lexically in a block scope */
  var re;
  {
    let RegExp = Hostile;
    re = /foo(\d+)/;
  }
  var out = [];
  out.push(saved.getPrototypeOf(re) === saved.RegExpProto && re.exec("foo9")[1] === "9");
  out.push(saved.getPrototypeOf({}) === saved.ObjectProto);
  out.push(saved.getPrototypeOf([]) === saved.ArrayProto);
  out.push([...[1, 2]].join(",") === "1,2");
  out.push("abc123".match("\\d+")[0] === "123");
  out.push("abc123".search("\\d+") === 3);
  out.push("a-b".split(customRe).join(":") === "a:b");
  out.push(saved.getPrototypeOf(true) === saved.BooleanProto);
  out.push(saved.getPrototypeOf(1) === saved.NumberProto);
  out.push(saved.getPrototypeOf("x") === saved.StringProto);
  out.push(saved.getPrototypeOf(1n) === saved.BigIntProto);
  out.push(saved.getPrototypeOf(saved.sym) === saved.SymbolProto);
  out.push(saved.SymbolKeyFor(saved.SymbolFor("overwritten-key")) === "overwritten-key");
  out.push(saved.getPrototypeOf(ab.slice(0, 2)) === saved.ArrayBufferProto);
  out.push(saved.getPrototypeOf(sab.slice(0, 2)) === saved.SharedArrayBufferProto);
  out.push(saved.getPrototypeOf(ta.slice(0, 2)) === saved.Uint8ArrayProto);
  out.push(saved.getPrototypeOf(ta.toSorted()) === saved.Uint8ArrayProto);
  out.push(saved.IteratorProto.constructor === saved.Iterator);
  out.push(saved.getPrototypeOf(saved.MapGroupBy([1, 2], function (v) { return v; })) === saved.MapProto);
  out.push(saved.getPrototypeOf(s1.union(s2)) === saved.SetProto);
  out.push(new saved.AggregateError(new saved.Set([4, 5]), "m").errors.join(",") === "4,5");
  out.push(saved.getPrototypeOf(ds.move()) === saved.DisposableStackProto);
  out.push(saved.getPrototypeOf(ads.move()) === saved.AsyncDisposableStackProto);
  out.push(saved.getPrototypeOf(p.then(function () {})) === saved.PromiseProto);
  out.push(hostileCalls === 0);

  return out.join("|");
})()
