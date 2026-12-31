mod codegen;
pub(crate) mod lowering;
use std::fmt;

use crate::{error::CompileError, parser::AST};

pub type Function = usize;
pub type Address = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug)]
pub enum Code {
    Call,
    DelayCall,
    Project,
    Alias,
    Force,
    Swap,
    Push(Literal),
    Store,
    Deref,

    Compare(Comparison),
    Add,
    Mul,
    Sub,
    Dev,
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Code::DelayCall => write!(f, "delay_call"),
            Code::Project => write!(f, "project"),
            Code::Alias => write!(f, "alias"),
            Code::Force => write!(f, "force"),
            Code::Swap => write!(f, "swap"),
            Code::Call => write!(f, "call"),
            Code::Push(v) => write!(f, "push   {v}"),
            Code::Store => write!(f, "store"),
            Code::Deref => write!(f, "deref"),

            Code::Compare(op) => write!(f, "compare {op:?}"),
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
    Address(Address),
}

impl Literal {
    pub fn to_bits(&self) -> u64 {
        match self {
            Literal::Int(i) => *i as u64,
            Literal::Float(f) => f.to_bits(),
            Literal::Function(v) | Literal::Address(v) => *v as u64,
        }
    }
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Int(i) => write!(f, "i {i}"),
            Literal::Float(fl) => write!(f, "f {fl}"),
            Literal::Function(label) => write!(f, "@ {label}"),
            Literal::Address(addr) => write!(f, "& {addr}"),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Builtin {
    Compare(Comparison),
    Add,
    Mul,
    Sub,
    Dev,
}

fn builtin_operation(name: &str) -> Option<Builtin> {
    Some(match name {
        "==" => Builtin::Compare(Comparison::Eq),
        "!=" => Builtin::Compare(Comparison::Ne),
        "<" => Builtin::Compare(Comparison::Lt),
        "<=" => Builtin::Compare(Comparison::Le),
        ">" => Builtin::Compare(Comparison::Gt),
        ">=" => Builtin::Compare(Comparison::Ge),
        "+" => Builtin::Add,
        "*" => Builtin::Mul,
        "-" => Builtin::Sub,
        "/" => Builtin::Dev,
        _ => return None,
    })
}

struct AddressAllocator {
    next: Address,
}

pub(crate) const NEXT_ADDRESS: Address = 0;
const SAVED_BASE: Address = 1;
const CALL_ARGUMENT: Address = 2;
const COMMON_DATA_START: Address = 3;

impl AddressAllocator {
    fn new_address(&mut self) -> Address {
        let r = self.next;
        self.next += 1;
        r
    }

    fn get_next(&self) -> Address {
        self.next
    }

    fn new() -> Self {
        AddressAllocator {
            next: COMMON_DATA_START,
        }
    }
}

pub fn compile(code: AST) -> Result<ByteCode, CompileError> {
    let prelude = crate::parser::parse(
        crate::lexer::tokenize(include_str!("prelude.mini")).expect("valid prelude tokens"),
    )
    .expect("valid prelude syntax");
    let span = code.span.clone();
    let program = crate::parser::desugar_block(vec![prelude, code], span);
    let mut code = lowering::LoweredASTManager::lower(program)?;
    code.check_io()?;
    Ok(codegen::compile(code))
}
