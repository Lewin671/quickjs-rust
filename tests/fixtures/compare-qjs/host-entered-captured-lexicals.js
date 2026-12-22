(function () {
  function cold({ a }) {
    return a;
  }
  function s() {
    let ft = 5;
    let c = 1;
    const g = () => c;
    cold({ a: 1 });
    return ft + g();
  }
  return [s.call(null), [0].map(s)[0], [2, 1].sort(function () { return s(); }).length].join();
})()
