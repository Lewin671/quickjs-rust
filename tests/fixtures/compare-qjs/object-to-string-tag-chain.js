(function () {
const toStr = Object.prototype.toString;
const log = [];

/* 1. Primitives & built-ins without custom @@toStringTag */
log.push(toStr.call(undefined));
log.push(toStr.call(null));
log.push(toStr.call(42));
log.push(toStr.call("abc"));
log.push(toStr.call(true));
log.push(toStr.call(1n));
log.push(toStr.call(Symbol("s")));
log.push(toStr.call({}));
log.push(toStr.call([1, 2]));
log.push(toStr.call(function () {}));
log.push(toStr.call(new Date(0)));
log.push(toStr.call(/a/));
log.push(toStr.call(new TypeError("x")));
log.push(toStr.call(new Map()));
log.push(toStr.call(new Set()));
log.push(toStr.call(new Int32Array(1)));
log.push(toStr.call(Object.create(null)));
(function () { log.push(toStr.call(arguments)); })(1, 2);

/* 2. Own and multi-hop inherited @@toStringTag data properties */
const p2 = { [Symbol.toStringTag]: "DeepTag" };
const p1 = Object.create(p2);
const child = Object.create(p1);
log.push(toStr.call(child));

/* Non-string @@toStringTag shadows inherited string tag and falls back to default tag */
const shadowNonStr = Object.create(p2);
shadowNonStr[Symbol.toStringTag] = 123;
log.push(toStr.call(shadowNonStr));

/* 3. Accessor getter on own object and on prototype chain */
let getterHits = 0;
const withGetter = {
    get [Symbol.toStringTag]() {
        getterHits++;
        return "GetterTag";
    }
};
log.push(toStr.call(withGetter));
const childOfGetter = Object.create(Object.create(withGetter));
log.push(toStr.call(childOfGetter));
log.push("hits=" + getterHits);

const throwingProto = {
    get [Symbol.toStringTag]() {
        throw new RangeError("tag-boom");
    }
};
let caught = "none";
try {
    toStr.call(Object.create(throwingProto));
} catch (e) {
    caught = e.name + ":" + e.message;
}
log.push(caught);

/* 4. Proxy receiver & Proxy on prototype chain */
let proxyTraps = 0;
const proxyTarget = {};
const proxyProto = new Proxy(proxyTarget, {
    get(t, k, r) {
        if (k === Symbol.toStringTag) {
            proxyTraps++;
            return "ProxyChainTag";
        }
        return Reflect.get(t, k, r);
    }
});
log.push(toStr.call(proxyProto));
log.push(toStr.call(Object.create(proxyProto)));
log.push("traps=" + proxyTraps);

/* 5. Exotic object (TypedArray) on prototype chain */
const ta = new Uint8Array(2);
const childOfTa = Object.create(ta);
log.push(toStr.call(childOfTa));

/* 6. @@toStringTag on Number.prototype / Object.prototype with primitive & null/undefined */
let objProtoGetter = 0;
Object.defineProperty(Number.prototype, Symbol.toStringTag, {
    value: "CustomNum",
    configurable: true
});
log.push(toStr.call(7));
delete Number.prototype[Symbol.toStringTag];

Object.defineProperty(Object.prototype, Symbol.toStringTag, {
    get() {
        objProtoGetter++;
        return "ObjProtoTag";
    },
    configurable: true
});
/* null and undefined MUST NOT invoke Object.prototype[Symbol.toStringTag] */
log.push(toStr.call(undefined));
log.push(toStr.call(null));
log.push(toStr.call(5));
log.push(toStr.call({}));
log.push("objProtoGetter=" + objProtoGetter);
delete Object.prototype[Symbol.toStringTag];

return log.join("|");
})()
