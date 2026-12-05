use super::OvertestingIndex;
use crate::ast::codebase::FuncId;
use crate::ast::item::Visibility;
use crate::ast::similarity::{AstKind, NodeLabel};
use std::collections::{HashMap, HashSet, VecDeque};

/// Memoized, cycle-safe evaluator for whether a production function is structurally trivial
/// (bare getters, setters, plain field-assign constructors, identity/constant functions, and
/// cycle-free wrappers over trivial targets).
pub(super) struct TrivialityAnalyzer<'a> {
    index: &'a OvertestingIndex<'a>,
    max_trivial_nodes: usize,
    memo: HashMap<FuncId, bool>,
    visiting: HashSet<FuncId>,
}

impl<'a> TrivialityAnalyzer<'a> {
    pub(super) fn new(index: &'a OvertestingIndex<'a>, max_trivial_nodes: usize) -> Self {
        Self {
            index,
            max_trivial_nodes,
            memo: HashMap::new(),
            visiting: HashSet::new(),
        }
    }

    pub(super) fn is_trivial(&mut self, func_id: FuncId) -> bool {
        self.visiting.clear();
        self.eval(func_id)
    }

    fn eval(&mut self, func_id: FuncId) -> bool {
        if let Some(&cached) = self.memo.get(&func_id) {
            return cached;
        }
        if !self.visiting.insert(func_id) {
            return false;
        }

        let func = self.index.codebase().func(func_id);
        let tree = &func.decl.body_tree;
        debug_assert_eq!(func.decl.calls.len(), func.resolved_callees.len());
        let resolved_call_count = func
            .resolved_callees
            .iter()
            .enumerate()
            .filter(|(idx, r)| r.is_some() || func.ambiguous_callees.contains_key(idx))
            .count();
        let mut trivial = !self.index.is_test_code(func)
            && !tree.is_empty()
            && tree.len() <= self.max_trivial_nodes
            && !func.has_unresolved_constructions
            && resolved_call_count == func.resolved_callees.len();

        if trivial {
            let mut body_call_count = 0usize;
            for node in tree.nodes() {
                match node.label() {
                    NodeLabel::Struct(
                        AstKind::If
                        | AstKind::Branch
                        | AstKind::BranchArm
                        | AstKind::Loop
                        | AstKind::Try
                        | AstKind::Closure
                        | AstKind::Index
                        | AstKind::Binary
                        | AstKind::ShortCircuit
                        | AstKind::Unary
                        | AstKind::CompoundAssign
                        | AstKind::Jump
                        | AstKind::Other,
                    ) => {
                        trivial = false;
                        break;
                    }
                    NodeLabel::Struct(AstKind::Call) => {
                        body_call_count += 1;
                    }
                    _ => {}
                }
            }
            if body_call_count > resolved_call_count {
                trivial = false;
            }
        }

        if trivial {
            for callee_id in func.all_callee_ids() {
                if !self.eval(callee_id) {
                    trivial = false;
                    break;
                }
            }
        }
        if trivial {
            // Conservatively evaluate all lifecycle constructors for overloaded types:
            // any non-trivial overload marks constructions of that type non-trivial.
            for &type_id in &func.resolved_constructions {
                for &ctor_id in self.index.lifecycle_constructors_for(type_id) {
                    if !self.eval(ctor_id) {
                        trivial = false;
                        break;
                    }
                }
                if !trivial {
                    break;
                }
            }
        }

        self.visiting.remove(&func_id);
        self.memo.insert(func_id, trivial);
        trivial
    }
}

/// Compute effective cyclomatic complexity (`1 + decision_points`) for `target_id`, folding in
/// decision points of non-public same-module production helpers up to `max_depth` hops.
pub(super) fn effective_complexity(
    index: &OvertestingIndex<'_>,
    target_id: FuncId,
    max_depth: usize,
) -> usize {
    let target = index.codebase().func(target_id);
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(target_id);
    queue.push_back((target_id, 0usize));

    let mut decisions = 0usize;
    while let Some((cur_id, depth)) = queue.pop_front() {
        let cur = index.codebase().func(cur_id);
        let tree = &cur.decl.body_tree;
        for node in tree.nodes() {
            match node.label() {
                // Deliberately count `Try` (`?`, `try`) as a decision point alongside branches.
                NodeLabel::Struct(
                    AstKind::If | AstKind::Loop | AstKind::Try | AstKind::ShortCircuit,
                ) => {
                    decisions += 1;
                }
                NodeLabel::Struct(AstKind::Branch) => {
                    let arms = node
                        .children()
                        .iter()
                        .filter(|&&child_idx| {
                            tree.nodes().get(child_idx).is_some_and(|child| {
                                matches!(child.label(), NodeLabel::Struct(AstKind::BranchArm))
                            })
                        })
                        .count();
                    decisions += arms.saturating_sub(1);
                }
                _ => {}
            }
        }

        if depth >= max_depth {
            continue;
        }
        for callee_id in cur.all_callee_ids() {
            let callee = index.codebase().func(callee_id);
            if !index.is_test_code(callee)
                && (callee.decl.visibility != Visibility::Public
                    || (callee.resolved_owner.is_some()
                        && callee.resolved_owner == target.resolved_owner))
                && callee.module_path == target.module_path
                && visited.insert(callee_id)
            {
                queue.push_back((callee_id, depth + 1));
            }
        }
    }

    1 + decisions
}
