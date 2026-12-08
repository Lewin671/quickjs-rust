(function () {
function runSloppy() {
    const out = [];
    const toStr = Object.prototype.toString;
    const hasOwn = Object.prototype.hasOwnProperty;
    const slice = Array.prototype.slice;
    const strSlice = String.prototype.slice;
    const numToStr = Number.prototype.toString;

    /* 1. Object.prototype.toString.call with null, undefined, primitives, objects */
    out.push(toStr.call());
    out.push(toStr.call(undefined));
    out.push(toStr.call(null));
    out.push(toStr.call(123));
    out.push(toStr.call("hi"));
    out.push(toStr.call(false));
    out.push(toStr.call({ a: 1 }));
    out.push(toStr.call([1, 2]));

    /* 2. Object.prototype.hasOwnProperty.call: null/undefined MUST throw TypeError even in sloppy caller */
    for (const bad of [undefined, null]) {
        try {
            hasOwn.call(bad, "a");
            out.push("no-err");
        } catch (e) {
            out.push(e.name);
        }
    }
    out.push(hasOwn.call({ a: 1 }, "a"));
    out.push(hasOwn.call({ a: 1 }, "b"));
    out.push(hasOwn.call("abc", "1"));
    out.push(hasOwn.call(Symbol("s"), "description"));

    /* 3. String.prototype.slice.call: null/undefined throw TypeError, primitive number coerces to string */
    for (const bad of [undefined, null]) {
        try {
            strSlice.call(bad, 0, 1);
            out.push("no-err");
        } catch (e) {
            out.push(e.name);
        }
    }
    out.push(strSlice.call("hello", 1, 4));
    out.push(strSlice.call(12345, 1, 3));

    /* 4. Number.prototype.toString.call & direct primitive method call */
    out.push((255).toString(16));
    out.push((42).toString());
    out.push(numToStr.call(255, 16));
    out.push(numToStr.call(new Number(15), 16));
    for (const bad of [undefined, null, "123"]) {
        try {
            numToStr.call(bad, 10);
            out.push("no-err");
        } catch (e) {
            out.push(e.name);
        }
    }

    /* 5. Array.prototype.slice.call on dense array, array-like, and null/undefined */
    out.push(slice.call([10, 20, 30, 40], 1, 3).join(","));
    out.push(slice.call({ 0: "a", 1: "b", length: 2 }, 0).join(","));
    try {
        slice.call(null);
        out.push("no-err");
    } catch (e) {
        out.push(e.name);
    }

    /* 6. Math.abs.call ignores this (null/undefined/primitive) */
    out.push(Math.abs.call(null, -7));
    out.push(Math.abs.call(undefined, -9));
    out.push(Math.abs.call(123, -3));
    return out.join("|");
}

function runStrict() {
    "use strict";
    const out = [];
    const toStr = Object.prototype.toString;
    const hasOwn = Object.prototype.hasOwnProperty;
    const strSlice = String.prototype.slice;
    const numToStr = Number.prototype.toString;
    out.push(toStr.call());
    out.push(toStr.call(undefined));
    out.push(toStr.call(null));
    out.push(toStr.call(123));
    out.push(toStr.call("hi"));
    out.push(toStr.call(false));
    for (const bad of [undefined, null]) {
        try {
            hasOwn.call(bad, "a");
            out.push("no-err");
        } catch (e) {
            out.push(e.name);
        }
        try {
            strSlice.call(bad, 0, 1);
            out.push("no-err");
        } catch (e) {
            out.push(e.name);
        }
        try {
            numToStr.call(bad, 10);
            out.push("no-err");
        } catch (e) {
            out.push(e.name);
        }
    }
    out.push((255).toString(16));
    out.push(numToStr.call(255, 16));
    out.push(strSlice.call(12345, 1, 3));
    out.push(hasOwn.call("abc", "1"));
    out.push(Math.abs.call(null, -7));
    return out.join("|");
}

return runSloppy() + "||" + runStrict();
})()
