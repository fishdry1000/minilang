use std::{fmt, ops::Range};

use crate::{
    error::RuntimeError,
    ir::{Argument, ArgumentKind, Builtin, Expr, ExprKind},
    lexer::Const,
};

#[derive(Debug, PartialEq)]
pub enum Value<'ir> {
    Const(Const),
    Tuple(Vec<Self>),
    Union(Vec<Self>),
    Builtin(Builtin),
    Function { body: &'ir Expr },
}

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (values, separator) = match self {
            Self::Const(Const::Int(value)) => return write!(f, "{value}"),
            Self::Const(Const::Float(value)) => return write!(f, "{value:?}"),
            Self::Const(Const::Str(value)) => return write!(f, "{value:?}"),
            Self::Const(Const::Name(name)) => return f.write_str(name),
            Self::Builtin(builtin) => return f.write_str(builtin.name()),
            Self::Function { .. } => return f.write_str("<function>"),
            Self::Tuple(values) => (values, ", "),
            Self::Union(values) => (values, " | "),
        };

        f.write_str("(")?;
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                f.write_str(separator)?;
            }
            write!(f, "{value}")?;
        }
        if matches!(self, Self::Tuple(values) if values.len() == 1) {
            f.write_str(",")?;
        }
        f.write_str(")")
    }
}

pub fn run(expr: &Expr) -> Result<Value<'_>, RuntimeError> {
    match &expr.value {
        ExprKind::Const(value) => Ok(Value::Const(value.clone())),
        ExprKind::Tuple(items) => items
            .iter()
            .map(run)
            .collect::<Result<_, _>>()
            .map(Value::Tuple),
        ExprKind::Union(items) => items
            .iter()
            .map(run)
            .collect::<Result<_, _>>()
            .map(Value::Union),
        ExprKind::Builtin(builtin) => Ok(Value::Builtin(*builtin)),
        ExprKind::Lambda(body) => Ok(Value::Function { body }),
        ExprKind::MulInt { left, right } => multiply(run(left)?, run(right)?, &expr.span),
        ExprKind::Call { function, argument } => call(function, argument),
    }
}

fn call<'ir>(function: &'ir Expr, argument: &'ir Argument) -> Result<Value<'ir>, RuntimeError> {
    match run(function)? {
        Value::Function { body } => {
            evaluate_argument(argument)?;
            run(body)
        }
        Value::Builtin(builtin) => call_builtin(builtin, argument),
        _ => Err(RuntimeError::NotCallable(function.span.clone())),
    }
}

fn evaluate_argument(argument: &Argument) -> Result<Value<'_>, RuntimeError> {
    match &argument.value {
        ArgumentKind::Pair(left, right) => Ok(Value::Tuple(vec![run(left)?, run(right)?])),
        ArgumentKind::Expr(expr) => run(expr),
    }
}

fn call_builtin(builtin: Builtin, argument: &Argument) -> Result<Value<'_>, RuntimeError> {
    match (builtin, &argument.value) {
        (Builtin::Assign, ArgumentKind::Pair(_, right)) => run(right),
        (Builtin::Annotate, ArgumentKind::Pair(left, _)) => run(left),
        (Builtin::Arrow, ArgumentKind::Pair(_, body)) => Ok(Value::Function { body }),
        (Builtin::Multiply, ArgumentKind::Pair(left, right)) => {
            multiply(run(left)?, run(right)?, &argument.span)
        }
        (Builtin::Multiply, ArgumentKind::Expr(expr)) => {
            if let Value::Tuple(values) = run(expr)?
                && let Ok([left, right]) = <[_; 2]>::try_from(values)
            {
                multiply(left, right, &argument.span)
            } else {
                Err(RuntimeError::ExpectedIntegers(argument.span.clone()))
            }
        }
        _ => Err(RuntimeError::ExpectedPair {
            operator: builtin.name(),
            span: argument.span.clone(),
        }),
    }
}

fn multiply<'ir>(
    left: Value<'ir>,
    right: Value<'ir>,
    span: &Range<usize>,
) -> Result<Value<'ir>, RuntimeError> {
    let (Value::Const(Const::Int(left)), Value::Const(Const::Int(right))) = (left, right) else {
        return Err(RuntimeError::ExpectedIntegers(span.clone()));
    };
    let product = left
        .checked_mul(right)
        .ok_or_else(|| RuntimeError::IntegerOverflow(span.clone()))?;
    Ok(Value::Const(Const::Int(product)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ir, lexer, parser, type_checker};

    fn lower_source(source: &str) -> Expr {
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        let typed_ast = type_checker::check(&ast, source).unwrap();
        ir::lower(&typed_ast)
    }

    #[test]
    fn evaluates_annotated_assignment_and_function_call() {
        let ir = lower_source(r#"a: (Str, Int) = ("Str", 2), (x -> 1 * 3)(2)"#);
        assert_eq!(run(&ir).unwrap().to_string(), r#"(("Str", 2), 3)"#);
    }

    #[test]
    fn names_are_independent() {
        let ir = lower_source(r#"a = 1, a = "two", a, (a -> a)(2)"#);
        assert_eq!(run(&ir).unwrap().to_string(), r#"(1, "two", a, a)"#);

        let ir = lower_source("a * 3");
        assert!(matches!(run(&ir), Err(RuntimeError::ExpectedIntegers(_))));
    }

    #[test]
    fn evaluates_function_body_on_call() {
        let ir = lower_source("x -> 9223372036854775807 * 2");
        assert!(matches!(run(&ir), Ok(Value::Function { .. })));

        let ir = lower_source("(x -> 9223372036854775807 * 2)(())");
        assert!(matches!(run(&ir), Err(RuntimeError::IntegerOverflow(_))));
    }

    #[test]
    fn lowers_direct_builtins() {
        let ir = lower_source("a = ((x -> 1 * 3): (Int -> Int))");
        let ExprKind::Lambda(body) = ir.value else {
            panic!("expected a lambda");
        };
        assert!(matches!(body.value, ExprKind::MulInt { .. }));
    }

    #[test]
    fn calls_builtins_with_computed_functions_and_arguments() {
        let ir = lower_source("*(x = (2, 3)), (x -> *)(())(2, 3), (x -> (=))(())(a, 1)");
        assert_eq!(run(&ir).unwrap().to_string(), "(6, 6, 1)");

        let ir = lower_source("(x -> (=))(())(b = (a, 1))");
        assert!(matches!(run(&ir), Err(RuntimeError::ExpectedPair { .. })));
    }

    #[test]
    fn evaluates_union_members() {
        let ir = lower_source(r#"1 * 3 | "two""#);
        assert_eq!(run(&ir).unwrap().to_string(), r#"(3 | "two")"#);
    }
}
