use std::{collections::HashMap, fmt};

use crate::{
    error::CompileError,
    lexer::Const,
    parser::{AST, ASTKind},
};

#[derive(Debug)]
pub enum Code {
    Call(String),
    Push(Literal),
    Load(String),
    Store(String),
    Pack(usize),
    Unpack,

    Add,
    Mul,
    Sub,
    Dev,
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Code::Call(v) => write!(f, "call   {v}"),
            Code::Push(v) => write!(f, "push   {v}"),
            Code::Load(v) => write!(f, "load   {v}"),
            Code::Store(v) => write!(f, "store  {v}"),
            Code::Pack(v) => write!(f, "pack   {v}"),
            Code::Unpack => write!(f, "unpack"),

            Code::Add => write!(f, "add"),
            Code::Mul => write!(f, "mul"),
            Code::Sub => write!(f, "sub"),
            Code::Dev => write!(f, "dev"),
        }
    }
}

#[derive(Debug)]
pub enum Literal {
    Int(i64),
    String(String),
    Float(f64),
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Int(i) => write!(f, "i {i}"),
            Literal::String(s) => write!(f, "s {s}"),
            Literal::Float(fl) => write!(f, "f {fl}"),
        }
    }
}

pub struct ByteCode(HashMap<String, Vec<Code>>);

impl ByteCode {
    fn new() -> Self {
        ByteCode(HashMap::new())
    }
}

impl fmt::Display for ByteCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (k, v) in self.0.iter() {
            writeln!(f, "{k}:")?;
            for c in v {
                writeln!(f, "    {c}")?
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum CompilableAST {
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

#[derive(Debug, Clone)]
enum Name {
    Value(String),
    Func(String),
}

fn bind(
    pattern: Pattern,
    byte_code: &mut ByteCode,
    current_func_name: &str,
    name_table: &mut HashMap<String, Name>,
) {
    match pattern {
        Pattern::Tuple(patterns) => {
            byte_code
                .0
                .entry(current_func_name.to_string())
                .or_insert_with(Vec::new)
                .push(Code::Unpack);
            patterns
                .into_iter()
                .for_each(|p| bind(p, byte_code, current_func_name, name_table))
        }
        Pattern::Name(name) => {
            let id = format!("reg{}", name_table.len());
            name_table.insert(name, Name::Value(id.clone()));
            byte_code
                .0
                .entry(current_func_name.to_string())
                .or_insert_with(Vec::new)
                .push(Code::Store(id));
        }
    }
}

fn get_builtin_consts(s: &str) -> Option<Code> {
    Some(match s {
        "+" => Code::Add,
        "*" => Code::Mul,
        "-" => Code::Sub,
        "/" => Code::Dev,
        _ => return None,
    })
}

fn compile_ast(
    ast: CompilableAST,
    byte_code: &mut ByteCode,
    current_func_name: &str,
    name_table: &mut HashMap<String, Name>,
) -> Result<Option<String>, CompileError> {
    let code = match ast {
        CompilableAST::Call { left, right } => {
            let func = compile_ast(*left, byte_code, current_func_name, name_table)?
                .ok_or(CompileError::NotCallable)?;
            compile_ast(*right, byte_code, current_func_name, name_table)?;
            Code::Call(func)
        }
        CompilableAST::Transform { from, to } => {
            let name = &format!("func_{}", byte_code.0.len());
            bind(from, byte_code, name, name_table);
            return compile_ast(*to, byte_code, name, name_table);
        }
        CompilableAST::Const(c) => match c {
            Const::Int(i) => Code::Push(Literal::Int(i)),
            Const::Float(f) => Code::Push(Literal::Float(f)),
            Const::Str(string) => Code::Push(Literal::String(string)),
            Const::Name(n) => match get_builtin_consts(&n) {
                Some(code) => code,
                None => match name_table
                    .get(&n)
                    .cloned()
                    .ok_or(CompileError::NameNotBound(n))?
                {
                    Name::Value(v) => Code::Load(v),
                    Name::Func(f) => return Ok(Some(f)),
                },
            },
        },
        CompilableAST::Tuple(compilable_asts) => {
            let len = compilable_asts.len();
            compilable_asts
                .into_iter()
                .map(|ast| compile_ast(ast, byte_code, current_func_name, name_table))
                .collect::<Result<Option<String>, _>>()?;
            Code::Pack(len)
        }
        CompilableAST::Pattern(pattern) => return Ok(None),
        CompilableAST::Bind { pattern, value } => {
            let f = compile_ast(*value, byte_code, current_func_name, name_table)?;
            bind(pattern, byte_code, current_func_name, name_table);
            Code::Pack(0)
        }
    };
    let current_func = byte_code
        .0
        .entry(current_func_name.into())
        .or_insert_with(Vec::new);
    current_func.push(code);
    Ok(None)
}

pub fn compile(code: AST) -> Result<ByteCode, CompileError> {
    let mut b = ByteCode::new();
    compile_ast(build(code)?, &mut b, "main", &mut HashMap::new())?;
    Ok(b)
}

fn build_pattern(code: AST) -> Result<Pattern, CompileError> {
    Ok(match code.value {
        ASTKind::Call { left: _, right: _ } => todo!(),
        ASTKind::Const(Const::Name(n)) => Pattern::Name(n),
        ASTKind::Tuple(t) => Pattern::Tuple(
            t.into_iter()
                .map(|t| build_pattern(t))
                .collect::<Result<_, _>>()?,
        ),
        ASTKind::Union(_) => todo!(),
        _ => return Err(CompileError::PatternError),
    })
}

fn get_builtins(
    code: AST,
    default: impl FnOnce(AST) -> Result<CompilableAST, CompileError>,
) -> Result<CompilableAST, CompileError> {
    let ASTKind::Call { left, right } = code.value else {
        return default(code);
    };

    if let ASTKind::Const(Const::Name(name)) = &left.value {
        match name.as_str() {
            "$" => return build_pattern(*right).map(CompilableAST::Pattern),
            "->" => match right.value {
                ASTKind::Tuple(vec) if vec.len() == 2 => {
                    let [from, to] = vec.try_into().unwrap();
                    return Ok(CompilableAST::Transform {
                        from: build_pattern(from)?,
                        to: Box::new(build(to)?),
                    });
                }
                _ => {
                    return Err(CompileError::UnexpectTypeError {
                        received: right.value,
                    });
                }
            },
            "=" => match right.value {
                ASTKind::Tuple(vec) if vec.len() == 2 => {
                    let [left, right] = vec.try_into().unwrap();
                    return Ok(CompilableAST::Bind {
                        pattern: build_pattern(left)?,
                        value: Box::new(build(right)?),
                    });
                }
                _ => {
                    return Err(CompileError::UnexpectTypeError {
                        received: right.value,
                    });
                }
            },
            _ => {}
        }
    }

    default(AST {
        value: ASTKind::Call { left, right },
        span: code.span,
    })
}

fn build(code: AST) -> Result<CompilableAST, CompileError> {
    get_builtins(code, |code| {
        Ok(match code.value {
            ASTKind::Call { left, right } => CompilableAST::Call {
                left: Box::new(build(*left)?),
                right: Box::new(build(*right)?),
            },
            ASTKind::Const(c) => CompilableAST::Const(c),
            ASTKind::Tuple(asts) => CompilableAST::Tuple(
                asts.into_iter()
                    .map(|ast| build(ast))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Union(_) => todo!(),
        })
    })
}
