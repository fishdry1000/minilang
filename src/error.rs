use std::ops::Range;

use thiserror::Error;

use crate::compiler::{Code, CompilableAST, Function, Reg};

#[derive(Debug, PartialEq)]
pub struct Spanned<T> {
    pub value: T,
    pub span: Range<usize>,
}

#[derive(Debug, Error)]
pub enum LexerError {
    #[error("unexpected number: {0:?}")]
    NumError(Range<usize>),

    #[error("not ended string: {0:?}")]
    StrError(Range<usize>),
}

#[derive(Debug, Error)]
pub enum ParserError {
    #[error("not closed: {0:?}")]
    NotClosedError(Range<usize>),
    #[error("extra close: {0:?}")]
    ExtraCloseError(Range<usize>),
    #[error("nothing to separate: {0:?}")]
    NothingToSeparate(Range<usize>),
    #[error("expected a union member after '|': {0:?}")]
    MissingUnionMember(Range<usize>),
}

#[derive(Debug, Error)]
pub enum TypeError {
    #[error("mismatched type: except: {except:?}, received: {received:?}")]
    MismatchedTypeError {
        except: crate::type_checker::TypeUnfolded,
        received: crate::type_checker::TypeUnfolded,
    },
}

#[derive(Debug, Error)]
pub enum CompileError {
    #[error("pattern error")]
    PatternError,
    #[error("mismatched type: received: {received:?}")]
    UnexpectTypeError { received: crate::parser::ASTKind },
    #[error("name not bound: {0}")]
    NameNotBound(String),
    #[error("not callable")]
    NotCallable(CompilableAST),
}

#[derive(Debug, Error)]
pub enum VMError {
    #[error("no such function: {0}")]
    NoSuchFunction(Function),
    #[error("no such register: {0}")]
    NoSuchRegister(Reg),
    #[error("not a pack")]
    NotAPack,
    #[error("empty stack error: {0}")]
    EmptyStack(Code),
}
