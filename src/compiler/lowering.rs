use std::collections::{HashMap, HashSet};

use crate::{
    compiler::{
        Capture, Literal, Reg, RegisterAllocator, builtin_operation,
        typing::{CallPlan, TypeAnalysis},
    },
    error::CompileError,
    lexer::Const,
    parser::{AST, ASTKind},
};

type SpanKey = (usize, usize);

fn span_key(span: &std::ops::Range<usize>) -> SpanKey {
    (span.start, span.end)
}

#[derive(Clone)]
pub(super) enum LoweredAST {
    Call {
        span: std::ops::Range<usize>,
        callee: Box<Self>,
        argument: Box<Self>,
        plans: Vec<CallPlan>,
    },
    Transform {
        span: std::ops::Range<usize>,
        instances: Vec<std::ops::Range<usize>>,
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
    pub owner: std::ops::Range<usize>,
    pub instance: std::ops::Range<usize>,
}

#[derive(Clone)]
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
    function_templates: HashMap<SpanKey, usize>,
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
            return resolve_call(*left, *right, ast.span, scope, analysis, ra);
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
                        .filter(|plan| plan.instance.as_ref() == Some(&ast.span))
                        .find_map(|plan| {
                            let owner = plan.owner.as_ref()?;
                            scope.function_templates.get(&span_key(owner))?;
                            Some(Specialization {
                                owner: owner.clone(),
                                instance: ast.span.clone(),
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
    span: std::ops::Range<usize>,
    scope: &mut Scope,
    analysis: &TypeAnalysis,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    if let ASTKind::Const(Const::Name(name)) = &callee.value {
        match name.as_str() {
            "$" => return Err(CompileError::PatternError),
            "->" => {
                let [parameter, body] = pattern_and_value(argument)?;
                return resolve_transform(span, parameter, body, scope, analysis, ra);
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
        .filter(|plan| plan.span == span)
        .cloned()
        .collect();
    Ok(LoweredAST::Call {
        span,
        callee,
        argument,
        plans,
    })
}

fn resolve_transform(
    span: std::ops::Range<usize>,
    parameter: AST,
    body: AST,
    scope: &mut Scope,
    analysis: &TypeAnalysis,
    ra: &mut RegisterAllocator,
) -> Result<LoweredAST, CompileError> {
    let mut local = scope.child();
    let parameter = Pattern::resolve(parameter, &mut |name| local.binding(name, ra))?;
    let body = Box::new(lower_inner(body, &mut local, analysis, ra)?);
    let mut instances: Vec<_> = analysis
        .calls
        .iter()
        .filter(|plan| plan.owner.as_ref() == Some(&span))
        .filter_map(|plan| plan.instance.clone())
        .collect();
    instances.sort_by_key(|instance| (instance.start, instance.end));
    instances.dedup();
    let mut captures = local.captures;
    for capture in &mut captures {
        capture.source = scope.read(capture.source, ra);
    }
    scope
        .function_templates
        .extend(local.function_templates.into_iter());
    scope
        .function_templates
        .insert(span_key(&span), captures.len());
    Ok(LoweredAST::Transform {
        span,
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
    let pattern = Pattern::resolve(pattern, &mut |name| {
        let target = scope.binding(name, ra);
        // Seed the binding before resolving its value, allowing recursive references.
        initializers.push((scope.read(target, ra), target));
        target
    })?;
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
