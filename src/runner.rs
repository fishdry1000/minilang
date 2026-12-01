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
    Tagged {
        index: usize,
        payload: Box<Self>,
    },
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
            Self::Const(Const::Tag(index)) => return write!(f, "#{index}"),
            Self::Tagged { index, payload } => return write!(f, "(#{index} {payload})"),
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
    let callable = evaluate(function, environment)?;
    match callable {
        Value::Builtin(builtin) => call_builtin(builtin, argument, environment),
        Value::Function { .. } | Value::Union(_) | Value::Const(Const::Tag(_)) => {
            let value = evaluate_argument(argument, environment)?;
            apply(callable, value, &function.span, &argument.span)
        }
        _ => Err(RuntimeError::NotCallable(function.span.clone())),
    }
}

fn apply<'ir>(
    callable: Value<'ir>,
    argument: Value<'ir>,
    function_span: &Range<usize>,
    argument_span: &Range<usize>,
) -> Result<Value<'ir>, RuntimeError> {
    match callable {
        Value::Function {
            parameter,
            body,
            mut captured,
        } => {
            bind(parameter, &argument, &mut captured)?;
            evaluate(body, &mut captured)
        }
        Value::Const(Const::Tag(index)) => Ok(Value::Tagged {
            index,
            payload: Box::new(argument),
        }),
        Value::Union(branches) => {
            let Value::Tagged { index, payload } = argument else {
                return Err(RuntimeError::ExpectedUnionTag(argument_span.clone()));
            };
            let variants = branches.len();
            let callable = branches.into_iter().nth(index).ok_or_else(|| {
                RuntimeError::UnionIndexOutOfBounds {
                    index,
                    variants,
                    span: argument_span.clone(),
                }
            })?;
            apply(callable, *payload, function_span, argument_span)
        }
        Value::Builtin(Builtin::Multiply) => multiply_tuple(argument, argument_span),
        Value::Builtin(builtin) => Err(RuntimeError::ExpectedPair {
            operator: builtin.name(),
            span: argument_span.clone(),
        }),
        _ => Err(RuntimeError::NotCallable(function_span.clone())),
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
            multiply_tuple(evaluate(expr, environment)?, &argument.span)
        }
        _ => Err(RuntimeError::ExpectedPair {
            operator: builtin.name(),
            span: argument.span.clone(),
        }),
    }
}

fn multiply_tuple<'ir>(value: Value<'ir>, span: &Range<usize>) -> Result<Value<'ir>, RuntimeError> {
    if let Value::Tuple(values) = value
        && let Ok([left, right]) = <[_; 2]>::try_from(values)
    {
        multiply(left, right, span)
    } else {
        Err(RuntimeError::ExpectedIntegers(span.clone()))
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
        let typed_ast = type_checker::check(&ast).unwrap();
        ir::lower(&typed_ast)
    }

    #[test]
    fn evaluates_annotated_assignment_and_function_call() {
        let ir = lower_source(r#"a: (Str, Int) = ("Str", 2), (x -> x * 3)(1)"#);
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

    #[test]
    fn selects_function_by_tag_and_passes_only_its_payload() {
        let ir = lower_source(r#"(x -> x * 3 | (s: Str) -> 0) (#0 4)"#);
        assert_eq!(run(&ir).unwrap().to_string(), "12");

        let ir = lower_source(
            r#"convert = ((i: Int) -> "int" | (s: String) -> s), (convert (#0 42), convert (#1 "text"))"#,
        );
        assert_eq!(
            run(&ir).unwrap().to_string(),
            r#"((<function> | <function>), ("int", "text"))"#
        );

        let ir = lower_source("(x -> 1 | y -> 2) (1 | 2)");
        assert!(matches!(run(&ir), Err(RuntimeError::ExpectedUnionTag(_))));
    }

    #[test]
    fn bool_dispatch_distinguishes_equal_payloads_and_skips_the_other_body() {
        let ir = lower_source(
            "Bool = () | (), false: Bool = #0 (), true: Bool = #1 (),
            if = (b: Bool, t: () -> T, f: () -> T) -> (_0 -> f() | _1 -> t()) b,
            if(true, () -> 1, () -> 9223372036854775807 * 2),
            if(false, () -> 9223372036854775807 * 2, () -> 0)",
        );
        assert_eq!(
            run(&ir).unwrap().to_string(),
            "((() | ()), (#0 ()), (#1 ()), <function>, 1, 0)"
        );
    }

    #[test]
    fn option_and_or_can_be_used_with_different_payload_types() {
        let ir = lower_source(
            r#"
            Option = T -> (() | T),
            empty = #0 (),
            n: Option Int = empty,
            n_str: Option Str = empty,
            or = (a: Option T, b: Option T) -> (_0 -> b | _1 -> a) a,
            or(n, #1 42), or(#1 "some", n_str)
        "#,
        );
        assert_eq!(
            run(&ir).unwrap().to_string(),
            r#"(<function>, (#0 ()), (#0 ()), (#0 ()), <function>, (#1 42), (#1 "some"))"#
        );
    }
}
