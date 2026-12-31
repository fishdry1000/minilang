use std::{
    collections::HashMap,
    io::{self, Write},
};

use crate::{
    compiler::{Address, ByteCode, Code, Comparison, Function, NEXT_ADDRESS},
    error::VMError,
};

type Slot = u64;

// References point either to a ready heap word or to a pending computation.
// Tuple fields and captured variables always hold references.
enum Thunk {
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
    Interpret,
    OutputPair,
    Print(Slot),
}

pub fn run(code: &ByteCode) -> Result<(), VMError> {
    let function = |id: Function| {
        code.0
            .get(id)
            .map(Vec::as_slice)
            .ok_or(VMError::NoSuchFunction(id))
    };
    let mut work = vec![Work::Interpret, Work::Run(function(0)?)];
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
            // Only the entry driver performs effects. Force caches descriptions,
            // so revisiting an action still executes it each time.
            Work::Interpret => {
                let base = stack.pop().ok_or(VMError::InvalidIo)? as Address;
                let [_, tag, payload, ..] = heap.get(base..).ok_or(VMError::InvalidIo)? else {
                    return Err(VMError::InvalidIo);
                };
                let payload = *payload;
                match tag {
                    0 => return Ok(()),
                    1 => {
                        stack.push(payload);
                        work.extend([Work::OutputPair, Work::Force]);
                    }
                    2 => {
                        let mut line = String::new();
                        if io::stdin().read_line(&mut line)? == 0 {
                            return Err(VMError::EndOfInput);
                        }
                        let value = line.trim().parse::<i64>()? as Slot;
                        let argument = allocate_slot(&mut heap, value);
                        stack.extend([argument as Slot, payload]);
                        work.extend([Work::Interpret, Work::Force, Work::Apply, Work::Force]);
                    }
                    _ => return Err(VMError::InvalidIo),
                }
                continue;
            }
            Work::OutputPair => {
                let base = stack.pop().ok_or(VMError::InvalidIo)? as Address;
                let [_, number, next, ..] = heap.get(base..).ok_or(VMError::InvalidIo)? else {
                    return Err(VMError::InvalidIo);
                };
                stack.push(*number);
                work.extend([Work::Print(*next), Work::Force]);
                continue;
            }
            Work::Print(next) => {
                let n = stack.pop().ok_or(VMError::InvalidIo)? as i64;
                writeln!(io::stdout(), "{n}")?;
                stack.push(next);
                work.extend([Work::Interpret, Work::Force]);
                continue;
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
            Code::DelayCall | Code::Project => {
                let thunk = match c {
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
                let address = allocate_slot(&mut heap, 0);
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
            Code::Compare(op) => {
                let rhs = stack.pop().ok_or(VMError::EmptyStack(Code::Compare(*op)))? as i64;
                let lhs = stack.pop().ok_or(VMError::EmptyStack(Code::Compare(*op)))? as i64;
                let yes = match op {
                    Comparison::Eq => lhs == rhs,
                    Comparison::Ne => lhs != rhs,
                    Comparison::Lt => lhs < rhs,
                    Comparison::Le => lhs <= rhs,
                    Comparison::Gt => lhs > rhs,
                    Comparison::Ge => lhs >= rhs,
                };
                // True occupies the first union slot.
                stack.push(Slot::from(!yes));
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

fn allocate_slot(heap: &mut Vec<Slot>, value: Slot) -> Address {
    let address = heap[NEXT_ADDRESS] as Address;
    heap[NEXT_ADDRESS] += 1;
    if address >= heap.len() {
        heap.resize(address + 1, 0);
    }
    heap[address] = value;
    address
}
