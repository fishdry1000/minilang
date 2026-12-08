use std::collections::{HashMap, HashSet};

use crate::{
    algorithm::{ConflictSolver, UnionFind},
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

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TypePredicate {
    name: &'static str,
    instances: &'static [TypeId],
}

const PRINTABLE: TypePredicate = TypePredicate {
    name: "Printable",
    instances: &[TypeId::Int, TypeId::Float],
};

const NUMERIC: TypePredicate = TypePredicate {
    name: "Numeric",
    instances: &[TypeId::Int, TypeId::Float],
};

#[derive(Debug, PartialEq, Clone)]
pub(super) struct LoweredAST {
    pub(super) id: ASTId,
    pub(super) kind: LoweredASTKind,
    pub(super) ty: TypeId,
}

#[derive(Debug)]
enum ConstraintKind {
    Eq(TypeId),
    Requires(&'static TypePredicate),
    Tuple(Vec<TypeId>),
    Union {
        payload: TypeId,
        index: usize,
        len: usize,
    },
    Call {
        callee: TypeId,
        argument: TypeId,
    },
    Arrow {
        from: TypeId,
        to: TypeId,
    },
    Bind {
        exports: Vec<(ASTId, TypeId)>,
        outer_bindings: Vec<(ASTId, TypeId)>,
        rhs_constraints: Vec<Constraint>,
    },
    Instantiate {
        binding: ASTId,
    },
}

#[derive(Debug)]
struct Constraint {
    object: TypeId,
    kind: ConstraintKind,
}

#[derive(Debug, Clone)]
pub(super) enum TypeNode {
    Scalar(TypeId),
    // Each instance of a type scheme gets its own copy of these requirements.
    Restricted(Vec<&'static TypePredicate>),
    Tuple(Vec<TypeId>),
    Union {
        payload: TypeId,
        index: usize,
        len: usize,
    },
    Arrow {
        from: TypeId,
        to: TypeId,
    },
}

impl TypeNode {
    pub(super) fn children(&self) -> Vec<TypeId> {
        match self {
            Self::Scalar(_) | Self::Restricted(_) => Vec::new(),
            Self::Tuple(items) => items.clone(),
            Self::Union { payload, .. } => vec![*payload],
            Self::Arrow { from, to } => vec![*from, *to],
        }
    }

    fn remap(&self, mut ty: impl FnMut(TypeId) -> TypeId) -> Self {
        match self {
            Self::Scalar(id) => Self::Scalar(*id),
            Self::Restricted(predicates) => Self::Restricted(predicates.clone()),
            Self::Tuple(items) => Self::Tuple(items.iter().copied().map(ty).collect()),
            Self::Union {
                payload,
                index,
                len,
            } => Self::Union {
                payload: ty(*payload),
                index: *index,
                len: *len,
            },
            Self::Arrow { from, to } => Self::Arrow {
                from: ty(*from),
                to: ty(*to),
            },
        }
    }
}

#[derive(Debug)]
struct TypeScheme {
    root: TypeId,
    // The solved structure is detached from the unifier so each use can copy it.
    local: HashMap<TypeId, Option<TypeNode>>,
    shared: HashSet<TypeId>,
}

#[derive(Debug, Default)]
struct Unifier {
    head: UnionFind<TypeId, TypeNode>,
    solver: Solver,
    schemes: HashMap<ASTId, TypeScheme>,
    next_typeid: usize,
}

#[derive(Debug, Default)]
struct Solver {
    constraints: Vec<Constraint>,
}

impl ConflictSolver<TypeNode> for Solver {
    type Error = (TypeNode, TypeNode);
    fn solve(&mut self, a: TypeNode, b: TypeNode) -> Result<TypeNode, Self::Error> {
        match (a.clone(), b) {
            (TypeNode::Restricted(mut left), TypeNode::Restricted(right)) => {
                for predicate in &right {
                    if !left.contains(predicate) {
                        left.push(predicate);
                    }
                }
                let compatible = left[0].instances.iter().any(|ty| {
                    left.iter()
                        .all(|predicate| predicate.instances.contains(ty))
                });
                if compatible {
                    return Ok(TypeNode::Restricted(left));
                }
                return Err((a, TypeNode::Restricted(right)));
            }
            (TypeNode::Restricted(predicates), TypeNode::Scalar(id))
            | (TypeNode::Scalar(id), TypeNode::Restricted(predicates))
                if predicates
                    .iter()
                    .all(|predicate| predicate.instances.contains(&id)) =>
            {
                return Ok(TypeNode::Scalar(id));
            }
            (TypeNode::Scalar(a), TypeNode::Scalar(b)) if a == b => {}
            (TypeNode::Tuple(a), TypeNode::Tuple(b)) if a.len() == b.len() => {
                for (a, b) in a.into_iter().zip(b) {
                    self.constraints.push(Constraint {
                        object: a,
                        kind: ConstraintKind::Eq(b),
                    });
                }
            }
            (
                TypeNode::Union {
                    payload: a,
                    index: index_a,
                    len: len_a,
                },
                TypeNode::Union {
                    payload: b,
                    index: index_b,
                    len: len_b,
                },
            ) if index_a == index_b && len_a == len_b => {
                self.constraints.push(Constraint {
                    object: a,
                    kind: ConstraintKind::Eq(b),
                });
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
            ) => {
                self.constraints.push(Constraint {
                    object: from_a,
                    kind: ConstraintKind::Eq(from_b),
                });
                self.constraints.push(Constraint {
                    object: to_a,
                    kind: ConstraintKind::Eq(to_b),
                });
            }
            (a, b) => return Err((a, b)),
        }
        Ok(a)
    }
}

impl Unifier {
    fn new_type(&mut self) -> TypeId {
        let id = TypeId::Var(self.next_typeid);
        self.next_typeid += 1;
        id
    }

    fn tree(&mut self, id: TypeId, visiting: &mut HashSet<TypeId>) -> TypeTree {
        let id = self.head.find(&id);
        if !visiting.insert(id) {
            return TypeTree::Leaf(id);
        }
        let tree = match self.head.get_head(&id).cloned() {
            Some(node) => self.tree_from_node(node, visiting),
            None => TypeTree::Leaf(id),
        };
        visiting.remove(&id);
        tree
    }

    fn tree_from_node(&mut self, node: TypeNode, visiting: &mut HashSet<TypeId>) -> TypeTree {
        match node {
            TypeNode::Scalar(id) => TypeTree::Leaf(id),
            TypeNode::Restricted(predicates) => {
                TypeTree::Restricted(predicates.iter().map(|predicate| predicate.name).collect())
            }
            TypeNode::Tuple(type_ids) => TypeTree::Tuple(
                type_ids
                    .into_iter()
                    .map(|id| self.tree(id, visiting))
                    .collect(),
            ),
            TypeNode::Union {
                payload,
                index,
                len,
            } => TypeTree::Union {
                payload: Box::new(self.tree(payload, visiting)),
                index,
                len,
            },
            TypeNode::Arrow { from, to } => TypeTree::Arrow {
                from: Box::new(self.tree(from, visiting)),
                to: Box::new(self.tree(to, visiting)),
            },
        }
    }

    fn map_err(&mut self) -> impl FnMut((TypeNode, TypeNode)) -> CompileError {
        |(a, b)| {
            let has_predicates =
                matches!(a, TypeNode::Restricted(_)) || matches!(b, TypeNode::Restricted(_));
            let left = self.tree_from_node(a, &mut HashSet::new());
            let right = self.tree_from_node(b, &mut HashSet::new());
            if has_predicates {
                CompileError::UnsatisfiedTypePredicates(left, right)
            } else {
                CompileError::MismatchedType(left, right)
            }
        }
    }

    fn unify(&mut self, constraint: Constraint) -> Result<(), CompileError> {
        match constraint.kind {
            ConstraintKind::Eq(type_id) => {
                self.head
                    .union(&constraint.object, &type_id, &mut self.solver)
                    .map_err(self.map_err())?;
            }
            ConstraintKind::Requires(predicate) => self
                .head
                .set_head(
                    &constraint.object,
                    TypeNode::Restricted(vec![predicate]),
                    &mut self.solver,
                )
                .map_err(self.map_err())?,
            ConstraintKind::Tuple(type_ids) => self
                .head
                .set_head(
                    &constraint.object,
                    TypeNode::Tuple(type_ids),
                    &mut self.solver,
                )
                .map_err(self.map_err())?,
            ConstraintKind::Union {
                payload,
                index,
                len,
            } => self
                .head
                .set_head(
                    &constraint.object,
                    TypeNode::Union {
                        payload,
                        index,
                        len,
                    },
                    &mut self.solver,
                )
                .map_err(self.map_err())?,
            ConstraintKind::Arrow { from, to } => self
                .head
                .set_head(
                    &constraint.object,
                    TypeNode::Arrow { from, to },
                    &mut self.solver,
                )
                .map_err(self.map_err())?,
            ConstraintKind::Call { callee, argument } => self
                .head
                .set_head(
                    &callee,
                    TypeNode::Arrow {
                        from: argument,
                        to: constraint.object,
                    },
                    &mut self.solver,
                )
                .map_err(self.map_err())?,
            ConstraintKind::Bind {
                exports,
                outer_bindings,
                rhs_constraints,
            } => {
                self.solve_constraints(rhs_constraints)?;
                let environment = self.environment_types(outer_bindings);
                for (binding, ty) in exports {
                    let scheme = self.generalize(ty, &environment);
                    self.schemes.insert(binding, scheme);
                }
                self.unify(Constraint {
                    object: constraint.object,
                    kind: ConstraintKind::Eq(TypeId::Unit),
                })?;
            }
            ConstraintKind::Instantiate { binding } => {
                self.instantiate(binding, constraint.object)?;
            }
        }
        Ok(())
    }

    fn unify_all(&mut self, constraints: Vec<Constraint>) -> Result<(), CompileError> {
        for id in [TypeId::Int, TypeId::Float] {
            self.head
                .set_head(&id, TypeNode::Scalar(id), &mut self.solver)
                .map_err(self.map_err())?;
        }
        self.unify(Constraint {
            object: TypeId::Never,
            kind: ConstraintKind::Union {
                payload: TypeId::Never,
                index: 0,
                len: 0,
            },
        })?;
        self.unify(Constraint {
            object: TypeId::Unit,
            kind: ConstraintKind::Tuple(Vec::new()),
        })?;
        self.solve_constraints(constraints)
    }

    fn solve_constraints(&mut self, constraints: Vec<Constraint>) -> Result<(), CompileError> {
        // Lowering emits definitions before their uses. Finish each equality's
        // child equations before moving on to the next scoped constraint.
        for constraint in constraints {
            self.unify(constraint)?;
            while let Some(equality) = self.solver.constraints.pop() {
                self.unify(equality)?;
            }
        }
        Ok(())
    }

    fn environment_types(&mut self, bindings: Vec<(ASTId, TypeId)>) -> HashSet<TypeId> {
        let mut pending = Vec::new();
        for (binding, ty) in bindings {
            match self.schemes.get(&binding) {
                Some(scheme) => pending.extend(scheme.shared.iter().copied()),
                None => pending.push(ty),
            }
        }
        let mut environment = HashSet::new();
        while let Some(ty) = pending.pop() {
            let ty = self.head.find(&ty);
            if environment.insert(ty)
                && let Some(node) = self.head.get_head(&ty)
            {
                pending.extend(node.children());
            }
        }
        environment
    }

    fn generalize(&mut self, ty: TypeId, environment: &HashSet<TypeId>) -> TypeScheme {
        let root = self.head.find(&ty);
        let mut scheme = TypeScheme {
            root,
            local: HashMap::new(),
            shared: HashSet::new(),
        };
        let mut pending = vec![root];
        while let Some(ty) = pending.pop() {
            if environment.contains(&ty) {
                scheme.shared.insert(ty);
            } else if let std::collections::hash_map::Entry::Vacant(entry) = scheme.local.entry(ty)
            {
                let node = self
                    .head
                    .get_head(&ty)
                    .cloned()
                    .map(|node| node.remap(|child| self.head.find(&child)));
                if let Some(node) = &node {
                    pending.extend(node.children());
                }
                entry.insert(node);
            }
        }
        scheme
    }

    fn instantiate(&mut self, binding: ASTId, target: TypeId) -> Result<(), CompileError> {
        let scheme = &self.schemes[&binding];
        // Allocate the entire instance before linking children, including cycles.
        let fresh: HashMap<_, _> = scheme
            .local
            .keys()
            .map(|&id| {
                let instance = TypeId::Var(self.next_typeid);
                self.next_typeid += 1;
                (id, instance)
            })
            .collect();
        let instance = |id| fresh.get(&id).copied().unwrap_or(id);
        let root = instance(scheme.root);
        for (&id, node) in &scheme.local {
            if let Some(node) = node {
                self.head
                    .set_head(&instance(id), node.remap(instance), &mut self.solver)
                    .expect("a fresh instance node has no existing type");
            }
        }
        self.unify(Constraint {
            object: target,
            kind: ConstraintKind::Eq(root),
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct LoweredASTManager {
    nodes: Vec<LoweredAST>,
    unifier: Unifier,
    generalized_bindings: HashSet<ASTId>,
    root: ASTId,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub enum TypeTree {
    Leaf(TypeId),
    Restricted(Vec<&'static str>),
    Arrow {
        from: Box<Self>,
        to: Box<Self>,
    },
    Tuple(Vec<Self>),
    Union {
        payload: Box<Self>,
        index: usize,
        len: usize,
    },
}

impl LoweredASTManager {
    pub(super) fn lower(code: AST) -> Result<Self, CompileError> {
        let mut this = Self::default();
        let mut constraints = Vec::new();
        this.root = this.lower_inner(code, &mut Scope::default(), &mut constraints)?;
        this.unifier.unify_all(constraints)?;
        Ok(this)
    }

    fn new_node(&mut self, kind: LoweredASTKind, constraints: &mut Vec<Constraint>) -> ASTId {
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
            LoweredASTKind::Parameter => return id,
            LoweredASTKind::FakeParameter { origin } => {
                if self.generalized_bindings.contains(origin) {
                    // A capture stores the closure. Its references instantiate the scheme.
                    return id;
                }
                ConstraintKind::Eq(self.get_type(*origin))
            }
            LoweredASTKind::Reference { binding, .. } => {
                ConstraintKind::Instantiate { binding: *binding }
            }
            LoweredASTKind::Builtin(builtin) => match *builtin {
                Builtin::Arithmetic(_) => {
                    let operand = self.new_type();
                    let pair = self.new_type();
                    constraints.push(Constraint {
                        object: operand,
                        kind: ConstraintKind::Requires(&NUMERIC),
                    });
                    constraints.push(Constraint {
                        object: pair,
                        kind: ConstraintKind::Tuple(vec![operand, operand]),
                    });
                    ConstraintKind::Arrow {
                        from: pair,
                        to: operand,
                    }
                }
                Builtin::Print => {
                    let argument = self.new_type();
                    constraints.push(Constraint {
                        object: argument,
                        kind: ConstraintKind::Requires(&PRINTABLE),
                    });
                    ConstraintKind::Arrow {
                        from: argument,
                        to: TypeId::Unit,
                    }
                }
            },
            LoweredASTKind::Tuple(items) => {
                ConstraintKind::Tuple(items.iter().map(|i| self.get_type(*i)).collect())
            }
            LoweredASTKind::Union { value, index, len } => ConstraintKind::Union {
                payload: self.get_type(*value),
                index: *index,
                len: *len,
            },
            LoweredASTKind::Bind { .. } => return id,
        };
        constraints.push(Constraint {
            object: ty,
            kind: ck,
        });
        id
    }

    fn new_type(&mut self) -> TypeId {
        self.unifier.new_type()
    }

    pub(super) fn get_type(&self, ast_id: ASTId) -> TypeId {
        self.get_node(ast_id).ty
    }

    pub(super) fn resolved_type(&mut self, id: TypeId) -> (TypeId, Option<TypeNode>) {
        let root = self.unifier.head.find(&id);
        (root, self.unifier.head.get_head(&root).cloned())
    }

    pub(super) fn get_node(&self, ast_id: ASTId) -> LoweredAST {
        let node = self.nodes.get(ast_id.0).unwrap();
        node.clone()
    }

    pub(super) fn get_root(&self) -> ASTId {
        self.root
    }

    fn lower_inner(
        &mut self,
        ast: AST,
        scope: &mut Scope,
        constraints: &mut Vec<Constraint>,
    ) -> Result<ASTId, CompileError> {
        let kind = match ast.value {
            ASTKind::Call { left, right } => {
                return self.resolve_call(*left, *right, scope, constraints);
            }
            ASTKind::Const(value) => match value {
                Const::Int(value) => LoweredASTKind::Literal(Literal::Int(value)),
                Const::Float(value) => LoweredASTKind::Literal(Literal::Float(value)),
                Const::Str(_) => todo!(),
                Const::Name(name) => match scope.bindings.get(&name) {
                    Some(&binding) => {
                        let slot = scope.read(binding, self, constraints);
                        if !self.generalized_bindings.contains(&binding) {
                            return Ok(slot);
                        }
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
                    .map(|item| self.lower_inner(item, scope, constraints))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Union { value, index, len } => LoweredASTKind::Union {
                value: self.lower_inner(*value, scope, constraints)?,
                index,
                len,
            },
        };
        Ok(self.new_node(kind, constraints))
    }

    fn resolve_call(
        &mut self,
        callee: AST,
        argument: AST,
        scope: &mut Scope,
        constraints: &mut Vec<Constraint>,
    ) -> Result<ASTId, CompileError> {
        if let ASTKind::Const(Const::Name(name)) = &callee.value {
            match name.as_str() {
                "$" => return Err(CompileError::PatternError),
                "->" => {
                    let [parameter, body] = pattern_and_value(argument)?;
                    return self.resolve_transform(parameter, body, scope, constraints);
                }
                "=" => {
                    let [pattern, value] = pattern_and_value(argument)?;
                    return self.resolve_bind(pattern, value, scope, constraints);
                }
                _ => {}
            }
        }

        let argument = self.lower_inner(argument, scope, constraints)?;
        let callee = self.lower_inner(callee, scope, constraints)?;
        Ok(self.new_node(LoweredASTKind::Call { callee, argument }, constraints))
    }

    fn resolve_transform(
        &mut self,
        parameter: AST,
        body: AST,
        scope: &mut Scope,
        constraints: &mut Vec<Constraint>,
    ) -> Result<ASTId, CompileError> {
        let mut local = scope.child();
        let parameter = self.resolve_pattern(parameter, &mut local.bindings, constraints)?;
        let body = self.lower_inner(body, &mut local, constraints)?;
        for capture in local.captures.values_mut() {
            capture.origin = scope.read(capture.origin, self, constraints);
        }
        Ok(self.new_node(
            LoweredASTKind::Transform {
                parameter,
                body,
                captures: local.captures.into_values().collect(),
            },
            constraints,
        ))
    }

    fn resolve_bind(
        &mut self,
        pattern: AST,
        value: AST,
        scope: &mut Scope,
        constraints: &mut Vec<Constraint>,
    ) -> Result<ASTId, CompileError> {
        let outer_bindings = scope
            .bindings
            .values()
            .map(|&id| (id, self.get_type(id)))
            .collect();
        let mut bindings = HashMap::new();
        let mut rhs_constraints = Vec::new();
        let pattern = self.resolve_pattern(pattern, &mut bindings, &mut rhs_constraints)?;
        // A new name can refer to itself. A shadowing RHS still sees the old name.
        for (name, &id) in &bindings {
            if builtin_operation(name).is_none() {
                scope.bindings.entry(name.clone()).or_insert(id);
            }
        }
        let value = self.lower_inner(value, scope, &mut rhs_constraints)?;
        rhs_constraints.push(Constraint {
            object: self.get_type(pattern),
            kind: ConstraintKind::Eq(self.get_type(value)),
        });
        let exports = bindings
            .values()
            .map(|&id| (id, self.get_type(id)))
            .collect();
        self.generalized_bindings.extend(bindings.values().copied());
        scope.bindings.extend(bindings);
        let id = self.new_node(LoweredASTKind::Bind { pattern, value }, constraints);
        constraints.push(Constraint {
            object: self.get_type(id),
            kind: ConstraintKind::Bind {
                exports,
                outer_bindings,
                rhs_constraints,
            },
        });
        Ok(id)
    }

    fn resolve_pattern(
        &mut self,
        pattern: AST,
        bindings: &mut HashMap<String, ASTId>,
        constraints: &mut Vec<Constraint>,
    ) -> Result<ASTId, CompileError> {
        Ok(match pattern.value {
            ASTKind::Tuple(items) => {
                let ids = items
                    .into_iter()
                    .map(|item| self.resolve_pattern(item, bindings, constraints))
                    .collect::<Result<Vec<ASTId>, _>>()?;
                self.new_node(LoweredASTKind::Tuple(ids), constraints)
            }
            ASTKind::Const(Const::Name(name)) => {
                let id = self.new_node(LoweredASTKind::Parameter, constraints);
                bindings.insert(name, id);
                id
            }
            _ => return Err(CompileError::PatternError),
        })
    }
}

#[derive(Default)]
struct Scope {
    bindings: HashMap<String, ASTId>,
    outer_vars: HashSet<ASTId>,
    captures: HashMap<ASTId, Capture>,
}

impl Scope {
    fn child(&self) -> Self {
        Self {
            bindings: self.bindings.clone(),
            outer_vars: self.bindings.values().copied().collect(),
            captures: HashMap::new(),
        }
    }

    fn read(
        &mut self,
        id: ASTId,
        manager: &mut LoweredASTManager,
        constraints: &mut Vec<Constraint>,
    ) -> ASTId {
        if !self.outer_vars.contains(&id) {
            return id;
        }
        if let Some(capture) = self.captures.get(&id) {
            return capture.fake_parameter;
        }

        let fake_parameter =
            manager.new_node(LoweredASTKind::FakeParameter { origin: id }, constraints);
        self.captures.insert(
            id,
            Capture {
                origin: id,
                fake_parameter,
            },
        );
        fake_parameter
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
    use super::{
        CompileError, Constraint, ConstraintKind, LoweredASTManager, PRINTABLE, TypeId,
        TypePredicate, Unifier,
    };
    use crate::{lexer, parser};

    #[test]
    fn captured_polymorphic_binding_is_instantiated_at_each_reference() {
        let source = "id = x -> x, use = () -> (id 1, id 1.25), use()";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        LoweredASTManager::lower(ast).unwrap();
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

    #[test]
    fn print_restrictions_survive_instantiation() {
        let source = "show = x -> print x, show (1, 2)";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        assert!(matches!(
            LoweredASTManager::lower(ast),
            Err(CompileError::UnsatisfiedTypePredicates(..))
        ));
    }

    #[test]
    fn arithmetic_requires_operands_of_the_same_numeric_type() {
        let source = "add = (x, y) -> x + y, add(1, 2.5)";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        assert!(matches!(
            LoweredASTManager::lower(ast),
            Err(CompileError::MismatchedType(..))
        ));
    }

    #[test]
    fn type_predicates_intersect_during_unification() {
        const INTEGRAL: TypePredicate = TypePredicate {
            name: "Integral",
            instances: &[TypeId::Int],
        };
        const FRACTIONAL: TypePredicate = TypePredicate {
            name: "Fractional",
            instances: &[TypeId::Float],
        };

        let solve = |additional| {
            let mut unifier = Unifier::default();
            let ty = unifier.new_type();
            let constraints = [&PRINTABLE, &INTEGRAL]
                .into_iter()
                .map(ConstraintKind::Requires)
                .chain([additional])
                .map(|kind| Constraint { object: ty, kind })
                .collect();
            unifier.unify_all(constraints)
        };

        solve(ConstraintKind::Eq(TypeId::Int)).unwrap();
        assert!(matches!(
            solve(ConstraintKind::Eq(TypeId::Float)),
            Err(CompileError::UnsatisfiedTypePredicates(..))
        ));
        assert!(matches!(
            solve(ConstraintKind::Requires(&FRACTIONAL)),
            Err(CompileError::UnsatisfiedTypePredicates(..))
        ));
    }
}
