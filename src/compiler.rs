use std::collections::HashMap;

use crate::{
    error::TypeError,
    lexer::Const,
    parser::{AST, ASTKind},
};

enum Code {}

type ByteCode = HashMap<String, Code>;

#[derive(Debug)]
pub enum RunnableAST {
    Call { left: Box<Self>, right: Box<Self> },
    Transform { from: Pattern, to: Box<Self> },
    Const(Const),
    Tuple(Vec<Self>),
    Pattern(Pattern),
    Bind { pattern: Pattern, value: Box<Self> },
}

#[derive(Debug)]
pub enum Pattern {
    Tuple(Vec<Self>),
    Name(String),
}

pub fn compile(code: AST) -> Result<RunnableAST, TypeError> {
    build(code)
}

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
    let ASTKind::Call { left, right } = code.value else {
        return default(code);
    };

    if let ASTKind::Const(Const::Name(name)) = &left.value {
        match name.as_str() {
            "$" => return build_pattern(*right).map(RunnableAST::Pattern),
            "->" => match right.value {
                ASTKind::Tuple(vec) if vec.len() == 2 => {
                    let [from, to] = vec.try_into().unwrap();
                    return Ok(RunnableAST::Transform {
                        from: build_pattern(from)?,
                        to: Box::new(build(to)?),
                    });
                }
                _ => return Err(TypeError::PatternError),
            },
            "=" => match right.value {
                ASTKind::Tuple(vec) if vec.len() == 2 => {
                    let [left, right] = vec.try_into().unwrap();
                    return Ok(RunnableAST::Bind {
                        pattern: build_pattern(left)?,
                        value: Box::new(build(right)?),
                    });
                }
                _ => return Err(TypeError::PatternError),
            },
            _ => {}
        }
    }

    default(AST {
        value: ASTKind::Call { left, right },
        span: code.span,
    })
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
