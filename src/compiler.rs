use std::{
    collections::{HashMap, HashSet},
    fmt,
};

use crate::{
    error::CompileError,
    lexer::Const,
    parser::{AST, ASTKind},
};

#[derive(Debug)]
pub enum Code {
    Call,
    Push(Literal),
    Store(Reg),
    Pack(usize),
    Deref,
    Unpack,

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
            Code::Store(v) => write!(f, "store  & {v}"),
            Code::Pack(v) => write!(f, "pack   {v}"),
            Code::Deref => write!(f, "deref"),
            Code::Unpack => write!(f, "unpack"),

            Code::Print => write!(f, "print"),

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

pub struct ByteCode(pub Vec<Vec<Code>>);
pub type Function = usize;
pub type Reg = usize;

impl ByteCode {
    fn new() -> Self {
        ByteCode(Vec::new())
    }

    fn optimize(&mut self) {
        for codes in self.0.iter_mut() {
            loop {
                let mut reference_counts = HashMap::new();
                for register in codes
                    .iter()
                    .enumerate()
                    .filter_map(|(index, code)| match code {
                        // A reference stored back into its own register does not escape.
                        Code::Push(Literal::Reference(register))
                            if !matches!(codes.get(index + 1), Some(Code::Store(target)) if target == register) => Some(register.clone()),
                        _ => None,
                    })
                {
                    *reference_counts.entry(register).or_insert(0) += 1;
                }
                let mut stack = Vec::with_capacity(codes.len());
                let mut changed = false;
                for code in codes.drain(..) {
                    match (stack.last(), code) {
                        (Some(Code::Pack(_)), Code::Unpack) => {
                            stack.pop();
                            changed = true;
                        }
                        (_, Code::Store(register)) if !reference_counts.contains_key(&register) => {
                            if Self::remove_stack_value(&mut stack, &reference_counts) {
                                changed = true;
                            } else {
                                stack.push(Code::Store(register));
                            }
                        }
                        (_, code) => stack.push(code),
                    }
                }
                *codes = stack;
                // Removing a reference can expose another unused store.
                if !changed {
                    break;
                }
            }
        }
    }

    fn remove_stack_value(stack: &mut Vec<Code>, reference_counts: &HashMap<Reg, usize>) -> bool {
        let mut remaining = 1;
        let mut instructions = stack.iter().enumerate().rev().peekable();
        while let Some((index, code)) = instructions.next() {
            remaining -= 1;
            match code {
                Code::Pack(len) => remaining += len,
                // Tuple elements can each be produced by their own temporary store.
                Code::Push(Literal::Reference(register))
                    if remaining > 0
                        && reference_counts.get(register) == Some(&1)
                        && matches!(instructions.peek(), Some((_, Code::Store(target))) if target == register) =>
                {
                    instructions.next();
                    remaining += 1;
                }
                Code::Push(_) => {}
                _ => return false,
            }
            if remaining == 0 {
                stack.truncate(index);
                return true;
            }
        }
        false
    }
}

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

#[derive(Debug)]
pub enum CompilableAST {
    Call { left: Box<Self>, right: Box<Self> },
    Transform { from: Pattern, to: Box<Self> },
    Const(Const),
    Tuple(Vec<Self>),
    Union(Vec<Self>),
    Pattern(Pattern),
    Bind { pattern: Pattern, value: Box<Self> },
}

#[derive(Debug)]
pub enum Pattern {
    Tuple(Vec<Self>),
    Name(String),
}

impl Pattern {
    fn get_names(&self) -> Vec<&String> {
        let mut v = Vec::new();
        self.get_names_inner(&mut v);
        v
    }
    fn get_names_inner<'a>(&'a self, v: &mut Vec<&'a String>) {
        match self {
            Self::Tuple(t) => t.iter().for_each(|p| p.get_names_inner(v)),
            Self::Name(s) => v.push(s),
        }
    }
}

struct Compiler {
    byte_code: ByteCode,
    next_register: usize,
    builtins: HashMap<String, Function>,
}

impl Compiler {
    fn new() -> Self {
        Self {
            byte_code: ByteCode::new(),
            next_register: 0,
            builtins: HashMap::new(),
        }
    }
    fn builtin_function(&mut self, name: &str) -> Option<Function> {
        if let Some(&function) = self.builtins.get(name) {
            return Some(function);
        }

        let operation = match name {
            "print" => Code::Print,
            "+" => Code::Add,
            "*" => Code::Mul,
            "-" => Code::Sub,
            "/" => Code::Dev,
            _ => return None,
        };

        let mut instructions = vec![Code::Unpack, Code::Deref];
        if matches!(operation, Code::Print) {
            instructions.extend([Code::Print, Code::Pack(0)]);
        } else {
            // Unpack puts the first operand reference on top.
            let first = self.new_register();
            let second = self.new_register();
            instructions.extend([
                Code::Unpack,
                Code::Deref,
                Code::Store(first),
                Code::Deref,
                Code::Store(second),
                Code::Push(Literal::Reference(first)),
                Code::Deref,
                Code::Push(Literal::Reference(second)),
                Code::Deref,
                operation,
            ]);
        }

        let function = self.new_function(instructions);
        self.builtins.insert(name.to_owned(), function);
        Some(function)
    }

    fn new_function(&mut self, instructions: Vec<Code>) -> Function {
        self.byte_code.0.push(instructions);
        self.byte_code.0.len() - 1
    }

    fn emit(&mut self, function: Function, code: Code) {
        self.byte_code.0.get_mut(function).unwrap().push(code);
    }

    fn new_register(&mut self) -> Reg {
        let register = self.next_register;
        self.next_register += 1;
        register
    }

    fn register_for(&mut self, name: &str, names: &mut HashMap<String, Reg>) -> Reg {
        if let Some(register) = names.get(name) {
            return register.clone();
        }
        let register = self.new_register();
        names.insert(name.to_owned(), register.clone());
        register
    }

    fn to_ref(&mut self, function: Function) {
        let register = self.new_register();
        self.emit(function, Code::Store(register.clone()));
        self.emit(function, Code::Push(Literal::Reference(register)));
    }

    fn emit_func(&mut self, function: Function, label: Function, captures: &[Reg]) {
        self.emit(function, Code::Push(Literal::Function(label)));
        for register in captures {
            self.emit(function, Code::Push(Literal::Reference(register.clone())));
            self.emit(function, Code::Deref);
        }
        self.emit(function, Code::Pack(captures.len()));
        self.emit(function, Code::Pack(2));
        self.to_ref(function);
    }

    fn emit_const(&mut self, function: Function, literal: Literal) {
        self.emit(function, Code::Push(literal));
        self.to_ref(function);
    }

    fn bind(&mut self, pattern: Pattern, function: Function, names: &mut HashMap<String, Reg>) {
        match pattern {
            Pattern::Tuple(patterns) => {
                self.emit(function, Code::Deref);
                self.emit(function, Code::Unpack);
                for pattern in patterns {
                    self.bind(pattern, function, names);
                }
            }
            Pattern::Name(name) => {
                let reg = self.register_for(&name, names);
                self.emit(function, Code::Deref);
                self.emit(function, Code::Store(reg));
            }
        }
    }

    // Every expression leaves one reference on the stack.
    fn compile_ast(
        &mut self,
        ast: CompilableAST,
        function: Function,
        names: &mut HashMap<String, Reg>,
    ) -> Result<(), CompileError> {
        Ok(match ast {
            CompilableAST::Call { left, right } => {
                if matches!(
                    left.as_ref(),
                    CompilableAST::Const(Const::Int(_) | Const::Float(_) | Const::Str(_))
                        | CompilableAST::Tuple(_)
                        | CompilableAST::Bind { .. }
                ) {
                    return Err(CompileError::NotCallable(*left));
                }
                self.compile_ast(*left, function, names)?;
                let callee = self.new_register();
                self.emit(function, Code::Deref);
                self.emit(function, Code::Store(callee.clone()));
                self.compile_ast(*right, function, names)?;
                self.emit(function, Code::Push(Literal::Reference(callee)));
                self.emit(function, Code::Deref);
                self.emit(function, Code::Unpack);
                self.emit(function, Code::Call);
                self.to_ref(function);
            }
            CompilableAST::Transform { from, to } => {
                let new_func = self.new_function(vec![Code::Unpack]);
                let mut local_names = names.clone();
                self.bind(from, new_func, &mut local_names);
                self.compile_ast(*to, new_func, &mut local_names)?;
                self.emit(new_func, Code::Deref);
                let captures = captured_registers(&self.byte_code.0[new_func], names);
                let local_captures: Vec<_> = captures.iter().map(|_| self.new_register()).collect();
                let instructions = self.byte_code.0.get_mut(new_func).unwrap();
                for instruction in instructions.iter_mut() {
                    if let Code::Push(Literal::Reference(register)) = instruction {
                        if let Some(index) = captures.iter().position(|capture| capture == register)
                        {
                            *register = local_captures[index];
                        }
                    }
                }
                // Bind captures after unpacking them, before the explicit argument.
                instructions.splice(1..1, local_captures.into_iter().map(Code::Store));
                self.emit_func(function, new_func, &captures);
            }
            CompilableAST::Const(c) => match c {
                Const::Int(i) => self.emit_const(function, Literal::Int(i)),
                Const::Float(f) => self.emit_const(function, Literal::Float(f)),
                Const::Str(_string) => todo!(),
                Const::Name(name) => match names.get(&name) {
                    Some(register) => {
                        self.emit(function, Code::Push(Literal::Reference(register.clone())))
                    }
                    None => {
                        let func = self
                            .builtin_function(&name)
                            .ok_or(CompileError::NameNotBound(name))?;
                        self.emit_func(function, func, &[]);
                    }
                },
            },
            CompilableAST::Tuple(items) => {
                let len = items.len();
                for item in items {
                    self.compile_ast(item, function, names)?;
                }
                self.emit(function, Code::Pack(len));
                self.to_ref(function);
            }
            CompilableAST::Union(items) => {
                todo!()
            }
            CompilableAST::Pattern(_) => return Err(CompileError::PatternError),
            CompilableAST::Bind { pattern, value } => {
                for n in pattern.get_names() {
                    let reg = self.register_for(n, names);
                    self.emit(function, Code::Push(Literal::Reference(reg.clone())));
                    self.emit(function, Code::Store(reg));
                }
                self.compile_ast(*value, function, names)?;
                self.bind(pattern, function, names);
                self.emit(function, Code::Pack(0));
                self.to_ref(function);
            }
        })
    }
}

fn captured_registers(instructions: &[Code], names: &HashMap<String, Reg>) -> Vec<Reg> {
    let outer_registers: HashSet<_> = names.values().collect();
    instructions
        .iter()
        .filter_map(|instruction| match instruction {
            Code::Push(Literal::Reference(register)) if outer_registers.contains(register) => {
                Some(register.clone())
            }
            _ => None,
        })
        .collect()
}

pub fn compile(code: AST) -> Result<ByteCode, CompileError> {
    let mut compiler = Compiler::new();
    compiler.byte_code.0.insert(0, Vec::new());
    compiler.compile_ast(build(code)?, 0, &mut HashMap::new())?;
    compiler.byte_code.optimize();
    Ok(compiler.byte_code)
}

fn build_pattern(code: AST) -> Result<Pattern, CompileError> {
    Ok(match code.value {
        ASTKind::Const(Const::Name(n)) => Pattern::Name(n),
        ASTKind::Tuple(t) => Pattern::Tuple(
            t.into_iter()
                .map(|t| build_pattern(t))
                .collect::<Result<_, _>>()?,
        ),
        _ => return Err(CompileError::PatternError),
    })
}

fn with_builtins(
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
    with_builtins(code, |code| {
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
