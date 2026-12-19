//! Function ownership and representation discriminators.
use std::{mem, rc::Rc};

use super::{Function, FunctionData};
use crate::{NativeFunction, Value, eval};

#[test]
fn captures_beyond_the_inline_mask_keep_their_cell_routes() {
    for count in [128, 129, 130] {
        let names: Vec<_> = (0..count).map(|index| format!("x{index}")).collect();
        let declarations: String = names
            .iter()
            .enumerate()
            .map(|(index, name)| format!("let {name}={index};"))
            .collect();
        let source = format!(
            "(function(){{{declarations}return function(){{return {};}};}})()();",
            names.join("+")
        );
        assert_eq!(
            eval(&source),
            Ok(Value::number(f64::from(count * (count - 1) / 2))),
            "{count} captured cells"
        );
    }
}

#[test]
fn cloning_function_reuses_the_backing_allocation() {
    let domain = crate::property::atom::AtomDomain::new();
    let function = Function::new_native_in_domain(
        Some("shared"),
        0,
        NativeFunction::UninitializedLexical,
        false,
        &domain,
    );
    let cloned = function.clone();

    assert!(function.ptr_eq(&cloned));
    assert!(function.ptr_eq(&cloned));
    assert_eq!(
        mem::size_of::<Function>(),
        mem::size_of::<Rc<FunctionData>>()
    );
    assert!(function.auxiliary.cold.borrow().is_none());
}

#[test]
fn ordinary_function_header_keeps_cold_identity_state_out_of_line() {
    let auxiliary_size = mem::size_of::<super::FunctionAuxiliaryState>();
    let function_data_size = mem::size_of::<FunctionData>();
    eprintln!("S2 sizes: FunctionData={function_data_size} auxiliary={auxiliary_size}");
    assert_eq!(
        mem::size_of::<Option<Rc<crate::function::NativeCaptures>>>(),
        mem::size_of::<Rc<()>>(),
        "optional native payload must remain pointer-sized"
    );
    assert_eq!(
        mem::size_of::<crate::function::ModuleImports>(),
        mem::size_of::<Rc<()>>(),
        "shared module imports must remain pointer-sized"
    );
    assert!(
        mem::size_of::<std::cell::RefCell<crate::value::layout::NamedStorage>>() <= 32,
        "lazy function property header must stay within 32 bytes"
    );
    assert!(
        auxiliary_size <= 48,
        "function auxiliary header grew to {auxiliary_size} bytes"
    );
    assert!(
        function_data_size <= 304,
        "function object grew to {function_data_size} bytes"
    );
}

#[test]
fn user_functions_and_plain_natives_keep_capture_payloads_unallocated() {
    let domain = crate::property::atom::AtomDomain::new();
    let value = eval("function make() { return function value() {}; } make();")
        .expect("function expression should evaluate");
    let Some(function) = value.as_function() else {
        panic!("expected function value");
    };
    assert!(function.native_captures.is_none());
    assert!(function.named.borrow().store().is_none());

    let mut native = Function::new_native_in_domain(
        Some("capturing"),
        0,
        NativeFunction::PromisePrototypeFinallyValueThunk,
        false,
        &domain,
    );
    assert!(native.native_captures.is_none());
    assert!(native.property_domain().ptr_eq(&domain));
    native.set_native_captures(crate::function::NativeCaptures::PromiseFinallyValue(
        Value::number(1.0),
    ));
    assert!(matches!(
        native.native_captures(),
        crate::function::NativeCaptures::PromiseFinallyValue(v) if *v == Value::number(1.0)
    ));
    native.define_property(
        "explicit".to_owned(),
        crate::Property::enumerable(Value::number(2.0)),
    );
    assert!(native.named.borrow().store().is_some());
}

#[test]
fn cloned_function_handles_keep_identity_state_and_source_shared() {
    let domain = crate::property::atom::AtomDomain::new();
    let function = Function::new_native_in_domain(
        Some("shared"),
        0,
        NativeFunction::UninitializedLexical,
        false,
        &domain,
    );
    let cloned = function.clone();
    cloned.define_property(
        "shared".to_owned(),
        crate::Property::enumerable(Value::number(1.0)),
    );
    assert!(function.ptr_eq(&cloned));
    assert!(function.ptr_eq(&cloned));
    assert_eq!(
        function
            .own_property("shared")
            .map(|property| property.value),
        Some(Value::number(1.0))
    );

    let crate::ValueOwned::Function(function) = (eval("(function shared() {})")
        .expect("function expression with retained source should evaluate"))
    .into_owned() else {
        panic!("expected function value");
    };
    let cloned = function.clone();
    assert!(function.ptr_eq(&cloned));
    assert_eq!(
        cloned.source_text().as_ref().and_then(|s| s.as_ascii()),
        Some("function shared() {}")
    );
}

#[test]
fn default_name_and_length_stay_implicit_until_descriptor_mutation() {
    let domain = crate::property::atom::AtomDomain::new();
    let function = Function::new_native_in_domain(
        Some("shared"),
        2,
        NativeFunction::UninitializedLexical,
        false,
        &domain,
    );

    assert!(function.named.borrow().store().is_none());
    assert_eq!(
        function
            .own_property("length")
            .map(|property| property.value),
        Some(Value::number(2.0))
    );
    assert_eq!(
        function.own_property("name").map(|property| property.value),
        Some(Value::string("shared".to_owned().into()))
    );
    assert_eq!(function.own_property_names(), ["length", "name"]);

    function.define_property(
        "name".to_owned(),
        crate::Property::data(
            Value::string("renamed".to_owned().into()),
            false,
            false,
            true,
        ),
    );
    assert_eq!(function.with_named(|s| s.unwrap().len()), 2);
    assert_eq!(function.own_property_names(), ["length", "name"]);
}

#[test]
fn deleting_and_redefining_an_implicit_default_moves_it_to_the_end() {
    assert_eq!(
        eval(
            "var f = function value(a) {}; delete f.name; Object.defineProperty(f, 'name', { value: 'again', configurable: true }); Object.getOwnPropertyNames(f).join('|');"
        ),
        Ok(Value::string("length|prototype|name".to_owned().into()))
    );
}

#[test]
fn install_time_override_and_implicit_default_are_one_property_slot() {
    let domain = crate::property::atom::AtomDomain::new();
    let function = Function::new_native_in_domain(
        Some("initial"),
        0,
        NativeFunction::UninitializedLexical,
        false,
        &domain,
    );
    function.define_property(
        "name".to_owned(),
        crate::Property::data(
            Value::string("installed".to_owned().into()),
            false,
            false,
            true,
        ),
    );

    assert_eq!(
        function.own_property("name").map(|property| property.value),
        Some(Value::string("installed".to_owned().into()))
    );
    assert_eq!(
        function
            .own_property_names()
            .into_iter()
            .filter(|key| key == "name")
            .count(),
        1
    );
    assert!(function.delete_own_property("name"));
    assert!(function.own_property("name").is_none());
}

#[test]
fn compiled_function_materializes_default_prototype_on_observation() {
    assert_eq!(
        eval(
            "var f = function (value) { return value; }; f.prototype.constructor === f && Object.getOwnPropertyNames(f).includes('prototype') && !delete f.prototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn compiled_function_keeps_default_prototype_order_implicit_until_observation() {
    let function = eval("function make() { return function value() {}; } make();")
        .expect("function expression should evaluate");
    let Some(function) = function.as_function() else {
        panic!("expected function value");
    };

    assert!(function.auxiliary.lazy_default_prototype.get());
    assert!(function.property_order().is_empty());
    assert_eq!(
        function.own_property_names(),
        ["length", "name", "prototype"]
    );
    assert_eq!(function.property_order(), ["length", "name", "prototype"]);
}

#[test]
fn later_properties_follow_an_unobserved_default_prototype_slot() {
    assert_eq!(
        eval(
            "var f = function value() {}; f.assigned = 1; Object.defineProperty(f, 'defined', { value: 2, configurable: true }); Object.getOwnPropertyNames(f).join('|');"
        ),
        Ok(Value::string(
            "length|name|prototype|assigned|defined".to_owned().into()
        ))
    );
}

#[test]
fn native_function_retains_its_explicit_domain_without_a_dummy_prototype() {
    let domain = crate::property::atom::AtomDomain::new();
    let weak = domain.downgrade();
    let function = Function::new_native_in_domain(
        Some("owner"),
        0,
        NativeFunction::UninitializedLexical,
        false,
        &domain,
    );
    assert!(function.property_domain().ptr_eq(&domain));
    assert!(function.own_property("prototype").is_none());
    drop(domain);
    assert!(weak.is_live());
    drop(function);
    assert!(!weak.is_live());
}

#[test]
fn native_captures_allocate_only_for_payload_and_preserve_domain_lifetime() {
    let domain = crate::property::atom::AtomDomain::new();
    let weak = domain.downgrade();
    let mut first =
        Function::new_native_in_domain(Some("a"), 0, NativeFunction::MathAbs, false, &domain);
    let second =
        Function::new_native_in_domain(Some("b"), 0, NativeFunction::MathAbs, false, &domain);
    assert!(first.native_captures.is_none());
    assert!(second.native_captures.is_none());
    first.set_native_captures(crate::function::NativeCaptures::PromiseFinallyValue(
        Value::number(1.0),
    ));
    assert!(matches!(
        first.native_captures(),
        crate::function::NativeCaptures::PromiseFinallyValue(v) if *v == Value::number(1.0)
    ));
    assert!(second.native_captures.is_none());
    let third = Function::new_native_in_domain(None, 0, NativeFunction::MathAbs, false, &domain);
    assert!(third.native_captures.is_none());
    drop(domain);
    drop(first);
    drop(second);
    drop(third);
    assert!(
        !weak.is_live(),
        "the domain's empty-context attachment must remain weak"
    );
}

#[test]
fn unrelated_probes_leave_function_defaults_and_lazy_prototype_implicit() {
    let crate::ValueOwned::Function(function) =
        (eval("(function untouched(a) {})").unwrap()).into_owned()
    else {
        panic!()
    };
    assert!(function.named.borrow().store().is_none());
    assert!(function.auxiliary.lazy_default_prototype.get());
    let version = function.named_version();
    for _ in 0..1000 {
        let target = crate::value::named::NamedTarget::Function(&function);
        assert_eq!(
            target.probe_js(&crate::JsString::from("call"), None),
            crate::value::named::Probe::Missing
        );
        assert_eq!(
            target.probe_js(&crate::JsString::from("absent"), None),
            crate::value::named::Probe::Missing
        );
    }
    assert!(function.named.borrow().store().is_none());
    assert!(function.auxiliary.lazy_default_prototype.get());
    assert_eq!(function.named_version(), version);
}

#[cfg(feature = "perf-counters")]
#[test]
fn pure_function_descriptor_walks_construct_no_execution_context() {
    let crate::ValueOwned::Function(function) =
        (crate::eval("(function retained() {})").unwrap()).into_owned()
    else {
        panic!("ordinary function");
    };
    crate::reset_counters();
    assert!(
        function
            .chain_property_js(&crate::JsString::from("call"))
            .is_some()
    );
    assert!(
        function
            .chain_property_js(&crate::JsString::from("prototype"))
            .is_some()
    );
    assert!(
        function
            .chain_property_js(&crate::JsString::from("notPresent"))
            .is_none()
    );
    let counts = crate::counters().unwrap();
    assert_eq!(counts.call_env_constructions, 0);
    assert_eq!(counts.call_env_clones, 0);
}

#[cfg(feature = "perf-counters")]
#[test]
fn native_payload_counter_counts_allocations_without_empty_capture_state() {
    let domain = crate::property::atom::AtomDomain::new();
    crate::reset_counters();
    let mut thunk = Function::new_native_in_domain(
        None,
        0,
        NativeFunction::PromisePrototypeFinallyValueThunk,
        false,
        &domain,
    );
    assert_eq!(
        crate::counters()
            .unwrap()
            .native_capture_payload_allocations,
        0
    );
    thunk.set_native_captures(crate::function::NativeCaptures::PromiseFinallyValue(
        Value::number(8.0),
    ));
    assert_eq!(
        crate::counters()
            .unwrap()
            .native_capture_payload_allocations,
        1
    );
    assert_eq!(
        crate::promise::native_promise_finally_value_thunk(&thunk),
        Ok(Value::number(8.0))
    );
}

#[test]
fn function_cycle_check_walks_a_hundred_thousand_object_edges_without_recursion() {
    use crate::{ObjectRef, Prototype};
    use std::collections::HashMap;
    let domain = crate::property::atom::AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let mut head = ObjectRef::new(HashMap::new(), &domain);
    for _ in 0..100_000 {
        head = ObjectRef::with_prototype(HashMap::new(), Some(head), &domain);
    }
    let f = Function::new_native_in_domain(Some("f"), 0, NativeFunction::MathAbs, false, &domain);
    assert!(
        f.set_internal_prototype_slot(Some(Prototype::Object(head)))
            .is_ok()
    );
    assert!(
        f.set_internal_prototype_slot(Some(Prototype::Function(f.clone())))
            .is_err()
    );
    f.set_internal_prototype_slot(None).unwrap();
}

#[test]
fn function_cycle_check_rejects_a_target_reached_through_object_edges() {
    use crate::{ObjectRef, Prototype};
    use std::collections::HashMap;
    let domain = crate::property::atom::AtomDomain::new();
    let f = Function::new_native_in_domain(Some("f"), 0, NativeFunction::MathAbs, false, &domain);
    let mut object = ObjectRef::new(HashMap::new(), &domain);
    object
        .set_prototype_slot(Some(Prototype::Function(f.clone())))
        .unwrap();
    for _ in 0..1000 {
        object = ObjectRef::with_prototype(HashMap::new(), Some(object), &domain);
    }
    assert!(
        f.set_internal_prototype_slot(Some(Prototype::Object(object)))
            .is_err()
    );
}
