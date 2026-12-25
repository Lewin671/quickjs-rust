//! Adversarial correctness tests for synchronous iteration fast paths
//! (`GetIterator`, `IteratorStep`, `IteratorClose`, spread, and generators).

use crate::eval;

fn eval_str(src: &str) -> String {
    match eval(src) {
        Ok(val) => match val.as_js_string() {
            Some(s) => s.to_utf8_lossy(),
            None => format!("{val:?}"),
        },
        Err(err) => panic!("eval failed: {err:?}\nsource:\n{src}"),
    }
}

#[test]
fn array_symbol_iterator_override_and_restore() {
    assert_eq!(
        eval_str(
            r#"
            const orig = Array.prototype[Symbol.iterator];
            const a = [1, 2, 3];
            let out = [];
            for (const x of a) out.push(x);
            Array.prototype[Symbol.iterator] = function() {
                let i = this.length;
                return { next: () => i > 0 ? { value: this[--i] * 10, done: false } : { value: undefined, done: true } };
            };
            let revFor = [];
            for (const x of a) revFor.push(x);
            const revSpread = [...a];
            const revCall = ((...args) => args)(...a);
            const [d0, d1] = a;
            Array.prototype[Symbol.iterator] = orig;
            let back = [...a];
            [out.join(','), revFor.join(','), revSpread.join(','), revCall.join(','), d0 + ':' + d1, back.join(',')].join('|');
            "#
        ),
        "1,2,3|30,20,10|30,20,10|30,20,10|30:20|1,2,3"
    );
}

#[test]
fn own_symbol_iterator_on_builtins_and_iterators() {
    assert_eq!(
        eval_str(
            r#"
            const arr = [1, 2];
            arr[Symbol.iterator] = () => ({ i: 0, next() { return this.i++ < 2 ? { value: 99, done: false } : { done: true }; } });
            const s = new Set([1, 2]);
            s[Symbol.iterator] = () => ({ i: 0, next() { return this.i++ < 1 ? { value: 77, done: false } : { done: true }; } });
            const m = new Map([['a', 1]]);
            m[Symbol.iterator] = () => ({ i: 0, next() { return this.i++ < 1 ? { value: ['z', 9], done: false } : { done: true }; } });
            const it = [4, 5].values();
            it[Symbol.iterator] = () => ({ i: 0, next() { return this.i++ < 1 ? { value: 55, done: false } : { done: true }; } });
            const log = [];
            log.push([...arr].join(','));
            log.push([...s].join(','));
            log.push([...m].map(([k, v]) => k + v).join(','));
            let r = [];
            for (const x of it) r.push(x);
            log.push(r.join(','));
            log.join('|');
            "#
        ),
        "99,99|77|z9|55"
    );
}

#[test]
fn builtin_iterator_prototype_next_override_and_passthrough_guard() {
    assert_eq!(
        eval_str(
            r#"
            const arrIterProto = Object.getPrototypeOf([][Symbol.iterator]());
            const origNext = arrIterProto.next;
            let calls = 0;
            arrIterProto.next = function() {
                calls++;
                if (calls <= 2) return { value: calls * 100, done: false };
                return { value: undefined, done: true };
            };
            const a = [1, 2, 3];
            const f1 = [];
            for (const x of a) f1.push(x);
            calls = 0;
            const sp = [...a];
            arrIterProto.next = origNext;

            const iterProto = Object.getPrototypeOf(arrIterProto);
            const origIter = iterProto[Symbol.iterator];
            let passthroughHit = 0;
            iterProto[Symbol.iterator] = function() { passthroughHit++; return this; };
            const f2 = [];
            for (const x of [7, 8].values()) f2.push(x);
            iterProto[Symbol.iterator] = origIter;

            [f1.join(','), sp.join(','), f2.join(','), passthroughHit].join('|');
            "#
        ),
        "100,200|100,200|7,8|1"
    );
}

#[test]
fn iterator_close_on_return_override_and_getters() {
    assert_eq!(
        eval_str(
            r#"
            const arrIterProto = Object.getPrototypeOf([][Symbol.iterator]());
            let closed = 0;
            arrIterProto.return = function() { closed++; return { done: true }; };
            for (const x of [1, 2, 3]) {
                if (x === 2) break;
            }
            const [first] = [10, 20, 30];
            delete arrIterProto.return;

            // Object.prototype.return must also be observed by IteratorClose.
            let objClosed = 0;
            Object.prototype.return = function() { objClosed++; return { done: true }; };
            for (const x of [4, 5, 6]) {
                if (x === 4) break;
            }
            delete Object.prototype.return;

            // Non-object return() result must throw TypeError on normal break,
            // but original error wins on throw.
            let nonObjThrew = false;
            arrIterProto.return = function() { return 42; };
            try {
                for (const x of [1, 2]) break;
            } catch (e) {
                nonObjThrew = e instanceof TypeError;
            }
            let origWon = '';
            try {
                for (const x of [1, 2]) throw new Error('body');
            } catch (e) {
                origWon = e.message;
            }
            delete arrIterProto.return;

            [closed, first, objClosed, nonObjThrew, origWon].join('|');
            "#
        ),
        "2|10|1|true|body"
    );
}

#[test]
fn custom_iterator_inherited_done_value_and_getter_order() {
    assert_eq!(
        eval_str(
            r#"
            const log = [];
            // Inherited done & value via Object.prototype must not be skipped.
            Object.prototype.value = 'inherited';
            let n = 0;
            const it1 = {
                [Symbol.iterator]() { return this; },
                next() { return n++ === 0 ? { done: false } : { done: true }; }
            };
            for (const x of it1) log.push('1:' + x);
            delete Object.prototype.value;

            // Inherited done: true must stop without reading value.
            Object.prototype.done = true;
            let valueRead = false;
            const it2 = {
                [Symbol.iterator]() { return this; },
                next() { return { get value() { valueRead = true; return 1; } }; }
            };
            for (const x of it2) log.push('2:' + x);
            delete Object.prototype.done;
            log.push('vr:' + valueRead);

            // Own getters for done and value must run in spec order and not read value when done is truthy.
            let step = 0;
            const it3 = {
                [Symbol.iterator]() { return this; },
                next() {
                    step++;
                    return {
                        get done() { log.push('d' + step); return step > 1; },
                        get value() { log.push('v' + step); return step * 10; }
                    };
                }
            };
            for (const x of it3) log.push('3:' + x);
            log.join('|');
            "#
        ),
        "1:inherited|vr:false|d1|v1|3:10|d2"
    );
}

#[test]
fn sparse_arrays_and_mid_iteration_mutation() {
    assert_eq!(
        eval_str(
            r#"
            Object.defineProperty(Array.prototype, 1, {
                configurable: true,
                get() { return 99; }
            });
            const sparse = [1, , 3];
            let f = '';
            for (const x of sparse) f += (f ? ',' : '') + x;
            const sp = [...sparse];
            const cal = ((...args) => args)(...sparse);
            const [a, b, c] = sparse;
            delete Array.prototype[1];

            // Mid-iteration growth and shrink.
            const mut = [10, 20, 30];
            const seen = [];
            for (const x of mut) {
                seen.push(x);
                if (x === 10) mut.push(40);
                if (x === 20) mut.length = 2;
            }
            [f, sp.join(','), cal.join(','), [a, b, c].join(','), seen.join(',')].join('|');
            "#
        ),
        "1,99,3|1,99,3|1,99,3|1,99,3|10,20"
    );
}

#[test]
fn typed_array_iteration_and_detach_oob() {
    assert_eq!(
        eval_str(
            r#"
            const ta = new Int32Array([10, 20, 30]);
            const vals = [];
            for (const x of ta) vals.push(x);
            const ents = [];
            for (const [k, v] of ta.entries()) ents.push(k + ':' + v);

            // Detaching buffer mid-iteration must throw TypeError on next step.
            const ab = new ArrayBuffer(12);
            const ta2 = new Int32Array(ab);
            ta2[0] = 1; ta2[1] = 2; ta2[2] = 3;
            let detachErr = '';
            const seen2 = [];
            try {
                for (const x of ta2) {
                    seen2.push(x);
                    if (x === 1) ab.transfer();
                }
            } catch (e) {
                detachErr = e.name;
            }

            // Resizable buffer shrinking mid-iteration must throw TypeError when OOB.
            const rab = new ArrayBuffer(12, { maxByteLength: 24 });
            const ta3 = new Int32Array(rab, 4, 2);
            ta3[0] = 7; ta3[1] = 8;
            let oobErr = '';
            const seen3 = [];
            try {
                for (const x of ta3) {
                    seen3.push(x);
                    if (x === 7) rab.resize(4);
                }
            } catch (e) {
                oobErr = e.name;
            }
            [vals.join(','), ents.join(','), seen2.join(','), detachErr, seen3.join(','), oobErr].join('|');
            "#
        ),
        "10,20,30|0:10,1:20,2:30|1|TypeError|7|TypeError"
    );
}

#[test]
fn map_set_mid_iteration_mutations_and_string_surrogates() {
    assert_eq!(
        eval_str(
            r#"
            const s = new Set([1, 2, 3]);
            const sSeen = [];
            for (const x of s) {
                sSeen.push(x);
                if (x === 1) { s.delete(2); s.add(4); }
                if (x === 3) { s.delete(3); s.add(2); }
            }
            const m = new Map([['a', 1], ['b', 2], ['c', 3]]);
            const mSeen = [];
            for (const [k, v] of m) {
                mSeen.push(k + v);
                if (k === 'a') { m.delete('b'); m.set('d', 4); }
                if (k === 'c') { m.set('b', 20); }
            }
            const str = 'a\u{1F600}\uD800b\uDC00';
            const cps = [];
            for (const ch of str) cps.push(ch.codePointAt(0).toString(16));
            const spCps = [...str].map(ch => ch.codePointAt(0).toString(16));
            [sSeen.join(','), mSeen.join(','), cps.join(','), spCps.join(',')].join('|');
            "#
        ),
        "1,3,4,2|a1,c3,d4,b20|61,1f600,d800,62,dc00|61,1f600,d800,62,dc00"
    );
}

#[test]
fn generator_for_of_close_throw_yield_star_and_reentrancy() {
    assert_eq!(
        eval_str(
            r#"
            const log = [];
            function* gen1() {
                try {
                    yield 1;
                    yield 2;
                    yield 3;
                } finally {
                    log.push('fin1');
                }
            }
            for (const x of gen1()) {
                log.push('v' + x);
                if (x === 2) break;
            }

            // Body throw closes generator; body error wins over finally throw.
            function* gen2() {
                try {
                    yield 10;
                } finally {
                    log.push('fin2');
                    throw new Error('finally-err');
                }
            }
            try {
                for (const x of gen2()) {
                    log.push('g2:' + x);
                    throw new Error('body-err');
                }
            } catch (e) {
                log.push('caught:' + e.message);
            }

            // yield* delegation + spread.
            function* inner() { yield 'a'; yield 'b'; }
            function* outer() { yield 0; yield* inner(); yield 1; }
            log.push([...outer()].join(','));

            // Re-entrancy must throw TypeError.
            let reenterErr = '';
            let gRef;
            function* reenter() {
                try { gRef.next(); } catch (e) { reenterErr = e.name; }
                yield 42;
            }
            gRef = reenter();
            for (const x of gRef) log.push('re:' + x);
            log.push('err:' + reenterErr);

            // Direct eval inside generator mutating outer binding.
            let outerVal = 1;
            function* evalGen() {
                yield outerVal;
                eval('outerVal = 99');
                yield outerVal;
            }
            const ev = [];
            for (const x of evalGen()) ev.push(x);
            log.push('ev:' + ev.join(','));

            log.join('|');
            "#
        ),
        "v1|v2|fin1|g2:10|fin2|caught:body-err|0,a,b,1|re:42|err:TypeError|ev:1,99"
    );
}

#[test]
fn spread_call_and_apply_preserve_aliased_arrays() {
    assert_eq!(
        eval_str(
            r#"
            function sum(...xs) {
                let s = 0;
                for (let i = 0; i < xs.length; i++) s += xs[i];
                return s;
            }
            const a = [1, 2, 3, 4];
            const r1 = sum(...a);
            const r2 = sum(...a, ...a);
            const r3 = sum.apply(null, a);
            const copy = [...a];
            a[0] = 100;
            [r1, r2, r3, a.join(','), copy.join(',')].join('|');
            "#
        ),
        "10|20|10|100,2,3,4|1,2,3,4"
    );
}

#[test]
fn in_dispatch_generator_resume_nested_helpers_throw_and_reentrant_forof() {
    assert_eq!(
        eval_str(
            r#"
            // 1. Nested in-dispatch generators with fast helper calls inside generator body.
            function mul2(v) { return v * 2; }
            function* inner(n) {
                for (let i = 0; i < n; i++) {
                    yield mul2(i);
                }
            }
            function* outer(n) {
                for (const x of inner(n)) {
                    yield x + 1;
                }
            }
            let sum = 0;
            for (const v of outer(10)) sum += v;

            // 2. Fast leaf helper throwing mid-segment inside generator triggers ResumedMidSegment unwind.
            function maybeThrow(i) {
                if (i === 3) throw new RangeError('boom:' + i);
                return i * 10;
            }
            const log = [];
            function* genHelperThrow() {
                try {
                    for (let i = 0; i < 5; i++) {
                        yield maybeThrow(i);
                    }
                } catch (e) {
                    log.push('caught:' + e.name + ':' + e.message);
                    yield -1;
                } finally {
                    log.push('fin');
                }
            }
            for (const v of genHelperThrow()) log.push('v:' + v);

            // 3. Self-reentrant `for-of` on the currently executing generator throws TypeError.
            let selfErr = '';
            let selfGen;
            function* selfReentrant() {
                yield 1;
                for (const _ of selfGen) {}
                yield 2;
            }
            selfGen = selfReentrant();
            const selfVals = [];
            try {
                for (const v of selfGen) selfVals.push(v);
            } catch (e) {
                selfErr = e.name;
            }

            // 4. Exhausted generator returns immediately on subsequent for-of.
            let afterCount = 0;
            for (const _ of selfGen) afterCount++;

            [sum, log.join(','), selfVals.join(','), selfErr, afterCount].join('|');
            "#
        ),
        "100|v:0,v:10,v:20,caught:RangeError:boom:3,v:-1,fin|1|TypeError|0"
    );
}

#[test]
fn deeply_nested_for_of_generator_fast_resume_throws_catchable_range_error() {
    assert_eq!(
        eval_str(
            r#"
            function* nested(n) {
                if (n <= 0) {
                    yield 1;
                    return;
                }
                for (const x of nested(n - 1)) {
                    yield x;
                }
            }
            let caught = 'none';
            try {
                for (const v of nested(50000)) {
                    if (v < 0) break;
                }
            } catch (e) {
                caught = e.name;
            }
            caught;
            "#
        ),
        "RangeError"
    );
}
