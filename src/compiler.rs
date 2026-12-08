mod codegen;
pub(crate) mod lowering;
use std::fmt;

use crate::{error::CompileError, parser::AST};

pub type Function = usize;
pub type Address = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ArithmeticOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Debug)]
pub enum Code {
    Call,
    Push(Literal),
    Store,
    Deref,

    Print,
    PrintFloat,

    Add,
    Mul,
    Sub,
    Dev,
    AddFloat,
    MulFloat,
    SubFloat,
    DivFloat,
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Code::Call => write!(f, "call"),
            Code::Push(v) => write!(f, "push   {v}"),
            Code::Store => write!(f, "store"),
            Code::Deref => write!(f, "deref"),

            Code::Print => write!(f, "print"),
            Code::PrintFloat => write!(f, "print_float"),

            Code::Add => write!(f, "add"),
            Code::Mul => write!(f, "mul"),
            Code::Sub => write!(f, "sub"),
            Code::Dev => write!(f, "dev"),
            Code::AddFloat => write!(f, "add_float"),
            Code::MulFloat => write!(f, "mul_float"),
            Code::SubFloat => write!(f, "sub_float"),
            Code::DivFloat => write!(f, "div_float"),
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
    Print,
    Arithmetic(ArithmeticOp),
}

fn builtin_operation(name: &str) -> Option<Builtin> {
    Some(match name {
        "print" => Builtin::Print,
        "+" => Builtin::Arithmetic(ArithmeticOp::Add),
        "*" => Builtin::Arithmetic(ArithmeticOp::Mul),
        "-" => Builtin::Arithmetic(ArithmeticOp::Sub),
        "/" => Builtin::Arithmetic(ArithmeticOp::Div),
        _ => return None,
    })
}

struct AddressAllocator {
    next: Address,
}

const NEXT_ADDRESS: Address = 0;
const SAVED_BASE: Address = 1;
const CALL_ARGUMENT: Address = 2;
const CALL_TYPE: Address = 3;
const INT_TYPE: Address = 4;
const FLOAT_TYPE: Address = 5;
const COMMON_DATA_START: Address = 6;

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
    let code = lowering::LoweredASTManager::lower(code)?;
    Ok(codegen::compile(code))
}
