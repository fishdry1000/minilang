use std::collections::HashMap;

use crate::{
    error::TypeError,
    lexer::Const,
    parser::{AST, ASTKind},
};

enum Code {}

type ByteCode = HashMap<String, Code>;

enum RunnableAST {
    Call { left: Box<Self>, right: Box<Self> },
    Transform { from: Pattern, to: Box<Self> },
    Const(Const),
    Tuple(Vec<Self>),
    Pattern(Pattern),
    Bind { pattern: Pattern, value: Box<Self> },
}

enum Pattern {
    Tuple(Vec<Self>),
    Name(String),
}

fn compile(code: AST) {}

fn build_pattern(code: AST) -> Result<Pattern, TypeError> {
    Ok(match code.value {
        ASTKind::Call { left: _, right: _ } => todo!(),
        ASTKind::Const(Const::Name(n)) => Pattern::Name(n),
        ASTKind::Tuple(t) => Pattern::Tuple(
            t.into_iter()
                .map(|t| build_pattern(t))
                .collect::<Result<_, _>>()?,
        ),
        ASTKind::Union(_) => todo!(),
        _ => return Err(TypeError::PatternError),
    })
}

fn get_builtins(
    code: AST,
    default: impl FnOnce(AST) -> Result<RunnableAST, TypeError>,
) -> Result<RunnableAST, TypeError> {
    match code {
        AST {
            value: ASTKind::Call { left, right },
            ..
        } if matches!(&left.value, ASTKind::Const(Const::Name(name)) if name == "$") => {
            build_pattern(*right).map(RunnableAST::Pattern)
        }
        code => default(code),
    }
}

fn build(code: AST) -> Result<RunnableAST, TypeError> {
    get_builtins(code, |code| {
        Ok(match code.value {
            ASTKind::Call { left, right } => RunnableAST::Call {
                left: Box::new(build(*left)?),
                right: Box::new(build(*right)?),
            },
            ASTKind::Const(c) => RunnableAST::Const(c),
            ASTKind::Tuple(asts) => RunnableAST::Tuple(
                asts.into_iter()
                    .map(|ast| build(ast))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Union(_) => todo!(),
        })
    })
}
