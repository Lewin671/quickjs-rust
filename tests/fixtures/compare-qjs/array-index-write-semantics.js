(() => {
  function run(fn) {
    try { return 'ok:' + fn(); } catch (e) { return 'err:' + e.constructor.name; }
  }
  const strictNonWritable = (() => {
    'use strict';
    const a = [1, 2, 3];
    Object.defineProperty(a, 'length', { writable: false });
    const k = 3, ks = '3';
    const r = [
      run(() => { a[3] = 1; }),
      run(() => { a[k] = 1; }),
      run(() => { a[ks] = 1; }),
      run(() => { a[1000] = 1; }),
      run(() => { a[2000000] = 1; }),
      run(() => { Object.defineProperty(a, 3, { value: 1 }); }),
      Reflect.set(a, 3, 1),
      a.length,
      a[3]
    ];
    a[1] = 20;
    return r.concat([a[1]]).join(',');
  })();
  const sloppyNonWritable = (() => {
    const a = [1, 2, 3];
    Object.defineProperty(a, 'length', { writable: false });
    a[3] = 1;
    return [a.length, a[3], Object.hasOwn(a, '3')].join(',');
  })();
  const attrs = (() => {
    'use strict';
    const b = [1, 2, 3];
    Object.defineProperty(b, 1, { value: 'ne', writable: true, enumerable: false, configurable: false });
    b[1] = 'x';
    const k = 1; b[k] = 'y';
    b.fill('f', 1, 2);
    const d = Object.getOwnPropertyDescriptor(b, 1);
    const sp = [];
    Object.defineProperty(sp, 2000000, { value: 1, writable: true, enumerable: false, configurable: false });
    sp[2000000] = 2;
    Object.preventExtensions(sp);
    sp[2000000] = 3;
    const ds = Object.getOwnPropertyDescriptor(sp, 2000000);
    return [
      Object.keys(b).join('.'), d.value, d.enumerable, d.configurable,
      run(() => { delete b[1]; }),
      ds.value, ds.enumerable, ds.configurable,
      run(() => { sp[2000001] = 4; })
    ].join(',');
  })();
  const mutators = (() => {
    'use strict';
    const p = [1, 2, 3]; Object.defineProperty(p, 'length', { writable: false });
    const u = [1, 2, 3]; Object.defineProperty(u, 'length', { writable: false });
    const s = [1, 2, 3]; Object.defineProperty(s, 'length', { writable: false });
    return [
      run(() => p.push(9)), p.join('.'),
      run(() => u.unshift(9)), u.join('.'),
      run(() => s.splice(0, 0, 9)), s.join('.')
    ].join(',');
  })();
  const integrity = (() => {
    'use strict';
    const f = [1, 2, 3]; Object.freeze(f);
    const s = [1, , 3]; Object.seal(s);
    const ne = [1, , 3]; Object.preventExtensions(ne);
    return [
      run(() => { f[1] = 9; }), run(() => { f[3] = 9; }),
      run(() => { s[0] = 9; return s[0]; }), run(() => { s[1] = 9; }), run(() => { s[3] = 9; }),
      run(() => { ne[0] = 8; return ne[0]; }), run(() => { ne[1] = 8; })
    ].join(',');
  })();
  return [strictNonWritable, sloppyNonWritable, attrs, mutators, integrity].join('|');
})()
