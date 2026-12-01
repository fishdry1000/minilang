use std::ops::Range;

use crate::{
    error::{ParserError, Spanned},
    lexer::{Const, Token, TokenKind},
};

#[derive(Debug, PartialEq)]
pub enum AstKind {
    Call { left: Box<Ast>, right: Box<Ast> },
    Const(Const),
    Tuple(Vec<Ast>),
    Union(Vec<Ast>),
}

pub type Ast = Spanned<AstKind>;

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

const UNION_PRIORITY: usize = 2;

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
            priority: 3,
        },
        "||" => Sugar {
            combine: Combine::Left,
            priority: 4,
        },
        "&&" => Sugar {
            combine: Combine::Left,
            priority: 5,
        },
        "==" | "!=" | "<" | "<=" | ">" | ">=" => Sugar {
            combine: Combine::Left,
            priority: 6,
        },
        "&" => Sugar {
            combine: Combine::Left,
            priority: 7,
        },
        "+" | "-" => Sugar {
            combine: Combine::Left,
            priority: 8,
        },
        "*" | "/" | "%" => Sugar {
            combine: Combine::Left,
            priority: 9,
        },
        "^" => Sugar {
            combine: Combine::Right,
            priority: 10,
        },
        _ => return None,
    })
}

pub fn parse(code: Vec<Token>) -> Result<Ast, ParserError> {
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

    fn starts_atom(token: Option<&Token>) -> bool {
        matches!(
            token.map(|token| &token.value),
            Some(TokenKind::Const(_) | TokenKind::Open | TokenKind::Hash)
        )
    }

    fn parse_sequence(&mut self, open: Option<Range<usize>>) -> Result<Ast, ParserError> {
        let mut node = self.parse_tuple()?.unwrap_or(Ast {
            value: AstKind::Tuple(Vec::new()),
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

    fn parse_tuple(&mut self) -> Result<Option<Ast>, ParserError> {
        let mut current = self.parse_optional_expr()?;
        let mut items = Vec::new();
        let mut span = None;

        while let Some(token) = self.peek().filter(|token| token.value == TokenKind::Comma) {
            let delimiter_span = token.span.clone();
            let Some(left) = current.take() else {
                return Err(ParserError::NothingToSeparate(delimiter_span));
            };
            self.position += 1;
            let right = self.parse_optional_expr()?;
            span.get_or_insert_with(|| left.span.clone()).end = right
                .as_ref()
                .map_or(delimiter_span.end, |node| node.span.end);
            items.push(left);
            current = right;
        }

        let Some(span) = span else {
            return Ok(current);
        };
        items.extend(current);
        Ok(Some(Ast {
            value: AstKind::Tuple(items),
            span,
        }))
    }

    fn parse_optional_expr(&mut self) -> Result<Option<Ast>, ParserError> {
        if let Some(token) = self.peek().filter(|token| token.value == TokenKind::Pipe) {
            Err(ParserError::NothingToSeparate(token.span.clone()))
        } else if Self::starts_atom(self.peek()) {
            Ok(Some(self.parse_expr(0)?))
        } else {
            Ok(None)
        }
    }

    fn parse_expr(&mut self, min_precedence: usize) -> Result<Ast, ParserError> {
        let mut left = self.parse_atom()?;

        loop {
            if let Some(pipe) = self.peek().filter(|token| token.value == TokenKind::Pipe) {
                if UNION_PRIORITY < min_precedence {
                    break;
                }
                if !Self::starts_atom(self.peek_next()) {
                    return Err(ParserError::MissingUnionMember(pipe.span.clone()));
                }
                self.position += 1;
                let right = self.parse_expr(UNION_PRIORITY + 1)?;
                let span = left.span.start..right.span.end;
                let mut variants = match left.value {
                    AstKind::Union(variants) => variants,
                    _ => vec![left],
                };
                variants.push(right);
                left = Ast {
                    value: AstKind::Union(variants),
                    span,
                };
            } else if let Some(Sugar { combine, priority }) = self.peek_infix() {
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
                    let right = Ast {
                        value: AstKind::Tuple(vec![left, right]),
                        span: span.clone(),
                    };
                    Ast {
                        value: AstKind::Call {
                            left: Box::new(operator),
                            right: Box::new(right),
                        },
                        span,
                    }
                };
            } else if Self::starts_atom(self.peek()) {
                let right = self.parse_atom()?;
                let span = left.span.start..right.span.end;
                left = Ast {
                    value: AstKind::Call {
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
        if !Self::starts_atom(self.peek_next()) {
            return None;
        }

        Some(Sugar { combine, priority })
    }

    fn parse_atom(&mut self) -> Result<Ast, ParserError> {
        let token = self.peek().expect("atom at current position");
        match &token.value {
            TokenKind::Const(value) => {
                let atom = Ast {
                    value: AstKind::Const(value.clone()),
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
            TokenKind::Hash => {
                let hash = token.span.clone();
                self.position += 1;
                if !Self::starts_atom(self.peek()) {
                    return Err(ParserError::InvalidTagIndex(hash));
                }
                let index = self.parse_atom()?;
                let span = hash.start..index.span.end;
                let AstKind::Const(Const::Int(index)) = index.value else {
                    return Err(ParserError::InvalidTagIndex(span));
                };
                let index = usize::try_from(index)
                    .map_err(|_| ParserError::InvalidTagIndex(span.clone()))?;
                Ok(Ast {
                    value: AstKind::Const(Const::Tag(index)),
                    span,
                })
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

    impl From<Ast> for TestAst {
        fn from(ast: Ast) -> Self {
            match ast.value {
                AstKind::Call { left, right } => call((*left).into(), (*right).into()),
                AstKind::Const(value) => Self::Const(value),
                AstKind::Tuple(items) => Self::Tuple(items.into_iter().map(Self::from).collect()),
                AstKind::Union(items) => Self::Union(items.into_iter().map(Self::from).collect()),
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
        let AstKind::Call { left, right } = ast.value else {
            panic!("expected an operator call");
        };
        assert_eq!(left.span, 3..4);
        assert_eq!(right.span, 1..10);
        let AstKind::Tuple(args) = right.value else {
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
        assert_eq!(parse_source("a | b"), union(vec![name("a"), name("b")]));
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
    fn parse_union_bindings_and_tag_constructors() {
        assert_eq!(
            parse_source("Bool = () | ()"),
            call(
                name("="),
                tuple(vec![
                    name("Bool"),
                    union(vec![tuple(vec![]), tuple(vec![])])
                ])
            ),
        );
        for source in ["#1 ()", "# 1 ()", "#(1)()"] {
            assert_eq!(
                parse_source(source),
                call(TestAst::Const(Const::Tag(1)), tuple(vec![]))
            );
        }
        assert_eq!(parse_source("(#1)"), TestAst::Const(Const::Tag(1)));
        for source in ["#", "#-1", "#1.5", "#(i)"] {
            assert!(
                matches!(
                    parse(lexer::tokenize(source).unwrap()),
                    Err(ParserError::InvalidTagIndex(_))
                ),
                "{source}"
            );
        }
    }

    #[test]
    fn parse_separator_boundaries() {
        for (source, expected_span) in [("a,", 0..2), ("a | b,", 0..6)] {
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
    fn reject_pipe_without_right_operand() {
        for (source, expected_span) in [
            ("a|", 1..2),
            ("(a|)", 2..3),
            ("a, b|", 4..5),
            ("a | , b", 2..3),
            ("a | | b", 2..3),
            ("a | b |", 6..7),
        ] {
            let error = parse(lexer::tokenize(source).unwrap()).unwrap_err();
            assert!(
                matches!(error, ParserError::MissingUnionMember(span) if span == expected_span),
                "{source}"
            );
        }
    }
}
