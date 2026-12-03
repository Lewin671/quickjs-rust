(function () {
  /* Catching a TDZ ReferenceError thrown while loading local arguments of
     1-arg and 2-arg CallGlobal / CallLocal calls must preserve the thrown
     ReferenceError object in the catch binding (never clobbering it to undefined). */
  globalThis.__tdzCallNoop = function () {};
  globalThis.__tdzCallG1 = 1;

  var out = [];
  function rec(tag, fn) {
    try {
      fn();
      out.push(tag + ":ok");
    } catch (e) {
      out.push(tag + ":uncaught:" + typeof e);
    }
  }

  rec("global_1arg_tdz", function () {
    try { __tdzCallNoop(d); } catch (e) { out.push("global_1arg_tdz:" + typeof e + ":" + (e && e.name)); }
    let d = 3;
  });
  rec("global_1arg_comma_local_tdz", function () {
    var b = 1;
    try { __tdzCallNoop((b, d)); } catch (e) { out.push("global_1arg_comma_local_tdz:" + typeof e + ":" + (e && e.name)); }
    let d = 3;
  });
  rec("global_1arg_comma_global_tdz", function () {
    try { __tdzCallNoop((__tdzCallG1, d)); } catch (e) { out.push("global_1arg_comma_global_tdz:" + typeof e + ":" + (e && e.name)); }
    let d = 3;
  });
  rec("global_2arg_second_tdz", function () {
    var b = 1;
    try { __tdzCallNoop(b, d); } catch (e) { out.push("global_2arg_second_tdz:" + typeof e + ":" + (e && e.name)); }
    let d = 3;
  });
  rec("global_2arg_first_tdz", function () {
    var b = 1;
    try { __tdzCallNoop(d, b); } catch (e) { out.push("global_2arg_first_tdz:" + typeof e + ":" + (e && e.name)); }
    let d = 3;
  });
  rec("local_1arg_tdz", function () {
    var g = __tdzCallNoop;
    try { g(d); } catch (e) { out.push("local_1arg_tdz:" + typeof e + ":" + (e && e.name)); }
    let d = 3;
  });
  rec("local_2arg_second_tdz", function () {
    var g = __tdzCallNoop;
    var b = 1;
    try { g(b, d); } catch (e) { out.push("local_2arg_second_tdz:" + typeof e + ":" + (e && e.name)); }
    let d = 3;
  });
  rec("local_1arg_finally", function () {
    var g = __tdzCallNoop;
    var fin = false;
    try { g(d); } catch (e) { out.push("local_1arg_finally:" + typeof e + ":" + (e && e.name)); } finally { fin = true; }
    out.push("fin:" + fin);
    let d = 3;
  });
  rec("global_1arg_expr_result", function () {
    var x = 0;
    try { x = 1 + __tdzCallNoop(d); } catch (e) { out.push("global_1arg_expr_result:" + typeof e + ":" + (e && e.name) + ":" + x); }
    let d = 3;
  });

  delete globalThis.__tdzCallNoop;
  delete globalThis.__tdzCallG1;
  return out.join("|");
})()
