use std::ops::Range;

pub use crate::type_checker::Builtin;
use crate::{
    error::Spanned,
    lexer::Const,
    type_checker::{TypedAST, TypedASTKind},
};

pub type Expr = Spanned<ExprKind>;
pub type Argument = Spanned<ArgumentKind>;

#[derive(Debug, PartialEq)]
pub enum ExprKind {
    Const(Const),
    Tuple(Vec<Expr>),
    Union(Vec<Expr>),
    Builtin(Builtin),
    Lambda(Box<Expr>),
    MulInt {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        function: Box<Expr>,
        argument: Box<Argument>,
    },
}

#[derive(Debug, PartialEq)]
pub enum ArgumentKind {
    // The special forms require a pair in the source, even when called indirectly.
    Pair(Expr, Expr),
    Expr(Expr),
}

pub fn lower(ast: &TypedAST) -> Expr {
    let value = match &ast.kind {
        TypedASTKind::Const(value) => ExprKind::Const(value.clone()),
        TypedASTKind::Builtin(builtin) => ExprKind::Builtin(*builtin),
        TypedASTKind::Tuple(items) => ExprKind::Tuple(items.iter().map(lower).collect()),
        TypedASTKind::Union(items) => ExprKind::Union(items.iter().map(lower).collect()),
        TypedASTKind::Call { left, right } => return lower_call(left, right, ast.span.clone()),
    };
    Expr {
        value,
        span: ast.span.clone(),
    }
}

fn lower_call(function: &TypedAST, argument: &TypedAST, span: Range<usize>) -> Expr {
    let value = if let TypedASTKind::Tuple(items) = &argument.kind
        && let [left, right] = items.as_slice()
    {
        if let TypedASTKind::Builtin(builtin) = function.kind {
            return match builtin {
                Builtin::Assign => lower(right),
                Builtin::Annotate => lower(left),
                Builtin::Arrow => Expr {
                    value: ExprKind::Lambda(Box::new(lower(right))),
                    span,
                },
                Builtin::Multiply => Expr {
                    value: ExprKind::MulInt {
                        left: Box::new(lower(left)),
                        right: Box::new(lower(right)),
                    },
                    span: argument.span.clone(),
                },
            };
        }
        ArgumentKind::Pair(lower(left), lower(right))
    } else {
        ArgumentKind::Expr(lower(argument))
    };

    Expr {
        value: ExprKind::Call {
            function: Box::new(lower(function)),
            argument: Box::new(Argument {
                value,
                span: argument.span.clone(),
            }),
        },
        span,
    }
}
