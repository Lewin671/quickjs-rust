//! Static protected-region plan: which handlers are live at each op, and where
//! every `return` and jump that leaves a region goes.
//!
//! The compiler brackets every protected region with `EnterTry`/`ExitTry`
//! markers. When the handler state is a function of the program counter alone,
//! lowering drops the markers: entering and leaving a region executes nothing,
//! and an unwind finds the live handlers in the span table this plan yields
//! (`reg_code::TrySpan`). A body whose handler state is not positional keeps the
//! run-time `try_stack`: one that opens a `with` scope or a class (their
//! unwind work depends on run-time depth) and any shape the simulation below
//! cannot prove positional.
//!
//! The simulation walks the ops in emission order with one rule per marker:
//! `EnterTry` opens a try-state span, `ExitTry` closes the innermost span, and
//! reaching a handler's catch target reopens it in catch state (the thrown
//! value consumed the catch, so a second throw goes to the finalizer only).
//! Code after an `ExitTry` is outside the region even when it lies below the
//! region's recorded `end`: `for-of` and destructuring close the iterator
//! there, and a throw from that close must not reach the region's own handler.
//!
//! Soundness rests on checks that make the plan `None` instead of guessing:
//! every catch target must be reached with exactly the stack its `EnterTry`
//! saw, every finalizer target must sit outside its region, `ExitTry` never
//! pops an empty stack, the stack is empty at the end, every plain jump
//! (conditional or not) keeps the same innermost span, and an `AbruptJump`
//! leaves exactly the spans its target is outside of.
//!
//! **Exits.** An unwind releases nothing but operand registers, and a `return`
//! or `break` statement has none, so in a positional body an exit through
//! finalizer-less regions is a plain `Return` or `Jump`. One that crosses a
//! finalizer stores its kind (and value) in that finalizer's completion slots
//! and jumps to it; the finalizer's `EndFinally` compares the kind with the
//! exits known to pass through it and continues each of them the same way.
//! Only a throw, and a `return` injected into a suspended generator, need the
//! unwinder.

use crate::Value;

use crate::bytecode::ir::{CompletionSlots, Op};
use crate::bytecode::vm_try::CompletionKind;

/// Sentinel for "no enclosing span".
pub(in crate::bytecode) const NO_SPAN: usize = usize::MAX;

/// A maximal run of ops during which one handler is live in one state.
#[derive(Clone, Debug)]
pub(in crate::bytecode) struct OpSpan {
    /// First op covered.
    pub(in crate::bytecode) start: usize,
    /// First op not covered (the closing `ExitTry`).
    pub(in crate::bytecode) end: usize,
    /// Ordinal of the owning `EnterTry` among all `EnterTry` ops.
    pub(in crate::bytecode) handler: usize,
    /// True once the thrown value has taken the handler's catch.
    pub(in crate::bytecode) catch_active: bool,
    /// Enclosing span, or [`NO_SPAN`].
    pub(in crate::bytecode) parent: usize,
}

/// How a `return` or jump leaves its position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode) enum Exit {
    /// No finalizer is in the way.
    Direct,
    /// Through the finalizer at `target`, which continues it.
    Finalizer {
        target: usize,
        completion: CompletionSlots,
    },
}

/// The statically known exits that a finalizer continues when it ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::bytecode) struct FinalizerEnd {
    pub(in crate::bytecode) returns: Option<Exit>,
    /// `(jump target, how it goes on)`.
    pub(in crate::bytecode) jumps: Vec<(usize, Exit)>,
}

#[derive(Debug, Default)]
pub(in crate::bytecode) struct RegionPlan {
    /// True when every handler frame is a function of the program counter.
    pub(in crate::bytecode) positional: bool,
    pub(in crate::bytecode) spans: Vec<OpSpan>,
    /// Sorted by the pc of each `Return` and `AbruptJump`.
    exits: Vec<(usize, Exit)>,
    /// Sorted by the pc of each `EndFinally`.
    finalizer_ends: Vec<(usize, FinalizerEnd)>,
    /// Sorted by `CompletionKind`; constant-pool index of each completion kind.
    kinds: Vec<(CompletionKind, u32)>,
}

/// One `EnterTry`, by ordinal.
struct Region {
    enter: usize,
    end: usize,
    catch: Option<usize>,
    finalizer: Option<Exit>,
    end_finally: Option<usize>,
}

impl RegionPlan {
    pub(in crate::bytecode) fn exit_at(&self, pc: usize) -> Option<Exit> {
        self.exits
            .binary_search_by_key(&pc, |&(entry_pc, _)| entry_pc)
            .ok()
            .map(|idx| self.exits[idx].1)
    }

    pub(in crate::bytecode) fn finalizer_end(&self, pc: usize) -> &FinalizerEnd {
        let idx = self
            .finalizer_ends
            .binary_search_by_key(&pc, |&(entry_pc, _)| entry_pc)
            .expect("finalizer end pc registered");
        &self.finalizer_ends[idx].1
    }

    pub(in crate::bytecode) fn finalizer_end_pcs(&self) -> impl Iterator<Item = usize> + '_ {
        self.finalizer_ends.iter().map(|&(pc, _)| pc)
    }

    fn finalizer_end_mut(&mut self, pc: usize) -> &mut FinalizerEnd {
        match self
            .finalizer_ends
            .binary_search_by_key(&pc, |&(entry_pc, _)| entry_pc)
        {
            Ok(idx) => &mut self.finalizer_ends[idx].1,
            Err(idx) => {
                self.finalizer_ends
                    .insert(idx, (pc, FinalizerEnd::default()));
                &mut self.finalizer_ends[idx].1
            }
        }
    }

    pub(in crate::bytecode) fn compute(code: &[Op]) -> Self {
        let mut end_finally: Vec<(CompletionSlots, usize)> = Vec::new();
        for (pc, op) in code.iter().enumerate() {
            if let Op::EndFinally(completion) = op {
                if let Some(entry) = end_finally.iter_mut().find(|(c, _)| c == completion) {
                    entry.1 = pc;
                } else {
                    end_finally.push((*completion, pc));
                }
            }
        }
        let regions: Vec<Region> = code
            .iter()
            .enumerate()
            .filter_map(|(enter, op)| {
                let Op::EnterTry {
                    catch,
                    finally,
                    end,
                } = op
                else {
                    return None;
                };
                Some(Region {
                    enter,
                    end: *end,
                    catch: *catch,
                    finalizer: finally.map(|finally| Exit::Finalizer {
                        target: finally.target,
                        completion: finally.completion,
                    }),
                    end_finally: finally.and_then(|finally| {
                        end_finally
                            .iter()
                            .find(|&&(c, _)| c == finally.completion)
                            .map(|&(_, pc)| pc)
                    }),
                })
            })
            .collect();
        if regions.is_empty() {
            return Self {
                positional: true,
                ..Self::default()
            };
        }
        Self::simulate(code, &regions).unwrap_or_default()
    }

    fn simulate(code: &[Op], regions: &[Region]) -> Option<Self> {
        let len = code.len();
        if code
            .iter()
            .any(|op| matches!(op, Op::EnterWith | Op::NewClass { .. }))
        {
            return None;
        }
        let mut catch_at: Vec<(usize, usize)> = Vec::new();
        for (handler, region) in regions.iter().enumerate() {
            if let Some(target) = region.catch {
                if target <= region.enter
                    || target >= len
                    || catch_at.iter().any(|&(t, _)| t == target)
                {
                    return None;
                }
                catch_at.push((target, handler));
            }
            if let Some(Exit::Finalizer { completion, .. }) = region.finalizer {
                // The exits below read the slots as fast local operands.
                if region.end_finally.is_none() || completion.value() >= 128 {
                    return None;
                }
            }
        }

        let mut stack: Vec<usize> = Vec::new();
        let mut spans: Vec<OpSpan> = Vec::new();
        // `before[pc]`: innermost span live just before op `pc` runs.
        let mut before = vec![NO_SPAN; len + 1];
        // Innermost span when each region was opened.
        let mut outer_of = vec![None; regions.len()];
        for pc in 0..len {
            if let Some(&(_, handler)) = catch_at.iter().find(|&&(t, _)| t == pc) {
                let outer = outer_of[handler]?;
                if stack.last().copied().unwrap_or(NO_SPAN) != outer {
                    return None;
                }
                stack.push(spans.len());
                spans.push(OpSpan {
                    start: pc,
                    end: usize::MAX,
                    handler,
                    catch_active: true,
                    parent: outer,
                });
            }
            let top = stack.last().copied().unwrap_or(NO_SPAN);
            before[pc] = top;
            match &code[pc] {
                Op::EnterTry { .. } => {
                    let handler = regions
                        .binary_search_by_key(&pc, |region| region.enter)
                        .expect("EnterTry pc registered in regions");
                    outer_of[handler] = Some(top);
                    stack.push(spans.len());
                    spans.push(OpSpan {
                        start: pc + 1,
                        end: usize::MAX,
                        handler,
                        catch_active: false,
                        parent: top,
                    });
                }
                Op::ExitTry => {
                    let id = stack.pop()?;
                    spans[id].end = pc;
                }
                _ => {}
            }
        }
        if !stack.is_empty() || spans.iter().any(|span| span.end == usize::MAX) {
            return None;
        }
        for (region, outer) in regions.iter().zip(&outer_of) {
            if let Some(Exit::Finalizer { target, .. }) = region.finalizer
                && (target >= len || Some(before[target]) != *outer)
            {
                return None;
            }
        }

        let mut plan = Self {
            positional: true,
            spans,
            ..Self::default()
        };
        for (pc, op) in code.iter().enumerate() {
            match op {
                Op::Jump(target)
                | Op::JumpIfFalse(target)
                | Op::JumpIfTrue(target)
                | Op::JumpIfNotNullish(target)
                    if *target > len || before[*target] != before[pc] =>
                {
                    return None;
                }
                Op::AbruptJump(target) => {
                    let exit = plan.route(regions, &before, pc, Some(*target))?;
                    plan.exits.push((pc, exit));
                }
                Op::Return => {
                    let exit = plan.route(regions, &before, pc, None)?;
                    plan.exits.push((pc, exit));
                }
                Op::EndFinally(_) => {
                    plan.finalizer_end_mut(pc);
                }
                _ => {}
            }
        }
        Some(plan)
    }

    /// Resolves the exit at `pc` to `target`, or out of the function, and
    /// registers it with every finalizer it passes. `None` if the handlers it
    /// leaves are not exactly those the target is outside of.
    fn route(
        &mut self,
        regions: &[Region],
        before: &[usize],
        pc: usize,
        target: Option<usize>,
    ) -> Option<Exit> {
        let mut id = before[pc];
        while id != NO_SPAN {
            let region = &regions[self.spans[id].handler];
            if target.is_some_and(|target| (region.enter + 1..region.end).contains(&target)) {
                break;
            }
            if let (Some(exit), Some(end)) = (region.finalizer, region.end_finally) {
                let known = self.finalizer_end_mut(end);
                let is_new = match target {
                    None => known.returns.is_none(),
                    Some(target) => known.jumps.iter().all(|&(known, _)| known != target),
                };
                if is_new {
                    // A finalizer lies outside its own region, so this recursion
                    // climbs one region per step.
                    let onward = self.route(regions, before, end, target)?;
                    let known = self.finalizer_end_mut(end);
                    match target {
                        None => known.returns = Some(onward),
                        Some(target) => known.jumps.push((target, onward)),
                    }
                }
                return Some(exit);
            }
            id = self.spans[id].parent;
        }
        match target {
            Some(target) if target >= before.len() || before[target] != id => None,
            _ => Some(Exit::Direct),
        }
    }

    /// Adds the completion kinds that the lowered exits store and compare to
    /// the constant pool. A pool too large for a compare's operand falls back to
    /// the run-time stack.
    pub(in crate::bytecode) fn intern_completion_kinds(&mut self, constants: &mut Vec<Value>) {
        let mut kinds: Vec<CompletionKind> = Vec::new();
        for (_, end) in &self.finalizer_ends {
            kinds.extend(end.returns.map(|_| CompletionKind::Return));
            kinds.extend(
                end.jumps
                    .iter()
                    .map(|&(target, _)| CompletionKind::Jump(target)),
            );
        }
        sort_completion_kinds(&mut kinds);
        kinds.dedup();
        if kinds.is_empty() {
            return;
        }
        if constants.len() + kinds.len() > usize::from(u16::MAX) {
            *self = Self::default();
            return;
        }
        self.kinds.clear();
        for kind in kinds {
            self.kinds.push((kind, constants.len() as u32));
            constants.push(kind.to_value());
        }
    }

    pub(in crate::bytecode) fn kind_constant(&self, kind: CompletionKind) -> u32 {
        let idx = self
            .kinds
            .binary_search_by_key(&kind, |&(k, _)| k)
            .expect("completion kind interned");
        self.kinds[idx].1
    }
}

fn sort_completion_kinds(slice: &mut [CompletionKind]) {
    fn sift_down(slice: &mut [CompletionKind], mut root: usize, end: usize) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::ir::Finalizer;

    const SLOTS: CompletionSlots = CompletionSlots(0);

    fn enter(catch: Option<usize>, finally: Option<usize>, end: usize) -> Op {
        Op::EnterTry {
            catch,
            finally: finally.map(|target| Finalizer {
                target,
                completion: SLOTS,
            }),
            end,
        }
    }

    fn through(target: usize) -> Exit {
        Exit::Finalizer {
            target,
            completion: SLOTS,
        }
    }

    #[test]
    fn try_catch_splits_into_try_and_catch_spans() {
        // 0 enter(catch 4) 1 Throw 2 ExitTry 3 Jump(6) 4 Pop 5 ExitTry 6 Return
        let code = vec![
            enter(Some(4), None, 6),
            Op::Throw,
            Op::ExitTry,
            Op::Jump(6),
            Op::Pop,
            Op::ExitTry,
            Op::Return,
        ];
        let plan = RegionPlan::compute(&code);
        assert!(plan.positional);
        assert_eq!(plan.spans.len(), 2);
        assert_eq!((plan.spans[0].start, plan.spans[0].end), (1, 2));
        assert!(!plan.spans[0].catch_active);
        assert_eq!((plan.spans[1].start, plan.spans[1].end), (4, 5));
        assert!(plan.spans[1].catch_active);
        assert_eq!(plan.exit_at(6), Some(Exit::Direct));
    }

    #[test]
    fn code_between_exit_and_catch_target_is_outside_the_region() {
        // The Jump after the first ExitTry (op 3) is in the gap.
        let code = vec![
            enter(Some(4), None, 6),
            Op::Pop,
            Op::ExitTry,
            Op::Jump(6),
            Op::Pop,
            Op::ExitTry,
            Op::Return,
        ];
        let plan = RegionPlan::compute(&code);
        assert!(
            plan.spans
                .iter()
                .all(|span| !(span.start..span.end).contains(&3))
        );
    }

    #[test]
    fn exits_go_through_the_finalizers_they_cross_and_no_others() {
        let code = vec![
            enter(None, Some(6), 6), // 0
            Op::Return,              // 1
            Op::AbruptJump(9),       // 2
            Op::AbruptJump(8),       // 3
            Op::ExitTry,             // 4
            Op::Jump(6),             // 5
            Op::Pop,                 // 6: the finalizer
            Op::EndFinally(SLOTS),   // 7
            Op::Return,              // 8
            Op::Return,              // 9
        ];
        let plan = RegionPlan::compute(&code);
        assert!(plan.positional);
        for exit in [1, 2, 3] {
            assert_eq!(plan.exit_at(exit), Some(through(6)), "{exit}");
        }
        assert_eq!(plan.exit_at(8), Some(Exit::Direct));
        assert_eq!(
            *plan.finalizer_end(7),
            FinalizerEnd {
                returns: Some(Exit::Direct),
                jumps: vec![(9, Exit::Direct), (8, Exit::Direct)],
            }
        );
    }

    #[test]
    fn exits_through_a_catch_only_handler_are_direct() {
        let code = vec![
            enter(Some(4), None, 7), // 0
            Op::Return,              // 1
            Op::AbruptJump(7),       // 2
            Op::ExitTry,             // 3
            Op::Pop,                 // 4: the catch
            Op::Return,              // 5
            Op::ExitTry,             // 6
            Op::Return,              // 7
        ];
        let plan = RegionPlan::compute(&code);
        assert!(plan.positional);
        assert!(plan.exits.iter().all(|&(_, exit)| exit == Exit::Direct));
    }

    #[test]
    fn a_jump_that_leaves_a_region_below_its_target_is_rejected() {
        // The target is still inside the outer region but below its `ExitTry`.
        let code = vec![
            enter(None, None, 5),
            enter(None, None, 3),
            Op::AbruptJump(4),
            Op::ExitTry,
            Op::ExitTry,
            Op::Return,
        ];
        assert!(RegionPlan::compute(&code).positional);
        let code = vec![
            enter(None, None, 6),
            Op::AbruptJump(4),
            Op::ExitTry,
            enter(None, None, 5),
            Op::Pop,
            Op::ExitTry,
            Op::Return,
        ];
        assert!(!RegionPlan::compute(&code).positional);
    }

    #[test]
    fn with_scopes_and_classes_keep_the_runtime_stack() {
        let code = vec![enter(None, None, 3), Op::EnterWith, Op::ExitTry, Op::Return];
        let plan = RegionPlan::compute(&code);
        assert!(!plan.positional);
        assert!(plan.spans.is_empty());
    }

    #[test]
    fn a_jump_into_a_region_from_outside_is_rejected() {
        let code = vec![
            Op::Jump(2),
            enter(None, None, 4),
            Op::Pop,
            Op::ExitTry,
            Op::Return,
        ];
        assert!(!RegionPlan::compute(&code).positional);
    }

    #[test]
    fn unbalanced_exit_try_is_rejected() {
        let code = vec![Op::ExitTry, enter(None, None, 3), Op::Return];
        assert!(!RegionPlan::compute(&code).positional);
    }

    #[test]
    fn nested_regions_chain_through_parents() {
        let code = vec![
            enter(None, Some(9), 9),
            enter(Some(5), None, 7),
            Op::Pop,
            Op::ExitTry,
            Op::Jump(7),
            Op::Pop,
            Op::ExitTry,
            Op::ExitTry,
            Op::Jump(9),
            Op::Pop,
            Op::EndFinally(SLOTS),
            Op::Return,
        ];
        let plan = RegionPlan::compute(&code);
        assert!(plan.positional, "{plan:?}");
        let inner = plan
            .spans
            .iter()
            .position(|span| span.handler == 1 && !span.catch_active)
            .unwrap();
        assert_eq!(plan.spans[plan.spans[inner].parent].handler, 0);
        let catch = plan
            .spans
            .iter()
            .position(|span| span.handler == 1 && span.catch_active)
            .unwrap();
        assert_eq!(plan.spans[plan.spans[catch].parent].handler, 0);
    }

    fn function_code(source: &str, name: &str) -> std::rc::Rc<crate::bytecode::ir::Bytecode> {
        let script = qjs_parser::parse_script(source).expect("script parses");
        let top = crate::bytecode::compiler::compile_script(&script).expect("script compiles");
        let template = top
            .reg_code
            .functions
            .iter()
            .find(|f| f.name.as_ref().is_some_and(|n| n.eq_str(name)))
            .unwrap_or_else(|| panic!("missing function {name}"));
        std::rc::Rc::clone(&template.bytecode)
    }

    fn markers(code: &crate::bytecode::ir::Bytecode) -> usize {
        use crate::bytecode::reg_code::RegOp;
        code.reg_code
            .insts
            .iter()
            .filter(|inst| matches!(inst.op, RegOp::EnterTry | RegOp::ExitTry))
            .count()
    }

    #[test]
    fn try_catch_lowers_to_spans_without_marker_instructions() {
        let code = function_code(
            "function f(a) { try { return g(a); } catch (e) { return 0; } } function g(x) { return x; }",
            "f",
        );
        assert!(code.reg_code.positional_try);
        assert_eq!(markers(&code), 0);
        assert_eq!(code.reg_code.try_handlers().len(), 1);
        // One span for the protected body, one for the catch body.
        let states: Vec<bool> = code
            .reg_code
            .try_spans()
            .iter()
            .map(|s| s.catch_active)
            .collect();
        assert_eq!(states, vec![false, true]);
    }

    #[test]
    fn exits_lower_to_ordinary_instructions() {
        use crate::bytecode::reg_code::RegOp;
        let count = |code: &crate::bytecode::ir::Bytecode, op: RegOp| {
            code.reg_code.insts.iter().filter(|i| i.op == op).count()
        };
        let plain = function_code(
            "function f(a) { for (;;) { try { if (a) break; return a; } catch (e) { continue; } } }",
            "f",
        );
        assert_eq!(count(&plain, RegOp::AbruptJump), 0);
        assert_eq!(count(&plain, RegOp::EndFinally), 0);
        // One `Return` for the finalizer to resume, one for the end of the body.
        let finalized = function_code(
            "function f(a) { try { try { return a; } finally { a = 1; } } finally { a = 2; } }",
            "f",
        );
        assert_eq!(count(&finalized, RegOp::Return), 2);
        assert_eq!(count(&finalized, RegOp::EndFinally), 2);
        assert_eq!(count(&finalized, RegOp::AbruptJump), 0);
        let tpl = finalized.frame_template().expect("template");
        assert!(
            tpl.static_active_base(),
            "completion slots start initialized"
        );
    }

    #[test]
    fn with_and_class_bodies_keep_the_runtime_stack() {
        use crate::bytecode::reg_code::RegOp;
        let with = function_code(
            "function f(o) { with (o) { try { x; } catch (e) { } } }",
            "f",
        );
        assert!(!with.reg_code.positional_try);
        assert!(with.reg_code.insts.iter().any(|i| i.op == RegOp::EnterTry));
        let class = function_code("function f() { try { class A {} } catch (e) { } }", "f");
        assert!(!class.reg_code.positional_try);
    }

    #[test]
    fn spans_keep_the_close_after_a_region_outside_it() {
        // Array destructuring closes the iterator after `ExitTry`; that code sits
        // below the region's end yet must not be covered by any span.
        let code = function_code("function f(it) { const [a] = it; return a; }", "f");
        assert!(code.reg_code.positional_try);
        let handler = &code.reg_code.try_handlers()[0];
        let covered: usize = code
            .reg_code
            .try_spans()
            .iter()
            .map(|s| (s.end - s.start) as usize)
            .sum();
        assert!(
            covered < handler.end - handler.start,
            "close must be uncovered"
        );
    }
}
