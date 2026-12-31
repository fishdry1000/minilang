use std::ops::Range;

use thiserror::Error;

use crate::{
    compiler::{Address, Code, Function, lowering::TypeTree},
    parser::{AST, ASTKind},
};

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
    NotClosed(Range<usize>),
    #[error("extra close: {0:?}")]
    ExtraClose(Range<usize>),
    #[error("expected a tuple member: {0:?}")]
    MissingTupleMember(Range<usize>),
    #[error("expected a union member: {0:?}")]
    MissingUnionMember(Range<usize>),
    #[error("unexpected extra union member: {0:?}")]
    ExtraUnionMember(Range<usize>),
}

#[derive(Debug, Error)]
pub enum CompileError {
    #[error("expected an IO action at program entry or after an IO step (use pure for a value)")]
    ExpectedIo,
    #[error("cannot resolve call outside a function signature")]
    UnresolvedCall,
    #[error("call constraint resolution limit exceeded")]
    CallResolutionLimit,
    #[error("pattern error")]
    PatternError,
    #[error("mismatched type: received: {received:?}")]
    UnexpectType { received: ASTKind },
    #[error("name not bound: {0}")]
    NameNotBound(String),
    #[error("not callable")]
    NotCallable(AST),
    #[error("mismatched type: {0:?}, excepted: {1:?}")]
    MismatchedType(TypeTree, TypeTree),
}

#[derive(Debug, Error)]
pub enum VMError {
    #[error("invalid IO action")]
    InvalidIo,
    #[error("cyclic demand while evaluating a lazy value")]
    CyclicDemand,
    #[error("read expected an integer, reached end of input")]
    EndOfInput,
    #[error("read expected an integer: {0}")]
    InvalidInput(#[from] std::num::ParseIntError),
    #[error("I/O failed: {0}")]
    Input(#[from] std::io::Error),
    #[error("division by zero")]
    DivisionByZero,
    #[error("no such function: {0}")]
    NoSuchFunction(Function),
    #[error("empty stack error: {0}")]
    EmptyStack(Code),
    #[error("out of bound: {0}")]
    AddressOutOfBound(Address),
}
