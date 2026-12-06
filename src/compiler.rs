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

enum ResolvedAST {
    Call {
        callee: Box<Self>,
        argument: Box<Self>,
    },
    Transform {
        parameter: ResolvedPattern,
        body: Box<Self>,
        captures: Vec<Capture>,
    },
    Literal(Literal),
    Reference(Reg),
    Builtin(String),
    Tuple(Vec<Self>),
    Union {
        value: Box<Self>,
        index: usize,
        len: usize,
    },
    Bind {
        pattern: ResolvedPattern,
        initializers: Vec<(Reg, Reg)>,
        value: Box<Self>,
    },
}

enum ResolvedPattern {
    Tuple(Vec<Self>),
    Register(Reg),
}

impl ResolvedPattern {
    fn resolve(
        pattern: AST,
        register_for: &mut impl FnMut(String) -> Reg,
    ) -> Result<Self, CompileError> {
        Ok(match pattern.value {
            ASTKind::Tuple(items) => Self::Tuple(
                items
                    .into_iter()
                    .map(|item| Self::resolve(item, register_for))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Const(Const::Name(name)) => Self::Register(register_for(name)),
            _ => return Err(CompileError::PatternError),
        })
    }
}

struct Capture {
    source: Reg,
    local: Reg,
}

#[derive(Default)]
struct Scope {
    bindings: HashMap<String, Reg>,
    outer_registers: HashSet<Reg>,
    captures: Vec<Capture>,
}

impl Scope {
    fn child(&self) -> Self {
        Self {
            bindings: self.bindings.clone(),
            outer_registers: self.bindings.values().copied().collect(),
            captures: Vec::new(),
        }
    }

    fn binding(&mut self, name: String, compiler: &mut Compiler) -> Reg {
        *self
            .bindings
            .entry(name)
            .or_insert_with(|| compiler.new_register())
    }

    fn read(&mut self, register: Reg, compiler: &mut Compiler) -> Reg {
        if !self.outer_registers.contains(&register) {
            return register;
        }
        if let Some(capture) = self
            .captures
            .iter()
            .find(|capture| capture.source == register)
        {
            return capture.local;
        }

        let local = compiler.new_register();
        self.captures.push(Capture {
            source: register,
            local,
        });
        local
    }
}

const NEXT_ADDRESS: Reg = 0;
const SAVED_BASE: Reg = 1;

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

struct Compiler {
    byte_code: ByteCode,
    next_register: Reg,
    builtins: HashMap<String, Function>,
}

impl Compiler {
    fn new() -> Self {
        Self {
            byte_code: ByteCode::new(),
            next_register: SAVED_BASE + 1,
            builtins: HashMap::new(),
        }
    }

    fn builtin_function(&mut self, name: &str) -> Option<Function> {
        if let Some(&function) = self.builtins.get(name) {
            return Some(function);
        }

        let operation = builtin_operation(name)?;

        let function = self.new_function(Vec::new());
        // The stack contains the argument reference and then the closure base.
        self.store(function, SAVED_BASE);
        self.emit(function, Code::Deref);
        if matches!(operation, Code::Print) {
            self.emit(function, Code::Print);
            self.allocate(function, 0);
        } else {
            let argument = self.new_register();
            self.store(function, argument);
            for offset in 0..2 {
                self.load_field(function, argument, offset);
                self.emit(function, Code::Deref);
            }
            self.emit(function, operation);
        }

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

    fn store(&mut self, function: Function, register: Reg) {
        self.emit(function, Code::Push(Literal::Reference(register)));
        self.emit(function, Code::Store);
    }

    fn load(&mut self, function: Function, register: Reg) {
        self.emit(function, Code::Push(Literal::Reference(register)));
        self.emit(function, Code::Deref);
    }

    fn field_address(&mut self, function: Function, base: Reg, offset: usize) {
        self.load(function, base);
        if offset != 0 {
            self.emit(function, Code::Push(Literal::Int(offset as i64)));
            self.emit(function, Code::Add);
        }
    }

    fn load_field(&mut self, function: Function, base: Reg, offset: usize) {
        self.field_address(function, base, offset);
        self.emit(function, Code::Deref);
    }

    // Move the fields from the stack into consecutive slots and leave their base.
    fn allocate(&mut self, function: Function, len: usize) {
        if len == 0 {
            // The empty tuple has no fields. Its value is represented by zero.
            self.emit(function, Code::Push(Literal::Int(0)));
            return;
        }

        self.load(function, NEXT_ADDRESS);
        self.store(function, SAVED_BASE);
        self.load(function, SAVED_BASE);
        self.emit(function, Code::Push(Literal::Int(len as i64)));
        self.emit(function, Code::Add);
        self.store(function, NEXT_ADDRESS);

        for offset in (0..len).rev() {
            self.field_address(function, SAVED_BASE, offset);
            self.emit(function, Code::Store);
        }
        self.load(function, SAVED_BASE);
    }

    fn emit_const(&mut self, function: Function, literal: Literal) {
        self.emit(function, Code::Push(literal));
        self.allocate(function, 1);
    }

    fn emit_func(&mut self, function: Function, label: Function, captures: &[Capture]) {
        self.emit(function, Code::Push(Literal::Function(label)));
        for capture in captures {
            self.load(function, capture.source);
        }
        self.allocate(function, captures.len() + 1);
        self.allocate(function, 1);
    }

    fn bind(&mut self, pattern: ResolvedPattern, function: Function) {
        self.emit(function, Code::Deref);
        match pattern {
            ResolvedPattern::Tuple(patterns) => {
                let base = self.new_register();
                self.store(function, base);
                for (index, pattern) in patterns.into_iter().enumerate() {
                    self.load_field(function, base, index);
                    self.bind(pattern, function);
                }
            }
            ResolvedPattern::Register(register) => self.store(function, register),
        }
    }

    fn resolve(&mut self, ast: AST, scope: &mut Scope) -> Result<ResolvedAST, CompileError> {
        Ok(match ast.value {
            ASTKind::Call { left, right } => return self.resolve_call(*left, *right, scope),
            ASTKind::Const(value) => match value {
                Const::Int(value) => ResolvedAST::Literal(Literal::Int(value)),
                Const::Float(value) => ResolvedAST::Literal(Literal::Float(value)),
                Const::Str(_) => todo!(),
                Const::Name(name) => match scope.bindings.get(&name) {
                    Some(&register) => ResolvedAST::Reference(scope.read(register, self)),
                    None if builtin_operation(&name).is_some() => ResolvedAST::Builtin(name),
                    None => return Err(CompileError::NameNotBound(name)),
                },
            },
            ASTKind::Tuple(items) => ResolvedAST::Tuple(
                items
                    .into_iter()
                    .map(|item| self.resolve(item, scope))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Union { value, index, len } => ResolvedAST::Union {
                value: Box::new(self.resolve(*value, scope)?),
                index,
                len,
            },
        })
    }

    fn resolve_call(
        &mut self,
        callee: AST,
        argument: AST,
        scope: &mut Scope,
    ) -> Result<ResolvedAST, CompileError> {
        if let ASTKind::Const(Const::Name(name)) = &callee.value {
            match name.as_str() {
                "$" => return Err(CompileError::PatternError),
                "->" => {
                    let [parameter, body] = pattern_and_value(argument)?;
                    return self.resolve_transform(parameter, body, scope);
                }
                "=" => {
                    let [pattern, value] = pattern_and_value(argument)?;
                    return self.resolve_bind(pattern, value, scope);
                }
                _ => {}
            }
        }

        let argument = Box::new(self.resolve(argument, scope)?);
        let callee = Box::new(self.resolve(callee, scope)?);
        Ok(ResolvedAST::Call { callee, argument })
    }

    fn resolve_transform(
        &mut self,
        parameter: AST,
        body: AST,
        scope: &mut Scope,
    ) -> Result<ResolvedAST, CompileError> {
        let mut local = scope.child();
        let parameter = ResolvedPattern::resolve(parameter, &mut |name| local.binding(name, self))?;
        let body = Box::new(self.resolve(body, &mut local)?);
        let mut captures = local.captures;
        for capture in &mut captures {
            capture.source = scope.read(capture.source, self);
        }
        Ok(ResolvedAST::Transform {
            parameter,
            body,
            captures,
        })
    }

    fn resolve_bind(
        &mut self,
        pattern: AST,
        value: AST,
        scope: &mut Scope,
    ) -> Result<ResolvedAST, CompileError> {
        let mut initializers = Vec::new();
        let pattern = ResolvedPattern::resolve(pattern, &mut |name| {
            let target = scope.binding(name, self);
            // Seed the binding before resolving its value, allowing recursive references.
            initializers.push((scope.read(target, self), target));
            target
        })?;
        let value = Box::new(self.resolve(value, scope)?);
        Ok(ResolvedAST::Bind {
            pattern,
            initializers,
            value,
        })
    }

    // Every expression leaves one reference on the stack.
    fn compile_ast(&mut self, ast: ResolvedAST, function: Function) {
        match ast {
            ResolvedAST::Call { callee, argument } => {
                self.compile_ast(*argument, function);
                self.compile_ast(*callee, function);
                self.emit(function, Code::Deref);
                self.store(function, SAVED_BASE);
                self.load(function, SAVED_BASE);
                self.load_field(function, SAVED_BASE, 0);
                self.emit(function, Code::Call);
                self.allocate(function, 1);
            }
            ResolvedAST::Transform {
                parameter,
                body,
                captures,
            } => {
                let new_func = self.new_function(Vec::new());
                self.store(new_func, SAVED_BASE);
                for (index, capture) in captures.iter().enumerate() {
                    self.load_field(new_func, SAVED_BASE, index + 1);
                    self.store(new_func, capture.local);
                }
                self.bind(parameter, new_func);
                self.compile_ast(*body, new_func);
                self.emit(new_func, Code::Deref);
                self.emit_func(function, new_func, &captures);
            }
            ResolvedAST::Literal(literal) => self.emit_const(function, literal),
            ResolvedAST::Reference(register) => {
                self.emit(function, Code::Push(Literal::Reference(register)));
            }
            ResolvedAST::Builtin(name) => {
                let builtin = self.builtin_function(&name).unwrap();
                self.emit_func(function, builtin, &[]);
            }
            ResolvedAST::Tuple(items) => {
                let len = items.len();
                for item in items {
                    self.compile_ast(item, function);
                }
                self.allocate(function, len);
                self.allocate(function, 1);
            }
            ResolvedAST::Union {
                value,
                index,
                len: _,
            } => {
                self.emit(function, Code::Push(Literal::Int(index as i64)));
                self.compile_ast(*value, function);
                self.allocate(function, 2);
                self.allocate(function, 1);
            }
            ResolvedAST::Bind {
                pattern,
                initializers,
                value,
            } => {
                for (source, target) in initializers {
                    self.emit(function, Code::Push(Literal::Reference(source)));
                    self.store(function, target);
                }
                self.compile_ast(*value, function);
                self.bind(pattern, function);
                self.allocate(function, 0);
                self.allocate(function, 1);
            }
        }
    }
}

pub fn compile(code: AST) -> Result<ByteCode, CompileError> {
    let mut compiler = Compiler::new();
    let entry = compiler.new_function(Vec::new());
    let ast = compiler.resolve(code, &mut Scope::default())?;
    compiler.compile_ast(ast, entry);

    // Dynamic allocations start after all registers assigned during compilation.
    compiler.byte_code.0[entry].splice(
        ..0,
        [
            Code::Push(Literal::Int(compiler.next_register as i64)),
            Code::Push(Literal::Reference(NEXT_ADDRESS)),
            Code::Store,
        ],
    );
    Ok(compiler.byte_code)
}

fn pattern_and_value(argument: AST) -> Result<[AST; 2], CompileError> {
    match argument.value {
        ASTKind::Tuple(items) if items.len() == 2 => Ok(items.try_into().unwrap()),
        received => Err(CompileError::UnexpectType { received }),
    }
}
