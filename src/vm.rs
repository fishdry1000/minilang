use crate::{
    compiler::{Address, ByteCode, Code, Function},
    error::VMError,
};

pub fn run(code: &ByteCode) -> Result<(), VMError> {
    run_inner(code, 0, &mut Vec::new(), &mut vec![0])
}

type Slot = u64;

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
                let num = f64::from_bits(stack.pop().ok_or(VMError::EmptyStack(Code::PrintFloat))?);
                println!("{num}")
            }
            Code::Add => {
                let rhs = stack.pop().ok_or(VMError::EmptyStack(Code::Add))?;
                let lhs = stack.pop().ok_or(VMError::EmptyStack(Code::Add))?;
                stack.push(lhs + rhs);
            }
            Code::Mul => {
                let rhs = stack.pop().ok_or(VMError::EmptyStack(Code::Mul))?;
                let lhs = stack.pop().ok_or(VMError::EmptyStack(Code::Mul))?;
                stack.push(lhs * rhs);
            }
            Code::Sub => {
                let rhs = stack.pop().ok_or(VMError::EmptyStack(Code::Sub))?;
                let lhs = stack.pop().ok_or(VMError::EmptyStack(Code::Sub))?;
                stack.push(lhs - rhs);
            }
            Code::Dev => {
                let rhs = stack.pop().ok_or(VMError::EmptyStack(Code::Dev))?;
                let lhs = stack.pop().ok_or(VMError::EmptyStack(Code::Dev))?;
                stack.push(lhs / rhs);
            }
        };
    }
    Ok(())
}
