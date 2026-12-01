use std::ops::Range;

use thiserror::Error;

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
    #[error("expected a nonnegative integer index after '#': {0:?}")]
    InvalidTagIndex(Range<usize>),
}

#[derive(Debug, Error)]
pub enum TypeError {
    #[error("mismatched type: expected {expected}, received {received}")]
    Mismatch { expected: String, received: String },

    #[error("invalid binding pattern at {0:?}")]
    InvalidBindingPattern(Range<usize>),

    #[error("duplicate binding for '{name}' at {span:?}")]
    DuplicateBinding { name: String, span: Range<usize> },

    #[error("union tag #{index} is outside a union with {variants} branches")]
    UnionIndexOutOfBounds { index: usize, variants: usize },

    #[error("cannot infer the type of a recursive application")]
    RecursiveApplication,
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("unbound name '{name}' at {span:?}")]
    UnboundName { name: String, span: Range<usize> },

    #[error("value does not match binding pattern at {0:?}")]
    BindingMismatch(Range<usize>),

    #[error("value is not callable at {0:?}")]
    NotCallable(Range<usize>),

    #[error("calling a union requires a tagged argument at {0:?}")]
    ExpectedUnionTag(Range<usize>),

    #[error("union tag #{index} is outside a union with {variants} branches at {span:?}")]
    UnionIndexOutOfBounds {
        index: usize,
        variants: usize,
        span: Range<usize>,
    },

    #[error("'{operator}' expects a pair at {span:?}")]
    ExpectedPair {
        operator: &'static str,
        span: Range<usize>,
    },

    #[error("'*' expects two integers at {0:?}")]
    ExpectedIntegers(Range<usize>),

    #[error("integer multiplication overflow at {0:?}")]
    IntegerOverflow(Range<usize>),
}
