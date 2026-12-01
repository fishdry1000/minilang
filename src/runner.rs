use std::{collections::HashMap, fmt, ops::Range, rc::Rc};

use crate::{
    error::RuntimeError,
    ir::{Argument, ArgumentKind, Builtin, Expr, ExprKind},
    lexer::Const,
};

type Environment<'ir> = Rc<HashMap<&'ir str, Value<'ir>>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Value<'ir> {
    Const(Const),
    Tuple(Vec<Self>),
    Union(Vec<Self>),
    Builtin(Builtin),
    Function {
        parameter: &'ir Expr,
        body: &'ir Expr,
        captured: Environment<'ir>,
    },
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
    evaluate(expr, &mut Environment::default())
}

fn evaluate<'ir>(
    expr: &'ir Expr,
    environment: &mut Environment<'ir>,
) -> Result<Value<'ir>, RuntimeError> {
    match &expr.value {
        ExprKind::Const(value) => Ok(Value::Const(value.clone())),
        ExprKind::Name(name) => {
            environment
                .get(name.as_str())
                .cloned()
                .ok_or_else(|| RuntimeError::UnboundName {
                    name: name.clone(),
                    span: expr.span.clone(),
                })
        }
        ExprKind::Tuple(items) => items
            .iter()
            .map(|item| evaluate(item, environment))
            .collect::<Result<_, _>>()
            .map(Value::Tuple),
        ExprKind::Union(items) => items
            .iter()
            .map(|item| evaluate(item, environment))
            .collect::<Result<_, _>>()
            .map(Value::Union),
        ExprKind::Builtin(builtin) => Ok(Value::Builtin(*builtin)),
        ExprKind::Assign { pattern, value } => assign(pattern, value, environment),
        ExprKind::Lambda { parameter, body } => Ok(Value::Function {
            parameter,
            body,
            captured: Rc::clone(environment),
        }),
        ExprKind::MulInt { left, right } => multiply(
            evaluate(left, environment)?,
            evaluate(right, environment)?,
            &expr.span,
        ),
        ExprKind::Call { function, argument } => call(function, argument, environment),
    }
}

fn assign<'ir>(
    pattern: &'ir Expr,
    value: &'ir Expr,
    environment: &mut Environment<'ir>,
) -> Result<Value<'ir>, RuntimeError> {
    let value = evaluate(value, environment)?;
    bind(pattern, &value, environment)?;
    Ok(value)
}

fn bind<'ir>(
    pattern: &'ir Expr,
    value: &Value<'ir>,
    environment: &mut Environment<'ir>,
) -> Result<(), RuntimeError> {
    match (&pattern.value, value) {
        (ExprKind::Name(name), _) if name == "_" => {}
        (ExprKind::Name(name), _) => {
            Rc::make_mut(environment).insert(name, value.clone());
        }
        (ExprKind::Tuple(patterns), Value::Tuple(values)) if patterns.len() == values.len() => {
            for (pattern, value) in patterns.iter().zip(values) {
                bind(pattern, value, environment)?;
            }
        }
        _ => return Err(RuntimeError::BindingMismatch(pattern.span.clone())),
    }
    Ok(())
}

fn call<'ir>(
    function: &'ir Expr,
    argument: &'ir Argument,
    environment: &mut Environment<'ir>,
) -> Result<Value<'ir>, RuntimeError> {
    match evaluate(function, environment)? {
        Value::Function {
            parameter,
            body,
            mut captured,
        } => {
            let argument = evaluate_argument(argument, environment)?;
            bind(parameter, &argument, &mut captured)?;
            evaluate(body, &mut captured)
        }
        Value::Builtin(builtin) => call_builtin(builtin, argument, environment),
        _ => Err(RuntimeError::NotCallable(function.span.clone())),
    }
}

fn evaluate_argument<'ir>(
    argument: &'ir Argument,
    environment: &mut Environment<'ir>,
) -> Result<Value<'ir>, RuntimeError> {
    match &argument.value {
        ArgumentKind::Pair(left, right) => Ok(Value::Tuple(vec![
            evaluate(left, environment)?,
            evaluate(right, environment)?,
        ])),
        ArgumentKind::Expr(expr) => evaluate(expr, environment),
    }
}

fn call_builtin<'ir>(
    builtin: Builtin,
    argument: &'ir Argument,
    environment: &mut Environment<'ir>,
) -> Result<Value<'ir>, RuntimeError> {
    match (builtin, &argument.value) {
        (Builtin::Assign, ArgumentKind::Pair(pattern, value)) => {
            assign(pattern, value, environment)
        }
        (Builtin::Annotate, ArgumentKind::Pair(left, _)) => evaluate(left, environment),
        (Builtin::Arrow, ArgumentKind::Pair(parameter, body)) => Ok(Value::Function {
            parameter,
            body,
            captured: Rc::clone(environment),
        }),
        (Builtin::Multiply, ArgumentKind::Pair(left, right)) => multiply(
            evaluate(left, environment)?,
            evaluate(right, environment)?,
            &argument.span,
        ),
        (Builtin::Multiply, ArgumentKind::Expr(expr)) => {
            if let Value::Tuple(values) = evaluate(expr, environment)?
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
        let ir = lower_source(include_str!("../examples/add.mini"));
        assert_eq!(run(&ir).unwrap().to_string(), r#"(("Str", 2), 3)"#);
    }

    #[test]
    fn assignment_and_parameters_bind_names() {
        let ir = lower_source(r#"a = 1, a = "two", a, (a -> a)(2)"#);
        assert_eq!(run(&ir).unwrap().to_string(), r#"(1, "two", "two", 2)"#);

        let ir = lower_source("a * 3");
        assert!(matches!(run(&ir), Err(RuntimeError::UnboundName { name, .. }) if name == "a"));
    }

    #[test]
    fn closures_capture_the_definition_scope() {
        let ir = lower_source(r#"a = 2, f = (x -> a * x), a = "outer", f(3), a"#);
        assert_eq!(
            run(&ir).unwrap().to_string(),
            r#"(2, <function>, "outer", 6, "outer")"#
        );

        let ir = lower_source("f = ((x -> y -> x * y)(2)), f(3)");
        assert_eq!(run(&ir).unwrap().to_string(), "(<function>, 6)");
    }

    #[test]
    fn destructures_bindings_and_parameters() {
        let ir = lower_source("(x: Int, (y, _)) = (2, (3, 4)), ((a, b) -> a * b)(x, y)");
        assert_eq!(run(&ir).unwrap().to_string(), "((2, (3, 4)), 6)");
    }

    #[test]
    fn function_locals_do_not_leak() {
        let ir = lower_source("(() -> (local = 1))(), local");
        assert!(matches!(run(&ir), Err(RuntimeError::UnboundName { name, .. }) if name == "local"));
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
        let ExprKind::Assign { value, .. } = ir.value else {
            panic!("expected an assignment");
        };
        let ExprKind::Lambda { body, .. } = value.value else {
            panic!("expected a lambda");
        };
        assert!(matches!(body.value, ExprKind::MulInt { .. }));
    }

    #[test]
    fn calls_builtins_with_computed_functions_and_arguments() {
        let ir = lower_source("*(x = (2, 3)), (x -> *)(())(2, 3), (x -> (=))(())(a, 1), a");
        assert_eq!(run(&ir).unwrap().to_string(), "(6, 6, 1, 1)");

        let ir = lower_source("(x -> (=))(())(b = (a, 1))");
        assert!(matches!(run(&ir), Err(RuntimeError::ExpectedPair { .. })));
    }

    #[test]
    fn evaluates_union_members() {
        let ir = lower_source(r#"1 * 3 | "two""#);
        assert_eq!(run(&ir).unwrap().to_string(), r#"(3 | "two")"#);
    }
}
