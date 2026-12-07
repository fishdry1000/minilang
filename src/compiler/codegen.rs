use std::collections::{HashMap, HashSet};

use crate::compiler::{
    ByteCode, Code, Function, Literal, NEXT_ADDRESS, Reg, RegisterAllocator, SAVED_BASE,
    builtin_operation,
    lowering::{ASTId, Capture, LoweredASTKind, LoweredASTManager},
};

pub(super) struct Compiler {
    byte_code: ByteCode,
    ra: RegisterAllocator,
    manager: LoweredASTManager,
    registers: HashMap<ASTId, Reg>,
    builtins: HashMap<String, Function>,
}

impl Compiler {
    fn new(manager: LoweredASTManager) -> Self {
        Self {
            byte_code: ByteCode::default(),
            ra: RegisterAllocator::new(),
            manager,
            registers: HashMap::new(),
            builtins: HashMap::new(),
        }
    }

    fn get_reg(&mut self, ast: ASTId) -> Reg {
        *self
            .registers
            .entry(ast)
            .or_insert_with(|| self.ra.new_register())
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
            let argument = self.ra.new_register();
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
        for &capture in captures {
            let reg = self.get_reg(capture.origin);
            self.load(function, reg);
        }
        self.allocate(function, captures.len() + 1);
        self.allocate(function, 1);
    }

    fn bind(&mut self, pattern: ASTId, function: Function) {
        let pattern = self.manager.get_node(pattern);
        let reg = self.get_reg(pattern.id);
        self.emit(function, Code::Deref);
        match pattern.kind {
            LoweredASTKind::Tuple(patterns) => {
                self.store(function, reg);
                for (index, pattern) in patterns.into_iter().enumerate() {
                    self.load_field(function, reg, index);
                    self.bind(pattern, function);
                }
            }
            LoweredASTKind::Parameter => self.store(function, reg),
            _ => unreachable!("lowering guarantees a pattern"),
        }
    }

    // Every expression leaves one reference on the stack.
    fn compile_ast(&mut self, ast: ASTId, function: Function) {
        let ast = self.manager.get_node(ast);
        match ast.kind {
            LoweredASTKind::Call { callee, argument } => {
                self.compile_ast(argument, function);
                self.compile_ast(callee, function);
                self.emit(function, Code::Deref);
                self.store(function, SAVED_BASE);
                self.load(function, SAVED_BASE);
                self.load_field(function, SAVED_BASE, 0);
                self.emit(function, Code::Call);
                self.allocate(function, 1);
            }
            LoweredASTKind::Transform {
                parameter,
                body,
                captures,
            } => {
                let new_func = self.new_function(Vec::new());
                self.store(new_func, SAVED_BASE);
                for (index, &capture) in captures.iter().enumerate() {
                    self.load_field(new_func, SAVED_BASE, index + 1);
                    let reg = self.get_reg(capture.fake_parameter);
                    self.store(new_func, reg);
                }
                self.bind(parameter, new_func);
                self.compile_ast(body, new_func);
                self.emit(new_func, Code::Deref);
                self.emit_func(function, new_func, &captures);
            }
            LoweredASTKind::Literal(literal) => self.emit_const(function, literal),
            LoweredASTKind::Parameter | LoweredASTKind::FakeParameter => {
                let reg = self.get_reg(ast.id);
                self.emit(function, Code::Push(Literal::Reference(reg)));
            }
            LoweredASTKind::Builtin(name) => {
                let builtin = self.builtin_function(&name).unwrap();
                self.emit_func(function, builtin, &[]);
            }
            LoweredASTKind::Tuple(items) => {
                let len = items.len();
                for item in items {
                    self.compile_ast(item, function);
                }
                self.allocate(function, len);
                self.allocate(function, 1);
            }
            LoweredASTKind::Union {
                value,
                index,
                len: _,
            } => {
                self.emit(function, Code::Push(Literal::Int(index as i64)));
                self.compile_ast(value, function);
                self.allocate(function, 2);
                self.allocate(function, 1);
            }
            LoweredASTKind::Bind { pattern, value } => {
                self.set(function, pattern);
                self.compile_ast(value, function);
                self.bind(pattern, function);
                self.allocate(function, 0);
                self.allocate(function, 1);
            }
        }
    }

    fn set(&mut self, function: Function, pattern: ASTId) {
        let pattern = self.manager.get_node(pattern);
        match pattern.kind {
            LoweredASTKind::Tuple(items) => {
                items.iter().for_each(|&item| self.set(function, item));
            }
            LoweredASTKind::Parameter => {
                let reg = self.get_reg(pattern.id);
                self.emit(function, Code::Push(Literal::Reference(reg)));
                self.store(function, reg);
            }
            _ => unreachable!("lowering guarantees a pattern"),
        }
    }
}

pub(super) fn compile(code: LoweredASTManager) -> ByteCode {
    let root = code.get_root();
    let mut compiler = Compiler::new(code);
    let entry = compiler.new_function(Vec::new());
    compiler.compile_ast(root, entry);

    // Dynamic allocations start after all registers assigned during compilation.
    compiler.byte_code.0[entry].splice(
        ..0,
        [
            Code::Push(Literal::Int(compiler.ra.get_next() as i64)),
            Code::Push(Literal::Reference(NEXT_ADDRESS)),
            Code::Store,
        ],
    );

    compiler.byte_code
}
