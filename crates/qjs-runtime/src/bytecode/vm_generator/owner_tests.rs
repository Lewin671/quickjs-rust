//! Suspendable ownership identity, attach/detach, and retirement checks.
use super::*;
use crate::bytecode::frame_bank::PREFIX;

fn cold_address_of_record(suspended: &SuspendedActivation) -> usize {
    suspended.0.storage.frames[0]
        .cold
        .as_deref()
        .expect("suspended record owns ColdFrame") as *const super::super::vm::ColdFrame
        as usize
}

fn frame_address(generator: &ObjectRef) -> usize {
    let state = generator.generator_state().borrow();
    let Some(GeneratorState::SuspendedStart(suspended) | GeneratorState::SuspendedYield(suspended)) =
        state.as_ref()
    else {
        panic!("suspended owning record");
    };
    cold_address_of_record(suspended)
}

#[test]
fn resumes_the_same_box_from_prologue_through_multiple_yields() {
    let crate::ValueOwned::Object(generator) =
        (crate::eval("function* g(){yield 1; yield 2;} g()").unwrap()).into_owned()
    else {
        panic!("generator")
    };
    let address = frame_address(&generator);
    assert!(matches!(
        generator.generator_state().borrow().as_ref(),
        Some(GeneratorState::SuspendedStart(_))
    ));
    let mut root = crate::context::HostRoot::script();
    for n in [1.0, 2.0] {
        let result = resume_generator(
            &generator,
            Resume::Next(Value::undefined()),
            &mut root.context(),
        )
        .unwrap();
        assert!(matches!(result, GeneratorOutcome::Yield(v) if v.as_number() == Some(n)));
        assert_eq!(frame_address(&generator), address);
    }
}

fn prepared() -> (
    crate::context::RuntimeServices,
    SuspendedActivation,
    Rc<Bytecode>,
) {
    let code = Rc::new(crate::compile_script(&qjs_parser::parse_script("1").unwrap()).unwrap());
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let record = prepare_suspended_start(
        code.clone(),
        activation,
        Vec::new(),
        Vec::new(),
        None,
        &mut runtime,
    );
    (runtime, record, code)
}

#[test]
fn every_suspension_kind_keeps_one_box_and_one_code_handle() {
    let (mut runtime, mut owner, code) = prepared();
    let address = cold_address_of_record(&owner);
    {
        let (mut vm, slot) = owner.attach(&mut runtime);
        vm.cold_mut().pending_abrupt = Some(super::super::vm_try::PendingAbrupt::Return(
            Value::number(42.0),
        ));
        vm.begin_finally(100);
        owner = vm.detach_into_record(Some(slot), SuspensionKind::Ordinary);
    }
    for (completion, kind) in [
        (
            Completion::Yield(Value::undefined()),
            SuspensionKind::Ordinary,
        ),
        (
            Completion::Await(Value::undefined()),
            SuspensionKind::Ordinary,
        ),
        (
            Completion::YieldDelegate(Value::undefined()),
            SuspensionKind::DelegateYield,
        ),
        (
            Completion::YieldDelegateAwait(Value::undefined()),
            SuspensionKind::DelegateAwait,
        ),
        (
            Completion::YieldDelegateAwaitReturn(Value::undefined()),
            SuspensionKind::DelegateAwaitReturn,
        ),
        (
            Completion::YieldDelegateAwaitReturnValue(Value::undefined()),
            SuspensionKind::DelegateAwaitReturnValue,
        ),
        (
            Completion::YieldDelegateAsync(Value::undefined()),
            SuspensionKind::DelegateYieldAsync,
        ),
    ] {
        let (mut vm, slot) = owner.attach(&mut runtime);
        let (GeneratorState::SuspendedYield(record), _) =
            drive(Ok(completion), &mut vm, slot).unwrap()
        else {
            panic!("suspended owner")
        };
        assert_eq!(cold_address_of_record(&record), address);
        assert_eq!(
            std::mem::discriminant(&record.0.suspension),
            std::mem::discriminant(&kind)
        );
        assert_eq!(
            record.0.storage.frames[0]
                .cold
                .as_deref()
                .unwrap()
                .finally_stack
                .last()
                .unwrap()
                .completion,
            Some(super::super::vm_try::PendingAbrupt::Return(Value::number(
                42.0
            )))
        );
        assert_eq!(
            Rc::strong_count(&code),
            2,
            "only the caller and frame own code"
        );
        owner = record;
    }
    let (GeneratorState::SuspendedYield(record), outcome) =
        run_from_yield(owner, Resume::Return(Value::number(9.0)), &mut runtime).unwrap()
    else {
        panic!("awaiting delegate return")
    };
    assert!(matches!(
        outcome,
        GeneratorOutcome::Await(v) if v.as_number() == Some(9.0)
    ));
    assert!(matches!(
        record.0.suspension,
        SuspensionKind::DelegateYieldReturnAwait
    ));
    assert_eq!(cold_address_of_record(&record), address);
    assert_eq!(Rc::strong_count(&code), 2);
}

#[test]
fn dropping_unresumed_owner_releases_its_private_values() {
    let (_runtime, mut owner, _code) = prepared();
    let object = ObjectRef::new(
        Default::default(),
        owner.0.root_env.as_ref().unwrap().realm().atoms(),
    );
    let weak = object.downgrade();
    owner.0.storage.registers[PREFIX] = Value::object(object);
    assert!(weak.upgrade().is_some());
    drop(owner);
    assert!(weak.upgrade().is_none());
}

#[test]
fn abrupt_completion_before_start_drops_the_prepared_frame() {
    for resume in [
        Resume::Return(Value::number(3.0)),
        Resume::ReturnAlreadyAwaited(Value::number(3.0)),
        Resume::Throw(Value::number(3.0)),
    ] {
        let (_runtime, mut owner, _code) = prepared();
        let atoms = owner.0.root_env.as_ref().unwrap().realm().atoms();
        let generator = ObjectRef::new(Default::default(), atoms);
        let object = ObjectRef::new(Default::default(), atoms);
        let weak = object.downgrade();
        owner.0.storage.registers[PREFIX] = Value::object(object);
        *generator.generator_state().borrow_mut() = Some(GeneratorState::SuspendedStart(owner));
        let throwing = matches!(resume, Resume::Throw(_));
        let result = resume_generator(
            &generator,
            resume,
            &mut crate::context::HostRoot::script().context(),
        );
        assert_eq!(result.is_err(), throwing);
        assert!(weak.upgrade().is_none());
        assert!(matches!(
            generator.generator_state().borrow().as_ref(),
            Some(GeneratorState::Completed)
        ));
    }
}

#[test]
fn segment_resume_clears_declines_without_losing_semantic_state() {
    let code = Rc::new(crate::compile_script(&qjs_parser::parse_script("1").unwrap()).unwrap());
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = Vm::with_frame_bytecode(
        code.into(),
        &mut runtime,
        activation,
        Vec::new(),
        Vec::new(),
        None,
        None,
    );
    vm.active.slow_flags = crate::bytecode::vm::SLOW_SCOPES;
    vm.cold_mut().pending_abrupt = Some(super::super::vm_try::PendingAbrupt::Return(
        Value::number(42.0),
    ));
    vm.begin_finally(100);
    let address = vm.cold().unwrap() as *const _ as usize;
    vm.reset_segment();
    assert_eq!(vm.active.slow_flags, 0);
    assert_eq!(
        vm.cold().unwrap().finally_stack.last().unwrap().completion,
        Some(super::super::vm_try::PendingAbrupt::Return(Value::number(
            42.0
        )))
    );
    assert_eq!(vm.cold().unwrap() as *const _ as usize, address);
}

#[test]
fn attach_detach_across_nested_sync_js_calls_preserves_owner_and_stack_depth() {
    let rt = crate::Runtime::new();
    let crate::ValueOwned::Object(generator) = (rt
        .main_realm()
        .eval(
            "function leaf(x) { return x * 3; }\
             function mid(y) { return leaf(y + 1) + leaf(y + 2); }\
             function* g(seed) {\
                 let a = mid(seed);\
                 let b = yield a;\
                 let c = mid(a + b);\
                 yield c;\
                 return leaf(c);\
             }\
             g(4);",
        )
        .unwrap())
    .into_owned() else {
        panic!("generator");
    };
    let address = frame_address(&generator);
    let mut root = crate::context::HostRoot::script();

    // First yield: mid(4) = leaf(5) + leaf(6) = 15 + 18 = 33
    let r1 = resume_generator(
        &generator,
        Resume::Next(Value::undefined()),
        &mut root.context(),
    )
    .unwrap();
    assert!(matches!(r1, GeneratorOutcome::Yield(v) if v.as_number() == Some(33.0)));
    assert_eq!(frame_address(&generator), address);
    {
        let state = generator.generator_state().borrow();
        let Some(GeneratorState::SuspendedYield(rec)) = state.as_ref() else {
            panic!("suspended");
        };
        assert_eq!(rec.0.storage.frames.len(), 1);
    }

    // Second yield: mid(33 + 2) = leaf(36) + leaf(37) = 108 + 111 = 219
    let r2 = resume_generator(
        &generator,
        Resume::Next(Value::number(2.0)),
        &mut root.context(),
    )
    .unwrap();
    assert!(matches!(r2, GeneratorOutcome::Yield(v) if v.as_number() == Some(219.0)));
    assert_eq!(frame_address(&generator), address);

    // Final return: leaf(219) = 657
    let r3 = resume_generator(
        &generator,
        Resume::Next(Value::undefined()),
        &mut root.context(),
    )
    .unwrap();
    assert!(matches!(r3, GeneratorOutcome::Return(v) if v.as_number() == Some(657.0)));
    assert!(matches!(
        generator.generator_state().borrow().as_ref(),
        Some(GeneratorState::Completed)
    ));
}

#[test]
fn injected_throw_and_return_during_suspension_run_finally_and_catch() {
    assert_eq!(
        crate::eval(
            "var log = [];\
             function* g1() {\
                 try { yield 1; } catch (e) { log.push('caught:' + e); yield 2; } finally { log.push('fin1'); }\
             }\
             var i1 = g1();\
             log.push(i1.next().value);\
             log.push(i1.throw('boom').value);\
             log.push(i1.return('done').value);\
             function* g2() {\
                 try { yield 'a'; } finally { log.push('fin2'); yield 'b'; }\
             }\
             var i2 = g2();\
             log.push(i2.next().value);\
             log.push(i2.return('r').value);\
             log.push(i2.next().value);\
             log.join('|');"
        )
        .unwrap(),
        Value::string("1|caught:boom|2|fin1|done|a|fin2|b|r".into())
    );
}

#[test]
fn abandoning_suspended_generator_releases_storage_without_running_finally() {
    let mut root = crate::context::HostRoot::script();
    let result = crate::eval(
        "(() => {\
             let finallyRan = false;\
             function* g() {\
                 let held = { tag: 'private' };\
                 try { yield held; } finally { finallyRan = true; }\
             }\
             let it = g();\
             let yielded = it.next().value;\
             return [it, yielded, () => finallyRan];\
         })();",
    )
    .unwrap();
    let crate::ValueOwned::Array(arr) = result.into_owned() else {
        panic!("array");
    };
    let gen_val = arr.direct_dense_index_value(0).unwrap();
    let yielded_val = arr.direct_dense_index_value(1).unwrap();
    let check_fn = arr.direct_dense_index_value(2).unwrap();
    let crate::ValueOwned::Object(held_obj) = yielded_val.into_owned() else {
        panic!("held object");
    };
    let weak = held_obj.downgrade();
    drop(held_obj);
    drop(arr);
    // Generator still holds `held` in its suspended FrameStorage registers.
    assert!(weak.upgrade().is_some());
    // Abandon generator without calling return()/next().
    drop(gen_val);
    assert!(
        weak.upgrade().is_none(),
        "abandoned generator must release private values"
    );
    let ran = crate::function::call_function(
        check_fn,
        Value::undefined(),
        Vec::new(),
        &mut root.context(),
        false,
    )
    .unwrap();
    assert_eq!(
        ran,
        Value::boolean(false),
        "abandonment must not execute finally"
    );
}
