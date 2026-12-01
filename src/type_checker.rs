use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
    ops::Range,
    sync::atomic::AtomicUsize,
};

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
        $type_vars.link(&Type::Type(t.clone()))
    }};
    ($type_vars:expr, $t:ident) => {{ $type_vars.link(&Type::Const(TypeVar::$t)) }};
}

#[derive(Debug)]
pub struct TypedAST {
    typing: TypeVar,
    pub(crate) kind: TypedASTKind,
    pub(crate) span: Range<usize>,
}

#[derive(Debug)]
pub enum TypedASTKind {
    Call {
        left: Box<TypedAST>,
        right: Box<TypedAST>,
    },
    Const(Const),
    Builtin(Builtin),
    Tuple(Vec<TypedAST>),
    Union(Vec<TypedAST>),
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
        if !reached.insert(v.clone()) {
            return Self::Const(v.clone());
        }
        match &type_vars.get(&v) {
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

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
    bind_names(&tree, &mut ts, &mut HashMap::new(), false)?;
    clean(&mut tree, &mut ts, content)?;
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

    fn link(&mut self, new: &Type) -> TypeVar {
        let normalized = self.normalize_node(new);
        self.type_vars
            .find(&normalized)
            .cloned()
            .unwrap_or_else(|| self.new_binding(&normalized))
    }

    fn new_binding(&mut self, t: &Type) -> TypeVar {
        let v = match t {
            Type::Const(type_var) => type_var.clone(),
            _ => TypeVar::new_type_var(),
        };
        self.type_vars.bind(v.clone(), t.clone());
        v
    }

    fn get(&mut self, v: &TypeVar) -> Type {
        let head = self.union_find.find(v);
        self.type_vars.get(&head).expect("not found").clone()
    }

    fn normalize_node(&mut self, t: &Type) -> Type {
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

    fn normalize(&mut self, variable: &TypeVar) -> Result<TypeVar, TypeError> {
        self.normalize_inner(variable, &mut HashSet::new())
    }

    fn normalize_inner(
        &mut self,
        variable: &TypeVar,
        active: &mut HashSet<TypeVar>,
    ) -> Result<TypeVar, TypeError> {
        let root = self.union_find.find(variable);
        if !active.insert(root.clone()) {
            return Ok(root);
        }
        let ty = self.get(&root);
        let normalized = match ty {
            Type::Const(_) => root.clone(),
            Type::Arrow { from, to } => {
                let from = self.normalize_inner(&from, active)?;
                let to = self.normalize_inner(&to, active)?;
                self.link(&Type::Arrow { from, to })
            }
            Type::Tuple(elements) => {
                let elements = elements
                    .iter()
                    .map(|element| self.normalize_inner(element, active))
                    .collect::<Result<Vec<_>, _>>()?;
                self.link(&Type::Tuple(elements))
            }
            Type::Union(elements) => {
                let elements = elements
                    .iter()
                    .map(|element| self.normalize_inner(element, active))
                    .collect::<Result<Vec<_>, _>>()?;
                self.link(&Type::Union(elements))
            }
            Type::Call { left, right } => {
                let left = self.normalize_inner(&left, active)?;
                let right = self.normalize_inner(&right, active)?;
                match self.get(&left) {
                    Type::Arrow { from, to } => {
                        self.unify(&from, &right)?;
                        self.normalize_inner(&to, active)?
                    }
                    _ => self.link(&Type::Call { left, right }),
                }
            }
            Type::Type(inner) => {
                let inner = self.normalize_inner(&inner, active)?;
                match self.get(&inner) {
                    Type::Arrow { from, to } => {
                        let from = self.link(&Type::Type(from));
                        let to = self.link(&Type::Type(to));
                        self.link(&Type::Arrow { from, to })
                    }
                    Type::Call { left, right } => {
                        let left = self.link(&Type::Type(left));
                        let right = self.link(&Type::Type(right));
                        let call = self.link(&Type::Call { left, right });
                        self.normalize_inner(&call, active)?
                    }
                    Type::Tuple(elements) => {
                        let elements = elements
                            .into_iter()
                            .map(|element| self.link(&Type::Type(element)))
                            .collect();
                        self.link(&Type::Tuple(elements))
                    }
                    _ => self.link(&Type::Type(inner)),
                }
            }
        };
        active.remove(&root);
        Ok(normalized)
    }

    fn unify(&mut self, va: &TypeVar, vb: &TypeVar) -> Result<TypeVar, TypeError> {
        self.unify_inner(va, vb, &mut HashSet::new())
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
            (Type::Const(TypeVar::TypeVar(_)), _) => (),
            (_, Type::Const(TypeVar::TypeVar(_))) => (),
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
            (Type::Type(inner_a), Type::Type(inner_b)) => {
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
            (Type::Type(inner), Type::Tuple(elements))
            | (Type::Tuple(elements), Type::Type(inner)) => {
                let elements = elements.clone();
                let unwrapped = elements
                    .iter()
                    .map(|element| match self.get(element) {
                        Type::Type(inner) => inner,
                        _ => element.clone(),
                    })
                    .collect();
                let tuple = self.link(&Type::Tuple(unwrapped));
                self.unify_inner(inner, &tuple, seen)?;
            }
            _ => return self.mismatched(&va, &vb),
        }
        let v = if matches!(&a, Type::Const(TypeVar::TypeVar(_))) {
            self.union_find.union(&va, &vb)
        } else {
            self.union_find.union(&vb, &va)
        };
        // println!("{va:?}, {vb:?} -> {v:?}");
        let t = self.get(&v);
        self.type_vars.rm(&va);
        self.type_vars.rm(&vb);
        self.type_vars.bind(v.clone(), t);
        Ok(v)
    }

    fn mismatched<T>(&mut self, va: &TypeVar, vb: &TypeVar) -> Result<T, TypeError> {
        Err(TypeError::MismatchedTypeError {
            except: TypeUnfolded::from(va, self),
            received: TypeUnfolded::from(vb, self),
        })
    }
}

pub(crate) fn primitive_type(name: &str) -> Option<TypeVar> {
    match name {
        "Int" => Some(TypeVar::Int),
        "Str" => Some(TypeVar::Str),
        _ => None,
    }
}

fn get_const_type(c: &Const, type_vars: &mut TypeTree) -> TypeVar {
    match c {
        Const::Int(_) => type_var!(type_vars, Int),
        Const::Float(_) => type_var!(type_vars, Float),
        Const::Str(_) => type_var!(type_vars, Str),
        Const::Name(name) => {
            if let Some(primitive) = primitive_type(name) {
                let inner = type_vars.link(&Type::Const(primitive));
                type_vars.link(&Type::Type(inner))
            } else {
                type_var!(type_vars, [t], [t])
            }
        }
    }
}

fn build(code: &AST, type_vars: &mut TypeTree) -> Result<TypedAST, TypeError> {
    let AST { span, value } = code;
    let span = span.clone();
    Ok(match value {
        ASTKind::Const(c) => {
            if let Const::Name(name) = c
                && let Some(builtin) = Builtin::from_name(name)
            {
                TypedAST {
                    kind: TypedASTKind::Builtin(builtin),
                    typing: builtin.typing(type_vars),
                    span,
                }
            } else {
                TypedAST {
                    kind: TypedASTKind::Const(c.clone()),
                    typing: get_const_type(c, type_vars),
                    span,
                }
            }
        }
        ASTKind::Call { left, right } => {
            let left = build(left, type_vars)?;
            let right = build(right, type_vars)?;
            TypedAST {
                typing: type_vars.link(&Type::Call {
                    left: left.typing.clone(),
                    right: right.typing.clone(),
                }),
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
                )),
                kind: TypedASTKind::Tuple(tuple),
                span,
            }
        }
        ASTKind::Union(asts) => {
            let variants: Vec<TypedAST> = asts
                .iter()
                .map(|variant| build(variant, type_vars))
                .collect::<Result<_, _>>()?;
            TypedAST {
                typing: type_vars.link(&Type::Union(
                    variants
                        .iter()
                        .map(|variant| variant.typing.clone())
                        .collect(),
                )),
                kind: TypedASTKind::Union(variants),
                span,
            }
        }
    })
}

type NameTypes<'ast> = HashMap<&'ast str, &'ast TypeVar>;

fn bind_names<'ast>(
    code: &'ast TypedAST,
    type_vars: &mut TypeTree,
    names: &mut NameTypes<'ast>,
    in_annotation: bool,
) -> Result<(), TypeError> {
    match &code.kind {
        TypedASTKind::Const(Const::Name(name)) => {
            if let Some(typing) = names.get(name.as_str()) {
                type_vars.unify(&code.typing, typing)?;
            }
        }
        TypedASTKind::Tuple(items) | TypedASTKind::Union(items) => {
            for item in items {
                bind_names(item, type_vars, names, in_annotation)?;
            }
        }
        TypedASTKind::Call { left, right } => {
            if !in_annotation
                && let (TypedASTKind::Builtin(builtin), TypedASTKind::Tuple(items)) =
                    (&left.kind, &right.kind)
                && let [first, second] = items.as_slice()
            {
                match builtin {
                    Builtin::Assign => {
                        bind_names(second, type_vars, names, false)?;
                        let mut bindings = HashMap::new();
                        bind_pattern_names(first, type_vars, names, &mut bindings)?;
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
                        return bind_names(second, type_vars, names, true);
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
    pattern: &'ast TypedAST,
    type_vars: &mut TypeTree,
    names: &mut NameTypes<'ast>,
    bindings: &mut NameTypes<'ast>,
) -> Result<(), TypeError> {
    match &pattern.kind {
        TypedASTKind::Const(Const::Name(name)) if primitive_type(name).is_none() => {
            if name != "_" && bindings.insert(name, &pattern.typing).is_some() {
                return Err(TypeError::DuplicateBinding {
                    name: name.clone(),
                    span: pattern.span.clone(),
                });
            }
        }
        TypedASTKind::Tuple(items) => {
            for item in items {
                bind_pattern_names(item, type_vars, names, bindings)?;
            }
        }
        TypedASTKind::Call { left, right } => {
            if let TypedASTKind::Builtin(Builtin::Annotate) = left.kind
                && let TypedASTKind::Tuple(items) = &right.kind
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

fn clean(code: &mut TypedAST, type_vars: &mut TypeTree, content: &str) -> Result<(), TypeError> {
    let TypedAST {
        typing,
        kind,
        span: _span,
    } = code;
    match kind {
        TypedASTKind::Call { left, right } => {
            clean(left, type_vars, content)?;
            clean(right, type_vars, content)?;
        }
        TypedASTKind::Const(_) | TypedASTKind::Builtin(_) => (),
        TypedASTKind::Tuple(typed_asts) | TypedASTKind::Union(typed_asts) => {
            for typed_ast in typed_asts {
                clean(typed_ast, type_vars, content)?;
            }
        }
    }
    *typing = type_vars.normalize(typing)?;
    let x = &content[_span.start.._span.end];
    let u = TypeUnfolded::from(typing, type_vars);
    println!("{x}: {u:?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Type, TypeTree, TypeVar, check};
    use crate::{lexer, parser};

    fn check_source(source: &str) -> Result<(), crate::error::TypeError> {
        let tokens = lexer::tokenize(source).unwrap();
        let ast = parser::parse(tokens).unwrap();
        check(&ast, source).map(|_| ())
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
