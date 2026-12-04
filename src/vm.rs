use std::collections::{HashMap, HashSet};

use crate::compiler::{ByteCode, Code, Literal};

pub type ValueId = usize;

#[derive(Debug, PartialEq)]
pub enum Object {
    Int(i64),
    Float(f64),
    String(String),
    Function(String),
    Tuple(Vec<ValueId>),
    Cell(Option<ValueId>),
}

#[derive(Debug, PartialEq)]
pub enum VmError {
    MissingFunction(String),
    StackUnderflow,
    MissingSlot(String),
    InvalidCell(ValueId),
    UninitializedCell(ValueId),
    CyclicCell(ValueId),
    ExpectedTuple(ValueId),
    ExpectedFunction(ValueId),
    ExpectedInteger(ValueId),
    DivisionByZero,
}

#[derive(Default)]
pub struct Vm {
    heap: Vec<Object>,
}

impl Vm {
    pub fn new() -> Self {
        Self::default()
    }

    fn allocate(&mut self, object: Object) -> ValueId {
        let id = self.heap.len();
        self.heap.push(object);
        id
    }

    fn cell(&mut self) -> ValueId {
        self.allocate(Object::Cell(None))
    }

    fn tuple(&mut self, values: Vec<ValueId>) -> ValueId {
        self.allocate(Object::Tuple(values))
    }

    pub fn run(&mut self, byte_code: &ByteCode) -> Result<ValueId, VmError> {
        self.execute(byte_code, "main", Vec::new())
    }

    fn execute(
        &mut self,
        byte_code: &ByteCode,
        function: &str,
        mut stack: Vec<ValueId>,
    ) -> Result<ValueId, VmError> {
        let instructions = byte_code
            .0
            .get(function)
            .ok_or_else(|| VmError::MissingFunction(function.to_string()))?;
        let mut slots: HashMap<String, ValueId> = HashMap::new();

        for instruction in instructions {
            match instruction {
                Code::Push(literal) => {
                    let object = match literal {
                        Literal::Int(value) => Object::Int(*value),
                        Literal::Float(value) => Object::Float(*value),
                        Literal::String(value) => Object::String(value.clone()),
                        Literal::Function(label) => Object::Function(label.clone()),
                    };
                    stack.push(self.allocate(object));
                }
                Code::Reserve(name) => {
                    let cell = self.cell();
                    slots.insert(name.clone(), cell);
                }
                Code::Load(name) => {
                    stack.push(
                        *slots
                            .get(name)
                            .ok_or_else(|| VmError::MissingSlot(name.clone()))?,
                    );
                }
                Code::Store(name) => {
                    let value = stack.pop().ok_or(VmError::StackUnderflow)?;
                    if let Some(cell) = slots.get(name).copied() {
                        match self.heap.get_mut(cell) {
                            Some(Object::Cell(target)) => *target = Some(value),
                            _ => return Err(VmError::InvalidCell(cell)),
                        }
                    } else {
                        let cell = self.allocate(Object::Cell(Some(value)));
                        slots.insert(name.clone(), cell);
                    }
                }
                Code::Pack(count) => {
                    if stack.len() < *count {
                        return Err(VmError::StackUnderflow);
                    }
                    let fields = stack.split_off(stack.len() - count);
                    stack.push(self.tuple(fields));
                }
                Code::Unpack => {
                    let tuple_ref = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let tuple = self.resolve(tuple_ref)?;
                    let Some(Object::Tuple(fields)) = self.heap.get(tuple) else {
                        return Err(VmError::ExpectedTuple(tuple));
                    };
                    stack.extend(fields.iter().rev().copied());
                }
                Code::Call => {
                    let function_ref = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let function_value = self.resolve(function_ref)?;
                    let Some(Object::Function(label)) = self.heap.get(function_value) else {
                        return Err(VmError::ExpectedFunction(function_value));
                    };
                    let label = label.clone();
                    let captures = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let argument = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let result = self.execute(byte_code, &label, vec![argument, captures])?;
                    stack.push(result);
                }
                Code::Add | Code::Sub | Code::Mul | Code::Dev => {
                    let left_ref = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let right_ref = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let left = self.integer(left_ref)?;
                    let right = self.integer(right_ref)?;
                    let result = match instruction {
                        Code::Add => left + right,
                        Code::Sub => left - right,
                        Code::Mul => left * right,
                        Code::Dev if right != 0 => left / right,
                        Code::Dev => return Err(VmError::DivisionByZero),
                        _ => unreachable!(),
                    };
                    stack.push(self.allocate(Object::Int(result)));
                }
            }
        }
        stack.pop().ok_or(VmError::StackUnderflow)
    }

    fn resolve(&self, mut value: ValueId) -> Result<ValueId, VmError> {
        let mut visited = Vec::new();
        loop {
            if visited.contains(&value) {
                return Err(VmError::CyclicCell(value));
            }
            match self.heap.get(value) {
                Some(Object::Cell(Some(target))) => {
                    visited.push(value);
                    value = *target;
                }
                Some(Object::Cell(None)) => return Err(VmError::UninitializedCell(value)),
                Some(_) => return Ok(value),
                None => return Err(VmError::InvalidCell(value)),
            }
        }
    }

    fn integer(&self, value: ValueId) -> Result<i64, VmError> {
        let value = self.resolve(value)?;
        match self.heap.get(value) {
            Some(Object::Int(number)) => Ok(*number),
            _ => Err(VmError::ExpectedInteger(value)),
        }
    }

    pub fn object(&self, value: ValueId) -> Option<&Object> {
        self.heap.get(value)
    }

    pub fn resolved_object(&self, value: ValueId) -> Result<&Object, VmError> {
        let value = self.resolve(value)?;
        Ok(&self.heap[value])
    }

    pub fn format_value(&self, value: ValueId) -> String {
        self.format_value_inner(value, &mut HashSet::new())
    }

    fn format_value_inner(&self, value: ValueId, visited: &mut HashSet<ValueId>) -> String {
        if !visited.insert(value) {
            return format!("#{}", value);
        }
        match self.heap.get(value) {
            Some(Object::Int(number)) => number.to_string(),
            Some(Object::Float(number)) => number.to_string(),
            Some(Object::String(value)) => format!("{value:?}"),
            Some(Object::Function(label)) => format!("<fn {label}>"),
            Some(Object::Tuple(fields)) => {
                let values = fields
                    .iter()
                    .map(|field| self.format_value_inner(*field, visited))
                    .collect::<Vec<_>>();
                format!("({})", values.join(", "))
            }
            Some(Object::Cell(Some(target))) => self.format_value_inner(*target, visited),
            Some(Object::Cell(None)) => "<uninitialized>".to_string(),
            None => format!("<invalid:{}>", value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compiler, lexer, parser};

    fn run_source(source: &str) -> Result<(Vm, ValueId), VmError> {
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        let code = compiler::compile(ast).unwrap();
        let mut vm = Vm::new();
        let result = vm.run(&code)?;
        Ok((vm, result))
    }

    #[test]
    fn evaluates_a_self_reference_as_a_cyclic_cell() {
        let (vm, result) = run_source("x = x, x").unwrap();
        let Object::Tuple(items) = vm.object(result).unwrap() else {
            panic!("expected the program result to be a tuple")
        };
        let reference = items[1];
        assert!(
            matches!(vm.object(reference), Some(Object::Cell(Some(target))) if *target == reference)
        );
    }

    #[test]
    fn constructs_a_tuple_that_points_back_to_its_binding() {
        let (vm, result) = run_source("x = (1, x), x").unwrap();
        let Object::Tuple(items) = vm.object(result).unwrap() else {
            panic!("expected the program result to be a tuple")
        };
        let cell = items[1];
        let Some(Object::Cell(Some(tuple))) = vm.object(cell) else {
            panic!("expected x to point to its tuple")
        };
        let Some(Object::Tuple(fields)) = vm.object(*tuple) else {
            panic!("expected x to contain a tuple")
        };
        assert_eq!(fields[1], cell);
        assert!(matches!(vm.object(fields[0]), Some(Object::Int(1))));
    }

    #[test]
    fn reports_when_a_strict_operation_reads_an_uninitialized_self_reference() {
        let error = match run_source("x = x + 1, x") {
            Err(error) => error,
            Ok(_) => panic!("expected an uninitialized-cell error"),
        };
        assert!(matches!(error, VmError::UninitializedCell(_)));
    }

    #[test]
    fn a_function_can_capture_its_own_binding_cell() {
        let (vm, result) = run_source("get = () -> get, get()").unwrap();
        let Object::Tuple(items) = vm.object(result).unwrap() else {
            panic!("expected the program result to be a tuple")
        };
        let Object::Tuple(closure) = vm.resolved_object(items[1]).unwrap() else {
            panic!("expected get to resolve to its closure")
        };
        assert!(
            matches!(vm.object(closure[0]), Some(Object::Function(label)) if label == "func_0")
        );
        let Some(Object::Tuple(captures)) = vm.object(closure[1]) else {
            panic!("expected closure capture tuple")
        };
        assert_eq!(captures.len(), 1);
    }

    #[test]
    fn executes_arithmetic_and_higher_order_calls() {
        let (vm, result) =
            run_source("apply = (f, x) -> f(x), inc = n -> n + 1, apply(inc, 41)").unwrap();
        let Object::Tuple(expressions) = vm.object(result).unwrap() else {
            panic!("expected the program result to be a tuple")
        };
        let value = *expressions.last().unwrap();
        assert!(matches!(vm.resolved_object(value), Ok(Object::Int(42))));
    }
}
