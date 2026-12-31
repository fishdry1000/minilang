mod call_graph;
use call_graph::CallGraph;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::{
    algorithm::{StackedStruct, UnionMap},
    compiler::{Builtin, Literal, builtin_operation},
    error::CompileError,
    lexer::Const,
    parser::{AST, ASTKind},
};

#[derive(Debug, PartialEq, Clone)]
pub(super) enum LoweredASTKind {
    Call {
        callee: ASTId,
        argument: ASTId,
    },
    Transform {
        parameter: ASTId,
        body: ASTId,
        captures: Vec<Capture>,
    },
    Literal(Literal),
    Parameter,
    FakeParameter {
        origin: ASTId,
    },
    Reference {
        slot: ASTId,
        binding: ASTId,
    },
    Builtin(Builtin),
    Tuple(Vec<ASTId>),
    Union {
        value: ASTId,
        index: usize,
        len: usize,
    },
    Bind {
        pattern: ASTId,
        value: ASTId,
    },
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) struct Capture {
    pub(super) origin: ASTId,
    pub(super) fake_parameter: ASTId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(super) struct ASTId(pub usize);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeId {
    Var(usize),
    Int,
    Float,
    Unit,
    Never,
}

#[derive(Debug, PartialEq, Clone)]
pub(super) struct LoweredAST {
    pub(super) id: ASTId,
    pub(super) kind: LoweredASTKind,
    pub(super) ty: TypeId,
}

#[derive(Debug)]
enum ConstraintKind {
    Eq(TypeId),
    Tuple(Vec<TypeId>),
    Union(Vec<Option<TypeId>>),
    Call { callee: TypeId, argument: TypeId },
    Arrow { from: TypeId, to: TypeId },
}

#[derive(Debug)]
struct Constraint {
    object: TypeId,
    kind: ConstraintKind,
}

#[derive(Debug, Clone, PartialEq)]
enum TypeNode {
    // Keep a generalized function polymorphic even when passed as a value.
    Signature(Rc<CallSignature>, Vec<(TypeId, TypeId)>),
    Scalar(TypeId),
    Tuple(Vec<TypeId>),
    Union(Vec<Option<TypeId>>),
    Arrow { from: TypeId, to: TypeId },
}

impl TypeNode {
    fn children(&self) -> Vec<TypeId> {
        match self {
            Self::Signature(_, env) => env.iter().map(|&(_, id)| id).collect(),
            Self::Scalar(_) => Vec::new(),
            Self::Tuple(items) => items.clone(),
            Self::Union(slots) => slots.iter().flatten().copied().collect(),
            Self::Arrow { from, to } => vec![*from, *to],
        }
    }

    fn remap(&self, mut ty: impl FnMut(TypeId) -> TypeId) -> Self {
        match self {
            Self::Signature(scheme, env) => Self::Signature(
                scheme.clone(),
                env.iter().map(|&(key, id)| (key, ty(id))).collect(),
            ),
            Self::Scalar(id) => Self::Scalar(*id),
            Self::Tuple(items) => Self::Tuple(items.iter().copied().map(ty).collect()),
            Self::Union(slots) => Self::Union(slots.iter().map(|slot| slot.map(&mut ty)).collect()),
            Self::Arrow { from, to } => Self::Arrow {
                from: ty(*from),
                to: ty(*to),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct CallSignature {
    root: TypeId,
    // Each call copies the local graph and keeps its references to outer types.
    local_types: HashMap<TypeId, Option<TypeNode>>,
    calls: Vec<Call>,
    // External unknowns that can unblock this signature or a nested one.
    blocked_on: HashSet<TypeId>,
}

impl CallSignature {
    // Opaque nested signatures and pending calls can carry state that
    // a substitution of this signature's variables does not describe.
    fn has_structural_body(&self) -> bool {
        self.calls.is_empty()
            && self.blocked_on.is_empty()
            && !self
                .local_types
                .values()
                .any(|n| matches!(n, Some(TypeNode::Signature(..))))
    }

    // Sharing a result is sound only if no independent fresh unknown can
    // escape the call. Captures are already shared by the callee instance.
    fn determined_by_input(&self) -> bool {
        let Some(Some(TypeNode::Arrow { from, .. })) = self.local_types.get(&self.root) else {
            return false;
        };
        self.has_structural_body()
            && self
                .local_types
                .iter()
                .all(|(id, node)| node.is_some() || id == from)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Operation {
    Apply(usize),
    // The two inputs are branch results, not a function and its parameter.
    Join,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Call {
    op: Operation,
    callee: TypeId,
    argument: TypeId,
    result: TypeId,
}

impl Call {
    fn apply(callee: TypeId, argument: TypeId, result: TypeId) -> Self {
        Self {
            op: Operation::Apply(1),
            callee,
            argument,
            result,
        }
    }

    fn join(callee: TypeId, argument: TypeId, result: TypeId) -> Self {
        Self {
            op: Operation::Join,
            callee,
            argument,
            result,
        }
    }

    fn compress_paths(
        calls: &mut Vec<Call>,
        local: &mut HashSet<TypeId>,
        parents: &HashMap<TypeId, Vec<TypeId>>,
    ) {
        // Only contract private, unbranched paths. No other type or
        // obligation may observe an intermediate result.
        if calls.len() < 2 {
            return;
        }

        let mut uses = HashMap::new();
        for c in calls.iter() {
            for id in [c.callee, c.argument, c.result] {
                *uses.entry(id).or_insert(0) += 1;
            }
        }
        let mut predecessors = HashMap::new();
        let mut removed = HashSet::new();
        for i in 0..calls.len() {
            let edge = calls[i];
            let Operation::Apply(count) = edge.op else {
                continue;
            };
            let mid = edge.argument;
            if let Some(&j) = predecessors.get(&(edge.callee, mid))
                && uses[&mid] == 2
                && local.contains(&mid)
                && !parents.contains_key(&mid)
                && mid != edge.result
            {
                let prev: Call = calls[j];
                if let Operation::Apply(previous) = prev.op
                    && let Some(n) = previous.checked_add(count)
                {
                    calls[i].argument = prev.argument;
                    calls[i].op = Operation::Apply(n);
                    removed.insert(j);
                    local.remove(&mid);
                }
            }
            predecessors.insert((edge.callee, edge.result), i);
        }
        *calls = std::mem::take(calls)
            .into_iter()
            .enumerate()
            .filter_map(|(i, c)| (!removed.contains(&i)).then_some(c))
            .collect();
    }

    fn remap(self, mut ty: impl FnMut(TypeId) -> TypeId) -> Self {
        Self {
            op: self.op,
            callee: ty(self.callee),
            argument: ty(self.argument),
            result: ty(self.result),
        }
    }
}

#[derive(Debug)]
struct OpenSignature {
    scheme: Rc<CallSignature>,
    captures: Vec<(TypeId, TypeId)>,
    root: TypeId,
    // Intermediate closures whose outgoing calls are already in this scope.
    expanded: HashSet<TypeId>,
}

// Cache only closed templates, never an instantiated arrow or its local variables.
// Captures can change below an unchanged tuple or signature root during a batch.
struct Specialization {
    template: Rc<CallSignature>,
    dependencies: Vec<(TypeId, Option<TypeNode>)>,
    simplified: TypeNode,
}

impl Specialization {
    fn applies(
        &self,
        head: &mut UnionMap<TypeId, TypeNode>,
        template: &Rc<CallSignature>,
        closure: TypeId,
    ) -> bool {
        Rc::ptr_eq(&self.template, template)
            && self.dependencies.iter().all(|(ty, node)| {
                *ty != closure && head.find(ty) == *ty && head.get(ty) == node.as_ref()
            })
    }
}

#[derive(Debug, Default)]
struct Unifier {
    head: UnionMap<TypeId, TypeNode>,
    next_id: usize,
    graphs: Vec<CallGraph>,
    // Staging area for newly constructed calls and generalized residuals.
    calls: Vec<Call>,
    // Include deferred closure checks even when the body discards their values.
    closures: Vec<TypeId>,
    waiting: HashMap<TypeId, HashSet<TypeId>>,
    ready: Vec<TypeId>,
    simplifying: Vec<OpenSignature>,
}

type Equations = Vec<(TypeId, TypeId)>;

// Local unknowns are universally quantified. Matching them by ordinary
// unification would accept e.g. (a,b) -> a as (a,b) -> b. Each nested
// signature gets its own renaming and returns only equations on captures.
fn match_signatures(
    left: &CallSignature,
    left_env: &[(TypeId, TypeId)],
    right: &CallSignature,
    right_env: &[(TypeId, TypeId)],
) -> Option<Equations> {
    if left.calls.len() != right.calls.len() {
        return None;
    }
    let mut pending = vec![(left.root, right.root)];
    let mut left_calls = left.calls.clone();
    let mut right_calls = right.calls.clone();

    let left_env: HashMap<_, _> = left_env.iter().copied().collect();
    let right_env: HashMap<_, _> = right_env.iter().copied().collect();
    let mut equations = Vec::new();
    let mut visited = HashSet::new();
    let mut forward = HashMap::new();
    let mut reverse = HashMap::new();
    loop {
        // Follow the result graph first: inlining a binding can reorder calls
        // without changing which obligation produces each result. For calls
        // disconnected from the result, keep their original relative order.
        let Some((a, b)) = pending.pop() else {
            let Some(a) = left_calls.pop() else { break };
            let b = right_calls.pop()?;
            if a.op != b.op {
                return None;
            }
            pending.extend([
                (a.callee, b.callee),
                (a.argument, b.argument),
                (a.result, b.result),
            ]);
            continue;
        };
        // Structured nodes may be shared differently, or form cycles.
        if !visited.insert((a, b)) {
            continue;
        }
        if let (Some(i), Some(j)) = (
            left_calls.iter().position(|c| c.result == a),
            right_calls.iter().position(|c| c.result == b),
        ) {
            let x = left_calls.remove(i);
            let y = right_calls.remove(j);
            if x.op != y.op {
                return None;
            }
            pending.extend([(x.callee, y.callee), (x.argument, y.argument)]);
        }
        match (left.local_types.get(&a), right.local_types.get(&b)) {
            (None, None) => equations.push((*left_env.get(&a)?, *right_env.get(&b)?)),
            (Some(None), Some(None)) => {
                if *forward.entry(a).or_insert(b) != b || *reverse.entry(b).or_insert(a) != a {
                    return None;
                }
            }
            (Some(Some(a)), Some(Some(b))) => pending.extend(match_nodes(a, b)?),
            _ => return None,
        }
    }
    Some(equations)
}

fn solve_type_nodes(
    a: TypeNode,
    b: TypeNode,
) -> Result<(TypeNode, Equations), (TypeNode, TypeNode)> {
    match match_nodes(&a, &b) {
        Some(equations) => Ok((a, equations)),
        None => Err((a, b)),
    }
}

fn match_nodes(a: &TypeNode, b: &TypeNode) -> Option<Equations> {
    Some(match (a, b) {
        (TypeNode::Signature(left, a), TypeNode::Signature(right, b)) => {
            return match_signatures(left, a, right, b);
        }
        (TypeNode::Scalar(a), TypeNode::Scalar(b)) if a == b => Vec::new(),
        (TypeNode::Tuple(a), TypeNode::Tuple(b)) if a.len() == b.len() => {
            a.iter().copied().zip(b.iter().copied()).collect()
        }
        // Equality preserves the exact set of slots. Only a branch join
        // may introduce alternatives that weren't present on both sides.
        (TypeNode::Union(a), TypeNode::Union(b)) if a.len() == b.len() => {
            let mut equations = Vec::new();
            for (x, y) in a.iter().zip(b) {
                match (x, y) {
                    (Some(x), Some(y)) => equations.push((*x, *y)),
                    (None, None) => (),
                    _ => return None,
                }
            }
            equations
        }
        (
            TypeNode::Arrow {
                from: from_a,
                to: to_a,
            },
            TypeNode::Arrow {
                from: from_b,
                to: to_b,
            },
        ) => vec![(*from_a, *from_b), (*to_a, *to_b)],
        _ => return None,
    })
}

impl Unifier {
    const CALL_BUDGET: usize = 10_000;

    fn new_type(&mut self) -> TypeId {
        let id = TypeId::Var(self.next_id);
        self.next_id += 1;
        id
    }

    fn tree(&mut self, id: TypeId, visiting: &mut HashSet<TypeId>) -> TypeTree {
        let id = self.head.find(&id);
        if !visiting.insert(id) {
            return TypeTree::Leaf(id);
        }
        let tree = match self.head.get(&id).cloned() {
            Some(node) => self.tree_from_node(node, visiting),
            None => TypeTree::Leaf(if self.head.eq(&id, &TypeId::Int) {
                TypeId::Int
            } else {
                id
            }),
        };
        visiting.remove(&id);
        tree
    }

    fn tree_from_node(&mut self, node: TypeNode, visiting: &mut HashSet<TypeId>) -> TypeTree {
        match node {
            TypeNode::Signature(scheme, env) => {
                let root = self.instantiate(&scheme, &env, None);
                self.tree(root, visiting)
            }
            TypeNode::Scalar(id) => TypeTree::Leaf(id),
            TypeNode::Tuple(type_ids) if type_ids.is_empty() => TypeTree::Leaf(TypeId::Unit),
            TypeNode::Tuple(type_ids) => TypeTree::Tuple(
                type_ids
                    .into_iter()
                    .map(|id| self.tree(id, visiting))
                    .collect(),
            ),
            TypeNode::Union(slots) => TypeTree::Union(
                slots
                    .into_iter()
                    .map(|slot| slot.map(|id| self.tree(id, visiting)))
                    .collect(),
            ),
            TypeNode::Arrow { from, to } => TypeTree::Arrow {
                from: Box::new(self.tree(from, visiting)),
                to: Box::new(self.tree(to, visiting)),
            },
        }
    }

    fn map_err(&mut self) -> impl FnMut((TypeNode, TypeNode)) -> CompileError {
        |(a, b)| {
            CompileError::MismatchedType(
                self.tree_from_node(a, &mut HashSet::new()),
                self.tree_from_node(b, &mut HashSet::new()),
            )
        }
    }

    fn unify(&mut self, constraint: Constraint) -> Result<(), CompileError> {
        match constraint.kind {
            ConstraintKind::Eq(type_id) => {
                let from = self.head.find(&constraint.object);
                let to = self.head.find(&type_id);
                let mut equations = self
                    .head
                    .union(&constraint.object, &type_id, solve_type_nodes)
                    .map_err(self.map_err())?;
                if from != to {
                    for graph in &mut self.graphs {
                        equations.extend(graph.merge(from, to));
                    }
                    if let Some(ids) = self.waiting.remove(&from) {
                        self.waiting.entry(to).or_default().extend(ids);
                    }
                    self.wake(to);
                }
                for (object, type_id) in equations {
                    self.unify(Constraint {
                        object,
                        kind: ConstraintKind::Eq(type_id),
                    })?;
                }
            }
            ConstraintKind::Tuple(type_ids) => {
                self.set_head(constraint.object, TypeNode::Tuple(type_ids))?;
            }
            ConstraintKind::Union(slots) => {
                self.set_head(constraint.object, TypeNode::Union(slots))?
            }
            ConstraintKind::Arrow { from, to } => {
                self.set_head(constraint.object, TypeNode::Arrow { from, to })?;
            }
            ConstraintKind::Call { callee, argument } => {
                self.calls
                    .push(Call::apply(callee, argument, constraint.object));
            }
        }
        Ok(())
    }

    fn set_head(&mut self, id: TypeId, node: TypeNode) -> Result<(), CompileError> {
        self.watch(id, &node, &HashSet::new());
        let equations = self
            .head
            .insert(&id, node, solve_type_nodes)
            .map_err(self.map_err())?;
        let root = self.head.find(&id);
        self.wake(root);
        for (object, type_id) in equations {
            self.unify(Constraint {
                object,
                kind: ConstraintKind::Eq(type_id),
            })?;
        }
        Ok(())
    }

    fn wake(&mut self, root: TypeId) {
        if self.head.get(&root).is_some() {
            for graph in &mut self.graphs {
                graph.wake(root);
            }
            if let Some(ids) = self.waiting.remove(&root) {
                self.ready.extend(ids);
            }
        }
    }

    // A fresh instance must check even already-known captures. When closing
    // it again, only newly available dependencies can justify another pass.
    fn watch(&mut self, id: TypeId, node: &TypeNode, observed: &HashSet<TypeId>) {
        let TypeNode::Signature(scheme, env) = node else {
            return;
        };
        if scheme.blocked_on.is_empty() {
            return;
        }
        self.closures.push(id);
        let mut ready = false;
        for &(key, ty) in env {
            if !scheme.blocked_on.contains(&key) {
                continue;
            }
            let root = self.head.find(&ty);
            if self.head.get(&root).is_none() {
                self.waiting.entry(root).or_default().insert(id);
            } else if !observed.contains(&root) && !self.head.eq(&root, &id) {
                ready = true;
            }
        }
        if ready {
            self.ready.push(id);
        }
    }

    // Open a private copy, solve all its obligations together, then close over
    // the same captures. Never specialize the shared signature template.
    fn simplify_ready(&mut self, budget: &mut usize) -> Result<(), CompileError> {
        // Siblings share the same open recursive signatures and constraint scope.
        // Nested solves get a separate cache, discarded when their scope closes.
        let mut cache = HashMap::<_, Specialization>::new();
        while let Some(id) = self.ready.pop() {
            let Some(TypeNode::Signature(scheme, env)) = self.head.get(&id).cloned() else {
                continue;
            };
            if self
                .simplifying
                .iter()
                .any(|active| Rc::ptr_eq(&active.scheme, &scheme))
            {
                continue;
            }
            // Snapshot before solving: nested calls may resolve other blockers.
            let known: Vec<_> = env
                .iter()
                .filter_map(|&(key, ty)| {
                    (scheme.blocked_on.contains(&key)
                        && self.head.get(&ty).is_some()
                        && !self.head.eq(&ty, &id))
                    .then_some(ty)
                })
                .collect();
            if known.is_empty() {
                continue;
            }
            let key = (
                scheme.root,
                env.iter()
                    .map(|&(key, ty)| (key, self.head.find(&ty)))
                    .collect::<Vec<_>>(),
            );
            let closure = self.head.find(&id);
            let simplified = if let Some(entry) = cache.get(&key)
                && entry.applies(&mut self.head, &scheme, closure)
            {
                entry.simplified.clone()
            } else {
                *budget = budget
                    .checked_sub(1)
                    .ok_or(CompileError::CallResolutionLimit)?;
                let (simplified, environment) = self.specialize(id, scheme.clone(), env, budget)?;
                if !self.ready.is_empty() && !environment.contains(&self.head.find(&id)) {
                    let dependencies = environment
                        .into_iter()
                        .map(|ty| (ty, self.head.get(&ty).cloned()))
                        .collect();
                    cache.insert(
                        key,
                        Specialization {
                            template: scheme,
                            dependencies,
                            simplified: simplified.clone(),
                        },
                    );
                }
                simplified
            };
            // Each closure must still watch its own remaining blockers.
            let observed = known.into_iter().map(|ty| self.head.find(&ty)).collect();
            self.watch(id, &simplified, &observed);
            *self.head.get_mut(&id).unwrap() = simplified;
        }
        Ok(())
    }

    fn specialize(
        &mut self,
        id: TypeId,
        scheme: Rc<CallSignature>,
        env: Vec<(TypeId, TypeId)>,
        budget: &mut usize,
    ) -> Result<(TypeNode, HashSet<TypeId>), CompileError> {
        // Siblings may share a template but have different captures. Only
        // process descendants while the recursion guard is active.
        let siblings = std::mem::take(&mut self.ready);
        let closure_start = self.closures.len();
        let start = self.calls.len();
        let root = self.instantiate(&scheme, &env, Some(id));
        self.simplifying.push(OpenSignature {
            scheme,
            captures: env,
            expanded: HashSet::new(),
            root,
        });
        self.solve_pending(start, budget)?;
        let calls = self.calls.split_off(start);
        let active = self.simplifying.pop().unwrap();
        let captures = active.captures.into_iter().map(|(_, id)| id).collect();
        let environment = self.environment(captures);
        // Keep reachable closures via the result graph. Discarded ones
        // need a separate check only if we did not traverse them already.
        let expanded: HashSet<_> = active
            .expanded
            .into_iter()
            .map(|id| self.head.find(&id))
            .collect();
        if !expanded.is_empty() {
            let pending = self.closures.split_off(closure_start);
            self.closures.extend(
                pending
                    .into_iter()
                    .filter(|id| !expanded.contains(&self.head.find(id))),
            );
        }
        let simplified = self.generalize(root, &environment, &calls, closure_start);
        self.ready = siblings;
        Ok((simplified, environment))
    }

    fn environment(&mut self, mut pending: Vec<TypeId>) -> HashSet<TypeId> {
        let mut environment = HashSet::new();
        while let Some(ty) = pending.pop() {
            let ty = self.head.find(&ty);
            if environment.insert(ty)
                && let Some(node) = self.head.get(&ty)
            {
                pending.extend(node.children());
            }
        }
        environment
    }

    fn initialize(&mut self) -> Result<(), CompileError> {
        for id in [TypeId::Int, TypeId::Float] {
            self.set_head(id, TypeNode::Scalar(id))?;
        }
        self.unify(Constraint {
            object: TypeId::Never,
            kind: ConstraintKind::Union(Vec::new()),
        })?;
        self.unify(Constraint {
            object: TypeId::Unit,
            kind: ConstraintKind::Tuple(Vec::new()),
        })?;
        Ok(())
    }

    fn equal(&mut self, object: TypeId, other: TypeId) -> Result<(), CompileError> {
        self.unify(Constraint {
            object,
            kind: ConstraintKind::Eq(other),
        })
    }

    // Solve only obligations created since this scope began. An unknown callee may later be
    // a function, a tuple or a union, so it must not be forced to an arrow.
    fn solve_calls(&mut self, start: usize) -> Result<(), CompileError> {
        // Self-application can repeatedly instantiate the same scheme with
        // fresh variables. Allow independent calls their own expansion budget.
        let mut budget = Self::CALL_BUDGET + (self.calls.len() - start) * 2;
        self.solve_pending(start, &mut budget)
    }

    // Curried recursion may revisit an open closure through a fresh copy of
    // its outer function. The same template alone does not imply the same call.
    fn recursive_instance(
        &mut self,
        scheme: &Rc<CallSignature>,
        env: &[(TypeId, TypeId)],
    ) -> Option<TypeId> {
        self.simplifying.iter().rev().find_map(|active| {
            (Rc::ptr_eq(&active.scheme, scheme)
                && active
                    .captures
                    .iter()
                    .zip(env)
                    .all(|((_, a), (_, b))| self.head.eq(a, b)))
            .then_some(active.root)
        })
    }

    // Reusing a fixed point still requires checking the first application.
    // A signature with residual obligations must be instantiated independently.
    fn is_fixed_point(&mut self, node: &TypeNode, argument: TypeId) -> bool {
        match node {
            TypeNode::Arrow { from, to } => self.head.eq(from, to) || self.head.eq(to, &argument),
            TypeNode::Signature(scheme, env)
                if scheme.calls.is_empty() && scheme.blocked_on.is_empty() =>
            {
                let Some(Some(TypeNode::Arrow { from, to })) = scheme.local_types.get(&scheme.root)
                else {
                    return false;
                };
                from == to
                    || env
                        .iter()
                        .any(|(k, v)| k == to && self.head.eq(v, &argument))
            }
            _ => false,
        }
    }

    // For a fixed structural signature, its variable bindings and captures
    // determine the output. Compare those, not the fresh tuple/union wrappers.
    // A repeated state permits skipping whole periods, including after a prefix.
    fn solve_repeated(
        &mut self,
        call: Call,
        scheme: &CallSignature,
        env: &[(TypeId, TypeId)],
        budget: &mut usize,
    ) -> Result<(), CompileError> {
        let variables: Vec<_> = scheme
            .local_types
            .iter()
            .filter_map(|(&id, node)| node.is_none().then_some(id))
            .collect();
        let mut seen = HashMap::new();
        let mut current = call.argument;
        let Operation::Apply(mut remaining) = call.op else {
            unreachable!()
        };
        while remaining > 0 {
            // Same cost as opening the signature and solving its arrow.
            *budget = budget
                .checked_sub(2)
                .ok_or(CompileError::CallResolutionLimit)?;
            let fresh = self.copy_types(scheme, env);
            let Some(TypeNode::Arrow { from, to }) = self.head.get(&fresh[&scheme.root]).cloned()
            else {
                unreachable!("signature root is an arrow")
            };
            self.equal(from, current)?;
            self.simplify_ready(budget)?;
            current = to;
            remaining -= 1;
            let state: Vec<_> = variables
                .iter()
                .map(|id| fresh[id])
                .chain(env.iter().map(|&(_, id)| id))
                .map(|id| self.head.find(&id))
                .collect();
            if let Some(previous) = seen.insert(state, remaining) {
                remaining %= previous - remaining;
                seen.clear();
            }
        }
        self.equal(call.result, current)
    }

    // With the argument unknown a tuple needs one viable handler, but
    // every possible payload of a union on the left must be callable.
    fn dispatch_candidates(&mut self, callee: TypeId) -> (bool, HashSet<TypeId>) {
        let Some(TypeNode::Union(slots)) = self.head.get(&callee).cloned() else {
            return self.has_candidate(callee);
        };
        let mut blockers = HashSet::new();
        for payload in slots.into_iter().flatten() {
            let (possible, unknown) = self.has_candidate(payload);
            if !possible {
                return (false, HashSet::new());
            }
            blockers.extend(unknown);
        }
        (true, blockers)
    }

    fn has_candidate(&mut self, callee: TypeId) -> (bool, HashSet<TypeId>) {
        let mut pending = vec![callee];
        let mut seen = HashSet::new();
        let mut unknown = HashSet::new();
        while let Some(id) = pending.pop() {
            let id = self.head.find(&id);
            if !seen.insert(id) {
                continue;
            }
            match self.head.get(&id) {
                None => {
                    unknown.insert(id);
                }
                Some(TypeNode::Arrow { .. } | TypeNode::Signature(..)) => {
                    return (true, HashSet::new());
                }
                Some(TypeNode::Tuple(items)) => pending.extend(items),
                Some(TypeNode::Union(slots)) => pending.extend(slots.iter().flatten()),
                Some(TypeNode::Scalar(_)) => {}
            }
        }
        (!unknown.is_empty(), unknown)
    }

    fn solve_pending(&mut self, start: usize, budget: &mut usize) -> Result<(), CompileError> {
        // Nested signatures have independent sharing tables, but unions of
        // captured types notify every enclosing graph.
        let scope = self.graphs.len();
        self.graphs.push(CallGraph::default());
        let outcome = self.run_graph(scope, start, budget);
        let graph = self.graphs.pop().unwrap();
        self.calls.extend(graph.residual());
        outcome
    }

    // Build a separate result graph. Equating either input with the wider
    // union would change dispatch at unrelated uses of that binding.
    fn join_nodes(
        &mut self,
        call: Call,
        left: TypeNode,
        right: TypeNode,
    ) -> Result<(), CompileError> {
        let node = match (left, right) {
            (TypeNode::Union(a), TypeNode::Union(b)) if a.len() == b.len() => TypeNode::Union(
                a.into_iter()
                    .zip(b)
                    .map(|(x, y)| match (x, y) {
                        (Some(x), Some(y)) => Some(self.join_child(x, y)),
                        _ => x.or(y),
                    })
                    .collect(),
            ),
            (TypeNode::Tuple(a), TypeNode::Tuple(b)) if a.len() == b.len() => TypeNode::Tuple(
                a.into_iter()
                    .zip(b)
                    .map(|(x, y)| self.join_child(x, y))
                    .collect(),
            ),
            (TypeNode::Signature(..), TypeNode::Signature(..)) => {
                // A runtime choice of functions must accept the same input.
                // Keep both applications polymorphic until that input is known.
                let root = self.new_type();
                let from = self.new_type();
                let to = self.new_type();
                self.set_head(root, TypeNode::Arrow { from, to })?;
                let a = self.new_type();
                let b = self.new_type();
                let calls = [
                    Call::apply(call.callee, from, a),
                    Call::apply(call.argument, from, b),
                    Call::join(a, b, to),
                ];
                let captures = HashSet::from([call.callee, call.argument]);
                self.generalize(root, &captures, &calls, self.closures.len())
            }
            _ => {
                self.equal(call.callee, call.argument)?;
                return self.equal(call.result, call.callee);
            }
        };
        self.set_head(call.result, node)
    }

    fn join_child(&mut self, left: TypeId, right: TypeId) -> TypeId {
        if self.head.eq(&left, &right) {
            return left;
        }
        let result = self.new_type();
        self.calls.push(Call::join(left, right, result));
        result
    }

    fn run_graph(
        &mut self,
        scope: usize,
        start: usize,
        budget: &mut usize,
    ) -> Result<(), CompileError> {
        loop {
            self.simplify_ready(budget)?;
            for call in self.calls.drain(start..) {
                self.graphs[scope].add(call.remap(|id| self.head.find(&id)));
            }
            let Some((id, call)) = self.graphs[scope].pop() else {
                return Ok(());
            };
            let Call {
                op,
                callee,
                argument,
                result,
            } = call;
            let Operation::Apply(repeat) = op else {
                if callee == argument || callee == result || argument == result {
                    self.equal(result, callee)?;
                    self.equal(result, argument)?;
                    continue;
                }
                // Scalars and unit admit no wider result. Propagate these
                // even if the other branch still depends on a parameter.
                let fixed = |node: &TypeNode| {
                    matches!(node, TypeNode::Scalar(_))
                        || matches!(node, TypeNode::Tuple(items) if items.is_empty())
                };
                if self.head.get(&callee).is_some_and(fixed)
                    || self.head.get(&argument).is_some_and(fixed)
                {
                    self.equal(callee, argument)?;
                    self.equal(result, callee)?;
                    continue;
                }
                let Some(left) = self.head.get(&callee).cloned() else {
                    self.graphs[scope].defer(id, callee);
                    continue;
                };
                let Some(right) = self.head.get(&argument).cloned() else {
                    self.graphs[scope].defer(id, argument);
                    continue;
                };
                if let Some(previous) = self.graphs[scope].share(id) {
                    self.equal(result, previous)?;
                    continue;
                }
                *budget = budget
                    .checked_sub(1)
                    .ok_or(CompileError::CallResolutionLimit)?;
                self.join_nodes(call, left, right)?;
                continue;
            };
            let Some(node) = self.head.get(&callee).cloned() else {
                self.graphs[scope].defer(id, callee);
                continue;
            };
            if matches!(node, TypeNode::Tuple(_) | TypeNode::Union(_))
                && self.head.get(&argument).is_none()
            {
                let (possible, blockers) = self.dispatch_candidates(callee);
                if !possible {
                    return Err(self.map_err()((
                        node,
                        TypeNode::Arrow {
                            from: argument,
                            to: result,
                        },
                    )));
                }
                self.graphs[scope].defer(id, argument);
                for ty in blockers {
                    self.graphs[scope].defer(id, ty);
                }
                continue;
            }
            if let TypeNode::Signature(scheme, _) = &node
                && scheme.determined_by_input()
                && let Some(previous) = self.graphs[scope].share(id)
            {
                self.equal(result, previous)?;
                continue;
            }
            let call = if repeat > 1 && self.is_fixed_point(&node, argument) {
                Call {
                    op: Operation::Apply(1),
                    ..call
                }
            } else {
                call
            };
            if matches!(call.op, Operation::Apply(n) if n > 1) {
                if let TypeNode::Signature(scheme, env) = &node
                    && scheme.has_structural_body()
                    && self.recursive_instance(scheme, env).is_none()
                {
                    self.solve_repeated(call, scheme, env, budget)?;
                    continue;
                }
                // A single edge represents a path of calls, not an equality
                // between its intermediate types. Open only the next step.
                let mid = self.new_type();
                self.calls.push(Call {
                    op: Operation::Apply(1),
                    result: mid,
                    ..call
                });
                self.calls.push(Call {
                    op: Operation::Apply(repeat - 1),
                    argument: mid,
                    ..call
                });
                continue;
            }
            match node {
                TypeNode::Signature(scheme, env) => {
                    if let Some(active) = self.simplifying.last_mut() {
                        active.expanded.insert(callee);
                    }
                    let before_body = self.calls.len();
                    let instance = self
                        .recursive_instance(&scheme, &env)
                        .unwrap_or_else(|| self.instantiate(&scheme, &env, Some(callee)));
                    self.calls.insert(
                        before_body,
                        Call {
                            callee: instance,
                            ..call
                        },
                    );
                }
                TypeNode::Arrow { from, to } => {
                    self.equal(from, argument)?;
                    self.simplify_ready(budget)?;
                    self.equal(result, to)?;
                }
                TypeNode::Tuple(ref items) if items.is_empty() => {
                    return Err(self.map_err()((
                        node,
                        TypeNode::Arrow {
                            from: argument,
                            to: result,
                        },
                    )));
                }
                TypeNode::Tuple(_) | TypeNode::Union(_) => {
                    let arg = self
                        .head
                        .get(&argument)
                        .cloned()
                        .expect("unknown dispatch was deferred");
                    let (items, slots, tuple_first) = match (node, arg) {
                        (TypeNode::Tuple(items), TypeNode::Union(slots))
                            if items.len() == slots.len() =>
                        {
                            (items, slots, true)
                        }
                        (TypeNode::Union(slots), TypeNode::Tuple(items))
                            if items.len() == slots.len() =>
                        {
                            (items, slots, false)
                        }
                        (a, b) => return Err(self.map_err()((a, b))),
                    };
                    let mut branches = items
                        .into_iter()
                        .zip(slots)
                        .filter_map(|(item, slot)| {
                            let payload = slot?;
                            Some(if tuple_first {
                                (item, payload)
                            } else {
                                (payload, item)
                            })
                        })
                        .peekable();
                    let (function, input) = branches.next().ok_or(CompileError::UnresolvedCall)?;
                    let mut merged = if branches.peek().is_none() {
                        result
                    } else {
                        self.new_type()
                    };
                    self.calls.push(Call::apply(function, input, merged));
                    for (function, input) in branches {
                        let branch = self.new_type();
                        self.calls.push(Call::apply(function, input, branch));
                        merged = self.join_child(merged, branch);
                    }
                    self.equal(result, merged)?;
                }
                TypeNode::Scalar(_) => {
                    return Err(self.map_err()((
                        node,
                        TypeNode::Arrow {
                            from: argument,
                            to: result,
                        },
                    )));
                }
            }
            *budget = budget
                .checked_sub(1)
                .ok_or(CompileError::CallResolutionLimit)?;
        }
    }

    fn generalize(
        &mut self,
        ty: TypeId,
        environment: &HashSet<TypeId>,
        calls: &[Call],
        closure_start: usize,
    ) -> TypeNode {
        let root = self.head.find(&ty);
        let mut calls: Vec<_> = calls
            .iter()
            .map(|c| c.remap(|id| self.head.find(&id)))
            .collect();
        let mut roots = vec![root];
        for call in &calls {
            roots.extend([call.callee, call.argument, call.result]);
        }

        // Only nodes depending on a quantified variable need fresh copies.
        // Follow reverse edges so this also works for recursive components.
        let mut parents: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
        let mut graph = HashMap::new();
        let mut local = HashSet::new();
        let mut pending = roots;
        for id in self.closures.drain(closure_start..) {
            let id = self.head.find(&id);
            if matches!(self.head.get(&id), Some(TypeNode::Signature(s, _)) if !s.blocked_on.is_empty())
            {
                pending.push(id);
            }
        }
        while let Some(id) = pending.pop() {
            if environment.contains(&id) || graph.contains_key(&id) {
                continue;
            }
            let node = self
                .head
                .get(&id)
                .cloned()
                .map(|node| node.remap(|child| self.head.find(&child)));
            if let Some(node) = &node {
                for child in node.children() {
                    parents.entry(child).or_default().push(id);
                    pending.push(child);
                }
            } else {
                local.insert(id);
            }
            graph.insert(id, node);
        }
        Call::compress_paths(&mut calls, &mut local, &parents);
        local.insert(root);
        pending.extend(local.iter().copied());
        while let Some(id) = pending.pop() {
            for parent in parents.remove(&id).unwrap_or_default() {
                if local.insert(parent) {
                    pending.push(parent);
                }
            }
        }

        // Closed structure and captures both participate in outer unification.
        // Thus returning a literal and returning a captured value of the same
        // type have the same representation, even after partial application.
        graph.retain(|id, _| local.contains(id));
        let mut external = HashSet::new();
        for node in graph.values().flatten() {
            external.extend(node.children());
        }
        external.insert(root);
        for call in &calls {
            external.extend([call.callee, call.argument, call.result]);
        }
        let mut blocked_on = HashSet::new();
        for call in &calls {
            if call.op == Operation::Join {
                for ty in [call.callee, call.argument] {
                    if !local.contains(&ty) && self.head.get(&ty).is_none() {
                        blocked_on.insert(ty);
                    }
                }
                continue;
            }
            let blocker = if self.head.get(&call.callee).is_none() {
                call.callee
            } else {
                let (_, candidates) = self.dispatch_candidates(call.callee);
                blocked_on.extend(candidates.difference(&local).copied());
                call.argument
            };
            if !local.contains(&blocker) {
                blocked_on.insert(blocker);
            }
        }
        for node in graph.values().flatten() {
            if let TypeNode::Signature(inner, env) = node {
                for &(key, ty) in env {
                    if inner.blocked_on.contains(&key) && !local.contains(&ty) {
                        blocked_on.insert(ty);
                    }
                }
            }
        }
        // A captured tuple can hide a blocker below its root. Keep that
        // dependency explicit so enclosing instances remap and watch it too.
        external.extend(&blocked_on);
        let env = external.difference(&local).map(|&id| (id, id)).collect();
        let scheme = CallSignature {
            blocked_on,
            root,
            local_types: graph,
            calls,
        };
        TypeNode::Signature(Rc::new(scheme), env)
    }

    fn copy_types(
        &mut self,
        scheme: &CallSignature,
        env: &[(TypeId, TypeId)],
    ) -> HashMap<TypeId, TypeId> {
        // Allocate the entire instance before linking children, including cycles.
        let mut fresh: HashMap<_, _> = env.iter().copied().collect();
        for &id in scheme.local_types.keys() {
            fresh.insert(id, self.new_type());
        }
        let instance = |id| fresh.get(&id).copied().unwrap_or(id);
        for (&id, node) in &scheme.local_types {
            if let Some(node) = node {
                self.set_head(instance(id), node.remap(instance))
                    .expect("fresh type");
            }
        }
        fresh
    }

    fn instantiate(
        &mut self,
        scheme: &CallSignature,
        env: &[(TypeId, TypeId)],
        callee: Option<TypeId>,
    ) -> TypeId {
        let fresh = self.copy_types(scheme, env);
        let instance = |id| fresh.get(&id).copied().unwrap_or(id);
        let root = instance(scheme.root);
        if let Some(callee) = callee {
            for call in &scheme.calls {
                let mut call = call.remap(instance);
                // Tie direct recursive calls to this invocation. Returning the
                // function as data must preserve its full signature.
                if call.op != Operation::Join && self.head.eq(&call.callee, &callee) {
                    call.callee = root;
                }
                self.calls.push(call);
            }
        }
        root
    }
}

#[derive(Debug, Default)]
pub(super) struct LoweredASTManager {
    nodes: Vec<LoweredAST>,
    unifier: Unifier,
    scope: Scope,
    const_types: HashMap<TypeTree, TypeId>,
    root: ASTId,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub enum TypeTree {
    Leaf(TypeId),
    Arrow { from: Box<Self>, to: Box<Self> },
    Tuple(Vec<Self>),
    Union(Vec<Option<TypeTree>>),
}

impl LoweredASTManager {
    pub(super) fn lower(code: AST) -> Result<Self, CompileError> {
        let mut this = Self::default();
        this.unifier.initialize()?;
        this.root = this.lower_inner(code)?;
        this.unifier.solve_calls(0)?;
        if !this.unifier.calls.is_empty() {
            return Err(CompileError::UnresolvedCall);
        }
        Ok(this)
    }

    // Check every reachable action, including all runtime alternatives.
    pub(super) fn check_io(&mut self) -> Result<(), CompileError> {
        let mut pending = vec![self.get_type(self.root)];
        let mut visited = HashSet::new();
        let u = &mut self.unifier;
        let mut budget = Unifier::CALL_BUDGET;
        while let Some(action) = pending.pop() {
            let root = u.head.find(&action);
            if !visited.insert(root) {
                continue;
            }
            let Some(TypeNode::Union(slots)) = u.head.get(&root).cloned() else {
                return Err(CompileError::ExpectedIo);
            };
            let [_, output, input] = slots.as_slice() else {
                return Err(CompileError::ExpectedIo);
            };
            if let Some(payload) = output {
                let Some(TypeNode::Tuple(fields)) = u.head.get(payload).cloned() else {
                    return Err(CompileError::ExpectedIo);
                };
                let [number, next] = fields.as_slice() else {
                    return Err(CompileError::ExpectedIo);
                };
                u.equal(*number, TypeId::Int)?;
                pending.push(*next);
            }
            if let Some(&callee) = input.as_ref() {
                let result = u.new_type();
                u.calls.push(Call::apply(callee, TypeId::Int, result));
                pending.push(result);
            }
            u.solve_pending(0, &mut budget)?;
            if !u.calls.is_empty() {
                return Err(CompileError::UnresolvedCall);
            }
        }
        Ok(())
    }

    fn new_node(&mut self, kind: LoweredASTKind) -> Result<ASTId, CompileError> {
        let id = ASTId(self.nodes.len());
        let ty = self.new_type();
        self.nodes.push(LoweredAST {
            id,
            kind: kind.clone(),
            ty,
        });
        let ck = match &kind {
            LoweredASTKind::Call { callee, argument } => ConstraintKind::Call {
                callee: self.get_type(*callee),
                argument: self.get_type(*argument),
            },
            LoweredASTKind::Transform {
                parameter, body, ..
            } => ConstraintKind::Arrow {
                from: self.get_type(*parameter),
                to: self.get_type(*body),
            },
            LoweredASTKind::Literal(literal) => match literal {
                Literal::Int(_) => ConstraintKind::Eq(TypeId::Int),
                Literal::Float(_) => ConstraintKind::Eq(TypeId::Float),
                _ => unreachable!("never constructed"),
            },
            LoweredASTKind::Parameter | LoweredASTKind::FakeParameter { .. } => return Ok(id),
            LoweredASTKind::Reference { binding, .. } => {
                ConstraintKind::Eq(self.get_type(*binding))
            }
            LoweredASTKind::Builtin(builtin) => ConstraintKind::Arrow {
                from: self.new_const_type(TypeTree::Tuple(vec![
                    TypeTree::Leaf(TypeId::Int),
                    TypeTree::Leaf(TypeId::Int),
                ])),
                to: match builtin {
                    Builtin::Compare(_) => {
                        self.new_const_type(TypeTree::Union(vec![
                            Some(TypeTree::Leaf(TypeId::Unit));
                            2
                        ]))
                    }
                    _ => TypeId::Int,
                },
            },
            LoweredASTKind::Tuple(items) => {
                ConstraintKind::Tuple(items.iter().map(|i| self.get_type(*i)).collect())
            }
            LoweredASTKind::Union { value, index, len } => {
                let mut slots = vec![None; *len];
                slots[*index] = Some(self.get_type(*value));
                ConstraintKind::Union(slots)
            }
            LoweredASTKind::Bind { .. } => ConstraintKind::Eq(TypeId::Unit),
        };
        self.unifier.unify(Constraint {
            object: ty,
            kind: ck,
        })?;
        Ok(id)
    }

    fn new_type(&mut self) -> TypeId {
        self.unifier.new_type()
    }

    fn new_const_type(&mut self, ty: TypeTree) -> TypeId {
        if let Some(id) = self.const_types.get(&ty) {
            return *id;
        }
        let tid = match ty.clone() {
            TypeTree::Leaf(type_id) => return type_id,
            TypeTree::Arrow { from, to } => {
                let ty = self.new_type();
                let from = self.new_const_type(*from);
                let to = self.new_const_type(*to);
                self.unifier
                    .unify(Constraint {
                        object: ty,
                        kind: ConstraintKind::Arrow { from, to },
                    })
                    .expect("static type construction must not fail");
                ty
            }
            TypeTree::Tuple(type_trees) => {
                let ty = self.new_type();
                let mut v = Vec::new();
                for tt in type_trees {
                    v.push(self.new_const_type(tt));
                }
                self.unifier
                    .unify(Constraint {
                        object: ty,
                        kind: ConstraintKind::Tuple(v),
                    })
                    .expect("static type construction must not fail");
                ty
            }
            TypeTree::Union(slots) => {
                let ty = self.new_type();
                let slots = slots
                    .into_iter()
                    .map(|slot| slot.map(|tree| self.new_const_type(tree)))
                    .collect();
                self.unifier
                    .set_head(ty, TypeNode::Union(slots))
                    .expect("fresh union");
                ty
            }
        };
        self.const_types.insert(ty, tid);
        tid
    }

    fn get_type(&self, ast_id: ASTId) -> TypeId {
        self.nodes[ast_id.0].ty
    }

    pub(super) fn get_node(&self, ast_id: ASTId) -> LoweredAST {
        self.nodes[ast_id.0].clone()
    }

    pub(super) fn get_root(&self) -> ASTId {
        self.root
    }

    fn read_scope(&mut self, id: ASTId) -> Result<ASTId, CompileError> {
        if !self.scope.outer_vars.contains(&id) {
            return Ok(id);
        }
        if let Some(capture) = self.scope.captures.get(&id) {
            return Ok(capture.fake_parameter);
        }
        let fake_parameter = self.new_node(LoweredASTKind::FakeParameter { origin: id })?;
        self.scope.captures.insert(
            id,
            Capture {
                origin: id,
                fake_parameter,
            },
        );
        Ok(fake_parameter)
    }

    fn lower_inner(&mut self, ast: AST) -> Result<ASTId, CompileError> {
        let kind = match ast.value {
            ASTKind::Call { left, right } => {
                return self.resolve_call(*left, *right);
            }
            ASTKind::Const(value) => match value {
                Const::Int(value) => LoweredASTKind::Literal(Literal::Int(value)),
                Const::Float(value) => LoweredASTKind::Literal(Literal::Float(value)),
                Const::Str(_) => todo!(),
                Const::Name(name) => match self.scope.bindings.get(&name) {
                    Some(&binding) => {
                        let slot = self.read_scope(binding)?;
                        LoweredASTKind::Reference { slot, binding }
                    }
                    None => LoweredASTKind::Builtin(
                        builtin_operation(&name).ok_or(CompileError::NameNotBound(name))?,
                    ),
                },
            },
            ASTKind::Tuple(items) => LoweredASTKind::Tuple(
                items
                    .into_iter()
                    .map(|item| self.lower_inner(item))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Union { value, index, len } => LoweredASTKind::Union {
                value: self.lower_inner(*value)?,
                index,
                len,
            },
        };
        self.new_node(kind)
    }

    fn resolve_call(&mut self, callee: AST, argument: AST) -> Result<ASTId, CompileError> {
        if let ASTKind::Const(Const::Name(name)) = &callee.value {
            match name.as_str() {
                "$" => return Err(CompileError::PatternError),
                "->" => {
                    let [parameter, body] = pattern_and_value(argument)?;
                    return self.resolve_transform(parameter, body);
                }
                "=" => {
                    let [pattern, value] = pattern_and_value(argument)?;
                    return self.resolve_bind(pattern, value);
                }
                _ => {}
            }
        }

        let argument = self.lower_inner(argument)?;
        let callee = self.lower_inner(callee)?;
        self.new_node(LoweredASTKind::Call { callee, argument })
    }

    fn resolve_transform(&mut self, parameter: AST, body: AST) -> Result<ASTId, CompileError> {
        let start = self.unifier.calls.len();
        let closure_start = self.unifier.closures.len();
        self.scope.into_child();
        let (parameter, body) = {
            let mut bindings = HashMap::new();
            let parameter = self.resolve_pattern(parameter, &mut bindings)?;
            self.scope.bindings.extend(bindings);
            (parameter, self.lower_inner(body)?)
        };
        let local = self.scope.into_parent().unwrap();
        // Capture keys still point to the original bindings. Runtime slots
        // below can be intermediate closure slots and have no inferred type.
        let captured_types = local.captures.keys().map(|&id| self.get_type(id)).collect();
        let captures = local
            .captures
            .into_values()
            .map(|mut c| {
                c.origin = self.read_scope(c.origin)?;
                Ok(c)
            })
            .collect::<Result<_, _>>()?;

        let function = self.new_node(LoweredASTKind::Transform {
            parameter,
            body,
            captures,
        })?;
        self.finish_signature(function, start, closure_start, captured_types)?;
        Ok(function)
    }

    // A function owns the calls in its body. Captured types stay shared with
    // the enclosing scope, while each invocation gets fresh local variables.
    fn finish_signature(
        &mut self,
        function: ASTId,
        start: usize,
        closure_start: usize,
        pending: Vec<TypeId>,
    ) -> Result<(), CompileError> {
        self.unifier.solve_calls(start)?;
        let calls = self.unifier.calls.split_off(start);
        let environment = self.unifier.environment(pending);
        let signature =
            self.unifier
                .generalize(self.get_type(function), &environment, &calls, closure_start);
        let ty = self.new_type();
        self.unifier.set_head(ty, signature)?;
        self.nodes[function.0].ty = ty;
        Ok(())
    }

    fn resolve_bind(&mut self, pattern: AST, value: AST) -> Result<ASTId, CompileError> {
        let mut bindings = HashMap::new();
        let pattern = self.resolve_pattern(pattern, &mut bindings)?;
        // A new name can refer to itself. A shadowing RHS still sees the old name.
        for (name, &id) in &bindings {
            self.scope.bindings.entry(name.clone()).or_insert(id);
        }

        let start = self.unifier.calls.len();
        let value = self.lower_inner(value)?;
        self.unifier.unify(Constraint {
            object: self.get_type(pattern),
            kind: ConstraintKind::Eq(self.get_type(value)),
        })?;
        self.unifier.solve_calls(start)?;
        self.scope.bindings.extend(bindings);
        self.new_node(LoweredASTKind::Bind { pattern, value })
    }

    fn resolve_pattern(
        &mut self,
        pattern: AST,
        bindings: &mut HashMap<String, ASTId>,
    ) -> Result<ASTId, CompileError> {
        Ok(match pattern.value {
            ASTKind::Tuple(items) => {
                let ids = items
                    .into_iter()
                    .map(|item| self.resolve_pattern(item, bindings))
                    .collect::<Result<Vec<ASTId>, _>>()?;
                self.new_node(LoweredASTKind::Tuple(ids))?
            }
            ASTKind::Const(Const::Name(name)) => {
                let id = self.new_node(LoweredASTKind::Parameter)?;
                bindings.insert(name, id);
                id
            }
            _ => return Err(CompileError::PatternError),
        })
    }
}

#[derive(Debug, Default)]
struct Scope {
    parent: Option<Box<Self>>,
    bindings: HashMap<String, ASTId>,
    outer_vars: HashSet<ASTId>,
    captures: HashMap<ASTId, Capture>,
}

impl StackedStruct for Scope {
    fn new_child(&self) -> Self {
        Self {
            bindings: self.bindings.clone(),
            outer_vars: self.bindings.values().copied().collect(),
            captures: HashMap::new(),
            parent: None,
        }
    }

    fn parent_field(&mut self) -> &mut Option<Box<Scope>> {
        &mut self.parent
    }
}

fn pattern_and_value(argument: AST) -> Result<[AST; 2], CompileError> {
    match argument.value {
        ASTKind::Tuple(items) if items.len() == 2 => Ok(items.try_into().unwrap()),
        received => Err(CompileError::UnexpectType { received }),
    }
}

#[cfg(test)]
mod tests {
    use super::{CompileError, LoweredASTManager};
    use crate::{lexer, parser};

    #[test]
    fn captured_polymorphic_function_is_instantiated_at_each_call() {
        let source = "id = x -> x, use = () -> (id 1, id 1.25), use()";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        LoweredASTManager::lower(ast).unwrap();
    }

    #[test]
    fn destructuring_preserves_polymorphic_elements() {
        let source =
            "(first, second) = (x -> x, x -> x), first 1, first 1.25, second 1, second 1.25";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        LoweredASTManager::lower(ast).unwrap();
    }

    #[test]
    fn tuple_bindings_retain_builtin_type_constraints() {
        let source = "(add, id) = ((x, y) -> x + y, x -> x), add (1.25, 2)";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        assert!(matches!(
            LoweredASTManager::lower(ast),
            Err(CompileError::MismatchedType(..))
        ));
    }

    #[test]
    fn captured_calls_are_checked_against_the_supplied_function() {
        let outer = "outer = f -> (apply = x -> f x, apply 1, apply 1.25)";
        check(&format!("{outer}, id = x -> x, outer id")).unwrap();
        mismatch(&format!("{outer}, inc = x -> x + 1, outer inc"));
    }

    fn check(source: &str) -> Result<LoweredASTManager, CompileError> {
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        LoweredASTManager::lower(ast)
    }

    fn mismatch(source: &str) {
        assert!(
            matches!(check(source), Err(CompileError::MismatchedType(..))),
            "{source}"
        );
    }

    #[test]
    fn qualified_calls_preserve_independent_result_types() {
        let prefix = "id = x -> x, apply = f -> x -> f x, use = f -> (f 1, f 1.25)";
        check(&format!("{prefix}, (a,b) = apply use id, a + 1")).unwrap();
        mismatch(&format!("{prefix}, (a,b) = apply use id, b + 1"));
        mismatch(&format!("{prefix}, inc = x -> x + 1, apply use inc"));
        mismatch(&format!("{prefix}, apply use 1"));
    }

    #[test]
    fn anonymous_function_arguments_keep_their_captures_monomorphic() {
        let prefix = "use = f -> (f 1, f 1.25)";
        check(&format!("{prefix}, use (x -> x)")).unwrap();
        mismatch(&format!("{prefix}, use (x -> x + 1)"));
        mismatch(&format!(
            "{prefix}, outer = a -> use (x -> a), (b,c) = outer 1, c()"
        ));
    }

    #[test]
    fn function_values_preserve_signatures_without_a_binding() {
        let prefix = "use = f -> (f 1, f 1.25), make = () -> (x -> x), apply = f -> x -> f x";
        for value in ["make ()", "x -> (x |)", "apply (x -> x)"] {
            check(&format!("{prefix}, use ({value})")).unwrap();
        }
        mismatch(&format!("{prefix}, (a,b) = use (make ()), b + 1"));
        mismatch(&format!("{prefix}, use (apply (x -> x + 1))"));
    }

    #[test]
    fn container_elements_keep_their_own_call_signatures() {
        let tuple = "use = (f, a) -> (f 1, f 1.25)";
        check(&format!("{tuple}, use ((x -> x), ())")).unwrap();
        mismatch(&format!("{tuple}, use ((x -> x + 1), ())"));
        let union = "use = u -> (u (1, ()), u (1.25, ()))";
        check(&format!("{union}, first = ((x -> x) |), use first")).unwrap();
        mismatch(&format!("{union}, use ((x -> x + 1) |)"));
    }

    #[test]
    fn constructing_a_closure_checks_its_captured_calls() {
        for source in [
            "make = x -> (() -> x 1), make 1",
            "apply = f -> x -> f x, apply 1",
            "make = f -> x -> y -> f y, make 1",
            "make = f -> (() -> f 1.25), make (x -> x + 1)",
            "make = f -> (() -> f 1), unused = make 1, ()",
            "make = f -> {g = () -> f 1, ()}, make 1",
            "apply = f -> x -> f x, pair = (a,b) -> (apply a, apply b), pair (1, x -> x)",
            "apply = f -> x -> f x, pair = (a,b) -> (apply a, apply b), pair (x -> x, 1)",
            "make = f -> (() -> f 1), make (1, 2)",
            "make = f -> x -> (f x, x + 1), make (() -> ())",
            "make = f -> x -> (f 1) x, make (a -> 1)",
            "make = f -> (x -> f x), make ()",
            "make = f -> (() -> f 1), outer = x -> (make x, x + 1)",
        ] {
            mismatch(source);
        }
    }

    #[test]
    fn specialized_closures_preserve_polymorphism_and_residual_calls() {
        let apply = "apply = f -> x -> f x";
        check(&format!("{apply}, id = apply (x -> x), id 1, id 1.25")).unwrap();
        check(&format!(
            "{apply}, a = apply (x -> x + 1), b = apply (() -> ()), a 1, b ()"
        ))
        .unwrap();
        check(&format!(
            "{apply}, pick = apply (x -> x, x -> x), pick (| 1)"
        ))
        .unwrap();
        mismatch(&format!("{apply}, pick = apply (x -> x, x -> x), pick 1"));
        check(&format!(
            "{apply}, loop = f -> loop (x -> x), loop (apply (y -> y))"
        ))
        .unwrap();
    }

    #[test]
    fn nested_signatures_share_captures_across_calls_but_not_instances() {
        let prefix = "outer = x -> y -> z -> x, a = outer 1, b = outer 1.25";
        check(&format!("{prefix}, a 1 () + a () 1.25")).unwrap();
        mismatch(&format!("{prefix}, b 1 () + 1"));
    }

    #[test]
    fn unresolved_calls_must_belong_to_a_signature() {
        check("apply = f -> x -> f x").unwrap();
        assert!(matches!(
            check("x = x, x 1"),
            Err(CompileError::UnresolvedCall)
        ));
        assert!(matches!(
            check("x = x, unused = x 1, ()"),
            Err(CompileError::UnresolvedCall)
        ));
    }

    #[test]
    fn recursion_shares_one_arrow_only_for_recursive_calls() {
        check("f = x -> f x, f 1, f 1.25").unwrap();
        check("f = x -> y -> f x y, f 1, f 1.25").unwrap();
        mismatch("f = x -> f (x, x), f 1");
        check("f = x -> (x, f), (_,g) = f 1, g 1.25").unwrap();
    }

    #[test]
    fn inlining_a_polymorphic_argument_preserves_its_type() {
        check("id = x -> x, f = x -> f id, f id").unwrap();
        for (left, right) in [
            ("x -> x", "y -> y"),
            ("x -> (x, x)", "z -> (z, z)"),
            ("x -> (x |)", "y -> (y |)"),
            ("x -> y -> x", "a -> b -> a"),
            ("f -> x -> f x", "g -> y -> g y"),
            ("f -> (f 1, f 1.25)", "g -> (g 1, g 1.25)"),
        ] {
            // Compile only: the recursive call requires equal argument types.
            check(&format!("loop = a -> loop ({left}), loop ({right})")).unwrap();
        }
        check("id = x -> x, loop = a -> loop (u -> id), loop (u -> (y -> y))").unwrap();
    }

    #[test]
    fn inlining_calls_can_change_the_order_of_obligations() {
        check("loop = a -> loop (f -> (b = f 1.25, c = f 1, (c,b))), loop (g -> ((), (), (g 1, g 1.25)))").unwrap();
    }

    #[test]
    fn signature_equality_respects_binders_and_call_constraints() {
        for (left, right) in [
            ("x -> x", "x -> 1"),
            ("(x,y) -> x", "(x,y) -> y"),
            ("x -> y -> x", "x -> y -> y"),
            ("x -> (x |)", "x -> (| x)"),
            ("f -> f 1", "g -> g 1.25"),
            ("f -> f 1", "g -> 1"),
            ("f -> x -> f x", "g -> y -> y g"),
        ] {
            mismatch(&format!("loop = a -> loop ({left}), loop ({right})"));
        }
    }

    #[test]
    fn matching_closures_unifies_their_captured_types() {
        let prefix = "make = x -> y -> x, loop = a -> loop (make 1)";
        check(&format!("{prefix}, loop (make 2)")).unwrap();
        mismatch(&format!("{prefix}, loop (make 1.25)"));
        check(&format!("{prefix}, loop (z -> 1)")).unwrap();
        mismatch(&format!("{prefix}, loop (z -> z)"));
        check("make = x -> y -> x, loop = a -> loop (make (1,2)), loop (u -> (3,4))").unwrap();
    }

    #[test]
    fn signature_comparison_terminates_on_recursive_types() {
        check("p = (p, 1), q = (q, 2), loop = a -> loop (x -> p), loop (y -> q)").unwrap();
        mismatch("p = (p, 1), q = (q, 1.25), loop = a -> loop (x -> p), loop (y -> q)");
        check("loop = a -> loop (x -> (p = (p,x), p)), loop (y -> (q = (q,y), q))").unwrap();
    }

    #[test]
    fn shared_results_keep_captures_and_inputs_separate() {
        let prefix = "k = x -> y -> x, a = k 1, b = k 1.25, id = x -> x";
        check(&format!("{prefix}, (a (), a (), b (), id 1, id 1.25)")).unwrap();
        mismatch(&format!("{prefix}, (a (), b () + 1)"));
        mismatch(&format!("{prefix}, (id 1, id 1.25 + 1)"));
    }

    #[test]
    fn swapped_recursive_arguments_form_a_cycle() {
        // Compile only: applying both arguments would diverge at runtime.
        check("f = x -> y -> f y x, f 1 1.25, f () 1").unwrap();
        mismatch("f = x -> y -> (x + 1, f y x), f 1 1.25");
    }

    #[test]
    fn repeated_calls_preserve_intermediate_types() {
        let twice = "twice = f -> x -> f (f x)";
        mismatch(&format!("{twice}, twice (x -> (x + 1, x)) 1"));
        check(&format!(
            "{twice}, ((a,b),(c,d)) = twice (x -> (x,x)) 1, a + d"
        ))
        .unwrap();
        check("both = f -> x -> (a = f x, a, f a), (_, (b,c), _) = both (x -> (x,x)) 1, b + c")
            .unwrap();
        mismatch("loop = a -> loop (f -> x -> f (f x)), loop (f -> x -> f x)");
    }

    #[test]
    fn church_numerals_share_repeated_type_paths() {
        let prefix = "id = x -> x, t = f -> x -> f (f x), many = t t t t";
        check(&format!("{prefix}, many id 1 + 1, many id 1.25")).unwrap();
        mismatch(&format!("{prefix}, many id 1.25 + 1"));
    }

    #[test]
    fn repeated_calls_skip_cycles_and_keep_the_remainder() {
        let prefix = "t = f -> x -> f (f x), many = t t t t";
        let flip = "flip = (a,b) -> (b,a)";
        check(&format!(
            "{prefix}, {flip}, (a,b) = many flip (1,1.25), a + 1"
        ))
        .unwrap();
        mismatch(&format!(
            "{prefix}, {flip}, (a,b) = many flip (1,1.25), b + 1"
        ));
        // 65536 mod 3 = 1. All three positions have different types.
        let rotate = "rot = (a,b,c) -> (b,c,a)";
        check(&format!(
            "{prefix}, {rotate}, (a,b,c) = many rot (1,1.25,()), c + 1"
        ))
        .unwrap();
        mismatch(&format!(
            "{prefix}, {rotate}, (a,b,c) = many rot (1,1.25,()), a + 1"
        ));
    }

    #[test]
    fn repeated_calls_handle_odd_counts_and_nonperiodic_prefixes() {
        let prefix = "t = f -> x -> f (f x), many = t t t t";
        let odd = "odd = f -> x -> f (many f x)";
        check(&format!(
            "{prefix}, {odd}, (a,b) = odd ((x,y) -> (y,x)) (1.25,1), a + 1"
        ))
        .unwrap();
        let shift = "make = k -> (a,b,c) -> (b,a,k)";
        check(&format!(
            "{prefix}, {shift}, (a,b,c) = many (make 2) (1,1.25,()), a + c"
        ))
        .unwrap();
        mismatch(&format!(
            "{prefix}, {shift}, (a,b,c) = many (make 1.25) (1,1.25,()), a + c"
        ));
    }

    #[test]
    fn ever_growing_inputs_do_not_form_a_cycle() {
        assert!(matches!(
            check("t = f -> x -> f (f x), wrap = x -> (x,x), t t t t wrap 1"),
            Err(CompileError::CallResolutionLimit)
        ));
    }

    #[test]
    fn recursive_closure_stops_at_unchanged_captures() {
        let prefix = "f = x -> y -> f (x y)";
        check(prefix).unwrap();
        check(&format!("{prefix}, f (x -> x) (y -> y)")).unwrap();
        mismatch(&format!("{prefix}, f 1"));
        mismatch(&format!("{prefix}, f (x -> x) 1"));
    }

    #[test]
    fn equivalent_closure_instances_share_specialization_work() {
        let prelude = include_str!("../prelude.mini");
        let mut program = check(&format!("{prelude} pure (print 7) >>= x -> x;x;x;x;x")).unwrap();
        program.check_io().unwrap();
        // Leave headroom for changes to the prelude. Without sharing even two
        // occurrences exhaust the solver budget and create over 40k variables.
        assert!(program.unifier.next_id < 10_000);
    }

    #[test]
    fn shared_specializations_keep_polymorphic_calls_independent() {
        let prefix = format!(
            "{} dup = a -> pure a >>= x -> x;x
            dup (pure 1) >>= n -> ",
            include_str!("../prelude.mini")
        );
        check(&format!(
            "{prefix} dup (pure (y -> y)) >>= f -> print (f n)"
        ))
        .unwrap()
        .check_io()
        .unwrap();
        mismatch(&format!("{prefix} dup (pure 1.25) >>= m -> print (n + m)"));
    }

    #[test]
    fn recursive_bind_checks_nested_continuations_when_input_becomes_known() {
        let prefix = "
            pure = x -> (x | |)
            print = x -> (| (x, pure ()) |)
            read = (| | pure)
            bind = (io, k) -> (
                x -> k x,
                (n, next) -> (| (n, bind (next, k)) |),
                receive -> (| | (x -> bind (receive x, k)))
            ) io
            feed = n -> (x -> x, x -> x, receive -> receive n)
            output = (x -> x, (n, next) -> n + 1, x -> x)
            program = bind (read, x -> bind (read, y -> print (x + y)))
        ";
        check(&format!("{prefix} output (feed 1 (feed 2 program))")).unwrap();
        mismatch(&format!("{prefix} feed 1.25 (feed 2 program)"));
        mismatch(&format!("{prefix} feed 1 (feed 2.5 program)"));
        check(&format!("{prefix} bind (print 1, _ -> print 2)")).unwrap();
        mismatch(&format!("{prefix} bind (pure 1.25, x -> print (x + 1))"));
    }

    #[test]
    fn recursive_call_expansion_is_bounded() {
        assert!(matches!(
            check("omega = x -> x x, omega omega"),
            Err(CompileError::CallResolutionLimit)
        ));
    }

    #[test]
    fn unused_initializers_still_check_transitive_calls() {
        mismatch("bad = f -> (x = f 1, y = x 2, ()), id = a -> a, bad id");
        mismatch("bad = f -> (x = (1, 2) f, ()), bad 1");
    }

    #[test]
    fn dispatch_needs_at_least_one_possible_callee() {
        let apply = "apply = f -> x -> f x";
        for operand in ["(1, 2)", "(| 1)", "((1, 2), ())", "(| (1, ()))"] {
            mismatch(&format!("{apply}, apply {operand}"));
        }
        check(&format!("{apply}, pick = apply (1, x -> x), pick (| 42)")).unwrap();
        mismatch(&format!("{apply}, pick = apply (1, x -> x), pick (42 |)"));
        mismatch("make = f -> x -> (1, f) x, make 1");
        check("make = f -> x -> (1, f) x, make (x -> x) (| 42)").unwrap();
    }

    #[test]
    fn equal_results_do_not_imply_equal_inputs() {
        let sum = "sum = f -> g -> f 1 + g 1.25";
        check(&format!("{sum}, sum (i -> i + 1) (x -> 1)")).unwrap();
        mismatch(&format!("{sum}, sum (i -> i + 1) (x -> x)"));
        mismatch(&format!("{sum}, sum (() -> 1) (x -> 1)"));
    }

    #[test]
    fn dispatch_checks_length_payload_and_selected_slot() {
        for source in [
            "bad = x -> () x",
            "p = (1,2), id = x -> x, p (id | |)",
            "p = (1,2), id = x -> x, (| | id) p",
            "p = (1,2), p (| 1)",
            "p = (1,2), p (| (x -> x))",
            "p = (1,2), (| 1) (x -> x, y -> y)",
            "inc = x -> x + 1, (inc, inc) (| 1.25)",
            "inc = x -> x + 1, (| inc) (1, 1.25)",
            "apply = f -> x -> f x, apply (1,2) (3,4)",
        ] {
            mismatch(source);
        }
    }

    #[test]
    fn a_binding_cannot_generalize_the_type_of_its_captured_parameter() {
        let source = "outer = x -> (get = () -> x, get() + 1, get()(2)), outer 10";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        assert!(matches!(
            LoweredASTManager::lower(ast),
            Err(CompileError::MismatchedType(..))
        ));
    }
}
