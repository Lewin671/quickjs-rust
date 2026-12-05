use crate::{MapResolver, Value, eval, eval_classified_with_resolver};

#[test]
fn instantiates_class_and_reads_field() {
    assert_eq!(
        eval("class C { constructor(x) { this.x = x; } } new C(7).x;"),
        Ok(Value::number(7.0))
    );
}

#[test]
fn static_initialization_block_runs_with_this_as_constructor() {
    assert_eq!(
        eval("class C { static { this.x = 7; } } C.x;"),
        Ok(Value::number(7.0))
    );
}

#[test]
fn static_blocks_and_fields_run_in_source_order() {
    // Each block/field appends to a shared array; the order is field, block,
    // field, block.
    assert_eq!(
        eval(
            "class C { \
               static log = []; \
               static a = C.log.push(1); \
               static { C.log.push(2); } \
               static b = C.log.push(3); \
               static { C.log.push(4); } \
             } C.log.join(',');"
        ),
        Ok(Value::string("1,2,3,4".to_owned().into()))
    );
}

#[test]
fn static_block_can_read_super_property() {
    assert_eq!(
        eval(
            "class B { static base = 10; } \
             class C extends B { static { this.v = super.base + 1; } } C.v;"
        ),
        Ok(Value::number(11.0))
    );
}

#[test]
fn numeric_literal_member_keys_use_their_canonical_name() {
    // A numeric-literal method/accessor key names the property `ToString(MV)`,
    // so `0b10` defines `"2"` (matching object literals).
    assert_eq!(
        eval("class C { get 0b10() { return 'g'; } } C.prototype['2'];"),
        Ok(Value::string("g".to_owned().into()))
    );
    assert_eq!(
        eval("class C { 0x10() { return 5; } } new C()['16']();"),
        Ok(Value::number(5.0))
    );
    assert_eq!(
        eval(
            "class C { \
               [1_2_3]() { return 1_2_3; } \
               static [0x1_0]() { return 0x1_0; } \
             } \
             let c = new C(); c[123]() + C[16]();"
        ),
        Ok(Value::number(139.0))
    );
}

#[test]
fn calls_prototype_method() {
    assert_eq!(
        eval(
            "class C { constructor(x) { this.x = x; } twice() { return this.x * 2; } } new C(21).twice();"
        ),
        Ok(Value::number(42.0))
    );
}

#[test]
fn method_this_binds_to_instance() {
    assert_eq!(
        eval(
            "class Counter { constructor() { this.n = 0; } inc() { this.n += 1; return this.n; } } let c = new Counter(); c.inc(); c.inc();"
        ),
        Ok(Value::number(2.0))
    );
}

#[test]
fn class_method_computed_object_binding_key_propagates_errors() {
    assert!(
        eval(
            "function thrower() { throw new Error('key'); } \
             class C { method({ [thrower()]: x }) {} } \
             new C().method({});"
        )
        .is_err(),
        "computed binding property key errors must propagate from parameter binding"
    );
}

#[test]
fn class_method_computed_object_binding_key_is_evaluated_once() {
    assert_eq!(
        eval(
            "var calls = 0; \
             var key = { toString() { calls += 1; return 'x'; } }; \
             class C { method({ [key]: value }) { return value + ':' + calls; } } \
             new C().method({ x: 7 });"
        ),
        Ok(Value::string("7:1".to_owned().into()))
    );
}

#[test]
fn class_method_computed_object_binding_key_is_excluded_from_rest() {
    assert_eq!(
        eval(
            "var key = 'x'; \
             class C { method({ [key]: value, ...rest }) { return value + ':' + rest.x + ':' + rest.y; } } \
             new C().method({ x: 1, y: 2 });"
        ),
        Ok(Value::string("1:undefined:2".to_owned().into()))
    );
}

#[test]
fn instance_is_instanceof_class() {
    assert_eq!(
        eval("class C {} (new C()) instanceof C;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn prototype_constructor_back_reference() {
    assert_eq!(
        eval("class C {} C.prototype.constructor === C;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn prototype_property_is_non_writable_non_enumerable_non_configurable() {
    assert_eq!(
        eval(
            "class C {} let d = Object.getOwnPropertyDescriptor(C, 'prototype'); [d.writable, d.enumerable, d.configurable].join(',');"
        ),
        Ok(Value::string("false,false,false".to_owned().into()))
    );
}

#[test]
fn constructor_back_reference_is_writable_non_enumerable_configurable() {
    assert_eq!(
        eval(
            "class C {} let d = Object.getOwnPropertyDescriptor(C.prototype, 'constructor'); [d.writable, d.enumerable, d.configurable].join(',');"
        ),
        Ok(Value::string("true,false,true".to_owned().into()))
    );
}

#[test]
fn methods_are_non_enumerable_writable_configurable() {
    assert_eq!(
        eval(
            "class C { m() {} } let d = Object.getOwnPropertyDescriptor(C.prototype, 'm'); [d.writable, d.enumerable, d.configurable].join(',');"
        ),
        Ok(Value::string("true,false,true".to_owned().into()))
    );
}

#[test]
fn methods_are_not_own_enumerable_keys() {
    assert_eq!(
        eval("class C { a() {} b() {} } Object.keys(C.prototype).length;"),
        Ok(Value::number(0.0))
    );
}

#[test]
fn constructor_name_comes_from_binding() {
    assert_eq!(
        eval("class C {} C.name;"),
        Ok(Value::string("C".to_owned().into()))
    );
}

#[test]
fn constructor_length_comes_from_constructor_params() {
    assert_eq!(
        eval("class C { constructor(a, b, c) {} } C.length;"),
        Ok(Value::number(3.0))
    );
}

#[test]
fn default_constructor_has_zero_length() {
    assert_eq!(eval("class C {} C.length;"), Ok(Value::number(0.0)));
}

#[test]
fn calling_class_without_new_throws_type_error() {
    assert_eq!(
        eval(
            "class C {} try { C(); 'no throw'; } catch (e) { e instanceof TypeError ? 'TypeError' : 'other'; }"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
}

#[test]
fn calling_cross_realm_class_without_new_uses_class_realm_type_error_prototype() {
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global;
             let realmTypeErrorPrototype = other.TypeError.prototype;
             let C = other.eval('(class C {})');
             delete other.TypeError;
             try { C(); false; } catch (e) {
               Object.getPrototypeOf(e) === realmTypeErrorPrototype;
             }"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn derived_constructor_returning_symbol_throws_type_error() {
    // A Symbol (a primitive, not an Object) returned from a derived constructor
    // does not override `this`; it is a TypeError like any other primitive.
    assert_eq!(
        eval(
            "class B {} class D extends B { constructor() { super(); return Symbol(); } } \
             try { new D(); 'no throw'; } catch (e) { e instanceof TypeError ? 'TypeError' : 'other'; }"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
    // An object return still overrides `this`.
    assert_eq!(
        eval(
            "class B {} class D extends B { constructor() { super(); return { tag: 9 }; } } \
             new D().tag;"
        ),
        Ok(Value::number(9.0))
    );
}

#[test]
fn method_is_not_constructable() {
    assert_eq!(
        eval(
            "class C { m() {} } let c = new C(); try { new c.m(); 'no throw'; } catch (e) { e instanceof TypeError ? 'TypeError' : 'other'; }"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
}

#[test]
fn method_has_no_prototype_property() {
    assert_eq!(
        eval("class C { m() {} } C.prototype.m.prototype === undefined;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn class_expression_anonymous_is_constructable() {
    assert_eq!(
        eval("let D = class { value() { return 9; } }; new D().value();"),
        Ok(Value::number(9.0))
    );
}

#[test]
fn named_class_expression_exposes_name() {
    assert_eq!(
        eval("let x = class Named {}; x.name;"),
        Ok(Value::string("Named".to_owned().into()))
    );
}

#[test]
fn named_class_expression_name_is_visible_inside_methods() {
    assert_eq!(
        eval("let x = class Named { self() { return Named; } }; let i = new x(); i.self() === x;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn class_inner_name_binding_is_immutable_inside_members() {
    assert_eq!(
        eval(
            "let checks = [
                () => { class C { constructor() { C = 42; } }; new C(); },
                () => { class C { m() { C = 42; } }; new C().m(); },
                () => { class C { get x() { C = 42; } }; new C().x; },
                () => { class C { set x(v) { C = 42; } }; new C().x = 1; },
                () => { class C { x = (C = 42); }; new C(); },
                () => { class C { static { C = 42; } }; }
             ];
             checks.every((fn) => {
                try { fn(); return false; }
                catch (e) { return e instanceof TypeError; }
             });",
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn class_inner_name_binding_can_be_shadowed_by_parameters() {
    assert_eq!(
        eval("class C { m(C) { C = 42; return C; } } new C().m(1);"),
        Ok(Value::number(42.0))
    );
}

#[test]
fn class_inner_name_binding_shadows_outer_binding_inside_members() {
    assert_eq!(
        eval(
            "var setOuter = function() { C = null; }; \
             class C { self() { return C; } } \
             let cls = C; \
             setOuter(); \
             [C === null, cls.prototype.self() === cls].join(':');"
        ),
        Ok(Value::string("true:true".to_owned().into()))
    );
}

#[test]
fn class_declaration_is_block_scoped() {
    assert_eq!(
        eval("{ class C {} } typeof C;"),
        Ok(Value::string("undefined".to_owned().into()))
    );
}

#[test]
fn class_declaration_is_not_hoisted_like_var() {
    // Class declarations create lexical bindings, not var-style hoisted ones,
    // so referencing the class before its declaration is a ReferenceError.
    assert_eq!(
        eval(
            "try { let probe = C; 'no throw'; class C {} } catch (e) { e instanceof ReferenceError ? 'ReferenceError' : 'other'; }"
        ),
        Ok(Value::string("ReferenceError".to_owned().into()))
    );
}

#[test]
fn class_body_is_strict_mode_code() {
    // Assigning to an undeclared name inside a method throws in strict mode.
    assert_eq!(
        eval(
            "class C { m() { undeclaredStrict = 1; } } try { new C().m(); 'no throw'; } catch (e) { e instanceof ReferenceError ? 'ReferenceError' : 'other'; }"
        ),
        Ok(Value::string("ReferenceError".to_owned().into()))
    );
}

#[test]
fn method_closes_over_enclosing_scope() {
    assert_eq!(
        eval("let base = 100; class C { m() { return base + 1; } } new C().m();"),
        Ok(Value::number(101.0))
    );
}

#[test]
fn static_method_installs_on_constructor() {
    assert_eq!(
        eval("class C { static make() { return 7; } } C.make();"),
        Ok(Value::number(7.0))
    );
}

#[test]
fn static_method_is_not_on_prototype() {
    assert_eq!(
        eval("class C { static m() {} } typeof C.prototype.m;"),
        Ok(Value::string("undefined".to_owned().into()))
    );
}

#[test]
fn static_method_descriptor_is_non_enumerable_writable_configurable() {
    assert_eq!(
        eval(
            "class C { static m() {} } let d = Object.getOwnPropertyDescriptor(C, 'm'); [d.writable, d.enumerable, d.configurable].join(',');"
        ),
        Ok(Value::string("true,false,true".to_owned().into()))
    );
}

#[test]
fn static_accessor_roundtrips() {
    assert_eq!(
        eval(
            "class C { static get c() { return C._c; } static set c(v) { C._c = v; } } C.c = 11; C.c;"
        ),
        Ok(Value::number(11.0))
    );
}

#[test]
fn instance_getter_reads_state() {
    assert_eq!(
        eval("class C { constructor() { this._v = 4; } get v() { return this._v; } } new C().v;"),
        Ok(Value::number(4.0))
    );
}

#[test]
fn instance_getter_preserves_receiver_writes_and_abrupt_completion() {
    assert_eq!(
        eval(
            "class C { \
               get value() { this.hits = (this.hits || 0) + 1; return this.hits; } \
               get failure() { throw this.value; } \
             } \
             let c = new C(); \
             let first = c.value; \
             let thrown; \
             try { c.failure; } catch (value) { thrown = value; } \
             first + ':' + thrown + ':' + c.hits;"
        ),
        Ok(Value::string("1:2:2".to_owned().into()))
    );
}

#[test]
fn instance_setter_writes_state() {
    assert_eq!(
        eval(
            "class C { set v(x) { this._v = x * 2; } get v() { return this._v; } } let c = new C(); c.v = 5; c.v;"
        ),
        Ok(Value::number(10.0))
    );
}

#[test]
fn getter_and_setter_merge_into_one_accessor() {
    assert_eq!(
        eval(
            "class C { get x() { return this._x; } set x(v) { this._x = v; } } let d = Object.getOwnPropertyDescriptor(C.prototype, 'x'); [typeof d.get, typeof d.set].join(',');"
        ),
        Ok(Value::string("function,function".to_owned().into()))
    );
}

#[test]
fn class_accessors_observe_reassigned_outer_lexicals() {
    assert_eq!(
        eval(
            "let log = []; \
             class C { \
               get value() { log.push('get'); return 1; } \
               get factory() { log.push('factory'); return function() { log.push('call'); }; } \
             } \
             log = []; \
             let c = new C(); \
             c.value; \
             c.factory(); \
             log.join('|');"
        ),
        Ok(Value::string("get|factory|call".to_owned().into()))
    );
}

#[test]
fn accessor_descriptor_is_non_enumerable_configurable() {
    assert_eq!(
        eval(
            "class C { get x() {} } let d = Object.getOwnPropertyDescriptor(C.prototype, 'x'); [d.enumerable, d.configurable].join(',');"
        ),
        Ok(Value::string("false,true".to_owned().into()))
    );
}

#[test]
fn accessor_is_not_own_enumerable_key() {
    assert_eq!(
        eval("class C { get x() {} } Object.keys(C.prototype).length;"),
        Ok(Value::number(0.0))
    );
}

#[test]
fn computed_method_name_resolves_at_definition() {
    assert_eq!(
        eval("let k = 'foo'; class C { [k]() { return 9; } } new C().foo();"),
        Ok(Value::number(9.0))
    );
}

#[test]
fn static_computed_method_name() {
    assert_eq!(
        eval("let k = 'm'; class C { static [k]() { return 5; } } C.m();"),
        Ok(Value::number(5.0))
    );
}

#[test]
fn computed_keys_evaluate_in_source_order() {
    assert_eq!(
        eval(
            "let log = []; function k(n) { log.push(n); return 'm' + n; } class C { [k(1)]() {} [k(2)]() {} } log.join(',');"
        ),
        Ok(Value::string("1,2".to_owned().into()))
    );
}

#[test]
fn computed_class_keys_yield_in_enclosing_generator() {
    assert_eq!(
        eval(
            "function* g() { \
               class C { \
                 [yield 'method']() { return 'method'; } \
                 static [yield 'static']() { return 'static'; } \
               } \
               return C; \
             } \
             let iter = g(); \
             let first = iter.next(); \
             let second = iter.next('m'); \
             let third = iter.next('s'); \
             [first.value, second.value, third.value.prototype.m(), third.value.s()].join(':');"
        ),
        Ok(Value::string(
            "method:static:method:static".to_owned().into()
        ))
    );
}

#[test]
fn symbol_computed_method_name() {
    assert_eq!(
        eval("let s = Symbol('s'); class C { [s]() { return 42; } } new C()[s]();"),
        Ok(Value::number(42.0))
    );
}

#[test]
fn static_get_set_are_valid_method_names() {
    assert_eq!(
        eval(
            "class C { static() { return 1; } get() { return 2; } set() { return 3; } } let c = new C(); [c.static(), c.get(), c.set()].join(',');"
        ),
        Ok(Value::string("1,2,3".to_owned().into()))
    );
}

#[test]
fn static_keyword_as_static_method() {
    assert_eq!(
        eval("class C { static static() { return 8; } } C.static();"),
        Ok(Value::number(8.0))
    );
}

#[test]
fn subclass_instance_is_instanceof_both() {
    assert_eq!(
        eval(
            "class A {} class B extends A {} let b = new B(); [b instanceof B, b instanceof A].join(',');"
        ),
        Ok(Value::string("true,true".to_owned().into()))
    );
}

#[test]
fn subclass_prototype_chain_links_to_parent() {
    assert_eq!(
        eval("class A {} class B extends A {} Object.getPrototypeOf(B.prototype) === A.prototype;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn subclass_inherits_parent_method() {
    assert_eq!(
        eval("class A { hi() { return 'a'; } } class B extends A {} new B().hi();"),
        Ok(Value::string("a".to_owned().into()))
    );
}

#[test]
fn override_delegates_to_super_method() {
    assert_eq!(
        eval(
            "class A { who() { return 'A'; } } class B extends A { who() { return super.who() + 'B'; } } new B().who();"
        ),
        Ok(Value::string("AB".to_owned().into()))
    );
}

#[test]
fn method_shared_upvalue_updates_loop_scoped_binding() {
    assert_eq!(
        eval(
            "let called = 0; class C { m() { called += 1; } } for (const value of [0]) { called = 0; new C().m(); } called;"
        ),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let called = 0; class C { m() { called += 1; } } for (const [value] of [[0]]) { called = 0; new C().m(); } called;"
        ),
        Ok(Value::number(1.0))
    );
}

#[test]
fn class_accessor_returned_closure_writes_outer_binding() {
    assert_eq!(
        eval(
            "let calls = 0; class C { get next() { return function() { calls += 1; return calls; }; } } let next = new C().next; let first = next(); let second = next(); calls + ':' + first + ':' + second;"
        ),
        Ok(Value::string("2:1:2".to_owned().into()))
    );
}

#[test]
fn super_call_binds_this_and_forwards_arguments() {
    assert_eq!(
        eval(
            "class A { constructor(x) { this.x = x; } } class B extends A { constructor(x) { super(x * 2); this.y = x; } } let b = new B(5); [b.x, b.y].join(',');"
        ),
        Ok(Value::string("10,5".to_owned().into()))
    );
}

#[test]
fn default_derived_constructor_forwards_arguments() {
    assert_eq!(
        eval(
            "class A { constructor(a, b) { this.sum = a + b; } } class B extends A {} new B(2, 5).sum;"
        ),
        Ok(Value::number(7.0))
    );
}

#[test]
fn super_property_read_uses_parent_prototype() {
    assert_eq!(
        eval(
            "class A { val() { return 1; } } class B extends A { val() { return 2; } use() { return super.val() + this.val(); } } new B().use();"
        ),
        Ok(Value::number(3.0))
    );
}

#[test]
fn super_computed_property_read() {
    assert_eq!(
        eval(
            "class A { m() { return 7; } } class B extends A { go() { let k = 'm'; return super[k](); } } new B().go();"
        ),
        Ok(Value::number(7.0))
    );
}

#[test]
fn super_accessor_delegates_to_parent_getter() {
    assert_eq!(
        eval(
            "class A { get v() { return 10; } } class B extends A { get v() { return super.v + 5; } } new B().v;"
        ),
        Ok(Value::number(15.0))
    );
}

#[test]
fn super_in_static_method_calls_parent_static() {
    assert_eq!(
        eval(
            "class A { static who() { return 'A'; } } class B extends A { static who() { return super.who() + 'B'; } } B.who();"
        ),
        Ok(Value::string("AB".to_owned().into()))
    );
}

#[test]
fn super_property_in_async_method_default_parameter() {
    let value = eval(
        "let log = []; \
         class A { async method() { return 'sup'; } } \
         class B extends A { \
           async method(x = super.method()) { log.push(await x); } \
         } \
         new B().method().then(() => log.push('done')); \
         log;",
    )
    .expect("async class method should evaluate");
    let crate::ValueOwned::Array(array) = value.into_owned() else {
        panic!("expected log array");
    };
    assert_eq!(
        array.to_vec(),
        vec![
            Value::string("sup".to_owned().into()),
            Value::string("done".to_owned().into())
        ]
    );
}

#[test]
fn class_method_default_parameters_use_parameter_tdz() {
    assert_eq!(
        eval(
            "let calls = 0; class C { method(x = x) { calls = calls + 1; } } \
             let name; try { C.prototype.method(); } catch (error) { name = error.name; } \
             name + ':' + calls;"
        ),
        Ok(Value::string("ReferenceError:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; class C { method(x = y, y) { calls = calls + 1; } } \
             let name; try { C.prototype.method(); } catch (error) { name = error.name; } \
             name + ':' + calls;"
        ),
        Ok(Value::string("ReferenceError:0".to_owned().into()))
    );
}

#[test]
fn class_method_default_parameter_closure_does_not_capture_body_var_environment() {
    assert_eq!(
        eval(
            "var x = 'outside'; var probeParams, probeBody; \
             class C { \
               m(_ = probeParams = function() { return x; }) { \
                 var x = 'inside'; \
                 probeBody = function() { return x; }; \
               } \
             } \
             C.prototype.m(); \
             probeParams() + ':' + probeBody();"
        ),
        Ok(Value::string("outside:inside".to_owned().into()))
    );
    assert_eq!(
        eval_classified_with_resolver(
            "var x = 'outside'; var probeParams, probeBody; \
             class C { \
               m(_ = probeParams = function() { return x; }) { \
                 var x = 'inside'; \
                 probeBody = function() { return x; }; \
               } \
             } \
             C.prototype.m(); \
             probeParams() + ':' + probeBody();",
            "<test>",
            Box::new(MapResolver::new()),
        ),
        Ok(Value::string("outside:inside".to_owned().into()))
    );
}

#[test]
fn class_heritage_expression_functions_are_strict() {
    assert_eq!(
        eval(
            "var D = class extends function() { arguments.callee; } {}; \
             let name; \
             try { new D(); } catch (error) { name = error.name; } \
             name;"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
}

#[test]
fn named_class_expression_heritage_uses_inner_tdz_binding() {
    let result = eval("var x = (class x extends x {});");
    assert!(
        matches!(&result, Err(error) if error.message.contains("ReferenceError")),
        "expected ReferenceError, got {result:?}"
    );
}

#[test]
fn class_declaration_heritage_uses_inner_tdz_binding() {
    let result = eval("class C extends C {}");
    assert!(
        matches!(&result, Err(error) if error.message.contains("ReferenceError")),
        "expected ReferenceError, got {result:?}"
    );
}

#[test]
fn class_declaration_heritage_closures_capture_inner_name_binding() {
    assert_eq!(
        eval(
            "var setBefore = function() { C = null; }; \
             var probeBefore = function() { return C; }; \
             var probeHeritage, setHeritage; \
             class C extends ( \
               probeHeritage = function() { return C; }, \
               setHeritage = function() { C = null; } \
             ) {} \
             var cls = probeBefore(); \
             setBefore(); \
             var threw = false; \
             try { setHeritage(); } catch (error) { threw = error instanceof TypeError; } \
             [probeBefore() === null, probeHeritage() === cls, threw].join(':');"
        ),
        Ok(Value::string("true:true:true".to_owned().into()))
    );
}

#[test]
fn named_class_expression_inner_binding_is_visible_to_methods() {
    assert_eq!(
        eval("let C = class Inner { static self() { return Inner; } }; C.self() === C;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn subclass_inherits_static_method() {
    assert_eq!(
        eval("class A { static who() { return 'A'; } } class B extends A {} B.who();"),
        Ok(Value::string("A".to_owned().into()))
    );
}

#[test]
fn subclass_constructor_prototype_is_superclass() {
    // Static inheritance uses real [[Prototype]] identity, not a snapshot.
    assert_eq!(
        eval("class A {} class B extends A {} Object.getPrototypeOf(B) === A;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("class A {} class B extends A {} A.isPrototypeOf(B);"),
        Ok(Value::boolean(true))
    );
    // A base class constructor's [[Prototype]] remains %Function.prototype%.
    assert_eq!(
        eval("class A {} Object.getPrototypeOf(A) === Function.prototype;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn subclass_constructor_restricted_function_properties_throw_on_write() {
    assert_eq!(
        eval(
            "class A {} class B extends A {} \
             let caller = false; let args = false; \
             try { B.caller = 1; } catch (error) { caller = error instanceof TypeError; } \
             try { B.arguments = 1; } catch (error) { args = error instanceof TypeError; } \
             [B.hasOwnProperty('caller'), B.hasOwnProperty('arguments'), caller, args].join(':');"
        ),
        Ok(Value::string("false:false:true:true".to_owned().into()))
    );
}

#[test]
fn subclass_static_inheritance_is_live() {
    // A static member added to the parent after subclassing is visible, proving
    // the link is by reference rather than a definition-time copy.
    assert_eq!(
        eval("class A {} class B extends A {} A.added = 9; B.added;"),
        Ok(Value::number(9.0))
    );
}

#[test]
fn subclass_inherits_static_field() {
    assert_eq!(
        eval("class A { static x = 99; } class B extends A {} B.x;"),
        Ok(Value::number(99.0))
    );
}

#[test]
fn static_super_resolves_through_function_prototype() {
    assert_eq!(
        eval(
            "class A { static who() { return 'super'; } } class B extends A { static who() { return 'sub-' + super.who(); } } B.who();"
        ),
        Ok(Value::string("sub-super".to_owned().into()))
    );
}

#[test]
fn this_before_super_is_reference_error() {
    let result =
        eval("class A {} class B extends A { constructor() { this.x = 1; super(); } } new B();");
    assert!(
        matches!(&result, Err(error) if error.message.contains("ReferenceError")),
        "expected ReferenceError, got {result:?}"
    );
}

#[test]
fn super_called_twice_is_reference_error() {
    let result =
        eval("class A {} class B extends A { constructor() { super(); super(); } } new B();");
    assert!(
        matches!(&result, Err(error) if error.message.contains("ReferenceError")),
        "expected ReferenceError, got {result:?}"
    );
}

#[test]
fn extends_non_constructor_is_type_error() {
    let result = eval("try { new (class extends 5 {})(); 'no-throw'; } catch (e) { '' + e; }");
    assert!(
        matches!((result).as_ref().map(|v| v.view()), Ok(crate::ValueView::String(message)) if message.to_utf8_lossy().contains("TypeError")),
        "expected caught TypeError, got {result:?}"
    );
}

#[test]
fn extends_null_keeps_constructor_callable_and_null_prototype() {
    assert_eq!(
        eval("class C extends null {} typeof C;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(
        eval("class C extends null {} Object.getPrototypeOf(C.prototype) === null;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn superclass_html_dda_prototype_is_an_object_for_heritage() {
    assert_eq!(
        crate::eval_test262(
            "function Superclass() {} \
             Superclass.prototype = __quickjsRustIsHTMLDDA; \
             class C extends Superclass {} \
             let c = new C(); \
             (c instanceof C) + ':' + (c instanceof Superclass);"
        ),
        Ok(Value::string("true:true".to_owned().into()))
    );
}

#[test]
fn new_target_propagates_through_super_for_prototype() {
    // A subclass instance built via `new B` has `B.prototype` on its chain
    // even though only the base class constructor allocates `this`.
    assert_eq!(
        eval(
            "class A { constructor() {} } class B extends A {} Object.getPrototypeOf(new B()) === B.prototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn derived_methods_are_not_constructable() {
    let result = eval("class A {} class B extends A { m() {} } new (new B().m)();");
    assert!(result.is_err(), "class methods must not be constructable");
}

#[test]
fn class_method_name_does_not_create_inner_binding() {
    assert_eq!(
        eval(
            "var method = 0; class C { method() { method = 1; return method; } } let result = new C().method(); method + ':' + result + ':' + new C().method.name;"
        ),
        Ok(Value::string("1:1:method".to_owned().into()))
    );
}

#[test]
fn private_class_method_name_does_not_create_inner_binding() {
    assert_eq!(
        eval(
            "var method = 0; class C { #method() { method = 1; return method; } call() { return this.#method(); } } let result = new C().call(); method + ':' + result;"
        ),
        Ok(Value::string("1:1".to_owned().into()))
    );
}

#[test]
fn class_methods_capture_live_outer_lexical_cell() {
    assert_eq!(
        eval(
            "let called = 0; class C { m() { called += 1; } } called = 0; new C().m(); called = 0; new C().m(); called;"
        ),
        Ok(Value::number(1.0))
    );
}

#[test]
fn fresh_class_constructor_inherits_live_static_properties_and_rejects_later_cycles() {
    assert_eq!(
        eval(include_str!(
            "../../../../tests/fixtures/compare-qjs/class-constructor-fresh-prototype.js"
        )),
        Ok(Value::string("7:true:true:true".into()))
    );
}
