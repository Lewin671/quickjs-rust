//! Single-opcode lowering and side-table interning for `RegCode`.

use std::collections::HashMap;
use std::rc::Rc;

use crate::bytecode::enumerate_keys_cache::EnumerateKeysCache;
use crate::bytecode::ir::{
    ArrayElementKind, ClassDefinition, Finalizer, ObjectRestExclusion, Op, PropertyNameId,
    decode_index_receiver,
};
use crate::bytecode::reg_code::{
    AppendGlobalSite, CALL_CONTIGUOUS_ARGS_TAG, FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP,
    FLAG_UPDATE_PRODUCE_VALUE, FunctionTemplate, NO_REG, NamedGetSite, NamedSetSite, RegInst,
    RegOp, TemplateSite, TryHandlerDef, WithIdentSite, encode_binary_op, encode_computed_name_kind,
    encode_object_property_meta, encode_unary_op, encode_update_op,
};

#[derive(Default)]
pub(super) struct SideTables {
    pub(super) string_pool: HashMap<String, u32>,
    pub(super) strings: Vec<String>,
    pub(super) append_string_pool: HashMap<crate::JsString, u32>,
    pub(super) append_strings: Vec<crate::JsString>,
    pub(super) append_globals: Vec<AppendGlobalSite>,
    pub(super) with_sites: Vec<WithIdentSite>,
    pub(super) named_get_sites: Vec<NamedGetSite>,
    pub(super) named_set_sites: Vec<NamedSetSite>,
    pub(super) arrays: Vec<Box<[ArrayElementKind]>>,
    pub(super) const_arrays: Vec<Rc<[crate::Value]>>,
    pub(super) templates: Vec<TemplateSite>,
    pub(super) regexps: Vec<(crate::JsString, crate::JsString)>,
    pub(super) object_shapes: Vec<Rc<crate::value::ObjectLiteralShape>>,
    pub(super) enum_caches: Vec<EnumerateKeysCache>,
    pub(super) object_rests: Vec<Box<[ObjectRestExclusion]>>,
    pub(super) functions: Vec<FunctionTemplate>,
    pub(super) classes: Vec<Rc<ClassDefinition>>,
    pub(super) iter_scopes: Vec<Box<[usize]>>,
    pub(super) try_handlers: Vec<TryHandlerDef>,
}

impl SideTables {
    /// A new cache site for reading `key`.
    fn named_get_site(&mut self, key: Rc<str>, name: PropertyNameId) -> u32 {
        let index = u32::try_from(self.named_get_sites.len()).expect("named get table overflow");
        self.named_get_sites
            .push(NamedGetSite::new(key, name, Default::default()));
        index
    }

    pub(super) fn intern_string(&mut self, text: String) -> u32 {
        if let Some(&idx) = self.string_pool.get(&text) {
            return idx;
        }
        let idx = u32::try_from(self.strings.len()).expect("string table overflow");
        self.string_pool.insert(text.clone(), idx);
        self.strings.push(text);
        idx
    }

    pub(super) fn intern_append_string(&mut self, text: crate::JsString) -> u32 {
        if let Some(&idx) = self.append_string_pool.get(&text) {
            return idx;
        }
        let idx = u32::try_from(self.append_strings.len()).expect("append string table overflow");
        self.append_string_pool.insert(text.clone(), idx);
        self.append_strings.push(text);
        idx
    }

    pub(super) fn push_with_site(
        &mut self,
        name: String,
        slot: Option<usize>,
        object_slot: usize,
        is_strict: bool,
    ) -> u32 {
        let idx = u32::try_from(self.with_sites.len()).expect("with site table overflow");
        self.with_sites.push(WithIdentSite {
            name,
            slot,
            object_slot,
            is_strict,
        });
        idx
    }
}

pub(super) fn lower_single_op(
    op: Op,
    d: usize,
    t: &dyn Fn(usize) -> u16,
    pc_start: &[usize],
    tables: &mut SideTables,
) -> RegInst {
    match op {
        Op::BindingBoundary { event, cleanup } => RegInst::full(
            RegOp::BindingBoundary,
            u8::from(cleanup) | (u8::from(event.is_some()) << 1),
            0,
            0,
            0,
            event.unwrap_or(0) as u32,
        ),
        Op::LoadConst(index) => RegInst::op_a_imm(RegOp::LoadConst, t(d), index as u32),
        Op::Pop => RegInst::op_a(RegOp::ClearReg, t(d - 1)),
        Op::Dup => RegInst::op_ab(RegOp::Dup, t(d), t(d - 1)),
        Op::LoadLocal(slot) => RegInst::op_ab(RegOp::LoadLocal, t(d), slot as u16),
        Op::LoadLocalOrUndefined(slot) => {
            RegInst::op_ab(RegOp::LoadLocalOrUndefined, t(d), slot as u16)
        }
        Op::StoreLocal(slot) => RegInst::op_ab(RegOp::StoreLocal, slot as u16, t(d - 1)),
        Op::AssignLocal(slot) => RegInst::op_ab(RegOp::AssignLocal, slot as u16, t(d - 1)),
        Op::ClearLocal(slot) => RegInst::op_a(RegOp::ClearLocal, slot as u16),
        Op::LoadThis => RegInst::op_a(RegOp::LoadThis, t(d)),
        Op::LoadNewTarget => RegInst::op_a(RegOp::LoadNewTarget, t(d)),
        Op::LoadRestArguments => RegInst::op_a(RegOp::LoadRestArguments, t(d)),
        Op::AppendStringLiteralLocal {
            slot,
            value,
            discard,
        } => {
            let str_idx = tables.intern_append_string(value);
            RegInst::full(
                RegOp::AppendStringLiteralLocal,
                u8::from(discard),
                if discard { NO_REG } else { t(d) },
                slot as u16,
                0,
                str_idx,
            )
        }
        Op::AppendStringLiteralGlobal {
            name,
            value,
            is_strict,
            discard,
        } => {
            let idx =
                u32::try_from(tables.append_globals.len()).expect("append global table overflow");
            tables.append_globals.push(AppendGlobalSite { name, value });
            RegInst::full(
                RegOp::AppendStringLiteralGlobal,
                u8::from(is_strict) | (u8::from(discard) << 1),
                if discard { NO_REG } else { t(d) },
                0,
                0,
                idx,
            )
        }
        Op::DefineGlobalVar(name) => {
            RegInst::op_a_imm(RegOp::DefineGlobalVar, t(d - 1), tables.intern_string(name))
        }
        Op::LoadGlobal(name) => {
            RegInst::op_a_imm(RegOp::LoadGlobal, t(d), tables.intern_string(name))
        }
        Op::StoreGlobalStrict(name) => RegInst::op_a_imm(
            RegOp::StoreGlobalStrict,
            t(d - 1),
            tables.intern_string(name),
        ),
        Op::StoreGlobalSloppy { slot, name } => RegInst::op_ab_imm(
            RegOp::StoreGlobalSloppy,
            t(d - 1),
            slot as u16,
            tables.intern_string(name),
        ),
        Op::StoreLocalOrGlobalSloppy { slot, name } => RegInst::op_ab_imm(
            RegOp::StoreLocalOrGlobalSloppy,
            t(d - 1),
            slot as u16,
            tables.intern_string(name),
        ),
        Op::TypeofGlobal(name) => {
            RegInst::op_a_imm(RegOp::TypeofGlobal, t(d), tables.intern_string(name))
        }
        Op::DeleteIdent(name) => {
            RegInst::op_a_imm(RegOp::DeleteIdent, t(d), tables.intern_string(name))
        }
        Op::EnterWith => RegInst::op_a(RegOp::EnterWith, t(d - 1)),
        Op::ExitWith => RegInst::new(RegOp::ExitWith),
        Op::LoadIdentWith {
            name,
            slot,
            is_strict,
        } => RegInst::op_a_imm(
            RegOp::LoadIdentWith,
            t(d),
            tables.push_with_site(name, slot, 0, is_strict),
        ),
        Op::ResolveIdentWith {
            name,
            slot,
            object_slot,
        } => RegInst::op_imm(
            RegOp::ResolveIdentWith,
            tables.push_with_site(name, slot, object_slot, false),
        ),
        Op::LoadResolvedIdentWith {
            name,
            slot,
            object_slot,
            is_strict,
        } => RegInst::op_a_imm(
            RegOp::LoadResolvedIdentWith,
            t(d),
            tables.push_with_site(name, slot, object_slot, is_strict),
        ),
        Op::StoreIdentWith {
            name,
            slot,
            is_strict,
        } => RegInst::op_a_imm(
            RegOp::StoreIdentWith,
            t(d - 1),
            tables.push_with_site(name, slot, 0, is_strict),
        ),
        Op::StoreResolvedIdentWith {
            name,
            slot,
            object_slot,
            is_strict,
        } => RegInst::op_a_imm(
            RegOp::StoreResolvedIdentWith,
            t(d - 1),
            tables.push_with_site(name, slot, object_slot, is_strict),
        ),
        Op::TypeofIdentWith { name, slot } => RegInst::op_a_imm(
            RegOp::TypeofIdentWith,
            t(d),
            tables.push_with_site(name, slot, 0, false),
        ),
        Op::DeleteIdentWith { name, slot } => RegInst::op_a_imm(
            RegOp::DeleteIdentWith,
            t(d),
            tables.push_with_site(name, slot, 0, false),
        ),
        Op::NewArray { elements } => {
            let count = elements
                .iter()
                .filter(|el| !matches!(el, ArrayElementKind::Elision))
                .count();
            let idx = u32::try_from(tables.arrays.len()).expect("array table overflow");
            tables.arrays.push(elements.into_boxed_slice());
            RegInst::op_ab_imm(
                RegOp::NewArray,
                t(d - count),
                u16::try_from(count).expect("array element count u16"),
                idx,
            )
        }
        Op::NewConstArray(values) => {
            let idx = u32::try_from(tables.const_arrays.len()).expect("const array table overflow");
            tables.const_arrays.push(values);
            RegInst::op_a_imm(RegOp::NewConstArray, t(d), idx)
        }
        Op::ExtendArray { elements } => {
            let count = elements
                .iter()
                .filter(|el| !matches!(el, ArrayElementKind::Elision))
                .count();
            let idx = u32::try_from(tables.arrays.len()).expect("array table overflow");
            tables.arrays.push(elements.into_boxed_slice());
            RegInst::op_ab_imm(
                RegOp::ExtendArray,
                t(d - 1 - count),
                u16::try_from(count).expect("array element count u16"),
                idx,
            )
        }
        Op::NewTemplateObject { site, cooked, raw } => {
            let idx = u32::try_from(tables.templates.len()).expect("template table overflow");
            tables.templates.push(TemplateSite {
                site,
                cooked: cooked.into_boxed_slice(),
                raw: raw.into_boxed_slice(),
            });
            RegInst::op_a_imm(RegOp::NewTemplateObject, t(d), idx)
        }
        Op::NewRegExp { pattern, flags } => {
            let idx = u32::try_from(tables.regexps.len()).expect("regexp table overflow");
            tables.regexps.push((pattern, flags));
            RegInst::op_a_imm(RegOp::NewRegExp, t(d), idx)
        }
        Op::NewObjectLiteral => RegInst::op_a(RegOp::NewObjectLiteral, t(d)),
        Op::NewObjectDataLiteral { shape } => {
            let count = shape.input_len();
            let idx =
                u32::try_from(tables.object_shapes.len()).expect("object shape table overflow");
            tables.object_shapes.push(shape);
            RegInst::op_ab_imm(
                RegOp::NewObjectDataLiteral,
                t(d - count),
                u16::try_from(count).expect("object shape count u16"),
                idx,
            )
        }
        Op::EnterDisposableScope => RegInst::new(RegOp::EnterDisposableScope),
        Op::RegisterDisposable => RegInst::op_a(RegOp::RegisterDisposable, t(d - 1)),
        Op::RegisterAsyncDisposable => RegInst::op_a(RegOp::RegisterAsyncDisposable, t(d - 1)),
        Op::DisposeScope(completion) => RegInst::op_ab(RegOp::DisposeScope, 0, completion.0 as u16),
        Op::DisposeAsyncStep(completion) => {
            RegInst::op_ab(RegOp::DisposeAsyncStep, t(d), completion.0 as u16)
        }
        Op::DisposeAsyncRejected(completion) => {
            RegInst::op_ab(RegOp::DisposeAsyncRejected, t(d - 1), completion.0 as u16)
        }
        Op::SetComputedFunctionName(kind) => RegInst::full(
            RegOp::SetComputedFunctionName,
            encode_computed_name_kind(kind),
            t(d - 2),
            t(d - 1),
            0,
            0,
        ),
        Op::DefineObjectProperty(meta) => RegInst::full(
            RegOp::DefineObjectProperty,
            encode_object_property_meta(meta),
            t(d - 3),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::CopyObjectSpread => RegInst::op_ab(RegOp::CopyObjectSpread, t(d - 2), t(d - 1)),
        Op::EnumerateKeys { cache } => {
            let idx = u32::try_from(tables.enum_caches.len()).expect("enum cache overflow");
            tables.enum_caches.push(cache);
            RegInst::op_ab_imm(RegOp::EnumerateKeys, t(d - 1), t(d - 1), idx)
        }
        Op::ForInKeyIsEnumerable => {
            RegInst::op_abc(RegOp::ForInKeyIsEnumerable, t(d - 2), t(d - 2), t(d - 1))
        }
        Op::GetPropNamed { key, name, cache } => {
            let fused_slot = cache
                .local_slot()
                .map(|s| u16::try_from(s).expect("local receiver u16"));
            let idx =
                u32::try_from(tables.named_get_sites.len()).expect("named get table overflow");
            tables
                .named_get_sites
                .push(NamedGetSite::new(key, name, cache));
            RegInst::full(
                RegOp::GetPropNamed,
                0,
                if fused_slot.is_some() { t(d) } else { t(d - 1) },
                if fused_slot.is_some() {
                    NO_REG
                } else {
                    t(d - 1)
                },
                fused_slot.unwrap_or(NO_REG),
                idx,
            )
        }
        Op::GetPropIndex(encoded) => {
            let (index, local_slot) = decode_index_receiver(encoded);
            let fused = local_slot.map(|s| u16::try_from(s).expect("local receiver u16"));
            RegInst::full(
                RegOp::GetPropIndex,
                0,
                if fused.is_some() { t(d) } else { t(d - 1) },
                if fused.is_some() { NO_REG } else { t(d - 1) },
                fused.unwrap_or(NO_REG),
                u32::try_from(index).expect("property index u32"),
            )
        }
        Op::GetProp => RegInst::op_abc(RegOp::GetProp, t(d - 2), t(d - 2), t(d - 1)),
        Op::SetProp { is_strict } => RegInst::full(
            RegOp::SetProp,
            u8::from(is_strict),
            t(d - 3),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::SetPropNamed {
            key,
            name,
            cache,
            is_strict,
        } => {
            let idx =
                u32::try_from(tables.named_set_sites.len()).expect("named set table overflow");
            tables
                .named_set_sites
                .push(NamedSetSite { key, name, cache });
            RegInst::full(
                RegOp::SetPropNamed,
                u8::from(is_strict),
                t(d - 2),
                t(d - 2),
                t(d - 1),
                idx,
            )
        }
        Op::SetPropIndex { index, is_strict } => RegInst::full(
            RegOp::SetPropIndex,
            u8::from(is_strict),
            t(d - 2),
            t(d - 2),
            t(d - 1),
            u32::try_from(index).expect("property index u32"),
        ),
        Op::GetPrivate(name) => RegInst::op_ab_imm(
            RegOp::GetPrivate,
            t(d - 1),
            t(d - 1),
            tables.intern_string(name),
        ),
        Op::SetPrivate(name) => RegInst::full(
            RegOp::SetPrivate,
            0,
            t(d - 2),
            t(d - 2),
            t(d - 1),
            tables.intern_string(name),
        ),
        Op::PrivateIn(name) => RegInst::op_ab_imm(
            RegOp::PrivateIn,
            t(d - 1),
            t(d - 1),
            tables.intern_string(name),
        ),
        Op::DeleteProp { is_strict } => RegInst::full(
            RegOp::DeleteProp,
            u8::from(is_strict),
            t(d - 2),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::GetIterator => RegInst::op_ab(RegOp::GetIterator, t(d - 1), t(d - 1)),
        Op::GetAsyncIterator => RegInst::op_ab(RegOp::GetAsyncIterator, t(d - 1), t(d - 1)),
        Op::AsyncIteratorComplete { done_slot } => RegInst::op_abc(
            RegOp::AsyncIteratorComplete,
            t(d - 1),
            t(d - 1),
            done_slot as u16,
        ),
        Op::IteratorStep {
            iterator_slot,
            next_slot,
            done_slot,
        } => RegInst::full(
            RegOp::IteratorStep,
            0,
            t(d),
            iterator_slot as u16,
            next_slot as u16,
            done_slot as u32,
        ),
        Op::IteratorRest { done_slot } => RegInst::full(
            RegOp::IteratorRest,
            0,
            t(d - 2),
            t(d - 2),
            t(d - 1),
            done_slot as u32,
        ),
        Op::IteratorClose { swallow } => {
            RegInst::full(RegOp::IteratorClose, u8::from(swallow), t(d - 1), 0, 0, 0)
        }
        Op::ObjectRestExcluding { excluded } => {
            let idx = u32::try_from(tables.object_rests.len()).expect("object rest table overflow");
            tables.object_rests.push(excluded.into_boxed_slice());
            RegInst::op_ab_imm(RegOp::ObjectRestExcluding, t(d - 1), t(d - 1), idx)
        }
        Op::RequireObjectCoercible => RegInst::op_a(RegOp::RequireObjectCoercible, t(d - 1)),
        Op::RequireCallable => RegInst::op_a(RegOp::RequireCallable, t(d - 1)),
        Op::Call(argc) => RegInst::op_ab_imm(
            RegOp::Call,
            t(d - argc - 1),
            t(d - argc - 1),
            u32::try_from(argc).expect("call argc u32"),
        ),
        Op::CallDirectEval { argc, is_strict } => RegInst::full(
            RegOp::CallDirectEval,
            u8::from(is_strict),
            t(d - argc - 1),
            t(d - argc - 1),
            0,
            u32::try_from(argc).expect("eval argc u32"),
        ),
        Op::CallSpread => RegInst::op_abc(RegOp::CallSpread, t(d - 2), t(d - 2), t(d - 1)),
        Op::CallDirectEvalSpread { is_strict } => RegInst::full(
            RegOp::CallDirectEvalSpread,
            u8::from(is_strict),
            t(d - 2),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::CallResolved(argc) => RegInst::op_ab_imm(
            RegOp::CallResolved,
            t(d - argc - 2),
            t(d - argc - 2),
            u32::try_from(argc).expect("call argc u32"),
        ),
        Op::CallResolvedGuardedMathUnary => {
            RegInst::op_ab_imm(RegOp::CallResolvedGuardedMathUnary, t(d - 3), t(d - 3), 1)
        }
        Op::CallResolvedSpread => {
            RegInst::op_abc(RegOp::CallResolvedSpread, t(d - 3), t(d - 3), t(d - 2))
        }
        Op::New(argc) => RegInst::op_ab_imm(
            RegOp::New,
            t(d - argc - 1),
            t(d - argc - 1),
            u32::try_from(argc).expect("construct argc u32"),
        ),
        Op::NewSpread => RegInst::op_abc(RegOp::NewSpread, t(d - 2), t(d - 2), t(d - 1)),
        Op::SuperCall(argc) => RegInst::op_ab_imm(
            RegOp::SuperCall,
            t(d - argc),
            t(d - argc),
            u32::try_from(argc).expect("super call argc u32"),
        ),
        Op::SuperCallSpread => RegInst::op_ab(RegOp::SuperCallSpread, t(d - 1), t(d - 1)),
        Op::NewFunction {
            name,
            has_name_binding,
            params,
            local_names,
            lexical_captures,
            bytecode,
            constructable,
            is_strict,
            lexical_this,
            lexical_arguments,
            is_generator,
            is_async,
            source_text,
        } => {
            let idx = u32::try_from(tables.functions.len()).expect("function table overflow");
            let static_no_capture_call_plan =
                crate::bytecode::vm_call_fast::compute_static_no_capture_call_plan(
                    &bytecode,
                    has_name_binding,
                    constructable,
                    is_strict,
                    lexical_this,
                    lexical_arguments,
                    is_generator,
                    is_async,
                );
            tables.functions.push(FunctionTemplate {
                name,
                has_name_binding,
                params,
                local_names,
                lexical_captures: lexical_captures.into_boxed_slice(),
                bytecode,
                constructable,
                is_strict,
                lexical_this,
                lexical_arguments,
                is_generator,
                is_async,
                static_no_capture_call_plan,
                source_text,
            });
            RegInst::op_a_imm(RegOp::NewFunction, t(d), idx)
        }
        Op::NewClass { definition } => {
            let idx = u32::try_from(tables.classes.len()).expect("class table overflow");
            tables.classes.push(definition);
            RegInst::op_imm(RegOp::NewClass, idx)
        }
        Op::BeginClass { has_heritage } => RegInst::full(
            RegOp::BeginClass,
            u8::from(has_heritage),
            if has_heritage { t(d - 1) } else { NO_REG },
            0,
            0,
            0,
        ),
        Op::DefineClassElement {
            index,
            computed_key,
        } => RegInst::full(
            RegOp::DefineClassElement,
            u8::from(computed_key),
            if computed_key { t(d - 1) } else { NO_REG },
            0,
            0,
            u32::try_from(index).expect("class element index u32"),
        ),
        Op::FinishClass => RegInst::op_a(RegOp::FinishClass, t(d)),
        Op::SuperGet { key, name } => {
            RegInst::op_a_imm(RegOp::SuperGet, t(d), tables.named_get_site(key, name))
        }
        Op::SuperReference => RegInst::op_a(RegOp::SuperReference, t(d)),
        Op::SuperGetComputed => RegInst::op_a(RegOp::SuperGetComputed, t(d - 3)),
        Op::SuperSet { key, is_strict } => RegInst::full(
            RegOp::SuperSet,
            u8::from(is_strict),
            t(d - 1),
            t(d - 1),
            0,
            tables.intern_string(key),
        ),
        Op::SuperSetComputed { is_strict } => RegInst::full(
            RegOp::SuperSetComputed,
            u8::from(is_strict),
            t(d - 4),
            0,
            0,
            0,
        ),
        Op::SuperMethod { key, name } => {
            RegInst::op_a_imm(RegOp::SuperMethod, t(d), tables.named_get_site(key, name))
        }
        Op::SuperMethodComputed => RegInst::op_a(RegOp::SuperMethodComputed, t(d - 3)),
        Op::Typeof => RegInst::op_ab(RegOp::Typeof, t(d - 1), t(d - 1)),
        Op::ToString => RegInst::op_ab(RegOp::ToString, t(d - 1), t(d - 1)),
        Op::ToPropertyKey => RegInst::op_ab(RegOp::ToPropertyKey, t(d - 1), t(d - 1)),
        Op::ToPropertyKeyForAccess => {
            RegInst::op_ab(RegOp::ToPropertyKeyForAccess, t(d - 1), t(d - 1))
        }
        Op::ToNumeric => RegInst::op_ab(RegOp::ToNumeric, t(d - 1), t(d - 1)),
        Op::Unary(unary) => RegInst::full(
            RegOp::Unary,
            encode_unary_op(unary),
            t(d - 1),
            t(d - 1),
            0,
            0,
        ),
        Op::Update(update) => RegInst::full(
            RegOp::Update,
            encode_update_op(update),
            t(d - 1),
            t(d - 1),
            0,
            0,
        ),
        Op::Binary(binary) => RegInst::full(
            RegOp::Binary,
            encode_binary_op(binary),
            t(d - 2),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::Jump(target) => RegInst::op_imm(
            RegOp::Jump,
            u32::try_from(pc_start[target]).expect("jump target u32"),
        ),
        Op::JumpIfFalse(target) => RegInst::op_a_imm(
            RegOp::JumpIfFalse,
            t(d - 1),
            u32::try_from(pc_start[target]).expect("jump target u32"),
        ),
        Op::JumpIfTrue(target) => RegInst::op_a_imm(
            RegOp::JumpIfTrue,
            t(d - 1),
            u32::try_from(pc_start[target]).expect("jump target u32"),
        ),
        Op::JumpIfNotNullish(target) => RegInst::op_a_imm(
            RegOp::JumpIfNotNullish,
            t(d - 1),
            u32::try_from(pc_start[target]).expect("jump target u32"),
        ),
        Op::AbruptJump(target) => RegInst::op_imm(
            RegOp::AbruptJump,
            u32::try_from(pc_start[target]).expect("abrupt jump target u32"),
        ),
        Op::FreshIterationScope(slots) => {
            let idx = u32::try_from(tables.iter_scopes.len()).expect("iter scope table overflow");
            tables.iter_scopes.push(slots.into_boxed_slice());
            RegInst::op_imm(RegOp::FreshIterationScope, idx)
        }
        Op::EnterTry {
            catch,
            finally,
            end,
        } => {
            let idx = u32::try_from(tables.try_handlers.len()).expect("try handler table overflow");
            tables.try_handlers.push(TryHandlerDef {
                catch: catch.map(|pc| pc_start[pc]),
                finally: finally.map(|finally| Finalizer {
                    target: pc_start[finally.target],
                    ..finally
                }),
                end: pc_start[end],
                start: 0,
                base_reg: t(d),
            });
            RegInst::op_a_imm(RegOp::EnterTry, t(d), idx)
        }
        Op::ExitTry => RegInst::new(RegOp::ExitTry),
        Op::EndFinally(completion) => RegInst::op_a(RegOp::EndFinally, completion.0 as u16),
        Op::Return => RegInst::op_a(RegOp::Return, t(d - 1)),
        Op::Throw => RegInst::op_a(RegOp::Throw, t(d - 1)),
        Op::ThrowReferenceError(message) => {
            RegInst::op_imm(RegOp::ThrowReferenceError, tables.intern_string(message))
        }
        Op::FunctionPrologueEnd => RegInst::new(RegOp::FunctionPrologueEnd),
        Op::Yield => RegInst::op_a(RegOp::Yield, t(d - 1)),
        Op::Await => RegInst::op_a(RegOp::Await, t(d - 1)),
        Op::YieldDelegate {
            iterator_slot,
            next_slot,
            async_delegate,
        } => RegInst::full(
            RegOp::YieldDelegate,
            u8::from(async_delegate),
            t(d - 1),
            iterator_slot as u16,
            next_slot as u16,
            0,
        ),
        Op::ImportCall { has_options } => RegInst::full(
            RegOp::ImportCall,
            u8::from(has_options),
            if has_options { t(d - 2) } else { t(d - 1) },
            if has_options { t(d - 1) } else { NO_REG },
            0,
            0,
        ),
        Op::ImportMeta => RegInst::op_a(RegOp::ImportMeta, t(d)),
    }
}

/// Computes compact contiguous register ranges that can ever be written during
/// execution of `insts` (including non-received-upvalue local slots, input
/// parameters, and multi-register temporary destinations), excluding untouched
/// received-cell holes.
pub(super) fn compute_written_ranges(
    locals: &[crate::bytecode::ir::Local],
    plan: &crate::bytecode::binding_plan::BindingPlan,
    insts: &[RegInst],
    tables: &SideTables,
    num_registers: u16,
) -> Box<[std::ops::Range<u16>]> {
    let total = usize::from(num_registers);
    let mut marks = vec![false; total];
    let mut mark = |reg: u16| {
        if reg != NO_REG && usize::from(reg) < total {
            marks[usize::from(reg)] = true;
        }
    };

    for (slot, local) in locals.iter().enumerate() {
        let initial_writes_slot = matches!(
            plan.initial_slots.get(slot),
            Some(
                crate::bytecode::binding_plan::InitialSlot::Receiver
                    | crate::bytecode::binding_plan::InitialSlot::ReceiverOrUndefined
            )
        );
        if !local.is_received_upvalue() || local.sloppy_global_fallback || initial_writes_slot {
            mark(slot as u16);
        }
    }

    // An unwind writes the thrown value here whether or not an `EnterTry`
    // instruction exists (positional handlers have none).
    for handler in &tables.try_handlers {
        mark(handler.base_reg);
    }

    for &inst in insts {
        match inst.op {
            RegOp::BindingBoundary
            | RegOp::ClearReg
            | RegOp::ClearLocal
            | RegOp::DefineGlobalVar
            | RegOp::StoreGlobalStrict
            | RegOp::EnterWith
            | RegOp::ExitWith
            | RegOp::ResolveIdentWith
            | RegOp::ExtendArray
            | RegOp::EnterDisposableScope
            | RegOp::RegisterDisposable
            | RegOp::RegisterAsyncDisposable
            | RegOp::DisposeScope
            | RegOp::DisposeAsyncRejected
            | RegOp::SetComputedFunctionName
            | RegOp::DefineObjectProperty
            | RegOp::CopyObjectSpread
            | RegOp::IteratorClose
            | RegOp::RequireObjectCoercible
            | RegOp::RequireCallable
            | RegOp::NewClass
            | RegOp::BeginClass
            | RegOp::DefineClassElement
            | RegOp::Jump
            | RegOp::JumpIfFalse
            | RegOp::JumpIfTrue
            | RegOp::JumpIfNotNullish
            | RegOp::AbruptJump
            | RegOp::FreshIterationScope
            | RegOp::ExitTry
            | RegOp::EndFinally
            | RegOp::Return
            | RegOp::Throw
            | RegOp::ThrowReferenceError
            | RegOp::FunctionPrologueEnd
            | RegOp::Unreachable => {}
            RegOp::StoreIdentWith | RegOp::StoreResolvedIdentWith => {
                if let Some(site) = tables.with_sites.get(inst.imm as usize)
                    && let Some(slot) = site.slot
                {
                    mark(slot as u16);
                }
            }
            RegOp::StoreGlobalSloppy | RegOp::StoreLocalOrGlobalSloppy | RegOp::UpdateGlobal => {
                mark(inst.b);
            }
            RegOp::AppendStringLiteralLocal => {
                mark(inst.a);
                mark(inst.b);
            }
            RegOp::DisposeAsyncStep
            | RegOp::GetThisMethodNamed
            | RegOp::SuperReference
            | RegOp::SuperMethod
            | RegOp::SuperMethodComputed => {
                mark(inst.a);
                mark(inst.a.saturating_add(1));
            }
            RegOp::GetMethodNamed => {
                mark(inst.a);
                if inst.c != NO_REG {
                    mark(inst.a.saturating_add(1));
                }
            }
            RegOp::CallLocal => {
                let argc_tag = inst.flags & 0x03;
                if argc_tag == CALL_CONTIGUOUS_ARGS_TAG {
                    let argc = inst.imm as u16;
                    for offset in 0..=argc {
                        mark(inst.a.saturating_add(offset));
                    }
                } else {
                    let argc = u16::from(argc_tag);
                    for offset in 0..=argc {
                        mark(inst.a.saturating_add(offset));
                    }
                    if argc >= 1 && (inst.flags & FLAG_CALL_ARG0_TEMP) != 0 {
                        mark(inst.c);
                    }
                    if argc >= 2 && (inst.flags & FLAG_CALL_ARG1_TEMP) != 0 {
                        mark(inst.imm as u16);
                    }
                }
            }
            RegOp::CallGlobal => {
                let argc_tag = inst.flags & 0x03;
                if argc_tag == CALL_CONTIGUOUS_ARGS_TAG {
                    let argc = inst.c;
                    for offset in 0..=argc {
                        mark(inst.a.saturating_add(offset));
                    }
                } else {
                    let argc = u16::from(argc_tag);
                    for offset in 0..=argc {
                        mark(inst.a.saturating_add(offset));
                    }
                    if argc >= 1 && (inst.flags & FLAG_CALL_ARG0_TEMP) != 0 {
                        mark(inst.b);
                    }
                    if argc >= 2 && (inst.flags & FLAG_CALL_ARG1_TEMP) != 0 {
                        mark(inst.c);
                    }
                }
            }
            RegOp::AsyncIteratorComplete => {
                mark(inst.a);
                mark(inst.c);
            }
            RegOp::IteratorStep | RegOp::IteratorRest => {
                mark(inst.a);
                mark(inst.imm as u16);
            }
            RegOp::YieldDelegate => {
                mark(inst.a);
                mark(inst.b);
                mark(inst.c);
            }
            RegOp::UpdateLocal => {
                mark(inst.a);
                if (inst.flags & FLAG_UPDATE_PRODUCE_VALUE) != 0 {
                    mark(inst.b);
                }
            }
            RegOp::EnterTry => {
                mark(inst.a);
            }
            RegOp::LoadConst
            | RegOp::Dup
            | RegOp::LoadLocal
            | RegOp::LoadLocalOrUndefined
            | RegOp::StoreLocal
            | RegOp::AssignLocal
            | RegOp::StoreConstLocal
            | RegOp::LoadThis
            | RegOp::GetThisPropNamed
            | RegOp::LoadNewTarget
            | RegOp::LoadRestArguments
            | RegOp::AppendStringLiteralGlobal
            | RegOp::LoadGlobal
            | RegOp::TypeofGlobal
            | RegOp::DeleteIdent
            | RegOp::LoadIdentWith
            | RegOp::LoadResolvedIdentWith
            | RegOp::TypeofIdentWith
            | RegOp::DeleteIdentWith
            | RegOp::NewArray
            | RegOp::NewConstArray
            | RegOp::NewTemplateObject
            | RegOp::NewRegExp
            | RegOp::NewObjectLiteral
            | RegOp::NewObjectDataLiteral
            | RegOp::EnumerateKeys
            | RegOp::ForInKeyIsEnumerable
            | RegOp::GetPropNamed
            | RegOp::GetPropIndex
            | RegOp::GetProp
            | RegOp::SetProp
            | RegOp::SetPropNamed
            | RegOp::SetPropIndex
            | RegOp::GetPrivate
            | RegOp::SetPrivate
            | RegOp::PrivateIn
            | RegOp::DeleteProp
            | RegOp::GetIterator
            | RegOp::GetAsyncIterator
            | RegOp::ObjectRestExcluding
            | RegOp::Call
            | RegOp::CallDirectEval
            | RegOp::CallSpread
            | RegOp::CallDirectEvalSpread
            | RegOp::CallResolved
            | RegOp::CallResolvedGuardedMathUnary
            | RegOp::New
            | RegOp::NewSpread
            | RegOp::SuperCall
            | RegOp::SuperCallSpread
            | RegOp::NewFunction
            | RegOp::FinishClass
            | RegOp::SuperGet
            | RegOp::SuperGetComputed
            | RegOp::SuperSet
            | RegOp::SuperSetComputed
            | RegOp::Typeof
            | RegOp::ToString
            | RegOp::ToPropertyKey
            | RegOp::ToPropertyKeyForAccess
            | RegOp::ToNumeric
            | RegOp::Unary
            | RegOp::Update
            | RegOp::Binary
            | RegOp::BinaryConst
            | RegOp::CompareJumpFalse
            | RegOp::CompareConstJumpFalse
            | RegOp::CompareGlobalConstJumpFalse
            | RegOp::Yield
            | RegOp::Await
            | RegOp::ImportCall
            | RegOp::ImportMeta => {
                mark(inst.a);
            }
            RegOp::CallResolvedSpread => {
                mark(inst.a);
                if (inst.flags & crate::bytecode::reg_code::FLAG_CALL_RESOLVED_LAZY_ARGS) != 0 {
                    mark(inst.b + 3);
                }
            }
            RegOp::BinaryGlobal => {
                if inst.imm < 2 {
                    mark(inst.a);
                }
            }
            RegOp::Add
            | RegOp::Sub
            | RegOp::Mul
            | RegOp::AddConst
            | RegOp::StrictEqConst
            | RegOp::CmpLtJumpFalse
            | RegOp::CmpConstStrictEqJumpFalse => {
                unreachable!("specialized ops are selected after compute_written_ranges");
            }
        }
    }

    crate::bytecode::frame_bank::written_ranges(marks)
}
