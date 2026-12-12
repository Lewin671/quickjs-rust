//! Exhaustive local-slot access classification for stack-IR [`Op`]s.
//!
//! This module is the single source of truth for every frame-local slot
//! directly read, written, initialized, or cleared by an [`Op`], including
//! fused local receivers on [`Op::GetPropNamed`], [`Op::GetPropIndex`], and
//! [`Op::SetPropNamed`]. Because [`Op::for_each_local_slot_access`] matches
//! every [`Op`] variant without a wildcard arm (and destructures slot/cache
//! fields explicitly), adding a new `Op` variant or adding a slot-bearing
//! field fails to compile until it is classified here, preventing silent drift
//! between TDZ analysis, readonly upvalue detection, and slot-use tracking.
//! For that guarantee to hold, no arm may use `{ .. }`: every variant with
//! fields destructures them, binding the ones it ignores to `_` by name.

use super::{CatchScope, ObjectRestExclusion, Op, decode_index_receiver};

/// Classification of a direct frame-local slot reference on a stack-IR [`Op`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode) enum LocalSlotAccess {
    /// Declaration/initialization store (`Op::StoreLocal`); initializes the
    /// slot and does not observe TDZ.
    InitStore,
    /// Resets or clears the slot (`Op::ClearLocal`, `Op::FreshIterationScope`,
    /// `Op::EnterTry` cleanup/catch clears).
    Clear,
    /// Reads (or inspects) the slot, observing TDZ if uninitialized.
    ObserveRead,
    /// Mutates or assigns the slot, observing TDZ and `const` mutability.
    ObserveWrite,
}

impl Op {
    /// Visits every frame-local slot directly read, written, initialized, or
    /// cleared by this stack-IR instruction (excluding nested function/class
    /// capture metadata).
    pub(in crate::bytecode) fn for_each_local_slot_access(
        &self,
        mut visit: impl FnMut(usize, LocalSlotAccess),
    ) {
        use LocalSlotAccess::{Clear, InitStore, ObserveRead, ObserveWrite};
        match self {
            Self::LoadLocal(slot) | Self::LoadLocalOrUndefined(slot) => visit(*slot, ObserveRead),
            Self::StoreLocal(slot) => visit(*slot, InitStore),
            Self::ClearLocal(slot) => visit(*slot, Clear),
            Self::AssignLocal(slot)
            | Self::AppendStringLiteralLocal {
                slot,
                value: _,
                discard: _,
            }
            | Self::StoreGlobalSloppy { slot, name: _ }
            | Self::StoreLocalOrGlobalSloppy { slot, name: _ } => visit(*slot, ObserveWrite),
            Self::LoadIdentWith {
                name: _,
                slot,
                is_strict: _,
            }
            | Self::TypeofIdentWith { name: _, slot }
            | Self::DeleteIdentWith { name: _, slot } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveRead);
                }
            }
            Self::ResolveIdentWith {
                name: _,
                slot,
                object_slot,
            } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveRead);
                }
                visit(*object_slot, ObserveWrite);
            }
            Self::LoadResolvedIdentWith {
                name: _,
                slot,
                object_slot,
                is_strict: _,
            } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveRead);
                }
                visit(*object_slot, ObserveRead);
            }
            Self::StoreIdentWith {
                name: _,
                slot,
                is_strict: _,
            } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveWrite);
                }
            }
            Self::StoreResolvedIdentWith {
                name: _,
                slot,
                object_slot,
                is_strict: _,
            } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveWrite);
                }
                visit(*object_slot, ObserveRead);
            }
            Self::GetPropNamed {
                key: _,
                name: _,
                cache,
            } => {
                if let Some(slot) = cache.local_slot() {
                    visit(slot, ObserveRead);
                }
            }
            Self::GetPropIndex(encoded) => {
                if let (_, Some(slot)) = decode_index_receiver(*encoded) {
                    visit(slot, ObserveRead);
                }
            }
            Self::SetPropNamed {
                key: _,
                name: _,
                cache,
                is_strict: _,
            } => {
                if let Some(slot) = cache.as_ref().and_then(|c| c.local_slot()) {
                    visit(slot, ObserveRead);
                }
            }
            Self::AsyncIteratorComplete { done_slot } | Self::IteratorRest { done_slot } => {
                visit(*done_slot, ObserveWrite)
            }
            Self::IteratorStep {
                iterator_slot,
                next_slot,
                done_slot,
            } => {
                visit(*iterator_slot, ObserveRead);
                visit(*next_slot, ObserveRead);
                visit(*done_slot, ObserveWrite);
            }
            Self::ObjectRestExcluding { excluded } => {
                for item in excluded {
                    if let ObjectRestExclusion::Local(slot) = *item {
                        visit(slot, ObserveRead);
                    }
                }
            }
            Self::YieldDelegate {
                iterator_slot,
                next_slot,
                async_delegate: _,
            } => {
                visit(*iterator_slot, ObserveWrite);
                visit(*next_slot, ObserveWrite);
            }
            Self::FreshIterationScope(slots) => {
                for &slot in slots {
                    visit(slot, Clear);
                }
            }
            Self::EnterTry {
                catch: _,
                finally: _,
                end: _,
                catch_scope,
                cleanup_slots,
            } => {
                for &slot in cleanup_slots {
                    visit(slot, Clear);
                }
                if let Some(CatchScope::Clear { slots }) = catch_scope {
                    for &slot in slots {
                        visit(slot, Clear);
                    }
                }
            }
            Self::LoadConst(_)
            | Self::LoadThis
            | Self::LoadNewTarget
            | Self::AppendStringLiteralGlobal {
                name: _,
                value: _,
                is_strict: _,
                discard: _,
            }
            | Self::DefineGlobalVar(_)
            | Self::LoadGlobal(_)
            | Self::StoreGlobalStrict(_)
            | Self::TypeofGlobal(_)
            | Self::EnterWith
            | Self::ExitWith
            | Self::Pop
            | Self::Dup
            | Self::NewArray { elements: _ }
            | Self::NewConstArray(_)
            | Self::ExtendArray { elements: _ }
            | Self::NewTemplateObject {
                site: _,
                cooked: _,
                raw: _,
            }
            | Self::NewRegExp {
                pattern: _,
                flags: _,
            }
            | Self::NewObjectLiteral
            | Self::NewObjectDataLiteral { shape: _ }
            | Self::EnterDisposableScope
            | Self::RegisterDisposable
            | Self::RegisterAsyncDisposable
            | Self::DisposeScope
            | Self::DisposeAsyncStep
            | Self::DisposeAsyncRejected
            | Self::SetComputedFunctionName(_)
            | Self::DefineObjectProperty(_)
            | Self::CopyObjectSpread
            | Self::EnumerateKeys { cache: _ }
            | Self::ForInKeyIsEnumerable
            | Self::GetIterator
            | Self::GetAsyncIterator
            | Self::RequireObjectCoercible
            | Self::GetProp
            | Self::SetProp { is_strict: _ }
            | Self::GetPrivate(_)
            | Self::SetPrivate(_)
            | Self::PrivateIn(_)
            | Self::DeleteProp { is_strict: _ }
            | Self::DeleteIdent(_)
            | Self::RequireCallable
            | Self::Call(_)
            | Self::CallDirectEval {
                argc: _,
                is_strict: _,
            }
            | Self::CallSpread
            | Self::CallDirectEvalSpread { is_strict: _ }
            | Self::IteratorClose { swallow: _ }
            | Self::New(_)
            | Self::NewSpread
            | Self::NewFunction {
                name: _,
                has_name_binding: _,
                params: _,
                local_names: _,
                lexical_captures: _,
                bytecode: _,
                constructable: _,
                is_strict: _,
                lexical_this: _,
                lexical_arguments: _,
                is_generator: _,
                is_async: _,
                source_text: _,
            }
            | Self::NewClass { definition: _ }
            | Self::BeginClass { has_heritage: _ }
            | Self::DefineClassElement {
                index: _,
                computed_key: _,
            }
            | Self::FinishClass
            | Self::SuperGet { key: _ }
            | Self::SuperReference
            | Self::SuperGetComputed
            | Self::SuperSet {
                key: _,
                is_strict: _,
            }
            | Self::SuperSetComputed { is_strict: _ }
            | Self::SuperMethod { key: _ }
            | Self::SuperMethodComputed
            | Self::CallResolved(_)
            | Self::CallResolvedGuardedMathUnary
            | Self::CallResolvedSpread
            | Self::SuperCall(_)
            | Self::SuperCallSpread
            | Self::Typeof
            | Self::ToString
            | Self::ToPropertyKey
            | Self::ToPropertyKeyForAccess
            | Self::ToNumeric
            | Self::Unary(_)
            | Self::Update(_)
            | Self::Binary(_)
            | Self::Jump(_)
            | Self::JumpIfFalse(_)
            | Self::JumpIfTrue(_)
            | Self::JumpIfNotNullish(_)
            | Self::AbruptJump(_)
            | Self::ExitTry
            | Self::BeginFinally(_)
            | Self::EndFinally
            | Self::Return
            | Self::Throw
            | Self::ThrowReferenceError(_)
            | Self::FunctionPrologueEnd
            | Self::Yield
            | Self::Await
            | Self::ImportCall { has_options: _ }
            | Self::ImportMeta
            | Self::SetPropIndex {
                index: _,
                is_strict: _,
            }
            | Self::BindingBoundary {
                event: _,
                cleanup: _,
            } => {}
        }
    }
}
