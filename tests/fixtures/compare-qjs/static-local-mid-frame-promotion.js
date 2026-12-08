(function () {
    function runSloppy() {
        /* 1. Class method body capture between statically flagged reads */
        function a5b() {
            var x = 1;
            x++;
            class C {
                m() { return x; }
                bump() { x += 10; return x; }
            }
            var y = x + 0;
            x = 5;
            var c = new C();
            var m1 = c.m();
            var m2 = c.bump();
            var z = x + 1;
            return y + "," + m1 + "," + m2 + "," + z;
        }
        /* 2. Class field initializer and static block */
        function fieldInit() {
            var x = 2;
            var a = x + 1;
            class C { f = (x = x * 3); }
            new C();
            var b = x + 1;
            return a + "," + b;
        }
        function staticBlk() {
            var x = 4;
            var a = x + 1;
            class C { static { x = x + 20; } }
            var b = x + 1;
            return a + "," + b;
        }
        /* 3. Private method and private accessor */
        function privMeth() {
            var x = 3;
            var a = x + 1;
            class C {
                #bump() { x += 30; return x; }
                run() { return this.#bump(); }
            }
            var mid = new C().run();
            var b = x + 1;
            return a + "," + mid + "," + b;
        }
        function privAcc() {
            var x = 6;
            var a = x + 1;
            class C {
                get #v() { x += 40; return x; }
                set #v(n) { x = n; }
                read() { return this.#v; }
                write(n) { this.#v = n; }
            }
            var c = new C();
            var r = c.read();
            c.write(99);
            var b = x + 1;
            return a + "," + r + "," + b;
        }
        /* 4. with block and direct eval dynamic scopes */
        function withEval() {
            var x = 10;
            var a = x + 0;
            var obj = { x: 12 };
            var mid = 0;
            with (obj) { mid = x; }
            eval("x = 77");
            var b = x + 0;
            return a + "," + mid + "," + b;
        }
        /* 5. Nested NewFunction control */
        function nestedFn() {
            var x = 5;
            var k = 8;
            var a = x + 0;
            var fn = function () { x += 7; return x; };
            var mid = fn();
            var b = k + 1;
            return a + "," + mid + "," + b;
        }
        return [a5b(), fieldInit(), staticBlk(), privMeth(), privAcc(), withEval(), nestedFn()].join("|");
    }

    function runStrict() {
        "use strict";
        function a5b() {
            let x = 1;
            x++;
            class C {
                m() { return x; }
                bump() { x += 10; return x; }
            }
            let y = x + 0;
            x = 5;
            let c = new C();
            let m1 = c.m();
            let m2 = c.bump();
            let z = x + 1;
            return y + "," + m1 + "," + m2 + "," + z;
        }
        function fieldInit() {
            let x = 2;
            let a = x + 1;
            class C { f = (x = x * 3); }
            new C();
            let b = x + 1;
            return a + "," + b;
        }
        function staticBlk() {
            let x = 4;
            let a = x + 1;
            class C { static { x = x + 20; } }
            let b = x + 1;
            return a + "," + b;
        }
        function privMeth() {
            let x = 3;
            let a = x + 1;
            class C {
                #bump() { x += 30; return x; }
                run() { return this.#bump(); }
            }
            let mid = new C().run();
            let b = x + 1;
            return a + "," + mid + "," + b;
        }
        function privAcc() {
            let x = 6;
            let a = x + 1;
            class C {
                get #v() { x += 40; return x; }
                set #v(n) { x = n; }
                read() { return this.#v; }
                write(n) { this.#v = n; }
            }
            let c = new C();
            let r = c.read();
            c.write(99);
            let b = x + 1;
            return a + "," + r + "," + b;
        }
        function strictEval() {
            let x = 10;
            let a = x + 0;
            let mid = eval("x");
            eval("x = 77");
            let b = x + 0;
            return a + "," + mid + "," + b;
        }
        function nestedFn() {
            let x = 5;
            let k = 8;
            let a = x + 0;
            let fn = function () { x += 7; return x; };
            let mid = fn();
            let b = k + 1;
            return a + "," + mid + "," + b;
        }
        return [a5b(), fieldInit(), staticBlk(), privMeth(), privAcc(), strictEval(), nestedFn()].join("|");
    }

    return runSloppy() + "|" + runStrict();
})()
