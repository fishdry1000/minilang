use std::collections::{BTreeSet, HashMap, HashSet};

use crate::compiler::{
    Address, AddressAllocator, ArithmeticOp, Builtin, ByteCode, CALL_ARGUMENT, CALL_TYPE,
    COMMON_DATA_START, Code, FLOAT_TYPE, Function, INT_TYPE, Literal, NEXT_ADDRESS, SAVED_BASE,
    lowering::{ASTId, Capture, LoweredASTKind, LoweredASTManager, TypeId, TypeNode},
};

#[derive(Clone)]
struct TypeLocation {
    base: Address,
    path: Vec<usize>,
}

#[derive(Default, Clone)]
struct TypeContext {
    locations: HashMap<TypeId, TypeLocation>,
    specializations: HashMap<TypeId, bool>,
}

pub(super) struct Compiler {
    byte_code: ByteCode,
    ra: AddressAllocator,
    manager: LoweredASTManager,
    addresses: HashMap<ASTId, Address>,
    locals: Vec<BTreeSet<Address>>,
    builtins: HashMap<(Builtin, Option<bool>), Function>,
    function_tables: Vec<(Address, Vec<Function>)>,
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
            function_tables: Vec::new(),
        }
    }

    fn get_addr(&mut self, ast: ASTId) -> Address {
        *self
            .addresses
            .entry(ast)
            .or_insert_with(|| self.ra.new_address())
    }

    fn builtin_function(&mut self, builtin: Builtin, float: Option<bool>) -> Function {
        if let Some(&function) = self.builtins.get(&(builtin, float)) {
            return function;
        }

        let function = if let Some(float) = float {
            let function = self.new_function(Vec::new());
            self.store(function, SAVED_BASE);
            self.store(function, CALL_TYPE);
            self.emit(function, Code::Deref);
            if matches!(builtin, Builtin::Print) {
                self.emit(function, Self::numeric_instruction(builtin, float));
                self.allocate(function, 0);
            } else {
                let argument = self.ra.new_address();
                self.store(function, argument);
                for offset in 0..2 {
                    self.load_field(function, argument, offset);
                    self.emit(function, Code::Deref);
                }
                self.emit(function, Self::numeric_instruction(builtin, float));
            }
            function
        } else {
            let integer = self.builtin_function(builtin, Some(false));
            let float = self.builtin_function(builtin, Some(true));
            let child = match builtin {
                Builtin::Print => 1,
                Builtin::Arithmetic(_) => 2,
            };
            self.specialization_entry(&[vec![child]], vec![integer, float])
        };
        self.builtins.insert((builtin, float), function);
        function
    }

    fn numeric_instruction(builtin: Builtin, float: bool) -> Code {
        match (builtin, float) {
            (Builtin::Print, false) => Code::Print,
            (Builtin::Print, true) => Code::PrintFloat,
            (Builtin::Arithmetic(ArithmeticOp::Add), false) => Code::Add,
            (Builtin::Arithmetic(ArithmeticOp::Add), true) => Code::AddFloat,
            (Builtin::Arithmetic(ArithmeticOp::Sub), false) => Code::Sub,
            (Builtin::Arithmetic(ArithmeticOp::Sub), true) => Code::SubFloat,
            (Builtin::Arithmetic(ArithmeticOp::Mul), false) => Code::Mul,
            (Builtin::Arithmetic(ArithmeticOp::Mul), true) => Code::MulFloat,
            (Builtin::Arithmetic(ArithmeticOp::Div), false) => Code::Dev,
            (Builtin::Arithmetic(ArithmeticOp::Div), true) => Code::DivFloat,
        }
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

    fn load_type(&mut self, function: Function, base: Address, path: &[usize]) {
        self.load(function, base);
        for &offset in path {
            self.emit(function, Code::Push(Literal::Int(offset as i64)));
            self.emit(function, Code::Add);
            self.emit(function, Code::Deref);
        }
    }

    // The caller supplies the resolved function type as a graph of ordinary heap words.
    // Each node starts with the numeric choice (Int = 0, Float = 1), then its children.
    fn emit_type(
        &mut self,
        function: Function,
        ty: TypeId,
        context: &TypeContext,
        allocated: &mut HashMap<TypeId, Address>,
    ) {
        let (ty, node) = self.manager.resolved_type(ty);
        let number = match &node {
            Some(TypeNode::Scalar(id)) => Some(*id == TypeId::Float),
            _ => context.specializations.get(&ty).copied(),
        };
        if let Some(float) = number {
            let address = if float { FLOAT_TYPE } else { INT_TYPE };
            self.emit(function, Code::Push(Literal::Address(address)));
        } else if let Some(location) = context.locations.get(&ty) {
            self.load_type(function, location.base, &location.path);
        } else if let Some(&address) = allocated.get(&ty) {
            self.load(function, address);
        } else {
            let children = node.as_ref().map(TypeNode::children).unwrap_or_default();
            if children.is_empty() {
                self.emit(function, Code::Push(Literal::Address(INT_TYPE)));
                return;
            }
            let address = self.ra.new_address();
            allocated.insert(ty, address);
            self.load(function, NEXT_ADDRESS);
            self.store(function, address);
            self.advance_heap(function, children.len() + 1);
            self.emit(function, Code::Push(Literal::Int(0)));
            self.load(function, address);
            self.emit(function, Code::Store);
            for (index, child) in children.into_iter().enumerate() {
                self.emit_type(function, child, context, allocated);
                self.field_address(function, address, index + 1);
                self.emit(function, Code::Store);
            }
            self.load(function, address);
        }
    }

    fn specialization_entry(&mut self, paths: &[Vec<usize>], variants: Vec<Function>) -> Function {
        let table = self.ra.new_address();
        for _ in 1..variants.len() {
            self.ra.new_address();
        }
        self.function_tables.push((table, variants));

        let entry = self.new_function(Vec::new());
        self.store(entry, SAVED_BASE);
        self.store(entry, CALL_TYPE);
        self.load(entry, CALL_TYPE);
        self.load(entry, SAVED_BASE);
        self.emit(entry, Code::Push(Literal::Int(0)));
        for path in paths {
            self.emit(entry, Code::Push(Literal::Int(2)));
            self.emit(entry, Code::Mul);
            self.load_type(entry, CALL_TYPE, path);
            self.emit(entry, Code::Deref);
            self.emit(entry, Code::Add);
        }
        self.emit(entry, Code::Push(Literal::Address(table)));
        self.emit(entry, Code::Add);
        self.emit(entry, Code::Deref);
        self.emit(entry, Code::Call);
        entry
    }

    fn emit_call(&mut self, function: Function, callee: TypeId, context: &TypeContext) {
        self.emit_type(function, callee, context, &mut HashMap::new());
        self.store(function, CALL_TYPE);
        self.emit(function, Code::Deref);
        self.store(function, SAVED_BASE);
        self.store(function, CALL_ARGUMENT);

        // A reentrant call can overwrite the caller's static slots.
        let locals: Vec<_> = self.locals[function].iter().copied().collect();
        for &slot in &locals {
            self.load(function, slot);
        }
        self.load(function, CALL_ARGUMENT);
        self.load(function, CALL_TYPE);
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

    fn emit_func(
        &mut self,
        function: Function,
        label: Function,
        captures: &[Capture],
        type_captures: &[Address],
    ) {
        self.emit(function, Code::Push(Literal::Function(label)));
        for &capture in captures {
            let addr = self.get_addr(capture.origin);
            self.load(function, addr);
        }
        for &address in type_captures {
            self.load(function, address);
        }
        self.allocate(function, captures.len() + type_captures.len() + 1);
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
                    self.load_field(function, addr, index);
                    self.bind(pattern, function);
                }
            }
            LoweredASTKind::Parameter => {
                self.load(function, addr);
                self.emit(function, Code::Store);
            }
            _ => unreachable!("lowering guarantees a pattern"),
        }
    }

    fn signature_locations(&mut self, ty: TypeId) -> Vec<(TypeId, Vec<usize>, bool)> {
        let mut locations = Vec::new();
        let mut seen = HashSet::new();
        let mut pending = vec![(ty, Vec::new())];
        while let Some((ty, path)) = pending.pop() {
            let (ty, node) = self.manager.resolved_type(ty);
            if !seen.insert(ty) {
                continue;
            }
            if let Some(node) = &node {
                for (index, child) in node.children().into_iter().enumerate().rev() {
                    let mut child_path = path.clone();
                    child_path.push(index + 1);
                    pending.push((child, child_path));
                }
            }
            locations.push((ty, path, matches!(node, Some(TypeNode::Restricted(_)))));
        }
        locations
    }

    fn builtin_number(&mut self, builtin: Builtin, ty: TypeId) -> (TypeId, Option<TypeNode>) {
        let (_, Some(TypeNode::Arrow { from, to })) = self.manager.resolved_type(ty) else {
            unreachable!("a builtin has a function type");
        };
        self.manager.resolved_type(match builtin {
            Builtin::Print => from,
            Builtin::Arithmetic(_) => to,
        })
    }

    fn emit_builtin(
        &mut self,
        function: Function,
        builtin: Builtin,
        ty: TypeId,
        specializations: Option<&HashMap<TypeId, bool>>,
    ) {
        let (number, node) = self.builtin_number(builtin, ty);
        let float = match node {
            Some(TypeNode::Scalar(id)) => Some(id == TypeId::Float),
            _ => specializations.and_then(|types| types.get(&number).copied()),
        };
        let entry = self.builtin_function(builtin, float);
        self.emit_func(function, entry, &[], &[]);
    }

    fn directly_used_numbers(&mut self, body: ASTId) -> HashSet<TypeId> {
        let mut numbers = HashSet::new();
        let mut pending = vec![body];
        while let Some(id) = pending.pop() {
            match self.manager.get_node(id).kind {
                LoweredASTKind::Call { callee, argument } => {
                    let node = self.manager.get_node(callee);
                    if let LoweredASTKind::Builtin(builtin) = node.kind {
                        numbers.insert(self.builtin_number(builtin, node.ty).0);
                    }
                    pending.extend([callee, argument]);
                }
                LoweredASTKind::Tuple(items) => pending.extend(items),
                LoweredASTKind::Union { value, .. } | LoweredASTKind::Bind { value, .. } => {
                    pending.push(value);
                }
                _ => {}
            }
        }
        numbers
    }

    fn compile_transform(
        &mut self,
        ast: ASTId,
        parameter: ASTId,
        body: ASTId,
        captures: &[Capture],
        function: Function,
        context: &TypeContext,
    ) {
        let signature = self.signature_locations(self.manager.get_type(ast));
        let used_numbers = self.directly_used_numbers(body);
        let specialized: Vec<_> = signature
            .iter()
            .filter(|(ty, _, numeric)| *numeric && used_numbers.contains(ty))
            .map(|(ty, path, _)| (*ty, path.clone()))
            .collect();
        let mut type_captures: Vec<_> = context
            .locations
            .values()
            .map(|location| location.base)
            .collect();
        type_captures.sort_unstable();
        type_captures.dedup();
        // Every version uses the same closure layout and captures the same values.
        let mut choices = vec![Vec::new()];
        for _ in &specialized {
            choices = choices
                .into_iter()
                .flat_map(|choices| {
                    let mut integer = choices.clone();
                    integer.push(false);
                    let mut float = choices;
                    float.push(true);
                    [integer, float]
                })
                .collect();
        }
        let mut variants = Vec::with_capacity(choices.len());
        for choices in choices {
            let variant = self.new_function(Vec::new());
            self.store(variant, SAVED_BASE);
            let own_type = self.ra.new_address();
            self.store(variant, own_type);
            for (index, &capture) in captures.iter().enumerate() {
                self.load_field(variant, SAVED_BASE, index + 1);
                let addr = self.get_addr(capture.fake_parameter);
                self.store(variant, addr);
            }
            let mut local = context.clone();
            for (index, &source) in type_captures.iter().enumerate() {
                let destination = self.ra.new_address();
                self.load_field(variant, SAVED_BASE, captures.len() + index + 1);
                self.store(variant, destination);
                for location in local.locations.values_mut() {
                    if location.base == source {
                        location.base = destination;
                    }
                }
            }
            for (ty, path, numeric) in &signature {
                local.locations.insert(
                    *ty,
                    TypeLocation {
                        base: own_type,
                        path: path.clone(),
                    },
                );
                if *numeric {
                    local.specializations.remove(ty);
                }
            }
            for ((ty, _), float) in specialized.iter().zip(choices) {
                local.specializations.insert(*ty, float);
            }
            self.initialize_bindings(parameter, variant);
            self.bind(parameter, variant);
            self.compile_ast(body, variant, &local);
            self.emit(variant, Code::Deref);
            variants.push(variant);
        }
        let entry = if specialized.is_empty() {
            variants[0]
        } else {
            let paths: Vec<_> = specialized.into_iter().map(|(_, path)| path).collect();
            self.specialization_entry(&paths, variants)
        };
        self.emit_func(function, entry, captures, &type_captures);
    }

    // Every expression leaves one reference on the stack.
    fn compile_ast(&mut self, ast: ASTId, function: Function, context: &TypeContext) {
        let ast = self.manager.get_node(ast);
        match ast.kind {
            LoweredASTKind::Call { callee, argument } => {
                self.compile_ast(argument, function, context);
                let node = self.manager.get_node(callee);
                if let LoweredASTKind::Builtin(builtin) = node.kind {
                    self.emit_builtin(function, builtin, node.ty, Some(&context.specializations));
                } else {
                    self.compile_ast(callee, function, context);
                }
                self.emit_call(function, node.ty, context);
            }
            LoweredASTKind::Transform {
                parameter,
                body,
                captures,
            } => {
                self.compile_transform(ast.id, parameter, body, &captures, function, context);
            }
            LoweredASTKind::Literal(literal) => self.emit_const(function, literal),
            LoweredASTKind::Parameter | LoweredASTKind::FakeParameter { .. } => {
                let addr = self.get_addr(ast.id);
                self.load(function, addr);
            }
            LoweredASTKind::Reference { slot, .. } => {
                let addr = self.get_addr(slot);
                self.load(function, addr);
            }
            LoweredASTKind::Builtin(builtin) => {
                // A returned function can be generalized again by its consumer.
                self.emit_builtin(function, builtin, ast.ty, None);
            }
            LoweredASTKind::Tuple(items) => {
                let len = items.len();
                for item in items {
                    self.compile_ast(item, function, context);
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
                self.compile_ast(value, function, context);
                self.allocate(function, 2);
                self.allocate(function, 1);
            }
            LoweredASTKind::Bind { pattern, value } => {
                self.initialize_bindings(pattern, function);
                self.compile_ast(value, function, context);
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
            LoweredASTKind::Parameter => {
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
    compiler.compile_ast(root, entry, &TypeContext::default());

    // Initialize the scalar descriptors and specialization tables in static memory.
    let mut initialization = vec![
        Code::Push(Literal::Int(compiler.ra.get_next() as i64)),
        Code::Push(Literal::Address(NEXT_ADDRESS)),
        Code::Store,
        Code::Push(Literal::Int(0)),
        Code::Push(Literal::Address(INT_TYPE)),
        Code::Store,
        Code::Push(Literal::Int(1)),
        Code::Push(Literal::Address(FLOAT_TYPE)),
        Code::Store,
    ];
    for (start, variants) in compiler.function_tables {
        for (offset, function) in variants.into_iter().enumerate() {
            initialization.extend([
                Code::Push(Literal::Function(function)),
                Code::Push(Literal::Address(start + offset)),
                Code::Store,
            ]);
        }
    }
    compiler.byte_code.0[entry].splice(..0, initialization);

    compiler.byte_code
}

#[cfg(test)]
mod tests {
    use crate::{
        compiler::{self, Code},
        lexer, parser,
    };

    #[test]
    fn concrete_print_uses_the_inferred_argument_type() {
        let source = "id = x -> x, print 1, print (id 1.25)";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        let bytecode = compiler::compile(ast).unwrap();
        let mut prints = bytecode
            .0
            .iter()
            .flatten()
            .filter(|code| matches!(code, Code::Print | Code::PrintFloat));
        assert!(matches!(prints.next(), Some(Code::Print)));
        assert!(matches!(prints.next(), Some(Code::PrintFloat)));
        assert!(prints.next().is_none());
    }

    #[test]
    fn concrete_float_arithmetic_emits_dedicated_instructions() {
        let source = "1.0 + 2.0, 1.0 - 2.0, 1.0 * 2.0, 1.0 / 2.0";
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        let bytecode = compiler::compile(ast).unwrap();
        let arithmetic: Vec<_> = bytecode
            .0
            .iter()
            .flatten()
            .filter(|code| {
                matches!(
                    code,
                    Code::AddFloat | Code::SubFloat | Code::MulFloat | Code::DivFloat
                )
            })
            .collect();
        assert!(matches!(
            arithmetic.as_slice(),
            [
                Code::AddFloat,
                Code::SubFloat,
                Code::MulFloat,
                Code::DivFloat
            ]
        ));
    }
}
