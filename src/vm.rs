use crate::{
    compiler::{Address, ByteCode, Code, Function},
    error::VMError,
};

pub fn run(code: &ByteCode) -> Result<(), VMError> {
    run_inner(code, 0, &mut Vec::new(), &mut vec![0])
}

type Slot = u64;

fn binary(
    stack: &mut Vec<Slot>,
    instruction: Code,
    operation: impl FnOnce(Slot, Slot, Code) -> Result<Slot, VMError>,
) -> Result<(), VMError> {
    if stack.len() < 2 {
        return Err(VMError::EmptyStack(instruction));
    }
    let rhs = stack.pop().unwrap();
    let lhs = stack.pop().unwrap();
    let result = operation(lhs, rhs, instruction)?;
    stack.push(result);
    Ok(())
}

fn integer_binary(
    stack: &mut Vec<Slot>,
    instruction: Code,
    operation: impl FnOnce(i64, i64) -> Option<i64>,
) -> Result<(), VMError> {
    binary(stack, instruction, |lhs, rhs, instruction| {
        if matches!(instruction, Code::Dev) && rhs == 0 {
            return Err(VMError::IntegerDivisionByZero);
        }
        let result =
            operation(lhs as i64, rhs as i64).ok_or(VMError::IntegerOverflow(instruction))?;
        Ok(result as u64)
    })
}

fn float_binary(
    stack: &mut Vec<Slot>,
    instruction: Code,
    operation: impl FnOnce(f64, f64) -> f64,
) -> Result<(), VMError> {
    binary(stack, instruction, |lhs, rhs, _| {
        Ok(operation(f64::from_bits(lhs), f64::from_bits(rhs)).to_bits())
    })
}

fn run_inner(
    code: &ByteCode,
    function: Function,
    stack: &mut Vec<Slot>,
    heap: &mut Vec<Slot>,
) -> Result<(), VMError> {
    let Some(function) = code.0.get(function) else {
        return Err(VMError::NoSuchFunction(function));
    };

    for c in function {
        match c {
            Code::Call => run_inner(
                code,
                stack.pop().ok_or(VMError::EmptyStack(Code::Call))? as Function,
                stack,
                heap,
            )?,
            Code::Push(literal) => stack.push(literal.to_bits()),
            Code::Store => {
                let address = stack.pop().ok_or(VMError::EmptyStack(Code::Store))? as Address;
                let value = stack.pop().ok_or(VMError::EmptyStack(Code::Store))?;
                if address >= heap.len() {
                    let len = address
                        .checked_add(1)
                        .ok_or(VMError::AddressOutOfBound(address))?;
                    heap.try_reserve(len - heap.len())
                        .map_err(|_| VMError::AddressOutOfBound(address))?;
                    heap.resize(len, 0);
                }
                heap[address] = value;
            }
            Code::Deref => {
                let address = stack.last_mut().ok_or(VMError::EmptyStack(Code::Deref))?;
                let slot = *address as Address;
                *address = *heap.get(slot).ok_or(VMError::AddressOutOfBound(slot))?;
            }
            Code::Print => {
                let num = stack.pop().ok_or(VMError::EmptyStack(Code::Print))? as i64;
                println!("{num}")
            }
            Code::PrintFloat => {
                let value = stack.pop().ok_or(VMError::EmptyStack(Code::PrintFloat))?;
                let num = f64::from_bits(value);
                println!("{num}")
            }
            Code::Add => integer_binary(stack, Code::Add, i64::checked_add)?,
            Code::Mul => integer_binary(stack, Code::Mul, i64::checked_mul)?,
            Code::Sub => integer_binary(stack, Code::Sub, i64::checked_sub)?,
            Code::Dev => integer_binary(stack, Code::Dev, i64::checked_div)?,
            Code::AddFloat => float_binary(stack, Code::AddFloat, |lhs, rhs| lhs + rhs)?,
            Code::MulFloat => float_binary(stack, Code::MulFloat, |lhs, rhs| lhs * rhs)?,
            Code::SubFloat => float_binary(stack, Code::SubFloat, |lhs, rhs| lhs - rhs)?,
            Code::DivFloat => float_binary(stack, Code::DivFloat, |lhs, rhs| lhs / rhs)?,
        };
    }
    Ok(())
}
