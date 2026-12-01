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
}

#[derive(Debug, Error)]
pub enum TypeError {
    #[error("mismatched type: except: {except:?}, received: {received:?}")]
    MismatchedTypeError {
        except: crate::type_checker::TypeUnfolded,
        received: crate::type_checker::TypeUnfolded,
    },

    #[error("invalid binding pattern at {0:?}")]
    InvalidBindingPattern(Range<usize>),

    #[error("duplicate binding for '{name}' at {span:?}")]
    DuplicateBinding { name: String, span: Range<usize> },
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("unbound name '{name}' at {span:?}")]
    UnboundName { name: String, span: Range<usize> },

    #[error("value does not match binding pattern at {0:?}")]
    BindingMismatch(Range<usize>),

    #[error("value is not callable at {0:?}")]
    NotCallable(Range<usize>),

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
