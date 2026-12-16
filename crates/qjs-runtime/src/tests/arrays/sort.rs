use crate::{Value, eval};

#[test]
fn evaluates_array_sort_default_order() {
    assert_eq!(
        eval(
            "let xs = [3, 20, 100, 1]; let result = xs.sort(); (result === xs) + ':' + xs.join();"
        ),
        Ok(Value::string("true:1,100,20,3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let xs = ['b', undefined, 'a']; xs.sort(); xs.length + ':' + xs.join('|') + ':' + (xs[2] === undefined);"
        ),
        Ok(Value::string("3:a|b|:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let xs = ['a', , undefined]; xs.sort(); xs.length + ':' + xs.hasOwnProperty('0') + ':' + xs.hasOwnProperty('1') + ':' + xs.hasOwnProperty('2') + ':' + xs[0] + ':' + (xs[1] === undefined) + ':' + (xs[2] === undefined);"
        ),
        Ok(Value::string(
            "3:true:true:false:a:true:true".to_owned().into()
        ))
    );
}

#[test]
fn evaluates_array_sort_with_compare_function() {
    assert_eq!(
        eval("[3, 1, 2].sort(function(left, right) { return left - right; }).join();"),
        Ok(Value::string("1,2,3".to_owned().into()))
    );
    assert_eq!(
        eval("[3, 1, 2].sort(function(left, right) { return right - left; }).join();"),
        Ok(Value::string("3,2,1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let seen = ''; [2, 1].sort(function(left, right) { seen = seen + left + ':' + right; return left - right; }); seen;"
        ),
        // The stable merge sort compares the left run element against the right
        // run element, so the adjacent pair [2, 1] is passed as (2, 1). The
        // comparator argument order is implementation-defined; only the sorted
        // result and stability are observable per spec.
        Ok(Value::string("2:1".to_owned().into()))
    );
}

#[test]
fn evaluates_array_sort_generic_receivers() {
    assert_eq!(
        eval(
            "let object = { 0: undefined, 1: 2, 2: 1, 3: 'X', 4: -1, 5: 'a', 6: true, 7: { toString: function() { return -2; } }, 8: NaN, 9: Infinity, length: 10 }; let result = Array.prototype.sort.call(object); result === object && object[0] === -1 && object[2] === 1 && object[9] === undefined;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let result = Array.prototype.sort.call(false); result instanceof Boolean && result.length === undefined;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn array_sort_preserves_receiver_when_compare_throws() {
    assert_eq!(
        eval(
            "let logs = []; Object.defineProperty(Object.prototype, '2', { get: function() { logs.push('get'); return 4; }, set: function(v) { logs.push('set ' + v); }, configurable: true }); let array = [undefined, 3, , 2, undefined, , 1]; let count = 0; try { array.sort(function(a, b) { if (++count === 3) { throw new Error('stop'); } return b - a; }); } catch (error) { logs.push(error.message); } let result = logs.join('|') + ':' + (array[0] === undefined) + ':' + array[1] + ':' + ('2' in array) + ':' + array.hasOwnProperty('2') + ':' + array[3] + ':' + (array[4] === undefined) + ':' + ('5' in array) + ':' + array[6]; delete Object.prototype[2]; result;"
        ),
        Ok(Value::string(
            "get|stop:true:3:true:false:2:true:false:1"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn rejects_non_callable_array_sort_comparator() {
    assert!(eval("[1, 2].sort(1);").is_err());
}

#[test]
fn evaluates_array_to_sorted_default_order() {
    assert_eq!(
        eval(
            "let xs = [3, 20, 100, 1]; let result = xs.toSorted(); result.join() + ':' + xs.join() + ':' + (result === xs);"
        ),
        Ok(Value::string(
            "1,100,20,3:3,20,100,1:false".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "['b', undefined, 'a'].toSorted().join('|') + ':' + ([undefined].toSorted()[0] === undefined);"
        ),
        Ok(Value::string("a|b|:true".to_owned().into()))
    );
}

#[test]
fn evaluates_array_to_sorted_with_compare_function() {
    assert_eq!(
        eval("[3, 1, 2].toSorted(function(left, right) { return left - right; }).join();"),
        Ok(Value::string("1,2,3".to_owned().into()))
    );
    assert_eq!(
        eval("[3, 1, 2].toSorted(function(left, right) { return right - left; }).join();"),
        Ok(Value::string("3,2,1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Array.prototype.toSorted.call({ length: 3, 0: 4, 1: 0, 2: 1 }, function(left, right) { return left - right; }).join();"
        ),
        Ok(Value::string("0,1,4".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.toSorted.length;"),
        Ok(Value::number(1.0))
    );
}

#[test]
fn rejects_non_callable_array_to_sorted_comparator() {
    assert!(eval("[1, 2].toSorted(1);").is_err());
    assert!(eval("Array.prototype.toSorted.call(null);").is_err());
}

#[test]
fn freeze_seal_cover_named_and_dense_array_properties() {
    // A named own property becomes non-writable/non-configurable when frozen.
    assert_eq!(
        eval(
            "var a = []; a.foo = 10; Object.freeze(a); var d = Object.getOwnPropertyDescriptor(a, 'foo'); d.writable + ',' + d.configurable;"
        ),
        Ok(Value::string("false,false".to_owned().into()))
    );
    // Deleting a dense element of a frozen array fails (throws in strict mode).
    assert!(eval("'use strict'; var a = [1, 2, 3]; Object.freeze(a); delete a[0];").is_err());
}

#[test]
fn strict_writes_to_frozen_or_nonextensible_array_reject() {
    // Writing an existing dense index of a frozen array throws in strict mode.
    assert!(eval("'use strict'; var a = [0, 1, 2]; Object.freeze(a); a[0] = 9;").is_err());
    // Adding a new index to a non-extensible array throws in strict mode.
    assert!(eval("'use strict'; var b = [0]; Object.freeze(b); b[5] = 9;").is_err());
    // Ordinary writes are unaffected.
    assert_eq!(
        eval("var a = [1, 2, 3]; a[0] = 9; a[0];"),
        Ok(Value::number(9.0))
    );
    assert_eq!(
        eval("var a = [1]; a[5] = 9; a.length + ':' + a[5];"),
        Ok(Value::string("6:9".to_owned().into()))
    );
}

#[test]
fn default_sort_orders_by_utf16_code_units() {
    // An astral character's lead surrogate (U+D83D) sorts before U+FFFF, even
    // though its code point is larger.
    assert_eq!(
        eval(
            "['\\uFFFF', 'b', '\\uD83D\\uDE00', 'a'].sort().join() === ['a', 'b', '\\uD83D\\uDE00', '\\uFFFF'].join();"
        ),
        Ok(Value::boolean(true))
    );
}

/// A dense array sorts in place of its storage; anything a per-index
/// read or write could observe keeps the element-wise path.
#[test]
fn dense_sort_matches_the_element_wise_reads_and_writes() {
    assert_eq!(
        eval(
            "var out = [];
             var nums = [5, 3, 8, 1, 9, 2];
             out.push(nums.sort(function (a, b) { return a - b; }) === nums, nums.join());
             out.push(['b', 'a', 'c', 'aa'].sort().join(), [10, 9, 1, 100].sort().join());
             var stable = [{k: 1, v: 'a'}, {k: 0, v: 'b'}, {k: 1, v: 'c'}, {k: 0, v: 'd'}];
             out.push(stable.sort(function (x, y) { return x.k - y.k; }).map(function (e) { return e.v; }).join(''));
             var growing = [3, 1, 2];
             growing.sort(function (a, b) { if (growing.length < 5) growing.push(0); return a - b; });
             out.push(growing.join());
             out.push([3, undefined, 1, , 2].sort().join());
             var frozen = Object.freeze([2, 1]);
             try { frozen.sort(); out.push('no throw'); } catch (e) { out.push(e instanceof TypeError); }
             var withSetter = [2, 1];
             Object.defineProperty(withSetter, 0, { set(v) { out.push('set ' + v); }, get() { return 2; } });
             withSetter.sort(); out.push(withSetter[1]);
             out.join('|');"
        ),
        Ok(Value::string(
            "true|1,2,3,5,8,9|a,aa,b,c|1,10,100,9|bdac|1,2,3,0,0|1,2,3,,|true|set 1|2".into()
        ))
    );
}

#[test]
fn sort_comparator_observes_mid_sort_with_scope_shadowing() {
    assert_eq!(
        eval(
            "var dir = 1;
             var scope = {};
             var calls = [];
             var probe;
             with (scope) {
                 probe = function(a, b) {
                     calls.push(dir);
                     scope.dir = -1;
                     return (a - b) * dir;
                 };
             }
             var out = [3, 1, 2, 0].sort(probe);
             calls.join(',') + '|' + out.join(',');"
        ),
        Ok(Value::string("1,-1,-1,-1,-1|3,2,1,0".into()))
    );
}

#[test]
fn computed_multi_hop_proto_small_int_and_holey_array_reads() {
    assert_eq!(
        eval(
            r#"
            // 1. Multi-hop prototype chain computed string & small-int reads,
            //    including inherited data, missing, and getter bailout.
            var grand = { inherited: 42, 7: 'seven' };
            Object.defineProperty(grand, 'dyn', { get: function() { return this.own + 1; } });
            var parent = Object.create(grand);
            parent.mid = 10;
            var child = Object.create(parent);
            child.own = 5;
            function readComputed(o, k) { return o[k]; }
            var r1 = readComputed(child, 'own') + ':' + readComputed(child, 'mid') + ':' +
                     readComputed(child, 'inherited') + ':' + (readComputed(child, 'nope') === undefined) + ':' +
                     readComputed(child, 'dyn') + ':' + readComputed(child, 7) + ':' +
                     (readComputed(child, 99) === undefined);

            // 2. Holey & pre-sized arrays: absent-element reads stay undefined
            //    until Array.prototype gets an indexed property.
            var pre = new Array(80);
            var h0 = (0 in pre) + ':' + (pre[0] === undefined);
            for (var i = 0; i < 80; i++) pre[i] = i * 2;
            var sparse = [1];
            sparse[14] = 99;
            sparse[70] = 77;
            var hs = sparse[0] + ':' + (sparse[5] === undefined) + ':' + sparse[14] + ':' +
                     (sparse[65] === undefined) + ':' + sparse[70] + ':' + (sparse[99] === undefined);
            Array.prototype[5] = 555;
            var withProto = sparse[5];
            delete Array.prototype[5];

            // 3. 4-shape polymorphic property-append site + stability of move-based sort.
            function addZ(o, v) { o.z = v; return o.z; }
            var s1 = { a: 1 }, s2 = { b: 1 }, s3 = { c: 1 }, s4 = { d: 1 };
            var az = addZ(s1, 1) + addZ(s2, 2) + addZ(s3, 3) + addZ(s4, 4) +
                     addZ({ a: 2 }, 5) + addZ({ b: 2 }, 6) + addZ({ c: 2 }, 7) + addZ({ d: 2 }, 8);

            var objs = [];
            for (var j = 0; j < 20; j++) objs.push({ k: j % 4, id: j });
            objs.sort(function(x, y) { return x.k - y.k; });
            var stable = true;
            for (var j = 1; j < objs.length; j++) {
                if (objs[j - 1].k > objs[j].k || (objs[j - 1].k === objs[j].k && objs[j - 1].id > objs[j].id)) {
                    stable = false;
                }
            }
            r1 + '|' + h0 + '|' + pre[79] + '|' + hs + '|' + withProto + '|' + az + '|' + stable;
            "#
        ),
        Ok(Value::string(
            "5:10:42:true:6:seven:true|false:true|158|1:true:99:true:77:true|555|36|true".into()
        ))
    );
}

#[test]
fn pinned_direct_leaf_sort_handles_valueof_reentrancy_and_mid_sort_throws() {
    assert_eq!(
        eval(
            r#"
            // 1. Clean direct-leaf numeric & object sort + toSorted.
            var nums = [9, 1, 8, 2, 7, 3, 6, 4, 5, 0];
            var sortedCopy = nums.toSorted(function (a, b) { return a - b; });
            nums.sort(function (a, b) { return b - a; });

            // 2. Comparator returning object with re-entrant `valueOf()` that runs a nested sort.
            var innerRuns = 0;
            var objResult = [4, 2, 3, 1].sort(function (a, b) {
                return {
                    valueOf: function () {
                        innerRuns++;
                        var inner = [3, 1, 2].sort(function (x, y) { return x - y; });
                        if (inner.join(",") !== "1,2,3") throw new Error("nested sort corrupted");
                        return a - b;
                    }
                };
            });

            // 3. Comparator throwing mid-sort must unwind cleanly so subsequent sorts succeed.
            var calls = 0;
            var caught = "";
            try {
                [5, 3, 4, 1, 2].sort(function (a, b) {
                    calls++;
                    if (calls === 3) throw new RangeError("boom");
                    return a - b;
                });
            } catch (e) {
                caught = e.name + ":" + e.message;
            }
            var afterThrow = [3, 1, 2].sort(function (a, b) { return a - b; });
            sortedCopy.join(",") + "|" + nums.join(",") + "|" + objResult.join(",") + "|" +
                (innerRuns > 0) + "|" + caught + "|" + afterThrow.join(",");
            "#
        ),
        Ok(Value::string(
            "0,1,2,3,4,5,6,7,8,9|9,8,7,6,5,4,3,2,1,0|1,2,3,4|true|RangeError:boom|1,2,3".into()
        ))
    );
}
