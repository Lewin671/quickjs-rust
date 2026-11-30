(function () {
  function throwsTypeError(fn) {
    try { fn(); return false; }
    catch (e) { return e instanceof TypeError; }
  }
  var o = {};
  o['\0foo'] = 42;
  o['\0ErrorData'] = 1;
  o['\0PromiseResult'] = 2;
  o['\0RegExpSource'] = 'x';
  o.normal = 3;
  var forIn = [];
  for (var k in o) { forIn.push(k); }

  var target = {};
  var wm = new WeakMap([[target, 'secret']]);
  var ws = new WeakSet([target]);
  var wr = new WeakRef(target);
  var r = /abc/;
  r['\0RegExpSource'] = 'xyz';
  var b = new Boolean(true);
  b['\0BooleanData'] = false;
  var n = new Number(7);
  n['\0NumberData'] = 99;
  var bi = Object(5n);
  bi['\0BigIntData'] = 99n;
  var sym = Symbol('real');
  var boxedSym = Object(sym);
  boxedSym['\0SymbolDescription'] = 'fake';
  boxedSym['\0SymbolWrapped'] = Symbol('other');
  var buf = new ArrayBuffer(8);
  var dv = new DataView(buf, 2, 4);
  dv.setUint8(0, 77);
  dv['\0DataViewByteOffset'] = 0;

  var proxy = new Proxy({}, {});
  var revocable = Proxy.revocable({}, {});
  revocable.revoke();
  wm.set(proxy, 42);
  wm.set(revocable.proxy, 99);
  ws.add(proxy);
  ws.add(revocable.proxy);

  return JSON.stringify([
    Object.keys(o),
    Object.getOwnPropertyNames(o),
    Reflect.ownKeys(o),
    forIn,
    JSON.stringify(o),
    wm['\0weak_map_entries'] === undefined,
    ws['\0weak_set_entries'] === undefined,
    wr['\0WeakRefTarget'] === undefined,
    throwsTypeError(function () { WeakRef.prototype.deref.call({ '\0WeakRefTarget': 999 }); }),
    throwsTypeError(function () { WeakMap.prototype.get.call({ '\0weak_map': true }, target); }),
    throwsTypeError(function () { WeakSet.prototype.has.call({ '\0weak_set': true }, target); }),
    throwsTypeError(function () { Boolean.prototype.valueOf.call({ '\0BooleanData': true }); }),
    throwsTypeError(function () { Number.prototype.valueOf.call({ '\0NumberData': 1 }); }),
    throwsTypeError(function () { BigInt.prototype.valueOf.call({ '\0BigIntData': 1n }); }),
    throwsTypeError(function () { DataView.prototype.getUint8.call({ '\0DataViewBuffer': buf }, 0); }),
    throwsTypeError(function () { Promise.prototype.then.call({ '\0PromiseState': 'fulfilled' }); }),
    r.source === 'abc' && r.test('abc') && !r.test('xyz'),
    b.valueOf() === true && JSON.stringify(b) === 'true',
    n.valueOf() === 7 && JSON.stringify(n) === '7',
    bi.valueOf() === 5n,
    boxedSym.description === 'real' && boxedSym.valueOf() === sym,
    dv.byteOffset === 2 && dv.getUint8(0) === 77,
    wm.get(proxy) === 42 && wm.get(revocable.proxy) === 99,
    ws.has(proxy) && ws.has(revocable.proxy)
  ]);
})()
