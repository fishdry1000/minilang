use std::collections::{HashMap, HashSet};

use crate::{
    compiler::{
        Capture, Literal, Reg, RegisterAllocator, builtin_operation,
        typing::{BindingPattern, CallPlan, TypeAnalysis},
    },
    error::CompileError,
    lexer::Const,
    parser::{AST, ASTKind},
};

#[derive(Clone)]
pub(super) enum LoweredAST {
    Call {
        node_id: usize,
        callee: Box<Self>,
        argument: Box<Self>,
        plans: Vec<CallPlan>,
    },
    Transform {
        node_id: usize,
        instances: Vec<usize>,
        parameter: Pattern,
        body: Box<Self>,
        captures: Vec<Capture>,
    },
    Literal(Literal),
    Reference {
        register: Reg,
        specialization: Option<Specialization>,
    },
    Builtin(String),
    Tuple(Vec<Self>),
    Union {
        value: Box<Self>,
        index: usize,
    },
    Bind {
        pattern: Pattern,
        initializers: Vec<(Reg, Reg)>,
        value: Box<Self>,
    },
}

#[derive(Clone)]
pub(super) struct Specialization {
    pub owner: usize,
    pub instance: usize,
}

#[derive(Clone)]
pub(super) enum Pattern {
    Tuple(Vec<Self>),
    Register(Reg),
}

impl Pattern {
    fn resolve(pattern: &BindingPattern, register_for: &mut impl FnMut(String) -> Reg) -> Self {
        match pattern {
            BindingPattern::Tuple(items) => Self::Tuple(
                items
                    .into_iter()
                    .map(|item| Self::resolve(item, register_for))
                    .collect(),
            ),
            BindingPattern::Name(name) => Self::Register(register_for(name.clone())),
        }
    }
}

#[derive(Default)]
struct Scope {
    bindings: HashMap<String, Reg>,
    outer_registers: HashSet<Reg>,
    captures: Vec<Capture>,
    function_templates: HashMap<usize, usize>,
}

impl Scope {
    fn child(&self) -> Self {
        Self {
            bindings: self.bindings.clone(),
            outer_registers: self.bindings.values().copied().collect(),
            captures: Vec::new(),
            function_templates: self.function_templates.clone(),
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

pub(super) fn lower(
    ast: AST,
    analysis: &TypeAnalysis,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    lower_inner(ast, &mut Scope::default(), analysis, ra)
}

fn lower_inner(
    ast: AST,
    scope: &mut Scope,
    analysis: &TypeAnalysis,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    Ok(match ast.value {
        ASTKind::Call { left, right } => {
            return resolve_call(*left, *right, ast.node_id, scope, analysis, ra);
        }
        ASTKind::Const(value) => match value {
            Const::Int(value) => LoweredAST::Literal(Literal::Int(value)),
            Const::Float(value) => LoweredAST::Literal(Literal::Float(value)),
            Const::Str(_) => todo!(),
            Const::Name(name) => match scope.bindings.get(&name) {
                Some(&register) => {
                    let register = scope.read(register, ra);
                    let specialization = analysis
                        .calls
                        .iter()
                        .filter(|plan| plan.instance == Some(ast.node_id))
                        .find_map(|plan| {
                            let owner = plan.owner.as_ref()?;
                            scope.function_templates.get(owner)?;
                            Some(Specialization {
                                owner: *owner,
                                instance: ast.node_id,
                            })
                        });
                    LoweredAST::Reference {
                        register,
                        specialization,
                    }
                }
                None if builtin_operation(&name).is_some() => LoweredAST::Builtin(name),
                None => return Err(CompileError::NameNotBound(name)),
            },
        },
        ASTKind::Tuple(items) => LoweredAST::Tuple(
            items
                .into_iter()
                .map(|item| lower_inner(item, scope, analysis, ra))
                .collect::<Result<_, _>>()?,
        ),
        ASTKind::Union { value, index, .. } => LoweredAST::Union {
            value: Box::new(lower_inner(*value, scope, analysis, ra)?),
            index,
        },
    })
}

fn resolve_call(
    callee: AST,
    argument: AST,
    node_id: usize,
    scope: &mut Scope,
    analysis: &TypeAnalysis,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    if let ASTKind::Const(Const::Name(name)) = &callee.value {
        match name.as_str() {
            "$" => return Err(CompileError::PatternError),
            "->" => {
                let [parameter, body] = pattern_and_value(argument)?;
                return resolve_transform(node_id, parameter, body, scope, analysis, ra);
            }
            "=" => {
                let [pattern, value] = pattern_and_value(argument)?;
                return resolve_bind(pattern, value, scope, analysis, ra);
            }
            _ => {}
        }
    }

    let argument = Box::new(lower_inner(argument, scope, analysis, ra)?);
    let callee = Box::new(lower_inner(callee, scope, analysis, ra)?);
    let plans: Vec<CallPlan> = analysis
        .calls
        .iter()
        .filter(|plan| plan.node_id == node_id)
        .cloned()
        .collect();
    Ok(LoweredAST::Call {
        node_id,
        callee,
        argument,
        plans,
    })
}

fn resolve_transform(
    node_id: usize,
    parameter: AST,
    body: AST,
    scope: &mut Scope,
    analysis: &TypeAnalysis,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    let mut local = scope.child();
    let binding_pattern = analysis
        .patterns
        .get(&parameter.node_id)
        .ok_or(CompileError::PatternError)?;
    let parameter = Pattern::resolve(binding_pattern, &mut |name| local.binding(name, ra));
    let body = Box::new(lower_inner(body, &mut local, analysis, ra)?);
    let mut instances: Vec<_> = analysis
        .calls
        .iter()
        .filter(|plan| plan.owner == Some(node_id))
        .filter_map(|plan| plan.instance)
        .collect();
    instances.sort_unstable();
    instances.dedup();
    let mut captures = local.captures;
    for capture in &mut captures {
        capture.source = scope.read(capture.source, ra);
    }
    scope
        .function_templates
        .extend(local.function_templates.into_iter());
    scope.function_templates.insert(node_id, captures.len());
    Ok(LoweredAST::Transform {
        node_id,
        instances,
        parameter,
        body,
        captures,
    })
}

fn resolve_bind(
    pattern: AST,
    value: AST,
    scope: &mut Scope,
    analysis: &TypeAnalysis,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    let mut initializers = Vec::new();
    let binding_pattern = analysis
        .patterns
        .get(&pattern.node_id)
        .ok_or(CompileError::PatternError)?;
    let pattern = Pattern::resolve(binding_pattern, &mut |name| {
        let target = scope.binding(name, ra);
        // Seed the binding before resolving its value, allowing recursive references.
        initializers.push((scope.read(target, ra), target));
        target
    });
    let value = Box::new(lower_inner(value, scope, analysis, ra)?);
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
