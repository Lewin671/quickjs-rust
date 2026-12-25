use crate::{RuntimeError, Value};

/// Only genuine completion state leaves a frame; no environment/slots apply back.
pub(crate) struct FunctionBytecodeResult {
    pub(crate) value: Result<Value, RuntimeError>,
    pub(crate) bound_this: Option<Value>,
}

/// How the bytecode loop exited: an ordinary/abrupt return value, or a
/// generator `yield` carrying the yielded value.
pub(in crate::bytecode) enum Completion {
    Return(Value),
    Yield(Value),
    /// An `await` (`Op::Await`) suspended the body. The carried value is the
    /// operand being awaited. On resume the fulfillment value (or an injected
    /// throw for a rejection) is delivered at the `await` site. Distinct from
    /// `Yield` so an async generator's driver can route the suspension to a
    /// promise reaction rather than to its consumer's next/return/throw.
    Await(Value),
    /// A `yield*` suspended the generator while delegating to an inner
    /// iterator. The yielded value is the inner iterator's result object
    /// (returned to the outer caller unwrapped). On resume the next/return/
    /// throw is forwarded to the inner iterator rather than delivered at the
    /// `yield*` site.
    YieldDelegate(Value),
    /// Async `yield*` yielded a not-done iterator result to the consumer. A
    /// later `return(v)` must first await `v` before consulting the inner
    /// iterator's `return` method.
    YieldDelegateAsync(Value),
    /// Async `yield*` suspended while awaiting an inner iterator method result
    /// before it can inspect the iterator-result object. The suspension is not
    /// consumer-facing; the async-generator driver resumes it through the
    /// promise job queue, then the same `Op::YieldDelegate` classifies the
    /// awaited result.
    YieldDelegateAwait(Value),
    YieldDelegateAwaitReturn(Value),
    YieldDelegateAwaitReturnValue(Value),
    /// The body reached `Op::FunctionPrologueEnd`, the boundary after parameter
    /// instantiation. Used only when starting a generator/async-generator: the
    /// spec performs `FunctionDeclarationInstantiation` synchronously at the
    /// call (so a parameter-binding error throws before the generator object
    /// exists), then suspends at the start of the body. The carried snapshot
    /// state is captured by the generator driver.
    PrologueEnd,
}

/// How a delegating `yield*` is resumed: this mirrors `Resume` but is staged on
/// the VM so the re-entered `Op::YieldDelegate` can forward it to the inner
/// iterator instead of having it delivered at the bytecode level.
pub(in crate::bytecode) enum ResumeMode {
    Next(Value),
    Return(Value),
    Throw(Value),
    Awaited(Value),
    AwaitRejected(Value),
    AwaitedReturn(Value),
    AwaitReturnRejected(Value),
    AwaitedReturnValue(Value),
    AwaitReturnValueRejected(Value),
}
