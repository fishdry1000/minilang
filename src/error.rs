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
    #[error("pattern error")]
    PatternError,
    #[error("mismatched type: received: {received:?}")]
    UnexpectType { received: ASTKind },
    #[error("name not bound: {0}")]
    NameNotBound(String),
    #[error("not callable")]
    NotCallable(AST),
    #[error("cannot call {0:?} with {1:?}")]
    InvalidApplication(TypeTree, TypeTree),
    #[error("cannot determine how to call {0:?} with {1:?}")]
    AmbiguousApplication(TypeTree, TypeTree),
    #[error("tuple has {tuple} fields but union has {union} variants")]
    ApplicationLength { tuple: usize, union: usize },
    #[error("union index {index} is outside its length {len}")]
    InvalidUnionIndex { index: usize, len: usize },
    #[error("tuple and union application selects the same types again")]
    RecursiveApplication,
    #[error("mismatched type: {0:?}, excepted: {1:?}")]
    MismatchedType(TypeTree, TypeTree),
}

#[derive(Debug, Error)]
pub enum VMError {
    #[error("no such function: {0}")]
    NoSuchFunction(Function),
    #[error("empty stack error: {0}")]
    EmptyStack(Code),
    #[error("out of bound: {0}")]
    AddressOutOfBound(Address),
}
