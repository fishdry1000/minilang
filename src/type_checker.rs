use std::{collections::HashSet, hash::Hash, ops::Range, sync::atomic::AtomicUsize};

use crate::{
    algorithm::{BiHashMap, UnionFind},
    error::TypeError,
    lexer::Const,
    parser::{AST, ASTKind},
};

macro_rules! type_var {
    ($type_vars:expr, [$($i:ident),*], $($tt:tt)+) => {{
        $(let $i = TypeVar::new_type_var();)+
        type_var!($type_vars, $($tt)*)
    }};
    ($type_vars:expr, $from:tt -> $to:tt) => {{
        let from = type_var!($type_vars, $from);
        let to = type_var!($type_vars, $to);
        $type_vars.link(&Type::Arrow { from, to }).unwrap()
    }};
    ($type_vars:expr, $left:tt <- $right:tt) => {{
        let left = type_var!($type_vars, $left);
        let right = type_var!($type_vars, $right);
        $type_vars.link(&Type::Call { left, right }).unwrap()
    }};
    ($type_vars:expr, ($($element:tt),*)) => {{
        let mut vec = Vec::new();
        $(vec.push(type_var!($type_vars, $element));)*
        $type_vars.link(&Type::Tuple(vec)).unwrap()
    }};
    ($type_vars:expr, [[$t:expr]]) => {{ $t.clone() }};
    ($type_vars:expr, [$i:ident]) => {{ $type_vars.link(&Type::Const($i.clone())).unwrap() }};
    ($type_vars:expr, {$($t:tt)+}) => {{
        let t = type_var!($type_vars, $($t)+);
        $type_vars.link(&Type::Type(t.clone())).unwrap()
    }};
    ($type_vars:expr, $t:ident) => {{ $type_vars.link(&Type::Const(TypeVar::$t)).unwrap() }};
}

#[derive(Debug)]
pub struct TypedAST {
    typing: TypeVar,
    kind: TypedASTKind,
    span: Range<usize>,
}

#[derive(Debug)]
pub enum TypedASTKind {
    Call {
        left: Box<TypedAST>,
        right: Box<TypedAST>,
    },
    Const(Const),
    Tuple(Vec<TypedAST>),
    // Union(Vec<TypedAST>),
}

#[derive(Debug, PartialEq, Eq, Clone, Hash)]
pub enum Type {
    Call { left: TypeVar, right: TypeVar },
    Arrow { from: TypeVar, to: TypeVar },
    Const(TypeVar),
    Type(TypeVar),
    Tuple(Vec<TypeVar>),
    Union(Vec<TypeVar>),
}

#[derive(Debug)]

pub enum TypeUnfolded {
    Call {
        left: Box<TypeUnfolded>,
        right: Box<TypeUnfolded>,
    },
    Arrow {
        from: Box<TypeUnfolded>,
        to: Box<TypeUnfolded>,
    },
    Const(TypeVar),
    Type(Box<TypeUnfolded>),
    Tuple(Vec<TypeUnfolded>),
    Union(Vec<TypeUnfolded>),
}

impl TypeUnfolded {
    fn from(v: &TypeVar, type_vars: &mut TypeTree) -> Self {
        Self::from0(v, type_vars, &mut HashSet::new())
    }

    fn from0(v: &TypeVar, type_vars: &mut TypeTree, reached: &mut HashSet<TypeVar>) -> Self {
        if reached.contains(&v) {
            return Self::Const(v.clone());
        }
        let t = &type_vars.get(&v);
        reached.insert(v.clone());
        match t {
            Type::Call { left, right } => Self::Call {
                left: Box::new(Self::from0(left, type_vars, reached)),
                right: Box::new(Self::from0(right, type_vars, reached)),
            },
            Type::Arrow { from, to } => Self::Arrow {
                from: Box::new(Self::from0(from, type_vars, reached)),
                to: Box::new(Self::from0(to, type_vars, reached)),
            },
            Type::Const(type_var) => Self::Const(type_var.clone()),
            Type::Type(type_var) => Self::Type(Box::new(Self::from0(type_var, type_vars, reached))),
            Type::Tuple(vs) => Self::Tuple(
                vs.iter()
                    .map(|v| Self::from0(v, type_vars, reached))
                    .collect(),
            ),
            Type::Union(vs) => Self::Union(
                vs.iter()
                    .map(|v| Self::from0(v, type_vars, reached))
                    .collect(),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeVar {
    Int,
    Float,
    Str,
    TypeVar(usize),
}

static TYPE_VAR_COUNTER: AtomicUsize = AtomicUsize::new(0);
impl TypeVar {
    fn new_type_var() -> TypeVar {
        TypeVar::TypeVar(TYPE_VAR_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

pub fn check(code: &AST, content: &str) -> Result<TypedAST, TypeError> {
    let mut ts = TypeTree::new();
    let mut tree = build(code, &mut ts)?;
    clean(&mut tree, &mut ts, content);
    Ok(tree)
}

struct TypeTree {
    type_vars: BiHashMap<TypeVar, Type>,
    union_find: UnionFind<TypeVar>,
}

impl TypeTree {
    fn new() -> Self {
        Self {
            type_vars: BiHashMap::new(),
            union_find: UnionFind::new(),
        }
    }

    fn link(&mut self, new: &Type) -> Result<TypeVar, TypeError> {
        Ok(match self.find(new) {
            Some(x) => x,
            None => {
                let res = self.new_binding(new);
                match new {
                    Type::Call { left, right } => {
                        let left = self.get(left);
                        if let Type::Arrow { from, to } = &left {
                            self.union(from, right)?;
                            self.union(&res, to)?;
                        }
                    }
                    Type::Type(v) => {
                        let t = self.get(v);
                        match &t {
                            Type::Call { left, right } => {
                                let v = type_var!(self, {[[left]]} <- {[[right]]});
                                self.union(&res, &v)?;
                            }
                            Type::Arrow { from, to } => {
                                let v = type_var!(self, {[[from]]} -> {[[to]]});
                                self.union(&res, &v)?;
                            }
                            Type::Tuple(type_vars) => {
                                let v = type_vars
                                    .iter()
                                    .cloned()
                                    .map(|v| type_var!(self, { [[v]] }))
                                    .collect();
                                let v = self.link(&Type::Tuple(v)).unwrap();
                                self.union(&res, &v)?;
                            }
                            Type::Union(type_vars) => todo!(),
                            _ => (),
                        }
                    }
                    _ => (),
                };
                res
            }
        })
    }

    fn new_binding(&mut self, t: &Type) -> TypeVar {
        let v = match t {
            Type::Const(type_var) => type_var.clone(),
            _ => TypeVar::new_type_var(),
        };
        self.type_vars.bind(v.clone(), t.clone());
        v
    }

    // normalized
    fn get(&mut self, v: &TypeVar) -> Type {
        let head = self.union_find.find(v);
        // dbg!(&head);
        self.type_vars.get(&head).expect("not found").clone()
    }

    fn find(&mut self, t: &Type) -> Option<TypeVar> {
        let normalized = self.normalize(t);
        self.type_vars.find(&normalized).cloned()
    }

    fn normalize(&mut self, t: &Type) -> Type {
        match t {
            Type::Call { left, right } => Type::Call {
                left: self.union_find.find(left),
                right: self.union_find.find(right),
            },
            Type::Arrow { from, to } => Type::Arrow {
                from: self.union_find.find(from),
                to: self.union_find.find(to),
            },
            Type::Const(type_var) => Type::Const(self.union_find.find(type_var)),
            Type::Type(type_var) => Type::Type(self.union_find.find(type_var)),
            Type::Tuple(type_vars) => {
                Type::Tuple(type_vars.iter().map(|v| self.union_find.find(v)).collect())
            }
            Type::Union(type_vars) => {
                Type::Union(type_vars.iter().map(|v| self.union_find.find(v)).collect())
            }
        }
    }

    fn union(&mut self, va: &TypeVar, vb: &TypeVar) -> Result<TypeVar, TypeError> {
        let a = self.get(va);
        let b = self.get(vb);
        let ua = TypeUnfolded::from(va, self);
        let ub = TypeUnfolded::from(vb, self);
        println!("{ua:#?} == {ub:#?}");
        let mut swap = false;
        match (&a, &b) {
            (Type::Const(TypeVar::TypeVar(_)), _) => (),
            (_, Type::Const(TypeVar::TypeVar(_))) => swap = true,
            (
                Type::Arrow {
                    from: from_a,
                    to: to_a,
                },
                Type::Arrow {
                    from: from_b,
                    to: to_b,
                },
            ) => {
                self.union(from_a, from_b)?;
                self.union(to_a, to_b)?;
            }
            (Type::Const(type_var_a), Type::Const(type_var_b))
                if std::mem::discriminant(&self.union_find.find(type_var_a))
                    == std::mem::discriminant(&self.union_find.find(type_var_b)) => {}
            (Type::Tuple(type_vars_a), Type::Tuple(type_vars_b))
                if type_vars_a.len() == type_vars_b.len() =>
            {
                for i in 0..type_vars_a.len() {
                    self.union(&type_vars_a[i], &type_vars_b[i])?;
                }
            }
            (Type::Type(v), t) | (t, Type::Type(v)) => (),
            _ => Err(TypeError::MismatchedTypeError {
                except: TypeUnfolded::from(va, self),
                received: TypeUnfolded::from(vb, self),
            })?,
        }
        let v = if swap {
            self.union_find.union(vb, va)
        } else {
            self.union_find.union(va, vb)
        };
        // println!("{va:?}, {vb:?} -> {v:?}");
        let t = self.get(&v);
        self.type_vars.rm(va);
        self.type_vars.rm(vb);
        self.type_vars.bind(v.clone(), t);
        Ok(v)
    }
}

fn get_const_type(c: &Const, type_vars: &mut TypeTree) -> TypeVar {
    match c {
        Const::Int(_) => type_var!(type_vars, Int),
        Const::Float(_) => type_var!(type_vars, Float),
        Const::Str(_) => type_var!(type_vars, Str),
        Const::Name(name) => match name as &str {
            "*" => type_var!(type_vars, (Int, Int) -> Int),
            "=" => type_var!(type_vars, [t], ([t], [t]) -> [t]),
            ":" => type_var!(type_vars, [t], ([t], {[t]}) -> [t]),
            "Int" => type_var!(type_vars, { Int }),
            _ => type_var!(type_vars, [t], [t]),
        },
    }
}

fn build(code: &AST, type_vars: &mut TypeTree) -> Result<TypedAST, TypeError> {
    let AST { span, value } = code;
    let span = span.clone();
    Ok(match value {
        ASTKind::Const(c) => TypedAST {
            kind: TypedASTKind::Const(c.clone()),
            typing: get_const_type(c, type_vars),
            span,
        },
        ASTKind::Call { left, right } => {
            let left = build(left, type_vars)?;
            let right = build(right, type_vars)?;
            TypedAST {
                typing: type_vars.link(&Type::Call {
                    left: left.typing.clone(),
                    right: right.typing.clone(),
                })?,
                kind: TypedASTKind::Call {
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            }
        }
        ASTKind::Tuple(asts) => {
            let tuple: Vec<TypedAST> = asts
                .iter()
                .map(|e| build(e, type_vars))
                .collect::<Result<_, _>>()?;
            TypedAST {
                typing: type_vars.link(&Type::Tuple(
                    tuple.iter().map(|e| e.typing.clone()).collect(),
                ))?,
                kind: TypedASTKind::Tuple(tuple),
                span,
            }
        }
        ASTKind::Union(_) => todo!(),
    })
}

fn clean(code: &mut TypedAST, type_vars: &mut TypeTree, content: &str) {
    let TypedAST {
        typing,
        kind,
        span: _span,
    } = code;
    match kind {
        TypedASTKind::Call { left, right } => {
            clean(left, type_vars, content);
            clean(right, type_vars, content);
        }
        TypedASTKind::Const(_) => (),
        TypedASTKind::Tuple(typed_asts) => {
            typed_asts
                .iter_mut()
                .for_each(|t| clean(t, type_vars, content));
        }
    }
    *typing = type_vars.union_find.find(typing);
    let x = &content[_span.start.._span.end];
    let u = TypeUnfolded::from(typing, type_vars);
    println!("{x}: {u:?}")
}
