use std::{
    collections::{BTreeMap, HashMap, HashSet},
    hash::Hash,
    ops::Range,
    sync::atomic::AtomicUsize,
};

use crate::{
    algorithm::UnionFind,
    error::TypeError,
    lexer::Const,
    parser::{Ast, AstKind},
};

macro_rules! type_var {
    ($type_vars:expr, [$($i:ident),*], $($tt:tt)+) => {{
        $(let $i = TypeVar::new_type_var();)+
        type_var!($type_vars, $($tt)*)
    }};
    ($type_vars:expr, $from:tt -> $to:tt) => {{
        let from = type_var!($type_vars, $from);
        let to = type_var!($type_vars, $to);
        $type_vars.link(&Type::Arrow { from, to })
    }};
    ($type_vars:expr, $left:tt <- $right:tt) => {{
        let left = type_var!($type_vars, $left);
        let right = type_var!($type_vars, $right);
        $type_vars.link(&Type::Call { left, right })
    }};
    ($type_vars:expr, ()) => {{ $type_vars.link(&Type::Tuple(Vec::new())) }};
    ($type_vars:expr, ($element:tt,)) => {{
        let element = type_var!($type_vars, $element);
        $type_vars.link(&Type::Tuple(vec![element]))
    }};
    ($type_vars:expr, ($first:tt, $($rest:tt),+ $(,)?)) => {{
        let mut vec = Vec::new();
        vec.push(type_var!($type_vars, $first));
        $(vec.push(type_var!($type_vars, $rest));)+
        $type_vars.link(&Type::Tuple(vec))
    }};
    ($type_vars:expr, ($($grouped:tt)+)) => {{
        type_var!($type_vars, $($grouped)+)
    }};
    ($type_vars:expr, [[$t:expr]]) => {{ $t.clone() }};
    ($type_vars:expr, [$i:ident]) => {{ $type_vars.link(&Type::Const($i.clone())) }};
    ($type_vars:expr, {$($t:tt)+}) => {{
        let t = type_var!($type_vars, $($t)+);
        $type_vars.link(&Type::Meta(t.clone()))
    }};
    ($type_vars:expr, $t:ident) => {{ $type_vars.link(&Type::Const(TypeVar::$t)) }};
}

#[derive(Debug)]
pub struct TypedAst {
    typing: TypeVar,
    pub(crate) kind: TypedAstKind,
    pub(crate) span: Range<usize>,
}

#[derive(Debug)]
pub enum TypedAstKind {
    Call {
        left: Box<TypedAst>,
        right: Box<TypedAst>,
    },
    Const(Const),
    Builtin(Builtin),
    Tuple(Vec<TypedAst>),
    Union(Vec<TypedAst>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Assign,
    Annotate,
    Arrow,
    Multiply,
}

impl Builtin {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "=" => Some(Self::Assign),
            ":" => Some(Self::Annotate),
            "->" => Some(Self::Arrow),
            "*" => Some(Self::Multiply),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Assign => "=",
            Self::Annotate => ":",
            Self::Arrow => "->",
            Self::Multiply => "*",
        }
    }

    fn typing(self, type_vars: &mut TypeTree) -> TypeVar {
        match self {
            Self::Assign => type_var!(type_vars, [t], ([t], [t]) -> [t]),
            Self::Annotate => type_var!(type_vars, [t], ([t], {[t]}) -> [t]),
            Self::Arrow => type_var!(type_vars, [t, r], ([t], [r]) -> ([t] -> [r])),
            Self::Multiply => type_var!(type_vars, (Int, Int) -> Int),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Hash)]
pub enum Type {
    Call {
        left: TypeVar,
        right: TypeVar,
    },
    Arrow {
        from: TypeVar,
        to: TypeVar,
    },
    Const(TypeVar),
    Meta(TypeVar),
    Tuple(Vec<TypeVar>),
    Union(Vec<TypeVar>),
    OpenUnion {
        variants: BTreeMap<usize, TypeVar>,
        // Each injection has its own unknown set of remaining variants.
        row: TypeVar,
    },
}

impl Type {
    fn map_vars(&self, mut map: impl FnMut(&TypeVar) -> TypeVar) -> Self {
        match self {
            Self::Const(_) => self.clone(),
            Self::Meta(inner) => Self::Meta(map(inner)),
            Self::Call { left, right } => Self::Call {
                left: map(left),
                right: map(right),
            },
            Self::Arrow { from, to } => Self::Arrow {
                from: map(from),
                to: map(to),
            },
            Self::Tuple(items) => Self::Tuple(items.iter().map(map).collect()),
            Self::Union(items) => Self::Union(items.iter().map(map).collect()),
            Self::OpenUnion { variants, row } => Self::OpenUnion {
                row: map(row),
                variants: variants
                    .iter()
                    .map(|(index, payload)| (*index, map(payload)))
                    .collect(),
            },
        }
    }

    fn children(&self) -> Vec<&TypeVar> {
        match self {
            Self::Const(_) => Vec::new(),
            Self::Meta(inner) => vec![inner],
            Self::Call { left, right } => vec![left, right],
            Self::Arrow { from, to } => vec![from, to],
            Self::Tuple(items) | Self::Union(items) => items.iter().collect(),
            Self::OpenUnion { variants, row } => variants.values().chain([row]).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TypeVar {
    Int,
    Float,
    Str,
    Variable(usize),
}

impl std::fmt::Display for TypeVar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Int => f.write_str("Int"),
            Self::Float => f.write_str("Float"),
            Self::Str => f.write_str("Str"),
            Self::Variable(id) => write!(f, "T{id}"),
        }
    }
}

static TYPE_VAR_COUNTER: AtomicUsize = AtomicUsize::new(0);
impl TypeVar {
    fn new_type_var() -> TypeVar {
        TypeVar::Variable(TYPE_VAR_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

pub fn check(code: &Ast) -> Result<TypedAst, TypeError> {
    let mut ts = TypeTree::new();
    let mut tree = build(code, &mut ts)?;
    bind_names(&tree, &mut ts, &mut HashMap::new(), false)?;
    clean(&mut tree, &mut ts)?;
    Ok(tree)
}

struct TypeTree {
    nodes: HashMap<TypeVar, Type>,
    // Previously interned shapes still resolve through the union-find after unification.
    interned: HashMap<Type, TypeVar>,
    union_find: UnionFind<TypeVar>,
    normalizing: HashSet<TypeVar>,
}

impl TypeTree {
    fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            interned: HashMap::new(),
            union_find: UnionFind::new(),
            normalizing: HashSet::new(),
        }
    }

    fn link(&mut self, new: &Type) -> TypeVar {
        let normalized = new.map_vars(|var| self.union_find.find(var));
        if let Some(var) = self.interned.get(&normalized) {
            self.union_find.find(var)
        } else {
            self.new_binding(normalized)
        }
    }

    fn new_binding(&mut self, t: Type) -> TypeVar {
        let v = match &t {
            Type::Const(type_var) => type_var.clone(),
            _ => TypeVar::new_type_var(),
        };
        self.interned.insert(t.clone(), v.clone());
        self.nodes.insert(v.clone(), t);
        v
    }

    fn get(&mut self, v: &TypeVar) -> Type {
        let head = self.union_find.find(v);
        self.nodes
            .get(&head)
            .expect("missing type variable")
            .clone()
    }

    fn fresh_var(&mut self) -> TypeVar {
        self.link(&Type::Const(TypeVar::new_type_var()))
    }

    fn free_variables(&mut self, typing: &TypeVar) -> HashSet<TypeVar> {
        let mut free = HashSet::new();
        let mut visited = HashSet::new();
        let mut pending = vec![typing.clone()];
        while let Some(typing) = pending.pop() {
            let root = self.union_find.find(&typing);
            if visited.insert(root.clone()) {
                let ty = self.get(&root);
                if matches!(ty, Type::Const(TypeVar::Variable(_))) {
                    free.insert(root);
                }
                pending.extend(ty.children().into_iter().cloned());
            }
        }
        free
    }

    fn instantiate(&mut self, binding: &NameType) -> TypeVar {
        if binding.quantified.is_empty() {
            return binding.typing.clone();
        }
        self.copy_type(&binding.typing, &binding.quantified, &mut HashMap::new())
    }

    fn copy_type(
        &mut self,
        typing: &TypeVar,
        quantified: &HashSet<TypeVar>,
        copies: &mut HashMap<TypeVar, TypeVar>,
    ) -> TypeVar {
        let root = self.union_find.find(typing);
        if let Some(copy) = copies.get(&root) {
            return copy.clone();
        }
        let ty = self.get(&root);
        if matches!(ty, Type::Const(_)) && !quantified.contains(&root) {
            return root;
        }
        // Register the copy before visiting its children so recursive types keep their cycles.
        let placeholder = self.fresh_var();
        copies.insert(root, placeholder.clone());
        if matches!(ty, Type::Const(_)) {
            return placeholder;
        }
        let copy = ty.map_vars(|child| self.copy_type(child, quantified, copies));
        let copy = self.link(&copy);
        self.union_find.union(&placeholder, &copy)
    }

    fn normalize(&mut self, variable: &TypeVar) -> Result<TypeVar, TypeError> {
        let root = self.union_find.find(variable);
        let ty = self.get(&root);
        if !self.normalizing.insert(root.clone()) {
            return match ty {
                Type::Call { .. } => Err(TypeError::RecursiveApplication),
                _ => Ok(root),
            };
        }
        let result = self.normalize_type(&root, ty);
        self.normalizing.remove(&root);
        result
    }

    fn normalize_type(&mut self, root: &TypeVar, ty: Type) -> Result<TypeVar, TypeError> {
        let normalized = match ty {
            Type::Const(_) => root.clone(),
            Type::Arrow { from, to } => {
                self.normalize(&from)?;
                self.normalize(&to)?;
                self.union_find.find(root)
            }
            Type::Tuple(elements) | Type::Union(elements) => {
                for element in &elements {
                    self.normalize(element)?;
                }
                self.union_find.find(root)
            }
            Type::OpenUnion { variants, .. } => {
                for payload in variants.values() {
                    self.normalize(payload)?;
                }
                self.union_find.find(root)
            }
            Type::Call { left, right } => {
                let left = self.normalize(&left)?;
                let right = self.normalize(&right)?;
                match self.get(&left) {
                    Type::Arrow { from, to } => {
                        self.unify(&from, &right)?;
                        let result = self.normalize(&to)?;
                        self.union_find.union(root, &result)
                    }
                    Type::Union(branches) => {
                        let (from, to) = self.union_signature(branches)?;
                        if matches!(self.get(&right), Type::Arrow { .. }) {
                            return self.mismatched(&from, &right);
                        }
                        self.unify(&from, &right)?;
                        let result = self.normalize(&to)?;
                        self.union_find.union(root, &result)
                    }
                    _ => self.union_find.find(root),
                }
            }
            Type::Meta(inner) => {
                let inner = self.normalize(&inner)?;
                match self.get(&inner) {
                    Type::Arrow { from, to } => {
                        let from = self.link(&Type::Meta(from));
                        let to = self.link(&Type::Meta(to));
                        self.link(&Type::Arrow { from, to })
                    }
                    Type::Call { left, right } => {
                        let left = self.link(&Type::Meta(left));
                        let right = self.link(&Type::Meta(right));
                        let call = self.link(&Type::Call { left, right });
                        self.normalize(&call)?
                    }
                    Type::Tuple(elements) => {
                        let elements = elements
                            .into_iter()
                            .map(|element| self.link(&Type::Meta(element)))
                            .collect();
                        self.link(&Type::Tuple(elements))
                    }
                    Type::Union(variants) => {
                        let variants = variants
                            .into_iter()
                            .map(|variant| self.link(&Type::Meta(variant)))
                            .collect();
                        self.link(&Type::Union(variants))
                    }
                    Type::OpenUnion { variants, row } => {
                        let variants = variants
                            .into_iter()
                            .map(|(index, payload)| (index, self.link(&Type::Meta(payload))))
                            .collect();
                        self.link(&Type::OpenUnion { variants, row })
                    }
                    _ => self.link(&Type::Meta(inner)),
                }
            }
        };
        Ok(normalized)
    }

    fn unify(&mut self, va: &TypeVar, vb: &TypeVar) -> Result<TypeVar, TypeError> {
        self.unify_inner(va, vb, &mut HashSet::new())
    }

    fn union_signature(&mut self, branches: Vec<TypeVar>) -> Result<(TypeVar, TypeVar), TypeError> {
        let output = self.fresh_var();
        let mut inputs = Vec::with_capacity(branches.len());
        for branch in branches {
            let branch = self.normalize(&branch)?;
            let input = if let Type::Arrow { from, to } = self.get(&branch) {
                self.unify(&output, &to)?;
                from
            } else {
                let input = self.fresh_var();
                let arrow = self.link(&Type::Arrow {
                    from: input.clone(),
                    to: output.clone(),
                });
                self.unify(&arrow, &branch)?;
                input
            };
            inputs.push(input);
        }
        Ok((self.link(&Type::Union(inputs)), output))
    }

    fn type_value(
        &mut self,
        value: &TypeVar,
        seen: &mut HashSet<(TypeVar, TypeVar)>,
    ) -> Result<TypeVar, TypeError> {
        let inner = self.fresh_var();
        let wrapped = self.link(&Type::Meta(inner.clone()));
        self.unify_inner(&wrapped, value, seen)?;
        Ok(inner)
    }

    fn unify_inner(
        &mut self,
        va: &TypeVar,
        vb: &TypeVar,
        seen: &mut HashSet<(TypeVar, TypeVar)>,
    ) -> Result<TypeVar, TypeError> {
        let va = self.normalize(va)?;
        let vb = self.normalize(vb)?;
        if self.union_find.eq(&va, &vb) {
            return Ok(self.union_find.find(&va));
        }
        if !seen.insert(if va <= vb {
            (va.clone(), vb.clone())
        } else {
            (vb.clone(), va.clone())
        }) {
            return Ok(va);
        }
        let a = self.get(&va);
        let b = self.get(&vb);
        match (&a, &b) {
            (Type::Const(TypeVar::Variable(_)), _) => (),
            (_, Type::Const(TypeVar::Variable(_))) => (),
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
                self.unify_inner(from_a, from_b, seen)?;
                self.unify_inner(to_a, to_b, seen)?;
            }
            (Type::Meta(inner_a), Type::Meta(inner_b)) => {
                self.unify_inner(inner_a, inner_b, seen)?;
            }
            (
                Type::Call {
                    left: left_a,
                    right: right_a,
                },
                Type::Call {
                    left: left_b,
                    right: right_b,
                },
            ) => {
                self.unify_inner(left_a, left_b, seen)?;
                self.unify_inner(right_a, right_b, seen)?;
            }
            (Type::Call { left, right }, _) => {
                let arrow = self.link(&Type::Arrow {
                    from: right.clone(),
                    to: vb.clone(),
                });
                self.unify_inner(left, &arrow, seen)?;
                return self.unify_inner(&va, &vb, seen);
            }
            (_, Type::Call { left, right }) => {
                let arrow = self.link(&Type::Arrow {
                    from: right.clone(),
                    to: va.clone(),
                });
                self.unify_inner(left, &arrow, seen)?;
                return self.unify_inner(&va, &vb, seen);
            }
            (Type::Tuple(type_vars_a), Type::Tuple(type_vars_b))
            | (Type::Union(type_vars_a), Type::Union(type_vars_b))
                if type_vars_a.len() == type_vars_b.len() =>
            {
                for i in 0..type_vars_a.len() {
                    self.unify_inner(&type_vars_a[i], &type_vars_b[i], seen)?;
                }
            }
            (Type::Union(closed), Type::OpenUnion { variants: open, .. })
            | (Type::OpenUnion { variants: open, .. }, Type::Union(closed)) => {
                for (index, payload) in open {
                    let Some(expected) = closed.get(*index) else {
                        return Err(TypeError::UnionIndexOutOfBounds {
                            index: *index,
                            variants: closed.len(),
                        });
                    };
                    self.unify_inner(expected, payload, seen)?;
                }
                let (open, closed) = if matches!(a, Type::OpenUnion { .. }) {
                    (&va, &vb)
                } else {
                    (&vb, &va)
                };
                return Ok(self.union_find.union(open, closed));
            }
            (
                Type::OpenUnion {
                    variants: left,
                    row,
                },
                Type::OpenUnion {
                    variants: right,
                    row: other_row,
                },
            ) => {
                let mut merged = left.clone();
                for (index, payload) in right {
                    if let Some(expected) = merged.get(index) {
                        self.unify_inner(expected, payload, seen)?;
                    } else {
                        merged.insert(*index, payload.clone());
                    }
                }
                let row = self.union_find.union(other_row, row);
                let merged = self.link(&Type::OpenUnion {
                    variants: merged,
                    row,
                });
                self.union_find.union(&va, &merged);
                return Ok(self.union_find.union(&vb, &merged));
            }
            (Type::Arrow { from, to }, Type::Union(branches))
            | (Type::Union(branches), Type::Arrow { from, to }) => {
                let (input, output) = self.union_signature(branches.clone())?;
                let from = self.normalize(from)?;
                if matches!(self.get(&from), Type::Arrow { .. }) {
                    return self.mismatched(&input, &from);
                }
                self.unify_inner(&from, &input, seen)?;
                self.unify_inner(to, &output, seen)?;
                return Ok(if matches!(a, Type::Arrow { .. }) {
                    va
                } else {
                    vb
                });
            }
            (Type::Meta(inner), Type::Tuple(elements) | Type::Union(elements))
            | (Type::Tuple(elements) | Type::Union(elements), Type::Meta(inner)) => {
                let members = elements
                    .iter()
                    .map(|element| self.type_value(element, seen))
                    .collect::<Result<_, _>>()?;
                let structure = if matches!(a, Type::Union(_)) || matches!(b, Type::Union(_)) {
                    Type::Union(members)
                } else {
                    Type::Tuple(members)
                };
                let structure = self.link(&structure);
                self.unify_inner(inner, &structure, seen)?;
                return Ok(if matches!(a, Type::Meta(_)) { vb } else { va });
            }
            (Type::Meta(inner), Type::OpenUnion { variants, row })
            | (Type::OpenUnion { variants, row }, Type::Meta(inner)) => {
                let variants = variants
                    .iter()
                    .map(|(index, payload)| Ok((*index, self.type_value(payload, seen)?)))
                    .collect::<Result<_, TypeError>>()?;
                let structure = self.link(&Type::OpenUnion {
                    variants,
                    row: row.clone(),
                });
                self.unify_inner(inner, &structure, seen)?;
                return Ok(if matches!(a, Type::Meta(_)) { vb } else { va });
            }
            (Type::Meta(inner), Type::Arrow { from, to })
            | (Type::Arrow { from, to }, Type::Meta(inner)) => {
                let from = self.type_value(from, seen)?;
                let to = self.type_value(to, seen)?;
                let structure = self.link(&Type::Arrow { from, to });
                self.unify_inner(inner, &structure, seen)?;
                return Ok(if matches!(a, Type::Meta(_)) { vb } else { va });
            }
            _ => return self.mismatched(&va, &vb),
        }
        if matches!(&a, Type::Const(TypeVar::Variable(_))) {
            Ok(self.union_find.union(&va, &vb))
        } else {
            Ok(self.union_find.union(&vb, &va))
        }
    }

    fn mismatched<T>(&mut self, expected: &TypeVar, received: &TypeVar) -> Result<T, TypeError> {
        Err(TypeError::Mismatch {
            expected: self.describe(expected, &mut HashSet::new()),
            received: self.describe(received, &mut HashSet::new()),
        })
    }

    fn describe(&mut self, typing: &TypeVar, active: &mut HashSet<TypeVar>) -> String {
        let root = self.union_find.find(typing);
        if !active.insert(root.clone()) {
            return root.to_string();
        }
        let text = match self.get(&root) {
            Type::Const(var) => var.to_string(),
            Type::Meta(inner) => format!("Type({})", self.describe(&inner, active)),
            Type::Call { left, right } => format!(
                "{}({})",
                self.describe(&left, active),
                self.describe(&right, active)
            ),
            Type::Arrow { from, to } => format!(
                "({} -> {})",
                self.describe(&from, active),
                self.describe(&to, active)
            ),
            Type::Tuple(members) => {
                let items: Vec<_> = members
                    .iter()
                    .map(|var| self.describe(var, active))
                    .collect();
                let trailing = if items.len() == 1 { "," } else { "" };
                format!("({}{trailing})", items.join(", "))
            }
            Type::Union(members) => {
                let items: Vec<_> = members
                    .iter()
                    .map(|var| self.describe(var, active))
                    .collect();
                format!("({})", items.join(" | "))
            }
            Type::OpenUnion { variants, .. } => {
                let items: Vec<_> = variants
                    .iter()
                    .map(|(index, payload)| format!("#{index} {}", self.describe(payload, active)))
                    .collect();
                format!("({} | ...)", items.join(" | "))
            }
        };
        active.remove(&root);
        text
    }
}

pub(crate) fn primitive_type(name: &str) -> Option<TypeVar> {
    match name {
        "Int" => Some(TypeVar::Int),
        "Float" => Some(TypeVar::Float),
        "Str" | "String" => Some(TypeVar::Str),
        _ => None,
    }
}

fn get_const_type(c: &Const, type_vars: &mut TypeTree) -> TypeVar {
    match c {
        Const::Int(_) => type_var!(type_vars, Int),
        Const::Float(_) => type_var!(type_vars, Float),
        Const::Str(_) => type_var!(type_vars, Str),
        Const::Tag(index) => {
            let payload = type_vars.fresh_var();
            let row = type_vars.fresh_var();
            let output = type_vars.link(&Type::OpenUnion {
                variants: BTreeMap::from([(*index, payload.clone())]),
                row,
            });
            type_vars.link(&Type::Arrow {
                from: payload,
                to: output,
            })
        }
        Const::Name(name) => {
            if let Some(primitive) = primitive_type(name) {
                let inner = type_vars.link(&Type::Const(primitive));
                type_vars.link(&Type::Meta(inner))
            } else {
                type_var!(type_vars, [t], [t])
            }
        }
    }
}

fn build(code: &Ast, type_vars: &mut TypeTree) -> Result<TypedAst, TypeError> {
    let Ast { span, value } = code;
    let span = span.clone();
    Ok(match value {
        AstKind::Const(c) => {
            if let Const::Name(name) = c
                && let Some(builtin) = Builtin::from_name(name)
            {
                TypedAst {
                    kind: TypedAstKind::Builtin(builtin),
                    typing: builtin.typing(type_vars),
                    span,
                }
            } else {
                TypedAst {
                    kind: TypedAstKind::Const(c.clone()),
                    typing: get_const_type(c, type_vars),
                    span,
                }
            }
        }
        AstKind::Call { left, right } => {
            let left = build(left, type_vars)?;
            let right = build(right, type_vars)?;
            TypedAst {
                typing: type_vars.link(&Type::Call {
                    left: left.typing.clone(),
                    right: right.typing.clone(),
                }),
                kind: TypedAstKind::Call {
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            }
        }
        AstKind::Tuple(asts) => {
            let tuple: Vec<TypedAst> = asts
                .iter()
                .map(|e| build(e, type_vars))
                .collect::<Result<_, _>>()?;
            TypedAst {
                typing: type_vars.link(&Type::Tuple(
                    tuple.iter().map(|e| e.typing.clone()).collect(),
                )),
                kind: TypedAstKind::Tuple(tuple),
                span,
            }
        }
        AstKind::Union(asts) => {
            let variants: Vec<TypedAst> = asts
                .iter()
                .map(|variant| build(variant, type_vars))
                .collect::<Result<_, _>>()?;
            TypedAst {
                typing: type_vars.link(&Type::Union(
                    variants
                        .iter()
                        .map(|variant| variant.typing.clone())
                        .collect(),
                )),
                kind: TypedAstKind::Union(variants),
                span,
            }
        }
    })
}

#[derive(Clone)]
struct NameType {
    typing: TypeVar,
    quantified: HashSet<TypeVar>,
}

type NameTypes<'ast> = HashMap<&'ast str, NameType>;

fn is_value(code: &TypedAst) -> bool {
    match &code.kind {
        TypedAstKind::Const(_) | TypedAstKind::Builtin(_) => true,
        TypedAstKind::Tuple(items) | TypedAstKind::Union(items) => items.iter().all(is_value),
        TypedAstKind::Call { left, right } => match (&left.kind, &right.kind) {
            (TypedAstKind::Builtin(Builtin::Arrow), TypedAstKind::Tuple(items)) => items.len() == 2,
            (TypedAstKind::Builtin(Builtin::Annotate), TypedAstKind::Tuple(items)) => {
                matches!(items.as_slice(), [value, _] if is_value(value))
            }
            (TypedAstKind::Const(Const::Tag(_)), _) => is_value(right),
            _ => false,
        },
    }
}

fn generalize_bindings(
    type_vars: &mut TypeTree,
    names: &NameTypes<'_>,
    bindings: &mut NameTypes<'_>,
) -> Result<(), TypeError> {
    let mut captured = HashSet::new();
    for binding in names.values() {
        let free = type_vars.free_variables(&binding.typing);
        captured.extend(
            free.into_iter()
                .filter(|var| !binding.quantified.contains(var)),
        );
    }
    for binding in bindings.values_mut() {
        binding.typing = type_vars.normalize(&binding.typing)?;
        binding.quantified = type_vars.free_variables(&binding.typing);
        binding.quantified.retain(|var| !captured.contains(var));
    }
    Ok(())
}

fn bind_names<'ast>(
    code: &'ast TypedAst,
    type_vars: &mut TypeTree,
    names: &mut NameTypes<'ast>,
    in_annotation: bool,
) -> Result<(), TypeError> {
    match &code.kind {
        TypedAstKind::Const(Const::Name(name)) => {
            if let Some(binding) = names.get(name.as_str()) {
                let typing = type_vars.instantiate(binding);
                type_vars.unify(&code.typing, &typing)?;
            }
        }
        TypedAstKind::Tuple(items) | TypedAstKind::Union(items) => {
            for item in items {
                bind_names(item, type_vars, names, in_annotation)?;
            }
        }
        TypedAstKind::Call { left, right } => {
            if !in_annotation
                && let (TypedAstKind::Builtin(builtin), TypedAstKind::Tuple(items)) =
                    (&left.kind, &right.kind)
                && let [first, second] = items.as_slice()
            {
                match builtin {
                    Builtin::Assign => {
                        bind_names(second, type_vars, names, false)?;
                        let mut bindings = HashMap::new();
                        bind_pattern_names(first, type_vars, names, &mut bindings)?;
                        if is_value(second) {
                            type_vars.normalize(&code.typing)?;
                            generalize_bindings(type_vars, names, &mut bindings)?;
                        }
                        names.extend(bindings);
                        return Ok(());
                    }
                    Builtin::Arrow => {
                        let mut bindings = HashMap::new();
                        bind_pattern_names(first, type_vars, names, &mut bindings)?;
                        let mut local = names.clone();
                        local.extend(bindings);
                        return bind_names(second, type_vars, &mut local, false);
                    }
                    Builtin::Annotate => {
                        bind_names(first, type_vars, names, false)?;
                        bind_names(second, type_vars, names, true)?;
                        if let TypedAstKind::Const(Const::Name(name)) = &first.kind
                            && name != "_"
                            && primitive_type(name).is_none()
                        {
                            names.entry(name).or_insert_with(|| NameType {
                                typing: first.typing.clone(),
                                quantified: HashSet::new(),
                            });
                        }
                        return Ok(());
                    }
                    Builtin::Multiply => {}
                }
            }
            bind_names(left, type_vars, names, in_annotation)?;
            bind_names(right, type_vars, names, in_annotation)?;
        }
        _ => {}
    }
    Ok(())
}

fn bind_pattern_names<'ast>(
    pattern: &'ast TypedAst,
    type_vars: &mut TypeTree,
    names: &mut NameTypes<'ast>,
    bindings: &mut NameTypes<'ast>,
) -> Result<(), TypeError> {
    match &pattern.kind {
        TypedAstKind::Const(Const::Name(name)) if primitive_type(name).is_none() => {
            let binding = NameType {
                typing: pattern.typing.clone(),
                quantified: HashSet::new(),
            };
            if name != "_" && bindings.insert(name, binding).is_some() {
                return Err(TypeError::DuplicateBinding {
                    name: name.clone(),
                    span: pattern.span.clone(),
                });
            }
        }
        TypedAstKind::Tuple(items) => {
            for item in items {
                bind_pattern_names(item, type_vars, names, bindings)?;
            }
        }
        TypedAstKind::Call { left, right } => {
            if let TypedAstKind::Builtin(Builtin::Annotate) = left.kind
                && let TypedAstKind::Tuple(items) = &right.kind
                && let [pattern, annotation] = items.as_slice()
            {
                bind_pattern_names(pattern, type_vars, names, bindings)?;
                return bind_names(annotation, type_vars, names, true);
            }
            return Err(TypeError::InvalidBindingPattern(pattern.span.clone()));
        }
        _ => return Err(TypeError::InvalidBindingPattern(pattern.span.clone())),
    }
    Ok(())
}

fn clean(code: &mut TypedAst, type_vars: &mut TypeTree) -> Result<(), TypeError> {
    let TypedAst { typing, kind, .. } = code;
    match kind {
        TypedAstKind::Call { left, right } => {
            clean(left, type_vars)?;
            clean(right, type_vars)?;
        }
        TypedAstKind::Const(_) | TypedAstKind::Builtin(_) => (),
        TypedAstKind::Tuple(typed_asts) | TypedAstKind::Union(typed_asts) => {
            for typed_ast in typed_asts {
                clean(typed_ast, type_vars)?;
            }
        }
    }
    *typing = type_vars.normalize(typing)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Type, TypeTree, TypeVar, check};
    use crate::error::TypeError;
    use crate::{lexer, parser};

    fn check_source(source: &str) -> Result<(), crate::error::TypeError> {
        let tokens = lexer::tokenize(source).unwrap();
        let ast = parser::parse(tokens).unwrap();
        check(&ast).map(|_| ())
    }

    #[test]
    fn tuple_annotation_matches_tuple_value() {
        let result = check_source("a: (Int, Int) = (1, 2)");
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn tuple_annotation_rejects_mismatched_element() {
        assert!(check_source("a: (Int, Int) = (1, \"two\")").is_err());
    }

    #[test]
    fn references_use_the_binding_type() {
        assert!(check_source(r#"x = "two", x * 3"#).is_err());
        assert!(check_source("id = (x -> x), id(2): Str").is_err());
        assert!(check_source("T = Int, x: T = 2, x * 3").is_ok());
    }

    #[test]
    fn union_tags_must_match_the_variant_at_their_index() {
        assert!(check_source("x: () | Int = #0 ()").is_ok());
        assert!(check_source("x: () | Int = #1 42").is_ok());
        assert!(matches!(
            check_source("x: () | Int = #2 42"),
            Err(TypeError::UnionIndexOutOfBounds {
                index: 2,
                variants: 2
            })
        ));
        for source in [
            r#"x: () | Int = #1 "wrong""#,
            "x: () | Int = #0 42",
            "x: Int | Str = #0 1, y: Str | Int = x",
        ] {
            assert!(check_source(source).is_err(), "{source}");
        }
    }

    #[test]
    fn callable_union_uses_all_inputs_and_a_common_output_type() {
        assert!(
            check_source("f: (Int | Str) -> Int = ((x: Int) -> x | (y: Str) -> 1), f (#1 \"yes\")")
                .is_ok()
        );
        for source in [
            "f: Int -> String, x: Int | Float, f x",
            "((x: Int) -> x | (y: Str) -> 0) (#1 42)",
            r#"(x -> 1 | y -> "wrong") (#0 ())"#,
            "(x -> 1 | 2) (#0 ())",
            "(x -> (x | x) x)",
        ] {
            assert!(check_source(source).is_err(), "{source}");
        }
        assert!(matches!(
            check_source("(x -> 1 | y -> 2) (#2 ())"),
            Err(TypeError::UnionIndexOutOfBounds {
                index: 2,
                variants: 2
            })
        ));
    }

    #[test]
    fn union_and_tagged_type_expressions_are_structural() {
        assert!(check_source("Shape = () | (Int, Str), x: Shape = #1 (1, \"s\")").is_ok());
        assert!(check_source("x: (#0 Int) = #0 1").is_ok());
        assert!(check_source(r#"x: (#0 Int) = #0 "wrong""#).is_err());
    }

    fn pending_call() -> (TypeTree, TypeVar, TypeVar) {
        let mut type_tree = TypeTree::new();
        let function = type_var!(type_tree, [function], [function]);
        let argument = type_var!(type_tree, Int);
        let result = type_var!(type_tree, Float);
        let call = type_var!(type_tree, [[function]] <- [[argument]]);
        let arrow = type_var!(type_tree, [[argument]] -> [[result]]);
        type_tree.unify(&function, &arrow).unwrap();

        (type_tree, call, result)
    }

    #[test]
    fn pending_call_matches_result_on_left() {
        let (mut type_tree, call, result) = pending_call();
        assert!(type_tree.unify(&call, &result).is_ok());
    }

    #[test]
    fn normalize_reduces_call_after_function_type_is_known() {
        let (mut type_tree, call, result) = pending_call();
        let normalized_call = type_tree.normalize(&call).unwrap();
        assert!(type_tree.union_find.eq(&normalized_call, &result));
    }

    #[test]
    fn pending_call_matches_result_on_right() {
        let (mut type_tree, call, result) = pending_call();
        assert!(type_tree.unify(&result, &call).is_ok());
    }

    #[test]
    fn pending_call_rejects_wrong_result_on_right() {
        let (mut type_tree, call, _) = pending_call();
        let wrong_result = type_var!(type_tree, Int);
        assert!(type_tree.unify(&wrong_result, &call).is_err());
    }

    #[test]
    fn unify_allows_recursive_type() {
        let mut type_tree = TypeTree::new();
        let variable = type_var!(type_tree, [variable], [variable]);
        let tuple = type_var!(type_tree, ([[variable]],));
        assert!(type_tree.unify(&variable, &tuple).is_ok());
    }

    fn recursive_tuple(type_tree: &mut TypeTree, leaf_type: TypeVar) -> TypeVar {
        let recursive = type_var!(type_tree, [recursive], [recursive]);
        let tuple = type_var!(type_tree, ([[recursive]], [[leaf_type]]));
        type_tree.unify(&recursive, &tuple).unwrap();
        recursive
    }

    #[test]
    fn unify_compares_equivalent_recursive_types() {
        let mut type_tree = TypeTree::new();
        let int = type_var!(type_tree, Int);
        let left = recursive_tuple(&mut type_tree, int.clone());
        let right = recursive_tuple(&mut type_tree, int);

        assert!(type_tree.unify(&left, &right).is_ok());
    }

    #[test]
    fn unify_rejects_different_recursive_types() {
        let mut type_tree = TypeTree::new();
        let int = type_var!(type_tree, Int);
        let float = type_var!(type_tree, Float);
        let left = recursive_tuple(&mut type_tree, int);
        let right = recursive_tuple(&mut type_tree, float);

        assert!(type_tree.unify(&left, &right).is_err());
    }

    #[test]
    fn unify_keeps_concrete_type_as_representative_in_either_order() {
        for concrete_on_left in [true, false] {
            let mut type_tree = TypeTree::new();
            let variable = type_var!(type_tree, [variable], [variable]);
            let int = type_var!(type_tree, Int);
            if concrete_on_left {
                type_tree.unify(&int, &variable).unwrap();
            } else {
                type_tree.unify(&variable, &int).unwrap();
            }

            assert_eq!(type_tree.union_find.find(&variable), TypeVar::Int);
        }
    }
}
