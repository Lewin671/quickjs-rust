(function () {
  var out = [];

  /* 4. Mapped arguments alias mutated mid-expression */
  (function () {
    function f(a, b) {
      var r1 = a + ((arguments[0] = 10), b) + a;
      var r2 = a < ((arguments[0] = 99), 50);
      var r3 = ((arguments[1] = 20), b) + b;
      var r4 = a + (arguments[0]++, a);
      return [r1, r2, r3, r4, a, b, arguments[0], arguments[1]].join(",");
    }
    out.push("args:" + f(1, 2));
  })();

  /* 5. Captured local mutated by a callee mid-expression */
  (function () {
    let x = 1;
    let y = 2;
    function bump(v) {
      x += 10;
      y += 20;
      return v;
    }
    function pack(a, b, c, d) {
      return [a, b, c, d].join("/");
    }
    let r1 = x + bump(3);
    let r2 = x + (bump(0), x);
    let r3 = pack(x, bump(y), x, y);
    let r4 = y < bump(100);
    let r5 = (x = x + bump(5));
    out.push("cap:" + r1 + ":" + r2 + ":" + r3 + ":" + r4 + ":" + r5 + ":" + x + ":" + y);
  })();

  /* 6. yield and await in the middle of a binary expression and a call argument list */
  (function () {
    let shared = 1;
    function collect(a, b, c) {
      return [a, b, c].join("/");
    }
    function* genBin() {
      let a = 10;
      let r1 = a + (yield a) + shared;
      let r2 = (a = 2) + (yield a) + a;
      let r3 = collect(a, yield shared, shared);
      return r1 + ";" + r2 + ";" + r3;
    }
    let g = genBin();
    let s1 = g.next();
    shared = 100;
    let s2 = g.next(5);
    shared = 200;
    let s3 = g.next(7);
    shared = 300;
    let s4 = g.next(9);
    out.push("yield:" + s1.value + ":" + s2.value + ":" + s3.value + ":" + s4.value + ":" + s4.done);

    var alog = [];
    function trace(tag, v) {
      alog.push(tag + "=" + v);
      return v;
    }
    async function asyncBin(a) {
      let x = a;
      let r = x + (await trace("ab", (x = 50, 7))) + x;
      alog.push("ab_done:" + r);
      return r;
    }
    async function asyncCall(a) {
      let x = a;
      let r = collect(x, await trace("ac", (x = 60, 8)), x);
      alog.push("ac_done:" + r);
      return r;
    }
    var p1 = asyncBin(3);
    var p2 = asyncCall(4);
    out.push("await:" + (p1 instanceof Promise) + ":" + (p2 instanceof Promise) + ":" + alog.join(","));
  })();

  return out.join("|");
})()
