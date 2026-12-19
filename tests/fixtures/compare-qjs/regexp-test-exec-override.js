(function() {
  var log = [];
  var r = /abc/;
  r.exec = function(s) { log.push('own:' + s); return s === 'ok' ? {} : null; };
  var a = r.test('ok');
  var b = r.test('abc');
  r.exec = 123;
  var c = r.test('abc');
  var order = [];
  var o = { get exec() { order.push('exec'); return function(s) { order.push(s); return {}; }; } };
  var d = RegExp.prototype.test.call(o, 'v');
  var orig = RegExp.prototype.exec;
  var e;
  try {
    RegExp.prototype.exec = function(s) { log.push('proto:' + s); return {}; };
    e = /zzz/.test('hi');
  } finally {
    RegExp.prototype.exec = orig;
  }
  var f = /a/;
  f.exec = 1;
  var fm = String('a'.match(f));
  var fr = 'a'.replace(f, 'b');
  var fs = 'a'.search(f);
  var fsp = 'bab'.split(f).join(',');
  var fg = /a/g;
  fg.exec = 1;
  var fma = Array.from('aba'.matchAll(fg), function(m) { return m[0]; }).join(',');
  var pHits = 0;
  var p = /a/;
  p.exec = new Proxy(function() { pHits += 1; return null; }, {});
  var pt = p.test('a');
  var pm = 'a'.match(p);
  var pr = 'a'.replace(p, 'b');
  var ps = 'a'.search(p);
  class SubProxyRe extends RegExp {
    constructor(src, flg) {
      super(src, flg);
      this.exec = new Proxy(function() { pHits += 1; return null; }, {});
    }
  }
  var psp = 'bab'.split(new SubProxyRe('a')).join(',');
  var pma = Array.from('aba'.matchAll(new SubProxyRe('a', 'g'))).length;
  return [a, b, c, d, e, order.join(','), log.join(','), fm, fr, fs, fsp, fma, pt, pm, pr, ps, psp, pma, pHits].join('|');
})()
