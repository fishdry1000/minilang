use std::collections::HashMap;

use crate::{
    compiler::{ByteCode, Code, Function, Reg},
    error::VMError,
};

pub fn run(code: &ByteCode) -> Result<(), VMError> {
    run_inner(code, 0, &mut Vec::new(), &mut HashMap::new())
}

type Slot = u64;

fn run_inner(
    code: &ByteCode,
    function: Function,
    stack: &mut Vec<Slot>,
    reg: &mut HashMap<Reg, Slot>,
) -> Result<(), VMError> {
    let Some(function) = code.0.get(function) else {
        return Err(VMError::NoSuchFunction(function));
    };

    for c in function {
        // println!(">>>{c}");
        match c {
            Code::Call => run_inner(
                code,
                stack.pop().ok_or(VMError::EmptyStack(Code::Call))? as Function,
                stack,
                reg,
            )?,
            Code::Push(literal) => stack.push(literal.to_bits()),
            Code::Store => {
                let address = stack.pop().ok_or(VMError::EmptyStack(Code::Store))? as Reg;
                let value = stack.pop().ok_or(VMError::EmptyStack(Code::Store))?;
                reg.insert(address, value);
            }
            Code::Deref => {
                let l = stack.last_mut().ok_or(VMError::EmptyStack(Code::Deref))?;
                *l = *reg
                    .get(&(*l as usize))
                    .ok_or(VMError::NoSuchRegister(*l as usize))?
            }
            Code::Print => {
                println!("{}", stack.pop().ok_or(VMError::EmptyStack(Code::Print))?)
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
