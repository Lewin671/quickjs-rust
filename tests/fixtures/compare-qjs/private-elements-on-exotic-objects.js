(() => {
  const out = [];
  for (const Base of [Array, Map, Set, Date, RegExp, Uint8Array, Error, Promise, Object, Function]) {
    class C extends Base {
      #f = 1;
      #m() { return this.#f + 10; }
      get #a() { return this.#f; }
      set #a(v) { this.#f = v; }
      static has(o) { return #f in o; }
      run() { this.#a = this.#m(); return this.#f++ + ":" + this.#f; }
    }
    const c = Base === Promise ? new C(() => {}) : new C();
    out.push(Base.name, c.run(), C.has(c), C.has(Base === Promise ? new Base(() => {}) : new Base()));
  }
  class Returns { constructor(o) { return o; } }
  class Stamp extends Returns { #p = "stamped"; static read(o) { return o.#p; } }
  for (const o of [[], [1, , 3], new Map(), new Set(), new Proxy([], {})]) {
    new Stamp(o);
    let twice;
    try { new Stamp(o); } catch (e) { twice = e.name; }
    out.push(Stamp.read(o), twice, Reflect.ownKeys(o).join("|"));
  }
  const frozen = Object.freeze([1, 2]);
  new Stamp(frozen);
  out.push(Stamp.read(frozen), frozen.concat([3]).length);
  return out.join(",");
})()
