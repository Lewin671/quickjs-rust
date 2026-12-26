//! Loops that pass the elements of an indexed source to a callback.
//!
//! [`ElementCursor`] walks the source: it reads an element itself while that
//! cannot run JS (dense array storage, a typed array) and otherwise asks for
//! the host. [`run_element_loop`] adds the calls of `forEach`, `map`, `find`
//! and the like, whose differences are an [`ElementSink`], and [`run_reduction`]
//! those of `reduce`. Every element is read when its turn comes, so what a
//! callback did to the source is seen.

use crate::{
    RuntimeError, Value,
    bytecode::{CallbackArguments, CallbackLoop, CallbackTarget, LoopStep, run_callback_loop},
    typed_array,
};

/// Which indices are visited, and in which direction.
pub(crate) enum ElementOrder {
    Forward,
    Reverse,
    /// These ascending indices only: the ones a sparse source had at the start.
    Listed(Vec<usize>),
}

/// What an index without a property means.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Absent {
    /// `HasProperty` and `Get`: the index is skipped.
    Skip,
    /// `Get` alone: the element is what `Get` returns.
    Read,
}

pub(crate) struct ElementCursor<'a> {
    source: &'a Value,
    length: usize,
    remaining: usize,
    order: ElementOrder,
    absent: Absent,
    /// The element at the current index, when the host had to read it.
    fetched: Option<Value>,
}

/// The next element, as far as it is known without running JS.
enum Next {
    Element(Value),
    NeedsHost,
    End,
}

impl<'a> ElementCursor<'a> {
    pub(crate) fn new(
        source: &'a Value,
        length: usize,
        order: ElementOrder,
        absent: Absent,
    ) -> Self {
        Self {
            source,
            length,
            remaining: match &order {
                ElementOrder::Listed(indices) => indices.len(),
                ElementOrder::Forward | ElementOrder::Reverse => length,
            },
            order,
            absent,
            fetched: None,
        }
    }

    /// The current index; there is one while any remain.
    #[inline(always)]
    fn index(&self) -> usize {
        match &self.order {
            ElementOrder::Forward => self.length - self.remaining,
            ElementOrder::Reverse => self.remaining - 1,
            ElementOrder::Listed(indices) => indices[indices.len() - self.remaining],
        }
    }

    #[inline(always)]
    fn advance(&mut self) {
        self.remaining -= 1;
    }

    #[inline(always)]
    fn next(&mut self) -> Next {
        if self.remaining == 0 {
            return Next::End;
        }
        if let Some(value) = self.fetched.take() {
            return Next::Element(value);
        }
        match self.read_directly(self.index()) {
            Some(value) => Next::Element(value),
            None => Next::NeedsHost,
        }
    }

    #[inline(always)]
    fn read_directly(&self, index: usize) -> Option<Value> {
        if let crate::ValueView::Array(array) = self.source.view() {
            if let Some(value) = array.direct_dense_index_fast(index) {
                return Some(value);
            }
        }
        self.read_directly_slow(index)
    }

    #[inline(never)]
    fn read_directly_slow(&self, index: usize) -> Option<Value> {
        match self.source.view() {
            crate::ValueView::Array(array) => array.direct_dense_index_value(index),
            crate::ValueView::Object(object) if typed_array::is_typed_array_object(object) => {
                (self.absent == Absent::Read || typed_array::is_valid_integer_index(object, index))
                    .then(|| typed_array::get_view_element(object, index))
            }
            _ => None,
        }
    }

    /// Reads the current element with the full `HasProperty` and `Get`, moving
    /// past indices to skip.
    fn fetch(&mut self, env: &mut crate::context::Context<'_>) -> Result<(), RuntimeError> {
        while self.remaining != 0 {
            let index = self.index();
            self.fetched = match self.absent {
                Absent::Skip => {
                    crate::property::get_present_index_property(self.source, index, env)?
                }
                Absent::Read => Some(crate::property::property_index_value(
                    self.source.clone(),
                    index,
                    env,
                )?),
            };
            if self.fetched.is_some() {
                break;
            }
            self.advance();
        }
        Ok(())
    }

    /// Takes the first element, as `reduce` without an initial value does.
    pub(crate) fn take_first(
        &mut self,
        env: &mut crate::context::Context<'_>,
    ) -> Result<Option<Value>, RuntimeError> {
        self.fetch(env)?;
        let first = self.fetched.take();
        if first.is_some() {
            self.advance();
        }
        Ok(first)
    }
}

/// What becomes of a callback's result.
pub(crate) enum Flow {
    Next,
    Stop,
    /// Using this result may run JS: [`ElementSink::accept_in_host`] does it.
    Host(Value),
}

/// The part of an iteration method that differs from the others.
pub(crate) trait ElementSink {
    /// Whether `accept` looks at the element the callback was called with.
    const USES_ELEMENT: bool;

    /// Whether the source is the third argument.
    const PASSES_SOURCE: bool = true;

    #[inline(always)]
    fn uses_element(&self) -> bool {
        Self::USES_ELEMENT
    }

    /// Uses the result of the callback for `index`, without running JS.
    fn accept(&mut self, index: usize, element: &mut Value, result: Value) -> Flow;

    /// Finishes what `accept` returned as [`Flow::Host`].
    fn accept_in_host(
        &mut self,
        _index: usize,
        _element: &mut Value,
        _result: Value,
        _env: &mut crate::context::Context<'_>,
    ) -> Result<(), RuntimeError> {
        unreachable!("this sink never asks for the host")
    }
}

enum Pause {
    Finished,
    Element,
    Result(Value),
}

struct ElementLoop<'c, 's, S> {
    cursor: ElementCursor<'c>,
    sink: &'s mut S,
    element: Value,
    pause: Pause,
}

impl<S: ElementSink> CallbackLoop for ElementLoop<'_, '_, S> {
    fn step(&mut self, result: Option<Value>, arguments: &mut CallbackArguments<'_>) -> LoopStep {
        if let Some(result) = result {
            match self
                .sink
                .accept(self.cursor.index(), &mut self.element, result)
            {
                Flow::Next => self.cursor.advance(),
                Flow::Stop => {
                    self.pause = Pause::Finished;
                    return LoopStep::Leave;
                }
                Flow::Host(result) => {
                    self.pause = Pause::Result(result);
                    return LoopStep::Leave;
                }
            }
        }
        let value = match self.cursor.next() {
            Next::Element(value) => value,
            Next::NeedsHost => {
                self.pause = Pause::Element;
                return LoopStep::Leave;
            }
            Next::End => {
                self.pause = Pause::Finished;
                return LoopStep::Leave;
            }
        };
        if self.sink.uses_element() {
            self.element = value.clone();
        }
        arguments.put(0, value);
        if arguments.wants(1) {
            arguments.put(1, Value::number(self.cursor.index() as f64));
        }
        if arguments.wants(2) {
            arguments.put(2, self.cursor.source.clone());
        }
        LoopStep::Call
    }
}

/// Calls `callback(element, index, source)` for each element of `cursor` until
/// `sink` stops it.
pub(crate) fn run_element_loop<S: ElementSink>(
    cursor: ElementCursor<'_>,
    callback: &Value,
    this_value: &Value,
    sink: &mut S,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let target = CallbackTarget::new(callback, this_value, if S::PASSES_SOURCE { 3 } else { 2 });
    let mut state = ElementLoop {
        cursor,
        sink,
        element: Value::undefined(),
        pause: Pause::Finished,
    };
    loop {
        run_callback_loop(&target, &mut state, env)?;
        match std::mem::replace(&mut state.pause, Pause::Finished) {
            Pause::Finished => return Ok(()),
            Pause::Element => state.cursor.fetch(env)?,
            Pause::Result(result) => {
                let index = state.cursor.index();
                state
                    .sink
                    .accept_in_host(index, &mut state.element, result, env)?;
                state.cursor.advance();
            }
        }
    }
}

struct Reduction<'c> {
    cursor: ElementCursor<'c>,
    accumulator: Value,
    needs_host: bool,
}

impl CallbackLoop for Reduction<'_> {
    fn step(&mut self, result: Option<Value>, arguments: &mut CallbackArguments<'_>) -> LoopStep {
        if let Some(result) = result {
            self.accumulator = result;
            self.cursor.advance();
        }
        let value = match self.cursor.next() {
            Next::Element(value) => value,
            Next::NeedsHost => {
                self.needs_host = true;
                return LoopStep::Leave;
            }
            Next::End => return LoopStep::Leave,
        };
        let accumulator = std::mem::replace(&mut self.accumulator, Value::undefined());
        arguments.put(0, accumulator);
        arguments.put(1, value);
        if arguments.wants(2) {
            arguments.put(2, Value::number(self.cursor.index() as f64));
        }
        if arguments.wants(3) {
            arguments.put(3, self.cursor.source.clone());
        }
        LoopStep::Call
    }
}

/// Folds the elements of `cursor` with
/// `callback(accumulator, element, index, source)`.
pub(crate) fn run_reduction(
    cursor: ElementCursor<'_>,
    callback: &Value,
    initial: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let this_value = Value::undefined();
    let target = CallbackTarget::new(callback, &this_value, 4);
    let mut state = Reduction {
        cursor,
        accumulator: initial,
        needs_host: false,
    };
    loop {
        run_callback_loop(&target, &mut state, env)?;
        if !std::mem::take(&mut state.needs_host) {
            return Ok(state.accumulator);
        }
        state.cursor.fetch(env)?;
    }
}

/// `forEach`: the results are ignored.
pub(crate) struct IgnoreResults;

impl ElementSink for IgnoreResults {
    const USES_ELEMENT: bool = false;

    #[inline(always)]
    fn accept(&mut self, _index: usize, _element: &mut Value, _result: Value) -> Flow {
        Flow::Next
    }
}

/// `some`, `every` and the `find` family: stops at the first result whose
/// truth value is `wanted`. `keep_element` keeps the element found, not only
/// its index.
pub(crate) struct Search {
    wanted: bool,
    keep_element: bool,
    found: Option<(usize, Value)>,
}

impl Search {
    pub(crate) fn index(wanted: bool) -> Self {
        Self {
            wanted,
            keep_element: false,
            found: None,
        }
    }

    pub(crate) fn element(wanted: bool) -> Self {
        Self {
            wanted,
            keep_element: true,
            found: None,
        }
    }

    pub(crate) fn is_found(&self) -> bool {
        self.found.is_some()
    }

    /// The index found, or -1.
    pub(crate) fn into_index(self) -> Value {
        Value::number(self.found.map_or(-1.0, |(index, _)| index as f64))
    }

    /// The element found, or `undefined`.
    pub(crate) fn into_element(self) -> Value {
        self.found
            .map_or_else(Value::undefined, |(_, element)| element)
    }
}

impl ElementSink for Search {
    const USES_ELEMENT: bool = false;

    #[inline(always)]
    fn uses_element(&self) -> bool {
        self.keep_element
    }

    #[inline(always)]
    fn accept(&mut self, index: usize, element: &mut Value, result: Value) -> Flow {
        if crate::is_truthy(&result) != self.wanted {
            return Flow::Next;
        }
        self.found = Some((index, std::mem::replace(element, Value::undefined())));
        Flow::Stop
    }
}
