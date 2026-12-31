use std::collections::HashMap;

use crate::{
    compiler::{Address, ByteCode, Code, Function, NEXT_ADDRESS},
    error::VMError,
};

type Slot = u64;

// References point either to a ready heap word or to a pending computation.
// Tuple fields and captured variables always hold references.
enum Thunk {
    Read,
    Alias(Slot),
    Project(Slot, usize),
    Call { callee: Slot, argument: Slot },
    Evaluating,
}

// Use an explicit continuation stack so long chains of demands do not
// consume the native stack. Force turns a reference into its outer value.
enum Work<'a> {
    Run(&'a [Code]),
    Force,
    Apply,
    Select(usize),
    Update(Address),
}

pub fn run(code: &ByteCode) -> Result<(), VMError> {
    let function = |id: Function| {
        code.0
            .get(id)
            .map(Vec::as_slice)
            .ok_or(VMError::NoSuchFunction(id))
    };
    let mut work = vec![Work::Run(function(0)?)];
    let mut stack: Vec<Slot> = Vec::new();
    let mut heap = vec![0u64];
    let mut pending = HashMap::new();
    while let Some(step) = work.pop() {
        let c = match step {
            Work::Run([]) => continue,
            Work::Run([c, rest @ ..]) => {
                if !rest.is_empty() {
                    work.push(Work::Run(rest));
                }
                c
            }
            Work::Force => {
                let address = stack.pop().ok_or(VMError::EmptyStack(Code::Force))? as Address;
                let Some(thunk) = pending.get_mut(&address) else {
                    stack.push(
                        *heap
                            .get(address)
                            .ok_or(VMError::AddressOutOfBound(address))?,
                    );
                    continue;
                };
                work.push(Work::Update(address));
                match std::mem::replace(thunk, Thunk::Evaluating) {
                    Thunk::Evaluating => return Err(VMError::CyclicDemand),
                    Thunk::Read => {
                        let mut line = String::new();
                        if std::io::stdin().read_line(&mut line)? == 0 {
                            return Err(VMError::EndOfInput);
                        }
                        stack.push(line.trim().parse::<i64>()? as Slot);
                    }
                    Thunk::Alias(target) => {
                        stack.push(target);
                        work.push(Work::Force);
                    }
                    Thunk::Project(tuple, index) => {
                        stack.push(tuple);
                        work.extend([Work::Force, Work::Select(index), Work::Force]);
                    }
                    Thunk::Call { callee, argument } => {
                        stack.extend([argument, callee]);
                        work.extend([Work::Force, Work::Apply, Work::Force]);
                    }
                }
                continue;
            }
            Work::Update(address) => {
                heap[address] = *stack.last().ok_or(VMError::EmptyStack(Code::Force))?;
                pending.remove(&address);
                continue;
            }
            Work::Select(index) => {
                let tuple = stack.pop().ok_or(VMError::EmptyStack(Code::Project))? as Address;
                let field = tuple + 1 + index;
                stack.push(*heap.get(field).ok_or(VMError::AddressOutOfBound(field))?);
                continue;
            }
            Work::Apply => {
                let base = *stack.last().ok_or(VMError::EmptyStack(Code::Call))? as Address;
                let entry = *heap.get(base).ok_or(VMError::AddressOutOfBound(base))?;
                work.push(Work::Run(function(entry as Function)?));
                continue;
            }
        };
        match c {
            Code::Force => work.push(Work::Force),
            Code::Drop => {
                stack.pop().ok_or(VMError::EmptyStack(Code::Drop))?;
            }
            Code::Swap => {
                let len = stack.len();
                if len < 2 {
                    return Err(VMError::EmptyStack(Code::Swap));
                }
                stack.swap(len - 2, len - 1);
            }
            Code::Alias => {
                let address = stack.pop().ok_or(VMError::EmptyStack(Code::Alias))? as Address;
                let target = stack.pop().ok_or(VMError::EmptyStack(Code::Alias))?;
                pending.insert(address, Thunk::Alias(target));
            }
            Code::DelayRead | Code::DelayCall | Code::Project => {
                let thunk = match c {
                    Code::DelayRead => Thunk::Read,
                    Code::DelayCall => Thunk::Call {
                        callee: stack.pop().ok_or(VMError::EmptyStack(Code::DelayCall))?,
                        argument: stack.pop().ok_or(VMError::EmptyStack(Code::DelayCall))?,
                    },
                    Code::Project => {
                        let index = stack.pop().ok_or(VMError::EmptyStack(Code::Project))? as usize;
                        let tuple = stack.pop().ok_or(VMError::EmptyStack(Code::Project))?;
                        Thunk::Project(tuple, index)
                    }
                    _ => unreachable!(),
                };
                let address = heap[NEXT_ADDRESS] as Address;
                heap[NEXT_ADDRESS] += 1;
                if address >= heap.len() {
                    heap.resize(address + 1, 0);
                }
                pending.insert(address, thunk);
                stack.push(address as Slot);
            }
            Code::Call => work.push(Work::Run(function(
                stack.pop().ok_or(VMError::EmptyStack(Code::Call))? as Function,
            )?)),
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
                stack.push(lhs.wrapping_add(rhs));
            }
            Code::Mul => {
                let rhs = stack.pop().ok_or(VMError::EmptyStack(Code::Mul))?;
                let lhs = stack.pop().ok_or(VMError::EmptyStack(Code::Mul))?;
                stack.push(lhs.wrapping_mul(rhs));
            }
            Code::Sub => {
                let rhs = stack.pop().ok_or(VMError::EmptyStack(Code::Sub))?;
                let lhs = stack.pop().ok_or(VMError::EmptyStack(Code::Sub))?;
                stack.push(lhs.wrapping_sub(rhs));
            }
            Code::Dev => {
                let rhs = stack.pop().ok_or(VMError::EmptyStack(Code::Dev))?;
                let lhs = stack.pop().ok_or(VMError::EmptyStack(Code::Dev))?;
                if rhs == 0 {
                    return Err(VMError::DivisionByZero);
                }
                stack.push((lhs as i64).wrapping_div(rhs as i64) as Slot);
            }
        };
    }
    Ok(())
}
