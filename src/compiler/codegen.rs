use std::collections::{BTreeSet, HashMap};

use crate::compiler::{
    Address, AddressAllocator, Builtin, ByteCode, CALL_ARGUMENT, COMMON_DATA_START, Code, Function,
    Literal, NEXT_ADDRESS, SAVED_BASE,
    lowering::{ASTId, Capture, LoweredASTKind, LoweredASTManager},
};

pub(super) struct Compiler {
    byte_code: ByteCode,
    ra: AddressAllocator,
    manager: LoweredASTManager,
    addresses: HashMap<ASTId, Address>,
    locals: Vec<BTreeSet<Address>>,
    builtins: HashMap<Builtin, Function>,
    tuple_entry: Option<Function>,
    union_entry: Option<Function>,
}

const TUPLE_FIELDS_START: usize = 1;
const UNION_INDEX: usize = 1;
const UNION_PAYLOAD: usize = 2;

#[derive(Clone, Copy)]
enum Aggregate {
    Tuple,
    Union,
}

impl Compiler {
    fn new(manager: LoweredASTManager) -> Self {
        Self {
            byte_code: ByteCode::default(),
            ra: AddressAllocator::new(),
            manager,
            addresses: HashMap::new(),
            locals: Vec::new(),
            builtins: HashMap::new(),
            tuple_entry: None,
            union_entry: None,
        }
    }

    fn get_addr(&mut self, ast: ASTId) -> Address {
        *self
            .addresses
            .entry(ast)
            .or_insert_with(|| self.ra.new_address())
    }

    fn builtin_function(&mut self, builtin: Builtin) -> Option<Function> {
        if let Some(&function) = self.builtins.get(&builtin) {
            return Some(function);
        }

        let operation = match builtin {
            Builtin::Print => Code::Print,
            Builtin::Add => Code::Add,
            Builtin::Mul => Code::Mul,
            Builtin::Sub => Code::Sub,
            Builtin::Dev => Code::Dev,
        };

        let function = self.new_function(Vec::new());
        // The stack contains the argument reference and then the closure base.
        self.store(function, SAVED_BASE);
        self.emit(function, Code::Deref);
        if matches!(operation, Code::Print) {
            self.emit(function, Code::Print);
            self.allocate(function, 0);
        } else {
            let argument = self.ra.new_address();
            self.store(function, argument);
            for index in 0..2 {
                self.load_field(function, argument, TUPLE_FIELDS_START + index);
                self.emit(function, Code::Deref);
            }
            self.emit(function, operation);
        }

        self.builtins.insert(builtin, function);
        Some(function)
    }

    fn aggregate_entry(&mut self, kind: Aggregate) -> Function {
        let entry = match kind {
            Aggregate::Tuple => self.tuple_entry,
            Aggregate::Union => self.union_entry,
        };
        if let Some(entry) = entry {
            return entry;
        }

        let function = self.new_function(Vec::new());
        // The aggregate's first slot is its entry point, just as for a closure.
        let callee = self.ra.new_address();
        let argument = self.ra.new_address();
        self.store(function, callee);
        self.emit(function, Code::Deref);
        self.store(function, argument);
        match kind {
            Aggregate::Tuple => {
                self.load_field(function, argument, UNION_PAYLOAD);
                self.load_selected_field(function, callee, argument);
                self.tuple_entry = Some(function);
            }
            Aggregate::Union => {
                self.load_selected_field(function, argument, callee);
                self.load_field(function, callee, UNION_PAYLOAD);
                self.union_entry = Some(function);
            }
        }
        self.emit_call(function);
        self.emit(function, Code::Deref);
        function
    }

    fn load_selected_field(&mut self, function: Function, tuple: Address, union: Address) {
        self.field_address(function, tuple, TUPLE_FIELDS_START);
        self.load_field(function, union, UNION_INDEX);
        self.emit(function, Code::Add);
        self.emit(function, Code::Deref);
    }

    fn new_function(&mut self, instructions: Vec<Code>) -> Function {
        self.byte_code.0.push(instructions);
        self.locals.push(BTreeSet::new());
        self.byte_code.0.len() - 1
    }

    fn emit(&mut self, function: Function, code: Code) {
        self.byte_code.0.get_mut(function).unwrap().push(code);
    }

    fn store(&mut self, function: Function, addr: Address) {
        if addr >= COMMON_DATA_START {
            self.locals[function].insert(addr);
        }
        self.emit(function, Code::Push(Literal::Address(addr)));
        self.emit(function, Code::Store);
    }

    fn load(&mut self, function: Function, addr: Address) {
        self.emit(function, Code::Push(Literal::Address(addr)));
        self.emit(function, Code::Deref);
    }

    fn field_address(&mut self, function: Function, base: Address, offset: usize) {
        self.load(function, base);
        if offset != 0 {
            self.emit(function, Code::Push(Literal::Int(offset as i64)));
            self.emit(function, Code::Add);
        }
    }

    fn load_field(&mut self, function: Function, base: Address, offset: usize) {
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
        self.advance_heap(function, len);

        for offset in (0..len).rev() {
            self.field_address(function, SAVED_BASE, offset);
            self.emit(function, Code::Store);
        }
        self.load(function, SAVED_BASE);
    }

    fn advance_heap(&mut self, function: Function, len: usize) {
        self.load(function, NEXT_ADDRESS);
        self.emit(function, Code::Push(Literal::Int(len as i64)));
        self.emit(function, Code::Add);
        self.store(function, NEXT_ADDRESS);
    }

    fn emit_call(&mut self, function: Function) {
        self.emit(function, Code::Deref);
        self.store(function, SAVED_BASE);
        self.store(function, CALL_ARGUMENT);

        // A reentrant call can overwrite the caller's static slots.
        let locals: Vec<_> = self.locals[function].iter().copied().collect();
        for &slot in &locals {
            self.load(function, slot);
        }
        self.load(function, CALL_ARGUMENT);
        self.load(function, SAVED_BASE);
        self.load_field(function, SAVED_BASE, 0);
        self.emit(function, Code::Call);
        self.store(function, SAVED_BASE);
        for slot in locals.into_iter().rev() {
            self.store(function, slot);
        }
        self.load(function, SAVED_BASE);
        self.allocate(function, 1);
    }

    fn emit_const(&mut self, function: Function, literal: Literal) {
        self.emit(function, Code::Push(literal));
        self.allocate(function, 1);
    }

    fn emit_func(&mut self, function: Function, label: Function, captures: &[Capture]) {
        self.emit(function, Code::Push(Literal::Function(label)));
        for &capture in captures {
            let addr = self.get_addr(capture.origin);
            self.load(function, addr);
        }
        self.allocate(function, captures.len() + 1);
        self.allocate(function, 1);
    }

    fn bind(&mut self, pattern: ASTId, function: Function) {
        let pattern = self.manager.get_node(pattern);
        let addr = self.get_addr(pattern.id);
        self.emit(function, Code::Deref);
        match pattern.kind {
            LoweredASTKind::Tuple(patterns) => {
                self.store(function, addr);
                for (index, pattern) in patterns.into_iter().enumerate() {
                    self.load_field(function, addr, TUPLE_FIELDS_START + index);
                    self.bind(pattern, function);
                }
            }
            LoweredASTKind::Parameter(_) => {
                self.load(function, addr);
                self.emit(function, Code::Store);
            }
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
                self.emit_call(function);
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
                    let addr = self.get_addr(capture.fake_parameter);
                    self.store(new_func, addr);
                }
                self.initialize_bindings(parameter, new_func);
                self.bind(parameter, new_func);
                self.compile_ast(body, new_func);
                self.emit(new_func, Code::Deref);
                self.emit_func(function, new_func, &captures);
            }
            LoweredASTKind::Literal(literal) => self.emit_const(function, literal),
            LoweredASTKind::Parameter(_) | LoweredASTKind::FakeParameter { .. } => {
                let addr = self.get_addr(ast.id);
                self.load(function, addr);
            }
            LoweredASTKind::Reference { slot, .. } => {
                let addr = self.get_addr(slot);
                self.load(function, addr);
            }
            LoweredASTKind::Builtin(builtin) => {
                let builtin = self.builtin_function(builtin).unwrap();
                self.emit_func(function, builtin, &[]);
            }
            LoweredASTKind::Tuple(items) => {
                let slots = if items.is_empty() {
                    0
                } else {
                    let entry = self.aggregate_entry(Aggregate::Tuple);
                    self.emit(function, Code::Push(Literal::Function(entry)));
                    TUPLE_FIELDS_START + items.len()
                };
                for item in items {
                    self.compile_ast(item, function);
                }
                self.allocate(function, slots);
                self.allocate(function, 1);
            }
            LoweredASTKind::Union {
                value,
                index,
                len: _,
            } => {
                let entry = self.aggregate_entry(Aggregate::Union);
                self.emit(function, Code::Push(Literal::Function(entry)));
                self.emit(function, Code::Push(Literal::Int(index as i64)));
                self.compile_ast(value, function);
                self.allocate(function, UNION_PAYLOAD + 1);
                self.allocate(function, 1);
            }
            LoweredASTKind::Bind { pattern, value } => {
                self.initialize_bindings(pattern, function);
                self.compile_ast(value, function);
                self.bind(pattern, function);
                self.allocate(function, 0);
                self.allocate(function, 1);
            }
        }
    }

    // Closures and tuples can retain these addresses after the frame returns.
    fn initialize_bindings(&mut self, pattern: ASTId, function: Function) {
        let pattern = self.manager.get_node(pattern);
        match pattern.kind {
            LoweredASTKind::Tuple(items) => {
                for item in items {
                    self.initialize_bindings(item, function);
                }
            }
            LoweredASTKind::Parameter(_) => {
                let addr = self.get_addr(pattern.id);
                self.load(function, NEXT_ADDRESS);
                self.advance_heap(function, 1);
                self.store(function, addr);
                // Materialize the binding before its initializer can read it.
                self.emit(function, Code::Push(Literal::Int(0)));
                self.load(function, addr);
                self.emit(function, Code::Store);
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

    // Dynamic allocations start after all addresses assigned during compilation.
    compiler.byte_code.0[entry].splice(
        ..0,
        [
            Code::Push(Literal::Int(compiler.ra.get_next() as i64)),
            Code::Push(Literal::Address(NEXT_ADDRESS)),
            Code::Store,
        ],
    );

    compiler.byte_code
}
