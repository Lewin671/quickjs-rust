use crate::{Value, eval};

#[test]
fn evaluates_array_builtins() {
    assert_eq!(
        eval("typeof Array;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("Array.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Array.from.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Array.isArray.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Array.of.length;"), Ok(Value::number(0.0)));
    assert_eq!(eval("Array.prototype.length;"), Ok(Value::number(0.0)));
    assert_eq!(eval("Array.prototype.at.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("Array.prototype.concat.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.copyWithin.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("Array.prototype.every.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(eval("Array.prototype.fill.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Array.prototype.flat.length;"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Array.prototype.flatMap.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.filter.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(eval("Array.prototype.find.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("Array.prototype.findIndex.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.findLast.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.findLastIndex.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.forEach.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.includes.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.indexOf.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.lastIndexOf.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(eval("Array.prototype.map.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Array.prototype.join.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("Array.prototype.slice.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(eval("Array.prototype.some.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Array.prototype.sort.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("Array.prototype.splice.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(eval("Array.prototype.pop.length;"), Ok(Value::number(0.0)));
    assert_eq!(eval("Array.prototype.push.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("Array.prototype.reduce.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.reduceRight.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.shift.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Array.prototype.reverse.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Array.prototype.unshift.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.toString.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Array.prototype.toLocaleString.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Array.prototype, 'toLocaleString'); (d.value === Array.prototype.toLocaleString) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval("[1, 'x', true].toLocaleString();"),
        Ok(Value::string("1,x,true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; let item = { toLocaleString: function() { calls++; return 'item'; } }; \
             [undefined, item, null, item].toLocaleString(); calls;"
        ),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval(
            "'use strict'; Boolean.prototype.toString = function() { return typeof this; }; \
             [true, false].toLocaleString();"
        ),
        Ok(Value::string("boolean,boolean".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; let item = { toLocaleString: function() { calls++; return 'proto'; } }; \
             Array.prototype[1] = item; let xs = [item]; xs.length = 2; \
             let result = xs.toLocaleString() + ':' + calls; delete Array.prototype[1]; result;"
        ),
        Ok(Value::string("proto,proto:2".to_owned().into()))
    );
    assert_eq!(eval("Array().length;"), Ok(Value::number(0.0)));
    assert_eq!(eval("Array(1, 2)[1];"), Ok(Value::number(2.0)));
    assert_eq!(
        eval("let array = new Array('x'); array[0];"),
        Ok(Value::string("x".to_owned().into()))
    );
    assert_eq!(eval("Array.isArray([]);"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("Array.isArray(Array.prototype);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Array.isArray({});"), Ok(Value::boolean(false)));
    assert_eq!(eval("Array.isArray('abc');"), Ok(Value::boolean(false)));
    assert_eq!(
        eval(
            "let objectProxy = new Proxy({}, {}); \
             let arrayProxy = new Proxy([], {}); \
             let arrayProxyProxy = new Proxy(arrayProxy, {}); \
             Array.isArray(objectProxy) + ':' + Array.isArray(arrayProxy) + ':' + Array.isArray(arrayProxyProxy);"
        ),
        Ok(Value::string("false:true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let handle = Proxy.revocable([], {}); handle.revoke(); \
             let caught = false; try { Array.isArray(handle.proxy); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Array.prototype.constructor === Array;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("[] instanceof Array;"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("Array.prototype.isPrototypeOf([]);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.getPrototypeOf([]) === Array.prototype;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Array(3).length;"), Ok(Value::number(3.0)));
    assert_eq!(eval("new Array(3).length;"), Ok(Value::number(3.0)));
    assert_eq!(eval("0 in new Array(3);"), Ok(Value::boolean(false)));
    assert_eq!(
        eval("let array = new Array(); array.extra = 7; array.extra;"),
        Ok(Value::number(7.0))
    );
    assert!(eval("Array(-1);").is_err());
    assert!(eval("Array(1.5);").is_err());
}

#[test]
fn array_prototype_is_array_exotic_object() {
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Array.prototype, 'length'); \
             Array.prototype[2] = 42; \
             d.writable + ':' + d.enumerable + ':' + d.configurable + ':' + \
             Array.prototype.length + ':' + Array.prototype[2] + ':' + \
             Object.prototype.toString.call(Array.prototype);"
        ),
        Ok(Value::string(
            "true:false:false:3:42:[object Array]".to_owned().into()
        ))
    );
}

#[test]
fn array_prototype_methods_reject_undefined_this_before_arguments() {
    assert_eq!(
        eval(
            "let concat = Array.prototype.concat; \
             let join = Array.prototype.join; \
             let toString = Array.prototype.toString; \
             let toLocaleString = Array.prototype.toLocaleString; \
             let count = 0; \
             try { concat(); } catch (error) { if (error instanceof TypeError) count++; } \
             try { join({ get toString() { throw new Error('separator'); } }); } catch (error) { if (error instanceof TypeError) count++; } \
             try { toString(); } catch (error) { if (error instanceof TypeError) count++; } \
             try { toLocaleString(); } catch (error) { if (error instanceof TypeError) count++; } \
             count === 4;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn array_prototype_to_string_falls_back_to_intrinsic_object_to_string() {
    assert_eq!(
        eval(
            "delete Object.prototype.toString; \
             let object = Array.prototype.toString.call({ join: null }); \
             let target = []; \
             target.join = undefined; \
             let proxy = new Proxy(target, {}); \
             let array = Array.prototype.toString.call(proxy); \
             let callable = Array.prototype.toString.call(new Proxy(function() {}, {})); \
             object + ':' + array + ':' + callable;"
        ),
        Ok(Value::string(
            "[object Object]:[object Array]:[object Function]"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn array_prototype_to_string_reads_join_before_length() {
    assert_eq!(
        eval(
            "let order = []; \
             let object = { \
               get join() { order.push('join'); return null; }, \
               get length() { order.push('length'); return 0; } \
             }; \
             Array.prototype.toString.call(object); \
             order.join(',');"
        ),
        Ok(Value::string("join".to_owned().into()))
    );
}

#[test]
fn array_prototype_length_hooks_preserve_receiver_and_shrink_failure() {
    assert_eq!(
        eval(include_str!(
            "../../../../../tests/fixtures/compare-qjs/array-prototype-length-hooks.js"
        )),
        Ok(Value::string(
            "true:true:-1:5:false:3:false:true:true:false:0:false:2:false".into()
        ))
    );
}

#[test]
fn array_prototype_length_coercion_observes_reentrant_descriptor_changes() {
    assert_eq!(
        eval(
            "let a = Array.prototype; a[2] = 7; let calls = 0; \
              let v = { valueOf() { calls++; Object.defineProperty(a, 'length', {writable: false}); return 0; } }; \
              let ok = Reflect.defineProperty(a, 'length', {value: v}); \
              ok + ':' + calls + ':' + a.length + ':' + a[2];"
        ),
        Ok(Value::string("false:2:3:7".into()))
    );
}

#[test]
fn array_prototype_readonly_assignment_skips_coercion_and_new_indices_are_data_properties() {
    assert_eq!(
        eval(
            "let a = Array.prototype; a[2] = 7; let d = Object.getOwnPropertyDescriptor(a, '2'); \
              a.length = 1; let deleted = !a.hasOwnProperty('2'); \
              Object.defineProperty(a, 'length', {writable: false}); let calls = 0; \
              let ok = Reflect.set(a, 'length', {valueOf() {calls++; return 1;}}); \
              d.writable + ':' + d.enumerable + ':' + d.configurable + ':' + deleted + ':' + ok + ':' + calls;"
        ),
        Ok(Value::string("true:true:true:true:false:0".into()))
    );
}
