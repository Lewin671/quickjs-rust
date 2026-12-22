//! Static protected-region plan: which handler frames are live at each op.
//!
//! The compiler brackets every protected region with `EnterTry`/`ExitTry`
//! markers. When the handler state is a function of the program counter alone,
//! lowering drops the markers: entering and leaving a region executes nothing,
//! and an unwind rebuilds the frame stack from the span table this plan yields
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
//! pops an empty stack, the stack is empty at the end, and every plain jump
//! (conditional or not) keeps the same innermost span. A jump the compiler
//! routes through the unwinder (`AbruptJump`) may leave spans.

use std::collections::HashMap;

use super::ir::Op;

/// Sentinel for "no enclosing span".
pub(super) const NO_SPAN: usize = usize::MAX;

/// A maximal run of ops during which one handler is live in one state.
#[derive(Clone, Debug)]
pub(super) struct OpSpan {
    /// First op covered.
    pub(super) start: usize,
    /// First op not covered (the closing `ExitTry`).
    pub(super) end: usize,
    /// Ordinal of the owning `EnterTry` among all `EnterTry` ops.
    pub(super) handler: usize,
    /// True once the thrown value has taken the handler's catch.
    pub(super) catch_active: bool,
    /// Enclosing span, or [`NO_SPAN`].
    pub(super) parent: usize,
}

#[derive(Debug, Default)]
pub(super) struct RegionPlan {
    /// True when every handler frame is a function of the program counter.
    pub(super) positional: bool,
    pub(super) spans: Vec<OpSpan>,
    /// Per op: a `Return` that some enclosing handler's finalizer must see.
    pub(super) finalizing_return: Vec<bool>,
}

impl RegionPlan {
    pub(super) fn compute(code: &[Op]) -> Self {
        let enters: Vec<usize> = code
            .iter()
            .enumerate()
            .filter_map(|(pc, op)| matches!(op, Op::EnterTry { .. }).then_some(pc))
            .collect();
        if enters.is_empty() {
            return Self {
                positional: true,
                ..Self::default()
            };
        }
        Self::simulate(code, &enters).unwrap_or_default()
    }

    fn simulate(code: &[Op], enters: &[usize]) -> Option<Self> {
        let len = code.len();
        if code
            .iter()
            .any(|op| matches!(op, Op::EnterWith | Op::NewClass { .. }))
        {
            return None;
        }
        let ordinal: HashMap<usize, usize> = enters
            .iter()
            .enumerate()
            .map(|(ordinal, &pc)| (pc, ordinal))
            .collect();
        let mut catch_at: HashMap<usize, usize> = HashMap::new();
        for &enter in enters {
            let Op::EnterTry { catch, .. } = &code[enter] else {
                unreachable!("enters lists EnterTry ops");
            };
            if let Some(target) = *catch
                && (target <= enter || target >= len || catch_at.insert(target, enter).is_some())
            {
                return None;
            }
        }

        let mut stack: Vec<usize> = Vec::new();
        let mut spans: Vec<OpSpan> = Vec::new();
        // `before[pc]`: innermost span live just before op `pc` runs.
        let mut before = vec![NO_SPAN; len + 1];
        // Stack depth and innermost span when each `EnterTry` ran.
        let mut entered: HashMap<usize, (usize, usize)> = HashMap::new();
        for pc in 0..len {
            if let Some(&enter) = catch_at.get(&pc) {
                let &(depth, outer) = entered.get(&enter)?;
                if stack.len() != depth || stack.last().copied().unwrap_or(NO_SPAN) != outer {
                    return None;
                }
                stack.push(spans.len());
                spans.push(OpSpan {
                    start: pc,
                    end: usize::MAX,
                    handler: ordinal[&enter],
                    catch_active: true,
                    parent: outer,
                });
            }
            let top = stack.last().copied().unwrap_or(NO_SPAN);
            before[pc] = top;
            match &code[pc] {
                Op::EnterTry { .. } => {
                    entered.insert(pc, (stack.len(), top));
                    stack.push(spans.len());
                    spans.push(OpSpan {
                        start: pc + 1,
                        end: usize::MAX,
                        handler: ordinal[&pc],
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
                    // The unwinder leaves every region that does not contain
                    // the target; what remains must be the target's own stack.
                    let mut id = before[pc];
                    while id != NO_SPAN {
                        let enter = enters[spans[id].handler];
                        let Op::EnterTry { end, .. } = &code[enter] else {
                            unreachable!("enters lists EnterTry ops");
                        };
                        if (enter + 1..*end).contains(target) {
                            break;
                        }
                        id = spans[id].parent;
                    }
                    if *target > len || before[*target] != id {
                        return None;
                    }
                }
                Op::EnterTry {
                    finally: Some(target),
                    ..
                } => {
                    let &(_, outer) = entered.get(&pc)?;
                    if *target >= len || before[*target] != outer {
                        return None;
                    }
                }
                _ => {}
            }
        }

        let mut finalizing_return = vec![false; len];
        for (pc, op) in code.iter().enumerate() {
            if !matches!(op, Op::Return) {
                continue;
            }
            let mut id = before[pc];
            while id != NO_SPAN {
                let span = &spans[id];
                if matches!(
                    &code[enters[span.handler]],
                    Op::EnterTry {
                        finally: Some(_),
                        ..
                    }
                ) {
                    finalizing_return[pc] = true;
                    break;
                }
                id = span.parent;
            }
        }

        Some(Self {
            positional: true,
            spans,
            finalizing_return,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enter(catch: Option<usize>, finally: Option<usize>, end: usize) -> Op {
        Op::EnterTry {
            catch,
            finally,
            end,
            catch_scope: None,
            cleanup_slots: Vec::new(),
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
        assert_eq!(plan.finalizing_return, vec![false; 7]);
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
    fn return_under_a_finalizer_is_finalizing() {
        // 0 enter(finally 4) 1 Return 2 ExitTry 3 Jump(5) 4 BeginFinally 5.. EndFinally
        let code = vec![
            enter(None, Some(4), 4),
            Op::Return,
            Op::ExitTry,
            Op::Jump(4),
            Op::BeginFinally(6),
            Op::EndFinally,
            Op::Return,
        ];
        let plan = RegionPlan::compute(&code);
        assert!(plan.positional);
        assert!(plan.finalizing_return[1]);
        assert!(!plan.finalizing_return[6]);
    }

    #[test]
    fn return_inside_catch_only_handler_is_plain() {
        // 0 enter(catch 3) 1 Return 2 ExitTry 3 Pop 4 Return 5 ExitTry 6 Return
        let code = vec![
            enter(Some(3), None, 6),
            Op::Return,
            Op::ExitTry,
            Op::Pop,
            Op::Return,
            Op::ExitTry,
            Op::Return,
        ];
        let plan = RegionPlan::compute(&code);
        assert!(plan.positional);
        assert_eq!(plan.finalizing_return, vec![false; 7]);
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
            Op::BeginFinally(11),
            Op::EndFinally,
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

    fn function_code(source: &str, name: &str) -> std::rc::Rc<super::super::ir::Bytecode> {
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

    fn markers(code: &super::super::ir::Bytecode) -> usize {
        use super::super::reg_code::RegOp;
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
        assert_eq!(code.reg_code.try_handlers.len(), 1);
        // One span for the protected body, one for the catch body.
        let states: Vec<bool> = code
            .reg_code
            .try_spans
            .iter()
            .map(|s| s.catch_active)
            .collect();
        assert_eq!(states, vec![false, true]);
    }

    #[test]
    fn a_catchless_return_stays_plain_and_a_finalized_one_does_not() {
        use super::super::reg_code::RegOp;
        let plain = function_code("function f(a) { try { return a; } catch (e) { } }", "f");
        assert!(
            plain
                .reg_code
                .insts
                .iter()
                .all(|i| i.op != RegOp::ReturnFinalizing)
        );
        let fin = function_code(
            "function f(a) { try { return a; } finally { a = 1; } }",
            "f",
        );
        assert!(
            fin.reg_code
                .insts
                .iter()
                .any(|i| i.op == RegOp::ReturnFinalizing)
        );
        let for_of = function_code("function f(a) { for (var x of a) { return x; } }", "f");
        assert!(
            for_of
                .reg_code
                .insts
                .iter()
                .any(|i| i.op == RegOp::ReturnFinalizing)
        );
    }

    #[test]
    fn with_and_class_bodies_keep_the_runtime_stack() {
        use super::super::reg_code::RegOp;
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
        let handler = &code.reg_code.try_handlers[0];
        let covered: usize = code
            .reg_code
            .try_spans
            .iter()
            .map(|s| (s.end - s.start) as usize)
            .sum();
        assert!(
            covered < handler.end - handler.start,
            "close must be uncovered"
        );
    }
}
