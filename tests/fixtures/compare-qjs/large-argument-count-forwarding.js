(function () {
  var a = Array(65530).fill(1);
  function f(p0, p1, p2, p3, p4, ...r) {
    let x0 = 1, x1 = 2, x2 = 3, x3 = 4;
    return r.length + p0 + x0 + x1 + x2 + x3;
  }
  function F(p0, p1, p2, p3, p4, ...r) {
    let x0 = 1, x1 = 2, x2 = 3, x3 = 4;
    this.len = r.length + p0 + x0 + x1 + x2 + x3;
  }
  class C {
    x = 2;
    constructor(p0, p1, p2, p3, p4, ...r) {
      let x0 = 1, x1 = 2, x2 = 3, x3 = 4;
      this.len = r.length + p0 + x0 + x1 + x2 + x3 + this.x;
    }
  }
  class D {
    constructor(p0, p1, p2, p3, p4, ...r) {
      let x0 = 1, x1 = 2, x2 = 3, x3 = 4;
      this.len = r.length + p0 + x0 + x1 + x2 + x3;
    }
  }
  return [
    (new Proxy(f, {}))(...a),
    (new Proxy(Reflect.construct, {}))(F, a).len,
    (new Proxy(Reflect.construct, {}))(C, a).len,
    (new Proxy(Reflect.construct, {}))(D, a).len,
    new (new Proxy(F, {}))(...a).len,
    new (new Proxy(C, {}))(...a).len,
    (new Proxy(Function.prototype.apply, {})).call(f, null, a),
    (new Proxy(Function.prototype.call, {})).call(f, null, ...a),
    (new Proxy(Reflect.apply, {}))(f, null, a)
  ].join(",");
})()
