use std::collections::{HashMap, HashSet};

use crate::{
    compiler::builtin_operation,
    error::CompileError,
    lexer::Const,
    parser::{AST, ASTKind},
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Type {
    Var(usize),
    Int,
    Float,
    String,
    Unit,
    Tuple(Vec<Type>),
    Union(Vec<Type>),
    Function(Box<FunctionType>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FunctionType {
    input: Type,
    output: Type,
    constraints: Vec<Constraint>,
    instance: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Constraint {
    Equal([Type; 2]),
    Apply { site: CallSite, types: [Type; 3] },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CallSite {
    node_id: usize,
    owner: Option<usize>,
    instance: Option<usize>,
}

impl Type {
    fn function(input: Type, output: Type, constraints: Vec<Constraint>) -> Self {
        Self::Function(Box::new(FunctionType {
            input,
            output,
            constraints,
            instance: None,
        }))
    }

    fn rewrite(&mut self, visit: &mut impl FnMut(&mut Type)) {
        match self {
            Self::Tuple(items) | Self::Union(items) => {
                for item in items {
                    item.rewrite(visit);
                }
            }
            Self::Function(function) => {
                function.input.rewrite(visit);
                function.output.rewrite(visit);
                for constraint in &mut function.constraints {
                    constraint.rewrite(visit);
                }
            }
            _ => {}
        }
        visit(self);
    }
}

impl Constraint {
    fn rewrite(&mut self, visit: &mut impl FnMut(&mut Type)) {
        let types: &mut [Type] = match self {
            Self::Equal(types) => types,
            Self::Apply { types, .. } => types,
        };
        for ty in types {
            ty.rewrite(visit);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum CallStrategy {
    Function,
    UnionTuple(Vec<CallStrategy>),
    TupleUnion(Vec<CallStrategy>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CallPlan {
    pub node_id: usize,
    pub owner: Option<usize>,
    pub instance: Option<usize>,
    pub strategy: CallStrategy,
}

#[derive(Default)]
pub(super) struct TypeAnalysis {
    pub calls: Vec<CallPlan>,
    pub patterns: HashMap<usize, BindingPattern>,
}

#[derive(Clone, Debug)]
pub(super) enum BindingPattern {
    Name(String),
    Tuple(Vec<Self>),
}

#[derive(Clone)]
struct Scheme {
    ty: Type,
    quantified: HashSet<usize>,
}

impl Scheme {
    fn plain(ty: Type) -> Self {
        Self {
            ty,
            quantified: HashSet::new(),
        }
    }
}

#[derive(Default)]
struct Inferencer {
    // A variable keeps the age of the oldest variable or capture it is part of.
    ages: Vec<usize>,
    substitution: HashMap<usize, Type>,
    environment: HashMap<String, Scheme>,
    constraints: Vec<Constraint>,
    analysis: TypeAnalysis,
    owner: Option<usize>,
}

impl Inferencer {
    fn fresh(&mut self) -> Type {
        let id = self.ages.len();
        self.ages.push(id);
        Type::Var(id)
    }

    fn resolve<'a>(&'a self, mut ty: &'a Type) -> &'a Type {
        while let Type::Var(id) = ty {
            let Some(value) = self.substitution.get(id) else {
                break;
            };
            ty = value;
        }
        ty
    }

    fn expand(&self, ty: &mut Type) {
        if let Type::Var(id) = ty
            && let Some(value) = self.substitution.get(id)
        {
            *ty = value.clone();
            ty.rewrite(&mut |ty| self.expand(ty));
        }
    }

    fn unify(&mut self, left: &Type, right: &Type) -> Result<(), CompileError> {
        match (self.resolve(left).clone(), self.resolve(right).clone()) {
            (left, right) if left == right => Ok(()),
            (Type::Var(id), Type::Var(other)) => {
                let (older, newer) = if self.ages[id] <= self.ages[other] {
                    (id, other)
                } else {
                    (other, id)
                };
                self.substitution.insert(newer, Type::Var(older));
                Ok(())
            }
            (Type::Var(id), mut ty) | (mut ty, Type::Var(id)) => {
                ty.rewrite(&mut |ty| self.expand(ty));
                let mut occurs = false;
                let age = self.ages[id];
                ty.rewrite(&mut |ty| {
                    if let Type::Var(other) = ty {
                        occurs |= id == *other;
                        self.ages[*other] = self.ages[*other].min(age);
                    }
                });
                if occurs {
                    return Err(type_error("infinite type"));
                }
                self.substitution.insert(id, ty);
                Ok(())
            }
            (Type::Tuple(left), Type::Tuple(right)) | (Type::Union(left), Type::Union(right)) => {
                if left.len() != right.len() {
                    return Err(type_error("aggregate lengths do not match"));
                }
                for (left, right) in left.iter().zip(&right) {
                    self.unify(left, right)?;
                }
                Ok(())
            }
            (Type::Function(left), Type::Function(right)) => {
                self.unify(&left.input, &right.input)?;
                self.unify(&left.output, &right.output)
            }
            (left, right) => Err(type_error(format!("cannot unify {left:?} with {right:?}"))),
        }
    }

    fn solve(&mut self, start: usize) -> Result<Vec<Constraint>, CompileError> {
        let mut pending = self.constraints.split_off(start);
        loop {
            let mut deferred = Vec::new();
            let count = pending.len();
            for constraint in pending {
                match &constraint {
                    Constraint::Equal([left, right]) => self.unify(left, right)?,
                    Constraint::Apply {
                        site,
                        types: [callee, argument, result],
                    } => {
                        if matches!(
                            (self.resolve(callee), self.resolve(argument)),
                            (Type::Var(_), _) | (Type::Tuple(_) | Type::Union(_), Type::Var(_))
                        ) {
                            deferred.push(constraint);
                            continue;
                        }
                        let (output, strategy) = self.apply(callee, argument, site.instance)?;
                        self.unify(result, &output)?;
                        self.analysis.calls.push(CallPlan {
                            node_id: site.node_id,
                            owner: site.owner,
                            instance: site.instance,
                            strategy,
                        });
                    }
                }
            }
            if deferred.len() == count {
                return Ok(deferred);
            }
            deferred.extend(self.constraints.drain(start..));
            pending = deferred;
        }
    }

    fn apply(
        &mut self,
        callee: &Type,
        argument: &Type,
        instance: Option<usize>,
    ) -> Result<(Type, CallStrategy), CompileError> {
        let callee = self.resolve(callee).clone();
        let argument = self.resolve(argument).clone();
        let (functions, arguments, union_callee) = match (callee, argument) {
            (Type::Function(function), argument) => {
                self.unify(&function.input, &argument)?;
                for mut constraint in function.constraints {
                    if let Constraint::Apply { site, .. } = &mut constraint {
                        site.instance = site.instance.or(function.instance).or(instance);
                    }
                    self.constraints.push(constraint);
                }
                return Ok((function.output, CallStrategy::Function));
            }
            (Type::Var(id), argument) => {
                // An unspecified branch still needs a result type for the output union.
                let output = self.fresh();
                self.unify(
                    &Type::Var(id),
                    &Type::function(argument, output.clone(), Vec::new()),
                )?;
                return Ok((output, CallStrategy::Function));
            }
            (Type::Union(functions), Type::Tuple(arguments)) => (functions, arguments, true),
            (Type::Tuple(functions), Type::Union(arguments)) => (functions, arguments, false),
            (callee, argument) => {
                return Err(type_error(format!(
                    "value {callee:?} cannot be called with {argument:?}"
                )));
            }
        };
        if functions.len() != arguments.len() {
            return Err(type_error(format!(
                "call dispatch requires equal lengths, got {} and {}",
                functions.len(),
                arguments.len()
            )));
        }
        let mut outputs = Vec::new();
        let mut strategies = Vec::new();
        for (callee, argument) in functions.iter().zip(&arguments) {
            let (output, strategy) = self.apply(callee, argument, instance)?;
            outputs.push(output);
            strategies.push(strategy);
        }
        let strategy = if union_callee {
            CallStrategy::UnionTuple(strategies)
        } else {
            CallStrategy::TupleUnion(strategies)
        };
        Ok((Type::Union(outputs), strategy))
    }

    fn infer(&mut self, ast: &AST) -> Result<Type, CompileError> {
        match &ast.value {
            ASTKind::Const(Const::Int(_)) => Ok(Type::Int),
            ASTKind::Const(Const::Float(_)) => Ok(Type::Float),
            ASTKind::Const(Const::Str(_)) => Ok(Type::String),
            ASTKind::Const(Const::Name(name)) => self.lookup(name, ast.node_id),
            ASTKind::Tuple(items) => Ok(Type::Tuple(
                items
                    .iter()
                    .map(|item| self.infer(item))
                    .collect::<Result<_, _>>()?,
            )),
            ASTKind::Union { value, index, len } => {
                let mut variants = (0..*len).map(|_| self.fresh()).collect::<Vec<_>>();
                variants[*index] = self.infer(value)?;
                Ok(Type::Union(variants))
            }
            ASTKind::Call { left, right } => {
                if let ASTKind::Const(Const::Name(name)) = &left.value {
                    match name.as_str() {
                        "->" | "=" => {
                            let [pattern, body] = pattern_and_value(right)?;
                            return self.infer_scope(ast.node_id, name == "->", pattern, body);
                        }
                        "$" => return Err(CompileError::PatternError),
                        _ => {}
                    }
                }
                let callee = self.infer(left)?;
                let argument = self.infer(right)?;
                let result = self.fresh();
                self.constraints.push(Constraint::Apply {
                    site: CallSite {
                        node_id: ast.node_id,
                        owner: self.owner,
                        instance: None,
                    },
                    types: [callee, argument, result.clone()],
                });
                Ok(result)
            }
        }
    }

    fn lookup(&mut self, name: &str, node_id: usize) -> Result<Type, CompileError> {
        if let Some(Scheme { mut ty, quantified }) = self.environment.get(name).cloned() {
            let mut replacements = HashMap::new();
            ty.rewrite(&mut |ty| match ty {
                Type::Var(id) if quantified.contains(id) => {
                    *ty = replacements
                        .entry(*id)
                        .or_insert_with(|| self.fresh())
                        .clone();
                }
                Type::Function(function) => function.instance = Some(node_id),
                _ => {}
            });
            return Ok(ty);
        }
        let (input, output) = match builtin_operation(name) {
            Some(crate::compiler::Code::Print) => (self.fresh(), Type::Unit),
            Some(_) => (Type::Tuple(vec![Type::Int, Type::Int]), Type::Int),
            None => return Err(CompileError::NameNotBound(name.to_owned())),
        };
        Ok(Type::function(input, output, Vec::new()))
    }

    fn infer_scope(
        &mut self,
        node_id: usize,
        lambda: bool,
        pattern: &AST,
        body: &AST,
    ) -> Result<Type, CompileError> {
        let binding = parse_pattern(pattern)?;
        self.analysis
            .patterns
            .insert(pattern.node_id, binding.clone());
        let outer = self.environment.clone();
        let first_local = self.ages.len();
        let start = self.constraints.len();

        if lambda {
            let owner = self.owner.replace(node_id);
            let input = self.bind_pattern(&binding);
            let output = self.infer(body)?;
            let constraints = self.solve(start)?;
            self.owner = owner;
            self.environment = outer;
            return Ok(Type::function(input, output, constraints));
        }

        let input = match &binding {
            BindingPattern::Name(_) => Some(self.bind_pattern(&binding)),
            BindingPattern::Tuple(_) => None,
        };
        let value = self.infer(body)?;
        self.environment = outer;
        let input = input.unwrap_or_else(|| self.bind_pattern(&binding));

        if let BindingPattern::Name(name) = binding {
            let mut signature = value.clone();
            // Recursive references share the signature without re-enqueuing their own body.
            signature.rewrite(&mut |ty| self.expand(ty));
            signature.rewrite(&mut |ty| {
                if let Type::Function(function) = ty {
                    function.constraints.clear();
                }
            });
            self.constraints.push(Constraint::Equal([input, signature]));
            let mut residual = self.solve(start)?;
            let scheme = self.generalize(value, first_local, &mut residual);
            self.environment.insert(name, scheme);
            self.constraints.extend(residual);
        } else {
            self.constraints.push(Constraint::Equal([input, value]));
        }
        Ok(Type::Unit)
    }

    fn generalize(&self, mut ty: Type, first_local: usize, residual: &mut [Constraint]) -> Scheme {
        // An eager RHS is evaluated once. Residual constraints share its variables
        // with the surrounding scope.
        let mut shared = HashSet::new();
        for constraint in residual {
            constraint.rewrite(&mut |ty| self.expand(ty));
            constraint.rewrite(&mut |ty| {
                if let Type::Var(id) = ty {
                    shared.insert(*id);
                }
            });
        }
        let mut quantified = HashSet::new();
        ty.rewrite(&mut |ty| self.expand(ty));
        ty.rewrite(&mut |ty| {
            if let Type::Var(id) = ty
                && self.ages[*id] >= first_local
                && !shared.contains(id)
            {
                quantified.insert(*id);
            }
        });
        Scheme { ty, quantified }
    }

    fn bind_pattern(&mut self, pattern: &BindingPattern) -> Type {
        match pattern {
            BindingPattern::Name(name) => {
                let ty = self.fresh();
                self.environment
                    .insert(name.clone(), Scheme::plain(ty.clone()));
                ty
            }
            BindingPattern::Tuple(items) => {
                Type::Tuple(items.iter().map(|item| self.bind_pattern(item)).collect())
            }
        }
    }
}

fn type_error(message: impl Into<String>) -> CompileError {
    CompileError::TypeError(message.into())
}

fn parse_pattern(pattern: &AST) -> Result<BindingPattern, CompileError> {
    match &pattern.value {
        ASTKind::Const(Const::Name(name)) => Ok(BindingPattern::Name(name.clone())),
        ASTKind::Tuple(items) => Ok(BindingPattern::Tuple(
            items.iter().map(parse_pattern).collect::<Result<_, _>>()?,
        )),
        _ => Err(CompileError::PatternError),
    }
}

fn pattern_and_value(argument: &AST) -> Result<[&AST; 2], CompileError> {
    match &argument.value {
        ASTKind::Tuple(items) if items.len() == 2 => Ok([&items[0], &items[1]]),
        received => Err(CompileError::UnexpectType {
            received: received.clone(),
        }),
    }
}

pub(super) fn analyze(ast: &AST) -> Result<TypeAnalysis, CompileError> {
    let mut inferencer = Inferencer::default();
    inferencer.infer(ast)?;
    if !inferencer.solve(0)?.is_empty() {
        return Err(type_error("could not resolve a callable constraint"));
    }
    Ok(inferencer.analysis)
}

#[cfg(test)]
mod tests {
    use super::{CallStrategy, analyze};
    use crate::{lexer::tokenize, parser::parse};

    fn check_source(source: &str) -> Result<(), crate::error::CompileError> {
        let ast = parse(tokenize(source).unwrap()).unwrap();
        analyze(&ast).map(|_| ())
    }

    fn run_source(source: &str) -> Result<(), Box<dyn std::error::Error>> {
        let ast = parse(tokenize(source)?)?;
        let code = crate::compiler::compile(ast)?;
        crate::vm::run(&code)?;
        Ok(())
    }

    #[test]
    fn retains_generic_call_constraints_until_use() {
        check_source("apply = (f, x) -> f x").unwrap();
        check_source("apply = (f, x) -> f x, apply((x -> x), 1)").unwrap();
    }

    #[test]
    fn checks_union_tuple_and_tuple_union_calls() {
        check_source("(| (x -> x)) (1, 2)").unwrap();
        check_source("((x -> x), (y -> y)) (| 1)").unwrap();
    }

    #[test]
    fn instantiates_generic_calls_with_both_dispatch_shapes() {
        check_source("apply = (f, x) -> f x, apply((| (n -> n)), (0, 42))").unwrap();
        check_source("apply = (f, x) -> f x, apply(((n -> 0), (n -> n)), (| 42))").unwrap();
    }

    #[test]
    fn function_constraints_resolve_per_use_site() {
        let ast = parse(
            tokenize(
                "apply = (f, x) -> f x, apply((| (n -> n)), (0, 42)), apply(((n -> 0), (n -> n)), (| 99))",
            )
            .unwrap(),
        )
        .unwrap();
        let analysis = analyze(&ast).unwrap();
        assert!(analysis.calls.iter().any(|plan| {
            plan.owner.is_some()
                && plan.instance.is_some()
                && matches!(plan.strategy, CallStrategy::UnionTuple(_))
        }));
        assert!(analysis.calls.iter().any(|plan| {
            plan.owner.is_some()
                && plan.instance.is_some()
                && matches!(plan.strategy, CallStrategy::TupleUnion(_))
        }));
    }

    #[test]
    fn generated_code_executes_both_dispatch_directions() {
        run_source("(| (n -> n)) (0, 42)").unwrap();
        run_source("((n -> 0), (n -> n)) (| 42)").unwrap();
        run_source("apply = (f, x) -> f x, apply((| (n -> n)), (0, 42))").unwrap();
        run_source("apply = (f, x) -> f x, apply(((n -> 0), (n -> n)), (| 42))").unwrap();
        run_source("(| (| (n -> n))) (0, (0, 42))").unwrap();
        run_source("((n -> 0), (| (n -> n))) (| (0, 42))").unwrap();
    }

    #[test]
    fn specializes_a_generic_function_at_each_use_site() {
        run_source(
            "apply = (f, x) -> f x, apply((| (n -> n)), (0, 42)), apply(((n -> 0), (n -> n)), (| 99))",
        )
        .unwrap();
        run_source("apply = (f, x) -> f x, id = n -> n, apply(apply, ((| id), (0, 55)))").unwrap();
        run_source(
            "factory = c -> (f, x) -> (f x, c), apply = factory(7), apply((| (n -> n)), (0, 42)), apply(((n -> 0), (n -> n)), (| 99))",
        )
        .unwrap();
    }

    #[test]
    fn recursively_dispatches_nested_callable_aggregates() {
        run_source("(| (| (n -> n))) (0, (0, 42))").unwrap();
        run_source("((n -> 0), (| (n -> n))) (| (0, 42))").unwrap();
        run_source(
            "apply = (f, x) -> f x, apply((| (| (n -> n))), (0, (0, 42))), apply(((n -> 0), (| (n -> n))), (| (0, 99)))",
        )
        .unwrap();
    }

    #[test]
    fn specializes_calls_without_losing_resolved_dispatch() {
        run_source(
            "apply = (f, x) -> (((n -> 0), (n -> n)) (| 42), f x), apply((| (n -> n)), (0, 7))",
        )
        .unwrap();
        run_source("((f, x) -> f x)((| (n -> n)), (0, 42))").unwrap();
    }

    #[test]
    fn waits_for_the_argument_shape_of_an_aggregate_call() {
        run_source("apply = x -> ((n -> 0), (n -> n)) x, apply (| 42)").unwrap();
    }

    #[test]
    fn checks_eager_bindings_even_when_the_bound_value_is_unused() {
        let error = check_source("apply = f -> (unused = f 1, 0), apply 2").unwrap_err();
        assert!(error.to_string().contains("cannot be called"));
    }

    #[test]
    fn rejects_mismatched_dispatch_lengths() {
        let error = check_source("(| 1) (1, 2, 3)").unwrap_err();
        assert!(error.to_string().contains("equal lengths"));
    }

    #[test]
    fn rejects_incompatible_function_arguments() {
        let error = check_source("+ 1").unwrap_err();
        assert!(error.to_string().contains("cannot unify"));
    }

    #[test]
    fn checks_resolvable_constraints_in_unused_function_bodies() {
        let error = check_source("bad = x -> x + \"text\"").unwrap_err();
        assert!(error.to_string().contains("cannot unify"));
    }

    #[test]
    fn binds_single_element_tuple_patterns_to_their_element_type() {
        run_source("= ((x,), (42,)), print x").unwrap();
        run_source("pair = x -> (x, x), (a, b) = pair 3, print(a + b)").unwrap();
    }

    #[test]
    fn recursive_binding_is_available_as_a_closure_capture() {
        run_source("self = x -> self x").unwrap();
    }

    #[test]
    fn recursive_capture_shares_its_function_signature() {
        let error = check_source("self = x -> self \"value\", self 7").unwrap_err();
        assert!(error.to_string().contains("cannot unify"));
    }

    #[test]
    fn returned_closure_generalizes_unrelated_variables() {
        check_source(
            "factory = value -> (x -> x), identity = factory 0, identity 42, identity (| 7)",
        )
        .unwrap();
    }

    #[test]
    fn returned_closure_keeps_captured_variables_shared() {
        let error =
            check_source("factory = value -> (x -> value + x), add = factory 1, add 2, add (| 3)")
                .unwrap_err();
        assert!(error.to_string().contains("cannot unify"));
    }
}
