use crate::{Value, eval};

#[test]
fn evaluates_array_sequence_builtins() {
    assert_eq!(
        eval("[1, 'x', true].join();"),
        Ok(Value::string("1,x,true".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3].join('|');"),
        Ok(Value::string("1|2|3".to_owned().into()))
    );
    assert_eq!(
        eval("[1, null, undefined, 4].join('-');"),
        Ok(Value::string("1---4".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 'x', true].toString();"),
        Ok(Value::string("1,x,true".to_owned().into()))
    );
    assert_eq!(
        eval("[1, [2, 3], 4].join(';');"),
        Ok(Value::string("1;2,3;4".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.join.call({ length: 3, 0: 'a', 2: 'c' }, '|');"),
        Ok(Value::string("a||c".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.join.call('abc', '-');"),
        Ok(Value::string("a-b-c".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Array.prototype.toString.call({ length: 2, 0: 'x', 1: 'y', join: Array.prototype.join });"
        ),
        Ok(Value::string("x,y".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.toString.call(true);"),
        Ok(Value::string("[object Boolean]".to_owned().into()))
    );
    assert_eq!(
        eval("[0, 1, 2, 3, 4].slice(1, 4).join();"),
        Ok(Value::string("1,2,3".to_owned().into()))
    );
    assert_eq!(
        eval("[0, 1, 2, 3, 4].slice(2).join('|');"),
        Ok(Value::string("2|3|4".to_owned().into()))
    );
    assert_eq!(
        eval("[0, 1, 2, 3, 4].slice(-3, -1).join();"),
        Ok(Value::string("2,3".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.slice.call({ length: 5, 0: 0, 1: 1, 2: 2, 4: 4 }, 1, 4).join('|');"),
        Ok(Value::string("1|2|".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.slice.call('abcd', 1, 3).join('');"),
        Ok(Value::string("bc".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let a = []; a.constructor = 1; let caught = false; try { a.slice(); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let marker = { ok: true }; let a = []; Object.defineProperty(a, 'constructor', { get: function() { throw marker; } }); let caught = false; try { a.slice(); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let obj = { length: 4294967296 }; let caught = false; try { Array.prototype.slice.call(obj); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let calls = 0; let obj = Object.defineProperty({}, 'length', { get: function() { return 4294967296; }, set: function() { calls = calls + 1; } }); try { Array.prototype.slice.call(obj); } catch (error) {} calls;"
        ),
        Ok(Value::number(0.0))
    );
    assert_eq!(eval("[0, 1, 2].slice(5).length;"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("let copy = [1, 2].slice(); Array.isArray(copy) && copy[1] === 2;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let target; function C(length) { this.lengthValue = length; target = this; } let a = [1, 2, 3]; a.constructor = {}; a.constructor[Symbol.species] = C; let out = a.slice(1, 3); out === target && out.lengthValue === 2 && out[0] === 2 && out[1] === 3 && !Object.prototype.hasOwnProperty.call(out, 'length');"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let calls = 0; function C(length) { calls = calls + 1; this.lengthValue = length; } let a = [1]; a.constructor = {}; a.constructor[Symbol.species] = C; let out = a.slice(1); calls + ':' + out.lengthValue;"
        ),
        Ok(Value::string("1:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let target = {}; Object.preventExtensions(target); function C() { return target; } let a = [1]; a.constructor = {}; a.constructor[Symbol.species] = C; let caught = false; try { a.slice(); } catch (error) { caught = error.constructor === TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let target = {}; Object.defineProperty(target, '0', { value: 1, configurable: false }); function C() { return target; } let a = [2]; a.constructor = {}; a.constructor[Symbol.species] = C; let caught = false; try { a.slice(); } catch (error) { caught = error.constructor === TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("[0].concat([1, 2], 3, [4]).join();"),
        Ok(Value::string("0,1,2,3,4".to_owned().into()))
    );
    assert_eq!(
        eval("[].concat([0, 1], [2, 3]).length;"),
        Ok(Value::number(4.0))
    );
    assert_eq!(eval("[0].concat('x', true)[2];"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("Array.prototype.concat.call(true)[0] instanceof Boolean;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let a = []; a.constructor = 1; let caught = false; try { a.concat(); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let marker = { ok: true }; let a = []; Object.defineProperty(a, 'constructor', { get: function() { throw marker; } }); let caught = false; try { a.concat(); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let calls = 0; let lengthArg = -1; let instance = []; function C(length) { calls = calls + 1; lengthArg = length; return instance; } let a = []; a.constructor = {}; a.constructor[Symbol.species] = C; let out = a.concat(); calls + ':' + lengthArg + ':' + (out === instance);"
        ),
        Ok(Value::string("1:0:true".to_owned().into()))
    );
    assert_eq!(
        crate::eval_test262(
            "let calls = 0; \
             let other = __quickjsRustCreateRealm().global; \
             let C = other.Array; \
             Object.defineProperty(C, Symbol.species, { get: function() { calls = calls + 1; } }); \
             delete other.Array; \
             let a = []; a.constructor = C; let out = a.concat(); \
             Array.isArray(out) + ':' + calls + ':' + (Object.getPrototypeOf(out) === Array.prototype) + ':' + out.length;"
        ),
        Ok(Value::string("true:0:true:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let a = []; a.constructor = {}; a.constructor[Symbol.species] = parseInt; let caught = false; try { a.concat(); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function C() { Object.preventExtensions(this); } let a = []; a.constructor = {}; a.constructor[Symbol.species] = C; let caught = false; try { a.concat(1); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function C() { Object.defineProperty(this, '0', { set: function() {}, configurable: false }); } let a = []; a.constructor = {}; a.constructor[Symbol.species] = C; let caught = false; try { a.concat(1); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "Array.prototype[1] = 1; let x = [0]; x.length = 2; let out = x.concat(); out[0] + ':' + out[1] + ':' + out.hasOwnProperty('1');"
        ),
        Ok(Value::string("0:1:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let a = [0]; a.length = 3; let b = a.concat(); b.length + ':' + b.hasOwnProperty('1') + ':' + (b[1] === undefined);"
        ),
        Ok(Value::string("3:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let a = [1, 2]; a[Symbol.isConcatSpreadable] = false; let out = [0].concat(a); out.length + ':' + (out[1] === a);"
        ),
        Ok(Value::string("2:true".to_owned().into()))
    );
    assert_eq!(
        eval("let a = [1, 2]; a[Symbol.isConcatSpreadable] = undefined; [0].concat(a).join();"),
        Ok(Value::string("0,1,2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let item = { 0: 'a', 2: 'c', length: 3 }; item[Symbol.isConcatSpreadable] = true; let out = [0].concat(item); out.length + ':' + out[1] + ':' + out.hasOwnProperty('2') + ':' + out[3];"
        ),
        Ok(Value::string("4:a:false:c".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let item = { length: 4000 }; item[Symbol.isConcatSpreadable] = true; let out = [].concat(item); out.length + ':' + out.hasOwnProperty('0') + ':' + out.hasOwnProperty('3999') + ':' + (out[3999] === undefined);"
        ),
        Ok(Value::string("4000:false:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let item = new Uint8Array(1); Object.defineProperty(item, 'length', { value: 4 }); item[Symbol.isConcatSpreadable] = true; let out = [].concat(item); out.length + ':' + out[0] + ':' + out.hasOwnProperty('1') + ':' + (out[1] === undefined);"
        ),
        Ok(Value::string("4:0:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let item = new Uint16Array(4000); for (let i = 0; i < item.length; i++) item[i] = i; item[Symbol.isConcatSpreadable] = true; let out = [].concat(item); out.length + ':' + out[0] + ':' + out[3999];"
        ),
        Ok(Value::string("4000:0:3999".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let proto = { 2: 'p' }; let item = Object.create(proto); item.length = 4; item[Symbol.isConcatSpreadable] = true; let out = [].concat(item); out.length + ':' + out.hasOwnProperty('2') + ':' + out[2];"
        ),
        Ok(Value::string("4:true:p".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let args = (function(a, b, c) { return arguments; })(1, 2, 3); args[Symbol.isConcatSpreadable] = true; [].concat(args, args).join('|');"
        ),
        Ok(Value::string("1|2|3|1|2|3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let args = (function(a) { return arguments; })(1, 2, 3); delete args[1]; args[Symbol.isConcatSpreadable] = true; let out = [].concat(args, args); out.join('|') + ':' + out.hasOwnProperty('1') + ':' + out.hasOwnProperty('4');"
        ),
        Ok(Value::string("1||3|1||3:false:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let marker = { ok: true }; let item = {}; Object.defineProperty(item, Symbol.isConcatSpreadable, { get: function() { throw marker; } }); let caught = false; try { [].concat(item); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let item = { length: Number.MAX_SAFE_INTEGER }; item[Symbol.isConcatSpreadable] = true; let caught = false; try { [1].concat(item); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let xs = [1, 2, 3, 4, 5]; let result = xs.copyWithin(0, 3); result === xs && xs.join();"
        ),
        Ok(Value::string("4,5,3,4,5".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3, 4, 5].copyWithin(1, 3, 4).join();"),
        Ok(Value::string("1,4,3,4,5".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3, 4, 5].copyWithin(-2, 0, 2).join();"),
        Ok(Value::string("1,2,3,1,2".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3, 4].copyWithin(1, 0, 3).join();"),
        Ok(Value::string("1,1,2,3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let o = { length: 4, 0: 'a', 2: 'c', 3: 'd' }; Array.prototype.copyWithin.call(o, 1, 2); o[0] + ':' + o[1] + ':' + o[2] + ':' + o[3];"
        ),
        Ok(Value::string("a:c:d:d".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let xs = [1, , 3]; xs.copyWithin(0, 1, 2); xs.hasOwnProperty('0') + ':' + (xs[0] === undefined);"
        ),
        Ok(Value::string("false:true".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.copyWithin.call(true) instanceof Boolean;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let xs = [0, 1, 2, 3]; xs.copyWithin(0, { valueOf: function() { xs.length = 2; return 3; } }); xs.length + ':' + xs.hasOwnProperty('0') + ':' + xs[1];"
        ),
        Ok(Value::string("2:false:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let proto = { 3: 9 }; let xs = [0, 1, 2, 3]; Object.setPrototypeOf(xs, proto); Array.prototype.copyWithin.call(xs, 0, { valueOf: function() { xs.length = 2; return 3; } }); xs.length + ':' + xs[0] + ':' + xs[1];"
        ),
        Ok(Value::string("2:9:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let proto = [0, 1, 2, 3, 4]; let xs = [0, 1, 2, 3, 4]; Object.setPrototypeOf(xs, proto); xs.copyWithin(0, { valueOf: function() { xs.length = 2; return 3; } }); xs.length + ':' + xs[0] + ':' + xs[1];"
        ),
        Ok(Value::string("2:3:4".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let o = { length: 43 }; Object.defineProperty(o, '42', { configurable: false, writable: true }); let caught = false; try { Array.prototype.copyWithin.call(o, 42, 0); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let marker = { ok: true }; let o = { 0: true, length: 43 }; Object.defineProperty(o, '42', { set: function() { throw marker; } }); let caught = false; try { Array.prototype.copyWithin.call(o, 42, 0); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let iterator = ['a', 'b'].entries(); let first = iterator.next(); let second = iterator.next(); let last = iterator.next(); first.done + ':' + first.value[0] + ':' + first.value[1] + '|' + second.value[0] + ':' + second.value[1] + '|' + last.done + ':' + (last.value === undefined);"
        ),
        Ok(Value::string("false:0:a|1:b|true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let array = []; let iterator = array.entries(); array.push('a'); let first = iterator.next(); let done = iterator.next(); array.push('b'); let stillDone = iterator.next(); first.value[1] + ':' + done.done + ':' + stillDone.done;"
        ),
        Ok(Value::string("a:true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let iterator = ['a', 'b'].keys(); let first = iterator.next(); let second = iterator.next(); let last = iterator.next(); first.value + ':' + first.done + '|' + second.value + ':' + second.done + '|' + (last.value === undefined) + ':' + last.done;"
        ),
        Ok(Value::string("0:false|1:false|true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let iterator = ['a', 'b'].values(); let first = iterator.next(); let second = iterator.next(); let last = iterator.next(); first.value + ':' + first.done + '|' + second.value + ':' + second.done + '|' + (last.value === undefined) + ':' + last.done;"
        ),
        Ok(Value::string("a:false|b:false|true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let array = []; let keys = array.keys(); let values = array.values(); array.push('a'); let key = keys.next(); let value = values.next(); key.value + ':' + value.value + ':' + keys.next().done + ':' + values.next().done;"
        ),
        Ok(Value::string("0:a:true:true".to_owned().into()))
    );
    assert!(eval("Array.prototype.entries.call(undefined);").is_err());
    assert!(eval("Array.prototype.entries.call(null);").is_err());
    assert!(eval("Array.prototype.keys.call(undefined);").is_err());
    assert!(eval("Array.prototype.values.call(null);").is_err());
}

#[test]
fn exposes_array_unscopables() {
    assert_eq!(
        eval("let u = Array.prototype[Symbol.unscopables]; Object.getPrototypeOf(u) === null;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Array.prototype, Symbol.unscopables); d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("false:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let u = Array.prototype[Symbol.unscopables]; ['copyWithin', 'entries', 'fill', 'find', 'findIndex', 'findLast', 'findLastIndex', 'flat', 'flatMap', 'includes', 'keys', 'toReversed', 'toSorted', 'toSpliced', 'values'].every(function(key) { let d = Object.getOwnPropertyDescriptor(u, key); return d.value === true && d.writable && d.enumerable && d.configurable; });"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.prototype.hasOwnProperty.call(Array.prototype[Symbol.unscopables], 'with');"),
        Ok(Value::boolean(false))
    );
}

#[test]
fn evaluates_array_to_reversed() {
    assert_eq!(
        eval(
            "let xs = [1, 2, 3]; let out = xs.toReversed(); out.join() + ':' + xs.join() + ':' + (out === xs);"
        ),
        Ok(Value::string("3,2,1:1,2,3:false".to_owned().into()))
    );
    assert_eq!(eval("[].toReversed().length;"), Ok(Value::number(0.0)));
    assert_eq!(eval("[7].toReversed()[0];"), Ok(Value::number(7.0)));
    assert_eq!(
        eval("Array.prototype.toReversed.call({ length: 3, 0: 'a', 2: 'c' }).join('|');"),
        Ok(Value::string("c||a".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.toReversed.call('abc').join('');"),
        Ok(Value::string("cba".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.toReversed.length;"),
        Ok(Value::number(0.0))
    );
    assert!(eval("Array.prototype.toReversed.call(null);").is_err());
}

#[test]
fn evaluates_array_to_spliced() {
    assert_eq!(
        eval(
            "let xs = [1, 2, 3, 4]; let out = xs.toSpliced(1, 2, 'a', 'b'); out.join() + ':' + xs.join() + ':' + (out === xs);"
        ),
        Ok(Value::string("1,a,b,4:1,2,3,4:false".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3].toSpliced(-1, 1, 9).join();"),
        Ok(Value::string("1,2,9".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3].toSpliced(1).join();"),
        Ok(Value::string("1".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3].toSpliced(1, undefined, 9).join();"),
        Ok(Value::string("1,9,2,3".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3].toSpliced(8, 1, 4).join();"),
        Ok(Value::string("1,2,3,4".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.toSpliced.call({ length: 3, 0: 'a', 2: 'c' }, 1, 1, 'b').join('|');"),
        Ok(Value::string("a|b|c".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.toSpliced.call('abc', 1, 1, 'x').join('');"),
        Ok(Value::string("axc".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.toSpliced.length;"),
        Ok(Value::number(2.0))
    );
    assert!(eval("Array.prototype.toSpliced.call(null, 0, 0);").is_err());
}

#[test]
fn evaluates_array_with() {
    assert_eq!(
        eval(
            "let xs = [1, 2, 3]; let out = xs.with(1, 9); out.join() + ':' + xs.join() + ':' + (out === xs);"
        ),
        Ok(Value::string("1,9,3:1,2,3:false".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3].with(-1, 9).join();"),
        Ok(Value::string("1,2,9".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3].with(undefined, 9).join();"),
        Ok(Value::string("9,2,3".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 2, 3].with(1).join();"),
        Ok(Value::string("1,,3".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.with.call({ length: 3, 0: 'a', 2: 'c' }, 1, 'b').join('|');"),
        Ok(Value::string("a|b|c".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.with.call('abc', -2, 'x').join('');"),
        Ok(Value::string("axc".to_owned().into()))
    );
    assert_eq!(eval("Array.prototype.with.length;"), Ok(Value::number(2.0)));
    assert!(eval("[].with(0, 1);").is_err());
    assert!(eval("[1].with(1, 2);").is_err());
    assert!(eval("Array.prototype.with.call(null, 0, 1);").is_err());
}

/// `slice` and `concat` copy dense arrays in one step when nothing can
/// observe the element-wise definitions, and keep every observable lookup
/// otherwise: holes read through the prototype, and a species constructor
/// or a redefined `constructor` still runs.
#[test]
fn dense_slice_and_concat_match_the_element_wise_definitions() {
    assert_eq!(
        eval(
            "var a = [1, 2, 3, 4, 5];
             var out = [a.slice(1, 3).join(), a.slice(-2).join(), a.concat([6, 7], 8, [9]).join(),
                        a.slice(2, 2).length, [].concat(a, a).length];
             var holes = [1, , 3];
             Array.prototype[1] = 'proto';
             out.push(holes.slice(0, 3).join(), [].concat(holes).join(), holes.slice(0, 3).hasOwnProperty(1));
             delete Array.prototype[1];
             class Tagged extends Array {}
             var tagged = Tagged.from([1, 2, 3]);
             out.push(tagged.slice(1) instanceof Tagged, tagged.concat([4]) instanceof Tagged);
             var log = [];
             var spied = [1, 2];
             spied.constructor = { [Symbol.species]: function (n) { log.push('species ' + n); return new Array(n); } };
             out.push(spied.slice(0).join(), log.join());
             Object.defineProperty(Array, Symbol.species, { get() { log.push('getter'); return undefined; }, configurable: true });
             out.push([3, 4].slice(1).join(), log.join());
             out.join('|');"
        ),
        Ok(Value::string(
            "2,3|4,5|1,2,3,4,5,6,7,8,9|0|10|1,proto,3|1,proto,3|true|true|true|1,2|species 2|4|species 2,getter"
                .into()
        ))
    );
}

#[test]
fn fast_array_join_covers_primitives_holes_cycles_and_bailouts() {
    assert_eq!(
        eval(
            r##"
            function run() {
                const empty = [].join(",");
                const singleStr = ["only"].join("|");
                const singleNull = [null].join("|");
                const singleUndef = [undefined].join("|");
                const singleNum = [-0].join("|");
                const strEmptySep = ["a", "b", "c"].join("");
                const strDefault = ["a", "b", "c"].join();
                const strMultiSep = ["a", "b", "c"].join("--");
                const wide = ["a", "😀", "文"].join("•");
                const nums = [0, -0, 1, -42, 1.5, NaN, Infinity, -Infinity].join(",");
                const mixed = ["x", null, undefined, true, false, 7].join("|");
                const primSep = [1, 2, 3].join(0);
                const nullSep = [1, 2].join(null);
                const boolSep = [1, 2].join(false);

                // Sparse holes with and without Array.prototype[1].
                const holey = [1, , 3];
                const holePlain = holey.join(",");
                Object.defineProperty(Array.prototype, "1", { value: "P", configurable: true });
                const holeProto = holey.join(",");
                delete Array.prototype[1];

                // Object elements with custom toString must bail cleanly.
                let objHits = 0;
                const objElem = [1, { toString() { objHits += 1; return "OBJ"; } }, 3].join(":");

                // Cyclic arrays must not infinitely recurse and must render cycle as "".
                const cyc = [1];
                cyc.push(cyc);
                cyc.push(2);
                const cycRes = cyc.join(",");

                // Custom separator object must be coerced even on an empty array.
                let sepHits = 0;
                const emptyObjSep = [].join({ toString() { sepHits += 1; return "/"; } });
                const nonEmptyObjSep = [1, 2].join({ toString() { sepHits += 10; return "/"; } });

                // Symbol element and Symbol separator (including on empty array) must throw TypeError.
                let symElemErr = false;
                try { [1, Symbol("x")].join(","); } catch (e) { symElemErr = e instanceof TypeError; }
                let symSepErr = false;
                try { [1, 2].join(Symbol("s")); } catch (e) { symSepErr = e instanceof TypeError; }
                let symEmptySepErr = false;
                try { [].join(Symbol("s")); } catch (e) { symEmptySepErr = e instanceof TypeError; }

                // Array-like and null/undefined receivers.
                const arrLike = Array.prototype.join.call({ 0: "a", 1: "b", length: 2 }, "-");
                let nullRecvErr = false;
                try { Array.prototype.join.call(null); } catch (e) { nullRecvErr = e instanceof TypeError; }

                return [
                    empty, singleStr, singleNull, singleUndef, singleNum,
                    strEmptySep, strDefault, strMultiSep, wide, nums, mixed,
                    primSep, nullSep, boolSep,
                    holePlain, holeProto,
                    objElem, objHits,
                    cycRes,
                    emptyObjSep, nonEmptyObjSep, sepHits,
                    symElemErr, symSepErr, symEmptySepErr,
                    arrLike, nullRecvErr
                ].join("#");
            }
            run();
            "##
        ),
        Ok(Value::string(
            "#only###0#abc#a,b,c#a--b--c#a•😀•文#0,0,1,-42,1.5,NaN,Infinity,-Infinity#x|||true|false|7#10203#1null2#1false2#1,,3#1,P,3#1:OBJ:3#1#1,,2##1/2#11#true#true#true#a-b#true"
                .into()
        ))
    );
}
