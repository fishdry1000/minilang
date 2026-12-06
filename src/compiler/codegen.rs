use std::collections::HashMap;
use std::ops::Range;

use crate::compiler::{
    ByteCode, Capture, Code, Function, Literal, NEXT_ADDRESS, Reg, RegisterAllocator, SAVED_BASE,
    builtin_operation,
    lowering::{LoweredAST, Pattern, Specialization},
    typing::{CallPlan, CallStrategy},
};

type SpanKey = (usize, usize);

fn span_key(span: &Range<usize>) -> SpanKey {
    (span.start, span.end)
}

pub(super) struct Compiler {
    byte_code: ByteCode,
    ra: RegisterAllocator,
    builtins: HashMap<String, Function>,
    dispatch_adapters: HashMap<CallStrategy, Function>,
    specialized_functions: HashMap<(SpanKey, SpanKey), Function>,
    specialized_capture_counts: HashMap<SpanKey, usize>,
    active_specialization: Option<(SpanKey, SpanKey)>,
}

impl Compiler {
    fn new(ra: RegisterAllocator) -> Self {
        Self {
            byte_code: ByteCode::new(),
            ra,
            builtins: HashMap::new(),
            dispatch_adapters: HashMap::new(),
            specialized_functions: HashMap::new(),
            specialized_capture_counts: HashMap::new(),
            active_specialization: None,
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
        for capture in captures {
            self.load(function, capture.source);
        }
        self.allocate(function, captures.len() + 1);
        self.allocate(function, 1);
    }

    fn emit_envelope(&mut self, function: Function, callee: Reg, argument: Reg) {
        self.load(function, callee);
        self.load(function, argument);
        self.allocate(function, 2);
        self.allocate(function, 1);
    }

    fn dispatch_adapter(&mut self, strategy: &CallStrategy) -> Function {
        if let Some(&function) = self.dispatch_adapters.get(strategy) {
            return function;
        }

        let function = match strategy {
            CallStrategy::Function => self.function_adapter(),
            CallStrategy::UnionTuple(children) => self.structural_adapter(children, true),
            CallStrategy::TupleUnion(children) => self.structural_adapter(children, false),
        };
        self.dispatch_adapters.insert(strategy.clone(), function);
        function
    }

    fn function_adapter(&mut self) -> Function {
        let function = self.new_function(Vec::new());
        let envelope = self.ra.new_register();
        let envelope_base = self.ra.new_register();
        self.store(function, envelope);
        self.load(function, envelope);
        self.emit(function, Code::Deref);
        self.store(function, envelope_base);
        self.load_field(function, envelope_base, 1);
        self.load_field(function, envelope_base, 0);
        self.emit(function, Code::Deref);
        self.store(function, SAVED_BASE);
        self.load(function, SAVED_BASE);
        self.load_field(function, SAVED_BASE, 0);
        self.emit(function, Code::Call);
        function
    }

    fn structural_adapter(&mut self, children: &[CallStrategy], union_callee: bool) -> Function {
        let child_adapters = children
            .iter()
            .map(|child| self.dispatch_adapter(child))
            .collect::<Vec<_>>();
        let variant_start = self.byte_code.0.len();
        let variants = (0..children.len())
            .map(|_| self.new_function(Vec::new()))
            .collect::<Vec<_>>();
        for (index, (&variant, &child)) in variants.iter().zip(&child_adapters).enumerate() {
            self.compile_variant_adapter(variant, index, child, union_callee);
        }

        let dispatcher = self.new_function(Vec::new());
        let envelope = self.ra.new_register();
        let envelope_base = self.ra.new_register();
        let union = self.ra.new_register();
        let tag = self.ra.new_register();
        let target = self.ra.new_register();
        self.store(dispatcher, envelope);
        self.load(dispatcher, envelope);
        self.emit(dispatcher, Code::Deref);
        self.store(dispatcher, envelope_base);
        self.load_field(dispatcher, envelope_base, if union_callee { 0 } else { 1 });
        self.emit(dispatcher, Code::Deref);
        self.store(dispatcher, union);
        self.load_field(dispatcher, union, 0);
        self.store(dispatcher, tag);
        self.load(dispatcher, tag);
        self.emit(dispatcher, Code::Push(Literal::Int(variant_start as i64)));
        self.emit(dispatcher, Code::Add);
        self.store(dispatcher, target);
        self.load(dispatcher, envelope);
        self.load(dispatcher, target);
        self.emit(dispatcher, Code::Call);
        dispatcher
    }

    fn compile_variant_adapter(
        &mut self,
        function: Function,
        index: usize,
        child_adapter: Function,
        union_callee: bool,
    ) {
        let envelope = self.ra.new_register();
        let envelope_base = self.ra.new_register();
        let tuple = self.ra.new_register();
        let union = self.ra.new_register();
        let selected = self.ra.new_register();
        let payload = self.ra.new_register();
        self.store(function, envelope);
        self.load(function, envelope);
        self.emit(function, Code::Deref);
        self.store(function, envelope_base);

        let tuple_field = if union_callee { 1 } else { 0 };
        let union_field = 1 - tuple_field;
        self.load_field(function, envelope_base, tuple_field);
        self.emit(function, Code::Deref);
        self.store(function, tuple);
        self.load_field(function, envelope_base, union_field);
        self.emit(function, Code::Deref);
        self.store(function, union);

        self.load_field(function, tuple, index);
        self.store(function, selected);
        self.load_field(function, union, 1);
        self.store(function, payload);

        if union_callee {
            self.emit_envelope(function, payload, selected);
        } else {
            self.emit_envelope(function, selected, payload);
        }
        self.emit(function, Code::Push(Literal::Function(child_adapter)));
        self.emit(function, Code::Call);
    }

    fn call_strategy_for(
        plans: &[CallPlan],
        call_span: &Range<usize>,
        active: Option<(SpanKey, SpanKey)>,
    ) -> CallStrategy {
        plans
            .iter()
            .find(|plan| {
                if let Some((_owner, instance)) = active {
                    plan.span == *call_span
                        && plan.instance.as_ref().map(span_key) == Some(instance)
                } else {
                    plan.span == *call_span && plan.owner.is_none() && plan.instance.is_none()
                }
            })
            .map_or(CallStrategy::Function, |plan| plan.strategy.clone())
    }

    fn compile_transform_body(
        &mut self,
        span: &Range<usize>,
        instance: Option<&Range<usize>>,
        parameter: Pattern,
        body: LoweredAST,
        captures: &[Capture],
    ) -> Function {
        let function = self.new_function(Vec::new());
        self.store(function, SAVED_BASE);
        for (index, capture) in captures.iter().enumerate() {
            self.load_field(function, SAVED_BASE, index + 1);
            self.store(function, capture.local);
        }
        self.bind(parameter, function);

        let previous = self.active_specialization;
        self.active_specialization = instance.map(|instance| (span_key(span), span_key(instance)));
        self.compile_ast(body, function);
        self.active_specialization = previous;
        self.emit(function, Code::Deref);
        function
    }

    fn prepare_specialized_closure(
        &mut self,
        function: Function,
        specialization: Option<&Specialization>,
    ) -> bool {
        let Some(specialization) = specialization else {
            return false;
        };
        let Some(&variant) = self.specialized_functions.get(&(
            span_key(&specialization.owner),
            span_key(&specialization.instance),
        )) else {
            return false;
        };

        let original = self.ra.new_register();
        self.emit(function, Code::Deref);
        self.store(function, original);
        self.emit(function, Code::Push(Literal::Function(variant)));
        let captures = *self
            .specialized_capture_counts
            .get(&span_key(&specialization.owner))
            .unwrap_or(&0);
        for offset in 1..=captures {
            self.load_field(function, original, offset);
        }
        self.allocate(function, captures + 1);
        self.allocate(function, 1);
        true
    }

    fn bind(&mut self, pattern: Pattern, function: Function) {
        self.emit(function, Code::Deref);
        match pattern {
            Pattern::Tuple(patterns) => {
                let base = self.ra.new_register();
                self.store(function, base);
                for (index, pattern) in patterns.into_iter().enumerate() {
                    self.load_field(function, base, index);
                    self.bind(pattern, function);
                }
            }
            Pattern::Register(register) => self.store(function, register),
        }
    }

    // Every expression leaves one reference on the stack.
    fn compile_ast(&mut self, ast: LoweredAST, function: Function) {
        match ast {
            LoweredAST::Call {
                span,
                callee,
                argument,
                plans,
            } => {
                self.compile_ast(*argument, function);
                self.compile_ast((*callee).clone(), function);
                let strategy = Self::call_strategy_for(&plans, &span, self.active_specialization);
                match strategy {
                    CallStrategy::Function => {
                        self.emit(function, Code::Deref);
                        self.store(function, SAVED_BASE);
                        self.load(function, SAVED_BASE);
                        self.load_field(function, SAVED_BASE, 0);
                        self.emit(function, Code::Call);
                    }
                    strategy @ (CallStrategy::UnionTuple(_) | CallStrategy::TupleUnion(_)) => {
                        let callee = self.ra.new_register();
                        let argument = self.ra.new_register();
                        self.store(function, callee);
                        self.store(function, argument);
                        self.emit_envelope(function, callee, argument);
                        let adapter = self.dispatch_adapter(&strategy);
                        self.emit(function, Code::Push(Literal::Function(adapter)));
                        self.emit(function, Code::Call);
                    }
                }
                self.allocate(function, 1);
            }
            LoweredAST::Transform {
                span,
                instances,
                parameter,
                body,
                captures,
            } => {
                self.specialized_capture_counts
                    .insert(span_key(&span), captures.len());
                let base = self.compile_transform_body(
                    &span,
                    None,
                    parameter.clone(),
                    (*body).clone(),
                    &captures,
                );
                for instance in &instances {
                    let variant = self.compile_transform_body(
                        &span,
                        Some(instance),
                        parameter.clone(),
                        (*body).clone(),
                        &captures,
                    );
                    self.specialized_functions
                        .insert((span_key(&span), span_key(instance)), variant);
                }
                self.emit_func(function, base, &captures);
            }
            LoweredAST::Literal(literal) => self.emit_const(function, literal),
            LoweredAST::Reference {
                register,
                specialization,
            } => {
                self.emit(function, Code::Push(Literal::Reference(register)));
                self.prepare_specialized_closure(function, specialization.as_ref());
            }
            LoweredAST::Builtin(name) => {
                let builtin = self.builtin_function(&name).unwrap();
                self.emit_func(function, builtin, &[]);
            }
            LoweredAST::Tuple(items) => {
                let len = items.len();
                for item in items {
                    self.compile_ast(item, function);
                }
                self.allocate(function, len);
                self.allocate(function, 1);
            }
            LoweredAST::Union { value, index } => {
                self.emit(function, Code::Push(Literal::Int(index as i64)));
                self.compile_ast(*value, function);
                self.allocate(function, 2);
                self.allocate(function, 1);
            }
            LoweredAST::Bind {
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

pub(super) fn compile(code: LoweredAST, ra: RegisterAllocator) -> ByteCode {
    let mut compiler = Compiler::new(ra);
    let entry = compiler.new_function(Vec::new());
    compiler.compile_ast(code, entry);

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
