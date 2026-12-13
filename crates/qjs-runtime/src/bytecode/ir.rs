//! The bytecode IR: the `Op` instruction set, `Local` slot metadata, and
//! `Bytecode`, the compiled form of one script or function body.
//!
//! A `Bytecode`'s code, constants and locals do not change once it is built,
//! and it is shared behind `Rc`. Everything else it holds is derived from
//! them: per-call facts precomputed at construction (`cached_*`), each
//! accelerator tier's program in a `OnceCell` filled on first use (a cached
//! `None` or empty list records a refusal), and per-body storage pools.
//!
//! Jump operands are absolute indices into `code`, and the tiers record
//! those indices in their own programs. Nothing may insert or remove an
//! instruction after construction; a lowered stream (`virtual_object`) keeps
//! the original offsets one-for-one.

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use qjs_ast::{BinaryOp, FunctionParams, ObjectPropertyKind, UnaryOp, UpdateOp};

#[cfg(test)]
use crate::ObjectRef;
use crate::{JsString, Value, value::ObjectLiteralShape};

pub(super) use super::enumerate_keys_cache::EnumerateKeysCache;
pub(super) use super::linked_code::PropertyNameId;
use super::linked_code::{AtomLinks, IcDomainGuard, PropertyNamePool};
pub(super) use super::named_property_cache::NamedPropertyCache;

/// Packs a statically indexed property read together with an optional local
/// receiver slot. The packed form is available only when the host word has a
/// spare upper half; callers must retain the ordinary stack receiver when
/// this returns `None`.
pub(super) fn encode_index_receiver(index: usize, local_slot: Option<usize>) -> Option<usize> {
    if index > u32::MAX as usize {
        return None;
    }
    let Some(local_slot) = local_slot else {
        return Some(index);
    };
    if usize::BITS <= u32::BITS {
        return None;
    }
    local_slot
        .checked_add(1)
        .and_then(|slot| slot.checked_shl(u32::BITS))
        .map(|slot| slot | index)
}

/// Unpacks the index and optional fused local receiver encoded by
/// [`encode_index_receiver`]. Keeping this beside the IR definition prevents
/// compiler, VM, and analysis consumers from drifting on the bit layout.
pub(super) fn decode_index_receiver(encoded: usize) -> (usize, Option<usize>) {
    if usize::BITS > u32::BITS {
        let encoded_slot = encoded >> u32::BITS;
        (encoded & u32::MAX as usize, encoded_slot.checked_sub(1))
    } else {
        (encoded, None)
    }
}

#[derive(Clone, Debug)]
pub(super) enum Op {
    LoadConst(usize),
    LoadLocal(usize),
    LoadLocalOrUndefined(usize),
    LoadThis,
    LoadNewTarget,
    AppendStringLiteralLocal {
        slot: usize,
        value: JsString,
        /// Set where the appended value is unobservable, so the opcode leaves
        /// nothing on the operand stack. Keeping the result out of a completion
        /// temporary is what lets the next append reuse the buffer in place.
        discard: bool,
    },
    AppendStringLiteralGlobal {
        name: String,
        value: JsString,
        is_strict: bool,
        discard: bool,
    },
    StoreLocal(usize),
    AssignLocal(usize),
    ClearLocal(usize),
    DefineGlobalVar(String),
    LoadGlobal(String),
    StoreGlobalStrict(String),
    StoreGlobalSloppy {
        slot: usize,
        name: String,
    },
    StoreLocalOrGlobalSloppy {
        slot: usize,
        name: String,
    },
    TypeofGlobal(String),
    /// Pushes the with-object on top of the with-object stack. The object is
    /// popped from the operand stack. Used when entering a `with` body.
    EnterWith,
    /// Pops the innermost with-object off the with-object stack. Used when
    /// leaving a `with` body (normally or via break/continue/return).
    ExitWith,
    /// Loads an identifier from inside a `with` body: consults the with-object
    /// stack (honoring `Symbol.unscopables` and the prototype chain) first, then
    /// falls back to the local slot when present, otherwise the global scope.
    LoadIdentWith {
        name: String,
        slot: Option<usize>,
        /// Strict-mode flag of the reading code: GetBindingValue throws a
        /// ReferenceError (rather than yielding undefined) when the with-object
        /// no longer has the binding. Compile-time because a nested strict
        /// function reads a binding from an enclosing sloppy `with`.
        is_strict: bool,
    },
    /// Resolves an identifier assignment target inside a `with` body before
    /// the RHS runs. Stores the selected with-object, or undefined when the
    /// assignment should fall back to the ordinary lexical/global target.
    ResolveIdentWith {
        name: String,
        slot: Option<usize>,
        object_slot: usize,
    },
    /// Loads from the target previously captured by `ResolveIdentWith`.
    LoadResolvedIdentWith {
        name: String,
        slot: Option<usize>,
        object_slot: usize,
        is_strict: bool,
    },
    /// Stores to an identifier from inside a `with` body, mirroring
    /// `LoadIdentWith` resolution. `is_strict` selects strict vs sloppy global
    /// store semantics for the fallback.
    StoreIdentWith {
        name: String,
        slot: Option<usize>,
        is_strict: bool,
    },
    /// Stores to the target previously captured by `ResolveIdentWith`.
    StoreResolvedIdentWith {
        name: String,
        slot: Option<usize>,
        object_slot: usize,
        is_strict: bool,
    },
    /// `typeof name` from inside a `with` body, never throwing for an unresolved
    /// name. Mirrors `LoadIdentWith` resolution.
    TypeofIdentWith {
        name: String,
        slot: Option<usize>,
    },
    Pop,
    Dup,
    NewArray {
        elements: Vec<ArrayElementKind>,
    },
    NewConstArray(Rc<[Value]>),
    ExtendArray {
        elements: Vec<ArrayElementKind>,
    },
    NewTemplateObject {
        site: usize,
        cooked: Vec<Option<JsString>>,
        raw: Vec<JsString>,
    },
    /// Allocates a RegExp literal directly through the realm's `%RegExp%`
    /// intrinsic (`RegExpCreate`), never resolving the mutable global `RegExp`
    /// binding.
    NewRegExp {
        pattern: JsString,
        flags: JsString,
    },
    NewObjectLiteral,
    /// Allocates a plain object whose data-property keys are fully known at
    /// compile time. Values are evaluated left-to-right and consumed from the
    /// stack; the shared shape avoids per-object key lookup and order storage.
    NewObjectDataLiteral {
        shape: Rc<ObjectLiteralShape>,
    },
    /// Opens a `using` disposal scope: subsequent register ops add to it until
    /// the matching `DisposeScope`.
    EnterDisposableScope,
    /// Registers the value on top of the stack (a `using` initializer result,
    /// left in place) as a disposable resource in the current scope: resolves
    /// `Symbol.dispose` once. `null`/`undefined` are ignored; a non-object or a
    /// missing/non-callable `dispose` is a TypeError.
    RegisterDisposable,
    /// Registers an `await using` initializer result in the current scope:
    /// resolves `Symbol.asyncDispose` first, falling back to `Symbol.dispose`.
    RegisterAsyncDisposable,
    /// Closes the current (sync) disposal scope, disposing its resources
    /// LIFO. A dispose failure while a throw is already propagating is
    /// wrapped in a `SuppressedError`.
    DisposeScope,
    /// Advances the current `await using` scope's disposal to its next await.
    /// Pushes `[value, true]` when the finally must await `value` before
    /// stepping again, or `[false]` once the scope is disposed and closed.
    DisposeAsyncStep,
    /// Pops the error an awaited async dispose rejected with and chains it
    /// into the enclosing finalizer's completion like a sync dispose failure.
    DisposeAsyncRejected,
    /// Names an anonymous object-literal function/accessor from its computed
    /// key. Stack (unchanged): `[..., key, function]`. A symbol key yields
    /// `[description]`; accessors are prefixed with `get `/`set `.
    SetComputedFunctionName(ComputedNameKind),
    DefineObjectProperty(ObjectPropertyMeta),
    CopyObjectSpread,
    EnumerateKeys {
        cache: EnumerateKeysCache,
    },
    ForInKeyIsEnumerable,
    /// Reads a statically named string property without materializing the key
    /// as an operand-stack value or allocating an owned string at runtime.
    /// `key` is the symbolic name; `name` is its index in the body's property
    /// name pool, which the interpreter resolves to a linked atom.
    GetPropNamed {
        key: Rc<str>,
        name: PropertyNameId,
        cache: NamedPropertyCache,
    },
    /// Reads a computed numeric-literal property without materializing the
    /// number as an operand-stack value. Dense arrays and typed arrays can use
    /// the index directly; every other receiver retains ordinary property-get
    /// semantics through the canonical decimal string key. On 64-bit hosts,
    /// the upper 32 bits may encode a fused local receiver slot.
    GetPropIndex(usize),
    /// Replaces an iterable on the stack with its iterator object.
    GetIterator,
    /// Replaces an iterable on the stack with its async iterator object,
    /// following GetIterator(obj, async): looks up `Symbol.asyncIterator`, and
    /// when absent wraps the sync iterator via CreateAsyncFromSyncIterator. Used
    /// by `for await ... of`.
    GetAsyncIterator,
    /// Processes the awaited result of an async iterator `next()` call (the
    /// result object is on top of the stack after an `Op::Await`). Validates it
    /// is an object, records `done` in `done_slot`, and pushes the `value`. Used
    /// by `for await ... of`.
    AsyncIteratorComplete {
        done_slot: usize,
    },
    /// Advances the iterator in `iterator_slot` using `next_slot` and pushes
    /// the step value (or undefined when exhausted). The boolean local at
    /// `done_slot` records whether the iterator is done; it is also set when
    /// the step itself fails, so abrupt completions skip the close.
    IteratorStep {
        iterator_slot: usize,
        next_slot: usize,
        done_slot: usize,
    },
    /// Pops a `next` method and an iterator and pushes an array of the
    /// remaining iterator values, honoring and updating `done_slot`.
    IteratorRest {
        done_slot: usize,
    },
    /// Replaces a value on the stack with an object holding its remaining
    /// own enumerable string-keyed properties, excluding the listed keys.
    ObjectRestExcluding {
        excluded: Vec<ObjectRestExclusion>,
    },
    /// Throws a TypeError when the top of the stack is undefined or null.
    RequireObjectCoercible,
    GetProp,
    SetProp {
        is_strict: bool,
    },
    /// Writes a statically named property from `[object, value]`, avoiding the
    /// temporary key/local sequence and runtime ToPropertyKey coercion used by
    /// computed assignment. Leaves the assigned value on the stack.
    SetPropNamed {
        key: Rc<str>,
        name: PropertyNameId,
        cache: Option<NamedPropertyCache>,
        is_strict: bool,
    },
    /// Reads a private member `obj.#name`: pops the object, resolves `#name`
    /// against the current home object's private environment, and pushes the
    /// field value, the shared method, or the result of the getter. Throws a
    /// TypeError when the object lacks the private name's brand.
    GetPrivate(String),
    /// Writes a private member `obj.#name = value`: pops the value and object,
    /// stores the field or runs the setter. Throws a TypeError when the object
    /// lacks the brand or the member is read-only (method/getter-only).
    SetPrivate(String),
    /// Evaluates `#name in obj`: pops the object and pushes a boolean brand
    /// check. Never throws.
    PrivateIn(String),
    /// `delete obj[key]`. In strict mode a failed deletion of a
    /// non-configurable property throws a TypeError instead of returning false.
    DeleteProp {
        is_strict: bool,
    },
    /// `delete identifier` in non-strict mode: attempts to delete the binding
    /// from the global object. Returns false for non-configurable or
    /// undeletable bindings (var declarations), true if successfully deleted.
    DeleteIdent(String),
    /// `delete identifier` inside a `with` body in non-strict mode: consults
    /// the with-object stack first, then falls back to global deletion.
    DeleteIdentWith {
        name: String,
        slot: Option<usize>,
    },
    /// Throws a TypeError when the top stack value is not callable. Tagged
    /// templates use this after resolving the tag and before evaluating
    /// substitutions.
    RequireCallable,
    Call(usize),
    CallDirectEval {
        argc: usize,
        is_strict: bool,
    },
    CallSpread,
    CallDirectEvalSpread {
        is_strict: bool,
    },
    /// Pops an iterator and calls its `return` method when present. With
    /// `swallow` set, errors from the close are ignored (the close happens
    /// while another abrupt completion is already propagating).
    IteratorClose {
        swallow: bool,
    },
    New(usize),
    NewSpread,
    NewFunction {
        name: Option<JsString>,
        has_name_binding: bool,
        params: Rc<FunctionParams>,
        local_names: Rc<Vec<String>>,
        lexical_captures: Vec<(String, usize)>,
        bytecode: Rc<Bytecode>,
        constructable: bool,
        is_strict: bool,
        lexical_this: bool,
        lexical_arguments: bool,
        is_generator: bool,
        is_async: bool,
        /// The function's original source text (for `Function.prototype
        /// .toString`), or `None` to fall back to the `[native code]` form.
        source_text: Option<JsString>,
    },
    /// Builds a class constructor function object, wires its `prototype` and
    /// `constructor` properties, and installs prototype methods. Pushes the
    /// constructor function value. The definition is shared so this cold,
    /// variable-sized payload does not determine the size of every opcode.
    NewClass {
        definition: Rc<ClassDefinition>,
    },
    /// Resolves heritage before evaluating computed keys.
    BeginClass {
        has_heritage: bool,
    },
    /// Installs one element after its enclosing key expression completes.
    DefineClassElement {
        index: usize,
        computed_key: bool,
    },
    /// Initializes the class name and runs static initialization in source order.
    FinishClass,
    /// Reads `super.<key>`: looks the property up on the current method's home
    /// object prototype, using `this` as the receiver. Pushes the value.
    SuperGet {
        key: String,
    },
    /// Captures the current super receiver and lookup base for `super[expr]`
    /// before evaluating the computed key expression. Pushes
    /// `[receiver, lookup_base]`.
    SuperReference,
    /// Reads `super[expr]`: pops the key from the stack, then behaves like
    /// `SuperGet` using the previously captured `[receiver, lookup_base]`.
    SuperGetComputed,
    /// Writes `super.<key> = value`: pops the value, resolves the current
    /// home object's prototype as the target, and uses current `this` as the
    /// receiver. Pushes the assigned value.
    SuperSet {
        key: String,
        is_strict: bool,
    },
    /// Writes `super[expr] = value`: pops value then key, then behaves like
    /// `SuperSet`.
    SuperSetComputed {
        is_strict: bool,
    },
    /// Loads `super.<key>` as a method, pushing the current `this` (receiver)
    /// then the resolved callee, so a following `CallResolved` invokes it with
    /// the right receiver.
    SuperMethod {
        key: String,
    },
    /// Like `SuperMethod` but pops the computed key and previously captured
    /// `[receiver, lookup_base]` from the stack first.
    SuperMethodComputed,
    /// Calls a pre-resolved callee. The stack holds `[receiver, callee,
    /// args...]`; pops the arguments, callee, and receiver, then calls.
    CallResolved(usize),
    /// A one-argument `Math.<unary>(argument)` call site. The receiver,
    /// property read, and argument are still evaluated normally; execution
    /// bypasses generic call setup only when the live callee is a supported
    /// native unary-Math function and the live argument is already a Number.
    CallResolvedGuardedMathUnary,
    /// Like `CallResolved` but takes the arguments from an array on the stack:
    /// `[receiver, callee, args_array]`.
    CallResolvedSpread,
    /// Calls the super constructor with the given fixed argument count, binds
    /// the result as `this`, and pushes it. Enforces the derived-constructor
    /// `this` TDZ.
    SuperCall(usize),
    /// Like `SuperCall` but takes the arguments from an array on the stack.
    SuperCallSpread,
    Typeof,
    ToString,
    ToPropertyKey,
    /// Normalizes a computed member-assignment key exactly once while retaining
    /// canonical numeric array indices as numbers. Primitive number-to-string
    /// conversion is unobservable, so GetProp/SetProp may consume the numeric
    /// form directly on dense arrays and defer conversion on other receivers.
    /// Object keys and all other primitives still become ordinary property-key
    /// values here, preserving observable coercion and reuse semantics.
    ToPropertyKeyForAccess,
    ToNumeric,
    Unary(UnaryOp),
    Update(UpdateOp),
    Binary(BinaryOp),
    Jump(usize),
    JumpIfFalse(usize),
    JumpIfTrue(usize),
    JumpIfNotNullish(usize),
    /// A break/continue that leaves at least one protected region (every
    /// other one becomes a plain `Jump` when the code is finalized). It
    /// carries no value and is emitted at statement level, so the operand
    /// stack is at each exited region's entry depth. The VM pops the exited
    /// regions up to the first with a finally block, stages the jump for it,
    /// and `EndFinally` resumes the jump.
    AbruptJump(usize),
    /// Creates fresh upvalue cells for per-iteration bindings in
    /// `for (let/const ...)` loops. Closures created after this point capture
    /// independent copies of the listed slots, so each iteration has its own
    /// binding.
    FreshIterationScope(Vec<usize>),
    /// Starts a protected region at the operand-stack depth it records.
    /// `end` is exclusive and includes its catch body; abrupt jumps retaining
    /// this region must not pop its handler. Regions nest properly.
    EnterTry {
        catch: Option<usize>,
        finally: Option<usize>,
        end: usize,
        catch_scope: Option<CatchScope>,
        cleanup_slots: Vec<usize>,
    },
    ExitTry,
    /// Opens a finalizer with its own pending completion, retained on suspension.
    BeginFinally(usize),
    EndFinally,
    Return,
    Throw,
    /// Throws a `ReferenceError` with the given message at runtime, without
    /// evaluating any operands. Emitted for `delete super.x` / `delete
    /// super[expr]`: deleting a SuperReference is a runtime ReferenceError and
    /// the property-key expression is never evaluated.
    ThrowReferenceError(String),
    /// Marks the boundary between parameter instantiation and the function body.
    /// Emitted once per function, after the parameter-binding prologue. Ordinary
    /// function and script runs treat it as a no-op; when starting a generator or
    /// async generator the VM runs to this op and suspends, so a parameter-binding
    /// error throws synchronously at the call (before the generator object is
    /// created) per `FunctionDeclarationInstantiation`.
    FunctionPrologueEnd,
    /// Suspends a generator body, yielding the value on top of the stack. When
    /// the generator is resumed, the resume value (or an injected
    /// return/throw completion) is delivered at this point.
    Yield,
    /// Suspends an async function or async generator body at an `await`,
    /// awaiting the value on top of the stack. Distinct from `Op::Yield` so an
    /// async generator can tell a consumer-facing `yield` (driven by
    /// next/return/throw) apart from an `await` (driven by a promise reaction).
    /// Plain generators never emit this op; plain async functions treat
    /// `Await` and `Yield` suspensions identically.
    Await,
    /// Delegates to an inner iterable (`yield* expr`) per ES2023 14.4.14. The
    /// iterable is on top of the stack on first entry; the op gets its
    /// iterator and `next` method (stored in the two slots so they survive a
    /// suspension), then drives the inner iterator: each non-done inner result
    /// suspends the OUTER generator yielding that result object unwrapped, and
    /// an `next`/`return`/`throw` resume is forwarded to the inner iterator.
    /// When the inner iterator is done the op leaves the inner result's `value`
    /// on the stack as the `yield*` expression value and execution continues.
    YieldDelegate {
        iterator_slot: usize,
        next_slot: usize,
        async_delegate: bool,
    },
    /// Dynamic `import(specifier)`. The specifier value is on top of the stack
    /// (and the options argument below it when `has_options` is set). Coerces
    /// the specifier to a string, builds a Promise capability, schedules a host
    /// load job, and leaves the capability's promise on the stack. A coercion
    /// failure rejects the promise rather than throwing (IfAbruptRejectPromise).
    ImportCall {
        has_options: bool,
    },
    /// `import.meta`. Only meaningful in module code; reported as a SyntaxError
    /// in a script (where no module host is installed).
    ImportMeta,
    /// Writes a computed numeric-literal property from `[object, value]`
    /// without materializing or coercing the key. Dense ordinary arrays and
    /// typed arrays can store the index directly; every other receiver falls
    /// back to ordinary `[[Set]]` with the canonical decimal string key. Leaves
    /// the assigned value on the stack. Keep new opcodes appended so existing
    /// hot dispatch discriminants stay stable.
    SetPropIndex {
        index: usize,
        is_strict: bool,
    },
    /// Explicit scope/reference checkpoint. Side tables are read only here;
    /// insertion and every PC-bearing map are relocated before lowering.
    BindingBoundary {
        event: Option<usize>,
        cleanup: bool,
    },
}

#[path = "ir/slot_access.rs"]
mod slot_access;
pub(in crate::bytecode) use slot_access::backward_branch_loop_span;

pub(super) use slot_access::LocalSlotAccess;

pub(super) use super::ir_class::{
    ClassConstructorDef, ClassDefinition, ClassElementDef, ClassFieldDef, ClassFieldInitializerDef,
    ClassMemberKeyDef, ClassMethodDef, ClassMethodKind, ClassPrivateElementDef,
    ClassStaticBlockDef,
};

#[derive(Clone, Debug)]
pub(super) enum ArrayElementKind {
    Expr,
    Elision,
    Spread,
}

/// How to derive an anonymous function's name from a computed property key.
#[derive(Clone, Copy, Debug)]
pub(super) enum ComputedNameKind {
    /// Data property or method: the key name verbatim.
    Plain,
    /// Getter accessor: `get ` prefix.
    Getter,
    /// Setter accessor: `set ` prefix.
    Setter,
}

/// Per-property metadata for an object literal definition.
#[derive(Clone, Copy, Debug)]
pub(super) struct ObjectPropertyMeta {
    pub(super) kind: ObjectPropertyKind,
    /// Set for the `{ __proto__: expr }` prototype special form (Annex B.3.1).
    pub(super) is_proto_setter: bool,
}

#[derive(Clone, Debug)]
pub(super) enum CatchScope {
    Clear { slots: Vec<usize> },
}

#[derive(Clone, Debug)]
pub(super) struct Local {
    pub(super) name: String,
    /// Compiler-owned scratch storage. These slots never participate in a
    /// JavaScript environment record, even when their containing bytecode is
    /// global code or has a dynamic-scope compatibility map.
    pub(super) compiler_temporary: bool,
    pub(super) hoisted: bool,
    pub(super) hoisted_function: bool,
    pub(super) parameter: bool,
    pub(super) catch_binding: bool,
    pub(super) mutable: bool,
    pub(super) from_env: bool,
    pub(super) sloppy_global_fallback: bool,
}

impl Local {
    /// Whether this slot is an outer binding received through
    /// `Function.upvalues`. Function parameters and body `var` bindings are
    /// also carry `from_env` for compatibility entry, so that flag alone cannot
    /// identify an indexed upvalue. Static synchronous entry seeds raw parameters
    /// directly, before creating this activation's captured cells.
    pub(super) fn is_received_upvalue(&self) -> bool {
        self.from_env && !self.parameter && !self.hoisted
    }
}

#[derive(Clone, Debug)]
pub(super) struct DirectLeafTemplate {
    pub(super) num_registers: u16,
    pub(super) uses_this: bool,
    pub(super) reads_new_target: bool,
    pub(super) creates_closures: bool,
    pub(super) has_sloppy_global_fallback: bool,
    pub(super) contiguous_param_base: u16,
    pub(super) has_dynamic_high_locals: bool,
    /// True when every authoritative local is initialized at entry and no
    /// `ClearLocal` exists, so `local_init_mask` never mutates at runtime.
    pub(super) static_active_base: bool,
    pub(super) static_active_safe: bool,
    pub(super) written_ranges_hi: u64,
    pub(super) base_exec_flags: u32,
    pub(super) written_range_count: u8,
    pub(super) param_count: u16,
    pub(super) param_slots: Box<[u16]>,
    pub(super) received_upvalues: Box<[(u16, u16)]>,
    pub(super) received_upvalue_mask: u128,
    pub(super) initialized_mutable_cells: u128,
    pub(super) local_init_mask: u128,
    pub(super) fast_read_locals: u128,
    pub(super) fast_store_locals: u128,
    pub(super) fast_assign_locals: u128,
    pub(super) base_authoritative_slots: u128,
    pub(super) all_locals_mask: u128,
    pub(super) fast_local_flags: u8,
    pub(super) can_skip_references: bool,
    pub(super) full_frame_direct_mutable_eligible: bool,
    pub(super) is_global_isolated: bool,
    /// True when this direct-leaf function has 1..=8 received upvalues all
    /// `< 64`, contains a backward-branch loop whose span reads at least one
    /// received upvalue, and that loop span performs no global-binding writes
    /// or allocation/construct/iteration/exception ops. Admits segment-scoped
    /// `PROMOTED_RO_UPVALUES` promotion when classified
    /// `FAST_CALL_READONLY_UPVALUES`.
    pub(super) promote_ro_upvalues: bool,
    /// True when this direct-leaf function has no received upvalues and
    /// contains a backward-branch loop mutating unresolved globals. Admits
    /// depth-0 `PROMOTE_EXTRA_GLOBALS` numeric global slot promotion.
    pub(super) promote_extra_globals: bool,
    /// Adaptive saturation counter of mid-segment `PROMOTED_RO_UPVALUES`
    /// demotions on this bytecode; once it reaches [`RO_UPVALUE_DEMOTE_LIMIT`],
    /// RO-upvalue promotion is skipped on future calls to eliminate thrashing.
    pub(super) ro_upvalue_demotes: std::cell::Cell<u8>,
    pub(super) clean_active: super::vm::ActiveFrameCache,
    /// Static `ActiveFrameCache` for `DIRECT_MUTABLE_UPVALUES` calls whose
    /// captured cells are all initialized mutable (`initialized_mutable_slots`
    /// pre-populated, zero per-call copy).
    pub(super) clean_active_init_mutable: super::vm::ActiveFrameCache,
    /// Static `ActiveFrameCache` for `PROMOTED_RO_UPVALUES` calls when all
    /// received upvalues `< 64` are promoted into registers (zero per-call copy).
    pub(super) clean_active_promoted_ro: super::vm::ActiveFrameCache,
}

pub(in crate::bytecode) const RO_UPVALUE_DEMOTE_LIMIT: u8 = 4;

impl DirectLeafTemplate {
    #[inline(always)]
    pub(in crate::bytecode) fn ro_upvalue_promotion_enabled(&self) -> bool {
        self.promote_ro_upvalues && self.ro_upvalue_demotes.get() < RO_UPVALUE_DEMOTE_LIMIT
    }

    #[inline(always)]
    pub(in crate::bytecode) fn note_ro_upvalue_demote(&self, delta: u8) {
        let cur = self.ro_upvalue_demotes.get();
        if cur < RO_UPVALUE_DEMOTE_LIMIT {
            self.ro_upvalue_demotes
                .set(cur.saturating_add(delta).min(RO_UPVALUE_DEMOTE_LIMIT));
        }
    }
}

/// Compiled bytecode for a script.
/// Cached frozen template object keyed by `(site, realm)`.
///
/// Holding a `Weak<RealmState>` prevents a dead realm's allocation address
/// from aliasing a later realm; `Bytecode::clear_all_domain_state` clears the
/// cache on domain switch and `clone_with_fresh_domain_state` starts empty.
#[derive(Clone, Debug)]
pub(crate) struct CachedTemplate {
    pub(super) site: usize,
    pub(crate) realm: std::rc::Weak<crate::context::RealmState>,
    pub(crate) value: Value,
}

#[derive(Clone, Debug)]
pub struct Bytecode {
    pub(super) locals: Vec<Local>,
    local_slots: crate::value::name_hash::NameMap<String, usize>,
    /// The slot compiled for an own `this` local, if the body has one. Frame
    /// setup seeds the receiver here on every call, so it is resolved once
    /// rather than hashed per call.
    /// `Some` when the whole body is `return <literal>`, the shape of a class
    /// field initializer like `x = 0` or `p = null`. A caller can use the value
    /// directly: such a body has no observable effect besides its result.
    constant_return: Option<Value>,
    /// Compiled local slot for each positional parameter. Function bytecode
    /// routes shadowed duplicate positions to hidden compiler temporaries;
    /// only the last occurrence seeds the visible binding. Every executor uses
    /// these positional routes without repeating name-table lookups.
    parameter_slots: Vec<usize>,
    /// Entry-only vectors stay out of the bytecode's hot payload. This one
    /// allocation belongs to the body, not to any of its activations.
    pub(super) binding_plan: Box<super::binding_plan::BindingPlan>,
    pub(super) fast_received_index: [u8; super::frame_bank::FAST_RECEIVED_INDEX_BITS],
    received_upvalue_slots: Vec<usize>,
    /// Whether direct-call frame setup may need per-local upvalue storage for
    /// an outer capture or sloppy global fallback. Module imports are tracked
    /// by `crate::context::ActivationContext` and checked separately at call time.
    has_direct_local_upvalue_routes: bool,
    /// Received-upvalue slots that can share the callee's immutable upvalue
    /// vector for a direct leaf frame. Every admitted slot is below 128 and
    /// its body only reads the cell; writes, clearing, dynamic scope, module
    /// imports, and sloppy-global routes retain owned per-frame storage.
    direct_readonly_received_upvalue_slots: u128,
    /// The same proof without the sloppy-global exclusion: received cells
    /// the body only reads, for an executor that resolves sloppy globals
    /// through the realm rather than through per-frame routes.
    readonly_received_upvalue_slots: u128,
    global_names: Vec<String>,
    global_lexical_names: Vec<String>,
    sloppy_global_assignment_names: Vec<String>,
    /// Whether this bytecode is global script code (top-level scripts and
    /// eval bodies). Global `var`/function bindings live in the realm, and
    /// `this` resolves to the realm global; function bodies resolve `this`
    /// from their own frame.
    pub(super) global_scope: bool,
    /// Whether this bytecode was compiled in strict mode after applying any
    /// source prologue. Direct eval needs this to choose the correct
    /// declaration instantiation environment.
    strict: bool,
    pub(super) reg_code: super::reg_code::RegCode,
    /// The symbolic names of `reg_code`'s named property operands, and their
    /// cached per-domain atom links (`linked_code`).
    pub(super) property_names: PropertyNamePool,
    pub(super) atom_links: AtomLinks,
    pub(super) ic_domain: IcDomainGuard,
    /// Precomputed once after lowering: true iff this body owns any per-domain
    /// or per-realm mutable state (IC sites, global caches, enum caches, or
    /// tagged-template objects).
    pub(super) has_domain_state: bool,
    /// Template objects per (site, realm). Shared by every foreign-domain IC
    /// clone of this body (`Rc`), so a literal yields one object per realm no
    /// matter which clone runs; entries are keyed by realm, never by domain.
    pub(super) template_objects: Rc<RefCell<Vec<CachedTemplate>>>,
    cached_closure_referenced_global_names: Vec<String>,
    cached_written_binding_names: Vec<String>,
    cached_closure_written_binding_names: Vec<String>,
    cached_creates_closures: bool,
    cached_creates_capturing_closures: bool,
    cached_needs_arguments_object: bool,
    cached_reads_arguments: bool,
    cached_contains_direct_eval: bool,
    /// Whether this body contains a `yield`, `yield*` or `await`.
    cached_can_suspend: bool,
    cached_contains_top_level_await: bool,
    cached_contains_with: bool,
    cached_contains_super_operation: bool,
    cached_uses_lexical_this: bool,
    cached_used_local_slots: Box<[bool]>,
    /// Slots a fresh frame seeds with `undefined`, so building one costs a fill
    /// plus these writes instead of a branch per local.
    cached_hoisted_slots: Vec<u32>,
    cached_hoisted_mask: u128,
    cached_mutable_mask: u128,
    /// The authoritative-slot mask for a frame whose environment supplies no
    /// name-keyed binding. Deciding this per local used to ask the environment
    /// about every name on every call.
    cached_authoritative_mask_clean: u128,
    direct_leaf_template: Option<Box<DirectLeafTemplate>>,
    /// The top level of a direct eval's code (not a function inside it).
    direct_eval_code: bool,
}

impl Bytecode {
    /// Clones this `Bytecode` with a freshly instantiated `RegCode` and
    /// `IcDomainGuard` without first cloning `self.reg_code.insts`.
    pub(super) fn clone_with_fresh_reg_code(
        &self,
        reg_code: super::reg_code::RegCode,
        ic_domain: IcDomainGuard,
    ) -> Self {
        Self {
            locals: self.locals.clone(),
            local_slots: self.local_slots.clone(),
            constant_return: self.constant_return.clone(),
            parameter_slots: self.parameter_slots.clone(),
            binding_plan: self.binding_plan.clone(),
            fast_received_index: self.fast_received_index,
            received_upvalue_slots: self.received_upvalue_slots.clone(),
            has_direct_local_upvalue_routes: self.has_direct_local_upvalue_routes,
            direct_readonly_received_upvalue_slots: self.direct_readonly_received_upvalue_slots,
            readonly_received_upvalue_slots: self.readonly_received_upvalue_slots,
            global_names: self.global_names.clone(),
            global_lexical_names: self.global_lexical_names.clone(),
            sloppy_global_assignment_names: self.sloppy_global_assignment_names.clone(),
            global_scope: self.global_scope,
            strict: self.strict,
            reg_code,
            property_names: self.property_names.clone(),
            atom_links: self.atom_links.clone(),
            ic_domain,
            has_domain_state: self.has_domain_state,
            template_objects: self.template_objects.clone(),
            cached_closure_referenced_global_names: self
                .cached_closure_referenced_global_names
                .clone(),
            cached_written_binding_names: self.cached_written_binding_names.clone(),
            cached_closure_written_binding_names: self.cached_closure_written_binding_names.clone(),
            cached_creates_closures: self.cached_creates_closures,
            cached_creates_capturing_closures: self.cached_creates_capturing_closures,
            cached_needs_arguments_object: self.cached_needs_arguments_object,
            cached_reads_arguments: self.cached_reads_arguments,
            cached_contains_direct_eval: self.cached_contains_direct_eval,
            cached_can_suspend: self.cached_can_suspend,
            cached_contains_top_level_await: self.cached_contains_top_level_await,
            cached_contains_with: self.cached_contains_with,
            cached_contains_super_operation: self.cached_contains_super_operation,
            cached_uses_lexical_this: self.cached_uses_lexical_this,
            cached_used_local_slots: self.cached_used_local_slots.clone(),
            cached_hoisted_slots: self.cached_hoisted_slots.clone(),
            cached_hoisted_mask: self.cached_hoisted_mask,
            cached_mutable_mask: self.cached_mutable_mask,
            cached_authoritative_mask_clean: self.cached_authoritative_mask_clean,
            direct_leaf_template: self.direct_leaf_template.clone(),
            direct_eval_code: self.direct_eval_code,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_from_ops(
        constants: Vec<Value>,
        locals: Vec<Local>,
        mut code: Vec<Op>,
        global_scope: bool,
        global_lexical_names: Vec<String>,
        strict: bool,
        is_generator: bool,
        parameter_slots: Option<Vec<usize>>,
        scope_plan: Option<(crate::binding::ScopePlanBuilder, bool)>,
        finalize_ops: impl FnOnce(&mut Self, &mut Vec<Op>),
    ) -> Self {
        let is_function_body = parameter_slots.is_some();
        let is_direct_eval_source = scope_plan.as_ref().is_some_and(|(_, eval)| *eval);
        let parameter_slots = parameter_slots.unwrap_or_else(|| {
            locals
                .iter()
                .enumerate()
                .filter_map(|(slot, local)| local.parameter.then_some(slot))
                .collect()
        });
        let received_upvalue_slots: Vec<usize> = locals
            .iter()
            .enumerate()
            .filter_map(|(slot, local)| local.is_received_upvalue().then_some(slot))
            .collect();
        let has_direct_local_upvalue_routes = locals
            .iter()
            .any(|local| local.is_received_upvalue() || local.sloppy_global_fallback);
        let property_names = PropertyNamePool::assign(&mut code);
        let local_slots = collect_local_slots(&locals);
        let constant_return = match code.as_slice() {
            [Op::LoadConst(index), Op::Return] => constants.get(*index).cloned(),
            _ => None,
        };
        let mut fast_received_index = [u8::MAX; super::frame_bank::FAST_RECEIVED_INDEX_BITS];
        for (idx, &slot) in received_upvalue_slots.iter().enumerate() {
            if slot < super::frame_bank::FAST_RECEIVED_INDEX_BITS && idx < u8::MAX as usize {
                fast_received_index[slot] = idx as u8;
            }
        }
        let mut bytecode = Self {
            local_slots,
            constant_return,
            parameter_slots,
            binding_plan: Box::default(),
            fast_received_index,
            received_upvalue_slots,
            has_direct_local_upvalue_routes,
            direct_readonly_received_upvalue_slots: 0,
            readonly_received_upvalue_slots: 0,
            locals,
            global_names: collect_global_names(&code),
            global_lexical_names,
            sloppy_global_assignment_names: collect_sloppy_global_assignment_names(&code),
            global_scope,
            strict,
            reg_code: super::reg_code::RegCode::default(),
            property_names,
            atom_links: AtomLinks::default(),
            ic_domain: IcDomainGuard::default(),
            has_domain_state: false,
            template_objects: Rc::new(RefCell::new(Vec::new())),
            cached_closure_referenced_global_names: Vec::new(),
            cached_written_binding_names: Vec::new(),
            cached_closure_written_binding_names: Vec::new(),
            cached_creates_closures: false,
            cached_creates_capturing_closures: false,
            cached_needs_arguments_object: false,
            cached_reads_arguments: false,
            cached_contains_direct_eval: false,
            cached_can_suspend: false,
            cached_contains_top_level_await: false,
            cached_contains_with: false,
            cached_contains_super_operation: false,
            cached_uses_lexical_this: false,
            cached_used_local_slots: Box::default(),
            cached_hoisted_slots: Vec::new(),
            cached_hoisted_mask: 0,
            cached_mutable_mask: 0,
            cached_authoritative_mask_clean: 0,
            direct_leaf_template: None,
            direct_eval_code: false,
        };
        bytecode.cached_closure_referenced_global_names =
            bytecode.compute_closure_referenced_global_names(&code);
        bytecode.cached_written_binding_names = bytecode.compute_written_binding_names(&code);
        bytecode.cached_closure_written_binding_names =
            bytecode.compute_closure_written_binding_names(&code);
        bytecode.cached_hoisted_slots = bytecode
            .locals
            .iter()
            .enumerate()
            .filter(|(_, local)| local.hoisted)
            .filter_map(|(slot, _)| u32::try_from(slot).ok())
            .collect();
        bytecode.cached_hoisted_mask = bytecode
            .locals
            .iter()
            .enumerate()
            .take(u128::BITS as usize)
            .fold(0_u128, |mask, (slot, local)| {
                mask | if local.hoisted { 1_u128 << slot } else { 0 }
            });
        bytecode.cached_mutable_mask = bytecode
            .locals
            .iter()
            .enumerate()
            .take(u128::BITS as usize)
            .fold(0_u128, |mask, (slot, local)| {
                mask | if local.mutable { 1_u128 << slot } else { 0 }
            });
        bytecode.cached_creates_closures = bytecode.compute_creates_closures(&code);
        bytecode.cached_creates_capturing_closures =
            bytecode.compute_creates_capturing_closures(&code);
        bytecode.cached_needs_arguments_object = scope_plan.as_ref().map_or_else(
            || bytecode.compute_needs_arguments_object(&code),
            |(scopes, _)| scopes.implicit_arguments.is_some(),
        );
        bytecode.cached_reads_arguments = bytecode.local_slot("arguments").is_some()
            || code
                .iter()
                .any(|op| matches!(op, Op::LoadGlobal(name) if name == "arguments"));
        bytecode.cached_contains_direct_eval = code.iter().any(|op| {
            matches!(
                op,
                Op::CallDirectEval { .. } | Op::CallDirectEvalSpread { .. }
            )
        });
        bytecode.cached_can_suspend = code
            .iter()
            .any(|op| matches!(op, Op::Yield | Op::Await | Op::YieldDelegate { .. }));
        bytecode.cached_contains_top_level_await = code.iter().any(|op| matches!(op, Op::Await));
        bytecode.cached_contains_with = code
            .iter()
            .any(|op| matches!(op, Op::EnterWith | Op::ExitWith));
        bytecode.cached_contains_super_operation = code.iter().any(|op| {
            matches!(
                op,
                Op::SuperCall(_)
                    | Op::SuperCallSpread
                    | Op::SuperGet { .. }
                    | Op::SuperReference
                    | Op::SuperGetComputed
                    | Op::SuperSet { .. }
                    | Op::SuperSetComputed { .. }
                    | Op::SuperMethod { .. }
                    | Op::SuperMethodComputed
            )
        });
        bytecode.cached_uses_lexical_this = bytecode.compute_uses_lexical_this(&code);
        bytecode.cached_used_local_slots = (0..bytecode.locals.len())
            .map(|slot| code.iter().any(|op| op_touches_local_slot(op, slot)))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        bytecode.readonly_received_upvalue_slots =
            bytecode.compute_readonly_received_upvalue_slots(&code);
        bytecode.direct_readonly_received_upvalue_slots = if bytecode
            .locals
            .iter()
            .any(|local| local.sloppy_global_fallback)
        {
            0
        } else {
            bytecode.readonly_received_upvalue_slots
        };
        *bytecode.binding_plan = super::binding_plan::BindingPlan::compile(&bytecode, &code);
        let (scopes, eval) = scope_plan.unwrap_or_default();
        bytecode.install_scope_plan(scopes, eval, code.len());
        super::binding_captures::link_children(&mut code, &bytecode.locals, global_scope);
        finalize_ops(&mut bytecode, &mut code);
        bytecode.binding_plan.compute_escaping_slots(
            &code,
            &bytecode.locals,
            is_function_body,
            is_direct_eval_source,
        );
        for op in &mut code {
            if let Op::FreshIterationScope(slots) = op {
                slots.retain(|&slot| {
                    bytecode.locals.get(slot).is_some_and(|local| {
                        bytecode.binding_plan.slot_may_escape_to_cell(slot, local)
                    })
                });
            }
        }
        bytecode
            .binding_plan
            .compute_preinit_non_tdz_slots(&code, &bytecode.locals, is_generator);
        bytecode.cached_authoritative_mask_clean = bytecode.compute_authoritative_mask_clean();
        let elide_prologue_end = !is_generator
            && bytecode.binding_plan.arguments_body_copy.is_none()
            && bytecode
                .binding_plan
                .prologue_end
                .is_some_and(|prologue_pc| {
                    // Decided on pre-lowering pcs while `enter_function_body`
                    // reads the lowered pc. Safe because an unsplit body has
                    // `variable_target == 0` in every scope, so a peephole that
                    // skips the op after the prologue cannot change the answer.
                    // When `prologue_pc == 0`, zero ops execute between frame
                    // entry and `FunctionPrologueEnd`, so frame-entry
                    // `link_frame_write_capabilities` already saw the exact
                    // same `local_upvalues` and `enter_function_body` is a no-op.
                    let body_var_target_zero = bytecode
                        .binding_plan
                        .pc_scopes
                        .get(prologue_pc + 1)
                        .is_none_or(|scope| {
                            bytecode.binding_plan.scopes[scope.0].variable_target.0 == 0
                        });
                    let no_prologue_write_link = prologue_pc == 0
                        || bytecode.parameter_slots.is_empty()
                        || !bytecode.cached_creates_capturing_closures;
                    body_var_target_zero
                        && no_prologue_write_link
                        && (!bytecode.cached_contains_direct_eval || prologue_pc == 0)
                });
        let static_proof = super::reg_lower::StaticLocalProof::compute(
            &bytecode.locals,
            &bytecode.binding_plan,
            is_function_body,
            bytecode.global_scope,
            is_direct_eval_source,
            bytecode.cached_contains_direct_eval,
            bytecode.cached_contains_with,
        );
        bytecode.reg_code = super::reg_lower::verify_and_lower(
            code,
            &mut bytecode.binding_plan,
            &bytecode.locals,
            bytecode.global_scope,
            constants,
            elide_prologue_end,
            &static_proof,
        );
        bytecode.has_domain_state = !bytecode.reg_code.named_get_sites().is_empty()
            || !bytecode.reg_code.named_set_sites().is_empty()
            || !bytecode.reg_code.global_caches().is_empty()
            || !bytecode.reg_code.local_global_caches.is_empty()
            || !bytecode.reg_code.enum_caches.is_empty()
            || !bytecode.reg_code.templates.is_empty();
        bytecode.direct_leaf_template = bytecode.compute_direct_leaf_template();
        bytecode
    }

    #[inline(always)]
    pub(super) fn constants(&self) -> &[Value] {
        self.reg_code.insts.constants()
    }

    #[inline(always)]
    pub(super) fn direct_leaf_template(&self) -> Option<&DirectLeafTemplate> {
        self.direct_leaf_template.as_deref()
    }

    pub(super) fn refresh_direct_leaf_write_capabilities(&mut self) {
        if let Some(tpl) = self.direct_leaf_template.as_deref_mut() {
            tpl.initialized_mutable_cells =
                self.binding_plan.initialized_mutable_cells & tpl.received_upvalue_mask;
            tpl.clean_active_init_mutable.initialized_mutable_slots = tpl.initialized_mutable_cells;
        }
    }

    fn compute_direct_leaf_template(&self) -> Option<Box<DirectLeafTemplate>> {
        if self.global_scope
            || self.locals.len() > u128::BITS as usize
            || usize::from(self.reg_code.num_locals) != self.locals.len()
            || self.binding_plan.has_realm_lexicals
            || self
                .locals
                .iter()
                .any(|local| local.compiler_temporary && local.is_received_upvalue())
        {
            return None;
        }
        let mut all_param_mask = 0_u128;
        let mut param_slots = Vec::with_capacity(self.parameter_slots.len());
        for &slot in &self.parameter_slots {
            if slot >= u128::BITS as usize {
                return None;
            }
            let bit = 1_u128 << slot;
            if all_param_mask & bit != 0 {
                return None;
            }
            all_param_mask |= bit;
            param_slots.push(slot as u16);
        }
        let has_sloppy_global_fallback =
            self.locals.iter().any(|local| local.sloppy_global_fallback);
        let mut received_upvalue_mask = 0_u128;
        let mut received_upvalues = Vec::with_capacity(self.received_upvalue_slots.len());
        for (idx, &slot) in self.received_upvalue_slots.iter().enumerate() {
            if slot >= u128::BITS as usize || idx > u16::MAX as usize {
                return None;
            }
            received_upvalue_mask |= 1_u128 << slot;
            received_upvalues.push((slot as u16, idx as u16));
        }
        if ((self.cached_hoisted_mask | all_param_mask) & received_upvalue_mask) != 0 {
            return None;
        }
        let base_authoritative_slots =
            self.locals
                .iter()
                .enumerate()
                .fold(0_u128, |mask, (slot, local)| {
                    if local.sloppy_global_fallback || local.is_received_upvalue() {
                        mask
                    } else {
                        mask | (1_u128 << slot)
                    }
                });
        let can_skip_references =
            !self.binding_plan.references.dynamic && self.binding_plan.references.sites.is_empty();
        let creates_closures = self.creates_closures();
        let reads_new_target = self.reads_new_target();
        let local_init_mask =
            self.cached_hoisted_mask | all_param_mask | self.binding_plan.preinit_non_tdz_mask;
        let fast_store_locals = base_authoritative_slots & self.cached_mutable_mask;
        let fast_read_locals = base_authoritative_slots & local_init_mask;
        let fast_assign_locals = fast_store_locals & local_init_mask;
        let all_locals_mask = super::vm::frame_access::all_locals_mask(self.locals.len());
        let fast_local_flags = super::vm::frame_access::compute_fast_local_flags(
            all_locals_mask,
            fast_read_locals,
            fast_assign_locals,
        );
        let contiguous_param_base = match param_slots.first().copied() {
            None => 0,
            Some(base)
                if param_slots
                    .iter()
                    .enumerate()
                    .all(|(idx, &slot)| usize::from(slot) == usize::from(base) + idx) =>
            {
                base
            }
            Some(_) => super::reg_code::NO_REG,
        };
        let has_dynamic_high_locals = (32..self.locals.len()).any(|slot| {
            ((base_authoritative_slots & (1_u128 << slot)) != 0
                || self.locals[slot].sloppy_global_fallback)
                && (local_init_mask & (1_u128 << slot)) == 0
        });
        let has_clear_local = self
            .reg_code
            .insts
            .iter()
            .any(|inst| inst.op == super::reg_code::RegOp::ClearLocal);
        let static_active_base = (local_init_mask & base_authoritative_slots)
            == base_authoritative_slots
            && !has_clear_local
            && !has_sloppy_global_fallback;
        let (written_ranges_u8, written_range_count) = match self.reg_code.written_ranges.as_ref() {
            [] => ([0, 0, 0, 0], 0_u8),
            [r0] if r0.end <= u16::from(u8::MAX) => ([r0.start as u8, r0.end as u8, 0, 0], 1_u8),
            [r0, r1] if r0.end <= u16::from(u8::MAX) && r1.end <= u16::from(u8::MAX) => (
                [r0.start as u8, r0.end as u8, r1.start as u8, r1.end as u8],
                2_u8,
            ),
            _ => ([0, 0, 0, 0], u8::MAX),
        };
        let written_ranges_hi = u64::from(u32::from_ne_bytes(written_ranges_u8)) << 32;
        let base_exec_flags = super::frame_bank::CLEAN_SIMPLE
            | super::frame_bank::EXEC_IN_SEGMENT
            | super::frame_bank::encode_written_range_count(written_range_count)
            | if self.strict {
                super::frame_bank::STRICT
            } else {
                0
            };
        let param_count = param_slots.len() as u16;
        let initialized_mutable_cells =
            self.binding_plan.initialized_mutable_cells & received_upvalue_mask;
        let clean_active = super::vm::ActiveFrameCache {
            slow_flags: 0,
            fast_local_flags,
            active_reference_count: 0,
            binding_scope_raw: super::vm::NO_BINDING_SCOPE,
            local_init_mask,
            fast_read_locals,
            fast_store_locals,
            fast_assign_locals,
            authoritative_slots: base_authoritative_slots,
            initialized_mutable_slots: 0,
            realm_binding_slots: 0,
            realm_binding_generation: u64::MAX,
            #[cfg(debug_assertions)]
            authority_changed_in_segment: false,
        };
        let mut clean_active_init_mutable = clean_active;
        clean_active_init_mutable.initialized_mutable_slots = initialized_mutable_cells;
        let mut clean_active_promoted_ro = clean_active;
        let promoted_read = fast_read_locals | received_upvalue_mask;
        clean_active_promoted_ro.fast_read_locals = promoted_read;
        clean_active_promoted_ro.fast_local_flags =
            super::vm::frame_access::compute_fast_local_flags(
                all_locals_mask,
                promoted_read,
                fast_assign_locals,
            );
        let full_frame_direct_mutable_eligible = !has_sloppy_global_fallback
            && !creates_closures
            && !self.cached_contains_direct_eval
            && !self.binding_plan.dynamic_scope_tree
            && !self.direct_eval_code
            && self.binding_plan.cell_slots.is_empty()
            && self.binding_plan.arguments_slot.is_none()
            && self.binding_plan.sloppy_global_slots.is_empty()
            && self.has_direct_local_upvalue_routes();
        let is_global_isolated = !self.cached_uses_lexical_this
            && !creates_closures
            && !reads_new_target
            && !self.cached_contains_direct_eval
            && !self.binding_plan.dynamic_scope_tree
            && !self.direct_eval_code
            && slot_access::is_reg_code_global_isolated(&self.reg_code.insts);
        let promote_ro_upvalues = slot_access::compute_promote_ro_upvalues(
            &self.reg_code.insts,
            received_upvalues.len(),
            received_upvalue_mask,
        );
        let static_active_safe = static_active_base && !promote_ro_upvalues;
        let promote_extra_globals = !self.cached_contains_direct_eval
            && !self.binding_plan.dynamic_scope_tree
            && !self.direct_eval_code
            && slot_access::compute_promote_extra_globals(
                &self.reg_code.insts,
                received_upvalues.len(),
            );
        Some(Box::new(DirectLeafTemplate {
            num_registers: self.reg_code.num_registers,
            uses_this: self.cached_uses_lexical_this,
            reads_new_target,
            creates_closures,
            has_sloppy_global_fallback,
            contiguous_param_base,
            has_dynamic_high_locals,
            static_active_base,
            static_active_safe,
            written_ranges_hi,
            base_exec_flags,
            written_range_count,
            param_count,
            param_slots: param_slots.into_boxed_slice(),
            received_upvalues: received_upvalues.into_boxed_slice(),
            received_upvalue_mask,
            initialized_mutable_cells,
            local_init_mask,
            fast_read_locals,
            fast_store_locals,
            fast_assign_locals,
            base_authoritative_slots,
            all_locals_mask,
            fast_local_flags,
            can_skip_references,
            full_frame_direct_mutable_eligible,
            is_global_isolated,
            promote_ro_upvalues,
            promote_extra_globals,
            ro_upvalue_demotes: std::cell::Cell::new(0),
            clean_active,
            clean_active_init_mutable,
            clean_active_promoted_ro,
        }))
    }

    pub(crate) fn self_name_binding(&self) -> Option<&crate::binding::FunctionNamePlan> {
        self.binding_plan.self_name.as_deref()
    }

    pub(crate) fn is_strict(&self) -> bool {
        self.strict
    }

    pub(crate) fn global_names(&self) -> &[String] {
        &self.global_names
    }

    pub(super) fn closure_referenced_global_names_ref(&self) -> &[String] {
        &self.cached_closure_referenced_global_names
    }

    fn compute_closure_referenced_global_names(&self, code: &[Op]) -> Vec<String> {
        let mut names: BTreeSet<&str> = self.global_names.iter().map(String::as_str).collect();
        for local in &self.locals {
            if !local.sloppy_global_fallback && !local.from_env {
                names.remove(local.name.as_str());
            }
        }
        super::ir_names::collect_nested_global_names_from_ops(code, &mut names);
        names.into_iter().map(str::to_owned).collect()
    }

    pub(crate) fn written_binding_names(&self) -> Vec<String> {
        self.cached_written_binding_names.clone()
    }

    fn compute_written_binding_names(&self, code: &[Op]) -> Vec<String> {
        let mut names = BTreeSet::new();
        collect_written_binding_names_from_ops(self, code, &mut names);
        for local in &self.locals {
            if !local.sloppy_global_fallback && !local.from_env {
                names.remove(local.name.as_str());
            }
        }
        names.into_iter().map(str::to_owned).collect()
    }

    pub(super) fn closure_written_binding_names_ref(&self) -> &[String] {
        &self.cached_closure_written_binding_names
    }

    fn compute_closure_written_binding_names(&self, code: &[Op]) -> Vec<String> {
        let mut names: BTreeSet<&str> = self
            .cached_written_binding_names
            .iter()
            .map(String::as_str)
            .collect();
        super::ir_names::collect_nested_written_binding_names_from_ops(code, &mut names);
        names.into_iter().map(str::to_owned).collect()
    }

    pub(crate) fn global_lexical_names(&self) -> &[String] {
        &self.global_lexical_names
    }

    pub(crate) fn sloppy_global_assignment_names(&self) -> &[String] {
        &self.sloppy_global_assignment_names
    }

    pub(crate) fn local_names(&self) -> impl Iterator<Item = &str> {
        self.locals
            .iter()
            .filter(|local| !local.compiler_temporary)
            .map(|local| local.name.as_str())
    }

    pub(crate) fn eval_lexical_local_names(&self) -> impl Iterator<Item = &str> {
        self.locals
            .iter()
            .filter(|local| {
                !local.compiler_temporary
                    && !local.hoisted
                    && !local.sloppy_global_fallback
                    && !local.name.starts_with('\0')
                    && !self
                        .locals
                        .iter()
                        .any(|candidate| candidate.hoisted && candidate.name == local.name)
            })
            .map(|local| local.name.as_str())
    }

    pub(crate) fn hoisted_local_names(&self) -> impl Iterator<Item = &str> {
        self.locals
            .iter()
            .filter(|local| local.hoisted && !local.compiler_temporary)
            .map(|local| local.name.as_str())
    }

    pub(crate) const fn is_global_scope(&self) -> bool {
        self.global_scope
    }

    pub(crate) fn hoisted_function_names(&self) -> impl Iterator<Item = &str> {
        self.locals
            .iter()
            .filter(|local| local.hoisted_function)
            .map(|local| local.name.as_str())
    }

    pub(crate) fn local_slot(&self, name: &str) -> Option<usize> {
        self.local_slots.get(name).copied()
    }

    /// The literal a `return <literal>` body produces, if that is the whole
    /// body.
    pub(crate) fn constant_return(&self) -> Option<&Value> {
        self.constant_return.as_ref()
    }

    pub(crate) fn parameter_slots(&self) -> &[usize] {
        &self.parameter_slots
    }

    /// Parameter names in slot order; diagnostics use them to identify a body.
    #[cfg(feature = "perf-counters")]
    pub(crate) fn parameter_names(&self) -> Vec<&str> {
        self.parameter_slots
            .iter()
            .filter_map(|&slot| self.locals.get(slot).map(|local| local.name.as_str()))
            .collect()
    }

    pub(crate) fn received_upvalue_slots(&self) -> &[usize] {
        &self.received_upvalue_slots
    }

    pub(super) fn has_direct_local_upvalue_routes(&self) -> bool {
        self.has_direct_local_upvalue_routes
    }

    /// Returns the received-upvalue mask for a direct frame that may borrow
    /// its callee's immutable upvalue vector. The caller still checks dynamic
    /// state such as module imports and the source function's exact layout.
    pub(super) fn direct_readonly_received_upvalue_slots(&self) -> Option<u128> {
        (self.direct_readonly_received_upvalue_slots != 0)
            .then_some(self.direct_readonly_received_upvalue_slots)
    }

    /// Looks up the source-function upvalue position for a statically admitted
    /// direct shared slot. The mask makes this a few integer operations instead
    /// of scanning a local-sized vector on every captured read.
    #[cfg(test)]
    pub(super) fn direct_readonly_received_upvalue_index(&self, slot: usize) -> Option<usize> {
        if slot >= u128::BITS as usize {
            return None;
        }
        let slot_bit = 1_u128 << slot;
        (self.direct_readonly_received_upvalue_slots & slot_bit != 0).then(|| {
            (self.direct_readonly_received_upvalue_slots & (slot_bit - 1)).count_ones() as usize
        })
    }

    /// [`Self::direct_readonly_received_upvalue_slots`] without the
    /// sloppy-global exclusion.
    #[cfg(test)]
    pub(super) fn readonly_received_upvalue_slots(&self) -> Option<u128> {
        (self.readonly_received_upvalue_slots != 0).then_some(self.readonly_received_upvalue_slots)
    }

    /// The upvalue position of a slot in the read-only received-cell proof.
    #[cfg(test)]
    pub(super) fn readonly_received_upvalue_index(&self, slot: usize) -> Option<usize> {
        if slot >= u128::BITS as usize {
            return None;
        }
        let slot_bit = 1_u128 << slot;
        (self.readonly_received_upvalue_slots & slot_bit != 0)
            .then(|| (self.readonly_received_upvalue_slots & (slot_bit - 1)).count_ones() as usize)
    }

    pub(crate) fn local_name_at(&self, slot: usize) -> Option<&str> {
        self.locals.get(slot).map(|local| local.name.as_str())
    }

    pub(crate) fn local_is_compiler_temporary(&self, slot: usize) -> bool {
        self.locals
            .get(slot)
            .is_some_and(|local| local.compiler_temporary)
    }

    pub(crate) fn local_is_sloppy_global_fallback(&self, slot: usize) -> bool {
        self.locals
            .get(slot)
            .is_some_and(|local| local.sloppy_global_fallback)
    }

    pub(crate) fn local_is_body_hoist_only(&self, slot: usize) -> bool {
        self.locals
            .get(slot)
            .is_some_and(|local| local.hoisted && !local.parameter)
    }

    #[cfg(test)]
    pub(crate) fn local_is_parameter(&self, slot: usize) -> bool {
        self.locals.get(slot).is_some_and(|local| local.parameter)
    }

    pub(crate) fn local_is_from_env(&self, slot: usize) -> bool {
        self.locals.get(slot).is_some_and(|local| local.from_env)
    }

    pub(crate) fn received_upvalue_names(&self) -> impl Iterator<Item = &str> {
        self.locals
            .iter()
            .filter(|local| local.is_received_upvalue())
            .map(|local| local.name.as_str())
    }

    /// Whether the body can create a nested closure, class, generator, or async
    /// function. Used when deciding whether an `arguments` object is observable.
    /// Slots seeded with `undefined` when a frame starts.
    pub(super) fn hoisted_slots(&self) -> &[u32] {
        &self.cached_hoisted_slots
    }

    #[inline(always)]
    pub(super) fn hoisted_mask(&self) -> u128 {
        self.cached_hoisted_mask
    }

    #[inline(always)]
    pub(super) fn mutable_mask(&self) -> u128 {
        self.cached_mutable_mask
    }

    /// The authoritative-slot mask for a frame with no name-keyed bindings.
    pub(super) fn authoritative_mask_clean(&self) -> u128 {
        self.cached_authoritative_mask_clean
    }

    fn compute_authoritative_mask_clean(&self) -> u128 {
        let mut clean = 0_u128;
        for (slot, local) in self.locals.iter().enumerate().take(u128::BITS as usize) {
            if local.sloppy_global_fallback {
                continue;
            }
            let is_global_private_block_lexical = self.global_scope
                && !self.is_direct_eval_code()
                && !local.hoisted
                && !local.parameter
                && !local.is_received_upvalue()
                && local.name != "this"
                && !self
                    .binding_plan
                    .realm_lexical_slots
                    .get(slot)
                    .copied()
                    .unwrap_or(false);
            if local.compiler_temporary || !self.global_scope || is_global_private_block_lexical {
                clean |= 1_u128 << slot;
            }
        }
        clean
    }

    pub(crate) fn creates_closures(&self) -> bool {
        self.cached_creates_closures
    }

    fn compute_creates_closures(&self, code: &[Op]) -> bool {
        code.iter()
            .any(|op| matches!(op, Op::NewFunction { .. } | Op::NewClass { .. }))
    }

    pub(crate) fn creates_capturing_closures(&self) -> bool {
        self.cached_creates_capturing_closures
    }

    fn compute_creates_capturing_closures(&self, code: &[Op]) -> bool {
        code.iter().any(|op| match op {
            Op::NewFunction {
                lexical_captures,
                lexical_this,
                ..
            } => *lexical_this || !lexical_captures.is_empty(),
            Op::NewClass { .. } => true,
            _ => false,
        })
    }

    fn compute_readonly_received_upvalue_slots(&self, code: &[Op]) -> u128 {
        if self.cached_creates_capturing_closures
            || self.cached_contains_direct_eval
            || self.cached_contains_with
            || self.received_upvalue_slots.is_empty()
        {
            return 0;
        }
        let mut slots = 0_u128;
        for &slot in &self.received_upvalue_slots {
            if slot >= u128::BITS as usize {
                return 0;
            }
            slots |= 1_u128 << slot;
        }
        let writes_or_rebinds_received = code.iter().any(|op| {
            let mut mutated = false;
            op.for_each_local_slot_access(|slot, access| {
                if access != LocalSlotAccess::ObserveRead
                    && self.received_upvalue_slots.contains(&slot)
                {
                    mutated = true;
                }
            });
            mutated
        });
        if writes_or_rebinds_received { 0 } else { slots }
    }

    pub(crate) fn contains_top_level_await(&self) -> bool {
        self.cached_contains_top_level_await
    }

    pub(crate) fn uses_lexical_this(&self) -> bool {
        self.cached_uses_lexical_this
    }

    fn compute_uses_lexical_this(&self, code: &[Op]) -> bool {
        code.iter().any(|op| {
            matches!(op, Op::LoadThis)
                || matches!(op, Op::LoadGlobal(name) if name == "this")
                || matches!(
                    op,
                    Op::SuperCall(_)
                        | Op::SuperCallSpread
                        | Op::SuperGet { .. }
                        | Op::SuperReference
                        | Op::SuperGetComputed
                        | Op::SuperSet { .. }
                        | Op::SuperSetComputed { .. }
                )
        })
    }

    pub(crate) fn contains_direct_eval(&self) -> bool {
        self.cached_contains_direct_eval
    }

    /// Whether this body can suspend after its scopes exist.
    pub(crate) fn can_suspend(&self) -> bool {
        self.cached_can_suspend
    }

    pub(super) fn mark_direct_eval_code(&mut self) {
        self.direct_eval_code = true;
        self.direct_leaf_template = None;
    }

    /// Whether this is the top level of a direct eval's code.
    pub(super) fn is_direct_eval_code(&self) -> bool {
        self.direct_eval_code
    }

    pub(crate) fn contains_with(&self) -> bool {
        self.cached_contains_with
    }

    pub(crate) fn contains_super_operation(&self) -> bool {
        self.cached_contains_super_operation
    }

    pub(crate) fn needs_arguments_object(&self) -> bool {
        self.cached_needs_arguments_object
    }

    pub(crate) fn reads_arguments_cached(&self) -> bool {
        self.cached_reads_arguments
    }

    fn compute_needs_arguments_object(&self, code: &[Op]) -> bool {
        if self.global_names.iter().any(|name| name == "arguments") {
            return true;
        }
        if code.iter().any(|op| {
            matches!(
                op,
                Op::CallDirectEval { .. } | Op::CallDirectEvalSpread { .. }
            )
        }) {
            return true;
        }
        if code.iter().any(|op| {
            matches!(op, Op::DeleteIdent(name) if name == "arguments")
                || matches!(op, Op::DeleteIdentWith { name, .. } if name == "arguments")
        }) {
            return true;
        }
        let Some(arguments_slot) = self.local_slot("arguments") else {
            return false;
        };
        self.creates_closures()
            || code.iter().any(|op| match op {
                Op::LoadLocal(slot) | Op::LoadLocalOrUndefined(slot) => *slot == arguments_slot,
                Op::LoadIdentWith {
                    slot: Some(slot), ..
                }
                | Op::LoadResolvedIdentWith {
                    slot: Some(slot), ..
                }
                | Op::TypeofIdentWith {
                    slot: Some(slot), ..
                } => *slot == arguments_slot,
                _ => false,
            })
    }

    pub(crate) fn uses_local_binding(&self, binding_name: &str) -> bool {
        let Some(slot) = self.local_slot(binding_name) else {
            return false;
        };
        self.cached_used_local_slots
            .get(slot)
            .copied()
            .unwrap_or(false)
    }
}

fn collect_local_slots(locals: &[Local]) -> crate::value::name_hash::NameMap<String, usize> {
    let mut slots = crate::value::name_hash::NameMap::default();
    for (slot, local) in locals.iter().enumerate() {
        slots.entry(local.name.clone()).or_insert(slot);
    }
    slots
}

/// Whether `op` names `slot` as a frame local it reads, writes, or clears.
fn op_touches_local_slot(op: &Op, target: usize) -> bool {
    let mut touched = false;
    op.for_each_local_slot_access(|slot, _| {
        if slot == target {
            touched = true;
        }
    });
    touched
}

fn collect_written_binding_names_from_ops<'a>(
    bytecode: &'a Bytecode,
    code: &'a [Op],
    names: &mut BTreeSet<&'a str>,
) {
    for op in code {
        match op {
            Op::StoreGlobalStrict(name)
            | Op::StoreGlobalSloppy { name, .. }
            | Op::AppendStringLiteralGlobal { name, .. }
            | Op::StoreLocalOrGlobalSloppy { name, .. }
            | Op::StoreIdentWith {
                name, slot: None, ..
            }
            | Op::StoreResolvedIdentWith {
                name, slot: None, ..
            } => {
                names.insert(name.as_str());
            }
            Op::StoreLocal(slot)
            | Op::AssignLocal(slot)
            | Op::AppendStringLiteralLocal { slot, .. }
            | Op::StoreIdentWith {
                slot: Some(slot), ..
            }
            | Op::StoreResolvedIdentWith {
                slot: Some(slot), ..
            } => {
                if let Some(local) = bytecode
                    .locals
                    .get(*slot)
                    .filter(|local| !local.compiler_temporary)
                {
                    names.insert(local.name.as_str());
                }
            }
            _ => {}
        }
    }
}

fn collect_global_names(code: &[Op]) -> Vec<String> {
    let mut names = BTreeSet::new();
    collect_global_names_from_ops(code, &mut names);
    names.into_iter().map(str::to_owned).collect()
}

fn collect_global_names_from_ops<'a>(code: &'a [Op], names: &mut BTreeSet<&'a str>) {
    for op in code {
        match op {
            Op::LoadGlobal(name)
            | Op::StoreGlobalStrict(name)
            | Op::StoreGlobalSloppy { name, .. }
            | Op::AppendStringLiteralGlobal { name, .. }
            | Op::TypeofGlobal(name)
            | Op::DeleteIdent(name) => {
                names.insert(name.as_str());
            }
            Op::StoreLocalOrGlobalSloppy { name, .. } => {
                names.insert(name.as_str());
            }
            Op::LoadIdentWith {
                name, slot: None, ..
            }
            | Op::ResolveIdentWith {
                name, slot: None, ..
            }
            | Op::LoadResolvedIdentWith {
                name, slot: None, ..
            }
            | Op::StoreIdentWith {
                name, slot: None, ..
            }
            | Op::StoreResolvedIdentWith {
                name, slot: None, ..
            }
            | Op::TypeofIdentWith { name, slot: None } => {
                names.insert(name.as_str());
            }
            Op::NewFunction { bytecode, .. } => {
                names.extend(bytecode.global_names().iter().map(String::as_str));
            }
            Op::NewClass { definition } => {
                names.extend(
                    definition
                        .constructor
                        .bytecode
                        .global_names()
                        .iter()
                        .map(String::as_str),
                );
                for element in &definition.elements {
                    match element {
                        ClassElementDef::Method(method) => {
                            names.extend(method.bytecode.global_names().iter().map(String::as_str));
                        }
                        ClassElementDef::Field(field) => {
                            if let Some(initializer) = &field.initializer {
                                names.extend(
                                    initializer
                                        .bytecode
                                        .global_names()
                                        .iter()
                                        .map(String::as_str),
                                );
                            }
                        }
                        ClassElementDef::Private(element) => match element {
                            ClassPrivateElementDef::Field { initializer, .. } => {
                                if let Some(initializer) = initializer {
                                    names.extend(
                                        initializer
                                            .bytecode
                                            .global_names()
                                            .iter()
                                            .map(String::as_str),
                                    );
                                }
                            }
                            ClassPrivateElementDef::Method { def, .. }
                            | ClassPrivateElementDef::Getter { def, .. }
                            | ClassPrivateElementDef::Setter { def, .. } => {
                                names
                                    .extend(def.bytecode.global_names().iter().map(String::as_str));
                            }
                        },
                        ClassElementDef::StaticBlock(block) => {
                            names.extend(block.bytecode.global_names().iter().map(String::as_str));
                        }
                    }
                }
                for element in &definition.private_elements {
                    match element {
                        ClassPrivateElementDef::Field { initializer, .. } => {
                            if let Some(initializer) = initializer {
                                names.extend(
                                    initializer
                                        .bytecode
                                        .global_names()
                                        .iter()
                                        .map(String::as_str),
                                );
                            }
                        }
                        ClassPrivateElementDef::Method { def, .. }
                        | ClassPrivateElementDef::Getter { def, .. }
                        | ClassPrivateElementDef::Setter { def, .. } => {
                            names.extend(def.bytecode.global_names().iter().map(String::as_str));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// A property key excluded from an object rest pattern.
#[derive(Clone, Debug)]
pub(super) enum ObjectRestExclusion {
    /// A statically known string key.
    Literal(JsString),
    /// A local slot holding an already evaluated ToPropertyKey result.
    Local(usize),
}

fn collect_sloppy_global_assignment_names(code: &[Op]) -> Vec<String> {
    let mut names = BTreeSet::new();
    collect_sloppy_global_assignment_names_from_ops(code, &mut names);
    names.into_iter().collect()
}

fn collect_sloppy_global_assignment_names_from_ops(code: &[Op], names: &mut BTreeSet<String>) {
    for op in code {
        if let Op::StoreLocalOrGlobalSloppy { name, .. } = op {
            names.insert(name.clone());
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "ir/test_construction.rs"]
mod test_construction;
