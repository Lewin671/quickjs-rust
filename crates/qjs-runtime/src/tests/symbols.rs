use crate::{ObjectRef, Value, eval};

#[test]
fn symbol_brand_is_independent_of_string_properties() {
    let domain = crate::property::atom::AtomDomain::new();
    let fake = ObjectRef::new_ordered(
        vec![("\0SymbolData".to_owned(), Value::Boolean(true))],
        &domain,
    );
    assert!(!crate::symbol::is_symbol_object(&fake));
    assert!(!crate::symbol::is_symbol_primitive(&fake));

    let Ok(Value::Object(primitive)) = eval("Symbol('id');") else {
        panic!("expected a symbol primitive");
    };
    primitive.define_non_enumerable("\0SymbolBoxed".to_owned(), Value::Boolean(true));
    assert!(crate::symbol::is_symbol_object(&primitive));
    assert!(crate::symbol::is_symbol_primitive(&primitive));

    let Ok(Value::Object(boxed)) = eval("Object(Symbol('id'));") else {
        panic!("expected a boxed symbol");
    };
    boxed.delete_own_property("\0SymbolBoxed");
    boxed.set(
        "\0SymbolDescription".to_owned(),
        Value::String("forged".into()),
    );
    boxed.set("\0SymbolWrapped".to_owned(), Value::Number(1.0));
    assert!(crate::symbol::is_symbol_object(&boxed));
    assert!(!crate::symbol::is_symbol_primitive(&boxed));
    assert_eq!(
        eval(
            "let sym = Symbol('real'); let boxed = Object(sym); \
             boxed['\\0SymbolDescription'] = 'fake'; \
             boxed['\\0SymbolWrapped'] = Symbol('other'); \
             boxed.description === 'real' && boxed.valueOf() === sym \
             && Object.getOwnPropertyNames(boxed).length === 2;"
        ),
        Ok(Value::Boolean(true))
    );
}

#[test]
fn evaluates_symbol_prototype_builtins() {
    assert_eq!(
        eval("typeof Symbol;"),
        Ok(Value::String("function".to_owned().into()))
    );
    assert_eq!(eval("Symbol.length;"), Ok(Value::Number(0.0)));
    assert_eq!(
        eval("Symbol('test').toString();"),
        Ok(Value::String("Symbol(test)".to_owned().into()))
    );
    assert_eq!(
        eval("String(Symbol('test'));"),
        Ok(Value::String("Symbol(test)".to_owned().into()))
    );
    assert!(eval("'' + Symbol('test');").is_err());
    assert!(eval("Symbol(Symbol('test'));").is_err());
    assert_eq!(
        eval("Symbol().toString();"),
        Ok(Value::String("Symbol()".to_owned().into()))
    );
    assert_eq!(
        eval("Symbol('test').description;"),
        Ok(Value::String("test".to_owned().into()))
    );
    assert_eq!(eval("Symbol().description;"), Ok(Value::Undefined));
    assert_eq!(eval("Symbol(undefined).description;"), Ok(Value::Undefined));
    assert_eq!(
        eval("Symbol('').description;"),
        Ok(Value::String(crate::JsString::default()))
    );
    assert_eq!(
        eval("let symbol = Symbol('id'); symbol.valueOf() === symbol;"),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval("let symbol = Symbol.for('id'); Object(symbol).valueOf() === symbol;"),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "let inFrame = function (s) { return s === Symbol.for('shared'); }; inFrame(Symbol.for('shared'));"
        ),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "let set = WeakMap.prototype.set; let wrap = function (k) { return set.call(new WeakMap(), k, 1); }; let caught = false; try { wrap(Symbol.for('reg')); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "let symbol = Symbol.for('id'); Object(symbol)[Symbol.toPrimitive]('string') === symbol \
             && Symbol.toPrimitive[Symbol.toPrimitive]() === Symbol.toPrimitive \
             && symbol[Symbol.toPrimitive]() === symbol;"
        ),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "let s = Symbol('prim'), k = Symbol('k'); \
             s[k] = 42; \
             let strictThrew = false; \
             try { (function() { 'use strict'; Symbol.toPrimitive[k] = 1; })(); } catch (e) { strictThrew = e instanceof TypeError; } \
             s[k] === undefined && Symbol.toPrimitive[k] === undefined && strictThrew && (delete s[Symbol.toPrimitive]);"
        ),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Symbol.prototype, Symbol.toPrimitive); typeof d.value + ':' + d.value.length + ':' + d.value.name + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::String(
            "function:1:[Symbol.toPrimitive]:false:false:true"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval(
            "let get = Object.getOwnPropertyDescriptor(Symbol.prototype, 'description').get; get.call(Symbol('x'));"
        ),
        Ok(Value::String("x".to_owned().into()))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(Symbol('x'));"),
        Ok(Value::String("[object Symbol]".to_owned().into()))
    );
    assert_eq!(
        eval("typeof Symbol.toStringTag;"),
        Ok(Value::String("symbol".to_owned().into()))
    );
    assert_eq!(
        eval("typeof Symbol.iterator;"),
        Ok(Value::String("symbol".to_owned().into()))
    );
    assert!(eval("new Symbol('test');").is_err());
    assert_eq!(
        eval("Reflect.construct(function() { this.marker = 1; }, [], Symbol).marker;"),
        Ok(Value::Number(1.0))
    );
    assert_eq!(
        eval(
            "let descriptor = Object.getOwnPropertyDescriptor(Symbol, 'toStringTag'); descriptor.writable + ':' + descriptor.enumerable + ':' + descriptor.configurable;"
        ),
        Ok(Value::String("false:false:false".to_owned().into()))
    );
    assert!(eval("Symbol.prototype.toString.call({});").is_err());
    assert!(eval("Symbol.prototype.valueOf.call({});").is_err());
}

#[test]
fn evaluates_symbol_primitive_property_assignment() {
    assert_eq!(
        eval("let symbol = Symbol('id'); symbol.a = 1; symbol.a;"),
        Ok(Value::Undefined)
    );
    assert_eq!(
        eval("let symbol = Symbol('id'); symbol['a' + 'b'] = 1; symbol.ab;"),
        Ok(Value::Undefined)
    );
    assert_eq!(
        eval("let symbol = Symbol('id'); symbol[62] = 1; symbol[62];"),
        Ok(Value::Undefined)
    );
    assert_eq!(
        eval(
            "\"use strict\"; let caught = false; try { Symbol('id').a = 1; } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "let receiver; Object.defineProperty(Symbol.prototype, 'a', { set: function(value) { receiver = this; } }); let symbol = Symbol('id'); symbol.a = 1; receiver !== symbol && typeof receiver === 'object' && receiver.valueOf() === symbol && symbol.a === undefined;"
        ),
        Ok(Value::Boolean(true))
    );
}

#[test]
fn exposes_well_known_symbol_static_properties() {
    assert_eq!(
        eval(
            "let names = ['asyncDispose', 'asyncIterator', 'dispose', 'hasInstance', 'isConcatSpreadable', 'iterator', 'match', 'matchAll', 'replace', 'search', 'species', 'split', 'toPrimitive', 'toStringTag', 'unscopables']; names.every(function(name) { let d = Object.getOwnPropertyDescriptor(Symbol, name); return typeof Symbol[name] === 'symbol' && d.writable === false && d.enumerable === false && d.configurable === false && String(Symbol[name]) === 'Symbol(Symbol.' + name + ')' && Symbol.keyFor(Symbol[name]) === undefined; });"
        ),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "Symbol.keyFor(Symbol.hasInstance) === undefined && Symbol.hasInstance !== Symbol('Symbol.hasInstance');"
        ),
        Ok(Value::Boolean(true))
    );
}

#[test]
fn evaluates_symbol_registry_builtins() {
    assert_eq!(
        eval("typeof Symbol.for;"),
        Ok(Value::String("function".to_owned().into()))
    );
    assert_eq!(eval("Symbol.for.length;"), Ok(Value::Number(1.0)));
    assert_eq!(
        eval("typeof Symbol.keyFor;"),
        Ok(Value::String("function".to_owned().into()))
    );
    assert_eq!(eval("Symbol.keyFor.length;"), Ok(Value::Number(1.0)));
    assert_eq!(
        eval(
            "let first = Symbol.for('shared'); let second = Symbol.for('shared'); first === second;"
        ),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval("Symbol.for('shared') === Symbol('shared');"),
        Ok(Value::Boolean(false))
    );
    assert_eq!(
        eval("let symbol = Symbol.for('shared'); Symbol.keyFor(symbol);"),
        Ok(Value::String("shared".to_owned().into()))
    );
    assert_eq!(
        eval("Symbol.keyFor(Symbol('local'));"),
        Ok(Value::Undefined)
    );
    assert!(eval("Symbol.keyFor(Object(Symbol('local')));").is_err());
    assert_eq!(
        eval("let symbol = Symbol.for(7); symbol.description + ':' + Symbol.keyFor(symbol);"),
        Ok(Value::String("7:7".to_owned().into()))
    );
    assert!(eval("Symbol.keyFor({});").is_err());
}

#[test]
fn exposes_builtin_to_string_tag_symbol_properties() {
    assert_eq!(
        eval(
            "function attrs(object) { let d = Object.getOwnPropertyDescriptor(object, Symbol.toStringTag); return d.value + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable; } attrs(Symbol.prototype) + '|' + attrs(Map.prototype) + '|' + attrs(Set.prototype) + '|' + attrs(WeakMap.prototype) + '|' + attrs(WeakSet.prototype) + '|' + attrs(Promise.prototype) + '|' + attrs(Math) + '|' + attrs(JSON);"
        ),
        Ok(Value::String(
            "Symbol:false:false:true|Map:false:false:true|Set:false:false:true|WeakMap:false:false:true|WeakSet:false:false:true|Promise:false:false:true|Math:false:false:true|JSON:false:false:true".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "Map.prototype[Symbol.toStringTag] = 'Changed'; Object.prototype.toString.call(new Map()) + ':' + Map.prototype[Symbol.toStringTag];"
        ),
        Ok(Value::String("[object Map]:Map".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let deleted = delete Set.prototype[Symbol.toStringTag]; deleted + ':' + (Object.getOwnPropertyDescriptor(Set.prototype, Symbol.toStringTag) === undefined) + ':' + Object.prototype.toString.call(new Set());"
        ),
        Ok(Value::String("true:true:[object Object]".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Object.getOwnPropertyDescriptor(RegExp.prototype, Symbol.toStringTag) === undefined;"
        ),
        Ok(Value::Boolean(true))
    );
}

#[test]
fn exposes_builtin_iterator_symbol_properties() {
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Symbol, 'iterator'); typeof Symbol.iterator + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::String("symbol:false:false:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function attrs(object, method) { let d = Object.getOwnPropertyDescriptor(object, Symbol.iterator); return (d.value === object[method]) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable; } attrs(Array.prototype, 'values') + '|' + attrs(Map.prototype, 'entries') + '|' + attrs(Set.prototype, 'values');"
        ),
        Ok(Value::String(
            "true:true:false:true|true:true:false:true|true:true:false:true"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval(
            "let iterator = [5][Symbol.iterator](); let first = iterator.next(); first.value + ':' + first.done + ':' + iterator.next().done;"
        ),
        Ok(Value::String("5:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let iterator = new Map([['k', 7]])[Symbol.iterator](); let first = iterator.next(); first.value[0] + ':' + first.value[1] + ':' + first.done;"
        ),
        Ok(Value::String("k:7:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let iterator = new Set(['v'])[Symbol.iterator](); let first = iterator.next(); first.value + ':' + first.done;"
        ),
        Ok(Value::String("v:false".to_owned().into()))
    );
    assert_eq!(
        eval("let iterator = ['a'].keys(); iterator[Symbol.iterator]() === iterator;"),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "let iterator = new Map([['k', 7]]).entries(); iterator[Symbol.iterator]() === iterator;"
        ),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval("let iterator = new Set(['v']).values(); iterator[Symbol.iterator]() === iterator;"),
        Ok(Value::Boolean(true))
    );
}

#[test]
fn registered_symbol_checks_work_inside_function_frames() {
    assert_eq!(
        eval(
            "var original = WeakMap.prototype.set;
             var wrapped = function(map, key) {
               try { original.call(map, key, 1); return 'no-throw'; }
               catch (error) { return 'threw:' + (error.constructor === TypeError); }
             };
             wrapped(new WeakMap(), Symbol.for('registered'));"
        ),
        Ok(Value::String("threw:true".to_owned().into()))
    );
}

#[test]
fn well_known_symbols_are_realm_intrinsics_not_the_symbol_binding() {
    assert_eq!(
        eval(
            "var iterator = Symbol.iterator, sum = 0;
             Symbol = undefined;
             for (var x of [1, 2, 3]) sum += x;
             var custom = { [iterator]: function () { var i = 0; return { next: function () { return { done: i >= 2, value: i++ }; } }; } };
             for (var y of custom) sum += 10 * y;
             [sum, [1, 2] instanceof Array, [...'ab'].join('')].join(',');"
        ),
        Ok(Value::String("16,true,ab".into()))
    );
}
