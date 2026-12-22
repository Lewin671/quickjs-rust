(function () {
  function c(a) { try { throw 1; } catch (e) { return arguments[2] + ":" + arguments.length; } }
  function r(a) { try { return 1; } finally { return arguments[1]; } }
  function j(a) { for (;;) { try { break; } finally {} } return arguments[1]; }
  function after(a) { try { null.x; } catch (e) {} return arguments[1]; }
  return [c(7, 8, 9), r(7, 8), j(7, 8), after(7, 8)].join();
})()
