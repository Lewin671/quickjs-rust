(function () {
  var out = [];

  /* 1. valueOf / toString / getter side effects inside binary, compare, update, assignment with locals */
  (function () {
    var log = [];
    var a = {
      valueOf: function () {
        log.push("a.v:" + b);
        b = 100;
        return 10;
      }
    };
    var b = 5;
    var r1 = a + b;
    out.push("bin1:" + r1 + ":" + b + ":" + log.join(","));

    log = [];
    var x = 7;
    var y = {
      valueOf: function () {
        log.push("y.v:" + x);
        x = 70;
        return 3;
      }
    };
    var r2 = x + y;
    out.push("bin2:" + r2 + ":" + x + ":" + log.join(","));

    log = [];
    var c1 = {
      toString: function () {
        log.push("c1.s");
        c2 = "B2";
        return "A";
      }
    };
    var c2 = "B1";
    var r3 = c1 + c2;
    out.push("bin3:" + r3 + ":" + c2 + ":" + log.join(","));

    log = [];
    var l1 = 10;
    var l2 = {
      valueOf: function () {
        log.push("l2.v:" + l1);
        l1 = 1000;
        return 20;
      }
    };
    var branch = "F";
    if (l1 < l2) {
      branch = "T";
    }
    out.push("cmp1:" + branch + ":" + l1 + ":" + log.join(","));

    log = [];
    var m1 = {
      valueOf: function () {
        log.push("m1.v:" + m2);
        m2 = 1;
        return 5;
      }
    };
    var m2 = 10;
    var branch2 = "F";
    if (m1 < m2) {
      branch2 = "T";
    }
    out.push("cmp2:" + branch2 + ":" + m2 + ":" + log.join(","));

    log = [];
    var u = {
      valueOf: function () {
        log.push("u.v");
        return 41;
      }
    };
    var post = u++;
    var u2 = {
      valueOf: function () {
        log.push("u2.v");
        return 41;
      }
    };
    var pre = ++u2;
    out.push("upd:" + post + ":" + u + ":" + pre + ":" + u2 + ":" + log.join(","));

    log = [];
    var obj = {
      get p() {
        log.push("get.p:" + rhs);
        rhs = 9;
        return 2;
      },
      set p(v) {
        log.push("set.p:" + v);
        this._p = v;
      }
    };
    var rhs = 3;
    var r4 = (obj.p += rhs);
    out.push("getset:" + r4 + ":" + obj._p + ":" + rhs + ":" + log.join(","));

    log = [];
    var arr = [10, 20, 30];
    var idx = {
      toString: function () {
        log.push("idx.s");
        val = 99;
        return "1";
      }
    };
    var val = 5;
    arr[idx] += val;
    out.push("arrset:" + arr.join("/") + ":" + log.join(","));
  })();

  /* 2. x + (x = ...) and (x = 1) + (x = 2) and compound/compare aliasing */
  (function () {
    var x = 1;
    var a = x + (x = 10);
    var y = 0;
    var b = (y = 1) + (y = 2);
    var z = 3;
    var c = z + (z += 5) + z;
    var w = 4;
    var d = w < (w = 100);
    var e = w > (w = 0);
    var arr = [10, 20, 30];
    var i = 0;
    var f = arr[i] + (i = 2) + arr[i];
    var o = { a: 1, b: 2 };
    var k = "a";
    o[k] = ((k = "b"), 42);
    out.push("assign:" + a + ":" + x + ":" + b + ":" + y + ":" + c + ":" + z + ":" + d + ":" + e + ":" + f + ":" + o.a + ":" + o.b);
  })();

  /* 3. Compound assignment and update on const and TDZ let */
  (function () {
    var log = [];
    function side(tag, v) {
      log.push(tag);
      return v;
    }

    try {
      const c = 10;
      c += side("const+=", 5);
      log.push("const-ok");
    } catch (e) {
      log.push("const+=:" + e.name);
    }

    try {
      const c2 = 10;
      ++c2;
      log.push("const++-ok");
    } catch (e) {
      log.push("++const:" + e.name);
    }

    try {
      const c3 = {
        valueOf: function () {
          log.push("c3.v");
          return 10;
        }
      };
      c3++;
      log.push("c3++-ok");
    } catch (e) {
      log.push("c3++:" + e.name);
    }

    try {
      t1 += side("tdz+=", 5);
      let t1 = 1;
    } catch (e) {
      log.push("tdz+=:" + e.name);
    }

    try {
      t2 = side("tdz=", 5);
      let t2 = 1;
    } catch (e) {
      log.push("tdz=:" + e.name);
    }

    try {
      ++t3;
      let t3 = 1;
    } catch (e) {
      log.push("++tdz:" + e.name);
    }

    try {
      t4++;
      let t4 = 1;
    } catch (e) {
      log.push("tdz++:" + e.name);
    }

    out.push("const_tdz:" + log.join(","));
  })();

  return out.join("|");
})()
