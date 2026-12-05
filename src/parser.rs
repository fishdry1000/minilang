use std::ops::Range;

use crate::{
    error::{ParserError, Spanned},
    lexer::{Const, Token, TokenKind},
};

#[derive(Debug, PartialEq)]
pub enum ASTKind {
    Call { left: Box<AST>, right: Box<AST> },
    Const(Const),
    Tuple(Vec<AST>),
    Union(Vec<AST>),
}

pub type AST = Spanned<ASTKind>;

#[derive(Clone, Copy)]
struct Sugar {
    combine: Combine,
    priority: usize,
}

#[derive(Clone, Copy)]
enum Combine {
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Separator {
    Comma,
    Pipe,
}

fn sugar(name: &str) -> Option<Sugar> {
    Some(match name {
        "=" => Sugar {
            combine: Combine::Right,
            priority: 0,
        },
        ":" => Sugar {
            combine: Combine::Right,
            priority: 1,
        },
        "->" => Sugar {
            combine: Combine::Right,
            priority: 2,
        },
        "||" => Sugar {
            combine: Combine::Left,
            priority: 3,
        },
        "&&" => Sugar {
            combine: Combine::Left,
            priority: 4,
        },
        "==" | "!=" | "<" | "<=" | ">" | ">=" => Sugar {
            combine: Combine::Left,
            priority: 5,
        },
        "&" => Sugar {
            combine: Combine::Left,
            priority: 6,
        },
        "+" | "-" => Sugar {
            combine: Combine::Left,
            priority: 7,
        },
        "*" | "/" | "%" => Sugar {
            combine: Combine::Left,
            priority: 8,
        },
        "^" => Sugar {
            combine: Combine::Right,
            priority: 9,
        },
        _ => return None,
    })
}

pub fn parse(code: Vec<Token>) -> Result<AST, ParserError> {
    Parser {
        tokens: code,
        position: 0,
    }
    .parse_sequence(None)
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn peek_next(&self) -> Option<&Token> {
        self.tokens.get(self.position + 1)
    }

    fn starts_atom(&self) -> bool {
        matches!(
            self.peek().map(|token| &token.value),
            Some(TokenKind::Const(_) | TokenKind::Open)
        )
    }

    fn parse_sequence(&mut self, open: Option<Range<usize>>) -> Result<AST, ParserError> {
        let mut node = self.parse_separated(Separator::Comma)?.unwrap_or(AST {
            value: ASTKind::Tuple(Vec::new()),
            span: 0..0,
        });

        let close = self.peek();
        debug_assert!(close.is_none_or(|token| token.value == TokenKind::Close));
        match (open, close) {
            (Some(open), Some(close)) => {
                node.span = open.start..close.span.end;
                self.position += 1;
            }
            (Some(open), None) => return Err(ParserError::NotClosedError(open)),
            (None, Some(close)) => return Err(ParserError::ExtraCloseError(close.span.clone())),
            (None, None) => {}
        }
        Ok(node)
    }

    fn parse_separated(&mut self, separator: Separator) -> Result<Option<AST>, ParserError> {
        let (delimiter, build, parse_item): (_, fn(Vec<AST>) -> ASTKind, fn(&mut Self) -> _) =
            match separator {
                Separator::Comma => (TokenKind::Comma, ASTKind::Tuple, |parser| {
                    parser.parse_separated(Separator::Pipe)
                }),
                Separator::Pipe => (TokenKind::Pipe, ASTKind::Union, Self::parse_optional_expr),
            };
        let mut current = parse_item(self)?;
        let mut items = Vec::new();
        let mut span = None;

        while let Some(token) = self.peek().filter(|token| token.value == delimiter) {
            let delimiter_span = token.span.clone();
            let Some(left) = current.take() else {
                return Err(ParserError::NothingToSeparate(delimiter_span));
            };
            self.position += 1;
            let right = parse_item(self)?;

            if separator == Separator::Pipe
                && right.is_none()
                && self.peek().is_some_and(|token| token.value == delimiter)
            {
                return Err(ParserError::MissingUnionMember(delimiter_span));
            }

            let is_first_item = span.is_none();
            span.get_or_insert_with(|| left.span.clone()).end = right
                .as_ref()
                .map_or(delimiter_span.end, |node| node.span.end);
            match left {
                AST {
                    value: ASTKind::Union(variants),
                    ..
                } if separator == Separator::Pipe && is_first_item => items = variants,
                _ => items.push(left),
            }
            current = right;
        }

        let Some(span) = span else {
            return Ok(current);
        };
        items.extend(current);
        Ok(Some(AST {
            value: build(items),
            span,
        }))
    }

    fn parse_optional_expr(&mut self) -> Result<Option<AST>, ParserError> {
        if self.starts_atom() {
            Ok(Some(self.parse_expr(0)?))
        } else {
            Ok(None)
        }
    }

    fn parse_expr(&mut self, min_precedence: usize) -> Result<AST, ParserError> {
        let mut left = self.parse_atom()?;

        loop {
            if let Some(Sugar { combine, priority }) = self.peek_infix() {
                if priority < min_precedence {
                    break;
                }

                let operator = self.parse_atom()?;
                let right_precedence = match combine {
                    Combine::Left => priority + 1,
                    Combine::Right => priority,
                };
                let right = self.parse_expr(right_precedence)?;
                let span = left.span.start..right.span.end;
                left = {
                    let right = AST {
                        value: ASTKind::Tuple(vec![left, right]),
                        span: span.clone(),
                    };
                    AST {
                        value: ASTKind::Call {
                            left: Box::new(operator),
                            right: Box::new(right),
                        },
                        span,
                    }
                };
            } else if self.starts_atom() {
                let right = self.parse_atom()?;
                let span = left.span.start..right.span.end;
                left = AST {
                    value: ASTKind::Call {
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    span,
                };
            } else {
                break;
            }
        }

        Ok(left)
    }

    fn peek_infix(&self) -> Option<Sugar> {
        let Token {
            value: TokenKind::Const(Const::Name(name)),
            ..
        } = self.peek()?
        else {
            return None;
        };
        let Sugar { combine, priority } = sugar(name)?;
        if !matches!(
            self.peek_next().map(|token| &token.value),
            Some(TokenKind::Const(_) | TokenKind::Open)
        ) {
            return None;
        }

        Some(Sugar { combine, priority })
    }

    fn parse_atom(&mut self) -> Result<AST, ParserError> {
        let token = self.peek().expect("atom at current position");
        match &token.value {
            TokenKind::Const(value) => {
                let atom = AST {
                    value: ASTKind::Const(value.clone()),
                    span: token.span.clone(),
                };
                self.position += 1;
                Ok(atom)
            }
            TokenKind::Open => {
                let open = token.span.clone();
                self.position += 1;
                self.parse_sequence(Some(open))
            }
            _ => unreachable!("only constants and groups are atoms"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer;

    #[derive(Debug, PartialEq)]
    enum TestAst {
        Call(Box<TestAst>, Box<TestAst>),
        Const(Const),
        Tuple(Vec<TestAst>),
        Union(Vec<TestAst>),
    }

    impl From<AST> for TestAst {
        fn from(ast: AST) -> Self {
            match ast.value {
                ASTKind::Call { left, right } => call((*left).into(), (*right).into()),
                ASTKind::Const(value) => Self::Const(value),
                ASTKind::Tuple(items) => Self::Tuple(items.into_iter().map(Self::from).collect()),
                ASTKind::Union(items) => Self::Union(items.into_iter().map(Self::from).collect()),
            }
        }
    }

    fn name(value: &str) -> TestAst {
        TestAst::Const(Const::Name(value.to_owned()))
    }

    fn tuple(items: Vec<TestAst>) -> TestAst {
        TestAst::Tuple(items)
    }

    fn union(items: Vec<TestAst>) -> TestAst {
        TestAst::Union(items)
    }

    fn call(left: TestAst, right: TestAst) -> TestAst {
        TestAst::Call(Box::new(left), Box::new(right))
    }

    fn parse_source(source: &str) -> TestAst {
        parse(lexer::tokenize(source).unwrap()).unwrap().into()
    }

    #[test]
    fn parse_basic() {
        assert_eq!(
            parse_source("a (b c)"),
            call(name("a"), call(name("b"), name("c"))),
        );
        assert_eq!(parse_source(""), tuple(vec![]));
    }

    #[test]
    fn parse_infix() {
        for (infix, prefix) in [
            ("a * b", "* (a, b)"),
            ("a * b * c", "* (*(a, b), c)"),
            ("a = b = c", "= (a, =(b, c))"),
            ("a = b * c", "= (a, *(b, c))"),
            ("a * b = c", "= (*(a, b), c)"),
            ("a+b*c", "+(a, *(b, c))"),
            ("a-b-c", "-(-(a, b), c)"),
            ("a/b%c", "%(/(a, b), c)"),
            ("a^b^c", "^(a, ^(b, c))"),
            ("a==b&&c!=d||e", "||( &&( ==(a, b), !=(c, d)), e)"),
            ("a<=b+c", "<=(a, +(b, c))"),
            ("-a", "- a"),
            ("!a", "! a"),
            ("f a * g b", "* (f a, g b)"),
            ("a * (b * c), d", "* (a, *(b, c)), d"),
        ] {
            assert_eq!(parse_source(infix), parse_source(prefix), "{infix}");
        }
        assert_eq!(parse_source("*"), name("*"));
        assert_eq!(parse_source("f *"), call(name("f"), name("*")));
        assert_eq!(
            parse_source("* (a, b)"),
            call(name("*"), tuple(vec![name("a"), name("b")])),
        );
    }

    #[test]
    fn parse_infix_spans() {
        let ast = parse(lexer::tokenize(" a * (b c)").unwrap()).unwrap();
        assert_eq!(ast.span, 1..10);
        let ASTKind::Call { left, right } = ast.value else {
            panic!("expected an operator call");
        };
        assert_eq!(left.span, 3..4);
        assert_eq!(right.span, 1..10);
        let ASTKind::Tuple(args) = right.value else {
            panic!("expected a tuple of operands");
        };
        assert_eq!(args[0].span, 1..2);
        assert_eq!(args[1].span, 5..10);
    }

    #[test]
    fn parse_comma() {
        assert_eq!(parse_source("a,"), tuple(vec![name("a")]));
        assert_eq!(parse_source("a, b"), tuple(vec![name("a"), name("b")]));
        assert_eq!(
            parse_source("(a, b, c)"),
            tuple(vec![name("a"), name("b"), name("c")]),
        );
        assert_eq!(
            parse_source("a, (b, c,)"),
            tuple(vec![name("a"), tuple(vec![name("b"), name("c")])]),
        );
        assert_eq!(
            parse_source("a,(b,c),d"),
            tuple(vec![
                name("a"),
                tuple(vec![name("b"), name("c")]),
                name("d"),
            ]),
        );
        assert_eq!(
            parse_source("a, b, (), "),
            tuple(vec![name("a"), name("b"), tuple(vec![])]),
        );
        assert_eq!(
            parse_source("f(x, y)"),
            call(name("f"), tuple(vec![name("x"), name("y")])),
        );
        assert_eq!(
            parse_source("(x, y)f"),
            call(tuple(vec![name("x"), name("y")]), name("f")),
        );
        assert_eq!(
            parse_source("((),), (),"),
            tuple(vec![tuple(vec![tuple(vec![])]), tuple(vec![])]),
        );
    }

    #[test]
    fn parse_pipe() {
        assert_eq!(parse_source("(a |)"), union(vec![name("a")]));
        assert_eq!(parse_source("a |"), union(vec![name("a")]));
        assert_eq!(parse_source("a | b"), union(vec![name("a"), name("b")]));
        assert_eq!(parse_source("a | b |"), union(vec![name("a"), name("b")]),);
        assert_eq!(
            parse_source("(a | b | c)"),
            union(vec![name("a"), name("b"), name("c")]),
        );
        assert_eq!(
            parse_source("(a | b) | c"),
            union(vec![name("a"), name("b"), name("c")]),
        );
        assert_eq!(
            parse_source("a | (b | c)"),
            union(vec![name("a"), union(vec![name("b"), name("c")])]),
        );
        assert_eq!(
            parse_source("a|(b|c)|d"),
            union(vec![
                name("a"),
                union(vec![name("b"), name("c")]),
                name("d"),
            ]),
        );
        assert_eq!(
            parse_source("a | b | ()"),
            union(vec![name("a"), name("b"), tuple(vec![])]),
        );
        assert_eq!(
            parse_source("f(x | y)"),
            call(name("f"), union(vec![name("x"), name("y")])),
        );
        assert_eq!(
            parse_source("(x | y)f"),
            call(union(vec![name("x"), name("y")]), name("f")),
        );
        assert_eq!(
            parse_source("() | ()"),
            union(vec![tuple(vec![]), tuple(vec![])]),
        );
    }

    #[test]
    fn parse_comma_pipe() {
        assert_eq!(
            parse_source("a | , b"),
            tuple(vec![union(vec![name("a")]), name("b")]),
        );
        assert_eq!(
            parse_source("a | b,"),
            tuple(vec![union(vec![name("a"), name("b")])]),
        );
        assert_eq!(
            parse_source("a, b | c"),
            tuple(vec![name("a"), union(vec![name("b"), name("c")])])
        );
        assert_eq!(
            parse_source("a | b, c"),
            tuple(vec![union(vec![name("a"), name("b")]), name("c")])
        );
        assert_eq!(
            parse_source("a | b, c | d"),
            tuple(vec![
                union(vec![name("a"), name("b")]),
                union(vec![name("c"), name("d")])
            ])
        );
        assert_eq!(
            parse_source("a, b | c, d"),
            tuple(vec![
                name("a"),
                union(vec![name("b"), name("c")]),
                name("d")
            ])
        );
    }

    #[test]
    fn parse_separator_boundaries() {
        for (source, expected_span) in [
            ("a,", 0..2),
            ("a | b,", 0..6),
            ("a |", 0..3),
            ("(a |)", 0..5),
        ] {
            let ast = parse(lexer::tokenize(source).unwrap()).unwrap();
            assert_eq!(ast.span, expected_span, "{source}");
        }
        for (source, expected_span) in [("|a", 0..1), (",a", 0..1), ("a,,b", 2..3), ("a,|b", 2..3)]
        {
            let error = parse(lexer::tokenize(source).unwrap()).unwrap_err();
            assert!(
                matches!(error, ParserError::NothingToSeparate(span) if span == expected_span),
                "{source}"
            );
        }
    }

    #[test]
    fn reject_consecutive_pipes() {
        let error = parse(lexer::tokenize("a | | b").unwrap()).unwrap_err();
        assert!(matches!(error, ParserError::MissingUnionMember(span) if span == (2..3)));
    }
}
