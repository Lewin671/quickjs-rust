(function () {
  var out = [];

  /* 7. Exception thrown mid-expression and caught: destination-targeted local keeps old value */
  (function () {
    var bomb = {
      valueOf: function () {
        throw new RangeError("bomb");
      }
    };
    var bombKey = {
      toString: function () {
        throw new RangeError("bombKey");
      }
    };
    var getterBomb = {
      get boom() {
        throw new RangeError("getter");
      }
    };
    var arr = [1, 2, 3];
    var nullObj = null;

    var d1 = 42;
    try { d1 = getterBomb.boom + 1; } catch (e) { out.push("e1:" + e.message + ":" + d1); }

    var d2 = 42;
    var a = 10;
    try { d2 = a + bomb; } catch (e) { out.push("e2:" + e.message + ":" + d2); }

    var d3 = 42;
    try { d3 = nullObj.x; } catch (e) { out.push("e3:" + e.name + ":" + d3); }

    var d4 = 42;
    try { d4 = arr[bombKey]; } catch (e) { out.push("e4:" + e.message + ":" + d4); }

    var d5 = 42;
    try { d5 = -bomb; } catch (e) { out.push("e5:" + e.message + ":" + d5); }

    var d6 = 42;
    try { d6 = d6 + bomb; } catch (e) { out.push("e6:" + e.message + ":" + d6); }

    var d7 = 42;
    try { d7 = (d7 += 1) + bomb; } catch (e) { out.push("e7:" + e.message + ":" + d7); }

    var d8 = 42;
    var bad = bomb;
    try { d8 = ++bad; } catch (e) { out.push("e8:" + e.message + ":" + d8); }
  })();

  /* 8. try/finally overriding a return of a destination-targeted local */
  (function () {
    var flog = [];
    function f1() {
      let x = 1;
      try {
        x = 2 + 3;
        return x;
      } finally {
        flog.push("f1:" + x);
        x = 99;
      }
    }
    function f2() {
      let x = 1;
      try {
        x = 2 + 3;
        return x;
      } finally {
        x = 99;
        return x;
      }
    }
    function f3(o) {
      let x = 10;
      try {
        x = o.a + o.b;
        return x;
      } finally {
        flog.push("f3:" + x);
      }
    }
    var r1 = f1();
    var r2 = f2();
    var r3 = f3({ a: 4, b: 6 });
    var r4 = "no-throw";
    try {
      f3({ a: 4, get b() { throw new Error("fb"); } });
    } catch (e) {
      r4 = e.message;
    }
    out.push("fin:" + r1 + ":" + r2 + ":" + r3 + ":" + r4 + ":" + flog.join(","));
  })();

  /* 9. Direct eval reading and writing the locals involved */
  (function () {
    function e1() {
      let a = 1;
      let b = 2;
      let r = a + eval("a = 10; b = 20; a + b") + b;
      return [r, a, b].join(",");
    }
    function e2() {
      let x = 5;
      x = eval("x") + (eval("x = 50"), x);
      return x;
    }
    function e3() {
      let y = 3;
      y += eval("y = 30; 4");
      return y;
    }
    function e4() {
      var k = 7;
      var r = k + eval("k = 70; 1") + k;
      return [r, k].join(",");
    }
    out.push("eval:" + e1() + ";" + e2() + ";" + e3() + ";" + e4());
  })();

  return out.join("|");
})()
