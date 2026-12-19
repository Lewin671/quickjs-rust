// Derived from: test/built-ins/RegExp/prototype/Symbol.match/exec-invocation.js
/*---
description: RegExpExec (ES2025 22.2.7.1) honors Get(R, "exec"), callable Proxy exec, and builtin fallback across test, match, replace, search, split, and matchAll
---*/
var order = [];
var target = {
  get exec() {
    order.push('exec');
    return function(s) {
      order.push('call:' + s);
      return s === 'ok' ? {} : null;
    };
  }
};
var arg = { toString: function() { order.push('toString'); return 'ok'; } };
if (RegExp.prototype.test.call(target, arg) !== true) {
  throw new Error('expected true from custom exec');
}
if (order.join(',') !== 'toString,exec,call:ok') {
  throw new Error('unexpected order: ' + order.join(','));
}
var re = /abc/;
re.exec = function() { return null; };
if (re.test('abc') !== false) {
  throw new Error('own exec override must bypass builtin match');
}
re.exec = function() { return 1; };
var threw = false;
try { re.test('abc'); } catch (e) { threw = e instanceof TypeError; }
if (!threw) throw new Error('primitive exec return must throw TypeError');

// Non-callable exec falls back to RegExpBuiltinExec across all RegExpExec callers.
var r = /a/;
r.exec = 1;
if (r.test('a') !== true) throw new Error('test fallback failed');
if (String('a'.match(r)) !== 'a') throw new Error('match fallback failed');
if ('a'.replace(r, 'b') !== 'b') throw new Error('replace fallback failed');
if ('a'.search(r) !== 0) throw new Error('search fallback failed');
if ('bab'.split(r).join(',') !== 'b,b') throw new Error('split fallback failed');

var rg = /a/g;
rg.exec = 1;
var allFallback = Array.from('aba'.matchAll(rg), function(m) { return m[0]; });
if (allFallback.join(',') !== 'a,a') throw new Error('matchAll fallback failed');

// Callable Proxy exec is invoked across all RegExpExec callers.
var proxyCalls = 0;
var pExec = new Proxy(function() {
  proxyCalls += 1;
  return null;
}, {});
var rp = /a/;
rp.exec = pExec;
if (rp.test('a') !== false) throw new Error('proxy test failed');
if ('a'.match(rp) !== null) throw new Error('proxy match failed');
if ('a'.replace(rp, 'b') !== 'a') throw new Error('proxy replace failed');
if ('a'.search(rp) !== -1) throw new Error('proxy search failed');
if (proxyCalls !== 4) throw new Error('expected 4 proxy exec calls, got ' + proxyCalls);

// Callable Proxy exec on Symbol.split / Symbol.matchAll via species constructor.
class SubProxyRe extends RegExp {
  constructor(p, f) {
    super(p, f);
    this.exec = new Proxy(function() { return null; }, {});
  }
}
if ('bab'.split(new SubProxyRe('a')).join(',') !== 'bab') {
  throw new Error('proxy split failed');
}
if (Array.from('aba'.matchAll(new SubProxyRe('a', 'g'))).length !== 0) {
  throw new Error('proxy matchAll failed');
}

// Inherited RegExp.prototype.exec override runs on plain regex literals.
var orig = RegExp.prototype.exec;
try {
  RegExp.prototype.exec = function() { return {}; };
  if (/nomatch/.test('x') !== true) {
    throw new Error('inherited RegExp.prototype.exec override must run');
  }
} finally {
  RegExp.prototype.exec = orig;
}
