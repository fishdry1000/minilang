mod codegen;
mod lowering;
use std::fmt;

use crate::{compiler::lowering::ASTId, error::CompileError, parser::AST};

pub type Function = usize;
pub type Reg = usize;

#[derive(Debug)]
pub enum Code {
    Call,
    Push(Literal),
    Store,
    Deref,

    Print,

    Add,
    Mul,
    Sub,
    Dev,
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Code::Call => write!(f, "call"),
            Code::Push(v) => write!(f, "push   {v}"),
            Code::Store => write!(f, "store"),
            Code::Deref => write!(f, "deref"),

            Code::Print => write!(f, "print"),

            Code::Add => write!(f, "add"),
            Code::Mul => write!(f, "mul"),
            Code::Sub => write!(f, "sub"),
            Code::Dev => write!(f, "dev"),
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum Literal {
    Int(i64),
    Float(f64),
    Function(Function),
    Reference(Reg),
}

impl Literal {
    pub fn to_bits(&self) -> u64 {
        match self {
            Literal::Int(i) => *i as u64,
            Literal::Float(f) => f.to_bits(),
            Literal::Function(v) | Literal::Reference(v) => *v as u64,
        }
    }
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Int(i) => write!(f, "i {i}"),
            Literal::Float(fl) => write!(f, "f {fl}"),
            Literal::Function(label) => write!(f, "@ {label}"),
            Literal::Reference(register) => write!(f, "& {register}"),
        }
    }
}

#[derive(Debug, Default)]
pub struct ByteCode(pub Vec<Vec<Code>>);

impl fmt::Display for ByteCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (k, v) in self.0.iter().enumerate() {
            writeln!(f, "@{k}:")?;
            for c in v {
                writeln!(f, "    {c}")?
            }
        }
        Ok(())
    }
}

fn builtin_operation(name: &str) -> Option<Code> {
    Some(match name {
        "print" => Code::Print,
        "+" => Code::Add,
        "*" => Code::Mul,
        "-" => Code::Sub,
        "/" => Code::Dev,
        _ => return None,
    })
}

struct RegisterAllocator {
    next: Reg,
}

const NEXT_ADDRESS: Reg = 0;
const SAVED_BASE: Reg = 1;

impl RegisterAllocator {
    fn new_register(&mut self) -> Reg {
        let r = self.next;
        self.next += 1;
        r
    }

    fn get_next(&self) -> Reg {
        self.next
    }

    fn new() -> Self {
        RegisterAllocator {
            next: SAVED_BASE + 1,
        }
    }
}

pub fn compile(code: AST) -> Result<ByteCode, CompileError> {
    let code = lowering::LoweredASTManager::lower(code)?;
    Ok(codegen::compile(code))
}
