use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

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
    Function(Box<Type>, Box<Type>),
}

#[derive(Clone, Debug)]
struct CallConstraint {
    callee: Type,
    argument: Type,
    result: Type,
    span: Range<usize>,
    owner: Option<Range<usize>>,
    instance: Option<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum CallStrategy {
    Function,
    UnionTuple(Vec<CallStrategy>),
    TupleUnion(Vec<CallStrategy>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CallPlan {
    pub span: Range<usize>,
    pub owner: Option<Range<usize>>,
    pub instance: Option<Range<usize>>,
    pub strategy: CallStrategy,
}

#[derive(Default)]
pub(super) struct TypeAnalysis {
    pub calls: Vec<CallPlan>,
}

#[derive(Clone, Debug)]
struct Scheme {
    quantified: HashSet<usize>,
    ty: Type,
    calls: Vec<CallConstraint>,
}

#[derive(Default)]
struct Inferencer {
    next_var: usize,
    substitution: HashMap<usize, Type>,
    environment: HashMap<String, Scheme>,
    calls: Vec<CallConstraint>,
    call_plans: Vec<CallPlan>,
    current_lambda: Option<Range<usize>>,
}

impl Inferencer {
    fn fresh(&mut self) -> Type {
        let variable = self.next_var;
        self.next_var += 1;
        Type::Var(variable)
    }

    fn resolve(&self, ty: &Type) -> Type {
        match ty {
            Type::Var(variable) => match self.substitution.get(variable) {
                Some(ty) => self.resolve(ty),
                None => ty.clone(),
            },
            Type::Tuple(items) => {
                Type::Tuple(items.iter().map(|item| self.resolve(item)).collect())
            }
            Type::Union(items) => {
                Type::Union(items.iter().map(|item| self.resolve(item)).collect())
            }
            Type::Function(argument, result) => Type::Function(
                Box::new(self.resolve(argument)),
                Box::new(self.resolve(result)),
            ),
            ty => ty.clone(),
        }
    }

    fn unify(&mut self, left: &Type, right: &Type) -> Result<(), CompileError> {
        let left = self.resolve(left);
        let right = self.resolve(right);
        match (left, right) {
            (Type::Var(a), Type::Var(b)) if a == b => Ok(()),
            (Type::Var(variable), ty) | (ty, Type::Var(variable)) => {
                if self.occurs(variable, &ty) {
                    return Err(type_error("infinite type"));
                }
                self.substitution.insert(variable, ty);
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
            (Type::Function(left_arg, left_result), Type::Function(right_arg, right_result)) => {
                self.unify(&left_arg, &right_arg)?;
                self.unify(&left_result, &right_result)
            }
            (left, right) if left == right => Ok(()),
            (left, right) => Err(type_error(format!("cannot unify {left:?} with {right:?}"))),
        }
    }

    fn occurs(&self, variable: usize, ty: &Type) -> bool {
        match self.resolve(ty) {
            Type::Var(found) => found == variable,
            Type::Tuple(items) | Type::Union(items) => {
                items.iter().any(|item| self.occurs(variable, item))
            }
            Type::Function(argument, result) => {
                self.occurs(variable, &argument) || self.occurs(variable, &result)
            }
            _ => false,
        }
    }

    fn free_variables(&self, ty: &Type, variables: &mut HashSet<usize>) {
        match self.resolve(ty) {
            Type::Var(variable) => {
                variables.insert(variable);
            }
            Type::Tuple(items) | Type::Union(items) => {
                for item in &items {
                    self.free_variables(item, variables);
                }
            }
            Type::Function(argument, result) => {
                self.free_variables(&argument, variables);
                self.free_variables(&result, variables);
            }
            _ => {}
        }
    }

    fn environment_variables(&self) -> HashSet<usize> {
        let mut variables = HashSet::new();
        for scheme in self.environment.values() {
            self.free_variables(&scheme.ty, &mut variables);
            for call in &scheme.calls {
                self.free_variables(&call.callee, &mut variables);
                self.free_variables(&call.argument, &mut variables);
                self.free_variables(&call.result, &mut variables);
            }
            for variable in &scheme.quantified {
                variables.remove(variable);
            }
        }
        variables
    }

    fn instantiate(&mut self, scheme: &Scheme, use_span: &Range<usize>) -> Type {
        let replacements = scheme
            .quantified
            .iter()
            .map(|&variable| (variable, self.fresh()))
            .collect::<HashMap<_, _>>();
        for call in &scheme.calls {
            self.calls.push(CallConstraint {
                callee: replace_variables(&call.callee, &replacements),
                argument: replace_variables(&call.argument, &replacements),
                result: replace_variables(&call.result, &replacements),
                span: call.span.clone(),
                owner: call.owner.clone(),
                instance: Some(use_span.clone()),
            });
        }
        replace_variables(&scheme.ty, &replacements)
    }

    fn generalize(&self, ty: Type, calls: Vec<CallConstraint>) -> Scheme {
        let ty = self.resolve(&ty);
        let calls = calls
            .iter()
            .map(|call| CallConstraint {
                callee: self.resolve(&call.callee),
                argument: self.resolve(&call.argument),
                result: self.resolve(&call.result),
                span: call.span.clone(),
                owner: call.owner.clone(),
                instance: None,
            })
            .collect::<Vec<_>>();
        let mut quantified = HashSet::new();
        self.free_variables(&ty, &mut quantified);
        for call in &calls {
            self.free_variables(&call.callee, &mut quantified);
            self.free_variables(&call.argument, &mut quantified);
            self.free_variables(&call.result, &mut quantified);
        }
        for variable in self.environment_variables() {
            quantified.remove(&variable);
        }
        Scheme {
            quantified,
            ty,
            calls,
        }
    }

    fn infer(&mut self, ast: &AST) -> Result<Type, CompileError> {
        match &ast.value {
            ASTKind::Const(Const::Int(_)) => Ok(Type::Int),
            ASTKind::Const(Const::Float(_)) => Ok(Type::Float),
            ASTKind::Const(Const::Str(_)) => Ok(Type::String),
            ASTKind::Const(Const::Name(name)) => {
                if let Some(scheme) = self.environment.get(name).cloned() {
                    return Ok(self.instantiate(&scheme, &ast.span));
                }
                if builtin_operation(name).is_some() {
                    return Ok(self.builtin_type(name));
                }
                Err(CompileError::NameNotBound(name.clone()))
            }
            ASTKind::Tuple(items) => Ok(Type::Tuple(
                items
                    .iter()
                    .map(|item| self.infer(item))
                    .collect::<Result<_, _>>()?,
            )),
            ASTKind::Union { value, index, len } => {
                let value = self.infer(value)?;
                let mut variants = (0..*len).map(|_| self.fresh()).collect::<Vec<_>>();
                variants[*index] = value;
                Ok(Type::Union(variants))
            }
            ASTKind::Call { left, right } => self.infer_call(ast, left, right),
        }
    }

    fn builtin_type(&mut self, name: &str) -> Type {
        match name {
            "print" => Type::Function(Box::new(self.fresh()), Box::new(Type::Unit)),
            "+" | "-" | "*" | "/" => Type::Function(
                Box::new(Type::Tuple(vec![Type::Int, Type::Int])),
                Box::new(Type::Int),
            ),
            _ => unreachable!("builtin_operation and builtin_type must stay in sync"),
        }
    }

    fn infer_call(
        &mut self,
        ast: &AST,
        callee: &AST,
        argument: &AST,
    ) -> Result<Type, CompileError> {
        if let ASTKind::Const(Const::Name(name)) = &callee.value {
            match name.as_str() {
                "->" => return self.infer_lambda(ast, argument),
                "=" => return self.infer_binding(argument),
                "$" => return Err(CompileError::PatternError),
                _ => {}
            }
        }

        let callee = self.infer(callee)?;
        let argument = self.infer(argument)?;
        let result = self.fresh();
        self.calls.push(CallConstraint {
            callee,
            argument,
            result: result.clone(),
            span: ast.span.clone(),
            owner: self.current_lambda.clone(),
            instance: None,
        });
        Ok(result)
    }

    fn infer_lambda(&mut self, ast: &AST, argument: &AST) -> Result<Type, CompileError> {
        let [pattern, body] = pattern_and_value(argument)?;
        let outer = self.environment.clone();
        let previous_lambda = self.current_lambda.replace(ast.span.clone());
        let parameter_type = self.pattern_type(&pattern)?;
        self.bind_pattern(&pattern, &parameter_type)?;
        let result = self.infer(&body)?;
        self.environment = outer;
        self.current_lambda = previous_lambda;
        Ok(Type::Function(Box::new(parameter_type), Box::new(result)))
    }

    fn infer_binding(&mut self, argument: &AST) -> Result<Type, CompileError> {
        let [pattern, value] = pattern_and_value(argument)?;
        let names = pattern_names(pattern)?;
        let outer = self.environment.clone();
        if names.len() == 1 && matches!(pattern.value, ASTKind::Const(Const::Name(_))) {
            let placeholder = self.fresh();
            self.environment.insert(
                names[0].clone(),
                Scheme {
                    quantified: HashSet::new(),
                    ty: placeholder,
                    calls: Vec::new(),
                },
            );
        }
        let start = self.calls.len();
        let ty = self.infer(&value)?;
        self.bind_pattern(&pattern, &ty)?;
        let pending = self.calls.split_off(start);
        let bindings = self.pattern_binding_types(pattern, &ty)?;
        self.environment = outer;
        if names.len() == 1 {
            self.environment
                .insert(names[0].clone(), self.generalize(ty, pending));
        } else {
            self.calls.extend(pending);
            for (name, ty) in bindings {
                self.environment.insert(
                    name,
                    Scheme {
                        quantified: HashSet::new(),
                        ty,
                        calls: Vec::new(),
                    },
                );
            }
        }
        Ok(Type::Unit)
    }

    fn pattern_binding_types(
        &self,
        pattern: &AST,
        ty: &Type,
    ) -> Result<Vec<(String, Type)>, CompileError> {
        match &pattern.value {
            ASTKind::Const(Const::Name(name)) => Ok(vec![(name.clone(), self.resolve(ty))]),
            ASTKind::Tuple(patterns) => {
                let Type::Tuple(types) = self.resolve(ty) else {
                    return Err(type_error("tuple pattern requires a tuple value"));
                };
                if patterns.len() != types.len() {
                    return Err(type_error("tuple pattern length does not match value"));
                }
                patterns
                    .iter()
                    .zip(&types)
                    .try_fold(Vec::new(), |mut bindings, (pattern, ty)| {
                        bindings.extend(self.pattern_binding_types(pattern, ty)?);
                        Ok(bindings)
                    })
            }
            _ => Err(CompileError::PatternError),
        }
    }

    fn pattern_type(&mut self, pattern: &AST) -> Result<Type, CompileError> {
        match &pattern.value {
            ASTKind::Const(Const::Name(_)) => Ok(self.fresh()),
            ASTKind::Tuple(items) => Ok(Type::Tuple(
                items
                    .iter()
                    .map(|item| self.pattern_type(item))
                    .collect::<Result<_, _>>()?,
            )),
            _ => Err(CompileError::PatternError),
        }
    }

    fn bind_pattern(&mut self, pattern: &AST, ty: &Type) -> Result<(), CompileError> {
        match &pattern.value {
            ASTKind::Const(Const::Name(name)) => {
                self.environment.insert(
                    name.clone(),
                    Scheme {
                        quantified: HashSet::new(),
                        ty: ty.clone(),
                        calls: Vec::new(),
                    },
                );
                Ok(())
            }
            ASTKind::Tuple(items) => {
                let Type::Tuple(types) = self.resolve(ty) else {
                    return Err(type_error("tuple pattern requires a tuple value"));
                };
                if items.len() != types.len() {
                    return Err(type_error("tuple pattern length does not match value"));
                }
                for (item, ty) in items.iter().zip(&types) {
                    self.bind_pattern(item, ty)?;
                }
                Ok(())
            }
            _ => Err(CompileError::PatternError),
        }
    }

    fn solve_calls(&mut self) -> Result<(), CompileError> {
        let mut pending = std::mem::take(&mut self.calls);
        loop {
            let mut unresolved = Vec::new();
            let mut changed = false;
            for call in pending {
                match self.solve_call(&call)? {
                    CallResult::Solved(strategy) => {
                        changed = true;
                        self.call_plans.push(CallPlan {
                            span: call.span,
                            owner: call.owner,
                            instance: call.instance,
                            strategy,
                        });
                    }
                    CallResult::Deferred => unresolved.push(call),
                }
            }
            if unresolved.is_empty() {
                if self.calls.is_empty() {
                    return Ok(());
                }
                pending = std::mem::take(&mut self.calls);
                continue;
            }
            if !changed {
                return Err(type_error("could not resolve a callable constraint"));
            }
            unresolved.append(&mut self.calls);
            pending = unresolved;
        }
    }

    fn solve_call(&mut self, call: &CallConstraint) -> Result<CallResult, CompileError> {
        let callee = self.resolve(&call.callee);
        if matches!(callee, Type::Var(_)) {
            return Ok(CallResult::Deferred);
        }
        let argument = self.resolve(&call.argument);
        let (result, strategy) = self.call_result(&callee, &argument)?;
        self.unify(&call.result, &result)?;
        Ok(CallResult::Solved(strategy))
    }

    fn call_result(
        &mut self,
        callee: &Type,
        argument: &Type,
    ) -> Result<(Type, CallStrategy), CompileError> {
        match (self.resolve(callee), self.resolve(argument)) {
            (Type::Function(expected, result), argument) => {
                self.unify(&expected, &argument)?;
                Ok((self.resolve(&result), CallStrategy::Function))
            }
            (Type::Var(variable), argument) => {
                let result = self.fresh();
                self.unify(
                    &Type::Var(variable),
                    &Type::Function(Box::new(argument), Box::new(result.clone())),
                )?;
                Ok((result, CallStrategy::Function))
            }
            (Type::Union(functions), Type::Tuple(arguments))
                if functions.len() == arguments.len() =>
            {
                let mut results = Vec::with_capacity(functions.len());
                let mut strategies = Vec::with_capacity(functions.len());
                for (function, argument) in functions.iter().zip(&arguments) {
                    let (result, strategy) = self.call_result(function, argument)?;
                    results.push(result);
                    strategies.push(strategy);
                }
                Ok((Type::Union(results), CallStrategy::UnionTuple(strategies)))
            }
            (Type::Tuple(functions), Type::Union(arguments))
                if functions.len() == arguments.len() =>
            {
                let mut results = Vec::with_capacity(functions.len());
                let mut strategies = Vec::with_capacity(functions.len());
                for (function, argument) in functions.iter().zip(&arguments) {
                    let (result, strategy) = self.call_result(function, argument)?;
                    results.push(result);
                    strategies.push(strategy);
                }
                Ok((Type::Union(results), CallStrategy::TupleUnion(strategies)))
            }
            (Type::Union(functions), Type::Tuple(arguments))
            | (Type::Tuple(functions), Type::Union(arguments)) => Err(type_error(format!(
                "call dispatch requires equal lengths, got {} and {}",
                functions.len(),
                arguments.len()
            ))),
            (callee, argument) => Err(type_error(format!(
                "value {callee:?} cannot be called with {argument:?}"
            ))),
        }
    }
}

enum CallResult {
    Solved(CallStrategy),
    Deferred,
}

fn type_error(message: impl Into<String>) -> CompileError {
    CompileError::TypeError(message.into())
}

fn replace_variables(ty: &Type, replacements: &HashMap<usize, Type>) -> Type {
    match ty {
        Type::Var(variable) => replacements
            .get(variable)
            .cloned()
            .unwrap_or_else(|| ty.clone()),
        Type::Tuple(items) => Type::Tuple(
            items
                .iter()
                .map(|item| replace_variables(item, replacements))
                .collect(),
        ),
        Type::Union(items) => Type::Union(
            items
                .iter()
                .map(|item| replace_variables(item, replacements))
                .collect(),
        ),
        Type::Function(argument, result) => Type::Function(
            Box::new(replace_variables(argument, replacements)),
            Box::new(replace_variables(result, replacements)),
        ),
        ty => ty.clone(),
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

fn pattern_names(pattern: &AST) -> Result<Vec<String>, CompileError> {
    match &pattern.value {
        ASTKind::Const(Const::Name(name)) => Ok(vec![name.clone()]),
        ASTKind::Tuple(items) => items.iter().try_fold(Vec::new(), |mut names, item| {
            names.extend(pattern_names(item)?);
            Ok(names)
        }),
        _ => Err(CompileError::PatternError),
    }
}

pub(super) fn analyze(ast: &AST) -> Result<TypeAnalysis, CompileError> {
    let mut inferencer = Inferencer::default();
    inferencer.infer(ast)?;
    inferencer.solve_calls()?;
    Ok(TypeAnalysis {
        calls: inferencer.call_plans,
    })
}

#[cfg(test)]
mod tests {
    use super::analyze;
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
    fn rejects_mismatched_dispatch_lengths() {
        let error = check_source("(| 1) (1, 2, 3)").unwrap_err();
        assert!(error.to_string().contains("equal lengths"));
    }

    #[test]
    fn rejects_incompatible_function_arguments() {
        let error = check_source("+ 1").unwrap_err();
        assert!(error.to_string().contains("cannot unify"));
    }
}
