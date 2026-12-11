use std::collections::{HashMap, HashSet};

use crate::{
    algorithm::UnionFind,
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
    Parameter(TypeScheme),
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
    Instantiate {
        scheme: TypeScheme,
    },
}

#[derive(Debug)]
struct Constraint {
    object: TypeId,
    kind: ConstraintKind,
}

#[derive(Debug, Clone, PartialEq)]
enum TypeNode {
    Scalar(TypeId),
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
    fn children(&self) -> Vec<TypeId> {
        match self {
            Self::Scalar(_) => Vec::new(),
            Self::Tuple(items) => items.clone(),
            Self::Union { payload, .. } => vec![*payload],
            Self::Arrow { from, to } => vec![*from, *to],
        }
    }

    fn remap(&self, mut ty: impl FnMut(TypeId) -> TypeId) -> Self {
        match self {
            Self::Scalar(id) => Self::Scalar(*id),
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

#[derive(Debug, Clone, PartialEq)]
pub(super) struct TypeScheme {
    root: TypeId,
    // The solved structure is detached from the unifier so each use can copy it.
    local: HashMap<TypeId, Option<TypeNode>>,
    shared: HashSet<TypeId>,
}

impl TypeScheme {
    fn empty() -> Self {
        Self {
            root: TypeId::Never,
            local: HashMap::new(),
            shared: HashSet::new(),
        }
    }
}

#[derive(Debug)]
enum ParentOrId<P, I> {
    Parent(P),
    Id(I),
}

impl<P> Default for ParentOrId<P, usize> {
    fn default() -> Self {
        Self::Id(0)
    }
}

#[derive(Debug, Default)]
struct ScopedUnifier {
    parent: ParentOrId<Box<Self>, usize>,
    head: UnionFind<TypeId, TypeNode>,
}

fn solve_type_nodes(
    a: TypeNode,
    b: TypeNode,
) -> Result<(TypeNode, Vec<(TypeId, TypeId)>), (TypeNode, TypeNode)> {
    let equations = match (&a, &b) {
        (TypeNode::Scalar(a), TypeNode::Scalar(b)) if a == b => Vec::new(),
        (TypeNode::Tuple(a), TypeNode::Tuple(b)) if a.len() == b.len() => {
            a.iter().copied().zip(b.iter().copied()).collect()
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
        ) if index_a == index_b && len_a == len_b => vec![(*a, *b)],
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
        _ => return Err((a, b)),
    };
    Ok((a, equations))
}

impl ScopedUnifier {
    fn new_type(&mut self) -> TypeId {
        match &mut self.parent {
            ParentOrId::Parent(parent) => parent.new_type(),
            ParentOrId::Id(id) => {
                let tid = TypeId::Var(*id);
                *id += 1;
                tid
            }
        }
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
            CompileError::MismatchedType(
                self.tree_from_node(a, &mut HashSet::new()),
                self.tree_from_node(b, &mut HashSet::new()),
            )
        }
    }

    fn unify(&mut self, constraint: Constraint) -> Result<(), CompileError> {
        match constraint.kind {
            ConstraintKind::Eq(type_id) => {
                let equations = self
                    .head
                    .union(&constraint.object, &type_id, solve_type_nodes)
                    .map_err(self.map_err())?;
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
            ConstraintKind::Union {
                payload,
                index,
                len,
            } => {
                self.set_head(
                    constraint.object,
                    TypeNode::Union {
                        payload,
                        index,
                        len,
                    },
                )?;
            }
            ConstraintKind::Arrow { from, to } => {
                self.set_head(constraint.object, TypeNode::Arrow { from, to })?;
            }
            ConstraintKind::Call { callee, argument } => {
                self.set_head(
                    callee,
                    TypeNode::Arrow {
                        from: argument,
                        to: constraint.object,
                    },
                )?;
            }
            ConstraintKind::Instantiate { scheme } => {
                self.instantiate(&scheme, constraint.object)?;
            }
        }
        Ok(())
    }

    fn set_head(&mut self, id: TypeId, node: TypeNode) -> Result<(), CompileError> {
        let equations = self
            .head
            .set_head(&id, node, solve_type_nodes)
            .map_err(self.map_err())?;
        for (object, type_id) in equations {
            self.unify(Constraint {
                object,
                kind: ConstraintKind::Eq(type_id),
            })?;
        }
        Ok(())
    }

    fn initialize(&mut self) -> Result<(), CompileError> {
        for id in [TypeId::Int, TypeId::Float] {
            self.set_head(id, TypeNode::Scalar(id))?;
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
        Ok(())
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

    fn instantiate(&mut self, scheme: &TypeScheme, target: TypeId) -> Result<(), CompileError> {
        // Allocate the entire instance before linking children, including cycles.
        let fresh: HashMap<_, _> = scheme
            .local
            .keys()
            .map(|&id| (id, self.new_type()))
            .collect();
        let instance = |id| fresh.get(&id).copied().unwrap_or(id);
        let root = instance(scheme.root);
        let nodes = scheme
            .local
            .iter()
            .filter_map(|(&id, node)| {
                node.as_ref()
                    .map(|node| (instance(id), node.remap(instance)))
            })
            .collect::<Vec<_>>();
        for (id, node) in nodes {
            self.set_head(id, node)?;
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
    unifier: ScopedUnifier,
    scope: Scope,
    const_types: HashMap<TypeTree, TypeId>,
    root: ASTId,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub enum TypeTree {
    Leaf(TypeId),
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
        this.unifier.initialize()?;
        this.root = this.lower_inner(code)?;
        Ok(this)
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
            LoweredASTKind::Parameter(_) | LoweredASTKind::FakeParameter { .. } => return Ok(id),
            LoweredASTKind::Reference { binding, .. } => ConstraintKind::Instantiate {
                scheme: self.binding_scheme(*binding),
            },
            LoweredASTKind::Builtin(builtin) => match *builtin {
                Builtin::Add | Builtin::Mul | Builtin::Sub | Builtin::Dev => {
                    ConstraintKind::Arrow {
                        from: self.new_const_type(TypeTree::Tuple(vec![
                            TypeTree::Leaf(TypeId::Int),
                            TypeTree::Leaf(TypeId::Int),
                        ])),
                        to: TypeId::Int,
                    }
                }
                Builtin::Print => ConstraintKind::Arrow {
                    from: self.new_type(),
                    to: TypeId::Unit,
                },
            },
            LoweredASTKind::Tuple(items) => {
                ConstraintKind::Tuple(items.iter().map(|i| self.get_type(*i)).collect())
            }
            LoweredASTKind::Union { value, index, len } => ConstraintKind::Union {
                payload: self.get_type(*value),
                index: *index,
                len: *len,
            },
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
            TypeTree::Union {
                payload,
                index,
                len,
            } => {
                let ty = self.new_type();
                let payload = self.new_const_type(*payload);
                self.unifier
                    .unify(Constraint {
                        object: ty,
                        kind: ConstraintKind::Union {
                            payload,
                            index,
                            len,
                        },
                    })
                    .expect("static type construction must not fail");
                ty
            }
        };
        self.const_types.insert(ty, tid);
        tid
    }

    fn binding_scheme(&self, binding: ASTId) -> TypeScheme {
        match self.get_node(binding).kind {
            LoweredASTKind::Parameter(scheme) => scheme,
            _ => unreachable!("binding are parameter nodes"),
        }
    }

    pub(super) fn get_type(&self, ast_id: ASTId) -> TypeId {
        self.get_node(ast_id).ty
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
        self.scope.child();
        let (parameter, body) = {
            let mut bindings = HashMap::new();
            let parameter = self.resolve_pattern(parameter, &mut bindings)?;
            self.scope.bindings.extend(bindings);
            (parameter, self.lower_inner(body)?)
        };
        let local = self.scope.parent();

        let captures = local
            .captures
            .into_values()
            .map(|mut c| {
                c.origin = self.read_scope(c.origin)?;
                Ok(c)
            })
            .collect::<Result<_, _>>()?;

        self.new_node(LoweredASTKind::Transform {
            parameter,
            body,
            captures,
        })
    }

    fn resolve_bind(&mut self, pattern: AST, value: AST) -> Result<ASTId, CompileError> {
        let outer_bindings = self.scope.bindings.values().copied().collect();
        let mut bindings = HashMap::new();
        let pattern = self.resolve_pattern(pattern, &mut bindings)?;
        // A new name can refer to itself. A shadowing RHS still sees the old name.
        for (name, &id) in &bindings {
            self.scope.bindings.entry(name.clone()).or_insert(id);
        }

        let value = self.lower_inner(value)?;

        self.unifier.unify(Constraint {
            object: self.get_type(pattern),
            kind: ConstraintKind::Eq(self.get_type(value)),
        })?;
        self.generalize_bindings(outer_bindings, bindings.values().copied());
        self.scope.bindings.extend(bindings);
        self.new_node(LoweredASTKind::Bind { pattern, value })
    }

    fn generalize_bindings(
        &mut self,
        outer_bindings: Vec<ASTId>,
        bindings: impl Iterator<Item = ASTId>,
    ) {
        let mut pending: Vec<_> = outer_bindings
            .into_iter()
            .map(|binding| self.binding_scheme(binding).shared)
            .flatten()
            .collect();
        let mut environment = HashSet::new();
        while let Some(ty) = pending.pop() {
            let ty = self.unifier.head.find(&ty);
            if environment.insert(ty)
                && let Some(node) = self.unifier.head.get_head(&ty)
            {
                pending.extend(node.children());
            }
        }
        for binding in bindings {
            let scheme = self
                .unifier
                .generalize(self.get_type(binding), &environment);
            let LoweredASTKind::Parameter(binding_scheme) = &mut self.nodes[binding.0].kind else {
                unreachable!("bindings are parameter nodes")
            };
            *binding_scheme = scheme;
        }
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
                let id = self.new_node(LoweredASTKind::Parameter(TypeScheme::empty()))?;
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

impl Scope {
    fn child(&mut self) {
        let c = Self {
            bindings: self.bindings.clone(),
            outer_vars: self.bindings.values().copied().collect(),
            captures: HashMap::new(),
            parent: None,
        };
        self.parent = Some(Box::new(std::mem::replace(self, c)));
    }

    fn parent(&mut self) -> Self {
        let parent = *self.parent.take().unwrap();
        std::mem::replace(self, parent)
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
    fn captured_polymorphic_binding_is_instantiated_at_each_reference() {
        let source = "id = x -> x, use = () -> (id 1, id 1.25), use()";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        LoweredASTManager::lower(ast).unwrap();
    }

    #[test]
    fn tuple_bindings_generalize_after_solving_their_elements() {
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
    fn rhs_inferred_parameter_structure_is_shared_with_inner_bindings() {
        let source = "outer = f -> (apply = x -> f x, apply 1, apply 1.25)";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        assert!(matches!(
            LoweredASTManager::lower(ast),
            Err(CompileError::MismatchedType(..))
        ));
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
