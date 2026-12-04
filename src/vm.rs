use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use crate::compiler::{ByteCode, Code, Literal};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f64),
    String(Rc<str>),
    Function(Rc<str>),
    Tuple(Rc<[Value]>),
    Ref(usize),
}

#[derive(Debug, PartialEq)]
pub enum VmError {
    MissingFunction(String),
    StackUnderflow,
    MissingSlot(String),
    InvalidCell(usize),
    UninitializedCell(usize),
    CyclicCell(usize),
    ExpectedTuple(Value),
    ExpectedFunction(Value),
    ExpectedInteger(Value),
    DivisionByZero,
}

#[derive(Default)]
pub struct Vm {
    cells: Vec<Option<Value>>,
}

impl Vm {
    pub fn new() -> Self {
        Self::default()
    }

    fn allocate_cell(&mut self, value: Option<Value>) -> usize {
        let id = self.cells.len();
        self.cells.push(value);
        id
    }

    pub fn run(&mut self, byte_code: &ByteCode) -> Result<Value, VmError> {
        self.execute(byte_code, "main", Vec::new())
    }

    fn execute(
        &mut self,
        byte_code: &ByteCode,
        function: &str,
        mut stack: Vec<Value>,
    ) -> Result<Value, VmError> {
        let instructions = byte_code
            .0
            .get(function)
            .ok_or_else(|| VmError::MissingFunction(function.to_string()))?;
        let mut slots = HashMap::new();

        for instruction in instructions {
            match instruction {
                Code::Const(literal) => {
                    stack.push(match literal {
                        Literal::Int(value) => Value::Int(*value),
                        Literal::Float(value) => Value::Float(*value),
                        Literal::String(value) => Value::String(Rc::from(value.as_str())),
                        Literal::Function(label) => Value::Function(Rc::from(label.as_str())),
                    });
                }
                Code::Reserve(name) => {
                    let cell = self.allocate_cell(None);
                    slots.insert(name.clone(), cell);
                }
                Code::Ref(name) => {
                    let cell = slots
                        .get(name)
                        .ok_or_else(|| VmError::MissingSlot(name.clone()))?;
                    stack.push(Value::Ref(*cell));
                }
                Code::Store(name) => {
                    let value = stack.pop().ok_or(VmError::StackUnderflow)?;
                    if let Some(cell) = slots.get(name).copied() {
                        self.cells[cell] = Some(value);
                    } else {
                        let cell = self.allocate_cell(Some(value));
                        slots.insert(name.clone(), cell);
                    }
                }
                Code::Pack(count) => {
                    if stack.len() < *count {
                        return Err(VmError::StackUnderflow);
                    }
                    let fields = stack.split_off(stack.len() - count);
                    stack.push(Value::Tuple(fields.into()));
                }
                Code::Unpack => {
                    let value = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let tuple = self.resolve(&value)?;
                    let Value::Tuple(fields) = tuple else {
                        return Err(VmError::ExpectedTuple(tuple.clone()));
                    };
                    stack.extend(fields.iter().rev().cloned());
                }
                Code::Call => {
                    let entry = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let function = self.resolve(&entry)?;
                    let Value::Function(label) = function else {
                        return Err(VmError::ExpectedFunction(function.clone()));
                    };
                    let label = label.clone();
                    let captures = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let argument = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let result = self.execute(byte_code, &label, vec![argument, captures])?;
                    stack.push(result);
                }
                Code::Add | Code::Sub | Code::Mul | Code::Div => {
                    let left = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let right = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let left = self.integer(&left)?;
                    let right = self.integer(&right)?;
                    let result = match instruction {
                        Code::Add => left + right,
                        Code::Sub => left - right,
                        Code::Mul => left * right,
                        Code::Div if right != 0 => left / right,
                        Code::Div => return Err(VmError::DivisionByZero),
                        _ => unreachable!(),
                    };
                    stack.push(Value::Int(result));
                }
            }
        }
        stack.pop().ok_or(VmError::StackUnderflow)
    }

    fn resolve<'a>(&'a self, mut value: &'a Value) -> Result<&'a Value, VmError> {
        let mut visited = HashSet::new();
        while let Value::Ref(cell) = *value {
            if !visited.insert(cell) {
                return Err(VmError::CyclicCell(cell));
            }
            value = self
                .cells
                .get(cell)
                .ok_or(VmError::InvalidCell(cell))?
                .as_ref()
                .ok_or(VmError::UninitializedCell(cell))?;
        }
        Ok(value)
    }

    fn integer(&self, value: &Value) -> Result<i64, VmError> {
        match self.resolve(value)? {
            Value::Int(number) => Ok(*number),
            other => Err(VmError::ExpectedInteger(other.clone())),
        }
    }

    pub fn format_value(&self, value: &Value) -> String {
        self.format_value_inner(value, &mut HashSet::new())
    }

    fn format_value_inner(&self, value: &Value, active_cells: &mut HashSet<usize>) -> String {
        match value {
            Value::Int(number) => number.to_string(),
            Value::Float(number) => number.to_string(),
            Value::String(value) => format!("{value:?}"),
            Value::Function(label) => format!("<fn {label}>"),
            Value::Tuple(fields) => {
                let values = fields
                    .iter()
                    .map(|field| self.format_value_inner(field, active_cells))
                    .collect::<Vec<_>>();
                format!("({})", values.join(", "))
            }
            Value::Ref(cell) => {
                if !active_cells.insert(*cell) {
                    return format!("#{cell}");
                }
                let formatted = match self.cells.get(*cell) {
                    Some(Some(target)) => self.format_value_inner(target, active_cells),
                    Some(None) => "<uninitialized>".to_string(),
                    None => format!("<invalid:{cell}>"),
                };
                active_cells.remove(cell);
                formatted
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compiler, lexer, parser};

    fn run_source(source: &str) -> Result<(Vm, Value), VmError> {
        let ast = parser::parse(lexer::tokenize(source).unwrap()).unwrap();
        let code = compiler::compile(ast).unwrap();
        let mut vm = Vm::new();
        let result = vm.run(&code)?;
        Ok((vm, result))
    }

    #[test]
    fn evaluates_a_self_reference_as_a_cyclic_cell() {
        let (vm, result) = run_source("x = x, x").unwrap();
        let Value::Tuple(items) = result else {
            panic!("expected the program result to be a tuple")
        };
        let Value::Ref(cell) = items[1] else {
            panic!("expected a reference to x")
        };
        assert_eq!(vm.cells[cell], Some(Value::Ref(cell)));
        assert_eq!(vm.resolve(&items[1]), Err(VmError::CyclicCell(cell)));
    }

    #[test]
    fn constructs_a_tuple_that_points_back_to_its_binding() {
        let (vm, result) =
            run_source("x = (x, 1), (a, b) = x, (c, d) = a, (x, a, b, c, d)").unwrap();
        let Value::Tuple(items) = result else {
            panic!("expected the program result to be a tuple")
        };
        let Value::Tuple(bindings) = &items[3] else {
            panic!("expected a tuple of the bindings")
        };
        let Value::Tuple(fields) = vm.resolve(&bindings[0]).unwrap() else {
            panic!("expected x to point to its tuple")
        };
        assert_eq!(fields.as_ref(), &[bindings[0].clone(), Value::Int(1)]);
        for (binding, target) in bindings[1..].iter().zip(fields.iter().cycle()) {
            let Value::Ref(cell) = *binding else {
                panic!("expected a reference to a destructured binding")
            };
            assert_eq!(vm.cells[cell].as_ref(), Some(target));
        }
    }

    #[test]
    fn destructuring_can_bind_a_field_that_refers_to_itself() {
        let (vm, result) = run_source("(a, b) = (a, 1), a, b + b").unwrap();
        let Value::Tuple(items) = result else {
            panic!("expected the program result to be a tuple")
        };
        let Value::Ref(cell) = items[1] else {
            panic!("expected a reference to a")
        };
        assert_eq!(vm.cells[cell], Some(Value::Ref(cell)));
        assert_eq!(items[2], Value::Int(2));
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
        let (vm, result) = run_source("get = () -> get, get()()").unwrap();
        let Value::Tuple(items) = result else {
            panic!("expected the program result to be a tuple")
        };
        let result = vm.resolve(&items[1]).unwrap();
        let Value::Tuple(closure) = result else {
            panic!("expected get to resolve to its closure")
        };
        assert!(matches!(&closure[0], Value::Function(label) if label.as_ref() == "func_0"));
        let Value::Tuple(captures) = &closure[1] else {
            panic!("expected closure capture tuple")
        };
        let [captured] = captures.as_ref() else {
            panic!("expected get to capture exactly one binding")
        };
        assert!(std::ptr::eq(vm.resolve(captured).unwrap(), result));
    }

    #[test]
    fn a_recursive_closure_can_outlive_the_frame_that_bound_it() {
        let (vm, result) =
            run_source("make = () -> (f = () -> f, f), (unit, f) = make(), f()()").unwrap();
        let Value::Tuple(items) = result else {
            panic!("expected the program result to be a tuple")
        };
        assert!(matches!(vm.resolve(&items[2]), Ok(Value::Tuple(_))));
    }

    #[test]
    fn executes_arithmetic_and_higher_order_calls() {
        let (vm, result) =
            run_source("apply = (f, x) -> f(x), inc = n -> n + 1, apply(inc, 41)").unwrap();
        let Value::Tuple(expressions) = result else {
            panic!("expected the program result to be a tuple")
        };
        let value = expressions.last().unwrap();
        assert_eq!(vm.resolve(value), Ok(&Value::Int(42)));
    }
}
