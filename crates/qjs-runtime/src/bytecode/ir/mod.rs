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

pub(in crate::bytecode) mod class;
pub(in crate::bytecode) mod linked_code;
pub(in crate::bytecode) mod names;
pub(in crate::bytecode) mod reg_code;

use std::{cell::RefCell, rc::Rc};

use qjs_ast::{BinaryOp, FunctionParams, ObjectPropertyKind, UnaryOp, UpdateOp};

#[cfg(test)]
use crate::ObjectRef;
use crate::{JsString, Value, value::ObjectLiteralShape};

pub(super) use super::enumerate_keys_cache::EnumerateKeysCache;
pub(super) use super::linked_code::PropertyNameId;
use super::linked_code::{AtomLinks, IcDomainGuard, PropertyNamePool};
pub(super) use super::named_property_cache::NamedPropertyCache;

mod frame_template;
pub(in crate::bytecode) use frame_template::*;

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

/// Boxed payload for [`Op::NewFunction`] to keep [`Op`] compact (`<= 32 B`).
#[derive(Clone, Debug)]
pub(super) struct NewFunctionOp {
    pub(super) name: Option<JsString>,
    pub(super) has_name_binding: bool,
    pub(super) params: Rc<FunctionParams>,
    pub(super) local_names: Rc<Vec<String>>,
    pub(super) lexical_captures: Vec<(String, usize)>,
    pub(super) bytecode: Rc<Bytecode>,
    pub(super) constructable: bool,
    pub(super) is_strict: bool,
    pub(super) lexical_this: bool,
    pub(super) lexical_arguments: bool,
    pub(super) is_generator: bool,
    pub(super) is_async: bool,
    /// The function's original source text (for `Function.prototype
    /// .toString`), or `None` to fall back to the `[native code]` form.
    pub(super) source_text: Option<JsString>,
}

/// Boxed payload for [`Op::NewTemplateObject`] to keep [`Op`] compact.
#[derive(Clone, Debug)]
pub(super) struct NewTemplateObjectOp {
    pub(super) site: usize,
    pub(super) cooked: Vec<Option<JsString>>,
    pub(super) raw: Vec<JsString>,
}

/// Boxed payload for [`Op::EnterTry`] to keep [`Op`] compact.
#[derive(Clone, Debug)]
pub(super) struct EnterTryOp {
    pub(super) catch: Option<usize>,
    pub(super) finally: Option<Finalizer>,
    pub(super) end: usize,
}

/// Boxed payload for [`Op::AppendStringLiteralGlobal`] to keep [`Op`] compact.
#[derive(Clone, Debug)]
pub(super) struct AppendStringGlobalOp {
    pub(super) name: String,
    pub(super) value: JsString,
    pub(super) is_strict: bool,
    pub(super) discard: bool,
}

/// Boxed payload shared by the cold `with`-scoped identifier [`Op`] variants.
#[derive(Clone, Debug)]
pub(super) struct WithIdentOp {
    pub(super) name: String,
    pub(super) slot: Option<usize>,
    pub(super) object_slot: usize,
    pub(super) is_strict: bool,
}

#[derive(Clone, Debug)]
pub(super) enum Op {
    LoadConst(usize),
    LoadLocal(usize),
    LoadLocalOrUndefined(usize),
    LoadThis,
    LoadNewTarget,
    /// Pushes the array for the rest parameter. Always the first operation.
    LoadRestArguments,
    AppendStringLiteralLocal {
        slot: usize,
        value: JsString,
        /// Set where the appended value is unobservable, so the opcode leaves
        /// nothing on the operand stack. Keeping the result out of a completion
        /// temporary is what lets the next append reuse the buffer in place.
        discard: bool,
    },
    AppendStringLiteralGlobal(Box<AppendStringGlobalOp>),
    StoreLocal(usize),
    AssignLocal(usize),
    ClearLocal(usize),
    DefineGlobalVar(String),
    LoadGlobal(String),
    StoreGlobalStrict(String),
    StoreGlobalSloppy {
        slot: u32,
        name: String,
    },
    StoreLocalOrGlobalSloppy {
        slot: u32,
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
    LoadIdentWith(Box<WithIdentOp>),
    /// Resolves an identifier assignment target inside a `with` body before
    /// the RHS runs. Stores the selected with-object, or undefined when the
    /// assignment should fall back to the ordinary lexical/global target.
    ResolveIdentWith(Box<WithIdentOp>),
    /// Loads from the target previously captured by `ResolveIdentWith`.
    LoadResolvedIdentWith(Box<WithIdentOp>),
    /// Stores to an identifier from inside a `with` body, mirroring
    /// `LoadIdentWith` resolution. `is_strict` selects strict vs sloppy global
    /// store semantics for the fallback.
    StoreIdentWith(Box<WithIdentOp>),
    /// Stores to the target previously captured by `ResolveIdentWith`.
    StoreResolvedIdentWith(Box<WithIdentOp>),
    /// `typeof name` from inside a `with` body, never throwing for an unresolved
    /// name. Mirrors `LoadIdentWith` resolution.
    TypeofIdentWith(Box<WithIdentOp>),
    Pop,
    Dup,
    NewArray {
        elements: Vec<ArrayElementKind>,
    },
    NewConstArray(Rc<[Value]>),
    ExtendArray {
        elements: Vec<ArrayElementKind>,
    },
    NewTemplateObject(Box<NewTemplateObjectOp>),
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
    /// wrapped in a `SuppressedError`. Names the completion of the finalizer
    /// it runs in, as the two async operations below do.
    DisposeScope(CompletionSlots),
    /// Advances the current `await using` scope's disposal to its next await.
    /// Pushes `[value, true]` when the finally must await `value` before
    /// stepping again, or `[false]` once the scope is disposed and closed.
    DisposeAsyncStep(CompletionSlots),
    /// Pops the error an awaited async dispose rejected with and chains it
    /// into the enclosing finalizer's completion like a sync dispose failure.
    DisposeAsyncRejected(CompletionSlots),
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
    DeleteIdentWith(Box<WithIdentOp>),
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
    NewFunction(Box<NewFunctionOp>),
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
        key: Rc<str>,
        name: PropertyNameId,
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
        key: Rc<str>,
        name: PropertyNameId,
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
    /// regions up to the first with a finally block, records the jump as that
    /// finalizer's completion, and `EndFinally` resumes it.
    AbruptJump(usize),
    /// Creates fresh upvalue cells for per-iteration bindings in
    /// `for (let/const ...)` loops. Closures created after this point capture
    /// independent copies of the listed slots, so each iteration has its own
    /// binding.
    FreshIterationScope(Vec<usize>),
    /// Starts a protected region at the operand-stack depth it records.
    /// `end` is exclusive and includes its catch body; abrupt jumps retaining
    /// this region must not pop its handler. Regions nest properly.
    EnterTry(Box<EnterTryOp>),
    ExitTry,
    /// Resumes the completion that the finalizer owning these slots
    /// interrupted; falls through when it was entered normally.
    EndFinally(CompletionSlots),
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

/// The two consecutive compiler temporaries holding a finalizer's pending
/// completion: its kind (see `vm_try::CompletionKind`), then its value. Every entry
/// writes the kind, so a completion superseded by an exit from the finalizer
/// is never read again, and nested or suspended finalizers cannot mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct CompletionSlots(pub(super) usize);

impl CompletionSlots {
    pub(super) fn kind(self) -> usize {
        self.0
    }

    pub(super) fn value(self) -> usize {
        self.0 + 1
    }
}

/// Where a protected region's abrupt completions go when no catch takes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Finalizer {
    pub(super) target: usize,
    pub(super) completion: CompletionSlots,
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
    /// Bitmask of low received-upvalue local slots (`< 64`) proven by
    /// `upvalue_call_fuse` to have zero writes in the entire compilation unit,
    /// zero TDZ (`let`/`const`), zero `sloppy_global_fallback`, and zero
    /// dynamic scope (`eval`/`with`/`dynamic_scope_tree`).
    pub(in crate::bytecode) stable_readonly_upvalue_slots: u64,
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
    frame_template: Option<Box<FrameTemplate>>,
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
            stable_readonly_upvalue_slots: self.stable_readonly_upvalue_slots,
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
            frame_template: self.frame_template.clone(),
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
        let (local_slots, module_live_candidates) = collect_local_slots(&locals);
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
        let mut cached_hoisted_slots = Vec::new();
        let mut cached_hoisted_mask = 0_u128;
        let mut cached_mutable_mask = 0_u128;
        let mut any_sloppy_global_fallback = false;
        for (slot, local) in locals.iter().enumerate() {
            if local.hoisted {
                if let Ok(slot_u32) = u32::try_from(slot) {
                    cached_hoisted_slots.push(slot_u32);
                }
                if slot < u128::BITS as usize {
                    cached_hoisted_mask |= 1_u128 << slot;
                }
            }
            if local.mutable && slot < u128::BITS as usize {
                cached_mutable_mask |= 1_u128 << slot;
            }
            if local.sloppy_global_fallback {
                any_sloppy_global_fallback = true;
            }
        }
        let arguments_slot = local_slots.get("arguments").copied();
        let analysis = analyze_ops_single_pass(
            &code,
            &locals,
            arguments_slot,
            &received_upvalue_slots,
            scope_plan.is_none(),
        );
        let cached_needs_arguments_object = match &scope_plan {
            Some((scopes, _)) => scopes.implicit_arguments.is_some(),
            None => analysis.needs_arguments_object,
        };
        let direct_readonly_received_upvalue_slots = if any_sloppy_global_fallback {
            0
        } else {
            analysis.readonly_received_upvalue_slots
        };
        let binding_summary = super::binding_plan::BindingCodeSummary {
            dynamic_scope_tree: analysis.contains_direct_eval
                || analysis.contains_with
                || analysis.nested_dynamic_scope_tree,
            reads_new_target: analysis.reads_new_target,
            nested_lexical_owner: analysis.nested_lexical_owner,
            nested_receiver: analysis.nested_receiver,
            prologue_end: analysis.prologue_end,
        };
        let mut bytecode = Self {
            local_slots,
            constant_return,
            parameter_slots,
            binding_plan: Box::default(),
            fast_received_index,
            stable_readonly_upvalue_slots: 0,
            received_upvalue_slots,
            has_direct_local_upvalue_routes,
            direct_readonly_received_upvalue_slots,
            readonly_received_upvalue_slots: analysis.readonly_received_upvalue_slots,
            locals,
            global_names: analysis.global_names,
            global_lexical_names,
            sloppy_global_assignment_names: analysis.sloppy_global_assignment_names,
            global_scope,
            strict,
            reg_code: super::reg_code::RegCode::default(),
            property_names,
            atom_links: AtomLinks::default(),
            ic_domain: IcDomainGuard::default(),
            has_domain_state: false,
            template_objects: Rc::new(RefCell::new(Vec::new())),
            cached_closure_referenced_global_names: analysis.closure_referenced_global_names,
            cached_written_binding_names: analysis.written_binding_names,
            cached_closure_written_binding_names: analysis.closure_written_binding_names,
            cached_creates_closures: analysis.creates_closures,
            cached_creates_capturing_closures: analysis.creates_capturing_closures,
            cached_needs_arguments_object,
            cached_reads_arguments: arguments_slot.is_some() || analysis.loads_arguments_global,
            cached_contains_direct_eval: analysis.contains_direct_eval,
            cached_can_suspend: analysis.can_suspend,
            cached_contains_top_level_await: analysis.contains_top_level_await,
            cached_contains_with: analysis.contains_with,
            cached_contains_super_operation: analysis.contains_super_operation,
            cached_uses_lexical_this: analysis.uses_lexical_this,
            cached_used_local_slots: analysis.used_local_slots,
            cached_hoisted_slots,
            cached_hoisted_mask,
            cached_mutable_mask,
            cached_authoritative_mask_clean: 0,
            frame_template: None,
            direct_eval_code: false,
        };
        *bytecode.binding_plan = super::binding_plan::BindingPlan::compile(
            &bytecode,
            &code,
            binding_summary,
            module_live_candidates,
        );
        let (scopes, eval) = scope_plan.unwrap_or_default();
        bytecode.install_scope_plan(scopes, eval, code.len());
        if bytecode.cached_creates_closures {
            super::binding_captures::link_children(&mut code, &bytecode.locals, global_scope);
        }
        finalize_ops(&mut bytecode, &mut code);
        bytecode.binding_plan.compute_escaping_slots(
            &code,
            &bytecode.locals,
            is_function_body,
            is_direct_eval_source,
            bytecode.cached_creates_closures,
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
        let elide_prologue_end = !is_generator && bytecode.prologue_end_is_unobservable();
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
        bytecode.frame_template = FrameTemplate::compute(&bytecode);
        bytecode
    }

    /// Whether `enter_function_body` would change nothing anyone can see.
    ///
    /// It selects the body's variable environment, which only a direct `eval`
    /// or `with` in this body or below it can tell from the parameter
    /// environment; it copies the parameters' `arguments` to a body `var`; and
    /// it links the write capabilities of cells created since frame entry. Only
    /// a closure in a parameter initializer creates one, and
    /// `binding_writes::finish` grants none to a list that is not simple.
    fn prologue_end_is_unobservable(&self) -> bool {
        let plan = &self.binding_plan;
        let Some(prologue_pc) = plan.prologue_end else {
            return false;
        };
        if plan.arguments_body_copy.is_some() {
            return false;
        }
        if plan.dynamic_scope_tree {
            // Decided on pre-lowering pcs while `enter_function_body` reads the
            // lowered pc. Safe because an unsplit body has `variable_target ==
            // 0` in every scope, so a peephole that skips the op after the
            // prologue cannot change the answer.
            let split = plan
                .pc_scopes
                .get(prologue_pc + 1)
                .is_some_and(|scope| plan.scopes[scope.0].variable_target.0 != 0);
            if split || self.cached_contains_direct_eval && prologue_pc != 0 {
                return false;
            }
        }
        prologue_pc == 0
            || self.parameter_slots.is_empty()
            || !self.cached_creates_capturing_closures
            || !plan.parameters.simple
    }

    #[inline(always)]
    pub(super) fn constants(&self) -> &[Value] {
        self.reg_code.insts.constants()
    }

    #[inline(always)]
    pub(super) fn frame_template(&self) -> Option<&FrameTemplate> {
        self.frame_template.as_deref()
    }

    pub(super) fn refresh_frame_template_write_capabilities(&mut self) {
        if let Some(tpl) = self.frame_template.as_deref_mut() {
            tpl.initialized_mutable_cells =
                self.binding_plan.initialized_mutable_cells & tpl.received_upvalue_mask;
            tpl.clean_active_init_mutable.initialized_mutable_slots =
                tpl.cell_init_mutable_mask | tpl.initialized_mutable_cells;
        }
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

    #[cfg(test)]
    pub(crate) fn written_binding_names(&self) -> Vec<String> {
        self.cached_written_binding_names.clone()
    }

    pub(in crate::bytecode) fn written_binding_names_ref(&self) -> &[String] {
        &self.cached_written_binding_names
    }

    pub(super) fn closure_written_binding_names_ref(&self) -> &[String] {
        &self.cached_closure_written_binding_names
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

    #[inline(never)]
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

    pub(crate) fn creates_capturing_closures(&self) -> bool {
        self.cached_creates_capturing_closures
    }

    pub(crate) fn contains_top_level_await(&self) -> bool {
        self.cached_contains_top_level_await
    }

    pub(crate) fn uses_lexical_this(&self) -> bool {
        self.cached_uses_lexical_this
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
        self.frame_template = None;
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

    pub(crate) fn uses_local_binding(&self, binding_name: &str) -> bool {
        let Some(slot) = self.local_slot(binding_name) else {
            return false;
        };
        self.cached_used_local_slots
            .get(slot)
            .copied()
            .unwrap_or(false)
    }

    /// Whether local `slot` is referenced directly by an op in this body or
    /// forwarded as a capture to any nested function or class inside this body.
    pub(in crate::bytecode) fn slot_is_used_or_forwarded(&self, slot: usize) -> bool {
        self.cached_used_local_slots
            .get(slot)
            .copied()
            .unwrap_or(false)
            || self.reg_code.functions.iter().any(|tpl| {
                tpl.lexical_captures
                    .iter()
                    .any(|(_, captured_slot)| *captured_slot == slot)
            })
            || self
                .reg_code
                .classes
                .iter()
                .any(|class| class.captures_parent_slot(slot))
    }
}

#[inline(never)]
fn collect_local_slots(
    locals: &[Local],
) -> (crate::value::name_hash::NameMap<String, usize>, Vec<usize>) {
    let mut slots = crate::value::name_hash::NameMap::with_capacity_and_hasher(
        locals.len(),
        Default::default(),
    );
    let mut module_live_candidates = Vec::with_capacity(locals.len());
    for (slot, local) in locals.iter().enumerate() {
        let mut inserted = false;
        slots.entry(local.name.clone()).or_insert_with(|| {
            inserted = true;
            slot
        });
        if inserted && !local.compiler_temporary {
            module_live_candidates.push(slot);
        }
    }
    (slots, module_live_candidates)
}

struct SinglePassAnalysis {
    global_names: Vec<String>,
    sloppy_global_assignment_names: Vec<String>,
    closure_referenced_global_names: Vec<String>,
    written_binding_names: Vec<String>,
    closure_written_binding_names: Vec<String>,
    creates_closures: bool,
    creates_capturing_closures: bool,
    needs_arguments_object: bool,
    loads_arguments_global: bool,
    contains_direct_eval: bool,
    can_suspend: bool,
    contains_top_level_await: bool,
    contains_with: bool,
    contains_super_operation: bool,
    uses_lexical_this: bool,
    reads_new_target: bool,
    prologue_end: Option<usize>,
    nested_dynamic_scope_tree: bool,
    nested_lexical_owner: bool,
    nested_receiver: bool,
    used_local_slots: Box<[bool]>,
    readonly_received_upvalue_slots: u128,
}

#[inline(never)]
fn sort_strs(slice: &mut [&str]) {
    fn sift_down(slice: &mut [&str], mut root: usize, end: usize) {
        loop {
            let mut child = root * 2 + 1;
            if child >= end {
                break;
            }
            if child + 1 < end && slice[child] < slice[child + 1] {
                child += 1;
            }
            if slice[root] >= slice[child] {
                break;
            }
            slice.swap(root, child);
            root = child;
        }
    }
    let len = slice.len();
    if len <= 1 {
        return;
    }
    for start in (0..len / 2).rev() {
        sift_down(slice, start, len);
    }
    for end in (1..len).rev() {
        slice.swap(0, end);
        sift_down(slice, 0, end);
    }
}

#[inline(never)]
fn finish_sorted_unique(mut raw: Vec<&str>) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    sort_strs(&mut raw);
    raw.dedup();
    raw.into_iter().map(str::to_owned).collect()
}

#[inline(never)]
fn analyze_ops_single_pass(
    code: &[Op],
    locals: &[Local],
    arguments_slot: Option<usize>,
    received_upvalue_slots: &[usize],
    compute_needs_arguments: bool,
) -> SinglePassAnalysis {
    let mut global_names_raw: Vec<&str> = Vec::new();
    let mut sloppy_assign_raw: Vec<&str> = Vec::new();
    let mut written_raw: Vec<&str> = Vec::new();
    let mut nested_global_raw: Vec<&str> = Vec::new();
    let mut nested_written_raw: Vec<&str> = Vec::new();
    let mut used_local_slots = vec![false; locals.len()].into_boxed_slice();

    let mut received_mask = 0_u128;
    let mut received_fits = !received_upvalue_slots.is_empty();
    for &slot in received_upvalue_slots {
        if slot >= u128::BITS as usize {
            received_fits = false;
            received_mask = 0;
            break;
        }
        received_mask |= 1_u128 << slot;
    }

    let mut creates_closures = false;
    let mut creates_capturing_closures = false;
    let mut loads_arguments_global = false;
    let mut loads_arguments_slot = false;
    let mut deletes_arguments = false;
    let mut contains_direct_eval = false;
    let mut can_suspend = false;
    let mut contains_top_level_await = false;
    let mut contains_with = false;
    let mut contains_super_operation = false;
    let mut uses_lexical_this = false;
    let mut reads_new_target = false;
    let mut prologue_end: Option<usize> = None;
    let mut nested_dynamic_scope_tree = false;
    let mut nested_lexical_owner = false;
    let mut nested_receiver = false;
    let mut writes_or_rebinds_received = false;

    for (pc, op) in code.iter().enumerate() {
        op.for_each_local_slot_access(|slot, access| {
            if let Some(used) = used_local_slots.get_mut(slot) {
                *used = true;
            }
            if received_fits
                && access != LocalSlotAccess::ObserveRead
                && slot < u128::BITS as usize
                && (received_mask & (1_u128 << slot)) != 0
            {
                writes_or_rebinds_received = true;
            }
        });
        match op {
            Op::LoadGlobal(name) => {
                global_names_raw.push(name.as_str());
                if name == "arguments" {
                    loads_arguments_global = true;
                } else if name == "this" {
                    uses_lexical_this = true;
                }
            }
            Op::StoreGlobalStrict(name) | Op::StoreGlobalSloppy { name, .. } => {
                global_names_raw.push(name.as_str());
                written_raw.push(name.as_str());
            }
            Op::AppendStringLiteralGlobal(info) => {
                global_names_raw.push(info.name.as_str());
                written_raw.push(info.name.as_str());
            }
            Op::StoreLocalOrGlobalSloppy { name, .. } => {
                global_names_raw.push(name.as_str());
                sloppy_assign_raw.push(name.as_str());
                written_raw.push(name.as_str());
            }
            Op::TypeofGlobal(name) => {
                global_names_raw.push(name.as_str());
            }
            Op::DeleteIdent(name) => {
                global_names_raw.push(name.as_str());
                if name == "arguments" {
                    deletes_arguments = true;
                }
            }
            Op::DeleteIdentWith(info) if info.name == "arguments" => {
                deletes_arguments = true;
            }
            Op::StoreLocal(slot)
            | Op::AssignLocal(slot)
            | Op::AppendStringLiteralLocal { slot, .. } => {
                if let Some(local) = locals.get(*slot).filter(|local| !local.compiler_temporary) {
                    written_raw.push(local.name.as_str());
                }
            }
            Op::LoadLocal(slot) | Op::LoadLocalOrUndefined(slot)
                if arguments_slot == Some(*slot) =>
            {
                loads_arguments_slot = true;
            }
            Op::LoadIdentWith(info)
            | Op::LoadResolvedIdentWith(info)
            | Op::TypeofIdentWith(info) => {
                if let Some(slot) = info.slot {
                    if arguments_slot == Some(slot) {
                        loads_arguments_slot = true;
                    }
                } else {
                    global_names_raw.push(info.name.as_str());
                }
            }
            Op::ResolveIdentWith(info) if info.slot.is_none() => {
                global_names_raw.push(info.name.as_str());
            }
            Op::StoreIdentWith(info) | Op::StoreResolvedIdentWith(info) => {
                if let Some(slot) = info.slot {
                    if let Some(local) = locals.get(slot).filter(|local| !local.compiler_temporary)
                    {
                        written_raw.push(local.name.as_str());
                    }
                } else {
                    global_names_raw.push(info.name.as_str());
                    written_raw.push(info.name.as_str());
                }
            }
            Op::NewFunction(func) => {
                let bytecode = &func.bytecode;
                creates_closures = true;
                if func.lexical_this || !func.lexical_captures.is_empty() {
                    creates_capturing_closures = true;
                }
                if bytecode.has_dynamic_scope_tree() {
                    nested_dynamic_scope_tree = true;
                }
                if func.lexical_this {
                    if bytecode.needs_lexical_owner() {
                        nested_lexical_owner = true;
                    }
                    if bytecode.needs_call_receiver() {
                        nested_receiver = true;
                    }
                }
                global_names_raw.extend(bytecode.global_names().iter().map(String::as_str));
                nested_global_raw.extend(
                    bytecode
                        .closure_referenced_global_names_ref()
                        .iter()
                        .map(String::as_str),
                );
                nested_written_raw.extend(
                    bytecode
                        .closure_written_binding_names_ref()
                        .iter()
                        .map(String::as_str),
                );
            }
            Op::NewClass { definition } => {
                creates_closures = true;
                creates_capturing_closures = true;
                if !nested_dynamic_scope_tree
                    && super::binding_plan::class_has_dynamic_scope_tree(definition)
                {
                    nested_dynamic_scope_tree = true;
                }
                super::ir_names::extend_class_global_names(definition, &mut global_names_raw);
                super::ir_names::extend_class_nested_closure_names(
                    definition,
                    &mut nested_global_raw,
                    &mut nested_written_raw,
                );
            }
            Op::LoadThis => {
                uses_lexical_this = true;
            }
            Op::LoadNewTarget => {
                reads_new_target = true;
            }
            Op::FunctionPrologueEnd => {
                if prologue_end.is_none() {
                    prologue_end = Some(pc);
                }
            }
            Op::CallDirectEval { .. } | Op::CallDirectEvalSpread { .. } => {
                contains_direct_eval = true;
            }
            Op::Yield | Op::YieldDelegate { .. } => {
                can_suspend = true;
            }
            Op::Await => {
                can_suspend = true;
                contains_top_level_await = true;
            }
            Op::EnterWith | Op::ExitWith => {
                contains_with = true;
            }
            Op::SuperCall(_)
            | Op::SuperCallSpread
            | Op::SuperGet { .. }
            | Op::SuperReference
            | Op::SuperGetComputed
            | Op::SuperSet { .. }
            | Op::SuperSetComputed { .. } => {
                contains_super_operation = true;
                uses_lexical_this = true;
            }
            Op::SuperMethod { .. } | Op::SuperMethodComputed => {
                contains_super_operation = true;
            }
            _ => {}
        }
    }

    let global_names = finish_sorted_unique(global_names_raw);
    let sloppy_global_assignment_names = finish_sorted_unique(sloppy_assign_raw);

    let local_non_env: Vec<&str> = if global_names.is_empty() && written_raw.is_empty() {
        Vec::new()
    } else {
        let mut names: Vec<&str> = locals
            .iter()
            .filter(|local| !local.sloppy_global_fallback && !local.from_env)
            .map(|local| local.name.as_str())
            .collect();
        sort_strs(&mut names);
        names.dedup();
        names
    };
    let is_local_non_env =
        |name: &str| !local_non_env.is_empty() && local_non_env.binary_search(&name).is_ok();

    let mut closure_ref_raw: Vec<&str> =
        Vec::with_capacity(global_names.len() + nested_global_raw.len());
    for name in &global_names {
        if !is_local_non_env(name.as_str()) {
            closure_ref_raw.push(name.as_str());
        }
    }
    closure_ref_raw.extend(nested_global_raw);
    let closure_referenced_global_names = finish_sorted_unique(closure_ref_raw);

    written_raw.retain(|name| !is_local_non_env(name));
    let written_binding_names = finish_sorted_unique(written_raw);

    let closure_written_binding_names = if nested_written_raw.is_empty() {
        written_binding_names.clone()
    } else {
        let mut combined: Vec<&str> =
            Vec::with_capacity(written_binding_names.len() + nested_written_raw.len());
        combined.extend(written_binding_names.iter().map(String::as_str));
        combined.extend(nested_written_raw);
        finish_sorted_unique(combined)
    };

    let needs_arguments_object = if compute_needs_arguments {
        global_names
            .binary_search_by(|n| n.as_str().cmp("arguments"))
            .is_ok()
            || contains_direct_eval
            || deletes_arguments
            || (arguments_slot.is_some() && (creates_closures || loads_arguments_slot))
    } else {
        false
    };

    let readonly_received_upvalue_slots = if !received_fits
        || creates_capturing_closures
        || contains_direct_eval
        || contains_with
        || writes_or_rebinds_received
    {
        0
    } else {
        received_mask
    };

    SinglePassAnalysis {
        global_names,
        sloppy_global_assignment_names,
        closure_referenced_global_names,
        written_binding_names,
        closure_written_binding_names,
        creates_closures,
        creates_capturing_closures,
        needs_arguments_object,
        loads_arguments_global,
        contains_direct_eval,
        can_suspend,
        contains_top_level_await,
        contains_with,
        contains_super_operation,
        uses_lexical_this,
        reads_new_target,
        prologue_end,
        nested_dynamic_scope_tree,
        nested_lexical_owner,
        nested_receiver,
        used_local_slots,
        readonly_received_upvalue_slots,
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

// Guard against accidental enum bloat on stack-IR `Op` (cold/large variants
// remain boxed so `Vec<Op>` stays compact at 32 bytes/op on 64-bit hosts).
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Op>() <= 32);

#[cfg(test)]
mod tests;

#[cfg(test)]
mod test_construction;
