use std::collections::{HashMap, HashSet};

use crate::{
    compiler::{Literal, builtin_operation},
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
    Builtin(String),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct ASTId(pub usize);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TypeId(usize);

#[derive(Debug, PartialEq, Clone)]
pub(super) struct LoweredAST {
    pub(super) id: ASTId,
    pub(super) kind: LoweredASTKind,
    pub(super) ty: TypeId,
}

impl LoweredAST {
    fn never() -> Self {
        LoweredAST {
            id: ASTId(0),
            kind: LoweredASTKind::Union {
                value: ASTId(0),
                index: 0,
                len: 0,
            },
            ty: TypeId(0),
        }
    }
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
}

#[derive(Debug)]
struct Constraint {
    object: TypeId,
    kind: ConstraintKind,
}

pub(super) struct LoweredASTManager {
    nodes: Vec<LoweredAST>,
    constraints: Vec<Constraint>,
    const_types: HashMap<TypeTree, TypeId>,
    next_typeid: usize,
    root: ASTId,
}

const INT: TypeId = TypeId(0);
const FLOAT: TypeId = TypeId(1);

#[derive(Debug, PartialEq, Eq, Hash, Clone)]
enum TypeTree {
    Leaf(TypeId),
    Arrow { from: Box<Self>, to: Box<Self> },
    Tuple(Vec<Self>),
}

impl Default for LoweredASTManager {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            constraints: Vec::new(),
            next_typeid: 17,
            const_types: HashMap::new(),
            root: ASTId(0),
        }
    }
}

impl LoweredASTManager {
    pub(super) fn lower(code: AST) -> Result<Self, CompileError> {
        let mut this = Self::default();
        this.root = this.lower_inner(code, &mut Scope::default())?;
        Ok(this)
    }

    fn new_node(&mut self, kind: LoweredASTKind) -> ASTId {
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
                Literal::Int(_) => ConstraintKind::Eq(INT),
                Literal::Float(_) => ConstraintKind::Eq(FLOAT),
                _ => unreachable!("never constructed"),
            },
            LoweredASTKind::Parameter => return id,
            LoweredASTKind::FakeParameter { origin } => ConstraintKind::Eq(self.get_type(*origin)),
            LoweredASTKind::Builtin(name) => match name.as_str() {
                "*" | "+" | "-" | "/" => ConstraintKind::Arrow {
                    from: self.new_const_type(TypeTree::Tuple(vec![
                        TypeTree::Leaf(INT),
                        TypeTree::Leaf(INT),
                    ])),
                    to: INT,
                },
                "print" => ConstraintKind::Arrow {
                    from: self.new_type(),
                    to: self.new_const_type(TypeTree::Tuple(Vec::new())),
                },
                _ => unreachable!(),
            },
            LoweredASTKind::Tuple(items) => {
                ConstraintKind::Tuple(items.iter().map(|i| self.get_type(*i)).collect())
            }
            LoweredASTKind::Union { value, index, len } => ConstraintKind::Union {
                payload: self.get_type(*value),
                index: *index,
                len: *len,
            },
            LoweredASTKind::Bind { pattern, value } => {
                self.constraints.push(Constraint {
                    object: self.get_type(*pattern),
                    kind: ConstraintKind::Eq(self.get_type(*value)),
                });
                ConstraintKind::Eq(self.new_const_type(TypeTree::Tuple(Vec::new())))
            }
        };
        self.constraints.push(Constraint {
            object: ty,
            kind: ck,
        });
        id
    }

    fn new_type(&mut self) -> TypeId {
        let id = TypeId(self.next_typeid);
        self.next_typeid += 1;
        id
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
                self.constraints.push(Constraint {
                    object: ty,
                    kind: ConstraintKind::Arrow { from, to },
                });
                ty
            }
            TypeTree::Tuple(type_trees) => {
                let ty = self.new_type();
                let mut v = Vec::new();
                for tt in type_trees {
                    v.push(self.new_const_type(tt));
                }
                self.constraints.push(Constraint {
                    object: ty,
                    kind: ConstraintKind::Tuple(v),
                });
                ty
            }
        };
        self.const_types.insert(ty, tid);
        tid
    }

    pub(super) fn get_type(&self, ast_id: ASTId) -> TypeId {
        self.get_node(ast_id).ty
    }

    pub(super) fn get_node(&self, ast_id: ASTId) -> LoweredAST {
        let node = self.nodes.get(ast_id.0).unwrap();
        node.clone()
    }

    pub(super) fn get_root(&self) -> ASTId {
        self.root
    }

    fn lower_inner(&mut self, ast: AST, scope: &mut Scope) -> Result<ASTId, CompileError> {
        let kind = match ast.value {
            ASTKind::Call { left, right } => return self.resolve_call(*left, *right, scope),
            ASTKind::Const(value) => match value {
                Const::Int(value) => LoweredASTKind::Literal(Literal::Int(value)),
                Const::Float(value) => LoweredASTKind::Literal(Literal::Float(value)),
                Const::Str(_) => todo!(),
                Const::Name(name) => match scope.bindings.get(&name) {
                    Some(&addr) => return Ok(scope.read(addr, self)),
                    None if builtin_operation(&name).is_some() => LoweredASTKind::Builtin(name),
                    None => return Err(CompileError::NameNotBound(name)),
                },
            },
            ASTKind::Tuple(items) => LoweredASTKind::Tuple(
                items
                    .into_iter()
                    .map(|item| self.lower_inner(item, scope))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Union { value, index, len } => LoweredASTKind::Union {
                value: self.lower_inner(*value, scope)?,
                index,
                len,
            },
        };
        Ok(self.new_node(kind))
    }

    fn resolve_call(
        &mut self,
        callee: AST,
        argument: AST,
        scope: &mut Scope,
    ) -> Result<ASTId, CompileError> {
        if let ASTKind::Const(Const::Name(name)) = &callee.value {
            match name.as_str() {
                "$" => return Err(CompileError::PatternError),
                "->" => {
                    let [parameter, body] = pattern_and_value(argument)?;
                    return self.resolve_transform(parameter, body, scope);
                }
                "=" => {
                    let [pattern, value] = pattern_and_value(argument)?;
                    return self.resolve_bind(pattern, value, scope);
                }
                _ => {}
            }
        }

        let argument = self.lower_inner(argument, scope)?;
        let callee = self.lower_inner(callee, scope)?;
        Ok(self.new_node(LoweredASTKind::Call { callee, argument }))
    }

    fn resolve_transform(
        &mut self,
        parameter: AST,
        body: AST,
        scope: &mut Scope,
    ) -> Result<ASTId, CompileError> {
        let mut local = scope.child();
        let parameter = self.resolve_pattern(parameter, &mut local.bindings)?;
        let body = self.lower_inner(body, &mut local)?;
        for capture in local.captures.values_mut() {
            capture.origin = scope.read(capture.origin, self)
        }
        Ok(self.new_node(LoweredASTKind::Transform {
            parameter,
            body,
            captures: local.captures.into_values().collect(),
        }))
    }

    fn resolve_bind(
        &mut self,
        pattern: AST,
        value: AST,
        scope: &mut Scope,
    ) -> Result<ASTId, CompileError> {
        let mut bindings = HashMap::new();
        let pattern = self.resolve_pattern(pattern, &mut bindings)?;
        // A new name can refer to itself. A shadowing RHS still sees the old name.
        for (name, &id) in &bindings {
            if builtin_operation(name).is_none() {
                scope.bindings.entry(name.clone()).or_insert(id);
            }
        }
        let value = self.lower_inner(value, scope)?;
        scope.bindings.extend(bindings);
        Ok(self.new_node(LoweredASTKind::Bind { pattern, value }))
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
                self.new_node(LoweredASTKind::Tuple(ids))
            }
            ASTKind::Const(Const::Name(name)) => {
                let id = self.new_node(LoweredASTKind::Parameter);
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

    fn read(&mut self, id: ASTId, manager: &mut LoweredASTManager) -> ASTId {
        if !self.outer_vars.contains(&id) {
            return id;
        }
        if let Some(capture) = self.captures.get(&id) {
            return capture.fake_parameter;
        }

        let fake_parameter = manager.new_node(LoweredASTKind::FakeParameter { origin: id });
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
