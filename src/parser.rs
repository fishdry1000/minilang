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

fn sugar(name: &str) -> Option<Sugar> {
    Some(match name {
        "=" => Sugar {
            combine: Combine::Right,
            priority: 0,
        },
        "||" => Sugar {
            combine: Combine::Left,
            priority: 1,
        },
        "&&" => Sugar {
            combine: Combine::Left,
            priority: 2,
        },
        "==" | "!=" | "<" | "<=" | ">" | ">=" => Sugar {
            combine: Combine::Left,
            priority: 3,
        },
        "|" => Sugar {
            combine: Combine::Left,
            priority: 4,
        },
        "&" => Sugar {
            combine: Combine::Left,
            priority: 5,
        },
        "+" | "-" => Sugar {
            combine: Combine::Left,
            priority: 6,
        },
        "*" | "/" | "%" => Sugar {
            combine: Combine::Left,
            priority: 7,
        },
        "^" => Sugar {
            combine: Combine::Right,
            priority: 8,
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
        let mut current = self.parse_optional_expr(0)?;
        let mut items = Vec::new();
        let mut tuple_start = None;
        let mut end = current.as_ref().map_or(0, |node| node.span.end);

        while let Some(token) = self.peek() {
            match &token.value {
                TokenKind::Close => {
                    let span = token.span.clone();
                    self.position += 1;
                    let open = open.ok_or(ParserError::ExtraCloseError(span.clone()))?;
                    let mut node = Self::sequence_node(current, items, tuple_start, span.end);
                    node.span = open.start..span.end;
                    return Ok(node);
                }
                TokenKind::Separator => {
                    let span = token.span.clone();
                    self.position += 1;
                    let item = current
                        .take()
                        .ok_or(ParserError::NothingToSeparate(span.clone()))?;
                    tuple_start.get_or_insert(item.span.start);
                    items.push(item);
                    current = self.parse_optional_expr(0)?;
                    end = current.as_ref().map_or(span.end, |node| node.span.end);
                }
                _ => unreachable!("expression parser must consume atoms"),
            }
        }

        match open {
            Some(span) => Err(ParserError::NotClosedError(span)),
            None => Ok(Self::sequence_node(current, items, tuple_start, end)),
        }
    }

    fn parse_optional_expr(&mut self, min_precedence: usize) -> Result<Option<AST>, ParserError> {
        if self.starts_atom() {
            Ok(Some(self.parse_expr(min_precedence)?))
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
                left = call(
                    operator,
                    AST {
                        value: ASTKind::Tuple(vec![left, right]),
                        span: span.clone(),
                    },
                    span,
                );
            } else if self.starts_atom() {
                let right = self.parse_atom()?;
                let span = left.span.start..right.span.end;
                left = call(left, right, span);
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

    fn sequence_node(
        current: Option<AST>,
        mut items: Vec<AST>,
        tuple_start: Option<usize>,
        empty_position: usize,
    ) -> AST {
        if let Some(start) = tuple_start {
            items.extend(current);
            AST {
                value: ASTKind::Tuple(items),
                span: start..empty_position,
            }
        } else {
            current.unwrap_or(AST {
                value: ASTKind::Tuple(items),
                span: empty_position..empty_position,
            })
        }
    }
}

fn call(left: AST, right: AST, span: Range<usize>) -> AST {
    AST {
        value: ASTKind::Call {
            left: Box::new(left),
            right: Box::new(right),
        },
        span,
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
    }

    impl From<AST> for TestAst {
        fn from(ast: AST) -> Self {
            match ast.value {
                ASTKind::Call { left, right } => call((*left).into(), (*right).into()),
                ASTKind::Const(value) => Self::Const(value),
                ASTKind::Tuple(items) => Self::Tuple(items.into_iter().map(Self::from).collect()),
            }
        }
    }

    fn name(value: &str) -> TestAst {
        TestAst::Const(Const::Name(value.to_owned()))
    }

    fn tuple(items: Vec<TestAst>) -> TestAst {
        TestAst::Tuple(items)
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
            ("a|b&c", "|(a, &(b, c))"),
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
}
