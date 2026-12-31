use std::ops::Range;

use crate::{
    error::{ParserError, Spanned},
    lexer::{Const, Token, TokenKind},
};

#[derive(Debug, PartialEq)]
pub enum ASTKind {
    Call {
        left: Box<AST>,
        right: Box<AST>,
    },
    Const(Const),
    Tuple(Vec<AST>),
    Union {
        value: Box<AST>,
        index: usize,
        len: usize,
    },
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

fn pipe_count(token: &Token) -> usize {
    match &token.value {
        TokenKind::Pipe => 1,
        TokenKind::Const(Const::Name(name)) if name == "||" => 2,
        _ => 0,
    }
}

fn is_atom(token: &Token) -> bool {
    pipe_count(token) == 0
        && matches!(
            token.value,
            TokenKind::Const(_) | TokenKind::Open | TokenKind::BlockOpen
        )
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
        ";" => Sugar {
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

// { a, b, c } = (| | x -> x) (a, b, c). The parameter is local to the selector.
fn desugar_block(mut items: Vec<AST>, span: Range<usize>) -> AST {
    let len = items.len();
    let node = |value| AST {
        value,
        span: span.clone(),
    };
    match len {
        0 => return node(ASTKind::Tuple(items)),
        1 => return node(items.pop().unwrap().value),
        _ => {}
    }
    let name = |s: &str| node(ASTKind::Const(Const::Name(s.into())));
    let call = |left, right| {
        node(ASTKind::Call {
            left: Box::new(left),
            right: Box::new(right),
        })
    };
    let identity = call(name("->"), node(ASTKind::Tuple(vec![name("x"), name("x")])));
    let selector = node(ASTKind::Union {
        value: Box::new(identity),
        index: len - 1,
        len,
    });
    call(selector, node(ASTKind::Tuple(items)))
}

pub fn parse(code: Vec<Token>) -> Result<AST, ParserError> {
    Parser {
        tokens: code,
        position: 0,
    }
    .parse_sequence(None, true)
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    // The lexer coalesces blank lines, comments and CRLF into one separator.
    fn after_newline(&self, position: usize) -> usize {
        position
            + usize::from(
                self.tokens
                    .get(position)
                    .is_some_and(|t| t.value == TokenKind::Newline),
            )
    }

    fn parse_sequence(
        &mut self,
        open: Option<Range<usize>>,
        block: bool,
    ) -> Result<AST, ParserError> {
        let mut node = self.parse_tuple(block)?.unwrap_or(AST {
            value: ASTKind::Tuple(Vec::new()),
            span: 0..0,
        });

        let close = self.peek();

        match (open, close) {
            (Some(open), Some(close)) => {
                let expected = if block {
                    TokenKind::BlockClose
                } else {
                    TokenKind::Close
                };
                if close.value != expected {
                    return Err(ParserError::ExtraClose(close.span.clone()));
                }
                node.span = open.start..close.span.end;
                self.position += 1;
            }
            (Some(open), None) => return Err(ParserError::NotClosed(open)),
            (None, Some(close)) => return Err(ParserError::ExtraClose(close.span.clone())),
            (None, None) => {}
        }
        Ok(node)
    }

    fn parse_tuple(&mut self, block: bool) -> Result<Option<AST>, ParserError> {
        let mut current = self.parse_union()?;
        let mut items = Vec::new();
        let mut span = None;

        while let Some(token) = self
            .peek()
            .filter(|token| matches!(token.value, TokenKind::Comma | TokenKind::Newline))
        {
            let delimiter_span = token.span.clone();
            let Some(left) = current.take() else {
                return Err(ParserError::MissingTupleMember(delimiter_span));
            };
            self.position += 1;
            let right = self.parse_union()?;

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
        Ok(Some(if block {
            desugar_block(items, span)
        } else {
            AST {
                value: ASTKind::Tuple(items),
                span,
            }
        }))
    }

    fn consume_pipes(&mut self) -> usize {
        let mut count = 0;
        while let Some(token) = self.peek() {
            let pipes = pipe_count(token);
            if pipes == 0 {
                break;
            }
            count += pipes;
            self.position += 1;
        }
        count
    }

    fn parse_union(&mut self) -> Result<Option<AST>, ParserError> {
        let start = self.position;
        let index = self.consume_pipes();
        if !self.peek().is_some_and(is_atom) {
            if index == 0 {
                return Ok(None);
            }
            let span = self.tokens[start].span.start..self.tokens[self.position - 1].span.end;
            return Err(ParserError::MissingUnionMember(span));
        }

        let value = self.parse_expr(0)?;
        let trailing = self.consume_pipes();
        if index == 0 && trailing == 0 {
            return Ok(Some(value));
        }
        if let Some(token) = self.peek().filter(|token| is_atom(token)) {
            return Err(ParserError::ExtraUnionMember(token.span.clone()));
        }

        Ok(Some(AST {
            value: ASTKind::Union {
                value: Box::new(value),
                index,
                len: index + 1 + trailing,
            },
            span: self.tokens[start].span.start..self.tokens[self.position - 1].span.end,
        }))
    }

    fn parse_expr(&mut self, min_precedence: usize) -> Result<AST, ParserError> {
        let mut left = self.parse_atom()?;

        loop {
            if let Some((Sugar { combine, priority }, operator_pos, rhs_pos)) = self.peek_infix() {
                if priority < min_precedence {
                    break;
                }

                self.position = operator_pos;
                let operator = self.parse_atom()?;
                self.position = rhs_pos;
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
            } else if self.peek().is_some_and(is_atom) {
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

    // Look across newlines only when both operands exist. Commit to the
    // continuation after the caller has checked precedence.
    fn peek_infix(&self) -> Option<(Sugar, usize, usize)> {
        let operator = self.after_newline(self.position);
        let TokenKind::Const(Const::Name(name)) = &self.tokens.get(operator)?.value else {
            return None;
        };
        let sugar = sugar(name)?;
        let rhs = self.after_newline(operator + 1);
        is_atom(self.tokens.get(rhs)?).then_some((sugar, operator, rhs))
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
            TokenKind::Open | TokenKind::BlockOpen => {
                let block = token.value == TokenKind::BlockOpen;
                let open = token.span.clone();
                self.position += 1;
                self.parse_sequence(Some(open), block)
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
        Union(Box<TestAst>, usize, usize),
    }

    impl From<AST> for TestAst {
        fn from(ast: AST) -> Self {
            match ast.value {
                ASTKind::Call { left, right } => call((*left).into(), (*right).into()),
                ASTKind::Const(value) => Self::Const(value),
                ASTKind::Tuple(items) => Self::Tuple(items.into_iter().map(Self::from).collect()),
                ASTKind::Union { value, index, len } => union((*value).into(), index, len),
            }
        }
    }

    fn name(value: &str) -> TestAst {
        TestAst::Const(Const::Name(value.to_owned()))
    }

    fn tuple(items: Vec<TestAst>) -> TestAst {
        TestAst::Tuple(items)
    }

    fn union(value: TestAst, index: usize, len: usize) -> TestAst {
        TestAst::Union(Box::new(value), index, len)
    }

    fn call(left: TestAst, right: TestAst) -> TestAst {
        TestAst::Call(Box::new(left), Box::new(right))
    }

    fn parse_source(source: &str) -> TestAst {
        parse(lexer::tokenize(source).unwrap()).unwrap().into()
    }

    #[test]
    fn blocks_select_the_last_expression() {
        for source in [
            "{a,b,c,}",
            "{\na,\nb,\nc,\n}",
            "{a\r\n// comment\r\nb\r\nc}",
        ] {
            assert_eq!(parse_source(source), parse_source("(| | x -> x)(a,b,c)"));
        }
        assert_eq!(parse_source("{\n}"), parse_source("()"));
        assert_eq!(parse_source("{a,}"), name("a"));
        assert_eq!(parse_source("{(a,b)}"), parse_source("(a,b)"));
        assert_eq!(
            parse_source("f{(g\n x)\ny}"),
            parse_source("f ((| x -> x)(g x,y))")
        );
    }

    #[test]
    fn files_are_implicit_blocks() {
        for source in [
            "",
            "a,",
            "a, b",
            "f\nx",
            "a\r\n// comment\r\nb,\nc",
            "(f\nx)\n(a, b)",
            "{a\nb}\nc",
        ] {
            assert_eq!(
                parse_source(source),
                parse_source(&format!("{{{source}}}")),
                "{source:?}"
            );
        }
        assert_eq!(
            parse_source("a\nb\nc"),
            parse_source("(| | x -> x)(a, b, c)")
        );
        assert_eq!(parse_source("a,"), name("a"));
    }

    #[test]
    fn block_delimiters_must_match() {
        for source in ["{a", "a}", "{a)", "(a}", "{a,,b}"] {
            assert!(parse(lexer::tokenize(source).unwrap()).is_err(), "{source}");
        }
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
            ("a<=b+c", "<=(a, +(b, c))"),
            ("-a", "- a"),
            ("!a", "! a"),
            ("f a * g b", "* (f a, g b)"),
            ("a * (b * c), d", "* (a, *(b, c)), d"),
        ] {
            assert_eq!(parse_source(infix), parse_source(prefix), "{infix}");
        }
        assert_eq!(parse_source("*"), name("*"));
        assert_eq!(
            parse_source("a==b&&c!=d||e"),
            call(
                name("||"),
                tuple(vec![parse_source("a==b&&c!=d"), name("e")])
            ),
        );
        assert_eq!(parse_source("f *"), call(name("f"), name("*")));
        assert_eq!(
            parse_source("* (a, b)"),
            call(name("*"), tuple(vec![name("a"), name("b")])),
        );
    }

    #[test]
    fn infix_continuations_keep_precedence_and_associativity() {
        for op in [
            "=", ":", "->", ";", "||", "&&", "==", "!=", "<", "<=", ">", ">=", "&", "+", "-", "*",
            "/", "%", "^",
        ] {
            for (left, right) in [("\n", " "), (" ", "\n"), ("\n", "\n")] {
                let source = format!("a{left}{op}{right}b");
                assert_eq!(
                    parse_source(&source),
                    parse_source(&format!("a {op} b")),
                    "{source:?}"
                );
            }
        }
        for (source, expected) in [
            (
                "add =\nx ->\ny ->\nx + y\nadd 1 2",
                "add = x -> y -> x + y, add 1 2",
            ),
            ("{a * b\n+ c *\nd\n- e}", "{a * b + c * d - e}"),
            ("a // left\r\n\r\n + // right\r\n// comment\r\nb", "a + b"),
            ("a ^\nb\n^ c", "a ^ (b ^ c)"),
            ("f = x -> a;b;c + d", "f = x -> (a ; (b ; (c + d)))"),
            ("f = +\nprint 1", "f = +, print 1"),
            ("a,\n+ (b,c)", "a, + (b,c)"),
            ("a +,\nb", "a +, b"),
            ("a\n+\n", "a, +"),
            ("a\n| b", "a, | b"),
        ] {
            assert_eq!(parse_source(source), parse_source(expected), "{source:?}");
        }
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
        assert_eq!(parse_source("(a,)"), tuple(vec![name("a")]));
        assert_eq!(parse_source("(a, b)"), tuple(vec![name("a"), name("b")]));
        assert_eq!(
            parse_source("(a, b, c)"),
            tuple(vec![name("a"), name("b"), name("c")]),
        );
        assert_eq!(
            parse_source("(a, (b, c,))"),
            tuple(vec![name("a"), tuple(vec![name("b"), name("c")])]),
        );
        assert_eq!(
            parse_source("(a,(b,c),d)"),
            tuple(vec![
                name("a"),
                tuple(vec![name("b"), name("c")]),
                name("d"),
            ]),
        );
        assert_eq!(
            parse_source("(a, b, (), )"),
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
            parse_source("(((),), (),)"),
            tuple(vec![tuple(vec![tuple(vec![])]), tuple(vec![])]),
        );
    }

    #[test]
    fn parse_pipe() {
        for (source, index, len) in [
            ("|a", 1, 2),
            ("|||a|", 3, 5),
            ("||a", 2, 3),
            ("a||", 0, 3),
            ("(a |)", 0, 2),
            ("| | a | |", 2, 5),
        ] {
            assert_eq!(
                parse_source(source),
                union(name("a"), index, len),
                "{source}"
            );
        }
        assert_eq!(
            parse_source("f(|x)"),
            call(name("f"), union(name("x"), 1, 2)),
        );
        assert_eq!(parse_source("|(|a)|"), union(union(name("a"), 1, 2), 1, 3),);
        assert_eq!(
            parse_source("||(a, b)|"),
            union(tuple(vec![name("a"), name("b")]), 2, 4),
        );
    }

    #[test]
    fn parse_comma_pipe() {
        assert_eq!(
            parse_source("(a|, |||b|, c,)"),
            tuple(vec![
                union(name("a"), 0, 2),
                union(name("b"), 3, 5),
                name("c")
            ]),
        );
        assert_eq!(
            parse_source("(a,|b)"),
            tuple(vec![name("a"), union(name("b"), 1, 2)]),
        );
    }

    #[test]
    fn parse_separator_boundaries() {
        for (source, expected_span) in [
            ("a,", 0..2),
            (" |a||,", 1..6),
            ("a |", 0..3),
            ("(a |)", 0..5),
            (" |||a| ", 1..6),
        ] {
            let ast = parse(lexer::tokenize(source).unwrap()).unwrap();
            assert_eq!(ast.span, expected_span, "{source}");
        }
        for (source, expected_span) in [(",a", 0..1), ("a,,b", 2..3)] {
            let error = parse(lexer::tokenize(source).unwrap()).unwrap_err();
            assert!(
                matches!(error, ParserError::MissingTupleMember(span) if span == expected_span),
                "{source}"
            );
        }
    }

    #[test]
    fn reject_invalid_unions() {
        let error = parse(lexer::tokenize("|||").unwrap()).unwrap_err();
        assert!(matches!(error, ParserError::MissingUnionMember(span) if span == (0..3)));

        let error = parse(lexer::tokenize("a | | b").unwrap()).unwrap_err();
        assert!(matches!(error, ParserError::ExtraUnionMember(span) if span == (6..7)));
    }
}
