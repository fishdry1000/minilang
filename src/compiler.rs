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
    Store(String),
    Pack(usize),
    Deref,
    Unpack,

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
            Code::Store(v) => write!(f, "store  {v}"),
            Code::Pack(v) => write!(f, "pack   {v}"),
            Code::Deref => write!(f, "deref"),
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
    Function(String),
    Reference(String),
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Int(i) => write!(f, "i {i}"),
            Literal::String(s) => write!(f, "s {s}"),
            Literal::Float(fl) => write!(f, "f {fl}"),
            Literal::Function(label) => write!(f, "@ {label}"),
            Literal::Reference(register) => write!(f, "& {register}"),
        }
    }
}

pub struct ByteCode(HashMap<String, Vec<Code>>);

impl ByteCode {
    fn new() -> Self {
        ByteCode(HashMap::new())
    }

    fn clean(&mut self) {
        for codes in self.0.values_mut() {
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

    fn remove_stack_value(
        stack: &mut Vec<Code>,
        reference_counts: &HashMap<String, usize>,
    ) -> bool {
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
}

fn builtin_instruction(s: &str) -> Option<Code> {
    Some(match s {
        "+" => Code::Add,
        "*" => Code::Mul,
        "-" => Code::Sub,
        "/" => Code::Dev,
        _ => return None,
    })
}

impl Compiler {
    fn new_function(&mut self, instructions: Vec<Code>) -> String {
        let label = format!("func_{}", self.byte_code.0.len() - 1);
        self.byte_code.0.insert(label.clone(), instructions);
        label
    }

    fn emit(&mut self, function: &str, code: Code) {
        self.byte_code.0.get_mut(function).unwrap().push(code);
    }

    fn new_register(&mut self) -> String {
        let register = format!("reg{}", self.next_register);
        self.next_register += 1;
        register
    }

    fn register_for(&mut self, name: &str, names: &mut HashMap<String, String>) -> String {
        if let Some(register) = names.get(name) {
            return register.clone();
        }
        let register = self.new_register();
        names.insert(name.to_owned(), register.clone());
        register
    }

    fn to_ref(&mut self, function: &str) {
        let register = self.new_register();
        self.emit(function, Code::Store(register.clone()));
        self.emit(function, Code::Push(Literal::Reference(register)));
    }

    fn emit_func(&mut self, function: &str, label: String, captures: &[String]) {
        self.emit(function, Code::Push(Literal::Function(label)));
        for register in captures {
            self.emit(function, Code::Push(Literal::Reference(register.clone())));
        }
        self.emit(function, Code::Pack(captures.len()));
        self.emit(function, Code::Pack(2));
        self.to_ref(function);
    }

    fn emit_const(&mut self, function: &str, literal: Literal) {
        self.emit(function, Code::Push(literal));
        self.to_ref(function);
    }

    fn bind(&mut self, pattern: Pattern, function: &str, names: &mut HashMap<String, String>) {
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
                self.emit(function, Code::Store(reg));
            }
        }
    }

    // Every expression leaves one value on the stack.
    fn compile_ast(
        &mut self,
        ast: CompilableAST,
        function: &str,
        names: &mut HashMap<String, String>,
    ) -> Result<(), CompileError> {
        Ok(match ast {
            CompilableAST::Call { left, right } => {
                let builtin = match left.as_ref() {
                    CompilableAST::Const(Const::Name(name)) if !names.contains_key(name) => {
                        builtin_instruction(name)
                    }
                    _ => None,
                };
                if let Some(instruction) = builtin {
                    self.compile_ast(*right, function, names)?;
                    self.emit(function, Code::Deref);
                    self.emit(function, Code::Unpack);
                    self.emit(function, Code::Deref);
                    self.emit(function, Code::Deref);
                    self.emit(function, instruction);
                    self.to_ref(function);
                    return Ok(());
                }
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
                self.emit(function, Code::Store(callee.clone()));
                self.compile_ast(*right, function, names)?;
                self.emit(function, Code::Push(Literal::Reference(callee)));
                self.emit(function, Code::Deref);
                self.emit(function, Code::Unpack);
                self.emit(function, Code::Call);
                self.to_ref(function);
            }
            CompilableAST::Transform { from, to } => {
                let label = self.new_function(vec![Code::Unpack]);
                let mut local_names = names.clone();
                self.bind(from, &label, &mut local_names);
                self.compile_ast(*to, &label, &mut local_names)?;
                let instructions = self.byte_code.0.get_mut(&label).unwrap();
                let captures = captured_registers(instructions, names);
                // Bind the captures immediately after unpacking them, before the explicit argument.
                instructions.splice(1..1, captures.iter().cloned().map(Code::Store));
                self.emit_func(function, label, &captures);
            }
            CompilableAST::Const(c) => match c {
                Const::Int(i) => self.emit_const(function, Literal::Int(i)),
                Const::Float(f) => self.emit_const(function, Literal::Float(f)),
                Const::Str(string) => self.emit_const(function, Literal::String(string)),
                Const::Name(name) => match names.get(&name) {
                    Some(register) => {
                        self.emit(function, Code::Push(Literal::Reference(register.clone())))
                    }
                    None => {
                        let instruction =
                            builtin_instruction(&name).ok_or(CompileError::NameNotBound(name))?;
                        let label = self.new_function(vec![
                            Code::Unpack,
                            Code::Deref,
                            Code::Unpack,
                            Code::Deref,
                            Code::Deref,
                            instruction,
                        ]);
                        self.emit_func(function, label, &[]);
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

fn captured_registers(instructions: &[Code], names: &HashMap<String, String>) -> Vec<String> {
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
    let mut compiler = Compiler {
        byte_code: ByteCode::new(),
        next_register: 0,
    };
    compiler.byte_code.0.insert("main".into(), Vec::new());
    compiler.compile_ast(build(code)?, "main", &mut HashMap::new())?;
    compiler.byte_code.clean();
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
