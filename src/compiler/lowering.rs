use std::collections::{HashMap, HashSet};

use crate::{
    compiler::{Capture, Literal, Reg, RegisterAllocator, builtin_operation},
    error::CompileError,
    lexer::Const,
    parser::{AST, ASTKind},
};

pub(super) enum LoweredAST {
    Call {
        callee: Box<Self>,
        argument: Box<Self>,
    },
    Transform {
        parameter: Pattern,
        body: Box<Self>,
        captures: Vec<Capture>,
    },
    Literal(Literal),
    Reference(Reg),
    Builtin(String),
    Tuple(Vec<Self>),
    Union {
        value: Box<Self>,
        index: usize,
        len: usize,
    },
    Bind {
        pattern: Pattern,
        initializers: Vec<(Reg, Reg)>,
        value: Box<Self>,
    },
}

pub(super) enum Pattern {
    Tuple(Vec<Self>),
    Register(Reg),
}

impl Pattern {
    fn resolve(
        pattern: AST,
        register_for: &mut impl FnMut(String) -> Reg,
    ) -> Result<Self, CompileError> {
        Ok(match pattern.value {
            ASTKind::Tuple(items) => Self::Tuple(
                items
                    .into_iter()
                    .map(|item| Self::resolve(item, register_for))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Const(Const::Name(name)) => Self::Register(register_for(name)),
            _ => return Err(CompileError::PatternError),
        })
    }
}

#[derive(Default)]
struct Scope {
    bindings: HashMap<String, Reg>,
    outer_registers: HashSet<Reg>,
    captures: Vec<Capture>,
}

impl Scope {
    fn child(&self) -> Self {
        Self {
            bindings: self.bindings.clone(),
            outer_registers: self.bindings.values().copied().collect(),
            captures: Vec::new(),
        }
    }

    fn binding(&mut self, name: String, ra: &mut RegisterAllocator) -> Reg {
        *self
            .bindings
            .entry(name)
            .or_insert_with(|| ra.new_register())
    }

    fn read(&mut self, register: Reg, ra: &mut RegisterAllocator) -> Reg {
        if !self.outer_registers.contains(&register) {
            return register;
        }
        if let Some(capture) = self
            .captures
            .iter()
            .find(|capture| capture.source == register)
        {
            return capture.local;
        }

        let local = ra.new_register();
        self.captures.push(Capture {
            source: register,
            local,
        });
        local
    }
}

pub(super) fn lower(ast: AST, ra: &mut RegisterAllocator) -> Result<LoweredAST, CompileError> {
    lower_inner(ast, &mut Scope::default(), ra)
}

fn lower_inner(
    ast: AST,
    scope: &mut Scope,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    Ok(match ast.value {
        ASTKind::Call { left, right } => return resolve_call(*left, *right, scope, ra),
        ASTKind::Const(value) => match value {
            Const::Int(value) => LoweredAST::Literal(Literal::Int(value)),
            Const::Float(value) => LoweredAST::Literal(Literal::Float(value)),
            Const::Str(_) => todo!(),
            Const::Name(name) => match scope.bindings.get(&name) {
                Some(&register) => LoweredAST::Reference(scope.read(register, ra)),
                None if builtin_operation(&name).is_some() => LoweredAST::Builtin(name),
                None => return Err(CompileError::NameNotBound(name)),
            },
        },
        ASTKind::Tuple(items) => LoweredAST::Tuple(
            items
                .into_iter()
                .map(|item| lower_inner(item, scope, ra))
                .collect::<Result<_, _>>()?,
        ),
        ASTKind::Union { value, index, len } => LoweredAST::Union {
            value: Box::new(lower_inner(*value, scope, ra)?),
            index,
            len,
        },
    })
}

fn resolve_call(
    callee: AST,
    argument: AST,
    scope: &mut Scope,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    if let ASTKind::Const(Const::Name(name)) = &callee.value {
        match name.as_str() {
            "$" => return Err(CompileError::PatternError),
            "->" => {
                let [parameter, body] = pattern_and_value(argument)?;
                return resolve_transform(parameter, body, scope, ra);
            }
            "=" => {
                let [pattern, value] = pattern_and_value(argument)?;
                return resolve_bind(pattern, value, scope, ra);
            }
            _ => {}
        }
    }

    let argument = Box::new(lower_inner(argument, scope, ra)?);
    let callee = Box::new(lower_inner(callee, scope, ra)?);
    Ok(LoweredAST::Call { callee, argument })
}

fn resolve_transform(
    parameter: AST,
    body: AST,
    scope: &mut Scope,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    let mut local = scope.child();
    let parameter = Pattern::resolve(parameter, &mut |name| local.binding(name, ra))?;
    let body = Box::new(lower_inner(body, &mut local, ra)?);
    let mut captures = local.captures;
    for capture in &mut captures {
        capture.source = scope.read(capture.source, ra);
    }
    Ok(LoweredAST::Transform {
        parameter,
        body,
        captures,
    })
}

fn resolve_bind(
    pattern: AST,
    value: AST,
    scope: &mut Scope,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    let mut initializers = Vec::new();
    let pattern = Pattern::resolve(pattern, &mut |name| {
        let target = scope.binding(name, ra);
        // Seed the binding before resolving its value, allowing recursive references.
        initializers.push((scope.read(target, ra), target));
        target
    })?;
    let value = Box::new(lower_inner(value, scope, ra)?);
    Ok(LoweredAST::Bind {
        pattern,
        initializers,
        value,
    })
}

fn pattern_and_value(argument: AST) -> Result<[AST; 2], CompileError> {
    match argument.value {
        ASTKind::Tuple(items) if items.len() == 2 => Ok(items.try_into().unwrap()),
        received => Err(CompileError::UnexpectType { received }),
    }
}
