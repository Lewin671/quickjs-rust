use super::*;
fn function() -> Function {
    let crate::ValueOwned::Function(f) =
        (crate::eval("(function(){'use strict';return 1;})").unwrap()).into_owned()
    else {
        panic!("function")
    };
    f
}
#[test]
fn only_never_exposed_activations_are_released() {
    // Semantic owners are never rebound. Clearing reusable storage releases
    // its owner while retained views keep the old receiver and identity.
    let f = function();
    let (mut runtime, _) = crate::context::HostRoot::new(f.creation_realm().clone()).into_parts();
    runtime
        .active_storage
        .push(
            Value::function(f.clone()),
            Value::number(1.0),
            None,
            4,
            0,
            0,
            0,
        )
        .unwrap();
    let view = {
        let mut context = Context {
            runtime: &mut runtime,
            activation: ActivationBorrow::Frame(0),
            native: None,
        };
        context.caller_mut().retain_continuation()
    };
    let identity = view.variable_identity();
    clear_written(
        &mut runtime.active_storage.registers[PREFIX..PREFIX + 4],
        std::slice::from_ref(&(0..4)),
        false,
    );
    runtime.active_storage.pop();
    runtime
        .active_storage
        .push(
            Value::function(f.clone()),
            Value::undefined(),
            None,
            4,
            0,
            0,
            0,
        )
        .unwrap();
    let context = Context {
        runtime: &mut runtime,
        activation: ActivationBorrow::Frame(0),
        native: None,
    };
    assert!(context.caller().strict);
    assert_eq!(
        context
            .activation
            .this_value(&context.runtime.active_storage),
        Ok(Value::undefined())
    );
    assert_ne!(context.caller().variable_identity(), identity);
    assert_eq!(view.this_value(), Ok(Value::number(1.0)));
}
fn poisoned_pool() -> StackPool {
    let mut storage = FrameStorage {
        poison: true,
        ..FrameStorage::default()
    };
    storage
        .push(Value::undefined(), Value::number(1.0), None, 4, 0, 0, 0)
        .unwrap();
    storage.registers[PREFIX] = Value::number(42.0);
    clear_written(
        &mut storage.registers[PREFIX..PREFIX + 4],
        std::slice::from_ref(&(0..4)),
        true,
    );
    storage.pop();
    let mut pool = StackPool::default();
    pool.put(storage);
    pool
}
#[test]
fn poisoned_releases_are_checked_and_cleared_on_rebind() {
    let mut pool = poisoned_pool();
    let storage = pool.take(true);
    assert!(storage.frames.is_empty());
    assert!(storage.registers.iter().all(|v| v.is_undefined()));
}
#[test]
#[should_panic(expected = "released stack poison changed")]
fn a_write_to_a_poisoned_release_is_caught_on_rebind() {
    let mut pool = poisoned_pool();
    pool.stacks.last_mut().unwrap().registers[0] = Value::number(2.0);
    pool.take(true);
}
#[test]
fn retained_stack_count_and_bytes_include_header_capacity() {
    let mut pool = StackPool::default();
    for _ in 0..100 {
        let mut storage = FrameStorage::default();
        storage.reserve(512).unwrap();
        storage.frames.reserve(4);
        pool.put(storage);
    }
    assert!(pool.stacks.len() <= 64);
    assert!(pool.general.retained_bytes() <= super::super::frame_pool::MAX_BYTES);
    assert!(pool.stacks.iter().all(|s| s.retained_bytes() <= 16 * 1024));
}

#[test]
fn store_and_clear_slot_drop_heap_values_and_overwrite_primitives() {
    let make_tracked = || {
        let rc = crate::value::BigIntRef::new(num_bigint::BigInt::from(123456));
        let weak = rc.downgrade();
        (Value::bigint_ref(rc), weak)
    };

    // Primitive -> Primitive overwrites
    let mut slot = Value::undefined();
    store_number_slot(&mut slot, 3.5);
    assert_eq!(slot, Value::number(3.5));
    store_bool_slot(&mut slot, true);
    assert_eq!(slot, Value::boolean(true));
    store_slot(&mut slot, Value::null());
    assert_eq!(slot, Value::null());
    clear_slot(&mut slot);
    assert_eq!(slot, Value::undefined());

    // Heap -> Number drops heap immediately
    let (heap, weak) = make_tracked();
    store_slot(&mut slot, heap);
    assert!(weak.upgrade().is_some());
    store_number_slot(&mut slot, -0.0);
    assert!(weak.upgrade().is_none());
    assert!(matches!(slot.view(), crate::ValueView::Number(n) if n == 0.0 && n.is_sign_negative()));

    // Heap -> Boolean drops heap immediately
    let (heap, weak) = make_tracked();
    store_slot(&mut slot, heap);
    assert!(weak.upgrade().is_some());
    store_bool_slot(&mut slot, false);
    assert!(weak.upgrade().is_none());
    assert_eq!(slot, Value::boolean(false));

    // Heap -> Undefined (clear_slot) drops heap immediately
    let (heap, weak) = make_tracked();
    store_slot(&mut slot, heap);
    assert!(weak.upgrade().is_some());
    clear_slot(&mut slot);
    assert!(weak.upgrade().is_none());
    assert_eq!(slot, Value::undefined());

    // Heap -> Heap drops old heap immediately
    let (heap1, weak1) = make_tracked();
    let (heap2, weak2) = make_tracked();
    store_slot(&mut slot, heap1);
    store_slot(&mut slot, heap2);
    assert!(weak1.upgrade().is_none());
    assert!(weak2.upgrade().is_some());
    crate::value::teardown::clear_value(&mut slot);
    assert!(weak2.upgrade().is_none());
    assert_eq!(slot, Value::undefined());

    // copy_reg_slot_fast across primitive and heap sources
    let (heap, weak) = make_tracked();
    let mut regs = [
        Value::undefined(),
        Value::number(7.0),
        Value::boolean(true),
        heap,
    ];
    copy_reg_slot_fast(&mut regs, 0, 1);
    assert_eq!(regs[0], Value::number(7.0));
    copy_reg_slot_fast(&mut regs, 0, 2);
    assert_eq!(regs[0], Value::boolean(true));
    copy_reg_slot_fast(&mut regs, 0, 3);
    assert_eq!(weak.strong_count(), 2);
    copy_reg_slot_fast(&mut regs, 0, 1);
    assert_eq!(weak.strong_count(), 1);
    clear_slot(&mut regs[3]);
    assert!(weak.upgrade().is_none());

    // copy_value_into_slot with Null drops heap immediately and overwrites primitives
    let (heap, weak) = make_tracked();
    store_slot(&mut slot, heap);
    assert!(weak.upgrade().is_some());
    copy_value_into_slot(&mut slot, &Value::null());
    assert!(weak.upgrade().is_none());
    assert_eq!(slot, Value::null());

    // clone_value_fast preserves Boolean, Null, Undefined, and heap Rc
    let (heap, weak) = make_tracked();
    assert_eq!(
        clone_value_fast(&Value::boolean(true)),
        Value::boolean(true)
    );
    assert_eq!(clone_value_fast(&Value::null()), Value::null());
    assert_eq!(clone_value_fast(&Value::undefined()), Value::undefined());
    let cloned = clone_value_fast(&heap);
    assert_eq!(weak.strong_count(), 2);
    drop(cloned);
    drop(heap);
    assert!(weak.upgrade().is_none());
}

#[test]
fn bitwise_ops_and_cross_realm_named_reads_stay_exact() {
    let out = crate::eval_test262(
        "function f(a, b) {
            return [
                a << b, a >> b, a >>> b,
                a & b, a ^ b, a | b,
                ~a, ~b,
                Boolean(0n), Boolean(1n), Boolean(__quickjsRustIsHTMLDDA),
            ].join(',');
        }
        let r1 = f(-1, 1);
        let r2 = f(0x1_0000_0005, 33);
        let r3 = f(NaN, Infinity);
        let realm = __quickjsRustCreateRealm().global;
        let foreign = realm.eval('({ x: 41, s: \"hi\", b: true, n: null, u: undefined })');
        let local = { x: 1, s: 'lo', b: false, n: null, u: undefined };
        function readAll(o) {
            return [o.x, o.s, o.b, o.n, o.u].join(':');
        }
        let acc = '';
        for (let i = 0; i < 6; i++) {
            acc = readAll(i % 2 === 0 ? local : foreign);
        }
        r1 + '|' + r2 + '|' + r3 + '|' + readAll(local) + '|' + acc;",
    )
    .expect("bitwise and cross-realm script evaluates");
    assert_eq!(
        out,
        Value::string_from_utf8(
            "-2,-1,2147483647,1,-2,-1,0,-2,false,true,false|10,2,2,1,36,37,-6,-34,false,true,false|0,0,0,0,0,0,-1,-1,false,true,false|1:lo:false::|41:hi:true::"
        )
    );
}

#[test]
fn visit_gc_edges_skips_released_poisoned_register_slots() {
    let mut root = crate::context::HostRoot::script();
    root.runtime.binding_debug.poison = true;
    // Nested helper call inside the generator pops and poisons slots above
    // the suspended generator frame; GC cycle sweep must walk only active
    // slots and still collect the suspended generator's object cycle.
    let program = qjs_parser::parse_script(
        "function helper(x) { let a = x + 1; return a; }\n\
         function* g() {\n\
             let held = { selfRef: null };\n\
             held.selfRef = held;\n\
             let n = helper(41);\n\
             yield n;\n\
             return held;\n\
         }\n\
         let it = g();\n\
         it.next().value;",
    )
    .expect("script parses");
    let code = crate::compile_script(&program).expect("script compiles");
    let value = crate::bytecode::eval_bytecode_in_realm(
        &code,
        root.activation.realm(),
        &mut root.runtime,
        None,
    )
    .expect("generator evaluates");
    assert_eq!(value, Value::number(42.0));
    let group = root
        .activation
        .realm()
        .atoms()
        .runtime_group_if_live()
        .unwrap();
    let _ = crate::gc::collect_cycles_and_sweep(&group);
    drop(group);
    drop(root);
}

fn eval_script(src: &str) -> Value {
    let mut root = crate::context::HostRoot::script();
    let script = qjs_parser::parse_script(src).expect("parses");
    let code = crate::compile_script(&script).expect("compiles");
    crate::bytecode::eval_bytecode_in_realm(&code, root.activation.realm(), &mut root.runtime, None)
        .expect("evaluates")
}

fn push_undef(storage: &mut FrameStorage, width: usize, dst: u16, flags: u32) {
    storage
        .push(
            Value::undefined(),
            Value::undefined(),
            None,
            width,
            0,
            dst,
            flags,
        )
        .expect("push");
}

#[test]
fn pop_clean_simple_fast_and_cold_drop_paths() {
    let mut storage = FrameStorage::default();
    push_undef(&mut storage, 2, 7, CLEAN_SIMPLE);
    assert_eq!(storage.pop_clean_simple(), 7);
    assert!(storage.frames.is_empty());

    // Non-empty `program` field must take the cold drop path and release the Rc.
    let program = qjs_parser::parse_script("1 + 2;").expect("script parses");
    let bc = Rc::new(crate::compile_script(&program).expect("script compiles"));
    push_undef(&mut storage, 2, 9, CLEAN_SIMPLE);
    let top_idx = storage.frames.len() - 1;
    storage.set_frame_program(top_idx, Some(Rc::clone(&bc)));
    assert_eq!(Rc::strong_count(&bc), 2);
    assert_eq!(storage.pop_clean_simple(), 9);
    assert_eq!(Rc::strong_count(&bc), 1);
}

#[test]
fn push_and_push_clean_direct_leaf_validate_caller_dst_bounds() {
    let mut storage = FrameStorage::default();
    push_undef(
        &mut storage,
        3,
        crate::bytecode::reg_code::NO_REG,
        ROOT_FULL_ENV,
    );
    // Caller width is 3: dst == 3 must be rejected by both push methods.
    assert!(
        storage
            .push(Value::undefined(), Value::undefined(), None, 2, 0, 3, 0)
            .is_err()
    );
    assert!(
        storage
            .push_clean_direct_leaf(
                Value::undefined(),
                Value::undefined(),
                None,
                2,
                0,
                3,
                CLEAN_SIMPLE,
                0,
                false,
            )
            .is_err()
    );
    // Valid dst (< 3) and NO_REG must succeed.
    storage
        .push_clean_direct_leaf(
            Value::undefined(),
            Value::undefined(),
            None,
            2,
            0,
            2,
            CLEAN_SIMPLE,
            0,
            false,
        )
        .expect("in-bounds dst");
    assert_eq!(storage.pop_clean_simple(), 2);
    push_undef(&mut storage, 2, crate::bytecode::reg_code::NO_REG, 0);
    let _ = storage.pop_header();
    let _ = storage.pop_header();
}

#[test]
fn release_aux_out_of_lifo_trims_dangling_free_indices() {
    let mut storage = FrameStorage::default();
    let script = qjs_parser::parse_script("1;").expect("parses");
    let bc = Rc::new(crate::compile_script(&script).expect("compiles"));
    for _ in 0..3 {
        push_undef(&mut storage, 2, crate::bytecode::reg_code::NO_REG, 0);
        let idx = storage.frames.len() - 1;
        storage.set_frame_program(idx, Some(Rc::clone(&bc)));
    }
    assert_eq!(storage.aux.len(), 3);
    // Release slot 1 (non-tail -> pushed to aux_free), then release slot 2
    // (tail -> trims both 2 and 1 from aux while slot 0 remains live).
    let aux1 = storage.frames[1].aux_idx();
    let aux2 = storage.frames[2].aux_idx();
    let _ = storage.release_aux(aux1);
    let _ = storage.release_aux(aux2);
    assert_eq!(storage.aux.len(), 1);
    assert!(storage.aux_free.is_empty());

    // Subsequent aux allocation must not pop a stale OOB index from aux_free.
    storage.frames[1].set_aux_or_written(NO_AUX);
    storage.set_frame_program(1, Some(Rc::clone(&bc)));
    assert_eq!(storage.aux.len(), 2);
    storage.frames[2].set_aux_or_written(NO_AUX);
    storage.unwind();
}

#[test]
fn sync_unflagged_owners_handles_single_and_multi_chunk_linearly() {
    let (_runtime, activation) = crate::context::HostRoot::script().into_parts();
    let creation = activation.creation_context().clone();
    let mut storage = FrameStorage::default();
    let depth = OWNER_CHUNK_LEN * 3 + 5;
    for _ in 0..depth {
        push_undef(
            &mut storage,
            1,
            crate::bytecode::reg_code::NO_REG,
            CLEAN_SIMPLE | EXEC_STATIC_ACTIVE,
        );
    }
    // Single unflagged owner -> O(1) fast path.
    let single_idx = OWNER_CHUNK_LEN + 3;
    let _ = storage.ensure_owner(single_idx, || {
        Box::new(ActivationContext::new(
            creation.clone(),
            ExecutionMode::Function,
        ))
    });
    assert!(storage.has_unflagged_owner());
    storage.sync_unflagged_owners();
    assert!(!storage.has_unflagged_owner());
    assert_ne!(storage.frames[single_idx].flags & HAS_OWNER, 0);
    assert_eq!(storage.frames[single_idx].flags & EXEC_STATIC_ACTIVE, 0);
    assert_eq!(storage.frames[0].flags & HAS_OWNER, 0);

    // Multiple unflagged owners spanning multiple chunks -> single O(len) pass.
    let multi = [0, OWNER_CHUNK_LEN - 1, OWNER_CHUNK_LEN * 2 + 7, depth - 1];
    for &idx in &multi {
        let _ = storage.ensure_owner(idx, || {
            Box::new(ActivationContext::new(
                creation.clone(),
                ExecutionMode::Function,
            ))
        });
    }
    storage.sync_unflagged_owners();
    assert!(!storage.has_unflagged_owner());
    for &idx in &multi {
        assert_ne!(storage.frames[idx].flags & HAS_OWNER, 0);
        assert_eq!(storage.frames[idx].flags & EXEC_STATIC_ACTIVE, 0);
    }
    assert_eq!(storage.frames[1].flags & HAS_OWNER, 0);
    storage.unwind();

    // End-to-end recursion calling `Function('return 1')()` exercises lazy owner sync.
    let val = eval_script(
        "function rec(n) { if (n <= 0) return 0; return Function('return 1')() + rec(n - 1); } rec(150);",
    );
    assert_eq!(val, Value::number(150.0));
}

#[test]
fn unwind_to_clears_stale_unflagged_owner_before_frame_slot_reuse() {
    let val = eval_script(
        "let dup = 1;\n\
         function mapFn() { (0, eval)('var dup = 2;'); }\n\
         function retFn() { var t = typeof totallyUndeclaredVar; return { value: t, done: true }; }\n\
         var iter = {};\n\
         iter[Symbol.iterator] = function() { return this; };\n\
         iter.next = function() { return { value: 1, done: false }; };\n\
         iter.return = retFn;\n\
         let caught = '';\n\
         try { Array.from(iter, mapFn); } catch (e) { caught = e.name; }\n\
         caught;",
    );
    assert_eq!(val, Value::string_from_utf8("SyntaxError"));
}
